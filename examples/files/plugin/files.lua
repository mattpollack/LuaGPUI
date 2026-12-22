-- The file browser's commands. Run them with ":" in the window, or from Lua
-- with gpui.api.exec_command("Cd", "/tmp").

local state = require("files.state")

gpui.api.create_user_command("Cd", function(ev)
  -- ev.args, not ev.fargs: a path may contain spaces.
  state.cd(ev.args ~= "" and ev.args or "~")
end, { desc = "Go to a directory (default: home)" })

gpui.api.create_user_command("Refresh", function()
  state.refresh()
end, { desc = "Read the current directory again" })
