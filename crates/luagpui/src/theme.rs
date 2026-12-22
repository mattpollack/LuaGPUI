//! `gpui.theme`: light and dark, and colors with names.
//!
//! ```text
//! gpui.theme.set_appearance(mode)     "light", "dark" or "system" (the default)
//! gpui.theme.get_appearance()         -> what is shown, the mode
//! gpui.theme.set_colors(colors)       changes or adds colors of the default theme
//! gpui.theme.define(name, spec)       a named theme: { light = colors, dark = colors }
//! gpui.theme.use(name), current(), list()
//! gpui.theme.get_color(name), get_colors()    what is shown now, as "#rrggbb"
//! ```
//!
//! Wherever Lua gives a color, `"@accent"` names one of the theme. Neovim's
//! treesitter groups look like that, and no hex color does (`"facade"` is one).
//!
//! * A name is looked up where the element or style is made, so an unknown one is
//!   an error at that line, and kept as a [`Color::Theme`]. **The value is looked
//!   up when a view is converted to gpui elements**, in the [`Palette`] of that
//!   moment. So an element or a style that Lua keeps never has an old color.
//! * What is remembered with a color in it is remembered per palette: see
//!   `Prepared` in [`crate::style`], and [`Palette::version`].
//! * A change makes a new palette at once, so Lua reads the new colors right away.
//!   Then it queues [`announce`], which fires `ThemeChanged` and re-renders every
//!   view, cached components included: gpui can't know that they changed, and their
//!   `render` may have read a color or the appearance.
//! * The system's appearance comes from the first [`Runtime::read_system`], and
//!   then from the windows ([`follow`]).

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, HighlightStyle, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, TextStyleRefinement, Window,
    WindowAppearance, fill, rgba,
};
use mlua::{Lua, LuaString, Table, Value};

use crate::api::{located, push, shared};
use crate::autocmd::THEME_CHANGED;
use crate::element::rt_err;
use crate::runtime::{Command, Runtime, report_error};
use crate::style::parse_hex;
use crate::text;

/// The name of the theme that the others are built on.
const DEFAULT: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Appearance {
    #[default]
    Light,
    Dark,
}

impl Appearance {
    fn name(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

impl From<WindowAppearance> for Appearance {
    fn from(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
        }
    }
}

macro_rules! builtin {
    ($($id:ident $name:literal $light:literal $dark:literal;)*) => {
        /// The built-in colors. The numbers are their [`ColorId`]s.
        #[derive(Clone, Copy)]
        #[allow(dead_code)] // most of them are only used from Lua
        pub(crate) enum Builtin { $($id),* }

        /// Name, light and dark value (0xRRGGBBAA) of each [`Builtin`].
        pub(crate) const BUILTIN: &[(&str, [u32; 2])] = &[$(($name, [$light, $dark])),*];
    };
}

// `theme_tests.rs` checks the contrast. What goes on what is in README.md.
builtin! {
    Background "background" 0xeff1f5ff 0x181825ff;
    Surface "surface" 0xffffffff 0x1e1e2eff;
    Border "border" 0xc4cad8ff 0x45475aff;
    Text "text" 0x2e3047ff 0xcdd6f4ff;
    Muted "muted" 0x565a73ff 0xaab1ccff;
    Hover "hover" 0xe4e8f0ff 0x313244ff;
    Selected "selected" 0xcfdcfaff 0x3b4261ff;
    Control "control" 0xe4e8f0ff 0x313244ff;
    ControlHover "control_hover" 0xd8dde8ff 0x45475aff;
    ControlActive "control_active" 0xc8cfddff 0x585b70ff;
    ControlBorder "control_border" 0x72778fff 0x9399b2ff;
    Accent "accent" 0x1d57d8ff 0x89b4faff;
    AccentHover "accent_hover" 0x1747b3ff 0xb4befeff;
    OnAccent "on_accent" 0xffffffff 0x11111bff;
    Focus "focus" 0x1d57d8ff 0x89b4faff;
    TextSelection "text_selection" 0x3b82f666 0x3b82f666;
    Error "error" 0xb8143aff 0xf38ba8ff;
    ErrorHover "error_hover" 0x961030ff 0xf7a8bdff;
    ErrorSurface "error_surface" 0xfde8ecff 0x2b0d0dff;
    Warning "warning" 0x7d4a00ff 0xf9e2afff;
    Success "success" 0x226b1aff 0xa6e3a1ff;
    Backdrop "backdrop" 0x0000004d 0x00000080;
}

/// Shown for a color that is no longer there. That takes a file that defined it
/// and then failed to reload, and an element it had already stored somewhere.
const MISSING: u32 = 0xff00ffff;

/// The number of a color name. Names keep theirs as long as the Lua state lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColorId(u32);

/// A color as Lua gave it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// 0xRRGGBBAA.
    Fixed(u32),
    Theme(ColorId),
}

