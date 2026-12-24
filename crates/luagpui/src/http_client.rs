//! The HTTP client behind `gpui.http` ([`crate::http`]) and the web images of
//! `gpui.ui.img` ([`Client`], as gpui's own HTTP client). Plain Rust, no Lua.
//!
//! `ureq` speaks HTTP/1.1 and blocks, so every request runs on a thread of its
//! own ([`Threads`]) and sends what it gets through a channel. TLS is `rustls`;
//! the system decides which certificates are good (`rustls-platform-verifier`).
//!
//! **Redirects** are followed here, not by ureq: it can't send a body again,
//! and proxies are chosen per address. `Authorization` and `Cookie` aren't sent
//! to another origin.
//!
//! **Cancelling.** [`Cancel::cancel`] closes the socket of the request, which
//! wakes its thread. Looking up a name and connecting can't be interrupted:
//! that thread ends by itself later, and its result is ignored. So nobody may
//! wait for the thread.
//!
//! **Private.** No cookies are kept, connections aren't reused after a request,
//! and the only thing a request says about its sender is the `User-Agent`.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt, TryStreamExt};
use gpui::http_client::{self as gpui_http, AsyncBody, HttpClient, RedirectPolicy, Url};
use ureq::http::{self, HeaderMap, HeaderValue, Method, StatusCode, header};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Error, Proxy, Timeout};

/// Without another limit, how long the server may say nothing.
const IDLE: Duration = Duration::from_secs(30);
/// Bytes read at a time, at most.
const CHUNK: usize = 64 * 1024;

