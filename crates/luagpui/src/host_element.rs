//! Elements that a Rust host adds to Lua: [`Host::element`](crate::Host::element)
//! puts a constructor in `gpui.ui`, and [`element`] makes one for a host module.
//!
//! A host element is an ordinary element for Lua, with `id`, `style`, handlers
//! and the rest, around whatever the host draws. The host supplies two
//! functions, one inside the other. The outer one runs when Lua calls the
//! constructor: it takes the element's own options from an [`ElementOptions`],
//! and its errors point at the Lua line. It returns the inner one, which gpui
//! runs for each frame that draws the element, and which returns a gpui element.
//!
//! That one runs in a view of its own ([`HostView`]), kept by element id. So what
//! it keeps with [`Window::use_keyed_state`] lasts as long as the element, and a
//! change of it draws the element again without calling Lua, also in a cached
//! component: `HostView` is a view, so gpui sees the change.

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Corners, IntoElement, ParentElement, Pixels, Render, Styled,
    WeakEntity, Window, div,
};
use mlua::{FromLua, Function, IntoLuaMulti, Lua, Table, Value};

use crate::api::{located, shared};
use crate::element::{Content, Element, ElementDesc, Kind, parse_opts, rt_err};
use crate::runtime::{Runtime, report_error};
use crate::theme::Builtin;
use crate::view::{LuaView, Owners, call_handler};

/// Draws the element in one frame. Gets the element's corner radii.
type Build = Rc<dyn Fn(Corners<Pixels>, &mut Window, &mut App) -> gpui::Result<AnyElement>>;

/// What the host draws in an element.
#[derive(Clone)]
pub struct HostContent(Build);

impl fmt::Debug for HostContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostContent")
    }
}

impl PartialEq for HostContent {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The options that Lua passed to a host element, without those that every
/// element takes (`id`, `style`, `on_click`, ...). An option that the host
/// doesn't take out is an unknown one, which is an error.
pub struct ElementOptions {
    lua: Lua,
    name: &'static str,
    values: BTreeMap<String, Value>,
    creator: Option<WeakEntity<LuaView>>,
}

impl ElementOptions {
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Takes an option. With `T = Option<_>` it may be missing.
    pub fn take<T: FromLua>(&mut self, option: &str) -> mlua::Result<T> {
        let value = self.values.remove(option).unwrap_or_default();
        let missing = value.is_nil();
        T::from_lua(value, &self.lua).map_err(|e| {
            let name = self.name;
            rt_err(if missing {
                format!("{name}: opts.{option} is required")
            } else {
                format!("{name}: opts.{option}: {e}")
            })
        })
    }

