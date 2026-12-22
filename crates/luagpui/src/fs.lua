-- The Lua half of gpui.fs, loaded by fs.rs: a Lua function is needed because
-- only Lua code can yield. Receives the `gpui.async` table, the names of the
-- operations, `parse(name, ...)`, which checks the arguments and returns the
-- operation and the callback, and `start(op, callback)`.
-- Returns the asynchronous functions, by name.

local async, names, parse, start = ...
local await, running = async.await, async.running

local M = {}

for _, name in ipairs(names) do
  M[name] = function(...)
    local op, callback = parse(name, ...)
    if callback then
      start(op, callback)
      return
    end
    if not running() then
      error(("gpui.fs.%s: pass a callback, call it inside gpui.async.run, or use gpui.fs.%s_sync")
        :format(name, name), 2)
    end
    return await(function(resume)
      start(op, function(err, result, truncated) return resume(result, err, truncated) end)
    end)
  end
end

return M
