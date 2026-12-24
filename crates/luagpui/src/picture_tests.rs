//! Headless tests of `gpui.ui.live_picture`: sizes, frames from threads, and that
//! nothing is left behind. gpui's test atlas knows which pictures are on the GPU.

use std::sync::{Arc, Mutex};

use gpui::{RenderImage, VisualTestContext, px, size};
use mlua::{Lua, Table};

use crate::cached_tests::check;
use crate::host_tests::TempDir;
use crate::picture::{LivePicture, PictureSize, PixelFormat};
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{eval, exec, open_with};
use crate::widgets_tests::{bounds, click};

/// Opens a window. `pic` and `pic2` are pictures in Lua.
fn open(script: &str) -> (Runtime, VisualTestContext, LivePicture) {
    take_reported();
    let picture = LivePicture::new();
    let (rt, vcx) = open_with(script, |lua: &Lua| {
        lua.globals().set("pic", picture.clone())?;
        lua.globals().set("pic2", LivePicture::new())
    });
    (rt, vcx, picture)
}

fn push(picture: &LivePicture, value: u8) -> Arc<RenderImage> {
    let pixels = vec![value; 4 * 3 * 4];
    picture.push(PixelFormat::Bgra8, 4, 3, pixels).unwrap();
    picture.latest().unwrap()
}

fn on_gpu(vcx: &mut VisualTestContext, image: &RenderImage) -> bool {
    vcx.update(|window, _| window.has_image_atlas_entry(image))
}

fn size_of(width: u32, height: u32) -> Option<PictureSize> {
    Some(PictureSize {
        width,
        height,
        scale: 2.,
    })
}

const ONE: &str = r#"
    show(function()
      return shown ~= false and gpui.ui.live_picture({
        id = "view", picture = pic, style = { w = "100px", h = "50px" },
        on_click = function(ev) log("click", ev.x - ev.bounds.x) return false end,
      }) or "nothing"
    end)
"#;

#[test]
fn frames_are_checked_and_converted() {
    let picture = LivePicture::new();
    let bytes = |p: &LivePicture| p.latest().unwrap().as_bytes(0).unwrap().to_vec();
    let rgba = vec![1, 2, 3, 4, 5, 6, 7, 8];
    picture
        .push(PixelFormat::Rgba8, 1, 2, rgba.clone())
        .unwrap();
    assert_eq!(bytes(&picture), [3, 2, 1, 4, 7, 6, 5, 8]);
    picture.push(PixelFormat::Bgra8, 2, 1, rgba).unwrap();
    assert_eq!(bytes(&picture), [1, 2, 3, 4, 5, 6, 7, 8]);

    // Two rows of one pixel, padded to 6 bytes; the last one isn't.
    let padded = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8];
    let rows = |format, per_row, bytes| picture.push_rows(format, 1, 2, per_row, bytes);
    rows(PixelFormat::Rgba8, 6, &padded).unwrap();
    assert_eq!(bytes(&picture), [3, 2, 1, 4, 7, 6, 5, 8]);
    rows(PixelFormat::Bgra8, 6, &padded).unwrap();
    assert_eq!(bytes(&picture), [1, 2, 3, 4, 5, 6, 7, 8]);

    let pushed = picture.stats().pushed;
    assert!(rows(PixelFormat::Bgra8, 6, &padded[..9]).is_err());
    assert!(rows(PixelFormat::Bgra8, 3, &padded).is_err());
    assert!(rows(PixelFormat::Bgra8, usize::MAX, &padded).is_err());
    for (width, height, len) in [(2, 2, 15), (2, 2, 17), (0, 1, 0), (16385, 1, 65540)] {
        let frame = picture.push(PixelFormat::Rgba8, width, height, vec![0; len]);
        let message = frame.unwrap_err().to_string();
        assert!(message.contains(&format!("{width}x{height}")), "{message}");
    }
    assert_eq!(picture.stats().pushed, pushed);
}

#[test]
fn bad_options_are_errors() {
    let (rt, _vcx, _) = open(ONE);
    for (opts, expected) in [
        (
            "{}",
            "live_picture: opts.picture must be a picture of the host",
        ),
        ("{ picture = 'a.png' }", "got string"),
        ("{ picture = gpui.ui.div() }", "got userdata"),
        (
            "{ picture = pic, object_fit = 'big' }",
            "unknown object_fit 'big'",
        ),
        (
            "{ picture = pic, src = 'x' }",
            "live_picture: unknown option 'src'",
        ),
    ] {
        let chunk = format!("gpui.ui.live_picture({opts})");
        let error = rt.lua().load(chunk).set_name("@a.lua").exec().unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("a.lua:1: ") && error.contains(expected),
            "{error}"
        );
    }
}

