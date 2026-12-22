//! Keyboard focus: `gpui.api.focus`, tab navigation, and the `on_focus` and
//! `on_blur` handlers.
//!
//! * [`request`] moves the focus as soon as gpui gives the window back, which
//!   is before the next key event, so that key already goes to the new element.
//!   Only an element that no frame has shown yet has to wait for one (see
//!   [`LuaView::apply_pending_focus`](crate::view::LuaView)).
//! * [`tab_navigation`] observes the keystrokes that no key binding and no
//!   `on_key_down` handler took. gpui keeps the tab order: it collects the
//!   focus handles while it paints.
//! * A [`FocusWatch`] is the state behind the `on_focus` and `on_blur` of one
//!   element: gpui's focus listeners need an entity.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, IntoElement, Pixels, ScrollHandle,
    Styled, Subscription, Window, canvas, point, px,
};
use mlua::Function;

use crate::input::InputState;
use crate::runtime::{Runtime, WindowId};
use crate::view::{LuaView, Owners, handle_event};

/// A `gpui.api.focus` call that the window's next frame has to finish.
pub(crate) struct PendingFocus {
    /// An element id, or `None` to focus nothing.
    pub target: Option<String>,
    /// The element that got the focus already. The next frame may have replaced
    /// it by another one with the same id (in another component, say), or have
    /// left it out.
    pub applied: Option<FocusHandle>,
}

/// Executes `gpui.api.focus(win, target)`.
pub(crate) fn request(rt: &Runtime, win: WindowId, target: Option<String>, cx: &mut App) {
    let rt = rt.clone();
    // Deferred: the window is borrowed if one of its handlers runs.
    cx.defer(move |cx| {
        let Some((window, view)) = rt.shared.borrow().window(win) else {
            // Not open yet: its first frame applies it.
            let pending = PendingFocus {
                target,
                applied: None,
            };
            rt.shared.borrow_mut().pending_focus.insert(win, pending);
            return;
        };
        // These fail only if the window was closed.
        let _ = window.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.focus(win, target, window, cx));
        });
    });
}

/// Makes tab and shift-tab move the focus in the window of `view`.
pub(crate) fn tab_navigation(
    rt: &Runtime,
    win: WindowId,
    window: &Window,
    cx: &mut Context<LuaView>,
) {
    let (rt, this) = (rt.clone(), window.window_handle());
    cx.observe_keystrokes(move |_, event, window, cx| {
        let (key, m) = (&event.keystroke.key, event.keystroke.modifiers);
        let modified = m.control || m.alt || m.platform || m.function;
        if key != "tab" || modified || event.action.is_some() || window.window_handle() != this {
            return;
        }
        let scope = rt.shared.borrow().overlays.tab_scope(win);
        move_focus(m.shift, scope, window, cx);
        // Otherwise the platform would go on to handle the key.
        cx.stop_propagation();
    })
    .detach();
}

/// To the next (or previous) element that tab stops at. Inside `scope`, if there is
/// one: gpui only knows the order of all of them.
fn move_focus(back: bool, scope: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    let mut first = None;
    loop {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let Some(scope) = &scope else { return };
        let focused = window.focused(cx);
        if let Some(focused) = &focused
            && scope != focused
            && scope.contains(focused, window)
        {
            return;
        }
        // Around once: there is nothing in it.
        if focused.is_none() || first.is_some() && focused == first {
            return window.focus(scope, cx);
        }
        first = first.or(focused);
    }
}

/// Calls the `on_focus` and `on_blur` handlers of one element.
pub(crate) struct FocusWatch {
    rt: Runtime,
    /// What the latest render passed; `None` until then.
    handlers: Option<FocusHandlers>,
    _subscriptions: [Subscription; 2],
}

/// The scrolling `div`s around an element, outermost first.
pub(crate) type ScrollSteps = Vec<ScrollHandle>;

