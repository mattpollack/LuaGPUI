//! Embedding LuaGPUI in a Rust gpui application.
//!
//! A [`Host`] describes the Lua side of an app: its `init.lua`, its runtime
//! path, and the Rust modules and functions it exposes to Lua. It then runs
//! either as the whole app ([`Host::run`], what the `luagpui` binary does) or
//! inside a gpui app the host already runs ([`Host::attach`]).
//!
//! ```no_run
//! use luagpui::Host;
//!
//! Host::new()
//!     .runtime_path("runtime")
//!     .module("myapp", |lua| {
//!         let m = lua.create_table()?;
//!         m.set("version", lua.create_function(|_, ()| Ok("1.0"))?)?;
//!         m.set(
//!             "notify",
//!             lua.create_function(|lua, msg: String| {
//!                 // Host functions reach the App through the command queue.
//!                 luagpui::with_app(lua, move |_cx| println!("{msg}"))
//!             })?,
//!         )?;
//!         Ok(m)
//!     })
//!     .run();
//! ```

use std::path::{Path, PathBuf};

use gpui::{App, IntoElement, Window};
use mlua::{FromLuaMulti, IntoLuaMulti, Lua, Table};

use crate::api::{located, push};
use crate::element::rt_err;
use crate::host_element::ElementOptions;
use crate::runtime::{Command, Runtime, report_error};

type Setup = Box<dyn FnOnce(&Lua, &Table) -> mlua::Result<()>>;

/// Builder for an embedded LuaGPUI runtime. See the [module docs](self).
#[derive(Default)]
pub struct Host {
    init: Option<PathBuf>,
    runtime_paths: Vec<PathBuf>,
    setup: Vec<Setup>,
    watch: bool,
    args: Vec<String>,
    image_cache_bytes: Option<u64>,
}

impl Host {
    pub fn new() -> Self {
        Self::default()
    }

    /// The app's `init.lua`. It runs first at startup, and its directory
    /// becomes the first runtime path entry (like Neovim's config directory),
    /// so its `lua/` modules are `require`-able and its `plugin/*.lua` load.
    pub fn init(mut self, path: impl Into<PathBuf>) -> Self {
        self.init = Some(path.into());
        self
    }

    /// Appends a directory to the runtime path. Its `lua/` directory is
    /// searched by `require`, and its `plugin/*.lua` files are sourced at
    /// startup, in the order the directories were added.
    pub fn runtime_path(mut self, dir: impl Into<PathBuf>) -> Self {
        self.runtime_paths.push(dir.into());
        self
    }

    /// Registers a Rust module that Lua loads with `require(name)`. `build`
    /// runs once, when the runtime is built, and returns the module table.
    /// A host module shadows a Lua module of the same name.
    pub fn module<F>(mut self, name: impl Into<String>, build: F) -> Self
    where
        F: FnOnce(&Lua) -> mlua::Result<Table> + 'static,
    {
        let name = name.into();
        self.setup.push(Box::new(move |lua, _api| {
            let module =
                build(lua).map_err(|e| rt_err(format!("building host module '{name}': {e}")))?;
            let loaded: Table = lua.globals().get::<Table>("package")?.get("loaded")?;
            loaded.set(name, module)
        }));
        self
    }

