-- gpui.ui.tabs and gpui.ui.split, loaded by widgets.rs. Receives what popups.lua
-- receives. Both show what they are given, like the widgets in widgets.lua.

local gpui, host, kit = ...

local div, element, fail, mark = gpui.ui.div, host.element, host.fail, host.mark
local read, styled, interactive, on_keys = kit.read, kit.styled, kit.interactive, kit.on_keys

-- Tabs -----------------------------------------------------------------------

local TABS = { tabs = "table", value = "any", on_change = "function", on_close = "function", on_click = false }
local TAB = { value = true, label = true, icon = true, disabled = true, closable = true, tooltip = true }

local bar_style = gpui.style({
  flex = true, flex_none = true, items_center = true, gap = "4px", w_full = true, min_w = 0, h = "38px",
  px = "6px", border_b_1 = true, border_color = "@border", overflow_x_scroll = true, text_sm = true,
})
local TAB_STYLE = {
  flex = true, flex_none = true, items_center = true, gap = "6px", h = "28px", px = "10px",
  rounded = "6px", whitespace_nowrap = true,
}
local tab_style = gpui.style({
  TAB_STYLE, text_color = "@muted", cursor_pointer = true, hover = { bg = "@hover", text_color = "@text" },
})
local current_style = gpui.style({ TAB_STYLE, bg = "@selected", text_color = "@text", cursor_default = true })
local disabled_style = gpui.style({ TAB_STYLE, kit.DISABLED, text_color = "@muted" })
local closable = { pr = "5px" }
local close_style = gpui.style({
  flex_none = true, size = "18px", flex = true, items_center = true, justify_center = true, rounded = "4px",
  cursor_pointer = true, hover = { bg = "@control_active" },
})
local cross = kit.lazy(function(color)
  return host.icon("close", { size = "12px", text_color = color })
end)
local icon_style = kit.lazy(function(color)
  return gpui.style({ size = "16px", flex_none = true, text_color = color })
end)

local function read_tabs(tabs)
  for i = 1, #tabs do
    local tab = tabs[i]
    if type(tab) ~= "table" then
      fail("tabs", ("opts.tabs[%d] must be a table, got %s"):format(i, type(tab)))
    end
    for key in next, tab do
      if not TAB[key] then fail("tabs", ("opts.tabs[%d]: unknown key '%s'"):format(i, tostring(key))) end
    end
    if tab.value == nil then fail("tabs", ("opts.tabs[%d].value is required"):format(i)) end
    for _, key in ipairs({ "label", "icon" }) do
      local kind = type(tab[key])
      if tab[key] and kind ~= "string" and kind ~= "number" and kind ~= "userdata" then
        fail("tabs", ("opts.tabs[%d].%s must be a string or an element, got %s"):format(i, key, kind))
      end
    end
  end
end

