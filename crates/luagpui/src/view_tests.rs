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

#[test]
fn renders_new_elements_and_interactive_styles() {
    let dir = std::env::temp_dir().join(format!("luagpui-view-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("icon.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16"/></svg>"#,
    )
    .unwrap();
    std::fs::write(dir.join("pic.png"), b"not a png").unwrap();

    let cx = TestAppContext::single();
    let rt = Runtime::new(Some(&dir)).unwrap();
    rt.lua()
        .load(
            r#"
            text_clicks, icon_clicks = 0, 0
            gpui.api.open_window({ width = 400, height = 300, render = function()
              return gpui.ui.div({ style = { flex = true, flex_col = true, size_full = true } }, {
                gpui.ui.text({ "click ", { "me", font_weight = "bold", color = 0xff0000 } }, {
                  style = { h = "40px", w_full = true, text_lg = true,
                            hover = { bg = 0x222222 }, active = { opacity = 0.5 } },
                  on_click = function() text_clicks = text_clicks + 1 end,
                }),
                gpui.ui.svg({ path = "icon.svg", style = { size = "40px", text_color = 0xffffff,
                  hover = { text_color = 0xff0000 } },
                  on_click = function() icon_clicks = icon_clicks + 1 end }),
                gpui.ui.img({ src = "pic.png", object_fit = "cover", style = { size = 10 } }),
                gpui.ui.div({ style = { overflow_y_scroll = true, h = 10, rounded_tl_md = true,
                                        border_t_2 = true, border_color = 0x00ff00 } },
                  { "a", "b", "c" }),
              })
            end })
            "#,
        )
        .exec()
        .unwrap();
    cx.update(|cx| rt.flush(cx));
    cx.run_until_parked();
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);

    let get = |name: &str| rt.lua().globals().get::<i64>(name).unwrap();
    let mut vcx = VisualTestContext::from_window(windows[0], &cx);
    vcx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::default());
    vcx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(get("text_clicks"), 1, "text on_click ran");

    vcx.simulate_click(point(px(20.), px(60.)), Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(get("icon_clicks"), 1, "svg on_click ran");
    assert_eq!(get("text_clicks"), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn styles_example_renders_without_errors() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cx = TestAppContext::single();
    let rt = Runtime::new(Some(&examples)).unwrap();
    // Capture the window's render function so its errors fail the test
    // (inside a real render they are only reported to stderr).
    rt.lua()
        .load(
            r#"
            local open = gpui.api.open_window
            gpui.api.open_window = function(opts)
              captured_render = opts.render
              return open(opts)
            end
            "#,
        )
        .exec()
        .unwrap();
    rt.exec_file(&examples.join("styles.lua")).unwrap();
    rt.lua()
        .load("assert(captured_render, 'no window opened')(1)")
        .exec()
        .unwrap();
    cx.update(|cx| rt.flush(cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
}
