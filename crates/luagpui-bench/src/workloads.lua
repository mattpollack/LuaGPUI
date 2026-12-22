-- The Lua side of the workloads in lib.rs. Keep the two equivalent.
local ui = gpui.ui

function row(i)
  return ui.div({
    style = {
      flex = true, items_center = true, gap = 2, px = 3, py = 1,
      rounded_md = true, bg = 0x1e1e2e,
    },
  }, {
    ui.div({ style = { flex_1 = true, text_color = 0xcdd6f4 } }, { "Item " .. i }),
    ui.div({
      style = { px = 2, rounded_md = true, text_sm = true, bg = 0x89b4fa, text_color = 0x11111b },
    }, { "#" .. i }),
  })
end

function tree(n)
  local rows = {}
  for i = 1, n / 5 do
    rows[i] = row(i)
  end
  return ui.div({
    style = { flex = true, flex_col = true, gap = 1, size = "full", bg = 0x11111b },
  }, rows)
end

-- tree(n) with its styles made once by gpui.style.
local styles = {
  row = gpui.style({
    flex = true, items_center = true, gap = 2, px = 3, py = 1,
    rounded_md = true, bg = 0x1e1e2e,
  }),
  label = gpui.style({ flex_1 = true, text_color = 0xcdd6f4 }),
  badge = gpui.style({ px = 2, rounded_md = true, text_sm = true, bg = 0x89b4fa, text_color = 0x11111b }),
  column = gpui.style({ flex = true, flex_col = true, gap = 1, size = "full", bg = 0x11111b }),
}

function prestyled_row(i)
  return ui.div({ style = styles.row }, {
    ui.div({ style = styles.label }, { "Item " .. i }),
    ui.div({ style = styles.badge }, { "#" .. i }),
  })
end

function prestyled_tree(n)
  local rows = {}
  for i = 1, n / 5 do
    rows[i] = prestyled_row(i)
  end
  return ui.div({ style = styles.column }, rows)
end

-- Both again with colors of the theme.
gpui.theme.set_colors({
  row = 0x1e1e2e, label = 0xcdd6f4, badge = 0x89b4fa, badge_text = 0x11111b, column = 0x11111b,
})

local function themed_row(i)
  return ui.div({
    style = {
      flex = true, items_center = true, gap = 2, px = 3, py = 1,
      rounded_md = true, bg = "@row",
    },
  }, {
    ui.div({ style = { flex_1 = true, text_color = "@label" } }, { "Item " .. i }),
    ui.div({
      style = { px = 2, rounded_md = true, text_sm = true, bg = "@badge", text_color = "@badge_text" },
    }, { "#" .. i }),
  })
end

function themed_tree(n)
  local rows = {}
  for i = 1, n / 5 do
    rows[i] = themed_row(i)
  end
  return ui.div({
    style = { flex = true, flex_col = true, gap = 1, size = "full", bg = "@column" },
  }, rows)
end

local themed = {
  row = gpui.style({ styles.row, bg = "@row" }),
  label = gpui.style({ flex_1 = true, text_color = "@label" }),
  badge = gpui.style({ styles.badge, bg = "@badge", text_color = "@badge_text" }),
  column = gpui.style({ styles.column, bg = "@column" }),
}

function themed_prestyled_tree(n)
  local plain = styles
  styles = themed
  local tree = prestyled_tree(n)
  styles = plain
  return tree
end

function click_tree(n)
  return ui.div({
    id = "root",
    style = { size = "full" },
    on_click = function() clicks = clicks + 1 end,
  }, { clicks .. " clicks", tree(n) })
end

function list()
  return ui.list({
    id = "list", count = 100000, item_height = "20px", style = { size = "full" },
    render_item = row,
  })
end

-- Counts frames, so the benchmarks can check that each iteration draws one.
renders, clicks = 0, 0
function open(render)
  return gpui.api.open_window({
    width = 800, height = 800,
    render = function()
      renders = renders + 1
      return render()
    end,
  })
end

-- tree(n) with a `ui.div` that does nothing: what the Lua code itself costs
-- (tables, string concatenation, calls).
function tables_only(n)
  local real, element = ui, ui.div()
  ui = { div = function() return element end }
  local ok, result = pcall(tree, n)
  ui = real
  assert(ok, result)
  return result
end

