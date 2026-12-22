//! Hot reload tests: modules, scripts, windows, state, errors, autocmds, and
//! the watcher's debounce (headless; files live in temporary directories).

use std::path::PathBuf;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{TestAppContext, VisualTestContext};

use crate::host_tests::TempDir;
use crate::reload::Target;
use crate::runtime::take_reported;
use crate::watch::{DEBOUNCE, next_burst};
use crate::{Host, Runtime};

/// An app in a temporary directory, started headless.
struct TestApp {
    dir: TempDir,
    cx: TestAppContext,
    rt: Runtime,
}

impl TestApp {
    fn start(tag: &str, files: &[(&str, &str)]) -> Self {
        Self::start_with(tag, files, |host| host)
    }

    fn start_with(tag: &str, files: &[(&str, &str)], setup: impl FnOnce(Host) -> Host) -> Self {
        let dir = TempDir::new(tag);
        for (name, src) in files {
            dir.write(name, src);
        }
        let cx = TestAppContext::single();
        take_reported();
        let host = setup(Host::new().init(dir.path().join("init.lua")));
        let rt = cx.update(|cx| host.attach(cx)).unwrap();
        cx.run_until_parked();
        Self { dir, cx, rt }
    }

    fn lua(&self, src: &str) {
        self.cx.update(|cx| self.rt.exec_lua(src, cx)).unwrap();
        self.cx.run_until_parked();
    }

    fn eval<T: mlua::FromLua>(&self, expr: &str) -> T {
        self.rt.lua().load(format!("return {expr}")).eval().unwrap()
    }

    /// Writes a file and reloads as the watcher would.
    fn save(&self, name: &str, src: &str) {
        let path = self.dir.write(name, src);
        self.changed(path);
    }

    fn changed(&self, path: PathBuf) {
        self.cx
            .update(|cx| self.rt.reload_target(Target::Changed(vec![path]), cx));
        self.cx.run_until_parked();
    }

    /// Presses keys in the first window.
    fn press(&self, keys: &str) {
        let mut vcx = VisualTestContext::from_window(self.cx.windows()[0], &self.cx);
        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
    }

    fn windows(&self) -> usize {
        self.cx.windows().len()
    }
}

const INIT: &str = r#"
    local ui = require("ui")
    inits = (inits or 0) + 1
    gpui.g.n = gpui.g.n or 41
    win = gpui.api.open_window({ render = function() out = ui.view(); return out end })
"#;

#[test]
fn a_changed_module_is_rendered_and_state_survives() {
    let app = TestApp::start(
        "reload-module",
        &[
            ("init.lua", INIT),
            (
                "lua/ui.lua",
                "local M = {} function M.view() return 'old ' .. gpui.g.n end return M",
            ),
        ],
    );
    assert_eq!(app.eval::<String>("out"), "old 41");
    app.lua("gpui.g.n = 42");
    app.save(
        "lua/ui.lua",
        "local M = {} function M.view() return 'new ' .. gpui.g.n end return M",
    );
    assert_eq!(app.eval::<String>("out"), "new 42");
    assert_eq!(app.eval::<i64>("inits"), 1, "init.lua was not run again");
    assert_eq!(app.windows(), 1);
    assert!(take_reported().is_empty());
}

#[test]
fn many_reloads_keep_old_references_working() {
    let app = TestApp::start(
        "reload-many",
        &[
            (
                "init.lua",
                r#"
                first = require("m")
                obj = first.new()
                "#,
            ),
            ("lua/m.lua", "return { new = function() end }"),
        ],
    );
    // More reloads than LuaJIT follows chained __index tables (100).
    for i in 0..150 {
        app.save(
            "lua/m.lua",
            &format!(
                r#"
                local M = {{ version = {i} }}
                M.__index = M
                function M.new() return setmetatable({{}}, M) end
                function M:get() return {i} end
                function M.bump() M.version = M.version + 1000 end
                return M
                "#
            ),
        );
        if i == 0 {
            app.lua("obj = first.new()");
        }
    }
    assert_eq!(app.eval::<i64>("first.version"), 149);
    assert_eq!(app.eval::<i64>("obj:get()"), 149, "old objects get methods");
    app.lua("first.bump()");
    assert_eq!(app.eval::<i64>("first.version"), 1149);
    app.lua("first.version = 7");
    assert_eq!(app.eval::<i64>("require('m').version"), 7);
}

