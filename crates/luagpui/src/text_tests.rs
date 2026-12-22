//! Lua strings that are not valid UTF-8, wherever they become text.

use gpui::{SharedString, TestAppContext, VisualTestContext};

use crate::element::{Content, Element, ImgOpts, ImgSource, Node};
use crate::runtime::{Runtime, take_reported};
use crate::style::StyleOp;

fn rt() -> Runtime {
    let rt = Runtime::new(None).unwrap();
    // "a", an invalid byte, "b".
    rt.lua().load(r#"bad = "a\255b""#).exec().unwrap();
    rt
}

fn element(rt: &Runtime, src: &str) -> Element {
    let el: mlua::AnyUserData = rt.lua().load(src).eval().unwrap();
    el.borrow::<Element>().unwrap().clone()
}

fn error(rt: &Runtime, src: &str) -> String {
    let chunk = rt.lua().load(src).set_name("=user.lua");
    chunk.exec().unwrap_err().to_string()
}

const FIXED: &str = "a\u{FFFD}b";

#[test]
fn invalid_utf8_is_replaced_in_elements() {
    let rt = rt();
    let children = [
        "gpui.ui.div({}, bad)",
        "gpui.ui.div({}, { bad })",
        "gpui.ui.div({}, { false, bad })",
    ];
    for src in children {
        let el = element(&rt, &format!("return {src}"));
        assert_eq!(el.0.children, [Node::Text(FIXED.into())], "{src}");
    }
    for src in ["bad", "{ bad }", "{ { bad, color = 0xff0000 } }"] {
        let el = element(&rt, &format!("return gpui.ui.text({src})"));
        let Content::Text { text, highlights } = &el.0.content else {
            panic!("not a text");
        };
        assert_eq!(text, FIXED, "{src}");
        // Ranges count the bytes of the replaced text.
        assert!(highlights.iter().all(|(range, _)| *range == (0..5)));
    }
    let el = element(
        &rt,
        "return gpui.ui.input({ value = bad, placeholder = bad })",
    );
    let Content::Input(input) = &el.0.content else {
        panic!("not an input");
    };
    assert_eq!(input.value, Some(SharedString::from(FIXED)));
    assert_eq!(input.placeholder, FIXED);

    let el = element(&rt, "return gpui.ui.div({ style = { font_family = bad } })");
    assert!(
        matches!(&el.0.style[..], [StyleOp::String("font_family", s)] if s == FIXED),
        "{:?}",
        el.0.style
    );
}

#[test]
fn ids_stay_different() {
    let rt = rt();
    let id = |src: &str| element(&rt, src).0.id.clone().unwrap();
    let a = id(r#"return gpui.ui.div({ id = "x\254" })"#);
    let b = id(r#"return gpui.ui.div({ id = "x\255" })"#);
    assert_ne!(a, b);
    let component = "return gpui.component({ render = function() end })({ key = 'x\\255' })";
    assert_eq!(id(component), b);
}

#[cfg(unix)]
#[test]
fn paths_keep_their_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let el = element(&rt(), "return gpui.ui.img({ src = '/tmp/' .. bad })");
    let Content::Img(ImgOpts {
        source: ImgSource::Path(path),
        ..
    }) = &el.0.content
    else {
        panic!("not an img with a path");
    };
    assert_eq!(path.as_os_str().as_bytes(), b"/tmp/a\xffb");
}

#[test]
fn invalid_utf8_renders_without_errors() {
    take_reported();
    let cx = TestAppContext::single();
    let rt = rt();
    let script = r#"
        gpui.api.create_user_command("Cmd", function() end, { desc = bad })
        gpui.keymap.set("global", "ctrl-k", "Cmd", { desc = bad })
        local Row = gpui.component({ name = bad, render = function(_, props) return props.text end })
        win = gpui.api.open_window({ title = bad, id = bad, render = function()
          return gpui.ui.div({ style = { font_family = bad } }, {
            bad,
            gpui.ui.text(bad),
            gpui.ui.text({ bad, { bad, underline = true } }),
            gpui.ui.input({ id = "in\255", value = bad, placeholder = bad }),
            Row({ key = "k\254", text = bad }),
            Row({ key = "k\255", text = bad }),
            gpui.ui.list({ id = "l\255", count = 2, style = { h = 20 }, render_item = function() return bad end }),
          })
        end })
        gpui.api.open_window({ render = function() return bad end })
        gpui.api.focus(win, "in\255")
        gpui.api.scroll_to(win, "l\255", 2)
    "#;
    cx.update(|cx| rt.exec_lua(script, cx)).unwrap();
    cx.run_until_parked();

    let windows = cx.windows();
    let mut vcx = VisualTestContext::from_window(windows[0], &cx);
    let titles: Vec<_> = windows
        .iter()
        .map(|w| VisualTestContext::from_window(*w, &cx).window_title())
        .collect();
    assert!(titles.contains(&Some(FIXED.to_string())), "{titles:?}");
    let value = |rt: &Runtime| -> String {
        let chunk = rt.lua().load("return gpui.api.get_value(win, 'in\\255')");
        chunk.eval().unwrap()
    };
    assert_eq!(value(&rt), FIXED);
    let set = "gpui.api.set_value(win, 'in\\255', 'new' .. bad)";
    vcx.update(|_, cx| rt.exec_lua(set, cx)).unwrap();
    vcx.run_until_parked();
    assert_eq!(value(&rt), format!("new{FIXED}"));
    assert_eq!(take_reported(), [] as [String; 0]);
}

#[test]
fn text_errors_name_the_function_and_the_line() {
    let cases = [
        (
            "gpui.api.open_window({ title = {}, render = print })",
            "open_window: opts.title must be a string, got table",
        ),
        (
            "gpui.api.open_window({ width = 'x', render = print })",
            "open_window: opts.width: ",
        ),
        (
            "gpui.ui.text(true)",
            "text: expected a string or a list of runs, got boolean",
        ),
        (
            "gpui.ui.text({ { {} } })",
            "text: run #1: run[1] must be a string, got table",
        ),
        (
            "gpui.ui.div({}, { print })",
            "div: child #1: expected an element or a string, got function",
        ),
        (
            "gpui.ui.input({ placeholder = {} })",
            "input: opts.placeholder has the wrong type (table)",
        ),
        (
            "gpui.ui.div({ [bad] = 1 })",
            "div: unknown option 'a\u{FFFD}b'",
        ),
        (
            "gpui.ui.div({ style = { [bad] = 1 } })",
            "unknown style key 'a\u{FFFD}b'",
        ),
        (
            "gpui.ui.div({ style = { bg = bad } })",
            "invalid color 'a\u{FFFD}b'",
        ),
        (
            "gpui.ui.img({ src = 'http://x', object_fit = bad })",
            "img: unknown object_fit 'a\u{FFFD}b'",
        ),
        (
            "gpui.api.exec_command('X', bad)",
            "exec_command: args must be valid UTF-8",
        ),
        (
            "gpui.keymap.set('global', 'a', 'X', { desc = {} })",
            "keymap.set: opts.desc must be a string, got table",
        ),
    ];
    let rt = rt();
    for (src, expected) in cases {
        let message = error(&rt, &format!("\n{src}"));
        assert!(message.contains(expected), "{src}: {message}");
        assert!(message.contains("user.lua:2: "), "{src}: {message}");
    }
    rt.lua()
        .load("win = gpui.api.open_window({ render = print })")
        .exec()
        .unwrap();
    let message = error(&rt, "gpui.api.set_value(win, 'x', {})");
    assert!(message.contains("user.lua:1: set_value: text must be a string, got table"));
}
