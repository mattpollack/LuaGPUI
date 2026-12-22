//! The overlay of a window: one component that LuaGPUI draws over what the
//! app's `render` returned, without the app taking part. The command line, the
//! palette, `gpui.ui.select` and `gpui.ui.input_prompt` are such components,
//! written in Lua in `overlay.lua`. This module is the slot they go in.
//!
//! * A window has at most one [`Overlay`]; showing another one replaces it.
//!   It lives in [`Shared`](crate::runtime::Shared), not in a loaded file, so
//!   hot reload doesn't touch it.
//! * The window's [`LuaView`] keeps the component's view next to the app's own
//!   elements and [`over`] draws it on top. So `gpui.api.focus` and
//!   `scroll_to` find its elements, but the app's `key_context`s don't apply.
//! * While it is shown, every key goes to its `on_key` before any binding
//!   ([`intercept_keys`]): a global binding of escape can't get in the way.
//! * The element that had the focus gets it back when the overlay closes,
//!   unless Lua moved the focus elsewhere in the meantime.

use std::collections::HashMap;

use gpui::{
    AnyElement, AnyWindowHandle, App, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Styled, WeakFocusHandle, Window, div,
};
use mlua::{Function, Lua, MultiValue, Table, Value};

use crate::api::shared;
use crate::component::ComponentDesc;
use crate::element::{Content, Element, rt_err};
use crate::events;
use crate::focus::PendingFocus;
use crate::input::push_app;
use crate::runtime::{Runtime, WindowId, report_error};
use crate::view::LuaView;

struct Overlay {
    /// Tells it from the ones before and after it in the same window.
    token: u64,
    component: ComponentDesc,
    /// The id of the input in it that gets the focus.
    focus: String,
    /// `on_key(ev)` returns `true` if the key is dealt with.
    on_key: Function,
    /// Called if it goes away by other means than `close`: another overlay
    /// replaces it, or the window closes.
    on_replaced: Function,
}

/// Where the focus was before the overlay.
enum Previous {
    Element(WeakFocusHandle),
    /// The target of a `gpui.api.focus` that waits for the next frame.
    Requested(String),
    Nothing,
}

/// Part of [`crate::runtime::Shared`].
#[derive(Default)]
pub(crate) struct Overlays {
    open: HashMap<WindowId, Overlay>,
    previous: HashMap<WindowId, Previous>,
    last_token: u64,
    /// [`intercept_keys`] is registered.
    intercepting: bool,
}

impl Overlays {
    /// What to draw over the window's content.
    pub(crate) fn component(&self, win: WindowId) -> Option<(u64, ComponentDesc)> {
        let overlay = self.open.get(&win)?;
        Some((overlay.token, overlay.component.clone()))
    }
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
    host.set("close", lua.create_function(close)?)?;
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

/// `show(win, element, focus, on_key, on_replaced) -> token`.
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
    let Content::Component(component) = &element.0.content else {
        return Err(rt_err("an overlay must be a component".into()));
    };
    let rt = runtime(lua)?;
    let (token, replaced) = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        overlays.last_token += 1;
        let overlay = Overlay {
            token: overlays.last_token,
            component: component.clone(),
            focus,
            on_key,
            on_replaced,
        };
        (overlay.token, overlays.open.insert(win, overlay))
    };
    push_app(lua, {
        let rt = rt.clone();
        move |cx| {
            intercept_keys(&rt, cx);
            // Deferred: the window is borrowed if one of its handlers runs.
            cx.defer(move |cx| shown(&rt, win, cx));
        }
    });
    if let Some(old) = replaced {
        rt.call_reporting("replaced overlay", &old.on_replaced, ());
    }
    Ok(token)
}

/// Moves the focus into the overlay, once its first frame has been drawn.
fn shown(rt: &Runtime, win: WindowId, cx: &mut App) {
    let (window, focus) = {
        let mut shared = rt.shared.borrow_mut();
        let Some(overlay) = shared.overlays.open.get(&win) else {
            return; // closed already
        };
        let focus = overlay.focus.clone();
        if !shared.overlays.previous.contains_key(&win) {
            let requested = shared.pending_focus.get(&win);
            let requested = requested.filter(|p| p.applied.is_none());
            if let Some(id) = requested.and_then(|p| p.target.clone()) {
                let previous = Previous::Requested(id);
                shared.overlays.previous.insert(win, previous);
            }
        }
        (shared.window(win), focus)
    };
    let Some((window, view)) = window else {
        // Not open yet: its first frame applies it.
        let pending = PendingFocus {
            target: Some(focus),
            applied: None,
        };
        rt.shared.borrow_mut().pending_focus.insert(win, pending);
        return;
    };
    // These fail only if the window was closed.
    let _ = window.update(cx, |_, window, cx| {
        let previous = match window.focused(cx) {
            Some(handle) => Previous::Element(handle.downgrade()),
            None => Previous::Nothing,
        };
        {
            let previouses = &mut rt.shared.borrow_mut().overlays.previous;
            previouses.entry(win).or_insert(previous);
        }
        let _ = view.update(cx, |view, cx| {
            view.invalidate(cx);
            view.focus(win, Some(focus), window, cx);
        });
    });
}