pub(crate) fn default_user_agent() -> String {
    concat!("luagpui/", env!("CARGO_PKG_VERSION")).into()
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// Threads
// ---------------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send>;

/// Runs jobs that block, each on its own thread, but only `max` at a time.
pub(crate) struct Threads {
    max: usize,
    /// How many run, and the jobs that wait for one of them to end.
    state: Mutex<(usize, VecDeque<Job>)>,
}

/// For the requests of `gpui.http`.
pub(crate) static REQUESTS: Threads = Threads::new(32);
/// For images, so that a page of them doesn't keep requests waiting.
static IMAGES: Threads = Threads::new(8);

impl Threads {
    const fn new(max: usize) -> Self {
        Self {
            max,
            state: Mutex::new((0, VecDeque::new())),
        }
    }

    /// If no thread can be started, the job is dropped, and so is its end of
    /// the channel.
    pub(crate) fn run(&'static self, job: impl FnOnce() + Send + 'static) {
        let mut state = lock(&self.state);
        if state.0 >= self.max {
            state.1.push_back(Box::new(job));
            return;
        }
        state.0 += 1;
        drop(state);
        let work = move || {
            let mut job: Job = Box::new(job);
            loop {
                // Whoever waits sees the channel close.
                let _ = catch_unwind(AssertUnwindSafe(job));
                let mut state = lock(&self.state);
                match state.1.pop_front() {
                    Some(next) => job = next,
                    None => {
                        state.0 -= 1;
                        return;
                    }
                }
            }
        };
        let thread = std::thread::Builder::new().name("luagpui-http".into());
        if thread.spawn(work).is_err() {
            lock(&self.state).0 -= 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Cancelling
// ---------------------------------------------------------------------------

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    /// Has the socket of the running request.
    agent: Option<Agent>,
    waiting: Option<oneshot::Sender<()>>,
}

/// Cancels one request, from any thread.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<Mutex<CancelState>>);

impl Cancel {
    pub(crate) fn cancel(&self) {
        let (agent, waiting) = {
            let mut state = lock(&self.0);
            state.cancelled = true;
            (state.agent.take(), state.waiting.take())
        };
        if let Some(agent) = agent {
            agent.shutdown();
        }
        if let Some(waiting) = waiting {
            let _ = waiting.send(());
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        lock(&self.0).cancelled
    }

    /// Ends when the request is cancelled. For one waiter.
    pub(crate) fn cancelled(&self) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        let mut state = lock(&self.0);
        if state.cancelled {
            let _ = tx.send(());
        } else {
            state.waiting = Some(tx);
        }
        rx
    }

    fn check(&self) -> Result<(), Failure> {
        if self.is_cancelled() {
            return Err(Failure::cancelled());
        }
        Ok(())
    }

    /// From now on, `agent` runs the request.
    fn watch(&self, agent: &Agent) -> Result<(), Failure> {
        let mut state = lock(&self.0);
        if state.cancelled {
            return Err(Failure::cancelled());
        }
        state.agent = Some(agent.clone());
        Ok(())
    }
}

/// Cancels the request when nobody waits for it any more.
pub(crate) struct CancelOnDrop(pub Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

// ---------------------------------------------------------------------------
// Failures
// ---------------------------------------------------------------------------

/// Why there is no response. An HTTP status is never one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

impl Failure {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code, message }
    }

    pub(crate) fn cancelled() -> Self {
        Self::new("ECANCELED", "the request was cancelled")
    }

    fn too_large(max: u64) -> Self {
        let message = format!("the response is larger than the limit of {max} bytes");
        Self::new("EFBIG", message)
    }

    /// `url` is what was asked, and `limit` the time it had.
    fn from_ureq(error: Error, url: &Url, limit: Option<Duration>) -> Self {
        let host = url.host_str().unwrap_or_default();
        match error {
            Error::Io(e) => Self::from_io(&e, host),
            Error::HostNotFound => Self::unknown_host(host),
            Error::Timeout(kind) => Self::timeout(kind, host, limit),
            Error::Rustls(e) => Self::tls(&e, host),
            Error::Tls(e) => Self::new("ETLS", format!("no secure connection to {host}: {e}")),
            Error::ConnectProxyFailed(e) => {
                Self::new("EPROXY", format!("the proxy didn't connect to {host}: {e}"))
            }
            Error::ConnectionFailed => {
                Self::new("ECONNREFUSED", format!("can't connect to {host}"))
            }
            Error::Decompress(_, e) => {
                Self::new("EPROTO", format!("the compressed response is broken: {e}"))
            }
            Error::LargeResponseHeader(..) => Self::new(
                "EPROTO",
                format!("the response headers of {host} are too large"),
            ),
            Error::Protocol(e) => {
                Self::new("EPROTO", format!("{host} sent no valid HTTP response: {e}"))
            }
            e => Self::new("UNKNOWN", format!("the request to {host} failed: {e}")),
        }
    }

    pub(crate) fn unknown_host(host: &str) -> Self {
        Self::new("ENOTFOUND", format!("unknown host: {host}"))
    }

    fn timeout(kind: Timeout, host: &str, limit: Option<Duration>) -> Self {
        let message = match (limit, kind) {
            (Some(limit), _) => format!("no complete response within {} ms", limit.as_millis()),
            (None, Timeout::Connect | Timeout::Resolve) => {
                format!("can't connect to {host} within {} s", IDLE.as_secs())
            }
            (None, _) => format!("{host} sent nothing for {} s", IDLE.as_secs()),
        };
        Self::new("ETIMEDOUT", message)
    }

    fn tls(error: &rustls::Error, host: &str) -> Self {
        Self::new("ETLS", format!("no secure connection to {host}: {error}"))
    }

    pub(crate) fn from_io(error: &io::Error, host: &str) -> Self {
        use io::ErrorKind::*;
        let tls = error.get_ref().and_then(|e| e.downcast_ref());
        if let Some(e) = tls {
            return Self::tls(e, host);
        }
        let (code, message) = match error.kind() {
            ConnectionRefused => ("ECONNREFUSED", format!("{host} refused the connection")),
            ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof | NotConnected => (
                "ECONNRESET",
                format!("{host} closed the connection before the response was complete"),
            ),
            HostUnreachable => ("EHOSTUNREACH", format!("{host} can't be reached")),
            NetworkUnreachable | NetworkDown | AddrNotAvailable => {
                ("ENETUNREACH", format!("no network connection to {host}"))
            }
            TimedOut | WouldBlock => ("ETIMEDOUT", format!("{host} didn't answer in time")),
            _ => {
                let message = error.to_string();
                // std has no kind for it; 11001 is Windows' WSAHOST_NOT_FOUND.
                if message.starts_with("failed to lookup address")
                    || error.raw_os_error() == Some(11001) && cfg!(windows)
                {
                    return Self::unknown_host(host);
                }
                (
                    "UNKNOWN",
                    format!("the request to {host} failed: {message}"),
                )
            }
        };
        Self::new(code, message)
    }
}

// ---------------------------------------------------------------------------
// Proxies
// ---------------------------------------------------------------------------

/// The proxy settings of the environment, as `curl` reads them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Proxies {
    pub http: Option<String>,
    pub https: Option<String>,
    pub no_proxy: String,
}

impl Proxies {
    pub(crate) fn from_env() -> Self {
        Self::read(|name| std::env::var(name).ok())
    }

    pub(crate) fn read(var: impl Fn(&str) -> Option<String>) -> Self {
        let first = |names: [&str; 2]| names.into_iter().find_map(&var).unwrap_or_default();
        // An empty variable means no proxy, also if there is an ALL_PROXY.
        let proxy = |names: [&str; 2]| {
            let own = names.into_iter().find_map(&var);
            let proxy = own.unwrap_or_else(|| first(["all_proxy", "ALL_PROXY"]));
            Some(proxy).filter(|proxy| !proxy.is_empty())
        };
        Self {
            http: proxy(["http_proxy", "HTTP_PROXY"]),
            https: proxy(["https_proxy", "HTTPS_PROXY"]),
            no_proxy: first(["no_proxy", "NO_PROXY"]),
        }
    }

    /// The proxy for `url`. This computer itself never needs one.
    pub(crate) fn choose(&self, url: &Url) -> Result<Option<Proxy>, Failure> {
        let proxy = match url.scheme() {
            "https" | "wss" => &self.https,
            _ => &self.http,
        };
        let (Some(proxy), Some(host)) = (proxy, url.host_str()) else {
            return Ok(None);
        };
        let loopback = match url.host() {
            Some(gpui_http::Host::Domain(name)) => {
                name == "localhost" || name.ends_with(".localhost")
            }
            Some(gpui_http::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(gpui_http::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if loopback || self.excludes(host, url.port_or_known_default()) {
            return Ok(None);
        }
        // Not the address itself: it may have a password.
        let invalid = |_| Failure::new("EPROXY", "the address of the proxy is invalid");
        Proxy::new(proxy).map(Some).map_err(invalid)
    }

    /// Whether `NO_PROXY` has the host, or a domain that it is in.
    fn excludes(&self, host: &str, port: Option<u16>) -> bool {
        let host = host.trim_matches(['[', ']']);
        self.no_proxy.split([',', ' ']).any(|entry| {
            let entry = entry.trim().to_ascii_lowercase();
            if entry == "*" {
                return true;
            }
            let (name, only) = match entry.rsplit_once(':') {
                // Not the end of an IPv6 address.
                Some((name, p)) if !name.contains(':') || name.ends_with(']') => {
                    (name, p.parse::<u16>().ok())
                }
                _ => (&entry[..], None),
            };
            let name = name.trim_start_matches("*.").trim_start_matches('.');
            let name = name.trim_matches(['[', ']']);
            let inside = |rest: &str| rest.is_empty() || rest.ends_with('.');
            !name.is_empty()
                && (only.is_none() || only == port)
                && host.strip_suffix(name).is_some_and(inside)
        })
    }
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
    /// For everything, the body included. Without it, only silence ends a
    /// request ([`IDLE`]).
    pub timeout: Option<Duration>,
    /// How many redirects to follow. 0: the redirect is the response.
    pub redirects: u32,
    /// Empty: none is sent.
    pub user_agent: String,
    pub proxies: Proxies,
}

/// A response whose body is still to be read.
pub(crate) struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// Where the last redirect led.
    pub url: Url,
    /// The size of the body, if the server said it.
    pub total: Option<u64>,
    pub body: Body,
}

impl Response {
    /// Limits the body to `max_bytes`, if there is one.
    pub(crate) fn limit(&mut self, max_bytes: Option<u64>) -> Result<(), Failure> {
        self.body.max_bytes = max_bytes;
        match (max_bytes, self.total) {
            (Some(max), Some(total)) if total > max => Err(Failure::too_large(max)),
            _ => Ok(()),
        }
    }
}

pub(crate) struct Body {
    reader: ureq::BodyReader<'static>,
    cancel: Cancel,
    buffer: Vec<u8>,
    received: u64,
    /// Of the decompressed body.
    max_bytes: Option<u64>,
    timeout: Option<Duration>,
    url: Url,
}

impl Body {
    pub(crate) fn received(&self) -> u64 {
        self.received
    }

    /// The next bytes, as soon as there are some; empty at the end.
    pub(crate) fn read(&mut self) -> Result<&[u8], Failure> {
        let result = self.reader.read(&mut self.buffer);
        // A closed socket may look like the end of the body.
        self.cancel.check()?;
        let n = result.map_err(|e| Failure::from_ureq(e.into(), &self.url, self.timeout))?;
        self.received += n as u64;
        match self.max_bytes {
            Some(max) if self.received > max => Err(Failure::too_large(max)),
            _ => Ok(&self.buffer[..n]),
        }
    }
}

/// The cryptography of all connections. Not the process's default provider: that
/// belongs to the host app.
pub(crate) fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn agent(request: &Request, left: Option<Duration>) -> Result<Agent, Failure> {
    let user_agent = match &request.user_agent[..] {
        "" => ureq::config::AutoHeaderValue::None,
        name => name.into(),
    };
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(crypto())
        .build();
    let idle = left.is_none().then_some(IDLE);
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(user_agent)
        .proxy(request.proxies.choose(&request.url)?)
        .tls_config(tls)
        .timeout_global(left)
        .timeout_resolve(idle)
        .timeout_connect(idle)
        .timeout_per_read(idle)
        .timeout_per_write(idle);
    Ok(config.build().into())
}

/// Sends the request, follows redirects, and returns when the headers of the
/// response are there. Blocks.
pub(crate) fn open(mut request: Request, cancel: &Cancel) -> Result<Response, Failure> {
    let deadline = request.timeout.map(|limit| Instant::now() + limit);
    let mut followed = 0;
    loop {
        cancel.check()?;
        let left = deadline.map(|end| end.saturating_duration_since(Instant::now()));
        let host = request.url.host_str().unwrap_or_default();
        if left.is_some_and(|left| left.is_zero()) {
            return Err(Failure::timeout(Timeout::Global, host, request.timeout));
        }
        let agent = agent(&request, left)?;
        cancel.watch(&agent)?;
        let response = send(&agent, &request);
        cancel.check()?;
        let response =
            response.map_err(|e| Failure::from_ureq(e, &request.url, request.timeout))?;
        let status = response.status();
        if request.redirects > 0
            && let Some(target) = redirect_target(&request.url, status, response.headers())?
        {
            if followed == request.redirects {
                let message = format!("more than {followed} redirects");
                return Err(Failure::new("EREDIRECT", message));
            }
            followed += 1;
            redirect(&mut request, status, target);
            continue;
        }
        let (parts, body) = response.into_parts();
        let total = body
            .content_length()
            .filter(|_| request.method != Method::HEAD);
        return Ok(Response {
            status,
            headers: parts.headers,
            url: anonymous(&request.url),
            total,
            body: Body {
                reader: body.into_reader(),
                cancel: cancel.clone(),
                buffer: vec![0; CHUNK],
                received: 0,
                max_bytes: None,
                timeout: request.timeout,
                url: request.url,
            },
        });
    }
}

/// The value of an `Authorization` header.
pub(crate) fn basic(user: &str, password: &str) -> String {
    let both = format!("{user}:{password}");
    let both = data_encoding::BASE64.encode(both.as_bytes());
    format!("Basic {both}")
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

/// What logs in with the name and password in `url`, if it has some.
pub(crate) fn credentials(url: &Url) -> Option<String> {
    let password = url.password();
    let any = !url.username().is_empty() || password.is_some();
    any.then(|| {
        basic(
            &decode(url.username()),
            &decode(password.unwrap_or_default()),
        )
    })
}

/// `url` without its name and password.
fn anonymous(url: &Url) -> Url {
    let mut url = url.clone();
    // These fail only for URLs that can't have them.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url
}

fn send(agent: &Agent, request: &Request) -> Result<http::Response<ureq::Body>, Error> {
    let mut builder = http::Request::builder()
        .method(request.method.clone())
        .uri(anonymous(&request.url).as_str());
    if let Some(headers) = builder.headers_mut() {
        headers.clone_from(&request.headers);
        // Not left to ureq, which sends a `%`-encoded password as it is written.
        if let Some(auth) = credentials(&request.url)
            && let Ok(auth) = HeaderValue::from_str(&auth)
        {
            headers.entry(header::AUTHORIZATION).or_insert(auth);
        }
    }
    let expects_body = [Method::POST, Method::PUT, Method::PATCH].contains(&request.method);
    match &request.body {
        Some(body) => agent.run(builder.body(&body[..])?),
        None if expects_body => agent.run(builder.body(&[][..])?),
        None => agent.run(builder.body(())?),
    }
}

/// Where the response sends us, if it is a redirect.
fn redirect_target(
    url: &Url,
    status: StatusCode,
    headers: &HeaderMap,
) -> Result<Option<Url>, Failure> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    let Some(location) = headers.get(header::LOCATION) else {
        return Ok(None);
    };
    let location = String::from_utf8_lossy(location.as_bytes());
    let target = url.join(&location).map_err(|e| e.to_string());
    let target = target.and_then(|url| check_url(url).map_err(str::to_string));
    target.map(Some).map_err(|e| {
        let message = format!("can't follow the redirect to '{location}': {e}");
        Failure::new("EREDIRECT", message)
    })
}

/// Makes `request` the one that follows a redirect.
fn redirect(request: &mut Request, status: StatusCode, target: Url) {
    let get = match status.as_u16() {
        303 => request.method != Method::HEAD,
        301 | 302 => request.method == Method::POST,
        _ => false,
    };
    if get {
        request.method = Method::GET;
        request.body = None;
        for name in [
            header::CONTENT_TYPE,
            header::CONTENT_ENCODING,
            header::CONTENT_LANGUAGE,
        ] {
            request.headers.remove(name);
        }
    }
    if target.origin() != request.url.origin() {
        // The next server is somebody else.
        for name in [header::AUTHORIZATION, header::COOKIE, header::HOST] {
            request.headers.remove(name);
        }
    }
    request.url = target;
}

/// Checks that we can ask for `url`, and drops the part that isn't sent.
fn check_url(url: Url) -> Result<Url, &'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https addresses work");
    }
    sendable(url)
}

fn sendable(mut url: Url) -> Result<Url, &'static str> {
    url.set_fragment(None);
    match url.as_str().parse::<http::Uri>() {
        Ok(_) => Ok(url),
        Err(_) => Err("not a valid address"),
    }
}

