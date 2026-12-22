//! `gpui.ui.input(opts)`: a text field of one or more lines, and
//! `gpui.api.get_value` / `gpui.api.set_value`.
//!
//! gpui 0.3 has no text field; this is adapted from its `examples/input.rs`.
//!
//! * The text, selection and scroll position live in an [`InputState`] entity.
//!   [`LuaView`] keeps one per element id for as long as renders include it.
//! * Text arrives through [`EntityInputHandler`], so IMEs work. Editing keys
//!   are a plain key-down listener rather than gpui actions: that way they
//!   don't touch the app's keymap, and any Lua or host binding beats them.
//! * Lua handlers are deferred to the end of the update that edited the text,
//!   because they may call `set_value` on the very input being edited.
//! * Lua can't borrow the `App`, so every input with an explicit id mirrors
//!   its text in [`Values`], where `get_value` reads it. `set_value` leaves a
//!   pending text there, applied right after the Lua call returns, or by the
//!   window's next render if the input doesn't exist yet.
//! * The cursor blinks by a task that notifies the entity. That redraws the
//!   window, but calls no Lua: the [`LuaView`] keeps what `render` returned.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Action, AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, ContentMask, Context,
    DispatchPhase, Div, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, GlobalElementId, Hsla, InspectorElementId, InteractiveElement, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    SharedString, Style, Styled, Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    div, fill, point, px, relative, size,
};
use mlua::{Function, Lua, Table, Value};
use unicode_segmentation::UnicodeSegmentation;

use crate::api::{located, push, shared};
use crate::element::{Content, Element as LuaElement, ElementDesc, Kind, parse_opts, rt_err};
use crate::history::{self, Change, History};
use crate::runtime::{Command, Runtime, SharedRef, WindowId, report_error};
use crate::text::{self, Id};
use crate::text_layout::TextLayout;
use crate::theme::{Builtin, Palette};
use crate::view::{Owners, handle_event};

const CURSOR_WIDTH: Pixels = px(2.);
/// How wide a selected line break is drawn.
const LINE_BREAK: Pixels = px(5.);
/// The cursor is on, then off, for this long.
const BLINK: Duration = Duration::from_millis(500);
/// The default of `opts.rows`.
const ROWS: usize = 3;

/// An input as Lua names it: its window and `opts.id`.
type Key = (WindowId, String);

/// Input text as Lua sees it. Part of [`crate::runtime::Shared`].
#[derive(Default)]
pub(crate) struct Values {
    current: HashMap<Key, String>,
    /// The inputs in `current` with one line.
    single_line: HashSet<Key>,
    /// `set_value` texts not applied yet.
    pub pending: HashMap<Key, PendingText>,
}

/// A `set_value` text, and the render count it was asked at.
#[derive(Clone)]
pub(crate) struct PendingText {
    pub text: String,
    pub since: u64,
}

/// The options of `gpui.ui.input` that other elements don't have.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InputOpts {
    pub value: Option<SharedString>,
    pub placeholder: SharedString,
    pub on_change: Option<Function>,
    pub on_submit: Option<Function>,
    pub multiline: bool,
    /// The height, in lines, that a multi-line input asks for.
    pub rows: Option<usize>,
}

pub(crate) fn install(lua: &Lua, api: &Table, ui: &Table) -> mlua::Result<()> {
    ui.set(
        "input",
        lua.create_function(|lua, opts: Option<Table>| {
            let desc = parse_input(lua, opts).map_err(|e| located(lua, e))?;
            Ok(LuaElement::new(lua, desc))
        })?,
    )?;
    api.set(
        "get_value",
        lua.create_function(|lua, (win, Id(id)): (WindowId, Id)| {
            let key: Key = (win, id);
            check_window(lua, "get_value", key.0).map_err(|e| located(lua, e))?;
            let shared = shared(lua);
            let shared = shared.borrow();
            let values = &shared.input_values;
            let value = values
                .pending
                .get(&key)
                .map(|p| &p.text)
                .or(values.current.get(&key));
            Ok(value.cloned())
        })?,
    )?;
    api.set(
        "set_value",
        lua.create_function(|lua, (win, Id(id), text): (WindowId, Id, Value)| {
            check_window(lua, "set_value", win).map_err(|e| located(lua, e))?;
            let text = text::coerce(&text).ok_or_else(|| {
                let got = text.type_name();
                located(
                    lua,
                    rt_err(format!("set_value: text must be a string, got {got}")),
                )
            })?;
            let shared = shared(lua);
            let key = (win, id);
            let mut values = shared.borrow_mut();
            // Applying it cleans it again: the input may not exist yet.
            let multiline = !values.input_values.single_line.contains(&key);
            let text = clean(&text, multiline);
            let since = values.stamp(win);
            let pending = PendingText { text, since };
            values.input_values.pending.insert(key.clone(), pending);
            drop(values);
            let this = shared.clone();
            push_app(lua, move |cx| apply_pending(&this, &key, cx));
            Ok(())
        })?,
    )
}

