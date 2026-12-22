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
cargo test --workspace
```

The binary is `target/debug/luagpui`:

```
luagpui [file.lua]     run file.lua, or ./init.lua when no file is given
```

The directory containing the script is the app's *root*. Like Neovim's config
directory, `<root>/lua/?.lua` and `<root>/lua/?/init.lua` are on
`package.path`, so `<root>/lua/widgets.lua` is `require("widgets")`.

The app quits when its last window closes, when it calls `gpui.api.quit()`, or
straight away if the script opens no window.

## Lua API

| Lua | What it does |
| --- | --- |
| `gpui.api.open_window(opts) -> win` | Opens a window. `opts`: `render` (required), `title`, `width`, `height`. Returns an integer window handle. The window opens once the current chunk or callback returns. |
| `gpui.api.notify(win)` | Re-renders a window. |
| `gpui.api.quit()` | Quits the app. |
| `gpui.ui.div(opts?, children?) -> element` | Builds a `div`. `opts`: `style`, `on_click`, `id`. `children`: a list of elements and strings, or a single one. `false`/`nil` entries are skipped, so `cond and gpui.ui.div(...)` works. |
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

**Errors.** Lua errors are printed to stderr with their message and traceback.
An error in the main script exits with status 1. An error in `render` is shown
in the window, and the app keeps running.

## Layout

```
crates/luagpui/       the bindings library (gpui + mlua)
crates/luagpui-cli/   the `luagpui` binary
examples/             Lua examples (hello.lua, counter.lua, app/ = init.lua + lua/)
```