pub(crate) fn parse_url(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|e| e.to_string())?;
    check_url(parsed).map_err(str::to_string)
}

/// The same for the address of a WebSocket.
pub(crate) fn parse_ws_url(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|e| e.to_string())?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err("only ws and wss addresses work".into());
    }
    sendable(parsed).map_err(str::to_string)
}

// ---------------------------------------------------------------------------
// As gpui's client
// ---------------------------------------------------------------------------

/// The HTTP client that gpui loads images with.
pub(crate) struct Client {
    /// Lua can change it.
    pub user_agent: Arc<RwLock<String>>,
}

impl HttpClient for Client {
    /// The trait wants a reference, but Lua can change ours. gpui itself never
    /// asks.
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    /// The proxies depend on the address.
    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: gpui_http::Request<AsyncBody>,
    ) -> BoxFuture<'static, gpui::Result<gpui_http::Response<AsyncBody>>> {
        let user_agent = self.user_agent.read();
        let user_agent = user_agent.unwrap_or_else(PoisonError::into_inner).clone();
        Box::pin(async move {
            let request = convert(request, user_agent).await?;
            let cancel = Cancel::default();
            // Dropping this future, or later the body, cancels the request.
            let guard = CancelOnDrop(cancel.clone());
            let (tx, rx) = oneshot::channel();
            IMAGES.run(move || serve(request, &cancel, tx));
            let gone = |_| Failure::new("UNKNOWN", "the request ended without a response");
            let response = rx.await.map_err(gone)??;
            let (parts, chunks) = response.into_parts();
            let body = chunks.map(move |chunk| {
                let _guard = &guard;
                chunk
            });
            let body = AsyncBody::from_reader(body.into_async_read());
            Ok(gpui_http::Response::from_parts(parts, body))
        })
    }
}

