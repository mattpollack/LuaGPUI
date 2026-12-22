local theme = require("theme")

local M = {}

local function button(label, on_click)
  return gpui.ui.div({
    style = { px = 4, py = 2, rounded_md = true, bg = theme.accent,
              text_color = theme.on_accent, cursor = "pointer", hover = { opacity = 0.8 } },
    on_click = on_click,
  }, { label })
end

function M.view(state)
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 4, size = "full",
              justify_center = true, items_center = true,
              bg = theme.bg, text_color = theme.text },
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
