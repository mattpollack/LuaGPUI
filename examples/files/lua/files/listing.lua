-- The left pane: the entries of the directory.

local fs = require("files.fs")
local state = require("files.state")
local theme = require("files.theme")

local M = {}

local ICONS = {
  directory = { "assets/folder.svg", "folder" },
  image = { "assets/image.svg", "image" },
}
local FILE_ICON = { "assets/file.svg", "file" }

function M.icon(entry, size)
  local icon = ICONS[entry.kind] or FILE_ICON
  return gpui.ui.svg({ path = icon[1], style = { size = size, flex_none = true, text_color = theme[icon[2]] } })
end

--- The columns of a row, shared by the header and the entries.
local function columns(name, size, date)
  return {
    gpui.ui.div({ style = { flex_1 = true, min_w = 0, flex = true, items_center = true, gap = 2 } }, name),
    gpui.ui.div({ style = { w = theme.size_width, flex_none = true, text_right = true } }, { size }),
    gpui.ui.div({ style = { w = theme.date_width, flex_none = true, text_right = true } }, { date }),
  }
end

-- A row's props change only if its entry or its selection does, so moving the
-- selection runs `render` for two rows.
local Row = gpui.component({
  name = "Row",
  render = function(_, props)
    local entry = props.entry
    local children = columns({
      M.icon(entry, "16px"),
      gpui.ui.text(entry.label, { style = { truncate = true, text_color = theme.text } }),
      entry.link and gpui.ui.text("↗", { style = { flex_none = true } }),
    }, entry.kind == "directory" and "–" or fs.format_size(entry.size), fs.format_time(entry.mtime))
    return gpui.ui.div({
      style = { size_full = true, flex = true, items_center = true, px = 3, rounded_md = true,
                text_color = theme.muted, bg = props.selected and theme.selected or nil,
                hover = not props.selected and { bg = theme.raised } or nil },
      on_click = function(ev)
        state.select(props.index)
        if ev.click_count == 2 then state.open() end
      end,
    }, children)
  end,
})

--- props: `entries` (a new table when they change), `selected` (an index),
--- `message` (shown when there are no entries).
M.Listing = gpui.component({
  name = "Listing",
  render = function(_, props)
    local entries = props.entries
    return gpui.ui.div({
      style = { size_full = true, flex = true, flex_col = true, relative = true },
    }, {
      gpui.ui.div({
        style = { flex = true, flex_none = true, px = 5, py = 1.5, text_xs = true, text_color = theme.muted,
                  border_b_1 = true, border_color = theme.border },
      }, columns({ "Name" }, "Size", "Modified")),
      -- Always there, even when empty: state.lua scrolls it.
      gpui.ui.list({
        id = "entries", count = #entries, item_height = theme.row_height,
        style = { flex_1 = true, mx = 2, my = 1 },
        render_item = function(i)
          return Row({ key = entries[i].name, entry = entries[i], index = i, selected = i == props.selected })
        end,
      }),
      #entries == 0 and gpui.ui.div({
        style = { absolute = true, top = 16, left = 0, right = 0, text_center = true, text_color = theme.muted },
      }, { props.message }),
    })
  end,
})

return M
