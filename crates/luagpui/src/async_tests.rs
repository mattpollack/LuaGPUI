//! Async API tests: timers (with the test executor's simulated clock),
//! `gpui.system` (real processes on real threads), `gpui.async` coroutines,
//! and error reporting.

use std::time::Duration;

use gpui::TestAppContext;

use crate::async_api::task_count;
use crate::runtime::{Runtime, take_reported};

fn start(src: &str) -> (TestAppContext, Runtime) {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    take_reported();
    cx.update(|cx| rt.exec_lua(src, cx)).unwrap();
    cx.run_until_parked();
    (cx, rt)
}

fn advance(cx: &TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

fn eval<T: mlua::FromLua>(rt: &Runtime, expr: &str) -> T {
    rt.lua().load(format!("return {expr}")).eval().unwrap()
}

/// Runs the test executor until the Lua expression `cond` is true. Process
/// threads are real threads, so this waits in real time, and it advances the
/// simulated clock (for timeouts) as it goes.
fn wait_for(cx: &TestAppContext, rt: &Runtime, cond: &str) {
    for _ in 0..1000 {
        advance(cx, 5);
        if eval::<bool>(rt, cond) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for `{cond}`");
}

#[test]
fn timer_fires_after_timeout_then_repeats_until_stopped() {
    let (cx, rt) = start(
        r#"
        n = 0
        t = gpui.uv.new_timer()
        t:start(100, 50, function()
          n = n + 1
          if n == 3 then t:stop() end
        end)
        "#,
    );
    assert!(eval::<bool>(&rt, "t:is_active()"));
    advance(&cx, 99);
    assert_eq!(eval::<i64>(&rt, "n"), 0);
    advance(&cx, 1);
    assert_eq!(eval::<i64>(&rt, "n"), 1);
    advance(&cx, 50);
    assert_eq!(eval::<i64>(&rt, "n"), 2);
    advance(&cx, 50);
    assert_eq!(eval::<i64>(&rt, "n"), 3, "stopped from its own callback");
    advance(&cx, 500);
    assert_eq!(eval::<i64>(&rt, "n"), 3);
    assert!(!eval::<bool>(&rt, "t:is_active()"));
    assert_eq!(task_count(rt.lua()), 0);

    // A stopped timer can be started again, as a one-shot.
    cx.update(|cx| rt.exec_lua("t:start(10, 0, function() n = n + 10 end)", cx))
        .unwrap();
    advance(&cx, 100);
    assert_eq!(eval::<i64>(&rt, "n"), 13);
    assert!(!eval::<bool>(&rt, "t:is_active()"));
    assert_eq!(task_count(rt.lua()), 0, "a fired one-shot leaves no task");
    assert!(take_reported().is_empty());
}

#[test]
fn stop_before_the_queued_start_runs_cancels_it() {
    let (cx, rt) = start(
        r#"
        n = 0
        local t = gpui.uv.new_timer()
        t:start(10, 10, function() n = n + 1 end)
        t:stop()
        "#,
    );
    advance(&cx, 100);
    assert_eq!(eval::<i64>(&rt, "n"), 0);
    assert_eq!(task_count(rt.lua()), 0);
}

#[test]
fn restart_replaces_the_schedule() {
    let (cx, rt) = start(
        r#"
        log = {}
        t = gpui.uv.new_timer()
        t:start(10, 10, function() table.insert(log, "a") end)
        "#,
    );
    advance(&cx, 25);
    cx.update(|cx| rt.exec_lua("t:start(100, 0, function() table.insert(log, 'b') end)", cx))
        .unwrap();
    advance(&cx, 300);
    assert_eq!(eval::<String>(&rt, "table.concat(log)"), "aab");
}

#[test]
fn closed_timer_stops_and_is_collected() {
    let (cx, rt) = start(
        r#"
        n = 0
        local t = gpui.uv.new_timer()
        t:start(10, 10, function() n = n + 1 end)
        closer = function() t:close(); assert(t:is_closing()); t = nil end
        "#,
    );
    advance(&cx, 35);
    assert_eq!(eval::<i64>(&rt, "n"), 3);
    cx.update(|cx| {
        rt.exec_lua(
            "closer(); closer = nil; collectgarbage(); collectgarbage()",
            cx,
        )
    })
    .unwrap();
    advance(&cx, 100);
    assert_eq!(eval::<i64>(&rt, "n"), 3);
    assert_eq!(task_count(rt.lua()), 0);

    let err = rt
        .lua()
        .load("local t = gpui.uv.new_timer(); t:close(); t:start(1, 0, function() end)")
        .exec()
        .unwrap_err()
        .to_string();
    assert!(err.contains("timer is closed"), "{err}");
}

#[test]
fn unreferenced_running_timer_keeps_running_until_quit() {
    // Like luv: an active timer runs even with no Lua reference to it.
    let (cx, rt) = start(
        r#"
        n = 0
        gpui.uv.new_timer():start(10, 10, function() n = n + 1 end)
        collectgarbage(); collectgarbage()
        "#,
    );
    advance(&cx, 30);
    assert_eq!(eval::<i64>(&rt, "n"), 3);
    cx.quit(); // runs gpui's app-quit hooks, like a real quit
    cx.run_until_parked();
    assert_eq!(task_count(rt.lua()), 0, "quitting stops every timer");
    advance(&cx, 100);
    assert_eq!(eval::<i64>(&rt, "n"), 3);
}

#[test]
fn timer_callback_errors_are_reported_and_the_timer_keeps_going() {
    let (cx, rt) = start(
        r#"
        n = 0
        t = gpui.uv.new_timer()
        t:start(10, 10, function() n = n + 1; error("tick failed") end)
        "#,
    );
    advance(&cx, 20);
    assert_eq!(eval::<i64>(&rt, "n"), 2);
    let reported = take_reported();
    assert_eq!(reported.len(), 2);
    assert!(reported[0].contains("tick failed"), "{reported:?}");
    assert!(reported[0].contains("stack traceback"), "{reported:?}");
}

#[test]
fn system_delivers_stdout_and_exit_code_on_the_main_thread() {
    let (cx, rt) = start(
        r#"
        main = coroutine.running()  -- nil: the main Lua thread
        obj = gpui.system({ "sh", "-c", "printf 'hello\r\nworld'; printf oops >&2; exit 3" },
          { text = true, env = { GREETING = "hi" } },
          function(r) result = r; on_main = coroutine.running() == main end)
        assert(type(obj.pid) == "number")
        "#,
    );
    wait_for(&cx, &rt, "result ~= nil");
    assert_eq!(eval::<i64>(&rt, "result.code"), 3);
    assert_eq!(eval::<i64>(&rt, "result.signal"), 0);
    assert_eq!(eval::<String>(&rt, "result.stdout"), "hello\nworld");
    assert_eq!(eval::<String>(&rt, "result.stderr"), "oops");
    assert!(eval::<bool>(&rt, "on_main"));
    // wait() outside a coroutine works once the process has exited.
    assert_eq!(eval::<i64>(&rt, "obj:wait().code"), 3);
    cx.run_until_parked();
    assert_eq!(task_count(rt.lua()), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn system_options_cwd_env_stdin() {
    let dir = std::env::temp_dir();
    let (cx, rt) = start(&format!(
        r#"
        gpui.system({{ "sh", "-c", "pwd; echo $GREETING; cat" }},
          {{ cwd = {dir:?}, env = {{ GREETING = "hi" }}, stdin = "from stdin", stderr = false }},
          function(r) result = r end)
        "#,
        dir = dir.to_str().unwrap()
    ));
    wait_for(&cx, &rt, "result ~= nil");
    let out: String = eval(&rt, "result.stdout");
    let mut lines = out.lines();
    let pwd = std::path::PathBuf::from(lines.next().unwrap());
    assert_eq!(pwd.canonicalize().unwrap(), dir.canonicalize().unwrap());
    assert_eq!(lines.next(), Some("hi"));
    assert_eq!(lines.next(), Some("from stdin"));
    assert!(eval::<bool>(&rt, "result.stderr == nil"), "stderr = false");
}

#[test]
fn system_streams_stdout_and_stderr() {
    let (cx, rt) = start(
        r#"
        out, err, events = {}, {}, {}
        gpui.system({ "sh", "-c", "echo one; echo two >&2; echo three" }, {
          stdout = function(e, data)
            assert(e == nil)
            if data then table.insert(out, data) else table.insert(events, "stdout eof") end
          end,
          stderr = function(e, data)
            if data then table.insert(err, data) else table.insert(events, "stderr eof") end
          end,
        }, function(r)
          table.insert(events, "exit")
          result = r
        end)
        "#,
    );
    wait_for(&cx, &rt, "result ~= nil");
    assert_eq!(eval::<String>(&rt, "table.concat(out)"), "one\nthree\n");
    assert_eq!(eval::<String>(&rt, "table.concat(err)"), "two\n");
    assert_eq!(
        eval::<String>(&rt, "events[#events]"),
        "exit",
        "on_exit comes last"
    );
    assert_eq!(eval::<i64>(&rt, "#events"), 3);
    assert!(
        eval::<bool>(&rt, "result.stdout == nil and result.stderr == nil"),
        "streamed output is not collected"
    );
}

#[test]
fn system_kill() {
    let (cx, rt) = start(
        r#"
        obj = gpui.system({ "sleep", "30" }, nil, function(r) result = r end)
        obj:kill()
        "#,
    );
    wait_for(&cx, &rt, "result ~= nil");
    assert_eq!(eval::<i64>(&rt, "result.signal"), 9);
}

#[test]
fn system_errors() {
    let rt = Runtime::new(None).unwrap();
    let err = |src: &str| rt.lua().load(src).exec().unwrap_err().to_string();
    let e = err("gpui.system({ 'luagpui-no-such-program' })");
    assert!(
        e.contains("program not found: 'luagpui-no-such-program'"),
        "{e}"
    );
    assert!(e.contains("exec_lua") || e.contains(":1:"), "located: {e}");
    let e = err("gpui.system({ 'true' }, { bogus = 1 })");
    assert!(e.contains("unknown option 'bogus'"), "{e}");
    let e = err("gpui.system({})");
    assert!(e.contains("non-empty list"), "{e}");
    let e = err("gpui.system({ 'sleep', '5' }):wait()");
    assert!(e.contains("only works inside gpui.async.run"), "{e}");
}

#[test]
fn system_start_errors_are_specific() {
    let dir = std::env::temp_dir().join(format!("luagpui-sys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let plain = dir.join("plain.txt");
    std::fs::write(&plain, "x").unwrap(); // exists, but is not executable
    let rt = Runtime::new(None).unwrap();
    let err = |src: String| rt.lua().load(src).exec().unwrap_err().to_string();
    let missing = dir.join("nope");
    let e = err(format!(
        "gpui.system({{ 'true' }}, {{ cwd = {:?} }})",
        missing.to_str().unwrap()
    ));
    assert!(
        e.contains(&format!("cwd does not exist: {}", missing.display())),
        "{e}"
    );
    assert!(!e.contains("cannot run"), "{e}");
    let e = err(format!(
        "gpui.system({{ 'true' }}, {{ cwd = {:?} }})",
        plain.to_str().unwrap()
    ));
    assert!(e.contains("cwd is not a directory"), "{e}");
    let e = err(format!("gpui.system({{ {:?} }})", plain.to_str().unwrap()));
    assert!(e.contains("permission denied"), "{e}");
    assert!(e.contains(":1:"), "located: {e}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn system_on_error_gets_a_table_after_the_call() {
    let dir = std::env::temp_dir().join(format!("luagpui-sys2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let plain = dir.join("plain.txt");
    std::fs::write(&plain, "x").unwrap();
    let (cx, rt) = start(&format!(
        r#"
        errs = {{}}
        local function on_error(e) errs[#errs + 1] = e end
        a = gpui.system({{ "luagpui-no-such-program", "x" }}, {{ on_error = on_error }})
        b = gpui.system({{ "true" }}, {{ on_error = on_error, cwd = "{d}/nope" }})
        c = gpui.system({{ "{p}" }}, {{ on_error = on_error }})
        d = gpui.system({{ "true" }}, {{ on_error = on_error, cwd = "{p}" }})
        sync = #errs
        a:kill()
        "#,
        d = dir.display(),
        p = plain.display()
    ));
    cx.run_until_parked();
    assert_eq!(eval::<i64>(&rt, "sync"), 0, "on_error runs after the call");
    assert_eq!(eval::<i64>(&rt, "#errs"), 4);
    let field = |i: i32, f: &str| eval::<String>(&rt, &format!("errs[{i}].{f}"));
    assert_eq!(field(1, "code"), "ENOENT");
    assert_eq!(
        field(1, "message"),
        "program not found: 'luagpui-no-such-program'"
    );
    assert_eq!(eval::<String>(&rt, "errs[1].cmd[2]"), "x");
    assert!(eval::<bool>(&rt, "errs[1].cwd == nil"));
    assert_eq!(field(2, "code"), "ENOENT");
    assert_eq!(
        field(2, "message"),
        format!("cwd does not exist: {}/nope", dir.display())
    );
    assert_eq!(field(2, "cwd"), format!("{}/nope", dir.display()));
    assert_eq!(field(3, "code"), "EACCES");
    assert!(field(3, "message").starts_with("permission denied"));
    assert_eq!(field(4, "code"), "ENOTDIR");
    assert!(eval::<bool>(&rt, "b:wait() == nil"));
    assert!(take_reported().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn async_system_returns_nil_and_error_table() {
    let (cx, rt) = start(
        r#"
        gpui.async.run(function()
          r, err = gpui.async.system({ "luagpui-no-such-program" })
          ok = gpui.async.system({ "true" })
          done = true
        end)
        "#,
    );
    wait_for(&cx, &rt, "done");
    assert!(eval::<bool>(&rt, "r == nil"));
    assert_eq!(eval::<String>(&rt, "err.code"), "ENOENT");
    assert_eq!(eval::<i64>(&rt, "ok.code"), 0);
    assert!(take_reported().is_empty());
}

#[test]
fn coroutine_sleeps_and_resumes_in_order() {
    let (cx, rt) = start(
        r#"
        log = {}
        gpui.async.run(function(a)
          table.insert(log, a)
          gpui.async.sleep(100)
          table.insert(log, "slept")
          local x, y = gpui.async.await(function(resume) resume(1, 2) end)  -- immediate
          table.insert(log, x + y)
          gpui.async.sleep(50)
          table.insert(log, "done")
        end, "start")
        table.insert(log, "after run")
        "#,
    );
    let log = || eval::<String>(&rt, "table.concat(log, ',')");
    assert_eq!(log(), "start,after run");
    advance(&cx, 99);
    assert_eq!(log(), "start,after run");
    advance(&cx, 1);
    assert_eq!(log(), "start,after run,slept,3");
    advance(&cx, 50);
    assert_eq!(log(), "start,after run,slept,3,done");
    assert!(take_reported().is_empty());
}

#[test]
fn coroutine_runs_a_process() {
    let (cx, rt) = start(
        r#"
        gpui.async.run(function()
          local r = gpui.async.system({ "echo", "hi" })
          local obj = gpui.system({ "sh", "-c", "exit 7" })
          local r2 = obj:wait()
          local slow = gpui.system({ "sleep", "30" })
          local r3 = slow:wait(20)
          got = { r.stdout, r.code, r2.code, r3.code }
        end)
        "#,
    );
    wait_for(&cx, &rt, "got ~= nil");
    assert_eq!(eval::<String>(&rt, "got[1]"), "hi\n");
    assert_eq!(eval::<i64>(&rt, "got[2]"), 0);
    assert_eq!(eval::<i64>(&rt, "got[3]"), 7);
    assert_eq!(
        eval::<i64>(&rt, "got[4]"),
        124,
        "wait(ms) timed out and killed it"
    );
}

#[test]
fn coroutine_errors_are_reported_with_a_traceback() {
    let (cx, rt) = start(
        r#"
        local function inner() error("boom") end
        gpui.async.run(function()
          gpui.async.sleep(10)
          inner()
        end)
        gpui.async.run(function() still_runs = true end)
        "#,
    );
    advance(&cx, 10);
    assert!(eval::<bool>(&rt, "still_runs"));
    let reported = take_reported();
    assert_eq!(reported.len(), 1, "{reported:?}");
    let r = &reported[0];
    assert!(r.contains("gpui.async coroutine"), "{r}");
    assert!(r.contains("boom"), "{r}");
    assert!(r.contains("stack traceback"), "{r}");
    assert!(
        r.contains("in function 'inner'") || r.contains("inner"),
        "{r}"
    );
}

#[test]
fn on_exit_errors_are_reported_and_waiters_still_resume() {
    let (cx, rt) = start(
        r#"
        gpui.async.run(function()
          local obj = gpui.system({ "true" }, nil, function() error("exit handler failed") end)
          resumed = obj:wait().code
        end)
        "#,
    );
    wait_for(&cx, &rt, "resumed ~= nil");
    let reported = take_reported();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains("exit handler failed"), "{reported:?}");
}

#[test]
fn async_misuse_errors_point_at_the_caller() {
    let rt = Runtime::new(None).unwrap();
    let err = |src: &str| {
        rt.lua()
            .load(src)
            .set_name("=user.lua")
            .exec()
            .unwrap_err()
            .to_string()
    };
    let e = err("gpui.async.sleep(10)");
    assert!(
        e.contains("user.lua:1:") && e.contains("inside gpui.async.run"),
        "{e}"
    );
    let e = err("gpui.async.run(42)");
    assert!(
        e.contains("user.lua:1:") && e.contains("expected a function"),
        "{e}"
    );
    // A bad command inside a coroutine reports the user's line, not async.lua's.
    take_reported();
    rt.lua()
        .load("gpui.async.run(function()\n  gpui.async.system({})\nend)")
        .set_name("=user.lua")
        .exec()
        .unwrap();
    let reported = take_reported();
    assert!(
        reported[0].contains("user.lua:2: gpui.system"),
        "{reported:?}"
    );
}

#[test]
fn async_callbacks_rerender_every_window() {
    let (cx, rt) = start(
        r#"
        renders = { 0, 0 }
        for i = 1, 2 do
          gpui.api.open_window({ width = 100, height = 100, render = function()
            renders[i] = renders[i] + 1
            return "x"
          end })
        end
        "#,
    );
    let before: (i64, i64) = (eval(&rt, "renders[1]"), eval(&rt, "renders[2]"));
    cx.update(|cx| rt.exec_lua("gpui.defer_fn(function() end, 10)", cx))
        .unwrap();
    advance(&cx, 10);
    let after: (i64, i64) = (eval(&rt, "renders[1]"), eval(&rt, "renders[2]"));
    assert!(
        after.0 > before.0 && after.1 > before.1,
        "{before:?} -> {after:?}"
    );
}

#[test]
fn async_example_runs() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/async.lua");
    let cx = TestAppContext::single();
    let rt = Runtime::new(path.parent()).unwrap();
    take_reported();
    cx.update(|cx| rt.exec_file(&path, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    advance(&cx, 3000);
    assert_eq!(task_count(rt.lua()), 1, "the clock timer is running");
    assert!(take_reported().is_empty());
}
