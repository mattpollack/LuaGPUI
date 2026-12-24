//! `gpui.http`: HTTP requests.
//!
//! ```text
//! gpui.http.request(url, opts?, cb?) -> handle    handle:cancel()
//!     opts: method, headers, body, timeout, redirects, max_bytes, path, on_data, on_progress
//! gpui.http.set_user_agent(name?)
//! ```
//!
//! It has the two forms of [`crate::yielding`]. Any status is a response; only
//! what prevents one is an error ([`Failure`]).
//!
//! The request runs on a thread ([`crate::http_client`]), which sends
//! [`Event`]s, plain Rust data, to a foreground task. The channel is short: if
//! Lua is slower than the network, the thread waits, so data doesn't pile up.
//! Dropping the task (the app quits) cancels the request.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

use futures::channel::mpsc;
use futures::future::{Either, select};
use futures::{SinkExt, StreamExt};
use gpui::App;
use gpui::http_client::HttpClient;
use mlua::{Function, Lua, Table, UserData, UserDataMethods, Value};
use ureq::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};

use crate::api::located;
use crate::element::rt_err;
use crate::fs::{error_value, io_error_value};
use crate::http_client::{
    self as client, Cancel, CancelOnDrop, Client, Failure, Proxies, REQUESTS, Request, Response,
};
use crate::runtime::Runtime;
use crate::text;
use crate::yielding::{Answer, Args, cancellable};

/// Limits a body that is kept in memory, unless `opts.max_bytes` says more.
pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);
const REDIRECTS: u32 = 10;
/// The time between two calls of `on_progress`.
const PROGRESS: Duration = Duration::from_millis(100);

/// Lua app data: the `User-Agent` of this runtime.
struct UserAgent(Arc<RwLock<String>>);

/// The metatable of `res.headers`: names in any case find a header.
struct HeadersMeta(Table);

fn user_agent(lua: &Lua) -> Arc<RwLock<String>> {
    let state = lua.app_data_ref::<UserAgent>();
    state.expect("luagpui http state missing").0.clone()
}

/// What `gpui.http.set_user_agent` set; empty: none is sent.
pub(crate) fn current_user_agent(lua: &Lua) -> String {
    let user_agent = user_agent(lua);
    let name = user_agent.read().unwrap_or_else(PoisonError::into_inner);
    name.clone()
}

impl Runtime {
    /// The HTTP client of `gpui.http`, for gpui: `gpui.ui.img` loads pictures
    /// from the web with the client of the app.
    /// [`Host::run`](crate::Host::run) sets this one. A host that uses
    /// [`Host::attach`](crate::Host::attach) can do it with
    /// `cx.set_http_client(rt.http_client())`, or use one of its own.
    pub fn http_client(&self) -> Arc<dyn HttpClient> {
        let user_agent = user_agent(&self.lua);
        Arc::new(Client { user_agent })
    }
}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

struct Work {
    request: Request,
    max_bytes: Option<u64>,
    /// Where to save the body.
    path: Option<PathBuf>,
    on_data: Option<Function>,
    on_progress: Option<Function>,
    cancel: Cancel,
}

pub(crate) fn number(args: &Args, what: &str, value: &Value) -> mlua::Result<f64> {
    let n = match value {
        Value::Integer(n) => *n as f64,
        Value::Number(n) => *n,
        _ => f64::NAN,
    };
    if n >= 0.0 && n.is_finite() {
        return Ok(n);
    }
    Err(args.expected(what, "a non-negative number", value))
}

pub(crate) fn function(args: &Args, what: &str, value: &Value) -> mlua::Result<Function> {
    let function = value.as_function().cloned();
    function.ok_or_else(|| args.expected(what, "a function", value))
}

pub(crate) fn parse_timeout(args: &Args, value: &Value) -> mlua::Result<Duration> {
    let ms = number(args, "opts.timeout", value)?;
    if ms < 1.0 {
        return Err(args.error("opts.timeout must be at least 1 (milliseconds)"));
    }
    Ok(Duration::from_millis(ms.min(1e12) as u64))
}

