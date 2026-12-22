//! Headless tests of the menu bar. gpui's test platform keeps the menus but
//! shows none, and presses no key equivalents: choosing an item is sending its
//! action, as macOS does. It panics on hide, minimize and zoom.

use gpui::{ClipboardItem, OwnedMenuItem, TestAppContext, VisualTestContext};

use crate::host_tests::TempDir;
use crate::input::Edit;
use crate::menu::{Shown, applied, install_default};
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};
use crate::widget_tests::{activate, eval, exec, log, open, value};

/// Chooses an item of the menu bar. `false` if macOS would show it greyed out.
fn choose(cx: &mut TestAppContext, name: &str) -> bool {
    fn find(items: &[OwnedMenuItem], wanted: &str) -> Option<Box<dyn gpui::Action>> {
        items.iter().find_map(|item| match item {
            OwnedMenuItem::Action { name, action, .. } if name == wanted => {
                Some(action.boxed_clone())
            }
            OwnedMenuItem::Submenu(menu) => find(&menu.items, wanted),
            _ => None,
        })
    }
    let enabled = cx.update(|cx| {
        let menus = cx.get_menus().unwrap();
        let action = menus.iter().find_map(|menu| find(&menu.items, name));
        let action = action.unwrap_or_else(|| panic!("no item {name}"));
        let enabled = cx.is_action_available(action.as_ref());
        if enabled {
            cx.dispatch_action(action.as_ref());
        }
        enabled
    });
    cx.run_until_parked();
    enabled
}

/// The menu bar in one line a menu: `File: New [cmd-n], -, Wrap *, Old (off)`.
fn bar(rt: &Runtime) -> Vec<String> {
    fn items(shown: &[Shown]) -> String {
        let names = shown.iter().map(|item| match item {
            Shown::Separator => "-".to_string(),
            Shown::Menu { label, items: sub } => format!("{label} {{{}}}", items(sub)),
            Shown::Item {
                label,
                keys,
                checked,
                disabled,
                ..
            } => {
                let keys = keys.as_ref().map(|k| format!(" [{k}]"));
                let checked = if *checked { " *" } else { "" };
                let disabled = if *disabled { " (off)" } else { "" };
                format!("{label}{}{checked}{disabled}", keys.unwrap_or_default())
            }
        });
        names.collect::<Vec<_>>().join(", ")
    }
    let shown = applied(rt.lua());
    let line = |menu: &Shown| match menu {
        Shown::Menu { label, items: list } => format!("{label}: {}", items(list)),
        other => panic!("not a menu: {other:?}"),
    };
    shown.iter().map(line).collect()
}

fn error(rt: &Runtime, chunk: &str) -> String {
    let chunk = rt.lua().load(chunk).set_name("=user");
    chunk.exec().unwrap_err().to_string()
}

const WINDOW: &str = "show(function() return 'x' end)\n";

fn app(script: &str) -> (Runtime, VisualTestContext) {
    take_reported();
    let (rt, mut vcx) = open(&format!("{WINDOW}{script}"));
    activate(&mut vcx);
    log(&rt);
    (rt, vcx)
}

