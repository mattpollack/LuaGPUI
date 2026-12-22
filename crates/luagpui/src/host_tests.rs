//! Embedding API tests: host modules and functions, runtime path, plugin
//! load order, user commands, and host callbacks reaching `App` (headless).

use std::path::{Path, PathBuf};

use gpui::{Global, TestAppContext};
use mlua::{Lua, Table};

use crate::{Host, Runtime, with_app};

/// A fresh temporary directory, removed on drop.
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "luagpui-host-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    pub(crate) fn write(&self, rel: &str, src: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, src).unwrap();
        path
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn eval<T: mlua::FromLuaMulti>(rt: &Runtime, src: &str) -> T {
    rt.lua().load(src).eval().unwrap()
}

fn exec_err(rt: &Runtime, src: &str) -> String {
    rt.lua().load(src).exec().unwrap_err().to_string()
}

#[test]
fn host_module_is_requirable_and_callable() {
    let rt = Host::new()
        .module("myapp", |lua: &Lua| {
            let m = lua.create_table()?;
            m.set("version", lua.create_function(|_, ()| Ok("1.2.3"))?)?;
            m.set(
                "add",
                lua.create_function(|_, (a, b): (i64, i64)| Ok(a + b))?,
            )?;
            Ok(m)
        })
        .build()
        .unwrap();
    let (version, sum): (String, i64) = eval(
        &rt,
        "local m = require('myapp'); return m.version(), m.add(2, 3)",
    );
    assert_eq!((version.as_str(), sum), ("1.2.3", 5));
}

#[test]
fn host_function_lands_in_gpui_api_with_located_errors() {
    let rt = Host::new()
        .function("double", |_, n: i64| {
            if n < 0 {
                return Err(mlua::Error::RuntimeError("negative".into()));
            }
            Ok(n * 2)
        })
        .build()
        .unwrap();
    assert_eq!(eval::<i64>(&rt, "return gpui.api.double(21)"), 42);
    let err = rt
        .lua()
        .load("\ngpui.api.double(-1)")
        .set_name("@p.lua")
        .exec()
        .unwrap_err()
        .to_string();
    assert!(err.contains("p.lua:2: negative"), "{err}");
}

#[test]
fn host_function_cannot_shadow_builtin_api() {
    let err = Host::new()
        .function("quit", |_, ()| Ok(()))
        .build()
        .err()
        .expect("shadowing gpui.api.quit must fail");
    assert!(err.to_string().contains("already exists"), "{err}");
}

#[test]
fn require_searches_every_runtime_path_in_order() {
    let a = TempDir::new("rtp-a");
    let b = TempDir::new("rtp-b");
    a.write("lua/shared.lua", "return 'from a'");
    b.write("lua/shared.lua", "return 'from b'");
    b.write("lua/only_b.lua", "return 'only b'");
    b.write("lua/pkg/init.lua", "return 'pkg init'");
    b.write("lua/pkg/sub.lua", "return 'pkg.sub'");
    let rt = Host::new()
        .runtime_path(a.path())
        .runtime_path(b.path())
        .build()
        .unwrap();
    let got: (String, String, String, String) = eval(
        &rt,
        "return require('shared'), require('only_b'), require('pkg'), require('pkg.sub')",
    );
    assert_eq!(
        got,
        (
            "from a".into(),
            "only b".into(),
            "pkg init".into(),
            "pkg.sub".into()
        )
    );
    let paths: Vec<String> = eval(&rt, "return gpui.api.list_runtime_paths()");
    assert_eq!(
        paths,
        [a.path(), b.path()].map(|p| p.to_string_lossy().into_owned())
    );
    let err = exec_err(&rt, "require('nope')");
    assert!(err.contains("lua/nope.lua"), "{err}");
}

