//! `cargo bench -p luagpui-bench [-- filter]`. See docs/perf.md.
//!
//! Every benchmark runs in gpui's headless benchmark app: production code
//! paths and the platform's text system, but no GPU work (except for `picture`). Criterion analyzes
//! wall time. The table printed at the end adds the instructions and heap
//! allocations of the main thread, which other load on the machine doesn't
//! disturb.

use std::cell::RefCell;
use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, measurement::WallTime};
use gpui::{
    AnyWindowHandle, AppContext, BenchAppContext, BenchMeasurement, BenchReport, Bounds, Entity,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Render,
    WindowBounds, WindowOptions, bench_platform, point, px, size,
};
use luagpui::mlua::{Function, Table, Value};
use luagpui::view::LuaView;
use luagpui::{LivePicture, PixelFormat, Runtime};
use luagpui_bench::{
    ClickView, Counter, CountersView, Discard, LUA, ListView, PaneView, TreeView, WINDOW, tree,
};

const SIZES: [usize; 4] = [10, 100, 1_000, 10_000];

#[global_allocator]
static ALLOCATOR: gpui::CountingAllocator<std::alloc::System> =
    gpui::CountingAllocator::new(std::alloc::System);

type C = Criterion<BenchMeasurement>;
type Cx<'a, 'm> = BenchAppContext<'a, 'm>;

thread_local! {
    /// `(benchmark, wall ns, instructions, allocations)`, medians.
    static RESULTS: RefCell<Vec<(String, [f64; 3])>> = const { RefCell::new(Vec::new()) };
}

/// Defines one benchmark. `setup` gets a fresh app and returns one iteration;
/// the frames an iteration causes are drawn as part of it.
fn bench<S, I>(c: &mut C, name: &str, setup: S)
where
    S: Fn(&mut Cx) -> I,
    I: FnMut(&mut Cx),
{
    bench_on(c, name, false, setup);
}

/// [`bench`]; `gpu`: with the platform's renderer (only on macOS), which uploads
/// pictures and gives each frame to the GPU, but doesn't wait for it.
fn bench_on<S, I>(c: &mut C, name: &str, gpu: bool, setup: S)
where
    S: Fn(&mut Cx) -> I,
    I: FnMut(&mut Cx),
{
    let report = BenchReport::default();
    let mut ran = false;
    c.bench_function(name, |bencher| {
        ran = true;
        let renderer = gpu.then(|| Box::new(gpui_platform::current_headless_renderer) as _);
        let platform = bench_platform(renderer, gpui_platform::bench_text_system());
        let mut cx =
            BenchAppContext::new_with_platform_and_report(platform, None, bencher, report.clone());
        let mut iteration = setup(&mut cx);
        // Criterion calls this closure once per sample. Give LuaJIT and gpui's
        // caches time to settle, so a sample measures the steady state.
        let (start, mut runs) = (Instant::now(), 0);
        while runs < 5 || start.elapsed() < Duration::from_millis(50) {
            iteration(&mut cx);
            cx.run_until_idle();
            runs += 1;
        }
        cx.bench_iter(iteration);
        cx.teardown();
    });
    if !ran {
        return; // filtered out
    }
    let median = |metric| {
        let mut values = report.metrics().values(metric).unwrap_or_default();
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
    };
    let result = [
        median("wall time"),
        median("foreground instructions"),
        median("foreground allocations"),
    ];
    RESULTS.with_borrow_mut(|r| r.push((name.to_string(), result)));
}

fn print_results() {
    RESULTS.with_borrow(|results| {
        println!("| benchmark | wall µs | k instructions | allocations |");
        println!("| --- | ---: | ---: | ---: |");
        for (name, [wall, instructions, allocations]) in results {
            println!(
                "| {name} | {:.1} | {:.1} | {allocations:.0} |",
                wall / 1e3,
                instructions / 1e3
            );
        }
    });
}

fn runtime(cx: &mut Cx) -> Runtime {
    let rt = Runtime::new(None).unwrap();
    cx.update(|cx| rt.exec_lua(LUA, cx)).unwrap();
    rt
}

