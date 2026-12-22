//! `gpui.ui.list(opts)`: a virtualized list on gpui's `uniform_list`, and
//! `gpui.api.scroll_to`.
//!
//! gpui asks for rows while it lays the window out, after the Lua `render`
//! function returned. [`element`] passes such requests to
//! [`LuaView::build_rows`], which calls Lua's `render_item` for just those
//! rows: the visible ones, plus row 1, which `uniform_list` measures (twice
//! per frame) to learn the row height.
//!
//! The scroll position is a `UniformListScrollHandle` that [`LuaView`] keeps
//! per element id. `scroll_to` leaves a request in [`Scrolls`], applied right
//! after the Lua call returns, or when the list is first rendered.

use std::cell::Cell;
use std::collections::HashMap;

use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, ScrollStrategy,
    Styled, UniformList, UniformListScrollHandle, WeakEntity, div, px, uniform_list,
};
use mlua::{Function, Lua, Table, Value};

use crate::api::{located, shared};
use crate::element::{Content, Element as LuaElement, ElementDesc, Kind, parse_opts, rt_err};
use crate::input::{check_window, push_app};
use crate::runtime::{SharedRef, WindowId, report_error};
use crate::style::{Style, parse_style};
use crate::text::Id;
use crate::theme::{Builtin, Palette};
use crate::view::LuaView;

type Key = (WindowId, String);

/// `scroll_to` requests not applied yet. Part of [`crate::runtime::Shared`].
pub(crate) type Scrolls = HashMap<Key, ScrollTo>;

/// A zero-based row and where to put it.
#[derive(Clone, Copy)]
pub(crate) struct ScrollTo(usize, ScrollStrategy, u64);

impl ScrollTo {
    pub(crate) fn apply(self, handle: &UniformListScrollHandle) {
        match self.1 {
            // "Nearest" is the one that leaves a visible row alone.
            ScrollStrategy::Nearest => handle.scroll_to_item(self.0, self.1),
            _ => handle.scroll_to_item_strict(self.0, self.1),
        }
    }
}

/// The options of `gpui.ui.list` that other elements don't have.
#[derive(Debug, Clone, PartialEq)]
pub struct ListOpts {
    pub count: usize,
    pub render_item: Function,
    /// `item_height`, as the `h` style of the rows.
    pub item_style: Style,
}

pub(crate) fn install(lua: &Lua, api: &Table, ui: &Table) -> mlua::Result<()> {
    ui.set(
        "list",
        lua.create_function(|lua, opts: Table| {
            let desc = parse_list(lua, opts).map_err(|e| located(lua, e))?;
            Ok(LuaElement::new(lua, desc))
        })?,
    )?;
    api.set(
        "scroll_to",
        lua.create_function(
            |lua, (win, Id(id), index, opts): (WindowId, Id, i64, Option<Table>)| {
                scroll_to(lua, win, id, index, opts).map_err(|e| located(lua, e))
            },
        )?,
    )
}

fn scroll_to(
    lua: &Lua,
    win: WindowId,
    id: String,
    index: i64,
    opts: Option<Table>,
) -> mlua::Result<()> {
    check_window(lua, "scroll_to", win)?;
    let row = usize::try_from(index)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .ok_or_else(|| rt_err(format!("scroll_to: index must be 1 or more, got {index}")))?;
    let mut strategy = ScrollStrategy::Nearest;
    for pair in opts.iter().flat_map(|t| t.pairs::<String, Value>()) {
        let (key, value) = pair?;
        if key != "align" {
            return Err(rt_err(format!("scroll_to: unknown option '{key}'")));
        }
        let name: String = lua.unpack(value)?;
        strategy = match name.as_str() {
            "nearest" => ScrollStrategy::Nearest,
            "top" => ScrollStrategy::Top,
            "center" => ScrollStrategy::Center,
            "bottom" => ScrollStrategy::Bottom,
            _ => {
                return Err(rt_err(format!(
                    "scroll_to: unknown align '{name}' (expected nearest, top, center or bottom)"
                )));
            }
        };
    }
    let shared = shared(lua);
    let key = (win, id);
    let mut shared_mut = shared.borrow_mut();
    let request = ScrollTo(row, strategy, shared_mut.stamp(win));
    shared_mut.scrolls.insert(key.clone(), request);
    drop(shared_mut);
    let this = shared.clone();
    push_app(lua, move |cx| apply_pending(&this, &key, cx));
    Ok(())
}

fn apply_pending(shared: &SharedRef, key: &Key, cx: &mut App) {
    // Not open yet: its first render picks the request up.
    let Some(view) = shared.borrow().windows.get(&key.0).cloned() else {
        return;
    };
    let applied = view.update(cx, |view, cx| {
        if let Some(handle) = view.reach(|v| v.list(&key.1), cx) {
            apply_scroll(shared, key, &handle);
        }
    });
    if applied.is_err() {
        shared.borrow_mut().scrolls.remove(key); // the window was closed
    }
}

