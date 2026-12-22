-- The entries of a directory, and how names, sizes and times are shown.

local M = {}

local IMAGES = { png = true, jpg = true, jpeg = true, gif = true, webp = true,
  bmp = true, tif = true, tiff = true, svg = true, ico = true }

--- The type of an entry, with images apart from other files.
local function kind_of(entry)
  local ext = entry.type == "file" and entry.name:match("%.(%w+)$")
  return ext and IMAGES[ext:lower()] and "image" or entry.type
end

--- The entries of `dir`: directories first, then by name. Returns nil and a
--- message if it can't be read. Call it inside gpui.async.run.
function M.list(dir)
  -- follow: links are described by what they point to.
  local found, err = gpui.fs.readdir(dir, { follow = true })
  if not found then return nil, err.message end
  local entries = {}
  for i, entry in ipairs(found) do
    local label = entry.name:gsub("%c", "?")   -- invalid UTF-8 is shown as U+FFFD by gpui
    entries[i] = {
      name = entry.name,       -- as on disk
      label = label,           -- as shown
      search = label:lower(),  -- for sorting and filtering
      kind = kind_of(entry),
      link = entry.is_symlink,
      size = entry.size or 0,  -- nil if the entry can't be examined
      mtime = entry.mtime or 0,
    }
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
