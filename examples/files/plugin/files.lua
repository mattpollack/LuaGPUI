-- The file browser's commands. Run them with ":" in the window, or from Lua
-- with gpui.api.exec_command("Cd", "/tmp").

local state = require("files.state")

--- Completes a path of a directory. `path` is all that was typed of it, and may
--- contain spaces; the completions replace only `arglead`, its last word.
--- Like the list, it ignores case, both to match and to sort.
local function complete_dir(path, arglead)
  local parent = path:match("^.*/") or ""
  local start = path:sub(#parent + 1):lower()
  local found = {}
  for _, entry in ipairs(gpui.fs.readdir_sync(gpui.fs.abspath(parent, state.data.dir), { follow = true }) or {}) do
    local hidden = entry.name:sub(1, 1) == "." and start:sub(1, 1) ~= "."
    if entry.type == "directory" and not hidden and entry.name:sub(1, #start):lower() == start then
      found[#found + 1] = (parent .. entry.name .. "/"):sub(#path - #arglead + 1)
    end
  end
  table.sort(found, function(a, b)
    local a_lower, b_lower = a:lower(), b:lower()
    if a_lower ~= b_lower then return a_lower < b_lower end
    return a < b
  end)
  return found
end

gpui.api.create_user_command("Cd", function(ev)
  -- ev.args, not ev.fargs: a path may contain spaces.
  state.cd(ev.args ~= "" and ev.args or "~")
end, {
  desc = "Go to a directory (default: home)",
  complete = function(arglead, cmdline)
    return complete_dir(cmdline:match("^%S+%s+(.*)$") or "", arglead)
  end,
})

gpui.api.create_user_command("Refresh", function()
  state.refresh()
end, { desc = "Read the current directory again" })

gpui.api.create_user_command("CopyPath", function()
  state.copy_path()
end, { desc = "Copy the path of the selected entry" })

gpui.api.create_user_command("Reveal", function()
  state.reveal()
end, { desc = "Show the selected entry in Finder" })

gpui.api.create_user_command("OpenWith", function()
  state.open_with()
end, { desc = "Open the selected entry in its default app" })

gpui.api.create_user_command("Appearance", function(ev)
  gpui.theme.set_appearance(ev.args)
end, {
  desc = "light, dark, or system to follow the system",
  complete = function(arglead)
    local found = {}
    for _, mode in ipairs({ "light", "dark", "system" }) do
      if mode:sub(1, #arglead) == arglead then found[#found + 1] = mode end
    end
    return found
  end,
})
