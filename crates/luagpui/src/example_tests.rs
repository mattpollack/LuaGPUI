//! Smoke test over every Lua example (headless, no window or GPU).
//!
//! Each example is started the way its binary starts it, run until parked,
//! rendered, advanced a few simulated seconds (so timers and async work run
//! and re-render), and rendered again. Any error that reaches
//! `report_error` (script load, plugins, render, callbacks) fails the test,
//! naming the example.
//!
//! Examples are discovered by glob, so a new `examples/*.lua` is covered
//! without editing this file. To opt one out, add it to [`SKIP`] with a reason.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::TestAppContext;
use mlua::{Lua, Table};

use crate::runtime::take_reported;
use crate::{Host, with_app};

/// Examples that are not run, as (path relative to `examples/`, reason).
/// Keep this empty unless an example truly cannot run headless.
const SKIP: &[(&str, &str)] = &[];

/// Stand-in for the `myapp` module that `examples/host-app` registers.
fn myapp_stub(lua: &Lua) -> mlua::Result<Table> {
    let m = lua.create_table()?;
    m.set("version", lua.create_function(|_, ()| Ok("test"))?)?;
    m.set(
        "notify",
        lua.create_function(|lua, _msg: String| with_app(lua, |_| {}))?,
    )?;
    Ok(m)
}

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

/// Every example to run: a display name and the host that starts it.
fn discover() -> Vec<(String, Host)> {
    let dir = examples_dir();
    // `examples/*.lua` plus every app directory `examples/*/init.lua`.
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|p| {
            if p.extension().is_some_and(|e| e == "lua") {
                Some(p)
            } else {
                Some(p.join("init.lua")).filter(|init| init.is_file())
            }
        })
        .collect();
    files.sort();
    for (name, reason) in SKIP {
        assert!(!reason.is_empty(), "SKIP entry {name} needs a reason");
        assert!(
            dir.join(name).exists(),
            "SKIP entry {name} does not exist; remove it"
        );
    }
    let mut cases: Vec<(String, Host)> = files
        .into_iter()
        .map(|p| {
            let name = p.strip_prefix(&dir).unwrap().display().to_string();
            (name, Host::new().init(p))
        })
        .filter(|(name, _)| !SKIP.iter().any(|(s, _)| s == name))
        .collect();
    // The Lua side of the host-app crate: its runtime dir, plus the module
    // its binary registers.
    if !SKIP.iter().any(|(s, _)| *s == "host-app") {
        cases.push((
            "host-app".into(),
            Host::new()
                .runtime_path(dir.join("host-app/runtime"))
                .module("myapp", myapp_stub),
        ));
    }
    cases
}

/// Runs one example; returns what went wrong, if anything.
fn run_example(host: Host, is_host_app: bool) -> Result<(), Vec<String>> {
    let cx = TestAppContext::single();
    take_reported();
    let rt = match cx.update(|cx| host.attach(cx)) {
        Ok(rt) => rt,
        Err(e) => return Err(vec![format!("startup failed: {e}")]),
    };
    if is_host_app {
        // The binary calls this command after attaching.
        if let Err(e) = cx.update(|cx| rt.run_command("Hello", "host", cx)) {
            return Err(vec![format!(":Hello failed: {e}")]);
        }
    }
    cx.run_until_parked();
    let mut errors = take_reported();
    if cx.windows().is_empty() {
        errors.push("no window opened".into());
    }
    // Let timers and async work run, then render every window again.
    for _ in 0..4 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    cx.update(|cx| rt.notify_all(cx));
    cx.run_until_parked();
    errors.extend(take_reported());
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[test]
fn every_example_runs_and_renders_without_errors() {
    let cases = discover();
    assert!(cases.len() >= 5, "found only {} examples", cases.len());
    let mut failures = Vec::new();
    for (name, host) in cases {
        if let Err(errors) = run_example(host, name == "host-app") {
            failures.push(format!("example {name}:\n  {}", errors.join("\n  ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} example(s) failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
