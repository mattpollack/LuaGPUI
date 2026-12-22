-- A sample plugin. host-app puts runtime/ on the runtime path, so this file is
-- sourced at startup, and runtime/lua/ is searched by require.
local myapp = require("myapp") -- the host's Rust module
local greet = require("hello.greet") -- runtime/lua/hello/greet.lua

local messages = {}
local win

-- :Hello [name]. Rust calls it with runtime.run_command("Hello", "...", cx),
-- Lua with gpui.api.exec_command("Hello", "...").
gpui.api.create_user_command("Hello", function(ev)
  local text = greet.message(ev.args ~= "" and ev.args or "world")
  table.insert(messages, text)
  myapp.notify(text) -- runs Rust code with the gpui App
  if win then
    gpui.api.notify(win)
  end
end, { desc = "Greet someone: Hello [name]" })

win = gpui.api.open_window({
  title = "host-app " .. myapp.version(),
  width = 420,
  height = 280,
  render = function()
    local lines = {}
    for i, text in ipairs(messages) do
      lines[i] = gpui.ui.div({ style = { text_color = "#a6e3a1" } }, { text })
    end
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 3, size = "full", p = 6,
                bg = "#1e1e2e", text_color = "#cdd6f4" },
    }, {
      gpui.ui.div({ style = { text_xl = true } }, { "Plugin window in host-app v" .. myapp.version() }),
      gpui.ui.div({
        style = { self_start = true, px = 4, py = 2, rounded_md = true, bg = "#89b4fa", text_color = "#1e1e2e",
                  cursor_pointer = true },
        on_click = function()
          gpui.api.exec_command("Hello", "plugin button")
        end,
      }, { "Run :Hello" }),
      gpui.ui.div({ style = { flex = true, flex_col = true, gap = 1 } }, lines),
    })
  end,
})
