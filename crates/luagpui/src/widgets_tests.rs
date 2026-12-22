//! Headless tests of the ready-made controls (`gpui.ui.button` and so on), and of
//! the element options that they use: `on_mouse_drag`, `focus_ring`, `tooltip`.

use std::time::Duration;

use gpui::{
    Bounds, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, VisualTestContext, point, px,
};

use crate::cached_tests::check;
use crate::host_tests::TempDir;
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{self, activate, eval, exec, log};

const NONE: [&str; 0] = [];

pub(crate) fn open(script: &str) -> (Runtime, VisualTestContext) {
    take_reported();
    let (rt, mut vcx) = widget_tests::open(&format!("ui = gpui.ui\n{script}"));
    activate(&mut vcx);
    (rt, vcx)
}

pub(crate) fn bounds(vcx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    vcx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is not drawn"))
}

pub(crate) fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let at = bounds(vcx, id).center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
}

pub(crate) fn move_to(vcx: &mut VisualTestContext, at: Point<Pixels>, button: Option<MouseButton>) {
    vcx.simulate_mouse_move(at, button, Modifiers::none());
    vcx.run_until_parked();
}

pub(crate) fn press(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

pub(crate) fn release(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

/// Presses and releases keys; `simulate_keystrokes` only presses them, but gpui
/// clicks when enter or space comes up.
pub(crate) fn tap(vcx: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        let keystroke = Keystroke::parse(key).unwrap();
        vcx.simulate_keystrokes(key);
        vcx.simulate_event(KeyUpEvent { keystroke });
        vcx.run_until_parked();
    }
}

/// Whether a focus ring is drawn: borders of its width.
pub(crate) fn ring(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        let ring = |w: f32| (w / scale - 2.).abs() < 0.01;
        quads.iter().any(|q| ring(q.border_widths.top.0))
    })
}