/// `close(win, token)`: removes the overlay, if it is still that one.
fn close(lua: &Lua, (win, token): (WindowId, u64)) -> mlua::Result<()> {
    let rt = runtime(lua)?;
    let overlay = {
        let open = &mut rt.shared.borrow_mut().overlays.open;
        match open.get(&win) {
            Some(overlay) if overlay.token == token => open.remove(&win),
            _ => None,
        }
    };
    if let Some(overlay) = overlay {
        push_app(lua, move |cx| {
            cx.defer(move |cx| closed(&rt, win, &overlay.focus, cx));
        });
    }
    Ok(())
}

/// Gives the focus back, unless it has moved on.
fn closed(rt: &Runtime, win: WindowId, focus: &str, cx: &mut App) {
    let (window, previous, moved) = {
        let mut shared = rt.shared.borrow_mut();
        if shared.overlays.open.contains_key(&win) {
            return; // another one was shown right away
        }
        let previous = shared.overlays.previous.remove(&win);
        let target = shared.pending_focus.get(&win).map(|p| p.target.as_deref());
        let moved = target.is_some_and(|target| target != Some(focus));
        if !moved {
            shared.pending_focus.remove(&win);
        }
        (shared.window(win), previous, moved)
    };
    let Some((window, view)) = window else {
        if let (false, Some(Previous::Requested(id))) = (moved, previous) {
            crate::focus::request(rt, win, Some(id), cx);
        }
        return;
    };
    // These fail only if the window was closed.
    let _ = window.update(cx, |_, window, cx| {
        let _ = view.update(cx, |view, cx| {
            view.invalidate(cx);
            let focused = window.focused(cx);
            let ours = focused.is_none() || focused == view.overlay_focusable(focus, cx);
            if moved || !ours {
                return;
            }
            match previous {
                Some(Previous::Requested(id)) => view.focus(win, Some(id), window, cx),
                Some(Previous::Element(handle)) if let Some(handle) = handle.upgrade() => {
                    window.focus(&handle, cx);
                }
                _ => window.blur(cx),
            }
        });
    });
}

/// The window of the overlay is gone.
pub(crate) fn window_closed(rt: &Runtime, win: WindowId) {
    let overlay = {
        let overlays = &mut rt.shared.borrow_mut().overlays;
        overlays.previous.remove(&win);
        overlays.open.remove(&win)
    };
    if let Some(overlay) = overlay {
        rt.call_reporting("closed overlay", &overlay.on_replaced, ());
    }
}

/// Offers every key to the overlay of its window first.
fn intercept_keys(rt: &Runtime, cx: &mut App) {
    if std::mem::replace(&mut rt.shared.borrow_mut().overlays.intercepting, true) {
        return;
    }
    let rt = rt.clone();
    cx.intercept_keystrokes(move |event, window, cx| {
        let Some(on_key) = on_key(&rt, window.window_handle()) else {
            return;
        };
        let event = KeyDownEvent {
            keystroke: event.keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        };
        if handle_key(&rt, &on_key, &event, window) {
            cx.stop_propagation();
        }
        rt.flush(cx);
    })
    .detach();
}

fn on_key(rt: &Runtime, window: AnyWindowHandle) -> Option<Function> {
    let shared = rt.shared.borrow();
    let overlay = shared.overlays.open.get(&shared.window_id(window)?)?;
    Some(overlay.on_key.clone())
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

/// Draws the overlay over a window's content, which gets no mouse events then.
pub(crate) fn over(content: AnyElement, overlay: Option<Entity<LuaView>>) -> AnyElement {
    let Some(overlay) = overlay else {
        return content;
    };
    div()
        .relative()
        .size_full()
        .child(content)
        .child(div().absolute().inset_0().occlude().child(overlay))
        .into_any_element()
}
