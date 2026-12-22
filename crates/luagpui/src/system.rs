//! `gpui.system(cmd, opts?, on_exit?)`: runs a process, like Neovim's
//! `vim.system`.
//!
//! Crossing threads: the process is spawned on the main thread (so a missing
//! program is an error at the call). Then std threads read its stdout and
//! stderr and wait for it to exit. They send only plain Rust data ([`Event`]:
//! byte chunks and the exit status) through a channel. A gpui foreground task
//! receives the events and, on the main thread, calls the Lua callbacks
//! through [`Runtime::call_async`] (which re-renders and flushes). No Lua
//! value ever leaves the main thread.
//!
//! The waiter thread joins the readers before it reports the exit, so all the
//! output reaches Lua before `on_exit`. It polls `try_wait` (with backoff)
//! rather than blocking in `wait`, so `kill` can lock the shared `Child`.

use std::io::ErrorKind;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::App;
use mlua::{Function, Lua, Table, UserData, UserDataMethods, Value};

use crate::api::push;
use crate::async_api::{self, SystemObjCtor, located_user};
use crate::element::rt_err;
use crate::runtime::{Command, Runtime};

pub(crate) fn create(lua: &Lua) -> mlua::Result<Function> {
    lua.create_function(
        |lua, (cmd, opts, on_exit): (Value, Option<Table>, Option<Function>)| {
            system(lua, cmd, opts, on_exit).map_err(|e| located_user(lua, e))
        },
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Stdout,
    Stderr,
}

/// What crosses from the process threads to the main thread.
enum Event {
    Data(Stream, Vec<u8>),
    /// End of a stream, with the read error if there was one.
    Eof(Stream, Option<String>),
    Exit {
        code: i32,
        signal: i32,
    },
    WaitFailed(String),
}

/// Where a stream's output goes.
enum Sink {
    Discard,
    Collect(Vec<u8>),
    Callback(Function),
}

impl Sink {
    fn from_lua(name: &str, value: Value) -> mlua::Result<Self> {
        match value {
            Value::Nil | Value::Boolean(true) => Ok(Sink::Collect(Vec::new())),
            Value::Boolean(false) => Ok(Sink::Discard),
            Value::Function(f) => Ok(Sink::Callback(f)),
            other => Err(rt_err(format!(
                "gpui.system: opts.{name} must be a boolean or a function, got {}",
                other.type_name()
            ))),
        }
    }

    fn stdio(&self) -> Stdio {
        match self {
            Sink::Discard => Stdio::null(),
            _ => Stdio::piped(),
        }
    }
}

struct Opts {
    cwd: Option<PathBuf>,
    env: Vec<(String, String)>,
    clear_env: bool,
    text: bool,
    stdin: Option<Vec<u8>>,
    stdout: Sink,
    stderr: Sink,
    timeout: Option<u64>,
    /// `opts.on_error`: gets a start failure as a table instead of a throw.
    on_error: Option<Function>,
}

/// Why a process could not be started. Becomes the `{code, message, cmd, cwd}`
/// table of `on_error`, or the text of the error thrown at the call.
struct StartError {
    code: &'static str,
    message: String,
}

fn check_cwd(cwd: &Path) -> Result<(), StartError> {
    let fail = |code, what: &str| StartError {
        code,
        message: format!("{what}: {}", cwd.display()),
    };
    match std::fs::metadata(cwd) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(fail("ENOTDIR", "cwd is not a directory")),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(fail("ENOENT", "cwd does not exist")),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            Err(fail("EACCES", "cwd: permission denied"))
        }
        Err(e) => Err(fail("EUNKNOWN", &format!("cwd: {e}"))),
    }
}

fn spawn_error(program: &str, e: &std::io::Error) -> StartError {
    let (code, message) = match e.kind() {
        ErrorKind::NotFound => ("ENOENT", format!("program not found: '{program}'")),
        ErrorKind::PermissionDenied => (
            "EACCES",
            format!("permission denied (not executable?): '{program}'"),
        ),
        _ => ("EUNKNOWN", format!("cannot run '{program}': {e}")),
    };
    StartError { code, message }
}

