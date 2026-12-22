//! Headless tests of `gpui.ui.tabs`, `split` and `table`.

use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, VisualTestContext, point, px};

use crate::cached_tests::check;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{eval, exec, log};
use crate::widgets_tests::{bounds, click, move_to, open, press, release, ring, tap};

const NONE: [&str; 0] = [];

fn width(vcx: &mut VisualTestContext, id: &'static str) -> f32 {
    bounds(vcx, id).size.width.into()
}

const TABS: &str = r#"
    value = "one"
    function label(id) return ui.div({ id = id }, id) end
    tabs = {
      { value = "one", label = label("one") },
      { value = "off", label = label("off"), disabled = true },
      { value = "two", label = label("two"), icon = ui.div({ style = { size = "16px" } }), tooltip = "Two" },
      { value = 3 },
    }
"#;

#[test]
fn tabs() {
    let (rt, mut vcx) = open(&format!(
        r#"{TABS}
        show(function() return ui.div({{ on_click = function() log("around") end }}, {{
          ui.tabs({{ id = "tabs", tabs = tabs, value = value, on_change = function(v) log(v) value = v end }}),
        }}) end)
        "#
    ));
    click(&mut vcx, "two");
    assert_eq!(log(&rt), ["two", "around"]);
    click(&mut vcx, "two");
    assert_eq!(log(&rt), ["around"], "it is the current one");
    click(&mut vcx, "off");
    assert_eq!(log(&rt), NONE);
    // One tab stop; the keys go over disabled tabs, and stop at the ends.
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    vcx.simulate_keystrokes("tab left right right right home end");
    assert_eq!(log(&rt), ["one", "two", "3", "one", "3"]);
    assert!(ring(&mut vcx));
    check(&mut vcx);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn closing_tabs() {
    let (rt, mut vcx) = open(&format!(
        r#"{TABS}
        tabs[1].closable = false
        show(function()
          return ui.tabs({{ id = "tabs", tabs = tabs, value = value,
            on_change = function(v) log("change", v) end, on_close = function(v) log("close", v) end }})
        end)
        "#
    ));
    let at = bounds(&mut vcx, "two").center();
    vcx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
    vcx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
    assert_eq!(log(&rt), ["close two"]);
    // The cross is behind the label: a gap, and half its size.
    let label = bounds(&mut vcx, "two");
    let cross = point(label.right() + px(6. + 9.), label.center().y);
    vcx.simulate_click(cross, Modifiers::none());
    assert_eq!(log(&rt), ["close two"], "and no change");
    let first = bounds(&mut vcx, "one");
    vcx.simulate_click(
        point(first.right() + px(5.), first.center().y),
        Modifiers::none(),
    );
    assert_eq!(log(&rt), NONE);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn many_tabs_scroll_to_the_current_one() {
    let (rt, mut vcx) = open(
        r#"
        value, tabs = 1, {}
        for i = 1, 30 do tabs[i] = { value = i, label = ui.div({ id = "tab" .. i }, "Tab " .. i) } end
        show(function() return ui.tabs({ id = "tabs", tabs = tabs, value = value, on_change = function(v) value = v end }) end)
        "#,
    );
    let visible = |vcx: &mut VisualTestContext, id: &'static str| {
        let b = bounds(vcx, id);
        b.left() >= px(0.) && b.right() <= px(300.)
    };
    assert!(!visible(&mut vcx, "tab30"));
    exec(&rt, &mut vcx, "value = 30; gpui.api.notify(win)");
    assert!(visible(&mut vcx, "tab30"));
    assert!(!visible(&mut vcx, "tab1"));
    // The user can look at others: the wheel scrolls, and a render leaves it there.
    let position = bounds(&mut vcx, "tabs").center();
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(5000.))),
        ..Default::default()
    });
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    assert!(visible(&mut vcx, "tab1"));
    assert_eq!(take_reported(), NONE);
}

