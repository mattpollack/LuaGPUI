//! Lua `style = { ... }` tables → gpui `Styled` method calls.
//!
//! Every key is named after the gpui `Styled` method it calls, so gpui's docs
//! apply directly:
//!
//! * flag keys (`flex = true`, `justify_center = true`) call the zero-argument
//!   method of the same name (`.flex()`, `.justify_center()`). This includes
//!   gpui's generated preset methods such as `p_4`, `w_1_2`, `mx_auto`,
//!   `m_neg_2`, `rounded_tl_md` and `border_t_2`: they are decoded into the
//!   value method they are a preset of (`p_4` → `.p(rems(1.))`);
//! * length keys (`p = 4`, `w = "200px"`, `size = "full"`) call the method that
//!   takes a length (`.p(..)`, `.w(..)`, `.size(..)`);
//! * color keys (`bg = 0x1e1e2e`, `text_color = "#ffffff"`) call the method
//!   that takes a color;
//! * number keys (`opacity = 0.5`, `flex_grow = 1`, `font_weight = 700`);
//! * `font_family = "Menlo"` takes a string;
//! * `cursor = "pointer"` and `text_align = "center"` are shorthands for the
//!   `cursor_pointer` / `text_center` flags;
//! * `hover = { ... }`, `active = { ... }` and `focus = { ... }` hold a nested
//!   style applied while the element is hovered / pressed / focused (gpui's
//!   `.hover(|s| ..)` / `.active(..)` / `.focus(..)`).
//!
//! Lengths: a number is gpui's spacing scale, i.e. `p = 4` is the same as
//! `.p_4()` (n × 0.25rem). Strings carry a unit: `"12px"`, `"1.5rem"`, `"50%"`,
//! `"full"` (= 100%), `"auto"`.
//!
//! Colors: `0xRRGGBB` integers, `"#RRGGBB"` / `"#RRGGBBAA"` strings, or
//! `"@name"`, a color of the theme. Those stay names here: see [`crate::theme`].
//!
//! All setters operate on gpui's `StyleRefinement`, so the same tables serve
//! `div`, `img`, `svg` and the nested styles.
//!
//! A parsed style is a [`Style`]: a list of layers, applied in order. A plain
//! table is one layer of [`StyleOp`]s. `gpui.style(..)` makes a [`Prepared`]
//! layer: an immutable userdata that holds finished `StyleRefinement`s, which
//! elements share. The positional items of a style table are the layers below
//! its keys: `{ card, selected and highlight, bg = 0 }`.
//!
//! For `div` and `text`, `style.lua` turns the tables that keep coming back into
//! `Prepared` styles. Tables can change, so it recognises them by their
//! contents, compared in every frame, never by their identity.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{
    AbsoluteLength, Corners, DefiniteLength, FontWeight, Hsla, Length, Overflow, Pixels,
    Refineable, SharedString, StyleRefinement, Styled, px, relative, rems,
};
use mlua::{Function, Lua, LuaString, Table, UserData, Value};
use smallvec::SmallVec;

use crate::api::located;
use crate::text;
use crate::theme::{self, Color, Palette};

/// A parsed length, before it is converted to the gpui type a method wants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Len {
    /// gpui spacing scale: `n` → `n * 0.25` rem (like `.p_4()`).
    Units(f32),
    Px(f32),
    Rems(f32),
    /// Fraction of the parent (`"50%"` → 0.5, `"full"` → 1.0).
    Fraction(f32),
    Auto,
}

impl Len {
    /// Callers validate with [`LenKind`] first; `Auto` never reaches here.
    fn definite(self) -> DefiniteLength {
        match self {
            Len::Units(n) => rems(n * 0.25).into(),
            Len::Px(n) => px(n).into(),
            Len::Rems(n) => rems(n).into(),
            Len::Fraction(f) => relative(f),
            Len::Auto => px(0.).into(),
        }
    }

    pub(crate) fn length(self) -> Length {
        match self {
            Len::Auto => Length::Auto,
            other => Length::Definite(other.definite()),
        }
    }

    /// Callers validate with [`LenKind`] first; `Auto`/`Fraction` never reach here.
    fn absolute(self) -> AbsoluteLength {
        match self {
            Len::Units(n) => rems(n * 0.25).into(),
            Len::Px(n) => px(n).into(),
            Len::Rems(n) => rems(n).into(),
            Len::Fraction(_) | Len::Auto => px(0.).into(),
        }
    }

    fn negate(self) -> Len {
        match self {
            Len::Units(n) => Len::Units(-n),
            Len::Px(n) => Len::Px(-n),
            Len::Rems(n) => Len::Rems(-n),
            Len::Fraction(f) => Len::Fraction(-f),
            Len::Auto => Len::Auto,
        }
    }
}

/// Which gpui length type a length key's method takes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LenKind {
    /// `Length`: anything, including `auto`.
    Any,
    /// `DefiniteLength`: no `auto`.
    Definite,
    /// `AbsoluteLength`: px or rems only.
    Absolute,
}

impl LenKind {
    fn accepts(self, len: Len) -> bool {
        match self {
            LenKind::Any => true,
            LenKind::Definite => len != Len::Auto,
            LenKind::Absolute => !matches!(len, Len::Auto | Len::Fraction(_)),
        }
    }
}

/// Which numbers a number key accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum NumKind {
    /// Any finite number in `min..=max`.
    Float(f32, f32),
    /// An integer in `min..=max`.
    Int(i32, i32),
    /// 100..=900, or a name (`"bold"`, `"semibold"`, ...).
    FontWeight,
}

/// A state of an element that has a style of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Hover,
    Active,
    /// Only applies to focusable elements.
    Focus,
}

static STATES: [(&str, State); 3] = [
    ("hover", State::Hover),
    ("active", State::Active),
    ("focus", State::Focus),
];

