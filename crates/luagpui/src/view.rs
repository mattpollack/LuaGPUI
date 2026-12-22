//! `LuaView`: the gpui root view of a Lua window. Each gpui render calls the
//! window's Lua `render` function and converts the returned description into
//! real gpui elements.

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, SharedUri, Stateful, StatefulInteractiveElement, Styled,
    StyledImage, StyledText, WeakEntity, Window, div, img, rgb, svg,
};
use mlua::{Function, Value};

use crate::element::{Content, ElementDesc, ImgSource, Node, to_node};
use crate::runtime::{Runtime, WindowId, report_error};
use crate::style;

pub struct LuaView {
    rt: Runtime,
    win: WindowId,
    pub(crate) render: Function,
}

impl LuaView {
    pub(crate) fn new(rt: Runtime, win: WindowId, render: Function) -> Self {
        Self { rt, win, render }
    }
}

impl Render for LuaView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let result = self.render.call::<Value>(self.win).and_then(|v| {
            to_node(v).map_err(|m| mlua::Error::RuntimeError(format!("render returned {m}")))
        });
        let element = match result {
            Ok(node) => {
                let mut builder = Builder {
                    rt: self.rt.clone(),
                    view: cx.weak_entity(),
                    next_id: 0,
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
        // The render function may have queued commands (e.g. open_window);
        // run them once gpui is done updating this view.
        if self.rt.has_pending() {
            let rt = self.rt.clone();
            App::defer(cx, move |cx| rt.flush(cx));
        }
        crate::reload::with_error(&self.rt.lua, element)
    }
}

struct Builder {
    rt: Runtime,
    view: WeakEntity<LuaView>,
    /// Positional ids for interactive elements without an explicit `id`.
    next_id: usize,
}

impl Builder {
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
        }
    }

    /// Applies the description's style, hover/active styles and click handler
    /// to a gpui element. Elements that need state (a click handler, an
    /// `active` style, scrolling) get an id: `opts.id`, or a positional one.
    fn finish<E>(&mut self, el: E, desc: &ElementDesc) -> AnyElement
    where
        E: Styled + InteractiveElement + IntoElement + 'static,
        Stateful<E>: StatefulInteractiveElement + IntoElement,
    {
        let mut el = style::apply(el, &desc.style);
        if let Some(hover) = style::hover_ops(&desc.style) {
            el = el.hover(|s| style::refine(s, hover));
        }
        if desc.on_click.is_none() && !style::needs_id(&desc.style) {
            return el.into_any_element();
        }
        let id: ElementId = match &desc.id {
            Some(id) => SharedString::from(id.clone()).into(),
            None => {
                self.next_id += 1;
                ElementId::NamedInteger("lua".into(), self.next_id as u64)
            }
        };
        let mut el = el.id(id);
        if let Some(active) = style::active_ops(&desc.style) {
            el = el.active(|s| style::refine(s, active));
        }
        if let Some(on_click) = desc.on_click.clone() {
            let rt = self.rt.clone();
            let view = self.view.clone();
            el = el.on_click(move |event, _window, cx| {
                handle_event(&rt, &view, &on_click, "on_click handler", event, cx)
            });
        }
        el.into_any_element()
    }
}

/// Runs a Lua event handler, then re-renders the handler's window and executes
/// whatever the handler queued.
fn handle_event(
    rt: &Runtime,
    view: &WeakEntity<LuaView>,
    handler: &Function,
    what: &str,
    event: &ClickEvent,
    cx: &mut App,
) {
    let ev = click_event_table(rt, event);
    match ev {
        Ok(ev) => {
            rt.call_reporting(what, handler, ev);
        }
        Err(e) => report_error(what, &e),
    }
    // Automatic re-render: handlers usually mutate state the UI depends on.
    let _ = view.update(cx, |_, cx| cx.notify());
    rt.flush(cx);
}

fn click_event_table(rt: &Runtime, event: &ClickEvent) -> mlua::Result<mlua::Table> {
    let t = rt.lua.create_table()?;
    let pos = event.position();
    t.set("x", f32::from(pos.x))?;
    t.set("y", f32::from(pos.y))?;
    t.set("click_count", event.click_count())?;
    Ok(t)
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