/// Opens a window for each `render`, a Lua expression.
fn open_lua(cx: &mut Cx, count: usize, render: &str) -> (Runtime, Vec<AnyWindowHandle>) {
    let rt = runtime(cx);
    for _ in 0..count {
        let chunk = format!("open(({render}))");
        cx.update(|cx| rt.exec_lua(&chunk, cx)).unwrap();
        cx.run_until_idle();
    }
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), count);
    for window in &windows {
        activate(cx, *window);
    }
    (rt, windows)
}

/// Opens a window showing `view`.
fn open_rust<V: Render>(cx: &mut Cx, view: V) -> (Entity<V>, AnyWindowHandle) {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(WINDOW), px(WINDOW)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    };
    // Dropping the task would cancel the opening.
    let opening = cx.update(|cx| cx.open_window(options, |_, cx| cx.new(|_| view)));
    cx.run_until_idle();
    drop(opening);
    let windows = cx.update(|cx| cx.windows());
    let window = windows.iter().find_map(|w| w.downcast::<V>()).unwrap();
    activate(cx, window.into());
    let view = window.update(cx, |_, _, cx| cx.entity()).unwrap();
    (view, window.into())
}

fn activate(cx: &mut Cx, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_idle();
}

fn lua_view(cx: &mut Cx, window: AnyWindowHandle) -> Entity<LuaView> {
    let root = window.downcast::<LuaView>().expect("a Lua window");
    root.update(cx, |_, _, cx| cx.entity()).unwrap()
}

/// An iteration that re-renders `view`.
fn redraw<V: Render>(view: Entity<V>) -> impl FnMut(&mut Cx) {
    move |cx| cx.update(|cx| view.update(cx, |_, cx| cx.notify()))
}

fn renders(rt: &Runtime) -> i64 {
    rt.lua().globals().get("renders").unwrap()
}

/// Panics unless `iteration` renders Lua windows `expected` times.
fn check_renders(cx: &mut Cx, rt: &Runtime, expected: i64, iteration: &mut dyn FnMut(&mut Cx)) {
    let before = renders(rt);
    iteration(cx);
    cx.run_until_idle();
    assert_eq!(renders(rt) - before, expected, "renders per iteration");
}

/// a. Calling the Lua render function, which builds the description tree.
fn lua_tree(c: &mut C) {
    for (group, function) in [
        ("lua_tree", "tree"),
        ("lua_tree_prestyled", "prestyled_tree"),
        ("lua_tree_themed", "themed_tree"),
        ("lua_tables_only", "tables_only"),
    ] {
        for n in SIZES {
            bench(c, &format!("{group}/{n}"), |cx| {
                let rt = runtime(cx);
                let f: Function = rt.lua().globals().get(function).unwrap();
                move |_: &mut Cx| {
                    let _ = &rt;
                    black_box(f.call::<Value>(n).unwrap());
                }
            });
        }
    }
}

/// b. Description tree to gpui elements, against building the same elements
/// in Rust. `build/empty` is what the harness adds to each.
fn build(c: &mut C) {
    bench(c, "build/empty", |cx| {
        let view = Discard(Box::new(|_, _| gpui::Empty.into_any_element()));
        redraw(open_rust(cx, view).0)
    });
    for n in SIZES {
        bench(c, &format!("build/rust/{n}"), |cx| {
            let view = Discard(Box::new(move |_, _| tree(n).into_any_element()));
            redraw(open_rust(cx, view).0)
        });
        bench(c, &format!("build/convert/{n}"), |cx| {
            // The Lua function returns the same description every time.
            let lua = format!("(function(t) return function() return t end end)(tree({n}))");
            let (_rt, windows) = open_lua(cx, 1, &lua);
            let lua = lua_view(cx, windows[0]);
            let view = Discard(Box::new(move |window, cx| {
                lua.update(cx, |view, cx| view.render(window, cx).into_any_element())
            }));
            redraw(open_rust(cx, view).0)
        });
    }
}

