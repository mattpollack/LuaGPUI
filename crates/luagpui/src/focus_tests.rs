//! Headless tests of `gpui.api.focus`, tab navigation, `on_focus`/`on_blur`
//! and `ev:stop_propagation()`.

use gpui::{
    AnyWindowHandle, App, Keystroke, Modifiers, MouseButton, ScrollDelta, ScrollEvent,
    VisualTestContext, point, px,
};

use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{activate, eval, exec, log, open, value};

/// Sends keystrokes one after the other, as the platform does while no frame is
/// drawn in between. (gpui's test helpers draw after each one.)
fn keys_without_frames(vcx: &mut VisualTestContext, keys: &'static str) {
    fn send(mut keys: std::str::Split<'static, char>, window: AnyWindowHandle, cx: &mut App) {
        let Some(key) = keys.next() else { return };
        let key = Keystroke::parse(key).unwrap();
        let sent = window.update(cx, |_, window, cx| window.dispatch_keystroke(key, cx));
        sent.unwrap();
        // Runs after what this key deferred, but before any draw.
        cx.defer(move |cx| send(keys, window, cx));
    }
    vcx.update(|window, cx| {
        let window = window.window_handle();
        cx.defer(move |cx| send(keys.split(' '), window, cx));
    });
    vcx.run_until_parked();
}

const FILTER: &str = r#"
    show(function()
      return gpui.ui.div({ id = "root", focusable = true, key_context = "App" }, {
        gpui.ui.input({ id = "name" }),
        prompt and gpui.ui.input({ id = "prompt" }),
      })
    end)
    gpui.keymap.set("App && !Input", "/", function() gpui.api.focus(win, "name") end)
    gpui.keymap.set("App && !Input", ":", function()
      prompt = true
      gpui.api.focus(win, "prompt")
    end)
    gpui.keymap.set("Input", "escape", function() gpui.api.focus(win, "root") end)
    gpui.api.focus(win, "root")
"#;

#[test]
fn a_key_right_after_focus_goes_to_the_new_element() {
    let (rt, mut vcx) = open(FILTER);
    keys_without_frames(&mut vcx, "/ x y");
    assert_eq!(value(&rt), "xy");
    // Away and back.
    keys_without_frames(&mut vcx, "escape / z");
    assert_eq!(value(&rt), "xyz");
    // Later calls win, and so does tab.
    exec(
        &rt,
        &mut vcx,
        "gpui.api.focus(win, 'name'); gpui.api.focus(win, 'root')",
    );
    keys_without_frames(&mut vcx, "/ tab /");
    vcx.simulate_keystrokes("a");
    assert_eq!(value(&rt), "xyza");
    // An element that doesn't exist yet still gets the focus, once it does.
    vcx.simulate_keystrokes("escape : q");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'prompt')"),
        "q"
    );
    assert!(take_reported().is_empty());
}

#[test]
fn focus_follows_an_id_that_moves_in_the_same_update() {
    let (rt, mut vcx) = open(
        r#"
        Box = gpui.component({ render = function(self)
          return gpui.ui.input({ id = "name" })
        end })
        key = "a"
        show(function() return gpui.ui.div({}, { not gone and Box({ key = key }) }) end)
        "#,
    );
    // The input that has the focus at first is not in the next frame.
    exec(
        &rt,
        &mut vcx,
        "key = 'b'; gpui.api.notify(win); gpui.api.focus(win, 'name')",
    );
    vcx.simulate_input("x");
    assert_eq!(value(&rt), "x");
    assert!(take_reported().is_empty());
    exec(
        &rt,
        &mut vcx,
        "gone = true; gpui.api.notify(win); gpui.api.focus(win, 'name')",
    );
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no focusable element 'name'"));
}

/// Boxes that log the keys they get.
const BOXES: &str = r#"
    function box(id, opts)
      opts = opts or {}
      opts.id = id
      if opts.focusable == nil and not opts.tab_index then opts.focusable = true end
      opts.on_key_down = function(ev)
        if ev.key == "x" then log(id) end
        if ev.key == "tab" and stop then ev:stop_propagation() end
      end
      opts.style = { h = "20px" }
      return gpui.ui.div(opts)
    end
"#;

