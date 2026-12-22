//! The application's menu bar.
//!
//! ```text
//! gpui.menu.set(menus)            replaces the menu bar
//! gpui.menu.get() -> menus | nil  what was set, as new tables
//! gpui.menu.update(id, changes)   changes the item with that id
//! gpui.menu.default(name?)        the default menus, or "app", "edit" or "window"
//! gpui.menu.popup(items, opts?)   a menu in a window, which popups.lua draws
//! ```
//!
//! * [`Menus`] keeps the menus as Lua set them. [`refresh`] works out what the
//!   system should show ([`Shown`]) and calls gpui only if that is different:
//!   gpui rebuilds the whole bar, and never frees the actions of the old one.
//! * An item is a gpui action, [`RunItem`], with the item's number. One app-wide
//!   listener runs it, so items work whatever has the focus, without a window
//!   too. The items of the Edit menu are [`EditText`] instead, which only inputs
//!   listen to, so the system greys them out while no input has the focus.
//! * macOS asks gpui whether an action has a listener each time it opens a menu,
//!   and ignores `MenuItem::disabled`. So a disabled item is a [`Disabled`]
//!   action, which nothing listens to.
//! * **Shortcuts.** gpui looks up the key of an item's action in its keymap while
//!   it builds the bar. [`apply`] binds the keys for just that moment, so a menu
//!   never changes what a key does inside a window. A key goes to the window
//!   first: bindings, `on_key_down`, the editing keys of an input. macOS offers it
//!   to the menu bar only if nothing there handled it. So nothing runs twice, and
//!   the app's own bindings win.
//! * For the same reason an item only shows the key of a binding that applies
//!   everywhere. The menu would make another one work outside its context.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Action, App, KeyBinding, Keystroke, MenuItem, OsAction, Window, point, px};
use mlua::{Function, Lua, Table, Value};

use crate::api::{located, shared};
use crate::element::rt_err;
use crate::input::{Edit, EditText, push_app};
use crate::keymap::{self, KeymapRhs};
use crate::overlay;
use crate::popup::{Anchor, Place};
use crate::runtime::{Runtime, WindowId, report_error};
use crate::text;
use crate::window;

/// The gpui action behind every item that is not in the Edit menu.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = luagpui, no_json, no_register)]
struct RunItem {
    /// [`Menus::owner`]: an app may hold several runtimes.
    owner: u64,
    number: u64,
}

/// The action of a disabled item. Never add a listener.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = luagpui, no_json, no_register)]
struct Disabled {
    number: u64,
}

/// What an item does without any Lua code.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Edit(Edit),
    Minimize,
    Zoom,
    Close,
}

/// Name, role, label and key.
const ROLES: &[(&str, Role, &str, &str)] = &[
    ("hide", Role::Hide, "Hide", "secondary-h"),
    (
        "hide_others",
        Role::HideOthers,
        "Hide Others",
        "alt-secondary-h",
    ),
    ("show_all", Role::ShowAll, "Show All", ""),
    ("quit", Role::Quit, "Quit", "secondary-q"),
    ("undo", Role::Edit(Edit::Undo), "Undo", "secondary-z"),
    ("redo", Role::Edit(Edit::Redo), "Redo", "secondary-shift-z"),
    ("cut", Role::Edit(Edit::Cut), "Cut", "secondary-x"),
    ("copy", Role::Edit(Edit::Copy), "Copy", "secondary-c"),
    ("paste", Role::Edit(Edit::Paste), "Paste", "secondary-v"),
    (
        "select_all",
        Role::Edit(Edit::SelectAll),
        "Select All",
        "secondary-a",
    ),
    ("minimize", Role::Minimize, "Minimize", "secondary-m"),
    ("zoom", Role::Zoom, "Zoom", ""),
    ("close", Role::Close, "Close", "secondary-w"),
];

/// Name, label and items (`"-"`: a separator) of the default menus.
const DEFAULT: &[(&str, &str, &[&str])] = &[
    (
        "app",
        "App",
        &["hide", "hide_others", "show_all", "-", "quit"],
    ),
    (
        "edit",
        "Edit",
        &[
            "undo",
            "redo",
            "-",
            "cut",
            "copy",
            "paste",
            "-",
            "select_all",
        ],
    ),
    // macOS adds the list of windows to a menu with this label.
    ("window", "Window", &["minimize", "zoom", "-", "close"]),
];

/// Menus in menus in menus. A table that contains itself never ends.
const MAX_DEPTH: usize = 10;

/// A shortcut: as Lua wrote it, and parsed.
#[derive(Clone, Debug)]
struct Keys(String, Keystroke);

