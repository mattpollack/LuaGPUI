-- Makes a function of LuaGPUI that has two forms, for yielding.rs: a Lua
-- function is needed because only Lua code can yield.
-- Receives the `gpui.async` table, the function's name, `parse(...)`, which
-- checks the arguments and returns the request and the callback, and
-- `start(request, callback)`, which calls callback(err, result, extra) later.
-- If `start` returns a handle, with a method `cancel`, so does the function
-- with a callback; without one, the request is cancelled with its component.

local async, name, parse, start = ...
local await, running = async.await, async.running

return function(...)
  local request, callback = parse(...)
  if callback then
    return start(request, callback)
  end
  if not running() then
    error(name .. ": pass a callback, or call it inside gpui.async.run", 2)
  end
  return await(function(resume)
    local handle = start(request, function(err, result, extra) return resume(result, err, extra) end)
    return handle and function() handle:cancel() end
  end)
end
