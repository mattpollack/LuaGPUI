//! `LuaView`: the gpui view of a Lua window, or of a component in one (see
//! [`crate::component`]). It calls the Lua `render` function and converts the
//! returned description into real gpui elements.
//!
//! gpui draws whole frames: when a component changed, it also asks the views
//! around it for their elements. So a view keeps what Lua returned, and calls
//! Lua `render` again only after the view itself was notified (by
//! [`LuaView::invalidate`], or by gpui, for instance when the mouse enters an
//! element with a `hover` style). Otherwise it converts the same description
//! again. List rows are kept the same way.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::{Rc, Weak};

use gpui::{
    AnyElement, App, AppContext, Bounds, ClickEvent, Context, Div, ElementId, Empty, Entity,
    FocusHandle, Img, InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle,
    ScrollStrategy, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage,
    StyledText, UniformListScrollHandle, WeakEntity, Window, div, img, svg,
};
use mlua::{Function, Table, Value};

use crate::cached;
use crate::component::{self, ComponentDesc, Instance};
use crate::element::{Content, ElementDesc, Handler, ImgOpts, Kind, Node, rt_err, to_node};
use crate::events::{self, ToTable};
use crate::focus::{self, FocusHandlers, FocusWatch, PendingFocus, ScrollPath, ScrollSteps};
use crate::host_element::HostView;
use crate::image::{self, Drawn, Status};
use crate::input::{self, InputState, TextElement};
use crate::list::{self, Rows, Scrollable};
use crate::overlay::{self, LayerContent};
use crate::popup::{self, Anchor, ContextMenuHandler, Float, RingPlace};
use crate::runtime::{Runtime, WindowId, report_error};
use crate::store::{self, ViewId};
use crate::style::State;
use crate::surround::{DragHandler, Dragging, Place, Ring, Surround};
use crate::theme::{self, Builtin, Palette};
use crate::widgets::{self, Sweep};

/// Components can contain themselves; deeper than this, it is a mistake (and
/// would overflow the stack).
const MAX_DEPTH: usize = 32;

pub struct LuaView {
    rt: Runtime,
    /// `None` in a drag preview, whose elements `gpui.api` can't refer to.
    win: Option<WindowId>,
    source: Source,
    /// The number of components around this one.
    depth: usize,
    /// What Lua's `render` returned, or its error. `None`: call it again.
    output: Option<Result<Option<Node>, SharedString>>,
    kept: Kept,
    /// The scrolling `div`s of the parent views around this component. The
    /// parent updates it whenever it builds the component.
    ancestors: Rc<RefCell<ScrollSteps>>,
    /// Drawn before, so gpui may have a frame of it to reuse.
    drawn: bool,
    /// Has to be drawn, for a reason that gpui doesn't know (see
    /// [`crate::cached`]).
    stale: bool,
    /// A cached component: gpui doesn't measure what it draws.
    boxed: bool,
    /// The notification under way is from [`Self::redraw`].
    redraws: bool,
    /// What is over a window's content, by token (see [`crate::overlay`]).
    layers: Vec<(u64, Entity<LuaView>)>,
}

enum Source {
    /// The window's `render` function.
    Window(Function),
    Component(Instance),
    /// The content of a popup, and the number that this view has among the
    /// components.
    Popup(Node, u64),
}

/// The views to re-render when an element's handler ran.
#[derive(Clone, Debug)]
pub(crate) struct Owners {
    /// The view that draws the element.
    view: WeakEntity<LuaView>,
    /// See [`ElementDesc::creator`].
    creator: Option<WeakEntity<LuaView>>,
    /// What a menu that the handler opens belongs to.
    anchor: Option<Weak<Anchor>>,
}

impl Owners {
    /// For what isn't a handler of an element.
    pub(crate) fn of(view: WeakEntity<LuaView>) -> Self {
        Self {
            view,
            creator: None,
            anchor: None,
        }
    }

    pub(crate) fn invalidate(&self, cx: &mut App) {
        for view in [Some(&self.view), self.creator.as_ref()]
            .into_iter()
            .flatten()
        {
            // Fails only if the view is gone; nothing to redraw then.
            let _ = view.update(cx, |view, cx| view.invalidate(cx));
        }
    }
}

/// What outlives a render: the state of the elements in the last frame.
#[derive(Default)]
struct Kept {
    /// Focus handles of the focusable elements. Reusing them keeps focus on
    /// "the same" element across renders; dropping the handle of an element
    /// that is gone makes gpui blur it.
    focus: ById<FocusHandle>,
    /// The elements with an `on_focus` or `on_blur` handler.
    watches: ById<Entity<FocusWatch>>,
    inputs: ById<Entity<InputState>>,
    lists: ById<UniformListScrollHandle>,
    /// The elements with an `on_mouse_drag` handler.
    drags: ById<Dragging>,
    sweeps: ById<Entity<Sweep>>,
    hosts: ById<Entity<HostView>>,
    /// The scroll handles of `div`s with `overflow_*_scroll`.
    scrolls: ById<ScrollHandle>,
    components: ById<Entity<LuaView>>,
    /// The elements that popups and menus belong to.
    anchors: ById<Rc<Anchor>>,
    /// The last [`Floating::reveal`](crate::popup::Floating) of an element.
    revealed: ById<usize>,
    /// What `render_item` returned, until the view renders again.
    rows: ById<Option<Node>>,
    /// The image failures `on_error` has been called for.
    image_errors: ById<()>,
    /// The pictures built.
    images: Vec<Rc<Drawn>>,
    /// The component ids used in this frame, with the `auto_id` of the builder
    /// that used them, to find duplicate keys.
    placed: HashMap<ElementId, SharedString>,
    /// Misplaced components already reported since the last Lua render.
    reported: HashSet<ElementId>,
    /// Between `begin_frame` and `end_frame`.
    in_frame: bool,
}

impl Kept {
    /// `false` if the frame has begun already: gpui builds the first row of a
    /// list twice per frame, and so the components in it.
    fn begin_frame(&mut self) -> bool {
        if std::mem::replace(&mut self.in_frame, true) {
            return false;
        }
        self.focus.begin_frame();
        self.watches.begin_frame();
        self.inputs.begin_frame();
        self.lists.begin_frame();
        self.drags.begin_frame();
        self.sweeps.begin_frame();
        self.hosts.begin_frame();
        self.scrolls.begin_frame();
        self.components.begin_frame();
        self.anchors.begin_frame();
        self.revealed.begin_frame();
        self.rows.begin_frame();
        self.image_errors.begin_frame();
        self.images.clear();
        self.placed.clear();
        true
    }