/// An error unless `win` is a handle `open_window` has returned.
pub(crate) fn check_window(lua: &Lua, what: &str, win: WindowId) -> mlua::Result<()> {
    if win == 0 || win > shared(lua).borrow().windows_requested() {
        return Err(rt_err(format!("{what}: no window {win}")));
    }
    Ok(())
}

/// Queues work that needs the `App`. Borrows [`crate::runtime::Shared`], so
/// the caller must not hold it.
pub(crate) fn push_app(lua: &Lua, f: impl FnOnce(&mut App) + 'static) {
    push(lua, Command::App(Box::new(f)));
}

fn apply_pending(shared: &SharedRef, key: &Key, cx: &mut App) {
    // Not open yet: its first render picks the text up.
    let Some(view) = shared.borrow().windows.get(&key.0).cloned() else {
        return;
    };
    let applied = view.update(cx, |view, cx| {
        if let Some(input) = view.reach(|v| v.input(&key.1), cx)
            && let Some(text) = take_pending(shared, key)
        {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
    });
    if applied.is_err() {
        take_pending(shared, key); // the window was closed
    }
}

fn take_pending(shared: &SharedRef, key: &Key) -> Option<String> {
    let pending = shared.borrow_mut().input_values.pending.remove(key);
    pending.map(|p| p.text)
}

/// Reports `set_value` calls that a frame rendered after them had no input
/// for. An earlier frame may not have had it yet, so those calls wait.
pub(crate) fn report_unapplied(shared: &SharedRef, win: WindowId) {
    let mut missing = Vec::new();
    let mut shared = shared.borrow_mut();
    let renders = shared.stamp(win);
    shared.input_values.pending.retain(|(w, id), p| {
        let stale = *w == win && p.since < renders;
        if stale {
            missing.push(id.clone());
        }
        !stale
    });
    drop(shared);
    for id in missing {
        let msg = format!("window {win} has no input '{id}'");
        report_error("gpui.api.set_value", &rt_err(msg));
    }
}

/// `gpui.ui.input({ value?, placeholder?, on_change?, on_submit?, multiline?, rows?, ... })`.
pub(crate) fn parse_input(lua: &Lua, opts: Option<Table>) -> mlua::Result<ElementDesc> {
    let mut desc = ElementDesc::new(Kind::Input);
    let mut input = InputOpts::default();
    parse_opts(lua, &mut desc, opts, |_, key, value| {
        match (key, value) {
            ("value", Value::String(s)) => input.value = Some(s.to_string_lossy().into()),
            ("value", Value::Integer(n)) => input.value = Some(n.to_string().into()),
            ("value", Value::Number(n)) => input.value = Some(n.to_string().into()),
            ("placeholder", Value::String(s)) => input.placeholder = s.to_string_lossy().into(),
            ("on_change", Value::Function(f)) => input.on_change = Some(f),
            ("on_submit", Value::Function(f)) => input.on_submit = Some(f),
            ("multiline", Value::Boolean(b)) => input.multiline = b,
            ("rows", Value::Integer(n)) if n >= 1 => input.rows = Some(n as usize),
            ("rows", Value::Integer(_) | Value::Number(_)) => {
                return Err(rt_err("input: opts.rows must be an integer >= 1".into()));
            }
            (
                key @ ("value" | "placeholder" | "on_change" | "on_submit" | "multiline" | "rows"),
                v,
            ) => {
                return Err(rt_err(format!(
                    "input: opts.{key} has the wrong type ({})",
                    v.type_name()
                )));
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if input.rows.is_some() && !input.multiline {
        return Err(rt_err("input: opts.rows needs multiline = true".into()));
    }
    input.placeholder = clean(&input.placeholder, input.multiline).into();
    desc.focusable = true;
    let mut context = desc.key_context.take().unwrap_or_default();
    context.add("Input");
    desc.key_context = Some(context);
    desc.content = Content::Input(input);
    Ok(desc)
}

/// Makes text fit in an input: tabs become spaces, and so do line breaks
/// unless it is `multiline`; other control characters go.
fn clean(text: &str, multiline: bool) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\r' if multiline => '\n',
            '\n' | '\r' | '\t' => ' ',
            c => c,
        })
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

/// Mirrors an input's text in [`Values`] for `get_value`, while it exists.
struct Mirror {
    shared: SharedRef,
    key: Key,
}

impl Mirror {
    fn set(&self, text: &str) {
        let mut shared = self.shared.borrow_mut();
        let current = &mut shared.input_values.current;
        current.insert(self.key.clone(), text.to_string());
    }

    fn set_multiline(&self, multiline: bool) {
        let single_line = &mut self.shared.borrow_mut().input_values.single_line;
        if multiline {
            single_line.remove(&self.key);
        } else if !single_line.contains(&self.key) {
            single_line.insert(self.key.clone());
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.input_values.current.remove(&self.key);
            shared.input_values.single_line.remove(&self.key);
        }
    }
}

/// The state of one input. All offsets are UTF-8 byte offsets into `content`,
/// on grapheme boundaries.
pub(crate) struct InputState {
    rt: Runtime,
    owners: Owners,
    mirror: Option<Mirror>,
    focus: FocusHandle,
    opts: InputOpts,
    /// The last `opts.value` Lua passed. Only a different one replaces the
    /// text, so a constant `value` is just the initial text.
    seen: Option<SharedString>,
    content: SharedString,
    selected: Range<usize>,
    /// The cursor is at the start of the selection.
    reversed: bool,
    /// Text an IME is composing.
    marked: Option<Range<usize>>,
    /// Lua replaced the text; the platform must be told at the next paint.
    replaced: bool,
    /// The mouse button went down in the input and is still held.
    selecting: bool,
    /// What the latest frame drew, for hit testing.
    layout: Option<Rc<TextLayout>>,
    bounds: Bounds<Pixels>,
    /// How far the text is scrolled to the left and up.
    scroll: Point<Pixels>,
    /// The next frame scrolls to the cursor.
    reveal: bool,
    /// The column that up and down aim for, while they are used in a row.
    column: Option<Pixels>,
    history: History,
    /// Toggles `cursor_on`, while the input has the focus.
    blink: Option<Task<()>>,
    cursor_on: bool,
}

/// What the Edit menu does to an input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The action of an item of the Edit menu (see [`crate::menu`]). No key is
/// bound to it: [`InputState::key_down`] handles those.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = luagpui, no_json, no_register)]
pub(crate) struct EditText {
    pub edit: Edit,
}

impl InputState {
    /// `name`: the window and `opts.id`, if Lua can refer to the input.
    pub(crate) fn new(rt: Runtime, owners: Owners, name: Option<Key>, focus: FocusHandle) -> Self {
        let mirror = name.map(|key| Mirror {
            shared: rt.shared.clone(),
            key,
        });
        if let Some(mirror) = &mirror {
            mirror.set("");
        }
        Self {
            rt,
            owners,
            mirror,
            focus,
            opts: InputOpts::default(),
            seen: None,
            content: SharedString::default(),
            selected: 0..0,
            reversed: false,
            marked: None,
            replaced: false,
            selecting: false,
            layout: None,
            bounds: Bounds::default(),
            scroll: Point::default(),
            reveal: true,
            column: None,
            history: History::default(),
            blink: None,
            cursor_on: true,
        }
    }

    /// Takes over what the latest render passed.
    pub(crate) fn configure(
        &mut self,
        opts: &InputOpts,
        focus: FocusHandle,
        owners: Owners,
        cx: &mut Context<Self>,
    ) {
        self.focus = focus;
        self.owners = owners;
        self.opts = opts.clone();
        if opts.value.is_some() && opts.value != self.seen {
            self.seen.clone_from(&opts.value);
            self.set_text(opts.value.as_deref().unwrap_or_default(), cx);
        } else if !opts.multiline && self.content.contains('\n') {
            self.set_text(&self.content.clone(), cx); // it was multi-line before
        }
        if let Some(mirror) = &self.mirror {
            mirror.set_multiline(opts.multiline);
        }
        let pending = self
            .mirror
            .as_ref()
            .and_then(|m| take_pending(&m.shared, &m.key));
        if let Some(text) = pending {
            self.set_text(&text, cx);
        }
    }

    /// Replaces the text from Lua: the cursor goes to the end, and
    /// `on_change` is not called. The same text changes nothing, so a
    /// controlled input can echo `on_change` without moving the cursor. Any
    /// other text ends the undo history: it may be another document's.
    fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = clean(text, self.opts.multiline);
        if self.content == text {
            return;
        }
        self.selected = text.len()..text.len();
        self.content = text.into();
        self.history.clear();
        self.show_cursor();
        self.reversed = false;
        self.marked = None;
        self.replaced = true;
        self.update_mirror();
        cx.notify();
    }

    pub(crate) fn text(&self) -> &SharedString {
        &self.content
    }

    #[cfg(test)]
    pub(crate) fn cursor_on(&self) -> bool {
        self.cursor_on
    }

    /// Scrolls to the cursor, and restarts its blinking.
    fn show_cursor(&mut self) {
        self.reveal = true;
        self.column = None;
        self.cursor_on = true;
        self.blink = None; // the next frame starts it again
    }

    fn set_blinking(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            self.blink = None;
            self.cursor_on = true;
        } else if self.blink.is_none() {
            self.blink = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(BLINK).await;
                    let blinked = this.update(cx, |input, cx| {
                        input.cursor_on = !input.cursor_on;
                        cx.notify();
                    });
                    if blinked.is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn update_mirror(&self) {
        if let Some(mirror) = &self.mirror {
            mirror.set(&self.content);
        }
    }

    /// A user edit: puts `text` in place of `range`.
    fn edit(
        &mut self,
        range: Range<usize>,
        text: &str,
        kind: history::Kind,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.content[range.clone()] != *text {
            let change = Change {
                at: range.start,
                removed: self.content[range.clone()].to_string(),
                inserted: text.to_string(),
                before: (self.selected.clone(), self.reversed),
                kind,
                time: cx.background_executor().now(),
            };
            self.history.record(change, self.marked.is_some());
        }
        let end = range.start + text.len();
        self.replace(range, text, (end..end, false), window, cx);
    }

    /// Changes the text and the selection, without an undo step.
    fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        (selected, reversed): history::Selection,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let content = [
            &self.content[..range.start],
            text,
            &self.content[range.end..],
        ]
        .concat();
        let changed = self.content != content;
        self.content = content.into();
        self.selected = selected;
        self.reversed = reversed;
        self.marked = None;
        self.show_cursor();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        if changed {
            self.update_mirror();
            self.call("on_change", self.opts.on_change.clone(), cx);
        }
    }

    /// Reverts the latest undo step, or makes the latest reverted one again.
    fn undo(&mut self, redo: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(change) = self.history.step(redo) else {
            return;
        };
        let (old, new, selection) = if redo {
            let end = change.at + change.inserted.len();
            (change.removed, change.inserted, (end..end, false))
        } else {
            (change.inserted, change.removed, change.before)
        };
        self.replace(
            change.at..change.at + old.len(),
            &new,
            selection,
            window,
            cx,
        );
    }

    /// Calls a Lua handler with `{ value = <text> }` once this update is over.
    fn call(&self, name: &'static str, f: Option<Function>, cx: &mut Context<Self>) {
        let Some(f) = f else { return };
        let (rt, owners, value) = (self.rt.clone(), self.owners.clone(), self.content.clone());
        App::defer(cx, move |cx| {
            let ev = rt.lua.create_table().and_then(|t| {
                t.raw_set("value", value.as_ref())?;
                Ok(t)
            });
            handle_event(&rt, &owners, &f, name, ev, cx);
        });
    }

    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    /// Moves the cursor; with `extend`, the selection's other end stays.
    fn move_to(&mut self, to: usize, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let anchor = match (extend, self.reversed) {
            (false, _) => to,
            (true, false) => self.selected.start,
            (true, true) => self.selected.end,
        };
        self.reversed = to < anchor;
        self.selected = to.min(anchor)..to.max(anchor);
        self.history.close();
        self.show_cursor();
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn select(&mut self, range: Range<usize>, window: &Window, cx: &mut Context<Self>) {
        self.move_to(range.start, false, window, cx);
        self.move_to(range.end, true, window, cx);
    }

    fn previous_char(&self, offset: usize) -> usize {
        let mut starts = self.content.grapheme_indices(true).rev();
        starts.find(|(i, _)| *i < offset).map_or(0, |(i, _)| i)
    }

    fn next_char(&self, offset: usize) -> usize {
        let mut starts = self.content.grapheme_indices(true);
        starts
            .find(|(i, _)| *i > offset)
            .map_or(self.content.len(), |(i, _)| i)
    }

    fn previous_word(&self, offset: usize) -> usize {
        let mut words = self.content.unicode_word_indices().rev();
        words.find(|(i, _)| *i < offset).map_or(0, |(i, _)| i)
    }

    fn next_word(&self, offset: usize) -> usize {
        self.content
            .unicode_word_indices()
            .map(|(i, word)| i + word.len())
            .find(|end| *end > offset)
            .unwrap_or(self.content.len())
    }

    /// The latest frame's layout, unless the text was edited since.
    fn layout(&self) -> Option<&TextLayout> {
        self.layout.as_deref().filter(|l| l.text == self.content)
    }

    /// The last offset that is in a row: one before its end if it wraps.
    fn row_end(&self, layout: &TextLayout, row: usize) -> usize {
        match layout.row(row) {
            (range, true) => self.previous_char(range.end).max(range.start),
            (range, false) => range.end,
        }
    }

    /// The start and end of the line on the screen that `offset` is in.
    fn line_at(&self, offset: usize) -> Range<usize> {
        match self.layout() {
            Some(layout) => {
                let row = layout.row_at(offset);
                layout.row(row).0.start..self.row_end(layout, row)
            }
            None => self.paragraph_at(offset),
        }
    }

    /// The text between the line breaks around `offset`.
    fn paragraph_at(&self, offset: usize) -> Range<usize> {
        let (before, after) = self.content.split_at(offset);
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        start..after.find('\n').map_or(self.content.len(), |i| offset + i)
    }

    /// The offset `rows` rows below the cursor (or above it, if negative), and
    /// the column it aimed for.
    fn vertically(&self, rows: isize, extend: bool) -> Option<(usize, Pixels)> {
        let layout = self.layout()?;
        let from = match (extend || self.selected.is_empty(), rows < 0) {
            (true, _) => self.cursor(),
            (false, true) => self.selected.start,
            (false, false) => self.selected.end,
        };
        let column = self.column.unwrap_or_else(|| layout.position(from).x);
        let to = match layout.row_at(from).checked_add_signed(rows) {
            None => 0,
            Some(row) if row >= layout.rows() => self.content.len(),
            Some(row) => {
                let offset = layout.offset_in_row(row, column);
                offset.min(self.row_end(layout, row))
            }
        };
        Some((to, column))
    }

    fn move_vertically(
        &mut self,
        rows: isize,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((to, column)) = self.vertically(rows, extend) {
            self.move_to(to, extend, window, cx);
            self.column = Some(column);
        }
    }

    /// Scrolls a multi-line input. `false` if it is at that end already.
    fn scroll_by(&mut self, dy: Pixels, cx: &mut Context<Self>) -> bool {
        let height = self.layout.as_ref().map_or(px(0.), |l| l.height());
        let max = (height - self.bounds.size.height).max(px(0.));
        let y = (self.scroll.y - dy).min(max).max(px(0.));
        let moved = y != self.scroll.y;
        if moved {
            self.scroll.y = y;
            cx.notify();
        }
        moved
    }

    /// The word (or run of spaces, or punctuation) at `offset`.
    fn word_at(&self, offset: usize) -> Range<usize> {
        self.content
            .split_word_bound_indices()
            .map(|(i, word)| i..i + word.len())
            .find(|r| r.contains(&offset))
            .unwrap_or(self.previous_word(offset)..self.content.len())
    }

    /// Handles an editing key. `false`: not one, so the key goes on to the
    /// element's ancestors and then to the platform, which types it.
    fn key_down(&mut self, e: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let m = e.keystroke.modifiers;
        let mac = cx.platform_info().is_mac();
        let secondary = m.secondary(cx) && !m.alt;
        let command = secondary && !m.shift;
        let multiline = self.opts.multiline;
        let by_word = if mac { m.alt } else { m.control };
        let to_edge = mac && m.platform;
        let (cursor, len) = (self.cursor(), self.content.len());
        let collapse = !m.shift && !self.selected.is_empty();

        let left = || match () {
            _ if to_edge => self.line_at(cursor).start,
            _ if by_word => self.previous_word(cursor),
            _ => self.previous_char(cursor),
        };
        let right = || match () {
            _ if to_edge => self.line_at(cursor).end,
            _ if by_word => self.next_word(cursor),
            _ => self.next_char(cursor),
        };
        match e.keystroke.key.as_str() {
            "left" => {
                let to = match collapse && !by_word && !to_edge {
                    true => self.selected.start,
                    false => left(),
                };
                self.move_to(to, m.shift, window, cx);
            }
            "right" => {
                let to = match collapse && !by_word && !to_edge {
                    true => self.selected.end,
                    false => right(),
                };
                self.move_to(to, m.shift, window, cx);
            }
            "up" if multiline && to_edge => self.move_to(0, m.shift, window, cx),
            "down" if multiline && to_edge => self.move_to(len, m.shift, window, cx),
            "up" if multiline => self.move_vertically(-1, m.shift, window, cx),
            "down" if multiline => self.move_vertically(1, m.shift, window, cx),
            "pageup" if multiline => self.move_vertically(-self.page(), m.shift, window, cx),
            "pagedown" if multiline => self.move_vertically(self.page(), m.shift, window, cx),
            "home" if m.control => self.move_to(0, m.shift, window, cx),
            "end" if m.control => self.move_to(len, m.shift, window, cx),
            "home" => self.move_to(self.line_at(cursor).start, m.shift, window, cx),
            "end" => self.move_to(self.line_at(cursor).end, m.shift, window, cx),
            "a" if mac && m.control => {
                self.move_to(self.line_at(cursor).start, m.shift, window, cx);
            }
            "e" if mac && m.control => {
                self.move_to(self.line_at(cursor).end, m.shift, window, cx);
            }
            "backspace" => {
                let range = match self.selected.is_empty() {
                    true => left()..cursor,
                    false => self.selected.clone(),
                };
                self.edit(range, "", history::Kind::Delete, window, cx);
            }
            "delete" => {
                let range = match self.selected.is_empty() {
                    true => cursor..right(),
                    false => self.selected.clone(),
                };
                self.edit(range, "", history::Kind::Delete, window, cx);
            }
            "a" if command => self.perform(Edit::SelectAll, window, cx),
            "c" if command => self.perform(Edit::Copy, window, cx),
            "x" if command => self.perform(Edit::Cut, window, cx),
            "v" if command => self.perform(Edit::Paste, window, cx),
            "z" if secondary && m.shift => self.perform(Edit::Redo, window, cx),
            "z" if secondary => self.perform(Edit::Undo, window, cx),
            "y" if command && !mac => self.perform(Edit::Redo, window, cx),
            "enter" if multiline => {
                if !m.control && !m.platform {
                    let range = self.selected.clone();
                    self.edit(range, "\n", history::Kind::Other, window, cx);
                } else if command && self.opts.on_submit.is_some() {
                    self.call("on_submit", self.opts.on_submit.clone(), cx);
                } else {
                    return false;
                }
            }
            "enter" if self.opts.on_submit.is_some() && !m.modified() => {
                self.call("on_submit", self.opts.on_submit.clone(), cx);
            }
            _ => return false,
        }
        true
    }

    fn perform(&mut self, edit: Edit, window: &Window, cx: &mut Context<Self>) {
        match edit {
            Edit::Undo => self.undo(false, window, cx),
            Edit::Redo => self.undo(true, window, cx),
            Edit::SelectAll => self.select(0..self.content.len(), window, cx),
            Edit::Copy => self.copy(cx),
            Edit::Cut => {
                self.copy(cx);
                let range = self.selected.clone();
                self.edit(range, "", history::Kind::Other, window, cx);
            }
            Edit::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let text = clean(&text, self.opts.multiline);
                    let range = self.selected.clone();
                    self.edit(range, &text, history::Kind::Other, window, cx);
                }
            }
        }
    }

    /// The window with the focus, if it is another Lua window. gpui sends menu
    /// actions to the main window, which floating windows never are.
    fn elsewhere(&self, window: &Window) -> Option<AnyWindowHandle> {
        let shared = self.rt.shared.borrow();
        let (active, _) = shared.window(shared.wins.active()?)?;
        (active != window.window_handle()).then_some(active)
    }

    /// How many rows page up and page down move.
    fn page(&self) -> isize {
        let rows = self.layout.as_ref().map_or(1., |l| {
            // One row less than the input shows, to keep some context.
            self.bounds.size.height / l.line_height - 1.
        });
        rows.max(1.) as isize
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            let text = self.content[self.selected.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) {
        let at = self.offset_at(e.position);
        self.selecting = e.click_count == 1;
        match e.click_count {
            1 => self.move_to(at, e.modifiers.shift, window, cx),
            2 => self.select(self.word_at(at), window, cx),
            _ => self.select(self.paragraph_at(at), window, cx),
        }
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
        }
        if self.selecting {
            self.move_to(self.offset_at(e.position), true, window, cx);
        }
    }

    /// The text offset closest to a window position.
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = self.layout() else {
            return self.content.len(); // edited since the latest frame
        };
        let position = position - self.bounds.origin + self.scroll;
        let row = layout.row_at_y(position.y);
        let offset = layout.offset_in_row(row, position.x);
        offset.min(self.row_end(layout, row))
    }

    fn utf8_offset(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        for (i, c) in self.content.char_indices() {
            if utf16 >= offset {
                return i;
            }
            utf16 += c.len_utf16();
        }
        self.content.len()
    }

    fn utf16_offset(&self, offset: usize) -> usize {
        self.content[..offset].encode_utf16().count()
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let start = self.utf8_offset(r.start);
        start..self.utf8_offset(r.end).max(start)
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_offset(r.start)..self.utf16_offset(r.end)
    }

    /// What platform text input replaces: the given range, else the text
    /// being composed, else the selection.
    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        match range {
            Some(range) => self.range_from_utf16(&range),
            None => self.marked.clone().unwrap_or(self.selected.clone()),
        }
    }
}

