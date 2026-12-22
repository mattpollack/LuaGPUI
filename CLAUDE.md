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
cargo run -p luagpui-cli -- examples/hello.lua
```

A clean build of gpui takes several minutes. Run long builds detached.

To smoke-test an example, run `target/debug/luagpui examples/x.lua 2>err &`
(or `target/debug/host-app 2>err &`),
kill it after about 5 seconds, then check that `err` is empty. Real windows
need a GUI session. Tests use gpui's `TestAppContext` instead.

## Layout

- `crates/luagpui/src/`
  - `lib.rs`: module list and re-exports (`Host`, `with_app`, `Runtime`, `gpui`, `mlua`). `run(script)` is `Host::new().init(script).run()`.
  - `host.rs`: `Host`, the embedding builder (`init`, `runtime_path`, `module`, `function`, `build`, `attach`, `run`), and `with_app`, which queues a host callback as `Command::App`.
  - `plugin.rs`: the runtime path (kept in Lua app data), the `require` searcher for `<rtp>/lua/`, `plugin/*.lua` sourcing, and `gpui.api.list_runtime_paths`.
  - `command.rs`: user commands (`gpui.api.create_user_command`, `exec_command`, `del_user_command`, `get_commands`) and `Runtime::run_command`.
  - `runtime.rs`: `Runtime`, which holds the single `mlua::Lua` and the command queue. It also has `flush`, which executes queued commands against `&mut App`, and `report_error`.
  - `api.rs`: installs the `gpui` global (`gpui.api.*`, `gpui.ui.*`, `gpui.schedule`, `gpui.defer_fn`).
  - `element.rs`: `ElementDesc`/`Node`/`Element` userdata, which are immutable descriptions that Lua builds (`div`, `text`, `img`, `svg`).
  - `style.rs`: style tables, turned into `StyleOp`s and then into `Styled` calls on a `StyleRefinement` (so they serve every element kind and `hover`/`active`). New style keys go in the `FLAGS`, `LENGTHS`, `COLORS`, `NUMBERS`, `STRINGS` or `CHOICES` tables. gpui's preset methods (`p_4`, `rounded_md`, `border_2`) are decoded by `decode_preset` from the `*_PREFIXES`/`*_SUFFIXES` tables, which mirror `gpui-macros`' `styles.rs`. `LENGTHS` order is the apply order (general before specific).
  - `view.rs`: `LuaView`, the gpui root view of a Lua window. It calls Lua `render` and turns the descriptions into gpui elements.
  - `tests.rs`, `view_tests.rs`, `host_tests.rs`: tests.
- `crates/luagpui-cli/`: the `luagpui [file.lua]` binary. It defaults to `./init.lua`.
- `examples/`: Lua examples. `examples/app/` is a Neovim-style app directory (`init.lua` and `lua/`).
- `examples/host-app/`: a workspace crate (binary `host-app`) that embeds LuaGPUI with `Host::attach`. Its sample plugin is in `runtime/plugin/` and `runtime/lua/`.

## Conventions

- Keep gpui pinned to an exact version (`=0.3.0` in the root `Cargo.toml`),
  with `gpui_platform` pinned to the same version. gpui is pre-1.0 and breaks
  APIs between releases. Upgrading is a deliberate change of its own.
- The Lua runtime is LuaJIT (the person decided this). It is selected only in
  `crates/luagpui/Cargo.toml` (`[features] default = ["luajit"]`). mlua's
  `vendored` feature builds it, so no system Lua is needed.
- `gpui_platform` uses `runtime_shaders`, so the build doesn't need Xcode's
  Metal Toolchain component.
- Threading:
  - There is one Lua state, and it lives on gpui's main thread.
  - mlua is used non-`Send` (no `send` feature). Never move Lua values to
    background threads. For async work, use gpui's foreground executor
    (`cx.spawn`) and come back to the main thread before touching Lua.
- Lua code never borrows `App` directly. API functions that need the app push a
  `Command`, and every place where gpui calls into Lua must call
  `Runtime::flush(cx)` afterwards. Those places are the script load, `render`
  (through `App::defer`), event handlers and timers. The Rust entry points
  `Runtime::exec_file`, `exec_lua`, `run_command` and `load_plugins` flush
  themselves. Host functions reach `App` only through `with_app`. Keep this queue model; it
  is why the binding needs no `unsafe`.
- Lua API style follows Neovim:
  - One `gpui` global.
  - `gpui.api.*` holds the flat, low-level Rust functions.
  - Options go in a trailing `opts` table.
  - Windows are integer handles.
  - Unknown option or style keys are errors. Wrap API errors with
    `api::located` so they point at the user's line.
- Style keys are named exactly after gpui `Styled` methods.
- Report Lua errors with `report_error` (message and traceback to stderr).
  Never panic on bad Lua input.
- Don't edit `KANBAN.md` from a worker branch. The lead owns it.
