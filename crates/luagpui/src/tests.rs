//! Window-less tests: Lua → element descriptions, style parsing, API queueing.

use crate::element::{Element, Kind, Node};
use crate::runtime::{Command, Runtime};
use crate::style::{Len, StyleOp};

fn rt() -> Runtime {
    Runtime::new(None).unwrap()
}

fn eval_element(rt: &Runtime, src: &str) -> Element {
    let ud: mlua::AnyUserData = rt.lua().load(src).eval().unwrap();
    ud.borrow::<Element>().unwrap().clone()
}

fn eval_err(src: &str) -> String {
    let rt = rt();
    rt.lua().load(src).exec().unwrap_err().to_string()
}

#[test]
fn gpui_is_a_global_and_requirable() {
    let rt = rt();
    let same: bool = rt
        .lua()
        .load("return require('gpui') == gpui")
        .eval()
        .unwrap();
    assert!(same);
}

#[test]
fn builds_div_tree_from_lua() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r##"
        return gpui.ui.div({
          style = { flex = true, size = "full", justify_center = true, bg = 0x1e1e2e, p = 4 },
        }, {
          "Hello",
          gpui.ui.div({ style = { text_color = "#ff000080" } }, { 42 }),
          false,
          gpui.ui.div(nil, "single"),
        })
        "##,
    );
    let d = &el.0;
    assert_eq!(d.kind, Kind::Div);
    assert_eq!(
        d.style,
        vec![
            StyleOp::Flag("flex"),
            StyleOp::Flag("justify_center"),
            StyleOp::Length("p", Len::Units(4.0)),
            StyleOp::Length("size", Len::Fraction(1.0)),
            StyleOp::Color("bg", 0x1e1e2eff),
        ]
    );
    assert_eq!(d.children.len(), 3, "false child is skipped");
    assert!(matches!(&d.children[0], Node::Text(s) if s.as_ref() == "Hello"));
    let Node::Element(inner) = &d.children[1] else {
        panic!("expected element")
    };
    assert_eq!(inner.style, vec![StyleOp::Color("text_color", 0xff000080)]);
    assert!(matches!(&inner.children[0], Node::Text(s) if s.as_ref() == "42"));
    let Node::Element(single) = &d.children[2] else {
        panic!("expected element")
    };
    assert!(matches!(&single.children[0], Node::Text(s) if s.as_ref() == "single"));
}

#[test]
fn elements_can_be_reused() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"
        local leaf = gpui.ui.div({}, { "x" })
        return gpui.ui.div({}, { leaf, leaf })
        "#,
    );
    assert_eq!(el.0.children.len(), 2);
}

#[test]
fn lengths_parse_units() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.div({ style = { w = "120px", h = "50%", m = "auto", gap = "1.5rem", rounded = 2 } })"#,
    );
    assert_eq!(
        el.0.style,
        vec![
            StyleOp::Length("gap", Len::Rems(1.5)),
            StyleOp::Length("h", Len::Fraction(0.5)),
            StyleOp::Length("m", Len::Auto),
            StyleOp::Length("rounded", Len::Units(2.0)),
            StyleOp::Length("w", Len::Px(120.0)),
        ]
    );
}

#[test]
fn on_click_and_id_are_kept() {
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"return gpui.ui.div({ id = "btn", on_click = function(ev) end }, { "+1" })"#,
    );
    assert_eq!(el.0.id.as_deref(), Some("btn"));
    assert!(el.0.on_click.is_some());
}

#[test]
fn click_handler_mutates_lua_state() {
    // The same call LuaView makes from gpui's on_click, without a window.
    let rt = rt();
    let el = eval_element(
        &rt,
        r#"
        count = 0
        return gpui.ui.div({ on_click = function(ev) count = count + ev.click_count end })
        "#,
    );
    let ev = rt.lua().create_table().unwrap();
    ev.set("click_count", 2).unwrap();
    rt.call_reporting("test", el.0.on_click.as_ref().unwrap(), ev);
    let count: i64 = rt.lua().globals().get("count").unwrap();
    assert_eq!(count, 2);
}

#[test]
fn bad_input_reports_clear_errors() {
    assert!(
        eval_err("gpui.ui.div({ style = { colour = 1 } })").contains("unknown style key 'colour'")
    );
    assert!(eval_err("gpui.ui.div({ style = { flex = 1 } })").contains("style.flex is a flag"));
    assert!(
        eval_err("gpui.ui.div({ style = { p = 'auto' } })").contains("style.p does not accept")
    );
    assert!(eval_err("gpui.ui.div({ style = { w = '12pt' } })").contains("invalid length '12pt'"));
    assert!(eval_err("gpui.ui.div({ style = { bg = '#12' } })").contains("invalid color"));
    assert!(eval_err("gpui.ui.div({ onclick = print })").contains("unknown option 'onclick'"));
    assert!(eval_err("gpui.ui.div({}, { {} })").contains("child #1"));
    assert!(eval_err("gpui.api.open_window({})").contains("render"));
}

#[test]
fn lua_errors_carry_a_traceback() {
    let msg = eval_err("local function f() error('boom') end f()");
    assert!(msg.contains("boom"), "{msg}");
    assert!(msg.contains("stack traceback"), "{msg}");
}

#[test]
fn api_calls_are_queued_as_commands() {
    let rt = rt();
    let win: u64 = rt
        .lua()
        .load(
            r#"
            local win = gpui.api.open_window({ title = "T", width = 10, height = 20, render = function() return "x" end })
            gpui.api.notify(win)
            gpui.schedule(function() end)
            gpui.defer_fn(function() end, 5)
            gpui.api.quit()
            return win
            "#,
        )
        .eval()
        .unwrap();
    assert_eq!(win, 1);
    let shared = rt.shared.borrow();
    let kinds: Vec<&str> = shared
        .pending
        .iter()
        .map(|c| match c {
            Command::OpenWindow(spec) => {
                assert_eq!(
                    (spec.title.as_str(), spec.width, spec.height),
                    ("T", 10.0, 20.0)
                );
                "open"
            }
            Command::Notify(1) => "notify",
            Command::Notify(_) => "notify(?)",
            Command::Schedule(_) => "schedule",
            Command::Defer(_, d) => {
                assert_eq!(d.as_millis(), 5);
                "defer"
            }
            Command::Quit => "quit",
            Command::App(_) => "app",
        })
        .collect();
    assert_eq!(kinds, ["open", "notify", "schedule", "defer", "quit"]);
}

#[test]
fn package_path_includes_root_lua_dir() {
    let dir = std::env::temp_dir().join(format!("luagpui-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lua/mymod")).unwrap();
    std::fs::write(dir.join("lua/plain.lua"), "return 'plain'").unwrap();
    std::fs::write(dir.join("lua/mymod/init.lua"), "return 'init'").unwrap();
    let rt = Runtime::new(Some(&dir)).unwrap();
    let (a, b): (String, String) = rt
        .lua()
        .load("return require('plain'), require('mymod')")
        .eval()
        .unwrap();
    assert_eq!((a.as_str(), b.as_str()), ("plain", "init"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn runtime_is_luajit() {
    let rt = rt();
    let jit: bool = rt.lua().load("return jit ~= nil").eval().unwrap();
    assert!(jit);
}

#[test]
fn api_errors_point_at_the_calling_line() {
    let rt = rt();
    let err = rt
        .lua()
        .load("\nlocal el = gpui.ui.div({ style = { colour = 1 } })")
        .set_name("@app.lua")
        .exec()
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("app.lua:2: unknown style key 'colour'"),
        "{err}"
    );
}
