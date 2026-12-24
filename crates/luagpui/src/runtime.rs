//! The Lua runtime and its bridge to gpui.
//!
//! Threading/ownership model:
//!
//! * There is exactly one [`mlua::Lua`] state. It is created on gpui's main
//!   thread and never leaves it (mlua is built without its `send` feature, so
//!   `Lua`, `Function`, ... are `!Send`; gpui's foreground closures and
//!   entities are `!Send`-friendly, so this fits naturally).
//! * Lua API functions never touch gpui's `App` directly: the `App` is only
//!   reachable as a `&mut` borrow handed to *our* Rust code by gpui. Instead,
//!   API calls that need the app (`open_window`, `notify`, `quit`, `schedule`,
//!   `defer_fn`) push a [`Command`] onto a queue, and every place where gpui
//!   calls into Lua drains the queue right after the Lua call returns
//!   ([`Runtime::flush`]). This keeps the queue free of `unsafe` and of
//!   re-entrancy hazards (Lua can't mutate the app while gpui is mid-update).
//! * Each window's root view is a gpui `Entity<LuaView>` holding the window's
//!   Lua `render` function; components in it have one of their own (see
//!   [`crate::component`]). Lua refers to windows by integer handle (like
//!   Neovim's window ids); the runtime maps handles to `WeakEntity<LuaView>`.
//! * Async work (timers, processes, coroutines; see [`crate::async_api`])
//!   comes back to the main thread before it touches Lua, and every async
//!   callback goes through [`Runtime::call_async`]: it re-renders every Lua
//!   window (unless the callback returned `false`), then flushes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, AppContext, WeakEntity};
use mlua::{Function, IntoLuaMulti, Lua, Value};

use crate::reload::{self, Kind};
use crate::store::{self, ViewId};
use crate::view::LuaView;

/// Integer handle Lua uses for a window.
pub type WindowId = u64;

pub(crate) struct WindowSpec {
    pub id: WindowId,
    pub title: String,
    pub width: f32,
    pub height: f32,
    pub render: Function,
    pub options: crate::window::Options,
}

pub(crate) enum Command {
    OpenWindow(WindowSpec),
    Notify(WindowId),
    /// A `gpui.api.win_*` call (see [`crate::window`]).
    Window(WindowId, crate::window::Action),
    /// Focus the element with this id, or nothing.
    Focus(WindowId, Option<String>),
    /// The Lua key bindings changed (see [`crate::keymap`]).
    SyncKeymap,
    Quit,
    Schedule(Function),
    Defer(Function, Duration),
    /// A host callback queued with [`crate::with_app`].
    App(Box<dyn FnOnce(&mut App)>),
}

#[derive(Default)]
pub(crate) struct Shared {
    next_window: WindowId,
    pub pending: Vec<Command>,
    pub windows: HashMap<WindowId, WeakEntity<LuaView>>,
    /// The views of the live components, by instance id.
    pub components: HashMap<u64, WeakEntity<LuaView>>,
    pub last_component: u64,
    /// The view whose Lua `render` (or `render_item`) is running.
    pub rendering: Option<WeakEntity<LuaView>>,
    /// The gpui windows of `windows`.
    handles: HashMap<WindowId, AnyWindowHandle>,
    /// Windows gpui is still opening.
    opening: HashMap<WindowId, WindowSpec>,
    /// `gpui.api.focus` requests for the window's next frame to finish.
    pub pending_focus: HashMap<WindowId, crate::focus::PendingFocus>,
    /// The running event handler called `ev:stop_propagation()`.
    pub stopped: bool,
    /// How many times each window's view has rendered. A `set_value` or
    /// `scroll_to` call waits for a frame of its window that began after it
    /// (see [`Shared::stamp`]).
    renders: HashMap<WindowId, u64>,
    /// The text of inputs, and pending `gpui.api.set_value` calls.
    pub input_values: crate::input::Values,
    /// Pending `gpui.api.scroll_to` calls.
    pub scrolls: crate::list::Scrolls,
    /// The images that `gpui.ui.img` elements show.
    pub images: crate::image::Images,
    /// What is drawn over the windows, such as the command line.
    pub overlays: crate::overlay::Overlays,
    /// What Lua can ask about the open windows.
    pub wins: crate::window::Wins,
    /// The colors that have names.
    pub theme: crate::theme::Theme,
    /// The element whose handler is running, if a layer can belong to it.
    pub handling: crate::popup::Handling,
}

impl Shared {
    /// What a pending request for `win` records: once a frame of `win` whose
    /// render began after it is there, the stamp is higher.
    pub fn stamp(&self, win: WindowId) -> u64 {
        self.renders.get(&win).copied().unwrap_or(0)
    }

