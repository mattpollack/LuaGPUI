-- gpui.cmdline, gpui.palette, gpui.ui.select and gpui.ui.input_prompt, loaded
-- by overlay.rs. Each shows a component in the overlay slot of a window.
-- Receives the `gpui` table and `host`:
--   is_window(win)                  true for a handle that open_window returned
--   with_window(what, win?, fn)     calls fn(win) from the main loop; without
--                                   `win`, for the active window
--   show(win, element, focus, on_key, on_replaced) -> token
--   close(win, token)               does nothing if another one is shown
--   redraw()                        re-renders the windows
--   try(what, fn, ...)              -> true, result | false, message
--
-- What an overlay shows is in a gpui.store, so its key handler, which gets
-- every key before the app does, just assigns to it.

local gpui, host = ...

local THEME = {
  bg = 0x1e1e2e, border = 0x45475a, selected = 0x3b4261, hover = 0x313244,
  text = 0xcdd6f4, muted = 0x9399b2, error = 0xf38ba8,
}
local ROW = 28            -- px
local MAX_MENU, MAX_ROWS = 8, 10
local MAX_HISTORY = 200

--- An error, at the caller of the API function, unless `opts` has only the
--- keys of `types`, with values of those types.
local function check(what, opts, types)
  if opts == nil then return {} end
  if type(opts) ~= "table" then
    error(what .. ": opts must be a table, got " .. type(opts), 3)
  end
  for key, value in pairs(opts) do
    local expected = types[key]
    if not expected then error(what .. ": unknown option '" .. tostring(key) .. "'", 3) end
    if key == "win" then
      if not host.is_window(value) then error(what .. ": no window " .. tostring(value), 3) end
    elseif type(value) ~= expected then
      error(("%s: opts.%s must be a %s, got %s"):format(what, key, expected, type(value)), 3)
    end
  end
  return opts
end

--- Calls a callback of the app. Like after an event handler, the windows
--- re-render unless it returns false.
local function call(fn, ...)
  if fn(...) ~= false then host.redraw() end
end

