//! `gpui.clipboard`: the system's clipboard.
//!
//! ```text
//! gpui.clipboard.read(cb?)          text, or nil if there is none
//! gpui.clipboard.write(text)
//! gpui.clipboard.read_image(cb?)    { format, data }, or nil if there is none
//! gpui.clipboard.write_image({ format, data })
//! ```
//!
//! Only the `App` can read the clipboard, and Lua can't borrow it. A copy kept
//! for a synchronous read would be stale as soon as another app copies
//! something, so reading has the two forms of [`crate::yielding`]. Reads and
//! writes happen in the order of the calls.

use gpui::{App, ClipboardEntry, ClipboardItem, ClipboardReadError, Image, ImageFormat};
use mlua::{Lua, MultiValue, Table, Value};

use crate::api::{located, push};
use crate::fs::error_value;
use crate::runtime::{Command, Runtime};
use crate::yielding::{Answer, Args, function};

/// Named by file extension.
const FORMATS: [ImageFormat; 9] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Webp,
    ImageFormat::Gif,
    ImageFormat::Svg,
    ImageFormat::Bmp,
    ImageFormat::Tiff,
    ImageFormat::Ico,
    ImageFormat::Pnm,
];

/// The text of an item. Copied files without a text of their own give their
/// paths, one per line.
fn item_text(item: &ClipboardItem) -> Option<String> {
    let strings: Vec<&str> = item
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::String(s) => Some(s.text().as_str()),
            _ => None,
        })
        .collect();
    if !strings.is_empty() {
        return Some(strings.concat());
    }
    let paths: Vec<String> = item
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths()),
            _ => None,
        })
        .flatten()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    (!paths.is_empty()).then(|| paths.join("\n"))
}

fn image_table(lua: &Lua, item: &ClipboardItem) -> mlua::Result<Option<Table>> {
    let image = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(image),
        _ => None,
    });
    let Some(image) = image else { return Ok(None) };
    let t = lua.create_table()?;
    t.set("format", image.format().extension())?;
    t.set("data", lua.create_string(image.bytes())?)?;
    Ok(Some(t))
}

/// Reads the clipboard now; `convert` makes the Lua value.
fn read(
    rt: &Runtime,
    convert: fn(&Lua, &ClipboardItem) -> mlua::Result<Value>,
    cx: &mut App,
) -> impl Future<Output = mlua::Result<Answer>> + use<> {
    let reading = cx.read_from_clipboard_async();
    let lua = rt.lua.clone();
    async move {
        match reading.await {
            Ok(item) => {
                let value = item.map(|item| convert(&lua, &item)).transpose()?;
                Ok((None, value.unwrap_or(Value::Nil), Value::Nil))
            }
            Err(e) => {
                let code = match e {
                    ClipboardReadError::Denied(_) => "EACCES",
                    _ => "ENOTSUP",
                };
                let err = error_value(&lua, code, &e.to_string(), None)?;
                Ok((Some(err), Value::Nil, Value::Nil))
            }
        }
    }
}

fn write(lua: &Lua, item: ClipboardItem) {
    push(
        lua,
        Command::App(Box::new(move |cx| cx.write_to_clipboard(item))),
    );
}

fn parse_image(args: &mut Args) -> mlua::Result<Image> {
    let (mut format, mut data) = (None, None);
    args.opts(|args, key, value| {
        match key {
            "format" => {
                let name = args.text("opts.format", value)?;
                let found = FORMATS.into_iter().find(|f| f.extension() == name);
                format = Some(found.ok_or_else(|| {
                    let names = FORMATS.map(ImageFormat::extension).join(", ");
                    args.error(format!("unknown format '{name}' (one of {names})"))
                })?);
            }
            "data" => match value {
                Value::String(s) => data = Some(s.as_bytes().to_vec()),
                other => return Err(args.expected("opts.data", "a string", other)),
            },
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    match (format, data) {
        (Some(format), Some(data)) => Ok(Image::from_bytes(format, data)),
        _ => Err(args.error("opts.format and opts.data are required")),
    }
}

/// Installs `gpui.clipboard`. Needs `gpui.async`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let clipboard = lua.create_table()?;
    clipboard.set(
        "read",
        function(
            lua,
            gpui,
            "gpui.clipboard.read",
            |_| Ok(()),
            |rt, (), cx| {
                let convert = |lua: &Lua, item: &ClipboardItem| match item_text(item) {
                    Some(text) => lua.create_string(text).map(Value::String),
                    None => Ok(Value::Nil),
                };
                read(rt, convert, cx)
            },
        )?,
    )?;
    clipboard.set(
        "read_image",
        function(
            lua,
            gpui,
            "gpui.clipboard.read_image",
            |_| Ok(()),
            |rt, (), cx| {
                let convert = |lua: &Lua, item: &ClipboardItem| {
                    Ok(image_table(lua, item)?.map_or(Value::Nil, Value::Table))
                };
                read(rt, convert, cx)
            },
        )?,
    )?;
    clipboard.set(
        "write",
        lua.create_function(|lua, values: MultiValue| {
            let name = "gpui.clipboard.write";
            let mut args = Args { name, values };
            let value = args.next();
            let text = args.text("text", &value).map_err(|e| located(lua, e))?;
            write(lua, ClipboardItem::new_string(text));
            Ok(())
        })?,
    )?;
    clipboard.set(
        "write_image",
        lua.create_function(|lua, values: MultiValue| {
            let name = "gpui.clipboard.write_image";
            let mut args = Args { name, values };
            let image = parse_image(&mut args).map_err(|e| located(lua, e))?;
            write(lua, ClipboardItem::new_image(&image));
            Ok(())
        })?,
    )?;
    gpui.set("clipboard", clipboard)
}