/// A menu, a submenu, an item or a separator.
#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    /// Which one a [`RunItem`] means. Stays the same when the item is updated.
    number: u64,
    separator: bool,
    id: Option<String>,
    label: Option<String>,
    role: Option<(&'static str, Role)>,
    rhs: Option<KeymapRhs>,
    keys: Option<Keys>,
    items: Option<Vec<Item>>,
    checked: bool,
    disabled: bool,
}

/// What the menu bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shown {
    Separator,
    Menu {
        label: String,
        items: Vec<Shown>,
    },
    Item {
        number: u64,
        label: String,
        keys: Option<String>,
        edit: Option<Edit>,
        checked: bool,
        disabled: bool,
    },
}

/// Lua app data of this module.
struct Menus {
    owner: u64,
    last_number: u64,
    /// `None`: Lua has set none, so the menu bar isn't ours.
    menus: Option<Vec<Item>>,
    /// What gpui was given last.
    applied: Option<Vec<Shown>>,
    /// The gpui listener is registered.
    installed: bool,
}

pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    static NEXT_OWNER: AtomicU64 = AtomicU64::new(0);
    lua.set_app_data(Menus {
        owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
        last_number: 0,
        menus: None,
        applied: None,
        installed: false,
    });

    let menu = lua.create_table()?;
    menu.set(
        "set",
        lua.create_function(|lua, menus: Value| set(lua, &menus).map_err(|e| located(lua, e)))?,
    )?;
    menu.set(
        "get",
        lua.create_function(|lua, ()| {
            let menus = menus_mut(lua)?.menus.clone();
            menus.map(|menus| list_to_lua(lua, &menus)).transpose()
        })?,
    )?;
    menu.set(
        "update",
        lua.create_function(|lua, (id, changes): (text::Id, Table)| {
            update(lua, &id.0, &changes).map_err(|e| located(lua, e))
        })?,
    )?;
    menu.set(
        "default",
        lua.create_function(|lua, name: Option<String>| {
            let menus = default_menus();
            let Some(name) = name else {
                return Ok(Value::Table(list_to_lua(lua, &menus)?));
            };
            let Some(i) = DEFAULT.iter().position(|(n, ..)| *n == name) else {
                let msg = format!(
                    "menu.default: no menu '{name}' (there are \"app\", \"edit\" and \"window\")"
                );
                return Err(located(lua, rt_err(msg)));
            };
            to_lua(lua, &menus[i])
        })?,
    )?;
    menu.set(
        "popup",
        lua.create_function(|lua, (items, opts): (Table, Option<Table>)| {
            open_at(lua, &items, opts).map_err(|e| located(lua, e))
        })?,
    )?;
    gpui.set("menu", menu)
}

/// Never call Lua while holding this.
fn menus_mut(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, Menus>> {
    lua.app_data_mut::<Menus>()
        .ok_or_else(|| rt_err("luagpui menu table missing".into()))
}

fn default_menus() -> Vec<Item> {
    let item = |name: &&str| Item {
        separator: *name == "-",
        role: role(name),
        ..Item::default()
    };
    let menus = DEFAULT.iter().map(|(_, label, items)| Item {
        label: Some(label.to_string()),
        items: Some(items.iter().map(item).collect()),
        ..Item::default()
    });
    menus.collect()
}

fn role(name: &str) -> Option<(&'static str, Role)> {
    let (name, role, ..) = ROLES.iter().find(|(n, ..)| *n == name)?;
    Some((name, *role))
}

// Lua tables to items, and back.

fn set(lua: &Lua, menus: &Value) -> mlua::Result<()> {
    let Value::Table(table) = menus else {
        let got = menus.type_name();
        return Err(rt_err(format!(
            "menu.set: menus must be a list of menus, got {got}"
        )));
    };
    let mut parsed = parse_list(lua, table, "menus", 0)
        .map_err(|(at, message)| rt_err(format!("menu.set: {at}: {message}")))?;
    let mut ids = Vec::new();
    check_ids(&parsed, &mut ids).map_err(|id| rt_err(format!("menu.set: two items have {id}")))?;
    replace(lua, |menus| {
        number(&mut parsed, &mut menus.last_number);
        Some(parsed)
    })
}

/// Sets the menus to what `f` returns, and brings the menu bar in line soon.
fn replace(lua: &Lua, f: impl FnOnce(&mut Menus) -> Option<Vec<Item>>) -> mlua::Result<()> {
    let old = {
        let mut menus = menus_mut(lua)?;
        let new = f(&mut menus);
        std::mem::replace(&mut menus.menus, new)
    };
    drop(old);
    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    push_app(lua, move |cx| refresh(&rt, cx));
    Ok(())
}

fn number(items: &mut [Item], last: &mut u64) {
    for item in items {
        if item.number == 0 {
            *last += 1;
            item.number = *last;
        }
        number(item.items.as_deref_mut().unwrap_or_default(), last);
    }
}

fn check_ids<'a>(items: &'a [Item], seen: &mut Vec<&'a str>) -> Result<(), String> {
    for item in items {
        if let Some(id) = &item.id {
            if seen.contains(&id.as_str()) {
                return Err(format!("the id '{id}'"));
            }
            seen.push(id);
        }
        check_ids(item.items.as_deref().unwrap_or_default(), seen)?;
    }
    Ok(())
}

