//! Window-less tests: Lua → element descriptions, style parsing, API queueing.

use crate::element::{Element, Kind, Node};
use crate::runtime::{Command, Runtime};
use crate::style::{Len, State, Style, StyleOp};

fn rt() -> Runtime {
    Runtime::new(None).unwrap()
}

fn eval_element(rt: &Runtime, src: &str) -> Element {
    let ud: mlua::AnyUserData = rt.lua().load(src).eval().unwrap();
    ud.borrow::<Element>().unwrap().clone()
}

fn eval_err(src: &str) -> String {
    let rt = rt();
    rt.lua().load(src).exec().unwrap_err().to_string()
}

#[test]
fn gpui_is_a_global_and_requirable() {
    let rt = rt();
    let same: bool = rt
        .lua()
        .load("return require('gpui') == gpui")
        .eval()
        .unwrap();
    assert!(same);
}

#[test]
fn builds_div_tree_from_lua() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r##"
        return gpui.ui.div({
          style = { flex = true, size = "full", justify_center = true, bg = 0x1e1e2e, p = 4 },
        }, {
          "Hello",
          gpui.ui.div({ style = { text_color = "#ff000080" } }, { 42 }),
          false,
          gpui.ui.div(nil, "single"),
        })
        "##,
    );
    let d = &el.0;
    assert_eq!(d.kind, Kind::Div);
    assert_eq!(
        d.style,
        vec![
            StyleOp::flag("flex"),
            StyleOp::flag("justify_center"),
            StyleOp::length("size", Len::Fraction(1.0)),
            StyleOp::length("p", Len::Units(4.0)),
            StyleOp::color("bg", 0x1e1e2eff),
        ]
    );
    assert_eq!(d.children.len(), 3, "false child is skipped");
    assert!(matches!(&d.children[0], Node::Text(s) if s.as_ref() == "Hello"));
    let Node::Element(inner) = &d.children[1] else {
        panic!("expected element")
    };
    assert_eq!(inner.style, vec![StyleOp::color("text_color", 0xff000080)]);
    assert!(matches!(&inner.children[0], Node::Text(s) if s.as_ref() == "42"));
    let Node::Element(single) = &d.children[2] else {
        panic!("expected element")
    };
    assert!(matches!(&single.children[0], Node::Text(s) if s.as_ref() == "single"));
}

#[test]
fn elements_can_be_reused() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"
        local leaf = gpui.ui.div({}, { "x" })
        return gpui.ui.div({}, { leaf, leaf })
        "#,
    );
    assert_eq!(el.0.children.len(), 2);
}

#[test]
fn lengths_parse_units() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.div({ style = { w = "120px", h = "50%", m = "auto", gap = "1.5rem", rounded = 2 } })"#,
    );
    assert_eq!(
        el.0.style,
        vec![
            StyleOp::length("m", Len::Auto),
            StyleOp::length("gap", Len::Rems(1.5)),
            StyleOp::length("rounded", Len::Units(2.0)),
            StyleOp::length("w", Len::Px(120.0)),
            StyleOp::length("h", Len::Fraction(0.5)),
        ]
    );
}

#[test]
fn on_click_and_id_are_kept() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.div({ id = "btn", on_click = function(ev) end }, { "+1" })"#,
    );
    assert_eq!(el.0.id.as_deref(), Some("btn"));
    assert!(el.0.on_click.is_some());
}

#[test]
fn click_handler_mutates_lua_state() {
    // The same call LuaView makes from gpui's on_click, without a window.
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"
        count = 0
        return gpui.ui.div({ on_click = function(ev) count = count + ev.click_count end })
        "#,
    );
    let ev = rt.lua().create_table().unwrap();
    ev.set("click_count", 2).unwrap();
    rt.call_reporting("test", el.0.on_click.as_ref().unwrap(), ev);
    let count: i64 = rt.lua().globals().get("count").unwrap();
    assert_eq!(count, 2);
}

