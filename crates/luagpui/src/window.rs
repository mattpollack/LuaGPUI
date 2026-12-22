//! Window control: the options of `open_window` beyond size and title, the
//! `gpui.api.win_*` functions, what they know about a window, and the window
//! events.
//!
//! ```text
//! gpui.api.win_close(win)                       without asking on_close_request
//! gpui.api.win_set_title(win, title)
//! gpui.api.win_set_size(win, width, height)     of the content
//! gpui.api.win_activate(win)                    to the front, with the focus
//! gpui.api.win_minimize(win), win_zoom(win)
//! gpui.api.win_set_fullscreen(win, on)
//! gpui.api.win_get_state(win) -> state | nil    nil if it isn't open
//! gpui.api.list_wins() -> { win, ... }
//! ```
//!
//! * An [`Action`] is a queued command like any other. For a window that gpui
//!   is still opening it waits until the window is there; for a closed one it
//!   does nothing. A number that never was a window is an error at the call.
//! * [`Wins`], part of [`Shared`](crate::runtime::Shared), mirrors the [`State`]
//!   of the open windows, so Lua can read it at once. gpui's observers keep it up
//!   to date: nothing is done per frame or per element. A view whose `render`
//!   read it renders again when it changes.
//! * The observers run while gpui has the window and its view borrowed, so what
//!   they lead to (autocmds, re-rendering) is deferred. So is every action.
//! * gpui can't move an open window, and doesn't tell whether one is minimized.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Context, EntityId, Pixels, Size, TitlebarOptions, WeakEntity, Window,
    WindowBounds, WindowKind, WindowOptions, px, size,
};
use mlua::{Function, Lua, Table, Value};

use crate::api::{located, push, shared};
use crate::autocmd::{WIN_CLOSED, WIN_ENTER, WIN_LEAVE, WIN_MOVED, WIN_NEW, WIN_RESIZED};
use crate::element::rt_err;
use crate::input::check_window;
use crate::runtime::{Command, Runtime, SharedRef, WindowId};
use crate::text;
use crate::view::LuaView;

