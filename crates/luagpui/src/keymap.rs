//! Keymaps, after Neovim's `vim.keymap`.
//!
//! ```text
//! gpui.keymap.set(context, keys, rhs, opts?)   opts: desc, input
//! gpui.keymap.del(context, keys)
//! gpui.keymap.list() -> { { context, keys, rhs, desc }, ... }
//! ```
//!
//! Every Lua binding is a gpui [`KeyBinding`] to one action type,
//! [`RunKeymap`], which carries the binding's id. A single app-wide
//! `on_action` listener looks the id up in [`Keymaps`] and runs its `rhs`, so
//! bindings work in every window of the app, including a host's own windows.
//!
//! gpui's keymap can only grow or be cleared. So [`sync`] rebuilds it after a
//! change: it keeps the bindings that aren't ours (the host's, in order) and
//! adds the current Lua ones after them. A deleted binding is really gone,
//! rather than shadowed by a `NoAction` that would also hide host bindings.
//!
//! gpui ranks a binding without a context as high as the *deepest* context.
//! We want the opposite (Neovim's buffer-local maps beat global ones), so
//! when a global binding fires while a Lua context binding of the same keys
//! applies, it propagates and gpui goes on to the context binding. A binding
//! with `input = false` does the same while an input has the focus, so the key
//! is typed. (The context `!Input` can't say that everywhere: gpui matches it
//! only inside some other context.)

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, KeyContext, Keystroke, OperatingSystem,
};
use mlua::{Function, IntoLuaMulti, Lua, Table, Value};

use crate::api::{located, push};
use crate::element::rt_err;
use crate::runtime::{Command, Runtime, report_error};

/// The context name of bindings that apply everywhere.
const GLOBAL: &str = "global";

/// The gpui action behind every Lua key binding.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = luagpui, no_json, no_register)]
struct RunKeymap {
    /// [`Keymaps::owner`]: an app may hold several runtimes.
    owner: u64,
    id: u64,
}

/// What a key binding runs.
#[derive(Clone, Debug)]
pub enum KeymapRhs {
    Function(Function),
    /// A user command, optionally followed by its arguments: `"Open a.txt"`.
    Command(String),
}

impl KeymapRhs {
    /// Runs it. `args` are for a function; a command has its own.
    pub(crate) fn call(&self, rt: &Runtime, args: impl IntoLuaMulti) -> mlua::Result<Value> {
        match self {
            Self::Function(f) => f.call(args),
            Self::Command(line) => {
                let line = line.trim();
                let (name, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                rt.call_command(name, args.trim())
            }
        }
    }
}

impl From<Function> for KeymapRhs {
    fn from(f: Function) -> Self {
        Self::Function(f)
    }
}

impl From<&str> for KeymapRhs {
    fn from(command: &str) -> Self {
        Self::Command(command.to_string())
    }
}

/// A key binding, as listed by [`Runtime::keymaps`].
#[derive(Clone, Debug)]
pub struct KeymapInfo {
    pub context: String,
    pub keys: String,
    pub rhs: KeymapRhs,
    pub desc: String,
}

#[derive(Clone)]
pub(crate) struct Entry {
    id: u64,
    /// `None` for `"global"`.
    predicate: Option<KeyBindingContextPredicate>,
    strokes: Vec<Keystroke>,
    /// `false`: not while an input has the focus.
    input: bool,
    info: KeymapInfo,
}

/// The Lua key bindings, in the order they were set (Lua app data).
struct Keymaps {
    owner: u64,
    next_id: u64,
    entries: Vec<Entry>,
    /// A [`Command::SyncKeymap`] is queued.
    dirty: bool,
    /// The gpui listeners are registered.
    installed: bool,
    /// Key contexts, outermost first, that the latest keystroke went to.
    contexts: Vec<KeyContext>,
}

pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    static NEXT_OWNER: AtomicU64 = AtomicU64::new(0);
    lua.set_app_data(Keymaps {
        owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
        next_id: 0,
        entries: Vec::new(),
        dirty: false,
        installed: false,
        contexts: Vec::new(),
    });