#[test]
fn split_panes() {
    let (rt, mut vcx) = open(
        r#"
        size, opts = 100, {}
        show(function()
          local all = {
            id = "split", size = size, on_change = function(new) log(new) size = new end,
            first = ui.div({ id = "first", style = { size_full = true } }),
            second = ui.div({ id = "second", style = { size_full = true }, on_mouse_down = function() log("second") end }),
          }
          for k, v in pairs(opts) do all[k] = v end
          return ui.split(all)
        end)
        "#,
    );
    let grip = |vcx: &mut VisualTestContext, dx: f32| {
        // Not in its middle: the divider doesn't jump there.
        let edge = bounds(vcx, "first").right();
        let from = point(edge + px(3.), px(50.));
        press(vcx, from);
        for part in [2., 1.] {
            move_to(
                vcx,
                from + point(px(dx / part), px(0.)),
                Some(MouseButton::Left),
            );
        }
        release(vcx, from + point(px(dx), px(0.)));
    };
    assert_eq!(width(&mut vcx, "first"), 100.);
    assert_eq!(width(&mut vcx, "second"), 199., "the divider is 1 px");
    grip(&mut vcx, 40.);
    assert_eq!(log(&rt), ["120", "140"]);
    assert_eq!(width(&mut vcx, "first"), 140.);
    // The smallest sizes, 40 by default.
    grip(&mut vcx, -200.);
    assert_eq!(width(&mut vcx, "first"), 40.);
    grip(&mut vcx, 400.);
    assert_eq!(width(&mut vcx, "first"), 260.);
    log(&rt);
    vcx.simulate_keystrokes("tab left left right up");
    assert_eq!(log(&rt), ["244", "228", "244"]);
    assert!(ring(&mut vcx));

    // A share stays one.
    exec(
        &rt,
        &mut vcx,
        "size, opts = '50%', { min_first = 80, min_second = 100 }; gpui.api.notify(win)",
    );
    assert_eq!(width(&mut vcx, "first"), 150.);
    grip(&mut vcx, 30.);
    assert_eq!(log(&rt), ["55%", "60%"]);
    assert_eq!(width(&mut vcx, "first"), 180.);
    grip(&mut vcx, 90.);
    assert_eq!(width(&mut vcx, "first"), 200.);
    check(&mut vcx);
    // More than there is room for: `min_second` holds.
    exec(&rt, &mut vcx, "size = 5000; gpui.api.notify(win)");
    assert_eq!(width(&mut vcx, "first"), 200.);
    log(&rt);

    exec(
        &rt,
        &mut vcx,
        "size, opts = 60, { axis = 'column' }; gpui.api.notify(win)",
    );
    assert_eq!(bounds(&mut vcx, "first").size.height, px(60.));
    assert_eq!(width(&mut vcx, "first"), 300.);
    vcx.simulate_keystrokes("down");
    assert_eq!(log(&rt), ["76"]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn nested_and_cached_splits() {
    let (rt, mut vcx) = open(
        r#"
        local function pane(id) return ui.div({ id = id, style = { size_full = true, bg = "@surface" } }) end
        Split = gpui.component({
          name = "Split",
          init = function() return { outer = 100, inner = 50 } end,
          render = function(self)
            return ui.split({
              size = self.outer, on_change = function(v) log("outer", v) self:set({ outer = v }) end,
              first = pane("a"),
              second = ui.split({
                axis = "column", size = self.inner, on_change = function(v) log("inner", v) self:set({ inner = v }) end,
                first = pane("b"), second = pane("c"),
              }),
            })
          end,
        })
        show(function() return Split({}, { cached = { size = "full" } }) end)
        "#,
    );
    let edge = bounds(&mut vcx, "b").bottom_left() + point(px(50.), px(0.));
    press(&mut vcx, edge);
    move_to(
        &mut vcx,
        edge + point(px(0.), px(30.)),
        Some(MouseButton::Left),
    );
    release(&mut vcx, edge + point(px(0.), px(30.)));
    assert_eq!(log(&rt), ["inner 80"]);
    check(&mut vcx);
    let edge = bounds(&mut vcx, "a").top_right() + point(px(0.), px(20.));
    press(&mut vcx, edge);
    move_to(
        &mut vcx,
        edge + point(px(-20.), px(0.)),
        Some(MouseButton::Left),
    );
    release(&mut vcx, edge + point(px(-20.), px(0.)));
    assert_eq!(log(&rt), ["outer 80"]);
    check(&mut vcx);
    assert_eq!(bounds(&mut vcx, "a").size, gpui::size(px(80.), px(200.)));
    assert_eq!(bounds(&mut vcx, "b").size, gpui::size(px(219.), px(80.)));
    assert_eq!(take_reported(), NONE);
}

const TABLE: &str = r#"
    rows, selected, sort = {}, nil, nil
    for i = 1, 100 do rows[i] = { name = "file " .. i, size = i } end
    columns = {
      { key = "name", title = ui.div({ id = "title_name" }, "Name"), cell = function(row, i)
        built = (built or 0) + 1
        return ui.div({ id = "name" .. i }, row.name)
      end },
      { key = "size", title = ui.div({ id = "title_size" }, "Size"), width = 80, align = "right",
        cell = function(row, i) return ui.div({ id = "size" .. i }, tostring(row.size)) end },
    }
    function build(extra)
      local opts = {
        id = "table", columns = columns, rows = rows, selected = selected, sort = sort,
        on_select = function(i) log("select", i) selected = i end,
        on_activate = function(i) log("activate", i) end,
      }
      for k, v in pairs(extra or {}) do opts[k] = v end
      return ui.table(opts)
    end
"#;

fn open_table(script: &str) -> (Runtime, VisualTestContext) {
    open(&format!("{TABLE}\n{script}"))
}

#[test]
fn a_table_shows_selects_and_activates_rows() {
    let (rt, mut vcx) = open_table(
        r#"
        gpui.keymap.set("Rows", "end", function() log("bound") end)
        show(function() return build({ key_context = "Rows" }) end)
        "#,
    );
    assert!(eval::<i64>(&rt, "return built") < 20, "not all of the rows");
    let (title, cell) = (bounds(&mut vcx, "title_size"), bounds(&mut vcx, "size1"));
    assert_eq!(cell.right(), px(300. - 6. - 8.));
    assert_eq!(title.right(), cell.right(), "aligned");
    assert_eq!(
        bounds(&mut vcx, "title_name").left(),
        bounds(&mut vcx, "name1").left()
    );
    let rows = bounds(&mut vcx, "name2").top() - bounds(&mut vcx, "name1").top();
    assert_eq!(rows, px(28.));

    click(&mut vcx, "name2");
    assert_eq!(log(&rt), ["select 2"]);
    click(&mut vcx, "name2");
    assert_eq!(log(&rt), NONE);
    let at = bounds(&mut vcx, "size3").center();
    for count in [1, 2] {
        vcx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: count,
            ..Default::default()
        });
        vcx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count: count,
            ..Default::default()
        });
    }
    assert_eq!(log(&rt), ["select 3", "activate 3"]);
    // The click gave it the focus.
    vcx.simulate_keystrokes("up enter home up");
    assert_eq!(log(&rt), ["select 2", "activate 2", "select 1"]);
    // 200 high, less the header: 6 rows, and one stays in view.
    vcx.simulate_keystrokes("pagedown pagedown pageup");
    assert_eq!(log(&rt), ["select 6", "select 11", "select 6"]);
    vcx.simulate_keystrokes("end");
    assert_eq!(log(&rt), ["bound"], "the app's keys come first");
    exec(&rt, &mut vcx, "selected = 90; gpui.api.notify(win)");
    assert!(vcx.debug_bounds("name90").is_some(), "scrolled there");
    check(&mut vcx);
    exec(
        &rt,
        &mut vcx,
        "gpui.api.scroll_to(win, 'table', 50, { align = 'top' })",
    );
    assert!(vcx.debug_bounds("name50").is_some());
    assert_eq!(take_reported(), NONE);
}

