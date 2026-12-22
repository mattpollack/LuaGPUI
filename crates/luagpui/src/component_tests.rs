//! Headless tests of `gpui.component`: state, what re-renders, props,
//! lifecycle, `gpui.api` lookups and errors. Hot reload of components is
//! tested in `reload_tests.rs`.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use crate::runtime::{Runtime, take_reported};

/// `renders` counts render calls by name ("root" is the window's). `Counter`
/// shows a count in a 20px high row and counts clicks on it.
const PRELUDE: &str = r##"
    lines, renders, counts = {}, {}, {}
    function log(...)
      local t = { ... }
      for i = 1, select("#", ...) do t[i] = tostring(t[i]) end
      lines[#lines + 1] = table.concat(t, " ")
    end
    function rendered(name) renders[name] = (renders[name] or 0) + 1 end
    function row(opts, children)
      opts.style = { h = "20px", w_full = true }
      return gpui.ui.div(opts, children)
    end
    -- Opens a 300x200 window; build() returns the rows.
    function show(build)
      win = gpui.api.open_window({ width = 300, height = 200, render = function()
        rendered("root")
        return gpui.ui.div({ style = { size_full = true } }, build())
      end })
    end
    selves = {}
    Counter = gpui.component({
      name = "Counter",
      init = function(props) log("init", props.key) return { count = props.start or 0 } end,
      render = function(self, props)
        rendered(props.key)
        counts[props.key] = self.count
        return row({ on_click = function(ev)
          self.count = self.count + 1
          if props.quiet then return false end
        end }, { props.key .. self.count })
      end,
      mount = function(self) selves[self.props.key] = self log("mount", self.props.key) end,
      unmount = function(self) log("unmount", self.props.key) end,
    })
"##;

fn open(script: &str) -> (Runtime, VisualTestContext) {
    let cx = TestAppContext::single();
    take_reported();
    let rt = Runtime::new(None).unwrap();
    rt.lua().load(PRELUDE).exec().unwrap();
    cx.update(|cx| rt.exec_lua(script, cx)).unwrap();
    cx.run_until_parked();
    let vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    (rt, vcx)
}

fn eval<T: mlua::FromLuaMulti>(rt: &Runtime, expr: &str) -> T {
    rt.lua().load(format!("return {expr}")).eval().unwrap()
}

fn exec(rt: &Runtime, vcx: &mut VisualTestContext, chunk: &str) {
    vcx.update(|_, cx| rt.exec_lua(chunk, cx)).unwrap();
    vcx.run_until_parked();
}

fn log(rt: &Runtime) -> Vec<String> {
    eval(
        rt,
        "(function() local l = lines; lines = {}; return l end)()",
    )
}

/// Clicks the n-th 20px row, from 0. The mouse moves there first, so that
/// gpui's own redraws are not counted as the click's.
fn click(vcx: &mut VisualTestContext, row: u16) {
    let at = point(px(50.), px(f32::from(row) * 20. + 10.));
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
}

/// Render calls of root, a and b since the last call.
fn renders(rt: &Runtime) -> (i64, i64, i64) {
    eval(
        rt,
        "(function() local r = renders; renders = {}
           return r.root or 0, r.a or 0, r.b or 0 end)()",
    )
}

const TWO: &str = r#"
    start = 5
    show(function()
      return { Counter({ key = "a", start = start }), not gone and Counter({ key = "b", quiet = quiet }) }
    end)
"#;

#[test]
fn instances_have_their_own_state_and_rerender_alone() {
    let (rt, mut vcx) = open(TWO);
    assert_eq!(renders(&rt), (1, 1, 1));
    assert_eq!(eval::<(i64, i64)>(&rt, "counts.a, counts.b"), (5, 0));

    click(&mut vcx, 0);
    assert_eq!(eval::<(i64, i64)>(&rt, "counts.a, counts.b"), (6, 0));
    assert_eq!(renders(&rt), (0, 1, 0), "an event re-renders its component");

    exec(&rt, &mut vcx, "selves.b:set({ count = 9 })");
    assert_eq!(eval::<(i64, i64)>(&rt, "counts.a, counts.b"), (6, 9));
    assert_eq!(renders(&rt), (0, 0, 1), "self:set re-renders its component");

    exec(
        &rt,
        &mut vcx,
        "selves.b:update(function(s) s.count = s.count * 2 end)",
    );
    assert_eq!(eval::<i64>(&rt, "counts.b"), 18);
    exec(
        &rt,
        &mut vcx,
        "selves.b:update(function() return false end)",
    );
    exec(&rt, &mut vcx, "selves.a.count = 1; selves.a:notify()");
    assert_eq!(eval::<i64>(&rt, "counts.a"), 1);
    assert_eq!(renders(&rt), (0, 1, 1), "update: false skips the render");

    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert_eq!(renders(&rt), (1, 0, 0), "same props: children are skipped");
    assert!(take_reported().is_empty());
}

