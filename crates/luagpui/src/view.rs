//! `LuaView`: the gpui root view of a Lua window. Each gpui render calls the
//! window's Lua `render` function and converts the returned description into
//! real gpui elements.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, ElementId, Empty, Entity, FocusHandle,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, SharedUri, Stateful,
    StatefulInteractiveElement, Styled, StyledImage, StyledText, UniformListScrollHandle,
    WeakEntity, Window, div, img, rgb, svg,
};
use mlua::{Function, Value};

use crate::element::{Content, ElementDesc, Handler, ImgSource, Kind, Node, rt_err, to_node};
use crate::events::{self, ToTable};
use crate::input::{self, InputState, TextElement};
use crate::list::{self, Rows};
use crate::runtime::{Runtime, WindowId, report_error};
use crate::style;

pub struct LuaView {
    rt: Runtime,
    win: WindowId,
    pub(crate) render: Function,
    kept: Kept,
}

/// What outlives a render: the state of the elements in the last frame.
#[derive(Default)]
struct Kept {
    /// Focus handles of the focusable elements. Reusing them keeps focus on
    /// "the same" element across renders; dropping the handle of an element
    /// that is gone makes gpui blur it.
    focus: ById<FocusHandle>,
    inputs: ById<Entity<InputState>>,
    lists: ById<UniformListScrollHandle>,
}

impl Kept {
    fn begin_frame(&mut self) {
        self.focus.begin_frame();
        self.inputs.begin_frame();
        self.lists.begin_frame();
    }

    fn end_frame(&mut self) {
        self.focus.old.clear();
        self.inputs.old.clear();
        self.lists.old.clear();
    }
}

/// Element state by element id. A frame claims what it uses from the previous
/// frame's state; the rest is dropped when the frame has been drawn, not when
/// `render` returns, because list rows are built during layout.
struct ById<T> {
    now: HashMap<ElementId, T>,
    old: HashMap<ElementId, T>,
}

impl<T> Default for ById<T> {
    fn default() -> Self {
        Self {
            now: HashMap::new(),
            old: HashMap::new(),
        }
    }
}

impl<T: Clone> ById<T> {
    fn begin_frame(&mut self) {
        self.old = std::mem::take(&mut self.now);
    }

    fn claim(&mut self, id: &ElementId, create: impl FnOnce() -> T) -> T {
        if let Some(state) = self.now.get(id) {
            return state.clone();
        }
        let state = self.old.remove(id).unwrap_or_else(create);
        self.now.insert(id.clone(), state.clone());
        state
    }
}

impl LuaView {
    pub(crate) fn new(rt: Runtime, win: WindowId, render: Function) -> Self {
        Self {
            rt,
            win,
            render,
            kept: Kept::default(),
        }
    }

    /// The input with this `opts.id` in the last frame.
    pub(crate) fn input(&self, id: &str) -> Option<Entity<InputState>> {
        self.kept.inputs.now.get(&named_id(id)).cloned()
    }

    /// The scroll handle of the list with this `opts.id` in the last frame.
    pub(crate) fn list(&self, id: &str) -> Option<UniformListScrollHandle> {
        self.kept.lists.now.get(&named_id(id)).cloned()
    }

    /// Runs once the frame has been drawn, so every element, list rows
    /// included, has been built.
    fn after_draw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.kept.end_frame();
        self.apply_pending_focus(window, cx);
        input::report_unapplied(&self.rt.shared, self.win);
        list::report_unapplied(&self.rt.shared, self.win);
    }

    /// Builds the rows (zero-based) gpui asks for while it lays out a list.
    pub(crate) fn build_rows(
        &mut self,
        rows: &Rows,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = cx.weak_entity();
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let result = rows
                .render_item
                .call::<Value>(ix + 1)
                .and_then(|v| to_node(v).map_err(|m| rt_err(format!("render_item returned {m}"))));
            let content = match result {
                Ok(node) => node.map(|node| {
                    let mut builder = Builder {
                        rt: self.rt.clone(),
                        view: view.clone(),
                        win: Some(self.win),
                        // Unlike a running number, stable while scrolling.
                        auto_id: format!("{}:{ix}", rows.id).into(),
                        next_id: 0,
                        kept: &mut self.kept,
                        cx,
                    };
                    builder.build_node(&node)
                }),
                Err(e) => Some(rows.error(ix, &e)),
            };
            out.push(rows.wrap(ix, content));
        }
        self.flush_later(cx);
        out
    }

    /// Runs what Lua queued during a render, once gpui is done updating this
    /// view.
    fn flush_later(&self, cx: &mut Context<Self>) {
        if self.rt.has_pending() {
            let rt = self.rt.clone();
            App::defer(cx, move |cx| rt.flush(cx));
        }
    }

    /// Carries out a pending `gpui.api.focus` for this window, now that the
    /// elements it may name have been built.
    fn apply_pending_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.rt.shared.borrow_mut().pending_focus.remove(&self.win);
        let handle = match pending {
            None => return,
            Some(None) => None,
            Some(Some(id)) => match self.kept.focus.now.get(&named_id(&id)) {
                Some(handle) => Some(handle.clone()),
                None => {
                    let msg = format!("window {} has no focusable element '{id}'", self.win);
                    report_error("gpui.api.focus", &rt_err(msg));
                    return;
                }
            },
        };
        match handle {
            Some(handle) => window.focus(&handle, cx),
            None => window.blur(cx),
        }
    }
}

