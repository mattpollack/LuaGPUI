//! `gpui.fs`: the file system, modelled on Neovim's `vim.fs` and `vim.uv.fs_*`.
//!
//! ```text
//! gpui.fs.readdir(path, opts?, cb?)   opts: hidden, follow
//! gpui.fs.stat(path, opts?, cb?)      opts: follow
//! gpui.fs.read(path, opts?, cb?)      opts: max_bytes
//! gpui.fs.write(path, data, cb?)
//! gpui.fs.mkdir(path, opts?, cb?)     opts: parents
//! gpui.fs.remove(path, opts?, cb?)    opts: recursive
//! gpui.fs.watch(path, opts?, cb) -> handle     opts: recursive; handle:close()
//! gpui.fs.joinpath, dirname, basename, normalize, abspath, parents, root
//! ```
//!
//! Each operation has three forms. With a callback it calls `cb(err, result)`.
//! Without one, inside `gpui.async.run`, it yields and returns `result, err`.
//! `gpui.fs.<name>_sync` blocks and returns `result, err`. What goes wrong in
//! the file system is an error table ([`FsError`]); only wrong arguments raise
//! a Lua error.
//!
//! Crossing threads: the arguments become an [`Op`], which runs on gpui's
//! background executor and gives an [`Output`]. Both are plain Rust data. A
//! foreground task in [`crate::async_api::AsyncState`] awaits it and calls Lua
//! through [`Runtime::call_async`].

use std::cell::Cell;
use std::fs::{FileType, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use gpui::AppContext;
use mlua::{
    AnyUserData, Function, Lua, LuaString, MultiValue, Table, UserData, UserDataMethods, Value,
};
use notify::{RecursiveMode, Watcher};

use crate::api::{located, push};
use crate::async_api;
use crate::element::rt_err;
use crate::fs_path;
use crate::runtime::{Command, Runtime};
use crate::watch;

const FS_LUA: &str = include_str!("fs.lua");

/// The operations, which all have an asynchronous and a `_sync` function.
const OPS: [&str; 6] = ["readdir", "stat", "read", "write", "mkdir", "remove"];

/// While a watched path keeps changing, the callback runs this often.
const MAX_BURST: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// The operations: plain Rust, run on any thread
// ---------------------------------------------------------------------------

enum Op {
    Readdir {
        path: PathBuf,
        hidden: bool,
        follow: bool,
    },
    Stat {
        path: PathBuf,
        follow: bool,
    },
    Read {
        path: PathBuf,
        max_bytes: Option<u64>,
    },
    Write {
        path: PathBuf,
        data: Vec<u8>,
    },
    Mkdir {
        path: PathBuf,
        parents: bool,
    },
    Remove {
        path: PathBuf,
        recursive: bool,
    },
}

impl UserData for Op {}

enum Output {
    Entries(Vec<Entry>),
    Stat(Stat),
    Data { bytes: Vec<u8>, truncated: bool },
    Done,
}

struct Entry {
    name: Vec<u8>,
    kind: &'static str,
    /// Size and mtime, unless the entry can't be examined.
    meta: Option<(u64, f64)>,
    is_symlink: bool,
}

struct Stat {
    kind: &'static str,
    size: u64,
    mtime: f64,
    mode: u32,
    is_symlink: bool,
    link_target: Option<PathBuf>,
}

/// An operation that failed. Lua gets `{ code, message, path }`.
#[derive(Debug)]
struct FsError {
    code: &'static str,
    message: String,
    path: PathBuf,
}

impl FsError {
    fn new(path: &Path, error: &io::Error) -> Self {
        let mut message = error.to_string();
        if let Some(end) = message.find(" (os error ") {
            message.truncate(end);
        }
        Self {
            code: code(error),
            message,
            path: path.to_path_buf(),
        }
    }

    fn from_notify(path: &Path, error: notify::Error) -> Self {
        match error.kind {
            notify::ErrorKind::Io(e) => Self::new(path, &e),
            notify::ErrorKind::PathNotFound => {
                Self::new(path, &io::Error::from(io::ErrorKind::NotFound))
            }
            notify::ErrorKind::MaxFilesWatch => Self {
                code: "ENOSPC",
                message: "too many watched files".into(),
                path: path.to_path_buf(),
            },
            _ => Self {
                code: "UNKNOWN",
                message: error.to_string(),
                path: path.to_path_buf(),
            },
        }
    }
}

/// The errno name, as in libuv.
fn code(error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    // These have no io::ErrorKind of their own.
    #[cfg(unix)]
    match error.raw_os_error() {
        Some(libc::EPERM) => return "EPERM",
        Some(libc::ELOOP) => return "ELOOP",
        Some(libc::EMFILE) => return "EMFILE",
        Some(libc::ENFILE) => return "ENFILE",
        Some(libc::EIO) => return "EIO",
        Some(libc::ENXIO) => return "ENXIO",
        _ => {}
    }
    match error.kind() {
        NotFound => "ENOENT",
        PermissionDenied => "EACCES",
        AlreadyExists => "EEXIST",
        NotADirectory => "ENOTDIR",
        IsADirectory => "EISDIR",
        DirectoryNotEmpty => "ENOTEMPTY",
        ReadOnlyFilesystem => "EROFS",
        StorageFull => "ENOSPC",
        QuotaExceeded => "EDQUOT",
        FileTooLarge => "EFBIG",
        InvalidFilename => "ENAMETOOLONG",
        InvalidInput => "EINVAL",
        ResourceBusy => "EBUSY",
        ExecutableFileBusy => "ETXTBSY",
        TimedOut => "ETIMEDOUT",
        StaleNetworkFileHandle => "ESTALE",
        Unsupported => "ENOTSUP",
        OutOfMemory => "ENOMEM",
        _ => "UNKNOWN",
    }
}

fn kind(file_type: FileType) -> &'static str {
    if file_type.is_file() {
        return "file";
    } else if file_type.is_dir() {
        return "directory";
    } else if file_type.is_symlink() {
        return "link";
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if file_type.is_fifo() {
            return "fifo";
        } else if file_type.is_socket() {
            return "socket";
        } else if file_type.is_char_device() {
            return "char";
        } else if file_type.is_block_device() {
            return "block";
        }
    }
    "unknown"
}

