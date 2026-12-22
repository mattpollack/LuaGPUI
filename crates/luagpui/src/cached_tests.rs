//! Headless tests of cached components (`Counter(props, { cached = size })`).
//!
//! [`check`] is what most of them rest on: whatever just happened, the frame on
//! screen must be the one that gpui draws when it reuses nothing. `drawn` lists
//! the components of the last frames that were not reused, so that the tests
//! know that caching was at work.

use std::time::Duration;

use gpui::{Bounds, Modifiers, MouseButton, Pixels, VisualTestContext, point, px, size};

use crate::host_tests::TempDir;
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::view::take_drawn;
use crate::widget_tests::{self, activate, eval, exec, log};

/// `Box` shows its `text` prop and state `n` in a row whose width depends on
/// them, underlined, so that text shows up in the scene. `tick()` changes
/// something outside.
const PRELUDE: &str = r##"
    ui, FULL = gpui.ui, { cached = { w = "full", h = "40px" } }
    renders_of, selves, ticks = {}, {}, 0
    function count(name) renders_of[name] = (renders_of[name] or 0) + 1 end
    function label(text)
      return ui.text(tostring(text), { style = { underline = true, bg = 0x222222 } })
    end
    Box = gpui.component({
      name = "Box",
      init = function() return { n = 0 } end,
      render = function(self, props)
        count("Box")
        selves[props.key or 1] = self
        return ui.div({ id = "box" .. (props.key or ""), style = { flex = true, h_full = true, bg = 0x111111 } }, {
          label(string.rep("x", self.n) .. (props.text or "")), props.child,
        })
      end,
      mount = function(self) log("mount", self.props.key) end,
      unmount = function(self) log("unmount", self.props.key) end,
    })
    function tick() ticks = ticks + 1 gpui.api.notify(win) end
    function column(children)
      table.insert(children, 1, ui.div({ id = "ticks", style = { h = "20px", w = 10 + ticks, bg = 0x333333 } }))
      return ui.div({ style = { size_full = true, flex = true, flex_col = true } }, children)
    end
"##;

fn open(script: &str) -> (Runtime, VisualTestContext) {
    take_reported();
    let (rt, mut vcx) = widget_tests::open(&format!("{PRELUDE}\n{script}"));
    check(&mut vcx);
    (rt, vcx)
}

fn scene(vcx: &mut VisualTestContext) -> String {
    vcx.update(|window, _| {
        format!(
            "{:#?}\n{:#?}",
            window.painted_quads(),
            window.painted_underlines()
        )
    })
}

/// The frame on screen is the same as one drawn from scratch.
#[track_caller]
pub(crate) fn check(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    let shown = scene(vcx);
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    let fresh = scene(vcx);
    if shown != fresh {
        let line = shown.lines().zip(fresh.lines()).position(|(a, b)| a != b);
        let line = line.unwrap_or_default();
        let around = |s: &str| {
            let lines: Vec<_> = s.lines().skip(line.saturating_sub(12)).take(24).collect();
            lines.join("\n")
        };
        panic!(
            "a reused frame is wrong.\nshown: {}\nexpected: {}",
            around(&shown),
            around(&fresh)
        );
    }
    take_drawn();
}

/// Runs `chunk`, and returns the components that were drawn.
#[track_caller]
fn step(rt: &Runtime, vcx: &mut VisualTestContext, chunk: &str) -> Vec<String> {
    take_drawn();
    exec(rt, vcx, chunk);
    let drawn = take_drawn();
    check(vcx);
    drawn
}

fn bounds(vcx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is not drawn"))
}

fn move_to(vcx: &mut VisualTestContext, x: f32, y: f32) {
    vcx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::none());
    vcx.run_until_parked();
}

const NONE: [&str; 0] = [];