#[test]
fn changed_props_rerender_the_child_and_keep_its_state() {
    let (rt, mut vcx) = open(TWO);
    renders(&rt);
    exec(&rt, &mut vcx, "start = 50; gpui.api.notify(win)");
    assert_eq!(renders(&rt), (1, 1, 0));
    assert_eq!(eval::<i64>(&rt, "counts.a"), 5, "init runs once");
    assert_eq!(eval::<i64>(&rt, "selves.a.props.start"), 50);

    // A prop that appears, and one that goes.
    for quiet in ["true", "nil"] {
        exec(
            &rt,
            &mut vcx,
            &format!("quiet = {quiet}; gpui.api.notify(win)"),
        );
        assert_eq!(renders(&rt), (1, 0, 1));
    }
    exec(&rt, &mut vcx, "quiet = true; gpui.api.notify(win)");
    renders(&rt);
    click(&mut vcx, 1);
    assert_eq!(renders(&rt), (0, 0, 0), "a handler that returns false");
    assert_eq!(eval::<i64>(&rt, "selves.b.count"), 1);
}

#[test]
fn mount_and_unmount_follow_the_tree() {
    let (rt, mut vcx) = open(TWO);
    let mut lines = log(&rt);
    lines.sort();
    assert_eq!(lines, ["init a", "init b", "mount a", "mount b"]);

    exec(
        &rt,
        &mut vcx,
        "for i = 1, 2 do selves.b:on_cleanup(function() log('cleanup', i) end) end
         gone = true; gpui.api.notify(win)",
    );
    assert_eq!(log(&rt), ["unmount b", "cleanup 2", "cleanup 1"]);
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        "local b = selves.b
         b:set({ count = 1 })
         b:on_cleanup(function() log('late cleanup') end)
         log(b:wrap(function() log('never') end)())",
    );
    assert_eq!(log(&rt), ["late cleanup", "false"]);
    assert_eq!(renders(&rt), (0, 0, 0));

    // Back again: a new instance.
    exec(&rt, &mut vcx, "gone = false; gpui.api.notify(win)");
    assert_eq!(log(&rt), ["init b", "mount b"]);
    assert_eq!(eval::<i64>(&rt, "counts.b"), 0);

    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    let mut lines = log(&rt);
    lines.sort();
    assert_eq!(lines, ["unmount a", "unmount b"], "closing the window");
    assert!(rt.shared.borrow().components.is_empty());
    assert!(take_reported().is_empty());
}

#[test]
fn keys_and_positions_identify_instances() {
    let (rt, mut vcx) = open(
        r#"
        order = { "a", "b" }
        Other = gpui.component({ name = "Other",
          init = function(props) return { of = props.n } end,
          render = function(self, props) log(props.n, "has", self.of) return row({}, { "x" }) end })
        show(function()
          local rows = {}
          for i, key in ipairs(order) do rows[i] = Counter({ key = key }) end
          -- Without a key: the position among the Others.
          for i = 1, 2 do rows[#rows + 1] = Other({ n = i + (shift or 0) }) end
          return rows
        end)
        "#,
    );
    click(&mut vcx, 0);
    exec(
        &rt,
        &mut vcx,
        "order = { 'b', 'c', 'a' }; gpui.api.notify(win)",
    );
    click(&mut vcx, 2);
    assert_eq!(eval::<i64>(&rt, "counts.a"), 2, "state follows the key");
    let mut lines = log(&rt);
    lines.retain(|l| l.contains("has"));
    assert_eq!(lines, ["1 has 1", "2 has 2"], "more Counters don't matter");
    exec(&rt, &mut vcx, "shift = 1; gpui.api.notify(win)");
    assert_eq!(log(&rt), ["2 has 1", "3 has 2"]);
    assert!(take_reported().is_empty());

    exec(&rt, &mut vcx, "order = { 'a', 'a' }; gpui.api.notify(win)");
    exec(&rt, &mut vcx, "selves.a:notify()");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "reported once: {errors:?}");
    assert!(errors[0].contains("component Counter"), "{errors:?}");
    assert!(errors[0].contains("duplicate key 'a'"), "{errors:?}");
}

