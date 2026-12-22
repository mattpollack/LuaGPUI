//! The layers of a window: what LuaGPUI draws over what the app's `render`
//! returned. There are four [`Kind`]s:
//!
//! * a *picker* covers the window: the command line, the palette,
//!   `gpui.ui.select` and `gpui.ui.input_prompt`, written in Lua in `overlay.lua`;
//! * a *menu* is a menu or the list of a dropdown (`popups.lua`);
//! * a *popup* shows the content of an element's `popup` option, and a *dialog*
//!   that of `gpui.ui.dialog`. They are there for as long as `render` says so.
//!
//! This module keeps the stack of them, and decides about keys and focus.
//! [`crate::popup`] says where they go and draws them.
//!
//! * The stack lives in [`Shared`](crate::runtime::Shared), not in a loaded file,
//!   so hot reload doesn't touch it. The window's [`LuaView`] keeps the views. So
//!   `gpui.api.focus` and `scroll_to` find elements in layers, but the app's
//!   `key_context`s don't apply there.
//! * A window has at most one picker or menu: showing one replaces the other.
//!   Popups and dialogs can be under it, and over each other.
//! * **Only the top layer handles keys** ([`intercept_keys`]), and it does so
//!   before any binding: a global binding of escape can't get in the way. Pickers
//!   and menus have an `on_key`; for popups and dialogs, only escape is special.
//! * A layer takes the focus. The element that had it gets it back when the layer
//!   closes, unless the focus moved elsewhere in the meantime.

use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui::{AnyWindowHandle, App, Entity, FocusHandle, KeyDownEvent, Keystroke, Window};
use gpui::{WeakFocusHandle, point};
use mlua::{Function, Lua, MultiValue, Table, Value};

use crate::api::shared;
use crate::component::{self, ComponentDesc};
use crate::element::{Content, Element, Node, rt_err};
use crate::events;
use crate::focus::PendingFocus;
use crate::input::push_app;
use crate::popup::{Anchor, FocusTarget, Place, PopupDesc, parse_place};
use crate::runtime::{Runtime, WindowId, report_error};
use crate::style::Style;
use crate::view::{LuaView, Owners};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Picker,
    Menu,
    Popup,
    Dialog,
}

/// What a layer shows.
#[derive(Clone)]
pub(crate) enum LayerContent {
    Component(ComponentDesc),
    /// From the latest render of the element that it belongs to, with how many
    /// components are around it.
    Node(Node, usize),
}

struct Layer {
    /// Tells it from the others. Higher in the stack means a higher number.
    token: u64,
    kind: Kind,
    content: LayerContent,
    place: Place,
    style: Style,
    focus: FocusTarget,
    /// The element that it belongs to.
    anchor: Option<Weak<Anchor>>,
    owners: Option<Owners>,
    /// `on_key(ev)` returns `true` if the key is dealt with.
    on_key: Option<Function>,
    /// Called if a picker goes away by other means than `close`: another one
    /// replaces it, or the window closes.
    on_replaced: Option<Function>,
    on_close: Option<Function>,
    on_enter: Option<Function>,
    /// Around everything in the layer.
    handle: Option<FocusHandle>,
    /// `None` until it is [`shown`].
    previous: Option<Previous>,
}

/// Where the focus was before the layer.
#[derive(Clone)]
enum Previous {
    Element(WeakFocusHandle),
    /// The target of a `gpui.api.focus` that waits for the next frame.
    Requested(String),
    Nothing,
}

impl Previous {
    fn now(window: &Window, cx: &App) -> Self {
        match window.focused(cx) {
            Some(handle) => Previous::Element(handle.downgrade()),
            None => Previous::Nothing,
        }
    }
}

/// Part of [`crate::runtime::Shared`].
#[derive(Default)]
pub(crate) struct Overlays {
    /// The layers of each window, the top one last.
    stacks: HashMap<WindowId, Vec<Layer>>,
    last_token: u64,
    /// [`intercept_keys`] is registered.
    intercepting: bool,
    /// Enter went down in a dialog, and nothing in it has used it yet.
    enter: bool,
}

