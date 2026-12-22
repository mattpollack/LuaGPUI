-- Hot reload. Run it with --watch, then edit and save any file in this
-- directory: the open window changes, and the count stays.
--   luagpui --watch examples/reload/init.lua
-- Without --watch, the "Reload" button (:Reload) does the same.

local ui = require("ui")

-- gpui.g is never reset, so state kept there survives reloads.
gpui.g.count = gpui.g.count or 0
gpui.g.reloads = gpui.g.reloads or 0

-- Reloading this file removes the autocmds it created before.
gpui.api.create_autocmd("LuaReload", {
  desc = "Count reloads",
  callback = function(ev)
    gpui.g.reloads = gpui.g.reloads + 1
    print("reloaded " .. table.concat(ev.data.files, ", "))
  end,
})

-- When this file is reloaded, open_window reuses the open window: try a new title.
gpui.api.open_window({
  title = "Hot reload",
  width = 420,
  height = 260,
  render = function()
    return ui.view(gpui.g)
  end,
})
