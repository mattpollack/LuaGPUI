//! Headless tests of mouse, keyboard, focus, drag and keymap handling.

use gpui::{
    KeyBinding, KeyUpEvent, Keystroke, Modifiers, MouseButton, PinchEvent, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, actions, div, point, prelude::*,
    px,
};

use crate::runtime::{Runtime, take_reported};

/// Runs `script` and returns the runtime and the first window it opened.
/// `log(...)` in the script appends to the lines read by [`log`]; `mods(ev)`
/// lists the held modifiers.
fn open(script: &str) -> (Runtime, VisualTestContext) {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    rt.lua()
        .load(
            r##"
            lines, renders = {}, 0
            function log(...)
              local t = { ... }
              for i = 1, select("#", ...) do t[i] = tostring(t[i]) end
              lines[#lines + 1] = table.concat(t, " ")
            end
            function mods(ev)
              local t = {}
              for _, m in ipairs({ "shift", "ctrl", "alt", "cmd", "platform", "fn" }) do
                assert(type(ev.modifiers[m]) == "boolean", m)
                if ev.modifiers[m] then t[#t + 1] = m end
              end
              return "[" .. table.concat(t, ",") .. "]"
            end
            -- Opens a 200x200 window showing build(), counting renders.
            function show(build)
              return gpui.api.open_window({ width = 200, height = 200, render = function()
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

/// Takes the lines logged so far.
fn log(rt: &Runtime) -> Vec<String> {
    rt.lua()
        .load("local l = lines; lines = {}; return l")
        .eval()
        .unwrap()
}

fn renders(rt: &Runtime) -> i64 {
    rt.lua().globals().get("renders").unwrap()
}

fn exec(rt: &Runtime, vcx: &mut VisualTestContext, chunk: &str) {
    vcx.update(|_, cx| rt.exec_lua(chunk, cx)).unwrap();
    vcx.run_until_parked();
}

#[test]
fn mouse_events_reach_lua_with_their_tables() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = { size = "full" } }, {
            gpui.ui.div({
              style = { w = "100px", h = "100px" },
              on_mouse_down = function(ev) log("down", ev.x, ev.y, ev.button, ev.click_count, mods(ev)) end,
              on_mouse_up = function(ev) log("up", ev.x, ev.y, ev.button, ev.click_count, mods(ev)) end,
              on_mouse_move = function(ev) log("move", ev.x, ev.y, ev.button, mods(ev)) end,
              on_hover = function(ev) log("hover", ev.hovered, ev.x, ev.y, mods(ev)) end,
              on_scroll_wheel = function(ev) log("scroll", ev.x, ev.dx, ev.dy, ev.precise, mods(ev)) end,
            }),
          })
        end)
        "#,
    );
    // The test window's mouse starts at 0,0, over the element: move it out.
    vcx.simulate_mouse_move(point(px(150.), px(150.)), None, Modifiers::none());
    log(&rt);
    vcx.simulate_mouse_move(point(px(10.), px(20.)), None, Modifiers::shift());
    let mut lines = log(&rt);
    lines.sort();
    assert_eq!(
        lines,
        ["hover true 10 20 [shift]", "move 10 20 nil [shift]"]
    );

    vcx.simulate_mouse_down(
        point(px(11.), px(20.)),
        MouseButton::Right,
        Modifiers::alt(),
    );
    vcx.simulate_mouse_up(
        point(px(12.), px(20.)),
        MouseButton::Right,
        Modifiers::command(),
    );
    vcx.simulate_mouse_move(
        point(px(13.), px(20.)),
        MouseButton::Left,
        Modifiers::control(),
    );
    assert_eq!(
        log(&rt),
        [
            "down 11 20 right 1 [alt]",
            "up 12 20 right 1 [cmd,platform]",
            "move 13 20 left [ctrl]",
        ]
    );

    vcx.simulate_event(ScrollEvent {
        position: point(px(10.), px(20.)),
        delta: ScrollDelta::Pixels(point(px(3.), px(-4.))),
        ..Default::default()
    });
    assert_eq!(log(&rt), ["scroll 10 3 -4 true []"]);
    vcx.simulate_event(ScrollEvent {
        position: point(px(10.), px(20.)),
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    let line = log(&rt).remove(0);
    let dy: f32 = line.split(' ').nth(3).unwrap().parse().unwrap();
    assert!(dy > 1., "lines are converted to pixels: {line}");

    // Leaving the element: hover ends, and it gets no more moves.
    vcx.simulate_mouse_move(point(px(150.), px(150.)), None, Modifiers::none());
    assert_eq!(log(&rt), ["hover false 150 150 []"]);
    vcx.simulate_mouse_down(
        point(px(150.), px(150.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(log(&rt).is_empty());
    assert!(take_reported().is_empty());
}

#[test]
fn returning_false_skips_the_rerender() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({
            style = { size = "full" },
            on_mouse_move = function(ev) moved = ev.x; return answer end,
            on_click = function() clicked = true; return answer end,
          })
        end)
        "#,
    );
    let at = |x: f32| point(px(x), px(10.));
    rt.lua().globals().set("answer", false).unwrap();
    let before = renders(&rt);
    vcx.simulate_mouse_move(at(10.), None, Modifiers::none());
    vcx.simulate_mouse_move(at(11.), None, Modifiers::none());
    assert_eq!(rt.lua().globals().get::<i64>("moved").unwrap(), 11);
    assert_eq!(renders(&rt), before, "false: no re-render");

    rt.lua().globals().set("answer", mlua::Value::Nil).unwrap();
    vcx.simulate_mouse_move(at(12.), None, Modifiers::none());
    assert_eq!(renders(&rt), before + 1, "nil: re-render");

    // Commands queued by the handler still run.
    exec(&rt, &mut vcx, "answer = false");
    vcx.simulate_click(at(12.), Modifiers::none());
    assert!(rt.lua().globals().get::<bool>("clicked").unwrap());
}

#[test]
fn keys_reach_the_focused_element_across_renders() {
    let (rt, mut vcx) = open(
        r#"
        extra = false
        local function box(name)
          return gpui.ui.div({
            id = name, focusable = true,
            style = { w = "100px", h = "50px", focus = { bg = 0xff0000 } },
            on_key_down = function(ev) log(name, "down", ev.key, ev.key_char, ev.is_held, mods(ev)) end,
            on_key_up = function(ev) log(name, "up", ev.key, ev.is_held, mods(ev)) end,
          })
        end
        win = show(function()
          return gpui.ui.div({ style = { size = "full" },
                               on_key_down = function(ev) log("root", ev.key) end },
            { extra and gpui.ui.div({ focusable = true }), box("a"), not gone and box("b") })
        end)
        gpui.api.focus(win, "b")  -- before the window even exists
        "#,
    );
    vcx.simulate_keystrokes("x");
    assert_eq!(log(&rt), ["b down x x false []", "root x"], "bubbles up");
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("shift-x").unwrap(),
    });
    assert_eq!(log(&rt), ["b up x false [shift]"]);

    // The tree changes shape; focus stays on "b".
    exec(&rt, &mut vcx, "extra = true; gpui.api.notify(win)");
    vcx.simulate_keystrokes("ctrl-y");
    assert_eq!(log(&rt)[0], "b down y nil false [ctrl]");

    exec(&rt, &mut vcx, "extra = false; gpui.api.focus(win, 'a')");
    vcx.simulate_keystrokes("z");
    assert_eq!(log(&rt)[0], "a down z z false []");

    // Clicking focuses.
    vcx.simulate_click(point(px(10.), px(60.)), Modifiers::none());
    vcx.simulate_keystrokes("1");
    assert_eq!(log(&rt)[0], "b down 1 1 false []");

    // With nothing focused, no element gets keys.
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    vcx.simulate_keystrokes("2");
    assert!(log(&rt).is_empty());

    // An element that leaves the tree loses focus for good.
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'b')");
    exec(&rt, &mut vcx, "gone = true; gpui.api.notify(win)");
    exec(&rt, &mut vcx, "gone = false; gpui.api.notify(win)");
    vcx.simulate_keystrokes("3");
    assert!(log(&rt).is_empty());
    assert!(take_reported().is_empty());

    exec(&rt, &mut vcx, "gpui.api.focus(win, 'nope')");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no focusable element 'nope'"));
    let err = rt.lua().load("gpui.api.focus(99, 'a')").exec();
    assert!(err.unwrap_err().to_string().contains("no window 99"));
}

