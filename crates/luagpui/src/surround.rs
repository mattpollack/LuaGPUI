//! What goes around a gpui element without changing its layout: the focus ring
//! (`focus_ring = true`), the listeners of `on_mouse_drag` and `context_menu`, and
//! where the element is, for [`crate::popup`] and for `bounds` in mouse events.
//!
//! All need the element's bounds, and gpui tells those only to the element
//! itself. So [`Surround`] wraps it, and stands in for it in the layout.
//!
//! The mouse goes on moving outside of an element that is being dragged, where
//! gpui's `on_mouse_move` doesn't hear it. Listeners on the window do. Whether a
//! drag is under way is kept by the view, by element id ([`Dragging`]), because
//! the handler usually re-renders the element.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, Corners, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, outline, px,
};
use mlua::Function;

use crate::events::{self, MouseDrag, Phase};
use crate::popup::{Anchor, ContextMenuHandler};
use crate::runtime::Runtime;
use crate::view::{Owners, handle_event};

/// Between the element and its focus ring.
const RING_GAP: Pixels = px(2.);
const RING_WIDTH: Pixels = px(2.);

/// Where an element was drawn last, for its mouse events.
pub(crate) type Place = Rc<Cell<Bounds<Pixels>>>;

/// Where the mouse went down, while it is held.
pub(crate) type Dragging = Rc<Cell<Option<Press>>>;

#[derive(Clone, Copy)]
pub(crate) struct Press {
    at: Point<Pixels>,
    /// From the element's corner.
    offset: Point<Pixels>,
}

/// The `on_mouse_drag` handler of an element.
#[derive(Clone)]
pub(crate) struct DragHandler {
    pub rt: Runtime,
    pub owners: Owners,
    pub f: Function,
    pub state: Dragging,
}

impl DragHandler {
    fn call(
        &self,
        phase: Phase,
        position: Point<Pixels>,
        start: Press,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut App,
    ) {
        let drag = MouseDrag {
            phase,
            position,
            start: start.at,
            offset: start.offset,
            bounds,
            modifiers: window.modifiers(),
        };
        let ev = events::mouse_drag(&self.rt.lua, &drag);
        handle_event(&self.rt, &self.owners, &self.f, "on_mouse_drag", ev, cx);
        // Only the press can be kept from the elements around this one. The rest is
        // heard before gpui itself, which needs the release to end a click.
        if phase != Phase::Start {
            cx.propagate();
        }
    }

    fn listen(self, hitbox: Hitbox, bounds: Bounds<Pixels>, window: &mut Window) {
        let this = self.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && e.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                let press = Press {
                    at: e.position,
                    offset: e.position - bounds.origin,
                };
                this.state.set(Some(press));
                this.call(Phase::Start, e.position, press, bounds, window, cx);
            }
        });
        // In the capture phase, no other element can keep these from us.
        let this = self.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let Some(start) = this.state.get() else {
                return;
            };
            // Released where the window didn't hear of it.
            let released = e.pressed_button != Some(MouseButton::Left);
            let phase = if released {
                this.state.set(None);
                Phase::End
            } else {
                Phase::Move
            };
            this.call(phase, e.position, start, bounds, window, cx);
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture
                && e.button == MouseButton::Left
                && let Some(start) = self.state.take()
            {
                self.call(Phase::End, e.position, start, bounds, window, cx);
            }
        });
    }
}

/// A focus ring to draw now.
pub(crate) struct Ring {
    pub color: Hsla,
    /// Those of the element.
    pub corners: Corners<Pixels>,
    /// Along the inner edge.
    pub inside: bool,
}

pub(crate) struct Surround {
    pub content: AnyElement,
    pub drag: Option<DragHandler>,
    /// The press for `drag` doesn't reach what is under the element.
    pub covers: bool,
    pub anchor: Option<Rc<Anchor>>,
    pub place: Option<Place>,
    pub menu: Option<ContextMenuHandler>,
    pub ring: Option<Ring>,
}

impl Surround {
    /// One that only notes where the element is.
    pub(crate) fn new(content: AnyElement, place: Option<Place>) -> Self {
        Self {
            content,
            drag: None,
            covers: false,
            anchor: None,
            place,
            menu: None,
            ring: None,
        }
    }
}

impl Element for Surround {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Hitbox> {
        let behavior = if self.covers {
            HitboxBehavior::BlockMouse
        } else {
            HitboxBehavior::Normal
        };
        let hitbox = self.drag.is_some() || self.menu.is_some();
        let hitbox = hitbox.then(|| window.insert_hitbox(bounds, behavior));
        self.content.prepaint(window, cx);
        if let Some(anchor) = &self.anchor {
            anchor.bounds.set(bounds);
        }
        if let Some(place) = &self.place {
            place.set(bounds);
        }
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Before the content: gpui calls the last listener first, so elements
        // inside come before this one.
        if let Some(hitbox) = hitbox.take() {
            if let Some(menu) = self.menu.take() {
                menu.listen(hitbox.clone(), window);
            }
            if let Some(drag) = self.drag.take() {
                drag.listen(hitbox, bounds, window);
            }
        }
        self.content.paint(window, cx);
        if let Some(ring) = &self.ring {
            let out = if ring.inside {
                px(0.)
            } else {
                RING_GAP + RING_WIDTH
            };
            // `rounded_full` is a huge radius.
            let most = bounds.size.width.min(bounds.size.height) / 2.;
            let quad = outline(bounds.dilate(out), ring.color, BorderStyle::Solid)
                .corner_radii(ring.corners.map(|r| (*r).min(most) + out))
                .border_widths(RING_WIDTH);
            window.paint_quad(quad);
        }
    }
}