/// Seconds since 1970, with a fraction.
fn mtime(meta: &Metadata) -> f64 {
    match meta.modified().map(|time| time.duration_since(UNIX_EPOCH)) {
        Ok(Ok(after)) => after.as_secs_f64(),
        Ok(Err(before)) => -before.duration().as_secs_f64(),
        Err(_) => 0.0,
    }
}

#[cfg(unix)]
fn mode(meta: &Metadata) -> u32 {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777
}

#[cfg(not(unix))]
fn mode(meta: &Metadata) -> u32 {
    if meta.permissions().readonly() {
        0o444
    } else {
        0o666
    }
}

impl Op {
    fn path(&self) -> &Path {
        match self {
            Op::Readdir { path, .. }
            | Op::Stat { path, .. }
            | Op::Read { path, .. }
            | Op::Write { path, .. }
            | Op::Mkdir { path, .. }
            | Op::Remove { path, .. } => path,
        }
    }

    fn run(&self) -> Result<Output, FsError> {
        self.try_run().map_err(|e| FsError::new(self.path(), &e))
    }

    fn try_run(&self) -> io::Result<Output> {
        match self {
            Op::Readdir {
                path,
                hidden,
                follow,
            } => readdir(path, *hidden, *follow).map(Output::Entries),
            Op::Stat { path, follow } => stat(path, *follow).map(Output::Stat),
            Op::Read { path, max_bytes } => read(path, *max_bytes),
            Op::Write { path, data } => std::fs::write(path, data).map(|()| Output::Done),
            Op::Mkdir { path, parents } => if *parents {
                std::fs::create_dir_all(path)
            } else {
                std::fs::create_dir(path)
            }
            .map(|()| Output::Done),
            Op::Remove { path, recursive } => remove(path, *recursive).map(|()| Output::Done),
        }
    }
}

