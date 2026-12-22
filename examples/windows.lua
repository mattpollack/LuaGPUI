-- Windows: open, control and close them from Lua.
-- cargo run -p luagpui-cli -- examples/windows.lua

local COLORS = { bg = 0x1e1e2e, panel = 0x313244, hover = 0x45475a, text = 0xcdd6f4, muted = 0x9399b2 }

local app = gpui.store({ dirty = false, asking = false, last = "none yet" })

local PAGE = { size_full = true, flex = true, flex_col = true, gap = 3, p = 4,
               bg = COLORS.bg, text_color = COLORS.text, text_sm = true }
local ROW = { flex = true, flex_wrap = true, gap = 2 }

local function button(label, on_click)
  return gpui.ui.div({
    on_click = on_click,
    style = { px = 3, py = 1, rounded_md = true, cursor_pointer = true,
              bg = COLORS.panel, hover = { bg = COLORS.hover } },
  }, { label })
end

-- A render that reads the state of a window runs again when it changes.
local function describe(win)
  local s = gpui.api.win_get_state(win)
  if not s then return "closed" end
  local text = ("%d × %d at %d, %d"):format(s.width, s.height, s.x, s.y)
  for _, flag in ipairs({ "active", "maximized", "fullscreen" }) do
    if s[flag] then text = text .. ", " .. flag end
  end
  return text
end

-- A small window without a title bar that stays above the others. Its `id`
-- makes a second click bring back the same window.
local function open_tools()
  local tools = gpui.api.open_window({
    id = "tools", title = "Tools", width = 240, height = 110, x = 60, y = 80,
    kind = "floating", titlebar = "none",
    render = function(win)
      return gpui.ui.div({ style = PAGE }, {
        describe(win),
        gpui.ui.div({ style = ROW }, { button("Close", function() gpui.api.win_close(win) end) }),
      })
    end,
  })
  gpui.api.win_activate(tools)
end

local function question(win)
  return gpui.ui.div({ style = ROW }, {
    "Close without saving?",
    -- win_close doesn't ask on_close_request again.
    button("Close", function() gpui.api.win_close(win) end),
    button("Keep open", function() app.asking = false end),
  })
end

gpui.api.open_window({
  id = "main", title = "Windows", width = 560, height = 320, min_width = 420, min_height = 260,
  on_close_request = function()
    if app.dirty then
      app.asking = true
      return false -- keep the window open
    end
  end,
  render = function(win)
    return gpui.ui.div({ style = PAGE }, {
      "This window: " .. describe(win),
      gpui.ui.text(("Open windows: %d. Last event: %s"):format(#gpui.api.list_wins(), app.last),
        { style = { text_color = COLORS.muted } }),
      gpui.ui.div({ style = ROW }, {
        button("Smaller", function() gpui.api.win_set_size(win, 480, 280) end),
        button("Larger", function() gpui.api.win_set_size(win, 720, 420) end),
        button("Zoom", function() gpui.api.win_zoom(win) end),
        button("Minimize", function() gpui.api.win_minimize(win) end),
        button("Fullscreen", function()
          gpui.api.win_set_fullscreen(win, not gpui.api.win_get_state(win).fullscreen)
        end),
        button("Tools", open_tools),
      }),
      button(app.dirty and "[x] Unsaved changes" or "[ ] Unsaved changes", function()
        app.dirty = not app.dirty
        gpui.api.win_set_title(win, app.dirty and "Windows (edited)" or "Windows")
      end),
      app.asking and question(win),
    })
  end,
})

for _, event in ipairs({ "WinNew", "WinClosed", "WinEnter", "WinLeave", "WinMoved", "WinResized" }) do
  gpui.api.create_autocmd(event, {
    callback = function(ev)
      app.last = ("%s %d"):format(event, ev.data.win)
      return false -- the store re-renders what shows it
    end,
  })
end