#[test]
fn a_cached_component_is_drawn_only_when_it_changes() {
    let (rt, mut vcx) = open(
        r#"
        text = "a"
        show(function()
          return column({ Box({ key = 1, text = text }, FULL), Box({ key = 2 }, FULL), Box({ key = 3 }) })
        end)
        "#,
    );
    let mut mounted = log(&rt);
    mounted.sort();
    assert_eq!(mounted, ["mount 1", "mount 2", "mount 3"]);
    assert_eq!(step(&rt, &mut vcx, "tick()"), ["Box"], "only the plain one");
    assert_eq!(step(&rt, &mut vcx, "selves[2]:set({ n = 3 })").len(), 2);
    // Changed props show in the frame that changes them.
    assert_eq!(step(&rt, &mut vcx, "text = 'longer'; tick()").len(), 2);
    assert_eq!(step(&rt, &mut vcx, "tick()").len(), 1, "reused again");
    let renders: i64 = eval(&rt, "return renders_of.Box");
    assert_eq!(renders, 5, "three to start, and one per change");
    assert_eq!(log(&rt), NONE, "nothing was unmounted");
    assert!(take_reported().is_empty());
}

/// Props that change in every frame, or in some, are never a frame late.
#[test]
fn props_never_lag_behind() {
    let (rt, mut vcx) = open(
        r#"
        show(function() return column({ Box({ key = 1, text = string.rep("y", math.floor(ticks / 2)) }, FULL) }) end)
        "#,
    );
    for _ in 0..8 {
        exec(&rt, &mut vcx, "tick()");
        let shown = scene(&mut vcx);
        vcx.update(|window, _| window.refresh());
        assert_eq!(shown, scene(&mut vcx));
    }
    check(&mut vcx);
}

#[test]
fn state_stores_and_async_work_show() {
    let (rt, mut vcx) = open(
        r#"
        store = gpui.store({ text = "s" })
        Inner = gpui.component({ name = "Inner",
          init = function() return { n = 1 } end,
          mount = function(self)
            inner = self
            self:timer(100, 0, function() self.n = 5 end)
            self:async(function() gpui.async.sleep(200) self.n = 9 end)
          end,
          render = function(self) return label(store.text .. string.rep("i", self.n)) end })
        -- Inner is two components deep, and its parent is cached too.
        show(function()
          return column({ Box({ key = 1, child = child }, FULL), Box({ key = 2 }, FULL) })
        end)
        Middle = gpui.component({ name = "Middle", render = function()
          return ui.div({}, { Inner({}, { cached = { w = "50%", h = "20px" } }) })
        end })
        child = Middle({}, { cached = { size = "full" } })
        tick()
        "#,
    );
    let changed = ["Box", "Middle", "Inner"];
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_eq!(step(&rt, &mut vcx, "inner:set({ n = 2 })"), changed);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_eq!(step(&rt, &mut vcx, "store.text = 'changed'"), changed);
    for n in [5, 9] {
        vcx.executor().advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        assert_eq!(eval::<i64>(&rt, "return inner.n"), n);
        assert_eq!(take_drawn(), changed);
        check(&mut vcx);
    }
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    // The window rendered often, but the components only when they changed.
    let renders: i64 = eval(&rt, "return renders_of.Box");
    assert_eq!(renders, 2);
    assert!(take_reported().is_empty());
}

#[test]
fn leaving_it_out_unmounts_it_and_what_is_in_it() {
    let (rt, mut vcx) = open(
        r#"
        shown, child = true, Box({ key = "in" }, FULL)
        show(function() return column({ shown and Box({ key = "out", child = child }, FULL) }) end)
        "#,
    );
    assert_eq!(log(&rt), ["mount out", "mount in"]);
    step(&rt, &mut vcx, "tick()");
    step(&rt, &mut vcx, "tick()");
    assert_eq!(log(&rt), NONE);
    step(&rt, &mut vcx, "shown = false; tick()");
    let mut gone = log(&rt);
    gone.sort();
    assert_eq!(gone, ["unmount in", "unmount out"]);
    step(&rt, &mut vcx, "shown = true; tick()");
    assert_eq!(log(&rt).len(), 2);
    // It can be cached or not from one frame to the next, and keeps its state.
    step(&rt, &mut vcx, "selves.out:set({ n = 4 })");
    step(&rt, &mut vcx, "FULL.cached = false; tick()");
    step(&rt, &mut vcx, "FULL.cached = { w = '50%', h = 5 }; tick()");
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_eq!(eval::<i64>(&rt, "return selves.out.n"), 4);
    assert_eq!(log(&rt), NONE);
    assert!(take_reported().is_empty());
}