    /// Takes an optional function that the element calls when something happens.
    pub fn take_callback(&mut self, option: &str) -> mlua::Result<Option<Callback>> {
        let f: Option<Function> = self.take(option)?;
        let rt =
            Runtime::from_lua(&self.lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
        Ok(f.map(|f| Callback {
            rt,
            what: format!("{} {option}", self.name).into(),
            f,
            creator: self.creator.clone(),
        }))
    }
}

/// A Lua function that a host element calls, like an event handler: the window or
/// component whose `render` made the element renders again, unless the function
/// returns `false`, and an error goes to stderr.
#[derive(Clone)]
pub struct Callback {
    rt: Runtime,
    what: Rc<str>,
    f: Function,
    creator: Option<WeakEntity<LuaView>>,
}

impl Callback {
    /// Calls the function once gpui is done with what it is doing now, so this may
    /// be called at any time, also while drawing.
    pub fn call<A: IntoLuaMulti + 'static>(&self, args: A, cx: &mut App) {
        let this = self.clone();
        cx.defer(move |cx| match this.creator {
            Some(creator) => {
                let owners = Owners::of(creator);
                call_handler(&this.rt, &owners, &this.what, cx, || this.f.call(args));
            }
            None => this.rt.call_async(&this.what, &this.f, args, cx),
        });
    }
}

/// Makes the constructor of a host element, for a [module](crate::Host::module) of
/// the host: `m.set("gauge", luagpui::element(lua, "gauge", ...)?)`. `name` is for
/// messages. See [`Host::element`](crate::Host::element).
pub fn element<P, B, E>(lua: &Lua, name: &str, parse: P) -> mlua::Result<Function>
where
    P: Fn(&mut ElementOptions) -> mlua::Result<B> + 'static,
    B: Fn(&mut Window, &mut App) -> gpui::Result<E> + 'static,
    E: IntoElement,
{
    constructor(lua, name, move |opts| {
        let build = parse(opts)?;
        Ok(move |_, window: &mut Window, cx: &mut App| {
            build(window, cx).map(IntoElement::into_any_element)
        })
    })
}

/// [`element`] for content that needs the corners.
pub(crate) fn constructor<P, B>(lua: &Lua, name: &str, parse: P) -> mlua::Result<Function>
where
    P: Fn(&mut ElementOptions) -> mlua::Result<B> + 'static,
    B: Fn(Corners<Pixels>, &mut Window, &mut App) -> gpui::Result<AnyElement> + 'static,
{
    // Kept for good: one name per kind of element, not per element.
    let name: &'static str = Box::leak(name.into());
    lua.create_function(move |lua, opts: Option<Table>| {
        describe(lua, name, opts, &parse)
            .map(|desc| Element::new(lua, desc))
            .map_err(|e| located(lua, e))
    })
}

fn describe<P, B>(
    lua: &Lua,
    name: &'static str,
    opts: Option<Table>,
    parse: &P,
) -> mlua::Result<ElementDesc>
where
    P: Fn(&mut ElementOptions) -> mlua::Result<B>,
    B: Fn(Corners<Pixels>, &mut Window, &mut App) -> gpui::Result<AnyElement> + 'static,
{
    let mut desc = ElementDesc::new(Kind::Host(name));
    let mut own = ElementOptions {
        lua: lua.clone(),
        name,
        values: BTreeMap::new(),
        creator: shared(lua).borrow().rendering.clone(),
    };
    parse_opts(lua, &mut desc, opts, |_, key, value| {
        own.values.insert(key.to_string(), value);
        Ok(true)
    })?;
    let build = parse(&mut own)?;
    if let Some(option) = own.values.keys().next() {
        return Err(rt_err(format!("{name}: unknown option '{option}'")));
    }
    desc.content = Content::Host(HostContent(Rc::new(build)));
    Ok(desc)
}

/// The view that draws a host element's content.
pub(crate) struct HostView {
    rt: Runtime,
    name: &'static str,
    content: HostContent,
    corners: Corners<Pixels>,
    /// The error of the last frame, which has been reported.
    failed: Option<String>,
}

impl HostView {
    pub(crate) fn new(rt: &Runtime, name: &'static str, content: HostContent) -> Self {
        Self {
            rt: rt.clone(),
            name,
            content,
            corners: Corners::default(),
            failed: None,
        }
    }

    /// Takes what the element is now, before it is drawn.
    pub(crate) fn configure(
        &mut self,
        name: &'static str,
        content: &HostContent,
        corners: Corners<Pixels>,
    ) {
        (self.name, self.corners) = (name, corners);
        self.content = content.clone();
    }
}

impl Render for HostView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let build = self.content.0.clone();
        let error = match build(self.corners, window, cx) {
            Ok(element) => {
                self.failed = None;
                return element;
            }
            Err(e) => format!("{e:#}"),
        };
        if self.failed.as_ref() != Some(&error) {
            report_error(&format!("element {}", self.name), &rt_err(error.clone()));
        }
        let palette = self.rt.palette();
        let message = format!("{}: {error}", self.name);
        self.failed = Some(error);
        div()
            .p_2()
            .bg(palette.get(Builtin::ErrorSurface))
            .text_color(palette.get(Builtin::Error))
            .child(message)
            .into_any_element()
    }
}
