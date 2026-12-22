-- luagpui examples/http.lua
-- An HTTP request to the address you type, and a picture from the web. Nothing
-- is sent before you press a button. The callback gets a response for every
-- status; `err` says why there is none.

local url, image_url = "https://", ""
local running = nil     -- the handle of the request
local progress, result = nil, "Nothing asked yet"
local shown = nil       -- the address of the picture

-- JSON is shown formatted, anything else as it is.
local function describe(res)
  local text = res.body
  if (res.headers["Content-Type"] or ""):find("json", 1, true) then
    local value, err = gpui.json.decode(text)
    text = err and tostring(err) or gpui.json.encode(value, { pretty = true })
  end
  return ("%d, %d bytes from %s\n\n%s"):format(res.status, #res.body, res.url, text:sub(1, 4000))
end

local function get()
  if running then running:cancel() end
  -- A wrong address is an error of the program for gpui.http, so check it.
  if not url:find("^https?://[^/]") then
    result = "Type an address that starts with http:// or https://"
    return
  end
  progress = "Connecting…"
  local this
  this = gpui.http.request(url, {
    timeout = 15000,
    max_bytes = 5e6,
    on_progress = function(received, total)
      if this ~= running then return false end
      progress = total and ("%d of %d bytes"):format(received, total) or received .. " bytes"
    end,
  }, function(err, res)
    if this ~= running then return false end  -- there is a newer one
    running, progress = nil, nil
    result = err and tostring(err) or describe(res)
  end)
  running = this
end

local function show()
  shown = image_url:find("^https?://[^/]") and image_url or nil
end

local function button(label, fn)
  return gpui.ui.div({
    style = {
      px = 4, py = 1, rounded_md = true, cursor_pointer = true,
      bg = 0x89b4fa, text_color = 0x1e1e2e, hover = { bg = 0xb4befe },
    },
    on_click = fn,
  }, { label })
end

local function field(opts)
  opts.style = { flex_1 = true, px = 3, py = 1, rounded_md = true, bg = 0x313244,
                 border_1 = true, border_color = 0x45475a, focus = { border_color = 0x89b4fa } }
  return gpui.ui.input(opts)
end

local function row(children)
  return gpui.ui.div({ style = { flex = true, items_center = true, gap = 2 } }, children)
end

gpui.api.open_window({
  title = "HTTP", width = 720, height = 560,
  render = function()
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 3, size = "full", p = 4,
                bg = 0x1e1e2e, text_color = 0xcdd6f4 },
    }, {
      row({
        field({ id = "url", value = url, on_change = function(ev) url = ev.value end, on_submit = get }),
        button("Get", get),
        running and button("Cancel", function() running:cancel() end),
      }),
      row({
        field({
          id = "image", value = image_url, placeholder = "The address of a picture",
          on_change = function(ev) image_url = ev.value end, on_submit = show,
        }),
        button("Show", show),
      }),
      shown and gpui.ui.img({
        src = shown,
        style = { h = 160, w = "full" },
        loading = "Loading…",
        on_error = function(ev) result = "The picture: " .. ev.message end,
        fallback = button("Try again", function() gpui.api.reload_image(shown) end),
      }),
      progress and gpui.ui.text(progress, { style = { text_sm = true, text_color = 0xa6adc8 } }),
      gpui.ui.div({
        id = "result",
        style = { flex_1 = true, min_h = 0, overflow_y_scroll = true, text_sm = true, font_family = "Menlo" },
      }, { result }),
    })
  end,
})
