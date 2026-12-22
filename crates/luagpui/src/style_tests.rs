//! `gpui.style`, composed styles, and the styles `style.lua` remembers.

use gpui::{Fill, StyleRefinement, TestAppContext, VisualTestContext, rgb};

use crate::element::Element;
use crate::runtime::{Runtime, take_reported};
use crate::style::{State, Style, keys::keys};
use crate::theme::Palette;

fn rt() -> Runtime {
    Runtime::new(None).unwrap()
}

/// The style of the element that `src` evaluates to.
fn style(rt: &Runtime, src: &str) -> Style {
    let el: mlua::AnyUserData = rt.lua().load(src).eval().unwrap();
    el.borrow::<Element>().unwrap().0.style.clone()
}

fn error(src: &str) -> String {
    let rt = rt();
    let chunk = rt.lua().load(src).set_name("=user.lua");
    chunk.exec().unwrap_err().to_string()
}

fn base(style: &Style) -> StyleRefinement {
    let mut out = StyleRefinement::default();
    style.refine(&mut out, &Palette::default());
    out
}

fn state(style: &Style, state: State) -> StyleRefinement {
    style.refined(state, StyleRefinement::default(), &Palette::default())
}

fn bg(color: u32) -> Option<Fill> {
    Some(rgb(color).into())
}

#[test]
fn elements_share_a_prepared_style() {
    let rt = rt();
    rt.lua()
        .load(
            r#"
            source = { p = 4, rounded_md = true, bg = 0x112233, overflow_y_scroll = true }
            card = gpui.style(source)
            source.bg = 0
            source.nonsense = true
            "#,
        )
        .exec()
        .unwrap();
    let a = style(&rt, "return gpui.ui.div({ style = card })");
    // Equal only if both hold the same parsed style.
    assert_eq!(a, style(&rt, "return gpui.ui.div({ style = card })"));
    assert_eq!(a, style(&rt, "return gpui.ui.text('x', { style = card })"));
    assert_eq!(
        a,
        style(&rt, "return gpui.ui.div({ style = gpui.style(card) })")
    );
    let with_id = "return gpui.ui.div({ id = 'a', style = card })";
    assert_eq!(a, style(&rt, with_id));
    let list = "return gpui.ui.list({ count = 0, render_item = print, style = card })";
    assert_eq!(a, style(&rt, list));

    // The same as the table it was made from, before that was changed.
    let plain = "return gpui.ui.div({ style = {
        p = 4, rounded_md = true, bg = 0x112233, overflow_y_scroll = true } })";
    let plain = style(&rt, plain);
    assert_ne!(a, plain);
    assert_eq!(base(&a), base(&plain));
    assert!(a.needs_id() && plain.needs_id());
    assert!(!a.has(State::Hover));
    assert_eq!(base(&a).background, bg(0x112233));
}

#[test]
fn styles_compose() {
    let rt = rt();
    rt.lua()
        .load(
            r#"
            card = gpui.style({ p = 4, pt = 0, bg = 1, hover = { bg = 2, opacity = 0.5 } })
            selected = gpui.style({ bg = 3, active = { bg = 4 } })
            function el(style) return gpui.ui.div({ style = style }) end
            "#,
        )
        .exec()
        .unwrap();
    let quarter = |n: f32| Some(gpui::rems(n * 0.25).into());

    let s = style(&rt, "return el({ card, p = 2, hover = { bg = 5 } })");
    let b = base(&s);
    assert_eq!(b.background, bg(1));
    // A later layer's `p` also replaces an earlier layer's `pt`.
    assert_eq!((b.padding.top, b.padding.left), (quarter(2.), quarter(2.)));
    let hover = state(&s, State::Hover);
    assert_eq!((hover.background, hover.opacity), (bg(5), Some(0.5)));

    // Items apply in order, below the keys; false ones are left out.
    let s = style(&rt, "return el({ card, false, selected })");
    assert_eq!(base(&s).background, bg(3));
    assert_eq!(base(&s).padding.top, quarter(0.));
    assert_eq!(state(&s, State::Hover).background, bg(2));
    assert_eq!(state(&s, State::Active).background, bg(4));
    assert!(s.needs_id());
    let s = style(&rt, "return el({ selected, card })");
    assert_eq!(base(&s).background, bg(1));
    let s = style(&rt, "return el({ { bg = 6, flex = true }, card, bg = 7 })");
    assert_eq!(base(&s).background, bg(7));
    assert_eq!(base(&s).display, Some(gpui::Display::Flex));

    // The same in `gpui.style`, and inside the style of a state.
    let made = style(&rt, "return el(gpui.style({ card, selected, bg = 8 }))");
    assert_eq!(base(&made).background, bg(8));
    assert_eq!(state(&made, State::Hover).background, bg(2));
    assert_eq!(state(&made, State::Active).background, bg(4));
    for key in ["hover", "active", "focus"] {
        let src = format!(
            "local lit = gpui.style({{ bg = 9, opacity = 1 }})
             return el({{ {key} = lit }}), el({{ {key} = {{ lit, bg = 10 }} }})"
        );
        let (plain, composed): (mlua::AnyUserData, mlua::AnyUserData) =
            rt.lua().load(src).eval().unwrap();
        let which = match key {
            "hover" => State::Hover,
            "active" => State::Active,
            _ => State::Focus,
        };
        let get = |el: mlua::AnyUserData| {
            let el = el.borrow::<Element>().unwrap();
            assert_eq!(base(&el.0.style), StyleRefinement::default());
            state(&el.0.style, which)
        };
        assert_eq!(get(plain).background, bg(9), "{key}");
        let composed = get(composed);
        assert_eq!((composed.background, composed.opacity), (bg(10), Some(1.)));
    }
}

