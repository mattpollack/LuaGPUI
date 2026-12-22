-- gpui.ui.button, checkbox, switch, radio_group, slider, progress and
-- text_field, loaded by widgets.rs. Receives the `gpui` table and `host`:
--   options                     the set of options that every element has
--   element(name, opts, children)   gpui.ui.div for the outer element of a widget
--   input(name, opts), svg(name, opts)   those of gpui.ui, for a widget
--   icon(name, style), sweep(name, color)    an icon of ours, the moving bar
--   fail(name, message)         an error at the app's line
--   stopped()                   the running handler called ev:stop_propagation()
-- Returns what popups.lua, panes.lua and table.lua use, too.
--
-- A widget is a function without state: it shows the value that it is given.
-- If the app ignores on_change, nothing changes.
--
-- Styles are made once by gpui.style, and parts without handlers are made once
-- as well, so that a widget costs about as much as its bare elements.

local gpui, host = ...

local type, next, floor = type, next, math.floor
local div, element, fail, ELEMENT = gpui.ui.div, host.element, host.fail, host.options

local widgets = {}

-- Options --------------------------------------------------------------------

local function one_of(...)
  local choices = { names = { ... } }
  for _, name in ipairs(choices.names) do choices[name] = true end
  return choices
end

--- Checks the options of a widget. Returns those that every element has, for
--- its outer element, except `style`. `spec` has the type of each option of its
--- own: a type's name, a choice, "child", "any", or "element", which goes to the
--- outer element, too. `false` rejects an option that other elements have.
local function read(name, spec, opts)
  if type(opts) ~= "table" then fail(name, "opts must be a table, got " .. type(opts)) end
  local rest = {}
  for key, value in next, opts do
    local kind = spec[key]
    if kind == nil then
      if ELEMENT[key] then
        rest[key] = value
      else
        fail(name, "unknown option '" .. tostring(key) .. "'")
      end
    elseif kind == false then
      fail(name, "unknown option '" .. key .. "'")
    elseif kind == "element" then
      rest[key] = value
    elseif kind == "child" then
      local got = type(value)
      if got ~= "string" and got ~= "number" and got ~= "userdata" and value ~= false then
        fail(name, ("opts.%s must be a string or an element, got %s"):format(key, got))
      end
    elseif type(kind) == "table" then
      if type(value) ~= "string" or not kind[value] or value == "names" then
        fail(name, ("opts.%s must be one of %s, got '%s'"):format(
          key, table.concat(kind.names, ", "), tostring(value)))
      end
    elseif kind ~= "any" and type(value) ~= kind then
      fail(name, ("opts.%s must be a %s, got %s"):format(key, kind, type(value)))
    end
  end
  rest.style = nil
  return rest
end

--- `base` with the app's style over it.
local function styled(name, base, style)
  if style == nil then return base end
  if type(style) ~= "table" and type(style) ~= "userdata" then
    fail(name, "opts.style must be a style table, got " .. type(style))
  end
  return { base, style }
end

--- A table whose values are made when they are first used.
local function lazy(make)
  return setmetatable({}, { __index = function(self, key)
    local value = make(key)
    self[key] = value
    return value
  end })
end

-- What disabled widgets do with a click: as in HTML, the elements around them
-- don't get it.
local function swallow(ev)
  ev:stop_propagation()
  return false
end

--- Makes the outer element react to the keyboard, or to nothing.
local function interactive(rest, disabled)
  if disabled then
    rest.focusable, rest.tab_index, rest.on_click = false, nil, swallow
  else
    if rest.focusable == nil then rest.focusable = true end
    if rest.focus_ring == nil then rest.focus_ring = true end
  end
end

--- An on_key_down handler for `keys`: actions by the name of a key, called with
--- the event. The app's own handler comes first, and can stop the event.
local function on_keys(users, keys)
  local function own(ev)
    local action, m = keys[ev.key], ev.modifiers
    if not action or m.ctrl or m.alt or m.cmd or m.shift then return false end
    ev:stop_propagation()
    return action(ev)
  end
  if type(users) ~= "function" then return users or own end -- Rust checks the type
  return function(ev)
    local result = users(ev)
    if host.stopped() then return result end
    local owns = own(ev)
    if result == false then return owns end
    return result
  end