fn error_table(
    lua: &Lua,
    e: &StartError,
    argv: &[String],
    cwd: Option<&Path>,
) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("code", e.code)?;
    t.set("message", e.message.as_str())?;
    t.set(
        "cmd",
        lua.create_sequence_from(argv.iter().map(String::as_str))?,
    )?;
    t.set("cwd", cwd.map(|c| c.display().to_string()))?;
    Ok(t)
}

/// What `gpui.system` returns when the start failed and `on_error` took the
/// error: a dead process. `wait` returns `nil, err`.
fn failed_obj(lua: &Lua, err: Table) -> mlua::Result<Table> {
    let obj = lua.create_table()?;
    obj.set(
        "kill",
        lua.create_function(|_, _: mlua::MultiValue| Ok(()))?,
    )?;
    obj.set(
        "wait",
        lua.create_function(move |_, _: mlua::MultiValue| Ok((Value::Nil, err.clone())))?,
    )?;
    Ok(obj)
}

fn parse_opts(lua: &Lua, opts: Option<Table>) -> mlua::Result<Opts> {
    let mut o = Opts {
        cwd: None,
        env: Vec::new(),
        clear_env: false,
        text: false,
        stdin: None,
        stdout: Sink::Collect(Vec::new()),
        stderr: Sink::Collect(Vec::new()),
        timeout: None,
        on_error: None,
    };
    let Some(opts) = opts else { return Ok(o) };
    for pair in opts.pairs::<String, Value>() {
        let (key, value) = pair?;
        match key.as_str() {
            "cwd" => o.cwd = Some(PathBuf::from(lua.unpack::<String>(value)?)),
            "env" => {
                let env: Table = lua.unpack(value)?;
                for pair in env.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    let v = match v {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Integer(i) => i.to_string(),
                        Value::Number(n) => n.to_string(),
                        other => {
                            return Err(rt_err(format!(
                                "gpui.system: opts.env.{k} must be a string or number, got {}",
                                other.type_name()
                            )));
                        }
                    };
                    o.env.push((k, v));
                }
            }
            "clear_env" => o.clear_env = lua.unpack(value)?,
            "text" => o.text = lua.unpack(value)?,
            "stdin" => {
                let s: mlua::LuaString = lua
                    .unpack(value)
                    .map_err(|_| rt_err("gpui.system: opts.stdin must be a string".into()))?;
                o.stdin = Some(s.as_bytes().to_vec());
            }
            "stdout" => o.stdout = Sink::from_lua("stdout", value)?,
            "stderr" => o.stderr = Sink::from_lua("stderr", value)?,
            "timeout" => o.timeout = Some(lua.unpack(value)?),
            "on_error" => {
                o.on_error =
                    Some(lua.unpack(value).map_err(|_| {
                        rt_err("gpui.system: opts.on_error must be a function".into())
                    })?)
            }
            other => return Err(rt_err(format!("gpui.system: unknown option '{other}'"))),
        }
    }
    Ok(o)
}

fn parse_cmd(cmd: Value) -> mlua::Result<Vec<String>> {
    let err = || rt_err("gpui.system: cmd must be a non-empty list of strings".into());
    let Value::Table(t) = cmd else {
        return Err(err());
    };
    let argv = t
        .sequence_values::<String>()
        .collect::<mlua::Result<Vec<_>>>()
        .map_err(|_| err())?;
    if argv.is_empty() {
        return Err(err());
    }
    Ok(argv)
}

/// The Rust process handle inside a `gpui.system` object.
struct ProcessHandle(Arc<Mutex<Child>>);

impl UserData for ProcessHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("kill", |_, this, ()| {
            // Ok after the process exited: std doesn't signal a reaped child.
            if let Ok(mut child) = this.0.lock() {
                let _ = child.kill();
            }
            Ok(())
        });
    }
}