/// Where an element sits in scrolled `div`s, so that focusing it scrolls it
/// into view. `outer` is the path through the parent views (components), which
/// the parent rewrites whenever it builds the component.
#[derive(Default)]
pub(crate) struct ScrollPath {
    pub outer: Rc<RefCell<ScrollSteps>>,
    pub own: ScrollSteps,
    /// Where the element was drawn last, written by [`probe`].
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl ScrollPath {
    pub(crate) fn is_empty(&self) -> bool {
        self.own.is_empty() && self.outer.borrow().is_empty()
    }

    /// Moves every scrolling `div` around the element, the innermost first,
    /// as little as it takes to show the element (or its top, if it is
    /// taller), as the last frame had it.
    fn reveal(&self) -> bool {
        let mut target = self.bounds.get();
        let outer = self.outer.borrow();
        let mut moved = false;
        for handle in self.own.iter().rev().chain(outer.iter().rev()) {
            let view = handle.bounds();
            let (dx, dy) = (
                shift(target.left(), target.right(), view.left(), view.right()),
                shift(target.top(), target.bottom(), view.top(), view.bottom()),
            );
            if dx != px(0.) || dy != px(0.) {
                handle.set_offset(handle.offset() + point(dx, dy));
                target.origin += point(dx, dy);
                moved = true;
            }
        }
        moved
    }
}

/// How far to move `lo..hi` so it lies in `view_lo..view_hi`: the start wins
/// if it doesn't fit. Nothing, if it is not drawn (empty bounds).
fn shift(lo: Pixels, hi: Pixels, view_lo: Pixels, view_hi: Pixels) -> Pixels {
    if hi <= lo || view_hi <= view_lo {
        px(0.)
    } else if lo < view_lo || hi - lo > view_hi - view_lo {
        view_lo - lo
    } else if hi > view_hi {
        view_hi - hi
    } else {
        px(0.)
    }
}

/// An element that records the bounds of its parent, which it covers, when
/// painted.
pub(crate) fn probe(bounds: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement + use<> {
    let bounds = bounds.clone();
    canvas(move |b, _, _| bounds.set(b), |_, (), _, _| {})
        .absolute()
        .size_full()
}

pub(crate) struct FocusHandlers {
    pub scrolls: ScrollPath,
    pub owners: Owners,
    pub on_focus: Option<Function>,
    pub on_blur: Option<Function>,
    /// Set if the element is an input: its text is `ev.value`.
    pub input: Option<Entity<InputState>>,
}

impl FocusWatch {
    pub(crate) fn create(
        rt: &Runtime,
        handle: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let rt = rt.clone();
        cx.new(|cx| Self {
            rt,
            handlers: None,
            _subscriptions: [
                // gpui calls the listeners in no useful order while it draws.
                // Deferred once more than `on_blur`, `on_focus` comes after the
                // `on_blur` of the element that had the focus.
                cx.on_focus(handle, window, |watch: &mut Self, window, cx| {
                    if let Some(handlers) = &watch.handlers {
                        // Focus changes are applied while a frame is drawn, which
                        // would swallow a `refresh` made now.
                        if handlers.scrolls.reveal() {
                            cx.defer_in(window, |_, window, _| window.refresh());
                        }
                    }
                    let this = cx.entity();
                    App::defer(cx, move |cx| {
                        cx.defer(move |cx| Self::call(&this, "on_focus", |h| &h.on_focus, cx));
                    });
                }),
                cx.on_blur(handle, window, |_, _, cx| {
                    let this = cx.entity();
                    App::defer(cx, move |cx| {
                        Self::call(&this, "on_blur", |h| &h.on_blur, cx);
                    });
                }),
            ],
        })
    }

    pub(crate) fn configure(&mut self, handlers: FocusHandlers) {
        self.handlers = Some(handlers);
    }

    fn call(
        this: &Entity<Self>,
        name: &str,
        handler: fn(&FocusHandlers) -> &Option<Function>,
        cx: &mut App,
    ) {
        let this = this.read(cx);
        let Some(handlers) = &this.handlers else {
            return;
        };
        let Some(f) = handler(handlers).clone() else {
            return;
        };
        let (rt, owners) = (this.rt.clone(), handlers.owners.clone());
        let input = handlers.input.as_ref();
        let value = input.map(|input| input.read(cx).text().clone());
        let ev = rt.lua.create_table().and_then(|t| {
            t.raw_set("value", value.as_deref())?;
            Ok(t)
        });
        handle_event(&rt, &owners, &f, name, ev, cx);
    }
}
