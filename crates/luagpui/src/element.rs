//! Element descriptions built by `gpui.ui.*` constructors.
//!
//! Lua never holds real gpui elements (those live for a single frame). It
//! builds an immutable *description* — style ops, children, handlers — which
//! [`crate::view::LuaView`] turns into gpui elements on every render.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    FontStyle, FontWeight, HighlightStyle, Hsla, KeyContext, SharedString, StrikethroughStyle,
};
use gpui::{UnderlineStyle, WeakEntity, px, rgba};
use mlua::{AnyUserData, Function, Lua, LuaString, Table, UserData, Value};
use smallvec::SmallVec;

use crate::api::shared;
use crate::component::ComponentDesc;
use crate::host_element::HostContent;
use crate::input::InputOpts;
use crate::list::ListOpts;
use crate::popup::{Floating, parse_context_menu, parse_popup};
use crate::style::{Style, parse_color, parse_style};
use crate::text;
use crate::theme::{Color, ColorId, Slot, ThemedRun};
use crate::view::LuaView;

/// What kind of gpui element a description stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Div,
    Text,
    Img,
    Svg,
    Input,
    List,
    Component,
    /// An element of the host, with its name (see [`crate::host_element`]).
    Host(&'static str),
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Div => "div",
            Kind::Text => "text",
            Kind::Img => "img",
            Kind::Svg => "svg",
            Kind::Input => "input",
            Kind::List => "list",
            Kind::Component => "component",
            Kind::Host(name) => name,
        }
    }
}

/// Event handlers other than `on_click`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handler {
    MouseDown,
    MouseUp,
    MouseMove,
    MouseDrag,
    Hover,
    ScrollWheel,
    Pinch,
    KeyDown,
    KeyUp,
    Drag,
    Drop,
    Focus,
    Blur,
}

/// Option names of the [`Handler`]s.
pub(crate) const HANDLERS: &[(&str, Handler)] = &[
    ("on_mouse_down", Handler::MouseDown),
    ("on_mouse_up", Handler::MouseUp),
    ("on_mouse_move", Handler::MouseMove),
    ("on_mouse_drag", Handler::MouseDrag),
    ("on_hover", Handler::Hover),
    ("on_scroll_wheel", Handler::ScrollWheel),
    ("on_pinch", Handler::Pinch),
    ("on_key_down", Handler::KeyDown),
    ("on_key_up", Handler::KeyUp),
    ("on_drag", Handler::Drag),
    ("on_drop", Handler::Drop),
    ("on_focus", Handler::Focus),
    ("on_blur", Handler::Blur),
];

/// Option names of every element that aren't in [`HANDLERS`].
pub(crate) const OPTIONS: &[&str] = &[
    "id",
    "style",
    "on_click",
    "focusable",
    "tab_index",
    "tab_stop",
    "focus_ring",
    "tooltip",
    "key_context",
    "popup",
    "context_menu",
];

/// Most elements have one or two children, which then need no allocation.
pub type Children = SmallVec<[Node; 2]>;

#[derive(Debug)]
pub struct ElementDesc {
    pub kind: Kind,
    /// Explicit element id (`opts.id`). Elements that need one (click
    /// handlers, focus, `active` styles, scrolling) get a positional id at render
    /// time otherwise.
    pub id: Option<String>,
    pub style: Style,
    pub children: Children,
    pub on_click: Option<Function>,
    /// The other handlers, at most one of each kind.
    pub handlers: Vec<(Handler, Function)>,
    /// Can receive keyboard focus.
    pub focusable: bool,
    /// The position in the tab order: lower numbers first, then tree order.
    pub tab_index: isize,
    /// Whether tab stops at this element, if it is focusable.
    pub tab_stop: bool,
    /// Draw a ring around it when it got the focus by the keyboard.
    pub focus_ring: bool,
    /// Shown while the mouse rests on the element.
    pub tooltip: Option<Node>,
    /// Context name(s) for key bindings.
    pub key_context: Option<KeyContext>,
    /// `popup`, `context_menu`, and what widgets need of the same kind.
    pub floating: Option<Box<Floating>>,
    /// Kind-specific content (everything but `div`).
    pub content: Content,
    /// The view whose `render` built this. The element may be drawn by another
    /// one (a component that got it in its props), but its handlers change this
    /// one's state, so it re-renders too.
    pub(crate) creator: Option<WeakEntity<LuaView>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    None,
    /// `gpui.ui.text`: the text plus highlighted byte ranges.
    Text {
        text: SharedString,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        /// The colors of the theme in `highlights`.
        themed: Vec<ThemedRun>,
    },
    Img(ImgOpts),
    Svg {
        path: PathBuf,
        /// The file's content if gpui can't open it: it takes only UTF-8 paths.
        data: Option<Arc<[u8]>>,
    },
    Input(InputOpts),
    List(ListOpts),
    /// The moving part of a progress bar without a value (see [`crate::widgets`]).
    Sweep(Color),
    /// Shown to the right of its parent, over everything: a submenu.
    Float(Node),
    Component(ComponentDesc),
    Host(HostContent),
}