/// c. A full frame: render, layout and paint.
fn frame(c: &mut C) {
    for n in SIZES {
        bench(c, &format!("frame/rust/{n}"), |cx| {
            redraw(open_rust(cx, TreeView { n }).0)
        });
        let fresh = format!("function() return tree({n}) end");
        let prestyled = format!("function() return prestyled_tree({n}) end");
        let themed = format!("function() return themed_tree({n}) end");
        let themed_prestyled = format!("function() return themed_prestyled_tree({n}) end");
        // Lua returns one description every time: a frame without `lua_tree`.
        let kept = format!("(function(t) return function() return t end end)(tree({n}))");
        for (name, render) in [
            ("lua", fresh),
            ("lua_prestyled", prestyled),
            ("lua_themed", themed),
            ("lua_themed_prestyled", themed_prestyled),
            ("lua_kept", kept),
        ] {
            bench(c, &format!("frame/{name}/{n}"), |cx| {
                let (rt, windows) = open_lua(cx, 1, &render);
                let mut iteration = redraw(lua_view(cx, windows[0]));
                check_renders(cx, &rt, 1, &mut iteration);
                iteration
            });
        }
    }
}

/// An iteration that presses and releases the mouse.
fn click(window: AnyWindowHandle) -> impl FnMut(&mut Cx) {
    let position = point(px(400.), px(400.));
    move |cx| {
        let down = PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        let up = PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(down, cx);
            window.dispatch_event(up, cx);
        })
        .unwrap();
    }
}

/// d. A click, its handler, and the re-render.
fn event(c: &mut C) {
    for n in [10, 1_000] {
        bench(c, &format!("click/rust/{n}"), |cx| {
            let (view, window) = open_rust(cx, ClickView { n, clicks: 0 });
            let mut iteration = click(window);
            iteration(cx);
            cx.run_until_idle();
            assert_eq!(cx.update(|cx| view.read(cx).clicks), 1);
            iteration
        });
        bench(c, &format!("click/lua/{n}"), |cx| {
            let render = format!("function() return click_tree({n}) end");
            let (rt, windows) = open_lua(cx, 1, &render);
            let mut iteration = click(windows[0]);
            check_renders(cx, &rt, 1, &mut iteration);
            assert_eq!(rt.lua().globals().get::<i64>("clicks").unwrap(), 1);
            iteration
        });
    }
}

/// e. A frame of a list of 100,000 rows, 40 of them visible.
fn list(c: &mut C) {
    bench(c, "list/rust", |cx| redraw(open_rust(cx, ListView).0));
    bench(c, "list/lua", |cx| {
        let (rt, windows) = open_lua(cx, 1, "list");
        let mut iteration = redraw(lua_view(cx, windows[0]));
        check_renders(cx, &rt, 1, &mut iteration);
        iteration
    });
}