#[test]
fn text_style_clipping_opacity_and_size_come_from_the_parent() {
    let (rt, mut vcx) = open(
        r#"
        style = { flex_1 = true, w = "200px", text_color = 0xffffff }
        show(function() return column({ ui.div({ style = style }, { Box({ key = 1, text = "text" }, FULL) }) }) end)
        function set(key, value) style[key] = value tick() end
        "#,
    );
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    for change in [
        "set('text_color', 0xff0000)",
        "set('text_size', '30px')",
        "set('w', '100px')",
        "set('pl', '7px')",
        "set('opacity', 0.5)",
        "set('overflow_hidden', true); set('h', '10px'); set('flex_1', false)",
    ] {
        let before = scene(&mut vcx);
        assert!(!step(&rt, &mut vcx, change).is_empty(), "{change}");
        assert_ne!(scene(&mut vcx), before, "{change}");
        assert_eq!(step(&rt, &mut vcx, "tick()"), NONE, "{change}");
    }
    vcx.simulate_resize(size(px(150.), px(100.)));
    check(&mut vcx);
    let renders: i64 = eval(&rt, "return renders_of.Box");
    assert_eq!(renders, 1, "none of this needs Lua");
}

/// The stated size is what the component gets, and its contents are laid out
/// like in a plain `div` of that size.
#[test]
fn the_size_is_as_stated() {
    let (rt, mut vcx) = open(
        r#"
        Root = gpui.component({ name = "Root", render = function(_, props)
          return ui.div({ id = props.key, style = props.style }, { "text", ui.div({ id = props.key .. ">", style = { flex_1 = true, h = "50%", bg = 0x444444 } }) })
        end })
        local styles = { flex = { flex = true }, column = { flex = true, flex_col = true, h_full = true }, half = { w = "50%", h = "50%" }, plain = {} }
        show(function()
          local children = {}
          for _, name in ipairs({ "flex", "column", "half", "plain" }) do
            children[#children + 1] = Root({ key = "a-" .. name, style = styles[name] }, { cached = { w = "80px", h = "30px" } })
            children[#children + 1] = ui.div({ style = { w = "80px", h = "30px", flex_none = true } }, { Root({ key = "b-" .. name, style = styles[name] }) })
          end
          -- More than fits: 240px in 200px.
          return ui.div({ style = { size_full = true, flex = true, flex_col = true } }, children)
        end)
        "#,
    );
    for (cached, plain) in [
        ("a-flex", "b-flex"),
        ("a-flex>", "b-flex>"),
        ("a-column", "b-column"),
        ("a-column>", "b-column>"),
        ("a-half", "b-half"),
        ("a-half>", "b-half>"),
        ("a-plain", "b-plain"),
        ("a-plain>", "b-plain>"),
    ] {
        let (cached, plain) = (bounds(&mut vcx, cached), bounds(&mut vcx, plain));
        assert_eq!(cached.size, plain.size, "{cached:?} {plain:?}");
        assert_eq!(plain.top() - cached.top(), px(30.));
    }
    drop(rt);
}

/// A documented trap: a relative size needs a parent with a definite one.
#[test]
fn a_relative_size_in_a_parent_without_one_is_zero() {
    let (_rt, mut vcx) = open(
        "show(function() return column({ ui.div({ id = 'parent' }, { Box({ key = 1, text = 'x' }, { cached = { size = 'full' } }) }) }) end)",
    );
    assert_eq!(bounds(&mut vcx, "parent").size.height, px(0.));
}

#[test]
fn hover_active_and_mouse_events_work() {
    let (rt, mut vcx) = open(
        r#"
        Button = gpui.component({ name = "Button",
          init = function() return { clicks = 0 } end,
          render = function(self)
            return ui.div({ id = "button", on_click = function() self.clicks = self.clicks + 1 log("click", self.clicks) end,
              on_hover = function(ev) log("hover", ev.hovered) return false end,
              style = { w = 10 + self.clicks, h = "20px", bg = 0x111111, cursor = "pointer",
                        hover = { bg = 0x222222 }, active = { bg = 0x333333 } } })
          end })
        show(function() return column({ Button({}, FULL) }) end)
        "#,
    );
    let idle = scene(&mut vcx);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    move_to(&mut vcx, 10., 30.);
    check(&mut vcx);
    assert_eq!(log(&rt), ["hover true"]);
    let hovered = scene(&mut vcx);
    assert_ne!(hovered, idle);
    // Handlers and hover state survive frames that reuse the component.
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    vcx.simulate_mouse_down(
        point(px(10.), px(30.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    check(&mut vcx);
    let pressed = scene(&mut vcx);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_ne!(pressed, hovered);
    vcx.simulate_mouse_up(
        point(px(10.), px(30.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    check(&mut vcx);
    assert_eq!(log(&rt), ["click 1"]);
    step(&rt, &mut vcx, "tick()");
    move_to(&mut vcx, 10., 190.);
    check(&mut vcx);
    assert_eq!(log(&rt), ["hover false"]);
    assert!(take_reported().is_empty());
}

#[test]
fn drags_start_and_drop_in_cached_components() {
    let (rt, mut vcx) = open(
        r#"
        Side = gpui.component({ name = "Side", render = function(_, props)
          return ui.div({ id = props.key, style = { size_full = true, bg = 0x111111, hover = { bg = 0x222222 } },
            on_drag = function() log("drag") return props.key, Box({ key = "preview" }, FULL) end,
            on_drop = function(ev) log("drop", ev.value, "on", props.key) end })
        end })
        show(function() return column({ Side({ key = "a" }, FULL), Side({ key = "b" }, FULL) }) end)
        "#,
    );
    step(&rt, &mut vcx, "tick()");
    let (a, b) = (point(px(20.), px(30.)), point(px(20.), px(80.)));
    vcx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    for x in [30., 40., 50.] {
        vcx.simulate_mouse_move(point(px(x), px(30.)), MouseButton::Left, Modifiers::none());
    }
    check(&mut vcx);
    vcx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    check(&mut vcx);
    vcx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    check(&mut vcx);
    let mut log = log(&rt);
    log.retain(|line| !line.contains("mount"));
    assert_eq!(log, ["drag", "drop a on b"]);
    assert!(take_reported().is_empty());
}

const FORM: &str = r#"
    Field = gpui.component({ name = "Field", render = function(_, props)
      return ui.div({ key_context = props.key, style = { size_full = true } }, {
        ui.input({ id = props.key, on_change = function(ev) log(props.key, ev.value) return false end,
          on_focus = function() log("focus", props.key) end,
          style = { h = "20px", bg = 0x111111, focus = { bg = 0x222222 } } }),
      })
    end })
    show(function() return column({ Field({ key = "one" }, FULL), Field({ key = "two" }, FULL) }) end)
    gpui.keymap.set("two", "ctrl-k", function() log("key in two") return false end)
"#;

#[test]
fn typing_shows_and_the_cursor_blinks() {
    let (rt, mut vcx) = open(FORM);
    activate(&mut vcx);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'one')");
    check(&mut vcx);
    // Keys arrive, also after frames that reused the input.
    for (keys, text) in [("a", "a"), ("b", "ab"), ("backspace", "a")] {
        assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
        let before = scene(&mut vcx);
        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
        assert_ne!(scene(&mut vcx), before, "{keys}");
        check(&mut vcx);
        let value: String = eval(&rt, "return gpui.api.get_value(win, 'one')");
        assert_eq!(value, text);
    }
    step(&rt, &mut vcx, "tick()");
    let on = scene(&mut vcx);
    let mut blinked = Vec::new();
    for _ in 0..4 {
        vcx.executor().advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        assert_eq!(take_drawn(), ["Field"], "only the field with the cursor");
        blinked.push(scene(&mut vcx) != on);
    }
    assert!(blinked.contains(&true) && blinked.contains(&false));
    assert!(blinked.windows(2).all(|w| w[0] != w[1]), "{blinked:?}");
    check(&mut vcx);
}

#[test]
fn focus_tab_order_and_key_contexts_survive_reuse() {
    let (rt, mut vcx) = open(FORM);
    activate(&mut vcx);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'two')");
    check(&mut vcx);
    log(&rt);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    vcx.simulate_keystrokes("ctrl-k");
    assert_eq!(log(&rt), ["key in two"]);
    step(&rt, &mut vcx, "tick()");
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    check(&mut vcx);
    step(&rt, &mut vcx, "tick()");
    vcx.simulate_keystrokes("tab x");
    vcx.run_until_parked();
    check(&mut vcx);
    assert_eq!(log(&rt), ["focus one", "focus two", "two x"]);
    // The focus stays through many reused frames.
    for _ in 0..3 {
        step(&rt, &mut vcx, "tick()");
    }
    vcx.simulate_keystrokes("y");
    assert_eq!(log(&rt), ["two xy"]);
    assert!(take_reported().is_empty());
}

#[test]
fn api_functions_reach_elements_in_cached_components() {
    let (rt, mut vcx) = open(
        r#"
        Rows = gpui.component({ name = "Rows", render = function(self)
          rows = self
          return ui.div({ style = { size_full = true } }, {
            ui.input({ id = "name", style = { h = "20px" } }),
            ui.list({ id = "rows", count = 1000, item_height = "10px", style = { h = "60px" },
              render_item = function(i) return ui.div({ id = "row" .. i, style = { size_full = true, bg = i } }) end }),
            self.more and ui.input({ id = "more", style = { h = "20px" } }),
          })
        end })
        show(function() return column({ Rows({}, { cached = { size = "100px" } }) }) end)
        "#,
    );
    activate(&mut vcx);
    step(&rt, &mut vcx, "tick()");
    step(&rt, &mut vcx, "gpui.api.set_value(win, 'name', 'new')");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'name')"),
        "new"
    );
    step(&rt, &mut vcx, "tick()");
    let drawn = step(
        &rt,
        &mut vcx,
        "gpui.api.scroll_to(win, 'rows', 500, { align = 'top' })",
    );
    assert!(!drawn.is_empty());
    assert!(vcx.debug_bounds("row500").is_some());
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert!(vcx.debug_bounds("row500").is_some());
    // The wheel scrolls it as well.
    vcx.simulate_event(gpui::ScrollEvent {
        position: point(px(20.), px(60.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-200.))),
        ..Default::default()
    });
    check(&mut vcx);
    assert!(vcx.debug_bounds("row521").is_some());
    // An element that the same update adds to the cached component.
    step(
        &rt,
        &mut vcx,
        "rows:set({ more = true }); gpui.api.set_value(win, 'more', 'm'); gpui.api.focus(win, 'more')",
    );
    vcx.simulate_keystrokes("z");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'more')"),
        "mz"
    );
    assert!(take_reported().is_empty());
    step(&rt, &mut vcx, "gpui.api.focus(win, 'nothing')");
    assert_eq!(take_reported().len(), 1);
}

/// Moving something in under a mouse that rests, and a key that hides the hover.
#[test]
fn hover_follows_without_mouse_moves() {
    let (rt, mut vcx) = open(
        r#"
        Hot = gpui.component({ name = "Hot", render = function()
          return ui.div({ style = { size_full = true, bg = 0x111111, hover = { bg = 0x222222 } } })
        end })
        gap = "0px"
        show(function() return column({ ui.div({ style = { h = gap, flex_none = true } }), Hot({}, FULL) }) end)
        "#,
    );
    move_to(&mut vcx, 10., 70.);
    check(&mut vcx);
    step(&rt, &mut vcx, "gap = '20px'; tick()");
    step(&rt, &mut vcx, "tick()");
    vcx.simulate_keystrokes("a");
    check(&mut vcx);
    step(&rt, &mut vcx, "tick()");
    step(&rt, &mut vcx, "gap = '80px'; tick()");
    step(&rt, &mut vcx, "tick()");
    // An overlay covers it.
    move_to(&mut vcx, 11., 130.);
    let hovered = scene(&mut vcx);
    exec(
        &rt,
        &mut vcx,
        "gap = '81px'; gpui.api.notify(win); gpui.cmdline.open()",
    );
    assert_ne!(scene(&mut vcx), hovered);
    check(&mut vcx);
    vcx.simulate_keystrokes("escape");
    check(&mut vcx);
    assert!(take_reported().is_empty());
}

/// Six cached boxes of 40px in a 100px high scrolling div, which appears
/// around them only when `scrolling` is set.
#[test]
fn focus_scrolls_to_an_element_in_a_cached_component() {
    let (rt, mut vcx) = open(
        r#"
        Item = gpui.component({ name = "Item", render = function(_, props)
          return ui.div({ id = props.key, focusable = true, style = { h = "40px", bg = 0x111111 } })
        end })
        Wrap = gpui.component({ name = "Wrap", render = function(_, props)
          return Item({ key = props.key }, FULL)
        end })
        show(function()
          local items = {}
          for i = 1, 6 do items[i] = Wrap({ key = "i" .. i }, FULL) end
          return column({ ui.div({ id = "scroller", style = {
            h = "100px", flex_none = true, overflow_y_scroll = scrolling, mt = margin } }, items) })
        end)
        "#,
    );
    activate(&mut vcx);
    step(&rt, &mut vcx, "tick()");
    step(&rt, &mut vcx, "scrolling = true; tick()");
    step(&rt, &mut vcx, "tick()");
    let visible = |vcx: &mut VisualTestContext, id: &'static str| {
        vcx.run_until_parked();
        let (item, view) = (bounds(vcx, id), bounds(vcx, "scroller"));
        assert!(
            item.top() >= view.top() && item.bottom() <= view.bottom(),
            "{id}: {item:?} in {view:?}"
        );
        check(vcx);
    };
    for id in ["i6", "i1", "i4"] {
        step(&rt, &mut vcx, &format!("gpui.api.focus(win, '{id}')"));
        visible(&mut vcx, id);
        // The boxes have moved with the scroll: the next focus must know.
        step(&rt, &mut vcx, "tick()");
    }
    step(&rt, &mut vcx, "margin = '30px'; tick()");
    vcx.simulate_keystrokes("tab tab");
    visible(&mut vcx, "i6");
    // Scrolled by hand.
    vcx.simulate_event(gpui::ScrollEvent {
        position: point(px(20.), px(80.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(500.))),
        ..Default::default()
    });
    check(&mut vcx);
    step(&rt, &mut vcx, "gpui.api.focus(win, 'i5')");
    visible(&mut vcx, "i5");
    assert!(take_reported().is_empty());
}