#[test]
fn a_button_is_pressed_by_mouse_and_keyboard() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({ on_click = function() log("around") end }, {
            ui.button({ id = "a", label = "A", on_click = function(ev) log("a", ev.button) end }),
            ui.button({ id = "off", label = "Off", disabled = true, tab_index = 0,
                        on_click = function() log("off") end }),
            ui.button({ id = "b", label = "B", variant = "primary", size = "lg", on_click = function(ev)
              ev:stop_propagation()
              log("b", ev.button)
              return false
            end }),
          })
        end)
        "#,
    );
    click(&mut vcx, "a");
    assert_eq!(log(&rt), ["a left", "around"]);
    let renders: i64 = eval(&rt, "return renders");
    click(&mut vcx, "b");
    assert_eq!(log(&rt), ["b left"]);
    assert_eq!(eval::<i64>(&rt, "return renders"), renders, "false");
    // Neither the disabled button nor what is around it gets the click.
    click(&mut vcx, "off");
    assert_eq!(log(&rt), NONE);

    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    tap(&mut vcx, "tab enter tab space tab space");
    assert_eq!(log(&rt), ["a nil", "b nil", "a nil"], "off is no tab stop");
    // A key binding wins.
    exec(
        &rt,
        &mut vcx,
        "gpui.keymap.set('global', 'enter', function() log('bound') end)",
    );
    tap(&mut vcx, "enter");
    assert_eq!(log(&rt), ["bound"]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn buttons_of_a_size_are_equally_high() {
    let (_rt, mut vcx) = open(
        r#"
        local star = ui.div({ style = { size = "16px" } })
        show(function()
          return ui.div({ style = { flex = true, items_center = true } }, {
            ui.button({ id = "text", label = "A" }),
            ui.button({ id = "icon", icon = star }),
            ui.button({ id = "both", icon = star, label = "A" }),
            ui.button({ id = "off", label = "A", disabled = true }),
            ui.text_field({ id = "field", style = { w = 20 } }),
            ui.button({ id = "styled", label = "A", style = { h = "50px", px = 0 } }),
          })
        end)
        "#,
    );
    for id in ["text", "icon", "both", "off", "field"] {
        assert_eq!(bounds(&mut vcx, id).size.height, px(32.), "{id}");
    }
    assert_eq!(bounds(&mut vcx, "icon").size.width, px(32.));
    assert_eq!(bounds(&mut vcx, "styled").size.height, px(50.));
}

#[test]
fn toggles_are_controlled() {
    let (rt, mut vcx) = open(
        r#"
        on, mixed = false, true
        show(function()
          return ui.div({ on_click = function() log("around") return false end }, {
            ui.checkbox({ id = "box", label = "Box", checked = on, indeterminate = mixed,
              on_change = function(new, ev)
                log("box", new, ev.button)
                ev:stop_propagation()
                on, mixed = new, false
              end }),
            ui.switch({ id = "stuck", label = "Stuck", checked = true,
              on_change = function(new) log("stuck", new) end }),
            ui.checkbox({ id = "off", disabled = true, on_change = function() log("off") end }),
            ui.checkbox({ id = "bare" }),
          })
        end)
        "#,
    );
    click(&mut vcx, "box");
    click(&mut vcx, "box");
    assert_eq!(log(&rt), ["box true left", "box false left"]);
    // The app ignores the change: the switch still shows what it was given.
    click(&mut vcx, "stuck");
    click(&mut vcx, "stuck");
    assert_eq!(
        log(&rt),
        ["stuck false", "around", "stuck false", "around"],
        "clicks bubble, as from any element"
    );
    click(&mut vcx, "off");
    assert_eq!(log(&rt), NONE);
    exec(&rt, &mut vcx, "gpui.api.focus(win, 'box')");
    tap(&mut vcx, "space tab enter");
    assert_eq!(log(&rt), ["box true nil", "stuck false"]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_radio_group_moves_with_the_arrow_keys() {
    let (rt, mut vcx) = open(
        r#"
        value = nil
        show(function()
          return ui.div({ on_key_down = function(ev) log("around", ev.key) return false end }, {
            ui.radio_group({ id = "group", value = value,
              on_change = function(new) value = new log(new) end,
              options = {
                { value = 1, label = "One" }, { value = 2, label = "Two", disabled = true },
                { value = false, label = ui.div({ id = "three" }, "Three") }, "four",
              },
              on_key_down = function(ev) if ev.key == "up" then ev:stop_propagation() return false end end }),
          })
        end)
        gpui.api.focus(win, "group")
        "#,
    );
    vcx.simulate_keystrokes("space");
    assert_eq!(log(&rt), ["1"], "the first, if there is none");
    vcx.simulate_keystrokes("space down right down");
    assert_eq!(log(&rt), ["false", "four", "1"], "past the disabled one");
    vcx.simulate_keystrokes("left a up ctrl-down");
    assert_eq!(
        log(&rt),
        ["four", "around a", "around down"],
        "keys that it uses don't bubble, and its own handler can keep them"
    );
    click(&mut vcx, "three");
    click(&mut vcx, "three");
    assert_eq!(log(&rt), ["false"], "the current one doesn't change");
    assert_eq!(take_reported(), NONE);
}

const SLIDER: &str = r#"
    value, obey = 50, true
    show(function()
      return ui.div({ on_click = function() log("around") end, on_mouse_down = function() log("down") end }, {
        ui.slider({ id = "s", value = value, min = min, max = max, step = step, style = { w = "216px" },
          on_change = function(new) log(new) if obey then value = new end end }),
      })
    end)
"#;

/// A place on the slider, 0 to 1.
fn along(vcx: &mut VisualTestContext, fraction: f32) -> Point<Pixels> {
    let b = bounds(vcx, "s");
    assert_eq!(b.size.width, px(216.));
    point(b.left() + px(8. + 200. * fraction), b.center().y)
}

#[test]
fn a_slider_is_dragged_beyond_its_bounds() {
    let (rt, mut vcx) = open(SLIDER);
    let at = along(&mut vcx, 0.25);
    press(&mut vcx, at);
    assert_eq!(
        log(&rt),
        ["25"],
        "a click on the rail, which goes no further"
    );
    let at = along(&mut vcx, 0.301);
    move_to(&mut vcx, at, Some(MouseButton::Left));
    move_to(&mut vcx, at, Some(MouseButton::Left));
    assert_eq!(log(&rt), ["30"], "only changes");
    move_to(&mut vcx, point(px(290.), px(190.)), Some(MouseButton::Left));
    assert_eq!(log(&rt), ["100"], "far outside");
    release(&mut vcx, point(px(290.), px(190.)));
    let at = along(&mut vcx, 0.5);
    move_to(&mut vcx, at, None);
    assert_eq!(log(&rt), NONE, "it is over");
    // The button came up where the window didn't see it.
    press(&mut vcx, at);
    let at = along(&mut vcx, 0.7);
    move_to(&mut vcx, at, None);
    move_to(&mut vcx, at, Some(MouseButton::Left));
    assert_eq!(log(&rt), ["50"]);
    // The app ignores it.
    exec(&rt, &mut vcx, "obey = false");
    press(&mut vcx, at);
    release(&mut vcx, at);
    assert_eq!(log(&rt), ["70"]);
    assert_eq!(eval::<i64>(&rt, "return value"), 50);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_slider_moves_in_steps_by_keys() {
    let (rt, mut vcx) = open(&format!(
        "min, max, step = -1, 1.05, 0.1\n{SLIDER}\nvalue = 0.1 gpui.api.focus(win, 's')"
    ));
    vcx.simulate_keystrokes("right up right");
    assert_eq!(log(&rt), ["0.2", "0.3", "0.4"], "round numbers");
    vcx.simulate_keystrokes("left down pageup end end home home pagedown right");
    assert_eq!(
        log(&rt),
        ["0.3", "0.2", "1.05", "-1", "-0.9"],
        "the ends, also between steps"
    );
    exec(&rt, &mut vcx, "value = 99 gpui.api.notify(win)");
    vcx.simulate_keystrokes("left");
    assert_eq!(log(&rt), ["1.05"], "a value outside of the range");
    assert_eq!(take_reported(), NONE);
}

#[test]
fn on_mouse_drag_tells_where_the_mouse_is() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({ on_mouse_drag = function() log("around") end }, {
            ui.img({ id = "x", src = "/missing.png", fallback = "no", style = { ml = "10px", w = "50px", h = "20px" },
              on_mouse_drag = function(ev)
                ev:stop_propagation()
                local b = ev.bounds
                log(ev.phase, ev.x, ev.y, ev.start_x, ev.start_y, b.x, b.y, b.width, b.height, ev.modifiers.shift)
              end }),
          })
        end)
        "#,
    );
    let at = |x: f32, y: f32| point(px(x), px(y));
    press(&mut vcx, at(5., 5.));
    release(&mut vcx, at(5., 5.));
    assert_eq!(log(&rt), ["around", "around"], "start and end, beside it");
    press(&mut vcx, at(12., 3.));
    move_to(&mut vcx, at(200., 150.), Some(MouseButton::Left));
    release(&mut vcx, at(201., 150.));
    assert_eq!(
        log(&rt),
        [
            "start 12 3 12 3 10 0 50 20 false",
            "move 200 150 12 3 10 0 50 20 false",
            "end 201 150 12 3 10 0 50 20 false",
        ]
    );
    vcx.simulate_event(MouseMoveEvent {
        position: at(20., 5.),
        ..Default::default()
    });
    vcx.simulate_event(MouseUpEvent {
        position: at(20., 5.),
        button: MouseButton::Right,
        ..Default::default()
    });
    assert_eq!(log(&rt), NONE);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_drag_handler_that_stops_everything_does_not_break_clicks() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({
            id = "x", style = { w = "50px", h = "20px" },
            on_mouse_drag = function(ev) ev:stop_propagation() end,
            on_click = function() log("click") end,
          })
        end)
        "#,
    );
    let at = |x: f32| point(px(x), px(5.));
    for _ in 0..2 {
        press(&mut vcx, at(5.));
        move_to(&mut vcx, at(8.), Some(MouseButton::Left));
        release(&mut vcx, at(8.));
        assert_eq!(log(&rt), ["click"]);
    }
    assert_eq!(take_reported(), NONE);
}

