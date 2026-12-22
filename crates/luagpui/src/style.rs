//! Lua `style = { ... }` tables → gpui `Styled` method calls.
//!
//! Every key is named after the gpui `Styled` method it calls, so gpui's docs
//! apply directly:
//!
//! * flag keys (`flex = true`, `justify_center = true`) call the zero-argument
//!   method of the same name (`.flex()`, `.justify_center()`);
//! * length keys (`p = 4`, `w = "200px"`, `size = "full"`) call the method that
//!   takes a length (`.p(..)`, `.w(..)`, `.size(..)`);
//! * color keys (`bg = 0x1e1e2e`, `text_color = "#ffffff"`) call the method
//!   that takes a color.
//!
//! Lengths: a number is gpui's spacing scale, i.e. `p = 4` is the same as
//! `.p_4()` (n × 0.25rem). Strings carry a unit: `"12px"`, `"1.5rem"`, `"50%"`,
//! `"full"` (= 100%), `"auto"`.
//!
//! Colors: `0xRRGGBB` integers, or `"#RRGGBB"` / `"#RRGGBBAA"` strings.

use gpui::{AbsoluteLength, DefiniteLength, Div, Hsla, Length, Styled, px, relative, rems, rgba};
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
    fn definite(self) -> Option<DefiniteLength> {
        Some(match self {
            Len::Units(n) => rems(n * 0.25).into(),
            Len::Px(n) => px(n).into(),
            Len::Rems(n) => rems(n).into(),
            Len::Fraction(f) => relative(f),
            Len::Auto => return None,
        })
    }

    fn length(self) -> Length {
        match self {
            Len::Auto => Length::Auto,
            other => other
                .definite()
                .map(Length::Definite)
                .unwrap_or(Length::Auto),
        }
    }

    fn absolute(self) -> Option<AbsoluteLength> {
        Some(match self {
            Len::Units(n) => rems(n * 0.25).into(),
            Len::Px(n) => px(n).into(),
            Len::Rems(n) => rems(n).into(),
            Len::Fraction(_) | Len::Auto => return None,
        })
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

/// One style operation, applied in the order the keys are listed in
/// [`StyleOp`]s (keys are sorted by name for determinism).
#[derive(Debug, Clone, PartialEq)]
pub enum StyleOp {
    Flag(&'static str),
    Length(&'static str, Len),
    /// Color as 0xRRGGBBAA.
    Color(&'static str, u32),
}

type FlagFn = fn(Div) -> Div;
type LenFn = fn(Div, Len) -> Div;
type ColorFn = fn(Div, Hsla) -> Div;

macro_rules! flags {
    ($($name:ident),* $(,)?) => {
        &[$((stringify!($name), (|d: Div| d.$name()) as FlagFn)),*]
    };
}

/// Zero-argument `Styled` methods exposed as `key = true`.
static FLAGS: &[(&str, FlagFn)] = flags![
    // display / flex
    flex,
    flex_col,
    flex_row,
    flex_col_reverse,
    flex_row_reverse,
    flex_wrap,
    flex_nowrap,
    flex_1,
    flex_auto,
    flex_initial,
    flex_none,
    flex_grow_0,
    flex_grow_1,
    flex_shrink_0,
    block,
    grid,
    hidden,
    items_start,
    items_center,
    items_end,
    items_baseline,
    justify_start,
    justify_center,
    justify_end,
    justify_between,
    justify_around,
    content_start,
    content_center,
    content_end,
    content_between,
    content_around,
    // sizing
    size_full,
    w_full,
    h_full,
    // position / overflow / visibility
    relative,
    absolute,
    overflow_hidden,
    visible,
    invisible,
    // cursor
    cursor_default,
    cursor_pointer,
    cursor_text,
    // borders, radii, shadows
    border_1,
    border_2,
    border_4,
    border_dashed,
    rounded_none,
    rounded_sm,
    rounded_md,
    rounded_lg,
    rounded_xl,
    rounded_full,
    shadow_none,
    shadow_sm,
    shadow_md,
    shadow_lg,
    shadow_xl,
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
    underline,
    line_through,
    truncate,
];

/// `Styled` methods taking a length, exposed as `key = <length>`.
static LENGTHS: &[(&str, LenKind, LenFn)] = &[
    ("w", LenKind::Any, |d, l| d.w(l.length())),
    ("h", LenKind::Any, |d, l| d.h(l.length())),
    ("size", LenKind::Any, |d, l| d.size(l.length())),
    ("min_w", LenKind::Any, |d, l| d.min_w(l.length())),
    ("min_h", LenKind::Any, |d, l| d.min_h(l.length())),
    ("max_w", LenKind::Any, |d, l| d.max_w(l.length())),
    ("max_h", LenKind::Any, |d, l| d.max_h(l.length())),
    ("m", LenKind::Any, |d, l| d.m(l.length())),
    ("mx", LenKind::Any, |d, l| d.mx(l.length())),
    ("my", LenKind::Any, |d, l| d.my(l.length())),
    ("mt", LenKind::Any, |d, l| d.mt(l.length())),
    ("mb", LenKind::Any, |d, l| d.mb(l.length())),
    ("ml", LenKind::Any, |d, l| d.ml(l.length())),
    ("mr", LenKind::Any, |d, l| d.mr(l.length())),
    ("p", LenKind::Definite, |d, l| d.p(l.definite().unwrap())),
    ("px", LenKind::Definite, |d, l| d.px(l.definite().unwrap())),
    ("py", LenKind::Definite, |d, l| d.py(l.definite().unwrap())),
    ("pt", LenKind::Definite, |d, l| d.pt(l.definite().unwrap())),
    ("pb", LenKind::Definite, |d, l| d.pb(l.definite().unwrap())),
    ("pl", LenKind::Definite, |d, l| d.pl(l.definite().unwrap())),
    ("pr", LenKind::Definite, |d, l| d.pr(l.definite().unwrap())),
    ("gap", LenKind::Definite, |d, l| {
        d.gap(l.definite().unwrap())
    }),
    ("gap_x", LenKind::Definite, |d, l| {
        d.gap_x(l.definite().unwrap())
    }),
    ("gap_y", LenKind::Definite, |d, l| {
        d.gap_y(l.definite().unwrap())
    }),
    ("rounded", LenKind::Absolute, |d, l| {
        d.rounded(l.absolute().unwrap())
    }),
    ("text_size", LenKind::Absolute, |d, l| {
        d.text_size(l.absolute().unwrap())
    }),
];

/// `Styled` methods taking a color, exposed as `key = <color>`.
static COLORS: &[(&str, ColorFn)] = &[
    ("bg", |d, c| d.bg(c)),
    ("text_color", |d, c| d.text_color(c)),
    ("border_color", |d, c| d.border_color(c)),
];

/// Parses a Lua style table into a list of ops, validating every key and value
/// so mistakes are reported where the element is built, not at render time.
pub fn parse_style(table: &Table) -> mlua::Result<Vec<StyleOp>> {
    let mut ops = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            return Err(err(format!(
                "style keys must be strings, got {}",
                key.type_name()
            )));
        };
        let key = key.to_str()?;
        let key: &str = &key;
        if let Some((name, _)) = FLAGS.iter().find(|(n, _)| *n == key) {
            match value {
                Value::Boolean(true) => ops.push(StyleOp::Flag(name)),
                Value::Boolean(false) | Value::Nil => {}
                other => {
                    return Err(err(format!(
                        "style.{key} is a flag and must be true or false, got {}",
                        other.type_name()
                    )));
                }
            }
        } else if let Some((name, kind, _)) = LENGTHS.iter().find(|(n, _, _)| *n == key) {
            let len = parse_len(&value).map_err(|m| err(format!("style.{key}: {m}")))?;
            let ok = match kind {
                LenKind::Any => true,
                LenKind::Definite => len != Len::Auto,
                LenKind::Absolute => !matches!(len, Len::Auto | Len::Fraction(_)),
            };
            if !ok {
                return Err(err(format!("style.{key} does not accept {value:?}")));
            }
            ops.push(StyleOp::Length(name, len));
        } else if let Some((name, _)) = COLORS.iter().find(|(n, _)| *n == key) {
            let color = parse_color(&value).map_err(|m| err(format!("style.{key}: {m}")))?;
            ops.push(StyleOp::Color(name, color));
        } else {
            return Err(err(format!("unknown style key '{key}'")));
        }
    }
    // Lua table iteration order is unspecified; sort for deterministic output.
    // Flags first so e.g. `size_full` can be overridden by an explicit `w`.
    ops.sort_by_key(|op| match op {
        StyleOp::Flag(n) => (0, *n),
        StyleOp::Length(n, _) => (1, *n),
        StyleOp::Color(n, _) => (2, *n),
    });
    Ok(ops)
}

/// Applies parsed ops to a gpui `Div`.
pub fn apply(mut div: Div, ops: &[StyleOp]) -> Div {
    for op in ops {
        div = match op {
            StyleOp::Flag(name) => FLAGS.iter().find(|(n, _)| n == name).unwrap().1(div),
            StyleOp::Length(name, len) => {
                LENGTHS.iter().find(|(n, _, _)| n == name).unwrap().2(div, *len)
            }
            StyleOp::Color(name, c) => {
                COLORS.iter().find(|(n, _)| n == name).unwrap().1(div, rgba(*c).into())
            }
        };
    }
    div
}

pub fn parse_len(value: &Value) -> Result<Len, String> {
    match value {
        Value::Integer(n) => Ok(Len::Units(*n as f32)),
        Value::Number(n) => Ok(Len::Units(*n as f32)),
        Value::String(s) => {
            let s = s.to_str().map_err(|e| e.to_string())?;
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
            let s = s.to_str().map_err(|e| e.to_string())?;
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