/// f. An async callback that does nothing, with windows of 100 nodes open,
/// all of which it re-renders.
fn async_callback(c: &mut C) {
    for windows in [1, 5, 20] {
        bench(c, &format!("async_callback/{windows}_windows"), |cx| {
            let (rt, handles) = open_lua(cx, windows, "function() return tree(100) end");
            let schedule: Function = rt
                .lua()
                .load("gpui.schedule(function() end)")
                .into_function()
                .unwrap();
            let runtime = rt.clone();
            let mut iteration = move |cx: &mut Cx| {
                schedule.call::<()>(()).unwrap();
                cx.update(|cx| runtime.flush(cx));
                // gpui draws the inactive windows at a lower rate. Draw them all
                // now: this is the cost when every window is due.
                for handle in &handles {
                    cx.update_window(*handle, |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                }
            };
            check_renders(cx, &rt, windows as i64, &mut iteration);
            iteration
        });
    }
}

/// An iteration that calls the Lua function `bump`, which must render `expected`
/// windows and components.
fn bump_lua(
    cx: &mut Cx,
    render: &str,
    bump: &str,
    expected: (i64, i64),
) -> impl FnMut(&mut Cx) + use<> {
    let (rt, _) = open_lua(cx, 1, render);
    let globals = rt.lua().globals();
    let bump: Function = globals.get(bump).unwrap();
    let runtime = rt.clone();
    let mut iteration = move |cx: &mut Cx| {
        bump.call::<()>(()).unwrap();
        cx.update(|cx| runtime.flush(cx));
    };
    let before: i64 = globals.get("component_renders").unwrap();
    check_renders(cx, &rt, expected.0, &mut iteration);
    let after: i64 = globals.get("component_renders").unwrap();
    assert_eq!(after - before, expected.1);
    iteration
}

fn bump_rust(counter: Entity<Counter>) -> impl FnMut(&mut Cx) {
    move |cx| {
        cx.update(|cx| {
            counter.update(cx, |counter, cx| {
                counter.count += 1;
                cx.notify();
            })
        })
    }
}

/// g. One of 100 counters changes: the counters built by one window render
/// function, as Lua components, and as gpui entities, the last two with and
/// without gpui's view caching.
fn counters(c: &mut C) {
    for (name, render, bump, renders) in [
        ("lua_window", "counters_window", "bump_window", (1, 0)),
        (
            "lua_components",
            "counters_components",
            "bump_component",
            (0, 1),
        ),
        (
            "lua_components_cached",
            "counters_cached",
            "bump_component",
            (0, 1),
        ),
    ] {
        bench(c, &format!("one_of_100_counters/{name}"), |cx| {
            bump_lua(cx, render, bump, renders)
        });
    }
    for (name, cached) in [("rust_entities", false), ("rust_entities_cached", true)] {
        bench(c, &format!("one_of_100_counters/{name}"), |cx| {
            let view = cx.update(|cx| CountersView::new(cached, cx));
            let counter = view.counters[49].clone();
            open_rust(cx, view);
            bump_rust(counter)
        });
    }
}

/// h. A counter changes next to a pane of 1,000 nodes that doesn't.
fn pane(c: &mut C) {
    for (name, cached) in [("", false), ("_cached", true)] {
        bench(c, &format!("beside_1000_nodes/lua{name}"), |cx| {
            bump_lua(cx, &format!("pane{name}"), "bump_beside", (0, 1))
        });
        bench(c, &format!("beside_1000_nodes/rust{name}"), |cx| {
            let view = cx.update(|cx| PaneView::new(cached, cx));
            let counter = view.beside.clone();
            open_rust(cx, view);
            bump_rust(counter)
        });
    }
}

/// i. 1,000 `gpui.ui.button`s against the same button written by hand.
fn buttons(c: &mut C) {
    thousand(
        c,
        "buttons",
        &["widget", "by_hand", "prestyled", "prestyled_ring"],
    );
}

/// j. 1,000 closed `gpui.ui.dropdown`s, against what they show, written by hand.
fn dropdowns(c: &mut C) {
    thousand(c, "dropdowns", &["widget", "by_hand"]);
}

/// l. 1,000 rows made of `gpui.ui.row`, `column` and `spacer`, against the same divs.
fn layout(c: &mut C) {
    thousand(c, "layout", &["widget", "by_hand", "prestyled"]);
}

/// The Lua functions `<what>_<name>(1000)`: alone, and as a window.
fn thousand(c: &mut C, what: &str, names: &[&str]) {
    for name in names {
        let function = format!("{what}_{name}");
        bench(c, &format!("1000_{what}/lua_only/{name}"), |cx| {
            let rt = runtime(cx);
            let f: Function = rt.lua().globals().get(function.as_str()).unwrap();
            move |_: &mut Cx| {
                let _ = &rt;
                black_box(f.call::<Value>(1_000).unwrap());
            }
        });
        let render = format!("function() return {function}(1000) end");
        frames(c, &format!("1000_{what}/frame/{name}"), &render);
    }
}

/// The pieces of `lua_tree`, 1,000 of each per iteration.
fn parts(c: &mut C) {
    for name in [
        "div_empty",
        "div_opts",
        "div_child",
        "div_style7",
        "div_animated7",
        "div_prestyled7",
        "div_composed",
    ] {
        bench(c, &format!("parts/1000x_{name}"), |cx| {
            let rt = runtime(cx);
            let parts: Table = rt.lua().globals().get("parts").unwrap();
            let f: Function = parts.get(name).unwrap();
            move |_: &mut Cx| {
                let _ = &rt;
                f.call::<()>(1_000).unwrap();
            }
        });
    }
}

/// k. A table of 100,000 rows and 5 columns, 40 rows visible, against the same
/// by hand on `gpui.ui.list`.
fn table(c: &mut C) {
    frames(c, "table/widget", "table_widget");
    frames(c, "table/by_hand", "table_by_hand");
}

/// Whole frames of a Lua window.
fn frames(c: &mut C, name: &str, render: &str) {
    bench(c, name, |cx| {
        let (rt, windows) = open_lua(cx, 1, render);
        let mut iteration = redraw(lua_view(cx, windows[0]));
        check_renders(cx, &rt, 1, &mut iteration);
        iteration
    });
}

/// m. A new frame of a `LivePicture`, with the upload to the GPU. It is made on
/// another thread. In a window of its own, and next to 1,000 nodes that don't change.
fn picture(c: &mut C) {
    let fill = "style = { size_full = true }";
    let alone =
        format!("function() return gpui.ui.live_picture({{ picture = picture, {fill} }}) end");
    let beside = |cached: &str| {
        format!(
            "(function()
              local Pane = gpui.component({{ render = function() return tree(1000) end }})
              return function()
                return gpui.ui.div({{ {fill} }}, {{
                  Pane({{}}, {cached}),
                  gpui.ui.live_picture({{ picture = picture, style = {{ absolute = true, size_full = true }} }}),
                }})
              end
            end)()"
        )
    };
    let cached = beside("{ cached = { w = 'full', h = 'full' } }");
    let nodes = "picture/beside_1000_nodes";
    for (name, render, (width, height)) in [
        ("picture/1200x800", &alone, (1200, 800)),
        ("picture/2400x1600", &alone, (2400, 1600)),
        ("picture/3000x2000", &alone, (3000, 2000)),
        (nodes, &beside("nil"), (1200, 800)),
        (&format!("{nodes}_cached"), &cached, (1200, 800)),
    ] {
        bench_on(c, name, true, |cx| {
            let rt = runtime(cx);
            let picture = LivePicture::new();
            rt.lua().globals().set("picture", picture.clone()).unwrap();
            let chunk = format!("open(({render}))");
            cx.update(|cx| rt.exec_lua(&chunk, cx)).unwrap();
            cx.run_until_idle();
            let window = cx.update(|cx| cx.windows()[0]);
            activate(cx, window);
            // One frame is ready, so that the main thread doesn't wait.
            let (made, frames) = std::sync::mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let mut frame = vec![255_u8; width as usize * height as usize * 4];
                while made.send(frame.clone()).is_ok() {
                    frame[0] = frame[0].wrapping_add(1);
                }
            });
            let mut iteration = move |cx: &mut Cx| {
                let frame = frames.recv().unwrap();
                let pushed = picture.push(PixelFormat::Bgra8, width, height, frame);
                pushed.unwrap();
                cx.run_until_idle(); // a task wakes the window
                assert_eq!(picture.stats().shown, picture.stats().pushed);
            };
            check_renders(cx, &rt, 0, &mut iteration);
            iteration
        });
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .with_measurement(
            BenchMeasurement::from_env_or_exit().with_secondary("wall time", WallTime),
        )
        .without_plots()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));
    targets = lua_tree, parts, build, frame, event, list, async_callback, counters, pane, buttons, dropdowns, table, layout, picture
}

fn main() {
    benches();
    print_results();
    Criterion::default().configure_from_args().final_summary();
}
