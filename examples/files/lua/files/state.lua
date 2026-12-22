-- What the browser shows, and the actions that change it. Key bindings,
-- commands and clicks all come through here.
--
-- It lives in gpui.g, so a reload of any file keeps the directory, the
-- selection and the filter.

local fs = require("files.fs")

local S = gpui.g.files
if not S then
  S = {
    win = nil,         -- the window handle
    dir = nil,         -- the directory that `entries` came from
    entries = {},      -- everything in it, sorted
    shown = {},        -- the entries that pass the filter; a new table on each change
    index = 1,         -- the selected one of `shown`
    filter = "",
    hidden = false,    -- show dotfiles
    loading = nil,     -- the path being read
    error = nil,       -- shown in the status bar
    prompt = false,    -- the ":" command line is open
    request = 0,       -- counts reads, so that only the latest one counts
  }
  gpui.g.files = S
end

local M = { data = S }

-- Actions may run in a component's handler, which re-renders only the
-- component. So they always ask for the window.
local function changed()
  gpui.api.notify(S.win)
end

function M.selected()
  return S.shown[S.index]
end

local function select_index(i, align)
  S.index = math.max(1, math.min(i, #S.shown))
  gpui.api.scroll_to(S.win, "entries", S.index, { align = align })
  changed()
end

--- Works out `shown` again, and selects the entry called `name` in it.
local function refilter(name, align)
  local text, shown, index = S.filter:lower(), {}, 1
  for _, entry in ipairs(S.entries) do
    if (S.hidden or entry.name:sub(1, 1) ~= ".") and entry.search:find(text, 1, true) then
      shown[#shown + 1] = entry
      if entry.name == name then index = #shown end
    end
  end
  S.shown = shown
  select_index(index, align)
end

local function selected_name()
  local entry = M.selected()
  return entry and entry.name
end

--- Reads `dir` and then shows it. Until then, and if it fails, the current
--- directory stays.
local function load(dir, name)
  S.request = S.request + 1
  local request = S.request
  S.loading, S.error = dir, nil
  changed()
  gpui.async.run(function()
    local entries, err = fs.list(dir)
    if request ~= S.request then return end    -- the user went elsewhere meanwhile
    S.loading = nil
    if not entries then
      S.error = fs.utf8(dir) .. ": " .. err
      changed()
      return
    end
    local moved = dir ~= S.dir
    if moved then
      S.dir, S.filter = dir, ""
    else
      name = selected_name()                   -- a refresh: it may have moved since
    end
    S.entries = entries
    refilter(name, moved and "center" or "nearest")
  end)
end

--- Shows `dir` in the window `win`. Returns false if this is a reload, which
--- keeps showing what it did.
function M.start(win, dir)
  S.win = win
  if S.dir then return false end
  S.dir = gpui.fs.abspath(dir)
  load(S.dir)
  return true
end

--- Goes to `path`, which may start with "~" or be relative. `name` is the
--- entry to select there.
function M.cd(path, name)
  load(gpui.fs.abspath(path, S.dir), name)
end

function M.refresh()
  load(S.dir)
end

function M.parent()
  if S.dir ~= "/" then M.cd(gpui.fs.dirname(S.dir), gpui.fs.basename(S.dir)) end
end

--- Opens the selected entry, if it is a directory.
function M.open()
  local entry = M.selected()
  if entry and entry.kind == "directory" then M.cd(gpui.fs.joinpath(S.dir, entry.name)) end
end

function M.select(index)
  select_index(index)
end

function M.move(delta)
  select_index(S.index + delta)
end

function M.toggle_hidden()
  S.hidden = not S.hidden
  refilter(selected_name())
end

function M.set_filter(text)
  S.filter = text
  refilter(selected_name())
end

function M.focus_filter()
  gpui.api.focus(S.win, "filter")
end

function M.focus_list()
  S.prompt = false
  gpui.api.focus(S.win, "root")
  changed()
end

function M.open_prompt()
  S.prompt, S.error = true, nil
  gpui.api.focus(S.win, "prompt")
  changed()
end

--- Escape: closes the command line, or clears the filter.
function M.escape()
  if not S.prompt then M.set_filter("") end
  M.focus_list()
end

--- Runs a command line such as "Cd ~/Documents".
function M.run_command(line)
  M.focus_list()
  local name, args = line:match("^[%s:]*(%S+)%s*(.-)%s*$")
  if not name then return end
  if not gpui.api.get_commands()[name] then
    S.error = "Not a command: " .. name
    return
  end
  gpui.api.exec_command(name, args)
end

return M