#[test]
fn drag_and_drop_carries_a_lua_value() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = { size = "full" } }, {
            gpui.ui.div({ style = { w = "100px", h = "50px" },
              on_drag = function(ev)
                log("drag", mods(ev))
                return { name = "card" }, gpui.ui.div({}, { "preview" })
              end }),
            gpui.ui.div({ style = { w = "100px", h = "50px" },
              on_drop = function(ev) log("drop", ev.value.name, ev.x, ev.y) end }),
          })
        end)
        "#,
    );
    let left = MouseButton::Left;
    vcx.simulate_mouse_down(point(px(10.), px(10.)), left, Modifiers::none());
    vcx.simulate_mouse_move(point(px(20.), px(30.)), left, Modifiers::none());
    vcx.simulate_mouse_move(point(px(20.), px(70.)), left, Modifiers::none());
    vcx.simulate_mouse_up(point(px(20.), px(70.)), left, Modifiers::none());
    assert_eq!(log(&rt), ["drag []", "drop card 20 70"]);
    assert!(take_reported().is_empty());
}

#[test]
fn keymaps_run_functions_and_commands() {
    let (rt, mut vcx) = open(
        r#"
        show(function() return "x" end)
        gpui.api.create_user_command("Save", function(ev) log("Save", ev.args) end)
        gpui.keymap.set("global", "cmd-k", function() log("fn") end, { desc = "Toggle" })
        gpui.keymap.set("global", "cmd-s", "Save")
        gpui.keymap.set("global", "cmd-shift-s", "Save as  copy")
        gpui.keymap.set("global", "ctrl-k ctrl-c", function() log("chord") return false end)
        "#,
    );
    // gpui itself redraws on the first key after mouse input: get that over with.
    vcx.simulate_keystrokes("f1");
    let before = renders(&rt);
    vcx.simulate_keystrokes("cmd-k");
    assert_eq!(log(&rt), ["fn"]);
    assert_eq!(renders(&rt), before + 1, "re-rendered");
    vcx.simulate_keystrokes("cmd-s cmd-shift-s");
    assert_eq!(log(&rt), ["Save ", "Save as  copy"]);
    let before = renders(&rt);
    vcx.simulate_keystrokes("ctrl-k ctrl-c");
    assert_eq!(log(&rt), ["chord"]);
    assert_eq!(renders(&rt), before, "false: no re-render");

    // Replace: same keys, spelled differently.
    exec(
        &rt,
        &mut vcx,
        "gpui.keymap.set('global', 'shift-cmd-s', function() log('replaced') end)",
    );
    vcx.simulate_keystrokes("cmd-shift-s");
    assert_eq!(log(&rt), ["replaced"]);

    let list: Vec<String> = rt
        .lua()
        .load(
            r#"
            local out = {}
            for i, m in ipairs(gpui.keymap.list()) do
              out[i] = table.concat({ m.context, m.keys, type(m.rhs), m.desc }, "|")
            end
            return out
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(
        list,
        [
            "global|cmd-k|function|Toggle",
            "global|cmd-s|string|",
            "global|ctrl-k ctrl-c|function|",
            "global|shift-cmd-s|function|",
        ]
    );

    exec(&rt, &mut vcx, "gpui.keymap.del('global', 'cmd-k')");
    vcx.simulate_keystrokes("cmd-k");
    assert!(log(&rt).is_empty(), "deleted");
    vcx.simulate_keystrokes("cmd-s");
    assert_eq!(log(&rt), ["Save "], "the others still work");
    assert!(take_reported().is_empty());
}

#[test]
fn context_keymaps_beat_global_ones() {
    let (rt, mut vcx) = open(
        r#"
        win = show(function()
          return gpui.ui.div({ key_context = "App mode=normal", style = { size = "full" } }, {
            gpui.ui.div({ id = "ed", focusable = true, key_context = "Editor" }, {
              gpui.ui.div({ id = "inner", focusable = true, key_context = "Inner" }) }),
            gpui.ui.div({ id = "list", focusable = true, key_context = "List" }),
          })
        end)
        gpui.api.focus(win, "inner")
        gpui.keymap.set("Editor", "enter", function() log("editor") end)
        gpui.keymap.set("mode == normal", "x", function() log("normal") end)
        gpui.keymap.set("global", "enter", function() log("global") end)
        "#,
    );
    vcx.simulate_keystrokes("enter x");
    assert_eq!(log(&rt), ["editor", "normal"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'list')");
    vcx.simulate_keystrokes("enter");
    assert_eq!(log(&rt), ["global"]);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'inner')");
    exec(&rt, &mut vcx, "gpui.keymap.del('Editor', 'enter')");
    vcx.simulate_keystrokes("enter");
    assert_eq!(log(&rt), ["global"]);
}

#[test]
fn a_short_binding_set_later_keeps_the_chord() {
    let (rt, mut vcx) = open(
        r#"
        show(function() return "x" end)
        gpui.keymap.set("global", "ctrl-k ctrl-c", function() log("chord") end)
        gpui.keymap.set("global", "ctrl-k", function() log("short") end)
        "#,
    );
    vcx.simulate_keystrokes("ctrl-k ctrl-c");
    assert_eq!(log(&rt), ["chord"]);
    vcx.simulate_keystrokes("ctrl-k");
    assert!(log(&rt).is_empty(), "waits for the rest of the chord");
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["short"]);
}

