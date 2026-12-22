//! User commands, after Neovim's `nvim_create_user_command`.
//!
//! ```text
//! gpui.api.create_user_command(name, fn, opts?)   opts: desc, force, complete
//! gpui.api.del_user_command(name)
//! gpui.api.exec_command(name, args?) -> any       args: string or list of strings
//! gpui.api.get_commands() -> { [name] = { name, desc, complete } }
//! ```
//!
//! The callback receives `{ name, args, fargs }`: `args` is the argument
//! string, `fargs` the same split on whitespace. `opts.complete(arglead,
//! cmdline)` returns the completions of an argument for the command line (see
//! `overlay.lua`). Rust calls a command with
//! [`Runtime::run_command`].

use std::collections::BTreeMap;

use gpui::App;
use mlua::{Function, Lua, Table, Value};

use crate::api::located;
use crate::element::rt_err;
use crate::runtime::Runtime;
use crate::text;

#[derive(Clone)]
struct UserCommand {
    callback: Function,
    desc: String,
    complete: Option<Function>,
}

#[derive(Clone, Default)]
pub(crate) struct Commands(BTreeMap<String, UserCommand>);

/// A registered command, as listed by [`Runtime::commands`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: String,
    pub desc: String,
}

pub(crate) fn install(lua: &Lua, api: &Table) -> mlua::Result<()> {
    lua.set_app_data(Commands::default());
    api.set(
        "create_user_command",
        lua.create_function(
            |lua, (name, callback, opts): (String, Function, Option<Table>)| {
                create(lua, name, callback, opts).map_err(|e| located(lua, e))
            },
        )?,
    )?;
    api.set(
        "del_user_command",
        lua.create_function(|lua, name: String| {
            let removed = commands_mut(lua)?.0.remove(&name);
            match removed {
                Some(_) => Ok(()),
                None => Err(located(lua, unknown(&name))),
            }
        })?,
    )?;
    api.set(
        "exec_command",
        lua.create_function(|lua, (name, args): (String, Value)| {
            let args = match args {
                Value::Nil => String::new(),
                Value::String(s) => match s.to_str() {
                    Ok(s) => s.to_owned(),
                    // Not replaced: arguments may be file names.
                    Err(_) => {
                        let msg = "exec_command: args must be valid UTF-8";
                        return Err(located(lua, rt_err(msg.into())));
                    }
                },
                Value::Table(t) => t
                    .sequence_values::<String>()
                    .collect::<mlua::Result<Vec<_>>>()?
                    .join(" "),
                other => {
                    return Err(located(
                        lua,
                        rt_err(format!(
                            "exec_command: args must be a string or a list of strings, got {}",
                            other.type_name()
                        )),
                    ));
                }
            };
            let callback = lookup(lua, &name).map_err(|e| located(lua, e))?;
            call(lua, &name, &args, &callback)
        })?,
    )?;
    api.set(
        "get_commands",
        lua.create_function(|lua, ()| {
            let out = lua.create_table()?;
            let commands = commands_mut(lua)?.0.clone();
            for (name, command) in commands {
                let t = lua.create_table()?;
                t.set("name", name.as_str())?;
                t.set("desc", command.desc)?;
                t.set("complete", command.complete)?;
                out.set(name, t)?;
            }
            Ok(out)
        })?,
    )?;
    Ok(())
}

fn commands_mut(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, Commands>> {
    lua.app_data_mut::<Commands>()
        .ok_or_else(|| rt_err("luagpui command table missing".into()))
}

/// The current commands, for [`restore`].
pub(crate) fn snapshot(lua: &Lua) -> mlua::Result<Commands> {
    Ok(commands_mut(lua)?.clone())
}

/// Undoes every change since the [`snapshot`], after a file failed to reload.
pub(crate) fn restore(lua: &Lua, commands: Commands) -> mlua::Result<()> {
    let changed = std::mem::replace(&mut *commands_mut(lua)?, commands);
    drop(changed);
    Ok(())
}

fn unknown(name: &str) -> mlua::Error {
    rt_err(format!("unknown command '{name}'"))
}

fn create(lua: &Lua, name: String, callback: Function, opts: Option<Table>) -> mlua::Result<()> {
    // Neovim's rule: user commands start with an uppercase letter.
    let valid = name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(rt_err(format!(
            "create_user_command: invalid name '{name}' (must start with an uppercase letter, \
             then letters, digits or _)"
        )));
    }
    let mut desc = String::new();
    let mut force = true;
    let mut complete = None;
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, Value>() {
            let (key, value) = pair?;
            match key.as_str() {
                "desc" => desc = text::option("create_user_command", "desc", &value)?,
                "force" => force = lua.unpack(value)?,
                "complete" => match value {
                    Value::Function(f) => complete = Some(f),
                    other => {
                        return Err(rt_err(format!(
                            "create_user_command: opts.complete must be a function, got {}",
                            other.type_name()
                        )));
                    }
                },
                other => {
                    return Err(rt_err(format!(
                        "create_user_command: unknown option '{other}'"
                    )));
                }
            }
        }
    }
    let mut commands = commands_mut(lua)?;
    if !force && commands.0.contains_key(&name) {
        return Err(rt_err(format!(
            "create_user_command: command '{name}' already exists (pass force = true to replace it)"
        )));
    }
    let command = UserCommand {
        callback,
        desc,
        complete,
    };
    commands.0.insert(name, command);
    Ok(())
}

fn lookup(lua: &Lua, name: &str) -> mlua::Result<Function> {
    // Clone the callback out: the command may (re)define commands while it runs.
    let commands = lua
        .app_data_ref::<Commands>()
        .ok_or_else(|| rt_err("luagpui command table missing".into()))?;
    commands
        .0
        .get(name)
        .map(|c| c.callback.clone())
        .ok_or_else(|| unknown(name))
}

fn call(lua: &Lua, name: &str, args: &str, callback: &Function) -> mlua::Result<Value> {
    let ev = lua.create_table()?;
    ev.set("name", name)?;
    ev.set("args", args)?;
    ev.set("fargs", lua.create_sequence_from(args.split_whitespace())?)?;
    callback.call::<Value>(ev)
}

fn list(lua: &Lua) -> mlua::Result<Vec<CommandInfo>> {
    let commands = lua
        .app_data_ref::<Commands>()
        .ok_or_else(|| rt_err("luagpui command table missing".into()))?;
    Ok(commands
        .0
        .iter()
        .map(|(name, c)| CommandInfo {
            name: name.clone(),
            desc: c.desc.clone(),
        })
        .collect())
}

impl Runtime {
    /// Runs a user command, as `gpui.api.exec_command(name, args)` would, then
    /// executes whatever the command queued. Returns the command's return
    /// value; an unknown command or a Lua error is returned as `Err` (it is not
    /// reported to stderr: the caller decides).
    pub fn run_command(&self, name: &str, args: &str, cx: &mut App) -> mlua::Result<Value> {
        let result = self.call_command(name, args);
        self.flush(cx);
        result
    }

    /// [`run_command`](Self::run_command) without the flush.
    pub(crate) fn call_command(&self, name: &str, args: &str) -> mlua::Result<Value> {
        let callback = lookup(&self.lua, name)?;
        call(&self.lua, name, args, &callback)
    }

    /// The registered user commands, sorted by name.
    pub fn commands(&self) -> Vec<CommandInfo> {
        list(&self.lua).unwrap_or_default()
    }
}