/// The options of `gpui.ui.img` that other elements don't have.
#[derive(Debug, Clone, PartialEq)]
pub struct ImgOpts {
    pub source: ImgSource,
    /// `opts.src` as Lua passed it, for `on_error`.
    pub src: LuaString,
    pub object_fit: Option<ObjectFit>,
    pub grayscale: bool,
    /// Drawn in place of an image that can't be loaded.
    pub fallback: Option<Node>,
    /// Drawn while the image loads.
    pub loading: Option<Node>,
    pub on_error: Option<Function>,
}

/// gpui's `ObjectFit` (which is neither `Clone` nor `Debug` in gpui 0.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    ScaleDown,
    None,
}

impl ObjectFit {
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        Ok(match name {
            "fill" => ObjectFit::Fill,
            "contain" => ObjectFit::Contain,
            "cover" => ObjectFit::Cover,
            "scale_down" => ObjectFit::ScaleDown,
            "none" => ObjectFit::None,
            other => {
                return Err(format!(
                    "unknown object_fit '{other}' (expected fill, contain, cover, scale_down or none)"
                ));
            }
        })
    }

    pub fn to_gpui(self) -> gpui::ObjectFit {
        match self {
            ObjectFit::Fill => gpui::ObjectFit::Fill,
            ObjectFit::Contain => gpui::ObjectFit::Contain,
            ObjectFit::Cover => gpui::ObjectFit::Cover,
            ObjectFit::ScaleDown => gpui::ObjectFit::ScaleDown,
            ObjectFit::None => gpui::ObjectFit::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImgSource {
    Path(PathBuf),
    Uri(SharedString),
}

#[derive(Debug, Clone)]
pub enum Node {
    Text(SharedString),
    Element(Rc<ElementDesc>),
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Node::Text(a), Node::Text(b)) => a == b,
            (Node::Element(a), Node::Element(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// The Lua userdata returned by `gpui.ui.*`. Cheap to clone and safe to reuse:
/// the same element may appear in several places or several frames.
#[derive(Debug, Clone)]
pub struct Element(pub Rc<ElementDesc>);

impl Element {
    pub(crate) fn new(lua: &Lua, mut desc: ElementDesc) -> Self {
        desc.creator = shared(lua).borrow().rendering.clone();
        Self(Rc::new(desc))
    }
}

impl UserData for Element {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__tostring", |_, this, ()| {
            Ok(format!(
                "gpui.ui.{}({} children)",
                this.0.kind.name(),
                this.0.children.len()
            ))
        });
    }
}

impl ElementDesc {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            id: None,
            style: Style::default(),
            children: Children::new(),
            on_click: None,
            handlers: Vec::new(),
            focusable: false,
            tab_index: 0,
            tab_stop: true,
            focus_ring: false,
            tooltip: None,
            key_context: None,
            floating: None,
            content: Content::None,
            creator: None,
        }
    }

    pub(crate) fn floating(&mut self) -> &mut Floating {
        self.floating.get_or_insert_default()
    }

    fn set_style(&mut self, lua: &Lua, style: &Value) -> mlua::Result<()> {
        if !style.is_nil() {
            self.style = parse_style(lua, style)?;
        }
        Ok(())
    }
}

