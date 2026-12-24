//! `gpui.component(def)`: reusable Lua components with their own state.
//!
//! ```lua
//! local Counter = gpui.component({
//!   name = "Counter",
//!   init = function(props) return { count = props.start or 0 } end,
//!   render = function(self, props) ... end,
//!   mount = function(self) end, unmount = function(self) end,
//! })
//! gpui.ui.div({}, { Counter({ key = "a", start = 5 }) })
//! ```
//!
//! * A [`Definition`] is what `gpui.component` creates. The function it
//!   returns builds an element description ([`ComponentDesc`]).
//! * An [`Instance`] is one component in a tree. It is the source of a
//!   [`LuaView`] entity of its own, which the parent view keeps under the
//!   definition plus the `key` or position. That entity is a gpui view, so
//!   notifying it re-renders it without running its parent's Lua `render`:
//!   see [`crate::view`].
//! * Lua's `self` is a table made by `component.lua`. It knows its instance
//!   only by number, so `self:set` queues a command like any API function.
//!   Its metatable owns the timers and processes started with `self:timer`,
//!   `self:system` and `self:async`, and stops them when the instance is gone.
//!
//! Hot reload: a definition made while a file is being loaded is known by
//! that file and its `name` (or its position among the unnamed ones).
//! Loading the file again changes the functions of that same definition, so
//! instances, and code that holds the old constructor, get the new ones.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, AppContext, Entity};
use mlua::{Function, Lua, Table, Value};

use crate::api::{located, shared};
use crate::cached::{self, CachedSize};
use crate::element::{Content, Element, ElementDesc, Kind, Node, rt_err};
use crate::reload;
use crate::runtime::{Runtime, WindowId, report_error};
use crate::store;
use crate::view::LuaView;

/// The functions of a definition: what a hot reload replaces.
#[derive(Clone)]
struct Hooks {
    /// For error messages: `name`, or where it was defined.
    label: String,
    init: Option<Function>,
    render: Function,
    mount: Option<Function>,
    unmount: Option<Function>,
}

pub struct Definition {
    pub(crate) id: u64,
    hooks: RefCell<Hooks>,
}

impl Definition {
    pub(crate) fn label(&self) -> String {
        self.hooks.borrow().label.clone()
    }
}

/// A component in an element tree. Its `key` is the description's `id`.
#[derive(Clone)]
pub struct ComponentDesc {
    pub(crate) def: Rc<Definition>,
    /// A copy, so it can be compared with the next render's.
    pub(crate) props: Table,
    /// Reuse the layout and paint of the last frame, in a box of this size.
    pub(crate) cached: Option<CachedSize>,
}

impl PartialEq for ComponentDesc {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.def, &other.def)
            && self.props == other.props
            && self.cached == other.cached
    }
}

impl fmt::Debug for ComponentDesc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ComponentDesc({})", self.def.label())
    }
}

/// Which definition of a file.
#[derive(Clone, PartialEq, Eq, Hash)]
enum DefKey {
    Name(String),
    /// The n-th unnamed one.
    Nth(u32),
}

type ByFile = HashMap<(PathBuf, DefKey), Rc<Definition>>;

/// Lua app data of this module.
struct State {
    last_id: u64,
    by_file: ByFile,
    /// What the current load of each file has defined so far.
    loading: HashMap<PathBuf, (u32, HashSet<String>)>,
    /// From `component.lua`.
    create: Function,
    dispose: Function,
}

/// Never call Lua inside `f`: the state is borrowed.
fn state<R>(lua: &Lua, f: impl FnOnce(&mut State) -> R) -> R {
    f(&mut lua
        .app_data_mut::<State>()
        .expect("luagpui component state missing"))
}

/// Chunk name of `component.lua`; error locations skip its frames.
pub(crate) const COMPONENT_CHUNK: &str = "gpui.component";

/// `run_in` comes from [`crate::async_api::install`], `connect` from
/// [`crate::ws::install`].
pub(crate) fn install(
    lua: &Lua,
    gpui: &Table,
    run_in: Function,
    connect: Function,
) -> mlua::Result<()> {
    let rendering = lua.create_function(|lua, ()| Ok(shared(lua).borrow().rendering.is_some()))?;
    let (create, dispose) = lua
        .load(include_str!("component.lua"))
        .set_name(format!("={COMPONENT_CHUNK}"))
        .call((
            store::notify_fn(lua)?,
            rendering,
            gpui.clone(),
            run_in,
            connect,
        ))?;
    lua.set_app_data(State {
        last_id: 0,
        by_file: HashMap::new(),
        loading: HashMap::new(),
        create,
        dispose,
    });
    gpui.set(
        "component",
        lua.create_function(|lua, def: Table| define(lua, def).map_err(|e| located(lua, e)))?,
    )
}

