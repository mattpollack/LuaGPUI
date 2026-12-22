//! The path helpers of `gpui.fs` (see [`crate::fs`]), like Neovim's `vim.fs`.
//!
//! They work on bytes, because a file name need not be valid UTF-8, and only
//! look at the text of a path: symlinks are not resolved.

/// Joins with `/`, leaving out empty parts and doubled slashes.
pub(crate) fn join<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for part in parts {
        if !part.is_empty() && !out.is_empty() {
            out.push(b'/');
        }
        out.extend_from_slice(part);
    }
    out.dedup_by(|a, b| *a == b'/' && *b == b'/');
    out
}

/// `path` without its trailing slashes, except for the root.
pub(crate) fn trim_end(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|b| *b != b'/') {
        Some(last) => &path[..=last],
        None => &path[..path.len().min(1)],
    }
}

/// Everything before the last part: `/` for `/a`, `.` for `a`.
pub(crate) fn dirname(path: &[u8]) -> &[u8] {
    let path = trim_end(path);
    match path.iter().rposition(|b| *b == b'/') {
        Some(slash) => trim_end(&path[..=slash]),
        None => b".",
    }
}

/// The last part; empty for the root.
pub(crate) fn basename(path: &[u8]) -> &[u8] {
    let path = trim_end(path);
    match path.iter().rposition(|b| *b == b'/') {
        Some(slash) => &path[slash + 1..],
        None => path,
    }
}

/// The directories above `path`, the nearest first.
pub(crate) fn parents(path: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut path = trim_end(path);
    // The text doesn't say what is above "..".
    while basename(path) != b".." {
        let parent = dirname(path);
        if parent == path {
            break;
        }
        out.push(parent);
        path = parent;
    }
    out
}

/// Expands a leading `~` and resolves `.`, `..` and doubled slashes.
pub(crate) fn normalize(path: &[u8], home: Option<&[u8]>) -> Vec<u8> {
    let expanded = match home {
        Some(home) if path == b"~" || path.starts_with(b"~/") => [home, &path[1..]].concat(),
        _ => path.to_vec(),
    };
    let absolute = expanded.starts_with(b"/");
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in expanded.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." if parts.last().is_some_and(|last| *last != b"..") => drop(parts.pop()),
            b".." if absolute => {}
            part => parts.push(part),
        }
    }
    let joined = parts.join(&b'/');
    match (absolute, joined.is_empty()) {
        (true, _) => [b"/", &joined[..]].concat(),
        (false, true) => b".".to_vec(),
        (false, false) => joined,
    }
}