#[test]
fn tab_moves_through_the_tab_order() {
    let (rt, mut vcx) = open(&format!(
        r#"{BOXES}
        Part = gpui.component({{ render = function() return box("part") end }})
        show(function()
          return gpui.ui.div({{}}, {{
            box("late", {{ tab_index = 5 }}),
            box("a"),
            gpui.ui.div({{}}, {{ gpui.ui.input({{ id = "name", on_key_down = function(ev)
              if ev.key == "x" then log("name") end end }}) }}),
            box("skipped", {{ tab_stop = false }}),
            box("never", {{ focusable = false, tab_index = 1 }}),
            Part({{}}),
            box("first", {{ tab_index = -1 }}),
          }})
        end)"#
    ));
    // With nothing focused, tab goes to the first element.
    vcx.simulate_keystrokes("tab x tab x tab x tab x tab x tab x");
    assert_eq!(log(&rt), ["first", "a", "name", "part", "late", "first"]);
    vcx.simulate_keystrokes("shift-tab x shift-tab x shift-tab x");
    assert_eq!(log(&rt), ["late", "part", "name"]);
    assert_eq!(value(&rt), "xx", "tab types nothing");
    // It goes on from an element that it skips.
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'skipped')");
    vcx.simulate_keystrokes("x tab x");
    assert_eq!(log(&rt), ["skipped", "part"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    vcx.simulate_keystrokes("shift-tab x ctrl-tab x");
    assert_eq!(log(&rt), ["late", "late"], "other modifiers don't count");

    // A handler can keep tab to itself, and a key binding wins.
    exec(&rt, &mut vcx, "stop = true");
    vcx.simulate_keystrokes("tab x");
    assert_eq!(log(&rt), ["late"]);
    exec(
        &rt,
        &mut vcx,
        "stop = false; gpui.keymap.set('global', 'tab', function() log('bound') end)",
    );
    vcx.simulate_keystrokes("tab x shift-tab x");
    assert_eq!(log(&rt), ["bound", "late", "part"]);
    assert!(take_reported().is_empty());
}

#[test]
fn focus_and_blur_handlers_run() {
    let (rt, mut vcx) = open(
        r#"
        local function handlers(id)
          return {
            id = id, focusable = true, value = id == "name" and "text" or nil,
            on_focus = function(ev) focused = id; log("focus", id, ev.value); return answer end,
            on_blur = function(ev) focused = nil; log("blur", id, ev.value); return answer end,
          }
        end
        show(function()
          return gpui.ui.div({}, {
            not gone and gpui.ui.div(handlers("a")), gpui.ui.div(handlers("b")),
            gpui.ui.input(handlers("name")),
          })
        end)
        gpui.api.focus(win, "a")
        "#,
    );
    activate(&mut vcx);
    assert_eq!(log(&rt), ["focus a nil"]);
    vcx.simulate_keystrokes("tab");
    assert_eq!(log(&rt), ["blur a nil", "focus b nil"]);
    // Blur first, whatever the order in the tree is.
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(log(&rt), ["blur b nil", "focus a nil"]);
    assert_eq!(eval::<String>(&rt, "return focused"), "a");
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'name')");
    assert_eq!(log(&rt), ["blur a nil", "focus name text"]);

    // The usual re-render rule.
    let renders = || eval::<i64>(&rt, "return renders");
    exec(&rt, &mut vcx, "answer = false");
    let before = renders();
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'b')");
    assert_eq!(renders(), before);
    exec(&rt, &mut vcx, "answer = nil; gpui.api.focus(win, 'a')");
    assert_eq!(renders(), before + 1, "blur and focus share a frame");
    log(&rt);

    // An element that a render leaves out loses the focus too.
    exec(&rt, &mut vcx, "gone = true; gpui.api.notify(win)");
    assert_eq!(log(&rt), ["blur a nil"]);
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert!(log(&rt).is_empty());

    // So does the focused element of a window that is not active any more.
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'b')");
    log(&rt);
    vcx.deactivate_window();
    assert_eq!(log(&rt), ["blur b nil"]);
    assert!(take_reported().is_empty());
}

#[test]
fn stop_propagation_keeps_events_from_the_parents() {
    let (rt, mut vcx) = open(
        r#"
        local function handlers(name, opts)
          for _, on in ipairs({ "on_click", "on_mouse_down", "on_mouse_up", "on_mouse_move",
                                "on_scroll_wheel", "on_key_down", "on_key_up" }) do
            opts[on] = function(ev)
              if name == "child" and stop and on ~= "on_click" then ev:stop_propagation() end
              for key in pairs(ev) do assert(key ~= "stop_propagation") end
              log(name, on)
            end
          end
          return opts
        end
        show(function()
          return gpui.ui.div(handlers("parent", { id = "parent", focusable = true,
                                                  style = { size_full = true } }), {
            gpui.ui.div(handlers("child", { id = "child", focusable = true, style = { h = "50px" } })),
          })
        end)
        "#,
    );
    let at = point(px(10.), px(10.));
    let events = |vcx: &mut VisualTestContext| {
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        vcx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-4.))),
            ..Default::default()
        });
        vcx.simulate_keystrokes("k");
        vcx.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse("k").unwrap(),
        });
        log(&rt)
    };
    let all = events(&mut vcx);
    let parents = all.iter().filter(|l| l.starts_with("parent")).count();
    assert_eq!((all.len(), parents), (14, 7), "events bubble: {all:?}");

    exec(&rt, &mut vcx, "stop = true; gpui.api.focus(win)");
    let mut stopped = events(&mut vcx);
    stopped.sort();
    // The keys show that the click still focused the child.
    assert_eq!(
        stopped,
        [
            "child on_click",
            "child on_key_down",
            "child on_key_up",
            "child on_mouse_down",
            "child on_mouse_move",
            "child on_mouse_up",
            "child on_scroll_wheel",
        ]
    );
    assert!(take_reported().is_empty());
}

