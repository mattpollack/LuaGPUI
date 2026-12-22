-- gpui.ui.table, loaded by widgets.rs. Receives what popups.lua receives. A
-- header over a gpui.ui.list, whose rows are divs with one div for each cell.

local gpui, host, kit = ...

local type, next, floor = type, next, math.floor
local div, element, fail, mark = gpui.ui.div, host.element, host.fail, host.mark
local read, styled, on_keys = kit.read, kit.styled, kit.on_keys

local TABLE = {
  columns = "table", rows = "table", count = "number", get_row = "function", row_height = "number",
  selected = "number", on_select = "function", on_activate = "function", sort = "table",
  on_sort = "function", on_resize = "function", row_options = "function", empty = "child",
  on_click = false,
}
local COLUMN = {
  key = "any", title = "child", width = "number", flex = "number", min_width = "number",
  align = kit.one_of("left", "center", "right"), cell = "function", sortable = "boolean",
}
local HEADER = 28 -- px
local MIN_WIDTH = 40

local outer_style = gpui.style({
  flex = true, flex_col = true, relative = true, size_full = true, min_w = 0, min_h = 0,
  overflow_hidden = true, text_sm = true,
})
local header_style = gpui.style({
  flex = true, flex_none = true, h = HEADER .. "px", w_full = true, px = "6px", border_b_1 = true,
  border_color = "@border", text_xs = true, font_weight = "medium", text_color = "@muted",
})
local PAD = 4 -- px, above and below the rows
local list_style = gpui.style({ flex_1 = true, min_h = 0, mx = "6px", my = PAD .. "px" })
local ROW = { flex = true, items_center = true, size_full = true, rounded = "5px" }
local row_style = gpui.style({ ROW, hover = { bg = "@hover" } })
local selected_style = gpui.style({ ROW, bg = "@selected" })
local empty_style = gpui.style({
  absolute = true, top = HEADER .. "px", bottom = 0, left = 0, right = 0, p = 4, flex = true,
  items_center = true, justify_center = true, text_color = "@muted" })
local title_style = gpui.style({ min_w = 0, truncate = true })
local grip_style = gpui.style({
  absolute = true, right = 0, top = 0, bottom = 0, w = "9px", flex = true, justify_end = true, items_center = true,
  cursor_col_resize = true,
})
local grip_line = div({ style = { w = "1px", h = "14px", bg = "@border" } })
local arrows = {
  up = host.icon("chevron_up", { size = "12px", flex_none = true, text_color = "@text" }),
  down = host.icon("chevron_down", { size = "12px", flex_none = true, text_color = "@text" }),
}

-- The styles of a column's cells and of its header, by what it looks like.
-- (In a table for the reason given in style.lua.)
local known = { styles = {}, count = 0 }
local JUSTIFY = { center = "justify_center", right = "justify_end" }

local function column_styles(column)
  local width, flex, align = column.width, column.flex, column.align or "left"
  local min = column.min_width or MIN_WIDTH
  local key = (width or "") .. "|" .. (flex or "") .. "|" .. min .. "|" .. align
  local look = known.styles[key]
  if look then return look end
  -- Every width that a column has while it is dragged adds one.
  if known.count > 500 then known.styles, known.count = {}, 0 end
  known.count = known.count + 1
  local place = width and { flex_none = true, w = width .. "px" }
    or { flex_grow = flex or 1, flex_shrink = 1, flex_basis = 0, min_w = min .. "px" }
  local header = {
    place, px = "8px", h_full = true, flex = true, items_center = true, gap = "4px", relative = true,
    [JUSTIFY[align] or "justify_start"] = true,
  }
  look = {
    cell = gpui.style({ place, px = "8px", truncate = true, ["text_" .. align] = true }),
    header = gpui.style(header),
    sortable = gpui.style({ header, cursor_pointer = true, hover = { text_color = "@text" } }),
  }
  known.styles[key] = look
  return look
end

local function read_columns(columns)
  if #columns == 0 then fail("table", "opts.columns is empty") end
  for i = 1, #columns do
    local column = columns[i]
    if type(column) ~= "table" then
      fail("table", ("opts.columns[%d] must be a table, got %s"):format(i, type(column)))
    end
    for key, value in next, column do
      local kind = COLUMN[key]
      local got, wrong = type(value), nil
      if not kind then
        fail("table", ("opts.columns[%d]: unknown key '%s'"):format(i, tostring(key)))
      elseif kind == "child" then
        wrong = got ~= "string" and got ~= "number" and got ~= "userdata" and "a string or an element"
      elseif type(kind) == "table" then
        wrong = not (got == "string" and kind[value] and value ~= "names") and "one of " .. table.concat(kind.names, ", ")
      elseif kind ~= "any" and got ~= kind then
        wrong = "a " .. kind
      end
      if wrong then
        if got == "string" then got = "'" .. value .. "'" end
        fail("table", ("opts.columns[%d].%s must be %s, got %s"):format(i, key, wrong, got))
      end
    end
    if column.key == nil and not column.cell then
      fail("table", ("opts.columns[%d] needs key or cell"):format(i))
    end
    if column.width and column.flex then
      fail("table", ("opts.columns[%d] can't have both width and flex"):format(i))
    end
  end