pub(crate) fn parse_headers(args: &Args, value: &Value) -> mlua::Result<HeaderMap> {
    let Value::Table(table) = value else {
        return Err(args.expected("opts.headers", "a table", value));
    };
    let mut headers = HeaderMap::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = &key else {
            return Err(args.expected("a name in opts.headers", "a string", &key));
        };
        let shown = key.to_string_lossy();
        let name = HeaderName::from_bytes(&key.as_bytes())
            .map_err(|_| args.error(format!("opts.headers: invalid name '{shown}'")))?;
        if [header::CONTENT_LENGTH, header::TRANSFER_ENCODING].contains(&name) {
            return Err(args.error(format!("opts.headers: '{shown}' is set by LuaGPUI")));
        }
        let what = format!("opts.headers['{shown}']");
        let mut add = |value: &Value| {
            let bytes = match value {
                Value::String(s) => s.as_bytes().to_vec(),
                Value::Integer(_) | Value::Number(_) => args.text(&what, value)?.into_bytes(),
                other => {
                    let expected = "a string, or a list of strings";
                    return Err(args.expected(&what, expected, other));
                }
            };
            let value = HeaderValue::from_bytes(&bytes)
                .map_err(|_| args.error(format!("{what} has a line break or control character")))?;
            headers.append(name.clone(), value);
            Ok(())
        };
        match &value {
            Value::Table(list) => {
                for value in list.sequence_values::<Value>() {
                    add(&value?)?;
                }
            }
            value => add(value)?,
        }
    }
    Ok(headers)
}

fn parse(args: &mut Args) -> mlua::Result<Work> {
    let url = match args.next() {
        Value::String(url) => url.to_string_lossy(),
        other => return Err(args.expected("url", "a string", &other)),
    };
    let url = client::parse_url(&url).map_err(|e| args.error(format!("url '{url}': {e}")))?;
    let mut method = None;
    let mut timeout = None;
    let mut max_bytes = None;
    let mut work = Work {
        request: Request {
            method: Method::GET,
            url,
            headers: HeaderMap::new(),
            body: None,
            timeout: None,
            redirects: REDIRECTS,
            user_agent: String::new(),
            proxies: Proxies::default(),
        },
        max_bytes: None,
        path: None,
        on_data: None,
        on_progress: None,
        cancel: Cancel::default(),
    };
    args.opts(|args, key, value| {
        match key {
            "method" => {
                let name = args.text("opts.method", value)?.to_ascii_uppercase();
                let invalid = |_| args.error(format!("opts.method: invalid method '{name}'"));
                method = Some(Method::from_bytes(name.as_bytes()).map_err(invalid)?);
            }
            "headers" => work.request.headers = parse_headers(args, value)?,
            "body" => {
                let Value::String(body) = value else {
                    return Err(args.expected("opts.body", "a string", value));
                };
                work.request.body = Some(body.as_bytes().to_vec());
            }
            "timeout" => timeout = Some(parse_timeout(args, value)?),
            "redirects" => work.request.redirects = number(args, "opts.redirects", value)? as u32,
            "max_bytes" => max_bytes = Some(number(args, "opts.max_bytes", value)? as u64),
            "path" => {
                let Value::String(path) = value else {
                    return Err(args.expected("opts.path", "a string", value));
                };
                work.path = Some(text::path(path));
            }
            "on_data" => work.on_data = Some(function(args, "opts.on_data", value)?),
            "on_progress" => work.on_progress = Some(function(args, "opts.on_progress", value)?),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if work.path.is_some() && work.on_data.is_some() {
        return Err(args.error("opts.path and opts.on_data can't be used together"));
    }
    let default = match work.request.body {
        Some(_) => Method::POST,
        None => Method::GET,
    };
    work.request.method = method.unwrap_or(default);
    // A large download takes as long as it takes.
    let streams = work.path.is_some() || work.on_data.is_some();
    work.request.timeout = timeout.or((!streams).then_some(TIMEOUT));
    work.max_bytes = max_bytes.or((!streams).then_some(MAX_BYTES));
    Ok(work)
}

// ---------------------------------------------------------------------------
// On the request's thread
// ---------------------------------------------------------------------------

/// What the thread sends.
enum Event {
    Data(Vec<u8>),
    /// Bytes so far, and of how many.
    Progress(u64, Option<u64>),
    Done(Result<Reply, Trouble>),
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    url: String,
    body: Content,
}

enum Content {
    Bytes(Vec<u8>),
    /// `on_data` had it.
    Sent,
    Saved(PathBuf),
}

enum Trouble {
    Http(Failure),
    /// The file of `opts.path` couldn't be written.
    File(PathBuf, std::io::Error),
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        Self::Http(failure)
    }
}

/// What the thread needs of [`Work`].
struct Job {
    request: Request,
    max_bytes: Option<u64>,
    path: Option<PathBuf>,
    streams: bool,
    progress: bool,
    cancel: Cancel,
    events: mpsc::Sender<Event>,
}

impl Job {
    /// Waits while Lua is busy. Fails if nobody listens any more.
    fn send(&mut self, event: Event) -> Result<(), Failure> {
        let sent = futures::executor::block_on(self.events.send(event));
        sent.map_err(|_| Failure::cancelled())
    }

    fn run(mut self) {
        let result = self.reply();
        let _ = self.send(Event::Done(result));
    }

    fn reply(&mut self) -> Result<Reply, Trouble> {
        let mut response = client::open(self.request.clone(), &self.cancel)?;
        // The page that comes with a 404 is not the file.
        let success = response.status.is_success();
        response.limit(self.max_bytes.or((!success).then_some(MAX_BYTES)))?;
        let body = match self.path.take() {
            Some(path) if success => {
                self.save(&mut response, &path)?;
                Content::Saved(path)
            }
            _ if self.streams && success => {
                self.read(&mut response, |job, bytes| {
                    job.send(Event::Data(bytes.to_vec())).map_err(Trouble::from)
                })?;
                Content::Sent
            }
            _ => {
                let mut all = Vec::new();
                self.read(&mut response, |_, bytes| {
                    all.extend_from_slice(bytes);
                    Ok(())
                })?;
                Content::Bytes(all)
            }
        };
        Ok(Reply {
            status: response.status,
            headers: response.headers,
            url: response.url.into(),
            body,
        })
    }

    /// Gives the body to `take`, piece by piece, and reports the progress.
    fn read(
        &mut self,
        response: &mut Response,
        mut take: impl FnMut(&mut Self, &[u8]) -> Result<(), Trouble>,
    ) -> Result<(), Trouble> {
        let mut reported: Option<Instant> = None;
        loop {
            let bytes = response.body.read()?;
            let end = bytes.is_empty();
            if !end {
                take(self, bytes)?;
            }
            // Always at the end, so that 100 % is reached.
            if self.progress && (end || reported.is_none_or(|t| t.elapsed() >= PROGRESS)) {
                reported = Some(Instant::now());
                self.send(Event::Progress(response.body.received(), response.total))?;
            }
            if end {
                return Ok(());
            }
        }
    }

    /// Writes the body next to `path`, and moves it there when it is complete:
    /// a failed download leaves what was there.
    fn save(&mut self, response: &mut Response, path: &Path) -> Result<(), Trouble> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let trouble = |e| Trouble::File(path.to_path_buf(), e);
        let Some(name) = path.file_name().filter(|_| !path.is_dir()) else {
            return Err(trouble(std::io::ErrorKind::IsADirectory.into()));
        };
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let mut part = std::ffi::OsString::from(".");
        part.push(name);
        part.push(format!(".{}-{n}.part", std::process::id()));
        let part = path.with_file_name(part);
        let mut file = std::fs::File::create_new(&part).map_err(trouble)?;
        let result = self
            .read(response, |_, bytes| file.write_all(bytes).map_err(trouble))
            .and_then(|()| std::fs::rename(&part, path).map_err(trouble));
        if result.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        result
    }
}

// ---------------------------------------------------------------------------
// On the main thread
// ---------------------------------------------------------------------------

/// What `gpui.http.request` returns.
struct Handle(Cancel);

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("cancel", |_, this, ()| {
            this.0.cancel();
            Ok(())
        });
    }
}