    /// A render of the view of `win` begins.
    pub fn begin_render(&mut self, win: WindowId) {
        *self.renders.entry(win).or_default() += 1;
    }

    pub fn alloc_window(&mut self) -> WindowId {
        self.next_window += 1;
        self.next_window
    }

    pub fn windows_requested(&self) -> u64 {
        self.next_window
    }

    /// A window that gpui has opened, and its root view.
    pub fn window(&self, id: WindowId) -> Option<(AnyWindowHandle, WeakEntity<LuaView>)> {
        let view = self.windows.get(&id)?.clone();
        Some((*self.handles.get(&id)?, view))
    }

    /// The Lua handle of a gpui window, if it is a Lua window.
    pub fn window_id(&self, window: AnyWindowHandle) -> Option<WindowId> {
        let mut handles = self.handles.iter();
        handles.find(|(_, w)| **w == window).map(|(id, _)| *id)
    }

    pub fn is_opening(&self, id: WindowId) -> bool {
        self.opening.contains_key(&id)
    }

    /// Whether gpui is still opening a window.
    pub fn opens_window(&self) -> bool {
        !self.opening.is_empty()
    }

    /// The windows that are open or being opened.
    pub fn usable_windows(&self) -> Vec<WindowId> {
        let open = self.windows.iter();
        let open = open.filter(|(_, view)| view.upgrade().is_some());
        open.map(|(id, _)| *id)
            .chain(self.opening.keys().copied())
            .collect()
    }
}

pub(crate) type SharedRef = Rc<RefCell<Shared>>;

/// The single Lua state plus the command queue shared with the API functions.
/// Cloning is cheap (both halves are reference counted).
#[derive(Clone)]
pub struct Runtime {
    pub(crate) lua: Lua,
    pub(crate) shared: SharedRef,
}

impl Runtime {
    /// Creates the Lua state with the `gpui` global installed. If `root` is
    /// given, it is the runtime path (see [`crate::plugin`]), so
    /// `<root>/lua/` modules are `require`-able. To embed LuaGPUI, use
    /// [`crate::Host`] instead.
    pub fn new(root: Option<&Path>) -> mlua::Result<Self> {
        let lua = Lua::new();
        print_lua_panics(&lua)?;
        let shared: SharedRef = Rc::default();
        lua.set_app_data(shared.clone());
        crate::api::install(&lua)?;
        lua.set_app_data(crate::api::ScriptRoot(root.map(Path::to_path_buf)));
        if let Some(root) = root {
            crate::plugin::set_runtime_paths(&lua, vec![root.to_path_buf()]);
        }
        Ok(Self { lua, shared })
    }

    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Runs a Lua file, then executes what it queued. The commands queued
    /// before an error still run.
    pub fn exec_file(&self, path: &Path, cx: &mut App) -> mlua::Result<()> {
        self.read_system(cx);
        let result = self.source(path);
        self.flush(cx);
        result
    }

    /// Runs a chunk of Lua source, then executes what it queued.
    pub fn exec_lua(&self, chunk: &str, cx: &mut App) -> mlua::Result<()> {
        self.read_system(cx);
        let result = self.lua.load(chunk).set_name("=exec_lua").exec();
        self.flush(cx);
        result
    }

    /// Runs a Lua file without flushing the command queue.
    pub(crate) fn source(&self, path: &Path) -> mlua::Result<()> {
        let src = std::fs::read(path).map_err(|e| {
            mlua::Error::RuntimeError(format!("cannot read {}: {e}", path.display()))
        })?;
        reload::track(&self.lua, path, Kind::Script, &src);
        let result = self
            .lua
            .load(&src[..])
            .set_name(format!("@{}", path.display()))
            .exec();
        reload::script_ran(&self.lua, path, result.is_ok());
        result
    }

    /// Calls a Lua callback, reporting (not propagating) any error.
    pub(crate) fn call_reporting<A: IntoLuaMulti>(
        &self,
        what: &str,
        f: &Function,
        args: A,
    ) -> Option<Value> {
        match f.call::<Value>(args) {
            Ok(v) => Some(v),
            Err(e) => {
                report_error(what, &e);
                None
            }
        }
    }

    /// The re-render rule of event handlers and key bindings: `false` means
    /// "nothing changed, skip the automatic re-render". Errors are reported
    /// (and re-render, since the handler may have changed state first).
    pub(crate) fn wants_render(
        &self,
        what: &dyn Fn() -> String,
        result: mlua::Result<Value>,
    ) -> bool {
        match result {
            Ok(v) => !matches!(v, Value::Boolean(false)),
            Err(e) => {
                report_error(&what(), &e);
                true
            }
        }
    }