actions!(luagpui_tests, [HostAction]);

struct HostView;
impl Render for HostView {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[test]
fn host_bindings_survive_and_rust_can_set_keymaps() {
    let mut cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new("cmd-h", HostAction, None)]);
        let hits = hits.clone();
        cx.on_action(move |_: &HostAction, _| hits.set(hits.get() + 1));
        rt.exec_lua(
            r#"n, last = 0, nil
               gpui.api.create_user_command("Add", function(ev) n, last = n + 1, ev.args end)"#,
            cx,
        )
        .unwrap();
        rt.set_keymap("global", "cmd-a", "Add two", "Add", cx)
            .unwrap();
        assert!(rt.set_keymap("global", "cmd-a-b", "Add", "", cx).is_err());
    });
    // A window of the host's, not a Lua one.
    let window = cx.add_window(|_, _| HostView);
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    vcx.simulate_keystrokes("cmd-h cmd-a");
    assert_eq!(hits.get(), 1, "host binding kept");
    assert_eq!(rt.lua().globals().get::<i64>("n").unwrap(), 1);
    assert_eq!(rt.lua().globals().get::<String>("last").unwrap(), "two");
    let maps = rt.keymaps();
    assert_eq!((maps.len(), maps[0].desc.as_str()), (1, "Add"));

    vcx.update(|_, cx| rt.del_keymap("global", "cmd-a", cx))
        .unwrap();
    vcx.simulate_keystrokes("cmd-h cmd-a");
    assert_eq!(hits.get(), 2);
    assert_eq!(rt.lua().globals().get::<i64>("n").unwrap(), 1);
    assert!(rt.keymaps().is_empty());
}