/// Parses the options every element takes (`id`, `style`, `focusable`,
/// `tab_index`, `tab_stop`, `focus_ring`, `tooltip`, `key_context`, `popup`,
/// `context_menu` and the event handlers; the names are in [`OPTIONS`] and [`HANDLERS`]) into
/// `desc`; other keys go to `extra`, which returns `false` for unknown keys.
pub(crate) fn parse_opts(
    lua: &Lua,
    desc: &mut ElementDesc,
    opts: Option<Table>,
    mut extra: impl FnMut(&mut ElementDesc, &str, Value) -> mlua::Result<bool>,
) -> mlua::Result<()> {
    let what = desc.kind.name();
    let Some(opts) = opts else { return Ok(()) };
    let (mut focusable, mut tab_index) = (None, None);
    for pair in opts.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            return Err(rt_err(format!(
                "{what}: option keys must be strings, got {}",
                key.type_name()
            )));
        };
        let key = key.as_bytes();
        match (&*text::lossy(&key), value) {
            (_, Value::Nil) => {}
            ("style", _) if !desc.style.is_empty() => {} // passed separately
            ("id", Value::String(s)) => desc.id = Some(text::id(&s)),
            ("id", Value::Integer(n)) => desc.id = Some(n.to_string()),
            ("style", v @ (Value::Table(_) | Value::UserData(_))) => {
                desc.style = parse_style(lua, &v)?;
            }
            ("on_click", Value::Function(f)) => desc.on_click = Some(f),
            ("focusable", Value::Boolean(b)) => focusable = Some(b),
            ("tab_index", Value::Integer(n)) => tab_index = Some(n as isize),
            ("tab_stop", Value::Boolean(b)) => desc.tab_stop = b,
            ("focus_ring", Value::Boolean(b)) => desc.focus_ring = b,
            ("tooltip", v) => {
                desc.tooltip =
                    to_node(v).map_err(|m| rt_err(format!("{what}: opts.tooltip: {m}")))?;
            }
            // `popup = open and { ... }`. The anchor stays, so that the popup closes in
            // the same frame, and the element keeps its id.
            ("popup", Value::Boolean(false)) => desc.floating().anchor = true,
            ("popup", v) => {
                let popup = parse_popup(lua, v).map_err(|e| prefixed(what, e))?;
                desc.floating().popup = Some(popup);
            }
            ("context_menu", Value::Boolean(false)) => {}
            ("context_menu", v) => {
                let menu = parse_context_menu(lua, v).map_err(|e| prefixed(what, e))?;
                desc.floating().context_menu = Some(menu);
            }
            ("key_context", Value::String(s)) => {
                desc.key_context = Some(
                    parse_key_context(&s.to_string_lossy())
                        .map_err(|m| rt_err(format!("{what}: {m}")))?,
                );
            }
            (
                key @ ("id" | "style" | "on_click" | "focusable" | "tab_index" | "tab_stop"
                | "focus_ring" | "key_context"),
                v,
            ) => {
                return Err(rt_err(format!(
                    "{what}: opts.{key} has the wrong type ({})",
                    v.type_name()
                )));
            }
            (key, value) if HANDLERS.iter().any(|(n, _)| *n == key) => {
                let Value::Function(f) = value else {
                    return Err(rt_err(format!(
                        "{what}: opts.{key} has the wrong type ({})",
                        value.type_name()
                    )));
                };
                let kind = HANDLERS.iter().find(|(n, _)| *n == key).map(|h| h.1);
                desc.handlers.extend(kind.map(|k| (k, f)));
            }
            (key, value) => {
                if !extra(desc, key, value)? {
                    return Err(rt_err(format!("{what}: unknown option '{key}'")));
                }
            }
        }
    }
    // Like HTML's `tabindex`, `tab_index` makes an element focusable.
    desc.focusable = focusable.unwrap_or(tab_index.is_some());
    desc.tab_index = tab_index.unwrap_or(0);
    Ok(())
}

fn prefixed(what: &str, err: mlua::Error) -> mlua::Error {
    match err {
        mlua::Error::RuntimeError(message) => rt_err(format!("{what}: {message}")),
        other => other,
    }
}