#[test]
fn bad_input_reports_clear_errors() {
    assert!(
        eval_err("gpui.ui.div({ style = { colour = 1 } })").contains("unknown style key 'colour'")
    );
    assert!(eval_err("gpui.ui.div({ style = { flex = 1 } })").contains("style.flex is a flag"));
    assert!(
        eval_err("gpui.ui.div({ style = { p = 'auto' } })").contains("style.p does not accept")
    );
    assert!(eval_err("gpui.ui.div({ style = { w = '12pt' } })").contains("invalid length '12pt'"));
    assert!(eval_err("gpui.ui.div({ style = { bg = '#12' } })").contains("invalid color"));
    assert!(eval_err("gpui.ui.div({ onclick = print })").contains("unknown option 'onclick'"));
    assert!(eval_err("gpui.ui.div({}, { {} })").contains("child #1"));
    assert!(eval_err("gpui.api.open_window({})").contains("render"));
}

#[test]
fn lua_errors_carry_a_traceback() {
    let msg = eval_err("local function f() error('boom') end f()");
    assert!(msg.contains("boom"), "{msg}");
    assert!(msg.contains("stack traceback"), "{msg}");
}

#[test]
fn api_calls_are_queued_as_commands() {
    let rt = rt();
    let win: u64 = rt
        .lua()
        .load(
            r#"
            local win = gpui.api.open_window({ title = "T", width = 10, height = 20, render = function() return "x" end })
            gpui.api.notify(win)
            gpui.schedule(function() end)
            gpui.defer_fn(function() end, 5)
            gpui.api.quit()
            return win
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(win, 1);
    let shared = rt.shared.borrow();
    let kinds: Vec<&str> = shared
        .pending
        .iter()
        .map(|c| match c {
            Command::OpenWindow(spec) => {
                assert_eq!(
                    (spec.title.as_str(), spec.width, spec.height),
                    ("T", 10.0, 20.0)
                );
                "open"
            }
            Command::Notify(1) => "notify",
            Command::Notify(_) => "notify(?)",
            Command::Schedule(_) => "schedule",
            Command::Defer(_, d) => {
                assert_eq!(d.as_millis(), 5);
                "defer"
            }
            Command::Quit => "quit",
            Command::App(_) => "app",
            Command::Focus(..) => "focus",
            Command::Window(..) => "window",
            Command::SyncKeymap => "keymap",
        })
        .collect();
    assert_eq!(kinds, ["open", "notify", "schedule", "defer", "quit"]);
}

#[test]
fn package_path_includes_root_lua_dir() {
    let dir = std::env::temp_dir().join(format!("luagpui-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lua/mymod")).unwrap();
    std::fs::write(dir.join("lua/plain.lua"), "return 'plain'").unwrap();
    std::fs::write(dir.join("lua/mymod/init.lua"), "return 'init'").unwrap();
    let rt = Runtime::new(Some(&dir)).unwrap();
    let (a, b): (String, String) = rt
        .lua()
        .load("return require('plain'), require('mymod')")
        .eval()
        .unwrap();
    assert_eq!((a.as_str(), b.as_str()), ("plain", "init"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn runtime_is_luajit() {
    let rt = rt();
    let jit: bool = rt.lua().load("return jit ~= nil").eval().unwrap();
    assert!(jit);
}

#[test]
fn api_errors_point_at_the_calling_line() {
    let rt = rt();
    let err = rt
        .lua()
        .load("\nlocal el = gpui.ui.div({ style = { colour = 1 } })")
        .set_name("@app.lua")
        .exec()
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("app.lua:2: unknown style key 'colour'"),
        "{err}"
    );
}

// --- T-005: style coverage, hover/active, text/img/svg ---

fn style_of(src: &str) -> Style {
    let rt = rt();
    eval_element(&rt, &format!("return gpui.ui.div({{ style = {src} }})"))
        .0
        .style
        .clone()
}

#[test]
fn preset_methods_decode_to_their_value_method() {
    let cases: &[(&str, StyleOp)] = &[
        ("p_4", StyleOp::length("p", Len::Units(4.0))),
        ("px_2p5", StyleOp::length("px", Len::Units(2.5))),
        ("p_px", StyleOp::length("p", Len::Px(1.0))),
        ("m_neg_2", StyleOp::length("m", Len::Units(-2.0))),
        ("mx_auto", StyleOp::length("mx", Len::Auto)),
        ("w_1_2", StyleOp::length("w", Len::Fraction(0.5))),
        ("size_full", StyleOp::length("size", Len::Fraction(1.0))),
        ("min_h_0", StyleOp::length("min_h", Len::Px(0.0))),
        ("gap_x_4", StyleOp::length("gap_x", Len::Units(4.0))),
        ("inset_0", StyleOp::length("inset", Len::Px(0.0))),
        ("top_neg_1", StyleOp::length("top", Len::Units(-1.0))),
        ("rounded_md", StyleOp::length("rounded", Len::Units(1.5))),
        (
            "rounded_tl_lg",
            StyleOp::length("rounded_tl", Len::Units(2.0)),
        ),
        ("rounded_full", StyleOp::length("rounded", Len::Px(9999.0))),
        ("border_1", StyleOp::length("border", Len::Px(1.0))),
        ("border_t_2", StyleOp::length("border_t", Len::Px(2.0))),
        ("border_x_4", StyleOp::length("border_x", Len::Px(4.0))),
    ];
    for (key, op) in cases {
        assert_eq!(
            style_of(&format!("{{ {key} = true }}")),
            vec![op.clone()],
            "{key}"
        );
    }
    // Presets gpui doesn't generate stay unknown keys.
    for key in [
        "p_auto",
        "p_37",
        "gap_auto",
        "m_neg_auto",
        "rounded_huge",
        "rounded_neg_md",
        "border_t_neg_1",
        "border_13",
        "w_",
    ] {
        let msg = eval_err(&format!("gpui.ui.div({{ style = {{ {key} = true }} }})"));
        assert!(
            msg.contains(&format!("unknown style key '{key}'")),
            "{key}: {msg}"
        );
    }
}

#[test]
fn style_keys_of_every_kind_parse() {
    let ops = style_of(
        r##"{
          flex = true, flex_wrap = true, items_stretch = true, self_center = true,
          justify_evenly = true, absolute = true, overflow_hidden = true, invisible = true,
          cursor_grab = true, shadow_md = true, text_2xl = true, truncate = true,
          whitespace_nowrap = true, italic = true, underline = true, border_dashed = true,
          flex_basis = "25%", top = 2, left = "4px", line_height = "1.5rem", text_size = "18px",
          rounded_br = 2, border_l = "2px", min_size = 0, max_w = "full",
          bg = 0x112233, border_color = "#445566", text_decoration_color = "#ff0000",
          opacity = 0.5, flex_grow = 2, flex_shrink = 0, font_weight = 600, line_clamp = 2,
          font_family = "Menlo",
        }"##,
    );
    let ops = ops.ops();
    let has = |op: StyleOp| assert!(ops.contains(&op), "missing {op:?} in {ops:?}");
    has(StyleOp::flag("items_stretch"));
    has(StyleOp::flag("cursor_grab"));
    has(StyleOp::length("flex_basis", Len::Fraction(0.25)));
    has(StyleOp::length("line_height", Len::Rems(1.5)));
    has(StyleOp::length("border_l", Len::Px(2.0)));
    has(StyleOp::color("border_color", 0x445566ff));
    has(StyleOp::number("opacity", 0.5));
    has(StyleOp::number("font_weight", 600.0));
    has(StyleOp::number("line_clamp", 2.0));
    has(StyleOp::string("font_family", "Menlo"));
    assert_eq!(ops.len(), 34);
}

#[test]
fn choice_keys_are_flag_shorthands() {
    assert_eq!(
        style_of(r#"{ cursor = "pointer", text_align = "center", font_weight = "bold" }"#),
        vec![
            StyleOp::flag("cursor_pointer"),
            StyleOp::flag("text_center"),
            StyleOp::number("font_weight", 700.0),
        ]
    );
}

#[test]
fn general_lengths_apply_before_specific_ones() {
    // Whatever the table order, `p` must not undo `pt`.
    assert_eq!(
        style_of("{ pt = 0, p = 4, px = 2 }"),
        vec![
            StyleOp::length("p", Len::Units(4.0)),
            StyleOp::length("px", Len::Units(2.0)),
            StyleOp::length("pt", Len::Units(0.0)),
        ]
    );
    assert_eq!(
        style_of("{ bottom = 2, inset = 0 }"),
        vec![
            StyleOp::length("inset", Len::Units(0.0)),
            StyleOp::length("bottom", Len::Units(2.0)),
        ]
    );
}

#[test]
fn style_ops_set_the_gpui_style() {
    use gpui::{FontWeight, Overflow, StyleRefinement};
    let ops = style_of(
        r#"{ overflow_y_scroll = true, opacity = 0.25, font_weight = "semibold",
             font_family = "Menlo", p_4 = true, rounded_tl_md = true }"#,
    );
    let mut s = StyleRefinement::default();
    ops.refine(&mut s, &Default::default());
    assert_eq!(s.overflow.y, Some(Overflow::Scroll));
    assert_eq!(s.overflow.x, None);
    assert_eq!(s.opacity, Some(0.25));
    let text = s.text.clone();
    assert_eq!(text.font_weight, Some(FontWeight::SEMIBOLD));
    assert_eq!(text.font_family.as_ref().map(|f| f.as_ref()), Some("Menlo"));
    assert_eq!(s.padding.top, Some(gpui::rems(1.).into()));
    assert_eq!(s.corner_radii.top_left, Some(gpui::rems(0.375).into()));
    assert_eq!(s.corner_radii.top_right, None);
}

#[test]
fn style_value_errors_are_clear() {
    let cases = [
        ("{ opacity = 2 }", "style.opacity: 2 is out of range"),
        (
            "{ opacity = 'x' }",
            "style.opacity: expected a number, got string",
        ),
        (
            "{ line_clamp = 1.5 }",
            "style.line_clamp: expected an integer",
        ),
        ("{ font_weight = 'heavy' }", "unknown font weight 'heavy'"),
        (
            "{ font_weight = 1000 }",
            "style.font_weight: 1000 is out of range",
        ),
        ("{ font_family = 3 }", "style.font_family must be a string"),
        ("{ cursor = 'hand' }", "style.cursor: unknown value 'hand'"),
        ("{ text_align = 1 }", "style.text_align must be a string"),
        (
            "{ text_size = '50%' }",
            "style.text_size only accepts px or rem lengths",
        ),
        (
            "{ border_t = 'auto' }",
            "style.border_t only accepts px or rem lengths",
        ),
        ("{ gap = 'auto' }", "style.gap does not accept \"auto\""),
        ("{ p_4 = 1 }", "style.p_4 is a flag"),
        ("{ [1.5] = true }", "style keys must be strings"),
        (
            "{ true }",
            "style[1] must be a style table or a gpui.style, got boolean",
        ),
    ];
    for (style, expected) in cases {
        let msg = eval_err(&format!("gpui.ui.div({{ style = {style} }})"));
        assert!(msg.contains(expected), "{style}: {msg}");
    }
}

#[test]
fn hover_and_active_hold_nested_styles() {
    let ops = style_of(
        r#"{ bg = 0x000000, hover = { bg = 0x111111, cursor = "pointer" }, active = { opacity = 0.5 } }"#,
    );
    assert_eq!(
        ops,
        vec![
            StyleOp::color("bg", 0x000000ff),
            StyleOp::nested(
                State::Hover,
                vec![
                    StyleOp::flag("cursor_pointer"),
                    StyleOp::color("bg", 0x111111ff),
                ]
            ),
            StyleOp::nested(State::Active, vec![StyleOp::number("opacity", 0.5)]),
        ]
    );
    assert_eq!(
        (ops.has(State::Hover), ops.has(State::Focus)),
        (true, false)
    );
    assert!(ops.needs_id(), "active needs an element id");
    assert!(!style_of("{ hover = { bg = 0 } }").needs_id());
    assert!(style_of("{ overflow_x_scroll = true }").needs_id());
    // hover/active ops never leak into the base style.
    let mut base = gpui::StyleRefinement::default();
    ops.refine(&mut base, &Default::default());
    assert_eq!(base.opacity, None);

    let cases = [
        (
            "{ hover = 1 }",
            "style.hover must be a style table, got integer",
        ),
        (
            "{ hover = { colour = 1 } }",
            "unknown style.hover key 'colour'",
        ),
        (
            "{ hover = { opacity = 3 } }",
            "style.hover.opacity: 3 is out of range",
        ),
        (
            "{ hover = { active = {} } }",
            "style.hover.active is not allowed inside style.hover",
        ),
    ];
    for (style, expected) in cases {
        let msg = eval_err(&format!("gpui.ui.div({{ style = {style} }})"));
        assert!(msg.contains(expected), "{style}: {msg}");
    }
}

#[test]
fn text_element_from_string_and_runs() {
    use crate::element::Content;
    use gpui::{FontStyle, FontWeight};
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.text("plain", { style = { text_xl = true } })"#,
    );
    assert_eq!(el.0.kind, Kind::Text);
    assert_eq!(el.0.style, vec![StyleOp::flag("text_xl")]);
    assert_eq!(
        el.0.content,
        Content::Text {
            text: "plain".into(),
            highlights: vec![],
            themed: vec![],
        }
    );

    let el = eval_element(
        &rt,
        r##"return gpui.ui.text({
          "Hello, ",
          { "bold", font_weight = "bold", color = "#ff0000" },
          " and ",
          { "slanted", italic = true, underline = true },
          false,
          { "plain" },
        })"##,
    );
    let Content::Text {
        text, highlights, ..
    } = &el.0.content
    else {
        panic!("expected text content")
    };
    assert_eq!(text.as_ref(), "Hello, bold and slantedplain");
    assert_eq!(highlights.len(), 2, "unstyled runs get no highlight");
    assert_eq!(highlights[0].0, 7..11);
    assert_eq!(highlights[0].1.font_weight, Some(FontWeight::BOLD));
    assert_eq!(highlights[0].1.color, Some(gpui::rgb(0xff0000).into()));
    assert_eq!(highlights[1].0, 16..23);
    assert_eq!(highlights[1].1.font_style, Some(FontStyle::Italic));
    assert!(highlights[1].1.underline.is_some());
}

