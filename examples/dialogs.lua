-- luagpui examples/dialogs.lua
-- The clipboard, the system's file dialogs and message boxes, and opening
-- things in other apps. Each button runs a coroutine: without a callback, these
-- functions wait for the user and return `result, err`. Both are nil if the
-- user cancelled.

local path = nil        -- the file that was picked
local status = "Nothing done yet"

local function failed(err)
  status = "Failed: " .. tostring(err)
end

local function pick()
  local paths, err = gpui.dialog.open({ prompt = "Pick" })
  if err then return failed(err) end
  if not paths then
    status = "Cancelled"
    return
  end
  path, status = paths[1], "Picked " .. paths[1]
end

local function save_copy()
  local data, err = gpui.fs.read(path)
  if not data then return failed(err) end
  local target
  target, err = gpui.dialog.save({ dir = gpui.fs.dirname(path), name = "Copy of " .. gpui.fs.basename(path) })
  if err then return failed(err) end
  if not target then
    status = "Cancelled"
    return
  end
  local ok
  ok, err = gpui.fs.write(target, data)
  if not ok then return failed(err) end
  status = "Saved " .. target
end

local function forget()
  local button, err = gpui.dialog.message("Forget the file?", {
    detail = "It stays on the disk.", level = "warning", buttons = { "Forget", "Cancel" },
  })
  if err then return failed(err) end
  if button == 1 then path, status = nil, "Forgotten" end
end

local function paste()
  local text, err = gpui.clipboard.read()
  if err then return failed(err) end
  status = text and "The clipboard says: " .. text or "No text on the clipboard"
end

local function reveal()
  local ok, err = gpui.api.reveal_path(path)
  if not ok then failed(err) end
end

local function button(label, fn)
  return gpui.ui.div({
    style = {
      px = 4, py = 2, rounded_md = true, cursor_pointer = true,
      bg = 0x89b4fa, text_color = 0x1e1e2e, hover = { bg = 0xb4befe },
    },
    on_click = function() gpui.async.run(fn) end,
  }, { label })
end

local function row(children)
  return gpui.ui.div({ style = { flex = true, flex_wrap = true, gap = 2 } }, children)
end

gpui.api.open_window({
  title = "Dialogs", width = 620, height = 300,
  render = function()
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 4, size = "full", p = 6,
                bg = 0x1e1e2e, text_color = 0xcdd6f4 },
    }, {
      row({
        button("Pick a file…", pick),
        path and button("Save a copy…", save_copy),
        path and button("Forget it…", forget),
      }),
      row({
        path and button("Copy its path", function()
          gpui.clipboard.write(path)
          status = "Copied"
        end),
        path and button("Reveal in Finder", reveal),
        button("Read the clipboard", paste),
        button("Open gpui.rs", function() gpui.api.open_url("https://gpui.rs") end),
      }),
      gpui.ui.text(status, { style = { text_sm = true, line_clamp = 6 } }),
    })
  end,
})