end

-- Shows the background. In the same color as that, a border would show when both
-- are half transparent.
local NO_BORDER = "#00000000"
local DISABLED = { opacity = 0.5, cursor_default = true }

-- Button ---------------------------------------------------------------------

local VARIANTS = {
  default = { text = "@text", bg = "@control", border = "@border", hover = "@control_hover", active = { bg = "@control_active" } },
  primary = { text = "@on_accent", bg = "@accent", hover = "@accent_hover", active = { opacity = 0.85 } },
  danger = { text = "@on_accent", bg = "@error", hover = "@error_hover", active = { opacity = 0.85 } },
  ghost = { text = "@text", hover = "@control_hover", active = { bg = "@control_active" } },
}
local SIZES = {
  sm = { h = 6, px = 2, gap = 1, rounded = "5px", text_xs = true },
  md = { h = 8, px = 3, gap = 1.5, rounded = "6px", text_sm = true },
  lg = { h = 10, px = 4, gap = 2, rounded = "8px", text_base = true },
}
local ICON_SIZES = { sm = "12px", md = "16px", lg = "18px" }

local BUTTON = {
  label = "child", icon = "child", disabled = "boolean",
  variant = one_of("default", "primary", "danger", "ghost"), size = one_of("sm", "md", "lg"),
}

--- By whether it is disabled and has only an icon, then by variant and size.
local function button_styles(disabled, square)
  return lazy(function(variant)
    local v = VARIANTS[variant]
    return lazy(function(size)
      return gpui.style({
        { flex = true, flex_none = true, items_center = true, justify_center = true, whitespace_nowrap = true,
          border_1 = true, border_color = v.border or NO_BORDER, bg = v.bg, text_color = v.text, font_weight = "medium" },
        SIZES[size],
        square and { w = SIZES[size].h, px = 0 },
        disabled and DISABLED or {
          cursor_pointer = true, active = v.active, hover = { bg = v.hover },
        },
      })
    end)
  end)
end
local button_style = button_styles(false, false)
local square_style = button_styles(false, true)
local disabled_style = button_styles(true, false)
local disabled_square_style = button_styles(true, true)

local icon_style = lazy(function(size)
  return lazy(function(color)
    return gpui.style({ size = ICON_SIZES[size], flex_none = true, text_color = color })
  end)
end)

--- `after`: an element after the label.
local function button(name, spec, opts, after)
  local rest = read(name, spec, opts)
  local label, icon, disabled = opts.label or nil, opts.icon or nil, opts.disabled
  local size, variant = opts.size or "md", opts.variant or "default"
  if label == nil and icon == nil then fail(name, "opts.label or opts.icon is required") end
  local styles
  if label == nil then
    styles = disabled and disabled_square_style or square_style
  else
    styles = disabled and disabled_style or button_style
  end
  rest.style = styled(name, styles[variant][size], opts.style)
  interactive(rest, disabled)
  if icon == nil then return element(name, rest, after and { label, after } or label), rest end
  if type(icon) == "string" then
    -- gpui's icons don't inherit the color of the text around them.
    local color = type(opts.style) == "table" and opts.style.text_color or VARIANTS[variant].text
    icon = host.svg(name, { path = icon, style = icon_style[size][color] })
  end
  return element(name, rest, { icon, label, after }), rest
end

function widgets.button(opts)
  return (button("button", BUTTON, opts))
end

-- Checkbox and switch --------------------------------------------------------

local ROW = { flex = true, items_center = true, gap = 2, rounded_sm = true }
local row_style = gpui.style({ ROW, cursor_pointer = true })
local disabled_row_style = gpui.style({ ROW, DISABLED })
local label_style = gpui.style({ min_w = 0 })

local BOX = {
  size = "16px", flex_none = true, flex = true, items_center = true, justify_center = true, border_1 = true,
}
local OFF = { border_color = "@control_border", bg = "@surface" }
local ON = { border_color = NO_BORDER, bg = "@accent" }

