//! `gpui.theme`: the built-in colors, appearances and themes, and that a change
//! reaches everything on screen, whatever was remembered of it.
//!
//! [`cached_tests::check`] compares each frame with one drawn from scratch. That
//! doesn't find a color that is remembered in a style or description, so the tests
//! also look for the colors themselves in the scene ([`colors`]).

use std::collections::BTreeSet;

use gpui::{Hsla, TestAppContext, VisualTestContext, WindowAppearance, rgba};

use crate::Host;
use crate::cached_tests::check;
use crate::element::{Content, Element};
use crate::host_tests::TempDir;
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::style::State;
use crate::theme::{BUILTIN, system_changed};
use crate::widget_tests::{activate, eval, exec, log, open};

const LIGHT: usize = 0;
const DARK: usize = 1;

fn builtin(name: &str, appearance: usize) -> u32 {
    let color = BUILTIN.iter().find(|(n, _)| *n == name);
    color.unwrap_or_else(|| panic!("no color {name}")).1[appearance]
}

/// 0xRRGGBBAA. The way through gpui's `Hsla` may round it: see [`rounded`].
fn hex(color: Hsla) -> u32 {
    color.to_rgb().into()
}

/// What [`hex`] makes of a color that Lua gave as `color`.
fn rounded(color: u32) -> u32 {
    hex(rgba(color).into())
}

/// The colors of all quads (with their borders) and underlines on screen.
fn colors(vcx: &mut VisualTestContext) -> BTreeSet<u32> {
    vcx.update(|window, _| {
        let quads = window.painted_quads().into_iter().flat_map(|q| {
            let border = q.border_widths.top.0 > 0.;
            let background = q.background.as_solid().filter(|c| c.a > 0.);
            [background, border.then_some(q.border_color)]
        });
        let underlines = window.painted_underlines().into_iter();
        quads
            .flatten()
            .chain(underlines.map(|u| u.color))
            .map(hex)
            .collect()
    })
}

#[track_caller]
fn assert_shown(vcx: &mut VisualTestContext, shown: &[u32], gone: &[u32]) {
    let colors = colors(vcx);
    for color in shown {
        assert!(
            colors.contains(&rounded(*color)),
            "#{color:08x} is missing: {colors:08x?}"
        );
    }
    for color in gone {
        assert!(
            !colors.contains(&rounded(*color)),
            "#{color:08x} is still there: {colors:08x?}"
        );
    }
}

/// The system switches between light and dark.
fn system(rt: &Runtime, vcx: &mut VisualTestContext, appearance: WindowAppearance) {
    vcx.update(|_, cx| {
        system_changed(rt, appearance);
        rt.flush(cx);
    });
    vcx.run_until_parked();
}