impl Overlays {
    /// The windows that have a layer are few, and most frames have none.
    pub(crate) fn any(&self, win: WindowId) -> bool {
        self.stacks.get(&win).is_some_and(|stack| !stack.is_empty())
    }

    fn find(&mut self, win: WindowId, token: u64) -> Option<&mut Layer> {
        let stack = self.stacks.get_mut(&win)?;
        stack.iter_mut().find(|layer| layer.token == token)
    }

    fn top(&self, win: WindowId) -> Option<&Layer> {
        self.stacks.get(&win)?.last()
    }

    fn remove(&mut self, win: WindowId, token: u64) -> Option<Layer> {
        let stack = self.stacks.get_mut(&win)?;
        let i = stack.iter().position(|layer| layer.token == token)?;
        Some(stack.remove(i))
    }

    /// What tab can reach: the elements in the top layer, if there is one that has
    /// the focus.
    pub(crate) fn tab_scope(&self, win: WindowId) -> Option<FocusHandle> {
        let top = self.top(win)?;
        let handle = top.handle.clone();
        handle.filter(|_| top.focus != FocusTarget::Keep)
    }

    /// An element was clicked with the keyboard.
    pub(crate) fn key_clicked(&mut self) {
        self.enter = false;
    }
}

/// A layer, for [`crate::popup`] to draw.
pub(crate) struct Shown {
    pub token: u64,
    pub kind: Kind,
    pub view: Entity<LuaView>,
    pub handle: FocusHandle,
    pub place: Place,
    pub anchor: Option<Rc<Anchor>>,
    pub style: Style,
}

/// The layers of a window, lowest first, with the views that `root` keeps for them.
pub(crate) fn shown_layers(
    rt: &Runtime,
    win: WindowId,
    root: &Entity<LuaView>,
    cx: &mut App,
) -> Vec<Shown> {
    if !rt.shared.borrow().overlays.any(win) && !root.read(cx).has_layers() {
        return Vec::new();
    }
    let contents: Vec<_> = {
        let mut shared = rt.shared.borrow_mut();
        let layers = shared.overlays.stacks.entry(win).or_default();
        for layer in layers.iter_mut() {
            layer
                .handle
                .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        }
        layers
            .iter()
            .map(|l| (l.token, l.content.clone()))
            .collect()
    };
    let views = root.update(cx, |root, cx| root.sync_layers(contents, cx));
    let shared = rt.shared.borrow();
    let layers = shared.overlays.stacks.get(&win).into_iter().flatten();
    let shown = layers.zip(views).filter_map(|(layer, view)| {
        Some(Shown {
            token: layer.token,
            kind: layer.kind,
            view,
            handle: layer.handle.clone()?,
            place: layer.place,
            anchor: layer.anchor.as_ref().and_then(Weak::upgrade),
            style: layer.style.clone(),
        })
    });
    shown.collect()
}

/// Chunk name of `overlay.lua`.
const OVERLAY_CHUNK: &str = "gpui.overlay";

pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let host = lua.create_table()?;
    host.set(
        "is_window",
        lua.create_function(|lua, win: Value| {
            let requested = shared(lua).borrow().windows_requested();
            let win = win.as_integer().and_then(|n| u64::try_from(n).ok());
            Ok(win.is_some_and(|win| win > 0 && win <= requested))
        })?,
    )?;
    // with_window(what, win?, fn): calls fn(win) once control returns to gpui,
    // which knows the active window if there is no `win`.
    host.set(
        "with_window",
        lua.create_function(
            |lua, (what, win, f): (String, Option<WindowId>, Function)| {
                let rt = runtime(lua)?;
                push_app(lua, move |cx| match target(&rt, win, cx) {
                    Ok(win) => {
                        rt.call_reporting(&what, &f, win);
                    }
                    Err(message) => report_error(&what, &rt_err(message)),
                });
                Ok(())
            },
        )?,
    )?;
    host.set("show", lua.create_function(show)?)?;
    host.set(
        "close",
        lua.create_function(|lua, (win, token): (WindowId, u64)| {
            let rt = runtime(lua)?;
            push_app(lua, close(&rt, win, token));
            Ok(())
        })?,
    )?;
    // redraw(): what a key binding does after running Lua code of the app.
    host.set(
        "redraw",
        lua.create_function(|lua, ()| {
            let rt = runtime(lua)?;
            push_app(lua, move |cx| rt.notify_all(cx));
            Ok(())
        })?,
    )?;
    // try(what, fn, ...) -> true, result | false, message. Like pcall, but
    // reports the error, and the message has no traceback.
    host.set(
        "try",
        lua.create_function(|lua, (what, f, args): (String, Function, MultiValue)| {
            match f.call::<Value>(args) {
                Ok(value) => Ok((true, value)),
                Err(e) => {
                    report_error(&what, &e);
                    let message = lua.create_string(message(&e))?;
                    Ok((false, Value::String(message)))
                }
            }
        })?,
    )?;
    lua.load(include_str!("overlay.lua"))
        .set_name(format!("={OVERLAY_CHUNK}"))
        .call((gpui.clone(), host))
}