impl Color {
    pub(crate) fn resolve(self, palette: &Palette) -> Hsla {
        match self {
            Color::Fixed(color) => rgba(color).into(),
            Color::Theme(id) => palette.color(id),
        }
    }
}

/// The colors shown now.
#[derive(Debug, Default)]
pub struct Palette {
    /// Different for each palette in the process, except the empty one.
    pub(crate) version: u64,
    appearance: Appearance,
    theme: String,
    /// By [`ColorId`], as 0xRRGGBBAA and as gpui wants them.
    colors: Vec<(u32, Hsla)>,
}

impl Palette {
    fn new(appearance: Appearance, theme: &str, colors: Vec<u32>) -> Self {
        static VERSIONS: AtomicU64 = AtomicU64::new(1);
        Self {
            version: VERSIONS.fetch_add(1, Ordering::Relaxed),
            appearance,
            theme: theme.to_string(),
            colors: colors.into_iter().map(|c| (c, rgba(c).into())).collect(),
        }
    }

    fn color(&self, id: ColorId) -> Hsla {
        match self.colors.get(id.0 as usize) {
            Some((_, color)) => *color,
            None => rgba(MISSING).into(),
        }
    }

    pub(crate) fn get(&self, color: Builtin) -> Hsla {
        self.color(ColorId(color as u32))
    }

    fn shows(&self, other: &Self) -> bool {
        let values = |p: &Self| p.colors.iter().map(|c| c.0).collect::<Vec<_>>();
        (self.appearance, &self.theme) == (other.appearance, &other.theme)
            && values(self) == values(other)
    }
}

/// The colors a theme sets (0xRRGGBBAA), by [`Appearance`].
type Colors = [HashMap<ColorId, u32>; 2];

/// Part of [`crate::runtime::Shared`].
#[derive(Clone)]
pub(crate) struct Theme {
    /// By [`ColorId`].
    names: Vec<String>,
    ids: HashMap<String, ColorId>,
    /// Has every color that is defined.
    default: Colors,
    named: BTreeMap<String, Colors>,
    current: String,
    /// What the app asked for; `None` follows the system.
    forced: Option<Appearance>,
    /// `None` until an `App` was there to ask.
    system: Option<Appearance>,
    palette: Rc<Palette>,
    /// [`announce`] is in the command queue.
    queued: bool,
}

impl Default for Theme {
    fn default() -> Self {
        let mut theme = Self {
            names: Vec::new(),
            ids: HashMap::new(),
            default: Colors::default(),
            named: BTreeMap::new(),
            current: DEFAULT.to_string(),
            forced: None,
            system: None,
            palette: Rc::default(),
            queued: false,
        };
        for (name, values) in BUILTIN {
            let id = theme.intern(name);
            theme.set_default(id, values.map(Some));
        }
        theme.palette = Rc::new(theme.make_palette());
        theme
    }
}

impl Theme {
    pub(crate) fn palette(&self) -> Rc<Palette> {
        self.palette.clone()
    }

    fn intern(&mut self, name: &str) -> ColorId {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let id = ColorId(self.names.len() as u32);
        self.names.push(name.to_string());
        self.ids.insert(name.to_string(), id);
        id
    }

