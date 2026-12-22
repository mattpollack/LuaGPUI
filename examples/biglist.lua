-- luagpui examples/biglist.lua
-- 100,000 rows with a filter. Only the visible rows are built, so scrolling
-- costs the same however long the list is.
--   * Type to filter the rows.
--   * "Top", "Middle" and "Bottom" scroll with gpui.api.scroll_to.
--   * Click a row to select it; up and down move the selection.

local TOTAL = 100000
local WORDS = { "amber", "basil", "cedar", "delta", "ember", "fjord", "grove", "hazel", "iris", "juniper" }

local names = {}
for i = 1, TOTAL do
  names[i] = ("%06d %s %s"):format(i, WORDS[i % 10 + 1], WORDS[math.floor(i / 10) % 10 + 1])
end

local shown = names    -- the rows that match the filter
local selected = 1     -- an index into `shown`
local built = 0        -- rows built by the current frame
local built_last = 0   -- ... and by the one before
local win

local function filter(text)
  text = text:lower()
  if text == "" then
    shown = names
  else
    shown = {}
    for _, name in ipairs(names) do
      if name:find(text, 1, true) then shown[#shown + 1] = name end
    end
  end
  selected = 1
  gpui.api.scroll_to(win, "rows", 1)
end

local function select_row(i)
  selected = math.max(1, math.min(i, #shown))
  gpui.api.scroll_to(win, "rows", selected)
end

local function row(i)
  built = built + 1
  return gpui.ui.div({
    style = { size_full = true, flex = true, items_center = true, rounded_sm = true, px = 3, cursor_pointer = true,
              bg = i == selected and 0x45475a or 0x1e1e2e, hover = { bg = 0x313244 } },
    on_click = function() selected = i end,
  }, { shown[i] })
end

local function button(label, index, align)
  return gpui.ui.div({
    style = { px = 3, py = 1, rounded_md = true, bg = 0x45475a, cursor_pointer = true,
              hover = { bg = 0x585b70 } },
    on_click = function()
      gpui.api.scroll_to(win, "rows", math.max(1, index), { align = align })
    end,
  }, { label })
end

local function render()
  built, built_last = 0, built
  return gpui.ui.div({
    style = { flex = true, flex_col = true, gap = 3, p = 4, size_full = true,
              bg = 0x1e1e2e, text_color = 0xcdd6f4, text_sm = true },
    -- The input leaves up and down to its parents.
    on_key_down = function(ev)
      if ev.key == "down" then select_row(selected + 1)
      elseif ev.key == "up" then select_row(selected - 1)
      else return false end
    end,
  }, {
    gpui.ui.div({ style = { flex = true, gap = 2 } }, {
      gpui.ui.input({
        id = "filter", placeholder = "Filter, e.g. cedar",
        style = { flex_1 = true, px = 3, py = 1, rounded_md = true, bg = 0x313244,
                  border_1 = true, border_color = 0x45475a, focus = { border_color = 0x89b4fa } },
        on_change = function(ev) filter(ev.value) end,
      }),
      button("Top", 1, "top"),
      button("Middle", math.floor(#shown / 2), "center"),
      button("Bottom", #shown, "bottom"),
    }),
    gpui.ui.list({
      id = "rows", count = #shown, render_item = row, item_height = "24px",
      -- The padding keeps the rows' backgrounds off the rounded corners.
      style = { flex_1 = true, p = 1, rounded_md = true, border_1 = true, border_color = 0x45475a },
    }),
    ("%d of %d rows, %d built for the last frame"):format(#shown, TOTAL, built_last),
  })
end

win = gpui.api.open_window({ title = "100,000 rows", width = 560, height = 600, render = render })
gpui.api.focus(win, "filter")