fn runtime(lua: &Lua) -> mlua::Result<Runtime> {
    Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))
}

/// The error without tracebacks: what fits in a message line.
fn message(err: &mlua::Error) -> String {
    match err {
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            message(cause)
        }
        mlua::Error::RuntimeError(message) => without_traceback(message),
        other => without_traceback(&other.to_string()),
    }
}

pub(crate) fn without_traceback(message: &str) -> String {
    let end = message.find("\nstack traceback:");
    message[..end.unwrap_or(message.len())].trim().to_string()
}

/// The window an overlay goes in: `win`, else the active one, else the only one.
pub(crate) fn target(rt: &Runtime, win: Option<WindowId>, cx: &App) -> Result<WindowId, String> {
    let shared = rt.shared.borrow();
    let usable = shared.usable_windows();
    if let Some(win) = win {
        let open = usable.contains(&win);
        return open
            .then_some(win)
            .ok_or_else(|| format!("window {win} is closed"));
    }
    let active = shared.wins.active();
    let active = active.or_else(|| shared.window_id(cx.active_window()?));
    match (active, &usable[..]) {
        (Some(win), _) => Ok(win),
        (None, [only]) => Ok(*only),
        _ => Err("no Lua window is active: pass opts.win".into()),
    }
}

/// `show(win, element, focus, on_key, on_replaced) -> token`: a picker.
fn show(
    lua: &Lua,
    (win, element, focus, on_key, on_replaced): (
        WindowId,
        mlua::UserDataRef<Element>,
        String,
        Function,
        Function,
    ),
) -> mlua::Result<u64> {
    let rt = runtime(lua)?;
    let mut layer = component_layer(Kind::Picker, &element)?;
    layer.focus = FocusTarget::Id(focus);
    layer.on_key = Some(on_key);
    layer.on_replaced = Some(on_replaced);
    Ok(push_layer(&rt, win, layer))
}

/// `show_menu(win, element, on_key, place?) -> token`. It belongs to the element
/// whose handler runs, if that has an [`Anchor`]. `place`: see [`parse_place`].
pub(crate) fn show_menu(
    lua: &Lua,
    (win, element, on_key, place): (
        WindowId,
        mlua::UserDataRef<Element>,
        Function,
        Option<Table>,
    ),
) -> mlua::Result<u64> {
    let rt = runtime(lua)?;
    let mut layer = component_layer(Kind::Menu, &element)?;
    layer.on_key = Some(on_key);
    layer.place = parse_place(place)?;
    let anchor = rt.anchor().filter(|anchor| anchor.win == win);
    if let Some(anchor) = &anchor {
        layer.anchor = Some(Rc::downgrade(anchor));
        layer.owners = anchor.owners.borrow().clone();
    }
    let token = push_layer(&rt, win, layer);
    if let Some(anchor) = anchor {
        anchor.holds(token);
    }
    Ok(token)
}

fn component_layer(kind: Kind, element: &Element) -> mlua::Result<Layer> {
    let Content::Component(component) = &element.0.content else {
        return Err(rt_err("an overlay must be a component".into()));
    };
    Ok(Layer::new(kind, LayerContent::Component(component.clone())))
}

