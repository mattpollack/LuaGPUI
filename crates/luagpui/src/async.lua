-- The Lua half of LuaGPUI's async API, loaded by async_api.rs.
-- Receives the `gpui` table and `drive(co, ...)`, the Rust function that
-- resumes a coroutine, reports its errors with a traceback, and returns false
-- if the coroutine ended by returning false.
-- Returns the `gpui.async` table, the constructor of `gpui.system` objects,
-- `run_in(scope, fn, ...)`, which component.lua uses for `self:async`, and
-- `current_scope()`, which ws.lua uses.

local gpui, drive = ...

-- The scope of each coroutine started here (weak keys: finished ones are
-- collected). A scope has
--   processes     the set of what its coroutines wait for and can stop, each
--                 with a method `kill`, such as gpui.async.system's processes
--   sockets       only of a component: the set of its WebSockets (see ws.lua)
--   dead          true once its coroutines must not be resumed anymore
--   notify(scope) re-renders what the coroutines can change; without it, a
--                 step re-renders the windows, like any async callback
local threads = setmetatable({}, { __mode = "k" })
local APP = { processes = {} }    -- of gpui.async.run

local M = {}

local function in_async()
  local co = coroutine.running()
  return co ~= nil and threads[co] ~= nil
end

--- Resumes `co`. What it returns is for the async callback that called it:
--- false if the windows need no re-render.
local function step(co, ...)
  local scope = threads[co]
  if scope.dead then return false end
  if drive(co, ...) == false then return false end
  if not scope.notify then return end
  scope.notify(scope)
  return false
end

local function run_in(scope, fn, ...)
  local co = coroutine.create(fn)
  threads[co] = scope
  drive(co, ...)
end

--- Runs `fn(...)` as a coroutine, right away, up to its first yield.
function M.run(fn, ...)
  if type(fn) ~= "function" then
    error("gpui.async.run: expected a function, got " .. type(fn), 2)
  end
  run_in(APP, fn, ...)
end

--- True inside a gpui.async.run (or self:async) coroutine.
M.running = in_async

--- Calls `start(resume)` and yields until `resume(...)` is called; returns
--- resume's arguments. `resume` may be called right away, or later from any
--- callback. Calling it twice is an error. If `start` returns a function, that
--- is called if the component goes away while its coroutine waits here.
function M.await(start)
  if not in_async() then
    error("gpui.async.await: must be called inside gpui.async.run", 2)
  end
  if type(start) ~= "function" then
    error("gpui.async.await: expected a function, got " .. type(start), 2)
  end
  local co = coroutine.running()
  local state, results = "starting", nil -- "starting" | "waiting" | "done"
  local processes, stop = threads[co].processes, nil
  local cancel = start(function(...)
    if state == "done" then
      error("gpui.async.await: resume called twice", 2)
    elseif state == "starting" then -- completed before start returned
      state, results = "done", { n = select("#", ...), ... }
    else
      state = "done"
      if stop then processes[stop] = nil end
      return step(co, ...)
    end
  end)
  if state == "done" then
    return unpack(results, 1, results.n)
  end
  state = "waiting"
  if type(cancel) == "function" then
    -- Later: the component is still going away, and its error isn't ours.
    stop = { kill = function()
      gpui.schedule(function()
        cancel()
        return false
      end)
    end }
    processes[stop] = true
  end
  return coroutine.yield()
end

--- Yields for `ms` milliseconds.
function M.sleep(ms)
  if type(ms) ~= "number" or ms < 0 then
    error("gpui.async.sleep: ms must be a non-negative number", 2)
  end
  if not in_async() then
    error("gpui.async.sleep: must be called inside gpui.async.run", 2)
  end
  return M.await(function(resume) gpui.defer_fn(resume, ms) end)
end

--- Runs a process and yields until it exits; returns the gpui.system result.
--- A process that can't be started returns `nil, err` (see opts.on_error of
--- gpui.system) instead of throwing.
function M.system(cmd, opts)
  if not in_async() then
    error("gpui.async.system: must be called inside gpui.async.run", 2)
  end
  local o = {}
  for k, v in pairs(opts or {}) do o[k] = v end
  local user_on_error = o.on_error
  local processes = threads[coroutine.running()].processes
  return M.await(function(resume)
    o.on_error = function(err)
      if user_on_error then user_on_error(err) end
      return resume(nil, err)
    end
    local process
    process = gpui.system(cmd, o, function(result)
      processes[process] = nil
      return resume(result)
    end)
    if process.pid then processes[process] = true end
  end)
end

-- The object gpui.system returns. `handle` is the Rust process handle
-- (:kill()). Returns the object and `finish(result)`, which Rust calls when
-- the process exits: it records the result and returns the coroutines waiting
-- in obj:wait(), which Rust resumes after calling on_exit.
local function system_obj(handle, pid, timeout)
  local obj = { pid = pid }
  local result, timed_out = nil, false
  local waiters = {}

  local function kill_on_timeout(ms)
    gpui.defer_fn(function()
      if not result then
        timed_out = true
        handle:kill()
      end
      return false -- on_exit is what may change something
    end, ms)
  end
  if timeout then kill_on_timeout(timeout) end

  --- Kills the process (SIGKILL). Only SIGKILL is supported.
  function obj:kill(signal)
    if signal ~= nil and signal ~= 9 and signal ~= "sigkill" and signal ~= "SIGKILL" then
      error("gpui.system: kill: only SIGKILL (9) is supported", 2)
    end
    handle:kill()
  end

  --- The result. Returns at once if the process has exited. Otherwise it
  --- must be inside gpui.async.run, and yields until the process exits
  --- (blocking would freeze the UI). After `ms`, the process is killed and
  --- the result's code is 124.
  function obj:wait(ms)
    if result then return result end
    if not in_async() then
      error("gpui.system: wait: the process is still running; wait() would freeze the UI, "
        .. "so it only works inside gpui.async.run (or pass on_exit)", 2)
    end
    if ms then kill_on_timeout(ms) end
    return M.await(function(resume) waiters[#waiters + 1] = resume end)
  end

  local function finish(res)
    if timed_out then res.code = 124 end
    result = res
    local resumes = waiters
    waiters = {}
    return resumes
  end

  return obj, finish
end

--- The scope of the running coroutine; nil outside of one.
local function current_scope()
  return threads[coroutine.running() or false]
end

return M, system_obj, run_in, current_scope