#[test]
fn host_module_shadows_runtime_path_module() {
    let a = TempDir::new("shadow");
    a.write("lua/myapp.lua", "return { who = 'lua' }");
    let rt = Host::new()
        .runtime_path(a.path())
        .module("myapp", |lua| {
            let m = lua.create_table()?;
            m.set("who", "host")?;
            Ok(m)
        })
        .build()
        .unwrap();
    assert_eq!(eval::<String>(&rt, "return require('myapp').who"), "host");
}

#[test]
fn plugins_load_after_init_in_runtime_path_then_name_order() {
    let app = TempDir::new("order-app");
    let extra = TempDir::new("order-extra");
    let init = app.write("init.lua", "order = { 'init' }");
    app.write("plugin/b.lua", "table.insert(order, 'app/b')");
    app.write("plugin/a.lua", "table.insert(order, 'app/a')");
    app.write("plugin/notes.txt", "not lua");
    extra.write("plugin/10_z.lua", "table.insert(order, 'extra/10_z')");
    extra.write("plugin/02_y.lua", "table.insert(order, 'extra/02_y')");
    extra.write(
        "plugin/05_broken.lua",
        "table.insert(order, 'extra/05_broken') error('plugin failed')",
    );

    let cx = TestAppContext::single();
    let rt = cx.update(|cx| {
        Host::new()
            .init(&init)
            .runtime_path(extra.path())
            .attach(cx)
            .unwrap()
    });
    let order: Vec<String> = eval(&rt, "return order");
    assert_eq!(
        order,
        [
            "init",
            "app/a",
            "app/b",
            "extra/02_y",
            "extra/05_broken",
            "extra/10_z"
        ],
        "init.lua, then each runtime path's plugin/*.lua alphabetically; \
         a failing plugin doesn't stop the others"
    );
    // init.lua's directory is the first runtime path entry.
    assert_eq!(rt.runtime_paths()[0], app.path());
}

#[test]
fn init_error_is_returned_by_attach() {
    let app = TempDir::new("init-err");
    let init = app.write("init.lua", "error('bad init')");
    app.write("plugin/p.lua", "plugin_ran = true");
    let cx = TestAppContext::single();
    let err = cx.update(|cx| Host::new().init(&init).attach(cx).err().unwrap());
    assert!(err.to_string().contains("bad init"), "{err}");
}

#[test]
fn user_commands_from_lua() {
    let rt = Runtime::new(None).unwrap();
    let got: (String, String, i64, String) = eval(
        &rt,
        r#"
        gpui.api.create_user_command("Greet", function(ev)
          last = ev
          return "hi " .. ev.args
        end, { desc = "Say hello" })
        local ret = gpui.api.exec_command("Greet", { "big", "world" })
        local cmds = gpui.api.get_commands()
        return ret, last.args, #last.fargs, cmds.Greet.desc
        "#,
    );
    assert_eq!(
        got,
        (
            "hi big world".into(),
            "big world".into(),
            2,
            "Say hello".into()
        )
    );
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.exec_command('Greet', 'x')"),
        "hi x"
    );

    assert!(exec_err(&rt, "gpui.api.exec_command('Nope')").contains("unknown command 'Nope'"));
    assert!(exec_err(&rt, "gpui.api.create_user_command('lower', print)").contains("invalid name"));
    assert!(
        exec_err(
            &rt,
            "gpui.api.create_user_command('X', print, { nargs = 1 })"
        )
        .contains("unknown option 'nargs'")
    );
    assert!(
        exec_err(
            &rt,
            "gpui.api.create_user_command('Greet', print, { force = false })"
        )
        .contains("already exists")
    );
    rt.lua()
        .load("gpui.api.del_user_command('Greet')")
        .exec()
        .unwrap();
    assert!(rt.commands().is_empty());
}

