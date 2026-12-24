//! Headless tests of `layout.lua`: where `gpui.ui.row` and the others put things, in
//! a window of 300 by 200 pixels.

use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

use crate::cached_tests::check;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{eval, exec, log};
use crate::widgets_tests::{bounds, click, open};

const NONE: [&str; 0] = [];

/// Shows what the Lua expression `root` makes. `box(id, w, h)` is a box of that size,
/// in pixels, and `text(id, words)` a text with so many words that can be cut off.
fn draw(root: &str) -> (Runtime, VisualTestContext) {
    let (rt, mut vcx) = open(&format!(
        r#"
        function box(id, w, h)
          return ui.div({{ id = id, style = {{ w = w and w .. "px", h = h and h .. "px" }} }})
        end
        function text(id, words)
          return ui.div({{ id = id, style = {{ truncate = true }} }}, ("word "):rep(words))
        end
        show(function() return {root} end)
        "#
    ));
    check(&mut vcx);
    assert_eq!(take_reported(), NONE);
    (rt, vcx)
}

/// x, y, width and height, rounded.
fn at(vcx: &mut VisualTestContext, id: &'static str) -> [i32; 4] {
    let b = bounds(vcx, id);
    [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|n| f32::from(n).round() as i32)
}

#[test]
fn rows_and_columns() {
    let (_, mut vcx) = draw(
        r#"ui.column({ id = "root", fill = true, gap = 2, padding = "10px" }, {
          ui.row({ id = "row", gap = "5px" }, { box("a", 20, 40), false, box("b", 30, 20) }),
          ui.row({ id = "end", justify = "end", align = "start" }, { box("c", 20, 30), box("d", 10, 10) }),
          box("e", nil, 10),
          ui.column({ id = "small", align = "center", width = "50%", height = "30px" }, box("f", 10, 10)),
        })"#,
    );
    assert_eq!(at(&mut vcx, "root"), [0, 0, 300, 200]);
    assert_eq!(at(&mut vcx, "row"), [10, 10, 280, 40]);
    assert_eq!(at(&mut vcx, "a"), [10, 10, 20, 40]);
    assert_eq!(at(&mut vcx, "b"), [35, 20, 30, 20], "centered");
    assert_eq!(at(&mut vcx, "c"), [260, 58, 20, 30]);
    assert_eq!(at(&mut vcx, "d"), [280, 58, 10, 10]);
    assert_eq!(at(&mut vcx, "e"), [10, 96, 280, 10], "stretched");
    assert_eq!(at(&mut vcx, "small"), [10, 114, 140, 30]);
    assert_eq!(at(&mut vcx, "f"), [75, 114, 10, 10]);
}

#[test]
fn what_is_left_is_shared() {
    let (_, mut vcx) = draw(
        r#"ui.column({ fill = true }, {
          ui.row({ box("a", 20, 10), ui.spacer(), box("b", 30, 10), ui.spacer("7px"), box("c", 10, 10) }),
          ui.row({
            ui.column({ id = "one", grow = true }, text("long", 100)),
            ui.column({ id = "two", grow = 2 }, box("d", nil, 10)),
            box("e", 30, 10),
          }),
          ui.spacer(2),
          ui.divider({ id = "line" }),
          ui.row({ id = "body", grow = true, align = "stretch" }, {
            box("side", 50), ui.divider({ id = "edge" }), ui.column({ id = "main", grow = true }),
          }),
        })"#,
    );
    assert_eq!(at(&mut vcx, "a")[0], 0);
    assert_eq!(at(&mut vcx, "b")[0], 300 - 10 - 7 - 30);
    assert_eq!(at(&mut vcx, "c")[0], 290);
    // A text that is too long doesn't take the room of the others.
    assert_eq!(at(&mut vcx, "one")[2], 90);
    assert_eq!(at(&mut vcx, "long")[2], 90);
    assert_eq!(at(&mut vcx, "two")[2], 180);
    assert_eq!(at(&mut vcx, "d")[2], 180);
    assert_eq!(at(&mut vcx, "e"), [270, at(&mut vcx, "e")[1], 30, 10]);
    // The same divider lies in a column and stands in a row.
    let [x, y, w, h] = at(&mut vcx, "line");
    assert_eq!([x, w, h], [0, 300, 1]);
    let row = at(&mut vcx, "one");
    assert_eq!(y, row[1] + row[3] + 8);
    let body = at(&mut vcx, "body");
    assert_eq!(body, [0, y + 1, 300, 199 - y]);
    assert_eq!(at(&mut vcx, "side"), [0, body[1], 50, body[3]]);
    assert_eq!(at(&mut vcx, "edge"), [50, body[1], 1, body[3]]);
    assert_eq!(at(&mut vcx, "main"), [51, body[1], 249, body[3]]);
}

