-- The part of `gpui.ui.div` and `gpui.ui.text` that runs before the Rust one:
-- it finds the parsed form of `opts.style`, so that Rust doesn't have to read
-- and check the table again in every frame.
--
-- Tables can change, and most style tables are new in every frame anyway, so
-- a table is recognised by what is in it now, never by its identity. Reading
-- a table is cheap here and expensive in Rust. Parsed styles are the leaves
-- of a tree: from the root, follow each key and then its value. (`next` may
-- list equal tables in different orders. Then they have several leaves.)

local div, text, widget, parse = ...
local type, next, rawget = type, next, rawget

-- The key of a node's parsed style: `false` if the table has mistakes.
local PARSED = {}
-- When the tree has this many nodes, start again.
local MAX_NODES = 10000
-- Tables nested deeper than this (`hover` is 2) are left to Rust.
local MAX_DEPTH = 4

-- The tree's `root`, and its number of `nodes`. Not two local variables that are
-- assigned to: LuaJIT 2.1 on ARM64 miscompiles reads of such an upvalue if it was
-- allocated less than 256 bytes before the global state (asm_fuseahuref takes the
-- negative offset for a register), and crashes. This is read for every element.
-- vendor/luajit-src fixes that, but an app that embeds LuaGPUI may be built without it.
local tree = { root = {}, nodes = 0 }

-- The node of the contents of `t`. If there is none, adds the first one that
-- is missing on the way to it, and returns nil. So a table's node exists only
-- after its contents came back a few times, and a style that is different every
-- time (an animated length) costs one node, not one for each key, and is never
-- parsed to be kept.
local function find(t, depth)
  local node = tree.root
  for key, value in next, t do
    if type(value) == "table" then
      -- The node stands for the contents, too.
      value = depth < MAX_DEPTH and find(value, depth + 1) or nil
    end
    if value == nil or value ~= value then return nil end -- NaN is no key
    local by_value = node[key]
    if not by_value then
      node[key] = { [value] = {} }
      tree.nodes = tree.nodes + 1
      return nil
    end
    node = by_value[value]
    if not node then
      by_value[value] = {}
      tree.nodes = tree.nodes + 1
      return nil
    end
  end
  return node
end

local function parsed(style)
  if tree.nodes > MAX_NODES then tree.root, tree.nodes = {}, 0 end
  local node = find(style, 1)
  if not node then return nil end
  local known = node[PARSED]
  if known == nil then
    known = parse(style) or false -- Rust will report the error
    node[PARSED] = known
  end
  return known or nil
end

-- `opts` without its style, and the style. Rust gets no `opts` if that leaves
-- nothing. If there is no parsed style, `opts` stays as it is.
local function split(opts)
  if type(opts) ~= "table" then return opts end
  local style = rawget(opts, "style")
  if type(style) == "table" then
    style = parsed(style)
  elseif type(style) ~= "userdata" then
    style = nil
  end
  if style and next(opts) == "style" and next(opts, "style") == nil then
    return nil, style
  end
  return opts, style
end

-- Tail calls, so that errors point at the caller's line.
return function(opts, children)
  local rest, style = split(opts)
  return div(rest, children, style)
end, function(content, opts)
  local rest, style = split(opts)
  return text(content, rest, style)
end, function(name, opts, children)
  local rest, style = split(opts)
  return widget(rest, children, style, name)
end