#[test]
fn a_syntax_error_keeps_the_old_code_and_is_reported() {
    let app = TestApp::start(
        "reload-syntax",
        &[
            ("init.lua", INIT),
            (
                "lua/ui.lua",
                "return { view = function() return 'old' end }",
            ),
        ],
    );
    app.save("lua/ui.lua", "return { view = function( }");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("module 'ui'"), "{errors:?}");
    assert!(errors[0].contains("ui.lua:1:"), "{errors:?}");
    app.lua("out = nil");
    app.cx.update(|cx| app.rt.notify_all(cx));
    app.cx.run_until_parked();
    assert_eq!(app.eval::<String>("out"), "old", "old code still renders");
    assert!(app.rt.reload_error().unwrap().contains("ui.lua:1:"));

    app.save(
        "lua/ui.lua",
        "return { view = function() return 'fixed' end }",
    );
    assert_eq!(app.eval::<String>("out"), "fixed");
    assert_eq!(app.rt.reload_error(), None);
    assert!(take_reported().is_empty());
}

#[test]
fn a_file_that_failed_is_retried_when_its_dependency_is_fixed() {
    let app = TestApp::start(
        "reload-retry",
        &[
            ("init.lua", INIT),
            (
                "lua/ui.lua",
                "return { view = function() return 'old' end }",
            ),
        ],
    );
    app.dir.write("lua/dep.lua", "error('dep is broken')");
    app.save(
        "lua/ui.lua",
        "local dep = require('dep') return { view = function() return dep.text end }",
    );
    assert!(take_reported()[0].contains("dep is broken"));
    app.save("lua/dep.lua", "return { text = 'from dep' }");
    assert_eq!(app.eval::<String>("out"), "from dep");
    assert!(take_reported().is_empty());
}

#[test]
fn render_given_as_a_module_function_is_switched() {
    let app = TestApp::start(
        "reload-render",
        &[
            (
                "init.lua",
                "gpui.api.open_window({ render = require('ui').view })",
            ),
            ("lua/ui.lua", "return { view = function() out = 'old' end }"),
        ],
    );
    app.save("lua/ui.lua", "return { view = function() out = 'new' end }");
    assert_eq!(app.eval::<String>("out"), "new");
}

#[test]
fn a_reloaded_script_reuses_its_windows() {
    let script = |text: &str| {
        format!(
            r#"
            wins = wins or {{}}
            for i = 1, 2 do
              wins[#wins + 1] = gpui.api.open_window({{
                title = "{text}", render = function() out = "{text}" end,
              }})
            end
            "#
        )
    };
    let app = TestApp::start("reload-script", &[("init.lua", &script("old"))]);
    assert_eq!(app.windows(), 2);
    app.save("init.lua", &script("new"));
    assert_eq!(app.windows(), 2);
    assert_eq!(app.eval::<String>("out"), "new");
    assert_eq!(
        app.eval::<String>("table.concat(wins, ',')"),
        "1,2,1,2",
        "the handles stay valid"
    );

    // A failed run leaves the windows alone.
    app.save("init.lua", &(script("broken") + "\nerror('late')"));
    assert!(take_reported()[0].contains("late"));
    app.cx.update(|cx| app.rt.notify_all(cx));
    app.cx.run_until_parked();
    assert_eq!(app.windows(), 2);
    assert_eq!(app.eval::<String>("out"), "new");
}

#[test]
fn an_open_window_id_is_reused() {
    let app = TestApp::start("reload-id", &[("init.lua", "")]);
    let open = |text: &str| {
        format!(
            "win = gpui.api.open_window({{ id = 'main', render = function() out = '{text}' end }})"
        )
    };
    app.lua(&open("a"));
    let win: i64 = app.eval("win");
    app.lua(&open("b"));
    // Twice before gpui has opened it, for another id.
    app.lua(
        r#"
        for i = 1, 2 do
          gpui.api.open_window({ id = "other", render = function() other = i end })
        end
        "#,
    );
    assert_eq!(app.windows(), 2);
    assert_eq!(app.eval::<i64>("win"), win);
    assert_eq!(app.eval::<String>("out"), "b");
    assert_eq!(app.eval::<i64>("other"), 2);
}

