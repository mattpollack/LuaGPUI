//! Headless tests of window control: options, `gpui.api.win_*`, events, and
//! windows that close at awkward moments. gpui's test windows can't minimize or
//! zoom (they panic) and never move by themselves, so that is not covered.

use std::time::Duration;

use gpui::{AnyWindowHandle, Modifiers, TestAppContext, VisualTestContext, point, px, size};

use crate::host_tests::TempDir;
use crate::runtime::take_reported;
use crate::{Host, Runtime};

struct App {
    rt: Runtime,
    cx: TestAppContext,
}

/// Helpers for the scripts: `log`, and `show(name, opts)`, which opens a window
/// that counts its renders in `renders[name]`.
const PRELUDE: &str = r##"
    lines, renders = {}, {}
    function log(...)
      local t = { ... }
      for i = 1, select("#", ...) do t[i] = tostring(t[i]) end
      lines[#lines + 1] = table.concat(t, " ")
    end
    function show(name, opts)
      opts = opts or {}
      local render = opts.render or function() return name end
      opts.title, opts.id = opts.title or name, name
      opts.render = function(win)
        renders[name] = (renders[name] or 0) + 1
        return render(win)
      end
      return gpui.api.open_window(opts)
    end
    function events()
      for _, name in ipairs({ "WinNew", "WinClosed", "WinEnter", "WinLeave", "WinMoved", "WinResized" }) do
        gpui.api.create_autocmd(name, { callback = function(ev)
          log(ev.event, ev.data.win, ev.data.width or "", ev.data.height or "")
          return false
        end })
      end
    end
"##;

impl App {
    fn start(script: &str) -> Self {
        let cx = TestAppContext::single();
        take_reported();
        let rt = Runtime::new(None).unwrap();
        rt.lua().load(PRELUDE).exec().unwrap();
        let app = Self { rt, cx };
        app.lua(script);
        app
    }

    fn lua(&self, chunk: &str) {
        self.cx.update(|cx| self.rt.exec_lua(chunk, cx)).unwrap();
        self.cx.run_until_parked();
    }

    fn eval<T: mlua::FromLuaMulti>(&self, expr: &str) -> T {
        let chunk = self.rt.lua().load(format!("return {expr}"));
        chunk.eval().unwrap()
    }

    fn log(&self) -> Vec<String> {
        let lines = self.eval("lines");
        self.rt.lua().load("lines = {}").exec().unwrap();
        lines
    }

    /// The gpui window of a Lua window.
    fn window(&self, win: u64) -> AnyWindowHandle {
        self.rt.shared.borrow().window(win).unwrap().0
    }

    fn visual(&self, win: u64) -> VisualTestContext {
        VisualTestContext::from_window(self.window(win), &self.cx)
    }

    /// The user clicks the close button. Returns whether the window closed.
    fn close_button(&self, win: u64) -> bool {
        let window = self.window(win);
        let closes = self.visual(win).simulate_close();
        if closes {
            // What gpui does when the system has closed the window.
            self.cx
                .update(|cx| window.update(cx, |_, window, _| window.remove_window()))
                .unwrap();
        }
        self.cx.run_until_parked();
        closes
    }

    fn resize(&self, win: u64, width: f32, height: f32) {
        let window = self.window(win);
        self.cx
            .simulate_window_resize(window, size(px(width), px(height)));
        self.cx.run_until_parked();
    }

    fn count(&self) -> usize {
        self.cx.windows().len()
    }
}

#[test]
fn options_place_the_window() {
    let app = App::start(
        r#"
        a = show("a", { x = 40, y = 60, width = 300, height = 200, min_width = 100,
                        resizable = false, minimizable = false, movable = false,
                        titlebar = "transparent", kind = "floating", focus = false })
        b = show("b", { x = 10, width = 300, height = 200, titlebar = "none", kind = "popup" })
        "#,
    );
    let state = "(function(s) return s.x, s.y, s.width, s.height, s.title end)";
    assert_eq!(
        app.eval::<(f32, f32, f32, f32, String)>(&format!("{state}(gpui.api.win_get_state(a))")),
        (40., 60., 300., 200., "a".into())
    );
    // The axis that isn't given is centered.
    let (x, y): (f32, f32) = app.eval(&format!("{state}(gpui.api.win_get_state(b))"));
    assert_eq!(x, 10.);
    assert!(y > 60., "{y}");
    assert_eq!(app.eval::<Vec<u64>>("gpui.api.list_wins()"), [1, 2]);
    assert!(take_reported().is_empty());
}

#[test]
fn wrong_options_and_handles_are_errors_at_the_caller() {
    let app = App::start("win = show('a')");
    let open = |opts: &str| {
        format!("gpui.api.open_window({{ render = function() return '' end, {opts} }})")
    };
    for (chunk, message) in [
        (open("x = 'left'"), "opts.x must be a number, got 'left'"),
        (open("y = 0/0"), "opts.y must be a number"),
        (open("min_width = -1"), "opts.min_width must be 0 or more"),
        (open("width = 0"), "opts.width must be more than 0"),
        (
            open("resizable = 1"),
            "opts.resizable must be a boolean, got 1",
        ),
        (
            open("titlebar = 'big'"),
            "opts.titlebar must be \"normal\", \"transparent\" or \"none\", got 'big'",
        ),
        (open("kind = false"), "opts.kind must be \"normal\""),
        (open("on_close_request = 1"), "must be a function, got 1"),
        (open("nope = 1"), "unknown option 'nope'"),
        (open("maximized = true, fullscreen = true"), "exclude"),
        (
            open("titlebar = 'none', resizable = true"),
            "can't be resizable",
        ),
        ("gpui.api.win_close(7)".into(), "win_close: no window 7"),
        (
            "gpui.api.win_get_state(0)".into(),
            "win_get_state: no window 0",
        ),
        (
            "gpui.api.win_set_size(win, 100, -5)".into(),
            "win_set_size: height must be more than 0",
        ),
        ("gpui.api.win_set_title(win, {})".into(), "win_set_title"),
        (
            "gpui.api.win_set_fullscreen(win)".into(),
            "on must be a boolean, got nil",
        ),
    ] {
        let lua = app.rt.lua();
        let result = lua.load(&chunk).set_name("=user").exec();
        let error = result.expect_err(&chunk).to_string();
        assert!(error.contains("user:1: "), "{chunk}: {error}");
        assert!(error.contains(message), "{chunk}: {error}");
    }
    app.cx.run_until_parked();
    assert_eq!(app.count(), 1, "nothing opened");
}

#[test]
fn functions_change_the_window_and_the_state() {
    // Called before gpui has opened the window.
    let app = App::start(
        r#"
        win = show("a", { width = 300, height = 200 })
        gpui.api.win_set_title(win, "early")
        before = gpui.api.win_get_state(win) == nil and #gpui.api.list_wins() == 0
        "#,
    );
    assert!(app.eval::<bool>("before"), "not open yet");
    let title = |app: &App| {
        let title: String = app.eval("gpui.api.win_get_state(win).title");
        assert_eq!(app.visual(1).window_title(), Some(title.clone()));
        title
    };
    assert_eq!(title(&app), "early");
    app.lua("gpui.api.win_set_title(win, 'late')");
    assert_eq!(title(&app), "late");

    app.lua("gpui.api.win_set_size(win, 500, 1e6)");
    let bounds = app.visual(1).update(|window, _| window.bounds());
    assert_eq!(bounds.size.width, px(500.));
    assert!(bounds.size.height < px(5000.), "limited to the screen");

    assert!(!app.eval::<bool>("gpui.api.win_get_state(win).active"));
    app.lua("gpui.api.win_activate(win)");
    assert!(app.eval::<bool>("gpui.api.win_get_state(win).active"));
    assert!(take_reported().is_empty());
}

#[test]
fn the_last_fullscreen_call_wins() {
    let app = App::start("win = show('a', { fullscreen = true })");
    let fullscreen = |app: &App| {
        let state: bool = app.eval("gpui.api.win_get_state(win).fullscreen");
        let is = app.visual(1).update(|window, _| window.is_fullscreen());
        assert_eq!(is, state);
        is
    };
    let wait = |app: &App| {
        app.cx.executor().advance_clock(Duration::from_secs(5));
        app.cx.run_until_parked();
    };
    assert!(fullscreen(&app));
    // While the system may still be busy with the first change.
    app.lua("gpui.api.win_set_fullscreen(win, false)");
    wait(&app);
    assert!(!fullscreen(&app));
    app.lua("for _, on in ipairs({ true, true }) do gpui.api.win_set_fullscreen(win, on) end");
    wait(&app);
    assert!(fullscreen(&app));
    app.lua("gpui.api.win_set_fullscreen(win, false)");
    app.lua("gpui.api.win_close(win)");
    wait(&app);
    assert_eq!(app.count(), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn events_come_in_order() {
    let app = App::start("events() a = show('a') b = show('b')");
    assert_eq!(app.log(), ["WinNew 1  ", "WinNew 2  "]);
    app.lua("gpui.api.win_activate(a)");
    app.lua("gpui.api.win_activate(b)");
    assert_eq!(app.log(), ["WinEnter 1  ", "WinLeave 1  ", "WinEnter 2  "]);
    app.resize(1, 320., 240.);
    app.resize(1, 320., 240.);
    assert_eq!(app.log(), ["WinResized 1 320 240"]);
    app.lua("gpui.api.win_close(b)");
    assert_eq!(app.log(), ["WinLeave 2  ", "WinClosed 2  "]);
    assert!(app.close_button(1));
    assert_eq!(app.log(), ["WinClosed 1  "]);
    assert!(take_reported().is_empty());
}

#[test]
fn renders_that_read_the_state_follow_it() {
    let app = App::start(
        r#"
        a = show("a", { render = function(win)
          local s = gpui.api.win_get_state(win)
          size = s.width .. "x" .. s.height .. " " .. s.title
          return size
        end })
        b = show("b", { render = function() wins = #gpui.api.list_wins() return "" end })
        c = show("c")
        "#,
    );
    let renders = |app: &App| -> Vec<u32> { app.eval("{ renders.a, renders.b, renders.c }") };
    let before = renders(&app);
    app.resize(1, 320., 240.);
    assert_eq!(app.eval::<String>("size"), "320x240 a");
    app.lua("gpui.api.win_set_title(a, 'x')");
    assert_eq!(app.eval::<String>("size"), "320x240 x");
    assert_eq!(app.eval::<u32>("wins"), 3);
    app.lua("gpui.api.win_close(c)");
    assert_eq!(app.eval::<u32>("wins"), 2);
    // Only those that asked.
    assert_eq!(renders(&app), [before[0] + 2, before[1] + 1, before[2]]);

    // An autocmd re-renders every window, unless it returns false.
    app.lua(
        r#"gpui.api.create_autocmd("WinResized", { callback = function() return quiet end })
           quiet = false"#,
    );
    let before = renders(&app);
    app.resize(2, 320., 240.);
    assert_eq!(renders(&app), before);
    app.lua("quiet = nil");
    app.resize(2, 330., 240.);
    assert_eq!(renders(&app), [before[0] + 1, before[1] + 1, before[2]]);
    assert!(take_reported().is_empty());
}

#[test]
fn an_app_can_refuse_to_close() {
    let app = App::start(
        r#"
        win = show("a", { on_close_request = function(win)
          log("asked", win)
          if dirty then asking = true return false end
        end })
        dirty = true
        "#,
    );
    let before: u32 = app.eval("renders.a");
    assert!(!app.close_button(1));
    assert_eq!(app.count(), 1);
    assert_eq!(app.eval::<u32>("renders.a"), before + 1, "it re-renders");
    app.lua("dirty = false");
    assert!(app.close_button(1));
    assert_eq!(app.log(), ["asked 1", "asked 1"]);
    assert_eq!(app.count(), 0);

    // win_close doesn't ask.
    app.lua("dirty = true win = show('b', { on_close_request = function() return false end })");
    app.lua("gpui.api.win_close(win)");
    assert_eq!(app.count(), 0);
    assert!(take_reported().is_empty());

    // An error doesn't keep it open.
    app.lua("win = show('c', { on_close_request = function() error('oops') end })");
    assert!(app.close_button(app.eval("win")));
    let reported = take_reported();
    assert_eq!(reported.len(), 1);
    assert!(reported[0].contains("oops"), "{reported:?}");

    // One that closes the window itself leaves that to win_close.
    app.lua("win = show('d', { on_close_request = function(w) gpui.api.win_close(w) end })");
    // (`simulate_close` wants the window to be there afterwards.)
    let win = app.eval("win");
    let window = app.window(win);
    let closes = app.cx.update(|cx| {
        window.update(cx, |_, _, cx| {
            crate::window::may_close(&app.rt, win, window, cx)
        })
    });
    assert!(!closes.unwrap());
    app.cx.run_until_parked();
    assert_eq!(app.count(), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn closed_windows_are_left_alone() {
    let app = App::start("win = show('a') other = show('b')");
    app.lua(
        r#"
        gpui.api.win_close(win)
        gpui.api.win_close(win)
        gpui.api.win_set_title(win, "gone")
        gpui.api.win_activate(win)
        "#,
    );
    assert_eq!(app.count(), 1);
    app.lua(
        r#"
        assert(gpui.api.win_get_state(win) == nil)
        for _, name in ipairs({ "close", "activate", "minimize", "zoom" }) do
          gpui.api["win_" .. name](win)
        end
        gpui.api.win_set_title(win, "gone")
        gpui.api.win_set_size(win, 10, 10)
        gpui.api.win_set_fullscreen(win, true)
        gpui.api.notify(win)
        gpui.api.focus(win, "x")
        gpui.api.set_value(win, "x", "y")
        gpui.api.scroll_to(win, "x", 1)
        "#,
    );
    assert_eq!(app.eval::<Vec<u64>>("gpui.api.list_wins()"), [2]);
    assert!(take_reported().is_empty());
}

#[test]
fn a_window_can_close_and_open_again_in_one_go() {
    let app = App::start(
        r#"
        events()
        local function input() return gpui.ui.input({ id = "name" }) end
        function open(title) return show("a", { title = title, render = input }) end
        win = open("one")
        "#,
    );
    app.log();
    app.lua(
        r#"
        gpui.api.win_close(win)
        assert(open("two") == win)
        gpui.api.focus(win, "name")
        gpui.api.set_value(win, "name", "text")
        "#,
    );
    assert_eq!(app.count(), 1);
    assert_eq!(app.log(), ["WinClosed 1  ", "WinNew 1  "]);
    assert_eq!(
        app.eval::<String>("gpui.api.win_get_state(win).title"),
        "two"
    );
    // The new window got what was meant for it.
    app.visual(1).simulate_input("!");
    assert_eq!(
        app.eval::<String>("gpui.api.get_value(win, 'name')"),
        "text!"
    );
    // Before gpui has opened it: the last call counts.
    app.lua("gpui.api.win_close(win)");
    app.lua("open('three') gpui.api.win_close(win) open('four')");
    assert_eq!(app.count(), 1);
    app.lua("gpui.api.win_close(win)");
    app.lua("open('five') gpui.api.win_close(win)");
    assert_eq!(app.count(), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn a_window_can_close_from_its_own_code() {
    let app = App::start(
        r#"
        Inner = gpui.component({
          mount = function(self)
            self:timer(10, 10, function() log("tick") end)
            self:on_cleanup(function() log("cleanup") end)
          end,
          unmount = function() log("unmount") end,
          render = function()
            return gpui.ui.div({}, {
              gpui.ui.input({ id = "name", on_blur = function() log("blur") end }),
              gpui.ui.img({ src = "missing.png", on_error = function() end }),
              gpui.ui.list({ id = "rows", count = 100, item_height = 20,
                             render_item = function(i) return "row " .. i end,
                             style = { h = 60 } }),
            })
          end,
        })
        function open()
          win = show("a", { width = 300, height = 200, render = function(win)
            if in_render then gpui.api.win_close(win) end
            return gpui.ui.div({ style = { size_full = true },
              on_click = function()
                gpui.api.win_close(win)
                gpui.api.focus(win, "name")
                gpui.api.notify(win)
              end }, { Inner() })
          end })
        end
        open()
        gpui.api.focus(win, "name")
        "#,
    );
    let done = |app: &App| {
        app.cx.executor().advance_clock(Duration::from_secs(1));
        app.cx.run_until_parked();
        let log = app.log();
        let ends: Vec<_> = log.iter().filter(|l| *l != "tick").collect();
        assert_eq!(ends.len(), 2, "{log:?}");
        app.cx.executor().advance_clock(Duration::from_secs(1));
        app.cx.run_until_parked();
        assert_eq!(app.log(), [] as [String; 0], "timers have stopped");
        assert_eq!(app.count(), 0);
        assert_eq!(take_reported(), [] as [String; 0]);
    };
    // From an event handler.
    app.visual(1)
        .simulate_click(point(px(150.), px(190.)), Modifiers::default());
    done(&app);

    // From render, at a later frame and in the very first one.
    app.lua("open()");
    app.lua("in_render = true gpui.api.notify(win)");
    done(&app);
    app.lua("open()");
    done(&app);

    // With an overlay open, which is cancelled.
    app.lua("in_render = false open()");
    app.lua(
        "gpui.ui.select({ 'one' }, { win = win }, function(item) log('picked', item) end)
         gpui.api.win_close(win)",
    );
    assert!(app.log().contains(&"picked nil".to_string()));
    assert_eq!(app.count(), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn quitting_closes_the_windows_with_a_message_box_first() {
    let app = App::start(
        r#"
        a, b, c = show("a"), show("b"), show("c")
        function ask(win)
          gpui.dialog.message("Sure?", { win = win, buttons = { "Yes", "No" } },
            function(err, i) log("answer", err, i) end)
        end
        ask(a)
        "#,
    );
    // Answered: no reason to close it.
    app.cx.simulate_prompt_answer("No");
    app.cx.run_until_parked();
    assert_eq!(app.log(), ["answer nil 2"]);

    // Closing a window takes its box along.
    app.lua("ask(b)");
    app.lua("gpui.api.win_close(b)");
    assert_eq!(app.log(), ["answer nil nil"]);

    // A component that is gone doesn't wait for the answer, but the box is there.
    app.lua(
        r#"
        local Asks = gpui.component({
          mount = function(self)
            self:async(function() gpui.dialog.message("Sure?", { win = c }) end)
          end,
          render = function() return "" end,
        })
        shown = true
        a = show("a", { render = function() return shown and Asks() or "" end })
        "#,
    );
    app.lua("shown = false gpui.api.notify(a)");
    // (gpui's test platform doesn't really quit.)
    app.lua("gpui.api.quit()");
    assert_eq!(app.eval::<Vec<u64>>("gpui.api.list_wins()"), [1]);
    assert!(take_reported().is_empty());
}

#[test]
fn overlays_go_to_the_active_floating_window() {
    let app = App::start("a = show('a') b = show('b', { kind = 'floating' })");
    app.lua("gpui.api.win_activate(b)");
    app.lua("gpui.cmdline.open({ text = 'x' })");
    let line = "gpui.api.get_value(b, 'gpui.cmdline')";
    assert_eq!(app.eval::<Option<String>>(line).as_deref(), Some("x"));
}

#[test]
fn a_reload_keeps_the_window_and_replaces_its_close_handler() {
    let dir = TempDir::new("window-reload");
    let ui = |answer: &str| {
        format!(
            "local M = {{}}
             function M.view() return '' end
             function M.may_close() return {answer} end
             return M"
        )
    };
    let init = |title: &str| {
        format!(
            "local ui = require('ui')
             win = gpui.api.open_window({{ title = '{title}', x = 10, render = ui.view,
                                           on_close_request = ui.may_close }})"
        )
    };
    dir.write("lua/ui.lua", &ui("false"));
    dir.write("init.lua", &init("one"));
    let cx = TestAppContext::single();
    take_reported();
    let host = Host::new().init(dir.path().join("init.lua"));
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    let app = App { rt, cx };
    assert!(!app.close_button(1));

    // Only the module: init.lua doesn't call open_window again.
    dir.write("lua/ui.lua", &ui("nil"));
    app.lua("gpui.api.reload('ui')");
    let handler = |app: &App| app.visual(1).simulate_close();
    assert!(handler(&app), "the new function is used");

    dir.write("lua/ui.lua", &ui("false"));
    dir.write("init.lua", &init("two"));
    app.lua("gpui.api.win_set_title(win, 'other')");
    app.lua("gpui.api.reload()");
    assert_eq!(app.count(), 1);
    assert!(!handler(&app));
    assert_eq!(
        app.eval::<String>("gpui.api.win_get_state(win).title"),
        "two"
    );

    // A file that fails to load doesn't get to close windows.
    dir.write("init.lua", "gpui.api.win_close(1) error('broken')");
    app.lua("gpui.api.reload()");
    assert_eq!(app.count(), 1);
    assert_eq!(take_reported().len(), 1);
}
