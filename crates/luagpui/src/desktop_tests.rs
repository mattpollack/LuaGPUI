//! `gpui.clipboard`, `gpui.dialog`, `gpui.api.open_url`, `open_path` and
//! `reveal_path`, on gpui's test platform: nothing reaches the real desktop.

use std::path::{Path, PathBuf};

use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths, Image, ImageFormat, TestAppContext};

use crate::async_api::task_count;
use crate::host::Host;
use crate::host_tests::TempDir;
use crate::open::REVEALED;
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};

struct Test {
    cx: TestAppContext,
    rt: Runtime,
}

/// `log(...)` adds a line to `lines`; `show(v)` writes a result for it.
const PRELUDE: &str = r##"
    lines = {}
    function show(v)
      if type(v) ~= "table" then return tostring(v) end
      if v.code then return tostring(v) end
      return "{" .. table.concat(v, ",") .. "}"
    end
    function log(...)
      local t = { ... }
      for i = 1, select("#", ...) do t[i] = show(t[i]) end
      lines[#lines + 1] = table.concat(t, " ")
    end
    function window(render)
      return gpui.api.open_window({ width = 300, height = 200,
        render = render or function() return gpui.ui.div() end })
    end
"##;

impl Test {
    fn new() -> Self {
        let cx = TestAppContext::single();
        let rt = Runtime::new(None).unwrap();
        take_reported();
        rt.lua().load(PRELUDE).exec().unwrap();
        Self { cx, rt }
    }

    /// Runs Lua code and everything it started that doesn't wait for the user.
    fn run(&self, src: &str) {
        self.cx
            .update(|cx| self.rt.exec_lua(src, cx))
            .unwrap_or_else(|e| panic!("{e}"));
        self.settle();
    }

    fn settle(&self) {
        self.cx.run_until_parked();
        assert_eq!(take_reported(), Vec::<String>::new());
    }

    /// The lines logged since the last call.
    fn lines(&self) -> Vec<String> {
        let chunk = "local l = lines; lines = {}; return l";
        self.rt.lua().load(chunk).eval().unwrap()
    }

    fn pick(&self, paths: Option<&[&Path]>) {
        self.cx.simulate_path_prompt_response(|_| {
            paths.map(|paths| paths.iter().map(|p| p.to_path_buf()).collect())
        });
        self.settle();
    }

    fn press(&self, button: &str) {
        self.cx.simulate_prompt_answer(button);
        self.settle();
    }

    /// The error that `src` raises.
    fn raises(&self, src: &str) -> String {
        let chunk = self.rt.lua().load(src).set_name("=user.lua");
        chunk.exec().unwrap_err().to_string()
    }
}

#[test]
fn clipboard_reads_what_was_written_in_order() {
    let t = Test::new();
    t.run(
        r#"
        gpui.clipboard.read(function(err, text) log("empty", err, text) end)
        gpui.clipboard.write("one")
        gpui.clipboard.read(function(err, text) log("cb", err, text) end)
        gpui.clipboard.write("two")
        gpui.async.run(function()
          log("co", gpui.clipboard.read())
          gpui.clipboard.write(3)
          log("co", gpui.clipboard.read())
        end)
        "#,
    );
    assert_eq!(
        t.lines(),
        [
            "empty nil nil",
            "cb nil one",
            "co two nil nil",
            "co 3 nil nil"
        ]
    );

    // Another app copies something: never a remembered text.
    let other = ClipboardItem::new_string("other".into());
    t.cx.write_to_clipboard(other);
    t.run("gpui.async.run(function() log((gpui.clipboard.read())) end)");
    assert_eq!(t.lines(), ["other"]);
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[test]
fn clipboard_text_is_bytes_from_outside() {
    let t = Test::new();
    t.run(r#"gpui.clipboard.write("a\255b\0c")"#);
    let item = t.cx.read_from_clipboard().unwrap();
    assert_eq!(item.text().unwrap(), "a\u{FFFD}b\0c");

    // An empty text is a text.
    t.run("gpui.clipboard.write('')");
    t.run("gpui.clipboard.read(function(_, text) log(#text) end)");
    assert_eq!(t.lines(), ["0"]);

    // Files copied in a file manager.
    let paths = ExternalPaths(["/a b", "/c"].map(PathBuf::from).into_iter().collect());
    let mut entries = vec![ClipboardEntry::ExternalPaths(paths)];
    t.cx.write_to_clipboard(ClipboardItem {
        entries: entries.clone(),
    });
    let read = "gpui.clipboard.read(function(_, text) log(text) end)";
    t.run(read);
    assert_eq!(t.lines(), ["/a b\n/c"]);
    entries.push(ClipboardItem::new_string("their text".into()).entries()[0].clone());
    t.cx.write_to_clipboard(ClipboardItem { entries });
    t.run(read);
    assert_eq!(t.lines(), ["their text"]);
}

#[test]
fn clipboard_images_keep_their_bytes() {
    let t = Test::new();
    t.run(
        r#"
        gpui.clipboard.write_image({ format = "png", data = "\137PNG\0\255" })
        gpui.clipboard.read(function(err, text) log(err, text) end)
        gpui.async.run(function()
          local image = gpui.clipboard.read_image()
          log(image.format, image.data == "\137PNG\0\255")
          gpui.clipboard.write("text")
          log(gpui.clipboard.read_image())
        end)
        "#,
    );
    assert_eq!(t.lines(), ["nil nil", "png true", "nil nil nil"]);
    let image = Image::from_bytes(ImageFormat::Jpeg, vec![1, 2]);
    t.cx.write_to_clipboard(ClipboardItem::new_image(&image));
    t.run("gpui.clipboard.read_image(function(_, i) log(i.format, #i.data) end)");
    assert_eq!(t.lines(), ["jpg 2"]);
}

#[test]
fn open_dialog_returns_paths_or_nothing() {
    let t = Test::new();
    t.run("gpui.dialog.open(function(err, paths) log('cb', err, paths) end)");
    assert!(t.lines().is_empty());
    t.cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        assert!(options.prompt.is_none());
        Some(vec!["/tmp/a b".into()])
    });
    t.settle();
    assert_eq!(t.lines(), ["cb nil {/tmp/a b}"]);

    t.run(
        r#"gpui.async.run(function()
          log("co", gpui.dialog.open({ files = false, directories = true, multiple = true, prompt = "Add" }))
        end)"#,
    );
    t.cx.simulate_path_prompt_response(|options| {
        assert!(!options.files && options.directories && options.multiple);
        assert_eq!(options.prompt.as_ref().unwrap().as_ref(), "Add");
        Some(vec!["/x".into(), "/y".into()])
    });
    t.settle();
    assert_eq!(t.lines(), ["co {/x,/y} nil nil"]);

    // Cancelled: neither a result nor an error.
    t.run("gpui.dialog.open({}, function(err, paths) log('cb', err, paths) end)");
    t.pick(None);
    t.run("gpui.async.run(function() log('co', gpui.dialog.open()) end)");
    t.pick(None);
    assert_eq!(t.lines(), ["cb nil nil", "co nil nil nil"]);
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[cfg(unix)]
#[test]
fn dialog_paths_keep_their_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let bad = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff\xfe"));
    let t = Test::new();
    t.run("gpui.dialog.open(function(_, p) log(p[1] == '/tmp/\\255\\254') end)");
    t.pick(Some(&[bad]));
    t.run(
        "gpui.dialog.save({ dir = '/tmp/\\255' }, function(_, p) log(p == '/tmp/\\255\\254') end)",
    );
    t.cx.simulate_new_path_selection(|dir| {
        assert_eq!(dir.as_os_str().as_bytes(), b"/tmp/\xff");
        Some(bad.into())
    });
    t.settle();
    assert_eq!(t.lines(), ["true", "true"]);
}