    let keymap = lua.create_table()?;
    keymap.set(
        "set",
        lua.create_function(
            |lua, (context, keys, rhs, opts): (String, String, Value, Option<Table>)| {
                parse_rhs(rhs)
                    .and_then(|rhs| set(lua, &context, &keys, rhs, parse_opts(opts)?))
                    .map_err(|e| located(lua, e))
            },
        )?,
    )?;
    keymap.set(
        "del",
        lua.create_function(|lua, (context, keys): (String, String)| {
            del(lua, &context, &keys).map_err(|e| located(lua, e))
        })?,
    )?;
    keymap.set(
        "list",
        lua.create_function(|lua, ()| {
            let out = lua.create_table()?;
            for info in list(lua)? {
                let t = lua.create_table()?;
                t.set("context", info.context)?;
                t.set("keys", info.keys)?;
                t.set("desc", info.desc)?;
                match info.rhs {
                    KeymapRhs::Function(f) => t.set("rhs", f)?,
                    KeymapRhs::Command(c) => t.set("rhs", c)?,
                }
                out.push(t)?;
            }
            Ok(out)
        })?,
    )?;
    gpui.set("keymap", keymap)
}

fn parse_rhs(rhs: Value) -> mlua::Result<KeymapRhs> {
    match rhs {
        Value::Function(f) => Ok(KeymapRhs::Function(f)),
        Value::String(s) => Ok(KeymapRhs::Command(s.to_str()?.to_string())),
        other => Err(rt_err(format!(
            "keymap.set: rhs must be a function or a command name, got {}",
            other.type_name()
        ))),
    }
}

/// The options of `keymap.set`: `desc` and `input`.
fn parse_opts(opts: Option<Table>) -> mlua::Result<(String, bool)> {
    let mut desc = String::new();
    let mut input = true;
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, Value>() {
            let (key, value) = pair?;
            match key.as_str() {
                "desc" => desc = crate::text::option("keymap.set", "desc", &value)?,
                "input" => match value {
                    Value::Boolean(b) => input = b,
                    other => {
                        return Err(rt_err(format!(
                            "keymap.set: opts.input must be a boolean, got {}",
                            other.type_name()
                        )));
                    }
                },
                other => return Err(rt_err(format!("keymap.set: unknown option '{other}'"))),
            }
        }
    }
    Ok((desc, input))
}

/// The host OS, for `secondary-` (cmd on macOS, ctrl elsewhere). Lua calls
/// have no `App` to ask.
fn host_os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

/// Parses the (context, keys) pair that identifies a binding.
fn parse_lhs(
    what: &str,
    context: &str,
    keys: &str,
) -> mlua::Result<(Option<KeyBindingContextPredicate>, Vec<Keystroke>)> {
    let predicate = match context.trim() {
        GLOBAL => None,
        other => Some(
            KeyBindingContextPredicate::parse(other)
                .map_err(|e| rt_err(format!("{what}: invalid context '{context}': {e}")))?,
        ),
    };
    let strokes = parse_strokes(keys).map_err(|e| rt_err(format!("{what}: {e}")))?;
    Ok((predicate, strokes))
}

