-- luagpui examples/async.lua
-- A clock ticking from a repeating timer, a button that runs `uname -a`
-- through gpui.system, and a button that runs a sequence as a coroutine.
-- Async callbacks re-render every window, so none of them calls notify.

local now = os.date("%H:%M:%S")
local uname = "(not run yet)"
local steps = {}

local clock = gpui.uv.new_timer()
clock:start(0, 1000, function()
  now = os.date("%H:%M:%S")
end)

local function run_uname()
  uname = "running..."
  gpui.system({ "uname", "-a" }, { text = true }, function(r)
    if r.code == 0 then
      uname = r.stdout:gsub("%s+$", "")
    else
      uname = ("uname failed (code %d): %s"):format(r.code, r.stderr)
    end
  end)
end

local function run_sequence()
  gpui.async.run(function()
    steps = { "starting" }
    gpui.async.sleep(500)
    table.insert(steps, "slept 0.5 s")
    local r = gpui.async.system({ "sh", "-c", "echo $((6 * 7))" }, { text = true })
    table.insert(steps, "sh says " .. r.stdout:gsub("%s+$", ""))
    gpui.async.sleep(500)
    table.insert(steps, "done")
  end)
end

gpui.api.open_window({
  title = "Async",
  width = 560,
  height = 360,
  render = function()
    return gpui.ui.div({
      style = {
        flex = true, flex_col = true, gap = 4, size = "full", p = 6,
      },
    }, {
      gpui.ui.text(now, { style = { text_3xl = true, font_family = "Menlo" } }),
      gpui.ui.div({ style = { flex = true, gap = 2 } }, {
        gpui.ui.button({ label = "Run uname -a", on_click = run_uname }),
        gpui.ui.button({ label = "Run a coroutine", on_click = run_sequence }),
      }),
      gpui.ui.text(uname, { style = { text_sm = true, font_family = "Menlo" } }),
      gpui.ui.text(table.concat(steps, " → "), { style = { text_sm = true } }),
    })
  end,
})
