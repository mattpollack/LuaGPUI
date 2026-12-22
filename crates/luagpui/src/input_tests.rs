//! Headless tests of multi-line inputs, undo and the blinking cursor.
//! `widget_tests.rs` tests what all inputs have in common.

use std::time::Duration;

use gpui::{
    AppContext, ClipboardItem, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent,
    ScrollDelta, ScrollEvent, VisualTestContext, point, px,
};

use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{activate, eval, exec, log, open, value};

/// A focused multi-line input without padding, 20px a line.
fn notes(opts: &str) -> (Runtime, VisualTestContext) {
    open(&format!(
        r#"
        show(function()
          return gpui.ui.div({{
            style = {{ flex = true, flex_col = true, line_height = "20px" }},
            on_key_down = function(ev) log("parent", ev.key) end,
            on_scroll_wheel = function() log("parent scroll") end,
          }}, {{
            gpui.ui.input({{ id = "name", multiline = true, {opts} }}),
            gpui.ui.div({{ style = {{ h = "10px" }}, on_click = function() log("below") end }}),
          }})
        end)
        gpui.api.focus(win, "name")
        "#
    ))
}

/// Types `|` at the cursor, and returns the text without it.
fn cursor(rt: &Runtime, vcx: &mut VisualTestContext) -> String {
    vcx.simulate_keystrokes("|");
    let text = value(rt);
    vcx.simulate_keystrokes("backspace");
    text
}

#[test]
fn enter_adds_lines_and_secondary_enter_submits() {
    let (rt, mut vcx) = notes("on_submit = function(ev) log('submit', ev.value) end");
    vcx.simulate_keystrokes("a enter b shift-enter c");
    assert_eq!(value(&rt), "a\nb\nc");
    log(&rt);
    vcx.simulate_keystrokes("secondary-enter");
    assert_eq!(log(&rt), ["submit a\nb\nc"]);
    vcx.write_to_clipboard(ClipboardItem::new_string("1\r\n2\t3\u{7}".into()));
    vcx.simulate_keystrokes("secondary-a secondary-v");
    assert_eq!(value(&rt), "1\n2 3");
    exec(&rt, &mut vcx, "gpui.api.set_value(win, 'name', 'x\\ny')");
    assert_eq!(value(&rt), "x\ny");

    let (rt, mut vcx) = notes("");
    vcx.simulate_keystrokes("a secondary-enter");
    assert_eq!(value(&rt), "a");
    assert_eq!(log(&rt).last().unwrap(), "parent enter", "it bubbles");
}

#[test]
fn the_cursor_moves_between_lines() {
    let (rt, mut vcx) = notes(r#"value = "one\ntwo three\n\nfour""#);
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(cursor(&rt, &mut vcx), expected, "after {keys}");
    };
    check("up", "one\ntwo three\n|\nfour");
    check("up", "one\n|two three\n\nfour"); // typing resets the column
    check("end", "one\ntwo three|\n\nfour");
    check("up", "one|\ntwo three\n\nfour");
    check("down down down", "one\ntwo three\n\nfou|r"); // through the empty line
    check("up up home", "one\n|two three\n\nfour");
    check("up up", "|one\ntwo three\n\nfour"); // past the first line
    check("down down down down", "one\ntwo three\n\nfour|");
    check("ctrl-home", "|one\ntwo three\n\nfour");
    check("ctrl-end", "one\ntwo three\n\nfour|");
    if cfg!(target_os = "macos") {
        check("cmd-up", "|one\ntwo three\n\nfour");
        check("cmd-down", "one\ntwo three\n\nfour|");
        check("up up cmd-right", "one\ntwo three|\n\nfour");
        check("ctrl-a", "one\n|two three\n\nfour");
    }
    vcx.simulate_keystrokes("ctrl-home down shift-down shift-down backspace");
    assert_eq!(value(&rt), "one\nfour", "shift extends");
    let bubbled = log(&rt);
    assert!(!bubbled.iter().any(|l| l == "parent up"), "{bubbled:?}");
}

