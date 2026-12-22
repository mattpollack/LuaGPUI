-- The Lua half of components, loaded by component.rs: the `self` object that
-- a component's functions get. State fields live in the object itself; its
-- metatable holds the methods and what LuaGPUI needs to know.
-- Receives `notify(id)`, which re-renders the instance `id` once control
-- returns to gpui, and `rendering()`, true while a render function runs.
-- Returns `create(state, id, win, props)` and `dispose(self)`.

local notify, rendering = ...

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

--- Re-renders this component.
function methods:notify()
  local mt = meta(self, "notify")
  if not mt.dead then notify(mt.id) end
end

--- Copies the fields of `patch` into the state and re-renders this component.
function methods:set(patch)
  local mt = meta(self, "set")
  if type(patch) ~= "table" then
    error("component: self:set: expected a table, got " .. type(patch), 2)
  end
  for key in pairs(patch) do check_field(key, 2) end
  for key, value in pairs(patch) do self[key] = value end
  if not mt.dead then notify(mt.id) end
end

--- Calls `fn(self)`, then re-renders this component unless it returned false.
function methods:update(fn)
  local mt = meta(self, "update")
  check_fn(fn, "update")
  if fn(self) ~= false and not mt.dead then notify(mt.id) end
end

--- Wraps a callback, so that it re-renders just this component (unless it
--- returns false), and does nothing once the component is gone.
function methods:wrap(fn)
  local mt = meta(self, "wrap")
  check_fn(fn, "wrap")
  return function(...)
    if not mt.dead and fn(...) ~= false and not mt.dead then notify(mt.id) end
    return false -- nothing else to re-render
  end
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
  return setmetatable(self, { __index = methods, id = id, cleanups = {}, dead = false })
end

--- Marks the instance as gone; returns its cleanups, the last added first.
local function dispose(self)
  local mt = getmetatable(self)
  local cleanups = {}
  for i = #mt.cleanups, 1, -1 do cleanups[#cleanups + 1] = mt.cleanups[i] end
  mt.dead, mt.cleanups = true, {}
  return cleanups
end

return create, dispose