impl Layer {
    fn new(kind: Kind, content: LayerContent) -> Self {
        Self {
            token: 0,
            kind,
            content,
            place: Place::Window,
            style: Style::default(),
            focus: FocusTarget::Layer,
            anchor: None,
            owners: None,
            on_key: None,
            on_replaced: None,
            on_close: None,
            on_enter: None,
            handle: None,
            previous: None,
        }
    }
}

/// Puts a layer on top, in place of the picker or menu that is there. It gets the
/// focus once control returns to gpui.
fn push_layer(rt: &Runtime, win: WindowId, mut layer: Layer) -> u64 {
    let (token, replaced) = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        overlays.last_token += 1;
        let token = overlays.last_token;
        layer.token = token;
        let stack = overlays.stacks.entry(win).or_default();
        let old = |layer: &mut Layer| matches!(layer.kind, Kind::Picker | Kind::Menu);
        let replaced: Vec<_> = stack.extract_if(.., old).collect();
        // Not the replaced one is where the focus goes back to.
        if let Some(old) = replaced.first()
            && old.previous.is_some()
        {
            layer.previous = old.previous.clone();
        }
        stack.push(layer);
        (token, replaced)
    };
    push_app(&rt.lua, {
        let rt = rt.clone();
        move |cx| {
            intercept_keys(&rt, cx);
            // Deferred: the window is borrowed if one of its handlers runs.
            cx.defer(move |cx| shown(&rt, win, token, cx));
        }
    });
    for old in replaced {
        if let Some(on_replaced) = &old.on_replaced {
            rt.call_reporting("replaced overlay", on_replaced, ());
        }
    }
    token
}

/// Shows `desc` for the element of `anchor`, or what changed in it. The view that
/// draws the element calls this in every frame that builds it.
pub(crate) fn present(
    rt: &Runtime,
    anchor: &Rc<Anchor>,
    desc: &PopupDesc,
    owners: Owners,
    depth: usize,
    window: &Window,
    cx: &mut App,
) {
    let win = anchor.win;
    let kind = if desc.modal {
        Kind::Dialog
    } else {
        Kind::Popup
    };
    let mut layer = Layer::new(kind, LayerContent::Node(desc.content.clone(), depth));
    layer.place = desc.place;
    layer.style = desc.style.clone();
    layer.focus = desc.focus.clone();
    layer.anchor = Some(Rc::downgrade(anchor));
    layer.owners = Some(owners);
    layer.on_close = desc.on_close.clone();
    layer.on_enter = desc.on_enter.clone();
    let open = anchor.popup.get().filter(|token| {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        overlays.find(win, *token).is_some()
    });
    if let Some(token) = open {
        let old = {
            let overlays = &mut rt.shared.borrow_mut().overlays;
            overlays.find(win, token).map(|old| {
                layer.token = token;
                layer.handle = old.handle.take();
                layer.previous = old.previous.take();
                std::mem::replace(old, layer)
            })
        };
        drop(old); // Lua values, dropped while nothing is borrowed
        return;
    }
    // Before the frame ends: `gpui.api.focus` may name an element in the layer.
    layer.previous = Some(Previous::now(window, cx));
    let token = push_layer(rt, win, layer);
    anchor.popup.set(Some(token));
    anchor.holds(token);
    let rt = rt.clone();
    cx.defer(move |cx| rt.flush(cx));
}