impl Render for LuaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let result = self.render.call::<Value>(self.win).and_then(|v| {
            to_node(v).map_err(|m| mlua::Error::RuntimeError(format!("render returned {m}")))
        });
        let element = match result {
            Ok(node) => {
                self.kept.begin_frame();
                cx.defer_in(window, Self::after_draw);
                let mut builder = Builder {
                    rt: self.rt.clone(),
                    view: cx.weak_entity(),
                    win: Some(self.win),
                    auto_id: "lua".into(),
                    next_id: 0,
                    kept: &mut self.kept,
                    cx,
                };
                match node {
                    Some(node) => builder.build_node(&node),
                    None => div().into_any_element(),
                }
            }
            Err(e) => {
                report_error(&format!("render of window {}", self.win), &e);
                error_element(&e)
            }
        };
        self.flush_later(cx);
        crate::reload::with_error(&self.rt.lua, element)
    }
}

fn named_id(id: &str) -> ElementId {
    SharedString::from(id.to_string()).into()
}

struct Builder<'a> {
    rt: Runtime,
    view: WeakEntity<LuaView>,
    /// `None` in a drag preview, whose elements `gpui.api` can't refer to.
    win: Option<WindowId>,
    /// Elements that need an id but have none get this one plus a number.
    auto_id: SharedString,
    next_id: u64,
    kept: &'a mut Kept,
    cx: &'a mut App,
}