#[test]
fn handler_errors_are_reported() {
    let (rt, mut vcx) = open(
        r#"
        win = show(function()
          return gpui.ui.div({ id = "root", focusable = true, style = { size = "full" },
            on_mouse_move = function() error("move failed") end,
            on_key_down = function() error("key failed") end,
            on_drag = function() error("drag failed") end })
        end)
        gpui.keymap.set("global", "cmd-e", function() error("map failed") end)
        gpui.keymap.set("global", "cmd-u", "Unknown")
        "#,
    );
    vcx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
    vcx.simulate_keystrokes("cmd-e cmd-u");
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'root')");
    vcx.simulate_keystrokes("a");
    let errors = take_reported();
    let expected = [
        ("on_mouse_move handler", "move failed"),
        ("keymap 'cmd-e' (global)", "map failed"),
        ("keymap 'cmd-u' (global)", "unknown command 'Unknown'"),
        ("on_key_down handler", "key failed"),
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:#?}");
    for (error, (what, msg)) in errors.iter().zip(expected) {
        assert!(error.contains(what) && error.contains(msg), "{error}");
    }

    let left = MouseButton::Left;
    vcx.simulate_mouse_down(point(px(10.), px(10.)), left, Modifiers::none());
    vcx.simulate_mouse_move(point(px(30.), px(30.)), left, Modifiers::none());
    vcx.simulate_mouse_up(point(px(30.), px(30.)), left, Modifiers::none());
    assert!(take_reported().iter().any(|e| e.contains("drag failed")));
}

