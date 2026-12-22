//! `gpui.store(initial)`: shared state that knows which views read it.
//!
//! ```lua
//! local cart = gpui.store({ items = 0 })
//! -- in a render function:   cart.items        this view now depends on it
//! -- in a handler:           cart.items = 3    re-renders the views that do
//! ```
//!
//! `store.lua` keeps, for every key, the views whose latest render read it.
//! Lua refers to a view by a number, see [`ViewId`]. This module tells it
//! which view is rendering ([`reading`]), and forgets what a view read when it
//! renders again or is gone ([`forget`]). Setting a key queues a re-render of
//! its readers, like any API function.
//!
//! Hot reload has nothing to do: a store in `gpui.g` is a plain value there,
//! and views keep their numbers.

use gpui::WeakEntity;
use mlua::{Function, Lua, Table};

use crate::api::{push, shared};
use crate::runtime::{Command, Shared, report_error};
use crate::view::LuaView;

/// Lua's number for a view: the id of a component's instance, or a window's
/// handle, negated.
pub(crate) type ViewId = i64;

/// Lua app data of this module.
struct State {
    /// Holds the [`ViewId`] of the rendering view at `[1]`. A table rather
    /// than a function, so that reading a store doesn't call into Rust.
    current: Table,
    /// From `store.lua`.
    forget: Function,
}

pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let current = lua.create_table()?;
    let (store, forget): (Function, Function) = lua
        .load(include_str!("store.lua"))
        .set_name("=gpui.store")
        .call((current.clone(), notify_fn(lua)?))?;
    lua.set_app_data(State { current, forget });
    gpui.set("store", store)
}

fn view(shared: &Shared, id: ViewId) -> Option<WeakEntity<LuaView>> {
    let number = id.unsigned_abs();
    if id < 0 {
        shared.windows.get(&number).cloned()
    } else {
        shared.components.get(&number).cloned()
    }
}

/// The Lua function `notify(id)`, which queues a re-render of a view.
pub(crate) fn notify_fn(lua: &Lua) -> mlua::Result<Function> {
    lua.create_function(|lua, id: ViewId| {
        let shared = shared(lua);
        push(
            lua,
            Command::App(Box::new(move |cx| {
                let view = view(&shared.borrow(), id);
                if let Some(view) = view {
                    // Fails only if the view is gone.
                    let _ = view.update(cx, |view, cx| view.invalidate(cx));
                }
            })),
        );
        Ok(())
    })
}

/// Runs `f`, Lua code that renders for `id`: what it reads from a store, `id`
/// depends on.
pub(crate) fn reading<R>(lua: &Lua, id: ViewId, f: impl FnOnce() -> R) -> R {
    let current = lua
        .app_data_ref::<State>()
        .expect("luagpui store state missing")
        .current
        .clone();
    let set = |id: Option<ViewId>| {
        if let Err(e) = current.raw_set(1, id) {
            report_error("gpui.store", &e);
        }
    };
    let outer = current.raw_get(1).unwrap_or_default();
    set(Some(id));
    let result = f();
    set(outer);
    result
}

/// The view `id` depends on nothing anymore.
pub(crate) fn forget(lua: &Lua, id: ViewId) {
    let forget = lua
        .app_data_ref::<State>()
        .expect("luagpui store state missing")
        .forget
        .clone();
    if let Err(e) = forget.call::<()>(id) {
        report_error("gpui.store", &e);
    }
}