#[test]
fn text_errors_are_clear() {
    let cases = [
        (
            "gpui.ui.text(true)",
            "text: expected a string or a list of runs, got boolean",
        ),
        (
            "gpui.ui.text({ { color = 1 } })",
            "text: run #1: a run table needs its text",
        ),
        (
            "gpui.ui.text({ { 'x', colour = 1 } })",
            "text: run #1: unknown run key 'colour'",
        ),
        (
            "gpui.ui.text({ 'a', { 'x', color = '#12' } })",
            "text: run #2: color: invalid color",
        ),
        (
            "gpui.ui.text({ { 'x', fade_out = 2 } })",
            "fade_out must be between 0 and 1",
        ),
        (
            "gpui.ui.text({ { 'x', font_style = 'bold' } })",
            "font_style: unknown value 'bold'",
        ),
        (
            "gpui.ui.text('x', { on_hoover = print })",
            "text: unknown option 'on_hoover'",
        ),
        (
            "gpui.ui.text('x', { style = { bogus = true } })",
            "unknown style key 'bogus'",
        ),
    ];
    for (src, expected) in cases {
        let msg = eval_err(src);
        assert!(msg.contains(expected), "{src}: {msg}");
    }
}

/// A temp app root holding `icon.svg` and `pic.png`.
fn asset_root(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("luagpui-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("assets/icon.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#,
    )
    .unwrap();
    std::fs::write(dir.join("assets/pic.png"), b"not really a png").unwrap();
    dir
}