#[test]
fn mistakes_are_reported_at_the_users_line() {
    let cases = [
        ("gpui.style({ colour = 1 })", "unknown style key 'colour'"),
        ("gpui.style({ opacity = 2 })", "style.opacity: 2 is out of"),
        (
            "gpui.style(5)",
            "style must be a table or a gpui.style, got integer",
        ),
        (
            "gpui.style({ hover = { colour = 1 } })",
            "unknown style.hover key 'colour'",
        ),
        (
            "gpui.ui.div({ style = { gpui.style({}), 'card' } })",
            "style[2] must be a style table or a gpui.style, got string",
        ),
        (
            "gpui.ui.div({ style = gpui.ui.div() })",
            "style must be a table or a gpui.style, got userdata",
        ),
        (
            "gpui.ui.div({ style = 5 })",
            "div: opts.style has the wrong type (integer)",
        ),
        (
            "gpui.ui.div({ style = { hover = gpui.style({ active = {} }) } })",
            "a style with 'active' is not allowed inside style.hover",
        ),
        (
            "local s = {}; s[1] = s; gpui.ui.div({ style = s })",
            "style: more than 32 nested style tables",
        ),
    ];
    for (src, expected) in cases {
        // Also when the style is one that comes back in every frame.
        let msg = error(&format!(
            "for i = 1, 20 do ok, err = pcall(function()\n{src}\nend) end error(err, 0)"
        ));
        assert!(msg.contains(expected), "{src}: {msg}");
        assert!(msg.contains("user.lua:2: "), "{src}: {msg}");
    }
    assert!(error("gpui.style({}).bg = 1").contains("index"));
}

/// The rule for plain tables: whatever `style.lua` remembers, an element gets
/// the style that its table describes when the element is built.
#[test]
fn a_changed_table_is_a_changed_style() {
    let rt = rt();
    rt.lua()
        .load(
            r#"
            s = { p = 1, bg = 0, hover = { bg = 0, { opacity = 0 } } }
            opts = { style = s }
            function build(n, color)
              s.p, s.bg, s.hover.bg, s.hover[1].opacity = n, color, color + 1, n / 10
              return gpui.ui.div(opts)
            end
            "#,
        )
        .exec()
        .unwrap();
    // Long enough for every combination to be remembered and come back.
    for i in 0..200 {
        let (n, color) = (i % 3, i % 5);
        let s = style(&rt, &format!("return build({n}, {color})"));
        assert_eq!(base(&s).background, bg(color), "{i}");
        let p = gpui::rems(n as f32 * 0.25).into();
        assert_eq!(base(&s).padding.left, Some(p), "{i}");
        let hover = state(&s, State::Hover);
        assert_eq!(hover.background, bg(color + 1), "{i}");
        assert_eq!(hover.opacity, Some(n as f32 / 10.), "{i}");
    }
    // They were remembered, or this would test nothing.
    let again = "return build(1, 1)";
    assert_eq!(style(&rt, again), style(&rt, again));

    // Keys that come and go, and a mistake that is corrected.
    for _ in 0..20 {
        let s = style(&rt, "s.p = nil return gpui.ui.div(opts)");
        assert_eq!(base(&s).padding.left, None);
        let s = style(&rt, "s.p = 1 return gpui.ui.div(opts)");
        assert!(base(&s).padding.left.is_some());
        let msg = rt.lua().load("s.p = 'x' gpui.ui.div(opts)").exec();
        assert!(msg.unwrap_err().to_string().contains("invalid length 'x'"));
    }
}

