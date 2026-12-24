# LuaGPUI: notes for agents

Lua bindings for Zed's gpui UI framework. The user-facing API is documented in
README.md. Keep README.md in sync when you change the Lua API.

## Commands

Rust lives in `~/.cargo`. If `cargo` isn't on your PATH, prefix commands with `. "$HOME/.cargo/env";`.

```sh
cargo build --workspace
cargo test --workspace                     # unit tests + headless gpui view tests, no window needed
cargo clippy --workspace --all-targets     # must stay warning-free
cargo fmt --all
cargo bench -p luagpui-bench                # Lua against Rust, about 5 min; results in docs/perf.md
cargo run -p luagpui-cli -- examples/hello.lua
```

Every example is covered by `cargo test` (`example_tests.rs`): it starts each
`examples/*.lua`, every app directory `examples/*/init.lua` and the Lua side of `examples/host-app`
and `examples/live-picture` (with stubs of their Rust modules) headless, renders, advances the clock 4 s, renders
again, and fails on any reported Lua error, naming the example. New
`examples/*.lua` files are found by glob. To opt one out, add
`("name.lua", "reason")` to `SKIP` in that file. Examples that spawn processes or send
requests only do so on click, which the test doesn't do.

A clean build of gpui takes several minutes. Run long builds detached.

To smoke-test an example, run `target/debug/luagpui examples/x.lua 2>err &`
(or `target/debug/host-app 2>err &`),
kill it after about 5 seconds, then check that `err` is empty. Real windows
need a GUI session. Tests use gpui's `TestAppContext` instead.

## Layout