#[test]
fn the_focus_ring_shows_for_the_keyboard_only() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({ style = { p = 4 } }, {
            ui.button({ id = "a", label = "A" }),
            ui.checkbox({ id = "b", label = "B" }),
            ui.div({ id = "c", focusable = true, focus_ring = true }, "C"),
            ui.div({ id = "d", focusable = true }, "D"),
            ui.button({ id = "e", label = "E", focus_ring = false }),
          })
        end)
        "#,
    );
    click(&mut vcx, "a");
    assert!(!ring(&mut vcx), "clicked");
    for (id, shown) in [
        ("b", true),
        ("c", true),
        ("d", false),
        ("e", false),
        ("a", true),
    ] {
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        assert_eq!(ring(&mut vcx), shown, "{id}");
    }
    let at = bounds(&mut vcx, "c").center();
    move_to(&mut vcx, at, None);
    assert!(!ring(&mut vcx), "back to the mouse");
    assert_eq!(take_reported(), NONE);
    drop(rt);
}

#[test]
fn a_tooltip_appears_after_a_while() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({}, {
            ui.div({ id = "a", tooltip = "Hello", style = { h = "20px" } }, "A"),
            ui.button({ id = "b", label = "B", disabled = true,
                        tooltip = ui.div({ id = "rich" }, { ui.checkbox({ label = "x" }) }) }),
            ui.text("C", { id = "c", tooltip = false, style = { h = "20px" } }),
          })
        end)
        "#,
    );
    let mut hover = |id| {
        let at = bounds(&mut vcx, id).center();
        move_to(&mut vcx, at, None);
        assert!(vcx.debug_bounds("tooltip").is_none(), "{id}: too early");
        vcx.executor().advance_clock(Duration::from_millis(600));
        vcx.run_until_parked();
        let tooltip = vcx.debug_bounds("tooltip");
        (tooltip.is_some(), vcx.debug_bounds("rich").is_some())
    };
    assert_eq!(hover("a"), (true, false));
    assert_eq!(
        hover("b"),
        (true, true),
        "of a disabled button, any element"
    );
    assert_eq!(hover("c"), (false, false));
    assert_eq!(take_reported(), NONE);
    drop(rt);
}