/// One parsed style operation: the index of its key in the table of its kind,
/// and the value. Ops are applied in a fixed order (see [`parse_ops`]), not in
/// Lua table order, which is unspecified.
#[derive(Clone, PartialEq)]
pub enum StyleOp {
    /// An index into [`FLAGS`], or after these into [`SCROLL_FLAGS`].
    Flag(u16),
    Length(u16, Len),
    Color(u16, Color),
    Number(u16, f32),
    String(u16, SharedString),
    /// `hover = { ... }` and the like.
    Nested(State, Box<Style>),
}

/// Constructors for tests, by key.
#[cfg(test)]
impl StyleOp {
    pub fn flag(name: &str) -> Self {
        Self::Flag(position(
            FLAGS.iter().chain(SCROLL_FLAGS).map(|k| k.0),
            name,
        ))
    }

    pub fn length(name: &str, len: Len) -> Self {
        Self::Length(position(LENGTHS.iter().map(|k| k.0), name), len)
    }

    pub fn color(name: &str, color: u32) -> Self {
        let i = position(COLORS.iter().map(|k| k.0), name);
        Self::Color(i, Color::Fixed(color))
    }

    pub fn number(name: &str, n: f32) -> Self {
        Self::Number(position(NUMBERS.iter().map(|k| k.0), name), n)
    }

    pub fn string(name: &str, text: &str) -> Self {
        Self::String(position(STRINGS.iter().map(|k| k.0), name), text.into())
    }

    pub fn nested(state: State, ops: Vec<StyleOp>) -> Self {
        Self::Nested(state, Box::new(ops.into()))
    }
}

/// The style of one plain table.
#[cfg(test)]
impl From<Vec<StyleOp>> for Style {
    fn from(ops: Vec<StyleOp>) -> Self {
        Self(smallvec::smallvec![Layer::Ops(ops)])
    }
}

/// Compares with one plain table's ops.
#[cfg(test)]
impl PartialEq<Vec<StyleOp>> for Style {
    fn eq(&self, other: &Vec<StyleOp>) -> bool {
        matches!(&self.0[..], [Layer::Ops(ops)] if ops == other)
    }
}

#[cfg(test)]
impl Style {
    /// The ops, if this is one plain table.
    pub fn ops(&self) -> Vec<StyleOp> {
        match &self.0[..] {
            [Layer::Ops(ops)] => ops.clone(),
            other => panic!("not a plain style table: {other:?}"),
        }
    }
}

impl StyleOp {
    /// Where the op comes in the order of application: flags, then lengths
    /// from general to specific (the order of [`LENGTHS`]), then the rest.
    fn rank(&self) -> (u8, u16) {
        match self {
            StyleOp::Flag(i) => (0, *i),
            StyleOp::Length(i, _) => (1, *i),
            StyleOp::Color(i, _) => (2, *i),
            StyleOp::Number(i, _) => (3, *i),
            StyleOp::String(i, _) => (4, *i),
            StyleOp::Nested(state, _) => (5, *state as u16),
        }
    }

    fn apply(&self, style: &mut StyleRefinement, palette: &Palette) {
        let s = Target(style);
        let _ = match self {
            StyleOp::Flag(i) => flag(*i).1(s),
            StyleOp::Length(i, len) => LENGTHS[*i as usize].2(s, *len),
            StyleOp::Color(i, color) => COLORS[*i as usize].1(s, color.resolve(palette)),
            StyleOp::Number(i, n) => NUMBERS[*i as usize].2(s, *n),
            StyleOp::String(i, text) => STRINGS[*i as usize].1(s, text.clone()),
            StyleOp::Nested(..) => s,
        };
    }
}

impl fmt::Debug for StyleOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StyleOp::Flag(i) => write!(f, "{}", flag(*i).0),
            StyleOp::Length(i, len) => write!(f, "{} = {len:?}", LENGTHS[*i as usize].0),
            StyleOp::Color(i, color) => write!(f, "{} = {color:x?}", COLORS[*i as usize].0),
            StyleOp::Number(i, n) => write!(f, "{} = {n}", NUMBERS[*i as usize].0),
            StyleOp::String(i, text) => write!(f, "{} = {text:?}", STRINGS[*i as usize].0),
            StyleOp::Nested(state, style) => write!(f, "{state:?} = {style:?}"),
        }
    }
}

/// A style that `gpui.style` made: finished refinements instead of ops.
#[derive(Debug)]
pub struct Prepared {
    refinements: Refinements,
    /// Whether there is a style for each [`State`].
    states: [bool; 3],
    scrolls: bool,
}

#[derive(Debug)]
enum Refinements {
    Fixed(Refined),
    /// With colors of the theme: made again for each palette.
    Themed {
        style: Style,
        /// With the [`Palette::version`] they are for.
        latest: RefCell<Option<(u64, Refined)>>,
    },
}

#[derive(Debug)]
struct Refined {
    normal: StyleRefinement,
    /// By [`State`].
    states: [Option<Box<StyleRefinement>>; 3],
}