/// Moves the focus into a new layer.
fn shown(rt: &Runtime, win: WindowId, token: u64, cx: &mut App) {
    let (window, focus, place) = {
        let mut shared = rt.shared.borrow_mut();
        let requested = shared.pending_focus.get(&win);
        let requested = requested.filter(|p| p.applied.is_none());
        let requested = requested.and_then(|p| p.target.clone());
        let Some(layer) = shared.overlays.find(win, token) else {
            return; // closed already
        };
        if let (None, Some(id)) = (&layer.previous, requested) {
            layer.previous = Some(Previous::Requested(id));
        }
        let (focus, place) = (layer.focus.clone(), layer.place);
        (shared.window(win), focus, place)
    };
    let Some((window, view)) = window else {
        // Not open yet: its first frame applies it.
        if let FocusTarget::Id(focus) = focus {
            let pending = PendingFocus {
                target: Some(focus),
                applied: None,
            };
            rt.shared.borrow_mut().pending_focus.insert(win, pending);
        }
        return;
    };
    // These fail only if the window was closed.
    let _ = window.update(cx, |_, window, cx| {
        let handle = {
            let mut shared = rt.shared.borrow_mut();
            let Some(layer) = shared.overlays.find(win, token) else {
                return;
            };
            if place == Place::Mouse {
                let mouse = window.mouse_position();
                layer.place = Place::At(point(mouse.x, mouse.y));
            }
            let new = || cx.focus_handle().tab_stop(false);
            let handle = layer.handle.get_or_insert_with(new).clone();
            // An element in it may have the focus already.
            let inside = handle.contains_focused(window, cx);
            let popup = matches!(layer.kind, Kind::Popup | Kind::Dialog);
            if !inside && (popup || layer.previous.is_none()) {
                layer.previous = Some(Previous::now(window, cx));
            }
            handle
        };
        let _ = view.update(cx, |view, cx| match focus {
            FocusTarget::Id(id) => {
                view.invalidate(cx);
                view.focus(win, Some(id), window, cx);
            }
            FocusTarget::Layer => {
                if !handle.contains_focused(window, cx) {
                    window.focus(&handle, cx);
                }
                view.redraw(cx);
            }
            FocusTarget::Keep => view.redraw(cx),
        });
    });
}

/// Takes a layer off the stack, if it is still there. The result gives the focus
/// back, and has to run.
pub(crate) fn close(rt: &Runtime, win: WindowId, token: u64) -> impl FnOnce(&mut App) + use<> {
    let layer = rt.shared.borrow_mut().overlays.remove(win, token);
    let rt = rt.clone();
    move |cx| {
        if let Some(layer) = layer {
            // Deferred: the window is borrowed if one of its handlers runs.
            cx.defer(move |cx| closed(&rt, win, layer, cx));
        }
    }
}

pub(crate) fn close_layer(rt: &Runtime, win: WindowId, token: u64, cx: &mut App) {
    close(rt, win, token)(cx);
}

/// Draws the window with the layers that it has now.
fn redraw(rt: &Runtime, win: WindowId, cx: &mut App) {
    let view = rt.shared.borrow().windows.get(&win).cloned();
    if let Some(view) = view {
        // Fails only if the window was closed.
        let _ = view.update(cx, |view, cx| view.redraw(cx));
    }
}

/// Gives the focus back, unless it has moved on.
fn closed(rt: &Runtime, win: WindowId, old: Layer, cx: &mut App) {
    let window = rt.shared.borrow().window(win);
    let id = match &old.focus {
        FocusTarget::Id(id) => Some(id.as_str()),
        _ => None,
    };
    let (moved, below) = {
        let mut shared = rt.shared.borrow_mut();
        let stack = shared.overlays.stacks.get_mut(&win);
        let stack = stack.map(|stack| &mut stack[..]).unwrap_or_default();
        if let Some(next) = stack.iter_mut().find(|layer| layer.token > old.token) {
            // One on top of it stays. When that closes, the focus can't go to `old`.
            let lost = match &next.previous {
                None => true,
                Some(Previous::Element(focused)) => {
                    let ours = focused.upgrade().map(|focused| {
                        let ((window, _), handle) = window.as_ref().zip(old.handle.as_ref())?;
                        let ours =
                            window.update(cx, |_, window, _| handle.contains(&focused, window));
                        ours.ok()
                    });
                    match ours {
                        None => true, // it went with `old`
                        Some(ours) => ours.unwrap_or(false),
                    }
                }
                Some(_) => false,
            };
            if lost {
                next.previous = old.previous;
            }
            drop(shared);
            redraw(rt, win, cx);
            return;
        }
        let below = stack.last().and_then(|layer| layer.handle.clone());
        let target = shared.pending_focus.get(&win).map(|p| p.target.as_deref());
        let moved = target.is_some_and(|target| target != id);
        if !moved && id.is_some() {
            shared.pending_focus.remove(&win);
        }
        (moved, below)
    };
    let Some((window, view)) = window else {
        if let (false, Some(Previous::Requested(id))) = (moved, old.previous) {
            crate::focus::request(rt, win, Some(id), cx);
        }
        return;
    };
    // These fail only if the window was closed.
    let _ = window.update(cx, |_, window, cx| {
        let _ = view.update(cx, |view, cx| {
            view.redraw(cx);
            let focused = window.focused(cx);
            let inside = |f: &FocusHandle| {
                f.is_focused(window)
                    && old
                        .handle
                        .as_ref()
                        .is_some_and(|h| h.contains(f, window) || h == f)
            };
            let ours = focused.as_ref().is_none_or(inside);
            if moved || !ours || old.focus == FocusTarget::Keep {
                return;
            }
            match old.previous {
                Some(Previous::Requested(id)) => view.focus(win, Some(id), window, cx),
                Some(Previous::Element(handle)) if let Some(handle) = handle.upgrade() => {
                    window.focus(&handle, cx);
                }
                _ => match below {
                    Some(below) => window.focus(&below, cx),
                    None => window.blur(cx),
                },
            }
        });
    });
}