    fn end_frame(&mut self) {
        self.in_frame = false;
        self.focus.old.clear();
        self.watches.old.clear();
        self.inputs.old.clear();
        self.lists.old.clear();
        self.drags.old.clear();
        self.sweeps.old.clear();
        self.hosts.old.clear();
        self.scrolls.old.clear();
        self.components.old.clear();
        self.anchors.old.clear();
        self.revealed.old.clear();
        self.rows.old.clear();
        self.image_errors.old.clear();
    }
}

/// Element state by element id. A frame claims what it uses from the previous
/// frame's state; the rest is dropped when the frame has been drawn, not when
/// `render` returns, because list rows are built during layout.
struct ById<T> {
    now: HashMap<ElementId, T>,
    old: HashMap<ElementId, T>,
}

impl<T> Default for ById<T> {
    fn default() -> Self {
        Self {
            now: HashMap::new(),
            old: HashMap::new(),
        }
    }
}

impl<T: Clone> ById<T> {
    fn begin_frame(&mut self) {
        self.old = std::mem::take(&mut self.now);
    }

    /// The state of `id`, if there is one.
    fn reclaim(&mut self, id: &ElementId) -> Option<T> {
        if let Some(state) = self.now.get(id) {
            return Some(state.clone());
        }
        let state = self.old.remove(id)?;
        self.now.insert(id.clone(), state.clone());
        Some(state)
    }

    fn claim(&mut self, id: &ElementId, create: impl FnOnce() -> T) -> T {
        self.reclaim(id).unwrap_or_else(|| {
            let state = create();
            self.now.insert(id.clone(), state.clone());
            state
        })
    }
}

impl LuaView {
    pub(crate) fn window(
        rt: Runtime,
        win: WindowId,
        render: Function,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(rt, Some(win), Source::Window(render), 0, cx)
    }

    pub(crate) fn component(
        rt: Runtime,
        win: Option<WindowId>,
        depth: usize,
        instance: Instance,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(rt, win, Source::Component(instance), depth, cx)
    }

    pub(crate) fn popup(
        rt: Runtime,
        win: Option<WindowId>,
        depth: usize,
        id: u64,
        content: Node,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(rt, win, Source::Popup(content, id), depth, cx)
    }

    fn new(
        rt: Runtime,
        win: Option<WindowId>,
        source: Source,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        // However it goes: its parent left it out, or the window was closed.
        cx.on_release(|this, cx| {
            store::forget(&this.rt.lua, this.id());
            match (&mut this.source, this.win) {
                (Source::Component(instance), _) => instance.unmount(&this.rt),
                (Source::Popup(_, id), _) => {
                    this.rt.shared.borrow_mut().components.remove(id);
                }
                (Source::Window(_), Some(win)) => {
                    overlay::window_closed(&this.rt, win);
                    crate::window::closed(&this.rt, win, cx);
                }
                (Source::Window(_), None) => return,
            }
            let rt = this.rt.clone();
            cx.defer(move |cx| rt.flush(cx));
        })
        .detach();
        // gpui notifies views too: scrolling, `hover` styles.
        cx.observe_self(|this, _| {
            if !std::mem::take(&mut this.redraws) {
                this.output = None;
            }
        })
        .detach();
        Self {
            rt,
            win,
            source,
            depth,
            output: None,
            kept: Kept::default(),
            ancestors: Rc::default(),
            drawn: false,
            stale: false,
            boxed: false,
            redraws: false,
            layers: Vec::new(),
        }
    }

    /// The number stores know this view by.
    fn id(&self) -> ViewId {
        match &self.source {
            Source::Window(_) => -(self.win.unwrap_or_default() as ViewId),
            Source::Component(instance) => instance.id() as ViewId,
            Source::Popup(_, id) => *id as ViewId,
        }
    }