fn readdir(path: &Path, hidden: bool, follow: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let name = to_bytes(entry.file_name().as_ref());
        if !hidden && name.starts_with(b".") {
            continue;
        }
        let file_type = entry.file_type()?;
        let is_symlink = file_type.is_symlink();
        let target = if follow && is_symlink {
            std::fs::metadata(entry.path()).ok()
        } else {
            None
        };
        let meta = match target.map_or_else(|| entry.metadata(), Ok) {
            Ok(meta) => Some(meta),
            // Deleted since it was listed.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => None,
        };
        entries.push(Entry {
            name,
            kind: kind(meta.as_ref().map_or(file_type, |m| m.file_type())),
            meta: meta.map(|m| (m.len(), mtime(&m))),
            is_symlink,
        });
    }
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn stat(path: &Path, follow: bool) -> io::Result<Stat> {
    let own = std::fs::symlink_metadata(path)?;
    let is_symlink = own.is_symlink();
    let link_target = is_symlink.then(|| std::fs::read_link(path)).transpose()?;
    // A broken link is described itself.
    let target = (follow && is_symlink)
        .then(|| std::fs::metadata(path).ok())
        .flatten();
    let meta = target.unwrap_or(own);
    Ok(Stat {
        kind: kind(meta.file_type()),
        size: meta.len(),
        mtime: mtime(&meta),
        mode: mode(&meta),
        is_symlink,
        link_target,
    })
}

fn read(path: &Path, max_bytes: Option<u64>) -> io::Result<Output> {
    let Some(max) = max_bytes else {
        return Ok(Output::Data {
            bytes: std::fs::read(path)?,
            truncated: false,
        });
    };
    let mut bytes = Vec::new();
    // One byte more tells whether there is more.
    std::fs::File::open(path)?
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > max;
    if truncated {
        bytes.pop();
    }
    Ok(Output::Data { bytes, truncated })
}

/// Removes a link itself, never what it points to.
fn remove(path: &Path, recursive: bool) -> io::Result<()> {
    // "link/" would mean the directory behind the link.
    let bytes = to_bytes(path);
    let path = &to_path(fs_path::trim_end(&bytes));
    if !std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_file(path)
    } else if recursive {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_dir(path)
    }
}

// ---------------------------------------------------------------------------
// Between Lua and Rust
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn to_path(bytes: &[u8]) -> PathBuf {
    let path: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(bytes);
    path.into()
}

#[cfg(not(unix))]
fn to_path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

#[cfg(unix)]
pub(crate) fn to_bytes(path: &Path) -> Vec<u8> {
    std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec()
}

#[cfg(not(unix))]
pub(crate) fn to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// The metatable of error tables: `tostring(err)` reads well.
struct ErrorMeta(Table);

fn error_table(lua: &Lua, error: &FsError) -> mlua::Result<Table> {
    error_value(lua, error.code, &error.message, Some(&error.path))
}

/// An error table for an I/O error of `path`.
pub(crate) fn io_error_value(lua: &Lua, path: &Path, error: &io::Error) -> mlua::Result<Table> {
    error_table(lua, &FsError::new(path, error))
}

/// `{ code, message, path? }`, which `tostring` makes readable.
pub(crate) fn error_value(
    lua: &Lua,
    code: &str,
    message: &str,
    path: Option<&Path>,
) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("code", code)?;
    t.set("message", message)?;
    if let Some(path) = path {
        t.set("path", lua.create_string(to_bytes(path))?)?;
    }
    if let Some(meta) = lua.app_data_ref::<ErrorMeta>() {
        t.set_metatable(Some(meta.0.clone()))?;
    }
    Ok(t)
}

fn output_value(lua: &Lua, output: Output) -> mlua::Result<(Value, Option<bool>)> {
    let value = match output {
        Output::Entries(entries) => Value::Table(entries_table(lua, &entries)?),
        Output::Stat(stat) => {
            let t = lua.create_table()?;
            t.set("type", stat.kind)?;
            t.set("size", stat.size)?;
            t.set("mtime", stat.mtime)?;
            t.set("mode", stat.mode)?;
            t.set("is_symlink", stat.is_symlink)?;
            if let Some(target) = stat.link_target {
                t.set("link_target", lua.create_string(to_bytes(&target))?)?;
            }
            Value::Table(t)
        }
        Output::Data { bytes, truncated } => {
            return Ok((Value::String(lua.create_string(&bytes)?), Some(truncated)));
        }
        Output::Done => Value::Boolean(true),
    };
    Ok((value, None))
}