#[test]
fn list_rows_can_be_cached() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return column({ ui.list({ id = "rows", count = 100, item_height = "20px", style = { flex_1 = true },
            render_item = function(i) return Box({ key = i, text = text }, { cached = { size = "full" } }) end }) })
        end)
        "#,
    );
    assert_eq!(step(&rt, &mut vcx, "selves[3]:set({ n = 2 })"), ["Box"]);
    // The first row is built twice per frame, to measure it.
    step(&rt, &mut vcx, "text = 'other'; tick()");
    step(
        &rt,
        &mut vcx,
        "gpui.api.scroll_to(win, 'rows', 50, { align = 'top' })",
    );
    step(&rt, &mut vcx, "selves[52]:set({ n = 2 })");
    assert!(take_reported().is_empty());
}

#[test]
fn errors_show_and_go_away() {
    let (rt, mut vcx) = open(
        r#"
        Bad = gpui.component({ name = "Bad", render = function(self)
          bad = self
          if broken then error("broken") end
          return ui.input({ id = "in", style = { bg = 0x111111, h = "20px" } })
        end })
        show(function() return column({ Bad({}, FULL) }) end)
        "#,
    );
    let fine = scene(&mut vcx);
    step(&rt, &mut vcx, "gpui.api.set_value(win, 'in', 'kept')");
    step(&rt, &mut vcx, "broken = true; bad:notify()");
    assert_ne!(scene(&mut vcx), fine);
    assert_eq!(step(&rt, &mut vcx, "tick()"), NONE);
    assert_eq!(take_reported().len(), 1, "reported once, not every frame");
    step(&rt, &mut vcx, "broken = false; bad:notify()");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'in')"),
        "kept"
    );
    assert!(take_reported().is_empty());
}

