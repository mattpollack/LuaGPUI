//! The ready-made controls: `gpui.ui.button`, `checkbox`, `switch`,
//! `radio_group`, `slider`, `progress` and `text_field` (`widgets.lua`); `dropdown`,
//! `menu_button`, `dialog` and all menus in a window (`popups.lua`); `tabs` and
//! `split` (`panes.lua`); `table` (`table.lua`); `row`, `column` and the other
//! elements for layout (`layout.lua`).
//!
//! They are Lua functions that build the elements an app could
//! build itself. This module has what Lua lacks for that:
//!
//! * [`element`] makes a widget's outer element. It is `gpui.ui.div`, but its
//!   errors name the widget, and point at the app's line (see [`fail`]);
//! * icons that aren't files, such as the check mark;
//! * [`mark`]: the private options of elements, in [`Floating`];
//! * [`Sweep`], the moving part of a progress bar without a value;
//! * the look of tooltips, which are an option of every element.
//!
//! What any author of widgets needs is public instead: `on_mouse_drag` and
//! `focus_ring` (see [`crate::surround`]).

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Window, div, px, relative,
};
use mlua::{AnyUserData, Function, Lua, Table, Value};

use crate::api::shared;
use crate::async_api::located_user;
use crate::element::{
    Content, Element, ElementDesc, HANDLERS, Kind, OPTIONS, parse_div, parse_svg, rt_err, to_node,
};
use crate::events;
use crate::input::{parse_input, push_app};
use crate::list::parse_list;
use crate::menu;
use crate::overlay;
use crate::popup::{Align, FocusTarget, Place, PopupDesc, RingPlace, Side};
use crate::runtime::{Runtime, WindowId};
use crate::style::{Style, parse_color, parse_style};
use crate::text;
use crate::theme::Palette;

/// Chunk name of `widgets.lua`.
pub(crate) const WIDGETS_CHUNK: &str = "gpui.widgets";
pub(crate) const POPUPS_CHUNK: &str = "gpui.popups";
pub(crate) const PANES_CHUNK: &str = "gpui.panes";
pub(crate) const TABLE_CHUNK: &str = "gpui.table";
pub(crate) const LAYOUT_CHUNK: &str = "gpui.layout";

/// Name, path in a box of 16 by 16, and stroke width.
const ICONS: &[(&str, &str, &str)] = &[
    ("check", "M3.5 8.5l3 3 6-7", "2.2"),
    ("chevron_down", "M4 6.5l4 4 4-4", "1.6"),
    ("chevron_up", "M4 9.5l4-4 4 4", "1.6"),
    ("chevron_right", "M6.5 4l4 4-4 4", "1.6"),
    ("up_down", "M5 6l3-3 3 3M5 10l3 3 3-3", "1.6"),
    ("close", "M4.5 4.5l7 7M11.5 4.5l-7 7", "1.6"),
];

