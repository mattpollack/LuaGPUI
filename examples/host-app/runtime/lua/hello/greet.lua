-- runtime/lua/hello/greet.lua: require("hello.greet"), found on the runtime path.
local M = {}

function M.message(name)
  return "Hello, " .. name .. "!"
end

return M