/// `choose(win, token, what, everywhere, fn, ...)`: closes a menu and then calls the
/// app's `fn(...)`, like a handler of the element that the menu belongs to.
/// `everywhere`: re-renders all windows, as the menu bar does.
pub(crate) fn choose(
    lua: &Lua,
    (win, token, what, everywhere, f, args): (WindowId, u64, String, bool, Function, MultiValue),
) -> mlua::Result<()> {
    let rt = runtime(lua)?;
    let owners = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        overlays.find(win, token).map(|layer| layer.owners.clone())
    };
    let Some(owners) = owners else {
        return Ok(()); // closed already
    };
    push_app(lua, close(&rt, win, token));
    push_app(lua, move |cx| {
        // After the focus is back, so that `fn` can move it.
        cx.defer(move |cx| call_app(&rt, &what, &f, args, owners.as_ref(), everywhere, cx));
    });
    Ok(())
}

fn call_app(
    rt: &Runtime,
    what: &str,
    f: &Function,
    args: impl mlua::IntoLuaMulti,
    owners: Option<&Owners>,
    everywhere: bool,
    cx: &mut App,
) {
    if rt.wants_render(&|| what.to_string(), f.call(args)) {
        if let Some(owners) = owners {
            owners.invalidate(cx);
        }
        if everywhere || owners.is_none() {
            rt.notify_all(cx);
        }
    }
    rt.flush(cx);
}

/// The user wants a layer to go: `reason` is "escape", "outside" (a click there) or
/// "inactive" (the window). For popups and dialogs, that is up to the app.
pub(crate) fn dismiss(rt: &Runtime, win: WindowId, token: u64, reason: &str, cx: &mut App) {
    let call = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        let Some(layer) = overlays.find(win, token) else {
            return;
        };
        match layer.kind {
            Kind::Picker | Kind::Menu => None,
            Kind::Popup | Kind::Dialog => Some((layer.on_close.clone(), layer.owners.clone())),
        }
    };
    match call {
        None => close_layer(rt, win, token, cx),
        Some((Some(on_close), owners)) => {
            call_app(
                rt,
                "on_close handler",
                &on_close,
                reason,
                owners.as_ref(),
                false,
                cx,
            );
        }
        Some((None, _)) => {}
    }
}

/// Another window or app got the focus: menus and popups close.
pub(crate) fn deactivated(rt: &Runtime, win: WindowId, cx: &mut App) {
    let transient: Vec<u64> = {
        let shared = rt.shared.borrow();
        let layers = shared.overlays.stacks.get(&win).into_iter().flatten();
        let transient = layers.filter(|l| matches!(l.kind, Kind::Menu | Kind::Popup));
        transient.map(|layer| layer.token).rev().collect()
    };
    for token in transient {
        dismiss(rt, win, token, "inactive", cx);
    }
}