/// Where in the tables something is wrong (`menus[1].items[2] ("Save")`), and
/// what.
type Wrong = (String, String);

fn parse_list(lua: &Lua, list: &Table, at: &str, depth: usize) -> Result<Vec<Item>, Wrong> {
    let wrong = |message: String| (at.to_string(), message);
    if depth > MAX_DEPTH {
        return Err(wrong("too many menus in each other".into()));
    }
    // Sorted, so that a `nil` in the list doesn't end it.
    let mut entries = BTreeMap::new();
    for pair in list.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| wrong(e.to_string()))?;
        match key {
            Value::Integer(i) => entries.insert(i, value),
            key => {
                let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
                let message = format!("must be a list, but has the key '{key}'");
                return Err(wrong(message));
            }
        };
    }
    let mut items = Vec::new();
    for (i, value) in entries {
        let at = format!("{at}[{i}]");
        let expected = if depth == 0 {
            "must be a menu (a table)"
        } else {
            "must be an item (a table) or \"-\""
        };
        match value {
            Value::Boolean(false) => {} // `cond and { ... }`
            Value::String(s) if depth > 0 && s.as_bytes() == b"-" => items.push(Item {
                separator: true,
                ..Item::default()
            }),
            Value::Table(table) => {
                let label = table.raw_get::<Value>("label").ok();
                let at = match label.as_ref().and_then(text::coerce) {
                    Some(label) => format!("{at} (\"{label}\")"),
                    None => at,
                };
                let mut item = Item::default();
                change(lua, &mut item, &table, &at, depth, false)?;
                items.push(item);
            }
            Value::String(s) => {
                let got = s.to_string_lossy();
                return Err((at, format!("{expected}, got '{got}'")));
            }
            other => return Err((at, format!("{expected}, got {}", other.type_name()))),
        }
    }
    Ok(items)
}

/// Sets the fields of `item` that `table` has.
fn change(
    lua: &Lua,
    item: &mut Item,
    table: &Table,
    at: &str,
    depth: usize,
    update: bool,
) -> Result<(), Wrong> {
    let wrong = |message: String| (at.to_string(), message);
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| wrong(e.to_string()))?;
        let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
        let bad = |expected: &str| {
            let got = match &value {
                Value::String(s) => format!("'{}'", s.to_string_lossy()),
                other => other.type_name().to_string(),
            };
            wrong(format!("{key} must be {expected}, got {got}"))
        };
        let boolean = || value.as_boolean().ok_or_else(|| bad("a boolean"));
        match key.as_str() {
            "id" | "role" if update => {
                return Err(wrong(format!("{key} can't be changed")));
            }
            "id" => {
                let id = lua.unpack::<text::Id>(value.clone());
                item.id = Some(id.map_err(|_| bad("a string"))?.0);
            }
            "label" => item.label = Some(text::coerce(&value).ok_or_else(|| bad("a string"))?),
            "role" => {
                let name = text::coerce(&value).unwrap_or_default();
                item.role = Some(role(&name).ok_or_else(|| {
                    let names: Vec<_> = ROLES.iter().map(|(n, ..)| *n).collect();
                    bad(&format!("one of {}", names.join(", ")))
                })?);
            }
            "rhs" => {
                item.rhs = Some(match &value {
                    Value::Function(f) => KeymapRhs::Function(f.clone()),
                    Value::String(s) if !s.to_string_lossy().trim().is_empty() => {
                        KeymapRhs::Command(s.to_string_lossy())
                    }
                    _ => return Err(bad("a function or a command name")),
                });
            }
            "keys" => {
                let keys = text::coerce(&value).ok_or_else(|| bad("a string"))?;
                item.keys = Some(parse_keys(keys).map_err(wrong)?);
            }
            "items" => {
                let Value::Table(items) = &value else {
                    return Err(bad("a list of items"));
                };
                item.items = Some(parse_list(lua, items, &format!("{at}.items"), depth + 1)?);
            }
            "checked" => item.checked = boolean()?,
            "disabled" => item.disabled = boolean()?,
            _ => return Err(wrong(format!("unknown key '{key}'"))),
        }
    }
    check(item, depth).map_err(wrong)
}

