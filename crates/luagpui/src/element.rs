//! Element descriptions built by `gpui.ui.*` constructors.
//!
//! Lua never holds real gpui elements (those live for a single frame). It
//! builds an immutable *description* — style ops, children, handlers — which
//! [`crate::view::LuaView`] turns into gpui elements on every render.

use std::rc::Rc;

use gpui::SharedString;
use mlua::{AnyUserData, Function, Table, UserData, Value};

use crate::style::{StyleOp, parse_style};

/// What kind of gpui element a description stands for. Only `div` exists so
/// far; `img`, `svg`, `uniform_list`, ... are T-005/T-009.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Div,
}

#[derive(Debug)]
pub struct ElementDesc {
    pub kind: Kind,
    /// Explicit element id (`opts.id`). Interactive elements without one get a
    /// positional id at render time.
    pub id: Option<String>,
    pub style: Vec<StyleOp>,
    pub children: Vec<Node>,
    pub on_click: Option<Function>,
}

#[derive(Debug, Clone)]
pub enum Node {
    Text(SharedString),
    Element(Rc<ElementDesc>),
}

/// The Lua userdata returned by `gpui.ui.div(...)`. Cheap to clone and safe to
/// reuse: the same element may appear in several places or several frames.
#[derive(Debug, Clone)]
pub struct Element(pub Rc<ElementDesc>);

impl UserData for Element {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__tostring", |_, this, ()| {
            Ok(format!(
                "gpui.ui.{:?}({} children)",
                this.0.kind,
                this.0.children.len()
            )
            .to_lowercase())
        });
    }
}

/// `gpui.ui.div(opts?, children?)`.
///
/// * `opts`: `{ id = string?, style = table?, on_click = function? }`
/// * `children`: a list of elements / strings (`false`/`nil` entries are
///   skipped so `cond and gpui.ui.div(...)` works), or a single element/string.
pub fn parse_div(opts: Option<Table>, children: Value) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc {
        kind: Kind::Div,
        id: None,
        style: Vec::new(),
        children: Vec::new(),
        on_click: None,
    };
    if let Some(opts) = opts {
        for pair in opts.pairs::<String, Value>() {
            let (key, value) = pair?;
            match (key.as_str(), value) {
                (_, Value::Nil) => {}
                ("id", Value::String(s)) => desc.id = Some(s.to_str()?.to_string()),
                ("id", Value::Integer(n)) => desc.id = Some(n.to_string()),
                ("style", Value::Table(t)) => desc.style = parse_style(&t)?,
                ("on_click", Value::Function(f)) => desc.on_click = Some(f),
                (key @ ("id" | "style" | "on_click"), v) => {
                    return Err(rt_err(format!(
                        "div: opts.{key} has the wrong type ({})",
                        v.type_name()
                    )));
                }
                (key, _) => return Err(rt_err(format!("div: unknown option '{key}'"))),
            }
        }
    }
    desc.children = parse_children(children)?;
    Ok(desc)
}

fn parse_children(children: Value) -> mlua::Result<Vec<Node>> {
    match children {
        Value::Table(list) => {
            let len = list.raw_len();
            let mut out = Vec::with_capacity(len);
            // Walk 1..=#list so `false` holes from `cond and x` are skipped.
            for i in 1..=len {
                if let Some(node) = to_node(list.raw_get(i)?)
                    .map_err(|m| rt_err(format!("div: child #{i}: {m}")))?
                {
                    out.push(node);
                }
            }
            Ok(out)
        }
        other => Ok(to_node(other)
            .map_err(|m| rt_err(format!("div: children: {m}")))?
            .into_iter()
            .collect()),
    }
}

/// Converts a Lua value into a child node. `nil`/`false` → no child.
pub fn to_node(value: Value) -> Result<Option<Node>, String> {
    match value {
        Value::Nil | Value::Boolean(false) => Ok(None),
        Value::String(s) => Ok(Some(Node::Text(
            s.to_str().map_err(|e| e.to_string())?.to_string().into(),
        ))),
        Value::Integer(n) => Ok(Some(Node::Text(n.to_string().into()))),
        Value::Number(n) => Ok(Some(Node::Text(n.to_string().into()))),
        Value::UserData(ud) => element_of(&ud).map(|e| Some(Node::Element(e))),
        other => Err(format!(
            "expected an element or a string, got {}",
            other.type_name()
        )),
    }
}

fn element_of(ud: &AnyUserData) -> Result<Rc<ElementDesc>, String> {
    ud.borrow::<Element>()
        .map(|e| e.0.clone())
        .map_err(|_| "expected an element or a string, got userdata".to_string())
}

pub(crate) fn rt_err(msg: String) -> mlua::Error {
    mlua::Error::RuntimeError(msg)
}