#[test]
fn frames_from_a_thread_are_drawn_without_lua_and_freed() {
    let (rt, mut vcx, picture) = open(ONE);
    let first = push(&picture, 0);
    vcx.run_until_parked();
    assert!(on_gpu(&mut vcx, &first));

    // Faster than the window: only the newest is drawn.
    let thread = {
        let picture = picture.clone();
        std::thread::spawn(move || (1..=20).map(|n| push(&picture, n)).collect::<Vec<_>>())
    };
    let pushed = thread.join().unwrap();
    vcx.run_until_parked();
    assert!(!on_gpu(&mut vcx, &first));
    let (last, dropped) = pushed.split_last().unwrap();
    assert!(on_gpu(&mut vcx, last));
    assert!(dropped.iter().all(|image| !on_gpu(&mut vcx, image)));
    let stats = picture.stats();
    assert_eq!((stats.pushed, stats.shown), (21, 2));

    let mut old = Vec::new();
    for n in 0..100 {
        old.push(Arc::downgrade(&push(&picture, n)));
        vcx.run_until_parked();
    }
    assert_eq!(picture.stats().shown, 102);
    // Only the one that is shown is still in memory.
    assert_eq!(
        old.iter().filter(|image| image.strong_count() > 0).count(),
        1
    );
    assert_eq!(eval::<u32>(&rt, "return renders"), 1, "Lua renders");

    let last = picture.latest().unwrap();
    picture.clear();
    vcx.run_until_parked();
    assert!(!on_gpu(&mut vcx, &last));
    click(&mut vcx, "view");
    assert_eq!(eval::<String>(&rt, "return lines[1]"), "click 50");
    assert_eq!(take_reported(), [""; 0]);
}

#[test]
fn the_host_learns_the_size_and_its_changes() {
    let sizes = Arc::new(Mutex::new(Vec::new()));
    let (rt, mut vcx, picture) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = { flex = true, size_full = true } }, {
            gpui.ui.div({ style = { w = "100px", flex_none = true } }),
            not hidden and gpui.ui.live_picture({ picture = pic, style = { flex_1 = true, h = height or "full" } }),
          })
        end)
        "#,
    );
    let log = sizes.clone();
    picture.on_resize(move |size| log.lock().unwrap().push(size));
    let take = || std::mem::take(&mut *sizes.lock().unwrap());
    // Called at once with what is known: 200 x 200 of 300 x 200, twice as many
    // pixels.
    assert_eq!(take(), [size_of(400, 400)]);
    vcx.simulate_resize(size(px(250.), px(100.)));
    vcx.run_until_parked();
    assert_eq!(take(), [size_of(300, 200)]);
    push(&picture, 1);
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert_eq!(take(), [], "the same size");
    vcx.simulate_scale_factor_change(1.);
    vcx.run_until_parked();
    let one = PictureSize {
        width: 150,
        height: 100,
        scale: 1.,
    };
    assert_eq!(take(), [Some(one)]);
    assert_eq!(
        eval::<(u32, u32, f32)>(&rt, "return pic:size()"),
        (150, 100, 1.)
    );
    exec(&rt, &mut vcx, "height = 0 gpui.api.notify(win)");
    assert_eq!(take(), [None]);
    assert_eq!(eval::<Option<u32>>(&rt, "return pic:size()"), None);
    exec(&rt, &mut vcx, "height = '10px' gpui.api.notify(win)");
    assert_eq!(take().len(), 1);
    exec(&rt, &mut vcx, "hidden = true gpui.api.notify(win)");
    assert_eq!(take(), [None]);
}

#[test]
fn an_element_may_go_while_frames_arrive() {
    let (rt, mut vcx, picture) = open(ONE);
    let shown = push(&picture, 1);
    vcx.run_until_parked();
    push(&picture, 2);
    exec(&rt, &mut vcx, "shown = false gpui.api.notify(win)");
    assert_eq!(picture.size(), None);
    assert!(!on_gpu(&mut vcx, &shown));
    let last = push(&picture, 3);
    vcx.run_until_parked();
    assert!(!on_gpu(&mut vcx, &last));
    // It shows the newest one when it is back.
    exec(&rt, &mut vcx, "shown = true gpui.api.notify(win)");
    assert!(on_gpu(&mut vcx, &last));
    assert_eq!(picture.size(), size_of(200, 100));
    // Another picture in the same element.
    exec(&rt, &mut vcx, "pic = pic2 gpui.api.notify(win)");
    assert_eq!(picture.size(), None);
    assert!(!on_gpu(&mut vcx, &last));
    assert_eq!(take_reported(), [""; 0]);
}

