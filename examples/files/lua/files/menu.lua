-- The menu bar: the default menus, with File, View and Go among them. The items
-- run the commands of plugin/files.lua and the actions of state.lua.

local state = require("files.state")

local M = {}

function M.menus()
  return {
    gpui.menu.default("app"),
    { label = "File", items = {
      { label = "Open in Default App", rhs = "OpenWith", keys = "cmd-o" },
      { label = "Show in Finder", rhs = "Reveal", keys = "cmd-shift-r" },
      { label = "Copy Path", rhs = "CopyPath", keys = "cmd-alt-c" },
    } },
    gpui.menu.default("edit"),
    { label = "View", items = {
      -- state.lua keeps the check mark up to date.
      { id = "hidden", label = "Show Hidden Files", checked = state.data.hidden, rhs = state.toggle_hidden },
      { label = "Filter", rhs = state.focus_filter, keys = "cmd-f" },
      "-",
      -- init.lua binds this key in the window only, so the menu has to be told.
      { label = "Refresh", rhs = "Refresh", keys = "cmd-r" },
    } },
    { label = "Go", items = {
      { label = "Enclosing Folder", rhs = state.parent, keys = "cmd-up" },
      { label = "Home", rhs = "Cd ~", keys = "cmd-shift-h" },
    } },
    gpui.menu.default("window"),
  }
end

return M