    /// Makes the next frame call Lua's `render`, and requests that frame.
    pub(crate) fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.output = None;
        cx.notify();
    }

    /// Requests a frame that draws this view again, but from what Lua's `render`
    /// returned before.
    pub(crate) fn redraw(&mut self, cx: &mut Context<Self>) {
        self.redraws = true;
        cx.notify();
    }

    /// Whether gpui must not reuse the last frame of this view, although nothing
    /// notified it.
    pub(crate) fn is_stale(&self) -> bool {
        self.drawn && self.stale
    }

    /// The pictures this view was last built with.
    pub(crate) fn images(&self) -> &[Rc<Drawn>] {
        &self.kept.images
    }

    /// The `render` function, unless this is a component.
    pub(crate) fn window_render(&self) -> Option<&Function> {
        match &self.source {
            Source::Window(render) => Some(render),
            Source::Component(_) | Source::Popup(..) => None,
        }
    }

    pub(crate) fn set_window_render(&mut self, render: Function) {
        self.source = Source::Window(render);
    }

    /// The input with this `opts.id` in the last frame.
    pub(crate) fn input(&self, id: &str) -> Option<Entity<InputState>> {
        self.kept.inputs.now.get(&named_id(id)).cloned()
    }

    /// The list or scrolling `div` with this `opts.id` in the last frame.
    pub(crate) fn scrollable(&self, id: &str) -> Option<Scrollable> {
        let id = named_id(id);
        let list = self.kept.lists.now.get(&id).cloned();
        let area = || self.kept.scrolls.now.get(&id).cloned();
        list.map(Scrollable::List)
            .or_else(|| area().map(Scrollable::Area))
    }

    /// The focusable element with this `opts.id` in the last frame.
    pub(crate) fn focusable(&self, id: &str) -> Option<FocusHandle> {
        self.kept.focus.now.get(&named_id(id)).cloned()
    }

    /// Looks something up in this view, then in the components in it. Also
    /// returns the component that has it, if it isn't this view.
    fn find<T>(
        &self,
        get: &dyn Fn(&Self) -> Option<T>,
        cx: &App,
    ) -> Option<(T, Option<Entity<Self>>)> {
        if let Some(found) = get(self) {
            return Some((found, None));
        }
        let layers = self.layers.iter().map(|(_, layer)| layer);
        let mut inner = self.kept.components.now.values().chain(layers);
        inner.find_map(|component| {
            let (found, owner) = component.read(cx).find(get, cx)?;
            Some((found, Some(owner.unwrap_or_else(|| component.clone()))))
        })
    }

    pub(crate) fn has_layers(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Makes the views of the window's layers match `contents`, and returns them.
    /// While a frame is being drawn: they are drawn next.
    pub(crate) fn sync_layers(
        &mut self,
        contents: Vec<(u64, LayerContent)>,
        cx: &mut App,
    ) -> Vec<Entity<LuaView>> {
        let mut old = std::mem::take(&mut self.layers);
        self.layers = (contents.into_iter())
            .map(|(token, content)| {
                let known = old.iter().position(|(t, _)| *t == token);
                let view = match known {
                    Some(i) => old.swap_remove(i).1,
                    None => overlay::create_view(&self.rt, self.win, &content, cx),
                };
                if let LayerContent::Node(node, _) = content {
                    view.update(cx, |view, _| view.set_content(node));
                }
                (token, view)
            })
            .collect();
        self.layers.iter().map(|(_, view)| view.clone()).collect()
    }

    /// Takes the popup content of the latest render around it.
    fn set_content(&mut self, new: Node) {
        if let Source::Popup(content, _) = &mut self.source
            && *content != new
        {
            *content = new;
            self.output = None;
        }
    }

    /// Finds an element's state for `gpui.api`, and re-renders the view that
    /// has it. Without a result, re-renders this view: that may add it.
    pub(crate) fn reach<T>(
        &mut self,
        get: impl Fn(&Self) -> Option<T>,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        match self.find(&get, cx) {
            Some((found, Some(owner))) => {
                owner.update(cx, |owner, cx| owner.invalidate(cx));
                Some(found)
            }
            found => {
                self.invalidate(cx);
                found.map(|(found, _)| found)
            }
        }
    }

    /// Takes the props of the parent's latest render; the parent is being
    /// drawn, and draws this view next.
    fn set_props(&mut self, props: &Table) {
        if let Source::Component(instance) = &mut self.source
            && instance.set_props(props)
        {
            self.output = None;
            self.stale = true;
        }
    }

    fn call_render(&mut self, cx: &mut Context<Self>) -> Result<Option<Node>, SharedString> {
        self.kept.rows = ById::default();
        self.kept.reported.clear();
        if let Source::Popup(content, _) = &self.source {
            return Ok(Some(content.clone()));
        }
        let id = self.id();
        store::forget(&self.rt.lua, id);
        let (rt, win) = (&self.rt, self.win);
        let source = &mut self.source;
        let result = rt
            .rendering(cx.weak_entity(), id, || match source {
                Source::Window(render) => render.call::<Value>(win),
                Source::Component(instance) => instance.render(&rt.lua, win),
                Source::Popup(..) => Ok(Value::Nil), // returned above
            })
            .and_then(|v| to_node(v).map_err(|m| rt_err(format!("render returned {m}"))));
        result.map_err(|e| {
            let what = match &self.source {
                Source::Window(_) => format!("window {}", win.unwrap_or_default()),
                Source::Component(instance) => format!("component {}", instance.label()),
                Source::Popup(..) => "popup".into(),
            };
            report_error(&format!("render of {what}"), &e);
            e.to_string().into()
        })
    }

    /// Runs once the frame has been drawn, so every element, list rows and
    /// components included, has been built.
    fn after_draw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.kept.end_frame();
        match (&mut self.source, self.win) {
            (Source::Component(instance), _) => {
                instance.mount(&self.rt);
            }
            (Source::Popup(..), _) => {}
            // Every frame draws the window's view, so it can speak for all.
            (Source::Window(_), Some(win)) => {
                self.apply_pending_focus(win, window, cx);
                image::end_frame(&self.rt.shared, window, cx);
                input::report_unapplied(&self.rt.shared, win);
                list::report_unapplied(&self.rt.shared, win);
            }
            (Source::Window(_), None) => {}
        }
        // What went away with the last frame may have closed something, too.
        self.flush_later(cx);
    }

    /// Builds the rows (zero-based) gpui asks for while it lays out a list.
    pub(crate) fn build_rows(
        &mut self,
        rows: &Rows,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = cx.weak_entity();
        let id = self.id();
        let palette = self.rt.palette();
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            // Unlike a running number, stable while scrolling.
            let auto_id = SharedString::from(format!("{}:{ix}", rows.id));
            let row_id = ElementId::from(auto_id.clone());
            let result = match self.kept.rows.reclaim(&row_id) {
                Some(node) => Ok(node),
                None => {
                    let creator = rows.creator.clone().unwrap_or_else(|| view.clone());
                    self.rt
                        // Not the creator: this view keeps the rows.
                        .rendering(creator, id, || rows.render_item.call::<Value>(ix + 1))
                        .and_then(|v| {
                            to_node(v).map_err(|m| rt_err(format!("render_item returned {m}")))
                        })
                        .inspect(|node| {
                            self.kept.rows.now.insert(row_id, node.clone());
                        })
                }
            };
            let content = match result {
                Ok(node) => node.map(|node| {
                    let mut builder = Builder {
                        rt: self.rt.clone(),
                        view: view.clone(),
                        win: self.win,
                        depth: self.depth,
                        auto_id,
                        next_id: 0,
                        components: HashMap::new(),
                        image_errors: HashMap::new(),
                        placed: HashSet::new(),
                        outer: self.ancestors.clone(),
                        scrolls: Vec::new(),
                        probe: None,
                        place: None,
                        anchors: Vec::new(),
                        dialogs: 0,
                        kept: &mut self.kept,
                        palette: palette.clone(),
                        window: &mut *window,
                        cx,
                    };
                    builder.build_node(&node)
                }),
                Err(e) => Some(rows.error(ix, &e, &palette)),
            };
            out.push(rows.wrap(ix, content, &palette));
        }
        self.flush_later(cx);
        out
    }

    /// Runs what Lua queued during a render, once gpui is done updating this
    /// view.
    fn flush_later(&self, cx: &mut Context<Self>) {
        if self.rt.has_pending() {
            let rt = self.rt.clone();
            App::defer(cx, move |cx| rt.flush(cx));
        }
    }

    /// Carries out `gpui.api.focus` for this window, `win`: at once if the
    /// latest frame had the element, otherwise after the next one.
    pub(crate) fn focus(
        &mut self,
        win: WindowId,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut applied = None;
        match &target {
            None => window.blur(cx),
            Some(id) => match self.find(&|v| v.focusable(id), cx) {
                Some((handle, _)) => {
                    window.focus(&handle, cx);
                    applied = Some(handle);
                }
                // The next render may add it.
                None => self.invalidate(cx),
            },
        }
        let pending = &mut self.rt.shared.borrow_mut().pending_focus;
        if target.is_none() {
            pending.remove(&win);
        } else {
            pending.insert(win, PendingFocus { target, applied });
        }
    }

    /// Finishes a pending `gpui.api.focus` for this window, now that the
    /// elements it may name have been built.
    fn apply_pending_focus(&self, win: WindowId, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.rt.shared.borrow_mut().pending_focus.remove(&win);
        let Some(PendingFocus { target, applied }) = pending else {
            return;
        };
        let Some(id) = target else {
            return window.blur(cx);
        };
        // The focus may have moved on since it was applied.
        if applied.is_some() && window.focused(cx).is_some_and(|f| Some(f) != applied) {
            return;
        }
        match self.find(&|v| v.focusable(&id), cx) {
            Some((handle, _)) if applied.as_ref() == Some(&handle) => {}
            Some((handle, _)) => window.focus(&handle, cx),
            None => {
                let msg = format!("window {win} has no focusable element '{id}'");
                report_error("gpui.api.focus", &rt_err(msg));
            }
        }
    }
}