/// This runs on the main thread, for maybe 10,000 entries: the keys are made
/// once, and the tables with room for them.
fn entries_table(lua: &Lua, entries: &[Entry]) -> mlua::Result<Table> {
    let [name, kind, size, mtime, is_symlink] =
        ["name", "type", "size", "mtime", "is_symlink"].map(|key| lua.create_string(key));
    let (name, kind, size, mtime, is_symlink) = (name?, kind?, size?, mtime?, is_symlink?);
    let list = lua.create_table_with_capacity(entries.len(), 0)?;
    for (i, entry) in entries.iter().enumerate() {
        let t = lua.create_table_with_capacity(0, 5)?;
        t.raw_set(&name, lua.create_string(&entry.name)?)?;
        t.raw_set(&kind, entry.kind)?;
        if let Some((bytes, time)) = entry.meta {
            t.raw_set(&size, bytes)?;
            t.raw_set(&mtime, time)?;
        }
        t.raw_set(&is_symlink, entry.is_symlink)?;
        list.raw_set(i + 1, t)?;
    }
    Ok(list)
}

/// The arguments of a `gpui.fs` function, with errors that name it.
struct Args<'a> {
    name: &'a str,
    values: MultiValue,
}

impl Args<'_> {
    fn error(&self, what: &str, expected: &str, got: &Value) -> mlua::Error {
        rt_err(format!(
            "gpui.fs.{}: {what} must be {expected}, got {}",
            self.name,
            got.type_name()
        ))
    }

    fn next(&mut self) -> Value {
        self.values.pop_front().unwrap_or(Value::Nil)
    }

    fn string(&mut self, what: &str) -> mlua::Result<LuaString> {
        match self.next() {
            Value::String(s) => Ok(s),
            other => Err(self.error(what, "a string", &other)),
        }
    }

    fn path(&mut self) -> mlua::Result<PathBuf> {
        Ok(to_path(&self.string("path")?.as_bytes()))
    }

    /// Takes the last argument if it is a function.
    fn callback(&mut self) -> Option<Function> {
        while let Some(value) = self.values.pop_back() {
            match value {
                Value::Nil => {}
                Value::Function(f) => return Some(f),
                other => {
                    self.values.push_back(other);
                    break;
                }
            }
        }
        None
    }

    /// Reads the options table. `set` returns false for an unknown key.
    fn opts(
        &mut self,
        mut set: impl FnMut(&Self, &str, &Value) -> mlua::Result<bool>,
    ) -> mlua::Result<()> {
        let table = match self.next() {
            Value::Nil => return Ok(()),
            Value::Table(table) => table,
            other => return Err(self.error("opts", "a table", &other)),
        };
        for pair in table.pairs::<String, Value>() {
            let (key, value) = pair?;
            if !set(self, &key, &value)? {
                let name = self.name;
                return Err(rt_err(format!("gpui.fs.{name}: unknown option '{key}'")));
            }
        }
        Ok(())
    }

    /// Reads an options table of booleans into `fields`.
    fn flags(&mut self, fields: &mut [(&str, &mut bool)]) -> mlua::Result<()> {
        self.opts(|args, key, value| {
            let Some((_, field)) = fields.iter_mut().find(|(name, _)| *name == key) else {
                return Ok(false);
            };
            let Value::Boolean(value) = value else {
                return Err(args.error(&format!("opts.{key}"), "a boolean", value));
            };
            **field = *value;
            Ok(true)
        })
    }
}

