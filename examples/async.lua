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

local function button(label, on_click)
  return gpui.ui.div({
    style = {
      px = 4, py = 2, rounded_md = true, cursor_pointer = true,
      bg = 0x89b4fa, text_color = 0x1e1e2e,
      hover = { bg = 0xb4befe },
    },
    on_click = on_click,
  }, { label })
end

gpui.api.open_window({
  title = "Async",
  width = 560,
  height = 360,
  render = function()
    return gpui.ui.div({
      style = {
        flex = true, flex_col = true, gap = 4, size = "full", p = 6,
        bg = 0x1e1e2e, text_color = 0xcdd6f4,
      },
    }, {
      gpui.ui.text(now, { style = { text_3xl = true, font_family = "Menlo" } }),
      gpui.ui.div({ style = { flex = true, gap = 2 } }, {
        button("Run uname -a", run_uname),
        button("Run a coroutine", run_sequence),
      }),
      gpui.ui.text(uname, { style = { text_sm = true, font_family = "Menlo" } }),
      gpui.ui.text(table.concat(steps, " → "), { style = { text_sm = true } }),
    })
  end,
})
