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
parts = {
  div_empty = function(n) for _ = 1, n do ui.div() end end,
  div_opts = function(n) for _ = 1, n do ui.div(no_opts) end end,
  div_child = function(n) for _ = 1, n do ui.div(nil, children) end end,
  div_style7 = function(n) for _ = 1, n do ui.div(with_style) end end,
}
