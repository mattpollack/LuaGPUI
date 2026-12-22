-- Paths, and reading the file system without blocking the UI.
--
-- Why processes, and not LuaJIT's ffi: opendir/readdir/stat through ffi would
-- run on the main thread, so a large or a network directory would freeze the
-- window. It would also need the layouts of struct dirent and struct stat,
-- which differ by OS and CPU. io.popen blocks too. gpui.system does neither.
--
-- Why find and stat, and not ls: ls prints columns for people. Here every
-- record has the form ./NAME//TYPE//SIZE//MTIME, which is unambiguous because
-- "/" is the one character (besides NUL) that a file name can't contain.

local M = {}

local GNU = jit.os == "Linux"

local function stat(prefix, follow)
  local cmd = { "stat", GNU and "-c" or "-f",
    prefix .. (GNU and "%n//%F//%s//%Y" or "%N//%HT//%z//%m") }
  if follow then table.insert(cmd, 2, "-L") end
  return cmd
end

--- The command that lists the working directory. Links are described by what
--- they point to, and marked with an "@".
local function list_command()
  local cmd = { "find", ".", "-mindepth", "1", "-maxdepth", "1" }
  local function add(...)
    for _, arg in ipairs({ ... }) do cmd[#cmd + 1] = arg end
  end
  add("(", "-type", "l", "-exec")
  add(unpack(stat("@", true)))
  add("{}", "+", "-o", "-exec")
  add(unpack(stat("=", false)))
  add("{}", "+", ")")
  return cmd
end

local IMAGES = { png = true, jpg = true, jpeg = true, gif = true, webp = true,
  bmp = true, tif = true, tiff = true, svg = true, ico = true }

local function kind_of(type, name)
  type = type:lower()
  if type == "directory" then return "directory" end
  if not type:find("^regular") then return type end    -- "socket", "fifo file", ...
  local ext = name:match("%.(%w+)$")
  return ext and IMAGES[ext:lower()] and "image" or "file"
end

-- The well-formed UTF-8 sequences.
local TAIL = "[\128-\191]"
local UTF8 = {
  "^[%z\1-\127]+",
  "^[\194-\223]" .. TAIL,
  "^\224[\160-\191]" .. TAIL,
  "^[\225-\236\238\239]" .. TAIL .. TAIL,
  "^\237[\128-\159]" .. TAIL,
  "^\240[\144-\191]" .. TAIL .. TAIL,
  "^[\241-\243]" .. TAIL .. TAIL .. TAIL,
  "^\244[\128-\143]" .. TAIL .. TAIL,
}

--- `s` with invalid UTF-8 replaced: elements accept only valid text.
function M.utf8(s)
  if not s:find("[\128-\255]") then return s end
  local out, i = {}, 1
  while i <= #s do
    local part
    for _, pattern in ipairs(UTF8) do
      part = s:match(pattern, i)
      if part then break end
    end
    out[#out + 1] = part or "\239\191\189"
    i = i + (part and #part or 1)
  end
  return table.concat(out)
end

--- An absolute path without "~", "." and "..". Relative paths start at `base`.
function M.resolve(path, base)
  if path == "~" or path:sub(1, 2) == "~/" then
    path = (os.getenv("HOME") or "") .. path:sub(2)
  elseif path:sub(1, 1) ~= "/" then
    path = (base or "") .. "/" .. path
  end
  local parts = {}
  for part in path:gmatch("[^/]+") do
    if part == ".." then
      parts[#parts] = nil
    elseif part ~= "." then
      parts[#parts + 1] = part
    end
  end
  return "/" .. table.concat(parts, "/")
end

function M.join(dir, name)
  return (dir == "/" and "" or dir) .. "/" .. name
end

--- The parent directory and the last part of an absolute path.
function M.split(path)
  local dir, name = path:match("^(.*)/([^/]+)$")
  if not dir then return "/", nil end
  return dir == "" and "/" or dir, name
end

--- The entries of `dir`: directories first, then by name. Returns nil and a
--- message if it can't be read. Call it inside gpui.async.run.
function M.list(dir)
  -- A missing or forbidden cwd is an error at the call, not an exit code.
  local ok, result = pcall(gpui.async.system, list_command(), { cwd = dir, timeout = 20000 })
  if not ok then
    local reason = tostring(result):match("%(os error %d+%)") and tostring(result):match("find': (.-) %(os error")
    return nil, reason or "Can't be read"
  end
  local entries = {}
  for mark, name, type, size, mtime in
    result.stdout:gmatch("([@=])%./([^/]+)//([^/]*)//(%d+)//(%d+)\n") do
    local label = M.utf8(name):gsub("%c", "?")
    entries[#entries + 1] = {
      name = name,             -- as on disk
      label = label,           -- as shown
      search = label:lower(),  -- for sorting and filtering
      kind = kind_of(type, name),
      link = mark == "@",
      size = tonumber(size),
      mtime = tonumber(mtime),
    }
  end
  -- One unreadable entry also makes find fail; the others are still good.
  if result.code == 124 then return nil, "Timed out" end
  if #entries == 0 and result.code ~= 0 then
    local message = M.utf8(result.stderr):match("^[^\n]*") or ""
    return nil, message:match("[^:]*$"):match("^%s*(.*)$")
  end
  table.sort(entries, function(a, b)
    local a_dir, b_dir = a.kind == "directory", b.kind == "directory"
    if a_dir ~= b_dir then return a_dir end
    if a.search ~= b.search then return a.search < b.search end
    return a.name < b.name
  end)
  return entries
end

local UNITS = { "KB", "MB", "GB", "TB" }

function M.format_size(bytes)
  if bytes < 1000 then return bytes .. " B" end
  local unit = 0
  repeat
    bytes, unit = bytes / 1000, unit + 1
  until bytes < 999.5 or unit == #UNITS
  return (bytes < 9.95 and "%.1f %s" or "%.0f %s"):format(bytes, UNITS[unit])
end

function M.format_time(time)
  return os.date("%d %b %Y %H:%M", time)
end

return M