/// WCAG's relative luminance of an opaque color.
fn luminance(color: u32) -> f64 {
    let channel = |shift: u32| {
        let c = f64::from((color >> shift) & 0xff) / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(24) + 0.7152 * channel(16) + 0.0722 * channel(8)
}

fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `top` drawn over the opaque `bottom`.
fn over(top: u32, bottom: u32) -> u32 {
    let alpha = f64::from(top & 0xff) / 255.;
    let mix = |shift: u32| {
        let (t, b) = ((top >> shift) & 0xff, (bottom >> shift) & 0xff);
        ((f64::from(t) * alpha + f64::from(b) * (1. - alpha)).round() as u32) << shift
    };
    mix(24) | mix(16) | mix(8) | 0xff
}

/// The table "What goes on what" in README.md.
#[test]
fn the_builtin_colors_are_readable() {
    assert_eq!(contrast(0x000000ff, 0xffffffff).round(), 21.);
    let surfaces = ["background", "surface", "hover", "control"];
    let everywhere = [
        "background",
        "surface",
        "hover",
        "selected",
        "control",
        "control_hover",
        "control_active",
        "error_surface",
    ];
    let mut pairs: Vec<(&str, &str)> = everywhere.iter().map(|on| ("text", *on)).collect();
    pairs.extend(surfaces.iter().map(|on| ("muted", *on)));
    pairs.push(("muted", "selected"));
    for color in ["accent", "error", "warning", "success"] {
        pairs.extend(surfaces.iter().map(|on| (color, *on)));
        pairs.push(("on_accent", color));
    }
    pairs.push(("on_accent", "accent_hover"));
    pairs.push(("on_accent", "error_hover"));
    pairs.push(("error", "error_surface"));
    for appearance in [LIGHT, DARK] {
        for (text, on) in &pairs {
            let ratio = contrast(builtin(text, appearance), builtin(on, appearance));
            assert!(ratio >= 4.5, "{text} on {on} ({appearance}): {ratio:.2}");
        }
        // Outlines and shapes: 3 to 1. `surface` is the knob of a switch that is off.
        for on in surfaces.iter().chain(&["selected"]) {
            let ratio = contrast(
                builtin("control_border", appearance),
                builtin(on, appearance),
            );
            assert!(
                ratio >= 3.,
                "control_border on {on} ({appearance}): {ratio:.2}"
            );
        }
        for on in surfaces {
            let on_color = builtin(on, appearance);
            let ratio = contrast(builtin("focus", appearance), on_color);
            assert!(ratio >= 3., "focus on {on} ({appearance}): {ratio:.2}");
            let selected = over(builtin("text_selection", appearance), on_color);
            let ratio = contrast(builtin("text", appearance), selected);
            assert!(ratio >= 4.5, "selected on {on} ({appearance}): {ratio:.2}");
        }
        // A dialog stands out from the dimmed window more than from a plain one.
        let (surface, plain) = (
            builtin("surface", appearance),
            builtin("background", appearance),
        );
        let dimmed = over(builtin("backdrop", appearance), plain);
        let (before, after) = (contrast(surface, plain), contrast(surface, dimmed));
        assert!(
            after >= before + 0.1,
            "backdrop ({appearance}): {before:.2}, {after:.2}"
        );
    }
}

#[test]
fn the_appearance_follows_the_system_unless_forced() {
    take_reported();
    let (rt, mut vcx) = open(
        r#"
        function look() return table.concat({ gpui.theme.get_appearance() }, " ") end
        at_start = look()
        gpui.api.create_autocmd("ThemeChanged", { callback = function(ev)
          log(ev.event, ev.data.appearance, ev.data.theme, look())
        end })
        show(function() seen = look() return "x" end)
        "#,
    );
    // gpui's test platform is light.
    assert_eq!(eval::<String>(&rt, "return at_start"), "light system");
    assert!(log(&rt).is_empty());

    system(&rt, &mut vcx, WindowAppearance::VibrantDark);
    assert_eq!(log(&rt), ["ThemeChanged dark default dark system"]);
    assert_eq!(eval::<String>(&rt, "return seen"), "dark system");
    system(&rt, &mut vcx, WindowAppearance::Dark);
    assert!(log(&rt).is_empty(), "nothing changed");

    exec(&rt, &mut vcx, "gpui.theme.set_appearance('light')");
    assert_eq!(log(&rt), ["ThemeChanged light default light light"]);
    system(&rt, &mut vcx, WindowAppearance::Dark);
    assert_eq!(eval::<String>(&rt, "return look()"), "light light");
    // The test platform always says light, which corrects what was known before.
    exec(&rt, &mut vcx, "gpui.theme.set_appearance('system')");
    assert_eq!(eval::<String>(&rt, "return seen"), "light system");
    exec(&rt, &mut vcx, "gpui.theme.set_appearance('dark')");
    // Lua reads the new state at once, and one event speaks for a whole batch.
    exec(
        &rt,
        &mut vcx,
        r#"
        lines = {}
        gpui.theme.set_appearance("light") log(look())
        gpui.theme.set_colors({ accent = 0x123456 }) log(gpui.theme.get_color("accent"))
        gpui.theme.set_appearance("system")
        "#,
    );
    assert_eq!(
        log(&rt),
        [
            "light light",
            "#123456",
            "ThemeChanged light default light system"
        ]
    );
    assert_eq!(eval::<String>(&rt, "return seen"), "light system");
    assert!(take_reported().is_empty());
}

/// Every place that takes a color, in all the ways that something is remembered.
const EVERYWHERE: &str = r##"
    ui, FULL = gpui.ui, { cached = { w = "full", h = "20px" } }
    gpui.theme.set_colors({ mine = { light = 0x010203, dark = 0x040506 } })
    lua_renders = {}
    local function component(name, render)
      return gpui.component({ name = name, render = function(...)
        lua_renders[name] = (lua_renders[name] or 0) + 1
        return render(...)
      end })
    end
    prepared = gpui.style({ h = "4px", bg = "@accent", hover = { bg = "@hover" } })
    composed = gpui.style({ prepared, bg = "@success" })
    -- Built once, outside render.
    kept = ui.div({ style = { h = "4px", bg = "@warning" } })
    kept_text = ui.text({ "a", { "b", color = "@error", underline = true, background_color = "@mine" } })
    Plain = component("Plain", function() return ui.div({ style = { h = "4px", bg = "@control" } }) end)
    Cached = component("Cached", function()
      return ui.div({ style = { size_full = true, border_1 = true, border_color = "@border" } }, {
        ui.text("cached", { style = { underline = true, text_color = "@muted" } }) })
    end)
    Nested = component("Nested", function() return Cached({}, FULL) end)
    show(function()
      return ui.div({ style = { size_full = true } }, {
        ui.div({ style = { h = "4px" } }),   -- the mouse is at 0, 0
        ui.div({ style = prepared }), ui.div({ style = composed }), kept, kept_text,
        Plain(), Nested({}, FULL),
        ui.div({ style = { h = "4px", bg = "@control_hover" } }),   -- remembered by its contents
        ui.div({ style = { h = "4px", bg = 0x0a0b0c } }),
        ui.div({ style = { h = "4px", bg = gpui.theme.get_color("control_active") } }),
        ui.list({ id = "list", count = 3, item_height = "4px", style = { h = "12px" },
                  render_item = function(i) return ui.div({ style = { h = "4px", bg = "@selected" } }) end }),
        ui.div({ style = { underline = true } }, { "the default text" }),
      })
    end)
"##;

#[test]
fn a_change_reaches_everything_on_screen() {
    take_reported();
    let (rt, mut vcx) = open(EVERYWHERE);
    // Long enough for every style to be remembered.
    for _ in 0..12 {
        exec(&rt, &mut vcx, "gpui.api.notify(win)");
    }
    check(&mut vcx);
    let names = [
        "background",
        "accent",
        "success",
        "warning",
        "error",
        "control",
        "border",
        "muted",
        "control_hover",
        "control_active",
        "selected",
        "text",
    ];
    let all = |appearance, mine| {
        let mut all: Vec<u32> = names.iter().map(|n| builtin(n, appearance)).collect();
        all.push(mine);
        all
    };
    let (light, dark) = (all(LIGHT, 0x010203ff), all(DARK, 0x040506ff));
    let fixed = 0x0a0b0cff;
    assert_shown(&mut vcx, &[&light[..], &[fixed]].concat(), &dark);

    for _ in 0..2 {
        system(&rt, &mut vcx, WindowAppearance::Dark);
        assert_shown(&mut vcx, &[&dark[..], &[fixed]].concat(), &light);
        check(&mut vcx);
        system(&rt, &mut vcx, WindowAppearance::Light);
        assert_shown(&mut vcx, &[&light[..], &[fixed]].concat(), &dark);
        check(&mut vcx);
    }

    // Single colors.
    exec(
        &rt,
        &mut vcx,
        "gpui.theme.set_colors({ muted = 0x111213, warning = 0x141516, selected = 0x171819, mine = 0x1a1b1c })",
    );
    let new = [0x111213ff, 0x141516ff, 0x171819ff, 0x1a1b1cff];
    let old = ["muted", "warning", "selected"].map(|n| builtin(n, LIGHT));
    assert_shown(&mut vcx, &new, &old);
    check(&mut vcx);

    // A change renders each component once.
    exec(&rt, &mut vcx, "lua_renders = {}");
    exec(&rt, &mut vcx, "gpui.theme.set_appearance('dark')");
    let renders: String = eval(
        &rt,
        "return lua_renders.Plain .. lua_renders.Nested .. lua_renders.Cached",
    );
    assert_eq!(renders, "111");
    assert!(take_reported().is_empty());
}

#[test]
fn every_kind_of_color_takes_a_name() {
    let (rt, mut vcx) = open("show(function() return 'x' end)");
    exec(&rt, &mut vcx, "gpui.theme.set_appearance('dark')");
    let palette = rt.palette();
    let el: mlua::AnyUserData = eval(
        &rt,
        r#"return gpui.ui.text({ { "a", color = "@accent", background_color = "@hover",
                                   underline = "@error", strikethrough = "@success" }, "b",
                                 { "c", color = 0xff0000 }, { "d", underline = "@muted" } })"#,
    );
    let el = el.borrow::<Element>().unwrap();
    let Content::Text {
        highlights, themed, ..
    } = &el.0.content
    else {
        panic!("not a text");
    };
    let runs = crate::theme::highlights(highlights, themed, &palette);
    let color = |c: Option<Hsla>| c.map(hex);
    let dark = |name| Some(rounded(builtin(name, DARK)));
    assert_eq!(runs.len(), 3);
    let first = &runs[0].1;
    assert_eq!(color(first.color), dark("accent"));
    assert_eq!(color(first.background_color), dark("hover"));
    assert_eq!(color(first.underline.unwrap().color), dark("error"));
    assert_eq!(color(first.strikethrough.unwrap().color), dark("success"));
    assert_eq!(color(runs[1].1.color), Some(0xff0000ff));
    assert_eq!(color(runs[2].1.color), None);
    assert_eq!(color(runs[2].1.underline.unwrap().color), dark("muted"));

    // Every element and state, through a table and through gpui.style.
    let svg = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/assets/star.svg"
    );
    for style in ["S", "gpui.style(S)", "{ gpui.style(S) }"] {
        for element in [
            "gpui.ui.div({ style = STYLE })".to_string(),
            "gpui.ui.text('x', { style = STYLE })".to_string(),
            "gpui.ui.input({ style = STYLE })".to_string(),
            "gpui.ui.img({ src = 'x.png', style = STYLE })".to_string(),
            "gpui.ui.list({ count = 0, render_item = print, style = STYLE })".to_string(),
            format!("gpui.ui.svg({{ path = '{svg}', style = STYLE }})"),
        ] {
            let states = "hover = { bg = '@hover' }, active = { bg = '@selected' }, focus = { bg = '@focus' }";
            let src = format!(
                "local S = {{ text_color = '@accent', border_color = '@border', {states} }} return {}",
                element.replace("STYLE", style)
            );
            let el: mlua::AnyUserData = eval(&rt, &src);
            let style = el.borrow::<Element>().unwrap().0.style.clone();
            let mut base = gpui::StyleRefinement::default();
            style.refine(&mut base, &palette);
            assert_eq!(color(base.text.color), dark("accent"), "{src}");
            assert_eq!(color(base.border_color), dark("border"), "{src}");
            for (state, name) in [
                (State::Hover, "hover"),
                (State::Active, "selected"),
                (State::Focus, "focus"),
            ] {
                let refined = style.refined(state, Default::default(), &palette);
                let expected: gpui::Fill = rgba(builtin(name, DARK)).into();
                assert_eq!(refined.background, Some(expected), "{src}");
            }
        }
    }
}

