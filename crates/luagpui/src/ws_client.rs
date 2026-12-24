//! The WebSocket client behind `gpui.ws` ([`crate::ws`]). Plain Rust, no Lua.
//!
//! `tungstenite` speaks the protocol; TLS, the check of certificates, the choice
//! of proxies and the failures are those of [`crate::http_client`].
//!
//! **One thread per connection** ([`start`]). Its socket doesn't block: the
//! thread sleeps in `mio`'s poll until it can read, can write, or is woken by
//! its [`Link`], which is how the main thread talks to it. So reading, writing
//! and closing never wait for each other, and nothing keeps a connection that is
//! not wanted any more. Names are looked up on another thread, because that
//! can't be interrupted.
//!
//! **Bounds.** The thread stops reading while [`INBOX`] bytes wait for the app;
//! then TCP makes the server wait. [`Link::send`] refuses more than [`OUTBOX`].
//!
//! mio reports only *changes* of what a socket is ready for. So before each
//! sleep, reading and writing have been tried until they would block, except
//! reading if the inbox is full, and then whoever empties it wakes the thread.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::task::Waker;
use std::time::{Duration, Instant};

use futures::task::AtomicWaker;
use gpui::http_client::Url;
use mio::net::TcpStream;
use mio::{Events, Interest, Poll, Token};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection};
use tungstenite::error::{CapacityError, Error, ProtocolError};
use tungstenite::handshake::client::generate_key;
use tungstenite::handshake::{HandshakeError, MidHandshake};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{ClientHandshake, Message, WebSocket};
use ureq::http::{self, HeaderMap, HeaderValue, header};
use ureq::{Proxy, ProxyProtocol};

use crate::http_client::{Failure, Proxies, crypto, lock};

/// How much may wait for the app before the thread stops reading. One message
/// may exceed it.
const INBOX: usize = 4 * 1024 * 1024;
/// How much may wait to be sent.
pub(crate) const OUTBOX: usize = 16 * 1024 * 1024;
/// What a message costs beside its bytes, so that empty ones count too.
const OVERHEAD: usize = 64;
/// How much is given to tungstenite at a time.
const CHUNK: usize = 128 * 1024;
/// How long the server has to answer our close, after which it is over anyway.
const CLOSING: Duration = Duration::from_secs(3);
/// How long the end of the connection may take when nobody waits for it.
const LEAVING: Duration = Duration::from_secs(1);
/// The codes for a close without a code, and for an end without a close.
const NO_CODE: u16 = 1005;
const NO_CLOSE: u16 = 1006;

fn cost(message: &Message) -> usize {
    message.len() + OVERHEAD
}

// ---------------------------------------------------------------------------
// Between the threads
// ---------------------------------------------------------------------------

/// What the server answered to the handshake.
pub(crate) struct Opened {
    pub protocol: Option<String>,
    pub headers: HeaderMap,
}

/// How a connection ended.
pub(crate) enum End {
    /// With a close from either side.
    Closed { code: u16, reason: String },
    /// Without one, or it never was open. With the status, if the server
    /// answered something else than a WebSocket.
    Failed(Failure, Option<u16>),
}

impl End {
    pub(crate) fn no_close() -> Self {
        Self::Closed {
            code: NO_CLOSE,
            reason: String::new(),
        }
    }

    fn closed(frame: Option<CloseFrame>) -> Self {
        match frame {
            Some(frame) => Self::Closed {
                code: frame.code.into(),
                reason: frame.reason.to_string(),
            },
            None => Self::Closed {
                code: NO_CODE,
                reason: String::new(),
            },
        }
    }
}

impl From<Failure> for End {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure, None)
    }
}

/// Why [`Link::send`] didn't take a message.
pub(crate) enum Refused {
    Closed,
    /// So many bytes wait already.
    Full(usize),
    TooLarge,
}