impl Render for LuaView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.drawn, self.stale) = (true, false);
        #[cfg(test)]
        if let Source::Component(instance) = &self.source {
            DRAWN.with(|d| d.borrow_mut().push(instance.label()));
        }
        let output = match self.output.take() {
            Some(output) => output,
            None => self.call_render(cx),
        };
        self.output = Some(output.clone());
        let is_window = matches!(self.source, Source::Window(_));
        if let (true, Some(win)) = (is_window, self.win) {
            self.rt.shared.borrow_mut().begin_render(win);
        }
        let layers = self.win.filter(|_| is_window);
        let layers = layers.filter(|win| self.rt.shared.borrow().overlays.any(*win));
        if layers.is_some() && output.is_err() {
            // The app's elements stay as they were, but a layer may wait for the
            // focus.
            cx.defer_in(window, Self::after_draw);
        }
        let palette = self.rt.palette();
        let element = match output {
            Ok(node) => {
                if self.kept.begin_frame() {
                    cx.defer_in(window, Self::after_draw);
                }
                let mut builder = Builder {
                    rt: self.rt.clone(),
                    view: cx.weak_entity(),
                    win: self.win,
                    depth: self.depth,
                    auto_id: "lua".into(),
                    next_id: 0,
                    components: HashMap::new(),
                    image_errors: HashMap::new(),
                    placed: HashSet::new(),
                    outer: self.ancestors.clone(),
                    scrolls: Vec::new(),
                    probe: None,
                    place: None,
                    anchors: Vec::new(),
                    dialogs: 0,
                    kept: &mut self.kept,
                    palette: palette.clone(),
                    window,
                    cx,
                };
                match node {
                    Some(node) => builder.build_node(&node),
                    None => div().into_any_element(),
                }
            }
            Err(e) if is_window => error_element(e, &palette)
                .size_full()
                .p_4()
                .into_any_element(),
            Err(e) => error_element(e, &palette).p_2().into_any_element(),
        };
        self.flush_later(cx);
        if is_window {
            let element = crate::reload::with_error(&self.rt.lua, element, &palette);
            let element = match self.win {
                Some(win) => popup::Layers {
                    rt: self.rt.clone(),
                    win,
                    root: cx.entity(),
                    content: element,
                }
                .into_any_element(),
                None => element,
            };
            theme::base(element, &palette, true)
        } else if self.boxed {
            // gpui lays a cached view out as a root, which has no parent to fill.
            div().size_full().child(element).into_any_element()
        } else {
            element
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The names of the components drawn, for tests.
    static DRAWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Takes the names of the components drawn on this thread so far: every one in a
/// frame, unless gpui reused its last one.
#[cfg(test)]
pub(crate) fn take_drawn() -> Vec<String> {
    DRAWN.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

fn named_id(id: &str) -> ElementId {
    SharedString::from(id.to_string()).into()
}

struct Builder<'a> {
    rt: Runtime,
    view: WeakEntity<LuaView>,
    /// `None` in a drag preview, whose elements `gpui.api` can't refer to.
    win: Option<WindowId>,
    /// See [`LuaView::depth`].
    depth: usize,
    /// Elements that need an id but have none get this one plus a number.
    auto_id: SharedString,
    next_id: u64,
    /// How many components without a key were built, by definition.
    components: HashMap<u64, u64>,
    /// How many failed images without an id were built, by load.
    image_errors: HashMap<u64, u64>,
    /// The components built.
    placed: HashSet<ElementId>,
    /// The scrolling `div`s around the element being built: from the parent
    /// views, and from this one.
    outer: Rc<RefCell<ScrollSteps>>,
    scrolls: ScrollSteps,
    /// What [`Self::scroll_probe`] made for the element about to be finished.
    probe: Option<Rc<Cell<Bounds<Pixels>>>>,
    /// Of the element about to be finished, if a handler of it gets a position.
    place: Option<Place>,
    /// Those of the element being built and the ones around it, that have one.
    anchors: Vec<Rc<Anchor>>,
    /// How many dialogs without an id were built.
    dialogs: u64,
    kept: &'a mut Kept,
    palette: Rc<Palette>,
    window: &'a mut Window,
    cx: &'a mut App,
}

impl Builder<'_> {
    fn build_node(&mut self, node: &Node) -> AnyElement {
        match node {
            Node::Text(s) => s.clone().into_any_element(),
            Node::Element(desc) => self.build(desc),
        }
    }

    fn build(&mut self, desc: &ElementDesc) -> AnyElement {
        let Some(floating) = &desc.floating else {
            return self.build_content(desc, None);
        };
        let id = if desc.id.is_none() && floating.is_modal() {
            // So that it doesn't change the positional ids of others: dialogs come
            // and go.
            self.dialogs += 1;
            ElementId::NamedInteger(format!("{}/dialog", self.auto_id).into(), self.dialogs)
        } else {
            self.element_id(desc)
        };
        // Tooltips and drag previews have no window that anything could open in.
        let Some(win) = self.win.filter(|_| floating.needs_anchor()) else {
            return self.build_content(desc, Some(id));
        };
        let new = || Anchor::new(&self.rt, win);
        let anchor = self.kept.anchors.claim(&id, new);
        if desc.focusable {
            *anchor.focus.borrow_mut() = Some(self.focus_handle(desc, &id));
        }
        self.anchors.push(anchor.clone());
        let owners = self.owners(desc);
        *anchor.owners.borrow_mut() = Some(owners.clone());
        match &floating.popup {
            Some(_) if self.depth >= MAX_DEPTH => {
                if self.kept.reported.insert(id.clone()) {
                    let message = format!("more than {MAX_DEPTH} nested components");
                    report_error("popup", &rt_err(message));
                }
            }
            Some(popup) => {
                let depth = self.depth + 1;
                overlay::present(
                    &self.rt,
                    &anchor,
                    popup,
                    owners,
                    depth,
                    self.window,
                    self.cx,
                );
            }
            None => {
                if let Some(token) = anchor.popup.take() {
                    overlay::close_layer(&self.rt, win, token, self.cx);
                }
            }
        }
        let element = self.build_content(desc, Some(id));
        self.anchors.pop();
        element
    }

    /// Whether an element should scroll to what its widget says: when that
    /// changes, or at first.
    fn reveal(&mut self, desc: &ElementDesc, id: &ElementId) -> Option<usize> {
        let index = desc.floating.as_ref()?.reveal?;
        let old = self.kept.revealed.reclaim(id);
        self.kept.revealed.now.insert(id.clone(), index);
        (old != Some(index)).then_some(index)
    }

    /// `id`: what [`Self::element_id`] returned, if that was called already.
    fn build_content(&mut self, desc: &ElementDesc, id: Option<ElementId>) -> AnyElement {
        match &desc.content {
            Content::None => {
                // Scrolling needs the id and the handle before the children.
                let mut id = id;
                let scroll = desc.style.scrolls().then(|| {
                    let id = id.take().unwrap_or_else(|| self.element_id(desc));
                    let handle = self.kept.scrolls.claim(&id, ScrollHandle::new);
                    if let Some(index) = self.reveal(desc, &id) {
                        handle.scroll_to_item(index);
                    }
                    if desc.floating.as_ref().is_some_and(|f| f.stick_to_end) {
                        list::stick_to_end(&handle);
                    }
                    if let Some(key) = self.win.zip(desc.id.clone()) {
                        let handle = Scrollable::Area(handle.clone());
                        list::apply_scroll(&self.rt.shared, &key, &handle);
                    }
                    (id, handle)
                });
                let mut el = div();
                if let Some((_, handle)) = &scroll {
                    self.scrolls.push(handle.clone());
                }
                for child in &desc.children {
                    el = el.child(self.build_node(child));
                }
                if scroll.is_some() {
                    self.scrolls.pop();
                }
                el = el.children(self.scroll_probe(desc));
                match scroll {
                    Some((id, handle)) => {
                        let el = self.decorate(el, desc);
                        self.finish_stateful(el, desc, id, Some(&handle))
                    }
                    None => self.finish(el, desc, id),
                }
            }
            Content::Text {
                text,
                highlights,
                themed,
            } => {
                let el = if highlights.is_empty() {
                    div().child(text.clone())
                } else {
                    let highlights = theme::highlights(highlights, themed, &self.palette);
                    div().child(StyledText::new(text.clone()).with_highlights(highlights))
                };
                self.finish(el, desc, id)
            }
            Content::Img(opts) => {
                let el = self.image(opts, desc);
                self.finish(el, desc, id)
            }
            Content::Svg { path, data } => {
                // Read through the image cache, so a changed file is seen.
                let file = match data {
                    Some(_) => None,
                    None => self.rt.shared.borrow_mut().images.svg(path),
                };
                let el = match (data, file) {
                    (Some(data), _) => svg().data(data),
                    (None, Some(file)) => svg().data(&file),
                    (None, None) => svg().external_path(path.to_string_lossy().into_owned()),
                };
                self.finish(el, desc, id)
            }
            Content::Input(opts) => {
                let id = id.unwrap_or_else(|| self.element_id(desc));
                let focus = self.focus_handle(desc, &id);
                let owners = self.owners(desc);
                let state = self.kept.inputs.claim(&id, || {
                    let name = self.win.zip(desc.id.clone());
                    let input =
                        input::create(&self.rt, owners.clone(), name, focus.clone(), self.cx);
                    // For the cached components around it. This needs no Lua.
                    let view = self.view.clone();
                    let redraw = move |_, cx: &mut App| {
                        // Fails only if the view is gone.
                        let _ = view.update(cx, |view, cx| view.redraw(cx));
                    };
                    self.cx.observe(&input, redraw).detach();
                    input
                });
                state.update(self.cx, |state, cx| {
                    state.configure(opts, focus, owners, cx)
                });
                let el = input::container(opts, &state)
                    .child(TextElement(state.clone()))
                    .children(self.scroll_probe(desc));
                let el = input::interactive(self.decorate(el, desc), &state);
                self.finish_stateful(el, desc, id, None)
            }
            Content::List(opts) => {
                let id = id.unwrap_or_else(|| self.element_id(desc));
                let handle = self.kept.lists.claim(&id, UniformListScrollHandle::new);
                if let Some(index) = self.reveal(desc, &id) {
                    handle.scroll_to_item(index, ScrollStrategy::Nearest);
                }
                if let Some(key) = self.win.zip(desc.id.clone()) {
                    let handle = Scrollable::List(handle.clone());
                    list::apply_scroll(&self.rt.shared, &key, &handle);
                }
                let el = list::element(
                    id.clone(),
                    opts,
                    desc.creator.clone(),
                    &handle,
                    self.view.clone(),
                );
                let el = self.decorate(el, desc);
                self.finish_stateful(el, desc, id, None)
            }
            Content::Sweep(color) => {
                let id = self.element_id(desc);
                let sweep = self
                    .kept
                    .sweeps
                    .claim(&id, || self.cx.new(|_| Sweep::default()));
                let color = color.resolve(&self.palette);
                sweep.update(self.cx, |sweep, _| sweep.color = color);
                sweep.into_any_element()
            }
            Content::Host(content) => {
                let id = id.unwrap_or_else(|| self.element_id(desc));
                let name = desc.kind.name();
                let corners = desc.style.corners(&self.palette, self.window.rem_size());
                let view = self.kept.hosts.claim(&id, || {
                    let view = HostView::new(&self.rt, name, content.clone());
                    self.cx.new(|_| view)
                });
                view.update(self.cx, |view, _| view.configure(name, content, corners));
                let el = div().child(view).children(self.scroll_probe(desc));
                let el = self.decorate(el, desc);
                self.finish_stateful(el, desc, id, None)
            }
            Content::Component(component) => self.component(component, desc.id.as_deref()),
            Content::Float(node) => Float {
                content: Some(self.build_node(node)),
            }
            .into_any_element(),
        }
    }

    fn image(&mut self, opts: &ImgOpts, desc: &ElementDesc) -> Img {
        let (shared, drawn) = (self.rt.shared.clone(), Drawn::new(opts.source.clone()));
        self.kept.images.push(drawn.clone());
        let mut el =
            img(move |window: &mut Window, cx: &mut App| image::load(&shared, &drawn, window, cx))
                .grayscale(opts.grayscale);
        if let Some(fit) = opts.object_fit {
            el = el.object_fit(fit.to_gpui());
        }
        // gpui calls these closures at most once per frame, and they can't
        // reach this builder. So build what the frame is going to need. A load
        // never ends during a frame, so the status still holds then.
        let status = self.rt.shared.borrow().images.status(&opts.source);
        match status {
            Status::Ready => el,
            Status::Loading => match &opts.loading {
                Some(node) => el.with_loading(once(self.build_node(node))),
                None => el,
            },
            Status::Failed(load, message) => {
                self.image_failed(opts, desc, load, message);
                match &opts.fallback {
                    Some(node) => el.with_fallback(once(self.build_node(node))),
                    None => el,
                }
            }
        }
    }

    /// Calls `on_error`, once per element and failed load. An image that
    /// neither has that nor a `fallback` reports the error to stderr.
    fn image_failed(&mut self, opts: &ImgOpts, desc: &ElementDesc, load: u64, message: String) {
        let Some(on_error) = &opts.on_error else {
            if opts.fallback.is_none() && self.rt.shared.borrow_mut().images.report(&opts.source) {
                let src = opts.src.to_string_lossy();
                report_error(&format!("img '{src}'"), &rt_err(message));
            }
            return;
        };
        // Without an id, count the elements that failed with this load: unlike
        // a positional id, that is the same after `on_error` changed the tree.
        let name = match &desc.id {
            Some(id) => format!("id:{id}"),
            None => {
                let n = self.image_errors.entry(load).or_default();
                *n += 1;
                format!("{}:{n}", self.auto_id)
            }
        };
        let key = ElementId::NamedInteger(name.into(), load);
        let mut new = false;
        self.kept.image_errors.claim(&key, || new = true);
        if !new {
            return;
        }
        let (rt, owners, f) = (self.rt.clone(), self.owners(desc), on_error.clone());
        let src = opts.src.clone();
        self.cx.defer(move |cx| {
            let ev = events::image_error(&rt.lua, src, &message);
            handle_event(&rt, &owners, &f, "on_error", ev, cx);
        });
    }

    /// The view of a component: the one it had in the previous frame, found
    /// by its definition and its key, or without one by its position among
    /// the components of that definition.
    fn component(&mut self, desc: &ComponentDesc, key: Option<&str>) -> AnyElement {
        let def = desc.def.id;
        let id: ElementId = match key {
            Some(key) => SharedString::from(format!("component:{def}:{key}")).into(),
            None => {
                let n = self.components.entry(def).or_default();
                *n += 1;
                ElementId::NamedInteger(format!("{}/component:{def}", self.auto_id).into(), *n)
            }
        };
        // The same row may be built twice in a frame, but not two rows, or two
        // places in one tree, with the same key.
        let elsewhere = self.kept.placed.insert(id.clone(), self.auto_id.clone());
        let duplicate = !self.placed.insert(id.clone())
            || elsewhere.is_some_and(|auto_id| auto_id != self.auto_id);
        let problem = if duplicate {
            Some(format!("duplicate key '{}'", key.unwrap_or_default()))
        } else if self.depth >= MAX_DEPTH {
            Some(format!("more than {MAX_DEPTH} nested components"))
        } else {
            None
        };
        if let Some(problem) = problem {
            let label = desc.def.label();
            if self.kept.reported.insert(id) {
                report_error(&format!("component {label}"), &rt_err(problem.clone()));
            }
            let message = format!("component {label}: {problem}");
            return error_element(message.into(), &self.palette)
                .p_2()
                .into_any_element();
        }
        let view = self.kept.components.claim(&id, || {
            component::create(&self.rt, self.win, self.depth + 1, desc, self.cx)
        });
        // The focus of an element in the component may scroll these.
        // A cached one that isn't drawn now has old paths inside it. That is fine:
        // moving the focus draws everything before the scrolling.
        let path: ScrollSteps = (self.outer.borrow().iter())
            .chain(&self.scrolls)
            .cloned()
            .collect();
        let stale = view.update(self.cx, |view, _| {
            *view.ancestors.borrow_mut() = path;
            view.boxed = desc.cached.is_some();
            view.set_props(&desc.props);
            view.is_stale()
        });
        match desc.cached {
            Some(size) => cached::element(view, size, stale),
            None => view.into_any_element(),
        }
    }

    fn owners(&self, desc: &ElementDesc) -> Owners {
        Owners {
            view: self.view.clone(),
            creator: desc.creator.clone(),
            anchor: (desc.floating.as_ref())
                .and_then(|_| self.anchors.last())
                .map(Rc::downgrade),
        }
    }

    /// The focus handle of the focusable element `id`: the one it had in the
    /// previous render, if any.
    fn focus_handle(&mut self, desc: &ElementDesc, id: &ElementId) -> FocusHandle {
        let handle = self.kept.focus.claim(id, || self.cx.focus_handle());
        handle.tab_index(desc.tab_index).tab_stop(desc.tab_stop)
    }

    /// Calls the element's `on_focus` and `on_blur` handlers, if it has any.
    fn watch_focus(&mut self, desc: &ElementDesc, id: &ElementId, handle: &FocusHandle) {
        let handler = |kind| {
            let found = desc.handlers.iter().find(|(k, _)| *k == kind);
            found.map(|(_, f)| f.clone())
        };
        let handlers = FocusHandlers {
            scrolls: ScrollPath {
                outer: self.outer.clone(),
                own: self.scrolls.clone(),
                bounds: self.probe.take().unwrap_or_default(),
            },
            owners: self.owners(desc),
            on_focus: handler(Handler::Focus),
            on_blur: handler(Handler::Blur),
            input: self.kept.inputs.now.get(id).cloned(),
        };
        if handlers.on_focus.is_none() && handlers.on_blur.is_none() && handlers.scrolls.is_empty()
        {
            return;
        }
        let watch = self.kept.watches.claim(id, || {
            FocusWatch::create(&self.rt, handle, self.window, self.cx)
        });
        watch.update(self.cx, |watch, _| watch.configure(handlers));
    }

    /// For a focusable element inside a scrolling `div`: an element that
    /// records where it is drawn (see [`ScrollPath`]), for `watch_focus`, which
    /// scrolls on focus.
    fn scroll_probe(&mut self, desc: &ElementDesc) -> Option<impl IntoElement + use<>> {
        if !desc.focusable || (self.scrolls.is_empty() && self.outer.borrow().is_empty()) {
            return None;
        }
        let bounds = Rc::<Cell<Bounds<Pixels>>>::default();
        self.probe = Some(bounds.clone());
        Some(focus::probe(&bounds))
    }

    /// `opts.id`, or a positional id. Call it once per element.
    fn element_id(&mut self, desc: &ElementDesc) -> ElementId {
        match &desc.id {
            Some(id) => named_id(id),
            None => {
                self.next_id += 1;
                ElementId::NamedInteger(self.auto_id.clone(), self.next_id)
            }
        }
    }

    /// Applies the description's style, nested styles and event handlers to a
    /// gpui element. Elements that need state (click, hover or drag handlers,
    /// focus, an `active` style, scrolling) get an id.
    fn finish<E>(&mut self, el: E, desc: &ElementDesc, id: Option<ElementId>) -> AnyElement
    where
        E: Styled + InteractiveElement + IntoElement + 'static,
        Stateful<E>: StatefulInteractiveElement + IntoElement,
    {
        let el = self.decorate(el, desc);
        let stateful = |(kind, _): &(Handler, _)| {
            matches!(kind, Handler::Hover | Handler::Drag | Handler::MouseDrag)
        };
        let needs_id = desc.on_click.is_some()
            || desc.focusable
            || desc.tooltip.is_some()
            || desc.floating.is_some()
            || desc.handlers.iter().any(stateful)
            || desc.style.needs_id()
            // gpui times the delay before it shows `loading` by id.
            || matches!(&desc.content, Content::Img(opts) if opts.loading.is_some());
        if !needs_id {
            let content = el.into_any_element();
            return match self.place.take() {
                Some(place) => Surround::new(content, Some(place)).into_any_element(),
                None => content,
            };
        }
        let id = id.unwrap_or_else(|| self.element_id(desc));
        self.finish_stateful(el, desc, id, None)
    }

    /// The part of [`Self::finish`] that works without an id.
    fn decorate<E: Styled + InteractiveElement>(&mut self, el: E, desc: &ElementDesc) -> E {
        let has_position = |(kind, _): &(Handler, _)| {
            !matches!(
                kind,
                // It knows them itself.
                Handler::MouseDrag
                    | Handler::KeyDown
                    | Handler::KeyUp
                    | Handler::Focus
                    | Handler::Blur
            )
        };
        self.place = (desc.on_click.is_some() || desc.handlers.iter().any(has_position))
            .then(Place::default);
        let mut el = desc.style.apply(el, &self.palette);
        #[cfg(test)]
        if let Some(id) = &desc.id {
            let id = id.clone();
            el = el.debug_selector(|| id); // for `debug_bounds`
        }
        if desc.style.has(State::Hover) {
            el = el.hover(|s| desc.style.refined(State::Hover, s, &self.palette));
        }
        if let Some(context) = &desc.key_context {
            el = el.key_context(context.clone());
        }
        for (kind, f) in &desc.handlers {
            el = match kind {
                Handler::MouseDown => el.on_any_mouse_down(self.listener(
                    desc,
                    "on_mouse_down",
                    f,
                    events::mouse_down,
                )),
                Handler::MouseUp => {
                    // gpui 0.3 has no fluent `on_any_mouse_up`.
                    el.interactivity().on_any_mouse_up(self.listener(
                        desc,
                        "on_mouse_up",
                        f,
                        events::mouse_up,
                    ));
                    el
                }
                Handler::MouseMove => {
                    el.on_mouse_move(self.listener(desc, "on_mouse_move", f, events::mouse_move))
                }
                Handler::ScrollWheel => {
                    el.on_scroll(self.listener(desc, "on_scroll_wheel", f, events::scroll))
                }
                Handler::Pinch => el.on_pinch(self.listener(desc, "on_pinch", f, events::pinch)),
                Handler::KeyDown => {
                    el.on_key_down(self.listener(desc, "on_key_down", f, events::key_down))
                }
                Handler::KeyUp => el.on_key_up(self.listener(desc, "on_key_up", f, events::key_up)),
                Handler::Drop => el.on_drop(self.drop_listener(desc, f)),
                // Stateful: these need the id, below.
                Handler::Hover
                | Handler::Drag
                | Handler::MouseDrag
                | Handler::Focus
                | Handler::Blur => el,
            };
        }
        el
    }

    /// The part of [`Self::finish`] that needs an id.
    fn finish_stateful<E>(
        &mut self,
        mut el: E,
        desc: &ElementDesc,
        id: ElementId,
        scroll: Option<&ScrollHandle>,
    ) -> AnyElement
    where
        E: Styled + InteractiveElement + IntoElement + 'static,
        Stateful<E>: StatefulInteractiveElement + IntoElement,
    {
        let (mut drag, mut ring) = (None, None);
        let ring_place = desc.floating.as_ref().map(|f| f.ring).unwrap_or_default();
        if ring_place == RingPlace::Parents
            && self.window.last_input_was_keyboard()
            && let Some(anchor) = self.anchors.last()
            && let Some(handle) = &*anchor.focus.borrow()
            && handle.is_focused(self.window)
        {
            ring = Some(Ring {
                color: self.palette.get(Builtin::Focus),
                corners: desc.style.corners(&self.palette, self.window.rem_size()),
                inside: false,
            });
        }
        if desc.focusable {
            let handle = self.focus_handle(desc, &id);
            // A change of either redraws the window.
            if desc.focus_ring
                && self.window.last_input_was_keyboard()
                && handle.is_focused(self.window)
            {
                ring = Some(Ring {
                    color: self.palette.get(Builtin::Focus),
                    corners: desc.style.corners(&self.palette, self.window.rem_size()),
                    inside: ring_place == RingPlace::Inside,
                });
            }
            self.watch_focus(desc, &id, &handle);
            el = el.track_focus(&handle);
            if desc.handlers.iter().any(|(k, _)| *k == Handler::MouseDown) {
                // What gpui's own listener does, but that one runs after Lua's,
                // which may stop the event.
                let handle = handle.clone();
                el.interactivity().on_any_mouse_down(move |_, window, cx| {
                    if !window.default_prevented() {
                        window.focus(&handle, cx);
                        window.prevent_default();
                    }
                });
            }
            if desc.style.has(State::Focus) {
                el = el.focus(|s| desc.style.refined(State::Focus, s, &self.palette));
            }
        }
        if let Some((_, f)) = desc.handlers.iter().find(|(k, _)| *k == Handler::MouseDrag) {
            drag = Some(DragHandler {
                rt: self.rt.clone(),
                owners: self.owners(desc),
                f: f.clone(),
                state: self.kept.drags.claim(&id, Dragging::default),
            });
        }
        let mut el = el.id(id);
        if let Some(tooltip) = &desc.tooltip {
            let (rt, view, node) = (self.rt.clone(), self.view.clone(), tooltip.clone());
            el = el.tooltip(move |_, cx| {
                let tooltip = Detached {
                    rt: rt.clone(),
                    view: view.clone(),
                    node: Some(node.clone()),
                    kept: Kept::default(),
                    frame: widgets::tooltip,
                };
                cx.new(|_| tooltip).into()
            });
        }
        if let Some(handle) = scroll {
            el = el.track_scroll(handle);
        }
        if desc.style.has(State::Active) {
            el = el.active(|s| desc.style.refined(State::Active, s, &self.palette));
        }
        if let Some(on_click) = &desc.on_click {
            let listener = self.listener(desc, "on_click", on_click, events::click);
            let types = desc.kind == Kind::Input;
            let rt = self.rt.clone();
            el = el.on_click(move |ev, window, cx| {
                if matches!(ev, ClickEvent::Keyboard(_)) {
                    rt.shared.borrow_mut().overlays.key_clicked();
                }
                // In an input, space and enter are not clicks.
                if !(types && matches!(ev, ClickEvent::Keyboard(_))) {
                    listener(ev, window, cx);
                }
            });
        }
        for (kind, f) in &desc.handlers {
            el = match kind {
                Handler::Hover => el.on_hover(self.listener(desc, "on_hover", f, events::hover)),
                Handler::Drag => {
                    let drag = LuaDrag {
                        rt: self.rt.clone(),
                        value: RefCell::new(Value::Nil),
                    };
                    let (owners, f) = (self.owners(desc), f.clone());
                    let place = self.place.clone().unwrap_or_default();
                    el.on_drag(drag, move |drag, _offset, window, cx| {
                        let preview = start_drag(drag, &owners, &f, place.get(), window, cx);
                        cx.new(|_| preview)
                    })
                }
                _ => el,
            };
        }
        let content = el.into_any_element();
        let floating = desc.floating.as_deref();
        let anchor = floating.filter(|f| f.needs_anchor());
        let anchor = anchor.and_then(|_| self.anchors.last().cloned());
        let place = self.place.take();
        if drag.is_none() && ring.is_none() && anchor.is_none() && place.is_none() {
            return content;
        }
        let menu = floating.and_then(|f| f.context_menu.clone());
        let menu = menu
            .zip(anchor.clone())
            .map(|(menu, anchor)| ContextMenuHandler {
                rt: self.rt.clone(),
                anchor,
                owners: self.owners(desc),
                menu,
            });
        Surround {
            content,
            drag,
            covers: floating.is_some_and(|f| f.within),
            anchor,
            place,
            menu,
            ring,
        }
        .into_any_element()
    }

    /// A gpui listener that calls the Lua handler `f` with the event as a
    /// table.
    fn listener<E: 'static>(
        &self,
        desc: &ElementDesc,
        name: &'static str,
        f: &Function,
        to_table: ToTable<E>,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let (rt, owners, f) = (self.rt.clone(), self.owners(desc), f.clone());
        let place = self.place.clone().filter(|_| !name.starts_with("on_key"));
        move |event, window, cx| {
            let mut ev = to_table(&rt.lua, event, window);
            if let Some(place) = &place {
                ev = ev.and_then(|ev| events::with_bounds(&rt.lua, ev, place.get()));
            }
            handle_event(&rt, &owners, &f, name, ev, cx);
        }
    }

    fn drop_listener(
        &self,
        desc: &ElementDesc,
        f: &Function,
    ) -> impl Fn(&LuaDrag, &mut Window, &mut App) + 'static {
        let (rt, owners, f) = (self.rt.clone(), self.owners(desc), f.clone());
        let place = self.place.clone().unwrap_or_default();
        move |drag, window, cx| {
            // A value from another runtime's Lua state means nothing here.
            if !Rc::ptr_eq(&drag.rt.shared, &rt.shared) {
                return;
            }
            let ev = events::at_mouse(&rt.lua, window).and_then(|t| {
                t.raw_set("value", drag.value.borrow().clone())?;
                events::with_bounds(&rt.lua, t, place.get())
            });
            handle_event(&rt, &owners, &f, "on_drop", ev, cx);
        }
    }
}

