//! `gpui.ws`: WebSocket connections.
//!
//! ```text
//! gpui.ws.connect(url, opts?) -> ws    opts: headers, protocols, timeout, max_bytes,
//!                                            on_open, on_message, on_close, on_error
//! ws:send(data, opts?) -> true | nil, err    ws:receive() -> data, kind | nil, err
//! ws:close(code?, reason?)    ws:state()    ws:buffered()
//! ```
//!
//! With a callback, `connect` returns at once; without one it yields until the
//! connection is open (`ws.lua`).
//!
//! The network is on a thread of the connection ([`crate::ws_client`]). Here, a
//! foreground task in [`crate::async_api::AsyncState`] listens to the
//! connection's [`Link`] and calls Lua. Dropping the task (the app quits) closes
//! the connection.
//!
//! **Order.** `on_open`, then `on_message` per message, then exactly one of
//! `on_close` and `on_error`, always, unless the app quits. After `ws:close()` it
//! is `on_close`, whatever happens, and no message comes before it.
//!
//! **Batches.** All messages that wait are delivered in one go, with at most one
//! re-render, but for no longer than [`SLICE`]: then the window gets its turn.
//! `ws:receive()` keeps to the same time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::Poll;
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp};
use mlua::{Function, IntoLuaMulti, Lua, MultiValue, Table, UserData, UserDataMethods, Value};
use tungstenite::Message;
use ureq::http::{HeaderMap, HeaderName, HeaderValue, header};

use crate::api::push;
use crate::async_api::{self, located_user};
use crate::element::rt_err;
use crate::fs::error_value;
use crate::http::{self, function, number, parse_headers, parse_timeout};
use crate::http_client::{Proxies, parse_ws_url};
use crate::runtime::{Command, Runtime, report_error};
use crate::ws_client::{self as client, End, Link, OUTBOX, Refused, Request};
use crate::yielding::Args;

/// Chunk name of `ws.lua`; error locations skip its frames.
pub(crate) const WS_CHUNK: &str = "gpui.ws";

/// How long messages are handled before the window gets a turn.
const SLICE: Duration = Duration::from_millis(8);

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Callbacks {
    on_open: Option<Function>,
    on_message: Option<Function>,
    on_close: Option<Function>,
    on_error: Option<Function>,
}

struct Work {
    request: Request,
    callbacks: Callbacks,
}

/// Whether LuaGPUI itself sends the header.
fn is_ours(name: &HeaderName) -> bool {
    [header::CONNECTION, header::UPGRADE].contains(name)
        || name.as_str().starts_with("sec-websocket-")
}

fn parse_protocols(args: &Args, value: &Value) -> mlua::Result<Option<HeaderValue>> {
    let what = "opts.protocols";
    let Value::Table(list) = value else {
        return Err(args.expected(what, "a list of strings", value));
    };
    let mut names = Vec::new();
    for name in list.sequence_values::<Value>() {
        let name = name?;
        let Value::String(name) = &name else {
            return Err(args.expected(what, "a list of strings", &name));
        };
        // The same characters as in the name of a header.
        if HeaderName::from_bytes(&name.as_bytes()).is_err() {
            let name = name.to_string_lossy();
            return Err(args.error(format!("{what}: invalid name '{name}'")));
        }
        names.push(name.to_string_lossy());
    }
    if names.is_empty() {
        return Ok(None);
    }
    let value = HeaderValue::from_str(&names.join(", "));
    value.map(Some).map_err(|e| args.error(e))
}