#[test]
fn a_plain_window_and_inputs_have_the_theme_colors() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = style }, {
            "text", gpui.ui.input({ id = "name", value = "selected" }),
          })
        end)
        style = { underline = true }
        gpui.api.focus(win, "name")
        "#,
    );
    activate(&mut vcx);
    vcx.simulate_keystrokes("end");
    for (mode, i) in [("light", LIGHT), ("dark", DARK)] {
        exec(
            &rt,
            &mut vcx,
            &format!("gpui.theme.set_appearance('{mode}')"),
        );
        // The cursor is a quad in the color of the text.
        let (text, background) = (builtin("text", i), builtin("background", i));
        assert_shown(&mut vcx, &[text, background], &[]);
        // The window's, not only as high as the content.
        let whole = vcx.update(|window, _| {
            let quad = &window.painted_quads()[0];
            quad.bounds.size == window.viewport_size().scale(window.scale_factor())
        });
        assert!(whole);
    }
    exec(
        &rt,
        &mut vcx,
        "gpui.theme.set_colors({ text_selection = 0x12345678 % 0x1000000 })",
    );
    vcx.simulate_keystrokes("shift-home");
    assert_shown(&mut vcx, &[0x345678ff], &[]);
    // An app with colors of its own keeps them.
    exec(
        &rt,
        &mut vcx,
        "style = { underline = true, size_full = true, bg = 0xfefefe, text_color = 0x020202 } gpui.api.notify(win)",
    );
    assert_shown(
        &mut vcx,
        &[0xfefefeff, 0x020202ff],
        &[builtin("text", DARK)],
    );
}