#[test]
fn a_moving_progress_bar_runs_no_lua() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({}, {
            ui.progress({ id = "half", value = 1, max = 2 }),
            ui.progress(),
            ui.progress({ value = 999, color = "@success" }),
          })
        end)
        "#,
    );
    let quads = |vcx: &mut VisualTestContext| {
        vcx.update(|window, _| format!("{:?}", window.painted_quads()))
    };
    let (before, renders) = (quads(&mut vcx), eval::<i64>(&rt, "return renders"));
    for _ in 0..5 {
        vcx.executor().advance_clock(Duration::from_millis(100));
        vcx.run_until_parked();
        // What the display does.
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_ne!(quads(&mut vcx), before, "it moved");
    assert_eq!(eval::<i64>(&rt, "return renders"), renders);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_text_field_is_an_input_with_a_frame() {
    let (rt, mut vcx) = open(
        r#"
        text = "ab"
        show(function()
          return ui.div({}, {
            ui.text_field({ id = "name", label = ui.div({ id = "label" }, "Name"), value = text,
              hint = ui.div({ id = "hint" }, "Hint"), error = #text > 3 and ui.div({ id = "error" }, "Too long"),
              on_change = function(ev) text = ev.value end, on_submit = function(ev) log("submit", ev.value) end }),
            ui.text_field({ id = "off", value = text, disabled = true }),
            ui.text_field({ id = "many", multiline = true, rows = 2 }),
          })
        end)
        gpui.api.focus(win, "name")
        "#,
    );
    assert!(vcx.debug_bounds("label").is_some() && vcx.debug_bounds("hint").is_some());
    vcx.simulate_keystrokes("c d enter");
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["submit abcd"]);
    assert_eq!(eval::<String>(&rt, "return text"), "abcd");
    assert!(vcx.debug_bounds("error").is_some(), "in place of the hint");
    assert!(vcx.debug_bounds("hint").is_none());
    vcx.simulate_keystrokes("tab x");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'many')"),
        "x",
        "tab skips the disabled one"
    );
    assert_eq!(bounds(&mut vcx, "many").size.height, px(52.));
    assert_eq!(take_reported(), NONE);
}