/// Hands the pending request for the list `key`, if any, to its handle.
pub(crate) fn apply_scroll(shared: &SharedRef, key: &Key, handle: &UniformListScrollHandle) {
    let request = shared.borrow_mut().scrolls.remove(key);
    if let Some(request) = request {
        request.apply(handle);
    }
}

/// Reports `scroll_to` calls that a frame rendered after them had no list
/// for. An earlier frame may not have had it yet, so those calls wait.
pub(crate) fn report_unapplied(shared: &SharedRef, win: WindowId) {
    let mut missing = Vec::new();
    let mut shared = shared.borrow_mut();
    let renders = shared.stamp(win);
    shared.scrolls.retain(|(w, id), request| {
        let stale = *w == win && request.2 < renders;
        if stale {
            missing.push(id.clone());
        }
        !stale
    });
    drop(shared);
    for id in missing {
        let msg = format!("window {win} has no list '{id}'");
        report_error("gpui.api.scroll_to", &rt_err(msg));
    }
}

/// `gpui.ui.list({ count, render_item, item_height?, ... })`.
pub(crate) fn parse_list(lua: &Lua, opts: Table) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::List);
    let (mut count, mut render_item, mut item_style) = (None, None, Style::default());
    parse_opts(lua, &mut desc, Some(opts), |_, key, value| {
        match (key, value) {
            ("count", Value::Integer(n)) if n >= 0 => count = Some(n as usize),
            // LuaJIT numbers are doubles, so a computed count may arrive as one.
            ("count", Value::Number(n)) if n >= 0. && n.fract() == 0. => count = Some(n as usize),
            ("count", Value::Integer(_) | Value::Number(_)) => {
                return Err(rt_err("list: opts.count must be an integer >= 0".into()));
            }
            ("render_item", Value::Function(f)) => render_item = Some(f),
            ("item_height", value @ (Value::Integer(_) | Value::Number(_) | Value::String(_))) => {
                let style = lua.create_table()?;
                style.set("h", value)?;
                item_style = parse_style(lua, &Value::Table(style))
                    .map_err(|e| rt_err(format!("list: opts.item_height: {e}")))?;
            }
            (key @ ("count" | "render_item" | "item_height"), v) => {
                return Err(rt_err(format!(
                    "list: opts.{key} has the wrong type ({})",
                    v.type_name()
                )));
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    desc.content = Content::List(ListOpts {
        count: count.ok_or_else(|| rt_err("list: opts.count (integer) is required".into()))?,
        render_item: render_item
            .ok_or_else(|| rt_err("list: opts.render_item (function) is required".into()))?,
        item_style,
    });
    Ok(desc)
}

/// What [`LuaView::build_rows`] needs to build rows of one list in one frame.
pub(crate) struct Rows {
    pub id: ElementId,
    pub render_item: Function,
    item_style: Style,
    /// See [`ElementDesc::creator`].
    pub creator: Option<WeakEntity<LuaView>>,
    /// An error was reported: don't repeat it for every row.
    failed: Cell<bool>,
}

impl Rows {
    /// Wraps the content of row `ix`, so that it fills the list's width.
    pub(crate) fn wrap(
        &self,
        ix: usize,
        content: Option<AnyElement>,
        palette: &Palette,
    ) -> AnyElement {
        let mut row = div();
        if !self.item_style.is_empty() {
            row = self.item_style.apply(row.overflow_hidden(), palette);
        }
        // uniform_list would ask for all the rows if they had no height.
        row.w_full()
            .min_h(px(1.))
            .id(ix)
            .children(content)
            .into_any_element()
    }

    pub(crate) fn error(&self, ix: usize, err: &mlua::Error, palette: &Palette) -> AnyElement {
        if !self.failed.replace(true) {
            report_error(&format!("render_item({}) of list {}", ix + 1, self.id), err);
        }
        div()
            .text_color(palette.get(Builtin::Error))
            .child("Lua error (see stderr)")
            .into_any_element()
    }
}

/// The gpui element of a list.
pub(crate) fn element(
    id: ElementId,
    opts: &ListOpts,
    creator: Option<WeakEntity<LuaView>>,
    handle: &UniformListScrollHandle,
    view: WeakEntity<LuaView>,
) -> UniformList {
    let rows = Rows {
        id: id.clone(),
        render_item: opts.render_item.clone(),
        item_style: opts.item_style.clone(),
        creator,
        failed: Cell::new(false),
    };
    uniform_list(id, opts.count, move |range, window, cx| {
        view.update(cx, |view, cx| view.build_rows(&rows, range, window, cx))
            .unwrap_or_default()
    })
    .track_scroll(handle)
}
