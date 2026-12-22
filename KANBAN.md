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
- [ ] **T-005** Bind gpui elements and styling to Lua (div, text, img, flex layout, colors)
  Table-based opts (Neovim style), style keys named after gpui's Styled methods so gpui docs carry over.
- [ ] **T-006** Lua components with state: views backed by gpui Entities, notify → re-render
- [ ] **T-007** Lua event handling: mouse, hover, keyboard, focus, actions and keybindings
- [ ] **T-008** Async from Lua: timers and background tasks via gpui executors + Lua coroutines
- [ ] **T-009** Text input and virtualized lists (uniform_list) exposed to Lua
- [ ] **T-010** Embedding API: Rust gpui apps expose their own APIs to Lua extensions
  The "extended in Lua" half of the goal: a host app loads Lua plugins that add views/commands.
- [ ] **T-011** Hot reload of Lua UI code without restarting the app
- [ ] **T-012** LuaLS type annotations and API docs for the Lua side of LuaGPUI
- [ ] **T-013** Test harness: cargo tests with gpui's test context + Lua example smoke tests
- [ ] **T-014** Example Lua apps: counter, todo list, file browser
- [ ] **T-015** Benchmark Lua-driven rendering against equivalent pure-Rust gpui views

## In Progress
- [ ] **T-003** Scaffold the LuaGPUI Cargo workspace, README and CLAUDE.md
  Crates: `luagpui` (bindings library, gpui + mlua), `luagpui-cli` (runs `luagpui app.lua`), `examples/`. Pin gpui version.
  Research (2026-12-22): crates.io has gpui 0.2.2 (pre-1.0, breaking changes; pin exactly), newer snapshots as gpui-pre 0.3.x / community fork gpui-ce. mlua 0.12.x; use its `vendored` feature so no system Lua is needed. No existing gpui↔Lua binding found.
- [ ] **T-004** Spike: open a gpui window and render text from a Lua script
  Proves the core model: one Lua state on gpui's main thread, Lua render fn → gpui element tree each frame.
  Worker luagpui-scaffold-lua-ren-0649 (branch work/luagpui-scaffold-lua-ren-0649) doing T-003+T-004; LuaJIT + Neovim-style API (T-002).

## Review

## Done
- [x] **T-002** Choose the Lua runtime and API style for LuaGPUI
  Person (2026-12-22): LuaJIT; API modeled on Neovim's Lua API (global `gpui` like `vim`, gpui.api/keymap/schedule, opts tables, init.lua + lua/ runtime path). Element trees: table-based gpui.ui.div(opts, children) (lead's call; Neovim has no UI tree).
- [x] **T-001** Install the Rust toolchain on this Mac (LuaGPUI needs cargo)
  rustup stable 1.100.1 in ~/.cargo (2026-12-22). Shells need ~/.cargo/bin on PATH.
