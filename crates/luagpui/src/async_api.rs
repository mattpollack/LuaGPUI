//! Async work from Lua, modelled on Neovim:
//!
//! ```text
//! gpui.uv.new_timer() -> timer            timer:start(ms, repeat_ms, fn), :stop(), :close()
//! gpui.system(cmd, opts?, on_exit?) -> obj  obj:kill(), obj:wait(ms?) (inside gpui.async.run)
//! gpui.async.run(fn, ...)                 run fn as a coroutine
//! gpui.async.await(start)                 start(resume); yields until resume(...) is called
//! gpui.async.sleep(ms)                    yields for ms milliseconds
//! gpui.async.system(cmd, opts?) -> result yields until the process exits
//! ```
//!
//! Threads: all Lua runs on gpui's main thread. Timers are gpui foreground
//! tasks awaiting the executor's timer. Processes are read and waited for on
//! plain std threads, which send only plain Rust data (`Vec<u8>`, exit
//! status) through a channel to a foreground task; that task calls the Lua
//! callbacks. See [`crate::timer`] and [`crate::system`].
//!
//! Every async callback runs through [`Runtime::call_async`], which re-renders
//! every Lua window (unless the callback returns `false`) and flushes the
//! command queue, so callbacks that change
//! state don't need `gpui.api.notify`. Plain Lua variables can't be observed, so
//! that is the only safe default. Code that knows better returns `false`: the
//! resumes of a component's coroutine (`self:async`) do, after re-rendering
//! that component.
//!
//! Lifetimes: running timers and process readers are gpui tasks owned by
//! [`AsyncState`]; dropping a task cancels it. `timer:stop()`/`:close()` drop
//! the timer's task. When the app quits, every task is dropped and every
//! running process is killed.

use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Child;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{App, Task};
use mlua::{Function, Lua, MultiValue, Table, Thread, Value};

use crate::component::COMPONENT_CHUNK;
use crate::element::rt_err;
use crate::runtime::{Runtime, report_error};

/// The Lua half of the async API (`gpui.async.*` and the `gpui.system`
/// object), loaded once by [`install`].
const ASYNC_LUA: &str = include_str!("async.lua");
/// Chunk name of [`ASYNC_LUA`]; error locations skip its frames.
pub(crate) const ASYNC_CHUNK: &str = "gpui.async";

/// LuaGPUI's own Lua code, which errors of the app's code don't point at.
const SKIPPED: [&str; 8] = [
    ASYNC_CHUNK,
    COMPONENT_CHUNK,
    crate::ws::WS_CHUNK,
    crate::widgets::WIDGETS_CHUNK,
    crate::widgets::POPUPS_CHUNK,
    crate::widgets::PANES_CHUNK,
    crate::widgets::TABLE_CHUNK,
    crate::widgets::LAYOUT_CHUNK,
];

#[derive(Default)]
pub(crate) struct AsyncState {
    next_id: u64,
    /// Running timers and process readers, by timer/process id.
    tasks: HashMap<u64, Task<()>>,
    /// Running processes, killed when the app quits.
    processes: HashMap<u64, Arc<Mutex<Child>>>,
    quit_hook: bool,
}

pub(crate) type AsyncRef = Rc<RefCell<AsyncState>>;

/// The Lua constructor of `gpui.system` objects (from `async.lua`).
pub(crate) struct SystemObjCtor(pub Function);

pub(crate) fn state(lua: &Lua) -> AsyncRef {
    lua.app_data_ref::<AsyncRef>()
        .expect("luagpui async state missing")
        .clone()
}

pub(crate) fn alloc_id(lua: &Lua) -> u64 {
    let state = state(lua);
    let mut state = state.borrow_mut();
    state.next_id += 1;
    state.next_id
}

pub(crate) fn insert_task(lua: &Lua, id: u64, task: Task<()>) {
    let old = state(lua).borrow_mut().tasks.insert(id, task);
    drop(old);
}