#[test]
fn the_placeholder_is_muted_text() {
    use crate::input::placeholder_color;
    let (rt, _vcx) = open("show(function() return 'x' end)");
    let palette = rt.palette();
    let text: Hsla = rgba(builtin("text", LIGHT)).into();
    let muted = placeholder_color(text, &palette);
    assert_eq!(hex(muted), rounded(builtin("muted", LIGHT)));
    // Next to the app's own text color, a color of the theme may not be readable.
    let own: Hsla = rgba(0xffffffff).into();
    assert_eq!(placeholder_color(own, &palette), own.opacity(0.5));
}

#[test]
fn our_own_interface_uses_the_theme() {
    take_reported();
    let (rt, mut vcx) = open(
        r#"
        show(function() return bad and nil + 1 or "x" end)
        gpui.api.create_user_command("Ab", function() end)
        gpui.api.create_user_command("Ac", function() end)
        "#,
    );
    exec(&rt, &mut vcx, "gpui.palette.open()");
    let of = |names: &[&str], i| names.iter().map(|n| builtin(n, i)).collect::<Vec<_>>();
    let panel = ["surface", "border", "selected"];
    assert_shown(&mut vcx, &of(&panel, LIGHT), &of(&panel, DARK));
    system(&rt, &mut vcx, WindowAppearance::Dark);
    assert_shown(&mut vcx, &of(&panel, DARK), &of(&panel, LIGHT));
    check(&mut vcx);
    vcx.simulate_keystrokes("escape");
    exec(
        &rt,
        &mut vcx,
        "gpui.cmdline.open({ text = 'A' }) bad = true gpui.api.notify(win)",
    );
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    let shown = ["surface", "selected", "error_surface"];
    assert_shown(&mut vcx, &of(&shown, DARK), &of(&shown, LIGHT));
    system(&rt, &mut vcx, WindowAppearance::Light);
    assert_shown(&mut vcx, &of(&shown, LIGHT), &of(&shown, DARK));
    take_reported();
}