- `crates/luagpui/src/`
  - `lib.rs`: module list and re-exports (`Host`, `with_app`, `Runtime`, `gpui`, `mlua`). `run(script)` is `Host::new().init(script).run()`.
  - `host.rs`: `Host`, the embedding builder (`init`, `args` (Lua's `arg` and `gpui.argv`), `runtime_path`, `module`, `function`, `build`, `attach`, `run`), and `with_app`, which queues a host callback as `Command::App`.
  - `host_element.rs`: `Host::element` and `luagpui::element`: constructors of the host's own elements. `ElementOptions` holds the options that `parse_opts` doesn't know; what the host leaves in it is an unknown option. The content is drawn by a `HostView` (`Kept::hosts`, by element id), a view of its own, so that the host's state (`window.use_keyed_state`) redraws it without Lua and also in cached components. `Callback` calls a Lua function like a handler.
  - `picture.rs`: `LivePicture` and `gpui.ui.live_picture`, made with `host_element`. The handle is an `Arc<Mutex<State>>` that keeps only the newest frame, and wakes a task per element (`Viewer`). `Viewer::show` runs while the element is built, and gives the old picture to `cx.drop_image`. Sizes are reported from the element's prepaint. Never call the host's functions with the state locked.
  - `channel.rs`: `luagpui::channel`, messages from the host's threads to a function on the main thread that may use Lua, treated like an async callback (`Runtime::async_done`).
  - `plugin.rs`: the runtime path (kept in Lua app data), the `require` searcher for `<rtp>/lua/`, `plugin/*.lua` sourcing, and `gpui.api.list_runtime_paths`.
  - `command.rs`: user commands (`gpui.api.create_user_command`, `exec_command`, `del_user_command`, `get_commands`) and `Runtime::run_command`.
  - `reload.rs`: hot reload (`gpui.api.reload`, `:Reload`, `gpui.g`). Tracks every file loaded through the `require` searcher (`Kind::Module`) or `Runtime::source` (`Kind::Script`), runs them again, forwards replaced module tables to the new ones, and hands out window handles (`window_handle`) so a reloaded file reuses its windows. The module docs describe the rules. `:Reload` is defined by `Host::build`, not `Runtime::new`.
  - `window.rs`: window control: the options of `open_window` (`Options`), `gpui.api.win_*` (`Command::Window` with an `Action`), window events, `on_close_request`, and `quit`. `Wins` (in `Shared`) mirrors each open window's state, updated by gpui's bounds and activation observers, never per frame; views that read it in `render` are re-rendered when it changes (`readers`). Actions are deferred because the window may be borrowed; those for a window still opening wait in `Wins::waiting`. gpui's test window panics on minimize and zoom, so tests can't call those.
  - `watch.rs`: the file watcher (`Host::watch`, `luagpui --watch`). `notify`'s thread sends paths over a channel to a foreground task that debounces them and calls `Runtime::reload_target`. `changes` and `next_burst_within` also serve `gpui.fs.watch`.
  - `autocmd.rs`: `gpui.api.create_autocmd`/`del_autocmd`. Add events to `EVENTS` and fire them with `Runtime::fire`.
  - `runtime.rs`: `Runtime`, which holds the single `mlua::Lua` and the command queue. It sets the function LuaJIT calls before it exits on an unprotected error (`print_lua_panics`, the only `unsafe`). It also has `flush`, which executes queued commands against `&mut App`, and `report_error`.
  - `api.rs`: installs the `gpui` global (`gpui.api.*`, `gpui.ui.*`, `gpui.schedule`, `gpui.defer_fn`).
  - `element.rs`: `ElementDesc`/`Node`/`Element` userdata, which are immutable descriptions that Lua builds (`div`, `text`, `img`, `svg`; `input` and `list` have their own modules).
  - `image.rs`: the image cache behind `gpui.ui.img`, one entry per source in `Shared::images`. A web picture is loaded once, and again by `gpui.api.reload_image`, which changes the entry's `Stamp` as a changed file does. `api.rs` notes the file's mtime and size there whenever Lua builds an `img`; `load` (called by gpui during layout and paint) loads a changed file again and frees the old picture. `LuaView`'s `Builder::image` looks up the `Status` to build `loading` or `fallback` and to call `on_error` once per failed load (`Kept::image_errors`). It also keeps decoded pictures under a byte limit (`max_bytes`, default 256 MB; `gpui.api.set_image_cache`, `Host::image_cache_bytes`): `load` records what each window draws, and `Images::end_frame` (called from `LuaView::after_draw` of a window) evicts the least recently used pictures that no window drew in its last frame and no live component shows (`held`, for cached ones), with `cx.drop_image`. When a changed file has loaded, `redraw_outdated` redraws the views that still show the old picture. `Images::svg` reads svg files by mtime and size and `view.rs` passes the bytes to `svg().data`, because gpui's `external_path` cache is keyed by path alone.
  - `text.rs`: Lua strings (bytes) to text, element ids and paths. See Conventions.
  - `events.rs`: gpui input events to the Lua tables handlers get. Those that bubble get `ev:stop_propagation()` from a shared metatable; it sets `Shared::stopped`, which `handle_event` turns into `cx.stop_propagation()`. Those with a position get the element's `bounds` in `Builder::listener`, from the `Place` that `decorate` makes and `Surround` fills in.
  - `focus.rs`: `gpui.api.focus` (applied in an `App::defer`, before the next key; `Shared::pending_focus` is what the next frame still has to do or confirm), tab navigation (a keystroke observer per window, so bindings and `on_key_down` come first; gpui keeps the order), and `FocusWatch`, the entity behind an element's `on_focus`/`on_blur`, which also scrolls the enclosing `overflow_*_scroll` divs on focus. `view.rs` keeps their `ScrollHandle`s (`Kept::scrolls`, `Builder::scrolls`; `LuaView::ancestors` for components) and gives each focusable div or input in one a `focus::probe` canvas child that records its bounds. Lists don't continue tab past the drawn rows.
  - `keymap.rs`: `gpui.keymap` and `Runtime::set_keymap`. All Lua bindings share one gpui action carrying a binding id, handled by one app-wide `cx.on_action`. `sync` rebuilds gpui's keymap after a change (gpui can't remove a binding), keeping the host's bindings.
  - `menu.rs`: `gpui.menu`, the menu bar. Items are the gpui action `RunItem` with a number, handled by one app-wide listener; those of the Edit menu are `EditText` (`input.rs`), which only inputs listen to. macOS ignores gpui's `disabled` and greys out actions without a listener, so a disabled item gets the action `Disabled`. `refresh` (after `gpui.menu.*` and from `keymap::sync`) calls `cx.set_menus` only if something visible changed. gpui takes shortcuts from its keymap while it builds the bar, so `apply` binds them for that moment only: inside a window a menu key does nothing, and macOS runs the item if no one in the window handled the key. `Host::run` installs the default menus, `attach` doesn't. Close and Quit go through `window::ask_to_close`/`ask_to_quit`. `parse_items` and `entries` also serve context menus and `gpui.menu.popup`, which `popups.lua` draws.
  - `overlay.rs`: the layers of a window: what is drawn over the app's tree by `LuaView`, whether or not `render` works. One stack per window in `Shared::overlays`, so reloads don't touch it. Four `Kind`s: `Picker` (`overlay.lua`) and `Menu` (`popups.lua`), of which there is at most one, and `Popup` and `Dialog`, which stack and come from element options. Only the top layer gets keys: a keystroke interceptor offers it every key before any binding. A layer gives the focus back when it closes, and `focus.rs` keeps tab inside (`tab_scope`).
  - `popup.rs`: the options `popup` and `context_menu`, and where layers are drawn. An `Anchor` (`Kept::anchors`, by element id) knows where its element was drawn; dropping it closes its layers. `Layers` (an element after the app's tree) asks for the layers in prepaint, so a popup shows in the same frame as its element. While a handler runs, `Runtime::anchor` is its element's anchor, if the element has one. gpui sends mouse moves to elements that appear under a resting mouse: compare positions (`moves` in `popups.lua`).
  - `overlay.lua`: the pickers: `gpui.cmdline`, `gpui.palette`, `gpui.ui.select`, `gpui.ui.input_prompt`. Each is a component over a `gpui.store`; its key handler assigns to the store. Everything opens through `host.with_window`, which finds the active window. App callbacks go through `call` (re-renders unless `false`), or `host.try` if the error has to be shown.
  - `style.rs`: style tables and `gpui.style`. A `Style` is a list of layers: `StyleOp`s (a plain table) or a shared `Prepared` (finished `StyleRefinement`s, from `gpui.style`). New style keys go in the `FLAGS`, `LENGTHS`, `COLORS`, `NUMBERS`, `STRINGS` or `CHOICES` tables; `KEYS` indexes them by name, and ops hold indices into them. gpui's preset methods (`p_4`, `rounded_md`, `border_2`) come from the `*_PREFIXES`/`*_SUFFIXES` tables (`presets`), which mirror `gpui-macros`' `styles.rs`. `LENGTHS` order is the apply order (general before specific).
  - `style.lua`: wraps the Rust `div` and `text`. Finds the `Prepared` style of a style table by the table's contents, walking a tree of keys and values. Never recognise a table by identity: Lua code may have changed it. It tail-calls Rust, so that `located` finds the user's line. The third function it returns, `widget`, is `div` for the outer element of a widget.
  - `theme.rs`: `gpui.theme`, the appearance (system or forced) and the named colors. A color in a description or style is a `Color`: a value, or a `ColorId` that is looked up in the current `Palette` only when a view is converted to gpui elements (`Builder::palette`). So never resolve one earlier, and key anything that remembers a resolved color by `Palette::version`, as `Prepared` in `style.rs` does. A change queues `announce`: the `ThemeChanged` autocmd, then `notify_everything`, which also draws cached components. `base` gives a window its background and default text color, without a parent `div`. Rust code takes colors from the palette too (`palette.get(Builtin::Error)`), never literals. New built-in colors go in the `builtin!` table, `types/gpui.lua` and the README tables.
  - `async_api.rs`: installs `gpui.uv`, `gpui.system` and `gpui.async`. Holds `AsyncState` (Lua app data): the running timer/process tasks by id, the running processes, and the app-quit hook that drops the tasks and kills the processes. Also the coroutine driver (`drive`).
  - `async.lua`: the Lua half of the async API (`gpui.async.run/await/sleep/system`, the `gpui.system` object with `:kill`/`:wait`), embedded with `include_str!`. Every coroutine has a scope: `APP` for `gpui.async.run`, or a component; `step` resumes it, or doesn't if the scope is dead, and decides what re-renders. A resume function's return value must reach `call_async` (`return resume(...)`). Its chunk name is `gpui.async`; `located_user` skips its frames and `component.lua`'s so errors point at the user's line.
  - `timer.rs`: `gpui.uv.new_timer()`. A started timer is a foreground task in `AsyncState`; a generation counter cancels queued or running schedules on `stop`/`close`/restart.
  - `system.rs`: `gpui.system`. Spawns the process on the main thread, reads and waits on std threads, and sends `Event`s (bytes, exit status) over a `futures` channel to a foreground task that calls Lua. Checks `cwd` before spawning; a start failure is a `StartError` (code, message), thrown at the call or, with `opts.on_error`, passed to it as `{code, message, cmd, cwd}` after the call (`gpui.async.system` uses that to return `nil, err`).
  - `fs.rs`: `gpui.fs`. An operation is an `Op` (plain Rust data) that `Op::run` turns into an `Output` or an `FsError`, on gpui's background executor or, for `_sync`, in place. `parse` checks the Lua arguments, `answer` makes the Lua values. To add an operation, extend `OPS`, `Op` and `parse`. Failures are error tables, never Lua errors. `gpui.fs.watch` uses `watch.rs`.
  - `fs.lua`: the Lua half of `gpui.fs`: yields inside `gpui.async.run` when there is no callback.
  - `http.rs`: `gpui.http`, over `yielding.rs` (`cancellable`: the function returns a handle). The request's thread sends `Event`s (data, progress, the result) over a short channel to the foreground task; dropping the task cancels the request.
  - `http_client.rs`: the client, plain Rust: `ureq` (blocking, on `Threads`), `rustls`, the system's certificate check. Follows redirects and chooses proxies itself. `Cancel` shuts the socket. `Client` is the same as gpui's `HttpClient`, which `gpui.ui.img` loads web pictures with: `Host::run` sets it, `Host::attach` never does (`Runtime::http_client` is for the host).
  - `ws.rs`, `ws.lua`: `gpui.ws`. One foreground task per connection listens to its `Link` (`Task::next`), delivers waiting messages in time slices with one re-render, and calls the last callback (`end`). `ws:receive()` takes messages itself (`pop`); the task only wakes it, so none is lost. `connect` of `ws.lua` puts a component's connections in the scope's `sockets`, which `dispose` closes.
  - `ws_client.rs`: the client, plain Rust: `tungstenite` for the protocol, over a socket of our own (`Stream`, with `rustls`) that doesn't block. One thread per connection sleeps in `mio`'s poll; `Link` wakes it. `Link` holds both bounded queues. mio is edge-triggered: before a sleep, read and write until they would block. `crates/luagpui/examples/echo_server.rs` is a server for `examples/websocket.lua`.
  - `json.rs`: `gpui.json`. `serde_json` parses straight into Lua values; the encoder is ours. Bad text is an error table, a value without a JSON form a Lua error.
  - `yielding.rs`, `yielding.lua`: makes API functions with the two forms of `gpui.fs` (callback, or yielding) for work that needs the `App` or waits for the user. `function(lua, gpui, name, parse, begin)`: `begin` runs at the flush, its future is a task in `AsyncState`. Use it for new functions of this kind. `Args` checks arguments.
  - `clipboard.rs`: `gpui.clipboard`. No synchronous read: only the `App` has the clipboard, and a mirror would be stale.
  - `dialog.rs`: `gpui.dialog` (file dialogs, message boxes). gpui can't close a dialog; one that nobody waits for is ignored (but AppKit refuses to quit while a message box is open, so `window::BoxOpen` counts them for `window::quit`). A message box also ends when its window closes.
  - `open.rs`: `gpui.api.open_url`, `open_path`, `reveal_path`. gpui's test platform panics in `reveal_path`, so tests record the path in `REVEALED`.
  - `fs_path.rs`: the path helpers, pure functions on bytes (file names need not be UTF-8).
  - `view.rs`: `LuaView`, the gpui view of a Lua window or of a component. It calls Lua `render` and turns the descriptions into gpui elements. gpui asks every view around a changed one for its elements, so a view keeps Lua's last output (`output`, and `Kept::rows` for list rows) and calls Lua only after it was notified itself; re-render a view with `invalidate`. Handlers go through `handle_event`, which re-renders the view that draws the element and the one that built it (`Owners`). `Kept` holds what outlives a render, by element id: focus handles, input entities and list scroll handles. A frame claims what it uses; `after_draw` drops the rest, and applies or reports what named an element (`gpui.api.focus`, `set_value`, `scroll_to`). That waits for the end of the frame because list rows are built during layout.
  - `component.rs`: `gpui.component`. A `Definition` holds the Lua functions (reload swaps them, found by file and `name`); an `Instance` is the source of a `LuaView` of its own, kept in the parent's `Kept::components`. `component.lua` makes Lua's `self` (`set`, `update`, `notify`, `wrap`, `async`, `timer`, `system`, `connect`, `on_cleanup`), which knows its instance only by number (`Shared::components`). The metatable of `self` holds the timers, processes and WebSockets to stop on unmount, and is the *scope* of its coroutines (see `async.lua`).
  - `cached.rs`: the `{ cached = size }` option of a component's constructor (gpui's `Entity::cached`). gpui then skips the view's `render`, layout and paint, and only a notified *view* (or one in it) breaks that. So: state that a parent sets on a child while building it must set `LuaView::stale`; an entity that isn't a view (like `InputState`) must be observed by the view that draws it, which calls `LuaView::redraw` (a frame without Lua); and nothing may take "wasn't built in this frame" for "is gone" (`image.rs` asks the live components for their pictures). `cached_tests.rs` compares each frame with one drawn from scratch (`check`): do that for new features that draw or keep state.
  - `store.rs`, `store.lua`: `gpui.store`. The Lua half records which views (by `ViewId`) read each key while `Runtime::rendering` runs, and queues their re-render when it is set. `LuaView::call_render` and its release `forget` what the view read before.
  - `input.rs`: `gpui.ui.input`, `gpui.api.get_value`/`set_value`. `InputState` is the entity holding an input's text and selection (gpui's `EntityInputHandler`, so IMEs work), `TextElement` draws it. Editing keys are a key-down listener, not gpui actions, so key bindings beat them. Every user edit goes through `edit`, which records it in the `History`; `set_text` (Lua's) clears that. Its Lua handlers are deferred, because they may `set_value` the input being edited. The cursor blinks by notifying only the `InputState`, which redraws the window without calling Lua. `Shared::input_values` mirrors the texts for `get_value` and holds the `set_value` calls not applied yet. Each pending `set_value` (and `scroll_to`, in `list.rs`) is stamped with `Shared::renders`, and `after_draw` reports it as unapplied only if a window render began after the call, because a frame drawn earlier may not have had the element yet.
  - `history.rs`: undo steps of an input, and which edits share one. `text_layout.rs`: which character of an input is where (wrapped rows, hit testing, selection rectangles), for one line and many.
  - `widgets.lua`: `gpui.ui.button`, `checkbox`, `switch`, `radio_group`, `slider`, `progress`, `text_field`. Functions without state that build elements. It returns `kit`, the helpers that the next three files use. To add a widget:
    1. Write `widgets.<name>(opts)`; the loop at the end installs it. State goes in the app (`value`, `on_change(new, ev)`), or if it must be the widget's own (an open menu), in a `gpui.component`.
    2. Check the options with `read(name, spec, opts)`: it returns the element options for the outer element and reports the rest. Report anything else with `fail(name, message)`.
    3. Build the outer element with `element(name, rest, children)`, never `div`, so that errors name the widget and the app's line. `styled` puts the app's `style` over yours, `interactive` makes it focusable with a ring, or inert if disabled, and `on_keys` adds keys after the app's `on_key_down`.
    4. Make styles once, outside the function, with `gpui.style` (`lazy` for variants), and parts without handlers too. Colors are `"@name"`; a new one needs values for both appearances and a line in the contrast test.
    5. Add it to `types/gpui.lua`, README ("Widgets"), `examples/widgets.lua` and `widgets_tests.rs`. A `nil` in a children list ends it; use `false`.
  - `popups.lua`: `gpui.ui.menu_button`, `dropdown`, `dialog`, and the menus. An open menu or list is a component over a `gpui.store`, shown with `host.show`; its keys come to `on_key`. App callbacks go through `host.choose`, which closes the layer first.
  - `panes.lua`: `gpui.ui.tabs`, `split`. `table.lua`: `gpui.ui.table`, on `gpui.ui.list`.
  - `layout.lua`: `gpui.ui.row`, `column`, `grid`, `overlay`, `scroll`, `center`, `expand`, `spacer`, `divider`. A call looks its finished style up by its options (`read`); options are checked only when a style is made (`make`), so anything new there must be an option of the `spec`. An option means the same in all of them.
  - `widgets.rs`: what the widgets can't do in Lua. `host.mark(element, what)` sets options that only widgets have: `anchor` (its handlers may ask `host.bounds()` and `host.window()`), `within` (use the anchor of an element around it), `reveal` (scroll to a child or row when it changes), `stick_to_end` (see `list.rs`), `ring_inside`, `ring_of_parent`, `modal`. Also naming the widget in errors, the check mark, `Sweep` (the moving bar, a view of its own so that no Lua runs per frame), and the box of the `tooltip` option.
  - `surround.rs`: `Surround`, the gpui element that `Builder::finish` wraps around one with `on_mouse_drag` (window-wide mouse listeners, so a drag goes on outside) or a visible `focus_ring`. The ring is decided while building: gpui redraws the window when the focus or the input modality (mouse or keyboard) changes. It also reports the bounds of an anchored element, and of one whose events have a position (`Place`), and opens its context menu.
  - `list.rs`: `gpui.ui.list` (gpui's `uniform_list`), `gpui.api.scroll_to` (also for `div`s that scroll), and `stick_to_end`, which decides from the last frame's offset while the element is built. Rows are built by `LuaView::build_rows` during layout, after `render` returned.
  - `example_tests.rs`: the test that runs every example (see Commands), and one that uses `todo.lua` at random (`TODO_STEPS` sets how long). `../tests/stderr.rs`: what a dying app prints, in child processes.
  - `tests.rs`, `view_tests.rs`, `event_tests.rs`, `widget_tests.rs` (input and list), `input_tests.rs` (multi-line, undo, blinking), `focus_tests.rs` (focus, tab, `stop_propagation`), `image_tests.rs`, `text_tests.rs` (invalid UTF-8), `component_tests.rs`, `cached_tests.rs`, `store_tests.rs`, `theme_tests.rs` (contrast, and that a change reaches everything remembered), `style_tests.rs` (`gpui.style`, composition, remembered styles), `host_tests.rs`, `host_element_tests.rs` (also `luagpui::channel`), `picture_tests.rs` (frames, sizes, and which pictures are on the GPU), `async_tests.rs`, `fs_tests.rs`, `window_tests.rs`, `widgets_tests.rs` (`gpui.ui.button` and the others, `on_mouse_drag`, `focus_ring`, `tooltip`; `tap` presses and releases a key, which gpui's keyboard clicks need), `popup_tests.rs` (popups, menus, dropdown, dialog), `panes_tests.rs` (tabs, split, table), `layout_tests.rs` (bounds of rows, columns and the others), `desktop_tests.rs` (clipboard, dialogs, opening URLs and files), `http_tests.rs` (requests and web images, against a server the test starts on 127.0.0.1; no test may contact another computer), `ws_tests.rs` (WebSockets, with the server and helpers of `http_tests.rs`), `json_tests.rs`, `reload_tests.rs`, `overlay_tests.rs`, `menu_tests.rs`: tests. Async tests drive timers with `cx.executor().advance_clock`; process tests run real processes and poll with `wait_for`. `runtime::take_reported()` (tests only) returns the errors passed to `report_error`.
- `crates/luagpui-cli/`: the `luagpui [file.lua]` binary. It defaults to `./init.lua`.
- `crates/luagpui-bench/`: benchmarks on gpui's `BenchAppContext`. `src/workloads.lua` and `src/lib.rs` define the same UI in Lua and Rust: change both. Compare instructions, not wall time, on a busy machine.
- `docs/perf.md`: what Lua costs, and what to optimise next.
- `examples/`: Lua examples. `examples/app/` is a Neovim-style app directory (`init.lua` and `lua/`), `examples/reload/` one for hot reload, and `examples/files/` a complete app (a file browser).
- `examples/host-app/`: a workspace crate (binary `host-app`) that embeds LuaGPUI with `Host::attach`. Its sample plugin is in `runtime/plugin/` and `runtime/lua/`.
- `examples/live-picture/`: a workspace crate that shows a `LivePicture`: a CPU renderer (`src/torus.rs`) on its own thread, and the window in `app/init.lua`. Run it with `--release`.

## Conventions

- Keep gpui pinned to an exact version (`=0.3.0` in the root `Cargo.toml`),
  with `gpui_platform` pinned to the same version. gpui is pre-1.0 and breaks
  APIs between releases. Upgrading is a deliberate change of its own.
- The Lua runtime is LuaJIT (the person decided this). It is selected only in
  `crates/luagpui/Cargo.toml` (`[features] default = ["luajit"]`). mlua's
  `vendored` feature builds it, so no system Lua is needed.
  `vendor/luajit-src` replaces the crate that builds it (`[patch.crates-io]`), because
  of a crash on ARM64: `LUAGPUI.md` there has the reason and how to upgrade, and
  `crates/luagpui/tests/luajit_patch.rs` crashes in a child process without the fix.
- Some embedded Lua files keep state that changes in a field of a table (`tree.root` in
  `style.lua`) instead of a file-level local, because LuaJIT's ARM64 compiler could crash on
  such an upvalue. `vendor/luajit-src` fixes that for this workspace, so new code needn't avoid
  it. Only hosts that are built without the patch are still affected.
- `gpui_platform` uses `runtime_shaders`, so the build doesn't need Xcode's
  Metal Toolchain component.
- Threading:
  - There is one Lua state, and it lives on gpui's main thread.
  - mlua is used non-`Send` (no `send` feature). Never move Lua values to
    background threads. For async work, use gpui's foreground executor
    (`cx.spawn`) and come back to the main thread before touching Lua.
  - Only plain Rust data crosses threads (see `system.rs`: std threads send
    `Event`s through a channel to a foreground task).
  - Every async callback into Lua (timers, `gpui.schedule`, `defer_fn`,
    process callbacks, coroutine resumes through them) goes through
    `Runtime::call_async`, which re-renders every Lua window (unless the callback
    returned `false`) and flushes. Components with unchanged props don't.
    The hot reload task goes through `Runtime::reload_target`, which re-renders the components too.
  - Long-lived async work is a gpui `Task` stored in `AsyncState`, never
    detached, so stopping it is dropping it and app quit can stop it all.
- API functions that must return app state synchronously read a mirror in
  `Shared` (see `get_value`).
- Lua code never borrows `App` directly. API functions that need the app push a
  `Command`, and every place where gpui calls into Lua must call
  `Runtime::flush(cx)` afterwards. Those places are the script load, `render`,
  `render_item` and component hooks (through `App::defer`), event handlers, and async callbacks
  (`Runtime::call_async`). The Rust entry points
  `Runtime::exec_file`, `exec_lua`, `run_command`, `load_plugins` and `reload` flush
  themselves. Host functions reach `App` only through `with_app`. Keep this queue model; it
  is why reaching the app needs no `unsafe`.
- Lua API style follows Neovim:
  - One `gpui` global.
  - `gpui.api.*` holds the flat, low-level Rust functions.
  - Options go in a trailing `opts` table.
  - Windows are integer handles.
  - Unknown option or style keys are errors. Wrap API errors with
    `api::located` so they point at the user's line.
- Every handler or key binding re-renders unless it returns `false`
  (`Runtime::wants_render`). New element handlers go in `HANDLERS`
  (`element.rs`), `events.rs` and `Builder::finish`, and in `types/gpui.lua`.
- Lua code that builds elements runs inside `Runtime::rendering`, which also makes
  store reads dependencies of the view, and elements are made with
  `Element::new`, which records the view that is rendering.
- Style keys are named exactly after gpui `Styled` methods.
- Never use `LuaString::to_str` or a `String` parameter for text from Lua: invalid
  UTF-8 is replaced, not an error. Use `to_string_lossy`, `text::option`, or where
  every element pays for the copy `text::lossy` / `text::shared`, for
  text and option names, `text::id` / `text::Id` for element ids and keys (keeps
  them distinct), `text::path` for file paths (keeps the bytes).
- Report Lua errors with `report_error` (message and traceback to stderr), and
  print anything else with `print_err!` (`runtime.rs`), never `eprintln!`: that
  panics if stderr is a closed pipe, and a panic in a gpui callback aborts the app.
  Never panic on bad Lua input.
- Don't edit `KANBAN.md` from a worker branch. The lead owns it.
- Only the lead pushes: `main` to `origin`, after each finished piece of work whose checks pass
  (the person allowed this on 2026-12-24). Never force-push, and never push other branches.