/// The window is gone, and its layers with it.
pub(crate) fn window_closed(rt: &Runtime, win: WindowId) {
    let stack = rt.shared.borrow_mut().overlays.stacks.remove(&win);
    for layer in stack.into_iter().flatten() {
        if let Some(on_replaced) = &layer.on_replaced {
            rt.call_reporting("closed overlay", on_replaced, ());
        }
    }
}

/// What the top layer does with keys.
enum Keys {
    Call(Function),
    /// Escape closes this one.
    Escape(u64),
}

/// Offers every key to the top layer of its window first.
fn intercept_keys(rt: &Runtime, cx: &mut App) {
    if std::mem::replace(&mut rt.shared.borrow_mut().overlays.intercepting, true) {
        return;
    }
    let rt = rt.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        let Some((win, keys)) = keys(&rt, window.window_handle()) else {
            return;
        };
        match keys {
            Keys::Call(on_key) => {
                let event = KeyDownEvent {
                    keystroke: event.keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                };
                if handle_key(&rt, &on_key, &event, window) {
                    cx.stop_propagation();
                }
                rt.flush(cx);
            }
            Keys::Escape(token) => {
                let key = &event.keystroke;
                if key.key == "escape" && !key.modifiers.modified() {
                    cx.stop_propagation();
                    // Deferred: Lua may ask about the window.
                    let rt = rt.clone();
                    cx.defer(move |cx| dismiss(&rt, win, token, "escape", cx));
                }
            }
        }
    })
    .detach();
}

fn keys(rt: &Runtime, window: AnyWindowHandle) -> Option<(WindowId, Keys)> {
    let shared = rt.shared.borrow();
    let win = shared.window_id(window)?;
    let layer = shared.overlays.top(win)?;
    let keys = match &layer.on_key {
        Some(on_key) => Keys::Call(on_key.clone()),
        None => Keys::Escape(layer.token),
    };
    Some((win, keys))
}

fn handle_key(rt: &Runtime, on_key: &Function, event: &KeyDownEvent, window: &Window) -> bool {
    match events::key_down(&rt.lua, event, window).and_then(|ev| on_key.call::<Value>(ev)) {
        Ok(handled) => matches!(handled, Value::Boolean(true)),
        Err(e) => {
            report_error("key in an overlay", &e);
            true
        }
    }
}

// Enter presses the default button of a dialog, unless the element with the focus
// uses it. An input does so when the key goes down, so that it doesn't get here. A
// button is clicked when the key comes up (`key_clicked`), so wait for that.

pub(crate) fn enter_down(rt: &Runtime, key: &Keystroke) {
    let enter = key.key == "enter" && !key.modifiers.modified();
    rt.shared.borrow_mut().overlays.enter = enter;
}

pub(crate) fn enter_up(rt: &Runtime, win: WindowId, token: u64, key: &Keystroke, cx: &mut App) {
    let call = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        if !std::mem::take(&mut overlays.enter) || key.key != "enter" {
            return;
        }
        let layer = overlays.find(win, token);
        layer.and_then(|l| Some((l.on_enter.clone()?, l.owners.clone())))
    };
    if let Some((on_enter, owners)) = call {
        call_app(
            rt,
            "default button",
            &on_enter,
            (),
            owners.as_ref(),
            false,
            cx,
        );
    }
}

/// The type of a layer's content, for tests.
#[cfg(test)]
pub(crate) fn kinds(rt: &Runtime, win: WindowId) -> Vec<Kind> {
    let shared = rt.shared.borrow();
    let layers = shared.overlays.stacks.get(&win).into_iter().flatten();
    layers.map(|layer| layer.kind).collect()
}

/// The view of a layer that is seen for the first time.
pub(crate) fn create_view(
    rt: &Runtime,
    win: Option<WindowId>,
    content: &LayerContent,
    cx: &mut App,
) -> Entity<LuaView> {
    match content {
        LayerContent::Component(desc) => component::create(rt, win, 1, desc, cx),
        LayerContent::Node(node, depth) => {
            component::create_popup(rt, win, *depth, node.clone(), cx)
        }
    }
}
