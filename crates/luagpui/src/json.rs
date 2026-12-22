//! `gpui.json`: JSON text to Lua values and back, modelled on `vim.json`.
//!
//! ```text
//! gpui.json.decode(text, opts?) -> value, err    opts: skip_null
//! gpui.json.encode(value, opts?) -> text         opts: pretty
//! gpui.json.null                                 JSON's null
//! gpui.json.array(t?) -> t                       marks t as an array
//! ```
//!
//! `serde_json` parses. Lua has one kind of table and no null in tables, so:
//! null is `gpui.json.null`, and a table is an array if it has the metatable
//! [`ArrayMeta`] (every decoded array does) or the keys 1 to n. An empty table
//! without the mark is an object, as in `vim.json`.
//!
//! Text comes from outside, so what is wrong with it is an error table. What
//! can't be encoded is a mistake in the program, so that raises an error, which
//! names the place in the value.

use std::fmt;

use mlua::{Lua, LuaString, MultiValue, Table, Value};
use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};

use crate::api::located;
use crate::element::rt_err;
use crate::fs::error_value;
use crate::yielding::Args;

/// The most tables in tables, also `serde_json`'s limit for texts.
const MAX_DEPTH: usize = 127;

/// The metatable that marks arrays.
struct ArrayMeta(Table);

fn array_meta(lua: &Lua) -> mlua::Result<Table> {
    let meta = lua.app_data_ref::<ArrayMeta>().map(|meta| meta.0.clone());
    meta.ok_or_else(|| rt_err("gpui.json: not a LuaGPUI state".into()))
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Makes the Lua value while `serde_json` reads.
#[derive(Clone, Copy)]
struct Decode<'a> {
    lua: &'a Lua,
    array: &'a Table,
    skip_null: bool,
}

impl<'de> DeserializeSeed<'de> for Decode<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Value, D::Error> {
        from.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Decode<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::NULL)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Boolean(value))
    }

    // LuaJIT has only doubles.
    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value as f64))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value as f64))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::Number(value))
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Value, E> {
        let string = self.lua.create_string(value).map_err(E::custom)?;
        Ok(Value::String(string))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let table = self.lua.create_table().map_err(A::Error::custom)?;
        let mut n = 0;
        while let Some(item) = items.next_element_seed(self)? {
            n += 1;
            table.raw_set(n, item).map_err(A::Error::custom)?;
        }
        let marked = table.set_metatable(Some(self.array.clone()));
        marked.map_err(A::Error::custom)?;
        Ok(Value::Table(table))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
        let table = self.lua.create_table().map_err(A::Error::custom)?;
        while let Some(key) = fields.next_key_seed(self)? {
            let mut value = fields.next_value_seed(self)?;
            if self.skip_null && value.is_null() {
                // Also removes an earlier field of this name: the last counts.
                value = Value::Nil;
            }
            table.raw_set(key, value).map_err(A::Error::custom)?;
        }
        Ok(Value::Table(table))
    }
}

type Decoded = (Value, Option<Table>);

fn decode(lua: &Lua, values: MultiValue) -> mlua::Result<Decoded> {
    let mut args = Args {
        name: "gpui.json.decode",
        values,
    };
    let text = match args.next() {
        Value::String(text) => text,
        other => return Err(args.expected("text", "a string", &other)),
    };
    let mut skip_null = false;
    args.opts(|args, key, value| {
        if key != "skip_null" {
            return Ok(false);
        }
        skip_null = args.boolean("opts.skip_null", value)?;
        Ok(true)
    })?;
    args.end()?;
    let array = array_meta(lua)?;
    let seed = Decode {
        lua,
        array: &array,
        skip_null,
    };
    let bytes = text.as_bytes();
    let mut from = serde_json::Deserializer::from_slice(&bytes);
    let value = seed
        .deserialize(&mut from)
        .and_then(|value| from.end().map(|()| value));
    match value {
        Ok(value) => Ok((value, None)),
        Err(e) => {
            // The message ends with the position.
            let err = error_value(lua, "EJSON", &e.to_string(), None)?;
            err.set("line", e.line())?;
            err.set("column", e.column())?;
            Ok((Value::Nil, Some(err)))
        }
    }
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// A step from the value to a value in it.
enum Step {
    Key(String),
    Index(usize),
}

struct Encode<'a> {
    array: &'a Table,
    pretty: bool,
    out: Vec<u8>,
    path: Vec<Step>,
}

