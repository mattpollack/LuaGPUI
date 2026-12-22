# Why this copy is here

This is [luajit-src](https://crates.io/crates/luajit-src) 210.7.5+63c8f1a, the crate
that builds LuaJIT for mlua, with one line of LuaJIT changed. The `[patch.crates-io]`
section of the workspace's `Cargo.toml` puts it in place of the one on crates.io.

The change is in `luajit2/src/lj_asm_arm64.h`, in `asm_fuseahuref`, marked `LuaGPUI:`.
`Cargo.toml` also has a `[lints]` section, against a warning in the crate's own code.

## The bug

On ARM64, compiled code addresses an upvalue relative to the Lua state if it is close
enough to it. `asm_fuseahuref` returns that offset, or a register with the bit `FUSE_REG`
(`0x40000000`) set. For an upvalue less than 256 bytes *before* the state the offset is
negative, so it has that bit set, too, and is taken for a register. The code then reads
or writes somewhere else. Reads mostly find a value of the wrong type and go on in the
interpreter, so nothing is wrong; a write, or an unlucky read, corrupts memory or crashes.

It needs a function that LuaJIT compiled in as a constant (one with an upvalue that never
changes, too) and an upvalue that is assigned to, at that place in memory: rare, but any
Lua code can hit it.

With the change, such an upvalue is addressed like one that is far away.

`crates/luagpui/tests/luajit_patch.rs` provokes the bug with an allocator of its own, and
crashes without the change. LuaJIT's `v2.1` branch had the bug on 2026-12-22.

## Upgrading

When mlua wants a newer luajit-src, look at `asm_fuseahuref` there. If the bug is fixed,
delete this directory and the `[patch.crates-io]` section, and keep the test. If not, copy
the new crate here (without `.cargo*`, `.github`, `Cargo.lock`, `Cargo.toml.orig`,
`.gitmodules` and `update.sh`) and change the line again. Cargo warns about an unused patch
if the versions don't match, and the test fails.
