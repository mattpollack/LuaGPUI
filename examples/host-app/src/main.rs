//! A Rust gpui app that embeds LuaGPUI.
//!
//! The host owns the gpui app. It exposes a Rust module to Lua
//! (`require("myapp")`: `version()` and `notify(msg)`), puts `runtime/` on
//! the runtime path so `runtime/plugin/*.lua` load at startup, and calls a
//! command one of those plugins registered.
//!
//! ```sh
//! cargo run -p host-app
//! ```

use std::path::PathBuf;

use luagpui::gpui::{App, Global};
use luagpui::mlua::{Lua, Table};
use luagpui::{Host, report_error, with_app};

/// Host state that Lua changes only through `with_app` callbacks.
#[derive(Default)]
struct Notifications(Vec<String>);

impl Global for Notifications {}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.set_global(Notifications::default());

        let runtime_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/runtime"));
        let rt = match Host::new()
            .runtime_path(runtime_dir)
            .module("myapp", myapp_module)
            .attach(cx)
        {
            Ok(rt) => rt,
            Err(e) => {
                report_error("starting LuaGPUI", &e);
                std::process::exit(1);
            }
        };

        for command in rt.commands() {
            println!(
                "host-app: plugin command :{} ({})",
                command.name, command.desc
            );
        }
        // The host calls into a plugin.
        if let Err(e) = rt.run_command("Hello", "host", cx) {
            report_error("running :Hello", &e);
        }

        // This host chooses to quit with its last window. That is its call:
        // attach() never quits the app.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                let count = cx.global::<Notifications>().0.len();
                println!("host-app: {count} notification(s), bye");
                cx.quit();
            }
        })
        .detach();
    });
}

/// `require("myapp")`.
fn myapp_module(lua: &Lua) -> luagpui::mlua::Result<Table> {
    let m = lua.create_table()?;
    m.set(
        "version",
        lua.create_function(|_, ()| Ok(env!("CARGO_PKG_VERSION")))?,
    )?;
    m.set(
        "notify",
        lua.create_function(|lua, msg: String| {
            // Lua never borrows the App: queue a callback that gets it once
            // the Lua call has returned.
            with_app(lua, move |cx| {
                println!("host-app: notify: {msg}");
                cx.global_mut::<Notifications>().0.push(msg);
            })
        })?,
    )?;
    Ok(m)
}