/// `gpui.component({ render, init?, mount?, unmount?, name? })`: returns the
/// function that builds the component's elements.
fn define(lua: &Lua, def: Table) -> mlua::Result<Function> {
    let (mut name, mut init, mut render, mut mount, mut unmount) = (None, None, None, None, None);
    for pair in def.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = match &key {
            Value::String(key) => key.to_string_lossy(),
            other => {
                return Err(rt_err(format!(
                    "component: option keys must be strings, got {}",
                    other.type_name()
                )));
            }
        };
        match (key.as_str(), value) {
            ("name", Value::String(s)) => name = Some(s.to_string_lossy()),
            ("init", Value::Function(f)) => init = Some(f),
            ("render", Value::Function(f)) => render = Some(f),
            ("mount", Value::Function(f)) => mount = Some(f),
            ("unmount", Value::Function(f)) => unmount = Some(f),
            (key @ ("name" | "init" | "render" | "mount" | "unmount"), v) => {
                return Err(rt_err(format!(
                    "component: opts.{key} has the wrong type ({})",
                    v.type_name()
                )));
            }
            (key, _) => return Err(rt_err(format!("component: unknown option '{key}'"))),
        }
    }
    let render =
        render.ok_or_else(|| rt_err("component: opts.render (function) is required".into()))?;
    let label = name.clone().unwrap_or_else(|| {
        // Level 1 is the Lua caller.
        let place = lua.inspect_stack(1, |debug| {
            let src = debug.source().short_src.map(|s| s.into_owned())?;
            Some(format!("{src}:{}", debug.current_line()?))
        });
        place.flatten().unwrap_or_else(|| "?".into())
    });
    let hooks = Hooks {
        label,
        init,
        render,
        mount,
        unmount,
    };
    let def = register(lua, name, hooks)?;
    lua.create_function(move |lua, (props, opts): (Option<Table>, Value)| {
        instantiate(lua, &def, props, opts).map_err(|e| located(lua, e))
    })
}

/// Creates a definition, or gives the one that the previous load of the same
/// file made here its new functions.
fn register(lua: &Lua, name: Option<String>, hooks: Hooks) -> mlua::Result<Rc<Definition>> {
    let file = reload::loading_file(lua);
    let (def, old) = state(lua, |s| {
        let mut key = None;
        if let Some(file) = file {
            let (unnamed, names) = s.loading.entry(file.clone()).or_default();
            let which = match name {
                Some(name) if !names.insert(name.clone()) => {
                    return Err(rt_err(format!(
                        "component: this file already defines a component named '{name}'"
                    )));
                }
                Some(name) => DefKey::Name(name),
                None => {
                    *unnamed += 1;
                    DefKey::Nth(*unnamed)
                }
            };
            key = Some((file, which));
        }
        if let Some(def) = key.as_ref().and_then(|key| s.by_file.get(key)) {
            let old = def.hooks.replace(hooks);
            return Ok((def.clone(), Some(old)));
        }
        s.last_id += 1;
        let def = Rc::new(Definition {
            id: s.last_id,
            hooks: RefCell::new(hooks),
        });
        if let Some(key) = key {
            s.by_file.insert(key, def.clone());
        }
        Ok((def, None))
    })?;
    drop(old); // Lua values, dropped while nothing is borrowed
    Ok(def)
}

/// `Counter(props, opts?)`. Options are not props, because every prop name belongs
/// to the app.
fn instantiate(
    lua: &Lua,
    def: &Rc<Definition>,
    props: Option<Table>,
    opts: Value,
) -> mlua::Result<Element> {
    let cached = cached::parse_opts(opts)
        .map_err(|e| rt_err(format!("component {}: {}", def.label(), text_of(&e))))?;
    let copy = lua.create_table()?;
    for pair in props.iter().flat_map(|t| t.pairs::<Value, Value>()) {
        let (key, value) = pair?;
        copy.raw_set(key, value)?;
    }
    let mut desc = ElementDesc::new(Kind::Component);
    desc.id = match copy.raw_get("key")? {
        Value::Nil => None,
        Value::String(s) => Some(crate::text::id(&s)),
        Value::Integer(n) => Some(n.to_string()),
        Value::Number(n) => Some(n.to_string()),
        other => {
            return Err(rt_err(format!(
                "component {}: props.key must be a string or a number, got {}",
                def.label(),
                other.type_name()
            )));
        }
    };
    desc.content = Content::Component(ComponentDesc {
        def: def.clone(),
        props: copy,
        cached,
    });
    Ok(Element::new(lua, desc))
}

fn text_of(err: &mlua::Error) -> String {
    match err {
        mlua::Error::RuntimeError(message) => message.clone(),
        other => other.to_string(),
    }
}

/// `path` is about to be loaded: its definitions are counted from the start.
pub(crate) fn begin_load(lua: &Lua, path: &Path) {
    state(lua, |s| s.loading.remove(path));
}

/// The definitions of every file, to undo a load that fails.
pub(crate) struct Snapshot(ByFile, Vec<(Rc<Definition>, Hooks)>);

pub(crate) fn snapshot(lua: &Lua) -> Snapshot {
    state(lua, |s| {
        let hooks = s.by_file.values();
        let hooks = hooks.map(|def| (def.clone(), def.hooks.borrow().clone()));
        Snapshot(s.by_file.clone(), hooks.collect())
    })
}

