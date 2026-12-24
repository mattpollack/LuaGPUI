//! What floats over a window and belongs to an element: the `popup` and
//! `context_menu` options of elements, and where the layers of a window are drawn.
//!
//! The stack of layers itself (what is open, the keys, the focus) is in
//! [`crate::overlay`]. This module has the rest:
//!
//! * An [`Anchor`] is what a layer knows about the element that it belongs to:
//!   where it was drawn last, and which views to re-render. The view that draws
//!   the element keeps it, like a focus handle, by element id. **When it is
//!   dropped, its layers close**: the element was left out, its row scrolled away,
//!   its component is gone.
//! * [`Layers`] draws the layers of a window over its content. It asks which ones
//!   there are after the content was laid out, so a popup shows in the same frame
//!   as its element, and where that is in this frame.
//! * [`Float`] puts a submenu next to its item. It is drawn after everything else
//!   (gpui's `defer_draw`), or the scrolling menu around it would clip it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gpui::{
    Anchor as Corner, AnyElement, App, AvailableSpace, Bounds, DispatchPhase, Element, ElementId,
    Entity, FocusHandle, GlobalElementId, Hitbox, InspectorElementId, InteractiveElement,
    IntoElement, LayoutId, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Position,
    Size, StatefulInteractiveElement, Style as GpuiStyle, Styled, Window, anchored, div, point, px,
};
use mlua::{Function, Lua, Table, Value};

use crate::element::{Node, rt_err, to_node};
use crate::events;
use crate::menu;
use crate::overlay::{self, Kind, Shown};
use crate::runtime::{Command, Runtime, WindowId};
use crate::style::{Style, parse_style};
use crate::text;
use crate::theme::{Builtin, Palette};
use crate::view::{LuaView, Owners, call_handler};

/// Between a popup and the edges of the window.
const MARGIN: Pixels = px(8.);

/// The options of an element that need an [`Anchor`].
#[derive(Debug, Default)]
pub struct Floating {
    pub(crate) popup: Option<PopupDesc>,
    pub(crate) context_menu: Option<ContextMenu>,
    /// For widgets: the handlers of the element see its anchor ([`Runtime::anchor`]).
    pub(crate) anchor: bool,
    /// For widgets: the handlers see the anchor of an element around this one, and
    /// the elements under this one don't get the mouse.
    pub(crate) within: bool,
    /// For widgets: where the focus ring goes.
    pub(crate) ring: RingPlace,
    /// For widgets: the child or row (from 0) to scroll to when it changes.
    pub(crate) reveal: Option<usize>,
    /// See [`crate::list::stick_to_end`].
    pub(crate) stick_to_end: bool,
}

impl Floating {
    pub(crate) fn is_modal(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.modal)
    }

    pub(crate) fn needs_anchor(&self) -> bool {
        self.anchor || self.popup.is_some() || self.context_menu.is_some()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) enum RingPlace {
    #[default]
    Around,
    /// Along the inner edge, for an element that may fill the window.
    Inside,
    /// Around this element while the element of the anchor around it has the focus.
    Parents,
}

/// `opts.popup`, or a dialog.
#[derive(Debug)]
pub(crate) struct PopupDesc {
    pub content: Node,
    /// Called with why the user wants it closed.
    pub on_close: Option<Function>,
    /// The default button of a dialog.
    pub on_enter: Option<Function>,
    pub place: Place,
    pub focus: FocusTarget,
    pub modal: bool,
    pub style: Style,
}

#[derive(Debug, Clone)]
pub(crate) enum ContextMenu {
    Items(Rc<Vec<menu::Item>>),
    Function(Function),
}

/// What gets the focus when a layer opens.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FocusTarget {
    /// The layer itself, so that tab goes to the first element in it.
    Layer,
    Id(String),
    /// What has it now keeps it.
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Place {
    /// All of the window.
    Window,
    /// With a corner at this place.
    At(Point<Pixels>),
    /// The same, where the mouse is when it opens.
    Mouse,
    /// Beside the element of the anchor.
    Beside {
        side: Side,
        align: Align,
        /// At least as wide as the element.
        wide: bool,
    },
}

