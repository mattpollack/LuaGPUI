//! Lua strings are bytes; gpui wants UTF-8. The conversions between them:
//!
//! * text to show: `LuaString::to_string_lossy`, which replaces invalid bytes
//!   with U+FFFD, so that a file name or a process's output never breaks a
//!   render. Option names and keywords are converted the same way: the
//!   "unknown option" error then shows them.
//! * element ids and component keys: [`id`], which keeps different strings
//!   different.
//! * file paths: [`path`], which keeps the bytes.

use std::borrow::Cow;
use std::path::PathBuf;

use gpui::SharedString;
use mlua::{FromLua, Lua, LuaString, Value};

use crate::element::rt_err;

/// The text in the bytes of a Lua string, copied only if it is invalid.
pub(crate) fn lossy(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) => String::from_utf8_lossy(bytes),
    }
}

/// `to_string_lossy` as gpui's string type, without a `String` in between.
pub(crate) fn shared(s: &LuaString) -> SharedString {
    lossy(&s.as_bytes()).into()
}

/// An option that is text: a string, or a number.
pub(crate) fn option(what: &str, key: &str, value: &Value) -> mlua::Result<String> {
    coerce(value).ok_or_else(|| {
        rt_err(format!(
            "{what}: opts.{key} must be a string, got {}",
            value.type_name()
        ))
    })
}

/// The text of a string or a number.
pub(crate) fn coerce(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.to_string_lossy()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// An id. Unlike in text, each invalid byte also leaves its value, because two
/// file names that differ only there must not become the same key.
pub(crate) fn id(s: &LuaString) -> String {
    let mut out = String::new();
    for chunk in s.as_bytes().utf8_chunks() {
        out.push_str(chunk.valid());
        for byte in chunk.invalid() {
            out.push_str(&format!("\u{FFFD}{byte:02x}"));
        }
    }
    out
}

/// An element id passed to a `gpui.api` function, converted like `opts.id`.
pub(crate) struct Id(pub String);

impl FromLua for Id {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        match &value {
            Value::String(s) => Ok(Self(id(s))),
            _ => String::from_lua(value, lua).map(Self),
        }
    }
}

/// A file path. Unix paths are bytes, and so are Lua strings.
pub(crate) fn path(s: &LuaString) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(&s.as_bytes()).into()
    }
    #[cfg(not(unix))]
    {
        s.to_string_lossy().into()
    }
}