pub(crate) fn restore(lua: &Lua, snapshot: Snapshot) {
    let added = state(lua, |s| std::mem::replace(&mut s.by_file, snapshot.0));
    drop(added);
    for (def, hooks) in snapshot.1 {
        drop(def.hooks.replace(hooks));
    }
}

/// Whether two props tables have the same keys and (raw equal) values.
fn same_props(a: &Table, b: &Table) -> bool {
    let entries = |t: &Table| t.pairs::<Value, Value>().filter_map(Result::ok).count();
    a == b
        || entries(a) == entries(b)
            && a.pairs::<Value, Value>()
                .filter_map(Result::ok)
                .all(|(key, value)| b.raw_get::<Value>(key).is_ok_and(|other| other == value))
}

/// The state of one component: what its [`LuaView`] renders.
pub(crate) struct Instance {
    id: u64,
    def: Rc<Definition>,
    props: Table,
    /// Lua's `self`. `None` until `init` has succeeded.
    this: Option<Table>,
    mounted: bool,
}

impl Instance {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn label(&self) -> String {
        self.def.label()
    }

    /// Takes the props of the parent's latest render. `true` if they changed.
    pub(crate) fn set_props(&mut self, props: &Table) -> bool {
        if same_props(&self.props, props) {
            return false;
        }
        self.props = props.clone();
        true
    }

    pub(crate) fn render(&mut self, lua: &Lua, win: Option<WindowId>) -> mlua::Result<Value> {
        let (init, render) = {
            let hooks = self.def.hooks.borrow();
            (hooks.init.clone(), hooks.render.clone())
        };
        let this = match &self.this {
            Some(this) => this.clone(),
            None => {
                let fields = match init {
                    Some(init) => init.call::<Value>(&self.props)?,
                    None => Value::Nil,
                };
                if !matches!(fields, Value::Nil | Value::Table(_)) {
                    return Err(rt_err(format!(
                        "init returned a {}, expected a table",
                        fields.type_name()
                    )));
                }
                let create = state(lua, |s| s.create.clone());
                let this: Table = create.call((fields, self.id, win, &self.props))?;
                self.this.insert(this).clone()
            }
        };
        this.raw_set("props", &self.props)?;
        render.call((this, &self.props))
    }

    /// Calls `mount`, once, after the first frame with the component.
    pub(crate) fn mount(&mut self, rt: &Runtime) {
        if std::mem::replace(&mut self.mounted, true) {
            return;
        }
        let mount = self.def.hooks.borrow().mount.clone();
        if let Some((mount, this)) = mount.zip(self.this.as_ref()) {
            rt.call_reporting(
                &format!("mount of component {}", self.label()),
                &mount,
                this,
            );
        }
    }

    /// The component is gone: `unmount` (if it was mounted), then cleanups.
    pub(crate) fn unmount(&mut self, rt: &Runtime) {
        rt.shared.borrow_mut().components.remove(&self.id);
        let Some(this) = self.this.take() else { return };
        let unmount = self.def.hooks.borrow().unmount.clone();
        if let Some(unmount) = unmount.filter(|_| self.mounted) {
            let what = format!("unmount of component {}", self.label());
            rt.call_reporting(&what, &unmount, &this);
        }
        let dispose = state(&rt.lua, |s| s.dispose.clone());
        match dispose.call::<Vec<Function>>(this) {
            Ok(cleanups) => {
                let what = format!("cleanup of component {}", self.label());
                for cleanup in cleanups {
                    rt.call_reporting(&what, &cleanup, ());
                }
            }
            Err(e) => report_error("component", &e),
        }
    }
}

fn next_id(rt: &Runtime) -> u64 {
    let mut shared = rt.shared.borrow_mut();
    shared.last_component += 1;
    shared.last_component
}

fn register_view(rt: &Runtime, id: u64, view: &Entity<LuaView>) {
    let mut shared = rt.shared.borrow_mut();
    shared.components.insert(id, view.downgrade());
}

/// Creates the view of the content of a popup. It counts as a component, so what
/// is done to all of them is done to it.
pub(crate) fn create_popup(
    rt: &Runtime,
    win: Option<WindowId>,
    depth: usize,
    content: Node,
    cx: &mut App,
) -> Entity<LuaView> {
    let id = next_id(rt);
    let view = cx.new(|cx| LuaView::popup(rt.clone(), win, depth, id, content, cx));
    register_view(rt, id, &view);
    view
}

/// Creates the view of a component seen for the first time.
pub(crate) fn create(
    rt: &Runtime,
    win: Option<WindowId>,
    depth: usize,
    desc: &ComponentDesc,
    cx: &mut App,
) -> Entity<LuaView> {
    let id = next_id(rt);
    let instance = Instance {
        id,
        def: desc.def.clone(),
        props: desc.props.clone(),
        this: None,
        mounted: false,
    };
    let view = cx.new(|cx| LuaView::component(rt.clone(), win, depth, instance, cx));
    register_view(rt, id, &view);
    view
}