fn parse(name: &str, values: MultiValue) -> mlua::Result<(Op, Option<Function>)> {
    let mut args = Args { name, values };
    let callback = args.callback();
    let path = args.path()?;
    let op = match name {
        "readdir" => {
            let (mut hidden, mut follow) = (true, false);
            args.flags(&mut [("hidden", &mut hidden), ("follow", &mut follow)])?;
            Op::Readdir {
                path,
                hidden,
                follow,
            }
        }
        "stat" => {
            let mut follow = true;
            args.flags(&mut [("follow", &mut follow)])?;
            Op::Stat { path, follow }
        }
        "read" => {
            let mut max_bytes = None;
            args.opts(|args, key, value| {
                if key != "max_bytes" {
                    return Ok(false);
                }
                let max = match value {
                    Value::Integer(max) => Some(*max as f64),
                    Value::Number(max) => Some(*max),
                    _ => None,
                }
                .filter(|max| *max >= 0.0);
                let expected = "a non-negative number";
                max_bytes =
                    Some(max.ok_or_else(|| args.error("opts.max_bytes", expected, value))? as u64);
                Ok(true)
            })?;
            Op::Read { path, max_bytes }
        }
        "write" => {
            let data = args.string("data")?.as_bytes().to_vec();
            Op::Write { path, data }
        }
        "mkdir" => {
            let mut parents = false;
            args.flags(&mut [("parents", &mut parents)])?;
            Op::Mkdir { path, parents }
        }
        "remove" => {
            let mut recursive = false;
            args.flags(&mut [("recursive", &mut recursive)])?;
            Op::Remove { path, recursive }
        }
        other => return Err(rt_err(format!("gpui.fs: no operation '{other}'"))),
    };
    Ok((op, callback))
}

/// What the callback gets: `err, result, truncated`.
type Answer = (Option<Table>, Value, Option<bool>);

fn answer(lua: &Lua, result: Result<Output, FsError>) -> mlua::Result<Answer> {
    match result {
        Ok(output) => {
            let (value, truncated) = output_value(lua, output)?;
            Ok((None, value, truncated))
        }
        Err(e) => Ok((Some(error_table(lua, &e)?), Value::Nil, None)),
    }
}

fn runtime(lua: &Lua) -> mlua::Result<Runtime> {
    Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))
}