impl Prepared {
    fn refine(&self, state: Option<State>, style: &mut StyleRefinement, palette: &Palette) {
        let apply = |refined: &Refined, style: &mut StyleRefinement| match state {
            None => style.refine(&refined.normal),
            Some(state) => {
                if let Some(refinement) = &refined.states[state as usize] {
                    style.refine(refinement);
                }
            }
        };
        match &self.refinements {
            Refinements::Fixed(refined) => apply(refined, style),
            Refinements::Themed {
                style: source,
                latest,
            } => {
                if let Some((version, refined)) = &*latest.borrow()
                    && *version == palette.version
                {
                    return apply(refined, style);
                }
                let refined = source.refinements(palette);
                apply(&refined, style);
                *latest.borrow_mut() = Some((palette.version, refined));
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Layer {
    Ops(Vec<StyleOp>),
    Prepared(Rc<Prepared>),
}

impl PartialEq for Layer {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Layer::Ops(a), Layer::Ops(b)) => a == b,
            (Layer::Prepared(a), Layer::Prepared(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// The parsed value of a `style` option: layers, of which later ones win.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style(SmallVec<[Layer; 2]>);

impl Style {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether gpui needs the element to have an id for this style to work
    /// (scrolling keeps its offset in per-id element state; `active` is a
    /// stateful-element method).
    pub fn needs_id(&self) -> bool {
        self.scrolls() || self.has(State::Active)
    }

    /// Whether the style makes the element scroll.
    pub fn scrolls(&self) -> bool {
        self.0.iter().any(|layer| match layer {
            Layer::Ops(ops) => ops
                .iter()
                .any(|op| matches!(op, StyleOp::Flag(i) if *i as usize >= FLAGS.len())),
            Layer::Prepared(style) => style.scrolls,
        })
    }

    /// Whether there is a style for `state`.
    pub fn has(&self, state: State) -> bool {
        self.0.iter().any(|layer| match layer {
            Layer::Ops(ops) => nested(ops, state).is_some(),
            Layer::Prepared(style) => style.states[state as usize],
        })
    }

    /// Applies the style, without those of the [`State`]s, to a gpui element.
    pub fn apply<E: Styled>(&self, mut el: E, palette: &Palette) -> E {
        if !self.is_empty() {
            self.refine(el.style(), palette);
        }
        el
    }

    /// Applies the style, without those of the [`State`]s.
    pub fn refine(&self, style: &mut StyleRefinement, palette: &Palette) {
        for layer in &self.0 {
            match layer {
                Layer::Ops(ops) => ops.iter().for_each(|op| op.apply(style, palette)),
                Layer::Prepared(prepared) => prepared.refine(None, style, palette),
            }
        }
    }

    /// The element's corner radii, without those of the [`State`]s.
    pub(crate) fn corners(&self, palette: &Palette, rem_size: Pixels) -> Corners<Pixels> {
        let mut style = StyleRefinement::default();
        self.refine(&mut style, palette);
        let radius = |r: Option<AbsoluteLength>| r.unwrap_or_default().to_pixels(rem_size);
        Corners {
            top_left: radius(style.corner_radii.top_left),
            top_right: radius(style.corner_radii.top_right),
            bottom_right: radius(style.corner_radii.bottom_right),
            bottom_left: radius(style.corner_radii.bottom_left),
        }
    }

    /// `style` with the style for `state` applied. For gpui's `.hover(..)`,
    /// `.active(..)` and `.focus(..)`.
    pub fn refined(
        &self,
        state: State,
        mut style: StyleRefinement,
        palette: &Palette,
    ) -> StyleRefinement {
        for layer in &self.0 {
            match layer {
                Layer::Ops(ops) => {
                    if let Some(nested) = nested(ops, state) {
                        nested.refine(&mut style, palette);
                    }
                }
                Layer::Prepared(prepared) => prepared.refine(Some(state), &mut style, palette),
            }
        }
        style
    }

    /// Whether there is a color of the theme in it.
    fn is_themed(&self) -> bool {
        self.0.iter().any(|layer| match layer {
            Layer::Ops(ops) => ops.iter().any(|op| match op {
                StyleOp::Color(_, color) => matches!(color, Color::Theme(_)),
                StyleOp::Nested(_, style) => style.is_themed(),
                _ => false,
            }),
            Layer::Prepared(style) => matches!(style.refinements, Refinements::Themed { .. }),
        })
    }

    fn refinements(&self, palette: &Palette) -> Refined {
        let mut normal = StyleRefinement::default();
        self.refine(&mut normal, palette);
        let states = STATES.map(|(_, state)| {
            self.has(state)
                .then(|| Box::new(self.refined(state, StyleRefinement::default(), palette)))
        });
        Refined { normal, states }
    }

    fn prepare(self) -> Prepared {
        Prepared {
            states: STATES.map(|(_, state)| self.has(state)),
            scrolls: self.scrolls(),
            refinements: if self.is_themed() {
                Refinements::Themed {
                    style: self,
                    latest: RefCell::default(),
                }
            } else {
                // Without colors of the theme, any palette will do.
                Refinements::Fixed(self.refinements(&Palette::default()))
            },
        }
    }
}

fn nested(ops: &[StyleOp], state: State) -> Option<&Style> {
    ops.iter().find_map(|op| match op {
        StyleOp::Nested(s, style) if *s == state => Some(&**style),
        _ => None,
    })
}

/// The Lua userdata `gpui.style` returns.
#[derive(Debug, Clone)]
pub struct PreparedStyle(Rc<Prepared>);

impl UserData for PreparedStyle {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__tostring", |_, _, ()| Ok("gpui.style"));
    }
}

/// Wraps the Rust half of `gpui.ui.div` and `gpui.ui.text` in `style.lua`, which
/// passes them the parsed style as a third argument, if it has it. The third
/// function returned does the same for `widget`, which gets the name of the widget
/// as a fourth one (see [`crate::widgets`]).
pub(crate) fn wrap(
    lua: &Lua,
    div: Function,
    text: Function,
    widget: Function,
) -> mlua::Result<(Function, Function, Function)> {
    // An error is not reported here: the element's constructor parses again.
    let parse = lua.create_function(|lua, style: Table| {
        let style = parse_style(lua, &Value::Table(style)).ok();
        Ok(style.map(|style| PreparedStyle(Rc::new(style.prepare()))))
    })?;
    lua.load(include_str!("style.lua"))
        .set_name("=gpui.style")
        .call((div, text, widget, parse))
}

/// Installs `gpui.style(style)`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    gpui.set(
        "style",
        lua.create_function(|lua, style: Value| {
            let style = parse_style(lua, &style).map_err(|e| located(lua, e))?;
            // Nothing to add to a finished style.
            if let [Layer::Prepared(prepared)] = &style.0[..] {
                return Ok(PreparedStyle(prepared.clone()));
            }
            Ok(PreparedStyle(Rc::new(style.prepare())))
        })?,
    )
}

/// What the setters below work on. (`StyleRefinement` is `Styled` too, but its
/// methods would move all of it in and out.)
struct Target<'a>(&'a mut StyleRefinement);

impl Styled for Target<'_> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0
    }
}

type FlagFn = fn(Target) -> Target;
type LenFn = fn(Target, Len) -> Target;
type ColorFn = fn(Target, Hsla) -> Target;
type NumFn = fn(Target, f32) -> Target;
type StrFn = fn(Target, SharedString) -> Target;

