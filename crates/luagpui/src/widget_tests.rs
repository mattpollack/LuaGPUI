//! Headless tests of `gpui.ui.input` and `gpui.ui.list`.

use gpui::{
    ClipboardItem, Modifiers, MouseButton, MouseDownEvent, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px,
};

use crate::runtime::{Runtime, take_reported};

/// Runs `script` (which has `log` and `show`) and returns the runtime and the
/// window it opened.
pub(crate) fn open(script: &str) -> (Runtime, VisualTestContext) {
    open_with(script, |_| Ok(()))
}

/// The same after `setup`, which may add things of a host.
pub(crate) fn open_with(
    script: &str,
    setup: impl FnOnce(&mlua::Lua) -> mlua::Result<()>,
) -> (Runtime, VisualTestContext) {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    setup(rt.lua()).unwrap();
    rt.lua()
        .load(
            r##"
            lines, renders = {}, 0
            function log(...)
              local t = { ... }
              for i = 1, select("#", ...) do t[i] = tostring(t[i]) end
              lines[#lines + 1] = table.concat(t, " ")
            end
            -- Opens a 300x200 window showing build(), counting renders.
            function show(build)
              win = gpui.api.open_window({ width = 300, height = 200, render = function()
                renders = renders + 1
                return build()
              end })
            end
            "##,
        )
        .exec()
        .unwrap();
    cx.update(|cx| rt.exec_lua(script, cx)).unwrap();
    cx.run_until_parked();
    let vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    (rt, vcx)
}

/// Focus events and blinking need an active window, which test windows aren't.
pub(crate) fn activate(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
}

pub(crate) fn log(rt: &Runtime) -> Vec<String> {
    rt.lua()
        .load("local l = lines; lines = {}; return l")
        .eval()
        .unwrap()
}

pub(crate) fn eval<T: mlua::FromLuaMulti>(rt: &Runtime, chunk: &str) -> T {
    rt.lua().load(chunk).eval().unwrap()
}

pub(crate) fn exec(rt: &Runtime, vcx: &mut VisualTestContext, chunk: &str) {
    vcx.update(|_, cx| rt.exec_lua(chunk, cx)).unwrap();
    vcx.run_until_parked();
}

pub(crate) fn value(rt: &Runtime) -> String {
    eval(rt, "return gpui.api.get_value(win, 'name')")
}

/// An uncontrolled, focused input `name`, which starts as "héllo wörld".
const UNCONTROLLED: &str = r#"
    show(function()
      return not gone and gpui.ui.input({
        id = "name", value = "héllo wörld", placeholder = "Name",
        style = { w = "200px", focus = { bg = 0x222222 } },
        on_change = function(ev) log("change", ev.value) end,
        on_submit = function(ev) log("submit", ev.value) end,
      }) or "gone"
    end)
    gpui.api.focus(win, "name")
"#;

#[test]
fn typing_changes_and_enter_submits() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ on_key_down = function(ev) log("parent", ev.key) end }, {
            gpui.ui.input({ id = "name",
              on_change = function(ev) log("change", ev.value) end,
              on_submit = function(ev) log("submit", ev.value) end,
              on_key_down = function(ev) if ev.key == "backspace" then log("own") end end,
              on_click = function() log("click") end }),
          })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    let before: i64 = eval(&rt, "return renders");
    vcx.simulate_keystrokes("h i");
    assert_eq!(
        log(&rt),
        ["parent h", "change h", "parent i", "change hi"],
        "typed keys bubble"
    );
    assert!(eval::<i64>(&rt, "return renders") > before);
    vcx.simulate_keystrokes("space tab backspace backspace enter");
    assert_eq!(
        log(&rt),
        [
            "parent space",
            "change hi ",
            "parent tab",
            "own",
            "change hi",
            "own",
            "change h",
            "submit h"
        ],
        "handled keys don't bubble, and space is not a click"
    );
    assert_eq!(value(&rt), "h");
    assert!(take_reported().is_empty());
}