impl Builder<'_> {
    fn build_node(&mut self, node: &Node) -> AnyElement {
        match node {
            Node::Text(s) => s.clone().into_any_element(),
            Node::Element(desc) => self.build(desc),
        }
    }

    fn build(&mut self, desc: &ElementDesc) -> AnyElement {
        match &desc.content {
            Content::None => {
                let mut el = div();
                for child in &desc.children {
                    el = el.child(self.build_node(child));
                }
                self.finish(el, desc)
            }
            Content::Text { text, highlights } => {
                let el = if highlights.is_empty() {
                    div().child(text.clone())
                } else {
                    div().child(StyledText::new(text.clone()).with_highlights(highlights.clone()))
                };
                self.finish(el, desc)
            }
            Content::Img {
                source,
                object_fit,
                grayscale,
            } => {
                let mut el = match source {
                    ImgSource::Path(path) => img(path.clone()),
                    ImgSource::Uri(uri) => img(SharedUri::from(uri.clone())),
                };
                if let Some(fit) = object_fit {
                    el = el.object_fit(fit.to_gpui());
                }
                self.finish(el.grayscale(*grayscale), desc)
            }
            Content::Svg { path } => {
                let el =
                    svg().external_path(SharedString::from(path.to_string_lossy().into_owned()));
                self.finish(el, desc)
            }
            Content::Input(opts) => {
                let id = self.element_id(desc);
                let focus = self.focus_handle(&id);
                let state = self.kept.inputs.claim(&id, || {
                    let name = self.win.zip(desc.id.clone());
                    input::create(&self.rt, &self.view, name, focus.clone(), self.cx)
                });
                state.update(self.cx, |state, cx| state.configure(opts, focus, cx));
                let el = div().cursor_text().child(TextElement(state.clone()));
                let el = input::interactive(self.decorate(el, desc), &state);
                self.finish_stateful(el, desc, id)
            }
            Content::List(opts) => {
                let id = self.element_id(desc);
                let handle = self.kept.lists.claim(&id, UniformListScrollHandle::new);
                if let Some(key) = self.win.zip(desc.id.clone()) {
                    list::apply_scroll(&self.rt.shared, &key, &handle);
                }
                let el = list::element(id.clone(), opts, &handle, self.view.clone());
                let el = self.decorate(el, desc);
                self.finish_stateful(el, desc, id)
            }
        }
    }

    /// The focus handle of the focusable element `id`: the one it had in the
    /// previous render, if any.
    fn focus_handle(&mut self, id: &ElementId) -> FocusHandle {
        self.kept.focus.claim(id, || self.cx.focus_handle())
    }

    /// `opts.id`, or a positional id. Call it once per element.
    fn element_id(&mut self, desc: &ElementDesc) -> ElementId {
        match &desc.id {
            Some(id) => named_id(id),
            None => {
                self.next_id += 1;
                ElementId::NamedInteger(self.auto_id.clone(), self.next_id)
            }
        }
    }

    /// Applies the description's style, nested styles and event handlers to a
    /// gpui element. Elements that need state (click, hover or drag handlers,
    /// focus, an `active` style, scrolling) get an id.
    fn finish<E>(&mut self, el: E, desc: &ElementDesc) -> AnyElement
    where
        E: Styled + InteractiveElement + IntoElement + 'static,
        Stateful<E>: StatefulInteractiveElement + IntoElement,
    {
        let el = self.decorate(el, desc);
        let stateful = |(kind, _): &(Handler, _)| matches!(kind, Handler::Hover | Handler::Drag);
        let needs_id = desc.on_click.is_some()
            || desc.focusable
            || desc.handlers.iter().any(stateful)
            || style::needs_id(&desc.style);
        if !needs_id {
            return el.into_any_element();
        }
        let id = self.element_id(desc);
        self.finish_stateful(el, desc, id)
    }

    /// The part of [`Self::finish`] that works without an id.
    fn decorate<E: Styled + InteractiveElement>(&self, el: E, desc: &ElementDesc) -> E {
        let mut el = style::apply(el, &desc.style);
        if let Some(hover) = style::hover_ops(&desc.style) {
            el = el.hover(|s| style::refine(s, hover));
        }
        if let Some(context) = &desc.key_context {
            el = el.key_context(context.clone());
        }
        for (kind, f) in &desc.handlers {
            el = match kind {
                Handler::MouseDown => {
                    el.on_any_mouse_down(self.listener("on_mouse_down", f, events::mouse_down))
                }
                Handler::MouseUp => {
                    // gpui 0.3 has no fluent `on_any_mouse_up`.
                    el.interactivity().on_any_mouse_up(self.listener(
                        "on_mouse_up",
                        f,
                        events::mouse_up,
                    ));
                    el
                }
                Handler::MouseMove => {
                    el.on_mouse_move(self.listener("on_mouse_move", f, events::mouse_move))
                }
                Handler::ScrollWheel => {
                    el.on_scroll(self.listener("on_scroll_wheel", f, events::scroll))
                }
                Handler::KeyDown => {
                    el.on_key_down(self.listener("on_key_down", f, events::key_down))
                }
                Handler::KeyUp => el.on_key_up(self.listener("on_key_up", f, events::key_up)),
                Handler::Drop => el.on_drop(self.drop_listener(f)),
                // Stateful: these need the id, below.
                Handler::Hover | Handler::Drag => el,
            };
        }
        el
    }

    /// The part of [`Self::finish`] that needs an id.
    fn finish_stateful<E>(&mut self, mut el: E, desc: &ElementDesc, id: ElementId) -> AnyElement
    where
        E: Styled + InteractiveElement + IntoElement + 'static,
        Stateful<E>: StatefulInteractiveElement + IntoElement,
    {
        if desc.focusable {
            el = el.track_focus(&self.focus_handle(&id));
            if let Some(focus) = style::focus_ops(&desc.style) {
                el = el.focus(|s| style::refine(s, focus));
            }
        }
        let mut el = el.id(id);
        if let Some(active) = style::active_ops(&desc.style) {
            el = el.active(|s| style::refine(s, active));
        }
        if let Some(on_click) = &desc.on_click {
            let listener = self.listener("on_click", on_click, events::click);
            let types = desc.kind == Kind::Input;
            el = el.on_click(move |ev, window, cx| {
                // In an input, space and enter are not clicks.
                if !(types && matches!(ev, ClickEvent::Keyboard(_))) {
                    listener(ev, window, cx);
                }
            });
        }
        for (kind, f) in &desc.handlers {
            el = match kind {
                Handler::Hover => el.on_hover(self.listener("on_hover", f, events::hover)),
                Handler::Drag => {
                    let drag = LuaDrag {
                        rt: self.rt.clone(),
                        value: RefCell::new(Value::Nil),
                    };
                    let (view, f) = (self.view.clone(), f.clone());
                    el.on_drag(drag, move |drag, _offset, window, cx| {
                        let preview = start_drag(drag, &view, &f, window, cx);
                        cx.new(|_| preview)
                    })
                }
                _ => el,
            };
        }
        el.into_any_element()
    }

    /// A gpui listener that calls the Lua handler `f` with the event as a
    /// table.
    fn listener<E: 'static>(
        &self,
        name: &'static str,
        f: &Function,
        to_table: ToTable<E>,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let (rt, view, f) = (self.rt.clone(), self.view.clone(), f.clone());
        move |event, window, cx| {
            let ev = to_table(&rt.lua, event, window);
            handle_event(&rt, &view, &f, name, ev, cx);
        }
    }

    fn drop_listener(&self, f: &Function) -> impl Fn(&LuaDrag, &mut Window, &mut App) + 'static {
        let (rt, view, f) = (self.rt.clone(), self.view.clone(), f.clone());
        move |drag, window, cx| {
            // A value from another runtime's Lua state means nothing here.
            if !Rc::ptr_eq(&drag.rt.shared, &rt.shared) {
                return;
            }
            let ev = events::at_mouse(&rt.lua, window).and_then(|t| {
                t.raw_set("value", drag.value.borrow().clone())?;
                Ok(t)
            });
            handle_event(&rt, &view, &f, "on_drop", ev, cx);
        }
    }
}