    /// The color called `name`, if it is defined.
    fn find(&self, name: &str) -> Option<ColorId> {
        let id = *self.ids.get(name)?;
        self.default[0].contains_key(&id).then_some(id)
    }

    fn set_default(&mut self, id: ColorId, values: [Option<u32>; 2]) {
        for (colors, value) in self.default.iter_mut().zip(values) {
            if let Some(value) = value {
                colors.insert(id, value);
            }
        }
    }

    fn appearance(&self) -> Appearance {
        self.forced.or(self.system).unwrap_or_default()
    }

    fn make_palette(&self) -> Palette {
        let appearance = self.appearance();
        let i = appearance as usize;
        let named = self.named.get(&self.current);
        let colors = (0..self.names.len() as u32).map(|id| {
            let id = ColorId(id);
            let value = named.and_then(|colors| colors[i].get(&id));
            *value.or(self.default[i].get(&id)).unwrap_or(&MISSING)
        });
        Palette::new(appearance, &self.current, colors.collect())
    }

    /// Makes a new palette, if it differs. Returns whether to queue [`announce`].
    fn update(&mut self) -> bool {
        let palette = self.make_palette();
        if palette.shows(&self.palette) {
            return false;
        }
        self.palette = Rc::new(palette);
        !std::mem::replace(&mut self.queued, true)
    }
}

/// The current themes, for [`restore`].
pub(crate) fn snapshot(lua: &Lua) -> Theme {
    shared(lua).borrow().theme.clone()
}

/// Undoes every change since the [`snapshot`], after a file failed to reload.
/// What it queued is dropped, too.
pub(crate) fn restore(lua: &Lua, theme: Theme) {
    let shared = shared(lua);
    let current = &mut shared.borrow_mut().theme;
    let undone = std::mem::replace(current, theme);
    // Elements may still refer to the new names: don't give out their numbers.
    for name in &undone.names {
        current.intern(name);
    }
}

/// `"@name"` in place of a color. `name` comes without the `@`.
pub(crate) fn lookup(lua: &Lua, name: &[u8]) -> Result<Color, String> {
    let name = text::lossy(name);
    let id = shared(lua).borrow().theme.find(&name);
    id.map(Color::Theme).ok_or_else(|| {
        format!("unknown theme color '@{name}' (gpui.theme.set_colors defines new ones)")
    })
}

/// Changes the theme with `change`, and makes it show.
fn modify(lua: &Lua, change: impl FnOnce(&mut Theme) -> mlua::Result<()>) -> mlua::Result<()> {
    let shared = shared(lua);
    let mut shared = shared.borrow_mut();
    if shared.rendering.is_some() {
        return Err(rt_err("the theme can't be changed while rendering".into()));
    }
    change(&mut shared.theme)?;
    if shared.theme.update() {
        drop(shared);
        push_announce(lua);
    }
    Ok(())
}

fn push_announce(lua: &Lua) {
    if let Some(rt) = Runtime::from_lua(lua) {
        push(lua, Command::App(Box::new(move |cx| announce(&rt, cx))));
    }
}

/// Tells the app and the views that the theme changed.
fn announce(rt: &Runtime, cx: &mut App) {
    let palette = {
        let theme = &mut rt.shared.borrow_mut().theme;
        theme.queued = false;
        theme.palette()
    };
    let data = || -> mlua::Result<Table> {
        let data = rt.lua.create_table()?;
        data.set("appearance", palette.appearance.name())?;
        data.set("theme", &*palette.theme)?;
        Ok(data)
    };
    match data() {
        // Everything re-renders, whatever the callbacks return.
        Ok(data) => {
            rt.fire(THEME_CHANGED, &data);
        }
        Err(e) => report_error("ThemeChanged", &e),
    }
    rt.notify_everything(cx);
}

/// Takes over the system's appearance, unless the app forced one: then
/// neither gpui's `App` nor its windows know the system's.
pub(crate) fn system_changed(rt: &Runtime, appearance: WindowAppearance) {
    let changed = {
        let theme = &mut rt.shared.borrow_mut().theme;
        if theme.forced.is_some() && theme.system.is_some() {
            return;
        }
        theme.system = Some(appearance.into());
        theme.update()
    };
    if changed {
        push_announce(&rt.lua);
    }
}

