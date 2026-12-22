//! Headless tests of the overlays: `gpui.cmdline`, `gpui.palette`,
//! `gpui.ui.select` and `gpui.ui.input_prompt`.

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use crate::Host;
use crate::host_tests::TempDir;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{eval, exec, log, open, value};

/// A window with a focused root and an input, some commands, and the keys of
/// the command line and the palette.
const APP: &str = r#"
    show(function()
      return gpui.ui.div({ id = "root", focusable = true, key_context = "App",
                           style = { size_full = true },
                           on_mouse_down = function() log("clicked") end }, {
        gpui.ui.input({ id = "name" }),
      })
    end)
    gpui.api.focus(win, "root")
    local function command(name, opts)
      gpui.api.create_user_command(name, function(ev) log(name, ev.args) end, opts)
    end
    command("Cd", { desc = "Go to a directory", complete = function(arglead, line)
      log("complete", arglead, line)
      local out = {}
      for _, dir in ipairs({ "docs", "downloads", "music" }) do
        if dir:sub(1, #arglead) == arglead then out[#out + 1] = dir end
      end
      return out
    end })
    command("Copy", { desc = "Duplicate the file" })
    command("Refresh", { desc = "Read again" })
    gpui.api.create_user_command("Fail", function() error("no such thing") end)
    gpui.keymap.set("global", "cmd-r", "Refresh")
    gpui.keymap.set("global", "escape", function() log("app escape") end)
    gpui.keymap.set("App && !Input", "x", function() log("app x") end)
    gpui.cmdline.setup()
    gpui.palette.setup({ key = "cmd-shift-p" })
"#;

/// The text of the command line; `None` if it is closed.
fn line(rt: &Runtime) -> Option<String> {
    eval(rt, "return gpui.api.get_value(win, 'gpui.cmdline')")
}

/// The filter of the picker; `None` if it is closed.
fn filter(rt: &Runtime) -> Option<String> {
    eval(rt, "return gpui.api.get_value(win, 'gpui.select')")
}

/// Records every text that Lua builds an element with, for [`texts`].
fn spy_on_texts(rt: &Runtime, vcx: &mut VisualTestContext) {
    exec(
        rt,
        vcx,
        r#"
        texts = {}
        local div, text = gpui.ui.div, gpui.ui.text
        gpui.ui.div = function(opts, children)
          for _, child in pairs(type(children) == "table" and children or {}) do
            if type(child) == "string" then texts[#texts + 1] = child end
          end
          return div(opts, children)
        end
        gpui.ui.text = function(content, opts)
          texts[#texts + 1] = content
          return text(content, opts)
        end
        "#,
    );
}

/// What was shown since the last call, one text per line.
fn texts(rt: &Runtime) -> String {
    eval(
        rt,
        "local t = texts; texts = {}; return table.concat(t, '\\n')",
    )
}

#[test]
fn the_command_line_runs_a_command() {
    let (rt, mut vcx) = open(APP);
    vcx.simulate_keystrokes(":");
    assert_eq!(line(&rt).as_deref(), Some(""));
    // Plain keys of the app don't apply, and spaces are kept.
    vcx.simulate_input("Cd my x/dir");
    assert_eq!(line(&rt).as_deref(), Some("Cd my x/dir"));
    vcx.simulate_keystrokes("enter");
    assert_eq!(log(&rt), ["Cd my x/dir"]);
    assert_eq!(line(&rt), None);
    // The focus is back.
    vcx.simulate_keystrokes("x");
    assert_eq!(log(&rt), ["app x"]);

    // Escape closes it, before a global binding of escape.
    vcx.simulate_keystrokes(": C d escape");
    assert_eq!(line(&rt), None);
    assert!(log(&rt).is_empty());
    vcx.simulate_keystrokes("escape");
    assert_eq!(log(&rt), ["app escape"]);
    // So does backspace, once the line is empty.
    vcx.simulate_keystrokes(": C backspace");
    assert_eq!(line(&rt).as_deref(), Some(""));
    vcx.simulate_keystrokes("backspace");
    assert_eq!(line(&rt), None);

    // In an input, ":" is a character.
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'name')");
    vcx.simulate_keystrokes(":");
    assert_eq!((value(&rt), line(&rt)), (":".into(), None));
    // An input gets the focus back too.
    exec(&rt, &mut vcx, "gpui.cmdline.open({ text = 'Cop' })");
    vcx.simulate_keystrokes("y enter a");
    assert_eq!(log(&rt), ["Copy "]);
    assert_eq!(value(&rt), ":a");
    assert!(take_reported().is_empty());
}

#[test]
fn a_command_can_move_the_focus_or_open_another_overlay() {
    let (rt, mut vcx) = open(APP);
    exec(
        &rt,
        &mut vcx,
        r#"
        gpui.api.create_user_command("Name", function() gpui.api.focus(win, "name") end)
        gpui.api.create_user_command("Pick", function()
          gpui.ui.select({ "one", "two" }, {}, function(item) log("picked", item) end)
        end)
        "#,
    );
    vcx.simulate_keystrokes(":");
    vcx.simulate_input("Pick");
    vcx.simulate_keystrokes("enter");
    assert_eq!((line(&rt), filter(&rt)), (None, Some("".into())));
    vcx.simulate_keystrokes("down enter x");
    assert_eq!(log(&rt), ["picked two", "app x"]);
    vcx.simulate_keystrokes(":");
    vcx.simulate_input("Name");
    vcx.simulate_keystrokes("enter q");
    assert_eq!(value(&rt), "q");
    assert!(take_reported().is_empty());
}

#[test]
fn history_goes_up_and_down() {
    let (rt, mut vcx) = open(APP);
    for command in ["Cd a", "Copy", "Cd b", "Copy"] {
        vcx.simulate_keystrokes(":");
        vcx.simulate_input(command);
        vcx.simulate_keystrokes("enter");
    }
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(line(&rt).as_deref(), Some(expected), "after {keys}");
    };
    // The same line is kept once, as the latest.
    check(": up", "Copy");
    check("up", "Cd b");
    check("up", "Cd a");
    check("up", "Cd a");
    check("down", "Cd b");
    check("down down", "");
    check("down", "");
    // Only what starts like the typed text.
    check("C d up", "Cd b");
    check("up", "Cd a");
    check("down down", "Cd");
    check("escape : ctrl-p ctrl-p ctrl-n", "Copy");
    let history: Vec<String> = eval(&rt, "return gpui.g.cmdline_history");
    assert_eq!(history, ["Cd a", "Cd b", "Copy"]);
}

#[test]
fn tab_completes_names_and_arguments() {
    let (rt, mut vcx) = open(APP);
    spy_on_texts(&rt, &mut vcx);
    let mut check = |keys: &str, expected: &str| {
        vcx.simulate_keystrokes(keys);
        assert_eq!(line(&rt).as_deref(), Some(expected), "after {keys}");
    };
    check(": r tab", "Refresh"); // the only one, whatever its case
    check("secondary-a c tab", "Cd");
    let shown = texts(&rt);
    assert!(shown.contains("Cd\nCopy"), "the menu: {shown}");
    check("tab", "Copy");
    check("tab", "c"); // around, by way of what was typed
    check("shift-tab", "Copy");
    check("up", "Cd");
    // Typing goes on from the completed text.
    check("space d tab", "Cd docs");
    check("tab", "Cd downloads");
    check("backspace tab", "Cd downloads");
    assert_eq!(
        log(&rt),
        ["complete d Cd d", "complete download Cd download"]
    );
    check("space m tab enter : up", "Cd downloads music");
    assert_eq!(
        log(&rt),
        ["complete m Cd downloads m", "Cd downloads music"]
    );
    // Nothing to complete.
    check("secondary-a Z tab", "Z");
    check("secondary-a", "Z");
    vcx.simulate_input("Copy d");
    vcx.simulate_keystrokes("tab");
    assert_eq!(line(&rt).as_deref(), Some("Copy d"));
    assert!(take_reported().is_empty());

    // A click takes an item of the menu.
    vcx.simulate_keystrokes("secondary-a C tab");
    let row = point(px(20.), px(200. - 45.)); // the lower one, above the line
    vcx.simulate_click(row, Modifiers::none());
    assert_eq!(line(&rt).as_deref(), Some("Copy"));

    // An error in `complete` is shown.
    exec(
        &rt,
        &mut vcx,
        r#"gpui.api.create_user_command("Bad", print, { complete = function() error("oops") end })"#,
    );
    vcx.simulate_keystrokes("secondary-a");
    vcx.simulate_input("Bad ");
    texts(&rt);
    vcx.simulate_keystrokes("tab");
    assert!(texts(&rt).contains("oops"));
    assert_eq!(take_reported().len(), 1);
}

#[test]
fn errors_show_in_the_overlay() {
    let (rt, mut vcx) = open(APP);
    spy_on_texts(&rt, &mut vcx);
    vcx.simulate_keystrokes(":");
    vcx.simulate_input("Nope 1");
    vcx.simulate_keystrokes("enter");
    assert!(texts(&rt).contains("Not a command: Nope"));
    assert_eq!(line(&rt).as_deref(), Some("Nope 1"), "to be corrected");
    assert!(take_reported().is_empty());
    // Typing removes the message.
    vcx.simulate_keystrokes("2");
    assert!(!texts(&rt).contains("Not a command"));

    vcx.simulate_keystrokes("secondary-a");
    vcx.simulate_input("Fail");
    vcx.simulate_keystrokes("enter");
    let shown = texts(&rt);
    assert!(shown.contains("no such thing"), "{shown}");
    assert!(!shown.contains("traceback"), "{shown}");
    let reported = take_reported();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains("command Fail") && reported[0].contains("traceback"));

    // From the palette, the failed command is in the command line.
    vcx.simulate_keystrokes("escape cmd-shift-p f a i enter");
    assert_eq!(line(&rt).as_deref(), Some("Fail "));
    assert!(texts(&rt).contains("no such thing"));
    assert_eq!(take_reported().len(), 1);
    vcx.simulate_keystrokes("escape x");
    assert_eq!(log(&rt), ["app x"]);
}