-- What shows the state, by state. These elements are the same in every widget.
local checkbox_mark = lazy(function(state)
  return div({ style = { BOX, { rounded = "4px" }, state == "off" and OFF or ON } }, {
    state == "on" and host.icon("check", { size = "14px", flex_none = true, text_color = "@on_accent" }),
    state == "mixed" and div({ style = { w = "8px", h = "2px", rounded = "1px", bg = "@on_accent" } }),
  })
end)
local switch_mark = lazy(function(state)
  local on = state == "on"
  return div({ style = {
    w = "34px", h = "20px", p = "2px", flex_none = true, flex = true, rounded_full = true,
    justify_end = on, bg = on and "@accent" or "@control_border",
  } }, {
    div({ style = { size = "16px", rounded_full = true, bg = on and "@on_accent" or "@surface" } }),
  })
end)
local radio_mark = lazy(function(state)
  return div({ style = { BOX, { rounded_full = true }, state == "off" and OFF or ON } }, {
    state == "on" and div({ style = { size = "6px", rounded_full = true, bg = "@on_accent" } }),
  })
end)

local function labelled(mark, label)
  if not label then return mark end
  return { mark, div({ style = label_style }, label) }
end

--- What a checkbox and a switch have in common.
local function toggle(name, spec, opts, marks)
  local rest = read(name, spec, opts)
  local checked, on_change, disabled = opts.checked or false, opts.on_change, opts.disabled
  if on_change and not disabled then
    rest.on_click = function(ev) return on_change(not checked, ev) end
  end
  rest.style = styled(name, disabled and disabled_row_style or row_style, opts.style)
  interactive(rest, disabled)
  local state = opts.indeterminate and "mixed" or checked and "on" or "off"
  return element(name, rest, labelled(marks[state], opts.label))
end

local SWITCH = { label = "child", checked = "boolean", on_change = "function", disabled = "boolean", on_click = false }
local CHECKBOX = { indeterminate = "boolean" }
for key, kind in pairs(SWITCH) do CHECKBOX[key] = kind end

function widgets.checkbox(opts)
  return toggle("checkbox", CHECKBOX, opts, checkbox_mark)
end

function widgets.switch(opts)
  return toggle("switch", SWITCH, opts, switch_mark)
end

-- Radio group ----------------------------------------------------------------

local RADIO = { options = "table", value = "any", on_change = "function", disabled = "boolean", on_click = false }
local OPTION = { value = true, label = true, disabled = true }
local group_style = gpui.style({ flex = true, flex_col = true, gap = 2, rounded_sm = true })

--- Checks option `i` of a list. Returns its value, its label, and whether it is disabled.
local function read_option(name, i, option)
  local kind = type(option)
  if kind == "string" or kind == "number" then return option, tostring(option), nil end
  if kind ~= "table" then
    fail(name, ("opts.options[%d] must be a string or a table, got %s"):format(i, kind))
  end
  for key in next, option do
    if not OPTION[key] then
      fail(name, ("opts.options[%d]: unknown key '%s'"):format(i, tostring(key)))
    end
  end
  local value, label = option.value, option.label
  if value == nil then
    fail(name, ("opts.options[%d].value is required"):format(i))
  end
  if label == nil then
    label = tostring(value)
  elseif type(label) ~= "string" and type(label) ~= "number" and type(label) ~= "userdata" then
    fail(name, ("opts.options[%d].label must be a string or an element, got %s"):format(i, type(label)))
  end
  return value, label, option.disabled
end

--- The options as { value, label, disabled }.
local function read_options(name, options)
  local list = {}
  for i = 1, #options do
    local value, label, disabled = read_option(name, i, options[i])
    list[i] = { value = value, label = label, disabled = disabled }
  end
  return list
end