macro_rules! flags {
    ($($name:ident),* $(,)?) => {
        &[$((stringify!($name), |s| s.$name())),*]
    };
}

/// Zero-argument `Styled` methods exposed as `key = true`. Presets of value
/// methods (`p_4`, `rounded_md`, `border_2`, ...) are not listed: they are
/// decoded by [`decode_preset`].
static FLAGS: &[(&str, FlagFn)] = flags![
    // display
    block,
    flex,
    grid,
    hidden,
    // flex
    flex_col,
    flex_col_reverse,
    flex_row,
    flex_row_reverse,
    flex_1,
    flex_auto,
    flex_initial,
    flex_none,
    flex_grow_0,
    flex_grow_1,
    flex_shrink_0,
    flex_shrink_1,
    flex_wrap,
    flex_wrap_reverse,
    flex_nowrap,
    items_start,
    items_end,
    items_center,
    items_baseline,
    items_stretch,
    self_start,
    self_end,
    self_flex_start,
    self_flex_end,
    self_center,
    self_baseline,
    self_stretch,
    justify_start,
    justify_end,
    justify_center,
    justify_between,
    justify_around,
    justify_evenly,
    content_normal,
    content_center,
    content_start,
    content_end,
    content_between,
    content_around,
    content_evenly,
    content_stretch,
    aspect_square,
    // grid
    col_start_auto,
    col_end_auto,
    col_span_full,
    row_start_auto,
    row_end_auto,
    row_span_full,
    // position / overflow / visibility
    relative,
    absolute,
    overflow_hidden,
    overflow_x_hidden,
    overflow_y_hidden,
    visible,
    invisible,
    // cursor
    cursor_default,
    cursor_pointer,
    cursor_text,
    cursor_move,
    cursor_not_allowed,
    cursor_context_menu,
    cursor_crosshair,
    cursor_vertical_text,
    cursor_alias,
    cursor_copy,
    cursor_no_drop,
    cursor_grab,
    cursor_grabbing,
    cursor_ew_resize,
    cursor_ns_resize,
    cursor_nesw_resize,
    cursor_nwse_resize,
    cursor_col_resize,
    cursor_row_resize,
    cursor_n_resize,
    cursor_e_resize,
    cursor_s_resize,
    cursor_w_resize,
    // borders, shadows
    border_dashed,
    shadow_none,
    shadow_2xs,
    shadow_xs,
    shadow_sm,
    shadow_md,
    shadow_lg,
    shadow_xl,
    shadow_2xl,
    // text
    text_xs,
    text_sm,
    text_base,
    text_lg,
    text_xl,
    text_2xl,
    text_3xl,
    text_left,
    text_center,
    text_right,
    italic,
    not_italic,
    underline,
    line_through,
    text_decoration_none,
    text_decoration_solid,
    text_decoration_wavy,
    text_decoration_0,
    text_decoration_1,
    text_decoration_2,
    text_decoration_4,
    text_decoration_8,
    truncate,
    text_ellipsis,
    text_ellipsis_start,
    text_ellipsis_middle,
    whitespace_normal,
    whitespace_nowrap,
];

/// Scroll flags. They are `StatefulInteractiveElement` methods in gpui, which
/// only scroll when the element has an id, so an element using one gets an
/// id automatically (see [`Style::needs_id`]).
static SCROLL_FLAGS: &[(&str, FlagFn)] = &[
    ("overflow_scroll", |s| {
        s.0.overflow.x = Some(Overflow::Scroll);
        s.0.overflow.y = Some(Overflow::Scroll);
        s
    }),
    ("overflow_x_scroll", |s| {
        s.0.overflow.x = Some(Overflow::Scroll);
        s
    }),
    ("overflow_y_scroll", |s| {
        s.0.overflow.y = Some(Overflow::Scroll);
        s
    }),
];

/// The flag that [`StyleOp::Flag`] stands for.
fn flag(i: u16) -> &'static (&'static str, FlagFn) {
    let i = i as usize;
    FLAGS
        .get(i)
        .unwrap_or_else(|| &SCROLL_FLAGS[i - FLAGS.len()])
}

macro_rules! lengths {
    ($($kind:ident: $($name:ident),*;)*) => {
        &[$($((
            stringify!($name),
            LenKind::$kind,
            |s, l| s.$name(lengths!(@conv $kind l)),
        )),*),*]
    };
    (@conv Any $l:ident) => { $l.length() };
    (@conv Definite $l:ident) => { $l.definite() };
    (@conv Absolute $l:ident) => { $l.absolute() };
}

/// `Styled` methods taking a length, exposed as `key = <length>`. Listed from
/// general to specific: ops are applied in this order, so `p = 4, pt = 0`
/// keeps the top padding at 0 whatever the table order.
static LENGTHS: &[(&str, LenKind, LenFn)] = lengths![
    Any: size, min_size, max_size, m, inset;
    Definite: p, gap;
    Absolute: rounded, border;
    Any: mx, my;
    Definite: px, py, gap_x, gap_y;
    Absolute: rounded_t, rounded_b, rounded_l, rounded_r, border_x, border_y;
    Any: w, h, min_w, min_h, max_w, max_h, mt, mb, ml, mr, top, bottom, left, right, flex_basis;
    Definite: pt, pb, pl, pr, line_height;
    Absolute: rounded_tl, rounded_tr, rounded_bl, rounded_br,
        border_t, border_b, border_l, border_r, text_size, scrollbar_width;
];

/// `Styled` methods taking a color, exposed as `key = <color>`.
static COLORS: &[(&str, ColorFn)] = &[
    ("bg", |s, c| s.bg(c)),
    ("text_color", |s, c| s.text_color(c)),
    ("border_color", |s, c| s.border_color(c)),
    ("text_bg", |s, c| s.text_bg(c)),
    ("text_decoration_color", |s, c| s.text_decoration_color(c)),
];