#[test]
fn themes_build_on_the_default_one() {
    take_reported();
    let (rt, mut vcx) = open(
        r#"
        T = gpui.theme
        T.set_colors({ brand = 0x101010 })
        T.define("ocean", { light = { accent = 0x202020, brand = '#30303080' } })
        T.define("empty", {})
        show(function() return "x" end)
        "#,
    );
    let get = |name: &str| eval::<String>(&rt, &format!("return T.get_color('{name}')"));
    let css = |color: u32| format!("#{:06x}", color >> 8);
    assert_eq!(get("accent"), css(builtin("accent", LIGHT)));
    exec(&rt, &mut vcx, "T.use('ocean')");
    assert_eq!(get("accent"), "#202020");
    assert_eq!(get("@brand"), "#30303080");
    assert_eq!(get("text"), css(builtin("text", LIGHT)));
    // The app's colors are those of the default theme: a named one goes first.
    exec(
        &rt,
        &mut vcx,
        "T.set_colors({ accent = 0x404040, text = { light = 0x505050 } })",
    );
    assert_eq!((&*get("accent"), &*get("text")), ("#202020", "#505050"));
    // `ocean` says nothing about dark.
    exec(&rt, &mut vcx, "T.set_appearance('dark')");
    assert_eq!((&*get("accent"), &*get("brand")), ("#404040", "#101010"));
    assert_eq!(get("text"), css(builtin("text", DARK)));
    // Defining it again replaces it, at once if it is in use.
    exec(
        &rt,
        &mut vcx,
        "T.define('ocean', { dark = { brand = 0x606060 } })",
    );
    assert_eq!(get("brand"), "#606060");
    let list: String = eval(
        &rt,
        "return T.current() .. ': ' .. table.concat(T.list(), ' ')",
    );
    assert_eq!(list, "ocean: default empty ocean");
    exec(
        &rt,
        &mut vcx,
        "T.use('default') T.set_colors({ accent = false })",
    );
    assert_eq!(get("accent"), css(builtin("accent", DARK)));
    let n: usize = eval(
        &rt,
        "local n = 0
         for name, value in pairs(T.get_colors()) do
           n = n + 1
           assert(value == T.get_color(name), name)
         end
         return n",
    );
    assert_eq!(n, BUILTIN.len() + 1);
    assert!(take_reported().is_empty());
}