#[test]
fn the_palette_filters_and_runs_commands() {
    let (rt, mut vcx) = open(APP);
    spy_on_texts(&rt, &mut vcx);
    vcx.simulate_keystrokes("cmd-shift-p");
    let shown = texts(&rt);
    // The rows that fit in this small window.
    for text in ["Cd", "Go to a directory", "Copy"] {
        assert!(shown.contains(text), "{text} in {shown}");
    }
    // Fuzzy: not a prefix, not in one piece.
    vcx.simulate_keystrokes("f r s");
    let shown = texts(&rt);
    let last = shown.rsplit("Refresh").next().unwrap();
    assert_eq!(last, "\nRead again\ncmd-r", "{shown}");
    vcx.simulate_keystrokes("enter");
    assert_eq!(log(&rt), ["Refresh "]);
    assert_eq!(filter(&rt), None);
    // Words in the description count too; the name counts more.
    vcx.simulate_keystrokes("cmd-shift-p");
    vcx.simulate_input("duplicate");
    vcx.simulate_keystrokes("enter cmd-shift-p c enter cmd-shift-p c down enter");
    assert_eq!(log(&rt), ["Copy ", "Cd ", "Copy "]);
    // Nothing matches: enter does nothing.
    vcx.simulate_keystrokes("cmd-shift-p z z z enter");
    assert!(texts(&rt).contains("No matches"));
    assert_eq!(filter(&rt).as_deref(), Some("zzz"));
    vcx.simulate_keystrokes("escape x");
    assert_eq!(log(&rt), ["app x"]);
    assert!(take_reported().is_empty());
}

