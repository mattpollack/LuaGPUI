-- The right pane: a preview of one entry. app.lua gives every entry its own
-- `key`, so each has its own instance: `mount` reads the file, and `unmount`
-- drops the read if the selection has moved on.

local fs = require("files.fs")
local listing = require("files.listing")
local theme = require("files.theme")

local MAX_LINES, MAX_BYTES, MAX_COLUMNS = 200, 64 * 1024, 500
local DELAY = 60   -- ms, so that holding "j" doesn't start a process per row

--- The first lines of `data`, ready to show. Returns nil for binary data.
local function to_lines(data)
  if data:find("\0", 1, true) then return nil end
  local cut = #data == MAX_BYTES
  if cut then data = data:match("^(.*\n)") or data end    -- drop the partial last line
  if data ~= "" and data:sub(-1) ~= "\n" then data = data .. "\n" end
  local lines = {}
  for line in data:gmatch("([^\n]*)\n") do
    if #lines == MAX_LINES then
      cut = true
      break
    end
    line = line:sub(1, MAX_COLUMNS):gsub("\r$", ""):gsub("\t", "    "):gsub("%c", "")
    lines[#lines + 1] = line
  end
  return lines, cut
end

local function centered(children)
  return gpui.ui.div({
    style = { flex_1 = true, min_h = 0, p = 4, flex = true, flex_col = true, gap = 3,
              items_center = true, justify_center = true, text_color = theme.muted },
  }, children)
end

local function text_body(self, props)
  if #self.lines == 0 then return centered({ "Empty file" }) end
  local numbers = {}
  for i = 1, #self.lines do numbers[i] = i end
  return gpui.ui.div({
    id = "preview-" .. props.path,   -- a new file starts at the top
    style = { flex_1 = true, min_h = 0, overflow_scroll = true, flex = true, items_start = true,
              gap = 4, p = 3, font_family = theme.mono, text_xs = true, line_height = "18px",
              whitespace_nowrap = true },
  }, {
    gpui.ui.text(table.concat(numbers, "\n"),
      { style = { flex_none = true, text_right = true, text_color = theme.muted, opacity = 0.6 } }),
    gpui.ui.text(table.concat(self.lines, "\n") .. (self.cut and "\n…" or ""), { style = { flex_none = true } }),
  })
end

local function image_body(self, props)
  return gpui.ui.div({ style = { flex_1 = true, min_h = 0, p = 4 } }, {
    gpui.ui.img({
      src = props.path, object_fit = "scale_down", style = { size_full = true },
      on_error = function(ev) self.problem = ev.message end,
      -- Not an image, whatever its name says, or gone since the last refresh.
      fallback = gpui.ui.div({
        style = { size_full = true, flex = true, flex_col = true, gap = 3, items_center = true,
                  justify_center = true, text_center = true, text_color = theme.muted },
      }, {
        listing.icon(props.entry, "72px"),
        gpui.ui.text("This image can't be shown", { style = { text_color = theme.text } }),
        self.problem and gpui.ui.text(self.problem, { style = { w_full = true, text_xs = true } }),
      }),
    }),
  })
end

local function info_body(self, props)
  local entry = props.entry
  local rows = {}
  local function row(label, value)
    rows[#rows + 1] = gpui.ui.div({ style = { flex = true, gap = 3 } }, {
      gpui.ui.div({ style = { w = 20, flex_none = true, text_right = true, text_color = theme.muted } }, { label }),
      gpui.ui.div({ style = { flex_1 = true, min_w = 0, text_color = theme.text } }, { value }),
    })
  end
  row("Kind", self.description or entry.kind)
  if entry.kind ~= "directory" then row("Size", ("%s (%d bytes)"):format(fs.format_size(entry.size), entry.size)) end
  row("Modified", fs.format_time(entry.mtime))
  row("Where", props.dir)
  return centered({
    listing.icon(entry, "72px"),
    gpui.ui.div({ style = { w_full = true, max_w = 96, flex = true, flex_col = true, gap = 1.5 } }, rows),
  })
end

--- Runs `cmd` for as long as the component lives.
local function run(self, cmd, on_exit)
  -- self:wrap re-renders this pane only; a coroutine would re-render the window.
  local process = gpui.system(cmd, { timeout = 10000 }, self:wrap(on_exit))
  self:on_cleanup(function() process:kill() end)
end

local function describe(self)
  run(self, { "file", "-b", self.props.path }, function(result)
    if result.code == 0 then self.description = result.stdout:match("^[^\n]*") end
    self.ready = true
  end)
end

local function read(self)
  run(self, { "head", "-c", tostring(MAX_BYTES), self.props.path }, function(result)
    if result.code == 0 then self.lines, self.cut = to_lines(result.stdout) end
    if self.lines then
      self.ready = true
    else
      self.description = result.code ~= 0 and "Can't be read" or nil
      if self.description then self.ready = true else describe(self) end
    end
  end)
end

--- props: `entry`, `dir` and `path`. They never change in an instance.
return gpui.component({
  name = "Preview",
  init = function(props)
    -- Only regular files are read: reading a fifo would wait forever.
    return { ready = props.entry.kind ~= "file" }
  end,
  mount = function(self)
    if self.ready then return end
    local timer = gpui.uv.new_timer()
    self:on_cleanup(function() timer:close() end)
    timer:start(DELAY, 0, function()
      read(self)
      return false   -- nothing to draw yet
    end)
  end,
  render = function(self, props)
    local entry = props.entry
    local body
    if entry.kind == "image" then
      body = image_body(self, props)
    elseif self.lines then
      body = text_body(self, props)
    elseif self.ready then
      body = info_body(self, props)
    end
    return gpui.ui.div({ style = { size_full = true, flex = true, flex_col = true } }, {
      gpui.ui.div({
        style = { flex = true, flex_none = true, items_center = true, gap = 2, px = 4, py = 1.5, text_xs = true,
                  border_b_1 = true, border_color = theme.border },
      }, {
        gpui.ui.text(entry.label, { style = { flex_1 = true, min_w = 0, truncate = true } }),
        entry.kind ~= "directory" and gpui.ui.text(fs.format_size(entry.size),
          { style = { flex_none = true, text_color = theme.muted } }),
      }),
      body,
    })
  end,
})