/// Options of `open_window` that are handled here.
#[derive(Default)]
pub(crate) struct Options {
    x: Option<f32>,
    y: Option<f32>,
    min_width: Option<f32>,
    min_height: Option<f32>,
    resizable: Option<bool>,
    minimizable: Option<bool>,
    movable: Option<bool>,
    focus: Option<bool>,
    maximized: bool,
    fullscreen: bool,
    titlebar: Titlebar,
    kind: Option<WindowKind>,
    on_close_request: Option<Function>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Titlebar {
    #[default]
    Normal,
    Transparent,
    None,
}

impl Options {
    /// Takes the option `key`; `false` if there is none of that name.
    pub(crate) fn set(&mut self, key: &str, value: &Value) -> mlua::Result<bool> {
        let bad = |expected: &str| {
            let got = match value {
                Value::String(s) => format!("'{}'", s.to_string_lossy()),
                Value::Integer(n) => n.to_string(),
                Value::Number(n) => n.to_string(),
                other => other.type_name().to_string(),
            };
            rt_err(format!(
                "open_window: opts.{key} must be {expected}, got {got}"
            ))
        };
        let boolean = || value.as_boolean().ok_or_else(|| bad("a boolean"));
        let number = || {
            let n = value.as_number().or(value.as_integer().map(|n| n as f64));
            n.filter(|n| n.is_finite())
                .map(|n| n as f32)
                .ok_or_else(|| bad("a number"))
        };
        let choice = || match value {
            Value::String(s) => s.to_string_lossy(),
            _ => String::new(),
        };
        match key {
            "x" => self.x = Some(number()?),
            "y" => self.y = Some(number()?),
            "min_width" | "min_height" => {
                let n = number()?;
                if n < 0. {
                    return Err(bad("0 or more"));
                }
                match key {
                    "min_width" => self.min_width = Some(n),
                    _ => self.min_height = Some(n),
                }
            }
            "resizable" => self.resizable = Some(boolean()?),
            "minimizable" => self.minimizable = Some(boolean()?),
            "movable" => self.movable = Some(boolean()?),
            "focus" => self.focus = Some(boolean()?),
            "maximized" => self.maximized = boolean()?,
            "fullscreen" => self.fullscreen = boolean()?,
            "titlebar" => {
                self.titlebar = match choice().as_str() {
                    "normal" => Titlebar::Normal,
                    "transparent" => Titlebar::Transparent,
                    "none" => Titlebar::None,
                    _ => return Err(bad("\"normal\", \"transparent\" or \"none\"")),
                }
            }
            "kind" => {
                self.kind = Some(match choice().as_str() {
                    "normal" => WindowKind::Normal,
                    "floating" => WindowKind::Floating,
                    "popup" => WindowKind::PopUp,
                    _ => return Err(bad("\"normal\", \"floating\" or \"popup\"")),
                })
            }
            "on_close_request" => match value {
                Value::Function(f) => self.on_close_request = Some(f.clone()),
                _ => return Err(bad("a function")),
            },
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Refuses options that contradict each other, once all are set.
    pub(crate) fn check(&self) -> mlua::Result<()> {
        if self.maximized && self.fullscreen {
            return Err(rt_err(
                "open_window: opts.maximized and opts.fullscreen exclude each other".into(),
            ));
        }
        // The system ties these to the buttons of the title bar.
        for (name, value) in [
            ("resizable", self.resizable),
            ("minimizable", self.minimizable),
        ] {
            if self.titlebar == Titlebar::None && value == Some(true) {
                return Err(rt_err(format!(
                    "open_window: a window with titlebar = \"none\" can't be {name}"
                )));
            }
        }
        Ok(())
    }

    /// Whether opening the window also brings the app to the front.
    pub(crate) fn takes_focus(&self) -> bool {
        self.focus.unwrap_or(true)
    }

    pub(crate) fn to_gpui(
        &self,
        title: &str,
        (width, height): (f32, f32),
        cx: &App,
    ) -> WindowOptions {
        let mut bounds = gpui::Bounds::centered(None, size(px(width), px(height)), cx);
        if let Some(x) = self.x {
            bounds.origin.x = px(x);
        }
        if let Some(y) = self.y {
            bounds.origin.y = px(y);
        }
        let defaults = WindowOptions::default();
        let min = (self.min_width, self.min_height);
        WindowOptions {
            window_bounds: Some(if self.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            titlebar: (self.titlebar != Titlebar::None).then(|| TitlebarOptions {
                title: Some(title.to_string().into()),
                appears_transparent: self.titlebar == Titlebar::Transparent,
                traffic_light_position: None,
            }),
            window_min_size: (min != (None, None))
                .then(|| size(px(min.0.unwrap_or(0.)), px(min.1.unwrap_or(0.)))),
            is_resizable: self.resizable.unwrap_or(true),
            is_minimizable: self.minimizable.unwrap_or(true),
            is_movable: self.movable.unwrap_or(true),
            focus: self.takes_focus(),
            kind: self.kind.clone().unwrap_or(WindowKind::Normal),
            ..defaults
        }
    }
}

/// `value`, a width or height of a window, unless no window can have it.
pub(crate) fn checked_size(what: &str, value: f32) -> mlua::Result<f32> {
    if value.is_finite() && value > 0. {
        return Ok(value);
    }
    Err(rt_err(format!("{what} must be more than 0, got {value}")))
}

/// What a `win_*` function does to a window.
pub(crate) enum Action {
    Close,
    SetTitle(String),
    SetSize(f32, f32),
    Activate,
    Minimize,
    Zoom,
    SetFullscreen(bool),
}

/// What Lua can ask about a window.
#[derive(Clone, Default, PartialEq)]
struct State {
    x: f32,
    y: f32,
    /// Of the content, like the size given to `open_window`.
    width: f32,
    height: f32,
    active: bool,
    fullscreen: bool,
    maximized: bool,
}

impl State {
    fn read(window: &Window) -> Self {
        let origin = window.bounds().origin;
        let size = window.viewport_size();
        Self {
            x: origin.x.into(),
            y: origin.y.into(),
            width: size.width.into(),
            height: size.height.into(),
            active: window.is_window_active(),
            fullscreen: window.is_fullscreen(),
            maximized: window.is_maximized(),
        }
    }
}

struct Entry {
    /// Tells it from a later window with the same handle.
    window: AnyWindowHandle,
    title: String,
    state: State,
    on_close_request: Option<Function>,
    /// [`Action::Close`] ran; gpui removes the window next.
    closing: bool,
    /// What [`set_fullscreen`] is working on.
    fullscreen: Option<bool>,
}

/// The open windows. Part of [`crate::runtime::Shared`].
#[derive(Default)]
pub(crate) struct Wins {
    open: BTreeMap<WindowId, Entry>,
    /// Actions for windows that gpui is still opening.
    waiting: HashMap<WindowId, Vec<Action>>,
    /// The views whose `render` read the state of a window, or, under
    /// [`LIST`], which windows there are.
    readers: HashMap<WindowId, HashMap<EntityId, WeakEntity<LuaView>>>,
    /// The windows with a message box; more than once if they have several.
    boxes: Vec<AnyWindowHandle>,
}

/// Exists while a window has a message box (see [`quit`]).
pub(crate) struct BoxOpen(SharedRef, AnyWindowHandle);

impl BoxOpen {
    pub(crate) fn new(rt: &Runtime, window: AnyWindowHandle) -> Self {
        rt.shared.borrow_mut().wins.boxes.push(window);
        Self(rt.shared.clone(), window)
    }
}

impl Drop for BoxOpen {
    fn drop(&mut self) {
        let boxes = &mut self.0.borrow_mut().wins.boxes;
        if let Some(i) = boxes.iter().position(|w| *w == self.1) {
            boxes.swap_remove(i);
        }
    }
}

/// Quits the app. macOS ignores that, without a word, while a window has a
/// message box, so those windows are closed first. That is safe: the box goes
/// with its window, and AppKit doesn't answer it.
pub(crate) fn quit(rt: &Runtime, cx: &mut App) {
    let boxes = rt.shared.borrow().wins.boxes.clone();
    // Deferred: a window is borrowed if one of its handlers runs.
    cx.defer(move |cx| {
        for window in boxes {
            // Fails only if it was closed already.
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        // After the windows are gone.
        cx.defer(|cx| cx.quit());
    });
}

/// Not a window: handles start at 1.
const LIST: WindowId = 0;

impl Wins {
    /// The window with the keyboard focus. Unlike `App::active_window`, this
    /// knows floating and popup windows.
    pub(crate) fn active(&self) -> Option<WindowId> {
        let mut open = self.open.iter();
        open.find(|(_, e)| e.state.active && !e.closing)
            .map(|(id, _)| *id)
    }

    pub(crate) fn is_closing(&self, win: WindowId) -> bool {
        self.open.get(&win).is_some_and(|e| e.closing)
    }

    /// Forgets the actions for a window that never opened, or that
    /// `open_window` was called for again.
    pub(crate) fn drop_waiting(&mut self, win: WindowId) -> Vec<Action> {
        self.waiting.remove(&win).unwrap_or_default()
    }

    fn entry(&mut self, win: WindowId, window: AnyWindowHandle) -> Option<&mut Entry> {
        self.open.get_mut(&win).filter(|e| e.window == window)
    }
}

pub(crate) fn install(lua: &Lua, api: &Table) -> mlua::Result<()> {
    let action = |name: &'static str, action: fn() -> Action| {
        let f = lua.create_function(move |lua, win: WindowId| queue(lua, name, win, action()))?;
        api.set(name, f)
    };
    action("win_close", || Action::Close)?;
    action("win_activate", || Action::Activate)?;
    action("win_minimize", || Action::Minimize)?;
    action("win_zoom", || Action::Zoom)?;
    api.set(
        "win_set_title",
        lua.create_function(|lua, (win, title): (WindowId, Value)| {
            let title = text::option("win_set_title", "title", &title);
            let title = title.map_err(|e| located(lua, e))?;
            queue(lua, "win_set_title", win, Action::SetTitle(title))
        })?,
    )?;
    api.set(
        "win_set_size",
        lua.create_function(|lua, (win, width, height): (WindowId, f32, f32)| {
            let check = |name: &str, value| {
                checked_size(&format!("win_set_size: {name}"), value).map_err(|e| located(lua, e))
            };
            let size = Action::SetSize(check("width", width)?, check("height", height)?);
            queue(lua, "win_set_size", win, size)
        })?,
    )?;
    api.set(
        "win_set_fullscreen",
        lua.create_function(|lua, (win, on): (WindowId, Value)| {
            // Not a missing value for `false`: it could be meant as a toggle.
            let Value::Boolean(on) = on else {
                let msg = format!(
                    "win_set_fullscreen: on must be a boolean, got {}",
                    on.type_name()
                );
                return Err(located(lua, rt_err(msg)));
            };
            queue(lua, "win_set_fullscreen", win, Action::SetFullscreen(on))
        })?,
    )?;
    api.set(
        "win_get_state",
        lua.create_function(|lua, win: WindowId| {
            check_window(lua, "win_get_state", win).map_err(|e| located(lua, e))?;
            reads(lua, win);
            let shared = shared(lua);
            let (title, state) = match shared.borrow().wins.open.get(&win) {
                Some(entry) if !entry.closing => (entry.title.clone(), entry.state.clone()),
                _ => return Ok(None),
            };
            let t = lua.create_table()?;
            t.set("title", title)?;
            t.set("x", state.x)?;
            t.set("y", state.y)?;
            t.set("width", state.width)?;
            t.set("height", state.height)?;
            t.set("active", state.active)?;
            t.set("fullscreen", state.fullscreen)?;
            t.set("maximized", state.maximized)?;
            Ok(Some(t))
        })?,
    )?;
    api.set(
        "list_wins",
        lua.create_function(|lua, ()| {
            reads(lua, LIST);
            let shared = shared(lua);
            let shared = shared.borrow();
            let open = shared.wins.open.iter().filter(|(_, e)| !e.closing);
            Ok(open.map(|(id, _)| *id).collect::<Vec<_>>())
        })?,
    )
}

fn queue(lua: &Lua, what: &str, win: WindowId, action: Action) -> mlua::Result<()> {
    check_window(lua, what, win).map_err(|e| located(lua, e))?;
    push(lua, Command::Window(win, action));
    Ok(())
}

/// If a view is rendering, it does so again when `what` changes.
fn reads(lua: &Lua, what: WindowId) {
    let shared = shared(lua);
    let mut shared = shared.borrow_mut();
    if let Some(view) = shared.rendering.clone() {
        let readers = shared.wins.readers.entry(what).or_default();
        readers.insert(view.entity_id(), view);
    }
}

fn redraw_readers(shared: &SharedRef, what: WindowId, cx: &mut App) {
    let readers = shared.borrow_mut().wins.readers.remove(&what);
    for view in readers.into_iter().flat_map(HashMap::into_values) {
        // Fails only if the view is gone.
        let _ = view.update(cx, |view, cx| view.invalidate(cx));
    }
}

/// Sets a window up while gpui builds it. The rest follows in [`announce`],
/// when gpui knows the window.
pub(crate) fn opened(
    rt: &Runtime,
    win: WindowId,
    title: String,
    options: Options,
    window: &mut Window,
    cx: &mut Context<LuaView>,
) {
    let handle = window.window_handle();
    let entry = Entry {
        window: handle,
        title,
        // `announce` reports it as active, after the `WinNew` event.
        state: State {
            active: false,
            ..State::read(window)
        },
        on_close_request: options.on_close_request,
        closing: false,
        fullscreen: None,
    };
    rt.shared.borrow_mut().wins.open.insert(win, entry);

    let observer = || {
        let rt = rt.clone();
        move |_: &mut LuaView, window: &mut Window, cx: &mut Context<LuaView>| {
            let (rt, state) = (rt.clone(), State::read(window));
            App::defer(cx, move |cx| changed(&rt, win, handle, state, cx));
        }
    };
    cx.observe_window_bounds(window, observer()).detach();
    cx.observe_window_activation(window, observer()).detach();
    let this = rt.clone();
    window.on_window_should_close(cx, move |_, cx| may_close(&this, win, handle, cx));

    let rt = rt.clone();
    App::defer(cx, move |cx| {
        announce(&rt, win, handle, options.fullscreen, cx)
    });
}

fn announce(rt: &Runtime, win: WindowId, window: AnyWindowHandle, fullscreen: bool, cx: &mut App) {
    redraw_readers(&rt.shared, win, cx);
    redraw_readers(&rt.shared, LIST, cx);
    if fire(rt, WIN_NEW, win, &[]) {
        rt.notify_all(cx);
    }
    // Not gpui's own option for it: this one knows about the calls that follow.
    if fullscreen {
        execute(rt, win, Action::SetFullscreen(true), cx);
    }
    let waiting = rt.shared.borrow_mut().wins.drop_waiting(win);
    for action in waiting {
        execute(rt, win, action, cx);
    }
    refresh(rt, win, window, cx);
    rt.flush(cx);
}

/// `open_window` for a window that is open already.
pub(crate) fn reopened(rt: &Runtime, win: WindowId, title: &str, options: Options, cx: &mut App) {
    if let Some(entry) = rt.shared.borrow_mut().wins.open.get_mut(&win) {
        entry.title = title.to_string();
        entry.on_close_request = options.on_close_request;
    }
    redraw_readers(&rt.shared, win, cx);
}

/// After a module was reloaded: replaces the `on_close_request` functions that
/// were its functions.
pub(crate) fn repoint(rt: &Runtime, replacement: impl Fn(&Function) -> Option<Function>) {
    let handlers: Vec<(WindowId, Function)> = {
        let shared = rt.shared.borrow();
        let open = shared.wins.open.iter();
        open.filter_map(|(id, e)| Some((*id, e.on_close_request.clone()?)))
            .collect()
    };
    for (win, old) in handlers {
        if let Some(new) = replacement(&old)
            && let Some(entry) = rt.shared.borrow_mut().wins.open.get_mut(&win)
        {
            entry.on_close_request = Some(new);
        }
    }
}

/// The user wants to close the window. `false` keeps it open.
pub(crate) fn may_close(
    rt: &Runtime,
    win: WindowId,
    window: AnyWindowHandle,
    cx: &mut App,
) -> bool {
    let handler = {
        let wins = &mut rt.shared.borrow_mut().wins;
        let entry = wins.entry(win, window);
        entry.and_then(|e| e.on_close_request.clone())
    };
    let Some(handler) = handler else {
        return true;
    };
    // An error doesn't keep it open: the user could never close it.
    let what = format!("on_close_request of window {win}");
    let answer = rt.call_reporting(&what, &handler, win);
    // `false` has another meaning here than in event handlers, and usually comes
    // with something new to show.
    rt.notify_all(cx);
    rt.flush(cx);
    // If it called `win_close`, that does the rest.
    !matches!(answer, Some(Value::Boolean(false))) && !rt.shared.borrow().wins.is_closing(win)
}

/// Closes the window if its `on_close_request` agrees, like its close button.
pub(crate) fn ask_to_close(rt: &Runtime, win: WindowId, cx: &mut App) {
    let window = rt.shared.borrow().window(win);
    if let Some((window, _)) = window
        && may_close(rt, win, window, cx)
    {
        execute(rt, win, Action::Close, cx);
    }
}

/// Quits the app, unless the `on_close_request` of a window refuses. That
/// window comes to the front: what it asks may be hidden behind another one.
pub(crate) fn ask_to_quit(rt: &Runtime, cx: &mut App) {
    let open: Vec<_> = {
        let shared = rt.shared.borrow();
        let open = shared.wins.open.iter().filter(|(_, e)| !e.closing);
        open.map(|(win, e)| (*win, e.window)).collect()
    };
    for (win, window) in open {
        // An earlier handler may have closed it. A window whose handler calls
        // `win_close` doesn't mind either.
        let closing = || {
            let shared = rt.shared.borrow();
            shared.wins.open.get(&win).is_none_or(|e| e.closing)
        };
        if closing() || may_close(rt, win, window, cx) || closing() {
            continue;
        }
        if rt.shared.borrow().wins.active() != Some(win) {
            execute(rt, win, Action::Activate, cx);
        }
        return;
    }
    quit(rt, cx);
}

/// The window's view was released: gpui has removed the window.
pub(crate) fn closed(rt: &Runtime, win: WindowId, cx: &mut App) {
    let entry = rt.shared.borrow_mut().wins.open.remove(&win);
    let Some(entry) = entry else {
        return;
    };
    let rt = rt.clone();
    cx.defer(move |cx| {
        redraw_readers(&rt.shared, win, cx);
        redraw_readers(&rt.shared, LIST, cx);
        let left = entry.state.active && fire(&rt, WIN_LEAVE, win, &[]);
        if fire(&rt, WIN_CLOSED, win, &[]) || left {
            rt.notify_all(cx);
        }
        rt.flush(cx);
    });
}

/// Calls the autocmds of a window event. Returns whether to re-render.
fn fire(rt: &Runtime, event: &'static str, win: WindowId, data: &[(&str, f32)]) -> bool {
    let table = || -> mlua::Result<Table> {
        let t = rt.lua.create_table()?;
        t.set("win", win)?;
        for (key, value) in data {
            t.set(*key, *value)?;
        }
        Ok(t)
    };
    match table() {
        Ok(data) => rt.fire(event, &data),
        Err(e) => {
            crate::runtime::report_error(event, &e);
            false
        }
    }
}

/// Reads the window's state again.
fn refresh(rt: &Runtime, win: WindowId, window: AnyWindowHandle, cx: &mut App) {
    // Fails only if the window was closed.
    if let Ok(state) = window.update(cx, |_, window, _| State::read(window)) {
        changed(rt, win, window, state, cx);
    }
}

/// Updates the mirror, and tells everyone what is different.
fn changed(rt: &Runtime, win: WindowId, window: AnyWindowHandle, new: State, cx: &mut App) {
    let old = match rt.shared.borrow_mut().wins.entry(win, window) {
        Some(entry) if entry.state != new => std::mem::replace(&mut entry.state, new.clone()),
        _ => return,
    };
    redraw_readers(&rt.shared, win, cx);
    let mut redraw = false;
    if (old.x, old.y) != (new.x, new.y) {
        redraw |= fire(rt, WIN_MOVED, win, &[("x", new.x), ("y", new.y)]);
    }
    if (old.width, old.height) != (new.width, new.height) {
        let data = [("width", new.width), ("height", new.height)];
        redraw |= fire(rt, WIN_RESIZED, win, &data);
    }
    if old.active != new.active {
        let event = if new.active { WIN_ENTER } else { WIN_LEAVE };
        redraw |= fire(rt, event, win, &[]);
        if !new.active {
            crate::overlay::deactivated(rt, win, cx);
        }
    }
    if redraw {
        rt.notify_all(cx);
    }
    rt.flush(cx);
}

/// Executes a [`Command::Window`].
pub(crate) fn execute(rt: &Runtime, win: WindowId, action: Action, cx: &mut App) {
    let window = {
        let mut shared = rt.shared.borrow_mut();
        let opening = shared.is_opening(win);
        let wins = &mut shared.wins;
        if opening {
            wins.waiting.entry(win).or_default().push(action);
            return;
        }
        let Some(entry) = wins.open.get_mut(&win).filter(|e| !e.closing) else {
            return; // closed
        };
        match &action {
            // At once, so that an `open_window` right after opens a new one.
            Action::Close => entry.closing = true,
            Action::SetTitle(title) => entry.title = title.clone(),
            _ => {}
        }
        entry.window
    };
    match action {
        Action::SetTitle(_) => redraw_readers(&rt.shared, win, cx),
        Action::SetFullscreen(on) => return set_fullscreen(rt, win, window, on, cx),
        _ => {}
    }
    // Deferred: the window is borrowed if one of its handlers runs.
    cx.defer(move |cx| {
        // Fails only if the window was closed.
        let _ = window.update(cx, |_, window, cx| match action {
            Action::Close => window.remove_window(),
            Action::SetTitle(title) => window.set_window_title(&title),
            Action::SetSize(width, height) if !window.is_fullscreen() => {
                let wanted = size(px(width), px(height));
                window.resize(at_most_screen(wanted, window, cx));
            }
            Action::Activate => {
                cx.activate(true);
                window.activate_window();
            }
            Action::Minimize => window.minimize_window(),
            Action::Zoom => window.zoom_window(),
            Action::SetSize(..) | Action::SetFullscreen(_) => {}
        });
    });
}

/// The same limit that new windows have.
fn at_most_screen(size: Size<Pixels>, window: &Window, cx: &App) -> Size<Pixels> {
    match window.display(cx) {
        Some(display) => size.min(&display.visible_bounds().size),
        None => size,
    }
}

/// How long to leave the system alone after asking it to enter or leave
/// fullscreen: it ignores such requests while it animates an earlier one.
const FULLSCREEN_ANIMATION: Duration = Duration::from_secs(1);

/// gpui can only toggle. So after each animation, this checks whether another
/// call wants something else by now. If the system didn't do what it was asked
/// (it needn't, say while another app is active), that is that.
fn set_fullscreen(rt: &Runtime, win: WindowId, window: AnyWindowHandle, on: bool, cx: &mut App) {
    let running = match rt.shared.borrow_mut().wins.entry(win, window) {
        Some(entry) => entry.fullscreen.replace(on).is_some(),
        None => return, // closed
    };
    if running {
        return; // the task below sees the new value
    }
    let rt = rt.clone();
    cx.spawn(async move |cx| {
        let mut asked = None;
        loop {
            let wanted = {
                let wins = &mut rt.shared.borrow_mut().wins;
                wins.entry(win, window).and_then(|e| e.fullscreen)
            };
            let Some(on) = wanted.filter(|_| wanted != asked) else {
                break;
            };
            asked = wanted;
            let toggled = window.update(cx, |_, window, _| {
                let toggle = on != window.is_fullscreen();
                if toggle {
                    window.toggle_fullscreen();
                }
                toggle
            });
            if !matches!(toggled, Ok(true)) {
                break;
            }
            cx.background_executor().timer(FULLSCREEN_ANIMATION).await;
        }
        if let Some(entry) = rt.shared.borrow_mut().wins.entry(win, window) {
            entry.fullscreen = None;
        }
        cx.update(|cx| refresh(&rt, win, window, cx));
    })
    .detach();
}