#[test]
fn select_returns_the_choice_or_nil() {
    let (rt, mut vcx) = open(APP);
    let select = r#"
        gpui.ui.select({ { n = "tabs" }, { n = "spaces" }, { n = "both" } }, {
          win = win, prompt = "Indent with", format_item = function(item) return item.n end,
        }, function(item, i) log("chose", item and item.n, i) end)
    "#;
    exec(&rt, &mut vcx, select);
    vcx.simulate_keystrokes("down down down down enter");
    assert_eq!(log(&rt), ["chose spaces 2"], "down goes around");
    exec(&rt, &mut vcx, select);
    vcx.simulate_keystrokes("up enter");
    assert_eq!(log(&rt), ["chose both 3"]);
    exec(&rt, &mut vcx, select);
    vcx.simulate_keystrokes("t a b escape");
    assert_eq!(log(&rt), ["chose nil nil"]);

    // The mouse: a click on a row, and one next to the panel, which the app
    // doesn't see.
    exec(&rt, &mut vcx, select);
    vcx.simulate_click(point(px(150.), px(64. + 60.)), Modifiers::none());
    let chosen = log(&rt);
    assert!(
        chosen.len() == 1 && chosen[0] != "chose nil nil",
        "{chosen:?}"
    );
    exec(&rt, &mut vcx, select);
    vcx.simulate_mouse_down(point(px(2.), px(2.)), MouseButton::Left, Modifiers::none());
    assert_eq!(log(&rt), ["chose nil nil"]);

    // Another one replaces it, and closing the window ends it.
    exec(&rt, &mut vcx, select);
    exec(&rt, &mut vcx, select);
    assert_eq!(log(&rt), ["chose nil nil"]);
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["chose nil nil"]);
    assert!(take_reported().is_empty());
}