fn system(
    lua: &Lua,
    cmd: Value,
    opts: Option<Table>,
    on_exit: Option<Function>,
) -> mlua::Result<Table> {
    let argv = parse_cmd(cmd)?;
    let mut opts = parse_opts(lua, opts)?;

    let started = match &opts.cwd {
        Some(cwd) => check_cwd(cwd),
        None => Ok(()),
    }
    .and_then(|()| {
        let mut command = std::process::Command::new(&argv[0]);
        command.args(&argv[1..]);
        if let Some(cwd) = &opts.cwd {
            command.current_dir(cwd);
        }
        if opts.clear_env {
            command.env_clear();
        }
        command.envs(opts.env.iter().map(|(k, v)| (k, v)));
        command.stdin(if opts.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(opts.stdout.stdio());
        command.stderr(opts.stderr.stdio());
        command.spawn().map_err(|e| spawn_error(&argv[0], &e))
    });
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            let Some(on_error) = opts.on_error.take() else {
                return Err(rt_err(format!("gpui.system: {}", e.message)));
            };
            let err = error_table(lua, &e, &argv, opts.cwd.as_deref())?;
            let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
            let arg = err.clone();
            // Never inside the call: like a process that failed a moment later.
            push(
                lua,
                Command::App(Box::new(move |cx| {
                    cx.defer(move |cx| {
                        rt.call_async("gpui.system on_error", &on_error, arg, cx);
                    })
                })),
            );
            return failed_obj(lua, err);
        }
    };
    let pid = child.id();

    let (tx, rx) = unbounded::<Event>();
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), opts.stdin.take()) {
        std::thread::spawn(move || {
            // A process that exits without reading its input is not an error.
            let _ = stdin.write_all(&input);
        });
    }
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(spawn_reader(Stream::Stdout, out, tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(spawn_reader(Stream::Stderr, err, tx.clone()));
    }
    let child = Arc::new(Mutex::new(child));
    spawn_waiter(child.clone(), readers, tx);

    let id = async_api::alloc_id(lua);
    async_api::add_process(lua, id, child.clone());
    let ctor = lua
        .app_data_ref::<SystemObjCtor>()
        .ok_or_else(|| rt_err("luagpui async state missing".into()))?
        .0
        .clone();
    let (obj, finish): (Table, Function) = ctor.call((ProcessHandle(child), pid, opts.timeout))?;

    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    let sinks = Sinks {
        stdout: opts.stdout,
        stderr: opts.stderr,
        text: opts.text,
    };
    push(
        lua,
        Command::App(Box::new(move |cx| {
            receive(rt, id, rx, sinks, Exit { finish, on_exit }, cx)
        })),
    );
    Ok(obj)
}

fn spawn_reader(
    stream: Stream,
    mut reader: impl Read + Send + 'static,
    tx: UnboundedSender<Event>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        let error = loop {
            match reader.read(&mut buf) {
                Ok(0) => break None,
                Ok(n) => {
                    if tx
                        .unbounded_send(Event::Data(stream, buf[..n].to_vec()))
                        .is_err()
                    {
                        return; // the app is gone
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Some(e.to_string()),
            }
        };
        let _ = tx.unbounded_send(Event::Eof(stream, error));
    })
}

fn spawn_waiter(
    child: Arc<Mutex<Child>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    tx: UnboundedSender<Event>,
) {
    std::thread::spawn(move || {
        // All output first, so it reaches Lua before on_exit.
        for reader in readers {
            let _ = reader.join();
        }
        let mut backoff = Duration::from_millis(1);
        let event = loop {
            let status = match child.lock() {
                Ok(mut child) => child.try_wait(),
                Err(_) => break Event::WaitFailed("process lock poisoned".into()),
            };
            match status {
                Ok(Some(status)) => break exit_event(status),
                Ok(None) => {}
                Err(e) => break Event::WaitFailed(e.to_string()),
            }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_millis(50));
        };
        let _ = tx.unbounded_send(event);
    });
}

fn exit_event(status: std::process::ExitStatus) -> Event {
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0);
    #[cfg(not(unix))]
    let signal = 0;
    // Like libuv (and so vim.system): code 0 when killed by a signal.
    Event::Exit {
        code: status.code().unwrap_or(0),
        signal,
    }
}

struct Sinks {
    stdout: Sink,
    stderr: Sink,
    text: bool,
}

impl Sinks {
    fn get(&mut self, stream: Stream) -> &mut Sink {
        match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
        }
    }
}