local function starts_with(s, prefix)
  return s:sub(1, #prefix):lower() == prefix:lower()
end

--- The name of a key with its modifiers: "ctrl-p".
local function key_name(ev)
  local m, name = ev.modifiers, ev.key
  if m.shift then name = "shift-" .. name end
  if m.alt then name = "alt-" .. name end
  if m.ctrl then name = "ctrl-" .. name end
  if m.cmd then name = "cmd-" .. name end
  return name
end

--- An action for each key name; actions return nothing.
local function key_handler(actions)
  return function(ev)
    local action = actions[key_name(ev)]
    if action then action() end
    return action ~= nil
  end
end

--- A click outside of the panel cancels; one inside must not get there.
local function backdrop(style, cancel, panel_style, children)
  style.size_full, style.flex, style.flex_col = true, true, true
  style.text_sm, style.text_color = true, THEME.text
  panel_style.flex, panel_style.flex_col, panel_style.bg = true, true, THEME.bg
  return gpui.ui.div({ style = style, on_mouse_down = cancel }, {
    gpui.ui.div({
      style = panel_style,
      on_mouse_down = function(ev) ev:stop_propagation() return false end,
    }, children),
  })
end

local function rows(id, count, max, render, margin)
  return gpui.ui.list({
    id = id, count = count, item_height = ROW .. "px", render_item = render,
    style = { mb = margin, h = math.min(count, max) * ROW .. "px", min_h = 0, flex_shrink_1 = true },
  })
end

local function error_line(message)
  return message and gpui.ui.div({
    style = { flex_none = true, px = 3, py = 1.5, text_color = THEME.error },
  }, { message })
end

-- The command line -----------------------------------------------------------

local LINE, MENU = "gpui.cmdline", "gpui.cmdline.menu"

local Line = gpui.component({
  name = "gpui.cmdline",
  render = function(_, props)
    local s = props.store
    local menu, index = s.menu, s.index
    return backdrop({ justify_end = true }, props.cancel,
      { w_full = true, max_h = "80%", border_t_1 = true, border_color = THEME.border }, {
      menu and rows(MENU, #menu, MAX_MENU, function(i)
        return gpui.ui.div({
          style = { size_full = true, flex = true, items_center = true, px = 3, cursor_pointer = true,
                    bg = i == index and THEME.selected or nil,
                    hover = i ~= index and { bg = THEME.hover } or nil },
          on_click = function() props.pick(i) end,
        }, { gpui.ui.text(menu[i], { style = { truncate = true } }) })
      end),
      error_line(s.error),
      gpui.ui.div({ style = { flex_none = true, flex = true, items_center = true, gap = 1, px = 3, py = 1.5 } }, {
        gpui.ui.text(props.prefix, { style = { flex_none = true, text_color = THEME.muted } }),
        gpui.ui.input({ id = LINE, value = s.text, on_change = props.on_change,
                        style = { flex_1 = true, min_w = 0 } }),
      }),
    })
  end,
})

--- Shows a line to edit in `win`. `line`:
---   prefix, text, error    what is shown at first
---   history                a list of older lines, the latest last
---   complete(text)         -> items, the end of `text` they replace, message
---   vanishes               backspace in an empty line closes it
---   submit(text, self)     enter: calls self.close() or self.fail(message)
---   cancel()               called if it goes away in any other way
local function open_line(win, line)
  local s = gpui.store({ text = line.text or "", error = line.error })
  local token
  local browsing            -- while going through the history: { index, typed text }
  local before              -- the text that the items of the menu are appended to

  local function set_text(text)
    s.text, s.error = text, nil
  end

  local function close()
    host.close(win, token)
  end

  local function cancel()
    close()
    if line.cancel then line.cancel() end
  end

  local function pick(index)
    s.index = index
    set_text(before .. (s.menu[index] or s.typed))
    if s.menu[index] then gpui.api.scroll_to(win, MENU, index) end
  end

  --- The step after the last item is the text as it was typed.
  local function move(delta)
    pick((s.index + delta) % (#s.menu + 1))
  end

  local function complete(delta)
    if s.menu then return move(delta) end
    if not line.complete then return end
    local items, tail, message = line.complete(s.text)
    if message then
      s.error = message
    elseif #items > 0 then
      before = s.text:sub(1, #s.text - #tail)
      browsing = nil
      if #items == 1 then return set_text(before .. items[1]) end
      s.menu, s.typed = items, tail
      pick(delta > 0 and 1 or #items)
    end
  end

  --- Goes to the next older (-1) or newer (1) line that starts like the typed one.
  local function browse(delta)
    if s.menu then return move(delta) end
    local history = line.history
    if not history then return end
    local from = browsing or { index = #history + 1, typed = s.text }
    local i = from.index + delta
    while history[i] and history[i]:sub(1, #from.typed) ~= from.typed do i = i + delta end
    if history[i] then
      browsing = { index = i, typed = from.typed }
      set_text(history[i])
    elseif delta > 0 and browsing then
      browsing = nil
      set_text(from.typed)
    end
  end

  local function older() browse(-1) end
  local function newer() browse(1) end
  local actions = {
    escape = cancel,
    enter = function()
      s.menu = nil
      line.submit(s.text, {
        close = close,
        fail = function(message) s.error = message end,
      })
    end,
    tab = function() complete(1) end,
    ["shift-tab"] = function() complete(-1) end,
    up = older, ["ctrl-p"] = older,
    down = newer, ["ctrl-n"] = newer,
  }
  local on_key = key_handler(actions)

  token = host.show(win, Line({
    key = "line", store = s, prefix = line.prefix, cancel = cancel, pick = pick,
    on_change = function(ev)
      browsing = nil
      s.menu = nil
      set_text(ev.value)
    end,
  }), LINE, function(ev)
    if line.vanishes and ev.key == "backspace" and s.text == "" then
      cancel()
      return true
    end
    return on_key(ev)
  end, function()
    if line.cancel then line.cancel() end
  end)
end

--- The strings in what a `complete` function returned.
local function to_items(what, ok, result)
  if not ok then return nil, result end
  if result ~= nil and type(result) ~= "table" then
    return nil, what .. ": complete must return a list, got " .. type(result)
  end
  local items = {}
  for _, item in ipairs(result or {}) do items[#items + 1] = tostring(item) end
  return items
end

--- Completes a command's name, or its last argument.
local function complete_command(text)
  local line = text:match("^[%s:]*(.*)$")
  local name = line:match("^(%S+)%s")
  if not name then
    local names = {}
    for candidate in pairs(gpui.api.get_commands()) do
      if starts_with(candidate, line) then names[#names + 1] = candidate end
    end
    table.sort(names)
    return names, line
  end
  local command = gpui.api.get_commands()[name]
  local arglead = line:match("%S*$")
  if not command or not command.complete then return {}, arglead end
  local what = "completion of command " .. name
  local items, message = to_items(what, host.try(what, command.complete, arglead, line))
  return items, arglead, message
end

--- The command lines entered so far. In gpui.g, so reloads keep them.
local function command_history()
  if type(gpui.g.cmdline_history) ~= "table" then gpui.g.cmdline_history = {} end
  return gpui.g.cmdline_history
end

local function remember(line)
  local history = command_history()
  for i = #history, 1, -1 do
    if history[i] == line then table.remove(history, i) end
  end
  history[#history + 1] = line
  while #history > MAX_HISTORY do table.remove(history, 1) end
end

--- Runs a line such as "Cd ~/Documents". Returns what went wrong, if anything.
local function run(line)
  local name, args = line:match("^(%S+)%s*(.-)$")
  if not gpui.api.get_commands()[name] then return "Not a command: " .. name end
  local ok, result = host.try("command " .. name, gpui.api.exec_command, name, args)
  if not ok or result ~= false then host.redraw() end
  if not ok then return result end
end

local function open_cmdline(win, opts)
  open_line(win, {
    prefix = opts.prefix or ":", text = opts.text, error = opts.error,
    history = command_history(), complete = complete_command, vanishes = true,
    submit = function(text, self)
      local line = text:match("^[%s:]*(.-)%s*$")
      if line == "" then return self.close() end
      remember(line)
      local message = run(line)
      if message then self.fail(message) else self.close() end
    end,
  })
end

local cmdline = {}

--- Opens the command line at the bottom of a window.
function cmdline.open(opts)
  opts = check("gpui.cmdline.open", opts, { win = "number", prefix = "string", text = "string" })
  local copy = { prefix = opts.prefix, text = opts.text }
  host.with_window("gpui.cmdline.open", opts.win, function(win) open_cmdline(win, copy) end)
end

--- Binds the key that opens the command line.
function cmdline.setup(opts)
  opts = check("gpui.cmdline.setup", opts, { key = "string", context = "string", prefix = "string" })
  local prefix = opts.prefix
  -- Not while an input has the focus: there, the key types a character.
  gpui.keymap.set(opts.context or "global", opts.key or ":", function()
    gpui.cmdline.open({ prefix = prefix })
    return false
  end, { desc = "Command line", input = false })
end

--- One line of text from the user, after vim.ui.input.
local function input_prompt(opts, on_confirm)
  opts = check("gpui.ui.input_prompt", opts,
    { win = "number", prompt = "string", default = "string", complete = "function" })
  if type(on_confirm) ~= "function" then
    error("gpui.ui.input_prompt: on_confirm must be a function, got " .. type(on_confirm), 2)
  end
  local complete = opts.complete
  local line = {
    prefix = opts.prompt or "Input:", text = opts.default,
    submit = function(text, self)
      self.close()
      call(on_confirm, text)
    end,
    cancel = function() call(on_confirm, nil) end,
    complete = complete and function(text)
      local arglead = text:match("%S*$")
      local what = "gpui.ui.input_prompt"
      local items, message = to_items(what, host.try(what, complete, arglead, text))
      return items, arglead, message
    end,
  }
  host.with_window("gpui.ui.input_prompt", opts.win, function(win) open_line(win, line) end)
end

-- The picker -----------------------------------------------------------------

local FILTER, LIST = "gpui.select", "gpui.select.list"

--- How well the characters of `word`, in this order, match `text`: a number,
--- or nil if they don't. Runs of characters and starts of words count more.
local function fuzzy(text, word)
  local lower, best = text:lower(), nil
  local first = word:sub(1, 1)
  local start = lower:find(first, 1, true)
  while start do
    local score, at, last = 0, start, nil
    for i = 1, #word do
      if i > 1 then at = lower:find(word:sub(i, i), last + 1, true) end
      if not at then break end
      local char, previous = text:sub(at, at), text:sub(at - 1, at - 1)
      if last and at == last + 1 then
        score = score + 8
      elseif last then
        score = score - math.min(at - last, 5)
      end
      if at == 1 then
        score = score + 10
      elseif previous:find("[%s%p]") or (char:find("%u") and previous:find("%l")) then
        score = score + 6
      end
      last = at
    end
    if not at then break end    -- nor does it from a later start
    if not best or score > best then best = score end
    start = lower:find(first, start + 1, true)
  end
  return best and best - #text / 100    -- the shorter text wins a tie
end

--- The indices of the labels that match every word of `query`, best first.
local function filter(labels, query)
  local found, scores = {}, {}
  for i, label in ipairs(labels) do
    local score = 0
    for word in query:lower():gmatch("%S+") do
      local s = fuzzy(label.text, word)
      if not s and label.desc:lower():find(word, 1, true) then s = -20 end
      score = s and score and score + s
    end
    if score then
      found[#found + 1], scores[i] = i, score
    end
  end
  table.sort(found, function(a, b)
    if scores[a] ~= scores[b] then return scores[a] > scores[b] end
    return a < b
  end)
  return found
end

local Select = gpui.component({
  name = "gpui.select",
  render = function(_, props)
    local s, labels = props.store, props.labels
    local found, index = s.found, s.index
    return backdrop({ items_center = true, pt = 16 }, props.cancel,
      { w = 140, max_w = "90%", max_h = "80%", rounded_lg = true, border_1 = true,
        border_color = THEME.border, shadow_lg = true, overflow_hidden = true }, {
      gpui.ui.div({ style = { flex_none = true, px = 3, py = 2, border_b_1 = true, border_color = THEME.border } }, {
        gpui.ui.input({ id = FILTER, placeholder = props.prompt, on_change = props.on_change,
                        style = { w_full = true } }),
      }),
      rows(LIST, #found, MAX_ROWS, function(i)
        local label = labels[found[i]]
        return gpui.ui.div({
          style = { size_full = true, flex = true, items_center = true, gap = 3, px = 3, cursor_pointer = true,
                    bg = i == index and THEME.selected or nil,
                    hover = i ~= index and { bg = THEME.hover } or nil },
          on_click = function() props.choose(i) end,
        }, {
          gpui.ui.text(label.text, { style = { truncate = true } }),
          gpui.ui.text(label.desc, { style = { flex_1 = true, min_w = 0, truncate = true, text_color = THEME.muted } }),
          label.hint and gpui.ui.text(label.hint, { style = { flex_none = true, text_xs = true, text_color = THEME.muted } }),
        })
      -- Keeps the last row, which may be selected, off the rounded corners.
      end, #found > 0 and 1 or nil),
      #found == 0 and gpui.ui.div({ style = { flex_none = true, px = 3, py = 1.5, text_color = THEME.muted } },
        { "No matches" }),
    })
  end,
})

local function open_select(win, items, labels, prompt, on_choice)
  local s = gpui.store({ found = filter(labels, ""), index = 1 })
  local token

  local function cancel()
    host.close(win, token)
    call(on_choice, nil, nil)
  end

  local function choose(i)
    local chosen = s.found[i]
    if not chosen then return end
    host.close(win, token)
    call(on_choice, items[chosen], chosen)
  end

  local function go(index)
    if #s.found == 0 then return end
    s.index = index
    gpui.api.scroll_to(win, LIST, index)
  end
  local function previous() go((s.index - 2) % math.max(#s.found, 1) + 1) end
  local function next() go(s.index % math.max(#s.found, 1) + 1) end

  token = host.show(win, Select({
    key = "select", store = s, labels = labels, prompt = prompt, cancel = cancel, choose = choose,
    on_change = function(ev)
      s.found = filter(labels, ev.value)
      s.index = 1
      go(1)
    end,
  }), FILTER, key_handler({
    escape = cancel,
    enter = function() choose(s.index) end,
    up = previous, ["ctrl-p"] = previous, ["shift-tab"] = previous,
    down = next, ["ctrl-n"] = next, tab = next,
    pageup = function() go(math.max(s.index - MAX_ROWS, 1)) end,
    pagedown = function() go(math.min(s.index + MAX_ROWS, #s.found)) end,
  }), function() call(on_choice, nil, nil) end)
end

--- What `format_item` returned, as { text, desc, hint }.
local function to_label(label)
  if type(label) ~= "table" then return { text = tostring(label), desc = "" } end
  for key in pairs(label) do
    if key ~= "text" and key ~= "desc" and key ~= "hint" then
      error("gpui.ui.select: format_item returned an unknown field '" .. tostring(key) .. "'", 3)
    end
  end
  return { text = tostring(label.text or ""), desc = tostring(label.desc or ""),
           hint = label.hint and tostring(label.hint) }
end

--- Lets the user pick one of `items`, after vim.ui.select.
local function select_item(items, opts, on_choice)
  if type(items) ~= "table" then
    error("gpui.ui.select: items must be a list, got " .. type(items), 2)
  end
  opts = check("gpui.ui.select", opts, { win = "number", prompt = "string", format_item = "function" })
  if type(on_choice) ~= "function" then
    error("gpui.ui.select: on_choice must be a function, got " .. type(on_choice), 2)
  end
  local copy, labels = {}, {}
  for i, item in ipairs(items) do
    copy[i] = item
    if opts.format_item then
      labels[i] = to_label(opts.format_item(item))
    else
      labels[i] = to_label(tostring(item))
    end
  end
  local prompt = opts.prompt or "Select one of:"
  host.with_window("gpui.ui.select", opts.win, function(win)
    open_select(win, copy, labels, prompt, on_choice)
  end)
end

-- The palette ----------------------------------------------------------------

local palette = {}

--- Opens a picker of the user commands in a window.
function palette.open(opts)
  opts = check("gpui.palette.open", opts, { win = "number", prompt = "string" })
  local commands, keys = {}, {}
  for _, command in pairs(gpui.api.get_commands()) do commands[#commands + 1] = command end
  table.sort(commands, function(a, b) return a.name < b.name end)
  for _, map in ipairs(gpui.keymap.list()) do
    local name = type(map.rhs) == "string" and map.rhs:match("^%s*(.-)%s*$")
    if name then keys[name] = (keys[name] and keys[name] .. ", " or "") .. map.keys end
  end
  local win = opts.win
  gpui.ui.select(commands, {
    win = win, prompt = opts.prompt or "Run a command",
    format_item = function(command)
      return { text = command.name, desc = command.desc, hint = keys[command.name] }
    end,
  }, function(command)
    local message = command and run(command.name)
    if message then
      -- Ready to add the arguments it may have missed.
      host.with_window("gpui.palette", win, function(target)
        open_cmdline(target, { text = command.name .. " ", error = message })
      end)
    end
    return false    -- `run` has re-rendered
  end)
end

--- Binds the key that opens the palette.
function palette.setup(opts)
  opts = check("gpui.palette.setup", opts, { key = "string", context = "string" })
  gpui.keymap.set(opts.context or "global", opts.key or "secondary-shift-p", function()
    gpui.palette.open()
    return false
  end, { desc = "Command palette" })
end

gpui.cmdline, gpui.palette = cmdline, palette
gpui.ui.select, gpui.ui.input_prompt = select_item, input_prompt
