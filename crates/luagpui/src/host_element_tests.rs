//! Headless tests of elements that a host registers (`Host::element`), and of
//! `luagpui::channel`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Entity, InteractiveElement, ParentElement, Styled, TestAppContext, Window, div, px, rgb,
};
use mlua::{Function, Lua, Table, Value};

use crate::cached_tests::check;
use crate::runtime::take_reported;
use crate::widget_tests::{eval, exec, log, open_with};
use crate::widgets_tests::{bounds, click};
use crate::{ElementOptions, Host};

/// What `gpui.ui.meter` keeps while it is there.
struct Meter {
    /// The number of frames drawn.
    frames: u32,
    wide: bool,
}

impl Drop for Meter {
    fn drop(&mut self) {
        GONE.with_borrow_mut(|gone| *gone += 1);
    }
}

thread_local! {
    static METERS: RefCell<Vec<Entity<Meter>>> = const { RefCell::new(Vec::new()) };
    static GONE: RefCell<u32> = const { RefCell::new(0) };
}

/// `meter({ value, fail?, on_draw? })`: a bar of `value` pixels, which is 5 px higher
/// if the state is `wide`.
fn meter(
    opts: &mut ElementOptions,
) -> mlua::Result<impl Fn(&mut Window, &mut gpui::App) -> gpui::Result<gpui::Div> + use<>> {
    let value: f32 = opts.take("value")?;
    if value < 0. {
        return Err(mlua::Error::RuntimeError("meter: too low".into()));
    }
    let fail: Option<String> = opts.take("fail")?;
    let on_draw = opts.take_callback("on_draw")?;
    Ok(move |window: &mut Window, cx: &mut gpui::App| {
        if let Some(message) = &fail {
            return Err(std::io::Error::other(message.clone()).into());
        }
        let state = window.use_keyed_state("meter", cx, |_, cx| {
            METERS.with_borrow_mut(|m| m.push(cx.entity()));
            Meter {
                frames: 0,
                wide: false,
            }
        });
        let (frames, wide) = state.update(cx, |meter, _| {
            meter.frames += 1;
            (meter.frames, meter.wide)
        });
        if let Some(on_draw) = on_draw.as_ref().filter(|_| frames == 1) {
            on_draw.call((frames, "first"), cx);
        }
        let bar = div().h(px(if wide { 15. } else { 10. })).w(px(value));
        Ok(div()
            .size_full()
            .child(bar.bg(rgb(0xff0000)).debug_selector(|| "bar".into())))
    })
}

fn setup(lua: &Lua) -> mlua::Result<()> {
    let ui: Table = lua.globals().get::<Table>("gpui")?.get("ui")?;
    ui.set("meter", crate::element(lua, "meter", meter)?)
}

#[test]
fn a_host_element_is_registered_and_checks_its_options() {
    let rt = Host::new().element("meter", meter).build().unwrap();
    let error = |chunk: &str| {
        let chunk = rt.lua().load(format!("\n{chunk}")).set_name("@app.lua");
        chunk.exec().unwrap_err().to_string()
    };
    for (chunk, expected) in [
        (
            "gpui.ui.meter({ value = 1, colour = 2 })",
            "app.lua:2: meter: unknown option 'colour'",
        ),
        (
            "gpui.ui.meter()",
            "app.lua:2: meter: opts.value is required",
        ),
        (
            "gpui.ui.meter({ value = {} })",
            "app.lua:2: meter: opts.value: error converting",
        ),
        ("gpui.ui.meter({ value = -1 })", "app.lua:2: meter: too low"),
        (
            "gpui.ui.meter({ value = 1, id = {} })",
            "app.lua:2: meter: opts.id has the wrong type",
        ),
        (
            "gpui.ui.meter({ value = 1, style = { hight = 1 } })",
            "app.lua:2: ",
        ),
    ] {
        let got = error(chunk);
        assert!(got.contains(expected), "{chunk}: {got}");
    }
    let shown: String = eval(&rt, "return tostring(gpui.ui.meter({ value = 1 }))");
    assert_eq!(shown, "gpui.ui.meter(0 children)");

    let taken = Host::new().element("div", meter).build().err().unwrap();
    assert!(taken.to_string().contains("gpui.ui.div already exists"));
}

#[test]
fn a_host_element_is_an_element_like_the_others() {
    let (rt, mut vcx) = open_with(
        r#"
        value = 30
        show(function()
          return gpui.ui.div({ style = { size_full = true, p = "10px" } }, {
            gpui.ui.meter({
              id = "meter", value = value, style = { w = "100px", h = "20px" },
              on_click = function(ev) log("click", ev.x - ev.bounds.x) value = value + 1 end,
              popup = value > 30 and { content = gpui.ui.div({ id = "more" }, { "more" }), on_close = function() end },
            }),
          })
        end)
        "#,
        setup,
    );
    let at = bounds(&mut vcx, "meter");
    assert_eq!((at.origin.x, at.size.width), (px(10.), px(100.)));
    assert_eq!(bounds(&mut vcx, "bar").size.width, px(30.));
    click(&mut vcx, "meter");
    assert_eq!(log(&rt), ["click 50"]);
    assert_eq!(bounds(&mut vcx, "bar").size.width, px(31.));
    bounds(&mut vcx, "more");
    assert_eq!(take_reported(), [""; 0]);
}