#[test]
fn wrapping() {
    let (_, mut vcx) = draw(
        r#"ui.column({ ui.row({ wrap = true, gap = "10px" }, {
          box("a", 140, 20), box("b", 140, 20), box("c", 140, 20),
        }) })"#,
    );
    assert_eq!(at(&mut vcx, "b"), [150, 0, 140, 20]);
    assert_eq!(at(&mut vcx, "c"), [0, 30, 140, 20]);
}

#[test]
fn grids() {
    let (_, mut vcx) = draw(
        r##"ui.column({ ui.grid({ columns = 3, gap = "15px" }, {
          text("a", 100), box("b", nil, 30), box("c", 10, 10),
          ui.div({ id = "wide", style = { col_span = 2, h = "20px" } }), box("d"),
        }) })"##,
    );
    assert_eq!(at(&mut vcx, "a")[2], 90, "equal, whatever is in them");
    assert_eq!(at(&mut vcx, "b"), [105, 0, 90, 30]);
    assert_eq!(at(&mut vcx, "c"), [210, 0, 10, 10]);
    assert_eq!(at(&mut vcx, "wide"), [0, 45, 195, 20]);
    assert_eq!(at(&mut vcx, "d"), [210, 45, 90, 20]);
}

#[test]
fn center_and_expand() {
    let (_, mut vcx) = draw(r#"ui.center(box("a", 100, 40))"#);
    assert_eq!(at(&mut vcx, "a"), [100, 80, 100, 40]);

    for small in ["fill = false", "grow = false"] {
        let (_, mut vcx) = draw(&format!(
            r#"ui.row({{ ui.center({{ id = "small", padding = "5px", {small}, box("a", 20, 10) }}) }})"#
        ));
        assert_eq!(at(&mut vcx, "small"), [0, 90, 30, 20], "{small}");
    }

    // Whatever is in it, `expand` makes it fill what is left.
    let (rt, mut vcx) = draw(
        r#"ui.column({ fill = true }, {
          box("top", nil, 40),
          ui.row({ grow = true, align = "stretch" }, {
            box("side", 100),
            ui.expand(ui.list({ id = "list", count = 1000, item_height = "20px", render_item = function(i)
              return ui.div({ id = "row" .. i, on_click = function() log(i) end }, "Row " .. i)
            end })),
          }),
          ui.center({ id = "foot", height = "20px" }, box("dot", 10, 10)),
        })"#,
    );
    assert_eq!(at(&mut vcx, "list"), [100, 40, 200, 140]);
    assert_eq!(at(&mut vcx, "row1")[2], 200);
    assert!(vcx.debug_bounds("row20").is_none(), "only what is visible");
    click(&mut vcx, "row3");
    assert_eq!(log(&rt), ["3"]);
    assert_eq!(at(&mut vcx, "foot"), [0, 180, 300, 20]);
    assert_eq!(at(&mut vcx, "dot"), [145, 185, 10, 10]);

    let (_, mut vcx) = draw(
        r#"ui.column({ fill = true, padding = "10px" }, {
          ui.expand({ grow = 3 }, ui.table({ id = "table", columns = { { key = "n" } }, rows = { { n = 1 } } })),
          ui.expand(ui.split({ id = "split", first = "a", second = "b" })),
        })"#,
    );
    // Its rows have the id of the table: they are below the header, with a margin.
    assert_eq!(at(&mut vcx, "table"), [16, 42, 268, 135 - 28 - 8]);
    assert_eq!(at(&mut vcx, "split"), [10, 145, 280, 45]);
}

#[test]
fn overlays() {
    let (rt, mut vcx) = draw(
        r#"ui.column({ fill = true, align = "start" }, {
          ui.overlay({ id = "stack", align = "bottom_right", padding = "5px" }, {
            ui.div({ id = "under", style = { w = "100px", h = "60px" }, on_click = function() log("under") end }),
            box("badge", 10, 10), false,
            ui.column({ id = "over", fill = true, align = "center" }, box("dot", 20, 20)),
          }),
          ui.overlay({ id = "wide", height = "50px", width = "full" }, { box("back"), box("middle", 20, 10) }),
        })"#,
    );
    assert_eq!(
        at(&mut vcx, "stack"),
        [0, 0, 100, 60],
        "as large as the first"
    );
    assert_eq!(at(&mut vcx, "badge"), [85, 45, 10, 10]);
    assert_eq!(at(&mut vcx, "over"), [5, 5, 90, 50]);
    assert_eq!(at(&mut vcx, "dot"), [40, 5, 20, 20]);
    assert_eq!(at(&mut vcx, "back"), [0, 60, 300, 50]);
    assert_eq!(at(&mut vcx, "middle"), [140, 80, 20, 10]);
    // The layers don't keep the mouse from what is below.
    vcx.simulate_click(point(px(20.), px(50.)), Default::default());
    assert_eq!(log(&rt), ["under"]);
}