#[test]
fn editing_keys_move_select_and_delete() {
    let (rt, mut vcx) = open(UNCONTROLLED);
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(value(&rt), expected, "after {keys}");
    };
    check("left x", "héllo wörlxd");
    check("home delete delete", "llo wörlxd"); // é is one character
    check("end left backspace", "llo wörld");
    check("shift-left shift-left z", "llo wözd");
    check("shift-home backspace", "d");
    check("shift-end q", "q");
    check("a b c left left right right y", "qabcy");
    check("secondary-a k", "k");
    check("a b shift-left shift-left left z", "kzab"); // collapses to the start
    check("shift-right shift-right right y", "kzaby"); // ... or the end
    check("secondary-a secondary-c end secondary-v", "kzabykzaby");
    check("shift-home secondary-x", "");
    check("secondary-v", "kzabykzaby");
    check("home backspace", "kzabykzaby");
    if cfg!(target_os = "macos") {
        check("secondary-a o n e space t w o", "one two");
        check("alt-left x", "one xtwo");
        check("alt-backspace", "one two");
        check("alt-left alt-delete", " two");
        check("cmd-right cmd-backspace", "");
    }
    vcx.write_to_clipboard(ClipboardItem::new_string("a\r\nb\u{7}\tc".into()));
    vcx.simulate_keystrokes("secondary-a secondary-v");
    assert_eq!(value(&rt), "a b c", "pasted text fits on one line");
}

#[test]
fn the_mouse_focuses_and_selects() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.input({ id = "name", value = "one two", style = { w = "200px", p = 2 } })
        end)
        "#,
    );
    let (y, none, left) = (px(16.), Modifiers::none(), MouseButton::Left);
    vcx.simulate_click(point(px(2.), y), none);
    vcx.simulate_input("x");
    assert_eq!(value(&rt), "xone two");
    vcx.simulate_click(point(px(195.), y), none);
    vcx.simulate_input("y");
    assert_eq!(value(&rt), "xone twoy");
    // Drag from the end past the left edge, out of the element.
    vcx.simulate_mouse_down(point(px(195.), y), left, none);
    vcx.simulate_mouse_move(point(px(50.), y), left, none);
    vcx.simulate_mouse_move(point(px(1.), px(150.)), left, none);
    vcx.simulate_mouse_up(point(px(1.), px(150.)), left, none);
    vcx.simulate_mouse_move(point(px(195.), y), None, none);
    vcx.simulate_input("z");
    assert_eq!(value(&rt), "z");
    // Double-click selects a word.
    vcx.simulate_input(" two");
    vcx.simulate_event(MouseDownEvent {
        position: point(px(195.), y),
        button: left,
        click_count: 2,
        ..Default::default()
    });
    vcx.simulate_input("w");
    assert_eq!(value(&rt), "z w");
    vcx.simulate_keystrokes("secondary-a backspace");
    // Shift-click extends.
    vcx.simulate_input("abc");
    vcx.simulate_click(point(px(1.), y), Modifiers::shift());
    vcx.simulate_input("q");
    assert_eq!(value(&rt), "q");
}

#[test]
fn long_text_scrolls_to_the_cursor() {
    let (rt, mut vcx) = open(
        r#"
        show(function() return gpui.ui.input({ id = "name", style = { w = "100px" } }) end)
        gpui.api.focus(win, "name")
        gpui.api.set_value(win, "name", ("a"):rep(200))
        "#,
    );
    vcx.simulate_click(point(px(1.), px(5.)), Modifiers::none());
    vcx.simulate_input("X");
    let at = value(&rt).find('X').unwrap();
    assert!(at > 150 && at < 200, "the end of the text was shown: {at}");
    vcx.simulate_keystrokes("home");
    vcx.simulate_click(point(px(1.), px(5.)), Modifiers::none());
    vcx.simulate_input("Y");
    assert_eq!(value(&rt).find('Y'), Some(0), "home scrolls back");
}