#[test]
fn mistakes_are_reported_at_the_users_line() {
    let rt = Runtime::new(None).unwrap();
    let unknown = "unknown theme color '@acent' (gpui.theme.set_colors defines new ones)";
    let theme = [
        (
            "set_appearance('blue')",
            "set_appearance: unknown appearance 'blue' (expected light, dark or system)",
        ),
        (
            "set_colors({ accent = 'red' })",
            "set_colors: accent: invalid color 'red'",
        ),
        (
            "set_colors({ accent = '@text' })",
            "accent: a color can't be the name of another one",
        ),
        (
            "set_colors({ accent = { ligth = 1 } })",
            "accent: unknown key 'ligth' (expected light and dark)",
        ),
        (
            "set_colors({ accent = { dark = {} } })",
            "accent.dark: expected a color",
        ),
        (
            "set_colors({ mine = { dark = 1 } })",
            "mine: a new color needs a value for light and for dark",
        ),
        (
            "set_colors({ mine = false })",
            "mine: false resets a built-in color",
        ),
        ("set_colors({ ['@a'] = 1 })", "invalid color name '@a'"),
        ("set_colors({ 1 })", "color names must be strings, got"),
        ("get_color('acent')", unknown),
        ("use('nope')", "use: unknown theme 'nope'"),
        ("define('default', {})", "'default' can't be defined"),
        (
            "define('x', { light = { acent = 1 } })",
            "define 'x': unknown color 'acent'",
        ),
        (
            "define('x', { accent = 1 })",
            "define 'x': unknown key 'accent' (expected light and dark)",
        ),
        (
            "define('x', { dark = 1 })",
            "define 'x': dark must be a table of colors",
        ),
    ];
    let theme = theme.map(|(src, message)| (format!("gpui.theme.{src}"), message));
    let elements = [
        "gpui.style({ bg = '@acent' })",
        "gpui.style({ hover = { bg = '@acent' } })",
        "gpui.ui.div({ style = { bg = '@acent' } })",
        "gpui.ui.div({ style = { active = { border_color = '@acent' } } })",
        "gpui.ui.text({ { 'x', underline = '@acent' } })",
        "gpui.ui.input({ style = { text_color = '@acent' } })",
    ]
    .map(|src| (src.to_string(), unknown));
    for (src, expected) in theme.into_iter().chain(elements) {
        // Also when it comes back in every frame.
        let chunk =
            format!("for i = 1, 20 do ok, err = pcall(function()\n{src}\nend) end error(err, 0)");
        let chunk = rt.lua().load(&chunk).set_name("=user.lua");
        let msg = chunk.exec().unwrap_err().to_string();
        assert!(msg.contains(expected), "{src}: {msg}");
        assert!(msg.contains("user.lua:2: "), "{src}: {msg}");
    }
    // Nothing of a call with a mistake counts.
    let accent: String = eval(
        &rt,
        "pcall(gpui.theme.set_colors, { accent = 1, text = 'red', new = 1 })
         assert(not pcall(gpui.theme.get_color, 'new'))
         return gpui.theme.get_color('accent')",
    );
    assert_eq!(accent, format!("#{:06x}", builtin("accent", LIGHT) >> 8));
    // A color can be defined after a failed use of it.
    let color: String = eval(
        &rt,
        "gpui.theme.set_colors({ acent = 5 })
         gpui.ui.div({ style = { bg = '@acent' } })
         return gpui.theme.get_color('acent')",
    );
    assert_eq!(color, "#000005");
    // The hex strings still work, and one that spells a word is a color.
    eval::<()>(
        &rt,
        "gpui.style({ bg = 'facade', text_color = '#12345678' })",
    );
}

