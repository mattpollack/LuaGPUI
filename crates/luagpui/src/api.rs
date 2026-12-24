//! The `gpui` global: LuaGPUI's equivalent of Neovim's `vim` table.
//!
//! ```text
//! gpui.api.open_window(opts) -> win     low-level functions implemented in Rust
//! gpui.api.win_close(win), win_get_state(win), ...        see crate::window
//! gpui.api.notify(win)                  (like vim.api.*)
//! gpui.api.focus(win, id?)
//! gpui.api.get_value(win, id), set_value(win, id, text)   see crate::input
//! gpui.api.scroll_to(win, id, index, opts?)               see crate::list
//! gpui.api.quit()
//! gpui.keymap.set(context, keys, rhs, opts?)   key bindings, see crate::keymap
//! gpui.menu.set(menus), get, update, default   the menu bar, see crate::menu
//! gpui.ui.div(opts?, children?) -> el   element constructors
//! gpui.ui.text(content, opts?) -> el
//! gpui.ui.img(opts) -> el
//! gpui.ui.svg(opts) -> el
//! gpui.ui.input(opts) -> el             text field, see crate::input
//! gpui.ui.list(opts) -> el              virtualized list, see crate::list
//! gpui.ui.live_picture(opts) -> el      a picture that the host draws, see crate::picture
//! gpui.ui.button, checkbox, switch, radio_group, slider, progress, text_field   see crate::widgets
//! gpui.ui.select, gpui.ui.input_prompt, gpui.cmdline.*, gpui.palette.*   see crate::overlay
//! gpui.component(def) -> fn(props) -> el    stateful component, see crate::component
//! gpui.style(style) -> style            a style parsed once, see crate::style
//! gpui.store(initial) -> store          shared state, see crate::store
//! gpui.theme.*                          light and dark, named colors, see crate::theme
//! gpui.schedule(fn)                     run fn on the next main-loop turn
//! gpui.defer_fn(fn, ms)                 run fn after ms milliseconds
//! gpui.uv.new_timer(), gpui.system(...), gpui.async.*   see crate::async_api
//! gpui.fs.*                             files and paths, see crate::fs
//! gpui.clipboard.*, gpui.dialog.*       see crate::clipboard and crate::dialog
//! gpui.http.*, gpui.json.*              see crate::http and crate::json
//! gpui.ws.*                             see crate::ws
//! gpui.api.reload_image(url)            load a web picture again, see crate::image
//! gpui.api.open_url, open_path, reveal_path   other apps, see crate::open
//! ```
//!
//! Runtime path and user commands live in [`crate::plugin`] and
//! [`crate::command`]; host functions are added by [`crate::Host`].
//!
//! `gpui.g` and `gpui.api.reload` live in [`crate::reload`], and event hooks
//! (`gpui.api.create_autocmd`) in [`crate::autocmd`].

use std::path::PathBuf;
use std::time::Duration;

use mlua::{Function, Lua, LuaString, Table, Value};

use crate::element::{
    Content, Element, ElementDesc, parse_div, parse_img, parse_svg, parse_text, rt_err,
};
use crate::runtime::{Command, SharedRef, WindowId, WindowSpec};
use crate::text::{self, Id};