#[derive(Default)]
struct State {
    opened: Option<Opened>,
    inbox: VecDeque<Message>,
    inbox_cost: usize,
    /// The thread waits for room in the inbox.
    paused: bool,
    outbox: VecDeque<Message>,
    /// Including what the thread has taken but not sent yet.
    outbox_cost: usize,
    /// The app wants to close.
    close: Option<CloseFrame>,
    /// Nobody listens any more.
    left: bool,
    end: Option<End>,
    ended: bool,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    /// Wakes the task on the main thread.
    news: AtomicWaker,
    /// Wakes the connection's thread.
    waker: Mutex<Option<Arc<mio::Waker>>>,
}

/// The two ends of a connection share one.
#[derive(Clone, Default)]
pub(crate) struct Link(Arc<Inner>);

/// What the main thread sees when it looks.
pub(crate) struct News {
    pub opened: Option<Opened>,
    pub messages: bool,
    pub closing: bool,
    pub ended: bool,
}

/// For the main thread. None of these wait.
impl Link {
    /// From now on, news wake `waker`.
    pub(crate) fn listen(&self, waker: &Waker) {
        self.0.news.register(waker);
    }

    /// Wakes who listens, to look again.
    pub(crate) fn nudge(&self) {
        self.0.news.wake();
    }

    pub(crate) fn news(&self) -> News {
        let mut state = lock(&self.0.state);
        News {
            opened: state.opened.take(),
            messages: !state.inbox.is_empty(),
            closing: state.close.is_some(),
            ended: state.ended,
        }
    }

    pub(crate) fn take_end(&self) -> Option<End> {
        lock(&self.0.state).end.take()
    }

    pub(crate) fn send(&self, message: Message) -> Result<(), Refused> {
        let mut state = lock(&self.0.state);
        if state.close.is_some() || state.ended {
            return Err(Refused::Closed);
        }
        let cost = cost(&message);
        if cost > OUTBOX {
            return Err(Refused::TooLarge);
        }
        if state.outbox_cost + cost > OUTBOX {
            return Err(Refused::Full(state.outbox_cost));
        }
        state.outbox_cost += cost;
        state.outbox.push_back(message);
        drop(state);
        self.wake_thread();
        Ok(())
    }

    /// The next message, if one is there.
    pub(crate) fn pop(&self) -> Option<Message> {
        let mut state = lock(&self.0.state);
        let message = state.inbox.pop_front()?;
        state.inbox_cost -= cost(&message);
        if state.paused && state.inbox_cost < INBOX / 2 {
            state.paused = false;
            drop(state);
            self.wake_thread();
        }
        Some(message)
    }

    /// Closes the connection, after what is still to be sent. What arrives
    /// until then is dropped. Only the first call counts.
    pub(crate) fn close(&self, code: u16, reason: &str) {
        let mut state = lock(&self.0.state);
        if state.close.is_some() || state.ended {
            return;
        }
        state.close = Some(CloseFrame {
            code: code.into(),
            reason: reason.into(),
        });
        state.inbox.clear();
        state.inbox_cost = 0;
        drop(state);
        self.wake_thread();
        self.nudge();
    }

    /// The same when nobody waits for the end.
    pub(crate) fn leave(&self) {
        self.close(CloseCode::Away.into(), "");
        lock(&self.0.state).left = true;
        self.wake_thread();
    }

    /// The bytes that wait to be sent, a little more than those of the messages.
    pub(crate) fn buffered(&self) -> usize {
        lock(&self.0.state).outbox_cost
    }

    pub(crate) fn is_closing(&self) -> bool {
        lock(&self.0.state).close.is_some()
    }

    fn wake_thread(&self) {
        let waker = lock(&self.0.waker).clone();
        if let Some(waker) = waker {
            let _ = waker.wake();
        }
    }
}

/// For the connection's thread.
impl Link {
    fn push(&self, message: Message) {
        let mut state = lock(&self.0.state);
        if state.close.is_some() {
            return;
        }
        state.inbox_cost += cost(&message);
        state.inbox.push_back(message);
        drop(state);
        self.nudge();
    }

