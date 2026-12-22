-- A two-pane file browser in plain Lua.
--   luagpui examples/files/init.lua
--   luagpui examples/files/init.lua /usr/share
--   FILES_DIR=/usr/share luagpui examples/files/init.lua
--
-- j/k or up/down move, enter opens, backspace or - goes up, / filters,
-- . shows hidden files, cmd-r refreshes, : runs a command (:Cd ~/Documents, tab completes),
-- cmd-shift-p lists the commands, among them CopyPath, Reveal (in Finder), OpenWith
-- and Appearance (light, dark or system). The menu bar has most of this too, and a
-- right click on an entry some of it. The line between the panes can be dragged.
--
-- lua/files/state.lua   what is shown, and every action that changes it
-- lua/files/fs.lua      reading a directory, and how names, sizes and times are shown
-- lua/files/app.lua     the window: top bar, panes, status bar
-- lua/files/listing.lua, preview.lua   the panes, as components
-- lua/files/theme.lua   measures, shared styles, and colors for light and dark
-- lua/files/menu.lua    the menu bar, and the context menu of an entry
-- plugin/files.lua      the user commands

local app = require("files.app")
local menu = require("files.menu")
local state = require("files.state")

-- Reloading this file reuses the window (and its handle).
local win = gpui.api.open_window({ title = "Files", width = 1040, height = 680, render = app.render })

if state.start(win, arg[1] or os.getenv("FILES_DIR") or os.getenv("HOME") or "/") then
  gpui.api.focus(win, "root")   -- first start only: a reload leaves the focus alone
end

local function map(context, keys, fn, desc)
  gpui.keymap.set(context, keys, fn, { desc = desc })
end

-- Everywhere in the window, the inputs included.
map("Files", "down", function() state.move(1) end, "Next entry")
map("Files", "up", function() state.move(-1) end, "Previous entry")
map("Files", "escape", function() state.clear_filter() end, "Clear the filter, back to the list")
map("Files", "cmd-r", "Refresh", "Read the directory again")

-- Plain keys, which must stay typable in the inputs.
local LIST = "Files && !Input"
map(LIST, "j", function() state.move(1) end, "Next entry")
map(LIST, "k", function() state.move(-1) end, "Previous entry")
map(LIST, "enter", function() state.open() end, "Open the directory")
map(LIST, "backspace", function() state.parent() end, "Parent directory")
map(LIST, "-", function() state.parent() end, "Parent directory")
map(LIST, ".", function() state.toggle_hidden() end, "Show or hide dotfiles")
map(LIST, "/", function() state.focus_filter() end, "Filter")

gpui.cmdline.setup()   -- ":", except in the inputs
gpui.palette.setup({ key = "cmd-shift-p" })
gpui.menu.set(menu.menus())