function widgets.radio_group(opts)
  local rest = read("radio_group", RADIO, opts)
  if not opts.options then fail("radio_group", "opts.options is required") end
  local options, value, on_change = read_options("radio_group", opts.options), opts.value, opts.on_change
  local all_disabled = opts.disabled

  local rows, current = {}, nil
  for i, option in ipairs(options) do
    local selected = value ~= nil and option.value == value
    if selected then current = i end
    local disabled = option.disabled or all_disabled
    rows[i] = div({
      style = disabled and disabled_row_style or row_style,
      on_click = disabled and swallow or function(ev)
        if selected or not on_change then return false end
        return on_change(option.value, ev)
      end,
    }, labelled(radio_mark[selected and "on" or "off"], option.label))
  end

  --- Goes to the next option that isn't disabled, and around at the ends.
  local function move(delta)
    return function(ev)
      local i = current or (delta > 0 and 0 or #options + 1)
      for _ = 1, #options do
        i = (i + delta - 1) % #options + 1
        if not options[i].disabled then
          if i == current or not on_change then return false end
          return on_change(options[i].value, ev)
        end
      end
      return false
    end
  end
  if not all_disabled then
    local back, forward = move(-1), move(1)
    rest.on_key_down = on_keys(rest.on_key_down, {
      up = back, left = back, down = forward, right = forward,
      space = function(ev) return not current and forward(ev) end,
    })
  end
  rest.style = styled("radio_group", group_style, opts.style)
  interactive(rest, all_disabled)
  return element("radio_group", rest, rows)
end

-- Slider and progress bar ----------------------------------------------------

local KNOB = 16 -- px

local SLIDER = {
  value = "number", min = "number", max = "number", step = "number",
  on_change = "function", disabled = "boolean", on_click = false, on_mouse_drag = false,
}
local SLIDER_STYLE = {
  flex = true, items_center = true, w_full = true, h = "20px", px = KNOB / 2 .. "px", rounded = "10px",
}
local slider_style = gpui.style({ SLIDER_STYLE, cursor_pointer = true })
local disabled_slider_style = gpui.style({ SLIDER_STYLE, cursor_default = true })
local rail_style = gpui.style({ relative = true, w_full = true, h = "4px", rounded_full = true, bg = "@control_active" })
local fill_style = gpui.style({ h_full = true, rounded_full = true, bg = "@accent" })
local knob_style = gpui.style({
  absolute = true, size = KNOB .. "px", top = (4 - KNOB) / 2 .. "px", ml = -KNOB / 2 .. "px",
  rounded_full = true, bg = "@accent", border_2 = true, border_color = "@surface", shadow_sm = true,
})
-- Not half transparent: the rail would show through the knob.
local GRAY = { bg = "@control_border" }
local disabled_fill_style = gpui.style({ fill_style, GRAY })
local disabled_knob_style = gpui.style({ knob_style, GRAY })

local function percent(fraction)
  return floor(fraction * 10000 + 0.5) / 100 .. "%"
end

local function finite(name, key, n)
  if n ~= n or n == math.huge or n == -math.huge then
    fail(name, ("opts.%s must be a finite number, got %s"):format(key, tostring(n)))
  end
  return n
end

function widgets.slider(opts)
  local rest = read("slider", SLIDER, opts)
  local min = finite("slider", "min", opts.min or 0)
  local max = finite("slider", "max", opts.max or 100)
  local step = finite("slider", "step", opts.step or 1)
  if not opts.value then fail("slider", "opts.value is required") end
  local value = finite("slider", "value", opts.value)
  if min >= max then fail("slider", ("opts.min (%s) must be less than opts.max (%s)"):format(min, max)) end
  if step <= 0 then fail("slider", "opts.step must be greater than 0") end
  local on_change, disabled = opts.on_change, opts.disabled

  --- Tells the app about the step nearest to `n`, unless that is the value.
  local function change(n, ev)
    if n > min and n < max then n = min + floor((n - min) / step + 0.5) * step end
    if n > max or n < min then n = n > max and max or min end
    n = tonumber(("%.12g"):format(n)) -- 0.1 * 3 is 0.30000000000000004
    if n == value or not on_change then return false end
    return on_change(n, ev)
  end

  if not disabled then
    rest.on_mouse_drag = function(ev)
      if ev.phase == "end" then return false end
      -- The elements around a slider are neither dragged nor clicked.
      if ev.phase == "start" then ev:stop_propagation() end
      local fraction = (ev.x - ev.bounds.x - KNOB / 2) / (ev.bounds.width - KNOB)
      if fraction ~= fraction then return false end
      fraction = fraction < 0 and 0 or fraction > 1 and 1 or fraction
      return change(min + fraction * (max - min), ev)
    end
    local function by(steps)
      return function(ev) return change(value + steps * step, ev) end
    end
    local less, more = by(-1), by(1)
    rest.on_key_down = on_keys(rest.on_key_down, {
      left = less, down = less, right = more, up = more, pagedown = by(-10), pageup = by(10),
      home = function(ev) return change(min, ev) end,
      ["end"] = function(ev) return change(max, ev) end,
    })
  end
  rest.style = styled("slider", disabled and disabled_slider_style or slider_style, opts.style)
  interactive(rest, disabled)

  local shown = value < min and min or value > max and max or value
  local at = percent((shown - min) / (max - min))
  return element("slider", rest, div({ style = rail_style }, {
    div({ style = { disabled and disabled_fill_style or fill_style, w = at } }),
    div({ style = { disabled and disabled_knob_style or knob_style, left = at } }),
  }))
end

local PROGRESS = { value = "number", max = "number", color = "any" }
local bar_style = gpui.style({ w_full = true, h = "6px", rounded_full = true, bg = "@control_active", overflow_hidden = true })

function widgets.progress(opts)
  local rest = read("progress", PROGRESS, opts or {})
  opts = opts or {}
  local max = finite("progress", "max", opts.max or 100)
  if max <= 0 then fail("progress", "opts.max must be greater than 0") end
  local value, color = opts.value, opts.color or "@accent"
  rest.style = styled("progress", bar_style, opts.style)
  -- Also for a bar with a value: it checks the color.
  local sweep = (not value or opts.color) and host.sweep("progress", color)
  if not value then return element("progress", rest, sweep) end
  local fraction = finite("progress", "value", value) / max
  fraction = fraction < 0 and 0 or fraction > 1 and 1 or fraction
  return element("progress", rest, div({ style = { fill_style, w = percent(fraction), bg = color } }))
end

-- Text field -----------------------------------------------------------------

local FIELD = {
  label = "child", hint = "child", error = "child", input_style = "any", disabled = "boolean",
  value = "element", placeholder = "element", on_change = "element", on_submit = "element",
  multiline = "element", rows = "element",
}
local field_style = gpui.style({ flex = true, flex_col = true, gap = 1, w_full = true, min_w = 0, text_sm = true })
local field_label_style = gpui.style({ font_weight = "medium" })
local hint_style = gpui.style({ text_xs = true, text_color = "@muted" })
local error_style = gpui.style({ text_xs = true, text_color = "@error" })
local INPUT = {
  w_full = true, px = 2.5, py = "5px", line_height = "20px", rounded = "6px",
  border_1 = true, border_color = "@control_border", bg = "@surface", focus = { border_color = "@focus" },
}
local input_style = gpui.style(INPUT)
local invalid_style = gpui.style({ INPUT, border_color = "@error", focus = { border_color = "@error" } })
local disabled_input_style = gpui.style({ INPUT, DISABLED, min_h = "32px" })

function widgets.text_field(opts)
  local rest = read("text_field", FIELD, opts)
  local problem, input = opts.error or nil, nil
  if opts.disabled then
    -- gpui.ui.input can't be disabled, so this only looks like one.
    local value = opts.value
    local empty = value == nil or value == ""
    input = element("text_field", {
      id = rest.id, tooltip = rest.tooltip, on_click = swallow,
      style = styled("text_field", disabled_input_style, opts.input_style),
    }, tostring(empty and opts.placeholder or value or ""))
  else
    rest.style = styled("text_field", problem and invalid_style or input_style, opts.input_style)
    input = host.input("text_field", rest)
  end
  local message = problem or opts.hint
  return element("text_field", { style = styled("text_field", field_style, opts.style) }, {
    opts.label and div({ style = field_label_style }, opts.label) or false, -- nil would end the list
    input,
    message and div({ style = problem and error_style or hint_style }, message),
  })
end

for name, widget in pairs(widgets) do gpui.ui[name] = widget end

return {
  one_of = one_of, read = read, styled = styled, lazy = lazy, swallow = swallow,
  interactive = interactive, on_keys = on_keys, finite = finite,
  read_option = read_option, read_options = read_options, button = button, BUTTON = BUTTON, DISABLED = DISABLED,
}
