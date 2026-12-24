-- The Lua half of gpui.ws, loaded by ws.rs: the connection object, and what
-- yields. Receives the `gpui.async` table, `current_scope()` from async.lua, and
-- `start(url, opts, ws, internal)`, which checks the arguments, connects and
-- returns the Rust handle. It sets `ws.protocol` and `ws.headers` once the
-- connection is open. `internal` has the callbacks of the coroutine form.
-- Returns the `gpui.ws` table and `connect_in(scope, url, opts)`, which
-- component.lua uses for `self:connect`.

local async, current_scope, start = ...
local await = async.await

local Ws = {}
Ws.__index = Ws

-- The Rust handle of each connection.
local handles = setmetatable({}, { __mode = "k" })

local function handle(self, method)
  return handles[self] or error("gpui.ws: use a colon: ws:" .. method .. "(...)", 3)
end

--- Queues a message. Returns true, or nil and an error table.
function Ws:send(data, opts)
  return handle(self, "send"):send(data, opts)
end

--- Closes the connection, after what is still to be sent.
function Ws:close(code, reason)
  handle(self, "close"):close(code, reason)
end

--- "connecting", "open", "closing" or "closed".
function Ws:state()
  return handle(self, "state"):state()
end

--- The bytes that wait to be sent.
function Ws:buffered()
  return handle(self, "buffered"):buffered()
end

--- Yields until there is a message; returns it and its kind. After the end, and
--- the messages that came before it, returns nil and an error table.
function Ws:receive()
  local h = handle(self, "receive")
  if h:has_on_message() then
    error("gpui.ws: receive: the connection has an on_message, which gets the messages", 2)
  end
  if not async.running() then
    error("gpui.ws: receive: must be called inside gpui.async.run", 2)
  end
  while true do
    -- `data` is false if there is nothing yet. The message is taken here, not by
    -- who wakes us, so none is lost if this coroutine is never resumed.
    local data, kind = h:pop()
    if data ~= false then return data, kind end
    await(function(resume)
      local id = h:wait(resume)
      return function() h:unwait(id) end
    end)
  end
end

--- Makes the object. A component closes its connections when it goes away.
local function connect(scope, url, opts, internal)
  local ws = setmetatable({}, Ws)
  local h = start(url, opts, ws, internal)
  handles[ws] = h
  local sockets = scope and scope.sockets
  if scope and scope.dead then
    h:close() -- before it began
  elseif sockets then
    -- Closed ones are only forgotten here, so that the set doesn't grow.
    for other in pairs(sockets) do
      if other:state() == "closed" then sockets[other] = nil end
    end
    sockets[ws] = true
  end
  return ws
end

local M = {}

--- With a callback in `opts`, returns the connection at once. Without one,
--- yields until it is open; returns it, or nil and an error table.
function M.connect(url, opts)
  if type(opts) == "table" then
    for _, name in ipairs({ "on_open", "on_message", "on_close", "on_error" }) do
      if opts[name] ~= nil then return (connect(nil, url, opts)) end
    end
  end
  local scope = current_scope()
  if not scope then
    error("gpui.ws.connect: pass a callback such as on_message, or call it inside gpui.async.run", 2)
  end
  local ws, waiting
  local function answer(...)
    local resume = waiting
    waiting = nil
    if resume then return resume(...) end
    return false -- it was open already: ws:receive() tells
  end
  ws = connect(scope, url, opts, {
    on_open = function() return answer(ws) end,
    on_error = function(err) return answer(nil, err) end,
  })
  return await(function(resume) waiting = resume end)
end

return M, function(scope, url, opts) return connect(scope, url, opts) end