const SIDES: &[(&str, Side)] = &[
    ("bottom", Side::Bottom),
    ("top", Side::Top),
    ("left", Side::Left),
    ("right", Side::Right),
];
const ALIGNS: &[(&str, Align)] = &[
    ("start", Align::Start),
    ("center", Align::Center),
    ("end", Align::End),
];

fn choice<T: Copy>(key: &str, value: &Value, choices: &[(&str, T)]) -> mlua::Result<T> {
    let name = text::coerce(value).unwrap_or_else(|| value.type_name().into());
    let found = choices.iter().find(|(n, _)| *n == name);
    found.map(|(_, choice)| *choice).ok_or_else(|| {
        let names: Vec<_> = choices.iter().map(|(n, _)| *n).collect();
        rt_err(format!(
            "{key} must be one of {}, got '{name}'",
            names.join(", ")
        ))
    })
}

fn number(key: &str, value: &Value) -> mlua::Result<f32> {
    let n = value.as_number().or(value.as_integer().map(|n| n as f64));
    let n = n.filter(|n| n.is_finite());
    n.map(|n| n as f32).ok_or_else(|| {
        let got = value.type_name();
        rt_err(format!("{key} must be a number, got {got}"))
    })
}

/// `opts.popup`. The errors don't say which element it is for.
pub(crate) fn parse_popup(lua: &Lua, value: Value) -> mlua::Result<PopupDesc> {
    let Value::Table(table) = value else {
        let got = value.type_name();
        return Err(rt_err(format!("opts.popup must be a table, got {got}")));
    };
    let (mut content, mut on_close, mut x, mut y) = (None, None, None, None);
    let (mut side, mut align, mut wide) = (Side::Bottom, Align::Start, false);
    let (mut focus, mut style) = (FocusTarget::Layer, Style::default());
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
        let path = format!("opts.popup.{key}");
        let wrong = |expected: &str, value: &Value| {
            let got = value.type_name();
            rt_err(format!("{path} must be {expected}, got {got}"))
        };
        match (key.as_str(), value) {
            ("content", v) => {
                content = to_node(v).map_err(|m| rt_err(format!("{path}: {m}")))?;
            }
            ("on_close", Value::Function(f)) => on_close = Some(f),
            ("on_close", v) => return Err(wrong("a function", &v)),
            ("side", v) => side = choice(&path, &v, SIDES)?,
            ("align", v) => align = choice(&path, &v, ALIGNS)?,
            ("match_width", Value::Boolean(b)) => wide = b,
            ("match_width", v) => return Err(wrong("a boolean", &v)),
            ("x", v) => x = Some(number(&path, &v)?),
            ("y", v) => y = Some(number(&path, &v)?),
            ("focus", Value::Boolean(false)) => focus = FocusTarget::Keep,
            ("focus", Value::Boolean(true)) => {}
            ("focus", v @ (Value::String(_) | Value::Integer(_))) => {
                focus = FocusTarget::Id(lua.unpack::<text::Id>(v)?.0);
            }
            ("focus", v) => return Err(wrong("an element's id or a boolean", &v)),
            ("style", v) => {
                style = parse_style(lua, &v).map_err(|e| match e {
                    mlua::Error::RuntimeError(m) => rt_err(format!("opts.popup: {m}")),
                    e => e,
                })?;
            }
            _ => return Err(rt_err(format!("opts.popup: unknown key '{key}'"))),
        }
    }
    let place = match (x, y) {
        (Some(x), Some(y)) => Place::At(point(px(x), px(y))),
        (None, None) => Place::Beside { side, align, wide },
        _ => return Err(rt_err("opts.popup needs both x and y, or neither".into())),
    };
    Ok(PopupDesc {
        content: content.ok_or_else(|| rt_err("opts.popup.content is required".into()))?,
        // Without it, the user couldn't get rid of the popup.
        on_close: Some(
            on_close.ok_or_else(|| rt_err("opts.popup.on_close (function) is required".into()))?,
        ),
        on_enter: None,
        place,
        focus,
        modal: false,
        style,
    })
}