#[test]
fn long_lines_wrap() {
    // Six characters fit in a row of the test font, whatever it is.
    let (rt, mut vcx) = notes(r#"value = "aaaa bbbb cccc", style = { w = width or "300px" }"#);
    let width = vcx.update(|window, _| {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let run = style.to_run(1);
        let line = window
            .text_system()
            .shape_line("a".into(), size, &[run], None);
        f32::from(line.width())
    });
    let globals = rt.lua().globals();
    globals.set("width", format!("{}px", width * 6.5)).unwrap();
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(cursor(&rt, &mut vcx), expected, "after {keys}");
    };
    check("up", "aaaa bbbb| cccc");
    check("home", "aaaa |bbbb cccc");
    check("up", "|aaaa bbbb cccc");
    check("down", "aaaa |bbbb cccc");
    check("down", "aaaa bbbb |cccc");
    // The end of a row is before the space it wraps at.
    check("ctrl-home end", "aaaa| bbbb cccc");
    check("down", "aaaa bbbb| cccc");
    // Clicks find the row.
    vcx.simulate_click(point(px(1.), px(30.)), Modifiers::none());
    assert_eq!(cursor(&rt, &mut vcx), "aaaa |bbbb cccc");
}

#[test]
fn the_mouse_selects_across_lines() {
    let (rt, mut vcx) = notes(r#"value = "one\ntwo\nthree""#);
    let (none, left) = (Modifiers::none(), MouseButton::Left);
    vcx.simulate_click(point(px(290.), px(30.)), none);
    assert_eq!(cursor(&rt, &mut vcx), "one\ntwo|\nthree");
    vcx.simulate_mouse_down(point(px(1.), px(50.)), left, none);
    vcx.simulate_mouse_move(point(px(290.), px(10.)), left, none);
    vcx.simulate_mouse_up(point(px(290.), px(10.)), left, none);
    vcx.simulate_keystrokes("-");
    assert_eq!(value(&rt), "one-three");
    exec(
        &rt,
        &mut vcx,
        "gpui.api.set_value(win, 'name', 'a\\nb c\\nd')",
    );
    // A triple click selects the line.
    vcx.simulate_event(MouseDownEvent {
        position: point(px(1.), px(30.)),
        button: left,
        click_count: 3,
        ..Default::default()
    });
    vcx.simulate_keystrokes("x");
    assert_eq!(value(&rt), "a\nx\nd");
}

#[test]
fn rows_set_the_height_and_more_lines_scroll() {
    let below = |rt: &Runtime, vcx: &mut VisualTestContext, y: f32| {
        log(rt);
        vcx.simulate_click(point(px(5.), px(y + 5.)), Modifiers::none());
        assert_eq!(log(rt), ["below"], "the input is {y}px high");
        exec(rt, vcx, "gpui.api.focus(win, 'name')");
    };
    let (rt, mut vcx) = notes("");
    below(&rt, &mut vcx, 60.);
    let (rt, mut vcx) = notes("style = { h = '100px' }");
    below(&rt, &mut vcx, 100.);
    let (rt, mut vcx) = notes(r#"rows = 2, value = "0\n1\n2\n3\n4\n5""#);
    below(&rt, &mut vcx, 40.);

    // The text on the first visible line.
    let top = |rt: &Runtime, vcx: &mut VisualTestContext| {
        vcx.simulate_click(point(px(1.), px(5.)), Modifiers::none());
        let text = cursor(rt, vcx);
        text.chars().nth(text.find('|').unwrap() + 1).unwrap()
    };
    assert_eq!(top(&rt, &mut vcx), '4', "scrolled to the cursor");
    let scroll = |rt: &Runtime, vcx: &mut VisualTestContext, dy: f32| {
        log(rt);
        vcx.simulate_event(ScrollEvent {
            position: point(px(5.), px(5.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        });
        vcx.run_until_parked();
        log(rt)
    };
    assert!(scroll(&rt, &mut vcx, 40.).is_empty(), "no parent scrolls");
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert_eq!(top(&rt, &mut vcx), '2', "a render keeps the position");
    scroll(&rt, &mut vcx, 1000.);
    let at_the_end = scroll(&rt, &mut vcx, 20.);
    assert_eq!(at_the_end, ["parent scroll"]);
    assert_eq!(top(&rt, &mut vcx), '0');
    vcx.simulate_keystrokes("pagedown pagedown pagedown");
    assert_eq!(top(&rt, &mut vcx), '2', "the cursor is on the last line, 3");
    assert!(take_reported().is_empty());
}

#[test]
fn undo_and_redo() {
    let (rt, mut vcx) = open(
        r#"
        draft = "start"
        show(function()
          return gpui.ui.input({ id = "name", value = draft,
            on_change = function(ev) draft = ev.value; log(ev.value) end })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(value(&rt), expected, "after {keys}");
    };
    check("secondary-z", "start"); // the initial text is not an edit
    check("a b c", "startabc");
    check("secondary-z", "start"); // a run is one step
    check("secondary-z", "start");
    check("secondary-shift-z", "startabc");
    check("secondary-shift-z", "startabc");
    check("backspace backspace", "starta");
    check("left x y", "startxya");
    check("secondary-z", "starta"); // moving starts a new step
    check("secondary-z", "startabc");
    check("secondary-z", "start");
    check("secondary-shift-z secondary-shift-z", "starta");
    check("secondary-z q", "startabcq");
    check("secondary-shift-z", "startabcq"); // an edit ends the redos
    check("home delete delete secondary-z", "startabcq");
    // Replacing the selection, and getting it back.
    check("secondary-a z z secondary-z y", "y");
    check("secondary-z secondary-z", "startabc");
    log(&rt);
    check("secondary-z", "start");
    assert_eq!(log(&rt), ["start"], "on_change is called");

    // A pause starts a new step.
    vcx.simulate_keystrokes("a");
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.simulate_keystrokes("b secondary-z");
    assert_eq!(value(&rt), "starta");

    // Text from Lua ends the history.
    exec(&rt, &mut vcx, "draft = 'other'; gpui.api.notify(win)");
    vcx.simulate_keystrokes("secondary-z");
    assert_eq!(value(&rt), "other");
}

#[test]
fn undo_in_many_lines_and_with_an_ime() {
    let (rt, mut vcx) = notes("");
    vcx.simulate_keystrokes("a b enter c d");
    vcx.simulate_keystrokes("secondary-z");
    assert_eq!(value(&rt), "ab\n");
    vcx.simulate_keystrokes("secondary-z");
    assert_eq!(value(&rt), "ab");

    let view = rt.shared.borrow().windows[&1].upgrade().unwrap();
    let input = vcx.read_entity(&view, |view, _| view.input("name").unwrap());
    vcx.simulate_keystrokes("left");
    vcx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "k", None, window, cx);
            input.replace_and_mark_text_in_range(None, "か", None, window, cx);
            input.replace_text_in_range(None, "蚊", window, cx);
        });
    });
    vcx.run_until_parked();
    assert_eq!(value(&rt), "a蚊b");
    vcx.simulate_keystrokes("secondary-z");
    assert_eq!(value(&rt), "ab", "a composition is one step");
    vcx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(value(&rt), "a蚊b");
}