/// Runs a Lua event handler, re-renders the handler's window unless the
/// handler returned `false`, and executes whatever the handler queued.
pub(crate) fn handle_event(
    rt: &Runtime,
    view: &WeakEntity<LuaView>,
    handler: &Function,
    name: &str,
    ev: mlua::Result<mlua::Table>,
    cx: &mut App,
) {
    let result = ev.and_then(|ev| handler.call::<Value>(ev));
    if rt.wants_render(&|| format!("{name} handler"), result) {
        let _ = view.update(cx, |_, cx| cx.notify());
    }
    rt.flush(cx);
}

/// What gpui carries during a drag started by `on_drag`.
struct LuaDrag {
    rt: Runtime,
    /// The handler's first return value, set when the drag starts.
    value: RefCell<Value>,
}

/// The element drawn under the mouse during a drag.
struct DragPreview {
    rt: Runtime,
    view: WeakEntity<LuaView>,
    node: Option<Node>,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(node) = &self.node else {
            return Empty.into_any_element();
        };
        Builder {
            rt: self.rt.clone(),
            view: self.view.clone(),
            win: None,
            auto_id: "lua".into(),
            next_id: 0,
            kept: &mut Kept::default(),
            cx,
        }
        .build_node(node)
    }
}

/// Calls `on_drag(ev) -> value, preview?` as gpui starts a drag.
fn start_drag(
    drag: &LuaDrag,
    view: &WeakEntity<LuaView>,
    f: &Function,
    window: &Window,
    cx: &mut App,
) -> DragPreview {
    let rt = &drag.rt;
    let result = events::at_mouse(&rt.lua, window)
        .and_then(|ev| f.call::<(Value, Value)>(ev))
        .and_then(|(value, preview)| {
            let node = to_node(preview).map_err(|m| rt_err(format!("on_drag preview: {m}")))?;
            Ok((value, node))
        });
    let node = match result {
        Ok((value, node)) => {
            *drag.value.borrow_mut() = value;
            node
        }
        Err(e) => {
            report_error("on_drag handler", &e);
            None
        }
    };
    let _ = view.update(cx, |_, cx| cx.notify());
    rt.flush(cx);
    DragPreview {
        rt: rt.clone(),
        view: view.clone(),
        node,
    }
}

fn error_element(err: &mlua::Error) -> AnyElement {
    div()
        .size_full()
        .p_4()
        .bg(rgb(0x2b0d0d))
        .text_color(rgb(0xff8080))
        .child("Lua error (see stderr):")
        .child(err.to_string())
        .into_any_element()
}