/// Runs a Lua event handler, re-renders the handler's window or component
/// unless the handler returned `false`, and executes whatever the handler queued.
/// Stops the gpui event if the handler called `ev:stop_propagation()`.
pub(crate) fn handle_event(
    rt: &Runtime,
    owners: &Owners,
    handler: &Function,
    name: &str,
    ev: mlua::Result<mlua::Table>,
    cx: &mut App,
) {
    call_handler(rt, owners, name, cx, || handler.call::<Value>(ev?));
}

/// The same for `f`, which calls Lua.
pub(crate) fn call_handler(
    rt: &Runtime,
    owners: &Owners,
    name: &str,
    cx: &mut App,
    f: impl FnOnce() -> mlua::Result<Value>,
) {
    let outer = {
        let mut shared = rt.shared.borrow_mut();
        shared.stopped = false;
        std::mem::replace(&mut shared.handling, owners.anchor.clone())
    };
    let result = f();
    let stopped = {
        let mut shared = rt.shared.borrow_mut();
        shared.handling = outer;
        std::mem::take(&mut shared.stopped)
    };
    if stopped {
        cx.stop_propagation();
    }
    if rt.wants_render(&|| format!("{name} handler"), result) {
        owners.invalidate(cx);
    }
    rt.flush(cx);
}