fn parse(args: &mut Args) -> mlua::Result<Work> {
    let url = match args.next() {
        Value::String(url) => url.to_string_lossy(),
        other => return Err(args.expected("url", "a string", &other)),
    };
    let url = parse_ws_url(&url).map_err(|e| args.error(format!("url '{url}': {e}")))?;
    let mut protocols = None;
    let mut callbacks = Callbacks::default();
    let mut request = Request {
        url,
        headers: HeaderMap::new(),
        timeout: http::TIMEOUT,
        max_bytes: http::MAX_BYTES as usize,
        proxies: Proxies::default(),
        #[cfg(test)]
        tls: None,
    };
    args.opts(|args, key, value| {
        let callback = || function(args, &format!("opts.{key}"), value).map(Some);
        match key {
            "headers" => {
                request.headers = parse_headers(args, value)?;
                if let Some(name) = request.headers.keys().find(|name| is_ours(name)) {
                    let hint = match *name == header::SEC_WEBSOCKET_PROTOCOL {
                        true => "; use opts.protocols",
                        false => "",
                    };
                    let message = format!("opts.headers: '{name}' is set by LuaGPUI{hint}");
                    return Err(args.error(message));
                }
            }
            "protocols" => protocols = parse_protocols(args, value)?,
            "timeout" => request.timeout = parse_timeout(args, value)?,
            "max_bytes" => request.max_bytes = number(args, "opts.max_bytes", value)? as usize,
            "on_open" => callbacks.on_open = callback()?,
            "on_message" => callbacks.on_message = callback()?,
            "on_close" => callbacks.on_close = callback()?,
            "on_error" => callbacks.on_error = callback()?,
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    args.end()?;
    if let Some(protocols) = protocols {
        let name = header::SEC_WEBSOCKET_PROTOCOL;
        request.headers.insert(name, protocols);
    }
    Ok(Work { request, callbacks })
}

/// The arguments of `ws:close`.
fn parse_close(args: &mut Args) -> mlua::Result<(u16, String)> {
    let code = match args.next() {
        Value::Nil => 1000,
        value => {
            let code = number(args, "code", &value)?;
            // Those that may be sent (RFC 6455, 7.4).
            let allowed = matches!(code as u32, 1000..=1003 | 1007..=1014 | 3000..=4999);
            if code.fract() != 0.0 || !allowed {
                let message = format!(
                    "code {code} can't be sent; use 1000, or one of your own from 4000 to 4999"
                );
                return Err(args.error(message));
            }
            code as u16
        }
    };
    let reason = match args.next() {
        Value::Nil => String::new(),
        value => args.text("reason", &value)?,
    };
    if reason.len() > 123 {
        let message = format!("the reason has {} bytes, but only 123 fit", reason.len());
        return Err(args.error(message));
    }
    args.end()?;
    Ok((code, reason))
}

fn parse_send(args: &mut Args) -> mlua::Result<Message> {
    let data = match args.next() {
        Value::String(data) => data,
        other => return Err(args.expected("data", "a string", &other)),
    };
    let mut binary = false;
    args.opts(|args, key, value| {
        if key == "binary" {
            binary = args.boolean("opts.binary", value)?;
        }
        Ok(key == "binary")
    })?;
    args.end()?;
    Ok(match binary {
        true => Message::binary(data.as_bytes().to_vec()),
        false => Message::text(data.to_string_lossy()),
    })
}

// ---------------------------------------------------------------------------
// The connection in Lua's hands
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Open,
    Closed,
}

/// The main thread's part of a connection.
struct Conn {
    link: Link,
    phase: Cell<Phase>,
    has_on_message: bool,
    /// The coroutines in `ws:receive()`.
    waiters: RefCell<Vec<(u64, Function)>>,
    last_waiter: Cell<u64>,
    /// When `ws:receive()` was last allowed to go on.
    turn: Cell<Instant>,
    /// What `ws:receive()` returns after the end.
    ended: RefCell<Option<Table>>,
}

/// What `ws.lua` has.
struct Handle(Rc<Conn>);

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("send", |lua, this, values: MultiValue| {
            let name = "gpui.ws: send";
            let message = parse_send(&mut Args { name, values });
            let message = message.map_err(|e| located_user(lua, e))?;
            this.0.send(lua, message)
        });
        methods.add_method("close", |lua, this, values: MultiValue| {
            let name = "gpui.ws: close";
            let parsed = parse_close(&mut Args { name, values });
            let (code, reason) = parsed.map_err(|e| located_user(lua, e))?;
            this.0.link.close(code, &reason);
            Ok(())
        });
        methods.add_method("state", |_, this, ()| {
            Ok(match this.0.phase.get() {
                Phase::Closed => "closed",
                _ if this.0.link.is_closing() => "closing",
                Phase::Connecting => "connecting",
                Phase::Open => "open",
            })
        });
        methods.add_method("buffered", |_, this, ()| Ok(this.0.link.buffered()));
        methods.add_method("has_on_message", |_, this, ()| Ok(this.0.has_on_message));
        methods.add_method("pop", |lua, this, ()| this.0.pop(lua));
        methods.add_method("wait", |_, this, resume: Function| {
            let id = this.0.last_waiter.get() + 1;
            this.0.last_waiter.set(id);
            this.0.waiters.borrow_mut().push((id, resume));
            this.0.link.nudge();
            Ok(id)
        });
        methods.add_method("unwait", |_, this, id: u64| {
            this.0
                .waiters
                .borrow_mut()
                .retain(|(other, _)| *other != id);
            Ok(())
        });
    }
}