/// Errors have the line of the app, not of our Lua code, and name the widget.
#[test]
fn mistakes_name_the_widget_and_the_line() {
    let rt = Runtime::new(None).unwrap();
    for (code, expected) in [
        ("button()", "button: opts must be a table, got nil"),
        ("button({})", "button: opts.label or opts.icon is required"),
        (
            "button({ label = 'x', colour = 1 })",
            "button: unknown option 'colour'",
        ),
        (
            "button({ label = 'x', [1] = 1 })",
            "button: unknown option '1'",
        ),
        (
            "button({ label = {} })",
            "button: opts.label must be a string or an element, got table",
        ),
        (
            "button({ label = 'x', variant = 'big' })",
            "button: opts.variant must be one of default, primary, danger, ghost, got 'big'",
        ),
        (
            "button({ label = 'x', style = { bgg = 1 } })",
            "button: unknown style key 'bgg'",
        ),
        (
            "button({ label = 'x', style = 1 })",
            "button: opts.style must be a style table, got number",
        ),
        (
            "button({ label = 'x', on_click = 1 })",
            "button: opts.on_click has the wrong type (integer)",
        ),
        (
            "button({ icon = 'none.svg' })",
            "button: file not found: none.svg",
        ),
        (
            "checkbox({ on_click = print })",
            "checkbox: unknown option 'on_click'",
        ),
        (
            "switch({ checked = 1 })",
            "switch: opts.checked must be a boolean, got number",
        ),
        (
            "switch({ indeterminate = true })",
            "switch: unknown option 'indeterminate'",
        ),
        ("radio_group({})", "radio_group: opts.options is required"),
        (
            "radio_group({ options = { {} } })",
            "radio_group: opts.options[1].value is required",
        ),
        (
            "radio_group({ options = { 'a', { value = 1, x = 1 } } })",
            "radio_group: opts.options[2]: unknown key 'x'",
        ),
        ("slider({})", "slider: opts.value is required"),
        (
            "slider({ value = 1, step = 0 })",
            "slider: opts.step must be greater than 0",
        ),
        (
            "slider({ value = 0/0 })",
            "slider: opts.value must be a finite number, got nan",
        ),
        (
            "slider({ value = 1, min = 2, max = 2 })",
            "slider: opts.min (2) must be less than opts.max (2)",
        ),
        (
            "progress({ color = '@nope' })",
            "progress: opts.color: unknown theme color '@nope'",
        ),
        (
            "text_field({ rows = 2 })",
            "text_field: opts.rows needs multiline = true",
        ),
        (
            "text_field({ input_style = { x = 1 } })",
            "text_field: unknown style key 'x'",
        ),
        (
            "div({ tooltip = {} })",
            "div: opts.tooltip: expected an element or a string, got table",
        ),
    ] {
        let chunk = format!("local x\nx = gpui.ui.{code}\nreturn x");
        let result = rt.lua().load(&chunk).set_name("=app").exec();
        let message = result.expect_err(code).to_string();
        let expected = format!("app:2: {expected}");
        assert!(message.contains(&expected), "{code}: {message}");
    }
}

#[test]
fn an_error_in_a_callback_is_reported() {
    let (rt, mut vcx) = open(
        r#"
        show(function()
          return ui.div({}, {
            ui.checkbox({ id = "box", on_change = function() error("oops") end }),
            ui.slider({ id = "s", value = 1, on_change = function() error("slid") end }),
          })
        end)
        "#,
    );
    click(&mut vcx, "box");
    click(&mut vcx, "s");
    let reported = take_reported();
    assert_eq!(reported.len(), 2, "{reported:?}");
    assert!(reported[0].contains("oops") && reported[1].contains("slid"));
    drop(rt);
}

const FORM: &str = r#"
    Form = gpui.component({ name = "Form",
      init = function() return { on = false, plan = "a", volume = 10 } end,
      render = function(self)
        form = self
        return ui.div({ style = { flex = true, flex_col = true, gap = 1 } }, {
          ui.button({ id = "button", label = "B", variant = "primary", tooltip = "tip" }),
          ui.checkbox({ id = "check", label = "C", checked = self.on, on_change = function(on) self.on = on end }),
          ui.switch({ checked = self.on }),
          ui.radio_group({ options = { "a", "b" }, value = self.plan, on_change = function(v) self.plan = v end }),
          ui.slider({ id = "slide", value = self.volume, on_change = function(v) self.volume = v end }),
          ui.progress({ value = self.volume }),
          ui.text_field({ id = "text", label = "T" }),
        })
      end })