#[test]
fn scrolling() {
    let (_, mut vcx) = draw(
        r#"ui.column({ fill = true }, {
          box("top", nil, 40),
          ui.scroll({ id = "area", gap = "10px", padding = "10px" }, {
            text("text", 100), box("a", nil, 150), box("b", nil, 150),
          }),
          box("foot", nil, 20),
        })"#,
    );
    assert_eq!(at(&mut vcx, "area"), [0, 40, 300, 140]);
    assert_eq!(at(&mut vcx, "foot"), [0, 180, 300, 20]);
    let text = at(&mut vcx, "text");
    assert!(text[3] > 10, "not squeezed: {text:?}");
    assert_eq!(text[..3], [10, 50, 280]);
    let before = at(&mut vcx, "b");
    assert_eq!(before[3], 150);
    let scroll = |vcx: &mut VisualTestContext, x: f32, y: f32| {
        vcx.simulate_event(ScrollEvent {
            position: point(px(150.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        });
        vcx.run_until_parked();
    };
    scroll(&mut vcx, 0., -1000.);
    let after = at(&mut vcx, "b");
    assert_eq!(after[1] + after[3], 170, "the padding is below the last");
    check(&mut vcx);

    // With little in it, the content is as high as the area.
    let (_, mut vcx) = draw(r#"ui.scroll({ justify = "center" }, box("a", nil, 20))"#);
    assert_eq!(at(&mut vcx, "a"), [0, 90, 300, 20]);

    let (_, mut vcx) = draw(
        r#"ui.column({ ui.scroll({ id = "bar", axis = "x", height = "50px", gap = "10px" }, {
          box("a", 200, 20), box("b", 200, 20) }) })"#,
    );
    assert_eq!(at(&mut vcx, "bar"), [0, 0, 300, 50]);
    assert_eq!(at(&mut vcx, "a"), [0, 15, 200, 20]);
    assert_eq!(at(&mut vcx, "b"), [210, 15, 200, 20]);

    let (_, mut vcx) =
        draw(r#"ui.scroll({ axis = "both" }, { box("a", 500, 20), box("b", nil, 300) })"#);
    assert_eq!(at(&mut vcx, "a"), [0, 0, 500, 20]);
    assert_eq!(at(&mut vcx, "b"), [0, 20, 500, 300]);
    scroll(&mut vcx, -1000., 0.);
    scroll(&mut vcx, 0., -1000.);
    assert_eq!(at(&mut vcx, "b"), [-200, -100, 500, 300]);
}