    /// Whether to stop reading. Then `pop` or `close` wakes the thread.
    fn is_full(&self) -> bool {
        let mut state = lock(&self.0.state);
        state.paused = state.close.is_none() && state.inbox_cost >= INBOX;
        state.paused
    }

    fn next_out(&self) -> Option<Message> {
        lock(&self.0.state).outbox.pop_front()
    }

    fn sent(&self, cost: usize) {
        lock(&self.0.state).outbox_cost -= cost;
    }

    fn open(&self, opened: Opened) {
        lock(&self.0.state).opened = Some(opened);
        self.nudge();
    }

    /// Only the first call counts.
    fn finish(&self, end: End) {
        let mut state = lock(&self.0.state);
        if !std::mem::replace(&mut state.ended, true) {
            state.end = Some(end);
            state.outbox.clear();
        }
        drop(state);
        self.nudge();
    }

    /// The frame to close with, and how long that may take.
    fn wants_close(&self) -> Option<(CloseFrame, Duration)> {
        let state = lock(&self.0.state);
        let limit = if state.left { LEAVING } else { CLOSING };
        Some((state.close.clone()?, limit))
    }
}

// ---------------------------------------------------------------------------
// The thread
// ---------------------------------------------------------------------------

pub(crate) struct Request {
    pub url: Url,
    /// Including the protocols and the `User-Agent`.
    pub headers: HeaderMap,
    /// For everything until the connection is open.
    pub timeout: Duration,
    /// Of one message from the server.
    pub max_bytes: usize,
    pub proxies: Proxies,
    /// Trusts the certificate of the test's server.
    #[cfg(test)]
    pub tls: Option<Arc<ClientConfig>>,
}

impl Request {
    fn host(&self) -> &str {
        self.url.host_str().unwrap_or_default()
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let thread = std::thread::Builder::new().name(name.into());
    thread.spawn(f).map(drop)
}

/// Connects. `link` gets the news, and always an end.
pub(crate) fn start(request: Request, link: Link) {
    /// Also if the thread panics, or can't be started.
    struct Finish(Link);
    impl Drop for Finish {
        fn drop(&mut self) {
            let message = "the connection ended unexpectedly";
            self.0.finish(Failure::new("UNKNOWN", message).into());
            // Lua may keep the link; the system's resources go now.
            lock(&self.0.0.waker).take();
        }
    }
    let finish = Finish(link);
    let _ = spawn("luagpui-ws", move || {
        let finish = finish;
        if let Err(end) = run(&request, &finish.0) {
            finish.0.finish(end);
        }
    });
}

fn run(request: &Request, link: &Link) -> Result<(), End> {
    let host = request.host();
    let mut io = Io::new(link, request.timeout).map_err(|e| Failure::from_io(&e, host))?;
    let stream = connect(request, &mut io)?;
    let (ws, opened) = handshake(request, stream, &mut io)?;
    link.open(opened);
    Session {
        ws,
        io,
        host,
        unsent: 0,
    }
    .run();
    Ok(())
}

/// How the thread sleeps.
struct Io<'a> {
    poll: Poll,
    events: Events,
    link: &'a Link,
    /// Until the connection is open.
    deadline: Instant,
    timeout: Duration,
}

const SOCKET: Token = Token(0);
const WAKER: Token = Token(1);

impl<'a> Io<'a> {
    fn new(link: &'a Link, timeout: Duration) -> io::Result<Self> {
        let poll = Poll::new()?;
        let waker = mio::Waker::new(poll.registry(), WAKER)?;
        // From now on `Link::close` wakes us; before, the first check sees it.
        *lock(&link.0.waker) = Some(Arc::new(waker));
        Ok(Self {
            poll,
            events: Events::with_capacity(8),
            link,
            deadline: Instant::now() + timeout,
            timeout,
        })
    }

    /// Sleeps until something happened, or for `limit`.
    fn sleep(&mut self, limit: Option<Duration>) {
        // An interrupted sleep only ends early, as do others.
        let _ = self.poll.poll(&mut self.events, limit);
    }