/// Runs `op` on a background thread, then `callback` on the main thread.
fn start(lua: &Lua, op: Op, callback: Function) -> mlua::Result<()> {
    let rt = runtime(lua)?;
    push(
        lua,
        Command::App(Box::new(move |cx| {
            async_api::ensure_quit_hook(&rt, cx);
            let lua = rt.lua.clone();
            let id = async_api::alloc_id(&lua);
            let work = cx.background_spawn(async move { op.run() });
            let task = cx.spawn(async move |cx| {
                let result = work.await;
                cx.update(|cx| match answer(&rt.lua, result) {
                    Ok(answer) => rt.call_async("gpui.fs callback", &callback, answer, cx),
                    Err(e) => crate::report_error("gpui.fs", &e),
                });
                // Removing our own task is fine: we return now.
                async_api::cancel_task(&rt.lua, id);
            });
            async_api::insert_task(&lua, id, task);
        })),
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Watching
// ---------------------------------------------------------------------------

/// What `gpui.fs.watch` returns.
struct Watch {
    id: u64,
    closed: Rc<Cell<bool>>,
}

impl UserData for Watch {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("close", |lua, this, ()| {
            this.closed.set(true);
            async_api::cancel_task(lua, this.id);
            Ok(())
        });
    }
}

fn watch(lua: &Lua, values: MultiValue) -> mlua::Result<(Option<Watch>, Option<Table>)> {
    let mut args = Args {
        name: "watch",
        values,
    };
    let callback = args.callback();
    let path = args.path()?;
    let mut recursive = false;
    args.flags(&mut [("recursive", &mut recursive)])?;
    let callback =
        callback.ok_or_else(|| rt_err("gpui.fs.watch: a callback is required".into()))?;
    let rt = runtime(lua)?;

    // The system reports real paths (/private/tmp for /tmp on macOS), so
    // watch the real one and report changes under the path that was given.
    let started = std::fs::canonicalize(&path)
        .map_err(|e| FsError::new(&path, &e))
        .and_then(|real| {
            let mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            let (mut watcher, changes) =
                watch::changes(|_| true).map_err(|e| FsError::from_notify(&path, e))?;
            watcher
                .watch(&real, mode)
                .map_err(|e| FsError::from_notify(&path, e))?;
            Ok((real, watcher, changes))
        });
    let (real, watcher, mut changes) = match started {
        Ok(started) => started,
        Err(e) => return Ok((None, Some(error_table(lua, &e)?))),
    };

    let id = async_api::alloc_id(lua);
    let closed = Rc::new(Cell::new(false));
    let handle = Watch {
        id,
        closed: closed.clone(),
    };
    push(
        lua,
        Command::App(Box::new(move |cx| {
            if closed.get() {
                return;
            }
            async_api::ensure_quit_hook(&rt, cx);
            let lua = rt.lua.clone();
            let task = cx.spawn(async move |cx| {
                let _watcher = watcher; // stops when the task is dropped
                let executor = cx.background_executor().clone();
                while let Some(paths) =
                    watch::next_burst_within(&mut changes, &executor, Some(MAX_BURST)).await
                {
                    let given = paths
                        .iter()
                        .map(|changed| match changed.strip_prefix(&real) {
                            Ok(rest) if rest.as_os_str().is_empty() => to_bytes(&path),
                            Ok(rest) => to_bytes(&path.join(rest)),
                            Err(_) => to_bytes(changed),
                        });
                    let list = given
                        .map(|path| rt.lua.create_string(path))
                        .collect::<mlua::Result<Vec<_>>>();
                    cx.update(|cx| match list {
                        Ok(list) => rt.call_async("gpui.fs.watch callback", &callback, (list,), cx),
                        Err(e) => crate::report_error("gpui.fs.watch", &e),
                    });
                    if closed.get() {
                        return;
                    }
                }
            });
            async_api::insert_task(&lua, id, task);
        })),
    );
    Ok((Some(handle), None))
}

// ---------------------------------------------------------------------------
// Path helpers and installation
// ---------------------------------------------------------------------------

fn normalize(path: &[u8]) -> Vec<u8> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    let home = home.map(|home| to_bytes(home.as_ref()));
    fs_path::normalize(path, home.as_deref())
}

/// `path` made absolute, from `base` (by default the working directory).
fn abspath(path: &[u8], base: Option<&[u8]>) -> mlua::Result<Vec<u8>> {
    let path = normalize(path);
    if path.starts_with(b"/") {
        return Ok(path);
    }
    let base = match base {
        Some(base) => abspath(base, None)?,
        None => to_bytes(
            &std::env::current_dir()
                .map_err(|e| rt_err(format!("gpui.fs.abspath: no working directory: {e}")))?,
        ),
    };
    Ok(normalize(&fs_path::join([&base[..], &path[..]])))
}

/// The nearest directory, from `path` up, that contains one of `markers`.
fn root(path: &[u8], markers: &[LuaString]) -> mlua::Result<Option<Vec<u8>>> {
    let path = abspath(path, None)?;
    let itself = to_path(&path).is_dir().then_some(&path[..]);
    let dirs = itself.into_iter().chain(fs_path::parents(&path));
    for dir in dirs {
        for marker in markers {
            let candidate = to_path(&fs_path::join([dir, &marker.as_bytes()[..]]));
            if candidate.symlink_metadata().is_ok() {
                return Ok(Some(dir.to_vec()));
            }
        }
    }
    Ok(None)
}

/// Adds `gpui.fs.<name>`, a function of paths.
fn helper<R: mlua::IntoLuaMulti>(
    lua: &Lua,
    fs: &Table,
    name: &'static str,
    f: impl Fn(&Lua, &mut Args) -> mlua::Result<R> + 'static,
) -> mlua::Result<()> {
    fs.set(
        name,
        lua.create_function(move |lua, values: MultiValue| {
            f(lua, &mut Args { name, values }).map_err(|e| located(lua, e))
        })?,
    )
}