/// The arguments of `on_message`, and what `ws:receive()` returns.
fn message_values(lua: &Lua, message: &Message) -> mlua::Result<(Value, &'static str)> {
    let (bytes, kind) = match message {
        Message::Text(text) => (text.as_bytes(), "text"),
        Message::Binary(bytes) => (&bytes[..], "binary"),
        _ => (&[][..], "binary"),
    };
    Ok((Value::String(lua.create_string(bytes)?), kind))
}

impl Conn {
    fn send(&self, lua: &Lua, message: Message) -> mlua::Result<(Option<bool>, Option<Table>)> {
        let refused = match self.phase.get() {
            Phase::Connecting => Err("the connection isn't open yet"),
            Phase::Closed => Err("the connection is closed"),
            Phase::Open => Ok(()),
        };
        let (code, message) = match refused.map(|()| self.link.send(message)) {
            Ok(Ok(())) => return Ok((Some(true), None)),
            Err(why) => ("ENOTCONN", why.to_string()),
            Ok(Err(Refused::Closed)) => ("ENOTCONN", "the connection is closed".into()),
            Ok(Err(Refused::Full(waiting))) => {
                let message = format!("{waiting} bytes wait to be sent already; try again later");
                ("EAGAIN", message)
            }
            Ok(Err(Refused::TooLarge)) => {
                let message = format!("the message is larger than the limit of {OUTBOX} bytes");
                ("EFBIG", message)
            }
        };
        Ok((None, Some(error_value(lua, code, &message, None)?)))
    }

    /// For `ws:receive()`: a message, false if it has to wait, or nil and why
    /// there will be none.
    fn pop(&self, lua: &Lua) -> mlua::Result<MultiValue> {
        let ended = self.phase.get() == Phase::Closed;
        // A loop that receives must not keep the window waiting.
        if !ended && self.turn.get().elapsed() >= SLICE {
            return false.into_lua_multi(lua);
        }
        match self.link.pop() {
            Some(message) => message_values(lua, &message)?.into_lua_multi(lua),
            None if ended => (Value::Nil, self.ended.borrow().clone()).into_lua_multi(lua),
            None => false.into_lua_multi(lua),
        }
    }
}

// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// Closes the connection when nobody listens any more.
struct LeaveOnDrop(Link);

impl Drop for LeaveOnDrop {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// What the task has to do next.
enum Next {
    Open(client::Opened),
    /// Call `on_message`.
    Deliver,
    /// Resume `ws:receive()`.
    Resume,
    End(End),
}

struct Task {
    rt: Runtime,
    conn: Rc<Conn>,
    callbacks: Callbacks,
    /// The Lua object.
    ws: Table,
}

impl Task {
    async fn next(&self) -> Next {
        std::future::poll_fn(|cx| {
            let conn = &self.conn;
            // First, so that nothing is missed.
            conn.link.listen(cx.waker());
            let news = conn.link.news();
            if conn.phase.get() == Phase::Connecting {
                if news.closing {
                    return Poll::Ready(Next::End(End::no_close()));
                }
                if let Some(opened) = news.opened {
                    return Poll::Ready(Next::Open(opened));
                }
            } else if news.messages {
                if conn.has_on_message {
                    return Poll::Ready(Next::Deliver);
                }
                if !conn.waiters.borrow().is_empty() {
                    return Poll::Ready(Next::Resume);
                }
            }
            match news.ended.then(|| conn.link.take_end()).flatten() {
                Some(end) => Poll::Ready(Next::End(end)),
                None => Poll::Pending,
            }
        })
        .await
    }

