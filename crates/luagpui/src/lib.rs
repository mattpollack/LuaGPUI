//! LuaGPUI: build gpui applications in Lua.
//!
//! The Lua side sees a Neovim-style `gpui` global (see [`api`]); the Rust side
//! is a [`Runtime`] owning the single Lua state, plus [`view::LuaView`], the
//! gpui view that renders a Lua window.

pub mod api;
pub mod element;
pub mod runtime;
pub mod style;
pub mod view;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;

use std::path::{Path, PathBuf};

pub use runtime::{Runtime, report_error};

/// Runs a LuaGPUI app: starts gpui, runs `script` on its main thread, and
/// returns when the app quits (the last window closed, or `gpui.api.quit()`).
///
/// `package.path` gets `<dir of script>/lua/?.lua;<dir>/lua/?/init.lua`, so
/// modules next to an `init.lua` are `require`-able the way they are in Neovim.
/// A script that opens no window exits once it has run.
pub fn run(script: PathBuf) {
    gpui_platform::application().run(move |cx| {
        let script = script.canonicalize().unwrap_or(script);
        let root = script.parent().map(Path::to_path_buf);
        let rt = match Runtime::new(root.as_deref()) {
            Ok(rt) => rt,
            Err(e) => {
                report_error("initialising the Lua runtime", &e);
                std::process::exit(1);
            }
        };
        if let Err(e) = rt.exec_file(&script) {
            report_error(&script.display().to_string(), &e);
            std::process::exit(1);
        }
        let opened_window = rt.shared.borrow().windows_requested() > 0;
        rt.flush(cx);
        if !opened_window {
            cx.quit();
            return;
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}
