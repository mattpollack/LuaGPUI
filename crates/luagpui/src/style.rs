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
//! Colors: `0xRRGGBB` integers, or `"#RRGGBB"` / `"#RRGGBBAA"` strings.
//!
//! All setters operate on gpui's `StyleRefinement` (which is itself `Styled`),
//! so the same tables serve `div`, `img`, `svg` and the nested styles.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    AbsoluteLength, DefiniteLength, FontWeight, Hsla, Length, Overflow, SharedString,
    StyleRefinement, Styled, px, relative, rems, rgba,
};
use mlua::{Table, Value};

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

    fn length(self) -> Length {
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

/// One parsed style operation. Ops are applied in a fixed order (see
/// [`parse_style`]), not in Lua table order, which is unspecified.
#[derive(Debug, Clone, PartialEq)]
pub enum StyleOp {
    Flag(&'static str),
    Length(&'static str, Len),
    /// Color as 0xRRGGBBAA.
    Color(&'static str, u32),
    Number(&'static str, f32),
    String(&'static str, SharedString),
    /// `hover = { ... }`.
    Hover(Vec<StyleOp>),
    /// `active = { ... }`.
    Active(Vec<StyleOp>),
    /// `focus = { ... }`. Only applies to focusable elements.
    Focus(Vec<StyleOp>),
}

type S = StyleRefinement;
type FlagFn = fn(S) -> S;
type LenFn = fn(S, Len) -> S;
type ColorFn = fn(S, Hsla) -> S;
type NumFn = fn(S, f32) -> S;
type StrFn = fn(S, SharedString) -> S;

macro_rules! flags {
    ($($name:ident),* $(,)?) => {
        &[$((stringify!($name), (|s: S| s.$name()) as FlagFn)),*]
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
/// id automatically (see [`needs_id`]).
static SCROLL_FLAGS: &[(&str, FlagFn)] = &[
    ("overflow_scroll", |mut s| {
        s.overflow.x = Some(Overflow::Scroll);
        s.overflow.y = Some(Overflow::Scroll);
        s
    }),
    ("overflow_x_scroll", |mut s| {
        s.overflow.x = Some(Overflow::Scroll);
        s
    }),
    ("overflow_y_scroll", |mut s| {
        s.overflow.y = Some(Overflow::Scroll);
        s
    }),
];

macro_rules! lengths {
    ($($kind:ident: $($name:ident),*;)*) => {
        &[$($((
            stringify!($name),
            LenKind::$kind,
            (|s: S, l: Len| s.$name(lengths!(@conv $kind l))) as LenFn,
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

/// Decodes a gpui preset method name (`p_4`, `m_neg_2`, `w_1_2`, `mx_auto`,
/// `rounded_tl_md`, `border_t_2`) into the value method it presets and the
/// length it passes. Only names gpui actually generates are accepted.
fn decode_preset(key: &str) -> Option<(&'static str, Len)> {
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
    for (prefixes, suffixes, negatable) in families {
        for prefix in prefixes {
            let Some(rest) = key.strip_prefix(prefix).and_then(|r| r.strip_prefix('_')) else {
                continue;
            };
            let (negative, rest) = match rest.strip_prefix("neg_") {
                Some(r) if negatable => (true, r),
                _ => (false, rest),
            };
            let Some((_, len)) = suffixes.iter().find(|(s, _)| *s == rest) else {
                continue;
            };
            let (name, kind, _) = LENGTHS.iter().find(|(n, _, _)| n == prefix)?;
            // gpui has no `p_auto` or `m_neg_auto`.
            if !kind.accepts(*len) || (negative && *len == Len::Auto) {
                continue;
            }
            return Some((name, if negative { len.negate() } else { *len }));
        }
    }
    None
}

/// Parses a Lua style table into a list of ops, validating every key and value
/// so mistakes are reported where the element is built, not at render time.
pub fn parse_style(table: &Table) -> mlua::Result<Vec<StyleOp>> {
    parse_style_in(table, "style")
}

fn parse_style_in(table: &Table, path: &str) -> mlua::Result<Vec<StyleOp>> {
    let nested = path != "style";
    let mut ops = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            return Err(err(format!(
                "{path} keys must be strings, got {}",
                key.type_name()
            )));
        };
        let key = key.to_string_lossy();
        if let Some(op) = parse_entry(&key, value, path, nested)? {
            ops.push(op);
        }
    }
    // Lua table iteration order is unspecified, so apply in a fixed order:
    // flags, then lengths from general to specific (table order), then the
    // rest. The Debug form breaks ties (e.g. `p_4` and `p` both set `p`).
    // Ties are rare and formatting is slow, so only they are formatted.
    let mut ranked: Vec<_> = ops.into_iter().map(|op| (rank(&op), op)).collect();
    ranked.sort_by(|(a, x), (b, y)| {
        a.cmp(b)
            .then_with(|| format!("{x:?}").cmp(&format!("{y:?}")))
    });
    Ok(ranked.into_iter().map(|(_, op)| op).collect())
}

fn rank(op: &StyleOp) -> (u8, usize) {
    fn pos<T>(table: &[(&str, T)], n: &str) -> usize {
        table.iter().position(|e| e.0 == n).unwrap_or(usize::MAX)
    }
    fn pos3<T, U>(table: &[(&str, T, U)], n: &str) -> usize {
        table.iter().position(|e| e.0 == n).unwrap_or(usize::MAX)
    }
    match op {
        StyleOp::Flag(n) => (
            0,
            pos(FLAGS, n).min(pos(SCROLL_FLAGS, n).saturating_add(FLAGS.len())),
        ),
        StyleOp::Length(n, _) => (1, pos3(LENGTHS, n)),
        StyleOp::Color(n, _) => (2, pos(COLORS, n)),
        StyleOp::Number(n, _) => (3, pos3(NUMBERS, n)),
        StyleOp::String(n, _) => (4, pos(STRINGS, n)),
        StyleOp::Hover(_) => (5, 0),
        StyleOp::Active(_) => (5, 1),
        StyleOp::Focus(_) => (5, 2),
    }
}

/// The op of a flag or preset key, `None` for any other key. Searching the
/// tables is slow and render functions use the same few keys every frame, so
/// the results are remembered. (Unknown keys are errors, so there are few.)
fn flag_op(key: &str) -> Option<StyleOp> {
    thread_local! {
        static KNOWN: RefCell<HashMap<String, Option<StyleOp>>> = RefCell::default();
    }
    if let Some(op) = KNOWN.with_borrow(|known| known.get(key).cloned()) {
        return op;
    }
    let op = FLAGS
        .iter()
        .chain(SCROLL_FLAGS)
        .find(|(n, _)| *n == key)
        .map(|(n, _)| StyleOp::Flag(n))
        .or_else(|| decode_preset(key).map(|(n, l)| StyleOp::Length(n, l)));
    KNOWN.with_borrow_mut(|known| known.insert(key.to_string(), op.clone()));
    op
}

fn parse_entry(key: &str, value: Value, path: &str, nested: bool) -> mlua::Result<Option<StyleOp>> {
    let name = |key: &str| format!("{path}.{key}");
    if matches!(key, "hover" | "active" | "focus") {
        if nested {
            return Err(err(format!("{} is not allowed inside {path}", name(key))));
        }
        return match value {
            Value::Nil | Value::Boolean(false) => Ok(None),
            Value::Table(t) => {
                let inner = parse_style_in(&t, &name(key))?;
                Ok(Some(match key {
                    "hover" => StyleOp::Hover(inner),
                    "active" => StyleOp::Active(inner),
                    _ => StyleOp::Focus(inner),
                }))
            }
            other => Err(err(format!(
                "{} must be a style table, got {}",
                name(key),
                other.type_name()
            ))),
        };
    }

    if let Some(op) = flag_op(key) {
        return match value {
            Value::Boolean(true) => Ok(Some(op)),
            Value::Boolean(false) | Value::Nil => Ok(None),
            other => Err(err(format!(
                "{} is a flag and must be true or false, got {}",
                name(key),
                other.type_name()
            ))),
        };
    }
    if let Some((n, kind, _)) = LENGTHS.iter().find(|(n, _, _)| *n == key) {
        let len = parse_len(&value).map_err(|m| err(format!("{}: {m}", name(key))))?;
        if !kind.accepts(len) {
            let what = match kind {
                LenKind::Absolute => "px or rem lengths",
                _ => "\"auto\"",
            };
            return Err(err(match kind {
                LenKind::Absolute => format!("{} only accepts {what}", name(key)),
                _ => format!("{} does not accept {what}", name(key)),
            }));
        }
        return Ok(Some(StyleOp::Length(n, len)));
    }
    if let Some((n, _)) = COLORS.iter().find(|(n, _)| *n == key) {
        let color = parse_color(&value).map_err(|m| err(format!("{}: {m}", name(key))))?;
        return Ok(Some(StyleOp::Color(n, color)));
    }
    if let Some((n, kind, _)) = NUMBERS.iter().find(|(n, _, _)| *n == key) {
        let num = parse_number(&value, *kind).map_err(|m| err(format!("{}: {m}", name(key))))?;
        return Ok(Some(StyleOp::Number(n, num)));
    }
    if let Some((n, _)) = STRINGS.iter().find(|(n, _)| *n == key) {
        return match value {
            Value::String(s) => Ok(Some(StyleOp::String(n, s.to_string_lossy().into()))),
            other => Err(err(format!(
                "{} must be a string, got {}",
                name(key),
                other.type_name()
            ))),
        };
    }
    if let Some((_, prefix, allowed)) = CHOICES.iter().find(|(n, _, _)| *n == key) {
        let choice = match &value {
            Value::String(s) => s.to_string_lossy(),
            other => {
                return Err(err(format!(
                    "{} must be a string, got {}",
                    name(key),
                    other.type_name()
                )));
            }
        };
        if !allowed.contains(&choice.as_str()) {
            return Err(err(format!(
                "{}: unknown value '{choice}' (expected one of: {})",
                name(key),
                allowed.join(", ")
            )));
        }
        let flag = format!("{prefix}{choice}");
        let (n, _) = FLAGS
            .iter()
            .find(|(n, _)| *n == flag)
            .ok_or_else(|| err(format!("{}: unsupported value '{choice}'", name(key))))?;
        return Ok(Some(StyleOp::Flag(n)));
    }
    Err(err(format!("unknown {path} key '{key}'")))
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
            let s = s.to_string_lossy();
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

/// Whether gpui needs the element to have an id for these ops to work
/// (scrolling keeps its offset in per-id element state; `active` is a
/// stateful-element method).
pub fn needs_id(ops: &[StyleOp]) -> bool {
    ops.iter().any(|op| match op {
        StyleOp::Flag(n) => SCROLL_FLAGS.iter().any(|(m, _)| m == n),
        StyleOp::Active(_) => true,
        _ => false,
    })
}

/// Whether the ops make the element scroll.
pub fn scrolls(ops: &[StyleOp]) -> bool {
    ops.iter().any(|op| match op {
        StyleOp::Flag(n) => SCROLL_FLAGS.iter().any(|(m, _)| m == n),
        _ => false,
    })
}

/// The `hover` sub-style, if any.
pub fn hover_ops(ops: &[StyleOp]) -> Option<&[StyleOp]> {
    ops.iter().find_map(|op| match op {
        StyleOp::Hover(inner) => Some(inner.as_slice()),
        _ => None,
    })
}

/// The `active` sub-style, if any.
pub fn active_ops(ops: &[StyleOp]) -> Option<&[StyleOp]> {
    ops.iter().find_map(|op| match op {
        StyleOp::Active(inner) => Some(inner.as_slice()),
        _ => None,
    })
}

/// The `focus` sub-style, if any.
pub fn focus_ops(ops: &[StyleOp]) -> Option<&[StyleOp]> {
    ops.iter().find_map(|op| match op {
        StyleOp::Focus(inner) => Some(inner.as_slice()),
        _ => None,
    })
}

/// Applies parsed ops to any gpui `Styled` element (its base style). `hover`,
/// `active` and `focus` ops are skipped: the caller applies them with
/// [`refine`] inside gpui's `.hover(..)` / `.active(..)` / `.focus(..)`.
pub fn apply<E: Styled>(mut el: E, ops: &[StyleOp]) -> E {
    let base = std::mem::take(el.style());
    *el.style() = refine(base, ops);
    el
}

/// Applies parsed ops to a `StyleRefinement`.
pub fn refine(mut s: StyleRefinement, ops: &[StyleOp]) -> StyleRefinement {
    for op in ops {
        s = match op {
            StyleOp::Flag(name) => {
                match FLAGS.iter().chain(SCROLL_FLAGS).find(|(n, _)| n == name) {
                    Some((_, f)) => f(s),
                    None => s,
                }
            }
            StyleOp::Length(name, len) => match LENGTHS.iter().find(|(n, _, _)| n == name) {
                Some((_, _, f)) => f(s, *len),
                None => s,
            },
            StyleOp::Color(name, c) => match COLORS.iter().find(|(n, _)| n == name) {
                Some((_, f)) => f(s, rgba(*c).into()),
                None => s,
            },
            StyleOp::Number(name, v) => match NUMBERS.iter().find(|(n, _, _)| n == name) {
                Some((_, _, f)) => f(s, *v),
                None => s,
            },
            StyleOp::String(name, v) => match STRINGS.iter().find(|(n, _)| n == name) {
                Some((_, f)) => f(s, v.clone()),
                None => s,
            },
            StyleOp::Hover(_) | StyleOp::Active(_) | StyleOp::Focus(_) => s,
        };
    }
    s
}

pub fn parse_len(value: &Value) -> Result<Len, String> {
    match value {
        Value::Integer(n) => Ok(Len::Units(*n as f32)),
        Value::Number(n) => Ok(Len::Units(*n as f32)),
        Value::String(s) => {
            let s = s.to_string_lossy();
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

/// Returns 0xRRGGBBAA.
pub fn parse_color(value: &Value) -> Result<u32, String> {
    match value {
        Value::Integer(n) if (0..=0xFF_FF_FF).contains(n) => Ok(((*n as u32) << 8) | 0xFF),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=16_777_215.0).contains(n) => {
            Ok(((*n as u32) << 8) | 0xFF)
        }
        Value::String(s) => {
            let s = s.to_string_lossy();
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
            "expected a color (0xRRGGBB or \"#RRGGBB[AA]\"), got {}",
            other.type_name()
        )),
    }
}

fn err(msg: String) -> mlua::Error {
    mlua::Error::RuntimeError(msg)
}

/// The style keys, by kind, for `types/gpui.lua` (see `types_tests.rs`).
/// Read from the same tables `parse_style` uses, so a key added there shows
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
        let mut presets = Vec::new();
        type Family<'a> = (&'a [&'a str], &'a [(&'a str, Len)]);
        let families: [Family; 3] = [
            (BOX_PREFIXES, BOX_SUFFIXES),
            (CORNER_PREFIXES, CORNER_SUFFIXES),
            (BORDER_PREFIXES, BORDER_SUFFIXES),
        ];
        for (prefixes, suffixes) in families {
            for prefix in prefixes {
                for (suffix, _) in suffixes {
                    for name in [
                        format!("{prefix}_{suffix}"),
                        format!("{prefix}_neg_{suffix}"),
                    ] {
                        if decode_preset(&name).is_some() {
                            presets.push(name);
                        }
                    }
                }
            }
        }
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
            presets,
        }
    }
}