#[test]
fn stop_propagation_keeps_a_key_from_the_input() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ on_key_down = function(ev) log("parent", ev.key) end }, {
            gpui.ui.input({ id = "name", on_key_down = function(ev)
              if ev.key == "x" or ev.key == "backspace" then ev:stop_propagation() end
            end }),
          })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    vcx.simulate_keystrokes("a x b backspace");
    assert_eq!(value(&rt), "ab");
    assert_eq!(log(&rt), ["parent a", "parent b"]);
}

#[test]
fn form_example_works() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cx = gpui::TestAppContext::single();
    let rt = Runtime::new(Some(&examples)).unwrap();
    cx.update(|cx| rt.exec_file(&examples.join("form.lua"), cx))
        .unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    activate(&mut vcx);
    let texts = || {
        let text = |id| eval::<String>(&rt, &format!("return gpui.api.get_value(1, '{id}')"));
        [text("name"), text("email"), text("notes")]
    };
    vcx.simulate_keystrokes("A d a tab a @ b tab o n e enter t w o secondary-enter");
    assert_eq!(texts(), ["Ada", "a@b", "one\ntwo"], "a@b is no address");
    // The cursor is in the wrong field, at its end. Then on to "Send".
    vcx.simulate_keystrokes(". c tab tab");
    assert_eq!(texts()[1], "a@b.c");
    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    assert_eq!(texts(), ["", "", ""], "sent");
    vcx.simulate_keystrokes("B");
    assert_eq!(texts()[0], "B", "ready for the next one");
    assert!(take_reported().is_empty());
}

#[test]
fn chat_example_works() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cx = gpui::TestAppContext::single();
    let rt = Runtime::new(Some(&examples)).unwrap();
    cx.update(|cx| rt.exec_file(&examples.join("chat.lua"), cx))
        .unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    activate(&mut vcx);
    let draft = || eval::<String>(&rt, "return gpui.api.get_value(1, 'draft')");
    vcx.simulate_keystrokes("tab h i enter");
    assert_eq!(draft(), "", "sent");
    vcx.simulate_keystrokes("y o enter");
    assert_eq!(draft(), "yo", "not while the answer is being written");
    for _ in 0..120 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(40));
        cx.run_until_parked();
    }
    vcx.simulate_keystrokes("enter");
    assert_eq!(draft(), "", "the answer is complete");
    assert!(take_reported().is_empty());
}

/// A window with a key binding that creates what `set_value` and `scroll_to`
/// name, in the same callback.
const LATE: &str = r#"
    show(function()
      return gpui.ui.div({ id = "root", focusable = true, key_context = "App",
                           style = { size_full = true } }, {
        gpui.ui.input({ id = "name" }),
        made and gpui.ui.input({ id = "late" }),
        made and gpui.ui.list({ id = "rows", count = 100, item_height = "20px",
                                style = { h = "100px" },
                                render_item = function(i) seen = i; return "row " .. i end }),
        made and Late({ shown = true }),
      })
    end)
    gpui.keymap.set("App", "m", function()
      made = true
      gpui.api.set_value(win, "late", "hi")
      gpui.api.scroll_to(win, "rows", 50)
    end)
    gpui.api.focus(win, "root")
"#;

#[test]
fn set_value_and_scroll_to_wait_for_an_element_that_a_key_creates() {
    let (rt, mut vcx) = open(&format!(
        "Late = gpui.component({{ render = function() return gpui.ui.input({{ id = 'inner' }}) end }})\n{LATE}"
    ));
    keys_without_frames(&mut vcx, "m x");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'late')"),
        "hi"
    );
    assert!(eval::<i64>(&rt, "return seen") >= 50, "scrolled");
    let errors = take_reported();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn set_value_for_an_element_the_next_render_adds() {
    let (rt, mut vcx) = open(&format!(
        "Late = gpui.component({{ render = function() return gpui.ui.input({{ id = 'inner' }}) end }})\n{LATE}"
    ));
    exec(
        &rt,
        &mut vcx,
        "made = true; gpui.api.set_value(win, 'late', 'hi')",
    );
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'late')"),
        "hi"
    );
    let errors = take_reported();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn another_windows_frame_does_not_drop_a_pending_call() {
    let rt = Runtime::new(None).unwrap();
    rt.shared.borrow_mut().alloc_window();
    rt.shared.borrow_mut().alloc_window();
    rt.lua()
        .load("gpui.api.set_value(1, 'late', 'hi') gpui.api.scroll_to(1, 'rows', 5)")
        .exec()
        .unwrap();
    let report = || {
        crate::input::report_unapplied(&rt.shared, 1);
        crate::list::report_unapplied(&rt.shared, 1);
        take_reported().len()
    };
    rt.shared.borrow_mut().begin_render(2);
    assert_eq!(report(), 0, "window 1 has not rendered since");
    rt.shared.borrow_mut().begin_render(1);
    assert_eq!(report(), 2, "it has, without the elements");
}

