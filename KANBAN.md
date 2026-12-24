# Board

<!--
This file is the project's kanban board and its only state. The lead session
keeps it up to date; people can edit it too.

Format:
  ## Column name
  - [ ] **T-001** Card title
    Indented lines under a card are its detail (notes, worker, branch).

Card ids are T-001, T-002, ... and never reused. Move a card by moving its
lines to another column. Check the box (- [x]) when the card is finished and
move it to Done.

A card that cannot move until something outside the lead's reach changes (the
person paused it, a decision or a credential is missing) is blocked: mark it
- [~] and give the reason as its first detail line. A blocked card is not
open: autopilot does not count it or pick it up. Set it back to - [ ] when
the block is lifted.
-->

## Backlog

## In Progress

## Review
- [ ] **T-041** LuaGPUI: decode %-encoded names and passwords in web addresses
  `gpui.http` sends `https://user:p%40ss@host` with the password as written instead of `p@ss`; `gpui.ws` does it right. Found while building T-040 by reading ureq's source; confirm with a test first.
  Fixed; the checks are running, together with those of T-040.
- [ ] **T-040** LuaGPUI: WebSockets, live connections to servers from Lua
  Chosen by the person (Q-10). `gpui.ws.connect`: text and binary messages, ping, clean closing, wss with the same certificate and proxy rules as `gpui.http`; example and tests against a local server.
  Merged; the full checks are running on main.

## Done
- [x] **T-039** LuaGPUI: scroll areas that stay at their end (chat, logs) unless the user scrolled up
  `stick_to_end = true` on `gpui.ui.scroll`, asked for by the ModelStudio project. Also `gpui.api.scroll_to(win, id, "start"|"end")` for lists and everything else that scrolls. Example: examples/chat.lua. Tested headless; not seen in a real window (the screen was locked). Done 2026-12-24.
- [x] **T-038** LuaGPUI: show a Rust app's own live picture (such as a 3D view) in a Lua window
  `LivePicture` shows frames pushed from any thread; also `Host::element` for a host's own elements, `luagpui::channel` from threads to Lua, `on_pinch`, and `ev.bounds`. About 1.8 ms of main-thread time per frame at 1200x800, 5.9 ms at 3000x2000. Frame rate in a real window not measured (the person chose to go without). Example: examples/live-picture. Merged 2026-12-24.
- [x] **T-037** LuaGPUI: layout primitives for composing elements (row, column, grid, overlay, spacer, ...)
  Also `scroll`, `center`, `expand` and `divider` in `gpui.ui`, with the same options everywhere; README "Layout", examples/layout.lua (a small mail app). 12% less work per frame than divs with style tables, 13% more than prepared styles. Not included: grids that choose their number of columns by the width. Done 2026-12-22.
- [x] **T-036** LuaGPUI: fix a rare LuaJIT crash on Apple Silicon
  A bug in LuaJIT itself (also in its newest version): a write to a wrong address in compiled Lua code. Fixed in our copy, vendor/luajit-src; a test crashes without the fix. Rust apps that embed LuaGPUI need two lines in their Cargo.toml (README, Embedding). Report for LuaJIT written for the person to post (Product tab). Done 2026-12-22.
- [x] **T-035** LuaGPUI widgets 2: tabs, table, split panes, dropdown, context menu, dialog
  Also `menu_button`, `gpui.menu.popup`, and `popup` and `context_menu` on every element. The file browser uses the table, split and menu. Seen in light and dark; clicks, drags and keys tested headless only. Tables don't scroll sideways. Merged 2026-12-22.
- [x] **T-034** LuaGPUI widgets 1: button, checkbox, switch, radio group, slider, progress, tooltip
  Also a text field with label and error text, and `tooltip`, `focus_ring` and `on_mouse_drag` on every element. The examples use them and look right in light mode. Dragging and keys tested headless only. Merged 2026-12-22.
- [x] **T-032** LuaGPUI: HTTP requests from Lua, and images from web addresses
  `gpui.http.request` (cancel, limits, streaming, save to file), `gpui.json`, web addresses in `gpui.ui.img`, `reload_image`. Client: ureq with rustls; the binary grows by 4.4 MB. No HTTP/2 or WebSockets. Merged 2026-12-22.
- [x] **T-033** LuaGPUI: app menus from Lua (menu bar with shortcuts, running Lua functions or user commands)
  `gpui.menu.set/update/get/default`; apps get a default menu bar with Quit, Edit and Window. Quit and Close ask `on_close_request`. macOS only. Nobody has pressed the real shortcuts yet. Merged 2026-12-22.
- [x] **T-031** LuaGPUI: light and dark themes that follow the system appearance
  `"@accent"` and other named colours in any style, `gpui.theme`, `ThemeChanged`. Follows the system by default. The frame benchmark didn't change. Several older examples still have fixed dark colours. Not tried: switching the real macOS setting. Merged 2026-12-22.
