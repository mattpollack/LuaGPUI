-- luagpui examples/todo.lua
-- A todo app: a text input, a virtualized list and a counter.
--   * Type a task and press enter to add it; the list scrolls to it.
--   * Click a task to toggle it, "x" to delete it.
--   * cmd-l (ctrl-l) empties the input, escape leaves it.

local todos = {
  { title = "Read the README", done = true },
  { title = "Write some Lua" },
  { title = "Build something" },
}
local draft = ""  -- the input's text: on_change stores it, render passes it back
local win

local function remaining()
  local n = 0
  for _, todo in ipairs(todos) do
    if not todo.done then n = n + 1 end
  end
  return n
end

local function add(title)
  title = title:match("^%s*(.-)%s*$")
  if title == "" then return end
  todos[#todos + 1] = { title = title }
  draft = ""  -- differs from the last value passed, so it replaces the text
  gpui.api.scroll_to(win, "todos", #todos)
end

local function button(label, style, on_click)
  local base = { px = 3, py = 1, rounded_md = true, cursor_pointer = true, bg = 0x45475a,
                 hover = { bg = 0x585b70 } }
  for k, v in pairs(style) do base[k] = v end
  return gpui.ui.div({ style = base, on_click = on_click }, { label })
end

local function row(i)
  local todo = todos[i]
  return gpui.ui.div({
    style = { size_full = true, flex = true, items_center = true, rounded_sm = true, justify_between = true, gap = 2, px = 3,
              hover = { bg = 0x313244 } },
  }, {
    gpui.ui.div({
      style = { flex = true, flex_1 = true, gap = 2, cursor_pointer = true, overflow_hidden = true },
      on_click = function() todo.done = not todo.done end,
    }, {
      gpui.ui.text(todo.done and "[x]" or "[ ]", { style = { font_family = "Menlo", text_color = 0x89b4fa } }),
      gpui.ui.text({ { todo.title, strikethrough = todo.done or false } },
                   { style = { truncate = true, text_color = todo.done and 0x6c7086 or 0xcdd6f4 } }),
    }),
    button("x", { px = 2, py = 0 }, function() table.remove(todos, i) end),
  })
end

local function render()
  local left = remaining()
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 3, p = 4, size_full = true,
              bg = 0x1e1e2e, text_color = 0xcdd6f4 },
  }, {
    gpui.ui.div({ style = { flex = true, gap = 2 } }, {
      gpui.ui.input({
        id = "new", value = draft, placeholder = "What needs doing?",
        style = { flex_1 = true, px = 3, py = 1, rounded_md = true, bg = 0x313244,
                  border_1 = true, border_color = 0x45475a, focus = { border_color = 0x89b4fa } },
        on_change = function(ev) draft = ev.value end,
        on_submit = function(ev) add(ev.value) end,
      }),
      button("Add", {}, function() add(draft) end),
    }),
    gpui.ui.list({
      id = "todos", count = #todos, render_item = row, item_height = "32px",
      -- The padding keeps the rows' backgrounds off the rounded corners.
      style = { flex_1 = true, p = 1, rounded_md = true, border_1 = true, border_color = 0x45475a },
    }),
    gpui.ui.div({ style = { flex = true, justify_between = true, items_center = true, text_sm = true } }, {
      ("%d of %d left"):format(left, #todos),
      left < #todos and button("Clear done", {}, function()
        local kept = {}
        for _, todo in ipairs(todos) do
          if not todo.done then kept[#kept + 1] = todo end
        end
        todos = kept
      end),
    }),
  })
end

win = gpui.api.open_window({ title = "Todo", width = 420, height = 480, render = render })
gpui.api.focus(win, "new")

gpui.keymap.set("Input", "secondary-l", function() draft = "" end, { desc = "Empty the input" })
gpui.keymap.set("Input", "escape", function() gpui.api.focus(win) end, { desc = "Leave the input" })