/// A 100px high scrolling column of ten 40px boxes `i1`..`i10`, the first
/// four in a component. Moving the mouse to y = 90 logs the box under it.
const COLUMN: &str = r#"
    local function item(i)
      return gpui.ui.div({ id = "i" .. i, focusable = true, style = { h = "40px", flex_none = true },
                           on_mouse_move = function() log("i" .. i) end })
    end
    Item = gpui.component({ render = function(self) return item(self.props.i) end })
    show(function()
      local rows = {}
      for i = 1, 10 do rows[i] = i <= 4 and Item({ i = i, key = i }) or item(i) end
      return gpui.ui.div({ style = { h = "100px", w = "100px", overflow_y_scroll = true } }, {
        gpui.ui.div({ style = { flex_col = true, flex_none = true } }, rows),
      })
    end)
"#;

fn under_90(rt: &Runtime, vcx: &mut VisualTestContext) -> Vec<String> {
    // The scrolling takes a frame.
    vcx.run_until_parked();
    // Moving the mouse doesn't change the focus.
    vcx.simulate_mouse_move(point(px(10.), px(90.)), None, Modifiers::none());
    vcx.run_until_parked();
    log(rt)
}

#[test]
fn focus_scrolls_a_scrolled_div_to_the_element() {
    let (rt, mut vcx) = open(COLUMN);
    activate(&mut vcx);
    // Tab to the sixth box and the end, and back.
    vcx.simulate_keystrokes("tab tab tab tab tab tab");
    assert_eq!(under_90(&rt, &mut vcx), ["i6"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'i10')");
    assert_eq!(under_90(&rt, &mut vcx), ["i10"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'i1')");
    vcx.run_until_parked();
    vcx.run_until_parked();
    vcx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["i1"]);
    assert!(take_reported().is_empty());
}

#[test]
fn focus_scrolls_a_div_whose_scrolling_comes_from_gpui_style() {
    let plain = r#"{ h = "100px", w = "100px", overflow_y_scroll = true }"#;
    assert!(COLUMN.contains(plain));
    for style in [
        "column",
        "{ gpui.style({ overflow_y_scroll = true }), h = '100px', w = '100px' }",
        "{ { overflow_scroll = true }, false, gpui.style({ h = '100px', w = '100px' }) }",
        "gpui.style({ column, p = 0 })",
    ] {
        let (rt, mut vcx) = open(&format!(
            "local column = gpui.style({plain})\n{}",
            COLUMN.replace(plain, style)
        ));
        activate(&mut vcx);
        exec(&rt, &mut vcx, "gpui.api.focus(win, 'i6')");
        assert_eq!(under_90(&rt, &mut vcx), ["i6"], "{style}");
        assert!(take_reported().is_empty());
    }
}

#[test]
fn tab_in_a_list_reaches_the_rows_that_are_drawn() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = { size_full = true, flex_col = true } }, {
            gpui.ui.list({ id = "rows", count = 1000, item_height = "20px",
                           style = { h = "100px", flex_none = true },
                           render_item = function(i)
                             return gpui.ui.div({ id = "row" .. i, focusable = true,
                               on_focus = function() log("row" .. i) end,
                               style = { h = "20px" } })
                           end }),
            gpui.ui.div({ id = "after", focusable = true,
                          on_focus = function() log("after") end }),
          })
        end)
        "#,
    );
    activate(&mut vcx);
    vcx.simulate_keystrokes("tab tab tab tab tab tab tab tab tab tab tab tab");
    let focused = log(&rt);
    let last_row = focused
        .iter()
        .filter_map(|l| l.strip_prefix("row")?.parse::<usize>().ok())
        .max()
        .unwrap();
    // Only the rows in the frame are in the tab order: tab goes on to the
    // next element, not to row 1000 or to a row that was never drawn.
    assert!((4..=12).contains(&last_row), "{focused:?}");
    assert!(focused.contains(&"after".to_string()), "{focused:?}");
    assert!(take_reported().is_empty());
}