#[test]
fn get_value_and_set_value() {
    let (rt, mut vcx) = open(&format!(
        "{UNCONTROLLED} gpui.api.set_value(win, 'name', 'early')
         log(gpui.api.get_value(win, 'name'))"
    ));
    assert_eq!(log(&rt), ["early"], "readable at once");
    assert_eq!(value(&rt), "early", "applied to the first render");

    exec(
        &rt,
        &mut vcx,
        "gpui.api.set_value(win, 'name', 'a\\nb'); log(gpui.api.get_value(win, 'name'))",
    );
    assert_eq!(log(&rt), ["a b"], "no on_change");
    vcx.simulate_input("c");
    assert_eq!(log(&rt), ["change a bc"], "the cursor is at the end");

    // The text survives renders, but not the input's removal.
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert_eq!(value(&rt), "a bc");
    exec(&rt, &mut vcx, "gone = true; gpui.api.notify(win)");
    assert!(eval::<bool>(
        &rt,
        "return gpui.api.get_value(win, 'name') == nil"
    ));
    exec(&rt, &mut vcx, "gone = false; gpui.api.notify(win)");
    assert_eq!(value(&rt), "héllo wörld");
    assert!(take_reported().is_empty());

    exec(&rt, &mut vcx, "gpui.api.set_value(win, 'nope', 'x')");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no input 'nope'"));
    let err = rt.lua().load("gpui.api.get_value(9, 'name')").exec();
    assert!(err.unwrap_err().to_string().contains("no window 9"));
}

#[test]
fn set_value_from_on_change_filters_input() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.input({ id = "name", on_change = function(ev)
            gpui.api.set_value(win, "name", (ev.value:gsub("%D", "")))
          end })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    vcx.simulate_input("1a2");
    assert_eq!(value(&rt), "12");
}

#[test]
fn a_different_value_replaces_the_text() {
    let (rt, mut vcx) = open(
        r#"
        draft = "ab"
        show(function()
          return gpui.ui.input({ id = "name", value = draft,
            on_change = function(ev) draft = ev.value end,
            on_submit = function() draft = "" end })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    // Echoing the text back leaves the cursor alone.
    vcx.simulate_keystrokes("home x y");
    assert_eq!(value(&rt), "xyab");
    vcx.simulate_keystrokes("enter");
    assert_eq!(value(&rt), "", "cleared by on_submit");
    vcx.simulate_input("n");
    assert_eq!(value(&rt), "n");
    exec(&rt, &mut vcx, "draft = 'new'; gpui.api.notify(win)");
    assert_eq!(value(&rt), "new");

    // The same value again is not news: the user's edit stays.
    let (rt, mut vcx) = open(UNCONTROLLED);
    vcx.simulate_input("!");
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert_eq!(value(&rt), "héllo wörld!");
}

#[test]
fn an_ime_composes_text() {
    use gpui::{AppContext, EntityInputHandler};
    let (rt, mut vcx) = open(UNCONTROLLED);
    let view = rt.shared.borrow().windows[&1].upgrade().unwrap();
    let input = vcx.read_entity(&view, |view, _| view.input("name").unwrap());
    vcx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(Some(0..5), "か", Some(1..1), window, cx);
            assert_eq!(input.marked_text_range(window, cx), Some(0..1));
            input.replace_and_mark_text_in_range(None, "かん", Some(0..2), window, cx);
            let selection = input.selected_text_range(false, window, cx).unwrap();
            assert_eq!(selection.range, 0..2);
        });
    });
    vcx.run_until_parked();
    assert_eq!(value(&rt), "かん wörld");
    vcx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(None, "漢𠮷", window, cx);
            assert_eq!(input.marked_text_range(window, cx), None);
            // 𠮷 is two UTF-16 units.
            let selection = input.selected_text_range(false, window, cx).unwrap();
            assert_eq!(selection.range, 3..3);
        });
    });
    vcx.run_until_parked();
    assert_eq!(value(&rt), "漢𠮷 wörld");
    assert_eq!(log(&rt).last().unwrap(), "change 漢𠮷 wörld");
}