#[test]
fn items_run_functions_and_commands() {
    let (rt, mut vcx) = app(r#"
        gpui.api.create_user_command("Open", function(ev) log("open", ev.args) end)
        gpui.menu.set({
          { label = "App", items = { { role = "quit" } } },
          { label = "File", items = {
            { label = "New", rhs = function(win) log("new", win) end },
            { label = "Open", rhs = "Open a b.txt" },
            "-",
            false,
            { label = "More", items = {
              { label = "Quiet", rhs = function() log("quiet") return false end },
              { label = "Broken", rhs = function() error("oops") end },
              { label = "Missing", rhs = "Nope" },
            } },
          } },
        })
    "#);
    assert_eq!(
        bar(&rt),
        [
            "App: Quit [secondary-q]",
            "File: New, Open, -, More {Quiet, Broken, Missing}"
        ]
    );
    let renders = |rt: &Runtime| eval::<i64>(rt, "return renders");
    let before = renders(&rt);
    assert!(choose(&mut vcx, "New"));
    assert!(renders(&rt) > before, "re-renders");
    assert!(choose(&mut vcx, "Open"));
    assert_eq!(log(&rt), ["new 1", "open a b.txt"]);

    let before = renders(&rt);
    assert!(choose(&mut vcx, "Quiet"));
    assert_eq!(renders(&rt), before, "false: nothing changed");
    assert!(choose(&mut vcx, "Broken") && choose(&mut vcx, "Missing"));
    let errors = take_reported();
    assert!(errors[0].contains("menu item 'Broken'") && errors[0].contains("oops"));
    assert!(errors[0].contains("stack traceback"), "{errors:?}");
    assert!(errors[1].contains("unknown command 'Nope'"), "{errors:?}");

    // Setting them again replaces them.
    let set = "gpui.menu.set({ { label = 'Only', items = {} } })";
    exec(&rt, &mut vcx, set);
    assert_eq!(bar(&rt), ["Only: "]);
}

#[test]
fn a_menu_works_without_a_window() {
    // Not activated: the test platform keeps a closed window as the active one.
    let script = r#"
        gpui.menu.set({ { label = "File", items = {
          { label = "New", rhs = function(win)
            log("new", win)
            gpui.api.open_window({ render = function() return "second" end })
          end },
          { role = "close" },
          { role = "copy" },
        } } })
    "#;
    let (rt, mut vcx) = open(&format!("{WINDOW}{script}"));
    exec(&rt, &mut vcx, "gpui.api.win_close(win)");
    assert_eq!(vcx.windows().len(), 0);
    assert!(choose(&mut vcx, "Close"), "does nothing");
    assert!(!choose(&mut vcx, "Copy"));
    assert!(choose(&mut vcx, "New"));
    assert_eq!(log(&rt), ["new nil"]);
    assert_eq!(vcx.windows().len(), 1);
    assert_eq!(take_reported(), [""; 0]);
}

#[test]
fn state_changes_later() {
    let (rt, mut vcx) = app(r#"
        gpui.menu.set({ { label = "View", id = "view", items = {
          { id = "wrap", label = "Wrap", checked = true, rhs = function() log("wrap") end },
          { id = "recent", label = "Recent", disabled = true, items = {
            { label = "a.txt", rhs = "Open a.txt" },
          } },
        } } })
    "#);
    assert_eq!(bar(&rt), ["View: Wrap *, Recent {a.txt (off)}"]);
    assert!(!choose(&mut vcx, "a.txt"), "in a disabled menu");
    exec(
        &rt,
        &mut vcx,
        r#"
        gpui.menu.update("wrap", { checked = false, disabled = true, keys = "cmd-l" })
        gpui.menu.update("recent", { disabled = false, items = {
          { label = "b.txt", rhs = function() log("b") end },
        } })
        "#,
    );
    assert_eq!(bar(&rt), ["View: Wrap [cmd-l] (off), Recent {b.txt}"]);
    assert!(!choose(&mut vcx, "Wrap"));
    assert!(choose(&mut vcx, "b.txt"));
    exec(
        &rt,
        &mut vcx,
        "gpui.menu.update('wrap', { disabled = false, label = 'Wrap Lines' })",
    );
    assert!(choose(&mut vcx, "Wrap Lines"));
    assert_eq!(log(&rt), ["b", "wrap"]);
    // The whole menu.
    exec(
        &rt,
        &mut vcx,
        "gpui.menu.update('view', { disabled = true })",
    );
    assert_eq!(
        bar(&rt),
        ["View: Wrap Lines [cmd-l] (off), Recent {b.txt (off)}"]
    );
}

#[test]
fn mistakes_name_the_item() {
    let (rt, _vcx) = app("");
    let check = |menus: &str, expected: &str| {
        let message = error(&rt, &format!("\ngpui.menu.set({menus})"));
        let expected = format!("user:2: menu.set: {expected}");
        assert!(message.contains(&expected), "{message}\nnot: {expected}");
    };
    let item = |fields: &str| format!("{{ {{ label = 'File', items = {{ '-', {fields} }} }} }}");
    let at = "menus[1] (\"File\").items[2]";
    check("nil", "menus must be a list of menus, got nil");
    check(
        "{ label = 'File' }",
        "menus: must be a list, but has the key 'label'",
    );
    check("{ '-' }", "menus[1]: must be a menu (a table), got '-'");
    check("{ {} }", "menus[1]: a menu needs items");
    check("{ { items = {} } }", "menus[1]: needs a label");
    check(
        "{ { role = 'quit' } }",
        "menus[1]: a menu of the menu bar needs items",
    );
    check(
        &item("7"),
        &format!("{at}: must be an item (a table) or \"-\", got integer"),
    );
    check(
        &item("{ label = 'Save' }"),
        &format!("{at} (\"Save\"): needs rhs, items or role"),
    );
    check(&item("{ rhs = 'Save' }"), &format!("{at}: needs a label"));
    check(
        &item("{ label = 'Save', rhs = 'Save', items = {} }"),
        &format!("{at} (\"Save\"): can't have both items and rhs"),
    );
    check(
        &item("{ label = 'Save', rhs = 1 }"),
        &format!("{at} (\"Save\"): rhs must be a function or a command name, got integer"),
    );
    check(
        &item("{ label = 'Save', rhs = 'Save', icon = 'x' }"),
        &format!("{at} (\"Save\"): unknown key 'icon'"),
    );
    check(
        &item("{ role = 'about' }"),
        &format!("{at}: role must be one of hide, "),
    );
    check(
        &item("{ label = 'Save', rhs = 'Save', checked = 'yes' }"),
        &format!("{at} (\"Save\"): checked must be a boolean, got 'yes'"),
    );
    for keys in ["s", "alt-s", "cmd-k cmd-s", "cmd-enter", "fn-cmd-s"] {
        check(
            &item(&format!("{{ label = 'Save', rhs = 'S', keys = '{keys}' }}")),
            &format!("{at} (\"Save\"): keys must be one key with cmd or ctrl, or a function key"),
        );
    }
    check(
        &item("{ label = 'Save', rhs = 'S', keys = 'hyper-s-t' }"),
        &format!("{at} (\"Save\"): keys: "),
    );
    check(
        &item("{ id = 'a', role = 'cut' }, { id = 'a', role = 'copy' }"),
        "two items have the id 'a'",
    );
    let endless = "\nlocal m = { label = 'M' } m.items = { m } gpui.menu.set({ m })";
    assert!(error(&rt, endless).contains("too many menus in each other"));
    assert!(eval::<bool>(&rt, "return gpui.menu.get() == nil"));

    let message = error(&rt, "\ngpui.menu.update('x', {})");
    assert!(message.contains("user:2: menu.update: no item has the id 'x'"));
    eval::<()>(
        &rt,
        "gpui.menu.set({ { label = 'File', items = { { id = 'x', label = 'X', rhs = 'X' } } } })",
    );
    let message = error(&rt, "gpui.menu.update('x', { items = {} })");
    assert!(message.contains("item 'x': can't have both items and rhs"));
    let message = error(&rt, "gpui.menu.update('x', { id = 'y' })");
    assert!(message.contains("item 'x': id can't be changed"));
    let message = error(&rt, "gpui.menu.default('file')");
    assert!(message.contains("menu.default: no menu 'file'"));
    // Bytes that aren't text are replaced, not an error.
    eval::<()>(
        &rt,
        "gpui.menu.set({ { label = '\\255', items = { { label = '\\255', rhs = '\\255' } } } })",
    );
}

#[test]
fn shortcuts_follow_the_bindings() {
    let (rt, mut vcx) = app(r#"
        function save() log("save") end
        gpui.menu.set({ { label = "File", items = {
          { label = "Save", rhs = save },
          { label = "Open", rhs = "Open a" },
          { label = "Find", rhs = "Find", keys = "cmd-f" },
          { role = "close" },
        } } })
    "#);
    let mut check = |chunk: &str, expected: &str| {
        exec(&rt, &mut vcx, chunk);
        assert_eq!(bar(&rt), [format!("File: {expected}")], "after {chunk}");
    };
    check("", "Save, Open, Find [cmd-f], Close [secondary-w]");
    check(
        r#"gpui.keymap.set("global", "cmd-s", save)
           gpui.keymap.set("global", "cmd-o", " Open a ")"#,
        "Save [cmd-s], Open [cmd-o], Find [cmd-f], Close [secondary-w]",
    );
    // Another command with the same name isn't the same thing.
    check(
        r#"gpui.keymap.set("global", "cmd-o", "Open b")"#,
        "Save [cmd-s], Open, Find [cmd-f], Close [secondary-w]",
    );
    // A menu would make these work where they don't apply, or while typing.
    check(
        r#"gpui.keymap.del("global", "cmd-s")
           gpui.keymap.set("Editor", "cmd-s", save)
           gpui.keymap.set("global", "ctrl-s", save, { input = false })
           gpui.keymap.set("global", "s", save)
           gpui.keymap.set("global", "ctrl-x ctrl-s", save)"#,
        "Save, Open, Find [cmd-f], Close [secondary-w]",
    );
    // The key does something else now.
    check(
        r#"gpui.keymap.set("global", "secondary-w", function() log("mine") end)
           gpui.keymap.set("global", "cmd-f", "Find")"#,
        "Save, Open, Find [cmd-f], Close",
    );
    check(
        r#"gpui.keymap.del("global", "secondary-w")"#,
        "Save, Open, Find [cmd-f], Close [secondary-w]",
    );
}

#[test]
fn keys_run_once_and_menus_bind_none() {
    let (rt, mut vcx) = app(r#"
        function save() log("save") end
        gpui.keymap.set("global", "cmd-s", save)
        gpui.menu.set({ { label = "File", items = {
          { label = "Save", rhs = save },
          { label = "Find", rhs = function() log("find") end, keys = "cmd-f" },
        } } })
    "#);
    vcx.simulate_keystrokes("cmd-s");
    assert_eq!(log(&rt), ["save"]);
    // In a window, the menu bar alone runs this key (macOS does, not gpui).
    vcx.simulate_keystrokes("cmd-f");
    assert_eq!(log(&rt), [""; 0]);
    let bindings = vcx.update(|_, cx| cx.key_bindings().borrow().bindings().count());
    assert_eq!(bindings, 1);
}

const INPUT: &str = r#"
    show(function() return gpui.ui.div({}, {
      gpui.ui.div({ id = "box", focusable = true }),
      gpui.ui.input({ id = "name", on_change = function(ev) log("change", ev.value) end }),
    }) end)
    gpui.api.focus(win, "name")
    gpui.menu.set(gpui.menu.default())
"#;

#[test]
fn the_edit_menu_edits_the_focused_input() {
    let (rt, mut vcx) = open(INPUT);
    activate(&mut vcx);
    vcx.simulate_keystrokes("a b c");
    log(&rt);
    vcx.write_to_clipboard(ClipboardItem::new_string("xyz".into()));
    assert!(choose(&mut vcx, "Paste"));
    assert_eq!(value(&rt), "abcxyz");
    assert_eq!(log(&rt), ["change abcxyz"], "once");
    assert!(choose(&mut vcx, "Undo"));
    assert_eq!(value(&rt), "abc");
    assert!(choose(&mut vcx, "Redo"));
    assert_eq!(value(&rt), "abcxyz");
    assert!(choose(&mut vcx, "Select All") && choose(&mut vcx, "Cut"));
    assert_eq!(value(&rt), "");
    let copied = |vcx: &VisualTestContext| vcx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied(&vcx).as_deref(), Some("abcxyz"));

    // The keys do the same, once.
    log(&rt);
    vcx.simulate_keystrokes("secondary-v");
    assert_eq!(log(&rt), ["change abcxyz"]);
    // The user's own binding wins.
    exec(
        &rt,
        &mut vcx,
        "gpui.keymap.set('global', 'secondary-v', function() log('mine') end)",
    );
    vcx.simulate_keystrokes("secondary-v");
    assert_eq!(log(&rt), ["mine"]);
    assert!(bar(&rt)[1].contains("Paste, "), "{:?}", bar(&rt));

    exec(&rt, &mut vcx, "gpui.api.focus(win, 'box')");
    assert!(!choose(&mut vcx, "Paste"), "no input has the focus");
    assert_eq!(value(&rt), "abcxyz");
}

#[test]
fn menus_work_while_an_overlay_is_open() {
    let (rt, mut vcx) = open(INPUT);
    activate(&mut vcx);
    exec(
        &rt,
        &mut vcx,
        r#"
        gpui.api.create_user_command("Hi", function(ev) log("hi", ev.args) end)
        local menus = gpui.menu.default()
        table.insert(menus, 2, { label = "File", items = {
          { label = "Go", rhs = function(win) log("go", win) end },
          { label = "Palette", rhs = function() gpui.palette.open() end },
        } })
        gpui.menu.set(menus)
        gpui.cmdline.open()
        "#,
    );
    vcx.write_to_clipboard(ClipboardItem::new_string("Hi you".into()));
    assert!(choose(&mut vcx, "Paste"));
    assert!(choose(&mut vcx, "Go"));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(log(&rt), ["go 1", "hi you"], "pasted in the command line");
    assert_eq!(value(&rt), "");
    assert!(choose(&mut vcx, "Palette"));
    assert_eq!(take_reported(), [""; 0]);
}

#[test]
fn edits_go_to_the_window_with_the_focus() {
    // On macOS, gpui sends actions to the main window even if a floating one
    // has the focus. Tests have to send it there themselves.
    let (rt, mut vcx) = open(INPUT);
    exec(
        &rt,
        &mut vcx,
        r#"
        panel = gpui.api.open_window({ kind = "floating", render = function()
          return gpui.ui.input({ id = "name" })
        end })
        gpui.api.focus(panel, "name")
        gpui.api.win_activate(panel)
        "#,
    );
    vcx.write_to_clipboard(ClipboardItem::new_string("xyz".into()));
    vcx.update(|window, cx| {
        let action = crate::input::EditText { edit: Edit::Paste };
        window.dispatch_action(Box::new(action), cx);
    });
    vcx.run_until_parked();
    assert_eq!(value(&rt), "");
    let panel: String = eval(&rt, "return gpui.api.get_value(panel, 'name')");
    assert_eq!(panel, "xyz");
}

#[test]
fn the_defaults_can_be_taken_apart() {
    let (rt, mut vcx) = app("");
    vcx.update(|_, cx| install_default(&rt, cx));
    let default = [
        "App: Hide [secondary-h], Hide Others [alt-secondary-h], Show All, -, Quit [secondary-q]",
        "Edit: Undo [secondary-z], Redo [secondary-shift-z], -, Cut [secondary-x], \
         Copy [secondary-c], Paste [secondary-v], -, Select All [secondary-a]",
        "Window: Minimize [secondary-m], Zoom, -, Close [secondary-w]",
    ];
    assert_eq!(bar(&rt), default);
    // What `get` returns can be changed and set again.
    exec(
        &rt,
        &mut vcx,
        r#"
        local menus = gpui.menu.get()
        table.insert(menus[1].items, 1, { label = "About", rhs = function() log("about") end })
        menus[2] = { label = "Go", items = { { label = "Up", rhs = "Up", keys = "cmd-u", id = 1 } } }
        menus[3] = gpui.menu.default("window")
        menus[3].items[4].label = "Close Window"
        gpui.menu.set(menus)
        gpui.menu.set(gpui.menu.get())
        "#,
    );
    assert_eq!(
        bar(&rt),
        [
            format!("App: About, {}", &default[0][5..]),
            "Go: Up [cmd-u]".into(),
            default[2].replace("Close", "Close Window"),
        ]
    );
    assert!(choose(&mut vcx, "About"));
    assert_eq!(log(&rt), ["about"]);
    // Menus that Lua has set stay.
    vcx.update(|_, cx| install_default(&rt, cx));
    assert_eq!(bar(&rt)[1], "Go: Up [cmd-u]");
}

#[test]
fn a_host_keeps_its_menus() {
    let cx = TestAppContext::single();
    cx.update(|cx| cx.set_menus([gpui::Menu::new("Host")]));
    let names = |cx: &TestAppContext| {
        let menus = cx.update(|cx| cx.get_menus()).unwrap();
        menus.iter().map(|m| m.name.to_string()).collect::<Vec<_>>()
    };
    let dir = TempDir::new("menu-host");
    let init = dir.write(
        "init.lua",
        r#"
        gpui.keymap.set("global", "cmd-s", "Save")
        gpui.api.open_window({ render = function() return "x" end })
        "#,
    );
    let host = crate::Host::new().init(init);
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(names(&cx), ["Host"]);
    let set = "gpui.menu.set({ { label = 'Lua', items = {} } })";
    cx.update(|cx| rt.exec_lua(set, cx)).unwrap();
    assert_eq!(names(&cx), ["Lua"]);
}

#[test]
fn close_and_quit_ask_the_windows() {
    let (rt, mut vcx) = app(r#"
        gpui.menu.set(gpui.menu.default())
        answers = {}
        for _, name in ipairs({ "a", "b", "c" }) do
          _G[name] = gpui.api.open_window({
            on_close_request = function(win)
              log("ask", name)
              if answers[name] == "close" then gpui.api.win_close(win) return false end
              return answers[name]
            end,
            render = function() return name end,
          })
        end
        gpui.api.create_autocmd("WinClosed", { callback = function(ev) log("closed", ev.data.win) end })
    "#);
    exec(&rt, &mut vcx, "gpui.api.win_activate(a) answers.a = false");
    assert!(choose(&mut vcx, "Close"));
    assert_eq!(log(&rt), ["ask a"], "refused");
    exec(&rt, &mut vcx, "answers.a = nil");
    assert!(choose(&mut vcx, "Close"));
    assert_eq!(log(&rt), ["ask a", "closed 2"]);

    // Quit stops at the first window that refuses, and shows it. One that
    // closes itself doesn't refuse.
    exec(
        &rt,
        &mut vcx,
        "gpui.api.win_activate(win) answers = { b = 'close', c = false }",
    );
    assert!(choose(&mut vcx, "Quit"));
    assert_eq!(log(&rt), ["ask b", "ask c", "closed 3"]);
    let active = "return gpui.api.win_get_state(c).active";
    assert!(eval::<bool>(&rt, active));
    // The test platform doesn't quit, but nobody objects any more.
    exec(&rt, &mut vcx, "answers = {}");
    assert!(choose(&mut vcx, "Quit"));
    assert_eq!(log(&rt), ["ask c"]);
}

#[test]
fn reloading_replaces_the_menus() {
    let dir = TempDir::new("menu-reload");
    let init = |label: &str| {
        format!(
            r#"
            local M = require("actions")
            out = {{}}
            gpui.keymap.set("global", "cmd-s", M.save)
            gpui.menu.set({{ {{ label = "File", items = {{ {{ label = "{label}", rhs = M.save }} }} }} }})
            gpui.api.open_window({{ render = function() return "x" end }})
            "#
        )
    };
    let actions = |name: &str| {
        format!("return {{ save = function() out[#out + 1] = '{name}' return false end }}")
    };
    let path = dir.write("init.lua", &init("Save"));
    dir.write("lua/actions.lua", &actions("old"));
    take_reported();
    let mut cx = TestAppContext::single();
    let host = crate::Host::new().init(path);
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.run_until_parked();
    let save = |file: &str, src: &str| {
        let path = dir.write(file, src);
        cx.update(|cx| rt.reload_target(Target::Changed(vec![path]), cx));
        cx.run_until_parked();
    };

    // Only the module: the item and the binding get its new function.
    save("lua/actions.lua", &actions("new"));
    assert_eq!(bar(&rt), ["File: Save [cmd-s]"]);
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    assert!(choose(&mut cx.clone(), "Save"));
    vcx.simulate_keystrokes("cmd-s");
    assert_eq!(eval::<Vec<String>>(&rt, "return out"), ["new", "new"]);

    save("init.lua", &init("Save All"));
    assert_eq!(bar(&rt), ["File: Save All [cmd-s]"]);
    // A file that fails changes nothing.
    save("init.lua", &format!("{} error('no')", init("Broken")));
    assert_eq!(take_reported().len(), 1);
    assert_eq!(bar(&rt), ["File: Save All [cmd-s]"]);
    let label = "return gpui.menu.get()[1].items[1].label";
    assert_eq!(eval::<String>(&rt, label), "Save All");
    assert!(choose(&mut cx, "Save All"));
}
