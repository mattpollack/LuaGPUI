-- luagpui examples/websocket.lua
-- Talks to a WebSocket server. Nothing is sent before you press Connect. For a server
-- on your own computer that sends back what it gets, run in another terminal:
--   cargo run -p luagpui --example echo_server

local ui = gpui.ui

local SERVER = "cargo run -p luagpui --example echo_server"
local MAX_LINES = 500

local win, ws
local url = "ws://127.0.0.1:9001"
local lines = {}

local function add(who, text)
  lines[#lines + 1] = { who = who, text = text, time = os.date("%H:%M:%S") }
  if #lines > MAX_LINES then table.remove(lines, 1) end
end

local function state() return ws and ws:state() or "closed" end

local function connect()
  if state() ~= "closed" then return end
  -- A wrong address is an error of the program for gpui.ws, so check it.
  if not url:find("^wss?://[^/]") then
    return add("error", "Type an address that starts with ws:// or wss://")
  end
  add("info", "Connecting to " .. url)
  ws = gpui.ws.connect(url, {
    timeout = 10000,
    max_bytes = 2 ^ 20,
    on_open = function()
      add("info", "Connected")
      gpui.api.focus(win, "draft")
    end,
    on_message = function(data, kind)
      add("server", kind == "text" and data or ("%d bytes"):format(#data))
    end,
    -- Exactly one of these two ends every connection.
    on_close = function(code, reason)
      add("info", ("Closed (%d%s)"):format(code, reason ~= "" and ": " .. reason or ""))
    end,
    on_error = function(err) add("error", err.message) end,
  })
end

local function send()
  local text = gpui.api.get_value(win, "draft") or ""
  if text == "" or state() ~= "open" then return end
  local ok, err = ws:send(text)
  if not ok then return add("error", err.message) end
  add("me", text)
  gpui.api.set_value(win, "draft", "")
  gpui.api.scroll_to(win, "log", "end")
end

-- The window ----------------------------------------------------------------------------

local small = gpui.style({ text_xs = true, text_color = "@muted" })
local bubble = gpui.style({ px = 3, py = 2, rounded_lg = true, max_w = "80%", bg = "@surface" })
local mine = gpui.style({ bubble, { bg = "@accent", text_color = "@on_accent" } })

local function line(l)
  if l.who == "info" or l.who == "error" then
    local style = { small, l.who == "error" and { text_color = "@error" } or {} }
    return ui.row({ justify = "center" }, { ui.text(l.time .. "  " .. l.text, { style = style }) })
  end
  return ui.row({ gap = 2, justify = l.who == "me" and "end" or "start" }, {
    ui.div({ style = l.who == "me" and mine or bubble }, l.text),
  })
end

local dots = { connecting = "@warning", open = "@success", closing = "@warning", closed = "@muted" }

local function status(now)
  return ui.row({ gap = 2 }, {
    ui.div({ style = { size = "8px", rounded_full = true, bg = dots[now] } }),
    ui.text(now, { style = small }),
  })
end

local function help()
  return ui.center({ padding = 4 }, ui.column({ gap = 3, align = "center" }, {
    ui.text("No messages yet", { style = { font_weight = "semibold" } }),
    ui.text("For a server on this computer that sends back what it gets, run", { style = small }),
    ui.div({ style = { px = 3, py = 2, rounded_md = true, bg = "@surface", text_sm = true, font_family = "Menlo" } }, SERVER),
    ui.button({ label = "Copy", on_click = function() gpui.clipboard.write(SERVER) end }),
  }))
end

win = gpui.api.open_window({
  title = "WebSocket",
  width = 560,
  height = 520,
  render = function()
    local now = state()
    local rows = {}
    for i, l in ipairs(lines) do rows[i] = line(l) end
    return ui.column({ fill = true }, {
      ui.row({ gap = 2, padding = 3 }, {
        ui.expand(ui.text_field({
          id = "url", value = url, disabled = now ~= "closed",
          on_change = function(ev) url = ev.value end, on_submit = connect,
        })),
        status(now),
        now == "closed" and ui.button({ label = "Connect", variant = "primary", on_click = connect })
          or ui.button({ label = "Disconnect", disabled = now == "closing", on_click = function() ws:close() end }),
      }),
      ui.divider(),
      #rows == 0 and ui.expand(help())
        or ui.scroll({ id = "log", stick_to_end = true, gap = 2, padding = 3 }, rows),
      ui.divider(),
      ui.row({ gap = 2, padding = 3 }, {
        ui.expand(ui.text_field({ id = "draft", placeholder = "Message", disabled = now ~= "open", on_submit = send })),
        ui.button({ label = "Send", variant = "primary", disabled = now ~= "open", on_click = send }),
      }),
    })
  end,
})