/// `opts.context_menu`.
pub(crate) fn parse_context_menu(lua: &Lua, value: Value) -> mlua::Result<ContextMenu> {
    match value {
        Value::Function(f) => Ok(ContextMenu::Function(f)),
        Value::Table(items) => {
            let items = menu::parse_items(lua, &items, "opts.context_menu")?;
            Ok(ContextMenu::Items(Rc::new(items)))
        }
        other => Err(rt_err(format!(
            "opts.context_menu must be a list of items or a function, got {}",
            other.type_name()
        ))),
    }
}

/// `place` of `show_menu` in Lua: `{ x, y }`, `{ side, align, wide }`, or nil for the
/// mouse.
pub(crate) fn parse_place(place: Option<Table>) -> mlua::Result<Place> {
    let Some(place) = place else {
        return Ok(Place::Mouse);
    };
    if let (Some(x), Some(y)) = (place.get("x")?, place.get("y")?) {
        return Ok(Place::At(point(px(x), px(y))));
    }
    Ok(Place::Beside {
        side: choice("side", &place.get("side")?, SIDES)?,
        align: choice("align", &place.get("align")?, ALIGNS)?,
        wide: place.get::<Option<bool>>("wide")?.unwrap_or(false),
    })
}

/// See the module's documentation.
pub(crate) struct Anchor {
    rt: Runtime,
    pub win: WindowId,
    /// Where the element was drawn last.
    pub bounds: Cell<Bounds<Pixels>>,
    pub owners: RefCell<Option<Owners>>,
    /// The element's own.
    pub focus: RefCell<Option<FocusHandle>>,
    /// The layers to close with it.
    layers: RefCell<Vec<u64>>,
    /// The one of `opts.popup`.
    pub popup: Cell<Option<u64>>,
}

impl Anchor {
    pub(crate) fn new(rt: &Runtime, win: WindowId) -> Rc<Self> {
        Rc::new(Self {
            rt: rt.clone(),
            win,
            bounds: Cell::default(),
            owners: RefCell::default(),
            focus: RefCell::default(),
            layers: RefCell::default(),
            popup: Cell::default(),
        })
    }

    pub(crate) fn holds(&self, token: u64) {
        self.layers.borrow_mut().push(token);
    }
}

impl Drop for Anchor {
    fn drop(&mut self) {
        let layers = self.layers.take();
        if layers.is_empty() {
            return;
        }
        let (rt, win) = (self.rt.clone(), self.win);
        let close = move |cx: &mut App| {
            for token in layers {
                overlay::close_layer(&rt, win, token, cx);
            }
        };
        // Views drop their anchors while nothing is borrowed, and flush then.
        if let Ok(mut shared) = self.rt.shared.try_borrow_mut() {
            shared.pending.push(Command::App(Box::new(close)));
        }
    }
}

impl Runtime {
    /// The anchor of the element whose handler runs, for widgets.
    pub(crate) fn anchor(&self) -> Option<Rc<Anchor>> {
        self.shared.borrow().handling.as_ref()?.upgrade()
    }
}

/// The `context_menu` of an element that is drawn.
pub(crate) struct ContextMenuHandler {
    pub rt: Runtime,
    pub anchor: Rc<Anchor>,
    pub owners: Owners,
    pub menu: ContextMenu,
}