#[test]
fn async_callbacks_can_rerender_one_component() {
    let (rt, mut vcx) = open(TWO);
    let tick = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
    };
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        "local a = selves.a
         timer = gpui.uv.new_timer()
         timer:start(100, 100, a:wrap(function() a.count = a.count + 1 end))
         a:on_cleanup(function() timer:close() end)",
    );
    tick(&mut vcx);
    tick(&mut vcx);
    assert_eq!(eval::<i64>(&rt, "counts.a"), 7);
    assert_eq!(renders(&rt), (0, 2, 0));

    exec(&rt, &mut vcx, "timer:stop()");
    exec(
        &rt,
        &mut vcx,
        "gpui.schedule(function() selves.b:set({ count = 3 }) return false end)",
    );
    assert_eq!(renders(&rt), (0, 0, 1), "false: no window re-renders");
    exec(&rt, &mut vcx, "gpui.schedule(function() end)");
    assert_eq!(renders(&rt), (1, 0, 0), "the default for other code");

    exec(&rt, &mut vcx, "show(function() return {} end)");
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    assert!(eval::<bool>(&rt, "timer:is_closing()"));
    assert!(take_reported().is_empty());
}

#[test]
fn elements_in_props_rerender_the_view_that_built_them() {
    let (rt, mut vcx) = open(
        r#"
        n = 0
        Card = gpui.component({ render = function(self, props)
          rendered("a")
          return gpui.ui.div({}, { props.body, Counter({ key = "b" }) })
        end })
        show(function()
          shown = n
          return { Card({ body = row({ on_click = function() n = n + 1 end }, { "n" .. n }) }) }
        end)
        "#,
    );
    renders(&rt);
    click(&mut vcx, 0);
    assert_eq!(eval::<i64>(&rt, "shown"), 1);
    assert_eq!(renders(&rt), (1, 1, 0));
    click(&mut vcx, 1);
    assert_eq!(eval::<i64>(&rt, "counts.b"), 1);
    assert_eq!(renders(&rt), (0, 0, 1), "a nested component, alone");
}

#[test]
fn api_functions_reach_elements_in_components() {
    let (rt, mut vcx) = open(
        r#"
        Form = gpui.component({ render = function(self, props)
          rendered("a")
          return gpui.ui.div({ style = { size_full = true } }, {
            row({}, { gpui.ui.input({ id = "name", on_change = function(ev) self:set({ text = ev.value }) end }) }),
            gpui.ui.list({ id = "rows", count = 100, item_height = "20px", style = { h = "100px" },
              render_item = function(i) log(i) return "row " .. i end }),
          })
        end })
        show(function() return { Form(), Counter({ key = "b" }) } end)
        gpui.api.focus(win, "name")
        gpui.api.set_value(win, "name", "x")
        "#,
    );
    renders(&rt);
    log(&rt);
    vcx.simulate_input("y");
    assert_eq!(eval::<String>(&rt, "gpui.api.get_value(win, 'name')"), "xy");
    assert_eq!(renders(&rt), (0, 1, 0));
    exec(&rt, &mut vcx, "gpui.api.set_value(win, 'name', 'z')");
    assert_eq!(eval::<String>(&rt, "gpui.api.get_value(win, 'name')"), "z");
    log(&rt);
    exec(&rt, &mut vcx, "gpui.api.scroll_to(win, 'rows', 50)");
    assert!(log(&rt).contains(&"50".to_string()));
    assert_eq!(renders(&rt), (0, 2, 0));

    exec(&rt, &mut vcx, "selves.b:notify()");
    assert!(log(&rt).is_empty(), "rows are kept while others re-render");
    assert!(take_reported().is_empty());
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'nope')");
    assert_eq!(take_reported().len(), 1);
}