pub fn install(lua: &Lua) -> mlua::Result<()> {
    let gpui = lua.create_table()?;

    let api = lua.create_table()?;
    api.set(
        "open_window",
        lua.create_function(|lua, opts| open_window(lua, opts).map_err(|e| located(lua, e)))?,
    )?;
    api.set(
        "notify",
        lua.create_function(|lua, win: WindowId| {
            push(lua, Command::Notify(win));
            Ok(())
        })?,
    )?;
    api.set(
        "set_image_cache",
        lua.create_function(|lua, opts: Table| {
            set_image_cache(lua, opts).map_err(|e| located(lua, e))
        })?,
    )?;
    api.set(
        "reload_image",
        lua.create_function(|lua, url: LuaString| {
            crate::image::reload(lua, &url).map_err(|e| located(lua, e))
        })?,
    )?;
    api.set(
        "focus",
        lua.create_function(|lua, (win, id): (WindowId, Option<Id>)| {
            if win == 0 || win > shared(lua).borrow().windows_requested() {
                return Err(located(lua, rt_err(format!("focus: no window {win}"))));
            }
            push(lua, Command::Focus(win, id.map(|id| id.0)));
            Ok(())
        })?,
    )?;
    api.set(
        "quit",
        lua.create_function(|lua, ()| {
            push(lua, Command::Quit);
            Ok(())
        })?,
    )?;
    crate::events::install(lua)?;
    crate::plugin::install(lua, &api)?;
    crate::command::install(lua, &api)?;
    crate::autocmd::install(lua, &api)?;
    crate::open::install(lua, &api)?;
    crate::reload::install(lua, &gpui, &api)?;
    crate::window::install(lua, &api)?;

    let ui = lua.create_table()?;
    let (div, text, widget) = crate::style::wrap(
        lua,
        lua.create_function(
            |lua, (opts, children, style): (Option<Table>, Value, Value)| {
                element(lua, parse_div(lua, opts, children, style))
            },
        )?,
        lua.create_function(
            |lua, (content, opts, style): (Value, Option<Table>, Value)| {
                element(lua, parse_text(lua, content, opts, style))
            },
        )?,
        lua.create_function(crate::widgets::element)?,
    )?;
    ui.set("div", div)?;
    ui.set("text", text)?;
    ui.set(
        "img",
        lua.create_function(|lua, opts: Table| {
            let el = element(lua, parse_img(lua, opts, script_root(lua).as_deref()))?;
            if let Content::Img(img) = &el.0.content {
                shared(lua).borrow_mut().images.note(&img.source);
            }
            Ok(el)
        })?,
    )?;
    ui.set(
        "svg",
        lua.create_function(|lua, opts: Table| {
            element(lua, parse_svg(lua, opts, script_root(lua).as_deref()))
        })?,
    )?;
    crate::input::install(lua, &api, &ui)?;
    crate::list::install(lua, &api, &ui)?;
    crate::picture::install(lua, &ui)?;
    gpui.set("api", api)?;
    gpui.set("ui", ui)?;

    gpui.set(
        "schedule",
        lua.create_function(|lua, f: Function| {
            push(lua, Command::Schedule(f));
            Ok(())
        })?,
    )?;
    gpui.set(
        "defer_fn",
        lua.create_function(|lua, (f, ms): (Function, u64)| {
            push(lua, Command::Defer(f, Duration::from_millis(ms)));
            Ok(())
        })?,
    )?;

    let (run_in, scope) = crate::async_api::install(lua, &gpui)?;
    let connect = crate::ws::install(lua, &gpui, scope)?;
    crate::component::install(lua, &gpui, run_in, connect)?;
    crate::store::install(lua, &gpui)?;
    crate::style::install(lua, &gpui)?;
    crate::theme::install(lua, &gpui)?;
    crate::fs::install(lua, &gpui)?;
    crate::clipboard::install(lua, &gpui)?;
    crate::dialog::install(lua, &gpui)?;
    crate::http::install(lua, &gpui)?;
    crate::json::install(lua, &gpui)?;
    crate::keymap::install(lua, &gpui)?;
    crate::menu::install(lua, &gpui)?;
    crate::overlay::install(lua, &gpui)?;
    crate::widgets::install(lua, &gpui, widget)?;

    // Always available as a global, and via require("gpui") for tooling.
    lua.globals().set("gpui", gpui.clone())?;
    let loaded: Table = lua.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("gpui", gpui)?;
    Ok(())
}

/// Prefixes an API error with the calling Lua code's `file:line:`, like
/// `error(msg, 2)` does, so mistakes point at the user's script.
pub(crate) fn located(lua: &Lua, err: mlua::Error) -> mlua::Error {
    // Level 0 is this Rust function, level 1 is its Lua caller.
    located_at(lua, 1, err)
}

