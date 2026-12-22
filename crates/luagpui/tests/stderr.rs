//! What an app prints when it is about to die, and that printing doesn't kill
//! it. Each test runs itself again as a child process, because the outcome is
//! an exit status. (The unit tests' build of the crate prints differently.)

use std::process::{Command, Output, Stdio};

use luagpui::{Host, mlua};

const CHILD: &str = "LUAGPUI_STDERR_TEST_CHILD";

fn is_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs the test `name` of this file in a child process.
fn child(name: &str, stderr: Stdio) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap()
}

#[test]
fn reporting_an_error_survives_a_closed_stderr() {
    if is_child() {
        luagpui::report_error("a test", &mlua::Error::runtime("oops"));
        std::process::exit(7);
    }
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = child("reporting_an_error_survives_a_closed_stderr", writer.into());
    assert_eq!(out.status.code(), Some(7), "{:?}", out.status);
}

/// LuaJIT calls this function and then exits, if an error finds no handler. It
/// is called directly here: the test harness is an outer handler, unlike the
/// system callbacks in which gpui runs.
#[test]
fn a_fatal_lua_error_is_printed() {
    if is_child() {
        let rt = Host::new().build().unwrap();
        // SAFETY: a panic function is set (else this crashes, and the test
        // fails). It reads the string on top of the stack.
        unsafe {
            rt.lua().exec_raw::<()>((), |state| {
                let panic = mlua::ffi::lua_atpanic(state, ignore);
                mlua::ffi::lua_pushstring(state, c"boom".as_ptr());
                panic(state);
                mlua::ffi::lua_settop(state, 0);
            })
        }
        .unwrap();
        std::process::exit(7);
    }
    let out = child("a_fatal_lua_error_is_printed", Stdio::piped());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(7), "{:?}: {stderr}", out.status);
    assert!(stderr.contains("fatal Lua error"), "{stderr}");
    assert!(stderr.contains("boom"), "{stderr}");
}

unsafe extern "C-unwind" fn ignore(_: *mut mlua::lua_State) -> std::ffi::c_int {
    0
}