type Chunks = mpsc::Receiver<io::Result<Vec<u8>>>;

async fn convert(
    request: gpui_http::Request<AsyncBody>,
    user_agent: String,
) -> gpui::Result<Request> {
    let (parts, mut body) = request.into_parts();
    let url = parse_url(&parts.uri.to_string()).map_err(|e| Failure::new("EINVAL", e))?;
    let body = match &body.0 {
        gpui_http::Inner::Empty => None,
        _ => {
            let mut bytes = Vec::new();
            futures::AsyncReadExt::read_to_end(&mut body, &mut bytes).await?;
            Some(bytes)
        }
    };
    let timeout = parts.extensions.get::<gpui_http::RequestTimeout>();
    Ok(Request {
        method: parts.method,
        url,
        headers: parts.headers,
        body,
        timeout: timeout.map(|timeout| timeout.0),
        redirects: match parts.extensions.get::<RedirectPolicy>() {
            None | Some(RedirectPolicy::NoFollow) => 0,
            Some(RedirectPolicy::FollowLimit(n)) => *n,
            Some(RedirectPolicy::FollowAll) => 20,
        },
        user_agent,
        proxies: Proxies::from_env(),
    })
}

/// Runs the request on this thread, until the body is read or not wanted.
fn serve(
    request: Request,
    cancel: &Cancel,
    reply: oneshot::Sender<Result<gpui_http::Response<Chunks>, Failure>>,
) {
    let mut response = match open(request, cancel) {
        Ok(response) => response,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let (mut tx, rx) = mpsc::channel(4);
    let mut head = gpui_http::Response::new(rx);
    *head.status_mut() = response.status;
    *head.headers_mut() = std::mem::take(&mut response.headers);
    if reply.send(Ok(head)).is_err() {
        return;
    }
    loop {
        let chunk = match response.body.read() {
            Ok([]) => return,
            Ok(bytes) => Ok(bytes.to_vec()),
            Err(e) => Err(io::Error::other(e)),
        };
        let failed = chunk.is_err();
        if futures::executor::block_on(tx.send(chunk)).is_err() || failed {
            return;
        }
    }
}