/// Parses `key_context`: names and `key = value` pairs, separated by spaces.
/// Checked here because gpui 0.3's `KeyContext::parse` recurses forever on
/// any other character.
fn parse_key_context(source: &str) -> Result<KeyContext, String> {
    let is_name = |s: &str| {
        s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    };
    let spaced = source.replace('=', " = ");
    let mut words = spaced.split_whitespace().peekable();
    let mut context = KeyContext::default();
    while let Some(name) = words.next() {
        let value = words.next_if_eq(&"=").map(|_| words.next().unwrap_or("="));
        if !is_name(name) || !value.is_none_or(is_name) {
            return Err(format!(
                "invalid key_context '{source}' (expected names and key=value pairs)"
            ));
        }
        match value {
            Some(value) => context.set(name.to_string(), value.to_string()),
            None => context.add(name.to_string()),
        }
    }
    Ok(context)
}

/// `gpui.ui.div(opts?, children?)`.
///
/// * `opts`: `{ id = string?, style = table?, on_click = function? }`
/// * `children`: a list of elements / strings (`false`/`nil` entries are
///   skipped so `cond and gpui.ui.div(...)` works), or a single element/string.
/// * `style`: what `gpui.style` returns, in place of `opts.style`, or nil. From
///   `style.lua`.
pub fn parse_div(
    lua: &Lua,
    opts: Option<Table>,
    children: Value,
    style: Value,
) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::Div);
    desc.set_style(lua, &style)?;
    parse_opts(lua, &mut desc, opts, |_, _, _| Ok(false))?;
    desc.children = parse_children(children)?;
    Ok(desc)
}

/// `gpui.ui.text(content, opts?)`.
///
/// * `content`: a string, or a list of runs. A run is a string or a table
///   `{ "text", color =, background_color =, font_weight =, font_style =,
///   italic =, underline =, strikethrough =, fade_out = }` (gpui
///   `HighlightStyle` fields).
/// * `opts`: `{ id?, style?, on_click? }`; the style applies to the whole text
///   and its text keys (`text_color`, `text_size`, ...) are the runs' defaults.
/// * `style`: as for [`parse_div`].
pub fn parse_text(
    lua: &Lua,
    content: Value,
    opts: Option<Table>,
    style: Value,
) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::Text);
    desc.set_style(lua, &style)?;
    parse_opts(lua, &mut desc, opts, |_, _, _| Ok(false))?;
    let mut text = String::new();
    let (mut highlights, mut themed) = (Vec::new(), Vec::new());
    match content {
        Value::String(s) => text.push_str(&s.to_string_lossy()),
        Value::Integer(n) => text.push_str(&n.to_string()),
        Value::Number(n) => text.push_str(&n.to_string()),
        Value::Table(runs) => {
            for i in 1..=runs.raw_len() {
                let run: Value = runs.raw_get(i)?;
                let start = text.len();
                let mut colors = SmallVec::new();
                let style = parse_run(lua, run, &mut text, &mut colors)
                    .map_err(|m| rt_err(format!("text: run #{i}: {m}")))?;
                if let Some(style) = style
                    && text.len() > start
                {
                    let i = highlights.len();
                    themed.extend(colors.into_iter().map(|(slot, id)| (i, slot, id)));
                    highlights.push((start..text.len(), style));
                }
            }
        }
        other => {
            return Err(rt_err(format!(
                "text: expected a string or a list of runs, got {}",
                other.type_name()
            )));
        }
    }
    desc.content = Content::Text {
        text: text.into(),
        highlights,
        themed,
    };
    Ok(desc)
}