#[test]
fn components_and_element_options() {
    let (rt, mut vcx) = open(
        r#"
        Panel = gpui.component({ render = function(_, props)
          return ui.column({ id = props.id, grow = true, ui.div({ style = { h = "30px" } }) })
        end })
        show(function()
          return ui.row({
            id = "row", gap = 1, align = "start", on_click = function() log("click") end,
            style = { gap = "10px" },
            Panel({ key = "a", id = "a" }), Panel({ key = "b", id = "b" }),
          })
        end)
        "#,
    );
    assert_eq!(
        at(&mut vcx, "a"),
        [0, 0, 145, 30],
        "the style goes over the options"
    );
    assert_eq!(at(&mut vcx, "b"), [155, 0, 145, 30]);
    click(&mut vcx, "b");
    assert_eq!(log(&rt), ["click"]);
    check(&mut vcx);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn both_forms_make_the_same() {
    let forms = [
        r#"ui.row({ id = "row", gap = "5px" }, { box("a", 20, 20), box("b", 20, 20) })"#,
        r#"ui.row({ id = "row", gap = "5px", box("a", 20, 20), box("b", 20, 20) })"#,
        r#"ui.row({ id = "row", gap = "5px", false, box("a", 20, 20), box("b", 20, 20) })"#,
    ];
    for form in forms {
        let (_, mut vcx) = draw(&format!("ui.column({{ {form} }})"));
        assert_eq!(at(&mut vcx, "row"), [0, 0, 300, 20], "{form}");
        assert_eq!(at(&mut vcx, "b"), [25, 0, 20, 20], "{form}");
    }
    let (_, mut vcx) = draw(r#"ui.column({ ui.row("text"), ui.row(), box("a", 10, 10) })"#);
    assert!(at(&mut vcx, "a")[1] > 5);
}

#[test]
fn mistakes_are_errors_at_the_apps_line() {
    let (rt, _vcx) = open("show(function() return 'x' end)");
    let cases = [
        ("row({ gapp = 1 })", "row: unknown option 'gapp'"),
        ("row({ columns = 1 })", "row: unknown option 'columns'"),
        (
            "row({ align = 'middle' })",
            "row: opts.align must be one of start, center, end, stretch, baseline, got 'middle'",
        ),
        (
            "column({ align = 'baseline' })",
            "column: opts.align must be one of start, center, end, stretch, got 'baseline'",
        ),
        (
            "column({ gap = 'wide' })",
            "column: opts.gap must be a length, got 'wide'",
        ),
        (
            "column({ gap = 'auto' })",
            "column: opts.gap must be a length, got 'auto'",
        ),
        (
            "column({ gap = 0/0 })",
            "column: opts.gap must be a length, got nan",
        ),
        (
            "column({ padding = {} })",
            "column: opts.padding must be a length, got table",
        ),
        (
            "row({ grow = 'yes' })",
            "row: opts.grow must be true or a number, got 'yes'",
        ),
        (
            "grid({ columns = 1.5 })",
            "grid: opts.columns must be a whole number from 1, got 1.5",
        ),
        (
            "row({ nil, 'a' })",
            "row: the first child is nil (use false to leave one out)",
        ),
        (
            "row({ 'a' }, { 'b' })",
            "row: children must be in opts or in the second argument, not in both",
        ),
        (
            "row({}, { 1, {} })",
            "row: child #2: expected an element or a string, got table",
        ),
        (
            "row({ style = 1 })",
            "row: opts.style must be a style table, got number",
        ),
        ("row(true)", "row: opts must be a table, got boolean"),
        ("spacer('x')", "spacer: size must be a length, got 'x'"),
        ("divider({ axis = 'x' })", "divider: unknown option 'axis'"),
    ];
    for (code, wanted) in cases {
        let error: String = eval(
            &rt,
            &format!(
                "local f = loadstring([[local ui = gpui.ui\n\nlocal x = ui.{code}\nreturn x]], '=app.lua') \
                 local ok, e = pcall(f) return ok and 'no error' or tostring(e)"
            ),
        );
        let got = error.replace("-nan", "nan");
        assert!(
            got.contains(&format!("app.lua:3: {wanted}")),
            "{code}: {error}"
        );
    }
}

#[test]
fn many_different_styles_are_not_kept() {
    let (rt, mut vcx) =
        open("show(function() return ui.column({ id = 'c', width = (w or 10) .. 'px' }) end)");
    for w in [2100, 4200] {
        exec(
            &rt,
            &mut vcx,
            "for i = 1, 2100 do w = (w or 10) + 1 ui.column({ width = w .. 'px' }) end",
        );
        exec(&rt, &mut vcx, "gpui.schedule(function() end)");
        assert_eq!(at(&mut vcx, "c")[2], 10 + w);
    }
    assert_eq!(take_reported(), NONE);
}

fn wheel(vcx: &mut VisualTestContext, dy: f32) {
    vcx.simulate_event(ScrollEvent {
        position: point(px(150.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..Default::default()
    });
    vcx.run_until_parked();
}

/// The lower edge of an element.
fn bottom(vcx: &mut VisualTestContext, id: &'static str) -> i32 {
    let [_, y, _, h] = at(vcx, id);
    y + h
}

/// A chat over a foot. `last` is a component that grows without its parent.
const CHAT: &str = r#"
    heights, foot, stick = { 70, 90, 45 }, 20, true
    Last = gpui.component({
      render = function(self)
        grow = function(h) self:set({ h = h }) end
        return ui.div({ id = "last", style = { h = (self.h or 30) .. "px" } })
      end,
    })
    show(function()
      local rows = {}
      for i, h in ipairs(heights) do
        rows[i] = ui.div({ id = "m" .. i, style = { h = h .. "px" } })
      end
      rows[#rows + 1] = Last({ key = "last" })
      return ui.column({ fill = true }, {
        ui.scroll({ id = "chat", stick_to_end = stick }, rows),
        ui.div({ id = "foot", style = { h = foot .. "px", flex_none = true } }),
      })
    end)
    function change(f) f() gpui.api.notify(win) end
"#;

#[test]
fn a_scroll_sticks_to_its_end() {
    let (rt, mut vcx) = open(CHAT);
    let vcx = &mut vcx;
    let run = |vcx: &mut VisualTestContext, chunk: &str| {
        exec(&rt, vcx, chunk);
        check(vcx);
    };
    check(vcx);
    assert_eq!(bottom(vcx, "last"), 180, "starts at the end");
    run(vcx, "change(function() table.insert(heights, 133) end)");
    assert_eq!(bottom(vcx, "last"), 180, "a new message");
    run(vcx, "grow(75)");
    assert_eq!(at(vcx, "last"), [0, 105, 300, 75], "the last one grew");
    run(vcx, "change(function() foot = 60 end)");
    assert_eq!(bottom(vcx, "last"), 140, "less room");
    run(vcx, "change(function() foot = 20 end)");
    assert_eq!(bottom(vcx, "last"), 180, "more room");

    // Even a tiny step up lets go.
    wheel(vcx, 0.5);
    wheel(vcx, 0.5);
    assert_eq!(bottom(vcx, "last"), 181);
    wheel(vcx, 40.);
    let m1 = at(vcx, "m1");
    run(
        vcx,
        "change(function() table.insert(heights, 50) end) grow(100)",
    );
    assert_eq!(at(vcx, "m1"), m1, "the user reads something else");

    // Back at the end it holds again.
    wheel(vcx, -1000.);
    run(vcx, "change(function() table.insert(heights, 50) end)");
    assert_eq!(bottom(vcx, "last"), 180);

    // Too little to scroll, then more.
    run(vcx, "change(function() heights = {} end) grow(10)");
    assert_eq!(at(vcx, "last")[1], 0);
    run(vcx, "change(function() heights = { 500 } end)");
    assert_eq!(bottom(vcx, "last"), 180);

    // Without the option it stays where it is.
    run(
        vcx,
        "change(function() stick = false; heights = { 500, 50 } end)",
    );
    assert_eq!(bottom(vcx, "last"), 230);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn scroll_to_start_and_end() {
    let (rt, mut vcx) = open(CHAT);
    let vcx = &mut vcx;
    exec(&rt, vcx, "gpui.api.scroll_to(win, 'chat', 'start')");
    check(vcx);
    assert_eq!(at(vcx, "m1")[1], 0);
    // The end is that of the content that the same handler adds.
    exec(
        &rt,
        vcx,
        "change(function() table.insert(heights, 50) end) gpui.api.scroll_to(win, 'chat', 'end')",
    );
    check(vcx);
    assert_eq!(bottom(vcx, "last"), 180);
    assert_eq!(take_reported(), NONE);

    exec(&rt, vcx, "gpui.api.scroll_to(win, 'chat', 3)");
    let errors = take_reported();
    assert!(
        errors.len() == 1 && errors[0].contains("'chat' is not a list"),
        "{errors:?}"
    );
    let error = eval::<String>(
        &rt,
        "return tostring(select(2, pcall(gpui.api.scroll_to, win, 'chat', 'top')))",
    );
    assert!(error.contains(r#""start" or "end", got 'top'"#), "{error}");
    let error = eval::<String>(
        &rt,
        "return tostring(select(2, pcall(ui.scroll, { axis = 'x', stick_to_end = true }, {})))",
    );
    assert!(error.contains("stick_to_end"), "{error}");

    // Lists, and one that isn't there yet.
    let (rt, mut vcx) = open(
        r#"
        shown = false
        show(function()
          return shown and ui.list({
            id = "rows", count = 1000, item_height = "20px", style = { size_full = true },
            render_item = function(i) return ui.div({ id = "r" .. i }, tostring(i)) end,
          }) or ui.text("none")
        end)
        "#,
    );
    exec(
        &rt,
        &mut vcx,
        "shown = true gpui.api.notify(win) gpui.api.scroll_to(win, 'rows', 'end')",
    );
    check(&mut vcx);
    assert_eq!(at(&mut vcx, "r1000")[1], 180);
    exec(
        &rt,
        &mut vcx,
        "gpui.api.scroll_to(win, 'rows', 'start', { align = 'bottom' })",
    );
    check(&mut vcx);
    assert_eq!(at(&mut vcx, "r1")[1], 0);
    assert_eq!(take_reported(), NONE);
}