fn begin(
    rt: &Runtime,
    mut work: Work,
    cx: &mut App,
) -> impl Future<Output = mlua::Result<Answer>> + use<> {
    work.request.user_agent = current_user_agent(&rt.lua);
    work.request.proxies = Proxies::from_env();
    let (tx, mut events) = mpsc::channel(4);
    let job = Job {
        request: work.request,
        max_bytes: work.max_bytes,
        path: work.path,
        streams: work.on_data.is_some(),
        progress: work.on_progress.is_some(),
        cancel: work.cancel.clone(),
        events: tx,
    };
    let mut cancelled = work.cancel.cancelled();
    let guard = CancelOnDrop(work.cancel);
    REQUESTS.run(move || job.run());
    let rt = rt.clone();
    let cx = cx.to_async();
    async move {
        let _guard = guard;
        let call = |what, f: &Option<Function>, args: (Value, Option<u64>)| {
            if let Some(f) = f {
                cx.update(|cx| rt.call_async(what, f, args, cx));
            }
        };
        loop {
            // First whether it is cancelled: then nothing else is called.
            let event = match select(&mut cancelled, events.next()).await {
                Either::Left(_) => Event::Done(Err(Failure::cancelled().into())),
                Either::Right((event, _)) => event.unwrap_or_else(|| {
                    let message = "the request ended without a response";
                    Event::Done(Err(Failure::new("UNKNOWN", message).into()))
                }),
            };
            match event {
                Event::Data(bytes) => {
                    let bytes = Value::String(rt.lua.create_string(bytes)?);
                    call("gpui.http on_data", &work.on_data, (bytes, None));
                }
                Event::Progress(received, total) => {
                    let received = Value::Number(received as f64);
                    call(
                        "gpui.http on_progress",
                        &work.on_progress,
                        (received, total),
                    );
                }
                Event::Done(result) => return answer(&rt.lua, result),
            }
        }
    }
}

