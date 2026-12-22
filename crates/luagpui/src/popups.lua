-- gpui.ui.dropdown, menu_button and dialog, and the menus of gpui.menu.popup and
-- of the `context_menu` option, loaded by widgets.rs. Receives the `gpui` table,
-- `kit` (what widgets.lua returns) and `host`. Besides what widgets.lua uses:
--   mark(element, what, value)  private options, see widgets.rs
--   float(content)              a submenu, beside the element that has it as a child
--   window()                    that of the element whose handler is running, if
--                               it is marked "anchor"
--   show(win, element, on_key, place?) -> token   a menu: a layer that gets every
--                               key and closes with a click outside
--   close(win, token)
--   choose(win, token, what, everywhere, fn, ...)   closes it, then calls the app's fn
--   check_items(name, items), open_menu(name, items)
-- Returns `show_menu(win, items, place)`, for menu.rs.
--
-- Menus and lists are components that show a gpui.store. Their keys come to
-- `on_key`, which assigns to it.

local gpui, host, kit = ...

local div, element, fail, mark = gpui.ui.div, host.element, host.fail, host.mark
local read, styled, interactive, on_keys = kit.read, kit.styled, kit.interactive, kit.on_keys

-- What menus and lists share -------------------------------------------------

local ROW = 26            -- px
local SUBMENU_DELAY = 200 -- ms
local TYPING = 1000       -- ms

local PANEL = {
  flex = true, flex_col = true, min_h = 0, p = "4px", rounded = "8px", border_1 = true,
  border_color = "@border", bg = "@surface", shadow_lg = true, text_sm = true, text_color = "@text",
}
local ITEM = {
  flex = true, flex_none = true, items_center = true, h = ROW .. "px", px = "8px", gap = "8px",
  rounded = "5px", whitespace_nowrap = true, cursor_default = true,
}
local item_style = gpui.style(ITEM)
local current_style = gpui.style({ ITEM, bg = "@selected" })
local disabled_item_style = gpui.style({ ITEM, opacity = 0.5 })
local separator_style = gpui.style({ flex_none = true, h = "1px", my = "4px", mx = "8px", bg = "@border" })
local mark_style = gpui.style({ size = "14px", flex_none = true, flex = true, items_center = true })
local checked = div({ style = mark_style }, host.icon("check", { size = "14px", text_color = "@text" }))
local unchecked = div({ style = mark_style })
local arrow = host.icon("chevron_right", { size = "12px", flex_none = true, text_color = "@muted", mr = "-4px" })
local menu_label_style = gpui.style({ flex_1 = true })
local keys_style = gpui.style({ flex_none = true, pl = "16px", text_color = "@muted" })

--- Whether the mouse moved since the last call: gpui also tells the elements that
--- appear or scroll under a mouse that rests, and that must not choose anything.
--- `ev`: an event with the place where the mouse is, if it is known.
local function moves(ev)
  local x, y = ev and ev.x, ev and ev.y
  return function(now)
    local moved = x ~= nil and (now.x ~= x or now.y ~= y)
    x, y = now.x, now.y
    return moved
  end
end