#[test]
fn an_overlay_over_a_cached_component_works() {
    let (rt, mut vcx) = open(FORM);
    activate(&mut vcx);
    step(&rt, &mut vcx, "gpui.api.focus(win, 'one')");
    vcx.simulate_keystrokes("a");
    step(&rt, &mut vcx, "gpui.cmdline.open()");
    vcx.simulate_keystrokes("x y");
    check(&mut vcx);
    vcx.simulate_keystrokes("escape");
    check(&mut vcx);
    vcx.simulate_keystrokes("b");
    check(&mut vcx);
    let value: String = eval(&rt, "return gpui.api.get_value(win, 'one')");
    assert_eq!(value, "ab");
    assert!(take_reported().is_empty());
}

#[test]
fn hot_reload_reaches_cached_components() {
    let dir = TempDir::new("cached-reload");
    let module = |color| {
        format!(
            "return {{ C = gpui.component({{ name = 'C', render = function(self)
               return gpui.ui.div({{ style = {{ size_full = true, bg = {color} }} }}) end }}) }}"
        )
    };
    dir.write("lua/c.lua", &module("0x111111"));
    dir.write(
        "init.lua",
        "local C = require('c').C
         gpui.api.open_window({ render = function()
           return gpui.ui.div({}, { C({}, { cached = { size = 10 } }) })
         end })",
    );
    let cx = gpui::TestAppContext::single();
    take_reported();
    let host = crate::Host::new().init(dir.path().join("init.lua"));
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    let before = scene(&mut vcx);
    let path = dir.write("lua/c.lua", &module("0x222222"));
    cx.update(|cx| rt.reload_target(Target::Changed(vec![path]), cx));
    check(&mut vcx);
    assert_ne!(scene(&mut vcx), before);
    assert!(take_reported().is_empty());
}