end

local function header_cell(column, look, opts)
  local key, sort = column.key, opts.sort
  local on_sort = column.sortable ~= false and key ~= nil and opts.on_sort
  local on_resize = key ~= nil and opts.on_resize
  local sorted = sort and key ~= nil and sort.key == key
  local title = column.title
  if title == nil then title = key ~= nil and tostring(key) or "" end
  local cell = div({
    style = on_sort and look.sortable or look.header,
    on_click = on_sort and function(ev) return on_sort(key, sorted and not sort.desc or false, ev) end or nil,
  }, {
    div({ style = title_style }, title),
    sorted and arrows[sort.desc and "down" or "up"],
    on_resize and mark(div({
      style = grip_style,
      on_click = kit.swallow,
      on_mouse_drag = function(ev)
        if ev.phase == "start" then ev:stop_propagation() end
        local cell = host.bounds()
        if ev.phase ~= "move" or not cell then return false end
        local width = floor(ev.x - ev.offset_x + ev.bounds.width - cell.x + 0.5)
        width = math.max(width, column.min_width or MIN_WIDTH)
        if width == floor(cell.width + 0.5) then return false end
        return on_resize(key, width, ev)
      end,
    }, grip_line), "within"),
  })
  return on_resize and mark(cell, "anchor") or cell
end

function gpui.ui.table(opts)
  local rest = read("table", TABLE, opts)
  local columns, rows, get_row, count = opts.columns, opts.rows, opts.get_row, opts.count
  if not columns then fail("table", "opts.columns is required") end
  read_columns(columns)
  if rows then
    if get_row or count then fail("table", "opts.rows can't be used with count and get_row") end
    count = #rows
  elseif not (get_row and count) then
    fail("table", "opts.rows is required (or count and get_row)")
  end
  local selected, on_select, on_activate = opts.selected, opts.on_select, opts.on_activate
  local row_options, height = opts.row_options, opts.row_height or 28
  if height <= 0 then fail("table", "opts.row_height must be greater than 0") end

  local header, looks = {}, {}
  local n = #columns
  for c = 1, n do
    local look = column_styles(columns[c])
    looks[c] = look.cell
    header[c] = header_cell(columns[c], look, opts)
  end

  local function select(i, ev)
    if i == selected or not on_select then return false end
    return on_select(i, ev)
  end

  local function render_row(i)
    local row
    if rows then row = rows[i] else row = get_row(i) end
    local cells = {}
    for c = 1, n do
      local column, content = columns[c], nil
      if column.cell then
        content = column.cell(row, i)
      elseif row then
        content = row[column.key]
      end
      if type(content) == "boolean" and content then content = "true" end
      cells[c] = div({ style = looks[c] }, content)
    end
    local style = i == selected and selected_style or row_style
    local own = row_options and row_options(row, i)
    local function click(ev)
      if ev.click_count == 2 and on_activate then return on_activate(i, ev) end
      return select(i, ev)
    end
    if not own then
      return div({ style = style, on_click = (on_select or on_activate) and click or nil }, cells)
    end
    if type(own) ~= "table" then fail("table", "row_options must return a table, got " .. type(own)) end
    local merged = {}
    for key, value in next, own do merged[key] = value end
    merged.style = styled("table", style, own.style)
    if on_select or on_activate then
      local users = own.on_click
      merged.on_click = type(users) == "function" and function(ev)
        local result = users(ev)
        if host.stopped() then return result end
        local mine = click(ev)
        if result == false then return mine end
        return result
      end or users or click
    end
    return element("table", merged, cells)
  end

  -- The same id as the table's: gpui.api.scroll_to finds lists, focus finds the table.
  -- Without rows, too, for a scroll_to that comes before them.
  local body = mark(host.list("table", {
    id = rest.id, count = count, item_height = height .. "px", render_item = render_row, style = list_style,
  }), "reveal", selected and selected >= 1 and selected <= count and selected or nil)

  if on_select or on_activate then
    local function go(i, ev)
      if count == 0 then return false end
      return select(math.max(1, math.min(i, count)), ev)
    end
    local function by(delta)
      return function(ev)
        if not selected then return go(delta > 0 and 1 or count, ev) end
        return go(selected + delta, ev)
      end
    end
    local function page(sign)
      return function(ev)
        local bounds = host.bounds()
        local lines = bounds and floor((bounds.height - HEADER - 2 * PAD) / height) - 1 or 1
        return by(sign * math.max(lines, 1))(ev)
      end
    end
    rest.on_key_down = on_keys(rest.on_key_down, {
      up = by(-1), down = by(1), pageup = page(-1), pagedown = page(1),
      home = function(ev) return go(1, ev) end,
      ["end"] = function(ev) return go(count, ev) end,
      enter = on_activate and function(ev)
        if not selected or selected < 1 or selected > count then return false end
        return on_activate(selected, ev)
      end,
    })
    kit.interactive(rest, false)
  end
  rest.style = styled("table", outer_style, opts.style)
  local all = element("table", rest, {
    div({ style = header_style }, header), body,
    count == 0 and opts.empty and div({ style = empty_style }, opts.empty),
  })
  return mark(mark(all, "anchor"), "ring_inside")
end
