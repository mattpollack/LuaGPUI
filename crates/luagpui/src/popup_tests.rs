//! Headless tests of what floats over a window: the `popup` and `context_menu`
//! options, `gpui.menu.popup`, `gpui.ui.menu_button`, `dropdown` and `dialog`.

use std::time::Duration;

use gpui::{Modifiers, MouseButton, Pixels, Point, VisualTestContext, point, px};

use crate::cached_tests::check;
use crate::host_tests::TempDir;
use crate::overlay::{Kind, kinds};
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{eval, exec, log};
use crate::widgets_tests::{bounds, click, move_to, open, press, release, tap};

const NONE: [&str; 0] = [];

fn layers(rt: &Runtime) -> Vec<Kind> {
    kinds(rt, 1)
}

fn right_click(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
}

/// The middle of a row of the menu of `level`, from 1. Only for menus without
/// separators above it.
fn item(vcx: &mut VisualTestContext, level: &'static str, row: usize) -> Point<Pixels> {
    let panel = bounds(vcx, level);
    point(
        panel.center().x,
        panel.top() + px(5. + 26. * (row as f32 - 0.5)),
    )
}

fn click_at(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    press(vcx, at);
    release(vcx, at);
}

/// A button that opens a popup with an input and a button in it.
const POPUP: &str = r#"
    opened = false
    function toggle(open) opened = open; gpui.api.notify(win) end
    function owner(extra)
      local popup = opened and {
        content = ui.div({ id = "content", style = { w = "80px", h = "40px" } }, {
          ui.input({ id = "inside" }),
          ui.button({ id = "ok", label = "OK", on_click = function() log("ok") end }),
        }),
        on_close = function(reason) log("close", reason) opened = false end,
      }
      for k, v in pairs(popup and extra or {}) do popup[k] = v end
      return ui.button({ id = "owner", label = "Owner", popup = popup, style = { w = "100px" },
                         on_click = function() opened = true end })
    end
"#;

#[test]
fn a_popup_opens_at_its_element_and_closes() {
    let (rt, mut vcx) = open(&format!(
        r#"{POPUP}
        show(function()
          return ui.div({{ id = "root", style = {{ size_full = true, flex = true, flex_col = true }},
                          on_mouse_down = function() log("root") end }}, {{
            owner(), ui.button({{ id = "after", label = "After" }}),
          }})
        end)
        gpui.keymap.set("global", "escape", function() log("bound") end)
        "#
    ));
    tap(&mut vcx, "tab enter");
    assert_eq!(layers(&rt), [Kind::Popup]);
    let (owner, popup) = (bounds(&mut vcx, "owner"), bounds(&mut vcx, "popup"));
    assert_eq!(popup.left(), owner.left());
    assert_eq!(popup.top(), owner.bottom() + px(4.));
    check(&mut vcx);

    // Tab stays inside, in both directions.
    vcx.simulate_keystrokes("tab x tab");
    tap(&mut vcx, "space");
    assert_eq!(log(&rt), ["ok"]);
    vcx.simulate_keystrokes("tab y shift-tab shift-tab z");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'inside')"),
        "xyz"
    );
    // Escape is the popup's, and the owner gets the focus back.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["close escape"]);
    assert_eq!(layers(&rt), []);
    assert!(vcx.debug_bounds("popup").is_none());
    vcx.simulate_keystrokes("escape");
    assert_eq!(log(&rt), ["bound"]);
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt), [Kind::Popup], "the owner has the focus");

    // A click outside does nothing else.
    click(&mut vcx, "after");
    assert_eq!(log(&rt), ["close outside"]);
    assert_eq!(layers(&rt), []);
    click(&mut vcx, "after");
    assert_eq!(log(&rt), ["root"]);

    // When the element goes, so does its popup.
    exec(&rt, &mut vcx, "toggle(true)");
    assert_eq!(layers(&rt), [Kind::Popup]);
    exec(
        &rt,
        &mut vcx,
        "owner = function() end; gpui.api.notify(win)",
    );
    assert_eq!(layers(&rt), []);
    assert_eq!(log(&rt), NONE);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_popup_closes_when_the_window_is_left() {
    let (rt, mut vcx) = open(&format!("{POPUP} show(function() return owner() end)"));
    click(&mut vcx, "owner");
    assert_eq!(layers(&rt), [Kind::Popup]);
    vcx.deactivate_window();
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["close inactive"]);
    assert_eq!(layers(&rt), []);
}