function gpui.ui.tabs(opts)
  local rest = read("tabs", TABS, opts)
  local tabs, value, on_change, on_close = opts.tabs, opts.value, opts.on_change, opts.on_close
  if not tabs then fail("tabs", "opts.tabs is required") end
  read_tabs(tabs)

  local current
  local function change(i, ev)
    if i == current or not on_change then return false end
    return on_change(tabs[i].value, ev)
  end

  local children = {}
  for i = 1, #tabs do
    local tab = tabs[i]
    local selected = value ~= nil and tab.value == value
    if selected then current = i end
    local color = (selected and not tab.disabled) and "@text" or "@muted"
    local icon = tab.icon or false
    if type(icon) == "string" then icon = host.svg("tabs", { path = icon, style = icon_style[color] }) end
    local closes = on_close and tab.closable ~= false
    local function close(ev)
      ev:stop_propagation()
      return on_close(tab.value, ev)
    end
    local style = tab.disabled and disabled_style or selected and current_style or tab_style
    local child = element("tabs", {
      style = closes and { style, closable } or style,
      tooltip = tab.tooltip,
      on_click = tab.disabled and kit.swallow or function(ev) return change(i, ev) end,
      on_mouse_down = closes and function(ev)
        if ev.button ~= "middle" then return false end
        return close(ev)
      end or nil,
    }, {
      icon,
      tab.label or tostring(tab.value),
      closes and div({ style = close_style, on_click = close }, cross[color]),
    })
    children[i] = selected and mark(child, "ring_of_parent") or child
  end

  --- Goes on from `from` in steps of `delta`, over the disabled ones.
  local function go(from, delta)
    return function(ev)
      local i = (from or current or (delta > 0 and 0 or #tabs + 1)) + delta
      while tabs[i] and tabs[i].disabled do i = i + delta end
      if not tabs[i] then return false end
      return change(i, ev)
    end
  end
  rest.on_key_down = on_keys(rest.on_key_down, {
    left = go(nil, -1), right = go(nil, 1), home = go(0, 1), ["end"] = go(#tabs + 1, -1),
  })
  rest.style = styled("tabs", bar_style, opts.style)
  interactive(rest, false)
  if current and rest.focus_ring then rest.focus_ring = false end -- the current tab has it
  return mark(mark(element("tabs", rest, children), "anchor"), "reveal", current)
end

-- Split panes ----------------------------------------------------------------

local SPLIT = {
  first = "child", second = "child", axis = kit.one_of("row", "column"), size = "any",
  on_change = "function", min_first = "number", min_second = "number", gap = "number", on_click = false,
}
local GRIP = 9 -- px
local STEP = 16

local outer_style = {
  row = gpui.style({ flex = true, size_full = true, min_w = 0, min_h = 0 }),
  column = gpui.style({ flex = true, flex_col = true, size_full = true, min_w = 0, min_h = 0 }),
}
local FIRST = { flex_grow = 0, flex_shrink = 1, min_w = 0, min_h = 0, overflow_hidden = true, flex = true, flex_col = true }
local first_style = gpui.style(FIRST)
local SECOND = { relative = true, flex_grow = 1, flex_shrink = 1, flex_basis = 0, min_w = 0, min_h = 0, flex = true }
local second_style = gpui.style(SECOND)
local inner_style = {
  row = gpui.style({ size_full = true, min_w = 0, min_h = 0, overflow_hidden = true, flex = true, flex_col = true }),
  column = gpui.style({ size_full = true, min_w = 0, min_h = 0, overflow_hidden = true, flex = true, flex_col = true }),
}
-- Over the edge between the panes: a line that is easier to hit than it is wide.
local grip_style = {
  row = gpui.style({ absolute = true, top = 0, bottom = 0, flex = true,
                     justify_center = true, cursor_col_resize = true, rounded = "3px" }),
  column = gpui.style({ absolute = true, left = 0, right = 0, flex = true,
                        flex_col = true, justify_center = true, cursor_row_resize = true, rounded = "3px" }),
}
local line = {
  row = div({ style = { w = "1px", h_full = true, bg = "@border" } }),
  column = div({ style = { h = "1px", w_full = true, bg = "@border" } }),
}

function gpui.ui.split(opts)
  local rest = read("split", SPLIT, opts)
  local axis, size = opts.axis or "row", opts.size
  if size == nil then size = "50%" end
  local percent = type(size) == "string" and tonumber(size:match("^([%d%.]+)%%$"))
  if not percent and (type(size) ~= "number" or size < 0 or size ~= size or size == math.huge) then
    fail("split", ("opts.size must be a number of pixels or a string like \"40%%\", got %s"):format(
      type(size) == "string" and "'" .. size .. "'" or tostring(size)))
  end
  local min_first = kit.finite("split", "min_first", opts.min_first or 40)
  local min_second = kit.finite("split", "min_second", opts.min_second or 40)
  -- What is between the panes: a line, or just room.
  local gap = kit.finite("split", "gap", opts.gap or 1)
  local width = math.max(GRIP, gap)
  local on_change = opts.on_change
  local row = axis == "row"

  --- Tells the app about a new size of the first pane, in pixels.
  local function resize(px, all, ev)
    local most = math.max(all - min_second - gap, min_first)
    px = math.max(min_first, math.min(px, most))
    local new
    if percent then
      if all <= 0 then return false end
      new = ("%.4g%%"):format(px / all * 100)
    else
      new = math.floor(px + 0.5)
    end
    if new == size then return false end
    return on_change(new, ev)
  end

  local grip = {
    style = { grip_style[axis], { [row and "left" or "top"] = (gap - width) / 2 .. "px", [row and "w" or "h"] = width .. "px" } },
    focusable = on_change ~= nil, focus_ring = true,
  }
  if on_change then
    grip.on_mouse_drag = function(ev)
      if ev.phase == "start" then ev:stop_propagation() end
      local all = host.bounds()
      if ev.phase ~= "move" or not all then return false end
      if row then return resize(ev.x - ev.offset_x + (width - gap) / 2 - all.x, all.width, ev) end
      return resize(ev.y - ev.offset_y + (width - gap) / 2 - all.y, all.height, ev)
    end
    local function by(delta)
      return function(ev)
        local all = host.bounds()
        if not all then return false end
        local length = row and all.width or all.height
        local px = percent and percent / 100 * length or size
        -- As it is shown.
        px = math.max(min_first, math.min(px, math.max(length - min_second - gap, min_first)))
        return resize(px + delta, length, ev)
      end
    end
    grip.on_key_down = on_keys(nil, {
      [row and "left" or "up"] = by(-STEP), [row and "right" or "down"] = by(STEP),
    })
  end

  local min = row and "min_w" or "min_h"
  local shown = not opts.gap and line[axis] or nil
  rest.style = styled("split", outer_style[axis], opts.style)
  return mark(element("split", rest, {
    div({ style = { first_style, { flex_basis = percent and size or size .. "px", [min] = min_first .. "px" } } },
        opts.first or nil),
    div({ style = { second_style, { [min] = min_second + gap .. "px" } } }, {
      div({ style = { inner_style[axis], { [row and "pl" or "pt"] = gap .. "px" } } }, opts.second or nil),
      on_change and mark(div(grip, shown), "within") or div({ style = grip.style }, shown),
    }),
  }), "anchor")
end