#[test]
fn focus_survives_reloads_and_the_error_banner() {
    // Handlers return false: only the reload itself may re-render.
    let script = |tag: &str| {
        format!(
            r#"
            function box(id)
              return gpui.ui.div({{ id = id, focusable = true, on_key_down = function(ev)
                keys = (keys or "") .. "{tag}" .. id .. ev.key .. " "
                return false
              end }})
            end
            win = gpui.api.open_window({{ id = "main", render = function()
              renders = (renders or 0) + 1
              return gpui.ui.div({{}}, {{ box("a"), box("b") }})
            end }})
            "#
        )
    };
    let app = TestApp::start("reload-focus", &[("init.lua", &script("1"))]);
    app.lua("gpui.api.focus(win, 'b')");
    app.press("x");
    app.save("init.lua", &script("2"));
    let renders: i64 = app.eval("renders");
    app.press("x");
    assert_eq!(
        app.eval::<i64>("renders"),
        renders,
        "false skips the render"
    );

    app.save("init.lua", "error('broken')");
    assert!(app.rt.reload_error().is_some());
    take_reported();
    app.press("y");
    app.save("init.lua", &script("3"));
    app.press("z");
    assert_eq!(app.eval::<String>("keys"), "1bx 2bx 2by 3bz ");
    assert_eq!(app.windows(), 1);
    assert!(take_reported().is_empty());
}

#[test]
fn the_error_banner_shows_the_start_of_the_message_and_leaves_room() {
    let app = TestApp::start(
        "reload-banner",
        &[(
            "init.lua",
            "gpui.api.open_window({ width = 420, height = 260, render = function() return 'x' end })",
        )],
    );
    app.save("init.lua", "error(('a long message ' .. '\\n'):rep(100))");
    take_reported();
    let error = app.rt.reload_error().unwrap();
    assert!(error.contains("a long message"), "{error}");
    assert!(!error.contains("stack traceback"), "{error}");
    let mut vcx = VisualTestContext::from_window(app.cx.windows()[0], &app.cx);
    let window = vcx.update(|window, _| window.viewport_size());
    let banner = vcx.debug_bounds("reload-error").unwrap();
    assert_eq!(banner.bottom(), window.height);
    assert!(banner.top() > window.height * 0.3, "{banner:?}");
}

#[test]
fn an_input_keeps_its_text_and_focus() {
    let script = |tag: &str| {
        format!(
            r#"
            win = gpui.api.open_window({{ render = function()
              if fail then error("render failed") end
              return gpui.ui.div({{}}, {{
                "{tag}",
                gpui.ui.input({{ id = "name", value = "ab", on_change = function(ev)
                  changes = (changes or "") .. "{tag}:" .. ev.value .. " "
                end }}),
              }})
            end }})
            "#
        )
    };
    let app = TestApp::start("reload-input", &[("init.lua", &script("1"))]);
    let value = || app.eval::<String>("gpui.api.get_value(win, 'name')");
    app.lua("gpui.api.focus(win, 'name')");
    // The cursor stays too: "left" is only pressed before the reload.
    app.press("c left");
    app.save("init.lua", &script("2"));
    assert_eq!(value(), "abc");
    app.press("d");
    assert_eq!(value(), "abdc");

    // A failed reload doesn't touch the input, whatever it asked for first.
    app.save(
        "init.lua",
        "gpui.api.set_value(win, 'name', 'lost') error('broken')",
    );
    assert_eq!(take_reported().len(), 1);
    assert_eq!(value(), "abdc");
    app.press("e");

    // Neither does new code whose render fails until the next save.
    app.save("init.lua", &(script("3") + "fail = true"));
    assert!(take_reported()[0].contains("render failed"));
    app.save("init.lua", &(script("4") + "fail = false"));
    app.press("f");
    assert_eq!(value(), "abdefc");
    assert_eq!(
        app.eval::<String>("changes"),
        "1:abc 2:abdc 2:abdec 4:abdefc "
    );
    assert!(take_reported().is_empty());
}

