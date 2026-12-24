-- gpui.ui.row, column, grid, overlay, scroll, center, expand, spacer and divider,
-- loaded by widgets.rs. Receives the `gpui` table and `host`, see widgets.lua.
--
-- They are divs whose flex and grid keys are chosen by a few options that mean the
-- same everywhere. An app may use one for almost every element, so a call only looks
-- its style up: the finished styles are the leaves of a tree, in which each option
-- and then its value lead one step down (`next` may list equal options in different
-- orders; then they have several leaves). Options are checked when a leaf is made.

local gpui, host = ...

local type, next = type, next
local element, fail, ELEMENT = host.element, host.fail, host.options

local LEAF = {}         -- the key of a finished style in the tree
local MAX_NODES = 2000  -- An animated width makes new ones: then start again.
local NONE = {}

local function set(...)
  local names, choices = { ... }, {}
  for _, name in ipairs(names) do choices[name] = true end
  choices.names = names
  return choices
end

-- Options --------------------------------------------------------------------

local checks = {}

function checks.length(value, key)
  local kind = type(value)
  if kind == "string" then
    -- Only sizes can be "auto".
    local style = (key == "width" or key == "height") and { w = value } or { gap = value }
    return pcall(gpui.style, style), "a length"
  end
  return kind == "number" and value >= 0 and value < math.huge, "a length"
end

function checks.grow(value)
  if type(value) == "boolean" then return true end
  return type(value) == "number" and value >= 0 and value < math.huge, "true or a number"
end

function checks.count(value)
  return type(value) == "number" and value >= 1 and value <= 1000 and value % 1 == 0, "a whole number from 1"
end

function checks.boolean(value) return type(value) == "boolean", "a boolean" end

--- The options that every container has, and `own`.
local function options(own)
  local all = {
    padding = "length", padding_x = "length", padding_y = "length",
    width = "length", height = "length", grow = "grow", fill = "boolean",
  }
  for key, kind in next, own do all[key] = kind end
  return all
end

local function check(name, spec, opts)
  for key, value in next, opts do
    local kind = spec.options[key]
    if type(kind) == "table" then
      if type(value) ~= "string" or value == "names" or not kind[value] then
        fail(name, ("opts.%s must be one of %s, got '%s'"):format(key, table.concat(kind.names, ", "), tostring(value)))
      end
    elseif kind then
      local ok, wanted = checks[kind](value, key)
      if not ok then
        local got = (type(value) == "string" and "'" .. value .. "'") or (type(value) == "number" and tostring(value)) or type(value)
        fail(name, ("opts.%s must be %s, got %s"):format(key, wanted, got))
      end
    end
  end
end

--- Checks the options, and makes and keeps their style.
local function make(name, spec, opts)
  check(name, spec, opts)
  if spec.nodes > MAX_NODES then spec.tree, spec.nodes = {}, 0 end
  local node = spec.tree
  for key, value in next, opts do
    if spec.options[key] then
      local values = node[key]
      if not values then
        values = {}
        node[key] = values
      end
      node = values[value]
      if not node then
        node = {}
        values[value] = node
        spec.nodes = spec.nodes + 1
      end
    end
  end
  -- Of the outer element only, or a table with more of them.
  local leaf = spec.style(opts)
  if type(leaf) ~= "table" then leaf = { outer = leaf } end
  node[LEAF] = leaf
  return leaf
end

--- What the arguments of `name` stand for: its style from `spec`, the options for the
--- element, and the children. `fn(opts, children)`, or everything in one: the children
--- alone, or a list of them that has the options, too.
local function read(name, spec, opts, children)
  local kind, mixed = type(opts), false
  if kind ~= "table" then
    if opts == nil then
      opts = NONE
    elseif children == nil and (kind == "userdata" or kind == "string" or kind == "number") then
      opts, children = NONE, opts
    else
      fail(name, "opts must be a table, got " .. kind)
    end
  elseif children == nil and opts[1] ~= nil then
    children, mixed = opts, true
  end
  local own, node, rest, style = spec.options, spec.tree, {}, nil
  for key, value in next, opts do
    if own[key] then
      node = node and node[key]
      node = node and node[value]
    elseif key == "style" then
      style = value
    elseif ELEMENT[key] then
      rest[key] = value
    elseif type(key) ~= "number" then
      fail(name, "unknown option '" .. tostring(key) .. "'")
    elseif not mixed then
      fail(name, children == nil and "the first child is nil (use false to leave one out)"
        or "children must be in opts or in the second argument, not in both")
    end
  end
  local leaf = node and node[LEAF] or make(name, spec, opts)
  if style == nil then
    rest.style = leaf.outer
  elseif type(style) == "table" or type(style) == "userdata" then
    rest.style = { leaf.outer, style }
  else
    fail(name, "opts.style must be a style table, got " .. type(style))
  end
  return rest, children, leaf
