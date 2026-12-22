# LuaGPUI

Build fast, GPU-accelerated desktop UIs in Lua. LuaGPUI binds
[gpui](https://gpui.rs), the UI framework behind the Zed editor, to Lua
(LuaJIT, through [mlua](https://github.com/mlua-rs/mlua)). The Lua API is
modelled on Neovim's: one preloaded global, `gpui`, plays the role `vim` plays
in Neovim.

> Status: early. You can open windows, build `div`, `text`, `img` and `svg`
> trees with most of gpui's styles (including hover/active styles), and handle
> clicks. See `KANBAN.md` for the roadmap.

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
cargo run -p luagpui-cli -- examples/styles.lua     # gallery of style keys and elements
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
| `gpui.ui.div(opts?, children?) -> element` | Builds a `div`. `opts`: `style`, `on_click`, `id`. `children`: a list of elements and strings, or a single one. `false`/`nil` entries are skipped, so `cond and gpui.ui.div(...)` works. A plain string child is text. |
| `gpui.ui.text(content, opts?) -> element` | Styled text. `content` is a string or a list of *runs* (see below). `opts`: `style`, `on_click`, `id`. |
| `gpui.ui.img(opts) -> element` | An image. `opts`: `src` (required: a file path, or a URL containing `://`), `object_fit` (`"contain"` by default, `"cover"`, `"fill"`, `"scale_down"`, `"none"`), `grayscale`, `style`, `on_click`, `id`. |
| `gpui.ui.svg(opts) -> element` | An SVG icon, drawn in the element's `text_color`. `opts`: `path` (required), `style`, `on_click`, `id`. Give it a size (`size`, or `w` and `h`), or it is not drawn. |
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

**Paths.** A relative `img` `src` or `svg` `path` is resolved against the
app's root (the directory of the main script), so `examples/styles.lua` uses
`"assets/star.svg"`. A missing file is an error where the element is built.

**Text runs.** `gpui.ui.text` takes a string, or a list whose items are strings
or tables `{ "text", ...highlight }`. The highlight keys are the fields of
gpui's `HighlightStyle`: `color`, `background_color`, `font_weight`,
`font_style` (`"normal"`, `"italic"`, `"oblique"`), `italic = true`,
`underline` and `strikethrough` (`true`, or a color), `fade_out` (0 to 1).
Text keys in the element's `style` (`text_color`, `text_size`, `font_family`,
...) are the defaults for every run.

```lua
gpui.ui.text({ "Status: ", { "ok", color = 0xa6e3a1, font_weight = "bold" } },
             { style = { text_lg = true } })
```

**Styles.** Every style key is named after a gpui `Styled` method, so gpui's
documentation applies. `style` works the same on `div`, `text`, `img` and
`svg`.

- Flags call a method that takes no argument: `flex = true` calls `.flex()`.
  - display and flex: `block flex grid hidden flex_col flex_row
    flex_col_reverse flex_row_reverse flex_wrap flex_wrap_reverse flex_nowrap
    flex_1 flex_auto flex_initial flex_none flex_grow_0 flex_grow_1
    flex_shrink_0 flex_shrink_1 aspect_square`;
  - alignment: `items_{start,end,center,baseline,stretch}`,
    `self_{start,end,flex_start,flex_end,center,baseline,stretch}`,
    `justify_{start,end,center,between,around,evenly}`,
    `content_{normal,start,end,center,between,around,evenly,stretch}`;
  - grid: `col_start_auto col_end_auto col_span_full row_start_auto
    row_end_auto row_span_full`;
  - position, overflow and visibility: `relative absolute overflow_hidden
    overflow_x_hidden overflow_y_hidden overflow_scroll overflow_x_scroll
    overflow_y_scroll visible invisible`. The `*_scroll` flags give the element
    an id automatically (gpui keeps the scroll offset per id); pass `id` to
    keep the offset stable when the tree changes shape;
  - every gpui cursor: `cursor_default cursor_pointer cursor_text cursor_move
    cursor_not_allowed cursor_grab cursor_grabbing cursor_ew_resize ...`;
  - borders and shadows: `border_dashed`, `shadow_{none,2xs,xs,sm,md,lg,xl,2xl}`;
  - text: `text_{xs,sm,base,lg,xl,2xl,3xl}`, `text_{left,center,right}`,
    `italic not_italic underline line_through text_decoration_none
    text_decoration_solid text_decoration_wavy text_decoration_{0,1,2,4,8}
    truncate text_ellipsis text_ellipsis_start text_ellipsis_middle
    whitespace_normal whitespace_nowrap`;
  - gpui's preset methods: `p_4`, `px_2p5`, `m_neg_2`, `mx_auto`, `w_1_2`,
    `size_full`, `inset_0`, `gap_x_4`, `rounded_md`, `rounded_tl_lg`,
    `rounded_full`, `border_1`, `border_t_2`, and so on. Any preset gpui
    generates for the length keys below works.
- Lengths call a method that takes a length:
  - size: `w h size min_w min_h min_size max_w max_h max_size flex_basis`;
  - spacing: `m mx my mt mb ml mr p px py pt pb pl pr gap gap_x gap_y`;
  - position: `inset top right bottom left`;
  - corners: `rounded rounded_t rounded_b rounded_l rounded_r rounded_tl
    rounded_tr rounded_bl rounded_br`;
  - border widths: `border border_x border_y border_t border_b border_l
    border_r`;
  - text: `text_size line_height`; and `scrollbar_width`.

  A number uses gpui's spacing scale, so `p = 4` is the same as `.p_4()`
  (1rem) and `border = 1` is 0.25rem: use `border_1 = true` or
  `border = "1px"` for a hairline. A string carries a unit: `"12px"`,
  `"1.5rem"`, `"50%"`, `"full"`, `"auto"`. Negative values work (`mt = -2`).
  Padding and gap don't take `"auto"`. Corners, borders, `text_size` and
  `scrollbar_width` take only px or rem. `line_height = "150%"` is 1.5 times
  the font size.
- Colors: `bg text_color border_color text_bg text_decoration_color` take
  `0xRRGGBB`, `"#RRGGBB"` or `"#RRGGBBAA"`.
- Numbers: `opacity` (0 to 1), `flex_grow`, `flex_shrink`, `aspect_ratio`,
  `font_weight` (100 to 900, or `"thin"`, `"extra_light"`, `"light"`,
  `"normal"`, `"medium"`, `"semibold"`, `"bold"`, `"extra_bold"`, `"black"`),
  and the integers `line_clamp grid_cols grid_rows col_start col_end col_span
  row_start row_end row_span`.
- Strings: `font_family = "Menlo"`.
- Shorthands for flags: `cursor = "pointer"` (any `cursor_*` suffix) and
  `text_align = "left" | "center" | "right"`.
- Interactive styles: `hover = { ...style }` applies while the mouse is over
  the element, and `active = { ...style }` while it is pressed (gpui's
  `.hover(|s| ...)` and `.active(|s| ...)`). They take the same keys, except
  that they can't be nested. `active` gives the element an id automatically.

```lua
style = { px = 4, py = 2, rounded_md = true, bg = 0x89b4fa, cursor = "pointer",
          hover = { bg = 0xcba6f7, shadow_md = true }, active = { opacity = 0.8 } }
```

Keys apply in a fixed order, not in table order: general before specific, so
`{ pt = 0, p = 4 }` leaves the top padding at 0, and `inset` comes before
`top`.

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
examples/             Lua examples (hello.lua, counter.lua, styles.lua, app/ = init.lua + lua/)
examples/host-app/    a Rust gpui app embedding LuaGPUI, with runtime/plugin/ and runtime/lua/
```