#[test]
fn popups_stay_in_the_window_and_are_not_clipped() {
    let (rt, mut vcx) = open(&format!(
        r#"{POPUP}
        extra = {{}}
        show(function()
          return ui.div({{ style = {{ size_full = true, flex = true, flex_col = true, justify_end = true, items_end = true }} }}, {{
            ui.div({{ style = {{ h = "40px", overflow_y_scroll = true }} }}, {{ owner(extra) }}),
          }})
        end)
        toggle(true)
        "#
    ));
    let (owner, popup) = (bounds(&mut vcx, "owner"), bounds(&mut vcx, "popup"));
    assert_eq!(popup.bottom(), owner.top() - px(4.), "flipped");
    assert!(popup.right() <= px(300.), "shifted");
    assert!(popup.size.height > px(40.));
    click(&mut vcx, "ok");
    assert_eq!(log(&rt), ["ok"]);
    exec(
        &rt,
        &mut vcx,
        "extra = { side = 'top', align = 'end' }; toggle(true)",
    );
    assert_eq!(
        bounds(&mut vcx, "popup").right(),
        bounds(&mut vcx, "owner").right()
    );
    exec(&rt, &mut vcx, "extra = { x = 30, y = 20 }; toggle(true)");
    assert_eq!(bounds(&mut vcx, "popup").origin, point(px(30.), px(20.)));
    exec(
        &rt,
        &mut vcx,
        "extra = { side = 'left', align = 'center' }; toggle(true)",
    );
    assert_eq!(
        bounds(&mut vcx, "popup").right(),
        bounds(&mut vcx, "owner").left() - px(4.)
    );
    // Larger than the window: it scrolls.
    exec(
        &rt,
        &mut vcx,
        "extra = { content = ui.div({ style = { h = '900px', w = '900px' } }) }; toggle(true)",
    );
    let popup = bounds(&mut vcx, "popup");
    assert!(
        popup.top() >= px(8.) && popup.bottom() <= px(192.),
        "{popup:?}"
    );
    assert!(
        popup.left() >= px(8.) && popup.right() <= px(292.),
        "{popup:?}"
    );
    assert_eq!(take_reported(), NONE);
}

#[test]
fn popup_focus() {
    let (rt, mut vcx) = open(&format!(
        r#"{POPUP}
        extra = {{ focus = "inside" }}
        show(function() return ui.div({{}}, {{ ui.input({{ id = "name" }}), owner(extra) }}) end)
        gpui.api.focus(win, "name")
        "#
    ));
    exec(&rt, &mut vcx, "toggle(true)");
    vcx.simulate_keystrokes("a b");
    let value = |id: &str| eval::<String>(&rt, &format!("return gpui.api.get_value(win, '{id}')"));
    assert_eq!((value("inside"), value("name")), ("ab".into(), "".into()));
    vcx.simulate_keystrokes("escape c");
    assert_eq!(value("name"), "c");
    // With `focus = false`, typing goes on where it was: suggestions, say.
    exec(&rt, &mut vcx, "extra = { focus = false }; toggle(true)");
    vcx.simulate_keystrokes("d");
    assert_eq!(value("name"), "cd");
    assert_eq!(layers(&rt), [Kind::Popup]);
    vcx.simulate_keystrokes("escape e");
    assert_eq!(value("name"), "cde");
    assert_eq!(layers(&rt), []);
    // The app moves the focus as it closes: that counts.
    exec(
        &rt,
        &mut vcx,
        "extra = { focus = 'inside', on_close = function() opened = false gpui.api.focus(win, 'owner') end }; toggle(true)",
    );
    vcx.simulate_keystrokes("escape f");
    assert_eq!(value("name"), "cde");
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt), [Kind::Popup]);
    assert_eq!(take_reported(), NONE);
}

