local theme = require("theme")

local M = {}

local function button(label, on_click)
  return gpui.ui.button({
    label = label, variant = "primary", on_click = on_click,
    style = { bg = theme.accent, text_color = theme.on_accent, hover = { bg = theme.accent, opacity = 0.9 } },
  })
end

function M.view(state)
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 4, size = "full",
              justify_center = true, items_center = true,
              text_color = theme.text },
  }, {
    gpui.ui.text("Count: " .. state.count, { style = { text_2xl = true } }),
    gpui.ui.div({ style = { flex = true, gap = 3 } }, {
      button("+1", function() state.count = state.count + 1 end),
      button("Reload", function() gpui.api.exec_command("Reload") end),
    }),
    gpui.ui.text("Reloads: " .. state.reloads, { style = { text_sm = true, text_color = theme.muted } }),
  })
end

return M