/// What gpui carries during a drag started by `on_drag`.
struct LuaDrag {
    rt: Runtime,
    /// The handler's first return value, set when the drag starts.
    value: RefCell<Value>,
}

/// An element that gpui draws over the window, not in its tree: what is under
/// the mouse during a drag, and tooltips.
struct Detached {
    rt: Runtime,
    view: WeakEntity<LuaView>,
    node: Option<Node>,
    kept: Kept,
    /// Puts the built element in what is drawn around it.
    frame: fn(AnyElement, &Palette) -> AnyElement,
}

impl Render for Detached {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(node) = &self.node else {
            return Empty.into_any_element();
        };
        if self.kept.begin_frame() {
            cx.defer_in(window, |this, _, _| this.kept.end_frame());
        }
        let palette = self.rt.palette();
        let preview = Builder {
            rt: self.rt.clone(),
            view: self.view.clone(),
            win: None,
            depth: 0,
            auto_id: "lua".into(),
            next_id: 0,
            components: HashMap::new(),
            image_errors: HashMap::new(),
            placed: HashSet::new(),
            outer: Rc::default(),
            scrolls: Vec::new(),
            probe: None,
            place: None,
            anchors: Vec::new(),
            dialogs: 0,
            kept: &mut self.kept,
            palette: palette.clone(),
            window,
            cx,
        }
        .build_node(node);
        // It is drawn outside of the window's element.
        theme::base((self.frame)(preview, &palette), &palette, false)
    }
}

