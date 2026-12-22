//! Headless tests of `gpui.store`: which views re-render, and hot reload.

use gpui::{TestAppContext, VisualTestContext};

use crate::Host;
use crate::host_tests::TempDir;
use crate::reload::Target;
use crate::runtime::{Runtime, take_reported};

/// A window that reads `title`, a component per key in `shown` that reads that
/// key of the store, and a list whose rows read `row`. `take()` returns who
/// has rendered since the last call, sorted.
const APP: &str = r##"
    s = s or gpui.store({ title = "t", a = 1, b = 1, row = 1, items = { "x" } })
    names, shown = {}, { "a", "b", "items" }
    function rendered(name) names[#names + 1] = name end
    function take()
      table.sort(names)
      local all = table.concat(names, " ")
      names = {}
      return all
    end
    local Reader = gpui.component({ name = "Reader", render = function(_, props)
      rendered(props.key)
      seen = s[props.key]
      return tostring(s[props.key])
    end })
    local List = gpui.component({ name = "List", render = function()
      rendered("list")
      return gpui.ui.list({ count = 2, item_height = "20px", style = { h = "100px" },
        render_item = function(i) return i .. ": " .. s.row end })
    end })
    win = gpui.api.open_window({ width = 300, height = 300, render = function()
      rendered("window")
      local children = { s.title, List() }
      for _, key in ipairs(shown) do children[#children + 1] = Reader({ key = key }) end
      return gpui.ui.div({}, children)
    end })
"##;

fn open() -> (Runtime, VisualTestContext) {
    let cx = TestAppContext::single();
    take_reported();
    let rt = Runtime::new(None).unwrap();
    cx.update(|cx| rt.exec_lua(APP, cx)).unwrap();
    cx.run_until_parked();
    let vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    assert_eq!(take(&rt), "a b items list window");
    (rt, vcx)
}

fn take(rt: &Runtime) -> String {
    rt.lua().load("return take()").eval().unwrap()
}

/// Runs a chunk and returns who rendered.
fn after(rt: &Runtime, vcx: &mut VisualTestContext, chunk: &str) -> String {
    vcx.update(|_, cx| rt.exec_lua(chunk, cx)).unwrap();
    vcx.run_until_parked();
    take(rt)
}

#[test]
fn a_change_rerenders_exactly_the_readers_of_the_key() {
    let (rt, mut vcx) = open();
    let mut after = |chunk| after(&rt, &mut vcx, chunk);
    assert_eq!(after("s.a = 2"), "a");
    assert_eq!(after("s.a = 3 s.a = 4"), "a", "again, and once per frame");
    assert_eq!(after("s.a, s.b = 5, 5"), "a b");
    assert_eq!(after("s.title = 'u'"), "window", "not the components in it");
    assert_eq!(after("s.row = 2"), "list", "read by render_item");
    assert_eq!(after("s.row = 3"), "list");
    assert_eq!(after("s.a = 5 s.other = 1"), "", "equal, and never read");
    assert_eq!(after("s.a = nil"), "a");
    assert_eq!(after("s.a = 1"), "a", "a key that was nil when read");
    assert_eq!(after("local _ = s.b"), "", "reading outside render");
    assert_eq!(
        after("table.insert(s.items, 'y') s.items = s.items"),
        "items",
        "a table changed in place"
    );
    assert!(take_reported().is_empty());
}

#[test]
fn only_the_latest_render_counts() {
    let (rt, mut vcx) = open();
    let mut after = |chunk| after(&rt, &mut vcx, chunk);
    after("shown = { 'b' } gpui.api.notify(win)");
    assert_eq!(after("s.a = 2"), "", "the reader is gone");
    after("shown = { 'a', 'b' } gpui.api.notify(win)");
    assert_eq!(after("s.a = 3"), "a");

    // A view that stops reading a key.
    after(
        "gpui.api.open_window({ id = 'w', render = function()
           rendered('w')
           return s.b == 1 and s.a or 'no'
         end })",
    );
    assert_eq!(after("s.a = 4"), "a w");
    assert_eq!(after("s.b = 2"), "b w");
    assert_eq!(after("s.a = 5"), "a");
    assert!(take_reported().is_empty());
}

#[test]
fn misuse_is_an_error() {
    let (rt, mut vcx) = open();
    let error = |chunk: &str| {
        let result = rt.lua().load(chunk).set_name("=user").exec();
        result.unwrap_err().to_string()
    };
    assert!(error("gpui.store(1)").contains("user:1: gpui.store: expected a table"));
    assert!(error("s[nil] = 1").contains("user:1: gpui.store: a key can't be nil"));
    assert!(error("for _ in pairs(s) do end").contains("table expected"));
    after(
        &rt,
        &mut vcx,
        "gpui.api.open_window({ render = function() s.a = 9 return '' end })",
    );
    let errors = take_reported();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("'a' can't be set while rendering"));
    // Rendering is over, also after an error.
    assert_eq!(after(&rt, &mut vcx, "s.a = 9"), "a");
}

#[test]
fn a_store_in_g_survives_reload() {
    let dir = TempDir::new("store-reload");
    let init = format!(
        "gpui.g.s = gpui.g.s or gpui.store({{ title = 't', a = 1, b = 1, row = 1, items = {{}} }})
         s = gpui.g.s\n{APP}"
    );
    let path = dir.write("init.lua", &init);
    let cx = TestAppContext::single();
    take_reported();
    let rt = cx
        .update(|cx| Host::new().init(&path).attach(cx))
        .expect("init.lua");
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(cx.windows()[0], &cx);
    take(&rt);
    assert_eq!(after(&rt, &mut vcx, "before = s s.a = 7"), "a");

    dir.write("init.lua", &init.replace("tostring(s[props.key])", "'new'"));
    vcx.update(|_, cx| rt.reload_target(Target::Changed(vec![path]), cx));
    vcx.run_until_parked();
    assert_eq!(take(&rt), "a b items list window", "the new code, once");
    assert_eq!(
        after(&rt, &mut vcx, "assert(s == before and s.a == 7) s.a = 8"),
        "a",
        "still exactly the readers"
    );
    assert_eq!(cx.windows().len(), 1);
    assert!(take_reported().is_empty());
}
