//! The workloads of the benchmarks in `benches/ui.rs`: the same UI written in
//! Lua ([`LUA`]) and as hand-written gpui views.
//!
//! A tree of `n` *nodes* is a column of `n / 5` rows. A row is 5 nodes: the
//! row `div`, a label `div` with its string, and a badge `div` with its string.
//! The column itself is not counted.

use luagpui::gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window, div, px,
    rgb, uniform_list,
};

/// Width and height of every benchmark window, in pixels.
pub const WINDOW: f32 = 800.;
/// Row height of the list benchmark: 40 rows are visible.
pub const LIST_ROW: f32 = 20.;
pub const LIST_COUNT: usize = 100_000;

/// Defines the Lua side: `row(i)`, `tree(n)`, `list()`, the counters, and
/// `open(render)`.
pub const LUA: &str = include_str!("workloads.lua");

/// `row(i)` of `workloads.lua`.
pub fn row(i: usize) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(0x1e1e2e))
        .child(
            div()
                .flex_1()
                .text_color(rgb(0xcdd6f4))
                .child(format!("Item {i}")),
        )
        .child(
            div()
                .px_2()
                .rounded_md()
                .text_sm()
                .bg(rgb(0x89b4fa))
                .text_color(rgb(0x11111b))
                .child(format!("#{i}")),
        )
}

/// `tree(n)` of `workloads.lua`.
pub fn tree(n: usize) -> impl IntoElement + ParentElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .size_full()
        .bg(rgb(0x11111b))
        .children((1..=n / 5).map(row))
}

/// A window showing `tree(n)`.
pub struct TreeView {
    pub n: usize,
}

impl Render for TreeView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tree(self.n)
    }
}

/// `tree(n)` in a clickable element that counts the clicks.
pub struct ClickView {
    pub n: usize,
    pub clicks: usize,
}

impl Render for ClickView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("root")
            .size_full()
            .on_click(cx.listener(|this, _, _, cx| {
                this.clicks += 1;
                cx.notify();
            }))
            .child(format!("{} clicks", self.clicks))
            .child(tree(self.n))
    }
}

/// `list()` of `workloads.lua`.
pub struct ListView;

impl Render for ListView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        uniform_list("list", LIST_COUNT, |range, _, _| {
            range
                .map(|i| {
                    div()
                        .h_5()
                        .w_full()
                        .overflow_hidden()
                        .child(row(i + 1))
                        .into_any_element()
                })
                .collect()
        })
        .size_full()
    }
}

/// One of the [`COUNTERS`] of the component benchmark.
pub struct Counter {
    pub index: usize,
    pub count: usize,
}

pub const COUNTERS: usize = 100;

impl Render for Counter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h_7()
            .w_full()
            .rounded_md()
            .bg(rgb(0x1e1e2e))
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(0xcdd6f4))
                    .child(format!("Counter {}", self.index)),
            )
            .child(
                div()
                    .px_2()
                    .rounded_md()
                    .text_sm()
                    .bg(rgb(0x89b4fa))
                    .text_color(rgb(0x11111b))
                    .child(self.count.to_string()),
            )
    }
}

/// A window of [`COUNTERS`] entities.
pub struct CountersView {
    pub counters: Vec<Entity<Counter>>,
    /// Whether to use gpui's view caching: an entity that wasn't notified
    /// reuses its layout and paint from the previous frame.
    pub cached: bool,
}

impl CountersView {
    pub fn new(cached: bool, cx: &mut App) -> Self {
        let counters = (1..=COUNTERS).map(|index| cx.new(|_| Counter { index, count: 0 }));
        Self {
            counters: counters.collect(),
            cached,
        }
    }
}

impl Render for CountersView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let counters = self.counters.iter().cloned().map(|counter| {
            if self.cached {
                // Without a minimum, the column would shrink them to fit: it
                // doesn't know their contents. LuaGPUI does the same.
                let size = StyleRefinement::default().h_7().min_h_7().w_full();
                counter.cached(size).into_any_element()
            } else {
                counter.into_any_element()
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .size_full()
            .bg(rgb(0x11111b))
            .children(counters)
    }
}

/// A pane of 1,000 nodes next to a counter: `pane()` and `pane_cached()` of
/// `workloads.lua`.
pub struct PaneView {
    pub pane: Entity<TreeView>,
    pub beside: Entity<Counter>,
    pub cached: bool,
}

impl PaneView {
    pub fn new(cached: bool, cx: &mut App) -> Self {
        Self {
            pane: cx.new(|_| TreeView { n: 1_000 }),
            beside: cx.new(|_| Counter { index: 0, count: 0 }),
            cached,
        }
    }
}

impl Render for PaneView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane.clone();
        let pane = if self.cached {
            let size = StyleRefinement::default().size_full();
            pane.cached(size).into_any_element()
        } else {
            pane.into_any_element()
        };
        div()
            .flex()
            .size_full()
            .child(div().w(px(200.)).flex_none().child(self.beside.clone()))
            .child(div().flex_1().h_full().child(pane))
    }
}

type Build = Box<dyn FnMut(&mut Window, &mut App) -> AnyElement>;

/// Builds an element tree every frame and drops it instead of showing it, so
/// a frame costs the build plus a small constant (the same with an empty
/// build).
pub struct Discard(pub Build);

impl Render for Discard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drop((self.0)(window, cx));
        SharedString::default()
    }
}
