//! API functions with the two forms of `gpui.fs`, for work that needs the
//! `App` or waits for the user (see [`crate::clipboard`], [`crate::dialog`]):
//!
//! * with a callback as the last argument, `callback(err, result, extra)`;
//! * without one, inside `gpui.async.run` or a component's `self:async`, they
//!   yield and return `result, err, extra`.
//!
//! A request begins when the command queue is flushed, so in the order of the
//! calls. What follows is a foreground task in
//! [`crate::async_api::AsyncState`], which calls Lua through
//! [`Runtime::call_async`]. When the app quits, the task is dropped and Lua
//! isn't called. A coroutine whose component is gone isn't resumed
//! (`async.lua`).

use std::future::Future;

use gpui::App;
use mlua::{AnyUserData, Function, Lua, MultiValue, Table, UserData, Value};

use crate::api::{located_at, push};
use crate::async_api;
use crate::element::rt_err;
use crate::runtime::{Command, Runtime, report_error};
use crate::text;

/// What the callback gets: `err, result, extra`.
pub(crate) type Answer = (Option<Table>, Value, Value);

/// The request in Lua's hands, between `parse` and `start`.
struct Request<T>(T);

impl<T: 'static> UserData for Request<T> {}

/// Makes the function `name` (its full name, for messages). `parse` checks the
/// arguments without the callback. `begin` starts the request; its future ends
/// with the answer.
pub(crate) fn function<T: 'static, F: Future<Output = mlua::Result<Answer>> + 'static>(
    lua: &Lua,
    gpui: &Table,
    name: &'static str,
    parse: fn(&mut Args) -> mlua::Result<T>,
    begin: fn(&Runtime, T, &mut App) -> F,
) -> mlua::Result<Function> {
    cancellable(lua, gpui, name, parse, |_, _| Ok(Value::Nil), begin)
}

/// The same for requests that can be cancelled: `handle` makes the object that
/// the function returns, with a Lua method `cancel`. A cancelled request still
/// has to end with an answer.
pub(crate) fn cancellable<T: 'static, F: Future<Output = mlua::Result<Answer>> + 'static>(
    lua: &Lua,
    gpui: &Table,
    name: &'static str,
    parse: fn(&mut Args) -> mlua::Result<T>,
    handle: fn(&Lua, &T) -> mlua::Result<Value>,
    begin: fn(&Runtime, T, &mut App) -> F,
) -> mlua::Result<Function> {
    let parse = lua.create_function(move |lua, values: MultiValue| {
        let mut args = Args { name, values };
        let callback = args.callback();
        let request = parse(&mut args).and_then(|request| args.end().map(|()| request));
        // Level 1 is the function in yielding.lua, level 2 its caller.
        let request = request.map_err(|e| located_at(lua, 2, e))?;
        Ok((Request(request), callback))
    })?;
    let start = lua.create_function(move |lua, (request, callback): (AnyUserData, Function)| {
        let Request(request) = request.take::<Request<T>>()?;
        let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
        let handle = handle(lua, &request)?;
        push(
            lua,
            Command::App(Box::new(move |cx| {
                async_api::ensure_quit_hook(&rt, cx);
                let lua = rt.lua.clone();
                let id = async_api::alloc_id(&lua);
                let work = begin(&rt, request, cx);
                let task = cx.spawn(async move |cx| {
                    let answer = work.await;
                    cx.update(|cx| match answer {
                        Ok(answer) => {
                            rt.call_async(&format!("{name} callback"), &callback, answer, cx)
                        }
                        Err(e) => report_error(name, &e),
                    });
                    // Removing our own task is fine: we return now.
                    async_api::cancel_task(&rt.lua, id);
                });
                async_api::insert_task(&lua, id, task);
            })),
        );
        Ok(handle)
    })?;
    lua.load(include_str!("yielding.lua"))
        .set_name("=gpui.yielding")
        .call((gpui.get::<Table>("async")?, name, parse, start))
}

/// The arguments of a function, with errors that name it.
pub(crate) struct Args {
    pub name: &'static str,
    pub values: MultiValue,
}

impl Args {
    pub fn error(&self, message: impl std::fmt::Display) -> mlua::Error {
        rt_err(format!("{}: {message}", self.name))
    }

    pub fn expected(&self, what: &str, expected: &str, got: &Value) -> mlua::Error {
        self.error(format!(
            "{what} must be {expected}, got {}",
            got.type_name()
        ))
    }

    pub fn next(&mut self) -> Value {
        self.values.pop_front().unwrap_or(Value::Nil)
    }

    /// Text: a string or a number.
    pub fn text(&self, what: &str, value: &Value) -> mlua::Result<String> {
        text::coerce(value).ok_or_else(|| self.expected(what, "a string", value))
    }

    pub fn boolean(&self, what: &str, value: &Value) -> mlua::Result<bool> {
        let expected = || self.expected(what, "a boolean", value);
        value.as_boolean().ok_or_else(expected)
    }

    /// Takes the last argument if it is a function.
    fn callback(&mut self) -> Option<Function> {
        while let Some(value) = self.values.pop_back() {
            match value {
                Value::Nil => {}
                Value::Function(f) => return Some(f),
                other => {
                    self.values.push_back(other);
                    break;
                }
            }
        }
        None
    }

    /// Reads the options table. `set` returns false for an unknown key.
    pub fn opts(
        &mut self,
        mut set: impl FnMut(&Self, &str, &Value) -> mlua::Result<bool>,
    ) -> mlua::Result<()> {
        let table = match self.next() {
            Value::Nil => return Ok(()),
            Value::Table(table) => table,
            other => return Err(self.expected("opts", "a table", &other)),
        };
        for pair in table.pairs::<Value, Value>() {
            let (key, value) = pair?;
            let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
            if !set(self, &key, &value)? {
                return Err(self.error(format!("unknown option '{key}'")));
            }
        }
        Ok(())
    }

    /// Nothing may be left.
    pub fn end(&mut self) -> mlua::Result<()> {
        match self.values.iter().find(|v| !v.is_nil()) {
            Some(extra) => Err(self.error(format!(
                "unexpected argument ({}); the callback must be a function",
                extra.type_name()
            ))),
            None => Ok(()),
        }
    }
}
