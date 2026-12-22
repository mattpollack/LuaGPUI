//! Headless tests of `gpui.ui.img`: errors, placeholders and reloading.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{RenderImage, TestAppContext, VisualTestContext};

use crate::element::ImgSource;
use crate::runtime::{Runtime, take_reported};

/// A `width` x 1 bitmap: gpui tells formats by content, so any name will do.
fn bmp(width: u32) -> Vec<u8> {
    let row = (width * 3).div_ceil(4) * 4;
    let mut out = b"BM".to_vec();
    for n in [
        54 + row,
        0,
        54,
        40,
        width,
        1,
        1 | 24 << 16,
        0,
        row,
        0,
        0,
        0,
        0,
    ] {
        out.extend(n.to_le_bytes());
    }
    out.resize(out.len() + row as usize, 0x80);
    out
}

struct Test {
    dir: PathBuf,
    rt: Runtime,
    cx: VisualTestContext,
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Opens a window that shows `build()`. `files` are created first, in the root.
fn open(name: &str, files: &[(&str, &[u8])], script: &str) -> Test {
    take_reported();
    let dir = std::env::temp_dir().join(format!("luagpui-img-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, bytes) in files {
        std::fs::write(dir.join(file), bytes).unwrap();
    }
    let cx = TestAppContext::single();
    let rt = Runtime::new(Some(&dir)).unwrap();
    let setup = r#"
        log, renders = {}, 0
        function on_error(ev) log[#log + 1] = ev.src .. ": " .. ev.message end
        -- An element that logs when it is drawn.
        function probe(name)
          return gpui.component({ render = function() log[#log + 1] = name return name end })({})
        end
        win = gpui.api.open_window({ width = 300, height = 200, render = function()
          renders = renders + 1
          return build()
        end })
    "#;
    cx.update(|cx| rt.exec_lua(&format!("{setup}\n{script}"), cx))
        .unwrap();
    cx.run_until_parked();
    let cx = VisualTestContext::from_window(cx.windows()[0], &cx);
    Test { dir, rt, cx }
}

impl Test {
    fn exec(&mut self, chunk: &str) {
        let rt = &self.rt;
        self.cx.update(|_, cx| rt.exec_lua(chunk, cx)).unwrap();
        self.cx.run_until_parked();
    }

    fn render(&mut self) {
        self.exec("gpui.api.notify(win)");
    }

    fn log(&self) -> Vec<String> {
        let chunk = self.rt.lua().load("local l = log; log = {}; return l");
        chunk.eval().unwrap()
    }

    fn inspect(&self, file: &str) -> (Option<Arc<RenderImage>>, usize) {
        let source = ImgSource::Path(self.dir.join(file));
        self.rt.shared.borrow().images.inspect(&source)
    }

    /// The width of the picture that `file` shows.
    fn width(&self, file: &str) -> Option<i32> {
        let picture = self.inspect(file).0?;
        Some(picture.size(0).width.into())
    }

    /// Overwrites `file`. The size differs, so this needs no clock tick.
    fn write(&self, file: impl AsRef<Path>, bytes: &[u8]) {
        std::fs::write(self.dir.join(file), bytes).unwrap();
    }
}

#[test]
fn a_broken_image_calls_on_error_and_draws_the_fallback() {
    let files: &[(&str, &[u8])] = &[("corrupt.png", b"not a png"), ("good.png", &bmp(3))];
    for (file, reason) in [
        ("corrupt.png", "unknown image format"),
        ("missing.png", "No such file"),
    ] {
        let mut t = open(
            &format!("broken-{file}"),
            files,
            &format!(
                r#"function build()
                  return gpui.ui.div({{}}, {{
                    gpui.ui.img({{ src = "{file}", on_error = on_error, fallback = probe("fallback") }}),
                    gpui.ui.img({{ src = "good.png", on_error = on_error, fallback = probe("wrong") }}),
                  }})
                end"#
            ),
        );
        let log = t.log();
        let prefix = format!("{file}: ");
        let errors: Vec<_> = log.iter().filter_map(|l| l.strip_prefix(&prefix)).collect();
        let [error] = errors[..] else {
            panic!("not one error: {log:?}");
        };
        // The rest is the fallback's, of the first render and the one after
        // `on_error`.
        assert!(log.len() > 1, "{log:?}");
        assert!(
            log.iter()
                .all(|l| l.starts_with(&prefix) || l == "fallback"),
            "{log:?}"
        );
        assert!(!error.is_empty() && error.contains(reason), "{error}");
        assert_eq!(t.width("good.png"), Some(3));

        // Not again for the same failure.
        t.render();
        assert!(!t.log().iter().any(|l| l.starts_with(&prefix)));
        // With a new file, all is well.
        t.write(file, &bmp(5));
        t.render();
        assert_eq!(t.width(file), Some(5));
        assert_eq!(t.log(), [] as [String; 0]);
        // And a new failure is a new error.
        t.write(file, b"broken");
        t.render();
        assert!(t.log().iter().any(|l| l.starts_with(&prefix)));
        assert_eq!(take_reported(), [] as [String; 0]);
    }
}

#[test]
fn on_error_names_the_problem() {
    // A bitmap that ends too soon.
    let cut = &bmp(100)[..60];
    let files: &[(&str, &[u8])] = &[
        ("text.png", b"hello"),
        ("empty.png", b""),
        ("cut.bmp", cut),
        ("broken.svg", b"<svg"),
    ];
    let mut t = open(
        "problem",
        files,
        r#"
        file = "text.png"
        function build() return gpui.ui.img({ src = file, on_error = on_error }) end"#,
    );
    let mut errors = t.log();
    for (file, _) in &files[1..] {
        t.exec(&format!("file = '{file}'; gpui.api.notify(win)"));
        t.render();
        errors.extend(t.log());
    }
    let [text, empty, cut, svg] = &errors[..] else {
        panic!("{errors:?}");
    };
    assert!(text.contains("unknown image format"), "{text}");
    assert!(empty.contains("empty"), "{empty}");
    assert!(cut.contains("decoding image: "), "with the cause: {cut}");
    assert!(svg.contains("svg error"), "{svg}");
}

#[test]
fn on_error_runs_for_each_element_and_can_replace_it() {
    let mut t = open(
        "each",
        &[],
        r#"
        failed = {}
        function build()
          local children = {}
          for i = 1, 3 do
            children[i] = failed[i] and "gone " .. i or gpui.ui.img({ src = "x.png",
              on_error = function(ev) failed[i] = true; on_error(ev) end })
          end
          return gpui.ui.div({}, children)
        end"#,
    );
    assert_eq!(t.log().len(), 3);
    t.render();
    assert_eq!(t.log().len(), 0);
}

#[test]
fn a_broken_image_without_handlers_is_reported_once() {
    let mut t = open(
        "reported",
        &[],
        r#"function build()
          local img = gpui.ui.img({ src = "x.png" })
          return gpui.ui.div({}, { img, img })
        end"#,
    );
    t.render();
    let reported = take_reported();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains("img 'x.png'"), "{reported:?}");
    assert!(reported[0].contains("No such file"), "{reported:?}");
}

#[test]
fn an_overwritten_file_is_loaded_again() {
    let mut t = open(
        "overwritten",
        &[("pic.png", &bmp(2))],
        r#"
        local Still = gpui.component({ render = function()
          return gpui.ui.img({ src = "pic.png", on_error = on_error })
        end })
        function build()
          return gpui.ui.div({}, { gpui.ui.img({ src = "pic.png", on_error = on_error }), Still({}) })
        end"#,
    );
    assert_eq!(t.width("pic.png"), Some(2));
    let first = t.inspect("pic.png").0.unwrap();
    t.render();
    let same = t.inspect("pic.png").0.unwrap();
    assert!(Arc::ptr_eq(&first, &same), "an unchanged file stays loaded");
    drop(same);

    let mut old = vec![first];
    for width in 3..20 {
        t.write("pic.png", &bmp(width));
        t.render();
        assert_eq!(t.width("pic.png"), Some(width as i32));
        old.push(t.inspect("pic.png").0.unwrap());
    }
    t.render();
    assert_eq!(t.inspect("pic.png").1, 1, "one entry per file");
    let last = old.pop().unwrap();
    for image in old {
        assert_eq!(Arc::strong_count(&image), 1, "only this test has it");
        let id = image.id;
        let in_atlas = t.cx.update(|w, _| w.has_image_frame_atlas_entry(id, 0));
        assert!(!in_atlas, "freed on the GPU too");
    }
    let id = last.id;
    assert!(t.cx.update(|w, _| w.has_image_frame_atlas_entry(id, 0)));
    assert_eq!(t.log(), [] as [String; 0]);
}

#[test]
fn a_same_sized_file_is_told_by_its_time() {
    let mut t = open(
        "mtime",
        &[("pic.png", &bmp(2))],
        r#"function build() return gpui.ui.img({ src = "pic.png" }) end"#,
    );
    let first = t.inspect("pic.png").0.unwrap();
    let path = t.dir.join("pic.png");
    let file = std::fs::File::options().write(true).open(path).unwrap();
    let time = file.metadata().unwrap().modified().unwrap() - Duration::from_secs(60);
    file.set_modified(time).unwrap();
    t.render();
    let second = t.inspect("pic.png").0.unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
}

#[test]
fn loading_is_drawn_while_the_image_loads() {
    let mut t = open(
        "loading",
        &[],
        r#"function build()
          return gpui.ui.img({ src = url or "x.png", fallback = probe("fallback"), loading = probe("loading") })
        end"#,
    );
    assert_eq!(t.log(), ["fallback"]);
    // A server that never answers.
    let client = gpui::http_client::FakeHttpClient::create(|_| std::future::pending());
    t.cx.update(|_, cx| cx.set_http_client(client));
    t.exec("url = 'http://localhost/x.png'; gpui.api.notify(win)");
    assert_eq!(t.log(), [] as [String; 0], "not at once");
    // gpui waits 200 ms, and measures them with the real clock.
    std::thread::sleep(Duration::from_millis(250));
    t.cx.executor().advance_clock(Duration::from_millis(250));
    t.cx.run_until_parked();
    assert_eq!(t.log(), ["loading"]);
}

/// Shows `file` (alone) and lets it load.
fn show(t: &mut Test, file: &str) {
    t.exec(&format!("which = {file:?}; gpui.api.notify(win)"));
    t.render();
}

const PICKER: &str = r#"
    which = "a.png"
    function build() return gpui.ui.img({ src = which }) end"#;

fn files() -> Vec<(&'static str, Vec<u8>)> {
    ["a.png", "b.png", "c.png"]
        .into_iter()
        .map(|f| (f, bmp(10)))
        .collect()
}

#[test]
fn the_least_recently_used_picture_goes_when_over_the_limit() {
    let files = files();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(f, b)| (*f, b.as_slice())).collect();
    // Each picture is 10 x 1 x 4 = 40 bytes.
    let mut t = open("evict", &refs, PICKER);
    t.exec("gpui.api.set_image_cache({ max_bytes = 100 })");
    t.render();
    let a = t.inspect("a.png").0.expect("a is loaded");
    let a_id = a.id;
    drop(a);
    show(&mut t, "b.png");
    assert!(t.inspect("a.png").0.is_some(), "80 bytes fit");
    show(&mut t, "c.png");
    t.render();
    assert!(
        t.inspect("a.png").0.is_none(),
        "a was the least recently used"
    );
    assert!(t.inspect("b.png").0.is_some());
    assert!(t.inspect("c.png").0.is_some(), "c is on screen");
    assert!(
        !t.cx.update(|w, _| w.has_image_frame_atlas_entry(a_id, 0)),
        "freed on the GPU too"
    );

    // Shown again, it loads again.
    show(&mut t, "a.png");
    t.render();
    let again = t.inspect("a.png").0.expect("loaded again");
    assert_ne!(again.id, a_id);
    assert!(t.inspect("b.png").0.is_none(), "b went now");
    assert_eq!(take_reported(), [] as [String; 0]);
}

#[test]
fn pictures_in_the_frame_are_never_evicted() {
    let files = files();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(f, b)| (*f, b.as_slice())).collect();
    let mut t = open(
        "pinned",
        &refs,
        r#"function build()
          return gpui.ui.div({}, {
            gpui.ui.img({ src = "a.png" }), gpui.ui.img({ src = "b.png" }),
            gpui.ui.img({ src = "c.png" }),
          })
        end
        gpui.api.set_image_cache({ max_bytes = 1 })"#,
    );
    t.render();
    t.render();
    for f in ["a.png", "b.png", "c.png"] {
        assert!(t.inspect(f).0.is_some(), "{f} is on screen");
    }
}

#[test]
fn the_limit_is_set_from_lua_and_checked() {
    let mut t = open("limit", &[], PICKER);
    t.exec("gpui.api.set_image_cache({ max_bytes = 1e6 })");
    assert_eq!(t.rt.shared.borrow().images.max_bytes(), 1_000_000);
    let lua = t.rt.lua();
    for (code, message) in [
        (
            "{ max_bytes = -1 }",
            "max_bytes must be a non-negative number",
        ),
        (
            "{ max_bytes = 'x' }",
            "max_bytes must be a non-negative number",
        ),
        ("{ size = 1 }", "unknown option 'size'"),
    ] {
        let err = lua
            .load(format!("gpui.api.set_image_cache({code})"))
            .exec()
            .unwrap_err()
            .to_string();
        assert!(err.contains(message), "{err}");
    }
    assert_eq!(t.rt.shared.borrow().images.max_bytes(), 1_000_000);
}

#[test]
fn an_overwritten_svg_is_read_again() {
    let svg = |r: u32| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="{r}"/></svg>"#
        )
    };
    let first = svg(6);
    let mut t = open(
        "svg",
        &[("icon.svg", first.as_bytes())],
        r#"function build()
          return gpui.ui.svg({ path = "icon.svg", style = { size = 16, text_color = 0xffffff } })
        end"#,
    );
    let path = t.dir.join("icon.svg");
    let read = |t: &Test| t.rt.shared.borrow_mut().images.svg(&path).unwrap();
    let before = read(&t);
    assert_eq!(&*before, first.as_bytes());
    assert!(
        Arc::ptr_eq(&before, &read(&t)),
        "an unchanged file isn't read again"
    );
    let second = svg(7);
    t.write("icon.svg", second.as_bytes());
    t.render();
    assert_eq!(&*read(&t), second.as_bytes());
    assert_eq!(take_reported(), [] as [String; 0]);
}

/// `Pic({ src = ... }, FULL)` is a cached component with a picture. It counts its
/// Lua renders in `pics`.
const CACHED: &str = r#"
    pics, FULL = 0, { cached = { w = "full", h = "20px" } }
    Pic = gpui.component({ name = "Pic", render = function(self, props)
      pics, pic = pics + 1, self
      return gpui.ui.img({ src = props.src, on_error = on_error, fallback = probe("fallback") })
    end })
    function build()
      return gpui.ui.div({}, { not gone and Pic({ src = "a.png" }, FULL), which and gpui.ui.img({ src = which }) })
    end
"#;

impl Test {
    fn in_atlas(&mut self, image: &Arc<RenderImage>) -> bool {
        let id = image.id;
        self.cx.update(|w, _| w.has_image_frame_atlas_entry(id, 0))
    }

