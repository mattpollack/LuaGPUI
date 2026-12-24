-- luagpui examples/chat.lua
-- A chat whose messages have different heights. `stick_to_end` keeps the newest one in
-- view while the answer is being written. Scroll up, and it leaves you there; sending a
-- message goes back to the end.

local ui = gpui.ui

local messages = {
  { text = "Ask me anything. The answers mean nothing, but they are long enough to scroll." },
}
local writing = false
local words = {}
for word in ("a window keeps its place while text arrives below it and follows the end again once you go back there "):gmatch("%a+") do
  words[#words + 1] = word
end

local win

local function answer()
  local message = { text = "" }
  messages[#messages + 1] = message
  writing = true
  gpui.async.run(function()
    for i = 1, 40 + math.random(60) do
      gpui.async.sleep(40)
      message.text = message.text .. (i > 1 and " " or "") .. words[math.random(#words)]
    end
    writing = false
  end)
end

local function send(text)
  if writing or not text:find("%S") then return end
  messages[#messages + 1] = { text = text, mine = true }
  gpui.api.set_value(win, "draft", "")
  gpui.api.scroll_to(win, "messages", "end")
  answer()
end

local bubble = gpui.style({ px = 3, py = 2, rounded_lg = true, max_w = "80%", bg = "@surface" })
local mine = gpui.style({ bubble, { bg = "@accent", text_color = "@on_accent" } })

local function view(message)
  return ui.row({ justify = message.mine and "end" or "start" }, {
    ui.div({ style = message.mine and mine or bubble }, message.text == "" and "…" or message.text),
  })
end

win = gpui.api.open_window({
  title = "Chat",
  width = 420,
  height = 480,
  render = function()
    local rows = {}
    for i, message in ipairs(messages) do rows[i] = view(message) end
    return ui.column({ fill = true }, {
      ui.scroll({ id = "messages", stick_to_end = true, gap = 2, padding = 3 }, rows),
      ui.divider(),
      ui.row({ gap = 2, padding = 2 }, {
        ui.expand(ui.text_field({ id = "draft", placeholder = "Message", on_submit = function(ev) send(ev.value) end })),
        ui.button({
          label = "Send", variant = "primary", disabled = writing,
          on_click = function() send(gpui.api.get_value(win, "draft") or "") end,
        }),
      }),
    })
  end,
})
