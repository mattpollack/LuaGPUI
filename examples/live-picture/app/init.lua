-- The window of examples/live-picture. The picture comes from Rust (src/main.rs):
-- `renderer.view` changes up to 60 times a second without calling `render`.
local renderer = require("renderer")
local ui = gpui.ui

local settings = gpui.store({ thickness = 0.4, hue = 0.6, spin = true, draft = false })
local stats = gpui.store({ ms = 0 })

local function set(key, value)
  settings[key] = value
  renderer.set({
    thickness = settings.thickness, hue = settings.hue, spin = settings.spin, draft = settings.draft,
  })
  return false -- the store re-renders what shows it
end
set("spin", true)

-- Called for each frame. A component of its own shows it, so that nothing else renders,
-- and a few times a second is enough to read it.
local count, sum = 0, 0
renderer.on_frame(function(ms)
  count, sum = count + 1, sum + ms
  if count >= 15 then
    stats.ms = sum / count
    count, sum = 0, 0
  end
  return false
end)

local Stats = gpui.component({
  name = "Stats",
  render = function()
    local width, height, scale = renderer.view:size()
    return ui.column({ style = { text_sm = true, text_color = "@muted" } }, {
      width and ("%d × %d pixels (scale %g)"):format(width, height, scale) or "not shown",
      ("%.1f ms per frame"):format(stats.ms),
    })
  end,
})

-- The distance that turns the shape by a radian.
local TURN = 150
local last -- where the mouse was

local function drag(ev)
  if ev.phase ~= "start" then
    renderer.orbit((last.x - ev.x) / TURN, (ev.y - last.y) / TURN)
  end
  last = ev
  return false -- Lua has nothing to draw
end

local function viewport()
  return ui.div({ style = { relative = true, flex_1 = true, h_full = true, min_w = 0 } }, {
    ui.live_picture({
      id = "view", picture = renderer.view, style = { size_full = true, cursor = "grab" },
      on_mouse_drag = drag,
      on_scroll_wheel = function(ev) renderer.zoom(math.exp(-ev.dy / 300)) return false end,
      on_pinch = function(ev) renderer.zoom(1 / math.max(0.1, 1 + ev.delta)) return false end,
    }),
    -- Ordinary elements over the picture. They get the mouse first.
    ui.div({ style = { absolute = true, top = "12px", right = "12px", flex = true, gap_2 = true } }, {
      ui.button({ label = "−", tooltip = "Zoom out", on_click = function() renderer.zoom(1.2) return false end }),
      ui.button({ label = "+", tooltip = "Zoom in", on_click = function() renderer.zoom(1 / 1.2) return false end }),
    }),
    ui.div({ style = { absolute = true, bottom = "12px", left = "12px", text_sm = true, text_color = "#ffffffb0" } }, {
      "Drag to turn, scroll or pinch to zoom",
    }),
  })
end

local function labelled(label, element)
  return ui.column({ gap = "6px" }, { ui.text(label, { style = { text_sm = true } }), element })
end

local function panel()
  return ui.column({ gap = "18px", style = { p = "16px", w = "240px", h_full = true, flex_none = true } }, {
    ui.text("Torus", { style = { text_xl = true } }),
    labelled("Thickness", ui.slider({
      id = "thickness", value = settings.thickness, min = 0.1, max = 0.8, step = 0.01,
      on_change = function(value) return set("thickness", value) end,
    })),
    labelled("Color", ui.slider({
      id = "hue", value = settings.hue, min = 0, max = 1, step = 0.01,
      on_change = function(value) return set("hue", value) end,
    })),
    ui.switch({
      id = "spin", label = "Turn", checked = settings.spin,
      on_change = function(on) return set("spin", on) end,
    }),
    ui.checkbox({
      id = "draft", label = "Half resolution in motion", checked = settings.draft,
      on_change = function(on) return set("draft", on) end,
    }),
    Stats(),
  })
end

gpui.api.open_window({
  title = "Live picture", width = 900, height = 560,
  render = function()
    return ui.div({ style = { flex = true, size_full = true } }, { panel(), viewport() })
  end,
})