#[test]
fn the_size_is_checked_at_the_callers_line() {
    let rt = Runtime::new(None).unwrap();
    rt.lua()
        .load("Box = gpui.component({ name = 'Box', render = function(_, p) return p.size end })")
        .exec()
        .unwrap();
    for (opts, message) in [
        (
            "{ cached = true }",
            "opts.cached must be the component's size, like { w = \"full\", h = 7 }, got boolean",
        ),
        ("{ cached = {} }", "opts.cached.w is required (or size)"),
        (
            "{ cached = { w = 1 } }",
            "opts.cached.h is required (or size)",
        ),
        (
            "{ cached = { w = 1, h = 'auto' } }",
            "opts.cached.h can't be \"auto\"",
        ),
        (
            "{ cached = { w = 1, h = '7pt' } }",
            "opts.cached.h: invalid length '7pt'",
        ),
        (
            "{ cached = { w = 1, h = {} } }",
            "opts.cached.h: expected a length, got table",
        ),
        (
            "{ cached = { w = -1, h = 1 } }",
            "opts.cached.w must be a length of 0 or more",
        ),
        (
            "{ cached = { w = 1, h = 1, p = 1 } }",
            "opts.cached: unknown key 'p'",
        ),
        ("{ size = 1 }", "unknown option 'size'"),
        ("7", "opts must be a table, got"),
    ] {
        let chunk = format!("\n\nlocal b = Box({{ key = 1 }}, {opts})");
        let err = rt.lua().load(chunk).set_name("=app").exec().unwrap_err();
        let expected = format!("app:3: component Box: {message}");
        assert!(err.to_string().contains(&expected), "{opts}: {err}");
    }
    // Props are the app's own, whatever their names.
    rt.lua()
        .load("Box({ size = 1, cached = true }) Box(nil, nil) Box({}, { cached = false }) Box({}, {})")
        .exec()
        .unwrap();
}