/// Appends one run's text; returns its highlight, if it has any styling. Its
/// colors of the theme go to `themed`.
fn parse_run(
    lua: &Lua,
    run: Value,
    text: &mut String,
    themed: &mut SmallVec<[(Slot, ColorId); 4]>,
) -> Result<Option<HighlightStyle>, String> {
    let table = match run {
        Value::Nil | Value::Boolean(false) => return Ok(None),
        Value::String(s) => {
            text.push_str(&s.to_string_lossy());
            return Ok(None);
        }
        Value::Integer(n) => {
            text.push_str(&n.to_string());
            return Ok(None);
        }
        Value::Number(n) => {
            text.push_str(&n.to_string());
            return Ok(None);
        }
        Value::Table(t) => t,
        other => {
            return Err(format!(
                "expected a string or a table, got {}",
                other.type_name()
            ));
        }
    };
    let mut style = HighlightStyle::default();
    let mut has_text = false;
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        let key = match key {
            Value::Integer(1) => {
                let Value::String(s) = value else {
                    return Err(format!(
                        "run[1] must be a string, got {}",
                        value.type_name()
                    ));
                };
                text.push_str(&s.to_string_lossy());
                has_text = true;
                continue;
            }
            Value::String(s) => s.to_string_lossy(),
            other => return Err(format!("unexpected run key {other:?}")),
        };
        let mut color = |slot, v: &Value| {
            let color = parse_color(lua, v).map_err(|m| format!("{key}: {m}"))?;
            Ok::<Hsla, String>(match color {
                Color::Fixed(color) => rgba(color).into(),
                Color::Theme(id) => {
                    themed.push((slot, id));
                    Hsla::default() // until it is drawn
                }
            })
        };
        match (key.as_str(), &value) {
            (_, Value::Nil) => {}
            ("color", v) => style.color = Some(color(Slot::Text, v)?),
            ("background_color", v) => {
                style.background_color = Some(color(Slot::Background, v)?);
            }
            ("font_weight", v) => {
                let w = crate::style::parse_font_weight(v).map_err(|m| format!("{key}: {m}"))?;
                style.font_weight = Some(FontWeight(w));
            }
            ("font_style", Value::String(s)) => {
                style.font_style = Some(match s.to_string_lossy().as_str() {
                    "normal" => FontStyle::Normal,
                    "italic" => FontStyle::Italic,
                    "oblique" => FontStyle::Oblique,
                    other => {
                        return Err(format!(
                            "font_style: unknown value '{other}' (expected normal, italic or oblique)"
                        ));
                    }
                })
            }
            ("italic", Value::Boolean(b)) => {
                style.font_style = Some(if *b {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                })
            }
            ("underline", Value::Boolean(false)) | ("strikethrough", Value::Boolean(false)) => {}
            ("underline", v) => {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: match v {
                        Value::Boolean(true) => None,
                        v => Some(color(Slot::Underline, v)?),
                    },
                    wavy: false,
                })
            }
            ("strikethrough", v) => {
                style.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: match v {
                        Value::Boolean(true) => None,
                        v => Some(color(Slot::Strikethrough, v)?),
                    },
                })
            }
            ("fade_out", v) => {
                let f = match v {
                    Value::Integer(n) => *n as f32,
                    Value::Number(n) => *n as f32,
                    other => {
                        return Err(format!(
                            "fade_out must be a number, got {}",
                            other.type_name()
                        ));
                    }
                };
                if !(0.0..=1.0).contains(&f) {
                    return Err(format!("fade_out must be between 0 and 1, got {f}"));
                }
                style.fade_out = Some(f);
            }
            (key @ ("font_style" | "italic"), v) => {
                return Err(format!("{key} has the wrong type ({})", v.type_name()));
            }
            (key, _) => return Err(format!("unknown run key '{key}'")),
        }
    }
    if !has_text {
        return Err("a run table needs its text as the first item: { \"text\", ... }".into());
    }
    Ok((style != HighlightStyle::default()).then_some(style))
}