--- Finds items by the letters typed. Returns `find(ev, count, from, label)`: the
--- index of the next one that starts with them. `label(i)` is nil for one that can't
--- be chosen.
local function typing()
  local text, turn = "", 0
  local function find(ev, count, from, label)
    local m, char = ev.modifiers, ev.key_char
    if not char or m.ctrl or m.cmd or char:find("%c") or char == " " and text == "" then return nil end
    char = char:lower()
    text, turn = text .. char, turn + 1
    local this = turn
    gpui.defer_fn(function()
      if turn == this then text = "" end
      return false
    end, TYPING)
    -- The same letter again and again goes through the items with it.
    local again = text == char:rep(#text / #char)
    local wanted, first = again and char or text, again and 1 or 0
    for i = 0, count - 1 do
      local at = (from - 1 + first + i) % count + 1
      local s = label(at)
      if s and s:sub(1, #wanted):lower() == wanted then return at end
    end
    return false
  end
  return find
end

--- The next index from `from` in steps of `delta` that can be chosen, or `from`.
local function step(count, from, delta, enabled)
  local i = from + delta
  while i >= 1 and i <= count do
    if enabled(i) then return i end
    i = i + delta
  end
  return from
end

-- Menus ----------------------------------------------------------------------

local Menu = gpui.component({
  name = "gpui.menu",
  render = function(_, props)
    local levels = props.store.levels
    local panel
    function panel(level)
      local items, rows = levels[level].items, {}
      local marks = false
      for i = 1, #items do marks = marks or items[i] and items[i].checked end
      for i = 1, #items do
        local item = items[i]
        if not item then
          rows[i] = div({ style = separator_style })
        else
          local current = levels[level].index == i and not item.disabled
          rows[i] = div({
            style = item.disabled and disabled_item_style or current and current_style or item_style,
            on_mouse_move = function(ev) return props.point(level, i, ev) end,
            on_click = function() return props.press(level, i) end,
          }, {
            marks and (item.checked and checked or unchecked),
            div({ style = menu_label_style }, item.label),
            item.keys and div({ style = keys_style }, item.keys) or false,
            item.items and arrow or false,
            levels[level].open == i and host.float(panel(level + 1)),
          })
        end
      end
      return div({ style = { PANEL, min_w = "140px", overflow_y_scroll = true },
                   id = "gpui.menu." .. level }, rows)
    end
    return panel(1)
  end,
})

--- Shows a menu. `items` are those of `entries` in menu.rs.
local function show_menu(win, items, place)
  if #items == 0 then return end
  -- The open menus: { items, index = the current item, open = the one whose submenu
  -- is the next level }.
  local levels = { { items = items } }
  local s = gpui.store({ levels = levels })
  local token
  -- A menu opens at the mouse, or somewhere else.
  local hovers, find, moved = 0, typing(), moves(place)

  local function changed() s.levels = levels end

  --- Opens the submenu of the current item of `level`, or closes the one there.
  local function open(level, index)
    local at = levels[level]
    for i = level + 1, #levels do levels[i] = nil end
    local item = at.items[at.index or 0]
    at.open = nil
    if item and item.items and #item.items > 0 and not item.disabled then
      at.open = at.index
      levels[level + 1] = { items = item.items, index = index }
    end
    changed()
  end

  local function enabled(at)
    return function(i) return at.items[i] and not at.items[i].disabled end
  end

  local function first(items)
    return step(#items, 0, 1, enabled({ items = items }))
  end

  local function run(item)
    host.choose(win, token, "menu item '" .. item.label .. "'", true, item.run)
  end

  --- The mouse is over an item. A submenu opens, or closes, only after a while: the
  --- way to the submenu may lead over other items.
  local function point(level, i, ev)
    ev:stop_propagation() -- a submenu is in the item of the menu before
    local at = levels[level]
    if not moved(ev) or not at or hovers == at.hover and at.index == i then return false end
    hovers = hovers + 1
    at.hover = hovers
    local this = hovers
    for l = 1, level - 1 do levels[l].index = levels[l].open end
    at.index = i
    changed()
    if at.open ~= i then
      gpui.defer_fn(function()
        if hovers == this and levels[level] == at then open(level) end
        return false
      end, SUBMENU_DELAY)
    end
    return false
  end

  local function press(level, i)
    local at = levels[level]
    local item = at.items[i]
    if item.disabled then return false end
    if item.items then
      hovers = hovers + 1
      at.index = i
      open(level)
    elseif item.run then
      run(item)
    end
    return false
  end

  local function on_key(ev)
    hovers = hovers + 1
    -- The keys go to the last menu with a current item: one that the mouse opened
    -- has none yet.
    local level = #levels
    if level > 1 and not levels[level].index then level = level - 1 end
    local at, key = levels[level], ev.key
    local count, item = #at.items, at.items[at.index or 0]
    local function go(i)
      if enabled(at)(i) then at.index = i end
      at.open, levels[level + 1] = nil, nil
      changed()
    end
    local target = find(ev, count, at.index or 0, function(i)
      return enabled(at)(i) and at.items[i].label or nil
    end)
    if target then
      go(target)
    elseif target == false then
      -- Letters that nothing starts with.
    elseif key == "escape" or key == "tab" then
      host.close(win, token)
    elseif key == "down" then
      go(step(count, at.index or 0, 1, enabled(at)))
    elseif key == "up" then
      go(step(count, at.index or count + 1, -1, enabled(at)))
    elseif key == "home" or key == "pageup" then
      go(step(count, 0, 1, enabled(at)))
    elseif key == "end" or key == "pagedown" then
      go(step(count, count + 1, -1, enabled(at)))
    elseif key == "left" and level > 1 then
      levels[level] = nil
      levels[level - 1].open = nil
      changed()
    elseif item and not item.disabled and (key == "right" or key == "enter" or key == "space") then
      if item.items then
        open(level, first(item.items))
      elseif key ~= "right" and item.run then
        run(item)
      end
    end
    return true
  end

  token = host.show(win, Menu({ store = s, point = point, press = press }), on_key, place)
end

-- Menu button ----------------------------------------------------------------

local MENU_BUTTON = { items = "any" }
for key, kind in pairs(kit.BUTTON) do MENU_BUTTON[key] = kind end

local more = {}
for size, px in pairs({ sm = "12px", md = "14px", lg = "16px" }) do
  more[size] = kit.lazy(function(color)
    return host.icon("chevron_down", { size = px, flex_none = true, text_color = color })
  end)
end

function gpui.ui.menu_button(opts)
  local items = type(opts) == "table" and opts.items
  local kind = type(items)
  if kind == "table" then
    host.check_items("menu_button", items)
  elseif kind ~= "function" and type(opts) == "table" then
    fail("menu_button", "opts.items must be a list of items or a function, got " .. type(opts.items))
  end
  local function open()
    local list = items
    if kind == "function" then
      list = items()
      if type(list) ~= "table" then
        fail("menu_button", "opts.items must return a list of items, got " .. type(list))
      end
    end
    host.open_menu("menu_button", list)
    return false
  end
  local own = {}
  for key, value in next, type(opts) == "table" and opts or {} do own[key] = value end
  if own.on_click ~= nil then fail("menu_button", "unknown option 'on_click'") end
  if not own.disabled then
    own.on_click = open
    own.on_key_down = on_keys(own.on_key_down, { down = open, up = open })
  end
  local color = (own.variant == "primary" or own.variant == "danger") and "@on_accent" or "@muted"
  local after = own.label and (more[own.size] or more.md)[color]
  return mark((kit.button("menu_button", MENU_BUTTON, own, after)), "anchor")
end

-- Dropdown -------------------------------------------------------------------

local LIST = "gpui.dropdown"
local LINES = 10

local DROPDOWN = {
  value = "any", options = "table", on_change = "function", placeholder = "child",
  disabled = "boolean", on_click = false,
}
local FIELD = {
  flex = true, items_center = true, gap = "6px", h = "32px", pl = "10px", pr = "8px", min_w = 0,
  rounded = "6px", border_1 = true, border_color = "@control_border", bg = "@surface", text_sm = true,
}
local dropdown_style = gpui.style({ FIELD, cursor_pointer = true, hover = { bg = "@hover" } })
local disabled_dropdown_style = gpui.style({ FIELD, kit.DISABLED })
local value_style = gpui.style({ flex_1 = true, min_w = 0, truncate = true })
local placeholder_style = gpui.style({ value_style, text_color = "@muted" })
local up_down = host.icon("up_down", { size = "14px", flex_none = true, text_color = "@muted" })
local list_label_style = gpui.style({ flex_1 = true, min_w = 0, truncate = true })
-- Makes the list as wide as its longest label, which may be out of view.
local sizer_style = gpui.style({ flex_none = true, h = 0, overflow_hidden = true, whitespace_nowrap = true, pl = "30px", pr = "12px" })

local OptionList = gpui.component({
  name = "gpui.dropdown",
  render = function(_, props)
    local options, index = props.options, props.store.index
    return div({ style = { PANEL, min_w = 0 } }, {
      div({ style = sizer_style }, props.longest),
      gpui.ui.list({
        id = LIST, count = #options, item_height = ROW .. "px",
        style = { h = math.min(#options, LINES) * ROW .. "px", min_h = 0, flex_shrink_1 = true },
        render_item = function(i)
          local option = options[i]
          return div({
            style = option.disabled and disabled_item_style or i == index and current_style or item_style,
            on_mouse_move = function(ev) return props.point(i, ev) end,
            on_click = function(ev) return props.pick(i, ev) end,
          }, {
            option.value == props.value and checked or unchecked,
            div({ style = list_label_style }, option.label),
          })
        end,
      }),
    })
  end,
})

--- Opens the list for the element whose handler is running.
local function open_list(options, value, on_change, ev)
  local count, win = #options, host.window()
  if count == 0 or not win then return false end
  local current, longest = nil, ""
  for i, option in ipairs(options) do
    if value ~= nil and option.value == value then current = i end
    if type(option.label) == "userdata" then
      if longest == "" then longest = option.label end
    elseif type(longest) ~= "string" or #tostring(option.label) > #longest then
      longest = tostring(option.label)
    end
  end
  local function enabled(i) return not options[i].disabled end
  local s = gpui.store({ index = current or step(count, 0, 1, enabled) })
  -- An event without a button is a key.
  local find, moved, token = typing(), moves(ev.button and ev), nil

  local function pick(i, ev)
    if options[i].disabled then return false end
    if i == current or not on_change then
      host.close(win, token)
    else
      host.choose(win, token, "on_change of a dropdown", false, on_change, options[i].value, ev)
    end
    return false
  end

  local function go(i)
    if i < 1 or i > count then return end
    s.index = i
    gpui.api.scroll_to(win, LIST, i)
  end

  local function on_key(ev)
    local key = ev.key
    local target = find(ev, count, s.index, function(i)
      local label = options[i].label
      return enabled(i) and type(label) ~= "userdata" and tostring(label) or nil
    end)
    if target then
      go(target)
    elseif target == false then
      -- Letters that nothing starts with.
    elseif key == "escape" or key == "tab" then
      host.close(win, token)
    elseif key == "enter" or key == "space" then
      if s.index >= 1 then pick(s.index, ev) end
    elseif key == "down" then
      go(step(count, s.index, 1, enabled))
    elseif key == "up" then
      go(step(count, s.index, -1, enabled))
    elseif key == "home" then
      go(step(count, 0, 1, enabled))
    elseif key == "end" then
      go(step(count, count + 1, -1, enabled))
    elseif key == "pagedown" then
      go(step(count, math.min(s.index + LINES - 1, count) - 1, 1, enabled))
    elseif key == "pageup" then
      go(step(count, math.max(s.index - LINES + 1, 1) + 1, -1, enabled))
    end
    return true
  end

  token = host.show(win, OptionList({
    options = options, value = value, longest = longest, store = s, pick = pick,
    point = function(i, now)
      if moved(now) and i ~= s.index and enabled(i) then s.index = i end
      return false
    end,
  }), on_key, { side = "bottom", align = "start", wide = true })
  gpui.api.scroll_to(win, LIST, math.max(s.index, 1), { align = "center" })
  return false
end

function gpui.ui.dropdown(opts)
  local rest = read("dropdown", DROPDOWN, opts)
  if not opts.options then fail("dropdown", "opts.options is required") end
  local options, value = opts.options, opts.value
  local label
  -- Checks them all, but only the open list needs them in one form.
  for i = 1, #options do
    local this, its_label = kit.read_option("dropdown", i, options[i])
    if label == nil and this == value then label = its_label end
  end
  local disabled = opts.disabled
  if not disabled then
    local on_change = opts.on_change
    local function open(ev)
      return open_list(kit.read_options("dropdown", options), value, on_change, ev)
    end
    rest.on_click = open
    rest.on_key_down = on_keys(rest.on_key_down, { up = open, down = open })
  end
  rest.style = styled("dropdown", disabled and disabled_dropdown_style or dropdown_style, opts.style)
  interactive(rest, disabled)
  return mark(element("dropdown", rest, {
    div({ style = label and value_style or placeholder_style }, label or opts.placeholder or " "),
    up_down,
  }), "anchor")
end

-- Dialog ---------------------------------------------------------------------

local DIALOG = {
  id = "element", title = "child", content = "child", buttons = "table", on_close = "function",
  width = "any", focus = "any", style = "any",
}
local DIALOG_BUTTON = {
  id = "string", label = "child", variant = kit.BUTTON.variant, on_click = "function",
  default = "boolean", disabled = "boolean",
}
local card_style = gpui.style({
  flex = true, flex_col = true, min_h = 0, max_w = "full", gap = 3, p = 5, rounded = "12px",
  border_1 = true, border_color = "@border", bg = "@surface", shadow_xl = true, text_sm = true,
  text_color = "@text",
})
local title_style = gpui.style({ flex_none = true, text_base = true, font_weight = "semibold" })
local content_style = gpui.style({ flex_shrink_1 = true, min_h = 0, flex = true, flex_col = true })
local footer_style = gpui.style({ flex_none = true, flex = true, justify_end = true, gap = 2, pt = 2 })
local NOWHERE = gpui.style({ absolute = true, size = 0 })

function gpui.ui.dialog(opts)
  local rest = read("dialog", DIALOG, opts)
  -- What is in the tree is only where the dialog comes from.
  for key in next, rest do
    if not DIALOG[key] then fail("dialog", "unknown option '" .. key .. "'") end
  end
  local on_close = opts.on_close
  if not on_close then fail("dialog", "opts.on_close (function) is required") end
  local focus = opts.focus
  if focus ~= nil and type(focus) ~= "string" and type(focus) ~= "number" then
    fail("dialog", "opts.focus must be an element's id, got " .. type(focus))
  end
  local footer, on_enter
  if opts.buttons then
    footer = {}
    for i = 1, #opts.buttons do
      local spec = opts.buttons[i]
      if spec then
        local name = ("dialog: opts.buttons[%d]"):format(i)
        if type(spec) ~= "table" then fail(name, "must be a table, got " .. type(spec)) end
        for key in next, spec do
          if not DIALOG_BUTTON[key] then fail(name, "unknown option '" .. tostring(key) .. "'") end
        end
        read(name, DIALOG_BUTTON, spec)
        local on_click = spec.on_click or function() return on_close("button") end
        if spec.default and not spec.disabled then on_enter = on_enter or on_click end
        footer[#footer + 1] = kit.button(name, kit.BUTTON, {
          id = spec.id, label = spec.label, disabled = spec.disabled, on_click = on_click,
          variant = spec.variant or spec.default and "primary" or "default",
        })
      end
    end
  end
  local card = element("dialog", {
    style = styled("dialog", { card_style, { w = opts.width or "420px" } }, opts.style),
  }, {
    opts.title and div({ style = title_style }, opts.title) or false,
    opts.content and div({ style = content_style }, opts.content) or false,
    footer and #footer > 0 and div({ style = footer_style }, footer),
  })
  return mark(element("dialog", { id = rest.id, style = NOWHERE }), "modal", {
    content = card, on_close = on_close, on_enter = on_enter, focus = focus,
  })
end

return show_menu