#[test]
fn components_work_as_list_rows() {
    let (rt, mut vcx) = open(
        r#"
        items = { "a", "b", "c" }
        show(function()
          return { gpui.ui.list({ count = #items, item_height = "20px", style = { h = "100px" },
            render_item = function(i) return Counter({ key = items[i] }) end }) }
        end)
        "#,
    );
    click(&mut vcx, 0);
    click(&mut vcx, 1);
    renders(&rt);
    click(&mut vcx, 1);
    assert_eq!(renders(&rt), (0, 0, 1));
    exec(
        &rt,
        &mut vcx,
        "table.remove(items, 1); gpui.api.notify(win)",
    );
    assert_eq!(eval::<i64>(&rt, "counts.b"), 2);
    let lines = log(&rt);
    assert_eq!(lines.last().unwrap(), "unmount a");
    assert_eq!(lines.iter().filter(|l| l.contains('b')).count(), 2);
    click(&mut vcx, 0);
    assert_eq!(eval::<i64>(&rt, "counts.b"), 3, "state follows the key");
    assert!(take_reported().is_empty());

    exec(&rt, &mut vcx, "items = { 'a', 'a' }; gpui.api.notify(win)");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("duplicate key 'a'"));
}

#[test]
fn errors_stay_in_the_component() {
    let (rt, mut vcx) = open(
        r#"
        Bad = gpui.component({ name = "Bad",
          init = function() if bad_init then error("no init") end return { n = 7 } end,
          render = function(self)
            if broken then error("no render") end
            log("n", self.n)
            return row({}, { "ok" })
          end,
          mount = function(self) bad = self error("no mount") end,
          unmount = function() error("no unmount") end })
        bad_init = true
        show(function() return { Counter({ key = "a" }), not gone and Bad({ v = v }) } end)
        "#,
    );
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("render of component Bad"), "{errors:?}");
    assert!(errors[0].contains("no init"));
    click(&mut vcx, 0);
    assert_eq!(eval::<i64>(&rt, "counts.a"), 1, "the others work");
    assert!(take_reported().is_empty(), "reported once");

    log(&rt);
    exec(
        &rt,
        &mut vcx,
        "bad_init = false; v = 1; gpui.api.notify(win)",
    );
    assert_eq!(log(&rt), ["n 7"], "new props try again");
    assert!(take_reported()[0].contains("no mount"));
    exec(&rt, &mut vcx, "broken = true; bad:set({ n = 8 })");
    assert!(take_reported()[0].contains("no render"));
    exec(&rt, &mut vcx, "broken = false; bad:notify()");
    assert_eq!(log(&rt), ["n 8"], "state survives an error");
    exec(&rt, &mut vcx, "gone = true; gpui.api.notify(win)");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("unmount of component Bad"));
}

#[test]
fn endless_nesting_and_changes_while_rendering_are_errors() {
    let (_rt, _vcx) = open(
        r#"
        Loop = gpui.component({ name = "Loop", render = function() return gpui.ui.div({}, { Loop() }) end })
        show(function() return { Loop() } end)
        "#,
    );
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("nested components"));

    for call in [
        "set({})",
        "notify()",
        "update(print)",
        "on_cleanup(print)",
        "async(print)",
    ] {
        let (_rt, _vcx) = open(&format!(
            "local C = gpui.component({{ render = function(self) self:{call} end }})
             show(function() return {{ C() }} end)"
        ));
        let errors = take_reported();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("can't be called while rendering"));
        assert!(errors[0].contains("exec_lua:1"), "{errors:?}");
    }
}

#[test]
fn bad_definitions_and_props_are_errors() {
    let (rt, mut vcx) = open(TWO);
    for (chunk, message) in [
        ("gpui.component({})", "opts.render (function) is required"),
        (
            "gpui.component({ render = 1 })",
            "opts.render has the wrong type (integer)",
        ),
        (
            "gpui.component({ render = print, foo = 1 })",
            "unknown option 'foo'",
        ),
        ("Counter({ key = {} })", "props.key must be a string"),
        ("selves.a:set({ props = 1 })", "'props' is reserved"),
        ("selves.a:set({ set = 1 })", "'set' is reserved"),
        ("selves.a:set(1)", "expected a table, got number"),
        ("selves.a:wrap()", "expected a function, got nil"),
        ("selves.a:async(1)", "expected a function, got number"),
        ("selves.a:timer(10, print)", "must be non-negative numbers"),
        ("selves.a:timer(10, 0)", "expected a function, got nil"),
        ("selves.a:system({ 'true' }, print)", "opts must be a table"),
        ("selves.a:system({})", "cmd must be a non-empty list"),
        ("selves.a:set({ timer = 1 })", "'timer' is reserved"),
        ("selves.a.set({ count = 1 })", "use a colon: self:set(...)"),
    ] {
        let err = rt.lua().load(chunk).set_name("=user").exec();
        let err = err.unwrap_err().to_string();
        assert!(err.contains(message), "{chunk}: {err}");
        assert!(err.contains("user:1:"), "{chunk}: {err}");
    }
    exec(
        &rt,
        &mut vcx,
        "local C = gpui.component({ name = 'C', render = print,
           init = function() return { win = 1 } end })
         show(function() return { C() } end)",
    );
    assert!(take_reported()[0].contains("'win' is reserved"));
}