end

local function spec(own, style)
  return { options = options(own), style = style, tree = {}, nodes = 0 }
end

-- Styles ----------------------------------------------------------------------

-- All the room there is. In a row or column, `flex_basis` stands above the size along
-- the axis, so that it shares the room with its siblings.
local FILL = { size_full = true, flex_grow = 1, flex_shrink = 1, flex_basis = 0, min_w = 0, min_h = 0 }

--- The place in the parent.
local function outside(opts, fill)
  local sized = opts.width or opts.height
  if opts.fill or fill and opts.fill == nil and opts.grow == nil and not sized then return FILL end
  local grow = opts.grow == true and 1 or opts.grow
  return {
    w = opts.width, h = opts.height,
    -- Without a minimum of 0, long text would push what comes after it out.
    grow and { flex_grow = grow, flex_shrink = 1, flex_basis = 0, min_w = 0, min_h = 0 }
      or sized and { flex_none = true } or nil,
  }
end

--- The place of what is inside.
local function inside(opts, align)
  return {
    p = opts.padding, px = opts.padding_x, py = opts.padding_y, gap = opts.gap,
    ["items_" .. (opts.align or align)] = true,
    ["justify_" .. (opts.justify or "start")] = true,
    flex_wrap = opts.wrap or nil,
  }
end

local ROW, COLUMN = { flex = true }, { flex = true, flex_col = true }
local ALIGN = set("start", "center", "end", "stretch")
local JUSTIFY = set("start", "center", "end", "between", "around", "evenly")

-- Row, column, center ----------------------------------------------------------

local function container(name, spec)
  gpui.ui[name] = function(opts, children)
    local rest, content = read(name, spec, opts, children)
    return element(name, rest, content)
  end
end

container("row", spec({
  gap = "length", align = set("start", "center", "end", "stretch", "baseline"), justify = JUSTIFY, wrap = "boolean",
}, function(opts)
  return gpui.style({ ROW, inside(opts, "center"), outside(opts) })
end))

container("column", spec({ gap = "length", align = ALIGN, justify = JUSTIFY }, function(opts)
  return gpui.style({ COLUMN, inside(opts, "stretch"), outside(opts) })
end))

container("center", spec({ gap = "length" }, function(opts)
  return gpui.style({ COLUMN, inside(opts, "center"), { justify_center = true, text_center = true }, outside(opts, true) })
end))

-- Grid, expand ------------------------------------------------------------------

container("grid", spec({ columns = "count", gap = "length" }, function(opts)
  return gpui.style({
    { grid = true, grid_cols = opts.columns or 2, gap = opts.gap,
      p = opts.padding, px = opts.padding_x, py = opts.padding_y },
    outside(opts),
  })
end))

-- A grid with one cell: its child fills that in both directions, whatever it is.
local CELL = { grid = true, grid_cols = 1, grid_rows = 1 }

container("expand", spec({}, function(opts)
  return gpui.style({
    CELL, { p = opts.padding, px = opts.padding_x, py = opts.padding_y, self_stretch = true }, outside(opts, true),
  })
end))

-- Overlay -------------------------------------------------------------------------

local PLACES = {
  top_left = { "start", "start" }, top = { "start", "center" }, top_right = { "start", "end" },
  left = { "center", "start" }, center = { "center", "center" }, right = { "center", "end" },
  bottom_left = { "end", "start" }, bottom = { "end", "center" }, bottom_right = { "end", "end" },
}

