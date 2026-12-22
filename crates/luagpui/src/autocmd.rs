//! Event hooks, after Neovim's `nvim_create_autocmd`.
//!
//! ```text
//! gpui.api.create_autocmd(event, opts) -> id   opts: callback (required), desc
//! gpui.api.del_autocmd(id)
//! ```
//!
//! The callback receives `{ id, event, data }`, where `data` depends on the
//! event. As in Neovim, a callback that returns `true` deletes its autocmd.
//! New events go in [`EVENTS`] and are fired with [`Runtime::fire`].
//!
//! An autocmd created while a file is being loaded belongs to that file:
//! reloading the file removes it (the new code creates it again), so autocmds
//! don't pile up. See [`crate::reload`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mlua::{Function, Lua, Table, Value};

use crate::api::located;
use crate::element::rt_err;
use crate::reload;
use crate::runtime::{Runtime, report_error};

/// Fired after files were reloaded. `data`: `{ files, modules }`.
pub(crate) const LUA_RELOAD: &str = "LuaReload";

/// Fired after the appearance, the theme or a color changed. `data`:
/// `{ appearance, theme }`.
pub(crate) const THEME_CHANGED: &str = "ThemeChanged";

/// The window events, fired by [`crate::window`]. `data`: `{ win }`, and the new
/// `x, y` or `width, height`.
pub(crate) const WIN_NEW: &str = "WinNew";
pub(crate) const WIN_CLOSED: &str = "WinClosed";
pub(crate) const WIN_ENTER: &str = "WinEnter";
pub(crate) const WIN_LEAVE: &str = "WinLeave";
pub(crate) const WIN_MOVED: &str = "WinMoved";
pub(crate) const WIN_RESIZED: &str = "WinResized";

const EVENTS: &[&str] = &[
    LUA_RELOAD,
    THEME_CHANGED,
    WIN_NEW,
    WIN_CLOSED,
    WIN_ENTER,
    WIN_LEAVE,
    WIN_MOVED,
    WIN_RESIZED,
];

struct Autocmd {
    event: &'static str,
    callback: Function,
    /// The file that was being loaded when this was created.
    owner: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Autocmds {
    last_id: u64,
    /// By id, so in creation order.
    list: BTreeMap<u64, Autocmd>,
}

pub(crate) fn install(lua: &Lua, api: &Table) -> mlua::Result<()> {
    lua.set_app_data(Autocmds::default());
    api.set(
        "create_autocmd",
        lua.create_function(|lua, (event, opts): (String, Table)| {
            create(lua, &event, opts).map_err(|e| located(lua, e))
        })?,
    )?;
    api.set(
        "del_autocmd",
        lua.create_function(|lua, id: u64| {
            let removed = with(lua, |a| a.list.remove(&id));
            match removed {
                Some(_) => Ok(()),
                None => Err(located(
                    lua,
                    rt_err(format!("del_autocmd: no autocmd with id {id}")),
                )),
            }
        })?,
    )
}

fn with<R>(lua: &Lua, f: impl FnOnce(&mut Autocmds) -> R) -> R {
    f(&mut lua
        .app_data_mut::<Autocmds>()
        .expect("luagpui autocmd table missing"))
}

fn create(lua: &Lua, event: &str, opts: Table) -> mlua::Result<u64> {
    let event = EVENTS.iter().find(|e| **e == event).ok_or_else(|| {
        rt_err(format!(
            "create_autocmd: unknown event '{event}' (expected one of: {})",
            EVENTS.join(", ")
        ))
    })?;
    let mut callback = None;
    for pair in opts.pairs::<String, Value>() {
        let (key, value) = pair?;
        match key.as_str() {
            "callback" => callback = Some(lua.unpack::<Function>(value)?),
            // Checked, but nothing lists autocmds yet.
            "desc" => drop(crate::text::option("create_autocmd", "desc", &value)?),
            other => return Err(rt_err(format!("create_autocmd: unknown option '{other}'"))),
        }
    }
    let callback = callback
        .ok_or_else(|| rt_err("create_autocmd: opts.callback (function) is required".into()))?;
    let owner = reload::loading_file(lua);
    Ok(with(lua, |a| {
        a.last_id += 1;
        a.list.insert(
            a.last_id,
            Autocmd {
                event,
                callback,
                owner,
            },
        );
        a.last_id
    }))
}

/// The newest autocmd id, to tell old autocmds from new ones after a reload.
pub(crate) fn last_id(lua: &Lua) -> u64 {
    with(lua, |a| a.last_id)
}

/// After reloading `file`: removes the autocmds its old version created (the
/// ids up to `mark`), or if the reload `failed`, the ones the new version did.
pub(crate) fn settle(lua: &Lua, file: &Path, mark: u64, failed: bool) {
    let removed: Vec<Autocmd> = with(lua, |a| {
        a.list
            .extract_if(.., |id, c| {
                c.owner.as_deref() == Some(file) && (*id > mark) == failed
            })
            .map(|(_, c)| c)
            .collect()
    });
    drop(removed);
}

impl Runtime {
    /// Calls the autocmds of `event`, reporting their errors. Doesn't flush.
    /// Returns whether to re-render: `true` unless each returned `false` (or
    /// there are none).
    pub(crate) fn fire(&self, event: &'static str, data: &Table) -> bool {
        let mut redraw = false;
        // Copied out: callbacks may create and delete autocmds.
        let callbacks: Vec<(u64, Function)> = with(&self.lua, |a| {
            a.list
                .iter()
                .filter(|(_, c)| c.event == event)
                .map(|(id, c)| (*id, c.callback.clone()))
                .collect()
        });
        let what = format!("{event} autocmd");
        for (id, callback) in callbacks {
            let ev = || -> mlua::Result<Table> {
                let ev = self.lua.create_table()?;
                ev.set("id", id)?;
                ev.set("event", event)?;
                ev.set("data", data)?;
                Ok(ev)
            };
            match ev() {
                Ok(ev) => {
                    let result = self.call_reporting(&what, &callback, ev);
                    redraw |= !matches!(result, Some(Value::Boolean(false)));
                    if let Some(Value::Boolean(true)) = result {
                        let removed = with(&self.lua, |a| a.list.remove(&id));
                        drop(removed);
                    }
                }
                Err(e) => report_error(&what, &e),
            }
        }
        redraw
    }
}
