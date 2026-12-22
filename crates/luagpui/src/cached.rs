//! `Counter(props, { cached = { w = "full", h = 7 } })`: a component whose
//! layout and paint gpui reuses while nothing in it changes.
//!
//! This is gpui's view caching (`Entity::cached`). gpui reuses the previous
//! frame of the component's view unless the view, or one inside it, was
//! notified, or its bounds, clipping, text style or opacity changed. It lays the
//! view out from the size given here and doesn't measure the contents, so
//! [`LuaView`] draws them in a box of that size.
//!
//! LuaGPUI has to keep three promises that gpui can't check:
//!
//! * **New props come too late for a notification**, because they reach the view
//!   while the frame is being built. [`LuaView::is_stale`] tells, and [`Fresh`]
//!   then draws the view without the cache, laid out in exactly the same way.
//! * **An entity that isn't a view doesn't make the views around it dirty.** The
//!   view that has an input observes it, and passes its notifications on
//!   with [`LuaView::redraw`]. That is how typing and the cursor's blinking show.
//! * **A view that isn't drawn makes no calls.** Its elements keep their state
//!   because only a frame that builds a view drops what the view left out
//!   (`Kept` in `view.rs`). For its pictures, see [`crate::image`]. Scrolling to
//!   the focused element uses bounds and paths recorded by drawing; they are
//!   right because moving the focus makes gpui draw everything (`Window::refresh`),
//!   and so do dragging, resizing and activating a window.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, Entity, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Refineable, Size, Style, StyleRefinement, Styled, Window,
};
use mlua::{Table, Value};

use crate::element::rt_err;
use crate::style::{Len, parse_len};
use crate::text;
use crate::view::LuaView;

/// The size of a cached component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CachedSize {
    w: Len,
    h: Len,
}

impl CachedSize {
    fn style(self) -> StyleRefinement {
        let mut style = StyleRefinement::default()
            .w(self.w.length())
            .h(self.h.length());
        // An item of a flexbox shrinks down to its contents, but these are not
        // measured, so it would shrink to nothing.
        if !matches!(self.w, Len::Fraction(_)) {
            style = style.min_w(self.w.length());
        }
        if !matches!(self.h, Len::Fraction(_)) {
            style = style.min_h(self.h.length());
        }
        style
    }
}

/// The second argument of a component's constructor: `{ cached = { w, h } }`.
pub(crate) fn parse_opts(opts: Value) -> mlua::Result<Option<CachedSize>> {
    let opts = match opts {
        Value::Nil => return Ok(None),
        Value::Table(opts) => opts,
        other => {
            let got = other.type_name();
            return Err(rt_err(format!("opts must be a table, got {got}")));
        }
    };
    let mut cached = None;
    for pair in opts.pairs::<Value, Value>() {
        let (key, value) = pair?;
        match (name(&key).as_str(), value) {
            // `cached = condition and { ... }`
            ("cached", Value::Boolean(false)) => {}
            ("cached", Value::Table(size)) => cached = Some(parse_size(&size)?),
            ("cached", other) => {
                return Err(rt_err(format!(
                    "opts.cached must be the component's size, \
                     like {{ w = \"full\", h = 7 }}, got {}",
                    other.type_name()
                )));
            }
            (key, _) => return Err(rt_err(format!("unknown option '{key}'"))),
        }
    }
    Ok(cached)
}

fn parse_size(size: &Table) -> mlua::Result<CachedSize> {
    let (mut w, mut h, mut both) = (None, None, None);
    for pair in size.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = name(&key);
        let slot = match key.as_str() {
            "w" => &mut w,
            "h" => &mut h,
            "size" => &mut both,
            _ => {
                return Err(rt_err(format!(
                    "opts.cached: unknown key '{key}' (expected w, h or size)"
                )));
            }
        };
        let len = parse_len(&value).map_err(|e| rt_err(format!("opts.cached.{key}: {e}")))?;
        let n = match len {
            Len::Auto => {
                return Err(rt_err(format!(
                    "opts.cached.{key} can't be \"auto\": the contents of a cached \
                     component are not measured"
                )));
            }
            Len::Units(n) | Len::Px(n) | Len::Rems(n) | Len::Fraction(n) => n,
        };
        if !n.is_finite() || n < 0. {
            return Err(rt_err(format!(
                "opts.cached.{key} must be a length of 0 or more"
            )));
        }
        *slot = Some(len);
    }
    let missing = |key| rt_err(format!("opts.cached.{key} is required (or size)"));
    Ok(CachedSize {
        w: w.or(both).ok_or_else(|| missing("w"))?,
        h: h.or(both).ok_or_else(|| missing("h"))?,
    })
}

fn name(key: &Value) -> String {
    text::coerce(key).unwrap_or_else(|| key.type_name().into())
}

/// The element of a cached component.
pub(crate) fn element(view: Entity<LuaView>, size: CachedSize, stale: bool) -> AnyElement {
    let style = size.style();
    if stale {
        Fresh { view, style }.into_any_element()
    } else {
        view.cached(style).into_any_element()
    }
}

/// Draws a view like gpui's cached view element does when it can't reuse the
/// previous frame.
struct Fresh {
    view: Entity<LuaView>,
    style: StyleRefinement,
}

impl Element for Fresh {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = self.view.clone().into_any_element();
        element.layout_as_root(Size::from(bounds.size), window, cx);
        element.prepaint_at(bounds.origin, window, cx);
        element
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}