/// `Styled` methods taking a number.
static NUMBERS: &[(&str, NumKind, NumFn)] = &[
    ("opacity", NumKind::Float(0., 1.), |s, n| s.opacity(n)),
    ("flex_grow", NumKind::Float(0., f32::MAX), |s, n| {
        s.flex_grow(n)
    }),
    ("flex_shrink", NumKind::Float(0., f32::MAX), |s, n| {
        s.flex_shrink(n)
    }),
    ("aspect_ratio", NumKind::Float(0., f32::MAX), |s, n| {
        s.aspect_ratio(n)
    }),
    ("font_weight", NumKind::FontWeight, |s, n| {
        s.font_weight(FontWeight(n))
    }),
    ("line_clamp", NumKind::Int(0, i32::MAX), |s, n| {
        s.line_clamp(n as usize)
    }),
    ("grid_cols", NumKind::Int(1, u16::MAX as i32), |s, n| {
        s.grid_cols(n as u16)
    }),
    ("grid_rows", NumKind::Int(1, u16::MAX as i32), |s, n| {
        s.grid_rows(n as u16)
    }),
    ("col_span", NumKind::Int(1, u16::MAX as i32), |s, n| {
        s.col_span(n as u16)
    }),
    ("row_span", NumKind::Int(1, u16::MAX as i32), |s, n| {
        s.row_span(n as u16)
    }),
    (
        "col_start",
        NumKind::Int(i16::MIN as i32, i16::MAX as i32),
        |s, n| s.col_start(n as i16),
    ),
    (
        "col_end",
        NumKind::Int(i16::MIN as i32, i16::MAX as i32),
        |s, n| s.col_end(n as i16),
    ),
    (
        "row_start",
        NumKind::Int(i16::MIN as i32, i16::MAX as i32),
        |s, n| s.row_start(n as i16),
    ),
    (
        "row_end",
        NumKind::Int(i16::MIN as i32, i16::MAX as i32),
        |s, n| s.row_end(n as i16),
    ),
];

/// `Styled` methods taking a string.
static STRINGS: &[(&str, StrFn)] = &[("font_family", |s, f| s.font_family(f))];

/// Keys taking one of several names, each a shorthand for a flag:
/// `cursor = "pointer"` → `cursor_pointer`, `text_align = "center"` →
/// `text_center`. `(key, flag prefix, allowed names)`.
static CHOICES: &[(&str, &str, &[&str])] = &[
    (
        "cursor",
        "cursor_",
        &[
            "default",
            "pointer",
            "text",
            "move",
            "not_allowed",
            "context_menu",
            "crosshair",
            "vertical_text",
            "alias",
            "copy",
            "no_drop",
            "grab",
            "grabbing",
            "ew_resize",
            "ns_resize",
            "nesw_resize",
            "nwse_resize",
            "col_resize",
            "row_resize",
            "n_resize",
            "e_resize",
            "s_resize",
            "w_resize",
        ],
    ),
    ("text_align", "text_", &["left", "center", "right"]),
];

static FONT_WEIGHTS: &[(&str, f32)] = &[
    ("thin", 100.),
    ("extra_light", 200.),
    ("light", 300.),
    ("normal", 400.),
    ("medium", 500.),
    ("semibold", 600.),
    ("bold", 700.),
    ("extra_bold", 800.),
    ("black", 900.),
];

// --- gpui's generated presets (`p_4`, `w_1_2`, `rounded_md`, `border_2`) ---

/// Spacing/size presets shared by margin, padding, position, size and gap
/// methods (gpui-macros `box_style_suffixes`).
static BOX_SUFFIXES: &[(&str, Len)] = &[
    ("0", Len::Px(0.)),
    ("0p5", Len::Units(0.5)),
    ("1", Len::Units(1.)),
    ("1p5", Len::Units(1.5)),
    ("2", Len::Units(2.)),
    ("2p5", Len::Units(2.5)),
    ("3", Len::Units(3.)),
    ("3p5", Len::Units(3.5)),
    ("4", Len::Units(4.)),
    ("5", Len::Units(5.)),
    ("6", Len::Units(6.)),
    ("7", Len::Units(7.)),
    ("8", Len::Units(8.)),
    ("9", Len::Units(9.)),
    ("10", Len::Units(10.)),
    ("11", Len::Units(11.)),
    ("12", Len::Units(12.)),
    ("16", Len::Units(16.)),
    ("20", Len::Units(20.)),
    ("24", Len::Units(24.)),
    ("32", Len::Units(32.)),
    ("40", Len::Units(40.)),
    ("48", Len::Units(48.)),
    ("56", Len::Units(56.)),
    ("64", Len::Units(64.)),
    ("72", Len::Units(72.)),
    ("80", Len::Units(80.)),
    ("96", Len::Units(96.)),
    ("112", Len::Units(112.)),
    ("128", Len::Units(128.)),
    ("auto", Len::Auto),
    ("px", Len::Px(1.)),
    ("full", Len::Fraction(1.)),
    ("1_2", Len::Fraction(1. / 2.)),
    ("1_3", Len::Fraction(1. / 3.)),
    ("2_3", Len::Fraction(2. / 3.)),
    ("1_4", Len::Fraction(1. / 4.)),
    ("2_4", Len::Fraction(2. / 4.)),
    ("3_4", Len::Fraction(3. / 4.)),
    ("1_5", Len::Fraction(1. / 5.)),
    ("2_5", Len::Fraction(2. / 5.)),
    ("3_5", Len::Fraction(3. / 5.)),
    ("4_5", Len::Fraction(4. / 5.)),
    ("1_6", Len::Fraction(1. / 6.)),
    ("5_6", Len::Fraction(5. / 6.)),
    ("1_12", Len::Fraction(1. / 12.)),
];

static BOX_PREFIXES: &[&str] = &[
    "w", "h", "size", "min_size", "min_w", "min_h", "max_size", "max_w", "max_h", "gap", "gap_x",
    "gap_y", "m", "mt", "mb", "my", "mx", "ml", "mr", "p", "pt", "pb", "px", "py", "pl", "pr",
    "inset", "top", "bottom", "left", "right",
];

