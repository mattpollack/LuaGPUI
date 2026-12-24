//! `gpui.ui.list(opts)`: a virtualized list on gpui's `uniform_list`, and
//! `gpui.api.scroll_to`, which also works on `div`s that scroll.
//!
//! gpui asks for rows while it lays the window out, after the Lua `render`
//! function returned. [`element`] passes such requests to
//! [`LuaView::build_rows`], which calls Lua's `render_item` for just those
//! rows: the visible ones, plus row 1, which `uniform_list` measures (twice
//! per frame) to learn the row height.
//!
//! The scroll position is a `UniformListScrollHandle` (of a `div`, a `ScrollHandle`)
//! that [`LuaView`] keeps per element id. `scroll_to` leaves a request in [`Scrolls`], applied right
//! after the Lua call returns, or when the element is first rendered.

use std::cell::Cell;
use std::collections::HashMap;

use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Point,
    ScrollHandle, ScrollStrategy, Styled, UniformList, UniformListScrollHandle, WeakEntity, div,
    px, uniform_list,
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

/// Where to scroll, and [`crate::runtime::Shared::stamp`] of the call.
#[derive(Clone, Copy)]
pub(crate) struct ScrollTo(Target, u64);

#[derive(Clone, Copy)]
enum Target {
    /// A zero-based row and where to put it.
    Row(usize, ScrollStrategy),
    Start,
    End,
}

/// What `scroll_to` found under an id.
pub(crate) enum Scrollable {
    List(UniformListScrollHandle),
    Area(ScrollHandle),
}

impl Scrollable {
    fn scroll(&self, id: &str, to: Target) {
        match (self, to) {
            // "Nearest" is the one that leaves a visible row alone.
            (Self::List(handle), Target::Row(row, ScrollStrategy::Nearest)) => {
                handle.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            (Self::List(handle), Target::Row(row, align)) => {
                handle.scroll_to_item_strict(row, align);
            }
            (Self::List(handle), Target::Start) => {
                handle.scroll_to_item_strict(0, ScrollStrategy::Top);
            }
            (Self::List(handle), Target::End) => handle.scroll_to_bottom(),
            (Self::Area(handle), Target::Start) => handle.set_offset(Point::default()),
            (Self::Area(handle), Target::End) => handle.scroll_to_bottom(),
            (Self::Area(_), Target::Row(..)) => {
                let msg = format!("'{id}' is not a list: use \"start\" or \"end\", not a row");
                report_error("gpui.api.scroll_to", &rt_err(msg));
            }
        }
    }
}

/// `stick_to_end`: keeps an area that shows its end there when its content or its size
/// changes. For an element that is about to be drawn: the handle still has the numbers of
/// the last frame, and what the user scrolled since. gpui sets the offset to exactly the
/// maximum at the end, so even the smallest step up from there counts.
pub(crate) fn stick_to_end(handle: &ScrollHandle) {
    if handle.offset().y <= -handle.max_offset().y {
        handle.scroll_to_bottom();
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
            |lua, (win, Id(id), index, opts): (WindowId, Id, Value, Option<Table>)| {
                scroll_to(lua, win, id, &index, opts).map_err(|e| located(lua, e))
            },
        )?,
    )
}

fn scroll_to(
    lua: &Lua,
    win: WindowId,
    id: String,
    index: &Value,
    opts: Option<Table>,
) -> mlua::Result<()> {
    check_window(lua, "scroll_to", win)?;
    let mut target = match index {
        Value::String(s) if s == "start" => Target::Start,
        Value::String(s) if s == "end" => Target::End,
        Value::String(s) => {
            return Err(rt_err(format!(
                "scroll_to: index must be a number, \"start\" or \"end\", got '{}'",
                s.to_string_lossy()
            )));
        }
        index => {
            let index: i64 = lua.unpack(index.clone())?;
            let row = usize::try_from(index).ok().and_then(|i| i.checked_sub(1));
            let row = row.ok_or_else(|| {
                rt_err(format!("scroll_to: index must be 1 or more, got {index}"))
            })?;
            Target::Row(row, ScrollStrategy::Nearest)
        }
    };
    for pair in opts.iter().flat_map(|t| t.pairs::<String, Value>()) {
        let (key, value) = pair?;
        if key != "align" {
            return Err(rt_err(format!("scroll_to: unknown option '{key}'")));
        }
        let name: String = lua.unpack(value)?;
        let align = match name.as_str() {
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
        // "start" and "end" say it already.
        if let Target::Row(_, strategy) = &mut target {
            *strategy = align;
        }
    }
    let shared = shared(lua);
    let key = (win, id);
    let mut shared_mut = shared.borrow_mut();
    let request = ScrollTo(target, shared_mut.stamp(win));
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
        if let Some(handle) = view.reach(|v| v.scrollable(&key.1), cx) {
            apply_scroll(shared, key, &handle);
        }
    });
    if applied.is_err() {
        shared.borrow_mut().scrolls.remove(key); // the window was closed
    }
}

/// Hands the pending request for the element `key`, if any, to its handle.
pub(crate) fn apply_scroll(shared: &SharedRef, key: &Key, handle: &Scrollable) {
    let request = shared.borrow_mut().scrolls.remove(key);
    if let Some(request) = request {
        handle.scroll(&key.1, request.0);
    }
}

/// Reports `scroll_to` calls that a frame rendered after them had no element
/// for. An earlier frame may not have had it yet, so those calls wait.
pub(crate) fn report_unapplied(shared: &SharedRef, win: WindowId) {
    let mut missing = Vec::new();
    let mut shared = shared.borrow_mut();
    let renders = shared.stamp(win);
    shared.scrolls.retain(|(w, id), request| {
        let stale = *w == win && request.1 < renders;
        if stale {
            missing.push(id.clone());
        }
        !stale
    });
    drop(shared);
    for id in missing {
        let msg = format!("window {win} has no list or scrolling element '{id}'");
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