    /// Sleeps while connecting. Fails if that took too long, or the app doesn't
    /// want the connection any more.
    fn wait(&mut self, until: Instant, host: &str) -> Result<(), Failure> {
        self.check(host)?;
        let left = until.min(self.deadline);
        self.sleep(Some(left.saturating_duration_since(Instant::now())));
        self.check(host)
    }

    fn check(&self, host: &str) -> Result<(), Failure> {
        if self.link.is_closing() {
            return Err(Failure::cancelled());
        }
        if Instant::now() < self.deadline {
            return Ok(());
        }
        let ms = self.timeout.as_millis();
        let message = format!("no connection to {host} within {ms} ms");
        Err(Failure::new("ETIMEDOUT", message))
    }

    /// Runs `f` until it doesn't block.
    fn finish<T>(
        &mut self,
        host: &str,
        mut f: impl FnMut() -> io::Result<T>,
    ) -> Result<T, Failure> {
        loop {
            match f() {
                Ok(value) => return Ok(value),
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.wait(self.deadline, host)?,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(lost(&e, host)),
            }
        }
    }
}

/// `from_io` for a connection that isn't about one response.
fn lost(error: &io::Error, host: &str) -> Failure {
    let failure = Failure::from_io(error, host);
    match failure.code {
        "ECONNRESET" => Failure::new(failure.code, format!("the connection to {host} was lost")),
        _ => failure,
    }
}

// ---------------------------------------------------------------------------
// Connecting
// ---------------------------------------------------------------------------

/// A socket, with TLS or without, that doesn't block.
enum Stream {
    Plain(TcpStream),
    Tls(Box<ClientConnection>, TcpStream),
}

/// Sends what TLS has to send.
fn push_tls(tls: &mut ClientConnection, socket: &mut TcpStream) -> io::Result<()> {
    while tls.wants_write() {
        tls.write_tls(socket)?;
    }
    Ok(())
}

/// Reads from the socket once. 0 at its end.
fn pull_tls(tls: &mut ClientConnection, socket: &mut TcpStream) -> io::Result<usize> {
    let n = tls.read_tls(socket)?;
    if let Err(e) = tls.process_new_packets() {
        // Tells the server why.
        let _ = push_tls(tls, socket);
        return Err(io::Error::new(ErrorKind::InvalidData, e));
    }
    Ok(n)
}

fn would_block(result: &io::Result<()>) -> bool {
    matches!(result, Err(e) if e.kind() == ErrorKind::WouldBlock)
}

/// Unlike `rustls::Stream`, reading goes on while writing is blocked. Otherwise
/// two sides that both send a lot would wait for each other.
impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let (tls, socket) = match self {
            Self::Plain(socket) => return socket.read(buffer),
            Self::Tls(tls, socket) => (tls, socket),
        };
        loop {
            match tls.reader().read(buffer) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                done => return done,
            }
            pull_tls(tls, socket)?;
            // TLS may have to answer. If that fails, reading will too.
            let _ = push_tls(tls, socket);
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (tls, socket) = match self {
            Self::Plain(socket) => return socket.write(bytes),
            Self::Tls(tls, socket) => (tls, socket),
        };
        loop {
            // TLS keeps up to its buffer limit.
            let n = tls.writer().write(bytes)?;
            let pushed = push_tls(tls, socket);
            if n > 0 && would_block(&pushed) || bytes.is_empty() {
                return Ok(n);
            }
            pushed?;
            if n > 0 {
                return Ok(n);
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(tls, socket) => push_tls(tls, socket),
        }
    }
}

impl Stream {
    /// Says that we send nothing more.
    fn shut(&mut self) {
        let socket = match self {
            Self::Plain(socket) => socket,
            Self::Tls(tls, socket) => {
                tls.send_close_notify();
                let _ = push_tls(tls, socket);
                socket
            }
        };
        let _ = socket.shutdown(Shutdown::Write);
    }
}