static CORNER_SUFFIXES: &[(&str, Len)] = &[
    ("none", Len::Px(0.)),
    ("xs", Len::Units(0.5)),
    ("sm", Len::Units(1.)),
    ("md", Len::Units(1.5)),
    ("lg", Len::Units(2.)),
    ("xl", Len::Units(3.)),
    ("2xl", Len::Units(4.)),
    ("3xl", Len::Units(6.)),
    ("full", Len::Px(9999.)),
];

static CORNER_PREFIXES: &[&str] = &[
    "rounded",
    "rounded_t",
    "rounded_b",
    "rounded_r",
    "rounded_l",
    "rounded_tl",
    "rounded_tr",
    "rounded_bl",
    "rounded_br",
];

static BORDER_SUFFIXES: &[(&str, Len)] = &[
    ("0", Len::Px(0.)),
    ("1", Len::Px(1.)),
    ("2", Len::Px(2.)),
    ("3", Len::Px(3.)),
    ("4", Len::Px(4.)),
    ("5", Len::Px(5.)),
    ("6", Len::Px(6.)),
    ("7", Len::Px(7.)),
    ("8", Len::Px(8.)),
    ("9", Len::Px(9.)),
    ("10", Len::Px(10.)),
    ("11", Len::Px(11.)),
    ("12", Len::Px(12.)),
    ("16", Len::Px(16.)),
    ("20", Len::Px(20.)),
    ("24", Len::Px(24.)),
    ("32", Len::Px(32.)),
];

static BORDER_PREFIXES: &[&str] = &[
    "border", "border_t", "border_b", "border_r", "border_l", "border_x", "border_y",
];

/// The preset methods gpui generates (`p_4`, `m_neg_2`, `w_1_2`, `mx_auto`,
/// `rounded_tl_md`, `border_t_2`): the name, the index in [`LENGTHS`] of the
/// value method it presets, and the length it passes.
fn presets() -> impl Iterator<Item = (String, u16, Len)> {
    type Family = (
        &'static [&'static str],
        &'static [(&'static str, Len)],
        bool,
    );
    let families: [Family; 3] = [
        (BOX_PREFIXES, BOX_SUFFIXES, true),
        (CORNER_PREFIXES, CORNER_SUFFIXES, false),
        (BORDER_PREFIXES, BORDER_SUFFIXES, false),
    ];
    families
        .into_iter()
        .flat_map(|(prefixes, suffixes, negatable)| {
            prefixes.iter().flat_map(move |prefix| {
                let i = position(LENGTHS.iter().map(|l| l.0), prefix);
                let kind = LENGTHS[i as usize].1;
                // gpui has no `p_auto` or `m_neg_auto`.
                let suffixes = suffixes.iter().filter(move |(_, len)| kind.accepts(*len));
                suffixes.flat_map(move |(suffix, len)| {
                    let negative = (negatable && *len != Len::Auto)
                        .then(|| (format!("{prefix}_neg_{suffix}"), i, len.negate()));
                    std::iter::once((format!("{prefix}_{suffix}"), i, *len)).chain(negative)
                })
            })
        })
}

fn position(mut names: impl Iterator<Item = &'static str>, name: &str) -> u16 {
    names
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("no style key '{name}'")) as u16
}

/// What a style key stands for. The numbers are indices into the tables above.
#[derive(Clone, Copy)]
enum Key {
    Flag(u16),
    Preset(u16, Len),
    Length(u16),
    Color(u16),
    Number(u16),
    String(u16),
    Choice(u16),
    State(State),
}

/// FNV-1a. The keys are short and known, and looked up for every element.
struct KeyHasher(u64);

impl Default for KeyHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn write_usize(&mut self, _: usize) {} // the length

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Every style key.
static KEYS: LazyLock<HashMap<Box<[u8]>, Key, BuildHasherDefault<KeyHasher>>> =
    LazyLock::new(|| {
        fn indexed<'a>(
            names: impl Iterator<Item = &'a str>,
            key: fn(u16) -> Key,
        ) -> impl Iterator<Item = (String, Key)> {
            let names = names.enumerate();
            names.map(move |(i, name)| (name.to_string(), key(i as u16)))
        }
        // Of equal names, the last one counts.
        presets()
            .map(|(name, i, len)| (name, Key::Preset(i, len)))
            .chain(indexed(CHOICES.iter().map(|k| k.0), Key::Choice))
            .chain(indexed(STRINGS.iter().map(|k| k.0), Key::String))
            .chain(indexed(NUMBERS.iter().map(|k| k.0), Key::Number))
            .chain(indexed(COLORS.iter().map(|k| k.0), Key::Color))
            .chain(indexed(LENGTHS.iter().map(|k| k.0), Key::Length))
            .chain(indexed(
                FLAGS.iter().chain(SCROLL_FLAGS).map(|k| k.0),
                Key::Flag,
            ))
            .chain(STATES.map(|(name, state)| (name.to_string(), Key::State(state))))
            .map(|(name, key)| (name.into_bytes().into(), key))
            .collect()
    });

/// Parses a `style` option: a table, or what `gpui.style` returned. Checks
/// every key and value, so mistakes are reported where the element is built,
/// not at render time.
pub fn parse_style(lua: &Lua, value: &Value) -> mlua::Result<Style> {
    let mut style = Style::default();
    let place = Place {
        path: "style",
        nested: false,
        depth: 0,
    };
    if !add_layers(lua, &mut style, value, place)? {
        return Err(err(format!(
            "style must be a table or a gpui.style, got {}",
            value.type_name()
        )));
    }
    Ok(style)
}

/// Where a style is.
#[derive(Clone, Copy)]
struct Place {
    /// For error messages.
    path: &'static str,
    /// Whether it is the style of a [`State`].
    nested: bool,
    /// How many style tables are around it.
    depth: u32,
}

/// Deeper than this, a style table probably contains itself.
const MAX_DEPTH: u32 = 32;