#[test]
fn overlays_work_in_coroutines() {
    let (rt, mut vcx) = open(APP);
    exec(
        &rt,
        &mut vcx,
        r#"
        gpui.async.run(function()
          local item, i = gpui.async.await(function(resume)
            gpui.ui.select({ "a", "b" }, nil, resume)
          end)
          local text = gpui.async.await(function(resume)
            gpui.ui.input_prompt({ prompt = "Name:", default = item, complete = function(arglead)
              return { arglead .. "!" }
            end }, resume)
          end)
          log(item, i, text)
          gpui.ui.input_prompt({}, function(text) log("cancelled", text) end)
        end)
        "#,
    );
    vcx.simulate_keystrokes("enter c tab enter");
    assert_eq!(log(&rt), ["a 1 ac!"]);
    vcx.simulate_keystrokes("backspace escape x");
    assert_eq!(log(&rt), ["cancelled nil", "app x"]);
    assert!(take_reported().is_empty());
}

#[test]
fn an_overlay_works_over_a_failing_render() {
    let (rt, mut vcx) = open(APP);
    exec(
        &rt,
        &mut vcx,
        "boom = true; gpui.api.open_window({ id = 'other', render = function() error('x') end })",
    );
    take_reported();
    let cx = vcx.cx.clone();
    let mut other = VisualTestContext::from_window(cx.windows()[1], &cx);
    // Two windows, none active.
    exec(&rt, &mut other, "gpui.cmdline.open()");
    assert!(take_reported()[0].contains("no Lua window is active"));
    exec(&rt, &mut other, "gpui.cmdline.open({ win = 2 })");
    other.simulate_input("Refresh");
    other.simulate_keystrokes("enter");
    assert_eq!(log(&rt), ["Refresh "]);
    take_reported();
}

#[test]
fn an_overlay_can_be_opened_with_its_window() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return gpui.ui.div({ id = "root", focusable = true, key_context = "App" }, {
            gpui.ui.input({ id = "name" }),
          })
        end)
        gpui.api.focus(win, "name")
        gpui.ui.select({ "a" }, {}, function(item) log(item) end)
        "#,
    );
    vcx.simulate_keystrokes("enter q");
    assert_eq!(log(&rt), ["a"]);
    assert_eq!(value(&rt), "q", "the focus the app asked for");
    assert!(take_reported().is_empty());
}

#[test]
fn wrong_options_are_errors_at_the_caller() {
    let (rt, _) = open(APP);
    for (call, expected) in [
        ("gpui.cmdline.open({ foo = 1 })", "unknown option 'foo'"),
        ("gpui.cmdline.open({ win = 9 })", "no window 9"),
        (
            "gpui.cmdline.setup({ key = 1 })",
            "opts.key must be a string",
        ),
        ("gpui.palette.setup({ win = 1 })", "unknown option 'win'"),
        ("gpui.ui.select('a', {}, print)", "items must be a list"),
        ("gpui.ui.select({}, {})", "on_choice must be a function"),
        ("gpui.ui.input_prompt({})", "on_confirm must be a function"),
        (
            "gpui.api.create_user_command('A', print, { complete = 1 })",
            "opts.complete must be a function",
        ),
        (
            "gpui.keymap.set('global', 'a', 'A', { input = 1 })",
            "opts.input must be a boolean",
        ),
    ] {
        let result = rt.lua().load(call).set_name("=user").exec();
        let error = result.unwrap_err().to_string();
        assert!(error.contains(expected), "{call}: {error}");
        assert!(error.contains("user:1:"), "{call}: {error}");
    }
}

#[test]
fn files_example_completes_directories() {
    let dir = TempDir::new("overlay-files");
    dir.write("my files/inner/a.txt", "a");
    dir.write("my files/.hidden/a.txt", "a");
    dir.write("my files/b.txt", "b");
    let init =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/files/init.lua");
    let cx = TestAppContext::single();
    cx.executor().allow_parking();
    let host = Host::new().init(init).args([dir.path().to_str().unwrap()]);
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    let line = || eval::<Option<String>>(&rt, "return gpui.api.get_value(1, 'gpui.cmdline')");
    vcx.simulate_keystrokes(": c d tab space m tab");
    assert_eq!(line().as_deref(), Some("Cd my files/"));
    vcx.simulate_keystrokes("tab");
    assert_eq!(line().as_deref(), Some("Cd my files/inner/"));
    vcx.simulate_keystrokes("enter");
    assert_eq!(line(), None);
    let shown = eval::<String>(&rt, "return gpui.g.files.dir");
    assert!(shown.ends_with("/my files/inner"), "{shown}");
    assert!(take_reported().is_empty());
}