type Lookup = Box<dyn FnOnce() -> io::Result<Vec<SocketAddr>> + Send>;

/// Looks a name up, on another thread.
fn look_up(io: &mut Io, host: &str, lookup: Lookup) -> Result<Vec<SocketAddr>, Failure> {
    let (tx, rx) = std::sync::mpsc::channel();
    let link = io.link.clone();
    let started = spawn("luagpui-ws-dns", move || {
        let _ = tx.send(lookup());
        link.wake_thread();
    });
    started.map_err(|e| Failure::from_io(&e, host))?;
    loop {
        match rx.try_recv() {
            Ok(Ok(addresses)) if addresses.is_empty() => return Err(Failure::unknown_host(host)),
            Ok(result) => return result.map_err(|e| Failure::from_io(&e, host)),
            Err(std::sync::mpsc::TryRecvError::Empty) => io.wait(io.deadline, host)?,
            Err(_) => return Err(Failure::unknown_host(host)),
        }
    }
}

/// Connects to the first address that answers.
fn dial(io: &mut Io, host: &str, addresses: &[SocketAddr]) -> Result<TcpStream, Failure> {
    let mut failure = Failure::unknown_host(host);
    for (i, address) in addresses.iter().enumerate() {
        // The others need some of the time too.
        let now = Instant::now();
        let left = io.deadline.saturating_duration_since(now);
        let until = now + left / (addresses.len() - i) as u32;
        match dial_one(io, host, *address, until) {
            Ok(socket) => return Ok(socket),
            Err(e) => failure = e,
        }
        io.check(host)?;
    }
    Err(failure)
}

fn dial_one(
    io: &mut Io,
    host: &str,
    address: SocketAddr,
    until: Instant,
) -> Result<TcpStream, Failure> {
    let failed = |e: io::Error| Failure::from_io(&e, host);
    let mut socket = TcpStream::connect(address).map_err(failed)?;
    let interest = Interest::READABLE | Interest::WRITABLE;
    let registry = io.poll.registry();
    registry
        .register(&mut socket, SOCKET, interest)
        .map_err(failed)?;
    loop {
        io.wait(until, host)?;
        if let Some(e) = socket.take_error().map_err(failed)? {
            return Err(failed(e));
        }
        // How mio says to find out whether it is connected.
        if socket.peer_addr().is_ok() {
            // Small messages shouldn't wait for more.
            let _ = socket.set_nodelay(true);
            return Ok(socket);
        }
        if Instant::now() >= until {
            return Err(failed(ErrorKind::TimedOut.into()));
        }
    }
}

fn connect(request: &Request, io: &mut Io) -> Result<Stream, Failure> {
    let url = &request.url;
    let host = request.host();
    let socket = match request.proxies.choose(url)? {
        None => {
            let url = url.clone();
            let addresses = look_up(io, host, Box::new(move || url.socket_addrs(|| None)))?;
            dial(io, host, &addresses)?
        }
        Some(proxy) => connect_through(&proxy, request, io)?,
    };
    if url.scheme() != "wss" {
        return Ok(Stream::Plain(socket));
    }
    #[cfg(test)]
    if let Some(config) = &request.tls {
        return secure(socket, host, config.clone(), io);
    }
    let config = tls_config().map_err(|e| Failure::from_io(&io::Error::other(e), host))?;
    secure(socket, host, Arc::new(config), io)
}

/// The same TLS as that of `gpui.http`.
fn tls_config() -> Result<ClientConfig, rustls::Error> {
    let provider = crypto();
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::ALL_VERSIONS)?
        // Not dangerous: the system checks the certificates.
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(config)
}