#[test]
fn save_dialog_returns_a_path_or_nothing() {
    let t = Test::new();
    t.run("gpui.dialog.save(function(err, path) log('cb', err, path) end)");
    t.cx.simulate_new_path_selection(|dir| {
        assert_eq!(dir, Path::new(""), "the system chooses");
        Some("/tmp/new.txt".into())
    });
    t.settle();
    // A relative directory starts at the working directory.
    t.run(
        "gpui.async.run(function()
           log('co', gpui.dialog.save({ dir = 'sub', name = 'a.txt' }))
         end)",
    );
    t.cx.simulate_new_path_selection(|dir| {
        assert_eq!(dir, std::env::current_dir().unwrap().join("sub"));
        None
    });
    t.settle();
    assert_eq!(t.lines(), ["cb nil /tmp/new.txt", "co nil nil nil"]);
}

#[test]
fn failed_dialogs_are_not_cancelled_ones() {
    use futures::channel::oneshot;
    // The test platform can't fail, so this is what a dialog awaits.
    let (tx, rx) = oneshot::channel::<Result<Option<()>, String>>();
    tx.send(Err("no portal".into())).unwrap();
    let failed = futures::executor::block_on(crate::dialog::picked(rx));
    assert_eq!(failed.unwrap_err().message, "no portal");
    let (tx, rx) = oneshot::channel::<Result<Option<()>, String>>();
    drop(tx);
    let gone = futures::executor::block_on(crate::dialog::picked(rx));
    assert!(gone.unwrap_err().message.contains("went away"));

    // Without a window, a message box can't be shown.
    let t = Test::new();
    t.run(
        "gpui.dialog.message('hi', function(...) log('cb', ...) end)
         gpui.async.run(function() log('co', gpui.dialog.message('hi', { win = 7 })) end)",
    );
    assert_eq!(
        t.lines(),
        [
            "cb ENOWINDOW: no Lua window is active: pass opts.win nil nil",
            "co nil ENOWINDOW: window 7 is closed nil"
        ]
    );
}

