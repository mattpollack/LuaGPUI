//! Hot reload: run changed Lua files again without closing windows.
//!
//! ```text
//! gpui.api.reload(module?)   reload one module, or every loaded file
//! :Reload [module]           the same, as a user command (added by Host)
//! gpui.g                     a table reloads never touch (like vim.g)
//! ```
//!
//! [`crate::watch`] triggers the same reload when a file changes on disk.
//!
//! Every file LuaGPUI loads is tracked: *modules* (found by the runtime path
//! searcher in [`crate::plugin`]) and *scripts* (`init.lua`, `plugin/*.lua`,
//! [`Runtime::exec_file`]). A reload `require`s modules again, then runs
//! scripts again. Code that holds on to the old version is dealt with thus:
//!
//! * **Old module tables forward to the new one.** `local ui = require("ui")`
//!   in a file that isn't reloaded keeps working: the old table is emptied and
//!   gets a metatable that reads and writes the new table. So `ui.view()` is
//!   the new `view`. See [`forward`].
//! * **Windows whose `render` is a module's function** (`render = ui.view`)
//!   are switched to the new module's function of the same name. So are key
//!   bindings and menu items.
//! * **Windows are reused.** `open_window` in a reloaded file gets the window
//!   that the same call opened before (the n-th `open_window` made while
//!   loading a file), with the new `render` and title. `opts.id` names a
//!   window explicitly. See [`window_handle`].
//! * **Components** keep their state. A `gpui.component` call in a reloaded
//!   file gives the definition that the same call made before its new
//!   functions, and every component re-renders. See [`crate::component`].
//! * **Autocmds** created by the old version of a file are removed.
//!
//! A file that fails to load changes nothing: its old module, components, user
//! commands, key bindings, menus and theme are put back, what it queued is dropped, and the error is reported and shown over every window
//! until a reload succeeds. Failed files are tried again on every reload.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div,
    relative,
};
use mlua::{Function, Lua, Table, Value};

use crate::api::{located, push, shared};
use crate::autocmd;
use crate::command;
use crate::component;
use crate::element::rt_err;
use crate::keymap;
use crate::menu;
use crate::overlay::without_traceback;
use crate::runtime::{Command, Runtime, WindowId, print_err, report_error};
use crate::theme::{self, Builtin, Palette};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Loaded by `require(name)`.
    Module(String),
    Script,
}

#[derive(Clone, Debug)]
struct LoadedFile {
    /// Canonical, so it compares equal to the paths a file watcher reports.
    path: PathBuf,
    kind: Kind,
    /// Hash of the source that was last loaded (or tried).
    hash: u64,
    /// The last attempt to load it failed.
    failed: bool,
}

