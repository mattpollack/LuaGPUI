//! Keeps `types/gpui.lua` (the LuaLS annotations) true.
//!
//! * The `gpui.StyleBase` class is generated from the tables in `style.rs`
//!   (see [`generate_style`]) and written between two marker lines. The test
//!   fails when the file differs from what the Rust tables produce; run
//!   `UPDATE_TYPES=1 cargo test -p luagpui types_` to rewrite the block.
//! * Every generated key is also fed to `parse_style`, so the file can't list
//!   a key the runtime rejects.
//! * Every function the runtime installs in `gpui.api`, `gpui.ui`, `gpui.uv`,
//!   `gpui.async`, `gpui.fs`, `gpui.http`, `gpui.ws`, `gpui.json`, `gpui.clipboard`, `gpui.dialog`, `gpui.theme`, `gpui.keymap`, `gpui.menu`, `gpui.cmdline` and `gpui.palette` must
//!   be declared in the file, and the reverse. So must every event handler option of elements.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mlua::{Table, Value};

use crate::runtime::Runtime;
use crate::style::keys::keys;

const BEGIN: &str = "-- BEGIN GENERATED gpui.StyleBase";
const END: &str = "-- END GENERATED gpui.StyleBase";

fn types_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../types/gpui.lua")
}

fn read_types() -> String {
    std::fs::read_to_string(types_path()).expect("types/gpui.lua is missing")
}

/// One style key: its name, the Lua type annotation and a sample value the
/// runtime must accept.
struct Field {
    name: String,
    ty: String,
    desc: String,
    sample: Value,
}

fn fields(lua: &mlua::Lua) -> mlua::Result<Vec<Field>> {
    let k = keys();
    let mut out = Vec::new();
    let mut add = |name: &str, ty: &str, desc: String, sample: Value| {
        out.push(Field {
            name: name.to_string(),
            ty: ty.to_string(),
            desc,
            sample,
        });
    };
    for n in &k.flags {
        add(n, "boolean", format!("`.{n}()`"), Value::Boolean(true));
    }
    for (n, kind) in &k.lengths {
        let accepts = match *kind {
            "any" => "any length, including \"auto\"",
            "definite" => "a length (no \"auto\")",
            _ => "px or rem only",
        };
        add(
            n,
            "gpui.Length",
            format!("`.{n}(length)`: {accepts}"),
            Value::Integer(1),
        );
    }
    for n in &k.colors {
        add(
            n,
            "gpui.Color",
            format!("`.{n}(color)`"),
            Value::Integer(0xffffff),
        );
    }
    for (n, kind) in &k.numbers {
        let (ty, sample) = match *kind {
            "font_weight" => ("gpui.FontWeight", Value::Integer(400)),
            "integer" => ("integer", Value::Integer(1)),
            _ => ("number", Value::Integer(1)),
        };
        add(n, ty, format!("`.{n}(n)`"), sample);
    }
    for n in &k.strings {
        add(
            n,
            "string",
            format!("`.{n}(name)`"),
            Value::String(lua.create_string("x")?),
        );
    }
    for (n, allowed) in &k.choices {
        let ty = if *n == "cursor" {
            "gpui.Cursor"
        } else {
            "gpui.TextAlign"
        };
        add(
            n,
            ty,
            format!("shorthand for the `{n}_*` flags"),
            Value::String(lua.create_string(allowed[0])?),
        );
    }
    for n in &k.presets {
        add(
            n,
            "boolean",
            "gpui preset".to_string(),
            Value::Boolean(true),
        );
    }
    Ok(out)
}

fn alias(name: &str, allowed: &[&str]) -> String {
    let union: Vec<_> = allowed.iter().map(|a| format!("\"{a}\"")).collect();
    format!("---@alias {name} {}\n", union.join("|"))
}

/// The text between (and including) the marker lines.
fn generate_style(lua: &mlua::Lua) -> mlua::Result<String> {
    let mut s = format!(
        "{BEGIN} (from crates/luagpui/src/style.rs; UPDATE_TYPES=1 cargo test -p luagpui types_)\n"
    );
    for (n, allowed) in &keys().choices {
        let name = if *n == "cursor" {
            "gpui.Cursor"
        } else {
            "gpui.TextAlign"
        };
        s += &alias(name, allowed);
    }
    s += "\n---@class gpui.StyleBase\n";
    for f in fields(lua)? {
        s += &format!("---@field {} {}? # {}\n", f.name, f.ty, f.desc);
    }
    s += END;
    Ok(s)
}

fn generated_range(text: &str) -> (usize, usize) {
    let start = text
        .find(BEGIN)
        .expect("BEGIN marker missing in types/gpui.lua");
    let end = text
        .find(END)
        .expect("END marker missing in types/gpui.lua")
        + END.len();
    (start, end)
}

#[test]
fn types_style_keys_match_the_rust_tables() {
    let lua = mlua::Lua::new();
    let expected = generate_style(&lua).unwrap();
    let text = read_types();
    let (start, end) = generated_range(&text);
    if text[start..end] == expected {
        return;
    }
    if std::env::var_os("UPDATE_TYPES").is_some() {
        let new = format!("{}{}{}", &text[..start], expected, &text[end..]);
        std::fs::write(types_path(), new).unwrap();
        return;
    }
    let have: BTreeSet<_> = text[start..end].lines().collect();
    let want: BTreeSet<_> = expected.lines().collect();
    let missing: Vec<_> = want.difference(&have).take(10).collect();
    let stale: Vec<_> = have.difference(&want).take(10).collect();
    panic!(
        "types/gpui.lua is out of date with style.rs. Run \
         `UPDATE_TYPES=1 cargo test -p luagpui types_`.\nmissing: {missing:#?}\nstale: {stale:#?}"
    );
}