#[test]
fn user_commands_from_rust() {
    let cx = TestAppContext::single();
    let rt = Runtime::new(None).unwrap();
    rt.lua()
        .load(
            r#"
            gpui.api.create_user_command("Open", function(ev)
              -- a command defined inside a command must not deadlock the table
              gpui.api.create_user_command("Inner", function() return 1 end)
              gpui.api.open_window({ title = ev.args, render = function() return ev.args end })
              return #ev.fargs
            end, { desc = "Open a window" })
            "#,
        )
        .exec()
        .unwrap();
    assert_eq!(
        rt.commands(),
        [crate::CommandInfo {
            name: "Open".into(),
            desc: "Open a window".into()
        }]
    );
    let n = cx.update(|cx| rt.run_command("Open", "a b c", cx)).unwrap();
    assert_eq!(n.as_i64(), Some(3));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "run_command flushed open_window");
    assert_eq!(rt.commands().len(), 2);

    let err = cx
        .update(|cx| rt.run_command("Missing", "", cx))
        .unwrap_err();
    assert!(err.to_string().contains("unknown command"), "{err}");
}

#[derive(Default)]
struct Notes(Vec<String>);
impl Global for Notes {}

#[test]
fn host_callbacks_reach_app_through_the_queue() {
    let cx = TestAppContext::single();
    cx.update(|cx| cx.set_global(Notes::default()));
    let rt = Host::new()
        .module("myapp", |lua| {
            let m: Table = lua.create_table()?;
            m.set(
                "notify",
                lua.create_function(|lua, msg: String| {
                    with_app(lua, move |cx| cx.global_mut::<Notes>().0.push(msg))
                })?,
            )?;
            Ok(m)
        })
        .build()
        .unwrap();
    rt.lua()
        .load(
            r#"
            require("myapp").notify("from chunk")
            gpui.api.create_user_command("Note", function(ev) require("myapp").notify(ev.args) end)
            "#,
        )
        .exec()
        .unwrap();
    let notes = |cx: &TestAppContext| cx.update(|cx| cx.global::<Notes>().0.clone());
    assert!(notes(&cx).is_empty(), "queued, not run inside the Lua call");
    cx.update(|cx| rt.flush(cx));
    assert_eq!(notes(&cx), ["from chunk"]);

    cx.update(|cx| rt.run_command("Note", "from rust", cx))
        .unwrap();
    assert_eq!(notes(&cx), ["from chunk", "from rust"]);

    cx.update(|cx| rt.exec_lua("require('myapp').notify('exec_lua')", cx))
        .unwrap();
    assert_eq!(notes(&cx), ["from chunk", "from rust", "exec_lua"]);
}

#[test]
fn with_app_callback_can_call_back_into_lua() {
    let cx = TestAppContext::single();
    let rt = Host::new()
        .function("later", |lua, f: mlua::Function| {
            let rt = Runtime::from_lua(lua).expect("LuaGPUI state");
            with_app(lua, move |cx| {
                // Lua queued from here is drained by the same flush.
                rt.call_reporting("later", &f, ());
                let _ = cx;
            })
        })
        .build()
        .unwrap();
    cx.update(|cx| {
        rt.exec_lua(
            "gpui.api.later(function() gpui.api.open_window({ render = function() return 'x' end }) end)",
            cx,
        )
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
}

#[test]
fn host_args_become_arg_and_gpui_argv() {
    let rt = Host::new()
        .init("some/script.lua")
        .args(["/tmp", "two words"])
        .build()
        .unwrap();
    let (a0, a1, a2, n, v1, v2): (String, String, String, i64, String, String) = eval(
        &rt,
        "return arg[0], arg[1], arg[2], #arg, gpui.argv[1], gpui.argv[2]",
    );
    assert_eq!(a0, "some/script.lua");
    assert_eq!((a1.as_str(), a2.as_str(), n), ("/tmp", "two words", 2));
    assert_eq!((v1.as_str(), v2.as_str()), ("/tmp", "two words"));
    // Without args: empty, and no arg[0] when there is no script.
    let rt = Host::new().build().unwrap();
    let (n, a0): (i64, Option<String>) = eval(&rt, "return #arg, arg[0]");
    assert_eq!((n, a0), (0, None));
}
