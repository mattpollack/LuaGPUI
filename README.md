# LuaGPUI

Build fast, GPU-accelerated desktop UIs in Lua. LuaGPUI binds
[gpui](https://gpui.rs), the UI framework behind the Zed editor, to Lua
(LuaJIT, through [mlua](https://github.com/mlua-rs/mlua)). The Lua API is
modelled on Neovim's: one preloaded global, `gpui`, plays the role `vim` plays
in Neovim.

> Status: early spike. You can open windows, build `div` trees with styles and
> text, and handle clicks. See `KANBAN.md` for the roadmap.

```lua
-- examples/counter.lua (shortened)
local count = 0

gpui.api.open_window({
  title = "Counter", width = 360, height = 240,
  render = function(win)
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 4, size = "full",
                justify_center = true, items_center = true,
                bg = 0x1e1e2e, text_color = 0xcdd6f4 },
    }, {
      "Count: " .. count,
      gpui.ui.div({
        style = { px = 4, py = 2, rounded_md = true, bg = 0x89b4fa, cursor_pointer = true },
        on_click = function(ev) count = count + 1 end,  -- the window re-renders after handlers
      }, { "+1" }),
    })
  end,
})
```

## Prerequisites

- macOS (Apple Silicon is what's tested so far) with Xcode installed. Linux and
  Windows are supported by gpui but not tried yet.
- Rust stable (1.88+; developed on 1.100) via [rustup](https://rustup.rs). If
  `cargo` isn't found, run `. "$HOME/.cargo/env"`.
- No system Lua: LuaJIT is compiled from source (mlua's `vendored` feature).
- No Metal Toolchain download: gpui's shaders are compiled at runtime
  (`gpui_platform`'s `runtime_shaders` feature).

## Build and run

```sh
cargo build --workspace                            # the first build takes a few minutes
cargo run -p luagpui-cli -- examples/hello.lua
cargo run -p luagpui-cli -- examples/counter.lua
(cd examples/app && cargo run -p luagpui-cli)      # no argument: runs ./init.lua
cargo run -p host-app                              # a Rust app embedding LuaGPUI (see Embedding)
cargo test --workspace
```

The binary is `target/debug/luagpui`:

```
luagpui [file.lua]     run file.lua, or ./init.lua when no file is given
```

The directory containing the script is the app's *root* and the first entry of
the runtime path. Like Neovim's config directory, `<root>/lua/widgets.lua` is
`require("widgets")`, and every `<root>/plugin/*.lua` is sourced after the
script (see [Runtime path and plugins](#runtime-path-and-plugins)).

The app quits when its last window closes, when it calls `gpui.api.quit()`, or
straight away if the script and its plugins open no window.

## Lua API

| Lua | What it does |
| --- | --- |
| `gpui.api.open_window(opts) -> win` | Opens a window. `opts`: `render` (required), `title`, `width`, `height`. Returns an integer window handle. The window opens once the current chunk or callback returns. |
| `gpui.api.notify(win)` | Re-renders a window. |
| `gpui.api.quit()` | Quits the app. |
| `gpui.ui.div(opts?, children?) -> element` | Builds a `div`. `opts`: `style`, `on_click`, `id`. `children`: a list of elements and strings, or a single one. `false`/`nil` entries are skipped, so `cond and gpui.ui.div(...)` works. |
| `gpui.api.list_runtime_paths() -> { dir, ... }` | The runtime path, in search order. |
| `gpui.api.create_user_command(name, fn, opts?)` | Registers a command. `name` starts with an uppercase letter. `fn(ev)` gets `{ name, args, fargs }`: `args` is the argument string and `fargs` is the same split on whitespace. `opts`: `desc`, and `force` (default `true`; `false` makes redefining an error). |
| `gpui.api.exec_command(name, args?) -> any` | Runs a command and returns what its function returns. `args` is a string or a list of strings. An unknown command is an error. |
| `gpui.api.del_user_command(name)` | Removes a command. |
| `gpui.api.get_commands() -> { [name] = { name, desc } }` | The registered commands. |
| `gpui.schedule(fn)` | Runs `fn` on the next turn of the main loop. |
| `gpui.defer_fn(fn, ms)` | Runs `fn` after `ms` milliseconds. |

`gpui` is also returned by `require("gpui")`.

**Rendering.** `render(win)` is called on every gpui render of the window. It
returns the element tree (an element or a string). The window re-renders on its
own after any of its event handlers runs. Code outside a handler that changes
state, such as a timer, calls `gpui.api.notify(win)`.

**Events.** `on_click(ev)` receives `{ x, y, click_count }`.

**Styles.** Every style key is named after a gpui `Styled` method, so gpui's
documentation applies:

- Flags call a method that takes no argument: `flex = true` calls `.flex()`.
  Examples: `flex_col`, `justify_center`, `items_center`, `size_full`,
  `rounded_md`, `shadow_lg`, `text_xl`, `cursor_pointer`.
- Lengths call a method that takes a length. The keys are `w h size min_w min_h
  max_w max_h m mx my mt mb ml mr p px py pt pb pl pr gap gap_x gap_y rounded
  text_size`. A number uses gpui's spacing scale, so `p = 4` is the same as
  `.p_4()` (1rem). A string carries a unit: `"12px"`, `"1.5rem"`, `"50%"`,
  `"full"`, `"auto"`.
- Colors: `bg`, `text_color` and `border_color` take `0xRRGGBB`, `"#RRGGBB"` or
  `"#RRGGBBAA"`.

An unknown key or a wrong value raises a Lua error at the line that built the
element.

**Commands.** User commands are how plugins offer actions to the host and to
each other, as in Neovim:

```lua
gpui.api.create_user_command("Hello", function(ev)
  print("Hello, " .. (ev.fargs[1] or "world"))
end, { desc = "Say hello" })

gpui.api.exec_command("Hello", "Lua")   -- from Lua; Rust uses runtime.run_command
```

**Errors.** Lua errors are printed to stderr with their message and traceback.
An error in the main script exits with status 1. An error in `render` is shown
in the window, and the app keeps running.

## Runtime path and plugins

The runtime path is an ordered list of directories, like Neovim's
`runtimepath`. It holds the app's root (the directory of `init.lua`) first,
then every directory the Rust host added with `Host::runtime_path`, in order.
`gpui.api.list_runtime_paths()` returns it.

- `require("a.b")` searches `<dir>/lua/a/b.lua` and `<dir>/lua/a/b/init.lua`
  in each runtime path directory in order, before `package.path`. The first
  match wins.
- At startup, `init.lua` runs first. Then every `<dir>/plugin/*.lua` is
  sourced: runtime path order first, then alphabetical by file name within a
  directory. An error in a plugin is printed to stderr and the next plugin
  still loads. An error in `init.lua` stops startup.

```
myapp/
  init.lua
  lua/myapp/util.lua      require("myapp.util")
  plugin/10_panel.lua     sourced after init.lua, before 20_tools.lua
  plugin/20_tools.lua
```

## Embedding

A Rust gpui application can embed LuaGPUI, give Lua its own functions, and load
Lua plugins that add windows and commands. `examples/host-app` is a complete
example (`cargo run -p host-app`). It is built from a `luagpui::Host`:

```rust
use luagpui::{Host, with_app};
use luagpui::mlua::{Lua, Table};

let host = Host::new()
    .init("app/init.lua")              // optional; its directory is the first runtime path entry
    .runtime_path("plugins")           // more directories: plugins/lua/, plugins/plugin/*.lua
    .module("myapp", |lua: &Lua| {     // require("myapp")
        let m = lua.create_table()?;
        m.set("version", lua.create_function(|_, ()| Ok("1.0"))?)?;
        m.set("notify", lua.create_function(|lua, msg: String| {
            // Host code that needs the App goes through the command queue.
            with_app(lua, move |cx| { /* cx: &mut gpui::App */ })
        })?)?;
        Ok(m)
    })
    .function("open_file", |lua, path: String| Ok(()));   // gpui.api.open_file(path)
```

Then use it one of two ways:

- **As the whole app.** `host.run()` starts gpui, runs `init.lua` and the
  plugins, and quits when the last window closes. The `luagpui` binary is
  `Host::new().init(script).run()`.
- **Inside a gpui app you already run.** `host.attach(cx)` builds the runtime
  in your `App`, runs `init.lua` and the plugins, and returns a
  `luagpui::Runtime`. Your app keeps control of its lifetime: nothing quits
  when Lua windows close.

```rust
gpui_platform::application().run(|cx| {
    let rt = host.attach(cx).expect("Lua startup failed");
    // Each call returns mlua::Result; luagpui::report_error prints an error.
    let _ = rt.run_command("Hello", "from Rust", cx);    // a command a plugin registered
    let _ = rt.exec_file(Path::new("extra.lua"), cx);    // run more Lua
    let _ = rt.exec_lua("gpui.api.exec_command('Hello')", cx);
    let commands = rt.commands();                        // name + desc, e.g. for a palette
});
```

The `Host` methods:

| Rust | What it does |
| --- | --- |
| `.init(path)` | The app's `init.lua`. It runs first, and its directory is the first runtime path entry. |
| `.runtime_path(dir)` | Appends a directory to the runtime path. |
| `.module(name, \|lua\| -> Result<Table>)` | A Rust module for `require(name)`. It is built once, and it shadows a Lua module of the same name. |
| `.function(name, \|lua, args\| -> Result<R>)` | A Rust function at `gpui.api.<name>`. Its errors point at the calling Lua line. A name `gpui.api` already has is an error. |
| `.build()` | Creates the `Runtime` without running any Lua file. |
| `.attach(cx)` | `build()`, then `init.lua`, then the plugins, then runs what they queued. An `init.lua` error is returned. |
| `.run()` | Starts gpui and `attach`es: LuaGPUI as the whole app. |

**Reaching the App.** Lua never borrows gpui's `App`. A host function that
needs it calls `luagpui::with_app(lua, |cx| ...)`. That queues the closure,
and it runs with `&mut App` as soon as control returns to gpui, right after the
current Lua chunk, handler or command. Inside the closure, the host can update
its own entities and globals, and it can call back into Lua through a
`Runtime::from_lua(lua)` captured beforehand. What that Lua queues runs in the
same flush.

`luagpui` re-exports `gpui` and `mlua`, so a host uses exactly the versions
LuaGPUI is built with.

## Layout

```
crates/luagpui/       the bindings library (gpui + mlua)
crates/luagpui-cli/   the `luagpui` binary
examples/             Lua examples (hello.lua, counter.lua, app/ = init.lua + lua/)
examples/host-app/    a Rust gpui app embedding LuaGPUI, with runtime/plugin/ and runtime/lua/
```