/// Refuses an item whose fields don't go together.
fn check(item: &Item, depth: usize) -> Result<(), String> {
    if item.separator {
        return Err("a separator can't be changed".into());
    }
    let does = [
        ("items", item.items.is_some()),
        ("rhs", item.rhs.is_some()),
        ("role", item.role.is_some()),
    ];
    let does: Vec<_> = does.iter().filter(|(_, is)| *is).map(|(n, _)| *n).collect();
    match does[..] {
        ["items"] if item.keys.is_some() => return Err("a menu can't have keys".into()),
        ["items"] if item.checked => return Err("a menu can't be checked".into()),
        [_] if depth == 0 && item.items.is_none() => {
            return Err("a menu of the menu bar needs items".into());
        }
        [_] => {}
        [] if depth == 0 => return Err("a menu needs items".into()),
        [] => return Err("needs rhs, items or role".into()),
        _ => return Err(format!("can't have both {} and {}", does[0], does[1])),
    }
    if item.label.is_none() && item.role.is_none() {
        return Err("needs a label".into());
    }
    Ok(())
}

fn parse_keys(keys: String) -> Result<Keys, String> {
    let strokes = keymap::parse_strokes(&keys).map_err(|e| format!("keys: {e}"))?;
    match &strokes[..] {
        [stroke] if fits_menu(stroke) => Ok(Keys(keys, stroke.clone())),
        _ => Err(format!(
            "keys must be one key with cmd or ctrl, or a function key, got '{keys}'"
        )),
    }
}

/// Whether macOS can show a key in a menu, and typing text can't run into it.
fn fits_menu(stroke: &Keystroke) -> bool {
    let m = &stroke.modifiers;
    let key = stroke.key.as_str();
    let function_key = key.strip_prefix('f').is_some_and(|n| {
        let n: u32 = n.parse().unwrap_or(0);
        (1..=35).contains(&n)
    });
    // Those of gpui's `key_to_menu_equivalent`.
    let named = matches!(
        key,
        "space"
            | "backspace"
            | "escape"
            | "up"
            | "down"
            | "left"
            | "right"
            | "pageup"
            | "pagedown"
            | "home"
            | "end"
            | "delete"
    );
    let known = function_key || named || key.chars().count() == 1;
    known && !m.function && (m.platform || m.control || function_key)
}

fn update(lua: &Lua, id: &str, changes: &Table) -> mlua::Result<()> {
    fn find<'a>(items: &'a mut [Item], id: &str, depth: usize) -> Option<(&'a mut Item, usize)> {
        for item in items {
            if item.id.as_deref() == Some(id) {
                return Some((item, depth));
            }
            let items = item.items.as_deref_mut().unwrap_or_default();
            if let Some(found) = find(items, id, depth + 1) {
                return Some(found);
            }
        }
        None
    }
    let mut menus = menus_mut(lua)?.menus.clone().unwrap_or_default();
    let (item, depth) = find(&mut menus, id, 0)
        .ok_or_else(|| rt_err(format!("menu.update: no item has the id '{id}'")))?;
    let at = format!("item '{id}'");
    change(lua, item, changes, &at, depth, true)
        .map_err(|(at, message)| rt_err(format!("menu.update: {at}: {message}")))?;
    check_ids(&menus, &mut Vec::new())
        .map_err(|id| rt_err(format!("menu.update: two items have {id}")))?;
    replace(lua, |state| {
        number(&mut menus, &mut state.last_number);
        Some(menus)
    })
}

fn list_to_lua(lua: &Lua, items: &[Item]) -> mlua::Result<Table> {
    let items = items.iter().map(|item| to_lua(lua, item));
    lua.create_sequence_from(items.collect::<mlua::Result<Vec<_>>>()?)
}

fn to_lua(lua: &Lua, item: &Item) -> mlua::Result<Value> {
    if item.separator {
        return Ok(Value::String(lua.create_string("-")?));
    }
    let t = lua.create_table()?;
    t.set("id", item.id.as_deref())?;
    t.set("label", item.label.as_deref())?;
    t.set("role", item.role.map(|(name, _)| name))?;
    match &item.rhs {
        Some(KeymapRhs::Function(f)) => t.set("rhs", f)?,
        Some(KeymapRhs::Command(c)) => t.set("rhs", c.as_str())?,
        None => {}
    }
    t.set("keys", item.keys.as_ref().map(|k| k.0.as_str()))?;
    if let Some(items) = &item.items {
        t.set("items", list_to_lua(lua, items)?)?;
    }
    for (key, on) in [("checked", item.checked), ("disabled", item.disabled)] {
        if on {
            t.set(key, true)?;
        }
    }
    Ok(Value::Table(t))
}