#[test]
fn remembered_styles_equal_parsed_ones() {
    let rt = rt();
    let keys = keys();
    let flags = keys.flags.iter().map(|k| format!("{k} = true"));
    let presets = keys.presets.iter().map(|k| format!("{k} = true"));
    let lengths = keys.lengths.iter().map(|(k, _)| format!("{k} = 3"));
    let colors = keys.colors.iter().map(|k| format!("{k} = 0x123456"));
    let numbers = keys.numbers.iter().map(|(k, kind)| match *kind {
        "font_weight" => format!("{k} = 'bold'"),
        _ => format!("{k} = 1"),
    });
    for entry in flags
        .chain(presets)
        .chain(lengths)
        .chain(colors)
        .chain(numbers)
    {
        let src = format!("return gpui.ui.div({{ style = {{ {entry}, hover = {{ {entry} }} }} }})");
        let parsed = style(&rt, &src);
        for _ in 0..4 {
            style(&rt, &src);
        }
        let remembered = style(&rt, &src);
        assert_eq!(remembered, style(&rt, &src), "{entry}: not remembered");
        assert_ne!(remembered, parsed, "{entry}: remembered at once");
        assert_eq!(base(&remembered), base(&parsed), "{entry}");
        let hover = |s| state(s, State::Hover);
        assert_eq!(hover(&remembered), hover(&parsed), "{entry}");
        assert_eq!(remembered.needs_id(), parsed.needs_id(), "{entry}");
    }
}

#[test]
fn ever_new_styles_are_forgotten() {
    let rt = rt();
    let run = |src: &str| rt.lua().load(src).exec().unwrap();
    run("function add(from) for i = from, from + 50000 do
           gpui.ui.div({ style = { w = i, bg = 1 } })
         end end
         add(0)");
    let used = |rt: &Runtime| {
        rt.lua().gc_collect().unwrap();
        rt.lua().gc_collect().unwrap();
        rt.lua().used_memory()
    };
    let before = used(&rt);
    run("add(100000) add(200000)");
    let after = used(&rt);
    assert!(after < before + 4_000_000, "{before} -> {after} bytes");
    // NaN can't be a table key.
    let msg = rt
        .lua()
        .load("gpui.ui.div({ style = { opacity = 0/0 } })")
        .exec();
    assert!(msg.unwrap_err().to_string().contains("out of range"));
}

#[test]
fn prepared_styles_render_in_every_state() {
    take_reported();
    let cx = TestAppContext::single();
    let rt = rt();
    let script = r#"
        local button = gpui.style({
          size = "40px", hover = { bg = 1 }, active = { bg = 2 }, focus = { bg = 3 },
        })
        clicks = 0
        gpui.api.open_window({ width = 200, height = 200, render = function()
          return gpui.ui.div({ style = gpui.style({ size_full = true, overflow_y_scroll = true }) }, {
            gpui.ui.div({
              id = "button", focusable = true, style = { button, m = "10px" },
              on_click = function() clicks = clicks + 1 end,
            }),
          })
        end })
    "#;
    cx.update(|cx| rt.exec_lua(script, cx)).unwrap();
    cx.run_until_parked();
    let window = cx.windows()[0];
    let mut cx = VisualTestContext::from_window(window, &cx);
    // The size and the margin say where the button is.
    for (x, clicks) in [(5., 0), (45., 1), (55., 1)] {
        let at = gpui::point(gpui::px(x), gpui::px(45.));
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        let n: i64 = rt.lua().globals().get("clicks").unwrap();
        assert_eq!(n, clicks, "click at {x}");
    }
    assert_eq!(take_reported(), Vec::<String>::new());
}