- [x] **T-029** LuaGPUI: window control from Lua (position, minimum size, close, resize, fullscreen, window events)
  New `open_window` options, `gpui.api.win_*`, `list_wins`, `Win*` events, `on_close_request`; quitting works with a message box open. gpui can't move an open window. Not seen on an unlocked screen yet: focus events, staying in fullscreen, floating windows, restoring a minimized window. Merged 2026-12-22.
- [x] **T-030** LuaGPUI: clipboard, open/save dialogs, message boxes, opening URLs and files
  `gpui.clipboard`, `gpui.dialog`, `gpui.api.open_url/open_path/reveal_path`. Tested headless only: nobody has seen the real dialogs yet (try examples/dialogs.lua). Merged 2026-12-22.
- [x] **T-025** LuaGPUI perf: opt-in gpui subtree caching for components with a fixed size
  `Component(props, { cached = { w=, h= } })`. Changing one counter beside 1,000 nodes takes 91% less work, one of 100 counters 63% less. Off by default. The file browser's preview uses it. Merged 2026-12-22.
- [x] **T-028** LuaGPUI: investigate the todo example's window vanishing once, and small polish from the visual review
  Not reproduced (30,000 random steps, live runs); most likely the test driver closed the window. Fixed two real silent deaths: closed stderr aborted the app, fatal LuaJIT errors exited without a message. Clearer image errors, example polish. Merged 2026-12-22.
- [x] **T-024** LuaGPUI perf: pre-parsed styles (gpui.style{...}) and cheaper element userdata
  1,000-node Lua frame 3.4x -> 2.0x Rust with plain tables, 1.8x with gpui.style (instructions). Plain div/text styles cached by content; styles compose as lists; T-019 regression fixed. Not cached: img, svg, input, list. Merged 2026-12-22.
- [x] **T-027** LuaGPUI visual review: screenshot every example and fix what looks wrong
  Every example and overlay seen in a real window; 8 visible defects fixed (reload error banner, palette corners, form/todo/biglist/events/styles). Not checked: resizing, light mode, real IME, cursor shapes. Merged 2026-12-22.
- [x] **T-026** LuaGPUI: pending set_value/scroll_to can be dropped; tab doesn't scroll focused element into view
  Bug was real (reproduced, fixed; renders counted per window). Focus by tab, click or gpui.api.focus scrolls the element into view, also through components. Tab in a list reaches only the drawn rows (documented). Merged 2026-12-22.
- [x] **T-022** Built-in command line / palette for user commands in LuaGPUI apps
  gpui.cmdline (history, name+arg completion, inline errors), gpui.palette, gpui.ui.select / input_prompt, per-window overlay slot surviving reload; keymap opt input=false. Files example uses it. Overlays not yet seen by eye. Merged 2026-12-22.
- [x] **T-023** LuaGPUI image memory cap and svg cache invalidation
  LRU cap by decoded bytes (256 MB default; gpui.api.set_image_cache, Host::image_cache_bytes), never evicts on-screen images, frees GPU textures; svgs re-read on mtime/size change via svg().data. Merged 2026-12-22.
- [x] **T-020** LuaGPUI focus and input polish: immediate focus, tab navigation, on_focus/on_blur, stop propagation
  Immediate focus (no lost keys), tab/shift-tab with tab_index/tab_stop, on_focus/on_blur, ev:stop_propagation(), multiline inputs with wrap, undo/redo, caret blink without Lua. examples/form.lua not yet seen by eye. Merged 2026-12-22.
- [x] **T-018** LuaGPUI shared state: notify all windows / observable store for cross-component state
  gpui.store(initial): reads during render track dependents, assignment re-renders exactly them; survives reload in gpui.g. examples/store.lua. Merged 2026-12-22.
- [x] **T-017** Component-scoped async in LuaGPUI: self:async, self:system, self:timer
  Re-render only the component, cancelled/killed on unmount. Plain gpui.async.run still re-renders all windows. Merged 2026-12-22.
- [x] **T-015** Benchmark Lua-driven rendering against equivalent pure-Rust gpui views
  crates/luagpui-bench + docs/perf.md: full frame Lua ≈2.5–3.2× Rust; components halve work for local changes; top cost style-table parsing (28%). Small style.rs win (-27% instructions). Merged 2026-12-22.
- [x] **T-019** LuaGPUI robustness: lossy UTF-8 text, img on_error/fallback, image cache invalidation
  Lossy U+FFFD everywhere text is shown (ids keep byte identity), img fallback/loading/on_error, own image cache keyed by mtime+size (old image freed). Left: svg cache stale, no image memory cap, URL images unsupported (gpui stub HTTP client). Merged 2026-12-22.
