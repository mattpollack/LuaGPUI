-- The window: top bar, the two panes, status bar.

local fs = require("files.fs")
local listing = require("files.listing")
local preview = require("files.preview")
local state = require("files.state")
local theme = require("files.theme")

local M = {}

local MAX_CRUMBS = 6

local function crumb(label, path)
  return gpui.ui.div({
    style = { px = 1.5, py = 0.5, rounded_md = true, flex_none = true, cursor_pointer = true,
              hover = { bg = theme.raised } },
    on_click = function() state.cd(path) end,
  }, { label })
end

--- The path, as segments that go to their directory.
local function breadcrumb(dir)
  local paths = {}
  local path = dir
  while path ~= "/" do
    table.insert(paths, 1, path)
    path = fs.split(path)
  end
  local children = { crumb("/", "/") }
  local first = math.max(1, #paths - MAX_CRUMBS + 1)
  for i = first, #paths do
    local _, name = fs.split(paths[i])
    if i > 1 then
      children[#children + 1] = gpui.ui.text(i == first and "… ›" or "›",
        { style = { flex_none = true, text_color = theme.muted } })
    end
    children[#children + 1] = crumb(fs.utf8(name), paths[i])
  end
  return gpui.ui.div({
    style = { flex_1 = true, min_w = 0, overflow_hidden = true, flex = true, items_center = true, gap = 0.5 },
  }, children)
end

local function input(opts, style)
  opts.style = { px = 2.5, py = 1, rounded_md = true, bg = theme.panel, border_1 = true,
                 border_color = theme.border, focus = { border_color = theme.accent } }
  for key, value in pairs(style) do opts.style[key] = value end
  return gpui.ui.input(opts)
end

local function top_bar(s)
  return gpui.ui.div({
    style = { flex = true, flex_none = true, items_center = true, gap = 3, px = 3, py = 2 },
  }, {
    breadcrumb(s.dir),
    input({
      id = "filter", value = s.filter, placeholder = "Filter  /",
      on_change = function(ev) state.set_filter(ev.value) end,
      on_submit = function() state.focus_list() end,
    }, { w = 56, flex_none = true }),
  })
end

local function status_bar(s)
  local left
  if s.prompt then
    left = input({
      id = "prompt", placeholder = "Command, e.g. Cd ~/Documents",
      on_submit = function(ev) state.run_command(ev.value) end,
    }, { flex_1 = true })
  elseif s.error then
    left = gpui.ui.text(s.error, { style = { flex_1 = true, min_w = 0, truncate = true, text_color = theme.error } })
  else
    local text = ("%d of %d entries"):format(#s.shown, #s.entries)
    if s.loading then text = "Reading " .. fs.utf8(s.loading) .. " …" end
    left = gpui.ui.text(text, { style = { flex_1 = true, min_w = 0, truncate = true } })
  end
  return gpui.ui.div({
    style = { flex = true, flex_none = true, items_center = true, gap = 4, px = 4, h = 9,
              text_xs = true, text_color = theme.muted },
  }, {
    left,
    gpui.ui.text("j k move   ⏎ open   - up   / filter   . hidden   : command", { style = { flex_none = true } }),
  })
end

local function pane(style, child)
  style.min_w, style.overflow_hidden, style.bg = 0, true, theme.panel
  style.rounded_lg, style.border_1, style.border_color = true, true, theme.border
  return gpui.ui.div({ style = style }, { child })
end

local function empty_message(s)
  if s.loading then return "" end
  if s.filter ~= "" then return "No matches" end
  return #s.entries > 0 and "Only hidden files (. shows them)" or "Nothing here"
end

function M.render()
  local s = state.data
  local entry = state.selected()
  local path = entry and fs.join(s.dir, entry.name)
  return gpui.ui.div({
    -- Focusable, so that keys work when no input has the focus.
    id = "root", focusable = true, key_context = "Files",
    style = { size_full = true, flex = true, flex_col = true, bg = theme.bg,
              text_color = theme.text, text_sm = true },
  }, {
    top_bar(s),
    gpui.ui.div({ style = { flex_1 = true, min_h = 0, flex = true, gap = 2, px = 2 } }, {
      pane({ flex_1 = true }, listing.Listing({
        entries = s.shown, selected = s.index, message = empty_message(s),
      })),
      pane({ w = "45%", flex_none = true }, entry and preview({
        key = path .. "@" .. entry.mtime .. "/" .. entry.size, entry = entry, dir = s.dir, path = path,
      })),
    }),
    status_bar(s),
  })
end

return M