/// `gpui.ui.img({ src, object_fit?, grayscale?, fallback?, loading?, on_error?, ... })`.
///
/// `src` is a URL (anything with `://`) or a file path; a relative path is
/// resolved against `root` (the script's directory). A file that is missing or
/// can't be decoded is not an error here: the view finds out when it loads the
/// image (see [`crate::image`]).
pub fn parse_img(lua: &Lua, opts: Table, root: Option<&Path>) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::Img);
    let mut src = None;
    let mut object_fit = None;
    let mut grayscale = false;
    let (mut fallback, mut loading, mut on_error) = (None, None, None);
    parse_opts(lua, &mut desc, Some(opts), |_, key, value| {
        match (key, value) {
            ("src", Value::String(s)) => src = Some(s),
            ("object_fit", Value::String(s)) => {
                let fit = ObjectFit::parse(&s.to_string_lossy());
                object_fit = Some(fit.map_err(|e| rt_err(format!("img: {e}")))?);
            }
            ("grayscale", Value::Boolean(b)) => grayscale = b,
            ("on_error", Value::Function(f)) => on_error = Some(f),
            (key @ ("fallback" | "loading"), v) => {
                let node = to_node(v).map_err(|m| rt_err(format!("img: opts.{key}: {m}")))?;
                *(if key == "loading" {
                    &mut loading
                } else {
                    &mut fallback
                }) = node;
            }
            (key @ ("src" | "object_fit" | "grayscale" | "on_error"), v) => {
                return Err(rt_err(format!(
                    "img: opts.{key} has the wrong type ({})",
                    v.type_name()
                )));
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let src = src.ok_or_else(|| rt_err("img: opts.src (string) is required".into()))?;
    let source = if src.as_bytes().windows(3).any(|w| w == b"://") {
        ImgSource::Uri(src.to_string_lossy().into())
    } else {
        ImgSource::Path(resolve(root, &src))
    };
    desc.content = Content::Img(ImgOpts {
        source,
        src,
        object_fit,
        grayscale,
        fallback,
        loading,
        on_error,
    });
    Ok(desc)
}

/// `gpui.ui.svg({ path, style?, id?, on_click? })`. A relative `path` is
/// resolved against `root` (the script's directory). The icon is drawn in
/// the element's `text_color` and needs a size (`size`, `w`/`h`).
pub fn parse_svg(lua: &Lua, opts: Table, root: Option<&Path>) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::Svg);
    let mut path = None;
    parse_opts(lua, &mut desc, Some(opts), |_, key, value| {
        match (key, value) {
            ("path", Value::String(s)) => {
                let p = resolve(root, &s);
                if !p.is_file() {
                    return Err(rt_err(format!("svg: file not found: {}", p.display())));
                }
                path = Some(p);
            }
            ("path", v) => {
                return Err(rt_err(format!(
                    "svg: opts.path has the wrong type ({})",
                    v.type_name()
                )));
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let path = path.ok_or_else(|| rt_err("svg: opts.path (string) is required".into()))?;
    let data = match path.to_str() {
        Some(_) => None,
        None => {
            let bytes = std::fs::read(&path)
                .map_err(|e| rt_err(format!("svg: {}: {e}", path.display())))?;
            Some(bytes.into())
        }
    };
    desc.content = Content::Svg { path, data };
    Ok(desc)
}

fn resolve(root: Option<&Path>, path: &LuaString) -> PathBuf {
    let path = text::path(path);
    match root {
        Some(root) if path.is_relative() => root.join(path),
        _ => path,
    }
}

fn parse_children(children: Value) -> mlua::Result<Children> {
    match children {
        Value::Table(list) => {
            let len = list.raw_len();
            let mut out = Children::with_capacity(len);
            // Walk 1..=#list so `false` holes from `cond and x` are skipped.
            for i in 1..=len {
                if let Some(node) = to_node(list.raw_get(i)?)
                    .map_err(|m| rt_err(format!("div: child #{i}: {m}")))?
                {
                    out.push(node);
                }
            }
            Ok(out)
        }
        other => Ok(to_node(other)
            .map_err(|m| rt_err(format!("div: children: {m}")))?
            .into_iter()
            .collect()),
    }
}

/// Converts a Lua value into a child node. `nil`/`false` → no child.
pub fn to_node(value: Value) -> Result<Option<Node>, String> {
    match value {
        Value::Nil | Value::Boolean(false) => Ok(None),
        Value::String(s) => Ok(Some(Node::Text(text::shared(&s)))),
        Value::Integer(n) => Ok(Some(Node::Text(n.to_string().into()))),
        Value::Number(n) => Ok(Some(Node::Text(n.to_string().into()))),
        Value::UserData(ud) => element_of(&ud).map(|e| Some(Node::Element(e))),
        other => Err(format!(
            "expected an element or a string, got {}",
            other.type_name()
        )),
    }
}

fn element_of(ud: &AnyUserData) -> Result<Rc<ElementDesc>, String> {
    ud.borrow::<Element>()
        .map(|e| e.0.clone())
        .map_err(|_| "expected an element or a string, got userdata".to_string())
}

pub(crate) fn rt_err(msg: String) -> mlua::Error {
    mlua::Error::RuntimeError(msg)
}
