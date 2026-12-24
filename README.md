# LuaGPUI

Build fast, GPU-accelerated desktop UIs in Lua. LuaGPUI binds
[gpui](https://gpui.rs), the UI framework behind the Zed editor, to Lua
(LuaJIT, through [mlua](https://github.com/mlua-rs/mlua)). The Lua API is
modelled on Neovim's: one preloaded global, `gpui`, plays the role `vim` plays
in Neovim.

> Status: early. You can open windows, build `div`, `text`, `img` and `svg`
> trees with most of gpui's styles (including hover/active styles), use ready-made
> [buttons, menus, dialogs, tabs, tables and other widgets](#widgets), text inputs and virtualized lists, build [components](#components) with their own
> state, share state between them in [stores](#shared-state), handle mouse, keyboard and drag events, bind
> keys, run timers, processes and coroutines, and edit the code while the app
> runs ([hot reload](#hot-reload)). There are [file dialogs, message boxes and the clipboard](#clipboard-dialogs-and-other-apps), and [HTTP requests, JSON](#http) and [WebSockets](#websockets) too. Apps follow the system's light or dark appearance with [named colors](#themes). The [menu bar](#menus) is yours to fill, and a [command line and a palette](#command-line-and-pickers) are built in. See `KANBAN.md` for the roadmap.

```lua
-- examples/counter.lua (shortened)
local count = 0

gpui.api.open_window({
  title = "Counter", width = 360, height = 240,
  render = function(win)
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 4, size = "full",
                justify_center = true, items_center = true },
    }, {
      "Count: " .. count,
      gpui.ui.button({
        label = "+1", variant = "primary",
        on_click = function() count = count + 1 end,  -- the window re-renders after handlers
      }),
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
cargo run -p luagpui-cli -- examples/widgets.lua    # every widget in all its states, light and dark
cargo run -p luagpui-cli -- examples/styles.lua     # gallery of style keys and elements
cargo run -p luagpui-cli -- examples/events.lua     # mouse, keyboard, focus, key bindings, drag and drop
cargo run -p luagpui-cli -- examples/components.lua # counters that re-render on their own
cargo run -p luagpui-cli -- examples/store.lua      # components that share a store
cargo run -p luagpui-cli -- examples/async.lua      # timer clock, gpui.system, a coroutine
cargo run -p luagpui-cli -- examples/todo.lua       # text input, list, counter
cargo run -p luagpui-cli -- examples/theme.lua      # light and dark, and all named colors
cargo run -p luagpui-cli -- examples/form.lua       # tab order, focus and blur, a multi-line input
cargo run -p luagpui-cli -- examples/biglist.lua    # 100,000 rows with a filter
cargo run -p luagpui-cli -- examples/files/init.lua # a two-pane file browser (see below)
cargo run -p luagpui-cli -- examples/http.lua       # an HTTP request and a picture from the web
cargo run -p luagpui-cli -- examples/websocket.lua  # a WebSocket, for example to the echo server:
cargo run -p luagpui --example echo_server         # sends back what it gets, on this computer only
cargo run -p luagpui-cli -- --watch examples/reload/init.lua   # edit its files while it runs
(cd examples/app && cargo run -p luagpui-cli)      # no argument: runs ./init.lua
cargo run -p host-app                              # a Rust app embedding LuaGPUI (see Embedding)
cargo test --workspace
cargo bench -p luagpui-bench                       # what Lua costs: see docs/perf.md
```

**A complete app.** `examples/files/` is a file browser in plain Lua, laid out
like a Neovim config: `init.lua` (window and key bindings), `lua/files/*.lua`
and `plugin/files.lua` (commands such as `:Cd`, `:Refresh` and `:Appearance`; press `:` to type
one in the built-in [command line](#command-line-and-pickers), or `cmd-shift-p` for
the palette). It lists directories with `gpui.fs` in a virtualized list, previews text
and images, uses components for the panes and rows, and keeps its
state in a [store](#shared-state) in `gpui.g`, so you can edit it with `--watch` while it runs. It opens your
home directory, or the one in `FILES_DIR`. `j`/`k` move, enter opens,
backspace or `-` goes up, `/` filters, `.` shows hidden files, `cmd-r`
refreshes. Its [menu bar](#menus) has the same actions.

The binary is `target/debug/luagpui`:

```
luagpui [file.lua [args...]]           run file.lua, or ./init.lua when no file is given
luagpui --watch [file.lua [args...]]   the same, and reload Lua files when they change
luagpui [options] -- file.lua args...  `--` ends the options
luagpui --types-path         print the directory of the LuaLS annotations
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
| `gpui.api.open_window(opts) -> win` | Opens a window. `opts`: `render` (required), `title`, `width`, `height`, `id`, and [more](#windows). Returns an integer window handle. The window opens once the current chunk or callback returns. If a window with the same `id` (a string) is open, it is kept, with the new `render` and `title`, and its handle is returned. |
| `gpui.api.notify(win)` | Re-renders a window. |
| `gpui.api.win_close(win)`, `win_get_state(win)`, `list_wins()`, ... | Control windows and ask about them. See [Windows](#windows). |
| `gpui.api.focus(win, id?)` | Moves keyboard focus to the element `id`, or away from any element. See [Events](#events). |
| `gpui.api.get_value(win, id) -> string?` | The text of an input. See [Text input](#text-input). |
| `gpui.api.set_value(win, id, text)` | Replaces the text of an input. |
| `gpui.api.scroll_to(win, id, index, opts?)` | Scrolls a list to a row, or anything that scrolls to its `"start"` or `"end"`. See [Lists](#lists). |
| `gpui.api.quit()` | Quits the app, without asking `on_close_request`. See [Windows](#windows). |
| `gpui.ui.div(opts?, children?) -> element` | Builds a `div`. `opts`: the [element options](#events). `children`: a list of elements and strings, or a single one. `false`/`nil` entries are skipped, so `cond and gpui.ui.div(...)` works. A plain string child is text. |
| `gpui.ui.text(content, opts?) -> element` | Styled text. `content` is a string or a list of *runs* (see below). `opts`: the [element options](#events). |
| `gpui.ui.img(opts) -> element` | An image. `opts`: `src` (required: a file path, or a URL containing `://`), `object_fit` (`"contain"` by default, `"cover"`, `"fill"`, `"scale_down"`, `"none"`), `grayscale`, `fallback`, `loading`, `on_error` (see [Images](#images)), the [element options](#events). |
| `gpui.ui.svg(opts) -> element` | An SVG icon, drawn in the element's `text_color`. `opts`: `path` (required), the [element options](#events). Give it a size (`size`, or `w` and `h`), or it is not drawn. |
| `gpui.ui.input(opts?) -> element` | A text field, of one or more lines. See [Text input](#text-input). |
| `gpui.ui.list(opts) -> element` | A scrolling list that builds only its visible rows. See [Lists](#lists). |
| `gpui.ui.button(opts)`, `checkbox`, `switch`, `radio_group`, `slider`, `progress`, `text_field` | Ready-made controls. See [Widgets](#widgets). |
| `gpui.ui.select(items, opts, on_choice)` | Lets the user pick an item, like `vim.ui.select`. See [Command line and pickers](#command-line-and-pickers). |
| `gpui.ui.input_prompt(opts, on_confirm)` | Asks for a line of text, like `vim.ui.input`. |
| `gpui.cmdline.setup(opts?)`, `.open(opts?)` | The `:` command line. |
| `gpui.palette.setup(opts?)`, `.open(opts?)` | The command palette. |
| `gpui.menu.set(menus)`, `.get()`, `.update(id, changes)`, `.default(name?)` | The application's menu bar. See [Menus](#menus). |
| `gpui.component(def) -> fn(props) -> element` | Defines a component with its own state. See [Components](#components). |
| `gpui.style(style) -> style` | A style that is checked and converted once, to share between elements. See [Shared styles](#shared-styles). |
| `gpui.theme.*` | Light and dark, and colors with names. See [Themes](#themes). |
| `gpui.store(initial?) -> store` | Shared state that re-renders what reads it. See [Shared state](#shared-state). |
| `gpui.api.list_runtime_paths() -> { dir, ... }` | The runtime path, in search order. |
| `gpui.api.create_user_command(name, fn, opts?)` | Registers a command. `name` starts with an uppercase letter. `fn(ev)` gets `{ name, args, fargs }`: `args` is the argument string and `fargs` is the same split on whitespace. `opts`: `desc`, `complete` (see [Command line and pickers](#command-line-and-pickers)), and `force` (default `true`; `false` makes redefining an error). |
| `gpui.api.exec_command(name, args?) -> any` | Runs a command and returns what its function returns. `args` is a string or a list of strings. An unknown command is an error. |
| `gpui.api.del_user_command(name)` | Removes a command. |
| `gpui.api.get_commands() -> { [name] = { name, desc, complete } }` | The registered commands. |
| `gpui.api.reload(module?)` | Reloads one module, or every loaded Lua file. See [Hot reload](#hot-reload). |
| `gpui.api.create_autocmd(event, opts) -> id` | Calls `opts.callback(ev)` on an event, with `ev = { id, event, data }`. `opts` also takes `desc`. A callback that returns `true` is removed. Events: [`LuaReload`](#hot-reload), [`ThemeChanged`](#themes) and the [window events](#windows) (`WinNew`, `WinClosed`, ...). |
| `gpui.api.del_autocmd(id)` | Removes an autocmd. |
| `gpui.g` | A table for your state, like `vim.g`. Hot reload never resets it. |
| `gpui.keymap.set(context, keys, rhs, opts?)` | Binds keys. Also `gpui.keymap.del(context, keys)` and `gpui.keymap.list()`. See [Key bindings](#key-bindings). |
| `gpui.schedule(fn)` | Runs `fn` on the next turn of the main loop. |
| `gpui.defer_fn(fn, ms)` | Runs `fn` after `ms` milliseconds. |
| `gpui.uv.new_timer() -> timer` | A timer like `vim.uv.new_timer()`. See [Async](#async). |
| `gpui.system(cmd, opts?, on_exit?) -> obj` | Runs a process off the main thread, like `vim.system`. See [Async](#async). |
| `gpui.async.run(fn, ...)` | Runs `fn(...)` as a coroutine that can `gpui.async.sleep`, `.system` and `.await`. See [Async](#async). |
| `gpui.fs.*` | Files and paths, without blocking the UI. See [File system](#file-system). |
| `gpui.ws.connect(url, opts?) -> ws` | A [WebSocket](#websockets) connection. |
| `gpui.clipboard.*`, `gpui.dialog.*` | The clipboard, the system's file dialogs and message boxes. See [Clipboard, dialogs and other apps](#clipboard-dialogs-and-other-apps). |
| `gpui.api.open_url(url)`, `open_path(path)`, `reveal_path(path)` | Hands a URL or a file to another app, or shows it in Finder. See [there](#other-apps) too. |

`gpui` is also returned by `require("gpui")`.

**Rendering.** `render(win)` returns the element tree (an element or a string).
The window re-renders on its
own after any of its event handlers runs (unless the handler returns `false`,
see [Events](#events)), and every Lua window re-renders after
any async callback (timers, `gpui.schedule`, `gpui.defer_fn`, `gpui.system`
callbacks, coroutine resumes), unless the callback returns `false`. It also re-renders
when a [store](#shared-state) field that `render` read changes, and when gpui
asks for it, for instance while a list scrolls. `gpui.api.notify(win)` is
needed from code that gpui doesn't call back, such as a host's Rust code, and
from a [component](#components) that changed plain variables the window shows. When only a
component changed, `render` is not called.

**Paths.** A relative `img` `src` or `svg` `path` is resolved against the
app's root (the directory of the main script), so `examples/styles.lua` uses
`"assets/star.svg"`. Paths are passed on as bytes. A missing `svg` file is an
error where the element is built; for a missing `img` file, see
[Images](#images).

**Text.** Text should be UTF-8. Bytes that aren't are shown as `�` (U+FFFD),
so a file name or a process's output needs no checking first. This goes for all
text: children, runs, the value and placeholder of an input, window titles, font
names.

**Text runs.** `gpui.ui.text` takes a string, or a list whose items are strings
or tables `{ "text", ...highlight }`. The highlight keys are the fields of
gpui's `HighlightStyle`: `color`, `background_color`, `font_weight`,
`font_style` (`"normal"`, `"italic"`, `"oblique"`), `italic = true`,
`underline` and `strikethrough` (`true`, or a color), `fade_out` (0 to 1).
Colors are written as in styles.
Text keys in the element's `style` (`text_color`, `text_size`, `font_family`,
...) are the defaults for every run.

```lua
gpui.ui.text({ "Status: ", { "ok", color = 0xa6e3a1, font_weight = "bold" } },
             { style = { text_lg = true } })
```

**Styles.** Every style key is named after a gpui `Styled` method, so gpui's
documentation applies. `style` works the same on every element.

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
  `0xRRGGBB`, `"#RRGGBB"` or `"#RRGGBBAA"`, or `"@name"` for a color of the
  [theme](#themes).
- Numbers: `opacity` (0 to 1), `flex_grow`, `flex_shrink`, `aspect_ratio`,
  `font_weight` (100 to 900, or `"thin"`, `"extra_light"`, `"light"`,
  `"normal"`, `"medium"`, `"semibold"`, `"bold"`, `"extra_bold"`, `"black"`),
  and the integers `line_clamp grid_cols grid_rows col_start col_end col_span
  row_start row_end row_span`.
- Strings: `font_family = "Menlo"`.
- Shorthands for flags: `cursor = "pointer"` (any `cursor_*` suffix) and
  `text_align = "left" | "center" | "right"`.
- Interactive styles: `focus = { ...style }` applies while a `focusable` element
  has keyboard focus, `hover = { ...style }` applies while the mouse is over
  the element, and `active = { ...style }` while it is pressed (gpui's
  `.focus(|s| ...)`, `.hover(|s| ...)` and `.active(|s| ...)`). They take the
  same keys, except that they can't be nested. `active` gives the element an id automatically.

```lua
style = { px = 4, py = 2, rounded_md = true, bg = 0x89b4fa, cursor = "pointer",
          hover = { bg = 0xcba6f7, shadow_md = true }, active = { opacity = 0.8 } }
```

Keys apply in a fixed order, not in table order: general before specific, so
`{ pt = 0, p = 4 }` leaves the top padding at 0, and `inset` comes before
`top`.

An unknown key or a wrong value raises a Lua error at the line that built the
element. A style table can include other styles, and `gpui.style` makes one to
share: see [Shared styles](#shared-styles).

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

A Rust panic and a fatal LuaJIT error print a message before the process ends.
Closing the last window, `gpui.api.quit()` and `os.exit` end it without one.

## Windows

Besides `render`, `title`, `width`, `height` (of the content, without the title
bar) and `id`, `gpui.api.open_window` takes:

| Option | |
| --- | --- |
| `x`, `y` | Where the top left corner goes, from the top left of the main screen. An axis without one is centered. |
| `min_width`, `min_height` | How small the user can make the window. Doesn't limit `win_set_size`. |
| `resizable`, `minimizable`, `movable` | What the user can do. Default `true`. |
| `titlebar` | `"normal"`, `"transparent"` (your content reaches up to the top, behind the window buttons), or `"none"` (no buttons either; such a window can't be resized or minimized by the user, so close it from Lua). |
| `maximized`, `fullscreen` | Start that way. `width` and `height` are the size to go back to. |
| `focus` | `false` opens the window without the keyboard focus and without bringing the app to the front. |
| `kind` | `"normal"`, `"floating"` (stays above the app's normal windows; macOS hides it while another app is active) or `"popup"` (above the windows of all apps, on every space). |
| `on_close_request(win)` | The user wants to close the window. See below. |

```lua
local win = gpui.api.open_window({
  title = "Notes", width = 500, height = 400, min_width = 300,
  on_close_request = function(win)
    if not state.dirty then return end    -- closes
    state.asking = true                   -- render shows a question
    return false                          -- stays open
  end,
  render = view,
})
gpui.api.win_set_title(win, "Notes (edited)")
```

| Function | |
| --- | --- |
| `gpui.api.win_close(win)` | Closes the window. Doesn't call `on_close_request`, so it is what the "Close anyway" button calls. |
| `gpui.api.win_set_title(win, title)` | |
| `gpui.api.win_set_size(win, width, height)` | Resizes the content, at most to the size of the screen. Does nothing in fullscreen. |
| `gpui.api.win_activate(win)` | Brings the window and the app to the front, with the focus. Also brings back a minimized window. |
| `gpui.api.win_minimize(win)` | |
| `gpui.api.win_zoom(win)` | Fills the screen, or goes back to the size before, like the system's Zoom. |
| `gpui.api.win_set_fullscreen(win, on)` | To toggle, pass `not gpui.api.win_get_state(win).fullscreen`. |
| `gpui.api.win_get_state(win) -> table?` | `title`, `x`, `y`, `width`, `height`, `active` (has the focus), `maximized`, `fullscreen`. `nil` if the window isn't open. |
| `gpui.api.list_wins() -> { win, ... }` | The open windows, oldest handle first. |

- *When.* These calls take effect once the current handler or callback has
  returned, so `win_get_state` doesn't show their result right away. For a window that
  is still opening they wait until it is there. `win_get_state` and `list_wins`
  know a window from its first `render` on. Fullscreen and zoom are animated.
- *Closed windows.* The user can close a window at any time, so calls for a
  closed window do nothing, and `win_get_state` returns `nil`. A number that
  `open_window` never returned is an error.
- *A `render` that calls `win_get_state` or `list_wins`* runs again when the
  answer changes, in components too.
- *`x` and `y`* are relative to the screen the window is on. gpui can't move
  an open window, and doesn't tell whether it is minimized or on which screen
  it is.
- *Opening an `id` again* after its window closed opens a new window with the same
  handle. That also works right after `win_close`. The options apply to a new
  window only; on an open one just `render`, `title` and `on_close_request`
  change.
- *Closing* from the window's own handler or `render` is fine. Components are
  unmounted, `gpui.ui.select` and the like are cancelled, and a
  [message box](#clipboard-dialogs-and-other-apps) on the window goes with it
  and answers `nil`.

**Refusing to close.** `on_close_request(win)` runs when the user clicks the
close button, or chooses Close or Quit in the [menu bar](#menus). In event handlers `false` means "don't re-render"; here it means
**"keep the window open"**, and every window re-renders whatever it returns, so a
question can be shown. Anything else closes the window. So does an error in
the handler, which is reported: the user could not get rid of the window
otherwise.

**Events.** Autocmds tell you about windows:

| Event | `ev.data` | |
| --- | --- | --- |
| `WinNew` | `win` | Opened. |
| `WinClosed` | `win` | Closed, by whomever. Also when the app quits. |
| `WinEnter`, `WinLeave` | `win` | Got or lost the focus, also to another app. |
| `WinResized` | `win`, `width`, `height` | |
| `WinMoved` | `win`, `x`, `y` | |

```lua
gpui.api.create_autocmd("WinClosed", { callback = function(ev) forget(ev.data.win) end })
```

After such a callback every window re-renders, unless it returns `false`.
(`true` deletes the autocmd.) `WinResized` and `WinMoved` come for every step of
a drag or an animation, so return `false` there when you can.

**The last window.** The app quits when its last window closes, also through
`win_close`. To replace the last window, open the new one in the same handler,
before or after closing the old one. In a Rust app that [embeds](#embedding)
LuaGPUI with `attach`, the host decides. `gpui.api.quit()` doesn't ask
`on_close_request`. macOS refuses to quit while a window shows a message box,
so `quit` closes such windows first.

## Shared styles

A `style` can be built on other styles. The items of the table (the values
without a key) apply first, in order. Then come its own keys. Later styles
replace what earlier ones set, also inside `hover`, `active` and `focus`:

```lua
local card = gpui.style({ p = 4, rounded_md = true, bg = 0x1e1e2e, hover = { bg = 0x313244 } })
local selected = gpui.style({ bg = 0x3b4261 })

gpui.ui.div({ style = card })
gpui.ui.div({ style = { card, is_selected and selected, w = 64 } })
```

- An item is a table or what `gpui.style` returned. `false` items are skipped,
  so `cond and style` works.
- `gpui.style(style)` takes the same tables and returns an immutable style:
  changing the table later doesn't change it. It works wherever a style table
  does: as `style`, as an item, and as `hover`, `active` or `focus` if it has
  none of these itself. Mistakes are reported at the `gpui.style` call.
- `false` only leaves a flag out. It doesn't remove a flag that an item set.
- A whole layer replaces the one below: with `card` from above, `{ card, pt = 0 }`
  changes the top padding, but `{ { pt = 0 }, p = 4 }` sets all four sides.

Use `gpui.style` for styles that several elements share, such as those of a
theme, and make them outside `render`. It is also the fastest way to style an
element, but not by much: for `div` and `text`, LuaGPUI remembers the contents
of style tables, so a table in `render` that has the same keys and values as
before isn't parsed again. A table that changed always gives the changed style.
See [docs/perf.md](docs/perf.md).

With [hot reload](#hot-reload), a style made in another file keeps the old values
until that file is loaded again too. So keep shared styles in the file that has
their measures and colors, and read them from that module in `render`. Colors with
names (see below) don't have this problem.

## Themes

Every color can be the name of a theme color, written `"@name"`:

```lua
gpui.ui.div({ style = { bg = "@surface", border_1 = true, border_color = "@border",
                        hover = { bg = "@hover" } } }, {
  gpui.ui.text({ "Status: ", { "ok", color = "@success" } }),
})
```

The names have a light and a dark value. By default the app follows the system, also
when it changes while the app runs. Whenever the appearance, the theme or a color
changes, everything on screen changes with it: elements and styles made earlier, list
rows, components with the same props and cached ones. You don't have to do anything.
LuaGPUI's own [command line and pickers](#command-line-and-pickers) and its error
messages use the same colors. An unknown name is an error at the line that uses it.

| Name | For |
| --- | --- |
| `background` | The window. |
| `surface` | What lies on it: panels, cards, menus. |
| `border` | Lines around and between them. |
| `text`, `muted` | Text, and less important text. |
| `hover`, `selected` | A row or tab under the mouse, and the selected one. |
| `control`, `control_hover`, `control_active` | Buttons and the like: at rest, under the mouse, pressed. |
| `control_border` | The outline of a control on a surface (checkboxes, text fields), and a switch that is off. |
| `accent`, `accent_hover` | The main action, links, what is switched on. |
| `on_accent` | Text on `accent`, `accent_hover`, `error`, `error_hover`, `warning` or `success`. |
| `focus` | The border or ring of the element that has the focus. |
| `text_selection` | Selected text. Half transparent. |
| `error`, `warning`, `success` | Text and icons, or fills under `on_accent`. |
| `error_hover` | A fill of `error` under the mouse. |
| `error_surface` | Behind a longer `error` text. |
| `backdrop` | Over the window, under a [dialog](#dialog). Half transparent. |

*What goes on what:* `text` is readable on every surface, row and control. `muted` is
on `background`, `surface`, `hover`, `selected` and `control`, and `accent`, `error`,
`warning` and `success` on the same ones except `selected`. These pairs have the
contrast of WCAG AA (4.5 to 1) in both appearances, and a test checks that. Your own
values are not checked.
`control_border` has 3 to 1 on `background`, `surface`, `hover`, `selected` and
`control`, which is what AA asks of controls.

**A window** has the `background` color, and `text` is the default color of text in it.
An app that brings its own fixed colors should set both on its root element, and
the appearance they are made for, so that the title bar and the pickers match:
`gpui.theme.set_appearance("dark")`.

| Function | |
| --- | --- |
| `gpui.theme.set_appearance(mode)` | `"light"`, `"dark"`, or `"system"` to follow the system (the default). On macOS the title bars and dialogs follow, too. |
| `gpui.theme.get_appearance() -> shown, mode` | `shown` is `"light"` or `"dark"`. |
| `gpui.theme.set_colors(colors)` | Changes colors of the default theme, or adds your own. |
| `gpui.theme.get_color(name) -> string` | The value now: `"#rrggbb"`, or `"#rrggbbaa"` if it is transparent. |
| `gpui.theme.get_colors() -> { [name] = value }` | All of them. |
| `gpui.theme.define(name, { light = colors, dark = colors })` | Defines a theme, or replaces it. |
| `gpui.theme.use(name)` | Shows it, like Neovim's `:colorscheme`. `"default"` goes back. |
| `gpui.theme.current() -> name`, `gpui.theme.list() -> names` | |

```lua
gpui.theme.set_colors({
  accent = 0x7c3aed,                               -- in light and dark
  border = { dark = "#ffffff20" },                 -- only in dark
  brand = { light = 0x005f87, dark = 0x87d7ff },   -- new: use it as "@brand"
})
gpui.theme.define("forest", {
  light = { background = 0xeef4ec, accent = 0x2f6b34 },
  dark = { background = 0x121a14, accent = 0x9ad6a0 },
})
gpui.theme.use("forest")
```

- *Names* consist of letters, digits, `_`, `-` and `.`, and are written without the
  `@` here. A new color needs a value for both appearances. `false` gives a built-in color its old value back.
- *A named theme builds on the default one*, with your changes: it only has
  what differs, and goes first. So `set_colors` has no visible effect on a color that the
  current theme sets. It can only set colors that exist, which catches misspelled
  names: call `set_colors` for new ones first.
- *Changes count at once*: `get_color` right after a change returns the new value.
  The theme can't be changed while rendering.
- *`get_color` in `render`* is never out of date, because every window and component
  renders again after a change. A value stored outside of `render` stays what
  it was. Prefer names.

`ThemeChanged` fires after any of these changes, once if there were several in one callback:

```lua
gpui.api.create_autocmd("ThemeChanged", {
  callback = function(ev) print(ev.data.appearance, ev.data.theme) end,   -- "dark"  "forest"
})
```

After a [hot reload](#hot-reload), the calls in the reloaded file apply again. A color or
theme that you delete from the file stays until the app restarts. To keep an
appearance that the user chose, store it: `gpui.theme.set_appearance(gpui.g.appearance or "system")`.

All Lua windows share one theme. In a Rust host, `set_appearance` also applies to the
host's own windows, because gpui has one appearance per app.

## Components

A window has one `render` function, and it runs again after every change. A
component is a part of the window with its own state and its own `render`, so
that a change in it runs only that:

```lua
local Counter = gpui.component({
  name = "Counter",
  init = function(props) return { count = props.start or 0 } end,
  render = function(self, props)
    return gpui.ui.div({ on_click = function() self.count = self.count + 1 end },
      { props.label .. ": " .. self.count })
  end,
})

gpui.api.open_window({ render = function()
  return gpui.ui.div({}, {
    Counter({ key = "a", label = "Apples", start = 5 }),
    Counter({ key = "b", label = "Pears" }),
  })
end })
```

`gpui.component(def)` returns a function that takes a table of props and
returns an element. Call it once per component, at the top of a file, not in
`render`: every call defines a new component, with new state. `def`:

| Key | |
| --- | --- |
| `render(self, props)` | Required. Returns an element, a string or `nil`. |
| `init(props)` | Returns a table with the initial state. Runs once per instance, before its first `render`. |
| `mount(self)` | The instance has been drawn for the first time. Start timers here. |
| `unmount(self)` | The instance is gone: a render left it out, or its window was closed. Not called when the app quits. |
| `name` | For error messages and [hot reload](#hot-reload). Unique in the file. |

`self` is a table with the fields that `init` returned, and:

| | |
| --- | --- |
| `self.props`, `self.win` | The current props, and the window handle. |
| `self:set(patch)` | Copies the fields of `patch` into `self` and re-renders the component. |
| `self:update(fn)` | Calls `fn(self)`, then re-renders the component unless `fn` returned `false`. It can also set fields to `nil`. |
| `self:notify()` | Re-renders the component. |
| `self:wrap(fn)` | Returns a callback that calls `fn(...)` and re-renders just this component, unless `fn` returned `false`. Does nothing after unmount. |
| `self:async(fn, ...)` | Runs `fn(...)` as a coroutine that re-renders just this component and ends with it. See below. |
| `self:timer(timeout, repeat, fn) -> timer` | A [timer](#async), started, that re-renders just this component and is closed on unmount. |
| `self:connect(url, opts?) -> ws` | [`gpui.ws.connect`](#websockets), with callbacks that re-render just this component, and a connection that is closed on unmount. |
| `self:system(cmd, opts?, on_exit?) -> obj` | [`gpui.system`](#async), with callbacks that re-render just this component, and a process that is killed on unmount. |
| `self:on_cleanup(fn)` | Calls `fn()` after unmount, last added first. |

These names can't be state fields. All methods except `wrap` are errors while
something is rendering.

**What re-renders.** A component re-renders, by itself, when

- one of its event handlers ran and didn't return `false`,
- `self:set`, `self:update` or `self:notify` was called, from anywhere, or a
  callback of `self:wrap`, `self:async`, `self:timer` or `self:system` ran,
- a [store](#shared-state) field that its `render` read was changed,
- its parent re-rendered and passed other props,
- gpui asks for it (its list scrolls, the mouse enters an element in it with a
  `hover` style), or Lua files were reloaded.

Nothing else re-renders it: not `gpui.api.notify`, and not an async callback
elsewhere. So `render` should use only `self`, `props` and stores.

- *Props are compared key by key, with `==` but without `__eq`.* A table that
  you changed in place is still the same table, so the component doesn't see
  the change: pass a new table, or the values. A function, table or element
  created in the parent's `render` is new each time, so it always re-renders the
  child. That is correct, only slower; create it once if it matters.
- *A callback in the props* runs in the child's handler, so it re-renders the
  child. If it changes the parent's state, say so: with `self:set` in a parent
  component, or `gpui.api.notify(win)` for the window. State in a store needs
  neither.
- *An element in the props* (`Card({ body = gpui.ui.div(...) })`) belongs to
  the code that built it: its handlers re-render that window or component too.

**Which instance.** An instance keeps its state for as long as every render of
its parent includes it. It is found by the component and its `key` prop, a
string or number that is unique among that component's instances in one parent
(the window, or the component whose `render` includes it). Without a `key`, it
is the position among the parent's instances of that component without a key.
Pass a `key` when their number or order can change, and in lists, where the
position is the row. A row that scrolls out of view is unmounted, so keep state
that must survive that outside of it.

**Async work.** Start it in `mount` or a handler with the methods of `self`. It
then re-renders only the component, and stops when the component is gone:

```lua
mount = function(self)
  self:timer(1000, 1000, function() self.seconds = self.seconds + 1 end)
  self:async(function()
    self.text = gpui.fs.read(self.props.path)               -- shown when the next wait begins
    local r = gpui.async.system({ "wc", "-l", self.props.path })
    self.lines = r and r.stdout
  end)
end,
```

- In `self:async`, everything that yields in [`gpui.async.run`](#async) works.
  The component re-renders each time the coroutine has resumed and then waits
  again or ends (not at the end if it returns `false`). The part before the
  first wait runs in the call itself: if it changes something in `mount`, use
  `self:set`.
- After unmount, the coroutine is never resumed. The process it waits for in
  `gpui.async.system` is killed, and the result of anything else is dropped. A
  file operation that has started still finishes: a write is not undone. A
  process from a plain `gpui.system` runs on; use `self:system`. A
  [WebSocket](#websockets) made in the coroutine is closed.
- `self:timer` with `repeat = 0` closes the timer when it has fired. To stop one
  earlier, close the timer that it returns.
- `self:wrap` does the same for other callbacks, such as `gpui.fs.watch`. Undo
  those with `self:on_cleanup`.

**Elements inside.** `gpui.api.focus`, `get_value`, `set_value` and `scroll_to`
also find elements in components, and re-render only the component that has
them. An `id` you pass to them must be unique in the window, so build it from
the key (`id = "name-" .. props.key`).

**Caching.** When something in a window changes, only the Lua of the changed
component runs, but gpui still lays out and paints the whole window. A component
can opt out of that and be drawn again only when it changes itself:

```lua
Preview({ path = path }, { cached = { size = "full" } })
Counter({ key = i }, { cached = { w = "full", h = 7 } })
```

`cached` is an option in a second argument, not a prop: every prop name is yours.
A cached component isn't measured, so you state its size: `w` and `h` (or `size`
for both), as in a [style](#lua-api), but not `"auto"`. Without a valid size it is
an error at that line. The component is laid out like in a plain `div` of that
size. Contents that are larger stick out, and a flexbox doesn't shrink the
component below a size in units, px or rem.

*Use it* for a large part of known size next to something that changes often: a
preview beside a list, a chart beside an input with a blinking cursor. With 1,000
nodes next to a counter, a change of the counter takes a tenth of the work. It
also pays for many small components of which few change at a time.

*Don't use it*, because it gains nothing (but still works), for a component

- whose size follows from its contents, such as a paragraph,
- that changes in most frames, or gets new props whenever its parent renders. A
  function or table that is created in the parent's `render` is a new prop each time,
- that moves, or is in a `div` that scrolls: gpui draws it again when its
  position, size, clipping or inherited text style changes,
- around the part that changes. A change in a component draws all the cached
  components around it, and everything in them, again. Cache its neighbours instead.

gpui draws everything, cached or not, when the focus moves, during a drag, and when
the window is resized or activated. And one trap: a relative size (`"full"`,
`"50%"`) needs a parent with a definite size. In a parent that takes its height from
its contents, `h = "full"` is 0, and the component isn't seen.

**Errors.** An error in `init` or `render` is printed to stderr and shown in
the component's place; everything around it keeps working, and the state is
kept. The component tries again when it next re-renders. Two instances with the
same `key` in one parent, and more than 32 components inside each other, are
errors too.

## Images

```lua
gpui.ui.img({
  src = path,
  style = { w = 60, h = 40 },
  loading = "Loading…",
  fallback = gpui.ui.div({ style = { text_color = 0xf38ba8 } }, { "No picture" }),
  on_error = function(ev) print(ev.src, ev.message) end,
})
```

Images are read and decoded in the background.

| Option | |
| --- | --- |
| `fallback` | An element or a string, drawn inside the `img` if the image can't be loaded: the file is missing, or it isn't an image. |
| `loading` | The same, while the image loads. It appears after 0.2 seconds, so fast images don't flicker. |
| `on_error(ev)` | `src, message`. The message names the problem, such as `the file is empty` or `decoding image: unexpected end of file`. Called once per element each time loading fails. Like after other handlers, the window or component re-renders, unless it returns `false`. |

With neither `fallback` nor `on_error`, the error goes to stderr, once.

**Changed files.** Building an `img` element checks the file's modification time
and size. If they changed, the file is loaded again, also after an error. The old
picture stays until the new one is there, and is then freed. LuaGPUI doesn't
watch the file: call `gpui.api.notify(win)` when you know that it changed (and
`self:notify()` in a [component](#components) that shows it).

**Memory.** Decoded pictures stay in memory and on the GPU up to a limit of
256 MB (width × height × 4 per frame). Over it, the least recently used pictures
that a window drew in its last frame are freed, and load again if shown again, so
browsing a folder of photos doesn't grow without bound. A frame's own pictures
are never freed, so one that needs more than the limit still draws. Change the
limit with `gpui.api.set_image_cache({ max_bytes = 64e6 })`, or in Rust with
`Host::image_cache_bytes(n)`.

**SVG files.** `gpui.ui.svg` also notices an overwritten file (by time and size)
when the element is built, and draws the new icon. The file is read by LuaGPUI
and given to gpui as data, so the icon's old rasterisations stay in gpui's glyph
atlas until the window closes; they are small, one per size and version.

**Pictures from the web.** `src` can be an `http://` or `https://` address. The
picture is fetched with the client of [`gpui.http`](#http) (its `User-Agent` and
proxies too), at most 32 MB in at most 60 seconds, eight at a time. A status other
than 2xx is an error.

It is loaded once: nothing asks the server whether it changed, and caching
headers are ignored. It loads again only if it was freed to keep the memory limit,
or when you say so, which is also how to retry one that failed:

```lua
fallback = gpui.ui.div({ on_click = function() gpui.api.reload_image(url) end }, { "Try again" })
```

`gpui.api.reload_image(url)` takes the `src` as you gave it. The old picture stays
until the new one is there. It does nothing if the picture was never shown.

**Pictures from Rust.** A host can draw one itself, up to 60 times a second: see
[Live pictures](#live-pictures).

In a Rust app that [embeds](#embedding) LuaGPUI with `attach`, pictures are fetched
with the app's own HTTP client, and gpui has none by default. To use LuaGPUI's:
`cx.set_http_client(rt.http_client())`.

## Shared state

State that several components or windows show goes in a store:

```lua
local cart = gpui.store({ items = {}, open = false })

local Badge = gpui.component({ render = function()
  return "Items: " .. #cart.items              -- Badge now depends on cart.items
end })

local function add(item)                       -- call it from anywhere
  cart.items[#cart.items + 1] = item
  cart.items = cart.items                      -- changed in place: assign it again
end
```

A store looks like a table with the fields of `initial`. Reading a field while
rendering (in `render` or a list's `render_item`) makes that component or window
depend on it. Assigning the field re-renders exactly its dependents, in the next
frame, so nobody has to call `gpui.api.notify`. Outside of rendering, reading is
just reading.

- *Only assignments to the store count*, and it is one level deep. After
  changing a table inside it, assign it again, as above. Assigning a table always
  re-renders. Any other value does so only if it differs from the old one.
- *Dependencies are those of the latest render.* A field read only inside an
  `if`, or before it exists (`nil`), works as expected.
- *A table passed on as a prop* follows the rules of [props](#components): a
  child sees a new table, not a changed one. Let the child read the store
  itself, or assign a new table.
- *Assigning while rendering is an error*, as `self:set` is.
- A store is not a real table: `pairs`, `ipairs`, `next` and `#` on it are
  errors. Put lists and maps in a field.
- Stores add re-renders and don't replace the usual ones: after a handler its
  component still re-renders, and after an async callback every window. Return
  `false` if only stores changed.

For [hot reload](#hot-reload), keep it in `gpui.g`:
`gpui.g.cart = gpui.g.cart or gpui.store({ items = {} })`. The fields keep their
values, so give a field that you add later its default yourself:
`if cart.open == nil then cart.open = false end`.

`examples/store.lua` shows which parts re-render.

## Events

Every element (`div`, `text`, `img`, `svg`, `input`, `list`) takes these
options, besides `style`:

| Option | |
| --- | --- |
| `id` | A string or integer, unique in the window. Elements that need an id get one from their position in the tree; pass one to keep focus, scroll offset and drags on the same element when the tree changes shape. |
| `on_click(ev)` | `ev`: `x, y, modifiers, button, click_count`. Left button, or enter/space on a focused element (`button` is then `nil`). |
| `on_mouse_down(ev)`, `on_mouse_up(ev)` | `x, y, modifiers, button, click_count`. Any button, while the mouse is over the element. |
| `on_mouse_move(ev)` | `x, y, modifiers`, and `button` if one is held. While the mouse is over the element. |
| `on_hover(ev)` | `x, y, modifiers, hovered`. `hovered` is `true` on entering and `false` on leaving. A key press also ends hover, until the mouse moves (gpui's rule). |
| `on_scroll_wheel(ev)` | `x, y, modifiers, dx, dy, precise`. Pixels; a mouse wheel's lines are converted, and `precise` is then `false`. |
| `on_pinch(ev)` | `x, y, modifiers`, `phase` (`"start"`, `"move"`, `"end"`) and `delta`, the change since the last event: `zoom = zoom * (1 + ev.delta)`. Two fingers on a trackpad move apart or together. |
| `on_drag(ev)` | `x, y, modifiers`. Called when a drag of the element starts. Returns the value to carry and, optionally, an element to draw under the mouse. That element inherits no text styles from the window. |
| `on_drop(ev)` | `x, y, modifiers, value`: a drag was dropped on the element. `value` is what `on_drag` returned. |
| `on_mouse_drag(ev)` | `phase` (`"start"`, `"move"`, `"end"`), `x, y, start_x, start_y, modifiers`, and `offset_x, offset_y` (where in the element the button was pressed). The left button was pressed on the element and is still down, wherever the mouse goes. For sliders, dividers and drawing; to carry something to another element, use `on_drag`. |
| `tooltip` | A string or an element, shown in a box at the mouse once it has rested on the element for half a second. An element is shown as it is at that moment. |
| `popup` | Something that floats beside the element, see [Popups](#popups). |
| `context_menu` | The items of a menu that a right click opens, or a function that returns them, see [Context menus](#context-menus). |
| `focusable` | `true`: the element can have keyboard focus. |
| `focus_ring` | `true`: draws a ring around the element while it has the focus and the keyboard was used last, so that a click shows none. |
| `tab_index`, `tab_stop` | The place in the [tab order](#events) (an integer, default 0), and `false` to leave the element out of it. `tab_index` makes the element `focusable`. |
| `on_focus(ev)`, `on_blur(ev)` | The element itself (not one inside it) got or lost keyboard focus. For an input, `ev.value` is its text. |
| `on_key_down(ev)`, `on_key_up(ev)` | `key, key_char, modifiers, is_held`. `key` is named as in key bindings (`"a"`, `"enter"`); `key_char` is the text it types, or `nil`; `is_held` is `true` for key repeats. |
| `key_context` | Names this part of the window for [key bindings](#key-bindings). |

`x` and `y` are pixels from the window's top left corner. Every event that has them also
has `bounds`, the element's `{ x, y, width, height }` in the window, so
`ev.x - ev.bounds.x` is the place in the element. `button` is
`"left"`, `"right"`, `"middle"`, `"back"` or `"forward"`. `modifiers` is
`{ shift, ctrl, alt, cmd, fn }`, all booleans (`platform` is the same as
`cmd`).

**Bubbling.** By default, an event goes to the innermost element that has a
handler for it, and then to all the elements around it. As in the DOM,
`ev:stop_propagation()` ends that:

```lua
gpui.ui.div({ on_click = function() open(item) end }, {
  gpui.ui.div({ on_click = function(ev) ev:stop_propagation(); delete(item) end }, { "x" }),
})
```

`on_click`, `on_mouse_down`, `on_mouse_up`, `on_mouse_move`, `on_mouse_drag`, `on_scroll_wheel`,
`on_pinch`, `on_key_down` and `on_key_up` have it. The other events don't bubble; a drop
goes to the innermost element with `on_drop`. Stopping an event also keeps gpui
and the input from acting on it:

- `on_mouse_down`: the elements around this one are neither focused nor clicked.
  This one still is.
- `on_mouse_drag`: stopping the `"start"` does what stopping `on_mouse_down` does, and
  the elements around this one don't get the drag. It has no effect in the other phases.
- `on_scroll_wheel`: the elements around this one don't scroll.
- `on_key_down`: tab doesn't move the focus, and in an input's own handler, the
  input doesn't get the key. Key bindings run before `on_key_down`, so it can't
  stop those.
- `on_click` comes before `on_mouse_up`, because both are the release of the
  button. Stopping it skips `on_mouse_up`, on the same element too.

**Re-rendering.** The window re-renders after a handler runs, unless the
handler returns `false`. Do that in frequent events that changed nothing:

```lua
on_mouse_move = function(ev)
  local cell = math.floor(ev.x / 20)
  if cell == current then return false end  -- nothing to redraw
  current = cell
end
```

In a [component](#components), only the component re-renders.

Only `false` counts, not `nil`. `gpui.api` calls made by the handler still take
effect. An error is printed to stderr, and the window re-renders. `on_drag` is
the exception: its return value is the drag's value, and it always re-renders.

**Focus.** Keys go to the focused element, then to its ancestors. With nothing
focused, no element gets them, not even the window's root. Clicking a
`focusable` element focuses it, and so does `gpui.api.focus(win, id)`. The very
next key already goes to the new element. If the window doesn't show the
element yet, it gets the focus with the next render, so `focus` may be called
right after `open_window`, or together with the state change that makes the
element appear. Focus follows the element's `id`, and is lost when a render
leaves the element out. An element in a scrolling `div` (`overflow_*_scroll`,
components in between included) that gets the focus, by tab, click or `focus`,
scrolls into view: the `div` moves as little as it takes, or shows the top of
an element taller than the `div`. This works for `div`s and inputs.

```lua
gpui.ui.div({ id = "name", focusable = true,
  style = { border_1 = true, border_color = 0x45475a, focus = { border_color = 0x89b4fa } },
  on_key_down = function(ev)
    if ev.key == "backspace" then name = name:sub(1, -2)
    elseif ev.key_char and not ev.modifiers.cmd then name = name .. ev.key_char end
  end }, { name })
```

**Tab order.** Tab and shift-tab move the focus through the window's
`focusable` elements and inputs, and around at the ends; with nothing focused,
to the first or last one. The order is that of the tree. `tab_index` changes
it: elements with a lower number come first, negative ones included (unlike in
HTML), and equal numbers keep the order of the tree. With `tab_stop = false`,
tab skips an element, but it can still be clicked and focused. A list builds
its rows as they scroll into view, so only the rows drawn take part: tab goes
on to the element after the list instead of scrolling it. To walk through the
rows, bind keys that call `gpui.api.scroll_to` and `gpui.api.focus`. A key binding of `tab` wins, and so does an
`on_key_down` that stops the event.

**Focus events.** When the focus moves, `on_blur` of the old element runs before
`on_focus` of the new one, both after the next frame is drawn. An element that a
render leaves out gets its `on_blur` too. When the window stops being the active
one, the focused element gets `on_blur`, and `on_focus` when it is active again.

## Layout

A few elements that put others in their places, so that you rarely need flex keys:

```lua
local ui = gpui.ui

local function person(p)
  return ui.row({ gap = 3, padding = 2 }, {
    avatar(p),
    ui.column({ grow = true }, {
      ui.text(p.name, { style = { truncate = true } }),
      ui.text(p.email, { style = { text_xs = true, text_color = "@muted" } }),
    }),
    ui.button({ label = "Call", on_click = function() call(p) end }),
  })
end
```

| Element | |
| --- | --- |
| `row` | Children side by side, centered from top to bottom. |
| `column` | Children below each other, as wide as the column. |
| `grid` | Children in `columns` of the same width (default 2). `style = { col_span = 2 }` makes a child wider. |
| `overlay` | Children on top of each other. The first gives the size; the others go to `align`: `"center"` (default), `"top"`, `"bottom_right"` and so on. |
| `scroll` | A column that scrolls. `axis = "x"` makes it a row, `"both"` scrolls both ways. `stick_to_end = true` is for chats and logs, see below. |
| `center` | Children in the middle. |
| `expand` | Makes one child as large as possible, whatever it is. Use it for lists, tables, split panes and components. |
| `spacer(size?)` | Room between two children: `size`, or all that is left. |
| `divider(opts?)` | A line: it stands in a row and lies in a column. `style = { bg = "@accent" }` changes its color. |

`scroll`, `center` and `expand` take the room that is left, unless they have a size or `grow`. With
`fill = false` they are as small as what is in them.

The options mean the same in all of them:

| Option | |
| --- | --- |
| `gap` | Between the children. (Not in `overlay` and `expand`.) |
| `padding`, `padding_x`, `padding_y` | Around them. |
| `align` | Across the axis: `"start"`, `"center"`, `"end"` or `"stretch"`; in a row also `"baseline"`. |
| `justify` | Along the axis: `"start"`, `"center"`, `"end"`, `"between"`, `"around"` or `"evenly"`. |
| `wrap` | A `row` goes on in a new line when it is full. |
| `width`, `height` | A fixed size, which doesn't shrink. |
| `grow` | Takes the room that is left along the parent's axis. `grow = 2` takes twice as much as `grow = true`. |
| `fill` | Takes all the room there is, in both directions. |

Lengths are those of styles: `2` is 8 pixels, and `"2px"` and `"50%"` work, too.
[Element options](#events) such as `id`, `on_click` and `tooltip` work as on a `div`, and
`style` goes over everything, so it is the place for colors, borders and rounded corners.

Without options, pass only the children: `ui.center("Loading…")`. The children can also be
in the same table as the options: `ui.row({ gap = 2, a, b })`. Leave one out with `false`
(`show and a or false`): a `nil` ends the list.

The frame of a typical app:

```lua
ui.column({
  ui.row({ gap = 2, padding = 2, ui.text("Mail"), ui.spacer(), search() }),
  ui.divider(),
  ui.row({ grow = true, align = "stretch" }, {     -- "stretch": as high as the row
    ui.scroll({ id = "folders", width = "200px", padding = 2, gap = 1 }, folders()),
    ui.divider(),
    ui.expand(ui.list({ id = "mails", count = #mails, item_height = "28px", render_item = mail })),
  }),
  ui.divider(),
  ui.row({ padding_x = 2, height = "24px" }, status),
})
```

Things to know:

- Something that `grow`s can get narrower than its content, so long text in it can be cut
  off (`truncate`) and doesn't push its siblings out.
- A `scroll` needs a parent with a height of its own, such as the window, or one that
  grows. Give it an `id` if elements before it come and go, so that it keeps its position.
- `ui.scroll({ id = "chat", stick_to_end = true }, messages)` starts at the bottom and stays there
  when messages are added or grow, or the area gets smaller. If the user scrolls up, it stays where
  they are, until they scroll back to the bottom or you call `gpui.api.scroll_to(win, "chat", "end")`,
  for instance when they send a message. See `examples/chat.lua`.
- Clicks go through the empty parts of the upper children of an `overlay`.
- For what floats over other elements, use [popups](#popups) and [dialogs](#dialog), and
  [split panes](#split-panes) where the user moves the border.

They cost less than a `div` with a style table, and a little more than one with a prepared
[`gpui.style`](#shared-styles) (see [docs/perf.md](docs/perf.md)). Use `div` for anything else, such as absolute positions; both mix freely.
`examples/layout.lua` shows them all.

## Widgets

```lua
local volume, muted = 40, false

gpui.ui.button({ label = "Save", variant = "primary", on_click = save })
gpui.ui.checkbox({ label = "Mute", checked = muted, on_change = function(on) muted = on end })
gpui.ui.slider({ value = volume, on_change = function(value) volume = value end, disabled = muted })
```

`examples/widgets.lua` shows them all. What they have in common:

- **You hold the value.** A widget shows the value you pass, and tells you with
  `on_change(new)` what the user wants. Store it, and the next render shows it. If you
  don't, nothing changes on screen. Only the text field keeps its own text, as
  [every input](#text-input) does. Like all handlers, `on_change` re-renders unless it
  returns `false`. Its second argument is the event.
- **They take the [element options](#events)** as well, such as `id`, `tooltip`,
  `tab_index` or `key_context`. A wrong or unknown option is an error at your line.
- **`style`** goes over the widget's own, key by key: `style = { w = "full" }`. All
  colors are those of the [theme](#themes), so change them there to change every widget.
- **Keyboard**: they are in the tab order, and show a ring when the focus came by
  keyboard. Your [key bindings](#key-bindings) win over their keys, and so does your
  own `on_key_down` if it stops the event.
- **`disabled = true`** makes one pale. It gets no focus and calls no handler, and
  clicks on it don't reach the elements around it. Its `tooltip` still works.
- In a flex column, they stretch to its width like any element. `items_start = true`
  on the column keeps them small.

A click on a button in a clickable row also clicks the row, as with any
element. Stop that with `ev:stop_propagation()`.

### Button

| Option | |
| --- | --- |
| `label` | A string or an element. |
| `icon` | The path of an SVG file, drawn in the color of the text, or an element. Without a `label`, the button is square; give it a `tooltip`. |
| `variant` | `"default"`, `"primary"` (the main action), `"danger"` or `"ghost"` (no background until the mouse is over it). |
| `size` | `"sm"`, `"md"` (default) or `"lg"`: 24, 32 or 40 pixels high. |
| `on_click(ev)` | A click, or enter or space. |
| `disabled` | |

A button needs a `label` or an `icon`. Clicking one focuses it; `focusable = false`
leaves the focus where it is, for example in a text field.

### Checkbox and switch

| Option | |
| --- | --- |
| `checked` | Whether it is on. |
| `label` | A string or an element, to the right. Clicks on it count. |
| `on_change(checked, ev)` | Clicked, or toggled with enter or space. Gets the opposite of `checked`. |
| `indeterminate` | Only `gpui.ui.checkbox`: `true` shows a dash, for "some of them". `on_change` still gets the opposite of `checked`. |
| `disabled` | |

### Radio group

```lua
gpui.ui.radio_group({
  value = plan,
  options = { "Free", { value = "pro", label = "Pro" }, { value = "team", label = "Team", disabled = true } },
  on_change = function(value) plan = value end,
})
```

An option is a string or number, or `{ value, label, disabled }`. `value` is the chosen
one, or `nil`. The group is one tab stop; the arrow keys move the choice, around at the
ends and past disabled options, and space takes the first if there is none. For a row,
pass `style = { flex_row = true }`. `disabled = true` disables all.

### Slider

| Option | |
| --- | --- |
| `value` | Required, a number. |
| `min`, `max`, `step` | Default 0, 100 and 1. |
| `on_change(value, ev)` | For every new step while the user drags. Also after a click on the track and for keys: arrows (a step), page up and page down (ten), home and end. |
| `disabled` | |

It is as wide as its parent; `style = { w = 64 }` changes that. Don't change its
horizontal padding, from which it computes where the mouse is; use margins.

### Progress

`gpui.ui.progress({ value = 30, max = 100 })` is a bar. `max` is 100 by default, and
`color` is `"@accent"`. Without a `value`, a piece of the bar moves back and forth, for
work of unknown length. Lua doesn't run for that, but the window is drawn
anew for each frame, so leave the bar out when the work is done. It stands still if
the system is set to reduce motion.

### Text field

`gpui.ui.text_field(opts)` is [`gpui.ui.input`](#text-input) with a border, colors, and
text around it. It takes the options of an input (`value`, `placeholder`,
`on_change(ev)`, `multiline`, ...), its `id` is the input's, so `get_value` and `focus`
work, and:

| Option | |
| --- | --- |
| `label` | Above the input. |
| `hint` | Below it, in small text. |
| `error` | Shown instead of the hint, in red, with a red border. |
| `disabled` | Shows `value`, which can't be edited, selected or focused. |
| `style`, `input_style` | For the whole, and for the input in it. |

### Dropdown

```lua
gpui.ui.dropdown({
  value = fruit, placeholder = "Choose a fruit",
  options = { "Apple", { value = "pear", label = "Pear" }, { value = "fig", label = "Fig", disabled = true } },
  on_change = function(value) fruit = value end,
})
```

Shows the chosen value, and opens a list to choose another. `options`, `value` and
`on_change` are those of the [radio group](#radio-group); `placeholder` is shown while no
option has the `value`. A click, enter, space, up or down opens the list. In it, the arrows,
home, end, page up and page down move, typing goes to the option that starts with those
letters, enter or space chooses, and escape or tab closes. Long lists scroll.

[`gpui.ui.select`](#command-line-and-pickers) is something else: a picker with a filter over
the whole window, which any code can open. Use that for long lists that one searches.

### Menu button

`gpui.ui.menu_button({ label = "Add", items = { ... } })` is a [button](#button) that opens
a menu. It takes the options of a button except `on_click`, and `items`, as in
[context menus](#context-menus): a list, or a function that returns one when the menu opens.

### Dialog

```lua
asking and gpui.ui.dialog({
  title = "Move 3 files to the trash?",
  content = "You can put them back from there.",
  on_close = function() asking = false end,
  buttons = {
    { label = "Cancel" },
    { label = "Move to trash", variant = "danger", default = true,
      on_click = function() asking = false; trash(files) end },
  },
})
```

A box over the dimmed window, for as long as `render` returns it. It can be anywhere in the tree.

| Option | |
| --- | --- |
| `on_close(reason)` | Required. `"escape"`, or `"button"`: one without an `on_click`. The dialog stays until you leave it out. |
| `title`, `content` | A string or an element. Content that is too high for the window needs an `overflow_y_scroll` of its own. |
| `buttons` | From left to right: `{ label, on_click, default, variant, disabled, id }`. Enter presses the `default` one, unless a button has the focus and was chosen with tab. |
| `width` | `"420px"`. Never wider than the window. |
| `focus` | The `id` of the element that gets the focus, such as a text field. |
| `style`, `id` | `style` is for the box. |

The window behind it gets no mouse and no keys, tab stays inside, and the focus goes back
afterwards. A click outside does nothing.

*Which dialog?* [`gpui.dialog.message`](#dialogs) shows the system's message box: for a
question with a few buttons it is one call, and looks as users know it. It can only show
text. Use `gpui.ui.dialog` for anything else: fields, lists, your own colors.

### Tabs

```lua
gpui.ui.tabs({
  value = page, on_change = function(value) page = value end,
  tabs = {
    { value = "notes", label = "Notes", icon = "icons/note.svg" },
    { value = "tasks", label = "Tasks", disabled = true },
  },
})
```

The bar only: show the content of `page` below it yourself. A tab is `{ value, label, icon,
disabled, closable, tooltip }`. With `on_close(value)`, tabs have a close button, and a click
with the middle button closes, too; `closable = false` exempts a tab. The bar is one tab stop. The
left and right arrows, home and end change the tab. If they don't fit, the bar scrolls, and the
current tab is kept in view.

### Split panes

```lua
gpui.ui.split({
  size = width, on_change = function(size) width = size end,
  first = sidebar(), second = editor(), min_first = 160,
})
```

| Option | |
| --- | --- |
| `first`, `second` | The panes. |
| `axis` | `"row"` (side by side, default) or `"column"`. |
| `size` | Of the first pane: pixels, or a share such as `"40%"`, which grows with the window. Default `"50%"`. The second pane gets the rest. |
| `on_change(size, ev)` | The user moved the divider. `size` is of the kind that you pass. Without it, the divider is fixed. |
| `min_first`, `min_second` | Pixels, 40 by default. |
| `gap` | Room between the panes, in pixels, instead of a line. |

It fills its parent. The divider can have the focus, and the arrow keys move it. Put a split
in a pane of another for more than two.

### Table

```lua
gpui.ui.table({
  columns = {
    { key = "name", title = "Name" },
    { key = "size", title = "Size", width = 90, align = "right" },
  },
  rows = files, selected = current,
  on_select = function(i) current = i end,
  on_activate = function(i) open(files[i]) end,
  sort = sort, on_sort = function(key, desc) sort = { key = key, desc = desc }; sort_files() end,
  row_options = function(file, i)
    return { context_menu = function() current = i; return file_menu(file) end }
  end,
})
```

It fills its parent, and builds only the rows in view, so 100,000 are fine.

| Option | |
| --- | --- |
| `columns` | See below. |
| `rows` | A list of any values. Or `count` and `get_row(i)`, which is called for the rows in view. |
| `selected`, `on_select(i, ev)` | The number of a row. A click or a key selects one: up, down, page up, page down, home, end. When it changes, the row scrolls into view. |
| `on_activate(i, ev)` | A double click, or enter. |
| `sort`, `on_sort(key, desc, ev)` | `{ key, desc }`: which column shows the arrow. A click on a title calls `on_sort`. *You* sort the rows. |
| `on_resize(key, width, ev)` | The user drags the edge of a column. Pass the new `width` in `columns`. |
| `row_options(row, i)` | [Element options](#events) for a row, such as `context_menu`, `tooltip` or `style`. |
| `row_height` | Pixels, 28 by default. |
| `empty` | Shown if there are no rows. |

A column has a `key`: the cell shows `row[key]`. Or build it with `cell(row, i)`. `title` is the
key by default. `width` is in pixels; columns without one share the room that is left, by
`flex` (1) and with at least `min_width` (40). `align` is `"left"`, `"center"` or `"right"`, and
`sortable = false` excludes a column from `on_sort`.

`gpui.api.scroll_to(win, id, i)` works with the table's `id`. There is no horizontal scrolling,
and the keyboard doesn't reach the header.

### Popups

Menus, dropdowns and dialogs float over the window. For anything else that should, give
an element a `popup`:

```lua
gpui.ui.button({
  id = "filter", label = "Filter", on_click = function() open = not open end,
  popup = open and { content = filter_form(), on_close = function() open = false end },
})
```

It is there for as long as `render` returns it, and nothing clips it: not the edge of a
scrolling parent, a list or a cached component.

| Key | |
| --- | --- |
| `content` | A string or an element. |
| `on_close(reason)` | Required. The user wants it closed: `"escape"`, `"outside"` (a click there), or `"inactive"` (another window became active). |
| `side`, `align` | `"bottom"` (default), `"top"`, `"left"` or `"right"`, and along that side `"start"` (default), `"center"` or `"end"`. It opens on the other side if there is no room, and stays inside the window. |
| `x`, `y` | Its top left corner in the window, instead. |
| `match_width` | `true`: at least as wide as the element. |
| `focus` | The `id` of the element in it that gets the focus. `false` leaves the focus where it is. |
| `style` | Of the box, over its own. |

- **A click outside** only closes it, as with menus on macOS: what is under the mouse isn't
  clicked. (So the button above gets no click while the popup is open, and doesn't open it again.)
- **Keys.** Tab stays inside. Escape closes the top one, before any key binding. The focus goes
  back to where it was, unless you moved it.
- **When the element goes away**, its popup does, too, without `on_close`: if you stop
  rendering it, its component unmounts, or its list row scrolls out of view.
- Write `popup = open and { ... }` with `open` being `false` rather than `nil`: with `false`,
  the element is prepared for it, and the popup goes in the same frame.
- Popups can be in popups and dialogs. A menu or a picker is above all of them, and there is
  only one: opening another replaces it. Only the topmost of all gets the keys.
- A hot reload leaves open menus alone; popups and dialogs show what the new `render` returns.
- They don't work in a `tooltip` or in the element that is dragged by `on_drag`.

### Context menus

```lua
gpui.ui.div({
  context_menu = {
    { label = "Open", rhs = "Open", keys = "cmd-o" },
    { label = "Wrap lines", checked = wrap, rhs = toggle_wrap },
    "-",
    { label = "Move to", items = { { label = "Archive", rhs = archive } } },
  },
}, { "Right click here" })
```

The option works on every element, with a right click, and on macOS also with ctrl and a
click. The items are those of the [menu bar](#menus), so one table can serve both. The innermost element with a menu
shows it. Instead of a list, pass a function that returns one, or `nil` for no menu:

- It runs at the click, so rows of a list cost nothing until then, and the items are up to date.
- It gets the event, and can select the row first. If it returns items, the view re-renders.

`gpui.menu.popup(items, { win?, x?, y? })` opens a menu from code: at the mouse, or with its
corner at `x` and `y`.

Up, down, home, end and letters move in a menu, right and left open and close a submenu, enter or
space chooses, escape closes. `keys` are only shown here: bind them with `gpui.keymap.set`,
or have the item in the menu bar, too. `role` items such as `"copy"` work on the input that had the focus.
An open menu keeps the items it was opened with.

### Your own

A widget is a function that returns elements, or a [component](#components) if it has state of
its own. `focusable`, `focus_ring`, `on_key_down`, `on_mouse_drag` and `tooltip` are what
the built-in ones use:

```lua
local function divider(on_move)
  return gpui.ui.div({
    style = { w = 1, h = "full", cursor = "col_resize", hover = { bg = "@focus" } },
    on_mouse_drag = function(ev)
      if ev.phase == "start" then ev:stop_propagation() end   -- the elements around it aren't clicked
      on_move(ev.x)
    end,
  })
end
```

## Text input

```lua
local draft = ""

gpui.ui.input({
  id = "name", value = draft, placeholder = "Your name",
  style = { w = 64, px = 2, border_1 = true, focus = { border_color = 0x89b4fa } },
  on_change = function(ev) draft = ev.value end,
  on_submit = function(ev) greet(ev.value); draft = "" end,   -- enter; empties the input
})
```

`gpui.ui.input(opts)` is a bare text field, of one line unless `multiline = true`; you
style it. [`gpui.ui.text_field`](#text-field) is one with looks, a label and a hint. It
takes the [element options](#events), and:

| Option | |
| --- | --- |
| `value` | The text (a string or number), see below. |
| `placeholder` | Shown while the input is empty, in the theme's `muted` color, or if the text has a color of its own, in that one, dimmed. |
| `on_change(ev)` | The user edited the text. `ev.value` is the new text. |
| `on_submit(ev)` | Enter was pressed. `ev.value` is the text. Without this handler, enter goes to the ancestors' `on_key_down`. With `multiline`, it is cmd-enter (ctrl-enter outside macOS). |
| `multiline` | `true`: the text can have more than one line, see below. |
| `rows` | The height of a `multiline` input, in lines of text. Default 3. |

**Who holds the text.** The input does, for as long as renders include its
`id`. `value` is the initial text. After that, a `value` that differs from the
last one *you passed* replaces the text; passing the same one again changes
nothing. So both of these work:

- *Uncontrolled*: leave `value` out, or pass a constant. Read the text in the
  handlers or with `get_value`.
- *Controlled*: store `ev.value` in `on_change` and pass it as `value`, as
  above. Assigning to the variable then changes the input.

To reject or rewrite what the user typed, call `set_value` in `on_change`.
Passing the previous `value` again doesn't undo the edit, since it isn't new.

`gpui.api.get_value(win, id)` returns the text, or `nil` if the latest render
had no such input. `gpui.api.set_value(win, id, text)` replaces it. Neither
`set_value` nor `value` calls `on_change`. Like `focus`, `set_value` works on
an input that the next render adds (as does `scroll_to` with a list). The call
waits for a frame rendered after it, and is an error only if that frame has no
such element. Tabs become spaces, and so do line breaks,
except in a `multiline` input.

**More lines.** In a `multiline` input, enter adds a line, and long lines wrap.
It is `rows` lines high, or as high as its `style` says (`h`, `flex_1`), and
scrolls when the text is longer. Up and down move between the lines, and page
up and page down by a page; past the first or last line they go to the start or
end of the text. Home and end go to the edges of the line, and with ctrl (or
cmd-up and cmd-down on macOS) to those of the text.

```lua
gpui.ui.input({ id = "notes", multiline = true, rows = 5, style = { w = "full" },
                on_submit = function(ev) save(ev.value) end })
```

**Undo.** `cmd-z` undoes and `cmd-shift-z` redoes the user's edits (ctrl outside
macOS, where `ctrl-y` also redoes), and both call `on_change`. What is typed, or
deleted, in one go is one step; moving the cursor or a pause of a second starts
the next. Text that Lua sets (`set_value`, or a different `value`) ends the
history, so undo never brings back another document's text. Echoing `ev.value`
back as `value` doesn't.

**Keys.** Typing (with input methods), arrows, home and end, backspace and
delete, all with shift to select; `cmd-a`, `cmd-c`, `cmd-x`, `cmd-v` (ctrl
outside macOS); by word with alt (ctrl outside macOS); and on macOS, to the
edge with cmd, `ctrl-a` and `ctrl-e`. Drag to select, double-click for a word,
triple-click for the line.

An input is always `focusable`; `gpui.api.focus(win, id)` puts the cursor in
it. The keys it handles don't reach its ancestors' `on_key_down`, but its own
`on_key_down` sees them, and can keep them from the input with
`ev:stop_propagation()`. All others bubble, up and down included unless the
input is `multiline`. The text
takes the input's text styles. An input has no width of its own: give it `w` or
`flex_1` in a flex row.

A key binding beats typing: a global binding of plain `j` makes `j`
untypable. Inputs have `"Input"` in their `key_context`, so bind such keys in
`"App && !Input"`, with `key_context = "App"` on the root element. Bindings in
the context `"Input"` apply only in inputs.

## Lists

```lua
gpui.ui.list({
  id = "rows", count = #rows, item_height = "24px",
  style = { flex_1 = true },
  render_item = function(i) return gpui.ui.div({ style = { px = 2 } }, { rows[i] }) end,
})

gpui.api.scroll_to(win, "rows", #rows)
```

`gpui.ui.list(opts)` is a vertical list on gpui's `uniform_list`. It stays fast
with 100,000 rows, because it calls `render_item` only for the visible ones. It
takes the [element options](#events), and:

| Option | |
| --- | --- |
| `count` | Required. The number of rows. |
| `render_item(i)` | Required. Returns row `i` (from 1): an element, a string, or `nil` for an empty row. |
| `item_height` | The height of every row: a length, as in styles. By default, all rows get the height of row 1. |

- Give the list a height (`h`, `flex_1`, `size_full`): it doesn't grow with its
  rows, so without one it shows nothing.
- `render_item` runs after `render` returned, for each row a frame needs. The
  rows are kept until the next `render`. Row 1 is always built, visible or not, to measure it. Keep `render_item` free of
  side effects.
- The list keeps its scroll position under its `id`.
- A row that scrolls out of view is gone, and so are the focus and text of an
  input in it. Keep that text in Lua (`on_change` and `value`).
- An error in `render_item` is printed to stderr, once per frame, and shown in
  the row.

`gpui.api.scroll_to(win, id, index, opts?)` scrolls to a row; an `index` past
the end means the last row. `opts.align` is `"nearest"` (the default: scroll as
little as possible, not at all if the row is visible), `"top"`, `"center"` or
`"bottom"`. It takes effect with the next render, so you can add a row and
scroll to it in the same handler. With `"start"` or `"end"` as the `index` it goes to the
top or the bottom, and that also works for a `gpui.ui.scroll` and every other element
that scrolls (`overflow_y_scroll`), by its `id`.

## Key bindings

```lua
gpui.keymap.set("global", "cmd-s", "Save", { desc = "Save the file" })   -- a user command
gpui.keymap.set("global", "ctrl-k ctrl-c", function() log = {} end)      -- a sequence
gpui.keymap.set("Editor", "escape", function() editing = false end)      -- only inside key_context "Editor"
gpui.keymap.del("global", "cmd-s")
gpui.keymap.list()   -- { { context, keys, rhs, desc }, ... }
```

- `keys` is one or more keystrokes separated by spaces: modifiers (`cmd`,
  `ctrl`, `alt`, `shift`, `fn`, or `secondary`, which is cmd on macOS and ctrl
  elsewhere), then a key, joined by `-`.
- `context` is `"global"`, or matches the `key_context` of the focused element
  and its ancestors. gpui's expressions work: `"Editor && mode == insert"`,
  `"Panel > List"`, with `key_context = "Editor mode=insert"`.
- `rhs` is a function called without arguments, or a user command, optionally
  with arguments (`"Open a.txt"`). The command is looked up when the key is
  pressed.
- `opts`: `desc`, and `input`. With `input = false`, the binding doesn't apply
  while an input has the focus, so the key can be typed there.
- Setting the same context and keys again replaces the binding. `del` of a
  binding that doesn't exist is an error.
- A binding with a context beats a global one, and an inner context beats an
  outer one. A bound key does not reach `on_key_down`, nor does a bound `tab`
move the focus.
- If a binding is also the start of a longer one, it runs after a second
  without the next key.
- Bindings work in every window of the app, including a Rust host's own. Every
  Lua window re-renders afterwards, unless `rhs` returns `false`.

## Menus

`gpui.menu` is the application's menu bar. An app that sets none gets a default
one, with Hide and Quit, an Edit menu for the inputs, and a Window menu. To add
to it:

```lua
gpui.menu.set({
  gpui.menu.default("app"),
  { label = "File", items = {
    { label = "New Window", rhs = "NewWindow", keys = "cmd-n" },    -- a user command
    { label = "Save", rhs = save },                                 -- shows the key bound to `save`
    "-",                                                            -- a separator
    { id = "recent", label = "Open Recent", items = {
      { label = "a.txt", rhs = "Open a.txt" },
    } },
  } },
  gpui.menu.default("edit"),
  { label = "View", items = {
    { id = "wrap", label = "Wrap Lines", checked = true, rhs = function(win) toggle_wrap(win) end },
  } },
  gpui.menu.default("window"),
})
gpui.menu.update("wrap", { checked = false })
```

| Function | |
| --- | --- |
| `gpui.menu.set(menus)` | Replaces the whole menu bar. |
| `gpui.menu.update(id, changes)` | Changes fields of the item or menu with that `id`: `label`, `rhs`, `keys`, `items`, `checked`, `disabled`. |
| `gpui.menu.get() -> menus?` | What is set, as new tables that you can change and `set` again. `nil` while `init.lua` runs: the default menus come after it. A plugin that adds a menu starts from `gpui.menu.get() or gpui.menu.default()`. |
| `gpui.menu.popup(items, opts?)` | Opens a menu in a window, see [Context menus](#context-menus). |
| `gpui.menu.default(name?)` | The default menus as new tables, or one of them: `"app"`, `"edit"` or `"window"`. |

An item has a `label` and one of:

- `rhs`: a function, or a user command with its arguments, as in
  [key bindings](#key-bindings). A function gets the active window, or `nil`:
  a menu can be used while no window is open, or all are minimized. Every
  window re-renders afterwards, unless it returns `false`.
- `items`: a submenu.
- `role`: something built in, with a label and a key of its own that you can
  replace. `"hide"`, `"hide_others"`, `"show_all"`, `"quit"`; `"undo"`, `"redo"`, `"cut"`,
  `"copy"`, `"paste"`, `"select_all"`, which are greyed out unless an input has
  the focus; `"minimize"`, `"zoom"`, `"close"` for the active window.

`checked`, `disabled`, `id` and `keys` are optional. A disabled menu has all its
items greyed out. `false` in a list is skipped, so `cond and { ... }` works.
Mistakes are errors that name the item: `menus[2].items[3] ("Save")`.

**Shortcuts.** An item shows its `keys`, or else the key of a `"global"` binding
with the same `rhs` (the same function, or the same command and arguments). That
follows later calls of `gpui.keymap.set` and `del`.

- *The window comes first.* A key reaches the menu bar only if nothing in the
  window handled it: no binding, no `on_key_down` that calls
  `ev:stop_propagation()`, no input that edits with it. So a key never runs both a
  binding and an item, and your own binding for `cmd-w` or `cmd-c` wins. But an
  `on_key_down` that acts on `cmd-w` without stopping it also closes the window.
- An item doesn't show a key that a global binding uses for something else.
- A binding with a context or with `input = false` is not shown by itself, because
  the menu would make the key work everywhere. If that is what you want, give the
  item the same `keys`: the binding runs where it applies, the item elsewhere.
- `keys` is a single key with `cmd` or `ctrl`, or a function key. Other bindings
  work, but no menu shows them.

**Close and Quit** ask `on_close_request`, like the window's close button. Quit
(`cmd-q`) asks the windows one after the other. If one refuses, the app keeps
running with all its windows, and that window comes to the front. If the user
then agrees to close it, they have to choose Quit again for the other windows.
`gpui.api.quit()` asks nobody, and neither do Quit in the Dock and logging out: gpui
doesn't let an app refuse those.

**Notes.**

- macOS shows the app's name in place of the first menu's label, and adds some
  items of its own to menus called "Edit" and "Window" (dictation, the open windows).
- The check marks don't update themselves: call `gpui.menu.update` when the state
  changes. A change rebuilds the menu bar, so don't do it many times a second.
- In a Rust app that [embeds](#embedding) LuaGPUI with `attach`, the host's menus
  stay unless Lua calls `gpui.menu.set`, which replaces all of them.
- Only macOS shows the menu bar, and only there do its shortcuts work.

## Command line and pickers

LuaGPUI can draw a command line, a command palette and pickers over any window.
Your `render` has nothing to do with it, and nothing is bound until you ask:

```lua
gpui.cmdline.setup()                          -- ":" opens the command line
gpui.palette.setup({ key = "cmd-shift-p" })   -- a list of all commands

gpui.api.create_user_command("Theme", function(ev) set_theme(ev.args) end, {
  desc = "Change the colors",
  complete = function(arglead, cmdline)
    local found = {}
    for _, name in ipairs({ "dark", "light" }) do
      if name:find(arglead, 1, true) == 1 then found[#found + 1] = name end
    end
    return found
  end,
})
```

**The command line** appears at the bottom of the window. Type a
[user command](#lua-api) with its arguments; enter runs it.

- Tab completes the command's name, whatever its case, and then its arguments
  with the command's `complete(arglead, cmdline)`. `arglead` is the word being
  typed (what follows the last space) and `cmdline` the line so far. As in
  Neovim, the strings it returns are used as they are, so return only those that
  match. Each replaces `arglead`. If there are several, a menu shows them, and
  tab, shift-tab, up and down go through them. Text is completed at the end of
  the line, wherever the cursor is.
- Up and down (or `ctrl-p` and `ctrl-n`) go through the earlier lines that start
  like the typed text. They are in `gpui.g.cmdline_history` (the latest last,
  200 at most), so they survive a [hot reload](#hot-reload), but not the app.
- If the command fails, or there is no such command, the message appears above
  the line, which stays open so you can correct it. Lua errors also go to
  stderr, with their traceback. An error after the command has returned, in a
  timer or a coroutine, goes only there.
- Escape closes it, and so does backspace in an empty line, or a click elsewhere.

`gpui.cmdline.setup({ key?, context?, prefix? })` binds a key (`":"` by default)
in a [context](#key-bindings) (`"global"`). While an input has the focus, the
key is typed instead. `gpui.cmdline.open({ win?, prefix?, text? })` opens the
command line from code, with `text` in it.

**The palette** lists the commands with their `desc` and the keys bound to them
(bindings whose `rhs` is just the command's name). It is a picker, see below.
Enter runs the selected command without arguments. If that fails, the command line opens with
the message and the command, ready for its arguments. `gpui.palette.setup({
key?, context? })` binds `secondary-shift-p` by default, and
`gpui.palette.open({ win?, prompt? })` opens it.

**Pickers.** `gpui.ui.select(items, opts, on_choice)` works like
`vim.ui.select`:

```lua
gpui.ui.select(buffers, {
  prompt = "Switch to",
  format_item = function(b) return { text = b.name, desc = b.path, hint = b.modified and "+" } end,
}, function(buffer, index)
  if buffer then show(buffer) end   -- nil: cancelled
end)
```

`format_item` returns a string, or a table with `text`, `desc` (dimmed) and `hint`
(at the right edge). The default is `tostring`. Typing filters the items: the
characters of each word must appear in `text` in that order, or the word in
`desc`. The best matches come first. Up, down, tab, page up and page down move, enter
or a click chooses, escape or a click elsewhere cancels.

`gpui.ui.input_prompt({ prompt?, default?, complete?, win? }, on_confirm)` asks
for a line of text at the bottom of the window and calls `on_confirm(text)`, or
`on_confirm(nil)` if the user cancelled.

In a [coroutine](#async), wait for either one with `gpui.async.await`:

```lua
local item = gpui.async.await(function(resume) gpui.ui.select(items, {}, resume) end)
```

**All of them.** They have the colors of the [theme](#themes). `win` defaults to the active window. A window shows one at a
time: opening another one cancels the first, as does closing the window. While
one is open, it gets the mouse, and the keys it uses don't reach your bindings.
When it closes, the focus goes back to the element that had it, unless the
callback or the command moved it with `gpui.api.focus`. After a callback or a
command, every Lua window re-renders, unless it returned `false`. An open one
survives a hot reload, and then runs the new version of a command.

A Rust host turns them on the same way, with
`rt.exec_lua("gpui.cmdline.setup() gpui.palette.setup()", cx)`.

## Async

All Lua runs on gpui's main thread. Async work is started from Lua, happens
elsewhere (gpui's timer, a background thread), and comes back to the main
thread to call Lua. Nothing blocks the UI.

**Re-rendering.** After every async callback, every open Lua window
re-renders, then what the callback queued runs. A callback can't know which
window shows the state it changed, so all of them redraw. gpui coalesces
redraws into the next frame, so this costs at most one `render` per window per
frame, however many callbacks run. A callback that returns `false` re-renders
nothing. For a coroutine, each resumed step counts as a callback: the last step
can return `false`, the others always re-render the windows, since what they
did to plain variables can't be seen. In a [component](#components), use
`self:async`, `self:timer`, `self:system` and `self:wrap`, which re-render only
that component.

**Timers.** `gpui.uv.new_timer()` returns a timer handle, as in Neovim:

```lua
local t = gpui.uv.new_timer()
t:start(1000, 500, function() ticks = ticks + 1 end)  -- after 1 s, then every 500 ms
t:stop()        -- stops it; start can be called again
t:close()       -- stops it for good; start is then an error
t:is_active()   -- true while started (a fired one-shot is inactive)
t:is_closing()  -- true after close
```

`t:start(timeout_ms, repeat_ms, fn)`: `repeat_ms = 0` fires once. Starting a
started timer replaces its schedule. Like luv, a started timer keeps running
even when nothing references its handle, so stop or close it. Timers stop when
the app quits. An error in `fn` is printed to stderr, and a repeating timer
keeps going.

**Processes.** `gpui.system(cmd, opts?, on_exit?)` runs `cmd`, a list such as
`{ "git", "status" }` (no shell: use `{ "sh", "-c", "..." }` for one). It
returns at once. `on_exit(result)` is called on the main thread when the
process exits, with `result = { code, signal, stdout, stderr }`. `code` is the
exit status (0 if a signal killed it), `signal` the signal number (0 if none).
`stdout`/`stderr` are strings, or `nil` when they were streamed or discarded.

| `opts` key | |
| --- | --- |
| `cwd` | Working directory. |
| `env` | `{ NAME = "value" }` added to the environment. |
| `clear_env` | `true`: the process gets only `env`. |
| `text` | `true`: `\r\n` becomes `\n` in the output. |
| `stdin` | A string written to the process's stdin (else stdin is empty). |
| `stdout`, `stderr` | `true` (default): collect into the result. `false`: discard. A function `fn(err, data)`: called on the main thread for every chunk as it arrives, and with `data = nil` at the end. `err` is `nil` unless reading failed. |
| `timeout` | Milliseconds; then the process is killed and `code` is 124. |
| `on_error` | `fn(err)`: receives a start failure instead of a throw. See below. |

The returned object has `obj.pid`, `obj:kill()` (SIGKILL, the only signal
supported) and `obj:wait(timeout_ms?)`. `wait` returns the result. If the
process is still running, `wait` works only inside `gpui.async.run` (it yields
instead of blocking), and is an error elsewhere: blocking gpui's main thread
would freeze every window, and the result could never arrive since it is
delivered on that thread. After `timeout_ms`, `wait` kills the process (code
124). Processes still running when the app quits are killed.

**Start errors.** A process that can't be started (bad `cwd`, program not
found, not executable) throws at the caller's line with a specific message:
`cwd does not exist: <path>`, `cwd is not a directory: <path>`,
`program not found: '<cmd>'`, `permission denied (not executable?): '<cmd>'`.
Wrong arguments (unknown option, bad `cmd`) always throw. To handle a start
failure as data, pass `opts.on_error(err)`: nothing is thrown, `on_error` runs
on the main thread right after the call returns, and `gpui.system` returns a
dead object (no `pid`; `kill` does nothing; `wait()` returns `nil, err`).
`err` is `{ code, message, cmd, cwd }`: `code` is `"ENOENT"` (program or
`cwd` missing), `"EACCES"` (permission denied), `"ENOTDIR"` (`cwd` is a file)
or `"EUNKNOWN"`; `cmd` is the argument list and `cwd` is `opts.cwd` or `nil`.
`gpui.async.system` never throws for this: it returns `nil, err`.

```lua
gpui.system({ "uname", "-a" }, { text = true }, function(r)
  uname = r.code == 0 and r.stdout or r.stderr   -- the window re-renders
end)

gpui.system({ "make" }, {
  stdout = function(err, data) if data then log = log .. data end end,
}, function(r) status = r.code end)
```

**Coroutines.** `gpui.async.run(fn, ...)` runs `fn(...)` as a coroutine,
right away until its first wait. Inside it, these yield and resume on the main
thread when the work is done, so sequences read top to bottom:

| Lua | |
| --- | --- |
| `gpui.async.sleep(ms)` | Waits `ms` milliseconds. |
| `gpui.async.system(cmd, opts?) -> result` | `gpui.system`, waiting for the exit. Returns `nil, err` if the process can't start. |
| `gpui.async.await(start) -> ...` | Calls `start(resume)` and waits until `resume(...)` is called, then returns its arguments. Wraps any callback API. If `start` returns a function, it is called when the [component](#components) goes away during the wait: cancel the work there. |
| `gpui.async.running() -> bool` | True inside a `gpui.async.run` or `self:async` coroutine. |

```lua
gpui.async.run(function()
  status = "building"
  local r = gpui.async.system({ "make" })
  status = r.code == 0 and "testing" or "build failed"
  if r.code ~= 0 then return end
  gpui.async.sleep(500)
  local ok = gpui.async.await(function(resume) my_api.check(resume) end)
  status = ok and "ok" or "failed"
end)
```

Calling them outside `gpui.async.run` and a component's `self:async` is an error. An error in the coroutine
ends it and is printed to stderr with the coroutine's traceback. Don't call
`coroutine.yield` directly in one: it would never be resumed.

## File system

`gpui.fs` has file operations that don't block the UI, path helpers like
`vim.fs`, and file watching.

```lua
-- With a callback, which runs on the main thread:
gpui.fs.readdir("/usr/share", { hidden = false }, function(err, entries)
  if err then status = err.message else files = entries end
end)

-- Without one, inside gpui.async.run: yields, and returns result, err.
gpui.async.run(function()
  local text, err = gpui.fs.read(gpui.fs.normalize("~/.zshrc"))
  if not text then
    status = err.code == "ENOENT" and "No such file" or tostring(err)
    return
  end
  assert(gpui.fs.write("/tmp/copy", text))
end)

-- Blocking, for small things such as a config file at startup:
local text, err = gpui.fs.read_sync("settings.json")
```

**Operations.** They run on a background thread. The callback is always the
last argument, and `opts` can be left out. It follows the
[re-rendering rule](#async) of async callbacks; in a component, pass
`self:wrap(fn)`, or leave the callback out in `self:async`. Calling one without
a callback outside a coroutine is an error. Each has a `_sync` form (`gpui.fs.stat_sync(path, opts?)`), which blocks
the UI and returns `result, err`.

| Lua | Result |
| --- | --- |
| `gpui.fs.readdir(path, opts?, cb?)` | A list of `{ name, type, size, mtime, is_symlink }`, sorted by name (in byte order). `hidden = false` leaves out names that start with a dot. `follow = true` describes links by what they point to. |
| `gpui.fs.stat(path, opts?, cb?)` | `{ type, size, mtime, mode, is_symlink, link_target? }`. Describes what a link points to; `follow = false` describes the link itself. |
| `gpui.fs.read(path, opts?, cb?)` | The content, a string. With `max_bytes = n` it reads at most `n` bytes. A third value, `truncated`, says whether there is more: `cb(err, data, truncated)`, or `data, err, truncated`. |
| `gpui.fs.write(path, data, cb?)` | `true`. Creates the file or replaces its content. |
| `gpui.fs.mkdir(path, opts?, cb?)` | `true`. `parents = true` creates missing parents too, and accepts a directory that exists. |
| `gpui.fs.remove(path, opts?, cb?)` | `true`. Removes a file, a link (never what it points to) or an empty directory. `recursive = true` removes a directory with everything in it. |

`type` is `"file"`, `"directory"`, `"link"`, `"fifo"`, `"socket"`, `"char"`,
`"block"` or `"unknown"`. A broken link is always a `"link"`. `mtime` is in
seconds since 1970, with a fraction, and `mode` holds the permission bits
(`("%o"):format(mode)`). `size` and `mtime` of a directory entry are `nil` if
the entry can't be examined.

- Paths are used as they are: only `normalize` and `abspath` expand `~`.
  Relative paths start at the process's working directory.
- Names are the bytes on disk, which may not be valid UTF-8.
- Operations that run at the same time finish in any order. Wait for one
  before you start another that depends on it.
- Quitting doesn't wait for operations. Save with `write_sync` before
  `gpui.api.quit()`.
- Reading a fifo waits for a writer, and keeps a background thread busy
  until there is one.

**Errors.** A failure is never raised. It is a table
`{ code, message, path }`: `code` is the errno name (`"ENOENT"`, `"EACCES"`,
`"EEXIST"`, `"ENOTDIR"`, `"EISDIR"`, `"ENOTEMPTY"`, ..., or `"UNKNOWN"`),
`path` the path you passed. `tostring(err)` gives
`ENOENT: No such file or directory: /path`. Wrong arguments and unknown
options are mistakes in the program, so they do raise an error.

**Paths.** These work on the text only, except `root`, which looks for files
(and blocks).

| Lua | |
| --- | --- |
| `gpui.fs.joinpath(...)` | Joins with `/`, leaving out empty parts and doubled slashes. |
| `gpui.fs.dirname(path)`, `basename(path)` | `"/a"` and `"b"` for `"/a/b"`. As in the shell, and unlike `vim.fs`, a trailing slash doesn't count: `basename("/a/b/")` is `"b"`. |
| `gpui.fs.normalize(path)` | Expands a leading `~`, and resolves `.`, `..` and doubled slashes. |
| `gpui.fs.abspath(path, base?)` | The same, made absolute from `base` (default: the working directory). |
| `gpui.fs.parents(path)` | A list of the directories above `path`, the nearest first. |
| `gpui.fs.root(path, markers)` | The nearest directory, from `path` up, that contains one of `markers` (a name or a list, such as `{ ".git", "init.lua" }`), or `nil`. |

**Watching.** `gpui.fs.watch(path, opts?, callback)` calls `callback(paths)`
with a list of changed paths, until `handle:close()`:

```lua
local watch, err = gpui.fs.watch(dir, function(paths) refresh() end)
```

It returns `nil, err` if `path` can't be watched. A directory is watched
with its direct entries, or with everything below it if `recursive = true`.
Changes that follow each other closely come in one call, at least once a
second. The callback isn't told what happened to a path, and may get a few
changes from just before the watch started, so look at the files again. Many
editors replace a file when they save it, which can end the watch of a single
file: watch its directory instead. In a component, close it with
`self:on_cleanup(function() watch:close() end)`.

## HTTP

```lua
gpui.async.run(function()
  local res, err = gpui.http.request("https://api.example.com/items", {
    headers = { Authorization = "Bearer " .. token, ["Content-Type"] = "application/json" },
    body = gpui.json.encode({ name = "new" }),
  })
  if err then status = tostring(err) return end        -- no response
  if not res.ok then status = "HTTP " .. res.status return end
  local item, bad = gpui.json.decode(res.body)
  status = bad and tostring(bad) or item.name
end)
```

`gpui.http.request(url, opts?, cb?)` has the two forms of `gpui.fs`: with a callback
it calls `cb(err, res)` and returns a handle; without one, inside `gpui.async.run`
or a component's `self:async`, it yields and returns `res, err`.

| `opts` key | |
| --- | --- |
| `method` | Default `"GET"`, or `"POST"` with a `body`. |
| `headers` | `{ Name = "value" }`. A list of strings sends the header several times. |
| `body` | A string, sent as it is. Set `Content-Type` yourself. |
| `timeout` | Milliseconds for everything, the body included. Default 30,000. |
| `redirects` | How many to follow, default 10. With 0, the redirect itself is the response. |
| `max_bytes` | The largest body to accept, unpacked. Default 64 MiB. |
| `path` | Saves the body to this file, instead of `res.body`. |
| `on_data(chunk)` | Gets the body piece by piece as it arrives, instead of `res.body`. |
| `on_progress(received, total)` | Called about ten times a second while the body arrives, and at its end. `total` is `nil` if the server didn't say, or compresses. |

**The response** has `status`, `ok` (the status is 2xx), `body` (bytes), `headers`
and `url` (where the redirects led). A status such as 404 is a response, not an
error. Headers are found in any case (`res.headers["Content-Type"]`); in `pairs`
their names are in lower case. Repeated ones are joined with `", "`, `set-cookie`
with a line break.

**Errors** are tables `{ code, message }`, which `tostring` makes readable. Wrong
arguments, such as an address that isn't `http` or `https`, raise an error instead.

| `err.code` | |
| --- | --- |
| `ENOTFOUND` | The host name is unknown. |
| `ECONNREFUSED`, `EHOSTUNREACH`, `ENETUNREACH` | No connection. |
| `ECONNRESET` | The connection ended before the response was complete. |
| `ETLS` | No secure connection, for example a bad certificate. |
| `ETIMEDOUT` | It took too long. |
| `EFBIG` | The body is larger than `max_bytes`. |
| `EREDIRECT` | Too many redirects, or one to something else than HTTP. |
| `EPROXY`, `EPROTO` | The proxy refused; the server didn't speak proper HTTP. |
| `ECANCELED` | You cancelled it. |

With `path`, also those of `gpui.fs`, with `err.path`. Anything else is `UNKNOWN`.

**Cancelling.** `handle:cancel()` closes the connection, and the callback gets
`ECANCELED`. After the end it does nothing. A request that a component's
`self:async` waits for is cancelled when the component goes away; for the callback
form, use `self:on_cleanup(function() handle:cancel() end)`. Requests don't hold up
quitting. At most 32 run at a time, the others wait for their turn.

**Large bodies.** With `path` or `on_data`, there is no size limit and no time limit
by default. Instead, the request fails after 30 seconds of silence. (With `timeout`,
only that counts.) They apply to 2xx responses only: the text that comes with a 404 is
in `res.body`. A download goes to a hidden file next to `path` first, so a failed one
leaves an existing file as it was. If `on_data` is slow, the download waits for it.
Like any async callback, `on_data` and `on_progress` re-render all windows unless
they return `false`; wrap them with `self:wrap` in a component.

```lua
local download = gpui.http.request(url, {
  path = "/tmp/big.zip",
  on_progress = function(received, total) percent = total and 100 * received / total end,
}, function(err, res) status = err and tostring(err) or "Saved" end)
```

**What is sent.** Only what you pass, and `Host`, `Accept: */*`,
`Accept-Encoding: gzip` and `User-Agent: luagpui/<version>`. Change the last with
`gpui.http.set_user_agent("myapp/1.0")`, for pictures too (`""` sends none, no
argument sets the default), or per request in `headers`. A name and password in the
address (`https://name:p%40ss@host`, with `%` codes for characters such as `@` and `/`) are
sent as `Authorization`, unless `headers` has one. Cookies are not stored. A
redirect to another host, port or scheme drops `Authorization` and `Cookie`, but not
other headers that may be secret, such as `X-Api-Key`.

**Certificates** are checked by the system, so those you trust in the keychain work.
There is no way to turn that off. **Proxies** come from the usual variables:
`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY` (or in lower case), with
`http`, `https` and `socks5` proxies. This computer (`localhost`) is always reached
directly. The system's proxy settings are not read. An HTTP proxy must allow
`CONNECT`, also for `http://` addresses.

It speaks HTTP/1.1 and opens a new connection for each request. A request
body can't be streamed. For live connections, there are [WebSockets](#websockets).

### WebSockets

```lua
local ws = gpui.ws.connect("wss://chat.example.com/live", {
  on_open = function() status = "Connected" end,
  on_message = function(data, kind) messages[#messages + 1] = data end,
  on_close = function(code, reason) status = "Closed" end,
  on_error = function(err) status = tostring(err) end,
})
-- later, for example in a handler
local ok, err = ws:send("hello")
ws:close()
```

or, in a coroutine:

```lua
gpui.async.run(function()
  local ws, err = gpui.ws.connect("wss://example.com/prices")
  if err then status = tostring(err) return end
  ws:send("subscribe")
  while true do
    local data, kind = ws:receive()
    if not data then break end      -- the end; `kind` is the error table that says why
    price = gpui.json.decode(data).price
  end
end)
```

`gpui.ws.connect(url, opts?)` returns the connection at once if `opts` has a callback,
and calls the callbacks as things happen. Without one, inside `gpui.async.run` or a
component's `self:async`, it yields until the connection is open and returns `ws`, or
`nil, err`.

| `opts` key | |
| --- | --- |
| `headers` | As for `gpui.http.request`. |
| `protocols` | A list of subprotocols, the preferred one first. If you ask for some, the server has to choose one. |
| `timeout` | Milliseconds until the connection is open. Default 30,000. An open one may be silent forever. |
| `max_bytes` | The largest message to accept. Default 64 MiB. |
| `on_open(info)` | `info` has `protocol` (what the server chose, or `nil`) and `headers` (its response headers). They are also in `ws.protocol` and `ws.headers`. |
| `on_message(data, kind)` | `data` is a string with the bytes of the message; `kind` is `"text"` or `"binary"`. |
| `on_close(code, reason)` | The connection was closed, by you or by the server. |
| `on_error(err)` | There was no connection, or it was lost. |

| Connection | |
| --- | --- |
| `ws:send(data, opts?)` | Queues a message and returns `true`, or `nil, err`. It never waits. Text, or bytes with `{ binary = true }`; invalid UTF-8 in text is replaced. |
| `ws:receive()` | Yields until there is a message; returns `data, kind`. After the end, `nil, err`. Only without `on_message`. |
| `ws:close(code?, reason?)` | Sends what is still queued, then closes. Default code 1000; your own are 4000 to 4999. Does nothing the second time. |
| `ws:state()` | `"connecting"`, `"open"`, `"closing"` or `"closed"`. |
| `ws:buffered()` | About how many bytes wait to be sent. |

**Order.** First `on_open`, then `on_message` for each message in the order they were
sent, and then **exactly one** of `on_close` and `on_error`, once, as the last:

- `on_error` if it never opened, was lost without a close, or the server broke the
  rules. All messages that came before are delivered first.
- `on_close` if the server closed it. The code is 1005 if it gave none.
- After `ws:close()` always `on_close`, and no more `on_message`. The code is what the
  server answered, or 1006 if it didn't within 3 seconds, or if the connection wasn't
  open yet.

Without `on_error`, an error is printed to stderr if there is an `on_message`.

**Errors** have the codes of `gpui.http` and these:

| `err.code` | |
| --- | --- |
| `ESTATUS` | The server answered with a status, `err.status`, instead of a WebSocket. Redirects are not followed. |
| `EPROTO` | The server broke the protocol, for example with text that isn't UTF-8. |
| `EFBIG` | A message is larger than `max_bytes`; from `ws:send`, larger than 16 MiB. |
| `ENOTCONN` | From `ws:send`: the connection isn't open (yet, or any more). |
| `EAGAIN` | From `ws:send`: 16 MiB wait to be sent already. Try again when `ws:buffered()` is smaller. |
| `ECLOSED` | From `ws:receive()`: closed normally, with `err.close_code` and `err.reason`. |

**Many messages.** All that have arrived are delivered in one go, with one re-render
of the windows, or none if `on_message` always returns `false`. If the app is slower
than the server, about 4 MiB wait in memory; then the server has to wait. (Its pings do too.)
That is also so if nobody calls `ws:receive()`. If you don't care for the messages, pass
`on_message = function() return false end`.

**How long it lives.** Until one side closes it, even if nothing references `ws`.

- In a component, use `self:connect(url, opts)`, or `gpui.ws.connect` in `self:async`.
  When the component goes away, the connection is closed with code 1001, and no callback runs.
- When the app quits, no callback runs either. The server gets the close if there is
  time; quitting doesn't wait for it.
- [Hot reload](#hot-reload) leaves connections open, with their old callbacks. Keep the
  connection in `gpui.g` and close the old one when the file is loaded again.
- It doesn't reconnect by itself. Do it in `on_close` and `on_error`, after a while.

**The network** is as for `gpui.http`: the same `User-Agent`, check of certificates and
proxy variables (`HTTP_PROXY` for `ws://`, `HTTPS_PROXY` for `wss://`), but only through
`http://` proxies; with an `https` or `socks5` proxy, the error is `EPROXY`. Pings are answered for you.
Messages are not compressed. A server that disappears without a word, such as when the
network goes, is noticed only when you send: if that matters, send something regularly.

### JSON

| Lua | |
| --- | --- |
| `gpui.json.decode(text, opts?) -> value, err` | `err` is `{ code = "EJSON", message, line, column }`; the message ends with the position. |
| `gpui.json.encode(value, opts?) -> text` | `opts.pretty = true` indents. Keys are sorted, so the same value gives the same text. |
| `gpui.json.null` | JSON's `null`. |
| `gpui.json.array(t?) -> t` | Marks a table (default: a new one) as an array. |

- **null** becomes `gpui.json.null`, also at the top, so `nil` always means an error.
  It counts as true in an `if`: compare with it, or decode with
  `{ skip_null = true }`, which leaves out object fields that are null. In arrays it
  stays, so that they have no holes.
- **Arrays and objects.** A table with the keys 1 to n is an array, one with string
  keys an object. An empty table is an object, `{}`; `gpui.json.array()` is `[]`.
  Decoded arrays are marked, so an empty one stays an array. Other number keys, gaps,
  and tables that are both are errors.
- **Numbers** are doubles, as in JavaScript: whole numbers over 2^53 lose digits, so
  ask an API for large ids as strings. `nan` and infinity can't be encoded.
- **Strings** must be UTF-8, in both directions.
- **Depth**: at most 127 tables in each other.

`encode` raises an error for what JSON can't hold, and names the place:
`a function has no JSON form (at items[2].on_click)`. Both run on the main thread; a
few megabytes take a noticeable moment.

## Clipboard, dialogs and other apps

The functions of `gpui.clipboard` and `gpui.dialog` that wait for an answer
have the two forms of `gpui.fs`: with a callback, always the last argument,
they call `cb(err, result)`. Without one they work inside `gpui.async.run` or a
component's `self:async`, where they yield and return `result, err`. They don't
block the UI, so there is no `_sync` form.

```lua
gpui.async.run(function()
  local paths, err = gpui.dialog.open({ prompt = "Import" })
  if err then status = tostring(err) return end
  if not paths then return end               -- cancelled
  import(paths[1])
end)

gpui.dialog.open(function(err, paths)        -- the same, with a callback
  if paths then import(paths[1]) end
end)
```

**Cancelled or failed.** If the user cancels, both `result` and `err` are
`nil`. If the dialog couldn't be shown, `err` is a table `{ code, message }`,
which `tostring` makes readable. Wrong arguments raise an error.

**Lifetime.** When a [component](#components) goes away, its coroutines and
`self:wrap` callbacks are not called any more. gpui can't close a dialog, so it
stays on the screen, and its answer is ignored. A [hot reload](#hot-reload)
leaves a dialog open too: the code that opened it gets the answer.

### Clipboard

| Lua | |
| --- | --- |
| `gpui.clipboard.read(cb?)` | The text on the clipboard, or `nil` if there is none. For files copied in Finder, their names or paths. |
| `gpui.clipboard.write(text)` | Replaces what is on the clipboard. |
| `gpui.clipboard.read_image(cb?)` | `{ format, data }`, or `nil` if there is no image. `data` is the image file as a string; `format` is its extension: `"png"`, `"jpg"`, `"webp"`, `"gif"`, `"svg"`, `"bmp"`, `"tiff"`, `"ico"` or `"pnm"`. |
| `gpui.clipboard.write_image({ format, data })` | Puts an image on the clipboard. `data` is not checked or converted. |

There is no blocking read: other apps change the clipboard at any time, and
Lua can only look at it once control has returned to gpui. Calls take effect in
order, so a `read` after a `write` sees the new text. Invalid UTF-8 is replaced
by `U+FFFD`. If the clipboard has both a text and an image, only the text is
there for LuaGPUI. `gpui.ui.img` shows files, so write `data` to one to show it.

### Dialogs

| Lua | Result |
| --- | --- |
| `gpui.dialog.open(opts?, cb?)` | A list of paths, also if there is only one. `opts`: `files` (default `true`) and `directories` (default `false`) say what can be picked, `multiple` (default `false`) allows more than one, `prompt` is the label of the button. Linux and Windows can't mix files and directories in one dialog. |
| `gpui.dialog.save(opts?, cb?)` | The path to save to. Nothing is written; the system has asked if the file exists already. `opts`: `dir`, the directory to start in (by default the system chooses), and `name`, the suggested file name. |
| `gpui.dialog.message(text, opts?, cb?)` | Shows a message box; the number of the button that was pressed. A third value is its label: `cb(err, index, label)`, or `index, err, label`. |

Paths are the bytes on disk, as in `gpui.fs`. As there, `~` in `dir` is not
expanded; use `gpui.fs.normalize`.

```lua
local button, err = gpui.dialog.message("Delete 3 files?", {
  detail = "This can't be undone.",
  level = "warning",                  -- "info" (default), "warning" or "critical"
  buttons = { "Delete", "Cancel" },   -- default { "OK" }; the first one is the default button
})
if button == 1 then delete() end
```

Escape presses the button labelled `"Cancel"`, or the one whose number is
`opts.cancel`. That returns its number like any other button; the result is
`nil` only if the window was closed without an answer. The box belongs to a
window: `opts.win`, or else the active one, or the only one. If there is none,
`err.code` is `"ENOWINDOW"`. For a dialog with content of your own, see
[`gpui.ui.dialog`](#dialog).

### Other apps

| Lua | |
| --- | --- |
| `gpui.api.open_url(url)` | Opens a URL in the app for its scheme, such as the browser. Anything that isn't a URL is an error, and so are `file:` URLs. |
| `gpui.api.open_path(path) -> ok, err` | Opens a file or a directory in its default app, as a double click in Finder does (which starts programs). |
| `gpui.api.reveal_path(path) -> ok, err` | Selects a file in Finder. |

They return at once. `ok` is `true` if the path exists, else `nil`, with an
error table as in `gpui.fs`; what the other app does with it isn't reported.
No shell is involved. Before you open a URL that comes from outside, check its
scheme: an app can register any.

## Hot reload

Edit Lua code and see the change in the running app:

```sh
luagpui --watch examples/reload/init.lua
```

When you save a `.lua` file that the app loaded, LuaGPUI runs that file again
and re-renders every window. Windows stay open. Each reloaded file is printed
to stderr. The same reload is available without watching:

- `gpui.api.reload("ui")` reloads one module. `gpui.api.reload()` reloads every
  loaded module, then `init.lua`, then the plugins. Both run once the current
  callback has returned.
- The command `:Reload [module]` does the same
  (`gpui.api.exec_command("Reload")`).
- A Rust host turns on watching with `Host::new().watch(true)`, and can call
  `runtime.reload(cx)`.

**What picks up the new code.** An `init.lua` that calls into `lua/` modules
needs nothing special:

```lua
local ui = require("ui")                -- lua/ui.lua
gpui.g.count = gpui.g.count or 0        -- state that survives reloads
gpui.api.open_window({ render = function() return ui.view(gpui.g) end })
```

- *A saved module* is `require`d again. Files that hold its old table
  (`local ui = require("ui")`) don't have to be reloaded: the old table now
  reads and writes the new one, so `ui.view` is the new function.
- *A window opened with a module's function* (`render = ui.view`) switches to
  the new module's function of the same name. So do its `on_close_request`, key
  bindings and menu items.
- *A saved `init.lua` or plugin* is run again, and its `open_window` calls
  reuse the windows they opened before: the first call made while the file
  loads gets the first window, and so on. The new `render`, `title` and
  `on_close_request` apply; the size and the other options don't. Windows opened elsewhere, such as in a command,
  are reused if you give them an `id`.

- *A component* keeps the state of its instances and gets the new functions. All
  components re-render; `init` and `mount` don't run again. A component is
  recognized by its file and its `name`. Without a name it is the n-th unnamed
  one in the file, so name them when a file has several.

**State.** A reloaded file starts afresh: its locals and its module table are
new. Keep what must survive in `gpui.g`, with `gpui.g.x = gpui.g.x or default`.
Elements keep their own state as they do between renders: as long as the `id`
stays the same, a text input keeps its text, cursor and focus, and a list its
scroll position. An input's text still changes if the new code passes another
`value`.

**Side effects.** A reloaded file repeats whatever it does while loading.
Commands and key bindings (`gpui.keymap.set`) replace the ones of the same name
or keys, `gpui.menu.set` replaces the menu bar, and autocmds that the old version created while loading are removed. A
command, binding or theme color that you delete from the file stays until the app restarts. Timers, processes and WebSockets are not stopped, so stop the old ones
yourself, or keep them in `gpui.g`:

```lua
if gpui.g.timer then gpui.g.timer:close() end
gpui.g.timer = gpui.uv.new_timer()
gpui.g.timer:start(1000, 1000, function() ui.tick() end)
```

**Hook.** `LuaReload` fires after files were reloaded:

```lua
gpui.api.create_autocmd("LuaReload", {
  callback = function(ev) print(#ev.data.files .. " files, modules: " .. table.concat(ev.data.modules, " ")) end,
})
```

**Errors.** If a file fails to load, the app keeps running its old code. The
error is printed to stderr and shown, without its traceback, at the bottom of every
window until it is fixed. Files that failed are tried again on every reload, so fixing a broken
dependency is enough. An error in `init.lua` when the app starts still ends
`luagpui`, with or without `--watch`.

**Limits.**

- A function copied out of a module (`local view = require("ui").view`; a
  component is fine), or held by a running timer, stays the old one until the file that copied it is
  reloaded too. `:Reload` reloads everything.
- `pairs(ui)` on a module table that was fetched before a reload finds nothing.
  Use `pairs(require("ui"))`.
- Watching covers the files LuaGPUI loads itself: `<dir>/*.lua`, `<dir>/lua/`
  and `<dir>/plugin/` of each runtime path directory. A new `plugin/*.lua` is
  loaded when it appears. Files loaded with `dofile` or through `package.path`
  are not reloaded. A changed image file doesn't cause a re-render, but the next
  one shows it (see [Images](#images)); a changed `gpui.ui.svg` file keeps its
  old picture until the app restarts.
- A deleted file keeps its loaded code.

## Editor support

`types/gpui.lua` declares the whole `gpui` API for
[lua-language-server](https://luals.github.io/) (LuaLS): completion, hover
docs and type checking for `gpui.api.*`, `gpui.ui.*`, option tables, events,
timers, processes and every `style` key. Point LuaLS at the `types/`
directory with `workspace.library`, in a `.luarc.json` at your project root:

```json
{
  "runtime.version": "LuaJIT",
  "workspace.library": ["/path/to/LuaGPUI/types"]
}
```

`luagpui --types-path` prints that path for your build. This repository's own
`.luarc.json` and `examples/.luarc.json` already do it (relative paths). For
Neovim, the same `workspace.library` goes in `settings.Lua` of your `lua_ls`
setup; in VS Code, set `Lua.workspace.library`.

The file is never loaded at runtime. `cargo test` keeps it true: the
`gpui.StyleBase` class is generated from the tables in `style.rs` (after
adding a style key, run `UPDATE_TYPES=1 cargo test -p luagpui types_`), and
every function in `gpui.api`, `gpui.ui`, `gpui.uv`, `gpui.async`, `gpui.fs`,
`gpui.keymap`, `gpui.cmdline` and `gpui.palette` must be declared there. Declare new API in `types/gpui.lua` when
you add it.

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
  plugins, and quits when the last window closes. It has the default
  [menus](#menus) if Lua sets none. The `luagpui` binary is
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
    let _ = rt.set_keymap("global", "cmd-h", "Hello", "Say hello", cx);  // also del_keymap, keymaps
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
| `.element(name, \|opts\| -> Result<\|window, cx\| -> Result<element>>)` | An element of your own at `gpui.ui.<name>`, see [Your own elements](#your-own-elements). A name `gpui.ui` already has is an error. |
| `.args(["a", "b"])` | The script's arguments: Lua's `arg` table (`arg[0]` is the `init` path, `arg[1..n]` the arguments, as in `lua script.lua a b`) and `gpui.argv` (`{ "a", "b" }`). |
| `.watch(true)` | Reloads Lua files when they change. Off by default. See [Hot reload](#hot-reload). |
| `.build()` | Creates the `Runtime` without running any Lua file. |
| `.attach(cx)` | `build()`, then `init.lua`, then the plugins, then runs what they queued. An `init.lua` error is returned. |
| `.run()` | Starts gpui and `attach`es: LuaGPUI as the whole app. Sets gpui's HTTP client, which `attach` leaves alone (see [Images](#images)). |

**Reaching the App.** Lua never borrows gpui's `App`. A host function that
needs it calls `luagpui::with_app(lua, |cx| ...)`. That queues the closure,
and it runs with `&mut App` as soon as control returns to gpui, right after the
current Lua chunk, handler or command. Inside the closure, the host can update
its own entities and globals, and it can call back into Lua through a
`Runtime::from_lua(lua)` captured beforehand. What that Lua queues runs in the
same flush.

`luagpui` re-exports `gpui` and `mlua`, so a host uses exactly the versions
LuaGPUI is built with. A program can contain only one Lua. A host that already uses
`mlua` with another version (such as its `lua54` feature) can't be linked with `luagpui`,
because `mlua-sys` allows only one: use `luagpui::mlua`, which is LuaJIT.

### Threads

Lua runs only on the main thread. A thread of the host sends what it has to
say through a `luagpui::channel`. The function given to it gets each message on the main
thread, where it may use Lua:

```rust
use luagpui::mlua::{AnyUserData, ObjectLike};

let host = host.function("load_model", |lua, (path, state): (String, AnyUserData)| {
    let progress = luagpui::channel(lua, move |_, done: f64| {
        state.set("progress", done)?;  // `state` is a gpui.store
        Ok(false)                      // only what reads it has to render
    })?;
    std::thread::spawn(move || {
        for i in 1..=100 {
            load_part(&path, i);
            progress.send(f64::from(i) / 100.);
        }
    });
    Ok(())
});
```

```lua
local state = gpui.store({ progress = 0 })
gpui.api.load_model("house.obj", state)
-- in render: gpui.ui.progress({ value = state.progress, max = 1 })
```

It works like Lua's own async callbacks: unless the function returns `false`, every Lua
window renders again. It can also call a Lua function (a `mlua::Function` that Lua
passed in): `f.call::<mlua::Value>(done)`, whose result it returns. An error goes
to stderr, and the next message still arrives. Messages arrive in order, and none is lost.
`send` never waits, and `Sender` can be cloned. The other way, from Lua to a
thread, any channel will do, such as `std::sync::mpsc`.

### Live pictures

A host with a renderer of its own, for 3D, video or a plot, shows it in a Lua window with a
`LivePicture`. That is a handle for any number of threads. Push a frame whenever there is
a new one:

```rust
use std::sync::mpsc;

use luagpui::{Host, LivePicture, PictureSize, PixelFormat};

enum Message {
    Size(Option<PictureSize>),
    Turn(f32),
}

fn main() {
    let view = LivePicture::new();
    let (to_renderer, messages) = mpsc::channel();

    // The size to draw at, now and whenever it changes.
    let sizes = to_renderer.clone();
    view.on_resize(move |size| { let _ = sizes.send(Message::Size(size)); });

    let frames = view.clone();
    std::thread::spawn(move || {
        let (mut size, mut angle) = (None, 0.);
        while let Ok(message) = messages.recv() {
            // Take all there is, so that slow frames don't lag behind the mouse.
            for message in std::iter::once(message).chain(messages.try_iter()) {
                match message {
                    Message::Size(new) => size = new,
                    Message::Turn(by) => angle += by,
                }
            }
            let Some(PictureSize { width, height, .. }) = size else { continue }; // not visible
            let pixels = draw(width, height, angle);
            if let Err(e) = frames.push(PixelFormat::Rgba8, width, height, pixels) {
                eprintln!("{e}");
            }
        }
    });

    Host::new()
        .init("app/init.lua")
        .module("renderer", move |lua| {
            let m = lua.create_table()?;
            m.set("view", view)?;
            m.set("turn", lua.create_function(move |_, by: f32| {
                let _ = to_renderer.send(Message::Turn(by));
                Ok(())
            })?)?;
            Ok(m)
        })
        .run();
}

/// Your renderer: `width * height` pixels of 4 bytes, rows from the top.
fn draw(width: u32, height: u32, angle: f32) -> Vec<u8> {
    let bright = ((angle.sin() + 1.) * 127.) as u8;
    [bright, 80, 160, 255].repeat(width as usize * height as usize)
}
```

```lua
local renderer = require("renderer")
local last

gpui.api.open_window({ render = function()
  return gpui.ui.div({ style = { relative = true, size_full = true } }, {
    gpui.ui.live_picture({
      id = "view", picture = renderer.view, style = { size_full = true },
      on_mouse_drag = function(ev)
        if ev.phase ~= "start" then renderer.turn((ev.x - last) / 100) end
        last = ev.x
        return false  -- the new frame shows by itself
      end,
    }),
    -- Any elements can lie over it.
    gpui.ui.div({ style = { absolute = true, top = 2, left = 2 } }, { "Drag to turn" }),
  })
end })
```

`gpui.ui.live_picture` takes the options of every element, and:

| Option | |
| --- | --- |
| `picture` | Required. The `LivePicture`, which is a Lua value: a host can put it in a module, or return it from a function. In Lua, `picture:size()` returns `width, height, scale`, or `nil` while it isn't shown. |
| `object_fit` | How a frame of another size fits in: `"fill"` (default) stretches it; `"contain"`, `"cover"`, `"scale_down"` and `"none"` keep its proportions. |

- **Frames.** Only the newest counts. One that comes before the window drew the last is
  shown in its place; nothing queues up. A frame redraws the window without calling Lua, in
  [cached components](#components) too. The memory of the frames before is freed.
- **Pixels** are four bytes, sRGB, with straight alpha (255 is opaque), as `Rgba8` or `Bgra8`.
  gpui draws BGRA; RGBA is converted on the thread that pushes. `push_rows` takes borrowed
  pixels with padded rows, such as a mapped `wgpu` buffer with its `bytes_per_row`.
- **Size.** `on_resize` calls a function with the size in the pixels of the display and the scale
  factor (2 on Retina), at once and at every change; `size()` returns it. A frame of that
  size is shown pixel by pixel. Until it arrives, the old one is stretched, and you can push
  smaller ones on purpose, say while dragging. `None` means that no element shows the picture,
  so there is no need to draw. If several do, also in several windows, it is the largest size.
  The function runs while the window is being drawn: only pass the size on.
- The element has no size of its own: give it one with `style`. Until there is a frame, it
  shows its `bg`. A corner radius in `style` also rounds the picture.
- **Cost.** Each frame is copied to the GPU on the main thread: about 2 ms for 1200 × 800
  pixels, 4 to 5 ms for 2400 × 1600 and 6 ms for 3000 × 2000 ([measurements](docs/perf.md#live-pictures)).
  The rest of the window is drawn again too, so put large panels beside it in a cached component.
- gpui draws a window that isn't the active one at most 30 times a second.

`examples/live-picture` is a complete example with panels beside the picture:
`cargo run --release -p live-picture`.

### Your own elements

`Host::element` adds an element made of anything that gpui can draw. For Lua, it is one like
the others, with `id`, `style`, handlers, `popup` and so on:

```rust
use luagpui::gpui::{ParentElement, Styled, div, relative, rgb};

// gpui.ui.gauge({ value = 0.4, style = { w = "200px", h = "8px" } })
let host = host.element("gauge", |opts| {
    let value: f32 = opts.take("value")?;           // required
    let color: Option<u32> = opts.take("color")?;   // not required
    Ok(move |_window: &mut _, _cx: &mut _| {
        let bar = div().h_full().w(relative(value.clamp(0., 1.)));
        Ok(div().size_full().child(bar.bg(rgb(color.unwrap_or(0x89b4fa)))))
    })
});
```

- The outer function runs when Lua makes the element. It takes the element's own options.
  Errors, a wrong type, and options that it didn't take are errors at the Lua line.
- The function it returns runs for every frame that draws the element, and returns what is
  inside it. If it returns an error, that is drawn instead, and goes to stderr once.
- To keep something, use gpui's `window.use_keyed_state(key, cx, ...)`. It lasts until Lua
  leaves the element out. When it notifies, the element is drawn again without calling Lua.
- `opts.take_callback("on_change")?` takes a Lua function. `callback.call(value, cx)` calls it
  like an event handler: errors go to stderr, and the window or component that made the
  element renders again, unless the function returns `false`.
- To put the element in a module of yours, `luagpui::element(lua, "gauge", |opts| ...)`
  returns the constructor.
- A panic in your code ends the app, as anywhere in gpui.

### LuaJIT on ARM64

**On Apple Silicon (ARM64), patch LuaJIT in your workspace, too.** LuaJIT 2.1 has a bug
there that can, rarely, crash an app while compiled Lua code runs. This repository
builds a copy with the fix, but Cargo takes patches only from the workspace that is
being built. So add this to your root `Cargo.toml`, with the path to your copy of this repository
([details](vendor/luajit-src/LUAGPUI.md)):

```toml
[patch.crates-io]
luajit-src = { path = "../LuaGPUI/vendor/luajit-src" }
```

## Repository layout

```
crates/luagpui/       the bindings library (gpui + mlua)
crates/luagpui-cli/   the `luagpui` binary
types/                LuaLS annotations for the gpui global (see Editor support)
examples/             Lua examples (hello.lua, layout.lua, widgets.lua, windows.lua, counter.lua, components.lua, store.lua, styles.lua, theme.lua, events.lua, async.lua, dialogs.lua, todo.lua, form.lua, biglist.lua, chat.lua, http.lua, websocket.lua, app/ = init.lua + lua/, files/ = a file browser, reload/ = hot reload)
examples/host-app/    a Rust gpui app embedding LuaGPUI, with runtime/plugin/ and runtime/lua/
examples/live-picture/  a Rust renderer on its own thread, shown in a Lua window
vendor/luajit-src/    LuaJIT with a fix for a crash on ARM64 (see its LUAGPUI.md)
```

## License

LuaGPUI is licensed under the [GNU General Public License, version 3](LICENSE). An app
that includes it and that you give to others has to be under the GPL, too.

`vendor/luajit-src` is by others and under the MIT license: see its `LICENSE`, and
`luajit2/COPYRIGHT` for LuaJIT.