impl LoadedFile {
    fn label(&self) -> String {
        match &self.kind {
            Kind::Module(name) => format!("module '{name}'"),
            Kind::Script => self.path.display().to_string(),
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
enum WindowKey {
    /// `open_window({ id = ... })`.
    Id(String),
    /// The n-th `open_window` without an id made while loading a file.
    Nth(PathBuf, u32),
}

/// Lua app data of this module.
#[derive(Default)]
pub(crate) struct ReloadState {
    /// In the order they were first loaded.
    files: Vec<LoadedFile>,
    windows: HashMap<WindowKey, WindowId>,
    /// Windows opened so far by the current load of each file.
    opened: HashMap<PathBuf, u32>,
    /// Module name to the set (weak keys) of its replaced tables.
    old_tables: HashMap<String, Table>,
    /// What went wrong in the last reload, shown over every window.
    error: Option<SharedString>,
    running: bool,
}

/// What to reload. Files whose last load failed are always retried too.
pub(crate) enum Target {
    /// Every loaded file, and new `plugin/*.lua` files.
    All,
    Module(String),
    /// Those of these files whose contents differ from what is loaded.
    Changed(Vec<PathBuf>),
}

pub(crate) fn install(lua: &Lua, gpui: &Table, api: &Table) -> mlua::Result<()> {
    lua.set_app_data(ReloadState::default());
    gpui.set("g", lua.create_table()?)?;
    api.set(
        "reload",
        lua.create_function(|lua, module: Option<String>| {
            queue_reload(lua, module).map_err(|e| located(lua, e))
        })?,
    )
}

/// Defines `:Reload [module]`.
pub(crate) fn install_command(lua: &Lua) -> mlua::Result<()> {
    lua.load(
        r#"
        gpui.api.create_user_command("Reload", function(ev)
          gpui.api.reload(ev.fargs[1])
        end, { desc = "Reload Lua files: Reload [module]" })
        "#,
    )
    .set_name("=luagpui.reload")
    .exec()
}

fn queue_reload(lua: &Lua, module: Option<String>) -> mlua::Result<()> {
    if state(lua, |s| s.running) {
        // Otherwise an init.lua that calls reload() would loop forever.
        return Err(rt_err("reload: a reload is already running".into()));
    }
    let target = match module {
        None => Target::All,
        Some(name) => {
            let tracked = state(lua, |s| {
                s.files.iter().any(|f| f.kind == Kind::Module(name.clone()))
            });
            if !tracked || !is_live(&package_loaded(lua)?.raw_get(name.as_str())?) {
                return Err(rt_err(format!(
                    "reload: '{name}' is not a loaded module of the runtime path"
                )));
            }
            Target::Module(name)
        }
    };
    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    // Queued, so no Lua code is replaced while it runs.
    push(
        lua,
        Command::App(Box::new(move |cx| rt.reload_target(target, cx))),
    );
    Ok(())
}

/// Never call Lua inside `f`: the state is borrowed.
fn state<R>(lua: &Lua, f: impl FnOnce(&mut ReloadState) -> R) -> R {
    f(&mut lua
        .app_data_mut::<ReloadState>()
        .expect("luagpui reload state missing"))
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn hash(src: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    src.hash(&mut hasher);
    hasher.finish()
}

/// Records that `path` is about to be loaded from `src`.
pub(crate) fn track(lua: &Lua, path: &Path, kind: Kind, src: &[u8]) {
    let path = canonical(path);
    let hash = hash(src);
    component::begin_load(lua, &path);
    state(lua, |s| {
        let known = s.files.iter_mut().find(|f| match &kind {
            Kind::Module(_) => f.kind == kind,
            Kind::Script => f.kind == kind && f.path == path,
        });
        match known {
            Some(file) => {
                file.path = path;
                file.hash = hash;
            }
            None => s.files.push(LoadedFile {
                path,
                kind,
                hash,
                failed: false,
            }),
        }
    });
}

/// Records whether running a script worked.
pub(crate) fn script_ran(lua: &Lua, path: &Path, ok: bool) {
    set_failed(lua, &canonical(path), &Kind::Script, !ok);
}

fn set_failed(lua: &Lua, path: &Path, kind: &Kind, failed: bool) {
    state(lua, |s| {
        for file in &mut s.files {
            if file.path == path && file.kind == *kind {
                file.failed = failed;
            }
        }
    });
}

/// The Lua file being loaded by the code that called into Rust: the innermost
/// main chunk on the stack. `None` in callbacks and render functions.
pub(crate) fn loading_file(lua: &Lua) -> Option<PathBuf> {
    // Level 0 is the Rust function itself.
    for level in 1.. {
        let main = lua.inspect_stack(level, |debug| {
            let source = debug.source();
            (source.what == "main").then(|| source.source.map(|s| s.into_owned()))
        })?;
        if let Some(source) = main {
            return Some(canonical(Path::new(source?.strip_prefix('@')?)));
        }
    }
    None
}

/// The handle for an `open_window` call: that of the window this call
/// (re)opens, or a new one.
pub(crate) fn window_handle(lua: &Lua, id: Option<String>) -> WindowId {
    let file = match id {
        Some(_) => None,
        None => loading_file(lua),
    };
    let shared = shared(lua);
    let alloc = || shared.borrow_mut().alloc_window();
    state(lua, |s| {
        let key = match (id, file) {
            (Some(id), _) => WindowKey::Id(id),
            (None, Some(file)) => {
                let n = s.opened.entry(file.clone()).or_default();
                *n += 1;
                WindowKey::Nth(file, *n)
            }
            (None, None) => return alloc(),
        };
        *s.windows.entry(key).or_insert_with(alloc)
    })
}

/// Puts the last reload's error, if any, over a window's content. The old
/// code still runs underneath, and most of it stays visible: a long message
/// loses its end, not its start.
pub(crate) fn with_error(lua: &Lua, content: AnyElement, palette: &Palette) -> AnyElement {
    let Some(error) = state(lua, |s| s.error.clone()) else {
        return content;
    };
    div()
        .relative()
        .size_full()
        .child(content)
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .max_h(relative(0.6))
                .overflow_hidden()
                .p_3()
                .text_sm()
                .debug_selector(|| "reload-error".into())
                .bg(palette.get(Builtin::ErrorSurface))
                .text_color(palette.get(Builtin::Error))
                .child("Lua reload error, still running the old code (see stderr):")
                .child(error),
        )
        .into_any_element()
}

fn package_loaded(lua: &Lua) -> mlua::Result<Table> {
    lua.globals().get::<Table>("package")?.get("loaded")
}

/// Whether a `package.loaded` value is a loaded module. LuaJIT leaves a light
/// userdata there when a module raised an error while loading.
fn is_live(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::LightUserData(_))
}

/// Turns `old`, a replaced module table, into a stand-in for `new`: emptied,
/// with a metatable that forwards reads and writes. Metafields (`__index`,
/// `__tostring`, ...) are copied, since Lua reads those raw: objects made with
/// `setmetatable(obj, M)` get the new methods.
fn forward(lua: &Lua, old: &Table, new: &Table) -> mlua::Result<()> {
    old.clear()?;
    for pair in new.pairs::<Value, Value>() {
        let (key, value) = pair?;
        if let Value::String(name) = &key
            && name.as_bytes().starts_with(b"__")
        {
            old.raw_set(key, value)?;
        }
    }
    let meta = lua.create_table()?;
    if let Some(new_meta) = new.metatable() {
        for pair in new_meta.pairs::<Value, Value>() {
            let (key, value) = pair?;
            meta.raw_set(key, value)?;
        }
    }
    meta.raw_set("__index", new)?;
    meta.raw_set("__newindex", new)?;
    old.set_metatable(Some(meta))
}

/// Whether `table` is still in use as something else than the old version of
/// the module being replaced: another module, or state in `gpui.g`.
fn is_shared(lua: &Lua, table: &Table) -> mlua::Result<bool> {
    let g: Value = lua.globals().get::<Table>("gpui")?.raw_get("g")?;
    if g.as_table() == Some(table) {
        return Ok(true);
    }
    for holder in [Some(package_loaded(lua)?), g.as_table().cloned()] {
        for pair in holder.iter().flat_map(|t| t.pairs::<Value, Value>()) {
            if pair?.1.as_table() == Some(table) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Runtime {
    /// Reloads every loaded Lua file, as `gpui.api.reload()` does: modules
    /// first, then `init.lua` and the plugins. Errors are reported to stderr
    /// and shown in the windows; the old code of a failed file keeps running.
    pub fn reload(&self, cx: &mut App) {
        self.reload_target(Target::All, cx);
    }

    /// The error shown over the windows, if the last reload failed.
    #[cfg(test)]
    pub(crate) fn reload_error(&self) -> Option<SharedString> {
        state(&self.lua, |s| s.error.clone())
    }

    pub(crate) fn reload_target(&self, target: Target, cx: &mut App) {
        if state(&self.lua, |s| std::mem::replace(&mut s.running, true)) {
            return;
        }
        let result = self.reload_inner(target, cx);
        state(&self.lua, |s| s.running = false);
        if let Err(e) = result {
            report_error("reload", &e);
        }
        self.notify_everything(cx);
        self.flush(cx);
    }

    fn reload_inner(&self, target: Target, cx: &mut App) -> mlua::Result<()> {
        let lua = &self.lua;
        let loaded = package_loaded(lua)?;
        let log = matches!(target, Target::Changed(_));
        let files = self.select(target);
        if files.is_empty() {
            return Ok(());
        }
        state(lua, |s| {
            for file in &files {
                s.opened.remove(&file.path);
            }
        });
        let mark = autocmd::last_id(lua);
        let mut done: Vec<&LoadedFile> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut finish = |file, result: mlua::Result<()>| {
            let failed = result.is_err();
            self.finish_file(file, mark, failed);
            match result {
                Ok(()) => done.push(file),
                Err(e) => {
                    report_error(&format!("reload of {}", file.label()), &e);
                    errors.push(without_traceback(&e.to_string())); // stderr has it
                }
            }
        };

        // Modules. Forget them all first, so that they load each other's new
        // versions. The last loaded goes first: usually a dependency of the
        // earlier ones, so when it fails they get its old version.
        let mut modules = Vec::new();
        for file in files.iter().rev() {
            if let Kind::Module(name) = &file.kind {
                let old: Value = loaded.raw_get(name.as_str())?;
                loaded.raw_set(name.as_str(), Value::Nil)?;
                // A module that isn't loaded is only forgotten (it may have
                // failed): the code that wants it requires it.
                if is_live(&old) {
                    modules.push((file, name, old));
                } else if log {
                    print_err!("luagpui: changed {}", file.path.display());
                }
            }
        }
        for (file, name, old) in modules {
            let result = self.load_module(&loaded, name, &old, cx);
            if result.is_err() {
                loaded.raw_set(name.as_str(), old)?;
            }
            finish(file, result);
        }

        for file in files.iter().filter(|f| f.kind == Kind::Script) {
            let result = self.load_or_undo(|| self.source(&file.path))?;
            finish(file, result);
        }

        // Clear the marks failed modules left, or they could never load again.
        let names = state(lua, |s| {
            s.files.iter().map(|f| f.kind.clone()).collect::<Vec<_>>()
        });
        for kind in names {
            if let Kind::Module(name) = kind
                && !is_live(&loaded.raw_get(name.as_str())?)
            {
                loaded.raw_set(name, Value::Nil)?;
            }
        }

        let error = (!errors.is_empty()).then(|| errors.join("\n\n").into());
        state(lua, |s| s.error = error);
        if log {
            for file in &done {
                print_err!("luagpui: reloaded {}", file.path.display());
            }
        }
        if !done.is_empty() {
            let paths = done.iter().map(|f| f.path.display().to_string());
            let names = done.iter().filter_map(|f| match &f.kind {
                Kind::Module(name) => Some(name.as_str()),
                Kind::Script => None,
            });
            let data = lua.create_table()?;
            data.set("files", lua.create_sequence_from(paths)?)?;
            data.set("modules", lua.create_sequence_from(names)?)?;
            self.fire(autocmd::LUA_RELOAD, &data);
        }
        Ok(())
    }

    /// The files `target` stands for, in load order.
    fn select(&self, target: Target) -> Vec<LoadedFile> {
        let mut known = state(&self.lua, |s| s.files.clone());
        // A deleted file keeps its loaded code.
        known.retain(|f| f.path.is_file());
        let new_scripts = |wanted: &dyn Fn(&Path) -> bool| -> Vec<LoadedFile> {
            crate::plugin::plugin_files(&self.runtime_paths())
                .iter()
                .map(|p| canonical(p))
                .filter(|p| wanted(p))
                .filter(|p| !known.iter().any(|f| f.path == *p))
                .map(|path| LoadedFile {
                    path,
                    kind: Kind::Script,
                    hash: 0,
                    failed: false,
                })
                .collect()
        };
        match target {
            Target::All => {
                let new = new_scripts(&|_| true);
                known.extend(new);
                known
            }
            Target::Module(name) => {
                known.retain(|f| f.failed || f.kind == Kind::Module(name.clone()));
                known
            }
            Target::Changed(paths) => {
                // Editors touch files without changing them, and watchers
                // report old changes: go by the contents.
                let changed: HashMap<PathBuf, u64> = paths
                    .iter()
                    .filter_map(|p| Some((canonical(p), hash(&std::fs::read(p).ok()?))))
                    .filter(|(path, hash)| {
                        !known.iter().any(|f| f.path == *path && f.hash == *hash)
                    })
                    .collect();
                if changed.is_empty() {
                    return Vec::new();
                }
                let new = new_scripts(&|p| changed.contains_key(p));
                known.retain(|f| f.failed || changed.contains_key(&f.path));
                state(&self.lua, |s| {
                    for file in &mut s.files {
                        if let Some(hash) = changed.get(&file.path) {
                            file.hash = *hash;
                        }
                    }
                });
                known.extend(new);
                known
            }
        }
    }

    fn finish_file(&self, file: &LoadedFile, mark: u64, failed: bool) {
        set_failed(&self.lua, &file.path, &file.kind, failed);
        autocmd::settle(&self.lua, &file.path, mark, failed);
    }

    /// Runs `load`. If it fails, undoes its user commands, key bindings, menus, theme
    /// changes and component definitions, and drops what it queued. The outer error is about undoing, not `load`'s.
    fn load_or_undo(
        &self,
        load: impl FnOnce() -> mlua::Result<()>,
    ) -> mlua::Result<mlua::Result<()>> {
        let (queued, texts, scrolls) = {
            let s = self.shared.borrow();
            (
                s.pending.len(),
                s.input_values.pending.clone(),
                s.scrolls.clone(),
            )
        };
        let commands = command::snapshot(&self.lua)?;
        let keymaps = keymap::snapshot(&self.lua)?;
        let menus = menu::snapshot(&self.lua)?;
        let components = component::snapshot(&self.lua);
        let theme = theme::snapshot(&self.lua);
        let result = load();
        if result.is_err() {
            command::restore(&self.lua, commands)?;
            keymap::restore(&self.lua, keymaps)?;
            menu::restore(&self.lua, menus)?;
            component::restore(&self.lua, components);
            theme::restore(&self.lua, theme);
            let dropped = self.shared.borrow_mut().pending.split_off(queued);
            // The keymap queues this once until it runs, so losing it would
            // stop every later sync.
            let (keep, dropped): (Vec<_>, Vec<_>) = dropped
                .into_iter()
                .partition(|c| matches!(c, Command::SyncKeymap));
            {
                // set_value and scroll_to calls wait here, not in the queue.
                let mut s = self.shared.borrow_mut();
                s.pending.extend(keep);
                s.input_values.pending = texts;
                s.scrolls = scrolls;
            }
            drop(dropped);
        }
        Ok(result)
    }

    /// `require`s a forgotten module and moves the users of its `old` value to
    /// the new one.
    fn load_module(
        &self,
        loaded: &Table,
        name: &str,
        old: &Value,
        cx: &mut App,
    ) -> mlua::Result<()> {
        // Another reloaded module may have loaded it already.
        if !is_live(&loaded.raw_get(name)?) {
            loaded.raw_set(name, Value::Nil)?;
            let require: Function = self.lua.globals().get("require")?;
            self.load_or_undo(|| require.call::<Value>(name).map(drop))??;
        }
        let new: Value = loaded.raw_get(name)?;
        self.repoint_windows(old, &new, cx);
        let (Value::Table(old), Value::Table(new)) = (old, &new) else {
            return Ok(());
        };
        if old == new || is_shared(&self.lua, old)? {
            return Ok(());
        }
        // Point every older version straight at the new one: chained
        // metatables would grow with each reload, and LuaJIT limits them.
        let versions = match state(&self.lua, |s| s.old_tables.get(name).cloned()) {
            Some(versions) => versions,
            None => {
                let versions = self.lua.create_table()?;
                let meta = self.lua.create_table()?;
                meta.set("__mode", "k")?;
                versions.set_metatable(Some(meta))?;
                state(&self.lua, |s| {
                    s.old_tables.insert(name.to_string(), versions.clone())
                });
                versions
            }
        };
        versions.raw_set(old, true)?;
        let tables = versions
            .pairs::<Table, Value>()
            .map(|pair| Ok(pair?.0))
            .collect::<mlua::Result<Vec<_>>>()?;
        for table in tables.iter().filter(|t| *t != new) {
            forward(&self.lua, table, new)?;
        }
        Ok(())
    }

    /// Windows opened with `render = module.fn` (or `render = module`, for a
    /// module that is a function) hold the old function: give them the new one.
    fn repoint_windows(&self, old: &Value, new: &Value, cx: &mut App) {
        let replacement = |render: &Function| -> Option<Function> {
            match (old, new) {
                (Value::Function(old), Value::Function(new)) if old == render => Some(new.clone()),
                (Value::Table(old), Value::Table(new)) => {
                    let (key, _) = old
                        .pairs::<Value, Value>()
                        .filter_map(Result::ok)
                        .find(|(_, v)| v.as_function() == Some(render))?;
                    new.get(key).ok()
                }
                _ => None,
            }
        };
        for view in self.views() {
            // Fails only if the window was closed.
            let _ = view.update(cx, |view, _| {
                if let Some(render) = view.window_render().and_then(&replacement) {
                    view.set_window_render(render);
                }
            });
        }
        keymap::repoint(&self.lua, &replacement);
        menu::repoint(self, &replacement);
        crate::window::repoint(self, replacement);
    }
}