local overlay = spec({
  align = set("center", "top_left", "top", "top_right", "left", "right", "bottom_left", "bottom", "bottom_right"),
}, function(opts)
  local place = PLACES[opts.align or "center"]
  return {
    outer = gpui.style({ { relative = true }, CELL, outside(opts) }),
    layer = gpui.style({
      COLUMN, { absolute = true, inset = 0, p = opts.padding, px = opts.padding_x, py = opts.padding_y,
                ["justify_" .. place[1]] = true, ["items_" .. place[2]] = true },
    }),
  }
end)

function gpui.ui.overlay(opts, children)
  local rest, content, leaf = read("overlay", overlay, opts, children)
  local layers = content
  if type(content) == "table" then
    layers = { content[1] }
    for i = 2, #content do
      layers[i] = content[i] and element("overlay", { style = leaf.layer }, content[i]) or false
    end
  end
  return element("overlay", rest, layers)
end

-- Scroll ----------------------------------------------------------------------------

local SCROLL = {
  y = { outer = { COLUMN, { overflow_y_scroll = true } }, inner = COLUMN, align = "stretch" },
  x = { outer = { ROW, { overflow_x_scroll = true } }, inner = ROW, align = "center" },
  both = { outer = { COLUMN, { items_start = true, overflow_scroll = true } }, inner = { COLUMN, { min_w = "full" } }, align = "stretch" },
}

local scroll = spec({ axis = set("y", "x", "both"), gap = "length", align = ALIGN, justify = JUSTIFY, stick_to_end = "boolean" }, function(opts)
  local axis = SCROLL[opts.axis or "y"]
  if opts.stick_to_end and opts.axis == "x" then
    fail("scroll", "opts.stick_to_end needs an area that scrolls down, not axis = \"x\"")
  end
  return {
    stick = opts.stick_to_end,
    outer = gpui.style({ axis.outer, { self_stretch = true, min_w = 0, min_h = 0 }, outside(opts, true) }),
    -- An element of its own, as large as the content: in the outer one, content that
    -- can be cut off would shrink instead of scrolling.
    inner = gpui.style({ axis.inner, inside(opts, axis.align), { flex_grow = 1, flex_shrink = 0 } }),
  }
end)

function gpui.ui.scroll(opts, children)
  local rest, content, leaf = read("scroll", scroll, opts, children)
  local area = element("scroll", rest, element("scroll", { style = leaf.inner }, content))
  if leaf.stick then return host.mark(area, "stick_to_end") end
  return area
end

-- Spacer, divider ----------------------------------------------------------------------

-- Along the parent's axis, whichever that is.
local rest_of_room = element("spacer", { style = gpui.style({ flex_grow = 1, flex_shrink = 1, flex_basis = 0 }) })

local sizes = { elements = {}, count = 0 }

function gpui.ui.spacer(size)
  if size == nil then return rest_of_room end
  local known = sizes.elements[size]
  if known then return known end
  if not checks.length(size) then
    fail("spacer", "size must be a length, got " .. (type(size) == "string" and "'" .. size .. "'" or tostring(size)))
  end
  if sizes.count > MAX_NODES then sizes.elements, sizes.count = {}, 0 end
  known = element("spacer", { style = gpui.style({ flex_none = true, flex_basis = size }) })
  sizes.elements[size], sizes.count = known, sizes.count + 1
  return known
end

local line_style = gpui.style({ flex_none = true, flex_basis = "1px", self_stretch = true, bg = "@border" })
local line = element("divider", { style = line_style })

function gpui.ui.divider(opts)
  if opts == nil then return line end
  if type(opts) ~= "table" then fail("divider", "opts must be a table, got " .. type(opts)) end
  local rest = {}
  for key, value in next, opts do
    if key ~= "style" and not ELEMENT[key] then fail("divider", "unknown option '" .. tostring(key) .. "'") end
    rest[key] = value
  end
  local style = opts.style
  if style ~= nil and type(style) ~= "table" and type(style) ~= "userdata" then
    fail("divider", "opts.style must be a style table, got " .. type(style))
  end
  rest.style = style and { line_style, style } or line_style
  return element("divider", rest)
end