fn secure(
    mut socket: TcpStream,
    host: &str,
    config: Arc<ClientConfig>,
    io: &mut Io,
) -> Result<Stream, Failure> {
    let name = ServerName::try_from(host.trim_matches(['[', ']']).to_string())
        .map_err(|_| Failure::unknown_host(host))?;
    let mut tls = ClientConnection::new(config, name)
        .map_err(|e| Failure::from_io(&io::Error::other(e), host))?;
    io.finish(host, || {
        loop {
            let pushed = push_tls(&mut tls, &mut socket);
            if !would_block(&pushed) {
                pushed?;
            }
            if !tls.is_handshaking() {
                return Ok(());
            }
            if pull_tls(&mut tls, &mut socket)? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        }
    })?;
    Ok(Stream::Tls(Box::new(tls), socket))
}

fn basic(user: &str, password: &str) -> String {
    let both = format!("{user}:{password}");
    let both = data_encoding::BASE64.encode(both.as_bytes());
    format!("Basic {both}")
}

/// `HOST:PORT`, also if the port is the usual one.
fn authority(url: &Url) -> String {
    let port = url.port_or_known_default().unwrap_or_default();
    format!("{}:{port}", url.host_str().unwrap_or_default())
}

/// Asks an HTTP proxy for a connection to the server.
fn connect_through(proxy: &Proxy, request: &Request, io: &mut Io) -> Result<TcpStream, Failure> {
    if proxy.protocol() != ProxyProtocol::Http {
        let message = "WebSockets work only through http:// proxies";
        return Err(Failure::new("EPROXY", message));
    }
    let (name, port) = (proxy.host().to_string(), proxy.port());
    let bare = name.trim_matches(['[', ']']).to_string();
    let lookup = move || Ok((&bare[..], port).to_socket_addrs()?.collect());
    let addresses = look_up(io, &name, Box::new(lookup))?;
    let mut socket = dial(io, &name, &addresses)?;

    let target = authority(&request.url);
    let mut ask = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n").into_bytes();
    if let Some(user_agent) = request.headers.get(header::USER_AGENT) {
        ask.extend(b"User-Agent: ");
        ask.extend(user_agent.as_bytes());
        ask.extend(b"\r\n");
    }
    if proxy.username().is_some() || proxy.password().is_some() {
        let user = proxy.username().unwrap_or_default();
        let auth = basic(user, proxy.password().unwrap_or_default());
        ask.extend(format!("Proxy-Authorization: {auth}\r\n").bytes());
    }
    ask.extend(b"\r\n");
    let mut sent = 0;
    while sent < ask.len() {
        sent += io.finish(&name, || socket.write(&ask[sent..]))?;
    }

    // Byte by byte: what follows the answer is for others to read.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        let n = io.finish(&name, || socket.read(&mut byte))?;
        if n == 0 || answer.len() > 16 * 1024 {
            return Err(Failure::new("EPROXY", "the proxy sent no valid answer"));
        }
        answer.extend(byte);
    }
    let line = answer.split(|b| *b == b'\r').next().unwrap_or_default();
    let line = String::from_utf8_lossy(line);
    let status = line.split(' ').nth(1).unwrap_or_default();
    if line.starts_with("HTTP/1.") && status.len() == 3 && status.starts_with('2') {
        return Ok(socket);
    }
    let host = request.host();
    let message = format!("the proxy didn't connect to {host}: {line}");
    Err(Failure::new("EPROXY", message))
}

/// The bytes that a `%`-encoded user name or password stands for.
fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let code = tail.get(..2).filter(|_| *first == b'%');
        let code =
            code.and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

type Socket = WebSocket<Stream>;