#[test]
fn reloaded_key_bindings_replace_the_old_ones() {
    let script = |tag: &str| {
        format!(
            r#"
            gpui.keymap.set("global", "ctrl-k", function() log = (log or "") .. "{tag}" end)
            gpui.keymap.set("global", "ctrl-r", "Say")
            gpui.api.create_user_command("Say", function() log = (log or "") .. "say{tag}" end)
            "#
        )
    };
    let window = "gpui.api.open_window({ render = function() return 'x' end })";
    let app = TestApp::start(
        "reload-keymap",
        &[("init.lua", window), ("plugin/keys.lua", &script("1"))],
    );
    let bindings = |app: &TestApp| {
        app.cx
            .update(|cx| cx.key_bindings().borrow().bindings().count())
    };
    assert_eq!(bindings(&app), 2);
    app.press("ctrl-k ctrl-r");
    for tag in ["2", "3"] {
        app.save("plugin/keys.lua", &script(tag));
        app.press("ctrl-k ctrl-r");
    }
    assert_eq!(app.eval::<String>("log"), "1say12say23say3");
    assert_eq!(app.eval::<i64>("#gpui.keymap.list()"), 2);
    assert_eq!(bindings(&app), 2);

    // A failed reload keeps the old bindings and commands working.
    app.lua("log = ''");
    app.save(
        "plugin/keys.lua",
        &(script("bad") + "gpui.keymap.set('global', 'ctrl-n', 'Say') error('late')"),
    );
    assert!(take_reported()[0].contains("late"));
    app.press("ctrl-k ctrl-r ctrl-n");
    assert_eq!(app.eval::<String>("log"), "3say3");
    assert_eq!(bindings(&app), 2);

    // And bindings can still change afterwards.
    app.save("plugin/keys.lua", &script("4"));
    app.press("ctrl-k ctrl-r");
    assert_eq!(app.eval::<String>("log"), "3say34say4");
}

#[test]
fn reload_command_reloads_everything_and_fires_lua_reload() {
    let app = TestApp::start(
        "reload-all",
        &[
            (
                "init.lua",
                r#"
                require("a")
                inits = (inits or 0) + 1
                gpui.api.create_autocmd("LuaReload", { callback = function(ev)
                  events = (events or 0) + 1
                  modules = table.concat(ev.data.modules, ",")
                  files = #ev.data.files
                end })
                "#,
            ),
            ("lua/a.lua", "require('b') return {}"),
            ("lua/b.lua", "bs = (bs or 0) + 1 return {}"),
            ("plugin/p.lua", "plugins = (plugins or 0) + 1"),
        ],
    );
    for round in 1..=3 {
        app.lua("gpui.api.exec_command('Reload')");
        assert_eq!(app.eval::<i64>("inits"), round + 1);
        assert_eq!(app.eval::<i64>("plugins"), round + 1);
        assert_eq!(app.eval::<i64>("bs"), round + 1, "loaded once per reload");
        assert_eq!(app.eval::<i64>("events"), round, "autocmds don't pile up");
    }
    assert_eq!(app.eval::<String>("modules"), "b,a");
    assert_eq!(app.eval::<i64>("files"), 4);

    app.lua("gpui.api.reload('b')");
    assert_eq!(app.eval::<String>("modules"), "b");
    assert_eq!(app.eval::<i64>("inits"), 4);
    let err = app
        .cx
        .update(|cx| app.rt.exec_lua("gpui.api.reload('nope')", cx))
        .unwrap_err()
        .to_string();
    assert!(err.contains("exec_lua:1: reload: 'nope' is not"), "{err}");
}