impl ContextMenuHandler {
    pub(crate) fn listen(self, hitbox: Hitbox, window: &mut Window) {
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            let ctrl_click =
                cfg!(target_os = "macos") && e.button == MouseButton::Left && e.modifiers.control;
            if phase == DispatchPhase::Bubble
                && (e.button == MouseButton::Right || ctrl_click)
                && hitbox.is_hovered(window)
                && self.open(e, window, cx)
            {
                cx.stop_propagation();
            }
        });
    }

    fn open(&self, e: &MouseDownEvent, window: &Window, cx: &mut App) -> bool {
        let items = match &self.menu {
            ContextMenu::Items(items) => items.clone(),
            ContextMenu::Function(f) => {
                let ev = events::mouse_down(&self.rt.lua, e, window)
                    .and_then(|ev| events::with_bounds(&self.rt.lua, ev, self.anchor.bounds.get()));
                let mut items = None;
                call_handler(&self.rt, &self.owners, "context_menu", cx, || {
                    items = match f.call::<Value>(ev?)? {
                        Value::Nil | Value::Boolean(false) => None,
                        Value::Table(list) => {
                            Some(menu::parse_items(&self.rt.lua, &list, "context_menu")?)
                        }
                        other => {
                            let got = other.type_name();
                            let message = format!("must return a list of items, got {got}");
                            return Err(rt_err(message));
                        }
                    };
                    // It may have selected what the menu is for.
                    Ok(Value::Boolean(items.is_some()))
                });
                match items {
                    Some(items) => Rc::new(items),
                    None => return false,
                }
            }
        };
        let (win, place) = (self.anchor.win, Place::At(e.position));
        menu::popup(&self.rt, win, Some(self.anchor.clone()), items, place, cx);
        true
    }
}

/// `content` beside `target` (or at its place), moved to where it fits in the window.
fn floating(
    content: AnyElement,
    target: Bounds<Pixels>,
    place: Place,
    window: &Window,
) -> AnyElement {
    let room = window.viewport_size();
    // The mouse can't get at what is under it.
    let mut frame = div()
        .occlude()
        .flex()
        .flex_col()
        .max_w((room.width - MARGIN * 2.).max(px(0.)))
        .max_h((room.height - MARGIN * 2.).max(px(0.)));
    let gap = px(4.);
    if let Place::Beside {
        side: Side::Top | Side::Bottom,
        ..
    } = place
    {
        // One of the sides has this much, so it doesn't have to cover the element.
        let above = target.top();
        let below = room.height - target.bottom();
        let most = above.max(below) - gap - MARGIN;
        if most > px(100.) {
            frame = frame.max_h(most);
        }
    }
    let element = match place {
        Place::At(at) => anchored().position(at),
        Place::Window | Place::Mouse => anchored().position(window.mouse_position()),
        Place::Beside { side, align, wide } => {
            if wide {
                frame = frame.min_w(target.size.width);
            }
            use Align::{Center, End, Start};
            let (corner, anchor, offset) = match side {
                Side::Bottom | Side::Top => {
                    let (below, above) = match align {
                        Start => (Corner::BottomLeft, Corner::TopLeft),
                        Center => (Corner::BottomCenter, Corner::TopCenter),
                        End => (Corner::BottomRight, Corner::TopRight),
                    };
                    match side {
                        Side::Bottom => (below, above, point(px(0.), gap)),
                        _ => (above, below, point(px(0.), -gap)),
                    }
                }
                Side::Left | Side::Right => {
                    let (right, left) = match align {
                        Start => (Corner::TopRight, Corner::TopLeft),
                        Center => (Corner::RightCenter, Corner::LeftCenter),
                        End => (Corner::BottomRight, Corner::BottomLeft),
                    };
                    match side {
                        Side::Right => (right, left, point(gap, px(0.))),
                        _ => (left, right, point(-gap, px(0.))),
                    }
                }
            };
            anchored()
                .attach(target, corner)
                .anchor(anchor)
                .offset(offset)
                .snap_to_window_with_margin(MARGIN)
        }
    };
    element.child(frame.child(content)).into_any_element()
}

fn viewport(window: &Window) -> Size<AvailableSpace> {
    window.viewport_size().into()
}

