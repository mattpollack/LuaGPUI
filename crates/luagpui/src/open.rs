//! Handing URLs and files to other apps:
//!
//! ```text
//! gpui.api.open_url(url)                    in the app for its scheme
//! gpui.api.open_path(path) -> ok, err       in the default app
//! gpui.api.reveal_path(path) -> ok, err     select it in Finder
//! ```
//!
//! No shell is involved: gpui passes a URL to the system's URL API, and a path
//! as an argument of its own. `open_url` and `open_path` are apart, because a
//! link in a document must not start a program: `open_url` takes no `file:`
//! URLs and never falls back to a path.

use std::io;
use std::path::{Path, PathBuf};

use gpui::App;
use mlua::{Lua, LuaString, MultiValue, Table, Value};

use crate::api::{located, push};
use crate::fs::{io_error_value, to_bytes};
use crate::runtime::Command;
use crate::text;
use crate::yielding::Args;

/// `url` as gpui's platforms accept it, or what is wrong with it.
fn check_url(url: &[u8]) -> Result<String, &'static str> {
    let colon = url.iter().position(|b| *b == b':').unwrap_or(0);
    let (scheme, rest) = url.split_at(colon);
    let valid = scheme.first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b));
    // One letter is a Windows drive.
    if !valid || scheme.len() < 2 || rest.len() < 2 {
        return Err("not a URL (such as \"https://example.com\")");
    }
    if scheme.eq_ignore_ascii_case(b"file") {
        return Err("file URLs are not opened; use gpui.api.open_path");
    }
    let mut out = String::with_capacity(url.len());
    for &byte in url {
        match byte {
            _ if byte.is_ascii_control() => return Err("the URL has a control character"),
            // Not allowed in a URL; browsers encode them too.
            b' ' | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' | 0x80.. => {
                out.push_str(&format!("%{byte:02X}"));
            }
            _ => out.push(char::from(byte)),
        }
    }
    Ok(out)
}

fn open_url(lua: &Lua, args: &mut Args) -> mlua::Result<()> {
    let url = string(args, "url")?;
    let checked = check_url(&url.as_bytes())
        .map_err(|e| args.error(format!("{e}: '{}'", url.to_string_lossy())))?;
    args.end()?;
    push(lua, Command::App(Box::new(move |cx| cx.open_url(&checked))));
    Ok(())
}

fn string(args: &mut Args, what: &str) -> mlua::Result<LuaString> {
    match args.next() {
        Value::String(s) => Ok(s),
        other => Err(args.expected(what, "a string", &other)),
    }
}

/// What the path functions return: `true`, or `nil` and an error table.
type Done = (Option<bool>, Option<Table>);

/// Calls `act` with the absolute path, if `check` finds the file.
fn with_path(
    lua: &Lua,
    args: &mut Args,
    check: fn(&Path) -> io::Result<()>,
    act: fn(&mut App, &Path),
) -> mlua::Result<Done> {
    let given = text::path(&string(args, "path")?);
    args.end()?;
    // Absolute, so that it can't be taken for an option or a URL.
    let checked = std::path::absolute(&given).and_then(|path| check(&path).map(|()| path));
    let path: PathBuf = match checked {
        Ok(path) => path,
        Err(e) => return Ok((None, Some(io_error_value(lua, &given, &e)?))),
    };
    push(lua, Command::App(Box::new(move |cx| act(cx, &path))));
    Ok((Some(true), None))
}

fn can_reveal(path: &Path) -> io::Result<()> {
    path.symlink_metadata()?;
    // gpui would show the wrong thing.
    if std::str::from_utf8(&to_bytes(path)).is_err() {
        let message = "the name is not valid UTF-8";
        return Err(io::Error::new(io::ErrorKind::Unsupported, message));
    }
    Ok(())
}

#[cfg(not(test))]
fn reveal(cx: &mut App, path: &Path) {
    cx.reveal_path(path);
}

// gpui's test platform panics.
#[cfg(test)]
fn reveal(_: &mut App, path: &Path) {
    REVEALED.with(|r| r.borrow_mut().push(path.into()));
}

#[cfg(test)]
thread_local! {
    pub(crate) static REVEALED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn install(lua: &Lua, api: &Table) -> mlua::Result<()> {
    api.set(
        "open_url",
        lua.create_function(|lua, values: MultiValue| {
            let name = "open_url";
            open_url(lua, &mut Args { name, values }).map_err(|e| located(lua, e))
        })?,
    )?;
    api.set(
        "open_path",
        lua.create_function(|lua, values: MultiValue| {
            let name = "open_path";
            with_path(
                lua,
                &mut Args { name, values },
                |path| path.metadata().map(drop),
                |cx, path| cx.open_with_system(path),
            )
            .map_err(|e| located(lua, e))
        })?,
    )?;
    api.set(
        "reveal_path",
        lua.create_function(|lua, values: MultiValue| {
            let name = "reveal_path";
            with_path(lua, &mut Args { name, values }, can_reveal, reveal)
                .map_err(|e| located(lua, e))
        })?,
    )
}
