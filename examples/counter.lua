-- luagpui examples/counter.lua
-- A click handler mutates plain Lua state; the window re-renders automatically
-- after any event handler runs.

local count = 0

local function button(label, on_click)
  return gpui.ui.div({
    style = {
      px = 4, py = 2, rounded_md = true, cursor_pointer = true,
      bg = 0x89b4fa, text_color = 0x1e1e2e,
    },
    on_click = on_click,
  }, { label })
end

gpui.api.open_window({
  title = "Counter",
  width = 360,
  height = 240,
  render = function(win)
    return gpui.ui.div({
      style = {
        flex = true, flex_col = true, gap = 4, size = "full",
        justify_center = true, items_center = true,
        bg = 0x1e1e2e, text_color = 0xcdd6f4, text_2xl = true,
      },
    }, {
      "Count: " .. count,
      gpui.ui.div({ style = { flex = true, gap = 2, text_base = true } }, {
        button("-1", function() count = count - 1 end),
        button("+1", function(ev) count = count + 1 end),
        count ~= 0 and button("reset", function() count = 0 end),
      }),
    })
  end,
})