fn handshake(request: &Request, stream: Stream, io: &mut Io) -> Result<(Socket, Opened), End> {
    let url = &request.url;
    let host = request.host();
    let invalid = |e: http::Error| Failure::new("EINVAL", e.to_string());
    let mut asked = http::Request::builder()
        .uri(url.as_str())
        .body(())
        .map_err(invalid)?;
    let headers = asked.headers_mut();
    headers.clone_from(&request.headers);
    let mut set = |name: header::HeaderName, value: String| {
        // What the app set stays.
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.entry(name).or_insert(value);
        }
    };
    set(
        header::HOST,
        match url.port() {
            Some(_) => authority(url),
            None => host.to_string(),
        },
    );
    if !url.username().is_empty() || url.password().is_some() {
        let password = decode(url.password().unwrap_or_default());
        let auth = basic(&decode(url.username()), &password);
        set(header::AUTHORIZATION, auth);
    }
    set(header::CONNECTION, "Upgrade".into());
    set(header::UPGRADE, "websocket".into());
    set(header::SEC_WEBSOCKET_VERSION, "13".into());
    set(header::SEC_WEBSOCKET_KEY, generate_key());

    let config = WebSocketConfig::default()
        .max_message_size(Some(request.max_bytes))
        .max_frame_size(Some(request.max_bytes))
        // Never reached by messages, but a server may ask for pongs that it
        // doesn't read.
        .max_write_buffer_size(OUTBOX + 8 * CHUNK);
    let failed = |e| handshake_failure(e, host);
    let mut step: MidHandshake<ClientHandshake<Stream>> =
        ClientHandshake::start(stream, asked, Some(config)).map_err(failed)?;
    loop {
        match step.handshake() {
            Ok((ws, response)) => {
                let headers = response.headers().clone();
                let protocol = headers.get(header::SEC_WEBSOCKET_PROTOCOL);
                let protocol = protocol.and_then(|p| Some(p.to_str().ok()?.to_string()));
                return Ok((ws, Opened { protocol, headers }));
            }
            Err(HandshakeError::Interrupted(next)) => {
                step = next;
                io.wait(io.deadline, host)?;
            }
            Err(HandshakeError::Failure(e)) => return Err(handshake_failure(e, host)),
        }
    }
}

fn handshake_failure(error: Error, host: &str) -> End {
    let failure = match error {
        Error::Http(response) => {
            let status = response.status();
            let message = format!("{host} opened no WebSocket: it answered with status {status}");
            return End::Failed(Failure::new("ESTATUS", message), Some(status.as_u16()));
        }
        Error::Io(e) => lost(&e, host),
        Error::Protocol(ProtocolError::HandshakeIncomplete) => {
            lost(&ErrorKind::ConnectionReset.into(), host)
        }
        e => Failure::new("EPROTO", format!("{host} opened no WebSocket: {e}")),
    };
    failure.into()
}

// ---------------------------------------------------------------------------
// The open connection
// ---------------------------------------------------------------------------

/// Whether a result is that of an operation that has to wait.
fn blocked(result: Result<(), Error>) -> Result<bool, Error> {
    match result {
        Ok(()) => Ok(false),
        Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(true),
        Err(e) => Err(e),
    }
}

/// What reading came to.
enum Heard {
    /// There may be more.
    More,
    /// Nothing more now.
    Silence,
    End(End, Option<CloseFrame>),
}

struct Session<'a> {
    ws: Socket,
    io: Io<'a>,
    host: &'a str,
    /// What tungstenite has got of the outbox but not sent.
    unsent: usize,
}