    async fn run(self, cx: &AsyncApp) {
        loop {
            match self.next().await {
                Next::Open(opened) => cx.update(|cx| self.open(&opened, cx)),
                Next::Deliver => cx.update(|cx| self.deliver(cx)),
                Next::Resume => cx.update(|cx| self.resume(cx)),
                Next::End(end) => return cx.update(|cx| self.end(end, cx)),
            }
            // Whatever else the main thread has to do comes first.
            let mut waited = false;
            std::future::poll_fn(|cx| {
                if std::mem::replace(&mut waited, true) {
                    return Poll::Ready(());
                }
                cx.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
        }
    }

    fn open(&self, opened: &client::Opened, cx: &mut App) {
        self.conn.phase.set(Phase::Open);
        self.conn.turn.set(Instant::now());
        let info = || {
            let lua = &self.rt.lua;
            let headers = http::headers_value(lua, &opened.headers)?;
            let info = lua.create_table()?;
            for table in [&self.ws, &info] {
                table.raw_set("protocol", opened.protocol.as_deref())?;
                table.raw_set("headers", &headers)?;
            }
            Ok(info)
        };
        self.call("gpui.ws on_open", &self.callbacks.on_open, info(), cx);
    }

    fn call(
        &self,
        what: &str,
        callback: &Option<Function>,
        args: mlua::Result<impl IntoLuaMulti>,
        cx: &mut App,
    ) {
        match (args, callback) {
            (Ok(args), Some(f)) => self.rt.call_async(what, f, args, cx),
            (Ok(_), None) => {}
            (Err(e), _) => report_error(what, &e),
        }
    }

    /// Like [`Runtime::call_async`] for each message, but with one re-render.
    fn deliver(&self, cx: &mut App) {
        let Some(on_message) = &self.callbacks.on_message else {
            return;
        };
        let start = Instant::now();
        let mut render = false;
        // `ws:close()` in a callback drops the others.
        while let Some(message) = self.conn.link.pop() {
            let args = message_values(&self.rt.lua, &message);
            let result = args.and_then(|args| on_message.call(args));
            render |= self
                .rt
                .wants_render(&|| "gpui.ws on_message".into(), result);
            if start.elapsed() >= SLICE {
                break;
            }
        }
        self.finish(render, cx);
    }

    fn finish(&self, render: bool, cx: &mut App) {
        if render {
            self.rt.notify_all(cx);
        }
        self.rt.flush(cx);
    }

    /// Resumes the coroutines in `ws:receive()`, which look for a message.
    fn resume(&self, cx: &mut App) {
        let mut render = false;
        let waiters = self.conn.waiters.take();
        self.conn.turn.set(Instant::now());
        for (_, resume) in waiters {
            let result = resume.call(());
            render |= self.rt.wants_render(&|| "gpui.ws receive".into(), result);
        }
        self.finish(render, cx);
    }

    fn end(&self, end: End, cx: &mut App) {
        let conn = &self.conn;
        conn.phase.set(Phase::Closed);
        // Who closed the connection doesn't want to hear of errors.
        let end = match end {
            End::Failed(..) if conn.link.is_closing() => End::no_close(),
            end => end,
        };
        let lua = &self.rt.lua;
        let callbacks = &self.callbacks;
        match end {
            End::Closed { code, reason } => {
                let mut message = format!("the connection was closed with code {code}");
                if !reason.is_empty() {
                    message.push_str(&format!(": {reason}"));
                }
                let err = error_value(lua, "ECLOSED", &message, None).and_then(|err| {
                    err.set("close_code", code)?;
                    err.set("reason", &*reason)?;
                    Ok(err)
                });
                *conn.ended.borrow_mut() = err.ok();
                let args = Ok((code, reason));
                self.call("gpui.ws on_close", &callbacks.on_close, args, cx);
            }
            End::Failed(failure, status) => {
                let err = error_value(lua, failure.code, &failure.message, None);
                let err = err.and_then(|err| err.set("status", status).map(|()| err));
                *conn.ended.borrow_mut() = err.as_ref().ok().cloned();
                if callbacks.on_error.is_none() && conn.has_on_message {
                    // Nobody else says it.
                    report_error("gpui.ws (no on_error)", &rt_err(failure.message));
                }
                self.call("gpui.ws on_error", &callbacks.on_error, err, cx);
            }
        }
        self.resume(cx);
    }
}

fn begin(rt: Runtime, mut work: Work, conn: Rc<Conn>, ws: Table, cx: &mut App) {
    async_api::ensure_quit_hook(&rt, cx);
    let guard = LeaveOnDrop(conn.link.clone());
    // Otherwise it was closed before it began.
    if !conn.link.is_closing() {
        let user_agent = http::current_user_agent(&rt.lua);
        let headers = &mut work.request.headers;
        if !user_agent.is_empty()
            && !headers.contains_key(header::USER_AGENT)
            && let Ok(user_agent) = HeaderValue::from_str(&user_agent)
        {
            headers.insert(header::USER_AGENT, user_agent);
        }
        work.request.proxies = Proxies::from_env();
        client::start(work.request, conn.link.clone());
    }
    let lua = rt.lua.clone();
    let id = async_api::alloc_id(&lua);
    let task = Task {
        rt,
        conn,
        callbacks: work.callbacks,
        ws,
    };
    let running = cx.spawn(async move |cx| {
        let _guard = guard;
        let lua = task.rt.lua.clone();
        task.run(cx).await;
        // Removing our own task is fine: we return now.
        async_api::cancel_task(&lua, id);
    });
    async_api::insert_task(&lua, id, running);
}

/// `start(url, opts, ws, internal)`, see `ws.lua`.
fn start(
    lua: &Lua,
    (url, opts, ws, internal): (Value, Value, Table, Option<Table>),
) -> mlua::Result<Handle> {
    let mut args = Args {
        name: "gpui.ws.connect",
        values: MultiValue::from_iter([url, opts]),
    };
    let mut work = parse(&mut args).map_err(|e| located_user(lua, e))?;
    if let Some(internal) = internal {
        work.callbacks.on_open = internal.get("on_open")?;
        work.callbacks.on_error = internal.get("on_error")?;
    }
    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    let conn = Rc::new(Conn {
        link: Link::default(),
        phase: Cell::new(Phase::Connecting),
        has_on_message: work.callbacks.on_message.is_some(),
        waiters: RefCell::default(),
        last_waiter: Cell::new(0),
        turn: Cell::new(Instant::now()),
        ended: RefCell::default(),
    });
    let handle = Handle(conn.clone());
    let begin = move |cx: &mut App| begin(rt, work, conn, ws, cx);
    push(lua, Command::App(Box::new(begin)));
    Ok(handle)
}

/// Installs `gpui.ws`. `scope` comes from [`async_api::install`]. Returns
/// `connect_in(scope, url, opts)`, see `ws.lua`.
pub(crate) fn install(lua: &Lua, gpui: &Table, scope: Function) -> mlua::Result<Function> {
    let start = lua.create_function(start)?;
    let (ws, connect_in): (Table, Function) = lua
        .load(include_str!("ws.lua"))
        .set_name(format!("={WS_CHUNK}"))
        .call((gpui.get::<Table>("async")?, scope, start))?;
    gpui.set("ws", ws)?;
    Ok(connect_in)
}