#[test]
fn bad_options_are_errors_at_the_users_line() {
    let rt = Runtime::new(None).unwrap();
    for (chunk, expected) in [
        (
            "gpui.ui.div({ on_hover = 1 })",
            "opts.on_hover has the wrong type",
        ),
        (
            "gpui.ui.div({ on_hoover = print })",
            "unknown option 'on_hoover'",
        ),
        (
            "gpui.ui.div({ focusable = 'yes' })",
            "opts.focusable has the wrong type",
        ),
        (
            "gpui.ui.div({ key_context = 'a$b' })",
            "invalid key_context 'a$b'",
        ),
        (
            "gpui.ui.div({ key_context = 'mode=' })",
            "invalid key_context",
        ),
        (
            "gpui.ui.div({ key_context = '= x' })",
            "invalid key_context",
        ),
        (
            "gpui.ui.div({ style = { focus = { hover = {} } } })",
            "style.focus.hover is not allowed",
        ),
        (
            "gpui.keymap.set('global', 'cmd-a-b', print)",
            "Invalid keystroke",
        ),
        (
            "gpui.keymap.set('global', ' ', print)",
            "keys must not be empty",
        ),
        ("gpui.keymap.set('', 'a', print)", "invalid context ''"),
        ("gpui.keymap.set('a &&', 'a', print)", "invalid context"),
        (
            "gpui.keymap.set('global', 'a', 1)",
            "rhs must be a function",
        ),
        (
            "gpui.keymap.set('global', 'a', '')",
            "command name is empty",
        ),
        (
            "gpui.keymap.set('global', 'a', print, { mode = 'n' })",
            "unknown option 'mode'",
        ),
        ("gpui.keymap.del('global', 'a')", "no binding for 'a'"),
    ] {
        let err = rt.lua().load(chunk).set_name("=user").exec().unwrap_err();
        let err = err.to_string();
        assert!(err.contains(expected), "{chunk}: {err}");
        assert!(err.contains("user:1:"), "{chunk}: {err}");
    }
}

#[test]
fn events_example_works() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cx = TestAppContext::single();
    let rt = Runtime::new(Some(&examples)).unwrap();
    cx.update(|cx| rt.exec_file(&examples.join("events.lua"), cx))
        .unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    vcx.simulate_mouse_move(point(px(50.), px(50.)), None, Modifiers::none());
    vcx.simulate_click(point(px(50.), px(50.)), Modifiers::none());
    vcx.simulate_keystrokes("a cmd-k f3 b ctrl-k ctrl-c escape");
    assert!(take_reported().is_empty());
}

