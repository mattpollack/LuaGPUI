-- luagpui examples/components.lua
-- Components: each one has its own state and re-renders alone. Every box shows
-- how often it was rendered, so you can see which clicks reach what.

local function box(children)
  return gpui.ui.div({
    style = { flex = true, items_center = true, gap = 3, p = 3, rounded_md = true,
              bg = "@surface", border_1 = true, border_color = "@border" },
  }, children)
end

local function renders(self)
  self.renders = (self.renders or 0) + 1
  return gpui.ui.text("rendered " .. self.renders .. "x",
    { style = { text_sm = true, text_color = "@muted" } })
end

-- A click changes self and re-renders this counter only. The total is the
-- parent's: on_change tells it.
local Counter = gpui.component({
  name = "Counter",
  init = function(props) return { count = props.start or 0 } end,
  render = function(self, props)
    local function add(n)
      return function()
        self.count = self.count + n
        if props.on_change then props.on_change(n) end
      end
    end
    return box({
      gpui.ui.text(props.key .. ": " .. self.count, { style = { w = 24, text_color = props.color } }),
      gpui.ui.button({ label = "-1", size = "sm", on_click = add(-1) }),
      gpui.ui.button({ label = "+1", size = "sm", on_click = add(1) }),
      renders(self),
    })
  end,
})

-- self:timer lives as long as the component, and re-renders the clock, not the
-- window.
local Clock = gpui.component({
  name = "Clock",
  init = function() return { seconds = 0 } end,
  mount = function(self)
    self:timer(1000, 1000, function() self.seconds = self.seconds + 1 end)
  end,
  render = function(self)
    return box({ "Open for " .. self.seconds .. " s", renders(self) })
  end,
})

-- The parent. Its counters keep their state when it re-renders, and re-render
-- themselves only if their props changed.
local App = gpui.component({
  name = "App",
  init = function(props)
    local total = 0
    for _, counter in ipairs(props.counters) do total = total + counter.start end
    return { total = total, red = false, clock = true }
  end,
  mount = function(self)
    -- Made once: a new function in every render would be a changed prop.
    local on_change = function(n) self:set({ total = self.total + n }) end
    self:set({ on_change = on_change })
  end,
  render = function(self, props)
    local children = {
      box({ gpui.ui.text("Total: " .. self.total, { style = { w = 24 } }), renders(self) }),
    }
    for i, counter in ipairs(props.counters) do
      children[#children + 1] = Counter({
        key = counter.name, start = counter.start, on_change = self.on_change,
        color = self.red and i == 1 and "@error" or nil,
      })
    end
    children[#children + 1] = self.clock and Clock()
    children[#children + 1] = gpui.ui.div({ style = { flex = true, gap = 4, pt = 1 } }, {
      gpui.ui.checkbox({ label = "Red " .. props.counters[1].name, checked = self.red,
                         on_change = function(red) self.red = red end }),
      gpui.ui.checkbox({ label = "Clock", checked = self.clock,
                         on_change = function(clock) self.clock = clock end }),
    })
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 2, p = 4, size = "full" },
    }, children)
  end,
})

local counters = {
  { name = "apples", start = 5 },
  { name = "pears", start = 0 },
  { name = "plums", start = 12 },
}

gpui.api.open_window({
  title = "Components",
  width = 460,
  height = 430,
  render = function() return App({ counters = counters }) end,
})