-- The smallest pieces, each run `n` times.
local style = { flex = true, items_center = true, gap = 2, px = 3, py = 1, rounded_md = true, bg = 0x1e1e2e }
local with_style, no_opts, children = { style = style }, {}, { "Item" }
local prestyled = { style = gpui.style(style) }
local composed = { style = { prestyled.style, bg = 0x313244 } }
local animated = { style = { flex = true, items_center = true, gap = 2, px = 3, py = 1, rounded_md = true } }
local width = 0
parts = {
  div_empty = function(n) for _ = 1, n do ui.div() end end,
  div_opts = function(n) for _ = 1, n do ui.div(no_opts) end end,
  div_child = function(n) for _ = 1, n do ui.div(nil, children) end end,
  div_style7 = function(n) for _ = 1, n do ui.div(with_style) end end,
  -- A different style every time.
  div_animated7 = function(n)
    for _ = 1, n do
      width = width + 1
      animated.style.w = width
      ui.div(animated)
    end
  end,
  div_prestyled7 = function(n) for _ = 1, n do ui.div(prestyled) end end,
  div_composed = function(n) for _ = 1, n do ui.div(composed) end end,
}

-- 100 counters, of which bump() changes one: as one window render function,
-- and as components.
local COUNTERS = 100

local function counter(i, count)
  return ui.div({
    style = {
      flex = true, items_center = true, gap = 2, px = 3, h = 7, w = "full",
      rounded_md = true, bg = 0x1e1e2e,
    },
  }, {
    ui.div({ style = { flex_1 = true, text_color = 0xcdd6f4 } }, { "Counter " .. i }),
    ui.div({
      style = { px = 2, rounded_md = true, text_sm = true, bg = 0x89b4fa, text_color = 0x11111b },
    }, { count }),
  })
end

local function counters(build)
  local rows = {}
  for i = 1, COUNTERS do
    rows[i] = build(i)
  end
  return ui.div({
    style = { flex = true, flex_col = true, gap = 1, size = "full", bg = 0x11111b },
  }, rows)
end

local counts = {}
for i = 1, COUNTERS do counts[i] = 0 end

function counters_window()
  return counters(function(i) return counter(i, counts[i]) end)
end

function bump_window()
  counts[50] = counts[50] + 1
  gpui.api.notify(1)
end

component_renders = 0
local selves = {}
local Counter = gpui.component({
  name = "Counter",
  init = function() return { count = 0 } end,
  render = function(self, props)
    selves[props.key], component_renders = self, component_renders + 1
    return counter(props.key, self.count)
  end,
})

function counters_components()
  return counters(function(i) return Counter({ key = i }) end)
end

-- The same with gpui's view caching.
local CACHED = { cached = { w = "full", h = 7 } }
function counters_cached()
  return counters(function(i) return Counter({ key = i }, CACHED) end)
end

function bump_component()
  selves[50]:set({ count = selves[50].count + 1 })
end

-- A pane of 1,000 nodes next to a counter that bump_beside() changes.
local Pane = gpui.component({ name = "Pane", render = function() return tree(1000) end })
local Beside = gpui.component({
  name = "Beside",
  init = function() return { count = 0 } end,
  render = function(self)
    selves.beside, component_renders = self, component_renders + 1
    return counter(0, self.count)
  end,
})

local function beside_pane(opts)
  return ui.div({ style = { flex = true, size = "full" } }, {
    ui.div({ style = { w = "200px", flex_none = true } }, { Beside() }),
    ui.div({ style = { flex_1 = true, h = "full" } }, { Pane(nil, opts) }),
  })
end

function pane() return beside_pane() end

function pane_cached() return beside_pane({ cached = { size = "full" } }) end

function bump_beside()
  selves.beside:set({ count = selves.beside.count + 1 })
end

-- `n` buttons: gpui.ui.button, and the same button written by hand, with style
-- tables, with gpui.style, and with everything the widget has (the focus ring).
local function wrapped(n, make)
  local children = {}
  for i = 1, n do children[i] = make("Button " .. i) end
  return ui.div({ style = { flex = true, flex_wrap = true, gap = 1, size = "full" } }, children)
end

local function clicked() clicks = clicks + 1 end

function buttons_widget(n)
  return wrapped(n, function(label) return ui.button({ label = label, on_click = clicked }) end)
end

local function button_table()
  return {
    flex = true, flex_none = true, items_center = true, justify_center = true, whitespace_nowrap = true,
    border_1 = true, border_color = "@border", bg = "@control", text_color = "@text", font_weight = "medium",
    h = 8, px = 3, gap = 1.5, rounded = "6px", text_sm = true, cursor_pointer = true,
    hover = { bg = "@control_hover" }, active = { bg = "@control_active" },
  }
end

function buttons_by_hand(n)
  return wrapped(n, function(label)
    return ui.div({ focusable = true, on_click = clicked, style = button_table() }, label)
  end)
end

local button_style = gpui.style(button_table())

function buttons_prestyled(n)
  return wrapped(n, function(label)
    return ui.div({ focusable = true, on_click = clicked, style = button_style }, label)
  end)
end

function buttons_prestyled_ring(n)
  return wrapped(n, function(label)
    return ui.div({ focusable = true, focus_ring = true, on_click = clicked, style = button_style }, label)
  end)
end