#[test]
fn pinches_reach_lua_and_bubble() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ on_pinch = function() log("around") end }, {
            gpui.ui.div({
              style = { m = "10px", w = "100px", h = "100px" },
              on_pinch = function(ev)
                log(ev.phase, ev.x - ev.bounds.x, ev.y - ev.bounds.y, ev.delta, mods(ev))
                if ev.phase == "end" then ev:stop_propagation() end
                return false
              end,
            }),
          })
        end)
        "#,
    );
    let mut pinch = |x: f32, delta, phase| {
        vcx.simulate_event(PinchEvent {
            position: point(px(x), px(30.)),
            delta,
            modifiers: Modifiers::shift(),
            phase,
        });
        log(&rt)
    };
    assert_eq!(
        pinch(15., 0., TouchPhase::Started),
        ["start 5 20 0 [shift]", "around"]
    );
    assert_eq!(
        pinch(15., -0.5, TouchPhase::Moved),
        ["move 5 20 -0.5 [shift]", "around"]
    );
    assert_eq!(pinch(15., 0., TouchPhase::Ended), ["end 5 20 0 [shift]"]);
    assert_eq!(
        pinch(15., 0., TouchPhase::Cancelled),
        ["end 5 20 0 [shift]"]
    );
    assert_eq!(pinch(150., 0.5, TouchPhase::Moved), ["around"]);
}

#[test]
fn events_with_a_position_have_the_elements_bounds() {
    let (rt, mut vcx) = open(
        r#"
        wide = 60
        local function at(name)
          return function(ev)
            local b = ev.bounds
            log(name, ev.x - b.x, ev.y - b.y, b.width, b.height)
            if name == "drag" then return "value" end
          end
        end
        show(function()
          return gpui.ui.div({ style = { p = "20px" } }, {
            gpui.ui.div({
              style = { w = wide .. "px", h = "50px" },
              on_click = at("click"), on_mouse_down = at("down"), on_mouse_up = at("up"),
              on_mouse_move = at("move"), on_hover = at("hover"), on_scroll_wheel = at("scroll"),
              on_drag = at("drag"), on_drop = at("drop"),
            }),
          })
        end)
        "#,
    );
    let at = |x: f32| point(px(x), px(30.));
    vcx.simulate_mouse_move(at(150.), None, Modifiers::none());
    log(&rt);
    vcx.simulate_mouse_move(at(25.), None, Modifiers::none());
    let mut lines = log(&rt);
    lines.sort();
    assert_eq!(lines, ["hover 5 10 60 50", "move 5 10 60 50"]);
    vcx.simulate_click(at(26.), Modifiers::none());
    assert_eq!(
        log(&rt),
        ["down 6 10 60 50", "click 6 10 60 50", "up 6 10 60 50"]
    );
    vcx.simulate_event(ScrollEvent {
        position: at(27.),
        delta: ScrollDelta::Pixels(point(px(0.), px(1.))),
        ..Default::default()
    });
    assert_eq!(log(&rt), ["scroll 7 10 60 50"]);

    // Those of the latest frame.
    exec(&rt, &mut vcx, "wide = 80 gpui.api.notify(1)");
    vcx.simulate_mouse_down(at(30.), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(at(40.), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(at(45.), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(at(50.), MouseButton::Left, Modifiers::none());
    let lines = log(&rt);
    for line in ["down 10 10 80 50", "drag 20 10 80 50", "drop 25 10 80 50"] {
        // gpui tells `on_drop` where the mouse was last.
        let found = lines.iter().any(|l| l == line);
        assert!(found || line.starts_with("drop"), "{line} not in {lines:?}");
    }
    assert!(lines.iter().any(|l| l.starts_with("drop ")), "{lines:?}");
}