#[test]
fn sorting_and_resizing_a_table() {
    let (rt, mut vcx) = open_table(
        r#"
        show(function()
          return build({
            on_sort = function(key, desc) log(key, desc) sort = { key = key, desc = desc } end,
            on_resize = function(key, w) log(key, w) for _, c in ipairs(columns) do
              if c.key == key then c.width = w end
            end end,
          })
        end)
        "#,
    );
    click(&mut vcx, "title_name");
    click(&mut vcx, "title_name");
    click(&mut vcx, "title_name");
    click(&mut vcx, "title_size");
    assert_eq!(
        log(&rt),
        ["name false", "name true", "name false", "size false"]
    );
    // The flexible column gets a width: 300 less the padding and the other one.
    let title = bounds(&mut vcx, "title_name");
    let edge = point(px(6. + 208. - 3.), title.center().y);
    press(&mut vcx, edge);
    move_to(
        &mut vcx,
        edge - point(px(50.), px(0.)),
        Some(MouseButton::Left),
    );
    move_to(
        &mut vcx,
        edge - point(px(500.), px(0.)),
        Some(MouseButton::Left),
    );
    release(&mut vcx, edge);
    assert_eq!(log(&rt), ["name 158", "name 40"], "and no sorting");
    check(&mut vcx);
    let cell = bounds(&mut vcx, "size1");
    assert_eq!(cell.right(), px(6. + 40. + 80. - 8.));
    assert_eq!(take_reported(), NONE);
}