#[test]
fn rendering_cant_change_the_theme() {
    take_reported();
    let (_rt, _vcx) = open("show(function() gpui.theme.set_appearance('dark') return 'x' end)");
    let reported = take_reported();
    assert!(reported[0].contains("the theme can't be changed while rendering"));
}

/// An app in a directory, showing a box in its color `brand`.
struct App {
    dir: TempDir,
    rt: Runtime,
    vcx: VisualTestContext,
}

const INIT: &str = r#"
    local ui = require("ui")
    gpui.api.open_window({ render = function() return ui.view() end })
"#;

const UI: &str = r#"
    local M, box = {}, gpui.style({ size = "20px", bg = "@brand" })
    function M.view() return gpui.ui.div({ style = box }) end
    return M
"#;

impl App {
    fn start(tag: &str, theme: &str) -> Self {
        take_reported();
        let dir = TempDir::new(tag);
        let init = dir.write("init.lua", &format!("require('theme')\n{INIT}"));
        dir.write("lua/theme.lua", theme);
        dir.write("lua/ui.lua", UI);
        let cx = TestAppContext::single();
        let rt = cx.update(|cx| Host::new().init(init).attach(cx)).unwrap();
        cx.run_until_parked();
        let vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
        Self { dir, rt, vcx }
    }

    fn save(&mut self, src: &str) {
        let path = self.dir.write("lua/theme.lua", src);
        let rt = &self.rt;
        self.vcx
            .update(|_, cx| rt.reload_target(Target::Changed(vec![path]), cx));
        self.vcx.run_until_parked();
    }
}

#[test]
fn a_reloaded_file_changes_the_theme() {
    let mut app = App::start(
        "theme-reload",
        "gpui.theme.set_colors({ brand = 0x010101 }) return {}",
    );
    assert_shown(&mut app.vcx, &[0x010101ff], &[]);
    // `ui.lua`, with the style made there, is not loaded again.
    app.save("gpui.theme.set_colors({ brand = 0x020202 }) return {}");
    assert_shown(&mut app.vcx, &[0x020202ff], &[0x010101ff]);
    app.save(
        "gpui.theme.define('t', { dark = { brand = 0x030303 } })
         gpui.theme.use('t') gpui.theme.set_appearance('dark') return {}",
    );
    let dark = builtin("background", DARK);
    assert_shown(&mut app.vcx, &[0x030303ff, dark], &[0x020202ff]);
    assert!(take_reported().is_empty());

    // A file that fails changes nothing.
    app.save(
        "gpui.theme.set_colors({ brand = 0x040404, other = 1 })
         gpui.theme.define('t', {}) gpui.theme.set_appearance('light') gpui.theme.use('default')
         kept = gpui.ui.div({ style = { bg = '@other' } })
         error('no')",
    );
    assert_eq!(take_reported().len(), 1);
    let surface = builtin("error_surface", DARK);
    assert_shown(&mut app.vcx, &[0x030303ff, dark, surface], &[0x040404ff]);
    let state: String = eval(
        &app.rt,
        "assert(not pcall(gpui.theme.get_color, 'other'))
         assert(not gpui.theme.get_colors().other)
         return table.concat({ gpui.theme.current(), gpui.theme.get_appearance() }, ' ')",
    );
    assert_eq!(state, "t dark dark");
    // Later changes still show, so nothing got stuck.
    app.save("gpui.theme.set_colors({ brand = 0x050505 }) gpui.theme.use('default') return {}");
    assert_shown(&mut app.vcx, &[0x050505ff, dark], &[surface, 0x030303ff]);
    assert!(take_reported().is_empty());
}

/// `types/gpui.lua` lists the built-in names, for completion.
#[test]
fn the_types_list_the_builtin_colors() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../types/gpui.lua");
    let types = std::fs::read_to_string(path).unwrap();
    let names: Vec<String> = (BUILTIN.iter())
        .map(|(name, _)| format!("\"@{name}\""))
        .collect();
    let alias = format!("---@alias gpui.ThemeColor {}\n", names.join("|"));
    assert!(
        types.contains(&alias),
        "types/gpui.lua should have\n{alias}"
    );
}