/// What runs when the process exits.
struct Exit {
    /// From `async.lua`: records the result, returns the `wait()` resumers.
    finish: Function,
    on_exit: Option<Function>,
}

impl Exit {
    fn run(&self, rt: &Runtime, result: Table, cx: &mut App) {
        let waiters = match self.finish.call::<Vec<Function>>(result.clone()) {
            Ok(waiters) => waiters,
            Err(e) => {
                crate::report_error("gpui.system", &e);
                Vec::new()
            }
        };
        // A resumed coroutine may have changed anything.
        let mut render = !waiters.is_empty();
        if let Some(on_exit) = &self.on_exit {
            let what = || "gpui.system on_exit".to_string();
            render |= rt.wants_render(&what, on_exit.call(result.clone()));
        }
        for resume in waiters {
            rt.call_reporting("gpui.system wait", &resume, result.clone());
        }
        if render {
            rt.notify_all(cx);
        }
        rt.flush(cx);
    }
}

/// Spawns the foreground task that delivers a process's events to Lua.
fn receive(
    rt: Runtime,
    id: u64,
    mut rx: futures::channel::mpsc::UnboundedReceiver<Event>,
    mut sinks: Sinks,
    on_done: Exit,
    cx: &mut App,
) {
    async_api::ensure_quit_hook(&rt, cx);
    let lua = rt.lua.clone();
    let task = cx.spawn(async move |cx| {
        let text = sinks.text;
        let mut exit = None;
        while let Some(event) = rx.next().await {
            match event {
                Event::Data(stream, data) => match sinks.get(stream) {
                    Sink::Discard => {}
                    Sink::Collect(buf) => buf.extend_from_slice(&data),
                    Sink::Callback(f) => {
                        let f = f.clone();
                        let data = if text { normalize(&data) } else { data };
                        cx.update(|cx| {
                            let args = rt.lua.create_string(&data).map(|s| (Value::Nil, s));
                            match args {
                                Ok(args) => rt.call_async(stream_what(stream), &f, args, cx),
                                Err(e) => crate::report_error(stream_what(stream), &e),
                            }
                        });
                    }
                },
                Event::Eof(stream, error) => {
                    if let Sink::Callback(f) = sinks.get(stream) {
                        let f = f.clone();
                        cx.update(|cx| {
                            rt.call_async(stream_what(stream), &f, (error, Value::Nil), cx)
                        });
                    }
                }
                Event::Exit { code, signal } => exit = Some(Ok((code, signal))),
                Event::WaitFailed(e) => exit = Some(Err(e)),
            }
        }
        let result = exit
            .unwrap_or_else(|| Err("process threads ended without an exit status".into()))
            .and_then(|(code, signal)| {
                result_table(&rt.lua, code, signal, &mut sinks).map_err(|e| e.to_string())
            });
        cx.update(|cx| match result {
            Ok(table) => on_done.run(&rt, table, cx),
            Err(e) => crate::report_error("gpui.system", &rt_err(e)),
        });
        async_api::remove_process(&rt.lua, id);
        // Removing our own task is fine: we return now.
        async_api::cancel_task(&rt.lua, id);
    });
    async_api::insert_task(&lua, id, task);
}

fn stream_what(stream: Stream) -> &'static str {
    match stream {
        Stream::Stdout => "gpui.system stdout callback",
        Stream::Stderr => "gpui.system stderr callback",
    }
}

fn result_table(lua: &Lua, code: i32, signal: i32, sinks: &mut Sinks) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("code", code)?;
    t.set("signal", signal)?;
    for (name, stream) in [("stdout", Stream::Stdout), ("stderr", Stream::Stderr)] {
        let text = sinks.text;
        if let Sink::Collect(buf) = sinks.get(stream) {
            let data = if text {
                normalize(buf)
            } else {
                std::mem::take(buf)
            };
            t.set(name, lua.create_string(&data)?)?;
        }
    }
    Ok(t)
}

/// `text = true`: `\r\n` → `\n`.
fn normalize(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && data.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(data[i]);
        i += 1;
    }
    out
}