#[test]
fn table_rows_take_options() {
    let (rt, mut vcx) = open_table(
        r#"
        C = gpui.component({ name = "C", render = function()
          return build({
            row_options = function(row, i)
              return i ~= 2 and {
                tooltip = "tip",
                on_click = function(ev) log("own") if i == 3 then ev:stop_propagation() end end,
                context_menu = { { label = "Delete", rhs = function() log("delete", row.name) end } },
              } or nil
            end,
          })
        end })
        show(function() return C({}, { cached = { size = "full" } }) end)
        "#,
    );
    click(&mut vcx, "name1");
    click(&mut vcx, "name2");
    click(&mut vcx, "name3");
    assert_eq!(log(&rt), ["own", "select 1", "select 2", "own"]);
    let at = bounds(&mut vcx, "size4").center();
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down enter");
    assert_eq!(log(&rt), ["delete file 4"]);
    check(&mut vcx);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_huge_and_an_empty_table() {
    let (rt, mut vcx) = open_table(
        r#"
        count = 100000
        show(function()
          return build({ rows = false, count = count, get_row = function(i) return { name = "r", size = i } end,
                         empty = ui.div({ id = "empty" }, "Nothing here") })
        end)
        "#,
    );
    // `rows = false` isn't allowed: options are checked.
    assert!(take_reported()[0].contains("table: opts.rows must be a table, got boolean"));
    exec(
        &rt,
        &mut vcx,
        "local b = build; rows = nil; build = function(o) o.rows = nil return b(o) end; gpui.api.notify(win)",
    );
    exec(&rt, &mut vcx, "selected = 100000; gpui.api.notify(win)");
    assert!(vcx.debug_bounds("size100000").is_some());
    assert!(eval::<i64>(&rt, "return built") < 60);
    exec(&rt, &mut vcx, "count = 0; gpui.api.notify(win)");
    assert!(vcx.debug_bounds("empty").is_some());
    tap(&mut vcx, "tab down enter");
    assert_eq!(log(&rt), NONE);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn mistakes_are_reported_at_the_apps_line() {
    let (rt, _vcx) = open("show(function() end)");
    let error = |code: &str| -> String {
        let chunk = format!(
            "local ui = gpui.ui\nlocal ok, e = pcall(function()\n{code}\nend)\nreturn ok and 'no error' or tostring(e)"
        );
        let e: String = rt.lua().load(chunk).set_name("@app.lua").eval().unwrap();
        let e = e.lines().next().unwrap();
        e.trim_start_matches("runtime error: ").to_string()
    };
    for (code, expected) in [
        ("ui.tabs({})", "tabs: opts.tabs is required"),
        (
            "ui.tabs({ tabs = { 'a' } })",
            "tabs: opts.tabs[1] must be a table, got string",
        ),
        (
            "ui.tabs({ tabs = { {} } })",
            "tabs: opts.tabs[1].value is required",
        ),
        (
            "ui.tabs({ tabs = { { value = 1, x = 1 } } })",
            "tabs: opts.tabs[1]: unknown key 'x'",
        ),
        (
            "ui.tabs({ tabs = { { value = 1, icon = 'no.svg' } } })",
            "tabs: file not found: no.svg",
        ),
        (
            "ui.split({ size = 'x' })",
            "split: opts.size must be a number of pixels or a string like \"40%\", got 'x'",
        ),
        (
            "ui.split({ axis = 'x' })",
            "split: opts.axis must be one of row, column, got 'x'",
        ),
        ("ui.split({ frist = 'x' })", "split: unknown option 'frist'"),
        ("ui.table({})", "table: opts.columns is required"),
        (
            "ui.table({ columns = { { key = 'a' } } })",
            "table: opts.rows is required (or count and get_row)",
        ),
        (
            "ui.table({ columns = { { key = 'a', width = 'x' } } })",
            "table: opts.columns[1].width must be a number, got 'x'",
        ),
        (
            "ui.table({ columns = { { title = 'a' } } })",
            "table: opts.columns[1] needs key or cell",
        ),
        (
            "ui.table({ columns = { { key = 'a', nope = 1 } } })",
            "table: opts.columns[1]: unknown key 'nope'",
        ),
        (
            "ui.table({ columns = { { key = 'a' } }, rows = {}, selected = 'x' })",
            "table: opts.selected must be a number, got string",
        ),
    ] {
        assert_eq!(error(code), format!("app.lua:3: {expected}"), "{code}");
    }
    assert_eq!(take_reported(), NONE);
}