#[test]
fn message_returns_the_button() {
    let t = Test::new();
    // Right after open_window: it waits until the window is there.
    t.run(
        r#"
        window()
        gpui.dialog.message("Delete?", { detail = "For good.", level = "warning",
          buttons = { "Delete", "Cancel" } }, function(...) log("cb", ...) end)
        "#,
    );
    t.cx.executor()
        .advance_clock(std::time::Duration::from_millis(20));
    t.settle();
    let shown = ("Delete?".to_string(), "For good.".to_string());
    assert_eq!(t.cx.pending_prompt(), Some(shown));
    t.press("Delete");
    t.run("gpui.async.run(function() log('co', gpui.dialog.message('Hi', { win = 1 })) end)");
    t.press("OK");
    t.run("gpui.dialog.message('Hi', { buttons = { 'A', 'B' }, cancel = 2 }, log)");
    t.press("B");
    assert_eq!(t.lines(), ["cb nil 1 Delete", "co 1 nil OK", "nil 2 B"]);
}

#[test]
fn message_is_dismissed_with_its_window() {
    let t = Test::new();
    t.run("window() window()");
    t.run("gpui.dialog.message('Hi', { win = 1 }, function(...) log(...) end)");
    let windows = t.cx.windows();
    for window in windows {
        assert!(t.lines().is_empty());
        let id = window
            .update(&mut t.cx.clone(), |_, window, _| {
                window.remove_window();
                window.window_handle()
            })
            .unwrap();
        t.settle();
        if t.rt.shared.borrow().window_id(id) == Some(1) {
            assert_eq!(t.lines(), ["nil nil nil"]);
        }
    }
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[test]
fn a_component_that_is_gone_is_not_called() {
    let t = Test::new();
    t.run(
        r#"
        shown = true
        C = gpui.component({
          mount = function(self)
            self:async(function() log("open", gpui.dialog.open()) end)
            self:async(function() log("message", gpui.dialog.message("Hi", { win = self.win })) end)
            gpui.dialog.save(self:wrap(function(...) log("save", ...) end))
            self:async(function() log("read", (gpui.clipboard.read())) end)
          end,
          render = function() return gpui.ui.div() end,
        })
        gpui.clipboard.write("text")
        window(function() return gpui.ui.div({}, { shown and C() }) end)
        "#,
    );
    assert_eq!(t.lines(), ["read text"]);
    t.run("shown = false; gpui.api.notify(1)");
    t.pick(Some(&[Path::new("/a")]));
    t.press("OK");
    t.cx.simulate_new_path_selection(|_| Some("/b".into()));
    t.settle();
    assert!(t.lines().is_empty());
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[test]
fn quitting_with_open_dialogs_is_harmless() {
    let t = Test::new();
    t.run(
        "window()
         gpui.dialog.open(function() log('open') end)
         gpui.dialog.save(function() log('save') end)",
    );
    t.run("gpui.dialog.message('Hi', function() log('message') end)");
    assert_eq!(task_count(t.rt.lua()), 3);
    t.cx.quit();
    assert_eq!(task_count(t.rt.lua()), 0);
    // The system answers anyway.
    t.cx.simulate_path_prompt_response(|_| Some(vec!["/a".into()]));
    t.cx.simulate_new_path_selection(|_| None);
    t.cx.simulate_prompt_answer("OK");
    t.settle();
    assert!(t.lines().is_empty());
}

#[test]
fn reloading_with_an_open_dialog_is_harmless() {
    let dir = TempDir::new("desktop-reload");
    let source = |version: u32| {
        format!(
            "gpui.g.version = {version}
             gpui.api.open_window({{ render = function() return 'v{version}' end }})
             gpui.api.create_user_command('Ask', function()
               gpui.async.run(function()
                 local paths = gpui.dialog.open()
                 gpui.g.picked = paths[1] .. ' v{version}'
               end)
             end)"
        )
    };
    let init = dir.write("init.lua", &source(1));
    let cx = TestAppContext::single();
    take_reported();
    let rt = cx.update(|cx| Host::new().init(&init).attach(cx)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| rt.run_command("Ask", "", cx)).unwrap();
    std::fs::write(&init, source(2)).unwrap();
    cx.update(|cx| rt.reload_target(Target::Changed(vec![init]), cx));
    cx.run_until_parked();
    // The code that asked gets the answer, as with any async work.
    cx.simulate_path_prompt_response(|_| Some(vec!["/a".into()]));
    cx.run_until_parked();
    let state: (u32, String) = rt
        .lua()
        .load("return gpui.g.version, gpui.g.picked")
        .eval()
        .unwrap();
    assert_eq!(state, (2, "/a v1".into()));
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn open_url_takes_only_urls() {
    let t = Test::new();
    for (url, opened) in [
        ("https://example.com/a?b=c#d", "https://example.com/a?b=c#d"),
        ("mailto:me@example.com", "mailto:me@example.com"),
        (
            "http://x/a b/\u{e9}\"$(id)",
            "http://x/a%20b/%C3%A9%22$(id)",
        ),
    ] {
        t.rt.lua().globals().set("url", url).unwrap();
        t.run("gpui.api.open_url(url)");
        assert_eq!(t.cx.opened_url().as_deref(), Some(opened));
    }
    for (url, expected) in [
        ("example.com", "open_url: not a URL"),
        ("", "not a URL"),
        ("https:", "not a URL"),
        ("/bin/ls", "not a URL"),
        ("-a Calculator", "not a URL"),
        ("C:/windows/x.exe", "not a URL"),
        ("FILE:///bin/ls", "gpui.api.open_path"),
        ("http://x/\\n", "control character"),
    ] {
        let error = t.raises(&format!("gpui.api.open_url(\"{url}\")"));
        assert!(error.contains(expected), "{url}: {error}");
        assert!(error.contains("user.lua:1:"), "{url}: {error}");
    }
}

#[test]
fn paths_are_opened_and_revealed_if_they_exist() {
    let dir = TempDir::new("desktop-open");
    let file = dir.write("-a file:x", "");
    let t = Test::new();
    let globals = t.rt.lua().globals();
    globals.set("file", file.to_str().unwrap()).unwrap();
    t.run("log(gpui.api.open_path(file)) log(gpui.api.reveal_path(file))");
    assert_eq!(t.lines(), ["true nil", "true nil"]);
    assert_eq!(t.cx.opened_path(), Some(file.clone()));
    assert_eq!(REVEALED.with(|r| r.take()), [file]);
    // Relative paths become absolute.
    t.run("gpui.api.open_path('Cargo.toml')");
    let absolute = std::env::current_dir().unwrap().join("Cargo.toml");
    assert_eq!(t.cx.opened_path(), Some(absolute));

    t.run("log(gpui.api.open_path('/no/such')) log(gpui.api.reveal_path('/no/such'))");
    let error = "nil ENOENT: No such file or directory: /no/such";
    assert_eq!(t.lines(), [error, error]);
    assert_eq!(REVEALED.with(|r| r.take()), [] as [PathBuf; 0]);
}

#[test]
fn wrong_arguments_point_at_the_users_line() {
    let t = Test::new();
    for (call, expected) in [
        ("gpui.clipboard.read()", "inside gpui.async.run"),
        ("gpui.clipboard.read({})", "unexpected argument (table)"),
        ("gpui.clipboard.write()", "text must be a string, got nil"),
        (
            "gpui.clipboard.write_image({ format = 'exe', data = '' })",
            "unknown format 'exe' (one of png, jpg,",
        ),
        (
            "gpui.clipboard.write_image({ format = 'png' })",
            "opts.data are required",
        ),
        ("gpui.dialog.open()", "gpui.dialog.open: pass a callback"),
        ("gpui.dialog.open('x', print)", "opts must be a table"),
        (
            "gpui.dialog.open({ multi = true }, print)",
            "unknown option 'multi'",
        ),
        (
            "gpui.dialog.open({ multiple = 1 }, print)",
            "opts.multiple must be a boolean",
        ),
        (
            "gpui.dialog.open({ files = false }, print)",
            "can't both be false",
        ),
        (
            "gpui.dialog.save({ name = 'a/b' }, print)",
            "opts.name must be a file name",
        ),
        (
            "gpui.dialog.save({ dir = 1 }, print)",
            "opts.dir must be a string",
        ),
        ("gpui.dialog.message(print)", "text must be a string"),
        (
            "gpui.dialog.message('x', { level = 'bad' }, print)",
            "opts.level must be \"info\"",
        ),
        (
            "gpui.dialog.message('x', { buttons = {} }, print)",
            "at least one button",
        ),
        (
            "gpui.dialog.message('x', { cancel = 2 }, print)",
            "opts.cancel is 2, but there are 1 buttons",
        ),
        (
            "gpui.dialog.message('x', { win = 'a' }, print)",
            "opts.win must be a window handle",
        ),
        ("gpui.api.open_url(1)", "url must be a string"),
        ("gpui.api.open_path()", "path must be a string"),
    ] {
        let error = t.raises(call);
        assert!(error.contains(expected), "{call}: {error}");
        assert!(error.contains("user.lua:1:"), "{call}: {error}");
    }
    assert!(!t.cx.did_prompt_for_paths() && !t.cx.did_prompt_for_new_path());
}

#[test]
fn files_example_copies_and_reveals_the_selected_path() {
    let dir = TempDir::new("desktop-files");
    let file = dir.write("a b.txt", "x");
    let init = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/files/init.lua");
    let cx = TestAppContext::single();
    cx.executor().allow_parking();
    let host = Host::new().init(init).args([dir.path().to_str().unwrap()]);
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    for command in ["CopyPath", "Reveal", "OpenWith"] {
        cx.update(|cx| rt.run_command(command, "", cx)).unwrap();
        cx.run_until_parked();
    }
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), file.to_str());
    assert_eq!(cx.opened_path().as_ref(), Some(&file));
    assert_eq!(REVEALED.with(|r| r.take()), [file]);
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn dialogs_example_works() {
    let dir = TempDir::new("desktop-example");
    let (file, copy) = (dir.write("a.txt", "x"), dir.path().join("b.txt"));
    let t = Test::new();
    t.cx.executor().allow_parking();
    // `click(label)` calls the handler of a button in the last frame.
    t.run(
        "local div, buttons = gpui.ui.div, {}
         gpui.ui.div = function(opts, children)
           if opts.on_click then buttons[children[1]] = opts.on_click end
           return div(opts, children)
         end
         gpui.ui.text = function(text) status = text return text end
         function click(label) buttons[label]() end",
    );
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/dialogs.lua");
    t.cx.update(|cx| t.rt.exec_file(&example, cx)).unwrap();
    t.settle();
    let status = || t.rt.lua().globals().get::<String>("status").unwrap();

    t.run("click('Pick a file…')");
    t.pick(None);
    assert_eq!(status(), "Cancelled");
    t.run("click('Pick a file…')");
    t.pick(Some(&[&file]));
    assert_eq!(status(), format!("Picked {}", file.display()));
    t.run("click('Save a copy…')");
    t.cx.simulate_new_path_selection(|start| {
        assert_eq!(start, dir.path());
        Some(copy.clone())
    });
    t.settle();
    assert_eq!(status(), format!("Saved {}", copy.display()));
    assert_eq!(std::fs::read(&copy).unwrap(), b"x");
    t.run("click('Copy its path') click('Read the clipboard')");
    assert!(status().ends_with("a.txt"), "{}", status());
    t.run("click('Reveal in Finder') click('Open gpui.rs')");
    assert_eq!(REVEALED.with(|r| r.take()), [file]);
    assert_eq!(t.cx.opened_url().as_deref(), Some("https://gpui.rs"));
    t.run("click('Forget it…')");
    t.press("Forget");
    assert_eq!(status(), "Forgotten");
}