#[test]
fn autocmd_api() {
    let app = TestApp::start("autocmd", &[("init.lua", "")]);
    app.lua(
        r#"
        n = 0
        id = gpui.api.create_autocmd("LuaReload", { callback = function() n = n + 1 end })
        gpui.api.create_autocmd("LuaReload", { callback = function() n = n + 10 return true end })
        "#,
    );
    app.lua("gpui.api.reload()");
    assert_eq!(app.eval::<i64>("n"), 11);
    app.lua("gpui.api.reload()");
    assert_eq!(app.eval::<i64>("n"), 12, "returning true deletes it");
    app.lua("gpui.api.del_autocmd(id) gpui.api.reload()");
    assert_eq!(app.eval::<i64>("n"), 12);
    for (src, message) in [
        ("gpui.api.del_autocmd(99)", "no autocmd with id 99"),
        ("gpui.api.create_autocmd('Nope', {})", "unknown event"),
        ("gpui.api.create_autocmd('LuaReload', {})", "is required"),
        (
            "gpui.api.create_autocmd('LuaReload', { group = 1 })",
            "unknown option 'group'",
        ),
    ] {
        let err = app.rt.lua().load(src).exec().unwrap_err().to_string();
        assert!(err.contains(message), "{err}");
    }
}

#[test]
fn module_tables_kept_in_gpui_g_are_not_emptied() {
    let app = TestApp::start(
        "reload-shared",
        &[
            ("init.lua", "require('state')"),
            (
                "lua/state.lua",
                "gpui.g.s = gpui.g.s or { n = 5 } return gpui.g.s",
            ),
        ],
    );
    app.save("lua/state.lua", "return { n = 6 }");
    assert_eq!(app.eval::<i64>("gpui.g.s.n"), 5);
    assert_eq!(app.eval::<i64>("require('state').n"), 6);
}

#[test]
fn unchanged_and_unknown_files_do_nothing_but_new_plugins_load() {
    let app = TestApp::start("reload-noop", &[("init.lua", "inits = (inits or 0) + 1")]);
    app.changed(app.dir.path().join("init.lua"));
    app.save("lua/unused.lua", "error('never loaded')");
    assert_eq!(app.eval::<i64>("inits"), 1);
    app.save("plugin/new.lua", "plugin = true");
    assert!(app.eval::<bool>("plugin"));
    assert!(take_reported().is_empty());
}

#[test]
fn a_burst_of_changes_is_gathered() {
    let cx = TestAppContext::single();
    let (tx, mut rx) = unbounded::<PathBuf>();
    let executor = cx.executor();
    let bursts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let task = cx.foreground_executor().spawn({
        let bursts = bursts.clone();
        async move {
            while let Some(burst) = next_burst(&mut rx, &executor).await {
                bursts.borrow_mut().push(burst);
            }
        }
    });
    let send = |tx: &UnboundedSender<PathBuf>, name: &str| {
        tx.unbounded_send(name.into()).unwrap();
        cx.run_until_parked();
    };
    let almost = DEBOUNCE - Duration::from_millis(1);
    send(&tx, "b");
    for _ in 0..3 {
        cx.executor().advance_clock(almost);
        send(&tx, "a");
        assert!(bursts.borrow().is_empty(), "each change restarts the wait");
    }
    cx.executor().advance_clock(DEBOUNCE);
    cx.run_until_parked();
    send(&tx, "c");
    cx.executor().advance_clock(DEBOUNCE);
    cx.run_until_parked();
    let expected: [Vec<PathBuf>; 2] = [vec!["a".into(), "b".into()], vec!["c".into()]];
    assert_eq!(*bursts.borrow(), expected);
    drop(task);
}

