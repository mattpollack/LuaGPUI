//! `gpui.fs` tests: every operation in its three forms (callback, coroutine,
//! `_sync`), error tables, the path helpers and watching. Files live in a
//! temporary directory, which Lua sees as the global `dir`.

use std::ops::Deref;
use std::time::{Duration, Instant};

use gpui::TestAppContext;

use crate::async_api::task_count;
use crate::host_tests::TempDir;
use crate::runtime::{Runtime, take_reported};

struct Test {
    cx: TestAppContext,
    rt: Runtime,
    dir: TempDir,
}

impl Deref for Test {
    type Target = TestAppContext;
    fn deref(&self) -> &TestAppContext {
        &self.cx
    }
}

impl Test {
    fn new() -> Self {
        let dir = TempDir::new("fs");
        let cx = TestAppContext::single();
        let rt = Runtime::new(None).unwrap();
        take_reported();
        let globals = rt.lua().globals();
        globals.set("dir", dir.path().to_str().unwrap()).unwrap();
        rt.lua()
            .load("fs = gpui.fs; function at(...) return fs.joinpath(dir, ...) end")
            .exec()
            .unwrap();
        Self { cx, rt, dir }
    }

    /// Runs Lua code (its asserts are the test) and everything it started.
    fn run(&self, src: &str) {
        self.cx
            .update(|cx| self.rt.exec_lua(src, cx))
            .unwrap_or_else(|e| panic!("{e}"));
        self.cx.run_until_parked();
        assert_eq!(take_reported(), Vec::<String>::new());
    }

    fn eval<T: mlua::FromLua>(&self, expr: &str) -> T {
        let chunk = self.rt.lua().load(format!("return {expr}"));
        chunk.eval().unwrap()
    }

    /// The error that `src` raises.
    fn raises(&self, src: &str) -> String {
        let chunk = self.rt.lua().load(src).set_name("=user.lua");
        chunk.exec().unwrap_err().to_string()
    }
}