impl Session<'_> {
    /// Until the connection has ended.
    fn run(mut self) {
        // When we asked for the end, and whether the server knows.
        let mut closing: Option<Instant> = None;
        let mut told = false;
        // Writing failed. What the server sent before still counts.
        let mut broken: Option<(Instant, Failure)> = None;
        let (end, reply) = loop {
            let wants_close = self.io.link.wants_close();
            if let Some((_, limit)) = &wants_close {
                let start = *closing.get_or_insert_with(Instant::now);
                if start.elapsed() >= *limit {
                    break (End::no_close(), None);
                }
            }
            if broken.is_none() {
                let written = self.write().and_then(|all| {
                    if let Some((frame, _)) = &wants_close
                        && all
                        && !std::mem::replace(&mut told, true)
                    {
                        blocked(self.ws.close(Some(frame.clone())))?;
                    }
                    Ok(())
                });
                if let Err(e) = written {
                    broken = Some((Instant::now(), self.failure(&e).0));
                }
            }
            match self.read() {
                Heard::More => continue,
                Heard::Silence => {}
                Heard::End(end, reply) => break (end, reply),
            }
            let mut left = wants_close
                .zip(closing)
                .map(|((_, limit), start)| limit.saturating_sub(start.elapsed()));
            if let Some((since, failure)) = &broken {
                let rest = LEAVING.saturating_sub(since.elapsed());
                if rest.is_zero() {
                    break (failure.clone().into(), None);
                }
                left = Some(left.map_or(rest, |left| left.min(rest)));
            }
            self.io.sleep(left);
        };
        self.io.link.finish(end);
        self.leave(reply);
    }

    /// Sends what is there to send. False if the socket takes no more now.
    fn write(&mut self) -> Result<bool, Error> {
        loop {
            // Also pongs.
            if blocked(self.ws.flush())? {
                return Ok(false);
            }
            self.io.link.sent(std::mem::take(&mut self.unsent));
            while self.unsent < CHUNK
                && let Some(message) = self.io.link.next_out()
            {
                self.unsent += cost(&message);
                // It has the message, even if it can't send it yet.
                blocked(self.ws.write(message))?;
            }
            if self.unsent == 0 {
                return Ok(true);
            }
        }
    }

    fn read(&mut self) -> Heard {
        // Then it is time to write again.
        for _ in 0..64 {
            if self.io.link.is_full() {
                return Heard::Silence;
            }
            match self.ws.read() {
                Ok(message @ (Message::Text(_) | Message::Binary(_))) => {
                    self.io.link.push(message);
                }
                Ok(Message::Close(frame)) => return Heard::End(End::closed(frame), None),
                // tungstenite answers pings.
                Ok(_) => {}
                Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => return Heard::Silence,
                Err(Error::Io(e)) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    let (failure, code) = self.failure(&e);
                    let reply = code.map(|code| CloseFrame {
                        code,
                        reason: "".into(),
                    });
                    return Heard::End(failure.into(), reply);
                }
            }
        }
        Heard::More
    }

    /// What `error` means, and the code that tells the server.
    fn failure(&self, error: &Error) -> (Failure, Option<CloseCode>) {
        let host = self.host;
        let protocol = |e: &dyn std::fmt::Display| {
            let message = format!("{host} broke the WebSocket protocol: {e}");
            Failure::new("EPROTO", message)
        };
        match error {
            Error::Io(e) => (lost(e, host), None),
            Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
                (lost(&ErrorKind::ConnectionReset.into(), host), None)
            }
            Error::Capacity(CapacityError::MessageTooLong { max_size, .. }) => {
                let message = format!("a message is larger than the limit of {max_size} bytes");
                (Failure::new("EFBIG", message), Some(CloseCode::Size))
            }
            Error::Utf8(_) => {
                let failure = protocol(&"a text message isn't valid UTF-8");
                (failure, Some(CloseCode::Invalid))
            }
            e => (protocol(e), Some(CloseCode::Protocol)),
        }
    }

    /// Says goodbye. The app has its end already, so this is only polite: if the
    /// socket is closed while data arrives, the server may never see our close.
    fn leave(mut self, reply: Option<CloseFrame>) {
        let until = Instant::now() + LEAVING;
        let mut result = match reply {
            Some(frame) => self.ws.close(Some(frame)),
            None => self.ws.flush(),
        };
        let mut said = false;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match blocked(result) {
                Ok(false) if !said => {
                    said = true;
                    self.ws.get_mut().shut();
                }
                Ok(_) => {}
                Err(_) => return,
            }
            // The server closes its side, or not.
            let mut quiet = false;
            for _ in 0..16 {
                match self.ws.get_mut().read(&mut buffer) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        quiet = true;
                        break;
                    }
                    Err(_) => return,
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            if quiet {
                self.io.sleep(Some(left));
            }
            result = if said { Ok(()) } else { self.ws.flush() };
        }
    }
}