#[test]
fn img_and_svg_resolve_paths_against_the_script_root() {
    use crate::element::{Content, ImgOpts, ImgSource, ObjectFit};
    let dir = asset_root("assets");
    let rt = Runtime::new(Some(&dir)).unwrap();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.svg({ path = "assets/icon.svg", style = { size = 4, text_color = 0xffffff } })"#,
    );
    assert_eq!(el.0.kind, Kind::Svg);
    assert_eq!(
        el.0.content,
        Content::Svg {
            path: dir.join("assets/icon.svg"),
            data: None
        }
    );
    assert_eq!(el.0.style.ops().len(), 2);

    let el = eval_element(
        &rt,
        r#"return gpui.ui.img({ src = "assets/pic.png", object_fit = "cover", grayscale = true, style = { w = 20 } })"#,
    );
    assert_eq!(el.0.kind, Kind::Img);
    let Content::Img(opts) = &el.0.content else {
        panic!("not an img: {:?}", el.0.content);
    };
    let path = ImgSource::Path(dir.join("assets/pic.png"));
    assert_eq!(opts.source, path);
    assert_eq!(opts.src, "assets/pic.png");
    assert_eq!(opts.object_fit, Some(ObjectFit::Cover));
    assert!(opts.grayscale);

    let el = eval_element(
        &rt,
        r#"return gpui.ui.img({ src = "https://example.com/a.png" })"#,
    );
    assert!(matches!(
        &el.0.content,
        Content::Img(ImgOpts { source: ImgSource::Uri(u), .. }) if u.as_ref() == "https://example.com/a.png"
    ));

    // Absolute paths are used as they are.
    let abs = dir.join("assets/icon.svg");
    let el = eval_element(
        &Runtime::new(None).unwrap(),
        &format!(
            "return gpui.ui.svg({{ path = {:?} }})",
            abs.to_str().unwrap()
        ),
    );
    assert_eq!(
        el.0.content,
        Content::Svg {
            path: abs,
            data: None
        }
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn img_and_svg_errors_are_clear() {
    let cases = [
        ("gpui.ui.img({})", "img: opts.src (string) is required"),
        (
            "gpui.ui.img({ src = 1 })",
            "img: opts.src has the wrong type (integer)",
        ),
        (
            "gpui.ui.img({ src = 'x.png', fallback = 1 == 1 })",
            "img: opts.fallback: expected an element or a string, got boolean",
        ),
        (
            "gpui.ui.img({ src = 'x.png', on_error = 'x' })",
            "img: opts.on_error has the wrong type (string)",
        ),
        (
            "gpui.ui.img({ src = 'http://x/y.png', object_fit = 'stretch' })",
            "img: unknown object_fit 'stretch'",
        ),
        (
            "gpui.ui.img({ src = 'http://x/y.png', alt = 'x' })",
            "img: unknown option 'alt'",
        ),
        ("gpui.ui.img()", "bad argument"),
        ("gpui.ui.svg({})", "svg: opts.path (string) is required"),
        (
            "gpui.ui.svg({ path = 'missing.svg' })",
            "svg: file not found: missing.svg",
        ),
        (
            "gpui.ui.svg({ path = true })",
            "svg: opts.path has the wrong type (boolean)",
        ),
        (
            "gpui.ui.svg({ src = 'x.svg' })",
            "svg: unknown option 'src'",
        ),
    ];
    for (src, expected) in cases {
        let msg = eval_err(src);
        assert!(msg.contains(expected), "{src}: {msg}");
    }
}

#[test]
fn new_elements_print_their_kind() {
    let rt = rt();
    let s: String = rt
        .lua()
        .load("return tostring(gpui.ui.text('x'))")
        .eval()
        .unwrap();
    assert_eq!(s, "gpui.ui.text(0 children)");
}