/// From a component, a cached one, and a list row: all of them keep state of their
/// own, and gpui may not draw them again.
#[test]
fn popups_in_components_and_rows() {
    let (rt, mut vcx) = open(
        r#"
        Owner = gpui.component({
          name = "Owner",
          init = function() return { open = false } end,
          render = function(self, props)
            return ui.button({
              id = props.id, label = tostring(self.open), style = { w = "100px" },
              on_click = function() self:set({ open = true }) end,
              popup = self.open and {
                content = ui.button({ id = "in_" .. props.id, label = "x", on_click = function()
                  log("in", props.id)
                end }),
                on_close = function(reason) log(props.id, reason) self:set({ open = false }) end,
              },
            })
          end,
        })
        count, row_open = 20, nil
        show(function()
          return ui.div({ style = { size_full = true, flex = true, flex_col = true } }, {
            Owner({ id = "plain" }),
            Owner({ id = "cached" }, { cached = { w = "full", h = "32px" } }),
            ui.list({ id = "list", count = count, item_height = 6, style = { h = "60px" }, render_item = function(i)
              return ui.div({ id = "row" .. i, on_click = function() row_open = i end,
                popup = row_open == i and {
                  content = ui.div({ id = "row_popup" }, "row " .. i),
                  on_close = function() row_open = nil end,
                } }, "row " .. i)
            end }),
          })
        end)
        "#,
    );
    for (id, inner) in [("plain", "in_plain"), ("cached", "in_cached")] {
        click(&mut vcx, id);
        check(&mut vcx);
        let (owner, popup) = (bounds(&mut vcx, id), bounds(&mut vcx, "popup"));
        assert_eq!(popup.top(), owner.bottom() + px(4.), "{id}");
        click(&mut vcx, inner);
        assert_eq!(log(&rt), [format!("in {id}")]);
        check(&mut vcx);
        vcx.simulate_keystrokes("escape");
        assert_eq!(log(&rt), [format!("{id} escape")]);
        assert_eq!(layers(&rt), []);
        check(&mut vcx);
    }
    click(&mut vcx, "row2");
    assert!(vcx.debug_bounds("row_popup").is_some());
    check(&mut vcx);
    // Its row scrolls away.
    exec(&rt, &mut vcx, "gpui.api.scroll_to(win, 'list', 20)");
    assert_eq!(layers(&rt), []);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_popup_in_a_popup() {
    let (rt, mut vcx) = open(
        r#"
        a, b = false, false
        show(function()
          return ui.button({ id = "a", label = "a", on_click = function() a = true end, popup = a and {
            content = ui.button({ id = "b", label = "b", on_click = function() b = true end, popup = b and {
              content = ui.div({ id = "c" }, "c"),
              on_close = function(reason) log("b", reason) b = false end,
            } }),
            on_close = function(reason) log("a", reason) a = false end,
          } })
        end)
        "#,
    );
    tap(&mut vcx, "tab enter tab enter");
    assert_eq!(layers(&rt), [Kind::Popup, Kind::Popup]);
    assert!(vcx.debug_bounds("c").is_some());
    vcx.simulate_keystrokes("escape");
    assert_eq!(log(&rt), ["b escape"]);
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt).len(), 2, "b has the focus again");
    // The outer one goes, and the inner one with it, although it is on top.
    exec(&rt, &mut vcx, "a = false; gpui.api.notify(win)");
    assert_eq!(layers(&rt), []);
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt).len(), 2);
    // Both at once.
    exec(&rt, &mut vcx, "a, b = false, false; gpui.api.notify(win)");
    assert_eq!(layers(&rt), []);
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt).len(), 1, "a has the focus again");
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_picker_and_a_popup() {
    let (rt, mut vcx) = open(&format!(
        r#"{POPUP}
        show(function() return owner() end)
        toggle(true)
        "#
    ));
    exec(
        &rt,
        &mut vcx,
        "gpui.ui.select({ 'one', 'two' }, {}, function(item) log('chose', item) end)",
    );
    assert_eq!(layers(&rt), [Kind::Popup, Kind::Picker]);
    vcx.simulate_keystrokes("t enter");
    assert_eq!(log(&rt), ["chose two"], "only the top one gets the keys");
    assert_eq!(layers(&rt), [Kind::Popup]);
    vcx.simulate_keystrokes("escape");
    assert_eq!(log(&rt), ["close escape"]);
    assert_eq!(take_reported(), NONE);
}