/// Calls `on_drag(ev) -> value, preview?` as gpui starts a drag.
fn start_drag(
    drag: &LuaDrag,
    owners: &Owners,
    f: &Function,
    bounds: Bounds<Pixels>,
    window: &Window,
    cx: &mut App,
) -> Detached {
    let rt = &drag.rt;
    let result = events::at_mouse(&rt.lua, window)
        .and_then(|ev| events::with_bounds(&rt.lua, ev, bounds))
        .and_then(|ev| f.call::<(Value, Value)>(ev))
        .and_then(|(value, preview)| {
            let node = to_node(preview).map_err(|m| rt_err(format!("on_drag preview: {m}")))?;
            Ok((value, node))
        });
    let node = match result {
        Ok((value, node)) => {
            *drag.value.borrow_mut() = value;
            node
        }
        Err(e) => {
            report_error("on_drag handler", &e);
            None
        }
    };
    owners.invalidate(cx);
    rt.flush(cx);
    Detached {
        rt: rt.clone(),
        view: owners.view.clone(),
        node,
        kept: Kept::default(),
        frame: |element, _| element,
    }
}

/// A closure that hands out `el`, for gpui's `with_fallback` and
/// `with_loading`.
fn once(el: AnyElement) -> impl Fn() -> AnyElement {
    let el = Cell::new(Some(el));
    move || el.take().unwrap_or_else(|| Empty.into_any_element())
}

fn error_element(message: SharedString, palette: &Palette) -> Div {
    div()
        .bg(palette.get(Builtin::ErrorSurface))
        .text_color(palette.get(Builtin::Error))
        .child("Lua error (see stderr):")
        .child(message)
}