pub(crate) fn parse_strokes(keys: &str) -> Result<Vec<Keystroke>, String> {
    let strokes = keys
        .split_whitespace()
        .map(|k| Keystroke::parse_with_os(k, host_os()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if strokes.is_empty() {
        return Err("keys must not be empty".into());
    }
    Ok(strokes)
}

fn keymaps_mut(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, Keymaps>> {
    lua.app_data_mut::<Keymaps>()
        .ok_or_else(|| rt_err("luagpui keymap table missing".into()))
}

fn mark_dirty(lua: &Lua, keymaps: &mut Keymaps) {
    if !std::mem::replace(&mut keymaps.dirty, true) {
        push(lua, Command::SyncKeymap);
    }
}

fn set(
    lua: &Lua,
    context: &str,
    keys: &str,
    rhs: KeymapRhs,
    (desc, input): (String, bool),
) -> mlua::Result<()> {
    let (predicate, strokes) = parse_lhs("keymap.set", context, keys)?;
    if let KeymapRhs::Command(c) = &rhs
        && c.trim().is_empty()
    {
        return Err(rt_err("keymap.set: the command name is empty".into()));
    }
    let mut keymaps = keymaps_mut(lua)?;
    keymaps
        .entries
        .retain(|e| e.predicate != predicate || e.strokes != strokes);
    keymaps.next_id += 1;
    let id = keymaps.next_id;
    keymaps.entries.push(Entry {
        id,
        predicate,
        strokes,
        input,
        info: KeymapInfo {
            context: context.trim().to_string(),
            keys: keys.trim().to_string(),
            rhs,
            desc,
        },
    });
    mark_dirty(lua, &mut keymaps);
    Ok(())
}

fn del(lua: &Lua, context: &str, keys: &str) -> mlua::Result<()> {
    let (predicate, strokes) = parse_lhs("keymap.del", context, keys)?;
    let mut keymaps = keymaps_mut(lua)?;
    let before = keymaps.entries.len();
    keymaps
        .entries
        .retain(|e| e.predicate != predicate || e.strokes != strokes);
    if keymaps.entries.len() == before {
        return Err(rt_err(format!(
            "keymap.del: no binding for '{keys}' in context '{context}'"
        )));
    }
    mark_dirty(lua, &mut keymaps);
    Ok(())
}

fn list(lua: &Lua) -> mlua::Result<Vec<KeymapInfo>> {
    let keymaps = keymaps_mut(lua)?;
    Ok(keymaps.entries.iter().map(|e| e.info.clone()).collect())
}

/// The current bindings, for [`restore`].
pub(crate) fn snapshot(lua: &Lua) -> mlua::Result<Vec<Entry>> {
    Ok(keymaps_mut(lua)?.entries.clone())
}

/// Undoes every change since the [`snapshot`]: a file that failed to reload
/// must not replace the bindings of its old code. If something did change, a
/// [`Command::SyncKeymap`] is still queued.
pub(crate) fn restore(lua: &Lua, entries: Vec<Entry>) -> mlua::Result<()> {
    let changed = std::mem::replace(&mut keymaps_mut(lua)?.entries, entries);
    drop(changed);
    Ok(())
}

/// The bindings of a single key that apply everywhere, for the menu bar.
pub(crate) fn global_strokes(lua: &Lua) -> Vec<(KeymapRhs, Keystroke, String)> {
    let Ok(keymaps) = keymaps_mut(lua) else {
        return Vec::new();
    };
    let everywhere = keymaps.entries.iter();
    let everywhere = everywhere.filter(|e| e.predicate.is_none() && e.input);
    everywhere
        .filter_map(|e| match &e.strokes[..] {
            [stroke] => Some((e.info.rhs.clone(), stroke.clone(), e.info.keys.clone())),
            _ => None,
        })
        .collect()
}

/// After a module was reloaded: replaces the bindings' functions that were its
/// functions.
pub(crate) fn repoint(lua: &Lua, replacement: &impl Fn(&Function) -> Option<Function>) {
    // A copy: `replacement` may call Lua.
    let Ok(mut entries) = snapshot(lua) else {
        return;
    };
    for entry in &mut entries {
        if let KeymapRhs::Function(f) = &mut entry.info.rhs
            && let Some(new) = replacement(f)
        {
            *f = new;
        }
    }
    // Fails only without the app data, which was just there.
    let _ = restore(lua, entries);
}

/// Brings gpui's keymap in line with [`Keymaps`] (see the module docs).
pub(crate) fn sync(rt: &Runtime, cx: &mut App) {
    let Ok(mut keymaps) = keymaps_mut(&rt.lua) else {
        return;
    };
    keymaps.dirty = false;
    let owner = keymaps.owner;
    let mut bindings: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|b| {
            let action = b.action().as_any().downcast_ref::<RunKeymap>();
            action.is_none_or(|a| a.owner != owner)
        })
        .cloned()
        .collect();
    // gpui ignores a longer sequence that was bound before a matching shorter
    // one ("ctrl-k ctrl-c", then "ctrl-k"), so add short ones first.
    let mut entries: Vec<&Entry> = keymaps.entries.iter().collect();
    entries.sort_by_key(|e| e.strokes.len());
    for entry in entries {
        let action = RunKeymap {
            owner,
            id: entry.id,
        };
        let predicate = entry.predicate.clone().map(Rc::new);
        match KeyBinding::load(
            &entry.info.keys,
            Box::new(action),
            predicate,
            false,
            None,
            cx,
        ) {
            Ok(binding) => bindings.push(binding),
            // `set` parsed the same keys, so this shouldn't happen.
            Err(e) => report_error("gpui.keymap", &rt_err(e.to_string())),
        }
    }
    let install = !std::mem::replace(&mut keymaps.installed, true);
    drop(keymaps);

    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    if install {
        let this = rt.clone();
        cx.intercept_keystrokes(move |event, _, _| {
            if let Ok(mut keymaps) = keymaps_mut(&this.lua) {
                keymaps.contexts.clone_from(&event.context_stack);
            }
        })
        .detach();
        let this = rt.clone();
        cx.on_action(move |action: &RunKeymap, cx| {
            if action.owner != owner || !run(&this, action.id, cx) {
                cx.propagate();
            }
        });
    }
    // Its items show the keys of the bindings.
    crate::menu::refresh(rt, cx);
}

/// Runs binding `id`. Returns `false` if the key should go on to the next
/// matching binding instead.
fn run(rt: &Runtime, id: u64, cx: &mut App) -> bool {
    let info = {
        let Ok(keymaps) = keymaps_mut(&rt.lua) else {
            return false;
        };
        let Some(entry) = keymaps.entries.iter().find(|e| e.id == id) else {
            return false;
        };
        let typing = keymaps.contexts.iter().any(|c| c.contains("Input"));
        if typing && !entry.input {
            return false;
        }
        let applies = |e: &Entry| {
            let depth = e.predicate.as_ref()?.depth_of(&keymaps.contexts);
            depth.filter(|_| e.strokes == entry.strokes && (e.input || !typing))
        };
        if entry.predicate.is_none() && keymaps.entries.iter().any(|e| applies(e).is_some()) {
            return false;
        }
        entry.info.clone()
    };
    let result = info.rhs.call(rt, ());
    let what = || format!("keymap '{}' ({})", info.keys, info.context);
    if rt.wants_render(&what, result) {
        rt.notify_all(cx);
    }
    rt.flush(cx);
    true
}

impl Runtime {
    /// Binds keys, as `gpui.keymap.set(context, keys, rhs, { desc = desc })`
    /// would. `rhs` is a user command (`"Save"`) or a Lua [`Function`].
    pub fn set_keymap(
        &self,
        context: &str,
        keys: &str,
        rhs: impl Into<KeymapRhs>,
        desc: &str,
        cx: &mut App,
    ) -> mlua::Result<()> {
        let result = set(
            &self.lua,
            context,
            keys,
            rhs.into(),
            (desc.to_string(), true),
        );
        self.flush(cx);
        result
    }

    /// Removes a binding, as `gpui.keymap.del(context, keys)` would.
    pub fn del_keymap(&self, context: &str, keys: &str, cx: &mut App) -> mlua::Result<()> {
        let result = del(&self.lua, context, keys);
        self.flush(cx);
        result
    }

    /// The Lua key bindings, in the order they were set.
    pub fn keymaps(&self) -> Vec<KeymapInfo> {
        list(&self.lua).unwrap_or_default()
    }
}