fn advance(vcx: &mut VisualTestContext, ms: u64) {
    vcx.executor().advance_clock(Duration::from_millis(ms));
    vcx.run_until_parked();
}

/// Waits, in real time, for processes and background work.
fn wait_for(rt: &Runtime, vcx: &mut VisualTestContext, cond: &str) {
    for _ in 0..1000 {
        vcx.run_until_parked();
        if eval::<bool>(rt, cond) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for `{cond}`");
}

const UNMOUNT_B: &str = "gone = true; gpui.api.notify(win)";

#[test]
fn a_component_coroutine_rerenders_only_its_component() {
    let (rt, mut vcx) = open(TWO);
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        r#"
        local b = selves.b
        b:async(function(first)
          b.count = first
          gpui.async.sleep(10)
          b.count = 2
          b.count = gpui.async.await(function(resume) gpui.schedule(function() return resume(3) end) end)
          local result = gpui.async.system({ "sh", "-c", "exit 4" })
          b.count = result.code
          local process = gpui.system({ "sh", "-c", "exit 5" })
          b.count = process:wait().code
          b.count = gpui.fs.stat("/") and 6
          b.count = gpui.async.system({ "/no/such/program" }) or 7
          gpui.async.sleep(10)
          return false
        end, 1)
        "#,
    );
    assert_eq!(renders(&rt), (0, 0, 0), "the first step is the caller's");
    advance(&mut vcx, 10);
    wait_for(&rt, &mut vcx, "selves.b.count == 7 and counts.b == 7");
    let (root, a, b) = renders(&rt);
    assert_eq!((root, a), (0, 0));
    assert!((1..=6).contains(&b), "at most one per resume: {b}");
    advance(&mut vcx, 10);
    assert_eq!(renders(&rt), (0, 0, 0), "a last step that returns false");

    exec(
        &rt,
        &mut vcx,
        "selves.b:async(function() gpui.async.sleep(10) selves.b.count = 9 error('oops') end)",
    );
    advance(&mut vcx, 10);
    assert_eq!(renders(&rt), (0, 0, 1), "an error re-renders too");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("oops"));
}

#[test]
fn unmount_cancels_coroutines() {
    let (rt, mut vcx) = open(TWO);
    exec(
        &rt,
        &mut vcx,
        r#"
        steps = {}
        for name, wait in pairs({
          sleep = function() gpui.async.sleep(50) end,
          fs = function() gpui.async.sleep(50) gpui.fs.stat("/") end,
          await = function() gpui.async.await(function(resume) resume_later = resume end) end,
          system = function() gpui.async.system({ "sh", "-c", "echo $$; exec sleep 100" }, {
            stdout = function(_, data) pid = pid or tonumber(data) return false end }) end,
        }) do
          selves.b:async(function() steps[name] = 1 wait() steps[name] = 2 end)
        end
        "#,
    );
    wait_for(&rt, &mut vcx, "pid ~= nil");
    exec(&rt, &mut vcx, UNMOUNT_B);
    renders(&rt);
    wait_exit(&rt, &mut vcx);
    advance(&mut vcx, 100);
    exec(&rt, &mut vcx, "assert(resume_later() == false)");
    exec(
        &rt,
        &mut vcx,
        "selves.b:async(function() steps.late = 1 end)",
    );
    assert!(eval::<bool>(
        &rt,
        "steps.sleep == 1 and steps.fs == 1 and steps.await == 1 and steps.system == 1"
    ));
    assert!(eval::<bool>(&rt, "steps.late == nil"));
    assert_eq!(renders(&rt), (0, 0, 0));
    assert_eq!(crate::async_api::task_count(rt.lua()), 0);
    assert!(take_reported().is_empty());
}

