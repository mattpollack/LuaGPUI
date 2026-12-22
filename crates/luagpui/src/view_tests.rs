//! Headless gpui tests (gpui's test platform, no real window or GPU):
//! Lua opens a window, a simulated click runs the Lua handler, the window
//! re-renders.

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use crate::runtime::Runtime;

#[test]
fn click_runs_lua_handler_and_rerenders() {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    rt.lua()
        .load(
            r#"
            count, renders = 0, 0
            gpui.api.open_window({ width = 200, height = 100, render = function(win)
              renders = renders + 1
              return gpui.ui.div({
                style = { size = "full" },
                on_click = function(ev) count = count + 1 end,
              }, { "count " .. count })
            end })
            "#,
        )
        .exec()
        .unwrap();
    cx.update(|cx| rt.flush(cx));
    cx.run_until_parked();

    let windows = cx.windows();
    assert_eq!(windows.len(), 1, "Lua's open_window opened a gpui window");
    let get = |name: &str| rt.lua().globals().get::<i64>(name).unwrap();
    let renders_before = get("renders");
    assert!(renders_before >= 1, "render function was called");
    assert_eq!(get("count"), 0);

    let mut vcx = VisualTestContext::from_window(windows[0], &cx);
    vcx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    vcx.run_until_parked();

    assert_eq!(get("count"), 1, "on_click handler ran");
    assert!(
        get("renders") > renders_before,
        "window re-rendered after the handler"
    );
}

#[test]
fn render_errors_do_not_panic() {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    rt.lua()
        .load(r#"gpui.api.open_window({ render = function() error("render failed") end })"#)
        .exec()
        .unwrap();
    cx.update(|cx| rt.flush(cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
}
