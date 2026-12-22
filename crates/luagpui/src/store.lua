-- The Lua half of gpui.store, loaded by store.rs.
-- Receives `current`, a table whose [1] is the number of the view that is
-- rendering (nil: none), and `notify(id)`, which re-renders the view `id` once
-- control returns to gpui.
-- Returns `store(initial)`, and `forget(id)`, which removes the view `id` from
-- the readers of every store.

local current, notify = ...

-- By view, the sets of readers it is in.
local memberships = {}

local function store(initial)
  if initial ~= nil and type(initial) ~= "table" then
    error("gpui.store: expected a table, got " .. type(initial), 2)
  end
  local values = {}
  local readers = {}    -- by key, the set of views whose last render read it
  for key, value in pairs(initial or {}) do values[key] = value end

  -- A userdata, because LuaJIT's pairs, next and # ignore metamethods: on a
  -- proxy table they would find nothing, on a userdata they are errors.
  local proxy = newproxy(true)
  local mt = getmetatable(proxy)

  function mt.__index(_, key)
    local id = current[1]
    if id and key ~= nil then
      local set = readers[key]
      if not set then
        set = {}
        readers[key] = set
      end
      if not set[id] then
        set[id] = true
        local sets = memberships[id]
        if not sets then
          sets = {}
          memberships[id] = sets
        end
        sets[#sets + 1] = set
      end
    end
    return values[key]
  end

  function mt.__newindex(_, key, value)
    if current[1] then
      error("gpui.store: '" .. tostring(key) .. "' can't be set while rendering", 2)
    end
    if key == nil then error("gpui.store: a key can't be nil", 2) end
    -- The same table may have other contents by now.
    if rawequal(values[key], value) and type(value) ~= "table" then return end
    values[key] = value
    local set = readers[key]
    if set then
      -- They are back when they have rendered again. Until then, more changes
      -- need not notify them.
      readers[key] = nil
      for id in pairs(set) do notify(id) end
    end
  end

  function mt.__tostring() return "gpui.store" end

  return proxy
end

local function forget(id)
  local sets = memberships[id]
  if not sets then return end
  memberships[id] = nil
  for _, set in ipairs(sets) do set[id] = nil end
end

return store, forget