/// A change of what the host keeps draws the element without Lua, in a cached
/// component too.
#[test]
fn host_state_redraws_without_lua_and_goes_with_the_element() {
    METERS.take();
    GONE.take();
    let (rt, mut vcx) = open_with(
        r#"
        shown, drawn = true, 0
        Box = gpui.component({ name = "Box", render = function(self, props)
          drawn = drawn + 1
          return shown and gpui.ui.meter({ id = "m", value = 40, style = { size_full = true } }) or nil
        end })
        show(function()
          return gpui.ui.div({}, { Box({ shown = shown }, { cached = { w = "full", h = "40px" } }) })
        end)
        "#,
        setup,
    );
    let height = |vcx: &mut _| bounds(vcx, "bar").size.height;
    assert_eq!(height(&mut vcx), px(10.));
    let state = METERS.with_borrow(|m| m[0].clone());
    vcx.update(|_, cx| {
        state.update(cx, |meter, cx| {
            meter.wide = true;
            cx.notify();
        })
    });
    check(&mut vcx);
    assert_eq!(height(&mut vcx), px(15.));
    assert_eq!(eval::<(u32, u32)>(&rt, "return renders, drawn"), (1, 1));

    // Lua renders: the element is new, its state isn't.
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    check(&mut vcx);
    assert_eq!(height(&mut vcx), px(15.));
    assert_eq!(METERS.with_borrow(Vec::len), 1);

    METERS.take();
    drop(state);
    exec(&rt, &mut vcx, "shown = false gpui.api.notify(win)");
    assert_eq!(GONE.with_borrow(|g| *g), 1);
    assert!(vcx.debug_bounds("bar").is_none());
}

#[test]
fn an_error_while_drawing_is_shown_and_reported_once() {
    let (rt, mut vcx) = open_with(
        r#"
        show(function()
          return gpui.ui.div({}, {
            gpui.ui.meter({ id = "m", value = 40, fail = fail }), gpui.ui.div({ id = "after" }, { "after" }),
          })
        end)
        "#,
        setup,
    );
    assert_eq!(take_reported(), [""; 0]);
    exec(&rt, &mut vcx, "fail = 'no device' gpui.api.notify(win)");
    exec(&rt, &mut vcx, "gpui.api.notify(win)");
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("element meter: ") && errors[0].contains("no device"));
    // The rest of the window is there.
    bounds(&mut vcx, "after");
    exec(&rt, &mut vcx, "fail = nil gpui.api.notify(win)");
    bounds(&mut vcx, "bar");
    exec(&rt, &mut vcx, "fail = 'no device' gpui.api.notify(win)");
    assert_eq!(take_reported().len(), 1);
}

#[test]
fn a_callback_is_treated_like_a_handler() {
    let (rt, mut vcx) = open_with(
        r#"
        result = nil
        show(function()
          return gpui.ui.meter({ id = key, value = 1, on_draw = function(...) log(...) return result end })
        end)
        "#,
        setup,
    );
    assert_eq!(log(&rt), ["1 first"]);
    assert_eq!(eval::<u32>(&rt, "return renders"), 2);
    exec(
        &rt,
        &mut vcx,
        "key, result = 'b', false gpui.api.notify(win)",
    );
    assert_eq!(log(&rt), ["1 first"]);
    assert_eq!(eval::<u32>(&rt, "return renders"), 3);
}

/// The way that README.md shows: a channel from a thread to a store.
#[test]
fn a_channel_brings_messages_from_a_thread_to_lua() {
    let cx = TestAppContext::single();
    take_reported();
    let senders = Rc::new(RefCell::new(Vec::new()));
    let kept = senders.clone();
    let host = Host::new()
        .function("watch", move |lua, store: Value| {
            let sender = crate::channel(lua, move |lua, n: i64| {
                if n < 0 {
                    return Err(mlua::Error::RuntimeError("negative".into()));
                }
                // As in Lua: `store.n = n`.
                let set = lua.load("local s, n = ... s.n = n").into_function()?;
                set.call::<()>((&store, n))?;
                Ok(false)
            })?;
            kept.borrow_mut().push(sender);
            Ok(())
        })
        .function("each", |lua, f: Function| {
            let sender = crate::channel(lua, move |_, n: i64| f.call::<Value>(n))?;
            for n in 1..=3 {
                sender.send(n); // before the queue even runs
            }
            Ok(())
        });
    let rt = cx.update(|cx| host.attach(cx)).unwrap();
    cx.update(|cx| {
        rt.exec_lua(
            r#"
            s, renders, others, sum = gpui.store({ n = 0 }), 0, 0, 0
            gpui.api.watch(s)
            gpui.api.open_window({ render = function() renders = renders + 1 shown = s.n return "" end })
            gpui.api.open_window({ render = function() others = others + 1 return "" end })
            "#,
            cx,
        )
    })
    .unwrap();
    cx.run_until_parked();
    let sender = senders.borrow_mut().pop().unwrap();
    let state = || eval::<(i64, i64, i64)>(&rt, "return shown, renders, others");
    assert_eq!(state(), (0, 1, 1));
    std::thread::spawn({
        let sender = sender.clone();
        move || (1..=5).for_each(|n| assert!(sender.send(n)))
    })
    .join()
    .unwrap();
    cx.run_until_parked();
    // One frame for the five, and none for the window that doesn't read the store.
    let (shown, renders, others) = state();
    assert_eq!((shown, others), (5, 1));
    assert!(renders <= 6, "{renders}");

    sender.send(-1);
    sender.send(7);
    cx.run_until_parked();
    let others = state().2;
    assert_eq!(state().0, 7);
    let errors = take_reported();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("negative"), "{errors:?}");

    assert_eq!(crate::async_api::task_count(rt.lua()), 1);
    drop(sender);
    cx.run_until_parked();
    assert_eq!(crate::async_api::task_count(rt.lua()), 0);

    let chunk = "gpui.api.each(function(n) sum = sum * 10 + n end)";
    cx.update(|cx| rt.exec_lua(chunk, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(eval::<i64>(&rt, "return sum"), 123);
    assert!(state().2 > others, "a callback renders every window");
    assert_eq!(crate::async_api::task_count(rt.lua()), 0);
}
