-- luagpui examples/counter.lua
-- A click handler mutates plain Lua state; the window re-renders automatically
-- after any event handler runs.

local count = 0

gpui.api.open_window({
  title = "Counter",
  width = 360,
  height = 240,
  render = function(win)
    return gpui.ui.div({
      style = {
        flex = true, flex_col = true, gap = 4, size = "full",
        justify_center = true, items_center = true,
        text_2xl = true,
      },
    }, {
      "Count: " .. count,
      gpui.ui.div({ style = { flex = true, gap = 2, text_base = true } }, {
        gpui.ui.button({ label = "-1", on_click = function() count = count - 1 end }),
        gpui.ui.button({ label = "+1", variant = "primary", on_click = function() count = count + 1 end }),
        gpui.ui.button({ label = "Reset", disabled = count == 0, on_click = function() count = 0 end }),
      }),
    })
  end,
})