    /// Runs an async callback (timer, `gpui.schedule`, `gpui.system`,
    /// coroutine resume): calls `f` reporting errors, re-renders every Lua
    /// window unless `f` returned `false`, then executes what `f` queued. gpui
    /// coalesces the re-renders into the next frame, so this costs at most one
    /// render per window per frame however many callbacks run.
    pub(crate) fn call_async<A: IntoLuaMulti>(
        &self,
        what: &str,
        f: &Function,
        args: A,
        cx: &mut App,
    ) {
        self.async_done(what, f.call(args), cx);
    }

    /// The part of [`Self::call_async`] after the call.
    pub(crate) fn async_done(&self, what: &str, result: mlua::Result<Value>, cx: &mut App) {
        if self.wants_render(&|| what.to_string(), result) {
            self.notify_all(cx);
        }
        self.flush(cx);
    }

    /// Re-renders every open Lua window, but not the components in them whose
    /// props stay the same.
    pub(crate) fn notify_all(&self, cx: &mut App) {
        for view in self.views() {
            // Fails only if the window was closed.
            let _ = view.update(cx, |view, cx| view.invalidate(cx));
        }
    }

    /// Re-renders every open Lua window and every component.
    pub(crate) fn notify_everything(&self, cx: &mut App) {
        self.notify_all(cx);
        let shared = self.shared.borrow();
        let components: Vec<_> = shared.components.values().cloned().collect();
        drop(shared);
        for view in components {
            // Fails only if the component is gone.
            let _ = view.update(cx, |view, cx| view.invalidate(cx));
        }
    }

    /// Calls Lua code that builds elements for `creator`. `reader` is the view
    /// to re-render when something changes that it reads from a store.
    pub(crate) fn rendering<R>(
        &self,
        creator: WeakEntity<LuaView>,
        reader: ViewId,
        f: impl FnOnce() -> R,
    ) -> R {
        let outer = self.shared.borrow_mut().rendering.replace(creator);
        let result = store::reading(&self.lua, reader, f);
        self.shared.borrow_mut().rendering = outer;
        result
    }

    /// The root views of the Lua windows, including closed ones.
    pub(crate) fn views(&self) -> Vec<WeakEntity<LuaView>> {
        let shared = self.shared.borrow();
        shared.windows.values().cloned().collect()
    }

    fn notify(&self, id: WindowId, cx: &mut App) {
        let view = self.shared.borrow().windows.get(&id).cloned();
        if let Some(view) = view {
            // Fails only if the window was closed; nothing to redraw then.
            let _ = view.update(cx, |view, cx| view.invalidate(cx));
        }
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.shared.borrow().pending.is_empty()
    }

    /// Executes queued commands. Must be called with the `App` after every
    /// entry into Lua from gpui.
    pub fn flush(&self, cx: &mut App) {
        loop {
            // Take the queue first: executing a command may run Lua, which may
            // queue more commands.
            let commands = std::mem::take(&mut self.shared.borrow_mut().pending);
            if commands.is_empty() {
                break;
            }
            for command in commands {
                self.execute(command, cx);
            }
        }
    }

    fn execute(&self, command: Command, cx: &mut App) {
        match command {
            Command::OpenWindow(spec) => self.open_window(spec, cx),
            Command::Notify(id) => self.notify(id, cx),
            Command::Window(id, action) => crate::window::execute(self, id, action, cx),
            Command::Focus(id, target) => crate::focus::request(self, id, target, cx),
            Command::SyncKeymap => crate::keymap::sync(self, cx),
            Command::Quit => crate::window::quit(self, cx),
            Command::App(f) => f(cx),
            Command::Schedule(f) => {
                let rt = self.clone();
                cx.defer(move |cx| rt.call_async("gpui.schedule callback", &f, (), cx));
            }
            Command::Defer(f, delay) => {
                let rt = self.clone();
                let timer = cx.background_executor().timer(delay);
                cx.spawn(async move |cx| {
                    timer.await;
                    cx.update(|cx| rt.call_async("gpui.defer_fn callback", &f, (), cx));
                })
                .detach();
            }
        }
    }

