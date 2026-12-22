-- luagpui examples/form.lua
-- A form: tab order, focus styles, on_focus/on_blur, a multi-line input, undo.
--   * tab and shift-tab move between the fields and the buttons. The "?" is
--     left out (tab_stop = false), and "Send" comes before "Clear" (tab_index).
--   * A field is checked when it loses the focus, and shows a hint while it has it.
--   * enter goes to the next field; in the notes it adds a line, and cmd-enter
--     (ctrl-enter) sends the form. cmd-z and cmd-shift-z undo and redo.
--   * enter or space presses the focused button.

local win
local form = {}      -- the texts, by field
local errors = {}    -- the problem with a field, if any
local focused        -- the id of the focused field
local status = "Fill in the form."
local show_help = false

local fields = {
  { id = "name", label = "Name", placeholder = "Ada Lovelace", hint = "What should we call you?",
    check = function(text) return not text:match("%S") and "Please enter a name" or nil end },
  { id = "email", label = "Email", placeholder = "ada@example.com", hint = "We never share it.",
    check = function(text) return not text:match("^%S+@%S+%.%S+$") and "This is not an email address" or nil end },
  { id = "notes", label = "Notes", placeholder = "Anything else?", hint = "cmd-enter sends the form.",
    multiline = true, check = function() end },
}

local function clear()
  for _, field in ipairs(fields) do form[field.id] = "" end
  errors = {}
  gpui.api.focus(win, "name")
end

local function send()
  for _, field in ipairs(fields) do errors[field.id] = field.check(form[field.id]) end
  for _, field in ipairs(fields) do
    if errors[field.id] then
      status = "Not sent."
      gpui.api.focus(win, field.id)
      return
    end
  end
  local _, breaks = form.notes:gsub("\n", "")
  status = ("Sent! %s, with %d line(s) of notes."):format(form.name, form.notes == "" and 0 or breaks + 1)
  clear()
end

local function field_row(index, field)
  local id = field.id
  local message = errors[id] or (focused == id and field.hint) or ""
  return gpui.ui.div({ style = { flex = true, flex_col = true, gap = 1 } }, {
    gpui.ui.text(field.label, { style = { font_weight = "semibold",
      text_color = focused == id and 0x89b4fa or 0xcdd6f4 } }),
    gpui.ui.input({
      id = id, value = form[id], placeholder = field.placeholder,
      multiline = field.multiline, rows = field.multiline and 4 or nil,
      style = { px = 3, py = 1.5, rounded_md = true, bg = 0x313244, border_1 = true,
                border_color = errors[id] and 0xf38ba8 or 0x45475a, focus = { border_color = 0x89b4fa } },
      on_change = function(ev) form[id], errors[id] = ev.value, nil end,
      on_submit = function()
        if field.multiline then send() else gpui.api.focus(win, fields[index + 1].id) end
      end,
      on_focus = function() focused = id end,
      on_blur = function(ev)
        focused = nil
        if ev.value ~= "" then errors[id] = field.check(ev.value) end
      end,
    }),
    gpui.ui.div({ style = { h = "18px", text_sm = true, text_color = errors[id] and 0xf38ba8 or 0x7f849c } },
      { message }),
  })
end

local function button(label, opts, style)
  local base = { px = 4, py = 1.5, rounded_md = true, cursor_pointer = true, bg = 0x45475a,
                 border_1 = true, border_color = 0x45475a, hover = { opacity = 0.85 },
                 focus = { border_color = 0xf5e0dc } }
  for key, value in pairs(style or {}) do base[key] = value end
  opts.style, opts.focusable = base, true
  return gpui.ui.div(opts, { label })
end

local function render()
  local children = {}
  for index, field in ipairs(fields) do children[index] = field_row(index, field) end
  children[#children + 1] = gpui.ui.div({ style = { flex = true, gap = 2, items_center = true } }, {
    button("Clear", { id = "clear", tab_index = 2, on_click = clear }),
    button("Send", { id = "send", tab_index = 1, on_click = send },
      { bg = 0x89b4fa, border_color = 0x89b4fa, text_color = 0x1e1e2e }),
    button("?", { id = "help", tab_stop = false, on_click = function() show_help = not show_help end }),
    gpui.ui.text(status, { style = { ml = 2, flex_1 = true, min_w = 0, text_sm = true, text_color = 0xa6adc8 } }),
  })
  children[#children + 1] = show_help and gpui.ui.text(
    "tab: next field. enter: next field, or a new line in the notes. cmd-enter: send. cmd-z: undo.",
    { style = { text_sm = true, text_color = 0xa6adc8 } })
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 2, p = 5, size_full = true,
              bg = 0x1e1e2e, text_color = 0xcdd6f4 },
  }, children)
end

win = gpui.api.open_window({ title = "Form", width = 460, height = 520, render = render })
clear()