fn answer(lua: &Lua, result: Result<Reply, Trouble>) -> mlua::Result<Answer> {
    let err = match result {
        Ok(reply) => return Ok((None, response_value(lua, reply)?, Value::Nil)),
        Err(Trouble::Http(e)) => error_value(lua, e.code, &e.message, None)?,
        Err(Trouble::File(path, e)) => io_error_value(lua, &path, &e)?,
    };
    Ok((Some(err), Value::Nil, Value::Nil))
}

/// The headers of a response, as Lua gets them.
pub(crate) fn headers_value(lua: &Lua, map: &HeaderMap) -> mlua::Result<Table> {
    let headers = lua.create_table()?;
    for name in map.keys() {
        let mut all = Vec::new();
        for value in map.get_all(name) {
            if !all.is_empty() {
                // Cookies have commas in them.
                let cookie = *name == header::SET_COOKIE;
                all.extend(if cookie { &b"\n"[..] } else { b", " });
            }
            all.extend(value.as_bytes());
        }
        headers.raw_set(name.as_str(), lua.create_string(all)?)?;
    }
    if let Some(meta) = lua.app_data_ref::<HeadersMeta>() {
        headers.set_metatable(Some(meta.0.clone()))?;
    }
    Ok(headers)
}

fn response_value(lua: &Lua, reply: Reply) -> mlua::Result<Value> {
    let headers = headers_value(lua, &reply.headers)?;
    let t = lua.create_table()?;
    t.set("status", reply.status.as_u16())?;
    t.set("ok", reply.status.is_success())?;
    t.set("url", reply.url)?;
    t.set("headers", headers)?;
    match reply.body {
        Content::Bytes(bytes) => t.set("body", lua.create_string(bytes)?)?,
        Content::Sent => {}
        Content::Saved(path) => t.set("path", lua.create_string(crate::fs::to_bytes(&path))?)?,
    }
    Ok(Value::Table(t))
}

fn set_user_agent(lua: &Lua, name: Value) -> mlua::Result<()> {
    let name = match &name {
        Value::Nil => client::default_user_agent(),
        Value::String(name) => name.to_string_lossy(),
        other => {
            let got = other.type_name();
            let message = format!("gpui.http.set_user_agent: name must be a string, got {got}");
            return Err(rt_err(message));
        }
    };
    if HeaderValue::from_str(&name).is_err() {
        let message = "gpui.http.set_user_agent: name must be printable ASCII";
        return Err(rt_err(message.into()));
    }
    let user_agent = user_agent(lua);
    *user_agent.write().unwrap_or_else(PoisonError::into_inner) = name;
    Ok(())
}

/// Installs `gpui.http`. Needs `gpui.async` and `gpui.fs`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let user_agent = Arc::new(RwLock::new(client::default_user_agent()));
    lua.set_app_data(UserAgent(user_agent));
    let meta = lua.create_table()?;
    meta.set(
        "__index",
        lua.create_function(|lua, (headers, name): (Table, Value)| match name {
            Value::String(name) => {
                let name = lua.create_string(name.as_bytes().to_ascii_lowercase())?;
                headers.raw_get(name)
            }
            _ => Ok(Value::Nil),
        })?,
    )?;
    lua.set_app_data(HeadersMeta(meta));

    let http = lua.create_table()?;
    let handle = |lua: &Lua, work: &Work| {
        let handle = lua.create_userdata(Handle(work.cancel.clone()))?;
        Ok(Value::UserData(handle))
    };
    http.set(
        "request",
        cancellable(lua, gpui, "gpui.http.request", parse, handle, begin)?,
    )?;
    http.set(
        "set_user_agent",
        lua.create_function(|lua, name| set_user_agent(lua, name).map_err(|e| located(lua, e)))?,
    )?;
    gpui.set("http", http)
}