    /// Opens a window, or if it is already open (see
    /// [`crate::reload::window_handle`]), gives it the new render function
    /// and title.
    fn open_window(&self, spec: WindowSpec, cx: &mut App) {
        let open = {
            let shared = self.shared.borrow();
            let view = shared.windows.get(&spec.id).and_then(|v| v.upgrade());
            let view = view.filter(|_| !shared.wins.is_closing(spec.id));
            view.zip(shared.handles.get(&spec.id).copied())
        };
        if let Some((view, window)) = open {
            view.update(cx, |view, cx| {
                view.set_window_render(spec.render);
                view.invalidate(cx);
            });
            crate::window::reopened(self, spec.id, &spec.title, spec.options, cx);
            // Deferred: the window is borrowed if one of its handlers runs.
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.set_window_title(&spec.title));
            });
            return;
        }
        let id = spec.id;
        let options = spec
            .options
            .to_gpui(&spec.title, (spec.width, spec.height), cx);
        let activate = spec.options.takes_focus();
        // gpui opens windows asynchronously. If this one is opened again before
        // it exists, only its spec changes.
        let replaced = {
            let mut shared = self.shared.borrow_mut();
            // An earlier window with this handle is gone: what is asked for from
            // now on waits for the new one.
            shared.windows.remove(&id);
            shared.handles.remove(&id);
            shared.wins.drop_waiting(id);
            shared.opening.insert(id, spec)
        };
        if replaced.is_some() {
            return;
        }
        let rt = self.clone();
        let task = cx.open_window(options, move |window, cx| {
            let spec = rt.shared.borrow_mut().opening.remove(&id);
            let spec = spec.expect("the spec of an opening window");
            window.set_window_title(&spec.title);
            crate::theme::follow(&rt, window);
            let view = cx.new(|cx| {
                crate::focus::tab_navigation(&rt, id, window, cx);
                crate::window::opened(&rt, id, spec.title, spec.options, window, cx);
                LuaView::window(rt.clone(), id, spec.render, cx)
            });
            let mut shared = rt.shared.borrow_mut();
            shared.windows.insert(id, view.downgrade());
            shared.handles.insert(id, window.window_handle());
            drop(shared);
            view
        });
        let shared = self.shared.clone();
        cx.spawn(async move |_| {
            if let Err(e) = task.await {
                let failed = shared.borrow_mut().opening.remove(&id);
                drop(failed);
                shared.borrow_mut().wins.drop_waiting(id);
                print_err!("luagpui: failed to open window: {e:#}");
            }
        })
        .detach();
        if activate {
            cx.activate(true);
        }
    }
}

/// `eprintln!`, except that it doesn't panic if stderr can't be written, e.g.
/// because it is a pipe that nobody reads any more. gpui calls us from system
/// callbacks, where a panic aborts the app, here without a word.
macro_rules! print_err {
    ($($arg:tt)*) => {{
        // Tests want the captured output.
        #[cfg(test)]
        eprintln!($($arg)*);
        #[cfg(not(test))]
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), $($arg)*);
        }
    }};
}
pub(crate) use print_err;

/// LuaJIT calls `exit(1)` on an error that no protected call can catch, such
/// as running out of memory in the wrong place. The app would vanish silently:
/// mlua sets no panic function, unlike LuaJIT's `luaL_newstate`. This does.
fn print_lua_panics(lua: &Lua) -> mlua::Result<()> {
    unsafe extern "C-unwind" fn panic(state: *mut mlua::lua_State) -> std::ffi::c_int {
        // SAFETY: Lua passes its state with the error message on top. Reading
        // it converts and allocates nothing if it is a string.
        let message = unsafe {
            if mlua::ffi::lua_type(state, -1) == mlua::ffi::LUA_TSTRING {
                let text = mlua::ffi::lua_tolstring(state, -1, std::ptr::null_mut());
                std::ffi::CStr::from_ptr(text).to_string_lossy()
            } else {
                "(no message)".into()
            }
        };
        print_err!("luagpui: fatal Lua error outside a protected call, exiting: {message}");
        0
    }
    // SAFETY: `lua_atpanic` only stores the function: it raises no error, and
    // the state isn't kept.
    unsafe {
        lua.exec_raw((), |state| {
            mlua::ffi::lua_atpanic(state, panic);
        })
    }
}

/// Prints a Lua error (message + traceback, which mlua includes) to stderr.
/// Never panics, even if stderr is closed.
pub fn report_error(context: &str, err: &mlua::Error) {
    print_err!("luagpui: error in {context}:\n{err}\n");
    #[cfg(test)]
    REPORTED.with(|r| r.borrow_mut().push(format!("{context}: {err}")));
}

#[cfg(test)]
thread_local! {
    /// Errors passed to [`report_error`] on this thread, for tests.
    pub(crate) static REPORTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Takes the errors reported on this thread so far (for tests).
#[cfg(test)]
pub(crate) fn take_reported() -> Vec<String> {
    REPORTED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}