/// Follows the system's appearance while `window` is open.
pub(crate) fn follow(rt: &Runtime, window: &Window) {
    let rt = rt.clone();
    let observer = window.observe_window_appearance(move |window, cx| {
        system_changed(&rt, window.appearance());
        rt.flush(cx);
    });
    observer.detach();
}

impl Runtime {
    /// Asks for the system's appearance, once: before the first Lua code runs, so
    /// that it finds the right one.
    pub(crate) fn read_system(&self, cx: &App) {
        let theme = &mut self.shared.borrow_mut().theme;
        if theme.system.is_none() {
            theme.system = Some(cx.window_appearance().into());
            // Nothing was shown yet, so nobody has to know.
            if theme.update() {
                theme.queued = false;
            }
        }
    }

    pub(crate) fn palette(&self) -> Rc<Palette> {
        self.shared.borrow().theme.palette()
    }
}

fn set_appearance(lua: &Lua, mode: &str) -> mlua::Result<()> {
    let forced = match mode {
        "light" => Some(Appearance::Light),
        "dark" => Some(Appearance::Dark),
        "system" => None,
        _ => {
            return Err(rt_err(format!(
                "set_appearance: unknown appearance '{mode}' (expected light, dark or system)"
            )));
        }
    };
    let mut same = false;
    modify(lua, |theme| {
        same = theme.forced == forced;
        theme.forced = forced;
        Ok(())
    })?;
    if same {
        return Ok(());
    }
    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    let command = move |cx: &mut App| {
        // The title bars, the file dialogs.
        cx.set_window_appearance(forced.map(|appearance| match appearance {
            Appearance::Light => WindowAppearance::Light,
            Appearance::Dark => WindowAppearance::Dark,
        }));
        if forced.is_none() {
            // It may have changed in the meantime.
            system_changed(&rt, cx.window_appearance());
        }
    };
    push(lua, Command::App(Box::new(command)));
    Ok(())
}

/// The value of a color in a theme: 0xRRGGBBAA.
fn parse_value(what: &str, name: &str, value: &Value) -> mlua::Result<u32> {
    if let Value::String(s) = value
        && s.as_bytes().starts_with(b"@")
    {
        return Err(rt_err(format!(
            "{what}: {name}: a color can't be the name of another one"
        )));
    }
    parse_hex(value).map_err(|m| rt_err(format!("{what}: {name}: {m}")))
}

fn color_name(what: &str, key: Value) -> mlua::Result<String> {
    let Value::String(name) = &key else {
        let got = key.type_name();
        return Err(rt_err(format!(
            "{what}: color names must be strings, got {got}"
        )));
    };
    let name = name.to_string_lossy();
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    if name.is_empty() || !name.chars().all(valid) {
        return Err(rt_err(format!(
            "{what}: invalid color name '{name}' (use letters, digits, _, - and .)"
        )));
    }
    Ok(name)
}

/// `set_colors({ accent = color, brand = { light = color, dark = color }, text = false })`.
fn set_colors(lua: &Lua, colors: Table) -> mlua::Result<()> {
    const WHAT: &str = "set_colors";
    // All of it is checked before anything changes.
    let mut parsed = Vec::new();
    for pair in colors.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let name = color_name(WHAT, key)?;
        let values = match value {
            Value::Boolean(false) => match BUILTIN.iter().find(|(n, _)| *n == name) {
                Some((_, values)) => values.map(Some),
                None => {
                    return Err(rt_err(format!(
                        "{WHAT}: {name}: false resets a built-in color, and this isn't one"
                    )));
                }
            },
            Value::Table(both) => {
                let mut values = [None; 2];
                for pair in both.pairs::<Value, Value>() {
                    let (key, value) = pair?;
                    let (i, key) = parse_appearance(&key)
                        .map_err(|got| rt_err(format!("{WHAT}: {name}: {got}")))?;
                    let path = format!("{name}.{key}");
                    values[i] = Some(parse_value(WHAT, &path, &value)?);
                }
                values
            }
            value => [Some(parse_value(WHAT, &name, &value)?); 2],
        };
        parsed.push((name, values));
    }
    modify(lua, |theme| {
        for (name, values) in &parsed {
            if theme.find(name).is_none() && values.contains(&None) {
                return Err(rt_err(format!(
                    "{WHAT}: {name}: a new color needs a value for light and for dark"
                )));
            }
        }
        for (name, values) in parsed {
            let id = theme.intern(&name);
            theme.set_default(id, values);
        }
        Ok(())
    })
}

