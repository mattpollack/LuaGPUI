-- The Lua half of components, loaded by component.rs: the `self` object that
-- a component's functions get. State fields live in the object itself; its
-- metatable holds the methods and what LuaGPUI needs to know.
-- Receives `notify(id)`, which re-renders the instance `id` once control
-- returns to gpui, `rendering()`, true while a render function runs, the `gpui`
-- table, `run_in(scope, fn, ...)` from async.lua and `connect(scope, url, opts)`
-- from ws.lua. The metatable of `self` is the scope of the component's coroutines.
-- Returns `create(state, id, win, props)` and `dispose(self)`.

local notify, rendering, gpui, run_in, connect = ...

local methods = {}

--- The metatable of `self`. Changing state while rendering would render
--- forever, so that is an error (at the caller of the method).
local function meta(self, what)
  local mt = type(self) == "table" and getmetatable(self)
  if type(mt) ~= "table" or mt.__index ~= methods then
    error("component: use a colon: self:" .. what .. "(...)", 3)
  end
  if what ~= "wrap" and rendering() then
    error("component: self:" .. what .. " can't be called while rendering", 3)
  end
  return mt
end

local function check_field(key, level)
  if key == "props" or key == "win" or methods[key] then
    error("component: the state field '" .. tostring(key) .. "' is reserved", level + 1)
  end
end

local function check_fn(fn, what)
  if type(fn) ~= "function" then
    error("component: self:" .. what .. ": expected a function, got " .. type(fn), 3)
  end
end

--- Re-renders the component with this metatable, unless it is gone.
local function wake(mt)
  if not mt.dead then notify(mt.id) end
end

local function scoped(mt, fn)
  return function(...)
    if not mt.dead and fn(...) ~= false then wake(mt) end
    return false -- nothing else to re-render
  end
end

--- Re-renders this component.
function methods:notify()
  wake(meta(self, "notify"))
end

--- Copies the fields of `patch` into the state and re-renders this component.
function methods:set(patch)
  local mt = meta(self, "set")
  if type(patch) ~= "table" then
    error("component: self:set: expected a table, got " .. type(patch), 2)
  end
  for key in pairs(patch) do check_field(key, 2) end
  for key, value in pairs(patch) do self[key] = value end
  wake(mt)
end

--- Calls `fn(self)`, then re-renders this component unless it returned false.
function methods:update(fn)
  local mt = meta(self, "update")
  check_fn(fn, "update")
  if fn(self) ~= false then wake(mt) end
end

--- Wraps a callback, so that it re-renders just this component (unless it
--- returns false), and does nothing once the component is gone.
function methods:wrap(fn)
  local mt = meta(self, "wrap")
  check_fn(fn, "wrap")
  return scoped(mt, fn)
end

--- Runs `fn(...)` like gpui.async.run. Each time it resumes, it re-renders
--- just this component. Once the component is gone, it is never resumed, and
--- the process it waits for in gpui.async.system is killed.
function methods:async(fn, ...)
  local mt = meta(self, "async")
  check_fn(fn, "async")
  if not mt.dead then run_in(mt, fn, ...) end
end

--- Starts a timer that is closed when the component is gone, or, without an
--- interval, when it has fired. `fn` is wrapped as by self:wrap.
function methods:timer(timeout, interval, fn)
  local mt = meta(self, "timer")
  for _, ms in ipairs({ timeout or false, interval or false }) do
    if type(ms) ~= "number" or ms < 0 then
      error("component: self:timer: timeout and repeat must be non-negative numbers", 2)
    end
  end
  check_fn(fn, "timer")
  local timer = gpui.uv.new_timer()
  if mt.dead then
    timer:close()
    return timer
  end
  -- Closed ones are only forgotten here, so that the set doesn't grow.
  for other in pairs(mt.timers) do
    if other:is_closing() then mt.timers[other] = nil end
  end
  mt.timers[timer] = true
  local callback = scoped(mt, fn)
  timer:start(timeout, interval, function()
    if interval == 0 then timer:close() end
    return callback()
  end)
  return timer
end

--- gpui.system with a process that is killed when the component is gone.
--- Every callback is wrapped as by self:wrap.
function methods:system(cmd, opts, on_exit)
  local mt = meta(self, "system")
  if opts ~= nil and type(opts) ~= "table" then
    error("component: self:system: opts must be a table, got " .. type(opts), 2)
  end
  if on_exit ~= nil then check_fn(on_exit, "system") end
  if mt.dead then
    local err = { code = "ECANCELED", message = "the component is gone", cmd = cmd, cwd = opts and opts.cwd }
    return { kill = function() end, wait = function() return nil, err end }
  end
  local wrapped = {}
  for key, value in pairs(opts or {}) do
    wrapped[key] = type(value) == "function" and scoped(mt, value) or value
  end
  local done = on_exit and scoped(mt, on_exit)
  local process
  process = gpui.system(cmd, wrapped, function(result)
    mt.processes[process] = nil
    return done and done(result) or false
  end)
  if process.pid then mt.processes[process] = true end -- else it didn't start
  return process
end

--- gpui.ws.connect with a connection that is closed when the component is gone.
--- Always returns the connection. Every callback is wrapped as by self:wrap.
function methods:connect(url, opts)
  local mt = meta(self, "connect")
  if opts ~= nil and type(opts) ~= "table" then
    error("component: self:connect: opts must be a table, got " .. type(opts), 2)
  end
  local wrapped = {}
  for key, value in pairs(opts or {}) do
    wrapped[key] = type(value) == "function" and scoped(mt, value) or value
  end
  return connect(mt, url, wrapped)
end

--- Calls `fn()` after unmount; right away if that has already happened.
function methods:on_cleanup(fn)
  local mt = meta(self, "on_cleanup")
  check_fn(fn, "on_cleanup")
  if mt.dead then return fn() end
  mt.cleanups[#mt.cleanups + 1] = fn
end

local function create(state, id, win, props)
  local self = {}
  for key, value in pairs(state or {}) do
    check_field(key, -1)
    self[key] = value
  end
  self.props, self.win = props, win
  return setmetatable(self, {
    __index = methods, id = id, dead = false, notify = wake,
    cleanups = {}, timers = {}, processes = {}, sockets = {},
  })
end

--- Marks the instance as gone, stops its timers and processes, and closes its
--- WebSockets. Returns its
--- cleanups, the last added first.
local function dispose(self)
  local mt = getmetatable(self)
  local cleanups = {}
  for i = #mt.cleanups, 1, -1 do cleanups[#cleanups + 1] = mt.cleanups[i] end
  for timer in pairs(mt.timers) do timer:close() end
  for process in pairs(mt.processes) do process:kill() end
  for socket in pairs(mt.sockets) do socket:close(1001) end
  mt.dead, mt.cleanups, mt.timers, mt.processes, mt.sockets = true, {}, {}, {}, {}
  return cleanups
end

return create, dispose
