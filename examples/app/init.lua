-- A Neovim-style app directory. Run it with no argument from this directory:
--   cd examples/app && luagpui
-- `lua/` next to init.lua is on package.path, so lua/clock.lua is require("clock").

local clock = require("clock")

local started = os.time()
local win
win = gpui.api.open_window({
  title = "Uptime",
  width = 320,
  height = 160,
  render = function()
    return gpui.ui.div({
      style = { flex = true, size = "full", justify_center = true, items_center = true,
                bg = "#11111b", text_color = "#a6e3a1", text_xl = true },
    }, { "Up for " .. clock.format(os.time() - started) })
  end,
})

-- Timers don't re-render on their own: ask for it with gpui.api.notify(win).
local function tick()
  gpui.api.notify(win)
  gpui.defer_fn(tick, 1000)
end
gpui.defer_fn(tick, 1000)