const MENU: &str = r#"
    items = {
      { label = "Open", rhs = function(w) log("open", w == win) end },
      { label = "Off", disabled = true, rhs = function() log("off") end },
      { label = "More", items = {
        { label = "Copy path", rhs = function() log("copy path") end },
        { label = "Deeper", items = { { label = "Deepest", rhs = "Deepest a b" } } },
      } },
      { label = "On", checked = true, rhs = function() log("on") error("oops") end },
    }
    gpui.api.create_user_command("Deepest", function(ev) log("deepest", ev.args) end)
"#;

#[test]
fn a_context_menu_by_mouse() {
    let (rt, mut vcx) = open(&format!(
        r#"{MENU}
        show(function()
          return ui.div({{ style = {{ size_full = true }}, on_mouse_down = function(ev) log("around", ev.button) end }}, {{
            ui.div({{ id = "a", context_menu = items, style = {{ size = "60px" }},
                      on_click = function() log("click") end }}),
            ui.div({{ id = "b", style = {{ size = "60px" }}, context_menu = function(ev)
              log("asked", ev.x)
              return ev.x > 30 and items
            end }}),
          }})
        end)
        "#
    ));
    let at = bounds(&mut vcx, "a").center();
    right_click(&mut vcx, at);
    assert_eq!(layers(&rt), [Kind::Menu]);
    assert_eq!(log(&rt), NONE, "the elements around don't get it");
    assert_eq!(bounds(&mut vcx, "gpui.menu.1").origin, at);
    check(&mut vcx);
    // A disabled item does nothing; the menu stays.
    let off = item(&mut vcx, "gpui.menu.1", 2);
    click_at(&mut vcx, off);
    assert_eq!(layers(&rt), [Kind::Menu]);
    let first = item(&mut vcx, "gpui.menu.1", 1);
    click_at(&mut vcx, first);
    assert_eq!(log(&rt), ["open true"]);
    assert_eq!(layers(&rt), []);

    // A click outside only closes it.
    right_click(&mut vcx, at);
    click_at(&mut vcx, point(px(250.), px(5.)));
    assert_eq!((layers(&rt), log(&rt)), (vec![], vec![]));

    // Submenus open under the mouse, after a while.
    right_click(&mut vcx, at);
    let more = item(&mut vcx, "gpui.menu.1", 3);
    move_to(&mut vcx, more, None);
    assert!(vcx.debug_bounds("gpui.menu.2").is_none());
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let parent = bounds(&mut vcx, "gpui.menu.1");
    let submenu = bounds(&mut vcx, "gpui.menu.2");
    assert!(
        submenu.left() > parent.left() + px(50.) && submenu.right() <= px(292.),
        "{submenu:?}"
    );
    let copy = item(&mut vcx, "gpui.menu.2", 1);
    move_to(&mut vcx, copy, None);
    check(&mut vcx);
    click_at(&mut vcx, copy);
    assert_eq!(log(&rt), ["copy path"]);
    assert_eq!(layers(&rt), []);

    // A function can say no; then the event goes on.
    let b = bounds(&mut vcx, "b").origin;
    right_click(&mut vcx, b + point(px(10.), px(10.)));
    assert_eq!(log(&rt), ["asked 10", "around right"]);
    right_click(&mut vcx, b + point(px(40.), px(10.)));
    assert_eq!(log(&rt), ["asked 40"]);
    assert_eq!(layers(&rt), [Kind::Menu]);
    vcx.simulate_keystrokes("escape");

    // ctrl-click, on macOS.
    if cfg!(target_os = "macos") {
        vcx.simulate_click(at, Modifiers::control());
        vcx.run_until_parked();
        assert_eq!(layers(&rt), [Kind::Menu]);
        assert_eq!(log(&rt), NONE, "is no click");
    }
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_menu_by_keyboard() {
    let (rt, mut vcx) = open(&format!(
        r#"{MENU}
        show(function()
          return ui.div({{ id = "root", focusable = true, style = {{ size_full = true }},
                          on_key_down = function(ev) log("key", ev.key) end }})
        end)
        gpui.api.focus(win, "root")
        gpui.keymap.set("global", "down", function() log("bound") end)
        function open() gpui.menu.popup(items, {{ x = 20, y = 10 }}) end
        "#
    ));
    exec(&rt, &mut vcx, "open()");
    assert_eq!(
        bounds(&mut vcx, "gpui.menu.1").origin,
        point(px(20.), px(10.))
    );
    vcx.simulate_keystrokes("down down right down right");
    assert!(vcx.debug_bounds("gpui.menu.3").is_some());
    check(&mut vcx);
    vcx.simulate_keystrokes("left");
    assert!(vcx.debug_bounds("gpui.menu.3").is_none());
    vcx.simulate_keystrokes("enter enter");
    assert_eq!(log(&rt), ["deepest a b"]);
    assert_eq!(layers(&rt), []);
    vcx.simulate_keystrokes("x");
    assert_eq!(log(&rt), ["key x"], "the focus is back");

    // Letters, and an error, which names the item.
    exec(&rt, &mut vcx, "open()");
    vcx.simulate_keystrokes("o o enter");
    assert_eq!(log(&rt), ["on"]);
    let reported = take_reported();
    assert!(reported[0].starts_with("menu item 'On':"), "{reported:?}");
    // The other ways out.
    for key in ["escape", "tab"] {
        exec(&rt, &mut vcx, "open()");
        vcx.simulate_keystrokes(key);
        assert_eq!(layers(&rt), [], "{key}");
    }
    exec(&rt, &mut vcx, "open()");
    vcx.deactivate_window();
    vcx.run_until_parked();
    assert_eq!(layers(&rt), []);
    assert_eq!(log(&rt), NONE);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn menu_roles_and_keys_in_a_window() {
    let (rt, mut vcx) = open(
        r#"
        show(function() return ui.input({ id = "name", value = "abc", context_menu = {
          { role = "select_all" }, { role = "undo" }, "-", { label = "Go", keys = "cmd-shift-g", rhs = function() end },
        } }) end)
        gpui.api.focus(win, "name")
        "#,
    );
    let at = bounds(&mut vcx, "name").center();
    right_click(&mut vcx, at);
    vcx.simulate_keystrokes("down enter x");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'name')"),
        "x",
        "the item reached the input"
    );
    // Without an input that has the focus, there is nothing to edit.
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    exec(
        &rt,
        &mut vcx,
        "gpui.menu.popup({ { role = 'select_all' } })",
    );
    vcx.simulate_keystrokes("down enter");
    assert_eq!(layers(&rt), [Kind::Menu]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_menu_button() {
    let (rt, mut vcx) = open(&format!(
        r#"{MENU}
        show(function()
          return ui.div({{ style = {{ flex = true }} }}, {{
            ui.menu_button({{ id = "a", label = "Menu", items = items }}),
            ui.menu_button({{ id = "f", label = "Menu", items = function() return {{ items[1] }} end }}),
            ui.menu_button({{ id = "off", label = "Menu", disabled = true, items = items }}),
          }})
        end)
        "#
    ));
    click(&mut vcx, "a");
    let (button, menu) = (bounds(&mut vcx, "a"), bounds(&mut vcx, "gpui.menu.1"));
    assert_eq!(menu.top(), button.bottom() + px(4.));
    vcx.simulate_keystrokes("escape");
    exec(&rt, &mut vcx, "gpui.api.focus(win)");
    vcx.simulate_keystrokes("tab tab down down enter");
    assert_eq!(log(&rt), ["open true"]);
    click(&mut vcx, "off");
    assert_eq!(layers(&rt), []);
    assert_eq!(take_reported(), NONE);
}

const DROPDOWN: &str = r#"
    value = "b"
    options = { "a", { value = "b", label = "Banana" }, { value = "x", label = "Out", disabled = true },
                "blue", { value = 5, label = "five" } }
    function dropdown(opts)
      local all = { id = "drop", options = options, value = value, placeholder = "Choose", on_change = function(new)
        log("change", new)
        value = new
      end }
      for k, v in pairs(opts or {}) do all[k] = v end
      return ui.dropdown(all)
    end
"#;

#[test]
fn a_dropdown() {
    let (rt, mut vcx) = open(&format!(
        r#"{DROPDOWN}
        show(function() return ui.div({{ on_click = function() log("around") end }}, {{ dropdown() }}) end)
        "#
    ));
    tap(&mut vcx, "tab space");
    assert_eq!(layers(&rt), [Kind::Menu]);
    let (button, list) = (bounds(&mut vcx, "drop"), bounds(&mut vcx, "gpui.dropdown"));
    assert!(list.size.width >= button.size.width - px(10.));
    assert_eq!(list.size.height, px(5. * 26.));
    check(&mut vcx);
    // Over the disabled one.
    tap(&mut vcx, "down enter");
    assert_eq!(log(&rt), ["change blue"]);
    assert_eq!(layers(&rt), []);
    // The focus is back on it. Letters: "b" goes on from the current one.
    vcx.simulate_keystrokes("down b enter");
    assert_eq!(log(&rt), ["change b"]);
    vcx.simulate_keystrokes("up f i enter");
    assert_eq!(log(&rt), ["change 5"]);
    vcx.simulate_keystrokes("up home enter");
    assert_eq!(log(&rt), ["change a"]);
    vcx.simulate_keystrokes("up end escape");
    assert_eq!(log(&rt), NONE);
    // The current one again is no change.
    vcx.simulate_keystrokes("up enter");
    assert_eq!((log(&rt), layers(&rt)), (vec![], vec![]));

    // By mouse: the click that opens it bubbles like that on a button.
    click(&mut vcx, "drop");
    assert_eq!(log(&rt), ["around"]);
    let list = bounds(&mut vcx, "gpui.dropdown");
    let row = |n: f32| point(list.center().x, list.top() + px(26. * n - 13.));
    click_at(&mut vcx, row(3.));
    assert_eq!(layers(&rt), [Kind::Menu], "disabled");
    click_at(&mut vcx, row(2.));
    assert_eq!(log(&rt), ["change b"]);
    assert_eq!(layers(&rt), []);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_long_dropdown_scrolls_and_shows_the_current_option() {
    let (rt, mut vcx) = open(
        r#"
        options, value = {}, 50
        for i = 1, 200 do options[i] = i end
        C = gpui.component({ name = "C", init = function() return { value = 50 } end, render = function(self)
          return ui.dropdown({ id = "drop", options = options, value = self.value, on_change = function(v)
            log(v)
            self:set({ value = v })
          end })
        end })
        show(function() return C({}, { cached = { w = "full", h = 8 } }) end)
        "#,
    );
    click(&mut vcx, "drop");
    let list = bounds(&mut vcx, "gpui.dropdown");
    assert!(list.bottom() <= px(192.), "{list:?}");
    vcx.simulate_keystrokes("down down enter");
    assert_eq!(log(&rt), ["52"]);
    check(&mut vcx);
    vcx.simulate_keystrokes("up end pageup enter");
    assert_eq!(log(&rt), ["191"]);
    // The component goes, and its list.
    vcx.simulate_keystrokes("up");
    assert_eq!(layers(&rt), [Kind::Menu]);
    exec(&rt, &mut vcx, "C = function() end; gpui.api.notify(win)");
    assert_eq!(layers(&rt), []);
    assert_eq!(take_reported(), NONE);
}

const DIALOG: &str = r#"
    asked = false
    function dialog(opts)
      local all = {
        title = "Delete it?", content = ui.input({ id = "field" }),
        on_close = function(reason) log("close", reason) asked = false end,
        buttons = {
          { id = "cancel", label = "Cancel" },
          { id = "delete", label = "Delete", default = true, variant = "danger", on_click = function()
            log("delete")
            asked = false
          end },
        },
      }
      for k, v in pairs(opts or {}) do all[k] = v end
      return asked and ui.dialog(all)
    end
    show(function()
      return ui.div({ style = { size_full = true, flex = true, flex_col = true } }, {
        ui.button({ id = "ask", label = "Ask", on_click = function() asked = true end }),
        ui.button({ id = "other", label = "Other", on_click = function() log("other") end }),
        dialog(extra),
      })
    end)
"#;

#[test]
fn a_dialog() {
    let (rt, mut vcx) = open(DIALOG);
    let before = bounds(&mut vcx, "other");
    tap(&mut vcx, "tab enter");
    assert_eq!(layers(&rt), [Kind::Dialog]);
    assert_eq!(bounds(&mut vcx, "other"), before, "takes no space");
    let card = bounds(&mut vcx, "dialog");
    assert!((card.center().x - px(150.)).abs() < px(1.), "{card:?}");
    assert!((card.center().y - px(100.)).abs() < px(1.), "{card:?}");
    check(&mut vcx);

    // It is modal: clicks outside do nothing, and tab goes around in it.
    click_at(&mut vcx, point(px(2.), px(40.)));
    assert_eq!((log(&rt), layers(&rt).len()), (vec![], 1));
    tap(&mut vcx, "tab a tab space");
    assert_eq!(log(&rt), ["close button"], "input, then cancel");
    tap(&mut vcx, "enter");
    assert_eq!(layers(&rt), [Kind::Dialog], "the focus came back");

    // Enter: the default button, from an input too, but not from another button.
    tap(&mut vcx, "enter");
    assert_eq!(log(&rt), ["delete"]);
    tap(&mut vcx, "enter tab x enter");
    assert_eq!(log(&rt), ["delete"]);
    tap(&mut vcx, "enter tab tab enter");
    assert_eq!(log(&rt), ["close button"]);
    tap(&mut vcx, "enter tab tab tab enter");
    assert_eq!(log(&rt), ["delete"], "once");
    tap(&mut vcx, "enter escape");
    assert_eq!(log(&rt), ["close escape"]);
    assert_eq!(layers(&rt), []);

    // Leaving the window doesn't close it.
    tap(&mut vcx, "enter");
    vcx.deactivate_window();
    vcx.run_until_parked();
    assert_eq!(layers(&rt), [Kind::Dialog]);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_dialog_with_a_focus_a_dropdown_and_a_picker() {
    let (rt, mut vcx) = open(&format!(
        r#"{DROPDOWN}
        extra = {{ focus = "field" }}
        {DIALOG}
        asked = true
        "#
    ));
    vcx.simulate_keystrokes("h i");
    assert_eq!(
        eval::<String>(&rt, "return gpui.api.get_value(win, 'field')"),
        "hi"
    );
    exec(
        &rt,
        &mut vcx,
        "extra = { content = dropdown() }; gpui.api.notify(win)",
    );
    click(&mut vcx, "drop");
    assert_eq!(layers(&rt), [Kind::Dialog, Kind::Menu]);
    // This enter is the list's.
    tap(&mut vcx, "down enter");
    assert_eq!(log(&rt), ["change blue"]);
    assert_eq!(layers(&rt), [Kind::Dialog]);
    click(&mut vcx, "drop");
    vcx.simulate_keystrokes("escape");
    assert_eq!((log(&rt), layers(&rt)), (vec![], vec![Kind::Dialog]));
    exec(
        &rt,
        &mut vcx,
        "gpui.ui.input_prompt({ prompt = 'Name' }, function(s) log('name', s) end)",
    );
    tap(&mut vcx, "z enter");
    assert_eq!(log(&rt), ["name z"]);
    assert_eq!(layers(&rt), [Kind::Dialog]);
    assert_eq!(take_reported(), NONE);
}

/// `render` fails while something is open, and works again.
#[test]
fn an_error_in_render_under_a_popup() {
    let (rt, mut vcx) = open(&format!(
        "{POPUP} show(function() if broken then error('broken') end return owner() end)"
    ));
    click(&mut vcx, "owner");
    exec(&rt, &mut vcx, "broken = true; gpui.api.notify(win)");
    assert_eq!(take_reported().len(), 1);
    exec(&rt, &mut vcx, "broken = false; gpui.api.notify(win)");
    assert_eq!(layers(&rt), [Kind::Popup]);
    vcx.simulate_keystrokes("escape");
    assert_eq!(log(&rt), ["close escape"]);
    assert_eq!(layers(&rt), []);
    assert_eq!(take_reported(), NONE);
}

#[test]
fn a_reload_with_everything_open_is_harmless() {
    let dir = TempDir::new("reload-popups");
    let src = |tag: &str| {
        format!(
            r#"
            local ui = gpui.ui
            gpui.g.open = gpui.g.open == nil and true or gpui.g.open
            local items = {{ {{ label = "Item", rhs = function() log("{tag}") end }} }}
            win = gpui.api.open_window({{ id = "main", width = 300, height = 200, render = function()
              return ui.div({{}}, {{
                ui.menu_button({{ id = "menu", label = "{tag}", items = items }}),
                ui.dropdown({{ id = "drop", options = {{ "a", "b" }}, on_change = function(v) log("{tag}", v) end }}),
                ui.dialog({{ title = "{tag}", on_close = function() log("close {tag}") end,
                             content = ui.menu_button({{ id = "inner", label = "m", items = items }}) }}),
              }})
            end }})
            "#
        )
    };
    let path = dir.write("init.lua", &src("old"));
    let (rt, mut vcx) =
        open("function log(s, t) lines[#lines + 1] = s .. (t or '') end show(function() end)");
    let root = dir.path().to_path_buf();
    vcx.update(|_, cx| rt.exec_file(&path, cx)).unwrap();
    vcx.run_until_parked();
    let window = *vcx.windows().last().unwrap();
    let mut vcx = VisualTestContext::from_window(window, &vcx.cx);
    crate::widget_tests::activate(&mut vcx);
    assert_eq!(kinds(&rt, 2), [Kind::Dialog]);
    click(&mut vcx, "inner");
    assert_eq!(kinds(&rt, 2), [Kind::Dialog, Kind::Menu]);
    let path = dir.write("init.lua", &src("new"));
    let _ = root;
    vcx.update(|_, cx| rt.reload_target(Target::Changed(vec![path]), cx));
    vcx.run_until_parked();
    assert_eq!(kinds(&rt, 2), [Kind::Dialog, Kind::Menu], "both stay");
    vcx.simulate_keystrokes("down enter escape");
    vcx.run_until_parked();
    // The menu is the one that was opened; the dialog is the new one.
    assert_eq!(log(&rt), ["old", "close new"]);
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
        (
            "ui.div({ popup = 1 })",
            "div: opts.popup must be a table, got integer",
        ),
        (
            "ui.div({ popup = { content = 'x' } })",
            "div: opts.popup.on_close (function) is required",
        ),
        (
            "ui.div({ popup = { on_close = print } })",
            "div: opts.popup.content is required",
        ),
        (
            "ui.div({ popup = { content = 'x', on_close = print, side = 'up' } })",
            "div: opts.popup.side must be one of bottom, top, left, right, got 'up'",
        ),
        (
            "ui.div({ popup = { content = 'x', on_close = print, x = 1 } })",
            "div: opts.popup needs both x and y, or neither",
        ),
        (
            "ui.button({ label = 'x', popup = { nope = 1 } })",
            "button: opts.popup: unknown key 'nope'",
        ),
        (
            "ui.div({ context_menu = 'x' })",
            "div: opts.context_menu must be a list of items or a function, got string",
        ),
        (
            "ui.div({ context_menu = { { label = 'A' } } })",
            "div: opts.context_menu[1] (\"A\"): needs rhs, items or role",
        ),
        (
            "gpui.menu.popup({ 5 })",
            "menu.popup: items[1]: must be an item (a table) or \"-\", got integer",
        ),
        (
            "gpui.menu.popup({}, { z = 1 })",
            "menu.popup: unknown option 'z'",
        ),
        (
            "ui.menu_button({ label = 'x' })",
            "menu_button: opts.items must be a list of items or a function, got nil",
        ),
        (
            "ui.menu_button({ label = 'x', items = {}, nope = 1 })",
            "menu_button: unknown option 'nope'",
        ),
        (
            "ui.menu_button({ label = 'x', items = { {} } })",
            "menu_button: opts.items[1]: needs rhs, items or role",
        ),
        ("ui.dropdown({})", "dropdown: opts.options is required"),
        (
            "ui.dropdown({ options = { {} } })",
            "dropdown: opts.options[1].value is required",
        ),
        (
            "ui.dropdown({ options = {}, on_click = print })",
            "dropdown: unknown option 'on_click'",
        ),
        (
            "ui.dialog({ title = 'x' })",
            "dialog: opts.on_close (function) is required",
        ),
        (
            "ui.dialog({ on_close = print, on_hover = print })",
            "dialog: unknown option 'on_hover'",
        ),
        (
            "ui.dialog({ on_close = print, buttons = { { label = 'x', nope = 1 } } })",
            "dialog: opts.buttons[1]: unknown option 'nope'",
        ),
        (
            "ui.dialog({ on_close = print, buttons = { {} } })",
            "dialog: opts.buttons[1]: opts.label or opts.icon is required",
        ),
    ] {
        assert_eq!(error(code), format!("app.lua:3: {expected}"), "{code}");
    }
    assert_eq!(take_reported(), NONE);
}
