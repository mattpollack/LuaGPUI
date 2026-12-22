//! The bug that `vendor/luajit-src` fixes (see its `LUAGPUI.md`): on ARM64, code
//! compiled by LuaJIT misplaced an upvalue whose memory was right before that of the Lua
//! state. An allocator that puts upvalues there makes sure of what is rare otherwise.
//!
//! The Lua code runs in a child process, because without the fix it crashes.

#![cfg(target_arch = "aarch64")]

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::ffi::{CStr, c_void};
use std::process::Command;

use luagpui::mlua::ffi;

const ALIGN: usize = 16;
/// Room for upvalues before the state.
const ROOM: usize = 256;

/// The block that has the state, and how much of the room before it is used.
#[derive(Default)]
struct Arena {
    state: usize,
    size: usize,
    used: usize,
    /// How large an upvalue is, while they go in the room.
    upvalue: Option<usize>,
}

fn layout(size: usize) -> Layout {
    Layout::from_size_align(size, ALIGN).unwrap()
}

unsafe extern "C" fn allocate(
    arena: *mut c_void,
    old: *mut c_void,
    old_size: usize,
    size: usize,
) -> *mut c_void {
    // SAFETY: LuaJIT passes what `run` gave it, and blocks that came from here with
    // their sizes. Nothing else refers to the arena meanwhile.
    unsafe {
        let arena = &mut *arena.cast::<Arena>();
        let in_arena =
            (arena.state.wrapping_sub(ROOM)..arena.state + arena.size).contains(&(old as usize));
        if size == 0 {
            if !old.is_null() && !in_arena {
                dealloc(old.cast(), layout(old_size));
            }
            return std::ptr::null_mut();
        }
        if !old.is_null() {
            assert!(!in_arena, "neither the state nor an upvalue is resized");
            return realloc(old.cast(), layout(old_size), size).cast();
        }
        if arena.state == 0 {
            // The first one is the state.
            arena.state = alloc(layout(ROOM + size)) as usize + ROOM;
            arena.size = size;
            return arena.state as *mut c_void;
        }
        if arena.upvalue == Some(size) && arena.used + size <= ROOM {
            arena.used += size.next_multiple_of(ALIGN);
            return (arena.state - arena.used) as *mut c_void;
        }
        alloc(layout(size)).cast()
    }
}

const SCRIPT: &CStr = c"
  jit.opt.start('hotloop=2')
  room()
  local last, step = 0, 1
  -- `step` never changes, so LuaJIT compiles `set` in as a constant, and with it the
  -- address of `last`. A read of `last` would be checked for its type; a write isn't.
  local function set(n) last = n + step end
  local function get() return last end
  -- Returning closes the upvalues, so that their values are in them.
  return set, get
";

const LOOP: &CStr = c"
  local set, get = ...
  for i = 1, 1000 do set(i) end
  assert(get() == 1001, 'got ' .. tostring(get()))
";

/// `room()`: the next upvalues go in the room.
unsafe extern "C-unwind" fn room(state: *mut ffi::lua_State) -> std::ffi::c_int {
    // SAFETY: the allocator's data is the arena.
    unsafe {
        let mut arena = std::ptr::null_mut();
        ffi::lua_getallocf(state, &mut arena);
        // sizeof(GCupval)
        (*arena.cast::<Arena>()).upvalue = Some(48);
    }
    0
}

fn run() {
    let mut arena = Arena::default();
    // SAFETY: plain use of the Lua API, on a state of our own.
    unsafe {
        let arena: *mut Arena = &mut arena;
        let state = ffi::lua_newstate(allocate, arena.cast());
        assert!(!state.is_null());
        ffi::luaL_openlibs(state);
        ffi::lua_pushcfunction(state, room);
        ffi::lua_setglobal(state, c"room".as_ptr());
        let check = |status| {
            if status != 0 {
                let message = CStr::from_ptr(ffi::lua_tostring(state, -1));
                panic!("{}", message.to_string_lossy());
            }
        };
        check(ffi::luaL_loadstring(state, LOOP.as_ptr()));
        check(ffi::luaL_loadstring(state, SCRIPT.as_ptr()));
        check(ffi::lua_pcall(state, 0, 2, 0));
        assert!((*arena).used > 0, "no upvalue is before the state");
        check(ffi::lua_pcall(state, 2, 0, 0));
        ffi::lua_close(state);
    }
}

#[test]
fn upvalues_right_before_the_state_are_read_correctly() {
    const CHILD: &str = "LUAGPUI_TEST_LUAJIT";
    if std::env::var_os(CHILD).is_some() {
        return run();
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "upvalues_right_before_the_state_are_read_correctly",
        ])
        .arg("--nocapture")
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "LuaJIT without the fix of vendor/luajit-src? {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