impl EntityInputHandler for InputState {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        *actual = Some(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: self.reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(self.range_from_utf16(&range), window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16_offset(self.content.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What the enter and tab keys type, when nothing else handled them.
        if matches!(text, "\n" | "\r" | "\t") {
            return;
        }
        let (range, text) = (self.target(range), clean(text, self.opts.multiline));
        self.edit(range, &text, history::Kind::Type, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.target(range);
        let text = clean(text, self.opts.multiline);
        let start = range.start;
        self.edit(range, &text, history::Kind::Type, window, cx);
        if !text.is_empty() {
            self.marked = Some(start..start + text.len());
        }
        if let Some(selected) = selected {
            // Relative to the inserted text.
            let base = self.utf16_offset(start);
            let selected = self.range_from_utf16(&(base + selected.start..base + selected.end));
            let end = start + text.len();
            self.selected = selected.start.min(end)..selected.end.min(end);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range);
        let layout = self.layout()?;
        // Its first row: an input method's window goes below the first line.
        let (row, left, right) = layout.spans(range, px(0.)).next()?;
        let at = |x, row| bounds.origin - self.scroll + point(x, layout.line_height * row);
        Some(Bounds::from_corners(at(left, row), at(right, row + 1)))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.utf16_offset(self.offset_at(position)))
    }
}

/// The empty element of an input, before Lua's style and handlers are added.
/// Its own handler for the scroll wheel runs after Lua's.
pub(crate) fn container(opts: &InputOpts, input: &Entity<InputState>) -> Div {
    let el = div().cursor_text();
    if !opts.multiline {
        return el;
    }
    let input = input.clone();
    // A flex column, so that the text fills the height that Lua may set.
    el.flex().flex_col().on_scroll(move |e, window, cx| {
        let dy = e.delta.pixel_delta(window.line_height()).y;
        if input.update(cx, |input, cx| input.scroll_by(dy, cx)) {
            cx.stop_propagation(); // else the elements around it scroll
        }
    })
}

/// Adds the editing keys and mouse selection to the input's element. Call it
/// after Lua's own handlers were added: they run first and see every key,
/// while the input keeps the keys it handles from the element's ancestors.
pub(crate) fn interactive<E: InteractiveElement>(el: E, input: &Entity<InputState>) -> E {
    let (keys, mouse, menu) = (input.clone(), input.clone(), input.clone());
    el.on_key_down(move |e, window, cx| {
        if keys.update(cx, |input, cx| input.key_down(e, window, cx)) {
            cx.stop_propagation();
        }
    })
    .on_action(move |action: &EditText, window, cx| {
        match menu.read(cx).elsewhere(window) {
            Some(other) => {
                let action = action.boxed_clone();
                // Fails only if the window was closed.
                let _ = other.update(cx, |_, window, cx| window.dispatch_action(action, cx));
            }
            None => menu.update(cx, |input, cx| input.perform(action.edit, window, cx)),
        }
    })
    .on_mouse_down(MouseButton::Left, move |e, window, cx| {
        mouse.update(cx, |input, cx| input.mouse_down(e, window, cx));
    })
}

/// Draws the text, selection and cursor of an input, as wide as its parent. One
/// line is as high as the text, and scrolls sideways; a multi-line input wraps
/// the text, fills its parent and scrolls vertically.
pub(crate) struct TextElement(pub Entity<InputState>);

pub(crate) struct Prepaint {
    layout: Rc<TextLayout>,
    scroll: Point<Pixels>,
    selection: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let opts = &self.0.read(cx).opts;
        if opts.multiline {
            style.flex_basis = (window.line_height() * opts.rows.unwrap_or(ROWS)).into();
            style.flex_grow = 1.;
            style.min_size.height = px(0.).into();
        } else {
            style.size.height = window.line_height().into();
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let input = self.0.read(cx);
        let style = window.text_style();
        let palette = input.rt.palette();
        let (text, color) = if input.content.is_empty() {
            let color = placeholder_color(style.color, &palette);
            (input.opts.placeholder.clone(), color)
        } else {
            (input.content.clone(), style.color)
        };
        let run = |len, underline| TextRun {
            len,
            font: style.font(),
            color,
            background_color: None,
            underline,
            strikethrough: None,
        };
        let marked = input.marked.clone().unwrap_or(0..0);
        let underline = UnderlineStyle {
            color: Some(color),
            thickness: px(1.),
            wavy: false,
        };
        let mut runs = vec![
            run(marked.start, None),
            run(marked.len(), Some(underline)),
            run(text.len() - marked.end, None),
        ];
        runs.retain(|run| run.len > 0);
        let font_size = style.font_size.to_pixels(window.rem_size());
        let multiline = input.opts.multiline;
        let lines = window
            .text_system()
            .shape_text(
                text,
                font_size,
                &runs,
                multiline.then_some(bounds.size.width),
                None,
            )
            .unwrap_or_default();
        let layout = TextLayout::new(input.content.clone(), lines, window.line_height());

        let line_height = layout.line_height;
        let mut at = layout.position(input.cursor());
        let scroll = if multiline {
            // The space where a line wraps may hang over the edge.
            at.x = at.x.min(bounds.size.width - CURSOR_WIDTH);
            let height = bounds.size.height;
            let mut y = input.scroll.y;
            if input.reveal {
                y = y.max(at.y + line_height - height).min(at.y);
            }
            point(px(0.), y.min(layout.height() - height).max(px(0.)))
        } else {
            let overflow = layout.width() + CURSOR_WIDTH - bounds.size.width;
            let x = input
                .scroll
                .x
                .min(overflow)
                .max(at.x + CURSOR_WIDTH - bounds.size.width)
                .min(at.x)
                .max(px(0.));
            point(x, px(0.))
        };

        let origin = bounds.origin - scroll;
        let quad = |at: Point<Pixels>, width: Pixels, color| {
            fill(Bounds::new(origin + at, size(width, line_height)), color)
        };
        let empty = input.selected.is_empty();
        let selection = match empty {
            true => Vec::new(),
            false => layout
                .spans(input.selected.clone(), LINE_BREAK)
                .map(|(row, left, right)| {
                    let at = point(left, line_height * row);
                    quad(at, right - left, palette.get(Builtin::TextSelection))
                })
                .collect(),
        };
        let focused = input.focus.is_focused(window) && window.is_window_active();
        let cursor = empty && focused && input.cursor_on;
        Prepaint {
            scroll,
            selection,
            cursor: cursor.then(|| quad(at, CURSOR_WIDTH, style.color)),
            layout: Rc::new(layout),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.0.read(cx).focus.clone();
        let handler = ElementInputHandler::new(bounds, self.0.clone());
        window.handle_input(&focus, handler, cx);

        let layout = &prepaint.layout;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for selection in prepaint.selection.drain(..) {
                window.paint_quad(selection);
            }
            let origin = bounds.origin - prepaint.scroll;
            let height = layout.line_height;
            for (row, rows, line) in layout.lines() {
                let origin = origin + point(px(0.), height * row);
                if origin.y > bounds.bottom() || origin.y + height * rows < bounds.top() {
                    continue;
                }
                // Fails only if a glyph can't be rasterized; gpui skips it.
                let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
            }
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        });

        // Window-wide listeners, so a selection can be dragged past the edges.
        let input = self.0.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && input.read(cx).selecting {
                input.update(cx, |input, cx| input.mouse_move(e, window, cx));
            }
        });
        let input = self.0.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && input.read(cx).selecting {
                input.update(cx, |input, _| input.selecting = false);
            }
        });

        let blinks = focus.is_focused(window) && window.is_window_active();
        let replaced = self.0.update(cx, |input, cx| {
            input.layout = Some(prepaint.layout.clone());
            input.bounds = bounds;
            input.scroll = prepaint.scroll;
            input.reveal = false;
            input.set_blinking(blinks, cx);
            std::mem::take(&mut input.replaced)
        });
        if replaced {
            window.notify_text_input_changed(&focus);
        }
    }
}

/// The color of the placeholder in an input whose text has the color `text`. An app
/// with a text color of its own also has a background of its own, on which the
/// theme's color may not be readable.
pub(crate) fn placeholder_color(text: Hsla, palette: &Palette) -> Hsla {
    if text == palette.get(Builtin::Text) {
        palette.get(Builtin::Muted)
    } else {
        text.opacity(0.5)
    }
}

/// Creates the entity of an input seen for the first time.
pub(crate) fn create(
    rt: &Runtime,
    owners: Owners,
    name: Option<Key>,
    focus: FocusHandle,
    cx: &mut App,
) -> Entity<InputState> {
    let rt = rt.clone();
    cx.new(|_| InputState::new(rt, owners, name, focus))
}