#[test]
fn types_every_declared_style_key_is_accepted_at_runtime() {
    let rt = Runtime::new(None).unwrap();
    let lua = rt.lua();
    // Re-read the keys from the file, not from Rust, so a hand edit is caught.
    let text = read_types();
    let (start, end) = generated_range(&text);
    let declared: Vec<&str> = text[start..end]
        .lines()
        .filter_map(|l| l.strip_prefix("---@field "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let samples = fields(lua).unwrap();
    assert_eq!(declared.len(), samples.len());
    let div: mlua::Function = lua
        .globals()
        .get::<Table>("gpui")
        .unwrap()
        .get::<Table>("ui")
        .unwrap()
        .get("div")
        .unwrap();
    for name in declared {
        let sample = samples.iter().find(|f| f.name == name).unwrap_or_else(|| {
            panic!("types/gpui.lua declares style key '{name}' that Rust lacks")
        });
        let style = lua.create_table().unwrap();
        style.set(name, sample.sample.clone()).unwrap();
        let opts = lua.create_table().unwrap();
        opts.set("style", style).unwrap();
        div.call::<Value>(opts).unwrap_or_else(|e| {
            panic!("style key '{name}' (declared in types/gpui.lua) rejected: {e}")
        });
    }
}

/// The names of the functions in `gpui.<module>`, from the running Lua state.
fn runtime_functions(module: &str) -> BTreeSet<String> {
    let rt = Runtime::new(None).unwrap();
    let gpui: Table = rt.lua().globals().get("gpui").unwrap();
    let table: Table = gpui.get(module).unwrap();
    table
        .pairs::<String, Value>()
        .map(|p| p.unwrap())
        .filter(|(_, v)| matches!(v, Value::Function(_)))
        .map(|(k, _)| k)
        .collect()
}

/// The names declared as `function gpui.<module>.name(` in the types file.
fn declared_functions(text: &str, module: &str) -> BTreeSet<String> {
    let prefix = format!("function gpui.{module}.");
    text.lines()
        .filter_map(|l| l.strip_prefix(&prefix))
        .filter_map(|l| l.split('(').next())
        .map(str::to_string)
        .collect()
}

#[test]
fn types_declare_exactly_the_runtime_functions() {
    let text = read_types();
    for module in [
        "api",
        "ui",
        "uv",
        "async",
        "fs",
        "http",
        "ws",
        "json",
        "clipboard",
        "dialog",
        "theme",
        "keymap",
        "menu",
        "cmdline",
        "palette",
    ] {
        let runtime = runtime_functions(module);
        let declared = declared_functions(&text, module);
        let missing: Vec<_> = runtime.difference(&declared).collect();
        let stale: Vec<_> = declared.difference(&runtime).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "gpui.{module}: not declared in types/gpui.lua: {missing:?}; declared but not in the runtime: {stale:?}"
        );
    }
}

#[test]
fn types_declare_the_top_level_functions() {
    let text = read_types();
    for name in ["schedule", "defer_fn", "system", "component", "store"] {
        assert!(
            text.contains(&format!("function gpui.{name}(")),
            "gpui.{name} is not declared in types/gpui.lua"
        );
    }
}

#[test]
fn types_declare_every_element_handler() {
    let text = read_types();
    let opts = text
        .split("---@class gpui.ElementOpts\n")
        .nth(1)
        .and_then(|t| t.split("\n\n").next())
        .expect("gpui.ElementOpts is missing in types/gpui.lua");
    let declared: BTreeSet<&str> = opts
        .lines()
        .filter_map(|l| l.strip_prefix("---@field on_"))
        .filter_map(|l| l.split(' ').next())
        .collect();
    let runtime: BTreeSet<&str> = crate::element::HANDLERS
        .iter()
        .filter_map(|(name, _)| name.strip_prefix("on_"))
        .chain(["click"])
        .collect();
    assert_eq!(declared, runtime, "gpui.ElementOpts on_* handlers");
}

/// The methods of a component's `self`, from the running Lua state.
#[test]
fn types_declare_the_component_methods() {
    let rt = Runtime::new(None).unwrap();
    let methods: Vec<String> = rt
        .lua()
        .load(
            r#"
            local self
            local C = gpui.component({ render = function(s) self = s end })
            gpui.api.open_window({ render = function() return C() end })
            return function()
              local names = {}
              for name in pairs(getmetatable(self).__index) do names[#names + 1] = name end
              return names
            end
            "#,
        )
        .eval::<mlua::Function>()
        .map(|names| {
            let cx = gpui::TestAppContext::single();
            cx.update(|cx| rt.flush(cx));
            cx.run_until_parked();
            names.call(()).unwrap()
        })
        .unwrap();
    let text = read_types();
    let declared: BTreeSet<String> = text
        .lines()
        .filter_map(|l| l.strip_prefix("function ComponentSelf:"))
        .filter_map(|l| l.split('(').next())
        .map(str::to_string)
        .collect();
    assert_eq!(declared, methods.into_iter().collect::<BTreeSet<_>>());
}