/// The element of one layer. It covers the window, so the mouse doesn't get below.
fn layer(
    rt: &Runtime,
    win: WindowId,
    shown: Shown,
    palette: &Palette,
    window: &Window,
) -> AnyElement {
    let size = window.viewport_size();
    let Shown {
        token,
        kind,
        view,
        handle,
        place,
        anchor,
        style,
    } = shown;
    let base = div()
        .w(size.width)
        .h(size.height)
        .occlude()
        .track_focus(&handle);
    let dismiss = {
        let rt = rt.clone();
        move |_: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
            window.prevent_default(); // or the layer would take the focus
            cx.stop_propagation();
            overlay::dismiss(&rt, win, token, "outside", cx);
        }
    };
    let target = anchor.map(|anchor| anchor.bounds.get()).unwrap_or_default();
    match kind {
        Kind::Picker => base
            // A click beside its input doesn't take the focus from that.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .child(view)
            .into_any_element(),
        Kind::Menu => base
            .on_any_mouse_down(dismiss)
            .child(floating(view.into_any_element(), target, place, window))
            .into_any_element(),
        Kind::Popup => {
            let panel = div()
                .id(("popup", token))
                .flex()
                .flex_col()
                .p_3()
                .min_h_0()
                .overflow_y_scroll()
                .rounded_lg()
                .border_1()
                .border_color(palette.get(Builtin::Border))
                .bg(palette.get(Builtin::Surface))
                .shadow_lg()
                .text_sm()
                .debug_selector(|| "popup".into());
            let panel = style.apply(panel, palette).child(view);
            base.on_any_mouse_down(dismiss)
                .child(floating(panel.into_any_element(), target, place, window))
                .into_any_element()
        }
        Kind::Dialog => {
            let (down, up) = (rt.clone(), rt.clone());
            base.bg(palette.get(Builtin::Backdrop))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .p_4()
                .on_any_mouse_down(|_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_key_down(move |ev, _, _| overlay::enter_down(&down, &ev.keystroke))
                .on_key_up(move |ev, _, cx| overlay::enter_up(&up, win, token, &ev.keystroke, cx))
                .child(
                    div()
                        .occlude()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .max_w_full()
                        .debug_selector(|| "dialog".into())
                        .child(view),
                )
                .into_any_element()
        }
    }
}

/// Draws `content`, all of a window, and its layers on top.
pub(crate) struct Layers {
    pub rt: Runtime,
    pub win: WindowId,
    pub root: Entity<LuaView>,
    pub content: AnyElement,
}

impl Element for Layers {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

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
        (self.content.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.content.prepaint(window, cx);
        // Now every element with a popup has been built, list rows included.
        let shown = overlay::shown_layers(&self.rt, self.win, &self.root, cx);
        let palette = self.rt.palette();
        let mut layers = Vec::with_capacity(shown.len());
        for shown in shown {
            let mut layer = layer(&self.rt, self.win, shown, &palette, window);
            layer.prepaint_as_root(Point::default(), viewport(window), window, cx);
            layers.push(layer);
        }
        layers
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        layers: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.content.paint(window, cx);
        for layer in layers {
            layer.paint(window, cx);
        }
    }
}

/// Draws `content` over everything, to the right of its parent.
pub(crate) struct Float {
    pub content: Option<AnyElement>,
}

impl Element for Float {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        // As large as the parent, whose place is the one that counts.
        let mut style = GpuiStyle {
            position: Position::Absolute,
            ..GpuiStyle::default()
        };
        style.inset = gpui::Edges::all(px(0.).into());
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
    ) {
        let Some(content) = self.content.take() else {
            return;
        };
        let place = Place::Beside {
            side: Side::Right,
            align: Align::Start,
            wide: false,
        };
        let mut element = floating(content, bounds, place, window);
        element.layout_as_root(viewport(window), window, cx);
        window.defer_draw(element, Point::default(), 1, None);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// See [`Runtime::anchor`].
pub(crate) type Handling = Option<Weak<Anchor>>;