#[test]
fn the_cursor_blinks_without_calling_lua() {
    let (rt, mut vcx) = notes("");
    let view = rt.shared.borrow().windows[&1].upgrade().unwrap();
    let input = vcx.read_entity(&view, |view, _| view.input("name").unwrap());
    let on = |vcx: &mut VisualTestContext| vcx.read_entity(&input, |input, _| input.cursor_on());
    let wait = |vcx: &mut VisualTestContext, ms| {
        vcx.executor().advance_clock(Duration::from_millis(ms));
        vcx.run_until_parked();
    };
    activate(&mut vcx);
    let before: i64 = eval(&rt, "return renders");
    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.push(on(&mut vcx));
        wait(&mut vcx, 500);
    }
    assert_eq!(seen, [true, false, true, false]);
    assert_eq!(eval::<i64>(&rt, "return renders"), before);

    // Typing shows it, and starts over.
    wait(&mut vcx, 500);
    assert!(!on(&mut vcx));
    vcx.simulate_keystrokes("a");
    wait(&mut vcx, 400);
    assert!(on(&mut vcx));

    // Without the focus nothing blinks.
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    wait(&mut vcx, 600);
    assert!(on(&mut vcx));
}

#[test]
fn multiline_options_are_checked() {
    let rt = Runtime::new(None).unwrap();
    for (call, message) in [
        ("{ multiline = 1 }", "opts.multiline has the wrong type"),
        ("{ multiline = true, rows = 0 }", "opts.rows must be"),
        ("{ multiline = true, rows = 1.5 }", "opts.rows must be"),
        ("{ rows = 2 }", "opts.rows needs multiline = true"),
    ] {
        let err = rt.lua().load(format!("gpui.ui.input({call})")).exec();
        let err = err.unwrap_err().to_string();
        assert!(err.contains(message), "{call}: {err}");
    }
}