// Hot reload.

/// The current menus, for [`restore`].
pub(crate) struct Snapshot(Option<Vec<Item>>);

pub(crate) fn snapshot(lua: &Lua) -> mlua::Result<Snapshot> {
    Ok(Snapshot(menus_mut(lua)?.menus.clone()))
}

/// Undoes every change since the [`snapshot`], after a file failed to reload.
pub(crate) fn restore(lua: &Lua, menus: Snapshot) -> mlua::Result<()> {
    let changed = std::mem::replace(&mut menus_mut(lua)?.menus, menus.0);
    drop(changed);
    Ok(())
}

/// After a module was reloaded: replaces the items' functions that were its
/// functions.
pub(crate) fn repoint(rt: &Runtime, replacement: &impl Fn(&Function) -> Option<Function>) {
    fn walk(items: &mut [Item], replacement: &impl Fn(&Function) -> Option<Function>) {
        for item in items {
            if let Some(KeymapRhs::Function(f)) = &mut item.rhs
                && let Some(new) = replacement(f)
            {
                *f = new;
            }
            walk(item.items.as_deref_mut().unwrap_or_default(), replacement);
        }
    }
    // A copy: `replacement` may call Lua.
    let Ok(Snapshot(Some(mut menus))) = snapshot(&rt.lua) else {
        return;
    };
    walk(&mut menus, replacement);
    // Fails only without the app data, which was just there.
    let _ = replace(&rt.lua, |_| Some(menus));
}

// Menus in a window.

/// The items of a menu that isn't in the menu bar. `at`: the name of the list, for
/// errors.
pub(crate) fn parse_items(lua: &Lua, list: &Table, at: &str) -> mlua::Result<Vec<Item>> {
    parse_list(lua, list, at, 1).map_err(|(at, message)| rt_err(format!("{at}: {message}")))
}

/// The function in `popups.lua` that shows a menu (Lua app data).
pub(crate) struct ShowMenu(pub Function);

/// Opens a menu over the window `win`. It belongs to the element of `anchor`.
pub(crate) fn popup(
    rt: &Runtime,
    win: WindowId,
    anchor: Option<Rc<Anchor>>,
    items: Rc<Vec<Item>>,
    place: Place,
    cx: &mut App,
) {
    let rt = rt.clone();
    // Deferred: the window is borrowed if one of its handlers runs.
    cx.defer(move |cx| {
        let Some((window, _)) = rt.shared.borrow().window(win) else {
            return;
        };
        // Fails only if the window was closed.
        let _ = window.update(cx, |_, window, cx| {
            let show = rt.lua.app_data_ref::<ShowMenu>().map(|f| f.0.clone());
            let Some(show) = show else { return };
            let table = {
                let global = keymap::global_strokes(&rt.lua);
                entries(&rt, win, &items, &global, window, cx)
            };
            let anchor = anchor.as_ref().map(Rc::downgrade);
            let outer = std::mem::replace(&mut rt.shared.borrow_mut().handling, anchor);
            let result = table.and_then(|items| {
                let place = place_to_lua(&rt.lua, place)?;
                show.call::<()>((win, items, place))
            });
            rt.shared.borrow_mut().handling = outer;
            if let Err(e) = result {
                report_error("menu", &e);
            }
        });
        rt.flush(cx);
    });
}