/// Adds the layers of `value` to `style`; `false` if it isn't a style.
fn add_layers(lua: &Lua, style: &mut Style, value: &Value, place: Place) -> mlua::Result<bool> {
    let Place { path, nested, .. } = place;
    match value {
        Value::Table(_) if place.depth > MAX_DEPTH => {
            return Err(err(format!(
                "{path}: more than {MAX_DEPTH} nested style tables"
            )));
        }
        Value::Table(table) => {
            let mut items = SmallVec::<[(i64, Value); 2]>::new();
            let ops = parse_ops(lua, table, place, &mut items)?;
            // The order of a table's traversal is unspecified.
            items.sort_by_key(|(i, _)| *i);
            let inner = Place {
                depth: place.depth + 1,
                ..place
            };
            for (i, item) in items {
                if matches!(item, Value::Boolean(false)) {
                    continue; // `cond and style`
                }
                if !add_layers(lua, style, &item, inner)? {
                    return Err(err(format!(
                        "{path}[{i}] must be a style table or a gpui.style, got {}",
                        item.type_name()
                    )));
                }
            }
            if !ops.is_empty() {
                style.0.push(Layer::Ops(ops));
            }
        }
        Value::UserData(ud) => {
            let Ok(prepared) = ud.borrow::<PreparedStyle>() else {
                return Ok(false);
            };
            if nested && let Some(i) = prepared.0.states.iter().position(|has| *has) {
                return Err(err(format!(
                    "a style with '{}' is not allowed inside {path}",
                    STATES[i].0
                )));
            }
            style.0.push(Layer::Prepared(prepared.0.clone()));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Parses the keys of a style table. Its positional items go to `items`.
fn parse_ops(
    lua: &Lua,
    table: &Table,
    place: Place,
    items: &mut SmallVec<[(i64, Value); 2]>,
) -> mlua::Result<Vec<StyleOp>> {
    let mut ops = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        match key {
            Value::String(key) => {
                let key = key.as_bytes();
                ops.extend(parse_entry(lua, &key, value, place)?);
            }
            Value::Integer(i) => items.push((i, value)),
            key => {
                return Err(err(format!(
                    "{} keys must be strings, got {}",
                    place.path,
                    key.type_name()
                )));
            }
        }
    }
    // Lua table iteration order is unspecified, so apply in a fixed order. The
    // Debug form breaks ties (e.g. `p_4` and `p` both set `p`). Ties are rare
    // and formatting is slow, so only they are formatted.
    ops.sort_by(|a, b| {
        a.rank()
            .cmp(&b.rank())
            .then_with(|| format!("{a:?}").cmp(&format!("{b:?}")))
    });
    Ok(ops)
}

fn parse_entry(lua: &Lua, key: &[u8], value: Value, place: Place) -> mlua::Result<Option<StyleOp>> {
    let path = place.path;
    let name = || format!("{path}.{}", text::lossy(key));
    let Some(known) = KEYS.get(key) else {
        let key = text::lossy(key);
        return Err(err(format!("unknown {path} key '{key}'")));
    };
    let is_flag = |op| match value {
        Value::Boolean(true) => Ok(Some(op)),
        Value::Boolean(false) | Value::Nil => Ok(None),
        _ => Err(err(format!(
            "{} is a flag and must be true or false, got {}",
            name(),
            value.type_name()
        ))),
    };
    Ok(Some(match *known {
        Key::Flag(i) => return is_flag(StyleOp::Flag(i)),
        Key::Preset(i, len) => return is_flag(StyleOp::Length(i, len)),
        Key::Length(i) => {
            let len = parse_len(&value).map_err(|m| err(format!("{}: {m}", name())))?;
            match LENGTHS[i as usize].1 {
                kind if kind.accepts(len) => {}
                LenKind::Absolute => {
                    return Err(err(format!("{} only accepts px or rem lengths", name())));
                }
                _ => return Err(err(format!("{} does not accept \"auto\"", name()))),
            }
            StyleOp::Length(i, len)
        }
        Key::Color(i) => {
            let color = parse_color(lua, &value).map_err(|m| err(format!("{}: {m}", name())))?;
            StyleOp::Color(i, color)
        }
        Key::Number(i) => {
            let n = parse_number(&value, NUMBERS[i as usize].1)
                .map_err(|m| err(format!("{}: {m}", name())))?;
            StyleOp::Number(i, n)
        }
        Key::String(i) => StyleOp::String(i, text::shared(string(&value, name)?)),
        Key::Choice(i) => {
            let choice = string(&value, name)?.to_string_lossy();
            let (_, prefix, allowed) = CHOICES[i as usize];
            if !allowed.contains(&choice.as_str()) {
                return Err(err(format!(
                    "{}: unknown value '{choice}' (expected one of: {})",
                    name(),
                    allowed.join(", ")
                )));
            }
            match KEYS.get(format!("{prefix}{choice}").as_bytes()) {
                Some(Key::Flag(i)) => StyleOp::Flag(*i),
                _ => return Err(err(format!("{}: unsupported value '{choice}'", name()))),
            }
        }
        Key::State(_) if place.nested => {
            return Err(err(format!("{} is not allowed inside {path}", name())));
        }
        Key::State(state) => {
            if matches!(value, Value::Nil | Value::Boolean(false)) {
                return Ok(None);
            }
            let inside = Place {
                path: match state {
                    State::Hover => "style.hover",
                    State::Active => "style.active",
                    State::Focus => "style.focus",
                },
                nested: true,
                depth: place.depth + 1,
            };
            let mut inner = Style::default();
            if !add_layers(lua, &mut inner, &value, inside)? {
                return Err(err(format!(
                    "{} must be a style table, got {}",
                    inside.path,
                    value.type_name()
                )));
            }
            StyleOp::Nested(state, Box::new(inner))
        }
    }))
}

fn string(value: &Value, name: impl Fn() -> String) -> mlua::Result<&LuaString> {
    match value {
        Value::String(s) => Ok(s),
        other => Err(err(format!(
            "{} must be a string, got {}",
            name(),
            other.type_name()
        ))),
    }
}

/// A font weight: 100..=900 or a name such as `"bold"`.
pub fn parse_font_weight(value: &Value) -> Result<f32, String> {
    parse_number(value, NumKind::FontWeight)
}

fn parse_number(value: &Value, kind: NumKind) -> Result<f32, String> {
    let n = match value {
        Value::Integer(n) => *n as f64,
        Value::Number(n) => *n,
        Value::String(s) if kind == NumKind::FontWeight => {
            let bytes = s.as_bytes();
            let s = text::lossy(&bytes);
            return FONT_WEIGHTS
                .iter()
                .find(|(n, _)| *n == &*s)
                .map(|(_, w)| *w)
                .ok_or_else(|| {
                    let names: Vec<&str> = FONT_WEIGHTS.iter().map(|(n, _)| *n).collect();
                    format!(
                        "unknown font weight '{}' (use 100..900 or one of: {})",
                        &*s,
                        names.join(", ")
                    )
                });
        }
        other => return Err(format!("expected a number, got {}", other.type_name())),
    };
    let (min, max) = match kind {
        NumKind::Float(min, max) => (min as f64, max as f64),
        NumKind::Int(min, max) => {
            if n.fract() != 0.0 {
                return Err(format!("expected an integer, got {n}"));
            }
            (min as f64, max as f64)
        }
        NumKind::FontWeight => (100., 900.),
    };
    if !n.is_finite() || n < min || n > max {
        return Err(format!("{n} is out of range ({min}..{max})"));
    }
    Ok(n as f32)
}

pub fn parse_len(value: &Value) -> Result<Len, String> {
    match value {
        Value::Integer(n) => Ok(Len::Units(*n as f32)),
        Value::Number(n) => Ok(Len::Units(*n as f32)),
        Value::String(s) => {
            let bytes = s.as_bytes();
            let s = text::lossy(&bytes);
            let s = s.trim();
            let num = |t: &str| {
                t.trim()
                    .parse::<f32>()
                    .map_err(|_| format!("invalid length '{s}'"))
            };
            if s == "full" {
                Ok(Len::Fraction(1.0))
            } else if s == "auto" {
                Ok(Len::Auto)
            } else if let Some(n) = s.strip_suffix("px") {
                Ok(Len::Px(num(n)?))
            } else if let Some(n) = s.strip_suffix("rem") {
                Ok(Len::Rems(num(n)?))
            } else if let Some(n) = s.strip_suffix('%') {
                Ok(Len::Fraction(num(n)? / 100.0))
            } else {
                Err(format!(
                    "invalid length '{s}' (use a number, \"12px\", \"1rem\", \"50%\", \"full\" or \"auto\")"
                ))
            }
        }
        other => Err(format!("expected a length, got {}", other.type_name())),
    }
}

/// A color: `0xRRGGBB`, `"#RRGGBB[AA]"`, or `"@name"`, one of the theme.
pub fn parse_color(lua: &Lua, value: &Value) -> Result<Color, String> {
    if let Value::String(s) = value
        && let Some(name) = s.as_bytes().strip_prefix(b"@")
    {
        return theme::lookup(lua, name);
    }
    parse_hex(value).map(Color::Fixed)
}

/// A color that isn't one of the theme. Returns 0xRRGGBBAA.
pub(crate) fn parse_hex(value: &Value) -> Result<u32, String> {
    match value {
        Value::Integer(n) if (0..=0xFF_FF_FF).contains(n) => Ok(((*n as u32) << 8) | 0xFF),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=16_777_215.0).contains(n) => {
            Ok(((*n as u32) << 8) | 0xFF)
        }
        Value::String(s) => {
            let bytes = s.as_bytes();
            let s = text::lossy(&bytes);
            let hex = s.strip_prefix('#').unwrap_or(&s);
            let n = u32::from_str_radix(hex, 16).map_err(|_| format!("invalid color '{s}'"))?;
            match hex.len() {
                6 => Ok((n << 8) | 0xFF),
                8 => Ok(n),
                _ => Err(format!(
                    "invalid color '{s}' (use \"#RRGGBB\" or \"#RRGGBBAA\")"
                )),
            }
        }
        other => Err(format!(
            "expected a color (0xRRGGBB, \"#RRGGBB[AA]\" or \"@name\"), got {}",
            other.type_name()
        )),
    }
}

fn err(msg: String) -> mlua::Error {
    mlua::Error::RuntimeError(msg)
}

/// The style keys, by kind, for `types/gpui.lua` (see `types_tests.rs`).
/// Read from the same tables [`KEYS`] uses, so a key added there shows
/// up here.
#[cfg(test)]
pub(crate) mod keys {
    use super::*;

    pub struct Keys {
        /// Zero-argument flags, including the scroll flags.
        pub flags: Vec<&'static str>,
        /// Length keys with the kind of length they accept.
        pub lengths: Vec<(&'static str, &'static str)>,
        pub colors: Vec<&'static str>,
        /// Number keys: `"number"`, `"integer"` or `"font_weight"`.
        pub numbers: Vec<(&'static str, &'static str)>,
        pub strings: Vec<&'static str>,
        /// `(key, allowed names)`.
        pub choices: Vec<(&'static str, &'static [&'static str])>,
        /// Every accepted gpui preset name (`p_4`, `m_neg_2`, `rounded_md`).
        pub presets: Vec<String>,
    }

    pub fn keys() -> Keys {
        Keys {
            flags: FLAGS.iter().chain(SCROLL_FLAGS).map(|f| f.0).collect(),
            lengths: LENGTHS
                .iter()
                .map(|(n, k, _)| {
                    let kind = match k {
                        LenKind::Any => "any",
                        LenKind::Definite => "definite",
                        LenKind::Absolute => "absolute",
                    };
                    (*n, kind)
                })
                .collect(),
            colors: COLORS.iter().map(|c| c.0).collect(),
            numbers: NUMBERS
                .iter()
                .map(|(n, k, _)| {
                    let kind = match k {
                        NumKind::Float(..) => "number",
                        NumKind::Int(..) => "integer",
                        NumKind::FontWeight => "font_weight",
                    };
                    (*n, kind)
                })
                .collect(),
            strings: STRINGS.iter().map(|s| s.0).collect(),
            choices: CHOICES.iter().map(|c| (c.0, c.2)).collect(),
            presets: presets().map(|(name, ..)| name).collect(),
        }
    }
}