"#;

/// In a cached component, every frame is the one that gpui draws from scratch.
#[test]
fn widgets_work_in_cached_components() {
    let (rt, mut vcx) = open(&format!(
        "{FORM}
        ticks = 0
        show(function()
          return ui.div({{ style = {{ size_full = true, flex = true, flex_col = true }} }}, {{
            ui.div({{ style = {{ h = '4px', w = 10 + ticks, bg = 0x333333 }} }}),
            Form({{}}, {{ cached = {{ w = 'full', h = '190px' }} }}),
          }})
        end)
        function tick() ticks = ticks + 1 gpui.api.notify(win) end"
    ));
    check(&mut vcx);
    let mut steps = |step: &mut dyn FnMut(&mut VisualTestContext)| {
        step(&mut vcx);
        check(&mut vcx);
        exec(&rt, &mut vcx, "tick()");
        check(&mut vcx);
    };
    steps(&mut |vcx| click(vcx, "check"));
    steps(&mut |vcx| vcx.simulate_keystrokes("tab"));
    steps(&mut |vcx| vcx.simulate_keystrokes("tab down"));
    steps(&mut |vcx| {
        let b = bounds(vcx, "slide");
        press(vcx, b.center());
        move_to(vcx, point(b.right(), px(0.)), Some(MouseButton::Left));
    });
    // The listeners of a reused frame know about the drag.
    steps(&mut |vcx| {
        let b = bounds(vcx, "slide");
        move_to(vcx, b.center(), Some(MouseButton::Left));
        release(vcx, b.center());
    });
    steps(&mut |vcx| {
        let at = bounds(vcx, "button").center();
        move_to(vcx, at, None);
        vcx.executor().advance_clock(Duration::from_millis(600));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tooltip").is_some());
    });
    let state: (bool, String, i64) = eval(&rt, "return form.on, form.plan, form.volume");
    assert_eq!(state, (true, "b".into(), 50));
    exec(&rt, &mut vcx, "gpui.theme.set_appearance('dark')");
    check(&mut vcx);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn widgets_work_in_list_rows() {
    let (rt, mut vcx) = open(
        r#"
        checked = {}
        show(function()
          return ui.list({ id = "list", count = 1000, item_height = "24px", style = { size_full = true },
            render_item = function(i)
              return ui.div({ style = { flex = true } }, {
                ui.checkbox({ id = "row" .. i, label = "Row " .. i, checked = checked[i],
                              on_change = function(on) checked[i] = on log(i, on) end }),
                ui.slider({ value = i % 100 }), ui.progress(),
              })
            end })
        end)
        "#,
    );
    click(&mut vcx, "row3");
    exec(&rt, &mut vcx, "gpui.api.scroll_to(win, 'list', 500)");
    click(&mut vcx, "row500");
    exec(&rt, &mut vcx, "gpui.api.scroll_to(win, 'list', 1)");
    click(&mut vcx, "row3");
    assert_eq!(log(&rt), ["3 true", "500 true", "3 false"]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn widgets_survive_a_hot_reload() {
    let dir = TempDir::new("widgets-reload");
    let source = |label: &str| {
        format!(
            "return {{ view = function()
               return gpui.ui.button({{ id = 'b', label = '{label}', on_click = function() log('{label}') end }})
             end }}"
        )
    };
    let path = dir.write("lua/part.lua", &source("one"));
    let (rt, mut vcx) = open("show(function() return part and part.view() end)");
    crate::plugin::set_runtime_paths(rt.lua(), vec![dir.path().to_path_buf()]);
    exec(
        &rt,
        &mut vcx,
        "part = require('part') gpui.api.focus(win, 'b')",
    );
    tap(&mut vcx, "enter");
    dir.write("lua/part.lua", &source("two"));
    vcx.update(|_, cx| rt.reload_target(Target::Changed(vec![path]), cx));
    vcx.run_until_parked();
    tap(&mut vcx, "enter");
    assert_eq!(log(&rt), ["one", "two"], "it kept the focus");
    assert_eq!(take_reported(), NONE);
}
