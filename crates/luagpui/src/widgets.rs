//! The ready-made controls: `gpui.ui.button`, `checkbox`, `switch`,
//! `radio_group`, `slider`, `progress` and `text_field`.
//!
//! They are Lua functions (`widgets.lua`) that build the elements an app could
//! build itself. This module has what Lua lacks for that:
//!
//! * [`element`] makes a widget's outer element. It is `gpui.ui.div`, but its
//!   errors name the widget, and point at the app's line (see [`fail`]);
//! * the check mark, an icon that isn't a file;
//! * [`Sweep`], the moving part of a progress bar without a value;
//! * the look of tooltips, which are an option of every element.
//!
//! What any author of widgets needs is public instead: `on_mouse_drag` and
//! `focus_ring` (see [`crate::surround`]).

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Window, div, px, relative,
};
use mlua::{Function, Lua, Table, Value};

use crate::api::shared;
use crate::async_api::located_user;
use crate::element::{
    Content, Element, ElementDesc, HANDLERS, Kind, OPTIONS, parse_div, parse_svg, rt_err,
};
use crate::input::parse_input;
use crate::style::{parse_color, parse_style};
use crate::theme::Palette;

/// Chunk name of `widgets.lua`.
pub(crate) const WIDGETS_CHUNK: &str = "gpui.widgets";

const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-7" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// How long the bar of a [`Sweep`] takes from one end to the other.
const SWEEP: Duration = Duration::from_millis(1400);

pub(crate) fn install(lua: &Lua, gpui: &Table, element: Function) -> mlua::Result<()> {
    let host = lua.create_table()?;
    // The options of every element, as a set.
    let options = lua.create_table()?;
    for name in OPTIONS.iter().chain(HANDLERS.iter().map(|(name, _)| name)) {
        options.set(*name, true)?;
    }
    host.set("options", options)?;
    // element(name, opts, children)
    host.set("element", element)?;
    // fail(name, message): an error at the app's line.
    host.set(
        "fail",
        lua.create_function(|lua, (name, message): (String, String)| {
            Err::<(), _>(fail(lua, &name, rt_err(message)))
        })?,
    )?;
    // input(name, opts), svg(name, opts): gpui.ui.input and gpui.ui.svg.
    host.set(
        "input",
        lua.create_function(|lua, (name, opts): (String, Table)| {
            let desc = parse_input(lua, Some(opts)).map_err(|e| fail(lua, &name, e))?;
            Ok(Element::new(lua, desc))
        })?,
    )?;
    host.set(
        "svg",
        lua.create_function(|lua, (name, opts): (String, Table)| {
            let root = crate::api::script_root(lua);
            let desc = parse_svg(lua, opts, root.as_deref()).map_err(|e| fail(lua, &name, e))?;
            Ok(Element::new(lua, desc))
        })?,
    )?;
    host.set(
        "check",
        lua.create_function(|lua, style: Value| {
            static DATA: LazyLock<Arc<[u8]>> = LazyLock::new(|| CHECK.into());
            let mut desc = ElementDesc::new(Kind::Svg);
            desc.style = parse_style(lua, &style)?;
            desc.content = Content::Svg {
                path: PathBuf::new(),
                data: Some(DATA.clone()),
            };
            Ok(Element::new(lua, desc))
        })?,
    )?;
    // sweep(name, color): fills its parent.
    host.set(
        "sweep",
        lua.create_function(|lua, (name, color): (String, Value)| {
            let color = parse_color(lua, &color)
                .map_err(|m| fail(lua, &name, rt_err(format!("opts.color: {m}"))))?;
            let mut desc = ElementDesc::new(Kind::Div);
            desc.content = Content::Sweep(color);
            Ok(Element::new(lua, desc))
        })?,
    )?;
    // stopped(): whether the running handler called ev:stop_propagation().
    host.set(
        "stopped",
        lua.create_function(|lua, ()| Ok(shared(lua).borrow().stopped))?,
    )?;
    lua.load(include_str!("widgets.lua"))
        .set_name(format!("={WIDGETS_CHUNK}"))
        .call((gpui.clone(), host))
}

/// The outer element of the widget `name`: a `div`.
pub(crate) fn element(
    lua: &Lua,
    (opts, children, style, name): (Option<Table>, Value, Value, String),
) -> mlua::Result<Element> {
    let desc = parse_div(lua, opts, children, style).map_err(|e| fail(lua, &name, e))?;
    Ok(Element::new(lua, desc))
}

/// The error of the element that a widget is made of, as one of the widget
/// `name`, at the line that called it.
fn fail(lua: &Lua, name: &str, err: mlua::Error) -> mlua::Error {
    let mlua::Error::RuntimeError(message) = &err else {
        return err;
    };
    let kinds = ["div: ", "input: ", "svg: "];
    let message = (kinds.iter())
        .find_map(|kind| message.strip_prefix(kind))
        .unwrap_or(message);
    located_user(lua, rt_err(format!("{name}: {message}")))
}

/// A bar that runs through its parent, again and again. It is a view of its own,
/// because gpui notifies the view that draws an animation for each of its frames:
/// this way that isn't the [`LuaView`](crate::view::LuaView), so no Lua runs.
#[derive(Default)]
pub(crate) struct Sweep {
    pub color: Hsla,
}

impl Render for Sweep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().absolute().h_full().rounded_full().bg(self.color);
        let bar = if cx.reduce_motion() {
            bar.w_full().opacity(0.5).into_any_element()
        } else {
            let animation = Animation::new(SWEEP).repeat().with_max_fps(60.);
            // From just outside of the left edge to just outside of the right one.
            bar.w(relative(0.35))
                .with_animation("sweep", animation, |bar, t| {
                    bar.left(relative(-0.35 + 1.35 * t))
                })
                .into_any_element()
        };
        div()
            .debug_selector(|| "sweep".into())
            .relative()
            .size_full()
            .overflow_hidden()
            .child(bar)
    }
}

/// The box of a tooltip, a bit away from the mouse, where gpui places it.
pub(crate) fn tooltip(content: AnyElement, palette: &Palette) -> AnyElement {
    use crate::theme::Builtin;
    let content = div()
        .max_w(px(320.))
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(palette.get(Builtin::Border))
        .bg(palette.get(Builtin::Surface))
        .shadow_md()
        .text_sm()
        .debug_selector(|| "tooltip".into())
        .child(content);
    div().pl_2().pt_3().child(content).into_any_element()
}