/// What `popups.lua` shows: a list of `{ label, keys, checked, disabled, items, run }`,
/// and `false` for a separator. `run` is nil for an item that does nothing.
fn entries(
    rt: &Runtime,
    win: WindowId,
    items: &[Item],
    global: &[(KeymapRhs, Keystroke, String)],
    window: &Window,
    cx: &App,
) -> mlua::Result<Table> {
    let lua = &rt.lua;
    let list = lua.create_table()?;
    for item in items {
        if item.separator {
            list.raw_push(false)?;
            continue;
        }
        let default = ROLES
            .iter()
            .find(|r| item.role.is_some_and(|(n, _)| n == r.0));
        let label = item.label.as_deref().or(default.map(|r| r.2));
        let t = lua.create_table()?;
        t.raw_set("label", label)?;
        let mut disabled = item.disabled;
        if let Some(items) = &item.items {
            t.raw_set("items", entries(rt, win, items, global, window, cx)?)?;
        } else {
            let keys = shortcut(item, default.map_or("", |r| r.3), global);
            t.raw_set("keys", keys.and_then(|keys| symbols(&keys)))?;
            if let Some((_, Role::Edit(edit))) = item.role {
                disabled |= !window.is_action_available(&EditText { edit }, cx);
            }
            let (rt, item) = (rt.clone(), item.clone());
            let run = move |_: &Lua, ()| match item.role {
                Some((_, role)) => {
                    let rt = rt.clone();
                    push_app(&rt.lua.clone(), move |cx| {
                        run_role(&rt, role, Some(win), cx);
                        if let Role::Edit(edit) = role {
                            edit_text(&rt, win, edit, cx);
                        }
                    });
                    Ok(Value::Boolean(false))
                }
                None => match &item.rhs {
                    Some(rhs) => rhs.call(&rt, win),
                    None => Ok(Value::Boolean(false)),
                },
            };
            t.raw_set("run", lua.create_function(run)?)?;
        }
        t.raw_set("checked", item.checked)?;
        t.raw_set("disabled", disabled)?;
        list.raw_push(t)?;
    }
    Ok(list)
}

/// Sends an item of the Edit menu to the input with the focus.
fn edit_text(rt: &Runtime, win: WindowId, edit: Edit, cx: &mut App) {
    let window = rt.shared.borrow().window(win);
    if let Some((window, _)) = window {
        // Fails only if the window was closed.
        let _ = window.update(cx, |_, window, cx| {
            window.dispatch_action(Box::new(EditText { edit }), cx);
        });
    }
}

/// A shortcut as menus show it: `⇧⌘N`.
fn symbols(keys: &str) -> Option<String> {
    let stroke = keymap::parse_strokes(keys).ok()?.into_iter().next()?;
    if !cfg!(target_os = "macos") {
        return Some(keys.replace("secondary", "ctrl"));
    }
    let m = &stroke.modifiers;
    let modifiers = [
        (m.control, "⌃"),
        (m.alt, "⌥"),
        (m.shift, "⇧"),
        (m.platform, "⌘"),
    ];
    let modifiers = modifiers.iter().filter(|(on, _)| *on).map(|(_, s)| *s);
    let key = match stroke.key.as_str() {
        "backspace" => "⌫".into(),
        "delete" => "⌦".into(),
        "escape" => "⎋".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "home" => "↖".into(),
        "end" => "↘".into(),
        "pageup" => "⇞".into(),
        "pagedown" => "⇟".into(),
        "space" => "Space".into(),
        key => key.to_uppercase(),
    };
    Some(modifiers.collect::<String>() + &key)
}

/// For [`parse_place`](crate::popup::parse_place): nil is the mouse.
fn place_to_lua(lua: &Lua, place: Place) -> mlua::Result<Option<Table>> {
    let t = lua.create_table()?;
    match place {
        Place::At(at) => {
            t.raw_set("x", f32::from(at.x))?;
            t.raw_set("y", f32::from(at.y))?;
        }
        Place::Beside { .. } => {
            t.raw_set("side", "bottom")?;
            t.raw_set("align", "start")?;
        }
        Place::Window | Place::Mouse => return Ok(None),
    }
    Ok(Some(t))
}

/// `gpui.menu.popup(items, opts?)`.
fn open_at(lua: &Lua, items: &Table, opts: Option<Table>) -> mlua::Result<()> {
    let items = parse_items(lua, items, "items")
        .map_err(|e| rt_err(format!("menu.popup: {}", message_of(&e))))?;
    let (mut win, mut x, mut y) = (None, None, None);
    for pair in opts.iter().flat_map(|t| t.pairs::<Value, Value>()) {
        let (key, value) = pair?;
        let key = text::coerce(&key).unwrap_or_else(|| key.type_name().into());
        let number = value.as_number().or(value.as_integer().map(|n| n as f64));
        let number = number.filter(|n| n.is_finite());
        let wrong = || {
            let got = value.type_name();
            rt_err(format!(
                "menu.popup: opts.{key} must be a number, got {got}"
            ))
        };
        match key.as_str() {
            "win" => {
                let id = value.as_integer().ok_or_else(wrong)?;
                let id = WindowId::try_from(id).unwrap_or(0);
                crate::input::check_window(lua, "menu.popup", id)?;
                win = Some(id);
            }
            "x" => x = Some(number.ok_or_else(wrong)?),
            "y" => y = Some(number.ok_or_else(wrong)?),
            _ => return Err(rt_err(format!("menu.popup: unknown option '{key}'"))),
        }
    }
    let place = match (x, y) {
        (Some(x), Some(y)) => Place::At(point(px(x as f32), px(y as f32))),
        (None, None) => Place::Mouse,
        _ => return Err(rt_err("menu.popup needs both x and y, or neither".into())),
    };
    let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
    // In a handler, the menu belongs to the element, if that can have one.
    let anchor = rt.anchor().filter(|a| win.is_none_or(|win| win == a.win));
    let win = win.or(anchor.as_ref().map(|a| a.win));
    push_app(lua, move |cx| match overlay::target(&rt, win, cx) {
        Ok(win) => popup(&rt, win, anchor, Rc::new(items), place, cx),
        Err(message) => report_error("gpui.menu.popup", &rt_err(message)),
    });
    Ok(())
}

