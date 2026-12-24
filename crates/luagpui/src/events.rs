//! gpui input events → the Lua tables passed to element handlers.
//!
//! Positions (`x`, `y`) are pixels from the window's top left corner. Every
//! table has `modifiers = { shift, ctrl, alt, cmd, platform, fn }` (booleans;
//! `platform` is gpui's name for `cmd`). Those with a position also have
//! `bounds`, where the element is ([`with_bounds`]).
//!
//! Mouse, scroll, pinch and key events bubble; `ev:stop_propagation()` stops that. It
//! sets a flag that [`crate::view::handle_event`] looks at after the handler
//! returned, since Lua can't reach the `App`.

use gpui::{
    Bounds, ClickEvent, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, PinchEvent, Pixels, Point,
    ScrollEvent, TouchPhase, Window,
};
use mlua::{Lua, LuaString, Table};

use crate::api::shared;

/// The metatable of the events that bubble (Lua app data). It has
/// `ev:stop_propagation()`, so that `pairs(ev)` lists only the event's fields.
struct Bubbling(Table);

pub(crate) fn install(lua: &Lua) -> mlua::Result<()> {
    let methods = lua.create_table()?;
    methods.raw_set(
        "stop_propagation",
        lua.create_function(|lua, ()| {
            shared(lua).borrow_mut().stopped = true;
            Ok(())
        })?,
    )?;
    let metatable = lua.create_table()?;
    metatable.raw_set("__index", methods)?;
    lua.set_app_data(Bubbling(metatable));
    Ok(())
}

/// Gives an event table `stop_propagation`.
fn bubbling(lua: &Lua, ev: Table) -> mlua::Result<Table> {
    let metatable = lua.app_data_ref::<Bubbling>().map(|b| b.0.clone());
    ev.set_metatable(metatable)?;
    Ok(ev)
}

/// Builds the Lua table for a gpui event `E`.
pub(crate) type ToTable<E> = fn(&Lua, &E, &Window) -> mlua::Result<Table>;

fn modifiers(lua: &Lua, m: &Modifiers) -> mlua::Result<Table> {
    let t = lua.create_table_with_capacity(0, 6)?;
    t.raw_set("shift", m.shift)?;
    t.raw_set("ctrl", m.control)?;
    t.raw_set("alt", m.alt)?;
    t.raw_set("cmd", m.platform)?;
    t.raw_set("platform", m.platform)?;
    t.raw_set("fn", m.function)?;
    Ok(t)
}

fn button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Navigate(NavigationDirection::Back) => "back",
        MouseButton::Navigate(NavigationDirection::Forward) => "forward",
    }
}

fn pointer(lua: &Lua, pos: Point<Pixels>, m: &Modifiers) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("x", f32::from(pos.x))?;
    t.raw_set("y", f32::from(pos.y))?;
    t.raw_set("modifiers", modifiers(lua, m)?)?;
    Ok(t)
}

/// A pointer table at the window's current mouse position, for gpui
/// callbacks that carry no event (hover, drag, drop).
pub(crate) fn at_mouse(lua: &Lua, window: &Window) -> mlua::Result<Table> {
    pointer(lua, window.mouse_position(), &window.modifiers())
}

/// Adds `bounds`: the element's, in the latest frame.
pub(crate) fn with_bounds(lua: &Lua, ev: Table, b: Bounds<Pixels>) -> mlua::Result<Table> {
    ev.raw_set("bounds", bounds(lua, b)?)?;
    Ok(ev)
}

pub(crate) fn click(lua: &Lua, e: &ClickEvent, _: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position(), &e.modifiers())?;
    t.raw_set("click_count", e.click_count())?;
    // Enter or space on a focused element also clicks: no button then.
    if let ClickEvent::Mouse(e) = e {
        t.raw_set("button", button_name(e.up.button))?;
    }
    bubbling(lua, t)
}

pub(crate) fn mouse_down(lua: &Lua, e: &MouseDownEvent, _: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    t.raw_set("button", button_name(e.button))?;
    t.raw_set("click_count", e.click_count)?;
    bubbling(lua, t)
}