impl Encode<'_> {
    fn error(&self, message: impl fmt::Display) -> mlua::Error {
        let mut place = String::new();
        // A cycle would fill the screen.
        for step in self.path.iter().take(8) {
            place += &match step {
                Step::Key(key) => format!(".{key}"),
                Step::Index(i) => format!("[{i}]"),
            };
        }
        if self.path.len() > 8 {
            place += "...";
        }
        let place = match &place[..] {
            "" => place,
            _ => format!(" (at {})", place.trim_start_matches('.')),
        };
        rt_err(format!("gpui.json.encode: {message}{place}"))
    }

    fn value(&mut self, value: &Value) -> mlua::Result<()> {
        match value {
            Value::Nil => self.out.extend(b"null"),
            value if value.is_null() => self.out.extend(b"null"),
            Value::Boolean(b) => self.out.extend(b.to_string().bytes()),
            Value::Integer(n) => self.out.extend(n.to_string().bytes()),
            Value::Number(n) => self.number(*n)?,
            Value::String(s) => self.string(s)?,
            Value::Table(t) => self.table(t)?,
            other => {
                let message = format!("a {} has no JSON form", other.type_name());
                return Err(self.error(message));
            }
        }
        Ok(())
    }

    fn number(&mut self, n: f64) -> mlua::Result<()> {
        if !n.is_finite() {
            return Err(self.error(format!("the number {n} has no JSON form")));
        }
        // Whole numbers without ".0", as long as an i64 has them exactly.
        let text = if n.fract() == 0.0 && n.abs() < 9.2e18 {
            (n as i64).to_string()
        } else {
            serde_json::to_string(&n).map_err(|e| self.error(e))?
        };
        self.out.extend(text.bytes());
        Ok(())
    }

    fn string(&mut self, s: &LuaString) -> mlua::Result<()> {
        let bytes = s.as_bytes();
        let text = std::str::from_utf8(&bytes).map_err(|e| {
            let at = e.valid_up_to() + 1;
            self.error(format!("a string is not valid UTF-8 at byte {at}"))
        })?;
        serde_json::to_writer(&mut self.out, text).map_err(|e| self.error(e))
    }

    fn table(&mut self, table: &Table) -> mlua::Result<()> {
        if self.path.len() >= MAX_DEPTH {
            let message = format!(
                "more than {MAX_DEPTH} tables in each other, or a table that contains itself"
            );
            return Err(self.error(message));
        }
        let marked = table.metatable().as_ref() == Some(self.array);
        let mut fields = Vec::new();
        let mut items = 0;
        table.for_each(|key: Value, value: Value| {
            match key {
                Value::String(key) => fields.push((key, value)),
                Value::Integer(_) | Value::Number(_) => items += 1,
                other => {
                    let message = format!("a {} can't be a key in JSON", other.type_name());
                    return Err(self.error(message));
                }
            }
            Ok(())
        })?;
        if items == 0 && !marked {
            return self.object(fields);
        }
        if !fields.is_empty() {
            let name = fields[0].0.to_string_lossy();
            let message = format!("a table is an array and also has the key '{name}'");
            return Err(self.error(message));
        }
        let values = (1..=table.raw_len()).map(|i| table.raw_get(i));
        let values = values.collect::<mlua::Result<Vec<Value>>>()?;
        if items != values.len() || values.iter().any(Value::is_nil) {
            let message = "the number keys of a table are not 1 to n \
                 (fill gaps with gpui.json.null, or make the keys strings)";
            return Err(self.error(message));
        }
        self.array(&values)
    }

    fn array(&mut self, values: &[Value]) -> mlua::Result<()> {
        self.out.push(b'[');
        for (i, value) in values.iter().enumerate() {
            self.separate(i == 0);
            self.path.push(Step::Index(i + 1));
            self.value(value)?;
            self.path.pop();
        }
        self.close(values.is_empty(), b']');
        Ok(())
    }

    fn object(&mut self, mut fields: Vec<(LuaString, Value)>) -> mlua::Result<()> {
        // Lua's order changes from run to run.
        fields.sort_unstable_by_key(|(key, _)| key.as_bytes());
        self.out.push(b'{');
        for (i, (key, value)) in fields.iter().enumerate() {
            self.separate(i == 0);
            self.path.push(Step::Key(key.to_string_lossy()));
            self.string(key)?;
            self.out.extend(if self.pretty { &b": "[..] } else { b":" });
            self.value(value)?;
            self.path.pop();
        }
        self.close(fields.is_empty(), b'}');
        Ok(())
    }

    fn separate(&mut self, first: bool) {
        if !first {
            self.out.push(b',');
        }
        self.new_line(self.path.len() + 1);
    }

    fn close(&mut self, empty: bool, bracket: u8) {
        if !empty {
            self.new_line(self.path.len());
        }
        self.out.push(bracket);
    }

    fn new_line(&mut self, depth: usize) {
        if self.pretty {
            self.out.push(b'\n');
            self.out.extend(std::iter::repeat_n(b' ', 2 * depth));
        }
    }
}

fn encode(lua: &Lua, values: MultiValue) -> mlua::Result<LuaString> {
    let mut args = Args {
        name: "gpui.json.encode",
        values,
    };
    if args.values.is_empty() {
        return Err(args.error("a value is required"));
    }
    let value = args.next();
    let mut pretty = false;
    args.opts(|args, key, value| {
        if key != "pretty" {
            return Ok(false);
        }
        pretty = args.boolean("opts.pretty", value)?;
        Ok(true)
    })?;
    args.end()?;
    let mut encode = Encode {
        array: &array_meta(lua)?,
        pretty,
        out: Vec::new(),
        path: Vec::new(),
    };
    encode.value(&value)?;
    lua.create_string(&encode.out)
}

fn array(lua: &Lua, values: MultiValue) -> mlua::Result<Table> {
    let mut args = Args {
        name: "gpui.json.array",
        values,
    };
    let table = match args.next() {
        Value::Nil => lua.create_table()?,
        Value::Table(table) => table,
        other => return Err(args.expected("t", "a table", &other)),
    };
    args.end()?;
    let meta = array_meta(lua)?;
    if table.metatable().is_some_and(|other| other != meta) {
        return Err(args.error("the table has a metatable already"));
    }
    table.set_metatable(Some(meta))?;
    Ok(table)
}

/// Installs `gpui.json`. Needs `gpui.fs`, for error tables.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    lua.set_app_data(ArrayMeta(lua.create_table()?));
    let json = lua.create_table()?;
    json.set("null", Value::NULL)?;
    json.set(
        "decode",
        lua.create_function(|lua, args| decode(lua, args).map_err(|e| located(lua, e)))?,
    )?;
    json.set(
        "encode",
        lua.create_function(|lua, args| encode(lua, args).map_err(|e| located(lua, e)))?,
    )?;
    json.set(
        "array",
        lua.create_function(|lua, args| array(lua, args).map_err(|e| located(lua, e)))?,
    )?;
    gpui.set("json", json)
}