/// The whole path, with the real file watcher (so in real time).
#[test]
fn watching_reloads_a_saved_file() {
    let app = TestApp::start_with(
        "reload-watch",
        &[
            ("init.lua", INIT),
            (
                "lua/ui.lua",
                "return { view = function() return 'old' end }",
            ),
        ],
        |host| host.watch(true),
    );
    app.dir.write(
        "lua/ui.lua",
        "return { view = function() return 'new' end }",
    );
    for _ in 0..1000 {
        app.cx.executor().advance_clock(DEBOUNCE);
        app.cx.run_until_parked();
        if app.eval::<String>("out") == "new" {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the watcher did not reload lua/ui.lua");
}

const COUNTER: &str = r#"
    local M = {}
    M.Counter = gpui.component({
      name = "Counter",
      init = function() inits = (inits or 0) + 1 return { n = 1 } end,
      render = function(self, props)
        shown[props.key] = "TAG" .. self.n
        return "x"
      end,
      mount = function(self) mounted = (mounted or 0) + 1; selves[self.props.key] = self end,
      unmount = function() unmounted = "TAG" end,
    })
    return M
"#;

#[test]
fn components_keep_their_state_across_reloads() {
    let app = TestApp::start(
        "reload-component",
        &[
            (
                "init.lua",
                r#"
                shown, selves = {}, {}
                local Counter = require("counter").Counter   -- a copied function
                win = gpui.api.open_window({ render = function()
                  return gpui.ui.div({}, { Counter({ key = "a" }), not gone and Counter({ key = "b" }) })
                end })
                "#,
            ),
            ("lua/counter.lua", &COUNTER.replace("TAG", "old")),
        ],
    );
    app.lua("selves.a:set({ n = 5 })");
    let shown = |app: &TestApp| app.eval::<String>("shown.a .. ' ' .. shown.b");
    assert_eq!(shown(&app), "old5 old1");

    // Another component before it in the file doesn't matter: it has a name.
    let new = COUNTER.replace("TAG", "new").replace(
        "local M = {}",
        "local M = {} M.Other = gpui.component({ render = print })",
    );
    app.save("lua/counter.lua", &new);
    assert_eq!(shown(&app), "new5 new1", "every instance, with its state");
    assert_eq!(app.eval::<i64>("inits"), 2);
    assert_eq!(app.eval::<i64>("mounted"), 2);
    assert!(take_reported().is_empty());

    // A version that fails after defining the component changes nothing.
    let broken = COUNTER
        .replace("TAG", "broken")
        .replace("return M\n", "error('oops')\n");
    app.save("lua/counter.lua", &broken);
    assert_eq!(take_reported().len(), 1);
    app.lua("selves.a:set({ n = 6 })");
    assert_eq!(shown(&app), "new6 new1");

    // An error in the new render is shown until the next version.
    let bad = COUNTER.replace("shown[props.key] =", "error('bad render') local _ =");
    app.save("lua/counter.lua", &bad);
    assert_eq!(take_reported().len(), 2, "one per instance");
    app.save("lua/counter.lua", &COUNTER.replace("TAG", "fixed"));
    assert_eq!(shown(&app), "fixed6 fixed1");
    app.lua("gone = true; gpui.api.notify(win)");
    assert_eq!(app.eval::<String>("unmounted"), "fixed");

    app.save(
        "lua/counter.lua",
        &COUNTER.replace(
            "return M\n",
            "gpui.component({ name = 'Counter', render = print })\n",
        ),
    );
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("already defines a component named 'Counter'"));
}

#[test]
fn an_open_command_line_survives_a_reload() {
    let init = |greeting: &str| {
        format!(
            r#"
            local ui = require("ui")
            gpui.cmdline.setup()
            gpui.api.create_user_command("Greet", function(ev)
              greeted = "{greeting} " .. ev.args
            end)
            win = gpui.api.open_window({{ render = function() return ui.view() end }})
            "#
        )
    };
    let app = TestApp::start(
        "reload-cmdline",
        &[
            ("init.lua", &init("hello")),
            (
                "lua/ui.lua",
                "return { view = function() return 'old' end }",
            ),
        ],
    );
    let line = || app.eval::<Option<String>>("gpui.api.get_value(win, 'gpui.cmdline')");
    app.press(": G r e e t space m e enter : G r e e t space y");
    assert_eq!(app.eval::<String>("greeted"), "hello me");
    app.save(
        "lua/ui.lua",
        "return { view = function() return 'new' end }",
    );
    app.save("init.lua", &init("hi"));
    app.save("init.lua", "error('broken')");
    assert_eq!(take_reported().len(), 1);
    assert_eq!(line().as_deref(), Some("Greet y"));
    // It still has the focus, and runs the new code.
    app.press("o u enter");
    assert_eq!(app.eval::<String>("greeted"), "hi you");
    assert_eq!(line(), None);
    // The history is still there.
    app.press(": up up");
    assert_eq!(line().as_deref(), Some("Greet me"));
    assert!(take_reported().is_empty());
}
