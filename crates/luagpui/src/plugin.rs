//! Neovim-style runtime path: `require` searches `<dir>/lua/` of every
//! runtime path entry, and startup sources every `<dir>/plugin/*.lua`.
//!
//! ```text
//! gpui.api.list_runtime_paths() -> { dir, ... }
//! ```
//!
//! The runtime path is an ordered list of directories. Like Neovim's
//! `runtimepath`, the app's own directory (the one holding `init.lua`) comes
//! first, then the directories the host added with
//! [`Host::runtime_path`](crate::Host::runtime_path).

use std::path::{Path, PathBuf};

use gpui::App;
use mlua::{Function, Lua, Table, Value};

use crate::reload::{self, Kind};
use crate::runtime::{Runtime, report_error};

/// The runtime path, kept in the Lua state's app data so the `require`
/// searcher always sees the current list.
#[derive(Default)]
pub(crate) struct RuntimePath(pub Vec<PathBuf>);

pub(crate) fn install(lua: &Lua, api: &Table) -> mlua::Result<()> {
    lua.set_app_data(RuntimePath::default());
    api.set(
        "list_runtime_paths",
        lua.create_function(|lua, ()| {
            let paths: Vec<String> = runtime_paths(lua)
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            lua.create_sequence_from(paths)
        })?,
    )?;

    // Put our searcher right after package.preload, ahead of package.path,
    // so modules on the runtime path win (as in Neovim).
    let searcher = lua.create_function(search_runtime_path)?;
    let insert: Function = lua
        .load(
            r#"
            local searcher = ...
            table.insert(package.loaders or package.searchers, 2, searcher)
            "#,
        )
        .set_name("=luagpui.plugin")
        .into_function()?;
    insert.call::<()>(searcher)
}

pub(crate) fn runtime_paths(lua: &Lua) -> Vec<PathBuf> {
    lua.app_data_ref::<RuntimePath>()
        .map(|rtp| rtp.0.clone())
        .unwrap_or_default()
}

pub(crate) fn set_runtime_paths(lua: &Lua, paths: Vec<PathBuf>) {
    lua.set_app_data(RuntimePath(paths));
}

/// The `package.loaders` entry: `require("a.b")` tries `<dir>/lua/a/b.lua`
/// and `<dir>/lua/a/b/init.lua` for each runtime path entry in order.
fn search_runtime_path(lua: &Lua, name: String) -> mlua::Result<Value> {
    let rel = name.replace('.', "/");
    let mut tried = String::new();
    for dir in runtime_paths(lua) {
        let lua_dir = dir.join("lua");
        for candidate in [
            lua_dir.join(format!("{rel}.lua")),
            lua_dir.join(&rel).join("init.lua"),
        ] {
            if candidate.is_file() {
                let loader = load_module(lua, &name, &candidate)?;
                return Ok(Value::Function(loader));
            }
            tried.push_str(&format!("\n\tno file '{}'", candidate.display()));
        }
    }
    Ok(Value::String(lua.create_string(&tried)?))
}

fn load_module(lua: &Lua, name: &str, path: &Path) -> mlua::Result<Function> {
    let src = std::fs::read(path)
        .map_err(|e| mlua::Error::RuntimeError(format!("cannot read {}: {e}", path.display())))?;
    reload::track(lua, path, Kind::Module(name.to_string()), &src);
    lua.load(&src[..])
        .set_name(format!("@{}", path.display()))
        .into_function()
}

/// Every `plugin/*.lua` file of the runtime path: runtime path order first,
/// then alphabetical by file name within each directory.
pub(crate) fn plugin_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for dir in paths {
        let Ok(entries) = std::fs::read_dir(dir.join("plugin")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "lua"))
            .collect();
        files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        all.extend(files);
    }
    all
}

impl Runtime {
    /// The runtime path, in search order.
    pub fn runtime_paths(&self) -> Vec<PathBuf> {
        runtime_paths(&self.lua)
    }

    /// Sources every `plugin/*.lua` of the runtime path (see
    /// [`plugin_files`]) without flushing. An error in one plugin is reported
    /// and the next plugin still loads, as in Neovim. Returns the files that
    /// loaded without error.
    pub(crate) fn source_plugins(&self) -> Vec<PathBuf> {
        let mut loaded = Vec::new();
        for file in plugin_files(&self.runtime_paths()) {
            match self.source(&file) {
                Ok(()) => loaded.push(file),
                Err(e) => report_error(&file.display().to_string(), &e),
            }
        }
        loaded
    }

    /// Sources every `plugin/*.lua` of the runtime path, then runs what the
    /// plugins queued. [`Host::attach`](crate::Host::attach) already does
    /// this at startup; call it yourself only on a runtime made with
    /// [`Host::build`](crate::Host::build).
    pub fn load_plugins(&self, cx: &mut App) -> Vec<PathBuf> {
        let loaded = self.source_plugins();
        self.flush(cx);
        loaded
    }
}
