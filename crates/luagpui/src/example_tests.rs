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

use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px};
use mlua::{Function, Lua, MultiValue, Table, Value};

use crate::runtime::take_reported;
use crate::{Host, LivePicture, PixelFormat, with_app};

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

/// Stand-in for the `renderer` module that `examples/live-picture` registers.
fn renderer_stub(lua: &Lua) -> mlua::Result<Table> {
    let m = lua.create_table()?;
    let view = LivePicture::new();
    let frame = view.push(PixelFormat::Rgba8, 2, 2, vec![255; 16]);
    frame.map_err(mlua::Error::external)?;
    m.set("view", view)?;
    for name in ["orbit", "zoom", "set"] {
        m.set(name, lua.create_function(|_, _: MultiValue| Ok(()))?)?;
    }
    m.set(
        "on_frame",
        lua.create_function(|lua, f: Function| {
            let frames = crate::channel(lua, move |_, ms: f64| f.call::<Value>(ms))?;
            frames.send(5.);
            Ok(())
        })?,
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
    if !SKIP.iter().any(|(s, _)| *s == "live-picture") {
        cases.push((
            "live-picture".into(),
            Host::new()
                .init(dir.join("live-picture/app/init.lua"))
                .module("renderer", renderer_stub),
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

/// Uses `examples/todo.lua` for a long time, at random: typing, adding,
/// toggling, deleting (also the last task, and all of them), scrolling, moving
/// the focus. The window must stay, and nothing may be reported.
/// `TODO_STEPS=100000 cargo test todo_survives` runs it for longer.
#[test]
fn todo_survives_random_use() {
    let steps: u32 = std::env::var("TODO_STEPS").map_or(500, |n| n.parse().unwrap());
    let cx = TestAppContext::single();
    take_reported();
    let rt = Host::new().build().unwrap();
    // The list's `count` is the number of tasks.
    rt.lua()
        .load(
            "local list = gpui.ui.list
             gpui.ui.list = function(opts) tasks = opts.count return list(opts) end",
        )
        .exec()
        .unwrap();
    cx.update(|cx| rt.exec_file(&examples_dir().join("todo.lua"), cx))
        .unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let tasks = || rt.lua().globals().get::<u32>("tasks").unwrap();

    let mut seed = 0x2545_f491_u32;
    let mut random = move |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    // Where things are in the 420 x 480 window.
    let input = point(px(100.), px(32.));
    let add = point(px(380.), px(32.));
    let clear_done = point(px(370.), px(450.));
    let row = |x: f32, i: u32| point(px(x), px(80. + 32. * i as f32));
    let (toggle, delete) = (60., 380.);
    let (mut added, mut deleted, mut emptied) = (0, 0, 0);
    let mut last = String::new();
    for step in 0..steps {
        let before = tasks();
        let action = random(16);
        let none = Modifiers::default();
        match action {
            0..=3 => {
                vcx.simulate_click(input, none);
                vcx.simulate_input(["a", "héllo", "  ", "日本 👍🏽"][random(4) as usize]);
                vcx.simulate_keystrokes("enter");
            }
            4 => {
                vcx.simulate_input("typed anywhere");
                vcx.simulate_click(add, none);
            }
            5..=6 => vcx.simulate_click(row(toggle, random(11)), none),
            7..=9 => vcx.simulate_click(row(delete, random(before.clamp(1, 11))), none),
            // The last task, if it is in view.
            10 => vcx.simulate_click(row(delete, before.clamp(1, 11) - 1), none),
            11 => vcx.simulate_click(clear_done, none),
            12 => {
                let keys = [
                    "escape",
                    "tab",
                    "shift-tab",
                    "secondary-l",
                    "space",
                    "secondary-z",
                ];
                vcx.simulate_keystrokes(keys[random(6) as usize]);
            }
            13 => {
                vcx.simulate_event(ScrollEvent {
                    position: row(toggle, 3),
                    delta: ScrollDelta::Pixels(point(px(0.), px(random(400) as f32 - 200.))),
                    ..Default::default()
                });
            }
            14 => vcx.simulate_click(point(px(random(420) as f32), px(random(480) as f32)), none),
            // Now and then, all of them from the top, and once more.
            _ if random(4) == 0 => {
                for _ in 0..=before {
                    vcx.simulate_click(row(delete, 0), none);
                }
            }
            _ => {}
        }
        vcx.run_until_parked();
        let after = tasks();
        last = format!("step {step}, action {action}: {before} -> {after} tasks");
        added += u32::from(after > before);
        deleted += u32::from(after < before);
        emptied += u32::from(after == 0 && before > 0);
        assert_eq!(cx.windows().len(), 1, "{last}");
        assert_eq!(take_reported(), [] as [String; 0], "{last}");
    }
    assert!(
        added > steps / 10 && deleted > steps / 10 && emptied > steps / 200,
        "too little happened: {added} added, {deleted} deleted, {emptied} emptied; {last}"
    );
}