#[test]
fn a_cached_component_shows_new_frames() {
    let (rt, mut vcx, picture) = open(
        r#"
        drawn = 0
        View = gpui.component({ name = "View", render = function()
          drawn = drawn + 1
          return gpui.ui.live_picture({ picture = pic, style = { size_full = true, bg = 0x111111 } })
        end })
        show(function()
          return gpui.ui.div({ style = { size_full = true } }, {
            View({}, { cached = { w = "full", h = "100px" } }), gpui.ui.text(tostring(text)),
          })
        end)
        "#,
    );
    let mut before = push(&picture, 0);
    vcx.run_until_parked();
    for n in 1..5 {
        let image = push(&picture, n);
        vcx.run_until_parked();
        assert!(on_gpu(&mut vcx, &image) && !on_gpu(&mut vcx, &before));
        // Something else in the window: gpui reuses the component's last frame.
        exec(&rt, &mut vcx, &format!("text = {n} gpui.api.notify(win)"));
        assert!(on_gpu(&mut vcx, &image));
        before = image;
    }
    check(&mut vcx);
    assert_eq!(eval::<u32>(&rt, "return drawn"), 1);
    assert_eq!(picture.size(), size_of(600, 200));
    assert_eq!(picture.stats().shown, 5);
}

#[test]
fn a_picture_in_two_windows() {
    let (rt, mut vcx, picture) = open(
        r#"
        local function window(width)
          return gpui.api.open_window({ width = 300, height = 200, render = function()
            renders = renders + 1
            return gpui.ui.live_picture({ picture = pic, style = { w = width, h = "50px" } })
          end })
        end
        small, large = window("50px"), window("150px")
        "#,
    );
    let other = |vcx: &VisualTestContext| {
        let windows = vcx.windows();
        VisualTestContext::from_window(windows[1], vcx)
    };
    let mut vcx2 = other(&vcx);
    assert_eq!(picture.size(), size_of(300, 100));
    let first = push(&picture, 1);
    vcx.run_until_parked();
    assert!(on_gpu(&mut vcx, &first) && on_gpu(&mut vcx2, &first));
    let second = push(&picture, 2);
    vcx.run_until_parked();
    for vcx in [&mut vcx, &mut vcx2] {
        assert!(on_gpu(vcx, &second) && !on_gpu(vcx, &first));
    }
    assert_eq!(eval::<u32>(&rt, "return renders"), 2);
    exec(&rt, &mut vcx, "gpui.api.win_close(large)");
    assert_eq!(picture.size(), size_of(100, 100));
    push(&picture, 3);
    exec(&rt, &mut vcx, "gpui.api.notify(small)");
    assert_eq!(take_reported(), [""; 0]);
}

#[test]
fn reload_keeps_the_picture() {
    let dir = TempDir::new("live-picture");
    let init = |color| {
        format!(
            r#"gpui.api.open_window({{ width = 300, height = 200, render = function()
              return gpui.ui.live_picture({{ picture = require("host").view,
                style = {{ size_full = true, bg = {color} }} }})
            end }})"#
        )
    };
    let path = dir.write("init.lua", &init(1));
    let cx = gpui::TestAppContext::single();
    let picture = LivePicture::new();
    let view = picture.clone();
    let host = crate::Host::new()
        .init(&path)
        .module("host", move |lua| -> mlua::Result<Table> {
            let module = lua.create_table()?;
            module.set("view", view)?;
            Ok(module)
        });
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    let sizes = Arc::new(Mutex::new(0));
    let count = sizes.clone();
    picture.on_resize(move |_| *count.lock().unwrap() += 1);
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    let image = push(&picture, 1);
    dir.write("init.lua", &init(2));
    cx.update(|cx| rt.reload_target(Target::Changed(vec![path]), cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(on_gpu(&mut vcx, &image));
    let next = push(&picture, 2);
    cx.run_until_parked();
    assert!(on_gpu(&mut vcx, &next) && !on_gpu(&mut vcx, &image));
    // The element was never away.
    assert_eq!(*sizes.lock().unwrap(), 1);
}

/// Elements over the picture are drawn and get the mouse first.
#[test]
fn elements_lie_over_a_picture() {
    let (rt, mut vcx, picture) = open(
        r#"
        show(function()
          return gpui.ui.div({ style = { relative = true, w = "200px", h = "100px" } }, {
            gpui.ui.live_picture({ id = "view", picture = pic, style = { size_full = true },
              on_mouse_down = function() log("view") return false end }),
            gpui.ui.div({ id = "over", style = { absolute = true, right = 0, top = 0, w = "40px", h = "20px" },
              on_mouse_down = function(ev) ev:stop_propagation() log("over") return false end }),
          })
        end)
        "#,
    );
    push(&picture, 1);
    vcx.run_until_parked();
    bounds(&mut vcx, "over");
    click(&mut vcx, "over");
    click(&mut vcx, "view");
    assert_eq!(crate::widget_tests::log(&rt), ["over", "view"]);
}