#[test]
fn key_bindings_can_exclude_inputs() {
    let (rt, mut vcx) = open(
        r#"
        gpui.keymap.set("App && !Input", "j", function() log("j") end)
        gpui.keymap.set("Input", "escape", function() log("escape") end)
        show(function()
          return gpui.ui.div({ key_context = "App" }, {
            gpui.ui.input({ id = "name" }),
            gpui.ui.div({ id = "other", focusable = true }),
          })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    vcx.simulate_keystrokes("j escape");
    assert_eq!(value(&rt), "j");
    assert_eq!(log(&rt), ["escape"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'other')");
    vcx.simulate_keystrokes("j");
    assert_eq!(log(&rt), ["j"]);
}

/// 100k rows of 20px in a 200px window. `seen` records the rows asked for.
const BIG_LIST: &str = r#"
    count, seen, calls = 100000, {}, 0
    show(function()
      seen, calls = {}, 0
      return gpui.ui.list({
        id = "rows", count = count, item_height = "20px", style = { size_full = true },
        render_item = function(i)
          seen[i] = true
          calls = calls + 1
          return gpui.ui.div({ on_click = function() log("click", i) end,
                               style = { size_full = true } }, { "row " .. i })
        end,
      })
    end)
    -- The rows asked for, without row 1, which is always measured.
    function range()
      local lo, hi
      for i in pairs(seen) do
        if i > 1 then lo, hi = math.min(lo or i, i), math.max(hi or i, i) end
      end
      return lo, hi
    end
"#;

#[test]
fn a_big_list_renders_only_visible_rows() {
    let (rt, mut vcx) = open(BIG_LIST);
    let range = |rt: &Runtime| eval::<(i64, i64)>(rt, "return range()");
    assert_eq!(range(&rt), (2, 10));
    let calls: i64 = eval(&rt, "return calls");
    assert!((10..=12).contains(&calls), "{calls} calls for 10 rows");

    vcx.simulate_event(ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-1000.))),
        ..Default::default()
    });
    vcx.run_until_parked();
    assert_eq!(range(&rt), (51, 60), "the wheel scrolls");
    assert!(eval::<i64>(&rt, "return calls") <= 12);

    vcx.simulate_click(point(px(50.), px(30.)), Modifiers::none());
    assert_eq!(log(&rt), ["click 52"]);
    assert_eq!(range(&rt), (51, 60), "the position survives renders");

    // A list that shrinks scrolls back into view.
    exec(&rt, &mut vcx, "count = 3; gpui.api.notify(win)");
    assert_eq!(range(&rt), (2, 3));
    vcx.simulate_click(point(px(50.), px(30.)), Modifiers::none());
    assert_eq!(log(&rt), ["click 2"]);
    exec(&rt, &mut vcx, "count = 0; gpui.api.notify(win)");
    assert_eq!(eval::<i64>(&rt, "return calls"), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn scroll_to_moves_the_list() {
    let (rt, mut vcx) = open(&format!("{BIG_LIST} gpui.api.scroll_to(win, 'rows', 500)"));
    let mut check = |call: &str, expected: (i64, i64)| {
        if !call.is_empty() {
            exec(&rt, &mut vcx, &format!("gpui.api.scroll_to(win, {call})"));
        }
        let range = eval::<(i64, i64)>(&rt, "return range()");
        assert_eq!(range, expected, "scroll_to {call}");
    };
    check("", (491, 500)); // requested before the window existed
    check("'rows', 495", (491, 500)); // visible already
    check("'rows', 400", (400, 409));
    check("'rows', 405, { align = 'top' }", (405, 414));
    check("'rows', 1000, { align = 'bottom' }", (991, 1000));
    check("'rows', 2000, { align = 'center' }", (1995, 2005));
    check("'rows', 999999", (99991, 100000));
    check("'rows', 1", (2, 10));
    assert!(take_reported().is_empty());

    // Rows added by the same callback can be scrolled to.
    exec(
        &rt,
        &mut vcx,
        "count = count + 5; gpui.api.scroll_to(win, 'rows', count)",
    );
    assert_eq!(eval::<(i64, i64)>(&rt, "return range()"), (99996, 100005));

    exec(&rt, &mut vcx, "gpui.api.scroll_to(win, 'nope', 1)");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no list or scrolling element 'nope'"));
    for (call, message) in [
        ("win, 'rows', 0", "index must be 1 or more"),
        ("win, 'rows', 1, { align = 'x' }", "unknown align 'x'"),
        ("win, 'rows', 1, { foo = 1 }", "unknown option 'foo'"),
        ("9, 'rows', 1", "no window 9"),
    ] {
        let err = rt.lua().load(format!("gpui.api.scroll_to({call})")).exec();
        let err = err.unwrap_err().to_string();
        assert!(err.contains(message), "{err}");
    }
}

#[test]
fn rows_keep_state_and_survive_errors() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.list({ id = "rows", count = 1000, style = { size_full = true },
            render_item = function(i)
              if i == 3 and broken then error("row failed") end
              if i == 4 then return nil end
              if i == 2 then return gpui.ui.input({ id = "name", style = { h = "20px" } }) end
              return gpui.ui.div({ style = { h = "20px" } }, { "row " .. i })
            end })
        end)
        gpui.api.focus(win, "name")
        gpui.api.set_value(win, "name", "x")
        "#,
    );
    vcx.simulate_input("ab");
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    vcx.simulate_input("c");
    assert_eq!(value(&rt), "xabc", "an input in a row keeps text and focus");
    assert!(take_reported().is_empty());

    exec(&rt, &mut vcx, "broken = true; gpui.api.notify(win)");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("render_item(3) of list rows"));
    assert!(errors[0].contains("row failed"));
    assert_eq!(value(&rt), "xabc");

    // Rows without any height don't make gpui ask for all of them.
    let (rt, _vcx) = open(
        r#"
        calls = 0
        show(function()
          return gpui.ui.list({ count = 100000, style = { size_full = true },
            render_item = function() calls = calls + 1 end })
        end)
        "#,
    );
    assert!(eval::<i64>(&rt, "return calls") < 1000);
}

#[test]
fn bad_options_are_errors() {
    let rt = Runtime::new(None).unwrap();
    for (call, message) in [
        ("input({ value = {} })", "opts.value has the wrong type"),
        (
            "input({ on_change = 1 })",
            "opts.on_change has the wrong type",
        ),
        (
            "input({ tab_index = 'x' })",
            "opts.tab_index has the wrong type",
        ),
        (
            "input({ tab_stop = 1 })",
            "opts.tab_stop has the wrong type",
        ),
        ("input({ valeu = 'x' })", "input: unknown option 'valeu'"),
        (
            "list({ count = 1 })",
            "opts.render_item (function) is required",
        ),
        (
            "list({ render_item = print })",
            "opts.count (integer) is required",
        ),
        (
            "list({ count = 1.5 })",
            "opts.count must be an integer >= 0",
        ),
        ("list({ count = -1 })", "opts.count must be an integer >= 0"),
        ("list({ item_height = 'tall' })", "opts.item_height"),
        (
            "list({ item_height = true })",
            "opts.item_height has the wrong type",
        ),
    ] {
        let err = rt.lua().load(format!("gpui.ui.{call}")).exec();
        let err = err.unwrap_err().to_string();
        assert!(err.contains(message), "{call}: {err}");
    }
}