fn message_of(err: &mlua::Error) -> String {
    match err {
        mlua::Error::RuntimeError(message) => message.clone(),
        other => other.to_string(),
    }
}

// From here to gpui.

/// Sets the default menus, unless Lua has set some.
pub(crate) fn install_default(rt: &Runtime, cx: &mut App) {
    if menus_mut(&rt.lua).is_ok_and(|menus| menus.menus.is_some()) {
        return;
    }
    let result = replace(&rt.lua, |state| {
        let mut menus = default_menus();
        number(&mut menus, &mut state.last_number);
        Some(menus)
    });
    if let Err(e) = result {
        report_error("the default menus", &e);
    }
    rt.flush(cx);
}

/// Brings the menu bar in line with [`Menus`] and the key bindings, if Lua has
/// set menus.
pub(crate) fn refresh(rt: &Runtime, cx: &mut App) {
    let global = keymap::global_strokes(&rt.lua);
    let (owner, shown, install) = {
        let Ok(mut state) = menus_mut(&rt.lua) else {
            return;
        };
        let Some(menus) = &state.menus else {
            return;
        };
        let shown = show(menus, &global, false);
        if state.applied.as_ref() == Some(&shown) {
            return;
        }
        state.applied = Some(shown.clone());
        let install = !std::mem::replace(&mut state.installed, true);
        (state.owner, shown, install)
    };
    if install {
        let this = rt.clone();
        cx.on_action(move |action: &RunItem, cx| {
            if action.owner != owner {
                cx.propagate();
                return;
            }
            run(&this, action.number, cx);
        });
    }
    apply(owner, &shown, cx);
}

fn show(items: &[Item], global: &[(KeymapRhs, Keystroke, String)], disabled: bool) -> Vec<Shown> {
    let one = |item: &Item| {
        let disabled = disabled || item.disabled;
        let default = |i: usize| -> &str {
            let role = ROLES
                .iter()
                .find(|r| item.role.is_some_and(|(n, _)| n == r.0));
            role.map_or("", |r| [r.2, r.3][i])
        };
        let label = item.label.clone();
        let label = label.unwrap_or_else(|| default(0).to_string());
        if item.separator {
            return Shown::Separator;
        }
        if let Some(items) = &item.items {
            // All of them, because gpui can't disable a menu of the menu bar.
            let items = show(items, global, disabled);
            return Shown::Menu { label, items };
        }
        let edit = match item.role {
            Some((_, Role::Edit(edit))) => Some(edit),
            _ => None,
        };
        Shown::Item {
            number: item.number,
            label,
            keys: shortcut(item, default(1), global),
            edit,
            checked: item.checked,
            disabled,
        }
    };
    items.iter().map(one).collect()
}

/// The key of an item: its `keys`, else that of a binding that does the same,
/// else its role's. None if a binding takes that key for something else.
fn shortcut(
    item: &Item,
    default: &str,
    global: &[(KeymapRhs, Keystroke, String)],
) -> Option<String> {
    let same = |rhs: &KeymapRhs| match (rhs, &item.rhs) {
        (KeymapRhs::Function(a), Some(KeymapRhs::Function(b))) => a == b,
        (KeymapRhs::Command(a), Some(KeymapRhs::Command(b))) => a.trim() == b.trim(),
        _ => false,
    };
    let own = match &item.keys {
        Some(keys) => Some(keys.clone()),
        None => parse_keys(default.to_string()).ok(),
    };
    let Some(Keys(keys, stroke)) = own else {
        let binding = global.iter().find(|b| same(&b.0) && fits_menu(&b.1));
        return binding.map(|b| b.2.clone());
    };
    let taken = global.iter().any(|b| b.1 == stroke && !same(&b.0));
    (!taken).then_some(keys)
}