#[cfg(unix)]
#[test]
fn readdir_lists_types_and_links() {
    let t = Test::new();
    let dir = t.dir.path();
    std::fs::write(dir.join("b.txt"), "hello").unwrap();
    std::fs::write(dir.join(".hidden"), "").unwrap();
    std::fs::create_dir(dir.join("a")).unwrap();
    std::os::unix::fs::symlink("a", dir.join("to-dir")).unwrap();
    std::os::unix::fs::symlink("missing", dir.join("broken")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(dir.join("sock")).unwrap();
    t.run(
        r#"
        local function types(opts)
          local out = {}
          for i, e in ipairs(assert(fs.readdir_sync(dir, opts))) do
            out[i] = e.name .. "=" .. e.type .. (e.is_symlink and "@" or "")
          end
          return table.concat(out, " ")
        end
        all = types()
        visible = types({ hidden = false })
        followed = types({ hidden = false, follow = true })

        for _, e in ipairs(fs.readdir_sync(dir)) do
          if e.name == "b.txt" then
            assert(e.size == 5)
            assert(math.abs(e.mtime - os.time()) < 60)
          end
        end
        assert(#fs.readdir_sync(at("a")) == 0)
        "#,
    );
    assert_eq!(
        t.eval::<String>("all"),
        ".hidden=file a=directory b.txt=file broken=link@ sock=socket to-dir=link@"
    );
    assert_eq!(
        t.eval::<String>("visible"),
        "a=directory b.txt=file broken=link@ sock=socket to-dir=link@"
    );
    assert_eq!(
        t.eval::<String>("followed"),
        "a=directory b.txt=file broken=link@ sock=socket to-dir=directory@"
    );
}

#[test]
fn readdir_of_10k_entries_is_fast() {
    let t = Test::new();
    for i in 0..10_000 {
        std::fs::File::create(t.dir.path().join(format!("file-{i:05}"))).unwrap();
    }
    let started = Instant::now();
    t.run("fs.readdir(dir, function(err, list) assert(not err); entries = list end)");
    let elapsed = started.elapsed();
    println!("10,000 entries: {elapsed:?}");
    assert_eq!(t.eval::<usize>("#entries"), 10_000);
    assert_eq!(t.eval::<String>("entries[10000].name"), "file-09999");
    // Typically well under 100 ms; the margin is for busy machines.
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
}

#[cfg(unix)]
#[test]
fn stat_describes_files_and_links() {
    use std::os::unix::fs::PermissionsExt;
    let t = Test::new();
    let dir = t.dir.path();
    let file = dir.join("script");
    std::fs::write(&file, "12345678").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(1_500))
        .unwrap();
    std::os::unix::fs::symlink("script", dir.join("link")).unwrap();
    std::os::unix::fs::symlink("missing", dir.join("broken")).unwrap();
    t.run(
        r#"
        local s = assert(fs.stat_sync(at("script")))
        assert(s.type == "file" and s.size == 8 and s.mtime == 1.5)
        assert(s.mode == tonumber("750", 8))
        assert(s.is_symlink == false and s.link_target == nil)
        assert(fs.stat_sync(dir).type == "directory")

        local link = fs.stat_sync(at("link"))
        assert(link.type == "file" and link.size == 8)
        assert(link.is_symlink and link.link_target == "script")
        local itself = fs.stat_sync(at("link"), { follow = false })
        assert(itself.type == "link" and itself.link_target == "script")

        local broken = fs.stat_sync(at("broken"))
        assert(broken.type == "link" and broken.link_target == "missing")
        "#,
    );
}

#[test]
fn read_and_write_bytes() {
    let t = Test::new();
    t.run(
        r#"
        local data = "a\0b\r\n\255"
        assert(fs.write_sync(at("f"), data) == true)
        local function read(max)
          local got, err, truncated = fs.read_sync(at("f"), max and { max_bytes = max })
          assert(err == nil)
          return got, truncated
        end
        local function check(max, expected, expected_truncated)
          local got, truncated = read(max)
          assert(got == expected and truncated == expected_truncated, tostring(max))
        end
        check(nil, data, false)
        check(#data + 1, data, false)
        check(#data, data, false)
        check(#data - 1, data:sub(1, -2), true)
        check(0, "", true)
        check(math.huge, data, false)

        assert(fs.write_sync(at("f"), "short"))   -- replaces what was there
        assert(read() == "short")
        "#,
    );
}

#[cfg(unix)]
#[test]
fn mkdir_and_remove() {
    let t = Test::new();
    let dir = t.dir.path();
    std::fs::create_dir(dir.join("kept")).unwrap();
    std::fs::write(dir.join("kept/file"), "").unwrap();
    std::os::unix::fs::symlink("kept", dir.join("link")).unwrap();
    t.run(
        r#"
        local function code(result, err)
          assert(result == nil)
          return err.code
        end
        assert(code(fs.mkdir_sync(at("a/b/c"))) == "ENOENT")
        assert(fs.mkdir_sync(at("a/b/c"), { parents = true }) == true)
        assert(fs.mkdir_sync(at("a/b/c"), { parents = true }) == true)
        assert(code(fs.mkdir_sync(at("a"))) == "EEXIST")

        assert(code(fs.remove_sync(at("a"))) == "ENOTEMPTY")
        assert(fs.remove_sync(at("a/b/c")) == true)     -- an empty directory
        assert(fs.remove_sync(at("a"), { recursive = true }) == true)
        assert(code(fs.remove_sync(at("a"))) == "ENOENT")

        -- A link goes, not what it points to, even with a slash at the end.
        assert(fs.remove_sync(at("link") .. "/", { recursive = true }) == true)
        assert(code(fs.stat_sync(at("link"))) == "ENOENT")
        assert(fs.remove_sync(at("kept/file")) == true)
        "#,
    );
    assert!(dir.join("kept").is_dir());
}

#[test]
fn failures_are_tables_and_never_raised() {
    let t = Test::new();
    t.run(
        r#"
        local missing = at("missing")
        for _, name in ipairs({ "readdir", "stat", "read", "remove" }) do
          local result, err = fs[name .. "_sync"](missing)
          assert(result == nil, name)
          assert(err.code == "ENOENT" and err.path == missing, name)
          assert(err.message == "No such file or directory", err.message)
          assert(tostring(err) == "ENOENT: No such file or directory: " .. missing)
        end
        assert(fs.write_sync(at("f"), ""))
        assert(select(2, fs.readdir_sync(at("f"))).code == "ENOTDIR")
        assert(select(2, fs.read_sync(dir)).code == "EISDIR")
        assert(select(2, fs.write_sync(at("no/f"), "")).code == "ENOENT")
        assert(select(2, fs.stat_sync("nul\0byte")).code == "EINVAL")
        assert(select(2, fs.stat_sync(at(("x"):rep(1000)))).code == "ENAMETOOLONG")

        fs.stat(missing, function(err, result) seen, value = err, result end)
        "#,
    );
    assert_eq!(t.eval::<String>("seen.code"), "ENOENT");
    assert!(t.eval::<bool>("value == nil"));
}

#[test]
fn callbacks_run_later_on_the_main_thread() {
    let t = Test::new();
    t.run(
        r#"
        main, order = coroutine.running(), {}
        gpui.api.open_window({ width = 100, height = 100, render = function()
          renders = (renders or 0) + 1
          return "x"
        end })
        "#,
    );
    let main = std::thread::current().id();
    let on_main =
        t.rt.lua()
            .create_function(move |_, ()| Ok(std::thread::current().id() == main));
    t.rt.lua()
        .globals()
        .set("on_main", on_main.unwrap())
        .unwrap();
    let renders: i64 = t.eval("renders");
    t.run(
        r#"
        fs.write(at("f"), "hello", function(err, ok)
          assert(on_main() and coroutine.running() == main)
          assert(err == nil and ok == true)
          order[#order + 1] = "write"
          fs.read(at("f"), { max_bytes = 4 }, function(err, data, truncated)
            assert(err == nil and data == "hell" and truncated == true)
            order[#order + 1] = "read"
          end)
        end)
        order[#order + 1] = "started"
        "#,
    );
    assert_eq!(
        t.eval::<String>("table.concat(order, ' ')"),
        "started write read"
    );
    assert!(t.eval::<i64>("renders") > renders, "windows re-render");
    assert_eq!(task_count(t.rt.lua()), 0);

    t.cx.update(|cx| {
        let src = "fs.stat(dir, function() error('in callback') end)";
        t.rt.exec_lua(src, cx)
    })
    .unwrap();
    t.run_until_parked();
    let reported = take_reported();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains("in callback"), "{reported:?}");
}

#[test]
fn without_a_callback_a_coroutine_yields() {
    let t = Test::new();
    t.run(
        r#"
        gpui.async.run(function()
          assert(fs.mkdir(at("d/e"), { parents = true }))
          assert(fs.write(at("d/e/f"), "12345"))
          local data, err, truncated = fs.read(at("d/e/f"), { max_bytes = 3 })
          assert(data == "123" and err == nil and truncated == true)
          assert(fs.stat(at("d/e/f")).size == 5)
          assert(fs.readdir(at("d/e"))[1].name == "f")
          assert(fs.remove(at("d"), { recursive = true }))
          local result, err = fs.stat(at("d"))
          assert(result == nil and err.code == "ENOENT")
          done = true
        end)
        assert(not done)   -- it yielded
        "#,
    );
    assert!(t.eval::<bool>("done"));
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[test]
fn a_component_can_wrap_the_callback() {
    let t = Test::new();
    t.run(
        r#"
        local Size = gpui.component({
          name = "Size",
          mount = function(self)
            fs.stat(dir, self:wrap(function(err, stat) self.type = stat.type end))
          end,
          render = function(self) shown = self.type or "none"; return shown end,
        })
        gpui.api.open_window({ width = 100, height = 100, render = function() return Size({}) end })
        "#,
    );
    assert_eq!(t.eval::<String>("shown"), "directory");
}

#[test]
fn wrong_arguments_raise_at_the_caller() {
    let t = Test::new();
    for (src, expected) in [
        ("fs.stat(dir)", "pass a callback"),
        (
            "fs.stat(nil, print)",
            "gpui.fs.stat: path must be a string, got nil",
        ),
        (
            "fs.readdir(dir, 1, print)",
            "opts must be a table, got integer",
        ),
        (
            "fs.readdir(dir, { hiden = true }, print)",
            "unknown option 'hiden'",
        ),
        (
            "fs.readdir_sync(dir, { hidden = 1 })",
            "opts.hidden must be a boolean",
        ),
        (
            "fs.read_sync(dir, { max_bytes = -1 })",
            "opts.max_bytes must be a non-negative number",
        ),
        ("fs.write_sync(dir)", "data must be a string, got nil"),
        ("fs.stat_sync(dir, print)", "takes no callback"),
        ("fs.basename()", "gpui.fs.basename: path must be a string"),
        ("fs.root(dir)", "markers must be a string or a list"),
        ("fs.watch(dir)", "a callback is required"),
    ] {
        let e = t.raises(&format!("\n{src}"));
        assert!(e.contains(expected), "{src}: {e}");
        assert!(e.contains("user.lua:2: "), "{src}: {e}");
    }
}

#[test]
fn path_helpers() {
    let t = Test::new();
    let home = std::env::var("HOME").unwrap();
    let cwd = std::env::current_dir().unwrap();
    let (home, cwd) = (home.trim_end_matches('/'), cwd.to_str().unwrap());
    let cases = [
        ("joinpath('a', 'b', 'c')", "a/b/c"),
        ("joinpath('/', 'a/', '/b')", "/a/b"),
        ("joinpath('', 'a', '', 'b')", "a/b"),
        ("joinpath('a', '')", "a"),
        ("joinpath()", ""),
        ("dirname('/a/b')", "/a"),
        ("dirname('/a/b//')", "/a"),
        ("dirname('/a')", "/"),
        ("dirname('/')", "/"),
        ("dirname('a')", "."),
        ("dirname('')", "."),
        ("basename('/a/b.txt')", "b.txt"),
        ("basename('/a/b/')", "b"),
        ("basename('a')", "a"),
        ("basename('/')", ""),
        ("basename('')", ""),
        ("normalize('/a//b/./c/../d/')", "/a/b/d"),
        ("normalize('/../..')", "/"),
        ("normalize('a/..')", "."),
        ("normalize('')", "."),
        ("normalize('../../a/../b')", "../../b"),
        ("normalize('~')", home),
        ("normalize('~/x/..')", home),
        ("normalize('a/~')", "a/~"),
        ("normalize('~someone/a')", "~someone/a"),
        ("normalize('/\\255/../\\255a')", "/\u{fffd}a"),
        ("abspath('/a/../b')", "/b"),
        ("abspath('.')", cwd),
        ("abspath('~')", home),
        ("abspath('../x', '/a/b')", "/a/x"),
        ("abspath('/x', '/a/b')", "/x"),
    ];
    for (src, expected) in cases {
        let got: mlua::LuaString = t.eval(&format!("fs.{src}"));
        assert_eq!(got.to_string_lossy(), expected, "{src}");
    }
    for (path, expected) in [
        ("/a/b/c", "/a/b /a /"),
        ("/a/b/", "/a /"),
        ("/", ""),
        ("a/b", "a ."),
        (".", ""),
        ("../a", ".."),
    ] {
        let got: String = t.eval(&format!("table.concat(fs.parents('{path}'), ' ')"));
        assert_eq!(got, expected, "{path}");
    }
}

#[test]
fn root_finds_the_nearest_marker() {
    let t = Test::new();
    t.run(
        r#"
        assert(fs.mkdir_sync(at("p/.git"), { parents = true }))
        assert(fs.mkdir_sync(at("p/sub/src"), { parents = true }))
        assert(fs.write_sync(at("p/sub/init.lua"), ""))
        assert(fs.write_sync(at("p/sub/src/main.lua"), ""))
        local file = at("p/sub/src/main.lua")
        assert(fs.root(file, ".git") == at("p"))
        assert(fs.root(file, { ".git", "init.lua" }) == at("p/sub"))
        assert(fs.root(at("p"), ".git") == at("p"))           -- the directory itself
        assert(fs.root(at("p/no/such"), ".git") == at("p"))   -- need not exist
        assert(fs.root(file, "no-such-marker-anywhere") == nil)
        assert(fs.root(file, {}) == nil)
        "#,
    );
}

#[cfg(unix)]
#[test]
fn watch_reports_changes_until_closed() {
    let t = Test::new();
    // Changes are reported under the path that was given, not the real one.
    let real = t.dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink("real", t.dir.path().join("link")).unwrap();
    t.run(
        r#"
        seen, calls = {}, 0
        watcher = assert(fs.watch(at("link"), function(paths)
          calls = calls + 1
          for _, path in ipairs(paths) do seen[path] = true end
        end))
        local handle, err = fs.watch(at("missing"), print)
        assert(handle == nil and err.code == "ENOENT")
        "#,
    );
    assert_eq!(task_count(t.rt.lua()), 1);
    // The events come from the system, in real time.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !t.eval::<bool>("seen[at('link/new')] == true") {
        assert!(Instant::now() < deadline, "no event");
        std::fs::write(real.join("new"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        t.executor().advance_clock(Duration::from_millis(100));
        t.run_until_parked();
    }
    t.run("watcher:close(); watcher:close(); calls = 0");
    assert_eq!(task_count(t.rt.lua()), 0);
    std::fs::write(real.join("later"), "x").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    t.executor().advance_clock(Duration::from_secs(1));
    t.run_until_parked();
    assert_eq!(t.eval::<i64>("calls"), 0);

    // Closed before it was even started.
    t.run("fs.watch(dir, print):close()");
    assert_eq!(task_count(t.rt.lua()), 0);
    assert!(take_reported().is_empty());
}