/// Waits until the process with the Lua global `pid` is gone.
fn wait_exit(rt: &Runtime, vcx: &mut VisualTestContext) {
    let pid: i64 = eval(rt, "pid");
    let alive = || {
        let kill = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status();
        kill.unwrap().success()
    };
    for _ in 0..1000 {
        vcx.run_until_parked();
        if !alive() && crate::async_api::task_count(rt.lua()) == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("process {pid} is still running");
}

#[test]
fn component_timers_rerender_it_and_stop_with_it() {
    let (rt, mut vcx) = open(TWO);
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        "local b = selves.b
         ticks = 0
         every = b:timer(10, 20, function() ticks = ticks + 1 b.count = ticks end)
         once = b:timer(10, 0, function() b.count = b.count + 100 return false end)
         stopped = b:timer(10, 0, function() ticks = 1000 end)
         stopped:close()",
    );
    advance(&mut vcx, 10);
    advance(&mut vcx, 20);
    assert_eq!(eval::<i64>(&rt, "ticks"), 2);
    assert_eq!(renders(&rt), (0, 0, 2));
    assert!(eval::<bool>(&rt, "once:is_closing() and every:is_active()"));
    exec(
        &rt,
        &mut vcx,
        "pending = selves.b:timer(50, 0, function() ticks = 1000 end)
         held = 0
         for _ in pairs(getmetatable(selves.b).timers) do held = held + 1 end",
    );
    assert_eq!(eval::<i64>(&rt, "held"), 2, "closed timers are forgotten");

    exec(&rt, &mut vcx, UNMOUNT_B);
    renders(&rt);
    advance(&mut vcx, 100);
    assert_eq!(eval::<i64>(&rt, "ticks"), 2);
    assert!(eval::<bool>(
        &rt,
        "every:is_closing() and pending:is_closing()"
    ));
    assert_eq!(crate::async_api::task_count(rt.lua()), 0);
    assert!(eval::<bool>(
        &rt,
        "selves.b:timer(1, 1, print):is_closing()"
    ));
    assert_eq!(renders(&rt), (0, 0, 0));
    assert!(take_reported().is_empty());
}

#[test]
fn component_processes_rerender_it_and_are_killed_with_it() {
    let (rt, mut vcx) = open(TWO);
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        r#"
        local b = selves.b
        b:system({ "echo", "hi" }, { text = true }, function(r) b.count = r.stdout end)
        b:system({ "/no/such/program" }, { on_error = function(err) failed = err.code end })
        "#,
    );
    wait_for(&rt, &mut vcx, "counts.b == 'hi\\n' and failed == 'ENOENT'");
    let (root, a, b) = renders(&rt);
    assert_eq!((root, a), (0, 0));
    assert!((1..=2).contains(&b), "{b}");

    exec(
        &rt,
        &mut vcx,
        r#"
        process = selves.b:system({ "sh", "-c", "echo $$; exec sleep 100" }, {
          stdout = function(_, data) pid = pid or tonumber(data) end,
        }, function() exited = true end)
        "#,
    );
    wait_for(&rt, &mut vcx, "pid ~= nil");
    assert_eq!(eval::<i64>(&rt, "pid"), eval::<i64>(&rt, "process.pid"));
    exec(&rt, &mut vcx, UNMOUNT_B);
    renders(&rt);
    wait_exit(&rt, &mut vcx);
    assert!(eval::<bool>(&rt, "exited == nil"), "no callback either");
    exec(
        &rt,
        &mut vcx,
        "local dead = selves.b:system({ 'echo' }, {}, function() exited = true end)
         dead:kill()
         local result, err = dead:wait()
         assert(result == nil and err.code == 'ECANCELED' and dead.pid == nil)",
    );
    assert_eq!(renders(&rt), (0, 0, 0));
    assert!(take_reported().is_empty());
}

#[test]
fn an_app_coroutine_rerenders_the_windows_unless_it_ends_with_false() {
    let (rt, mut vcx) = open(TWO);
    renders(&rt);
    exec(
        &rt,
        &mut vcx,
        "gpui.async.run(function() gpui.async.sleep(10) gpui.async.sleep(10) return false end)",
    );
    advance(&mut vcx, 10);
    assert_eq!(renders(&rt), (1, 0, 0));
    advance(&mut vcx, 10);
    assert_eq!(renders(&rt), (0, 0, 0));

    exec(
        &rt,
        &mut vcx,
        "gpui.async.run(function()
           code = gpui.system({ 'true' }, {}, function() return false end):wait().code
           return false
         end)",
    );
    wait_for(&rt, &mut vcx, "code == 0");
    assert_eq!(renders(&rt), (0, 0, 0));
    assert!(take_reported().is_empty());
}