/// Gives gpui the menus. It finds the key of an action in its keymap, so the
/// shortcuts are bound meanwhile.
fn apply(owner: u64, shown: &[Shown], cx: &mut App) {
    let mut shortcuts = Vec::new();
    let menus = to_gpui(owner, shown, &mut shortcuts, cx);
    let menus = menus.into_iter().filter_map(|item| match item {
        MenuItem::Submenu(menu) => Some(menu),
        _ => None, // `check` allows only menus here
    });
    let bindings: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap.bindings().cloned().collect()
    };
    cx.bind_keys(shortcuts);
    cx.set_menus(menus);
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

fn to_gpui(
    owner: u64,
    shown: &[Shown],
    shortcuts: &mut Vec<KeyBinding>,
    cx: &App,
) -> Vec<MenuItem> {
    let mut one = |item: &Shown| match item {
        Shown::Separator => MenuItem::separator(),
        Shown::Menu { label, items } => {
            let items = to_gpui(owner, items, shortcuts, cx);
            MenuItem::submenu(gpui::Menu::new(label.clone()).items(items))
        }
        Shown::Item {
            number,
            label,
            keys,
            edit,
            checked,
            disabled,
        } => {
            let number = *number;
            let action: Box<dyn Action> = match edit {
                _ if *disabled => Box::new(Disabled { number }),
                Some(edit) => Box::new(EditText { edit: *edit }),
                None => Box::new(RunItem { owner, number }),
            };
            if let Some(keys) = keys {
                match KeyBinding::load(keys, action.boxed_clone(), None, false, None, cx) {
                    Ok(binding) => shortcuts.push(binding),
                    // The same keys were parsed before, so this shouldn't happen.
                    Err(e) => report_error("gpui.menu", &rt_err(e.to_string())),
                }
            }
            MenuItem::Action {
                name: label.clone().into(),
                action,
                // So that they also work in the text fields of file dialogs.
                os_action: edit.map(|edit| match edit {
                    Edit::Undo => OsAction::Undo,
                    Edit::Redo => OsAction::Redo,
                    Edit::Cut => OsAction::Cut,
                    Edit::Copy => OsAction::Copy,
                    Edit::Paste => OsAction::Paste,
                    Edit::SelectAll => OsAction::SelectAll,
                }),
                checked: *checked,
                disabled: *disabled,
            }
        }
    };
    shown.iter().map(&mut one).collect()
}

fn run(rt: &Runtime, number: u64, cx: &mut App) {
    fn find(items: &[Item], number: u64) -> Option<&Item> {
        items.iter().find_map(|item| {
            let own = (item.number == number).then_some(item);
            own.or_else(|| find(item.items.as_deref().unwrap_or_default(), number))
        })
    }
    let item = {
        let Ok(state) = menus_mut(&rt.lua) else {
            return;
        };
        let menus = state.menus.as_deref().unwrap_or_default();
        // None if the item was removed while its menu was open.
        match find(menus, number) {
            Some(item) => item.clone(),
            None => return,
        }
    };
    let win = active_window(rt, cx);
    if let Some((_, role)) = item.role {
        run_role(rt, role, win, cx);
    }
    if let Some(rhs) = &item.rhs {
        let what = || format!("menu item '{}'", item.label.as_deref().unwrap_or_default());
        if rt.wants_render(&what, rhs.call(rt, win)) {
            rt.notify_all(cx);
        }
    }
    rt.flush(cx);
}

fn run_role(rt: &Runtime, role: Role, win: Option<WindowId>, cx: &mut App) {
    match role {
        Role::Hide => cx.hide(),
        Role::HideOthers => cx.hide_other_apps(),
        Role::ShowAll => cx.unhide_other_apps(),
        Role::Quit => window::ask_to_quit(rt, cx),
        Role::Edit(_) => {} // the input's
        Role::Minimize | Role::Zoom | Role::Close => {
            let Some(win) = win else { return };
            match role {
                Role::Minimize => window::execute(rt, win, window::Action::Minimize, cx),
                Role::Zoom => window::execute(rt, win, window::Action::Zoom, cx),
                _ => window::ask_to_close(rt, win, cx),
            }
        }
    }
}

/// The Lua window with the focus.
fn active_window(rt: &Runtime, cx: &App) -> Option<WindowId> {
    let shared = shared(&rt.lua);
    let shared = shared.borrow();
    let active = shared.wins.active();
    active.or_else(|| shared.window_id(cx.active_window()?))
}

/// What the menu bar shows, for tests: gpui's test platform forgets the keys.
#[cfg(test)]
pub(crate) fn applied(lua: &Lua) -> Vec<Shown> {
    let state = menus_mut(lua).unwrap();
    state.applied.clone().unwrap_or_default()
}