/// The index and the name of the appearance that `key` stands for.
fn parse_appearance(key: &Value) -> Result<(usize, &'static str), String> {
    let name = text::coerce(key).unwrap_or_else(|| key.type_name().into());
    [Appearance::Light, Appearance::Dark]
        .into_iter()
        .find(|a| a.name() == name)
        .map(|a| (a as usize, a.name()))
        .ok_or_else(|| format!("unknown key '{name}' (expected light and dark)"))
}

/// `define("ocean", { light = colors, dark = colors })`.
fn define(lua: &Lua, name: String, spec: Table) -> mlua::Result<()> {
    if name == DEFAULT || name.is_empty() {
        return Err(rt_err(format!(
            "define: '{name}' can't be defined (gpui.theme.set_colors changes the default theme)"
        )));
    }
    let what = format!("define '{name}'");
    let mut parsed = [const { Vec::new() }; 2];
    for pair in spec.pairs::<Value, Value>() {
        let (key, colors) = pair?;
        let (i, key) =
            parse_appearance(&key).map_err(|message| rt_err(format!("{what}: {message}")))?;
        let Value::Table(colors) = colors else {
            let got = colors.type_name();
            return Err(rt_err(format!(
                "{what}: {key} must be a table of colors, got {got}"
            )));
        };
        for pair in colors.pairs::<Value, Value>() {
            let (color, value) = pair?;
            let color = color_name(&what, color)?;
            let value = parse_value(&what, &format!("{key}.{color}"), &value)?;
            parsed[i].push((color, value));
        }
    }
    modify(lua, |theme| {
        let mut colors = Colors::default();
        for (i, (color, value)) in parsed
            .iter()
            .enumerate()
            .flat_map(|(i, colors)| colors.iter().map(move |color| (i, color)))
        {
            let id = theme.find(color).ok_or_else(|| {
                rt_err(format!(
                    "{what}: unknown color '{color}' (add it to the default theme \
                     with gpui.theme.set_colors first)"
                ))
            })?;
            colors[i].insert(id, *value);
        }
        theme.named.insert(name, colors);
        Ok(())
    })
}

fn use_theme(lua: &Lua, name: String) -> mlua::Result<()> {
    modify(lua, |theme| {
        if name != DEFAULT && !theme.named.contains_key(&name) {
            return Err(rt_err(format!("use: unknown theme '{name}'")));
        }
        theme.current = name;
        Ok(())
    })
}

fn hex(color: u32) -> String {
    match color & 0xff {
        0xff => format!("#{:06x}", color >> 8),
        _ => format!("#{color:08x}"),
    }
}

fn get_color(lua: &Lua, name: LuaString) -> mlua::Result<String> {
    let bytes = name.as_bytes();
    let name = bytes.strip_prefix(b"@").unwrap_or(&bytes);
    match lookup(lua, name).map_err(rt_err)? {
        Color::Theme(id) => Ok(hex(shared(lua).borrow().theme.palette.colors
            [id.0 as usize]
            .0)),
        Color::Fixed(color) => Ok(hex(color)),
    }
}

fn get_colors(lua: &Lua) -> mlua::Result<Table> {
    let colors: Vec<(String, String)> = {
        let shared = shared(lua);
        let theme = &shared.borrow().theme;
        let names = theme.names.iter().zip(&theme.palette.colors);
        names
            .filter(|(name, _)| theme.find(name).is_some())
            .map(|(name, (value, _))| (name.clone(), hex(*value)))
            .collect()
    };
    lua.create_table_from(colors)
}

pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let theme = lua.create_table()?;
    theme.set(
        "set_appearance",
        lua.create_function(|lua, mode: LuaString| {
            set_appearance(lua, &mode.to_string_lossy()).map_err(|e| located(lua, e))
        })?,
    )?;
    theme.set(
        "get_appearance",
        lua.create_function(|lua, ()| {
            let shared = shared(lua);
            let theme = &shared.borrow().theme;
            let mode = theme.forced.map_or("system", Appearance::name);
            Ok((theme.appearance().name(), mode))
        })?,
    )?;
    theme.set(
        "set_colors",
        lua.create_function(|lua, colors| set_colors(lua, colors).map_err(|e| located(lua, e)))?,
    )?;
    theme.set(
        "get_color",
        lua.create_function(|lua, name| get_color(lua, name).map_err(|e| located(lua, e)))?,
    )?;
    theme.set(
        "get_colors",
        lua.create_function(|lua, ()| get_colors(lua))?,
    )?;
    theme.set(
        "define",
        lua.create_function(|lua, (name, spec): (LuaString, Table)| {
            define(lua, name.to_string_lossy(), spec).map_err(|e| located(lua, e))
        })?,
    )?;
    theme.set(
        "use",
        lua.create_function(|lua, name: LuaString| {
            use_theme(lua, name.to_string_lossy()).map_err(|e| located(lua, e))
        })?,
    )?;
    theme.set(
        "current",
        lua.create_function(|lua, ()| Ok(shared(lua).borrow().theme.current.clone()))?,
    )?;
    theme.set(
        "list",
        lua.create_function(|lua, ()| {
            let shared = shared(lua);
            let named: Vec<String> = shared.borrow().theme.named.keys().cloned().collect();
            Ok([vec![DEFAULT.to_string()], named].concat())
        })?,
    )?;
    gpui.set("theme", theme)
}

/// The colors of a text run that a theme color can be given for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Slot {
    Text,
    Background,
    Underline,
    Strikethrough,
}

/// A theme color in a text's highlights: the index of the highlight, and where in
/// it the color goes.
pub type ThemedRun = (usize, Slot, ColorId);

/// `highlights` with its theme colors filled in.
pub(crate) fn highlights(
    highlights: &[(Range<usize>, HighlightStyle)],
    themed: &[ThemedRun],
    palette: &Palette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut highlights = highlights.to_vec();
    for (i, slot, id) in themed {
        let color = Some(palette.color(*id));
        let style = &mut highlights[*i].1;
        match slot {
            Slot::Text => style.color = color,
            Slot::Background => style.background_color = color,
            Slot::Underline => style.underline.iter_mut().for_each(|u| u.color = color),
            Slot::Strikethrough => style.strikethrough.iter_mut().for_each(|s| s.color = color),
        }
    }
    highlights
}

/// Draws `content` with the theme's text color as the default, and if it is all of a
/// `window`, over the theme's background. Not a `div`, which would be a parent that
/// changes the layout of `content`.
pub(crate) fn base(content: AnyElement, palette: &Palette, window: bool) -> AnyElement {
    Base {
        content,
        text: TextStyleRefinement {
            color: Some(palette.get(Builtin::Text)),
            ..Default::default()
        },
        background: window.then(|| palette.get(Builtin::Background)),
    }
    .into_any_element()
}

struct Base {
    content: AnyElement,
    text: TextStyleRefinement,
    background: Option<Hsla>,
}

impl Element for Base {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        let content = &mut self.content;
        let layout = window.with_text_style(Some(self.text.clone()), |window| {
            content.request_layout(window, cx)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = &mut self.content;
        window.with_text_style(Some(self.text.clone()), |window| {
            content.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(background) = self.background {
            let bounds = Bounds::new(Point::default(), window.viewport_size());
            window.paint_quad(fill(bounds, background));
        }
        let content = &mut self.content;
        window.with_text_style(Some(self.text.clone()), |window| content.paint(window, cx));
    }
}
