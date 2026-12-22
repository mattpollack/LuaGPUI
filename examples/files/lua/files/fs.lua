-- The entries of a directory, and how names, sizes and times are shown.

local M = {}

local IMAGES = { png = true, jpg = true, jpeg = true, gif = true, webp = true,
  bmp = true, tif = true, tiff = true, svg = true, ico = true }

--- The type of an entry, with images apart from other files.
local function kind_of(entry)
  local ext = entry.type == "file" and entry.name:match("%.(%w+)$")
  return ext and IMAGES[ext:lower()] and "image" or entry.type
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

--- The entries of `dir`: directories first, then by name. Returns nil and a
--- message if it can't be read. Call it inside gpui.async.run.
function M.list(dir)
  -- follow: links are described by what they point to.
  local found, err = gpui.fs.readdir(dir, { follow = true })
  if not found then return nil, err.message end
  local entries = {}
  for i, entry in ipairs(found) do
    local label = M.utf8(entry.name):gsub("%c", "?")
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
