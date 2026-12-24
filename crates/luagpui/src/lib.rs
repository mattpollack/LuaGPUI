//! LuaGPUI: build gpui applications in Lua.
//!
//! The Lua side sees a Neovim-style `gpui` global (see [`api`]); the Rust side
//! is a [`Runtime`] owning the single Lua state, plus [`view::LuaView`], the
//! gpui view that renders a Lua window. To embed LuaGPUI in a Rust app, and
//! expose Rust functions to Lua, start from [`Host`].

pub mod api;
pub mod async_api;
pub mod autocmd;
mod cached;
mod channel;
mod clipboard;
pub mod command;
pub mod component;
mod dialog;
pub mod element;
mod events;
mod focus;
pub mod fs;
mod fs_path;
mod history;
pub mod host;
pub mod host_element;
mod http;
mod http_client;
mod image;
pub mod input;
mod json;
pub mod keymap;
pub mod list;
mod menu;
mod open;
mod overlay;
pub mod picture;
pub mod plugin;
mod popup;
pub mod reload;
pub mod runtime;
pub mod store;
pub mod style;
mod surround;
pub mod system;
mod text;
mod text_layout;
pub mod theme;
pub mod timer;
pub mod view;
pub mod watch;
mod widgets;
mod window;
mod ws;
mod ws_client;
mod yielding;

#[cfg(test)]
mod async_tests;
#[cfg(test)]
mod cached_tests;
#[cfg(test)]
mod component_tests;
#[cfg(test)]
mod desktop_tests;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod example_tests;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod fs_tests;
#[cfg(test)]
mod host_element_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod overlay_tests;
#[cfg(test)]
mod panes_tests;
#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod popup_tests;
#[cfg(test)]
mod reload_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod style_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod theme_tests;
#[cfg(test)]
mod types_tests;
#[cfg(test)]
mod view_tests;
#[cfg(test)]
mod widget_tests;
#[cfg(test)]
mod widgets_tests;
#[cfg(test)]
mod window_tests;

use std::path::PathBuf;

pub use channel::{Sender, channel};
pub use command::CommandInfo;
pub use host::{Host, with_app};
pub use host_element::{Callback, ElementOptions, element};
pub use keymap::{KeymapInfo, KeymapRhs};
pub use picture::{LivePicture, PictureError, PictureSize, PictureStats, PixelFormat};
pub use runtime::{Runtime, report_error};
// Re-exported so hosts use exactly the versions LuaGPUI is built against.
pub use gpui;
pub use mlua;

/// Runs a LuaGPUI app from `script` (its `init.lua`): the same as
/// `Host::new().init(script).run()`. See [`Host::run`].
pub fn run(script: PathBuf) {
    Host::new().init(script).run();
}
#[cfg(test)]
mod ws_tests;