/// Drops (and so cancels) the task `id`. Safe to call from inside that task:
/// it stops at its next await.
pub(crate) fn cancel_task(lua: &Lua, id: u64) {
    let task = state(lua).borrow_mut().tasks.remove(&id);
    drop(task);
}

pub(crate) fn add_process(lua: &Lua, id: u64, child: Arc<Mutex<Child>>) {
    state(lua).borrow_mut().processes.insert(id, child);
}

pub(crate) fn remove_process(lua: &Lua, id: u64) {
    state(lua).borrow_mut().processes.remove(&id);
}

/// Number of running timers and process readers (for tests).
#[cfg(test)]
pub(crate) fn task_count(lua: &Lua) -> usize {
    state(lua).borrow().tasks.len()
}

/// On the first timer or process, registers an app-quit hook that stops
/// every timer and kills every running process.
pub(crate) fn ensure_quit_hook(rt: &Runtime, cx: &mut App) {
    let state = state(&rt.lua);
    if std::mem::replace(&mut state.borrow_mut().quit_hook, true) {
        return;
    }
    let weak = Rc::downgrade(&state);
    cx.on_app_quit(move |_| {
        if let Some(state) = weak.upgrade() {
            let (tasks, processes) = {
                let mut s = state.borrow_mut();
                (
                    std::mem::take(&mut s.tasks),
                    std::mem::take(&mut s.processes),
                )
            };
            drop(tasks);
            for child in processes.values() {
                if let Ok(mut child) = child.lock() {
                    let _ = child.kill();
                }
            }
        }
        async {}
    })
    .detach();
}

/// Installs `gpui.uv`, `gpui.system` and `gpui.async` into the `gpui` table.
/// Returns `run_in(scope, fn, ...)` and `scope()`, see `async.lua`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<(Function, Function)> {
    lua.set_app_data::<AsyncRef>(Rc::default());

    let uv = lua.create_table()?;
    crate::timer::install(lua, &uv)?;
    gpui.set("uv", uv)?;
    gpui.set("system", crate::system::create(lua)?)?;

    let drive =
        lua.create_function(|_, (thread, args): (Thread, MultiValue)| Ok(drive(&thread, args)))?;
    let (async_mod, system_obj, run_in, scope): (Table, Function, Function, Function) = lua
        .load(ASYNC_LUA)
        .set_name(format!("={ASYNC_CHUNK}"))
        .call((gpui.clone(), drive))?;
    lua.set_app_data(SystemObjCtor(system_obj));
    gpui.set("async", async_mod)?;
    Ok((run_in, scope))
}

/// Resumes a `gpui.async.run` coroutine. An error ends the coroutine and is
/// reported; mlua appends the coroutine's own traceback to it. Returns
/// `Some(false)` if the coroutine ended by returning `false`.
fn drive(thread: &Thread, args: MultiValue) -> Option<bool> {
    match thread.resume::<MultiValue>(args) {
        // `await` yields nothing, so these are the function's results.
        Ok(results) => matches!(results.front(), Some(Value::Boolean(false))).then_some(false),
        Err(e) => {
            report_error("gpui.async coroutine", &e);
            None
        }
    }
}

/// Like [`crate::api::located`], but skips the frames of LuaGPUI's own Lua, so
/// an error in `gpui.async.system(...)` or `self:system(...)` points at the
/// user's line.
pub(crate) fn located_user(lua: &Lua, err: mlua::Error) -> mlua::Error {
    let mlua::Error::RuntimeError(msg) = &err else {
        return err;
    };
    for level in 1..32 {
        let frame = lua.inspect_stack(level, |debug| {
            let src = debug.source().short_src.map(|s| s.into_owned());
            (src, debug.current_line())
        });
        let Some((src, line)) = frame else { break };
        match (src, line) {
            (Some(src), _) if SKIPPED.contains(&&*src) => continue,
            (Some(src), Some(line)) => return rt_err(format!("{src}:{line}: {msg}")),
            _ => break,
        }
    }
    err
}