    fn pics(&self) -> i64 {
        self.rt.lua().load("return pics").eval().unwrap()
    }
}

#[test]
fn the_picture_of_a_cached_component_is_never_evicted() {
    let files = files();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(f, b)| (*f, b.as_slice())).collect();
    let script = format!("{CACHED} gpui.api.set_image_cache({{ max_bytes = 1 }})");
    let mut t = open("cached-evict", &refs, &script);
    let a = t.inspect("a.png").0.expect("a is loaded");
    let pics = t.pics();
    for file in ["b.png", "c.png", "b.png", "c.png"] {
        show(&mut t, file);
        let now = t.inspect("a.png").0.expect("a is still on screen");
        assert!(Arc::ptr_eq(&a, &now));
        assert!(t.in_atlas(&a));
    }
    assert!(t.inspect("b.png").0.is_none(), "b isn't");
    assert_eq!(t.pics(), pics);
    // Once the component is gone, its picture can go.
    t.exec("gone = true; gpui.api.notify(win)");
    show(&mut t, "b.png");
    show(&mut t, "c.png");
    assert!(t.inspect("a.png").0.is_none());
    assert!(!t.in_atlas(&a));
    assert_eq!(t.log(), [] as [String; 0]);
}

#[test]
fn a_changed_file_shows_in_cached_components_and_idle_windows() {
    let mut t = open("cached-changed", &[("a.png", &bmp(2))], CACHED);
    // Another window with the picture, which has no reason to draw.
    t.exec(
        "gpui.api.open_window({ render = function() others = (others or 0) + 1
           return gpui.ui.img({ src = 'a.png' }) end })",
    );
    let first = t.inspect("a.png").0.unwrap();
    assert!(t.in_atlas(&first));
    let pics = t.pics();
    // Nothing in the component notices the change by itself, as documented.
    t.write("a.png", &bmp(3));
    t.render();
    assert_eq!(t.width("a.png"), Some(2));
    // When the window builds the same image, everyone gets the new picture.
    show(&mut t, "a.png");
    assert_eq!(t.width("a.png"), Some(3));
    let second = t.inspect("a.png").0.unwrap();
    assert_eq!(Arc::strong_count(&first), 1, "only this test has it");
    for window in t.cx.windows() {
        let (old, new) = (first.id, second.id);
        let in_atlas = window
            .update(&mut t.cx, |_, w, _| {
                [old, new].map(|id| w.has_image_frame_atlas_entry(id, 0))
            })
            .unwrap();
        assert_eq!(in_atlas, [false, true]);
    }
    assert_eq!(t.pics(), pics, "that needs no Lua");
    // self:notify() looks at the file, too.
    t.exec("which = nil; gpui.api.notify(win)");
    t.write("a.png", &bmp(4));
    t.exec("pic:notify()");
    assert_eq!(t.width("a.png"), Some(4));
    assert!(!t.in_atlas(&second));
    let third = t.inspect("a.png").0.unwrap();
    assert!(t.in_atlas(&third));
    assert_eq!(t.log(), [] as [String; 0]);
}

#[test]
fn a_cached_component_shows_that_a_file_broke_and_was_repaired() {
    let mut t = open("cached-broken", &[("a.png", b"not a picture")], CACHED);
    let log = t.log();
    assert!(log.contains(&"fallback".to_string()), "{log:?}");
    t.write("a.png", &bmp(2));
    t.exec("pic:notify()");
    let picture = t.inspect("a.png").0.unwrap();
    assert!(t.in_atlas(&picture));
    t.write("a.png", b"broken again");
    show(&mut t, "a.png");
    let log = t.log();
    assert!(log.contains(&"fallback".to_string()), "{log:?}");
    assert!(!t.in_atlas(&picture));
}