fn install_helpers(lua: &Lua, fs: &Table) -> mlua::Result<()> {
    helper(lua, fs, "joinpath", |lua, args| {
        let mut parts = Vec::new();
        while !args.values.is_empty() {
            parts.push(args.string("every part")?.as_bytes().to_vec());
        }
        lua.create_string(fs_path::join(parts.iter().map(|part| &part[..])))
    })?;
    helper(lua, fs, "dirname", |lua, args| {
        lua.create_string(fs_path::dirname(&args.string("path")?.as_bytes()))
    })?;
    helper(lua, fs, "basename", |lua, args| {
        lua.create_string(fs_path::basename(&args.string("path")?.as_bytes()))
    })?;
    helper(lua, fs, "normalize", |lua, args| {
        lua.create_string(normalize(&args.string("path")?.as_bytes()))
    })?;
    helper(lua, fs, "abspath", |lua, args| {
        let path = args.string("path")?;
        let base = match args.next() {
            Value::Nil => None,
            Value::String(base) => Some(base.as_bytes().to_vec()),
            other => return Err(args.error("base", "a string", &other)),
        };
        lua.create_string(abspath(&path.as_bytes(), base.as_deref())?)
    })?;
    helper(lua, fs, "parents", |lua, args| {
        let path = args.string("path")?;
        let path = path.as_bytes();
        let parents = fs_path::parents(&path);
        lua.create_sequence_from(
            parents
                .into_iter()
                .map(|dir| lua.create_string(dir))
                .collect::<mlua::Result<Vec<_>>>()?,
        )
    })?;
    helper(lua, fs, "root", |lua, args| {
        let path = args.string("path")?;
        let expected = "a string or a list of strings";
        let markers = match args.next() {
            Value::String(marker) => vec![marker],
            Value::Table(list) => list
                .sequence_values()
                .collect::<mlua::Result<_>>()
                .map_err(|_| rt_err(format!("gpui.fs.root: markers must be {expected}")))?,
            other => return Err(args.error("markers", expected, &other)),
        };
        let root = root(&path.as_bytes(), &markers)?;
        root.map(|root| lua.create_string(root)).transpose()
    })
}

/// Installs `gpui.fs`. Needs `gpui.async`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let meta = lua.create_table()?;
    meta.set(
        "__tostring",
        lua.create_function(|lua, e: Table| {
            let mut text = Vec::new();
            for (separator, key) in [("", "code"), (": ", "message"), (": ", "path")] {
                // Only errors about a file have a path.
                if let Some(part) = e.raw_get::<Option<LuaString>>(key)? {
                    text.extend_from_slice(separator.as_bytes());
                    text.extend_from_slice(&part.as_bytes());
                }
            }
            lua.create_string(text)
        })?,
    )?;
    lua.set_app_data(ErrorMeta(meta));

    let parse_fn = lua.create_function(|lua, (name, args): (String, MultiValue)| {
        // Level 1 is the function in fs.lua, level 2 its caller.
        parse(&name, args).map_err(|e| crate::api::located_at(lua, 2, e))
    })?;
    let start_fn =
        lua.create_function(|lua, (op, f): (AnyUserData, Function)| start(lua, op.take()?, f))?;
    let fs: Table = lua.load(FS_LUA).set_name("=gpui.fs").call((
        gpui.get::<Table>("async")?,
        OPS.to_vec(),
        parse_fn,
        start_fn,
    ))?;
    for name in OPS {
        fs.set(
            format!("{name}_sync"),
            lua.create_function(move |lua, values: MultiValue| {
                let (op, callback) = parse(name, values).map_err(|e| located(lua, e))?;
                if callback.is_some() {
                    let e = rt_err(format!("gpui.fs.{name}_sync: takes no callback"));
                    return Err(located(lua, e));
                }
                let (err, value, truncated) = answer(lua, op.run())?;
                Ok((value, err, truncated))
            })?,
        )?;
    }
    install_helpers(lua, &fs)?;
    fs.set(
        "watch",
        lua.create_function(|lua, values| watch(lua, values).map_err(|e| located(lua, e)))?,
    )?;
    gpui.set("fs", fs)
}