- [x] **T-016** gpui.fs: async readdir/stat/read and vim.fs-style path helpers for Lua
  readdir/stat/read/write/mkdir/remove (callback, coroutine-yield, or _sync), error tables {code,message,path}, path helpers, gpui.fs.watch. readdir 10k entries ≈25 ms. Files example ported (-86 lines). Merged 2026-12-22.
- [x] **T-021** LuaGPUI CLI and process ergonomics: script args in `arg`, clearer gpui.system errors
  luagpui [--watch] [--] file.lua args → arg/gpui.argv, Host::args; gpui.system checks cwd, distinct ENOENT/EACCES/ENOTDIR, opts.on_error error tables; async.system returns nil, err. Merged 2026-12-22.
- [x] **T-014** Example Lua apps: file browser (counter, todo exist)
  examples/files/: two-pane browser, filter, previews, keymaps, :Cd/:Refresh, reload-safe; tested in a real window. 12 API rough edges → T-016..T-022; harness now auto-discovers examples/*/init.lua. Merged 2026-12-22.
- [x] **T-006** Lua components with state: views backed by gpui Entities, notify → re-render
  gpui.component{init,render,mount,unmount}; each instance a LuaView entity keyed by parent+def+key; self:set/update/notify/wrap/on_cleanup; views cache Lua output and only re-run Lua when notified; reload keeps state. Left: layout/paint still whole-window. Merged 2026-12-22.
- [x] **T-013** Test harness: cargo tests with gpui's test context + Lua example smoke tests
  example_tests.rs: every examples/*.lua, app/, host-app run headless incl. 4s of clock; SKIP allowlist. Merged 2026-12-22.
- [x] **T-012** LuaLS type annotations and API docs for the Lua side of LuaGPUI
  types/gpui.lua (style block generated from style.rs; tests check style keys and gpui.api/ui/uv/async both ways), .luarc.json, luagpui --types-path. Not checked by lua-language-server (not installed). Merged 2026-12-22.
- [x] **T-011** Hot reload of Lua UI code without restarting the app
  luagpui --watch / Host::watch, :Reload, gpui.api.reload, gpui.g, LuaReload autocmd; old module tables forward to new; windows, focus and input text survive; failed reload keeps old code + restores keymaps/commands. Merged 2026-12-22.
- [x] **T-010** Embedding API: Rust gpui apps expose their own APIs to Lua extensions
  luagpui::Host (module/function/runtime_path, run or attach(cx)), with_app → App via command queue, plugin/*.lua autoload, user commands, examples/host-app. Merged 2026-12-22.
- [x] **T-009** Text input and virtualized lists (uniform_list) exposed to Lua
  gpui.ui.input (IME, selection, clipboard, controlled value), gpui.ui.list (100k rows, only visible rows call Lua), get/set_value, scroll_to; examples todo.lua, biglist.lua. Left: multi-line, undo, caret blink. Not yet seen by eye. Merged 2026-12-22.
- [x] **T-007** Lua event handling: mouse, hover, keyboard, focus, actions and keybindings
  on_mouse_*/hover/scroll/key_*/drag/drop, focusable + gpui.api.focus, gpui.keymap.set/del/list via one generic gpui action. Handler returning false skips re-render. Left: propagation stop, tab nav, on_focus/blur, file drops. Merged 2026-12-22.
- [x] **T-008** Async from Lua: timers and background tasks via gpui executors + Lua coroutines
  gpui.uv.new_timer, gpui.system (vim.system-like, std threads → main thread via channel), gpui.async.run/sleep/system/await; all Lua windows re-render after async callbacks. Merged 2026-12-22.
- [x] **T-005** Bind gpui elements and styling to Lua (div, text, img, flex layout, colors)
  Nearly all Styled keys + gpui shorthand names (p_4, rounded_tl_md), hover/active, gpui.ui.text/img/svg, examples/styles.lua. Lead fixed img/svg root under Host at merge. Merged 2026-12-22.
- [x] **T-004** Spike: open a gpui window and render text from a Lua script
  examples/hello.lua, counter.lua, app/ work; Lua command queue flushed after every gpui→Lua entry; 14 tests incl. headless click test. Merged 2026-12-22.
- [x] **T-003** Scaffold the LuaGPUI Cargo workspace, README and CLAUDE.md
  gpui =0.3.0 + gpui_platform (runtime_shaders, no Metal Toolchain needed), mlua 0.12.3 luajit+vendored. Merged 2026-12-22.
- [x] **T-002** Choose the Lua runtime and API style for LuaGPUI
  Person (2026-12-22): LuaJIT; API modeled on Neovim's Lua API (global `gpui` like `vim`, gpui.api/keymap/schedule, opts tables, init.lua + lua/ runtime path). Element trees: table-based gpui.ui.div(opts, children) (lead's call; Neovim has no UI tree).
- [x] **T-001** Install the Rust toolchain on this Mac (LuaGPUI needs cargo)
  rustup stable 1.100.1 in ~/.cargo (2026-12-22). Shells need ~/.cargo/bin on PATH.