fn icon(name: &str) -> Option<Arc<[u8]>> {
    static DATA: LazyLock<Vec<Arc<[u8]>>> = LazyLock::new(|| {
        let svg = |(_, path, width): &(&str, &str, &str)| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="{path}" fill="none" stroke="#000" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
            )
            .into_bytes()
            .into()
        };
        ICONS.iter().map(svg).collect()
    });
    let i = ICONS.iter().position(|(n, ..)| *n == name)?;
    Some(DATA[i].clone())
}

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
        "icon",
        lua.create_function(|lua, (name, style): (String, Value)| {
            let mut desc = ElementDesc::new(Kind::Svg);
            desc.style = parse_style(lua, &style)?;
            desc.content = Content::Svg {
                path: PathBuf::new(),
                data: icon(&name),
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
    install_popups(lua, &host)?;
    // What the other files use, too.
    let kit: Table = lua
        .load(include_str!("widgets.lua"))
        .set_name(format!("={WIDGETS_CHUNK}"))
        .call((gpui, &host))?;
    let show_menu = lua
        .load(include_str!("popups.lua"))
        .set_name(format!("={POPUPS_CHUNK}"))
        .call((gpui, &host, &kit))?;
    lua.set_app_data(menu::ShowMenu(show_menu));
    lua.load(include_str!("panes.lua"))
        .set_name(format!("={PANES_CHUNK}"))
        .call::<()>((gpui, &host, &kit))?;
    lua.load(include_str!("table.lua"))
        .set_name(format!("={TABLE_CHUNK}"))
        .call::<()>((gpui, &host, &kit))?;
    lua.load(include_str!("layout.lua"))
        .set_name(format!("={LAYOUT_CHUNK}"))
        .call((gpui, &host))
}

/// The functions of `host` for what floats, and the private options of elements.
fn install_popups(lua: &Lua, host: &Table) -> mlua::Result<()> {
    // list(name, opts): gpui.ui.list.
    host.set(
        "list",
        lua.create_function(|lua, (name, opts): (String, Table)| {
            let desc = parse_list(lua, opts).map_err(|e| fail(lua, &name, e))?;
            Ok(Element::new(lua, desc))
        })?,
    )?;
    host.set("mark", lua.create_function(mark)?)?;
    // float(content): beside its parent, over everything.
    host.set(
        "float",
        lua.create_function(|lua, content: Value| {
            let content = to_node(content).map_err(rt_err)?;
            let content = content.ok_or_else(|| rt_err("nothing to float".into()))?;
            let mut desc = ElementDesc::new(Kind::Div);
            desc.content = Content::Float(content);
            Ok(Element::new(lua, desc))
        })?,
    )?;
    // bounds(): of the element whose handler is running, if it is marked "anchor".
    host.set(
        "bounds",
        lua.create_function(|lua, ()| {
            let anchor = runtime(lua)?.anchor();
            let bounds = anchor.map(|anchor| events::bounds(lua, anchor.bounds.get()));
            bounds.transpose()
        })?,
    )?;
    // window(): of that element.
    host.set(
        "window",
        lua.create_function(|lua, ()| Ok(runtime(lua)?.anchor().map(|anchor| anchor.win)))?,
    )?;
    host.set("show", lua.create_function(overlay::show_menu)?)?;
    host.set("choose", lua.create_function(overlay::choose)?)?;
    host.set(
        "close",
        lua.create_function(|lua, (win, token): (WindowId, u64)| {
            let rt = runtime(lua)?;
            push_app(lua, overlay::close(&rt, win, token));
            Ok(())
        })?,
    )?;
    // check_items(name, items): an error at the app's line if they are wrong.
    host.set(
        "check_items",
        lua.create_function(|lua, (name, items): (String, Table)| {
            let items = menu::parse_items(lua, &items, "opts.items");
            items.map(|_| ()).map_err(|e| fail(lua, &name, e))
        })?,
    )?;
    // open_menu(name, items): below the element whose handler is running.
    host.set(
        "open_menu",
        lua.create_function(|lua, (name, items): (String, Table)| {
            let items = menu::parse_items(lua, &items, "opts.items");
            let items = items.map_err(|e| fail(lua, &name, e))?;
            let rt = runtime(lua)?;
            let Some(anchor) = rt.anchor() else {
                return Ok(());
            };
            push_app(lua, move |cx| {
                let place = Place::Beside {
                    side: Side::Bottom,
                    align: Align::Start,
                    wide: false,
                };
                menu::popup(&rt, anchor.win, Some(anchor), Rc::new(items), place, cx);
            });
            Ok(())
        })?,
    )
}

fn runtime(lua: &Lua) -> mlua::Result<Runtime> {
    Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))
}

/// `mark(element, what, value?) -> element`: sets what [`Floating`] has for widgets.
/// The element must be new. `what`:
///   "anchor", "within", "ring_inside", "ring_of_parent", "stick_to_end"
///   "reveal"   the child or row to show, from 1; nil: none
///   "modal"    a table: content, on_close, on_enter, focus
fn mark(
    lua: &Lua,
    (element, what, value): (AnyUserData, String, Value),
) -> mlua::Result<AnyUserData> {
    {
        let mut new = element.borrow_mut::<Element>()?;
        let desc = Rc::get_mut(&mut new.0).ok_or_else(|| rt_err("a used element".into()))?;
        match what.as_str() {
            "anchor" => desc.floating().anchor = true,
            "within" => desc.floating().within = true,
            "ring_inside" => desc.floating().ring = RingPlace::Inside,
            "ring_of_parent" => desc.floating().ring = RingPlace::Parents,
            "stick_to_end" => desc.floating().stick_to_end = true,
            "reveal" => {
                if let Some(i) = lua.unpack::<Option<usize>>(value)? {
                    desc.floating().reveal = i.checked_sub(1);
                }
            }
            "modal" => {
                let opts: Table = lua.unpack(value)?;
                let content = to_node(opts.get("content")?).map_err(rt_err)?;
                let focus = opts.get::<Option<text::Id>>("focus")?;
                desc.floating().popup = Some(PopupDesc {
                    content: content.ok_or_else(|| rt_err("an empty dialog".into()))?,
                    on_close: opts.get("on_close")?,
                    on_enter: opts.get("on_enter")?,
                    place: Place::Window,
                    focus: focus.map_or(FocusTarget::Layer, |id| FocusTarget::Id(id.0)),
                    modal: true,
                    style: Style::default(),
                });
            }
            _ => return Err(rt_err(format!("unknown mark '{what}'"))),
        }
    }
    Ok(element)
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
    let kinds = ["div: ", "input: ", "svg: ", "list: "];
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
