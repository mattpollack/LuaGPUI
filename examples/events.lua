-- luagpui examples/events.lua
-- Mouse and keyboard events, focus, key bindings, and drag and drop.
--   * Move the mouse over the top box: it shows the position.
--   * Click a key box (or press F2/F3) to focus it, then type.
--   * cmd-k toggles the help panel; ctrl-k ctrl-c clears the key log.
--   * Drag the card onto the drop area.

local mouse = { hovered = false, x = 0, y = 0, last = "nothing yet", scroll = 0 }
local keys = {}          -- latest key events, newest first
local show_help = false
local dropped = "drop here"

local function held(modifiers)
  local names = {}
  for _, name in ipairs({ "ctrl", "alt", "shift", "cmd", "fn" }) do
    if modifiers[name] then names[#names + 1] = name end
  end
  return #names > 0 and table.concat(names, "+") .. "+" or ""
end

local function log_key(text)
  table.insert(keys, 1, text)
  keys[7] = nil
end

local function panel(style, children)
  local base = { p = 3, rounded_md = true, bg = 0x313244, border_1 = true, border_color = 0x45475a }
  for k, v in pairs(style) do base[k] = v end
  return { style = base }, children
end

local function mouse_box()
  local opts, children = panel({ h = "110px", hover = { bg = 0x3b3d52 } }, {
    mouse.hovered and ("mouse at %d, %d"):format(mouse.x, mouse.y) or "move the mouse here",
    "last button: " .. mouse.last,
    ("scrolled: %d px"):format(mouse.scroll),
  })
  opts.on_hover = function(ev) mouse.hovered = ev.hovered end
  opts.on_mouse_move = function(ev)
    if ev.x == mouse.x and ev.y == mouse.y then return false end  -- nothing changed: no re-render
    mouse.x, mouse.y = ev.x, ev.y
  end
  opts.on_mouse_down = function(ev)
    mouse.last = ("%s%s down (click %d)"):format(held(ev.modifiers), ev.button, ev.click_count)
  end
  opts.on_mouse_up = function(ev) mouse.last = ev.button .. " up" end
  opts.on_scroll_wheel = function(ev) mouse.scroll = mouse.scroll + ev.dy end
  return gpui.ui.div(opts, children)
end

local function key_box(id)
  local opts, children = panel({ flex_1 = true, focus = { border_color = 0x89b4fa } },
    { "key box '" .. id .. "'" })
  opts.id = id
  opts.focusable = true
  opts.key_context = "KeyBox"
  opts.on_key_down = function(ev)
    log_key(id .. ": " .. held(ev.modifiers) .. ev.key .. (ev.is_held and " (held)" or ""))
  end
  opts.on_key_up = function() return false end
  return gpui.ui.div(opts, children)
end

local function drag_row()
  -- text_sm: the element under the mouse is not in the window's tree, so it inherits nothing.
  local card = { px = 3, py = 2, rounded_md = true, bg = 0xf9e2af, text_color = 0x1e1e2e, text_sm = true }
  local opts, children = panel({ flex_1 = true }, { dropped })
  opts.on_drop = function(ev) dropped = "got the " .. ev.value.name end
  return gpui.ui.div({ style = { flex = true, gap = 3, items_center = true } }, {
    gpui.ui.div({
      style = card,
      on_drag = function()
        return { name = "card" }, gpui.ui.div({ style = card }, { "dragging" })
      end,
    }, { "drag me" }),
    gpui.ui.div(opts, children),
  })
end

local win = gpui.api.open_window({
  title = "Events",
  width = 520,
  height = 560,
  render = function()
    return gpui.ui.div({
      style = {
        flex = true, flex_col = true, gap = 3, p = 4, size = "full",
        bg = 0x1e1e2e, text_color = 0xcdd6f4, text_sm = true,
      },
    }, {
      mouse_box(),
      gpui.ui.div({ style = { flex = true, gap = 3 } }, { key_box("one"), key_box("two") }),
      gpui.ui.div({ style = { h = "130px" } }, { #keys > 0 and table.concat(keys, "\n") or "no keys yet" }),
      drag_row(),
      show_help and gpui.ui.div(panel({ bg = 0x45475a }, {
        "cmd-k: toggle this panel",
        "ctrl-k ctrl-c: clear the key log",
        "f2 / f3: focus a key box; escape in a key box: unfocus",
      })) or "cmd-k: help",
    })
  end,
})

gpui.api.focus(win, "one")

gpui.api.create_user_command("ClearKeys", function() keys = {} end, { desc = "Clear the key log" })

gpui.keymap.set("global", "cmd-k", function() show_help = not show_help end, { desc = "Toggle help" })
gpui.keymap.set("global", "ctrl-k ctrl-c", "ClearKeys")
gpui.keymap.set("global", "f2", function() gpui.api.focus(win, "one") end)
gpui.keymap.set("global", "f3", function() gpui.api.focus(win, "two") end)
gpui.keymap.set("KeyBox", "escape", function() gpui.api.focus(win) end, { desc = "Unfocus" })
