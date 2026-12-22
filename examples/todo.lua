-- luagpui examples/todo.lua
-- A todo app: a text input, a virtualized list and a counter.
--   * Type a task and press enter to add it; the list scrolls to it.
--   * Click a task to toggle it, "×" to delete it.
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

local function row(i)
  local todo = todos[i]
  return gpui.ui.div({
    style = { size_full = true, flex = true, items_center = true, rounded_sm = true, justify_between = true, gap = 2, px = 3,
              hover = { bg = "@hover" } },
  }, {
    gpui.ui.checkbox({
      checked = todo.done or false,
      label = gpui.ui.text({ { todo.title, strikethrough = todo.done or false } },
                           { style = { truncate = true, text_color = todo.done and "@muted" or nil } }),
      style = { flex_1 = true, min_w = 0 },
      on_change = function(done) todo.done = done end,
    }),
    gpui.ui.button({ label = "×", variant = "ghost", size = "sm", tooltip = "Delete",
                     on_click = function() table.remove(todos, i) end }),
  })
end

local function render()
  local left = remaining()
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 3, p = 4, size_full = true },
  }, {
    gpui.ui.div({ style = { flex = true, gap = 2 } }, {
      gpui.ui.text_field({
        id = "new", value = draft, placeholder = "What needs doing?", style = { flex_1 = true },
        on_change = function(ev) draft = ev.value end,
        on_submit = function(ev) add(ev.value) end,
      }),
      gpui.ui.button({ label = "Add", variant = "primary", on_click = function() add(draft) end }),
    }),
    gpui.ui.list({
      id = "todos", count = #todos, render_item = row, item_height = "32px",
      -- The padding keeps the rows' backgrounds off the rounded corners.
      style = { flex_1 = true, p = 1, rounded_md = true, border_1 = true, border_color = "@border" },
    }),
    gpui.ui.div({ style = { flex = true, justify_between = true, items_center = true, text_sm = true } }, {
      ("%d of %d left"):format(left, #todos),
      gpui.ui.button({ label = "Clear done", size = "sm", disabled = left == #todos, on_click = function()
        local kept = {}
        for _, todo in ipairs(todos) do
          if not todo.done then kept[#kept + 1] = todo end
        end
        todos = kept
      end }),
    }),
  })
end

win = gpui.api.open_window({ title = "Todo", width = 420, height = 480, render = render })
gpui.api.focus(win, "new")

gpui.keymap.set("Input", "secondary-l", function() draft = "" end, { desc = "Empty the input" })
gpui.keymap.set("Input", "escape", function() gpui.api.focus(win) end, { desc = "Leave the input" })