/// [`located`] for the caller at `level` of the stack.
pub(crate) fn located_at(lua: &Lua, level: usize, err: mlua::Error) -> mlua::Error {
    let mlua::Error::RuntimeError(msg) = &err else {
        return err;
    };
    let location = lua.inspect_stack(level, |debug| {
        let src = debug.source().short_src.map(|s| s.into_owned())?;
        let line = debug.current_line()?;
        Some(format!("{src}:{line}"))
    });
    match location.flatten() {
        Some(location) => rt_err(format!("{location}: {msg}")),
        None => err,
    }
}

fn element(lua: &Lua, desc: mlua::Result<ElementDesc>) -> mlua::Result<Element> {
    Ok(Element::new(lua, desc.map_err(|e| located(lua, e))?))
}

/// The app's root directory (the directory of the main script), stored as
/// `gpui.api.set_image_cache({ max_bytes })`.
fn set_image_cache(lua: &Lua, opts: Table) -> mlua::Result<()> {
    let mut max = None;
    for pair in opts.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
        match key.as_str() {
            "max_bytes" => match value {
                Value::Integer(n) if n >= 0 => max = Some(n as u64),
                Value::Number(n) if n >= 0. => max = Some(n as u64),
                _ => {
                    return Err(rt_err(
                        "set_image_cache: opts.max_bytes must be a non-negative number".into(),
                    ));
                }
            },
            other => {
                return Err(rt_err(format!("set_image_cache: unknown option '{other}'")));
            }
        }
    }
    if let Some(max) = max {
        shared(lua).borrow_mut().images.set_max_bytes(max);
    }
    Ok(())
}

/// Lua app data by [`crate::Runtime::new`]. `img`/`svg` resolve relative
/// paths against it.
pub(crate) struct ScriptRoot(pub Option<PathBuf>);

pub(crate) fn script_root(lua: &Lua) -> Option<PathBuf> {
    lua.app_data_ref::<ScriptRoot>().and_then(|r| r.0.clone())
}

pub(crate) fn shared(lua: &Lua) -> SharedRef {
    lua.app_data_ref::<SharedRef>()
        .expect("luagpui runtime state missing")
        .clone()
}

pub(crate) fn push(lua: &Lua, command: Command) {
    shared(lua).borrow_mut().pending.push(command);
}

/// `gpui.api.open_window({ id?, title?, width?, height?, render, ... })` → window
/// handle. The other options are in [`crate::window`].
///
/// The window opens once control returns to gpui (right after the current Lua
/// chunk or callback finishes). `render(win)` is called on every gpui render of
/// the window and returns an element or a string. Reopening an open window
/// (same `id`, or from a reloaded file) swaps its `render` and title: see
/// [`crate::reload::window_handle`].
fn open_window(lua: &Lua, opts: Table) -> mlua::Result<WindowId> {
    let mut title = "LuaGPUI".to_string();
    let mut width = 800.0;
    let mut height = 600.0;
    let mut render = None;
    let mut name = None;
    let mut options = crate::window::Options::default();
    for pair in opts.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
        let bad = |e: mlua::Error| rt_err(format!("open_window: opts.{key}: {e}"));
        match key.as_str() {
            "id" => name = Some(lua.unpack::<Id>(value).map_err(bad)?.0),
            "title" => title = text::option("open_window", "title", &value)?,
            "width" => width = lua.unpack(value).map_err(bad)?,
            "height" => height = lua.unpack(value).map_err(bad)?,
            "render" => render = Some(lua.unpack::<Function>(value).map_err(bad)?),
            other => {
                if !options.set(other, &value)? {
                    return Err(rt_err(format!("open_window: unknown option '{other}'")));
                }
            }
        }
    }
    let render =
        render.ok_or_else(|| rt_err("open_window: opts.render (function) is required".into()))?;
    options.check()?;
    let width = crate::window::checked_size("open_window: opts.width", width)?;
    let height = crate::window::checked_size("open_window: opts.height", height)?;
    let id = crate::reload::window_handle(lua, name);
    push(
        lua,
        Command::OpenWindow(WindowSpec {
            id,
            title,
            width,
            height,
            render,
            options,
        }),
    );
    Ok(id)
}