pub(crate) fn mouse_up(lua: &Lua, e: &MouseUpEvent, _: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    t.raw_set("button", button_name(e.button))?;
    t.raw_set("click_count", e.click_count)?;
    bubbling(lua, t)
}

pub(crate) fn mouse_move(lua: &Lua, e: &MouseMoveEvent, _: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    t.raw_set("button", e.pressed_button.map(button_name))?;
    bubbling(lua, t)
}

/// What an `on_mouse_drag` handler is told (see [`crate::surround`]).
pub(crate) struct MouseDrag {
    pub phase: Phase,
    pub position: Point<Pixels>,
    /// Where the button went down.
    pub start: Point<Pixels>,
    /// The same, from the corner that the element had then.
    pub offset: Point<Pixels>,
    /// The element's, in the latest frame.
    pub bounds: Bounds<Pixels>,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Phase {
    Start,
    Move,
    End,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Start => "start",
            Phase::Move => "move",
            Phase::End => "end",
        }
    }
}

pub(crate) fn mouse_drag(lua: &Lua, e: &MouseDrag) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    t.raw_set("phase", e.phase.name())?;
    t.raw_set("start_x", f32::from(e.start.x))?;
    t.raw_set("start_y", f32::from(e.start.y))?;
    t.raw_set("offset_x", f32::from(e.offset.x))?;
    t.raw_set("offset_y", f32::from(e.offset.y))?;
    bubbling(lua, with_bounds(lua, t, e.bounds)?)
}

pub(crate) fn bounds(lua: &Lua, b: Bounds<Pixels>) -> mlua::Result<Table> {
    let bounds = lua.create_table_with_capacity(0, 4)?;
    bounds.raw_set("x", f32::from(b.origin.x))?;
    bounds.raw_set("y", f32::from(b.origin.y))?;
    bounds.raw_set("width", f32::from(b.size.width))?;
    bounds.raw_set("height", f32::from(b.size.height))?;
    Ok(bounds)
}

pub(crate) fn scroll(lua: &Lua, e: &ScrollEvent, window: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    let delta = e.delta.pixel_delta(window.line_height());
    t.raw_set("dx", f32::from(delta.x))?;
    t.raw_set("dy", f32::from(delta.y))?;
    t.raw_set("precise", e.delta.precise())?;
    bubbling(lua, t)
}

pub(crate) fn pinch(lua: &Lua, e: &PinchEvent, _: &Window) -> mlua::Result<Table> {
    let t = pointer(lua, e.position, &e.modifiers)?;
    let phase = match e.phase {
        TouchPhase::Started => Phase::Start,
        TouchPhase::Moved => Phase::Move,
        TouchPhase::Ended | TouchPhase::Cancelled => Phase::End,
    };
    t.raw_set("phase", phase.name())?;
    t.raw_set("delta", e.delta)?;
    bubbling(lua, t)
}

pub(crate) fn hover(lua: &Lua, hovered: &bool, window: &Window) -> mlua::Result<Table> {
    let t = at_mouse(lua, window)?;
    t.raw_set("hovered", *hovered)?;
    Ok(t)
}

fn key(lua: &Lua, k: &Keystroke, is_held: bool) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("key", k.key.as_str())?;
    t.raw_set("key_char", k.key_char.as_deref())?;
    t.raw_set("modifiers", modifiers(lua, &k.modifiers)?)?;
    t.raw_set("is_held", is_held)?;
    bubbling(lua, t)
}

pub(crate) fn key_down(lua: &Lua, e: &KeyDownEvent, _: &Window) -> mlua::Result<Table> {
    key(lua, &e.keystroke, e.is_held)
}

pub(crate) fn key_up(lua: &Lua, e: &KeyUpEvent, _: &Window) -> mlua::Result<Table> {
    key(lua, &e.keystroke, false)
}

/// For `on_error` of images. `src` is `opts.src`.
pub(crate) fn image_error(lua: &Lua, src: LuaString, message: &str) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.raw_set("src", src)?;
    t.raw_set("message", message)?;
    Ok(t)
}
