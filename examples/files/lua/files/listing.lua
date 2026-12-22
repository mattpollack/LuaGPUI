-- The left pane: the entries of the directory.

local fs = require("files.fs")
local menu = require("files.menu")
local state = require("files.state")
local theme = require("files.theme")

local M = {}

local ICONS = {
  directory = { "assets/folder.svg", "@folder" },
  image = { "assets/image.svg", "@image" },
}
local FILE_ICON = { "assets/file.svg", "@file" }

function M.icon(entry, size)
  local icon = ICONS[entry.kind] or FILE_ICON
  return gpui.ui.svg({ path = icon[1], style = { size = size, flex_none = true, text_color = icon[2] } })
end

local function muted(text)
  return gpui.ui.text(text, { style = { truncate = true, text_color = "@muted" } })
end

local COLUMNS = {
  { title = "Name", cell = function(entry)
    return gpui.ui.div({ style = { flex = true, items_center = true, gap = 2 } }, {
      M.icon(entry, "16px"),
      gpui.ui.text(entry.label, { style = { truncate = true } }),
      entry.link and gpui.ui.text("↗", { style = { flex_none = true, text_color = "@muted" } }),
    })
  end },
  { title = "Size", width = theme.size_width, align = "right", cell = function(entry)
    return muted(entry.kind == "directory" and "–" or fs.format_size(entry.size))
  end },
  { title = "Modified", width = theme.date_width, align = "right", cell = function(entry)
    return muted(fs.format_time(entry.mtime))
  end },
}

--- props: `entries` (a new table when they change), `selected` (an index),
--- `message` (shown when there are no entries).
M.Listing = gpui.component({
  name = "Listing",
  render = function(_, props)
    return gpui.ui.table({
      id = "entries",      -- state.lua scrolls it
      focusable = false,   -- the focus stays on "root", and init.lua binds the keys
      columns = COLUMNS, rows = props.entries, selected = props.selected, row_height = theme.row_height,
      on_select = state.select,
      on_activate = function(i)
        state.select(i)
        state.open()
      end,
      row_options = function(entry, i)
        return {
          context_menu = function()
            state.select(i)   -- the commands are about the selected entry
            return menu.entry(entry)
          end,
        }
      end,
      empty = props.message,
    })
  end,
})

return M