    /// Registers a Rust function as `gpui.api.<name>`. Its errors point at
    /// the calling Lua line, like the built-in API's. Registering a name that
    /// `gpui.api` already has is an error when the runtime is built.
    ///
    /// To reach the gpui `App`, call [`with_app`] from `f`.
    pub fn function<F, A, R>(mut self, name: impl Into<String>, f: F) -> Self
    where
        F: Fn(&Lua, A) -> mlua::Result<R> + 'static,
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let name = name.into();
        self.setup.push(Box::new(move |lua, api| {
            if api.contains_key(name.as_str())? {
                return Err(rt_err(format!(
                    "host function '{name}': gpui.api.{name} already exists"
                )));
            }
            let func =
                lua.create_function(move |lua, args: A| f(lua, args).map_err(|e| located(lua, e)))?;
            api.set(name, func)
        }));
        self
    }

    /// Registers an element of the host as `gpui.ui.<name>(opts)`. For Lua it is an
    /// element like the others, with `id`, `style`, handlers, `popup` and so on. A
    /// name that `gpui.ui` already has is an error when the runtime is built.
    ///
    /// `parse` runs when Lua makes the element. It takes the options that the element
    /// has on top of those from `opts`; any that are left are unknown, and an error
    /// at the Lua line, as is what `parse` returns. It returns the function that
    /// gpui calls for each frame with the element, which returns what is inside:
    /// any gpui element. An error of that function is drawn in place of it, and goes
    /// to stderr once.
    ///
    /// To keep state, use `window.use_keyed_state`. It lasts until Lua leaves the
    /// element out (so give elements that move an `id`), and changing it draws the
    /// element again without calling Lua.
    ///
    /// ```no_run
    /// use luagpui::Host;
    /// use luagpui::gpui::{ParentElement, Styled, div, relative, rgb};
    ///
    /// // gpui.ui.gauge({ value = 0.4, style = { w = "200px", h = "8px" } })
    /// Host::new().element("gauge", |opts| {
    ///     let value: f32 = opts.take("value")?;
    ///     let color: Option<u32> = opts.take("color")?;
    ///     Ok(move |_window: &mut _, _cx: &mut _| {
    ///         let bar = div().h_full().w(relative(value.clamp(0., 1.)));
    ///         Ok(div().size_full().child(bar.bg(rgb(color.unwrap_or(0x89b4fa)))))
    ///     })
    /// });
    /// ```
    ///
    /// [`crate::element`] makes the same for a [`module`](Self::module). For a picture
    /// that the host draws itself, see [`crate::LivePicture`].
    pub fn element<P, B, E>(mut self, name: impl Into<String>, parse: P) -> Self
    where
        P: Fn(&mut ElementOptions) -> mlua::Result<B> + 'static,
        B: Fn(&mut Window, &mut App) -> gpui::Result<E> + 'static,
        E: IntoElement,
    {
        let name = name.into();
        self.setup.push(Box::new(move |lua, _api| {
            let ui: Table = lua.globals().get::<Table>("gpui")?.get("ui")?;
            if ui.contains_key(name.as_str())? {
                return Err(rt_err(format!(
                    "host element '{name}': gpui.ui.{name} already exists"
                )));
            }
            let constructor = crate::host_element::element(lua, &name, parse)?;
            ui.set(name, constructor)
        }));
        self
    }

    /// The script's command-line arguments. They become Lua's standard global
    /// `arg` (`arg[0]` is the [`init`](Self::init) path as given, `arg[1..n]`
    /// the arguments, as in `lua script.lua a b`) and the list `gpui.argv`.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Whether to watch the runtime path and hot-reload Lua files when they
    /// change (off by default). For development. See [`crate::reload`].
    pub fn watch(mut self, watch: bool) -> Self {
        self.watch = watch;
        self
    }

    /// Limits the decoded pictures `gpui.ui.img` keeps in memory, in bytes
    /// (width × height × 4). The default is 256 MB. Lua can change it with
    /// `gpui.api.set_image_cache`. See [`crate::image`].
    pub fn image_cache_bytes(mut self, bytes: u64) -> Self {
        self.image_cache_bytes = Some(bytes);
        self
    }

    /// Creates the Lua state with the `gpui` global, the runtime path and the
    /// host's modules and functions. Runs no Lua files: see
    /// [`attach`](Self::attach) for that.
    pub fn build(self) -> mlua::Result<Runtime> {
        let rt = Runtime::new(None)?;
        if let Some(bytes) = self.image_cache_bytes {
            rt.shared.borrow_mut().images.set_max_bytes(bytes);
        }
        let mut paths = Vec::new();
        if let Some(dir) = self.init_path().as_deref().and_then(Path::parent) {
            paths.push(dir.to_path_buf());
        }
        // img/svg resolve relative paths against the script root: the
        // init.lua directory, else the first runtime path.
        paths.extend(self.runtime_paths.iter().map(|p| canonical(p)));
        rt.lua
            .set_app_data(crate::api::ScriptRoot(paths.first().cloned()));
        crate::plugin::set_runtime_paths(&rt.lua, paths);
        crate::reload::install_command(&rt.lua)?;
        let lua = &rt.lua;
        let arg = lua.create_sequence_from(self.args.iter().map(String::as_str))?;
        if let Some(init) = &self.init {
            arg.set(0, init.display().to_string())?;
        }
        lua.globals().set("arg", arg)?;
        let gpui: Table = lua.globals().get("gpui")?;
        gpui.set(
            "argv",
            lua.create_sequence_from(self.args.iter().map(String::as_str))?,
        )?;
        let api: Table = rt.lua.globals().get::<Table>("gpui")?.get("api")?;
        for setup in self.setup {
            setup(&rt.lua, &api)?;
        }
        Ok(rt)
    }

    /// Builds the runtime inside a running gpui app and starts it the way
    /// Neovim starts: `init.lua` first (an error there is returned), then
    /// every `plugin/*.lua` of the runtime path (an error there is reported
    /// to stderr and the next plugin still loads). Then runs what they queued,
    /// such as opening windows.
    ///
    /// The host keeps control of the app's lifetime: nothing quits when the
    /// last Lua window closes.
    ///
    /// The app's HTTP client stays what it is: see
    /// [`Runtime::http_client`] for pictures from the web.
    pub fn attach(self, cx: &mut App) -> mlua::Result<Runtime> {
        self.start(cx, false)
    }

    /// `own`: the app is LuaGPUI's, not a host's.
    fn start(self, cx: &mut App, own: bool) -> mlua::Result<Runtime> {
        let init = self.init_path();
        let watch = self.watch;
        let rt = self.build()?;
        rt.read_system(cx);
        if own {
            cx.set_http_client(rt.http_client());
        }
        if let Some(init) = init
            && let Err(e) = rt.source(&init)
        {
            rt.flush(cx);
            return Err(e);
        }
        rt.load_plugins(cx);
        if watch {
            rt.watch(cx);
        }
        Ok(rt)
    }

    /// Runs LuaGPUI as the whole app: starts gpui, [`attach`](Self::attach)es,
    /// and returns when the app quits. The app quits when its last window
    /// closes, on `gpui.api.quit()`, or right after startup if nothing opened
    /// a window. An error while starting up exits the process with status 1.
    /// Unless Lua sets menus, the app gets the default ones (see README.md).
    pub fn run(self) {
        gpui_platform::application().run(move |cx| {
            let what = self
                .init
                .as_ref()
                .map_or("startup".to_string(), |p| p.display().to_string());
            let rt = match self.start(cx, true) {
                Ok(rt) => rt,
                Err(e) => {
                    report_error(&what, &e);
                    std::process::exit(1);
                }
            };
            if rt.shared.borrow().windows_requested() == 0 {
                cx.quit();
                return;
            }
            crate::menu::install_default(&rt, cx);
            cx.on_window_closed(move |cx, _| {
                // A window on its way counts: a handler may replace the last one.
                if cx.windows().is_empty() && !rt.shared.borrow().opens_window() {
                    cx.quit();
                }
            })
            .detach();
        });
    }

    fn init_path(&self) -> Option<PathBuf> {
        self.init.as_deref().map(canonical)
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Queues `f` to run with the gpui `App` once control returns to gpui (right
/// after the current Lua chunk, callback or command finishes). This is how
/// host functions reach the app: Lua code never borrows `App` itself.
///
/// Fails only if `lua` is not a LuaGPUI state.
pub fn with_app(lua: &Lua, f: impl FnOnce(&mut App) + 'static) -> mlua::Result<()> {
    if lua.app_data_ref::<crate::runtime::SharedRef>().is_none() {
        return Err(rt_err("with_app: not a LuaGPUI Lua state".into()));
    }
    push(lua, Command::App(Box::new(f)));
    Ok(())
}

impl Runtime {
    /// The [`Runtime`] owning `lua`, e.g. from inside a host function that
    /// wants to call back into Lua from a [`with_app`] callback.
    pub fn from_lua(lua: &Lua) -> Option<Runtime> {
        let shared = lua.app_data_ref::<crate::runtime::SharedRef>()?.clone();
        Some(Runtime {
            lua: lua.clone(),
            shared,
        })
    }
}
