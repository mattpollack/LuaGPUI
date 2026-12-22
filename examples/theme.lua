-- luagpui examples/theme.lua: the colors of the theme, light and dark.
-- Every color here is a name, so nothing in this file knows which appearance is
-- shown, and switching needs no code but the call that switches.
--   luagpui examples/theme.lua dark     starts with that appearance

local ui, theme = gpui.ui, gpui.theme

-- A color of our own. Themes can set it like the built-in ones.
theme.set_colors({ brand = { light = 0x7c3aed, dark = 0xcba6f7 } })

-- A theme sets what it wants to differ from the default one.
theme.define("forest", {
  light = { background = 0xeef4ec, accent = 0x2f6b34, accent_hover = 0x245228, focus = 0x2f6b34,
            selected = 0xcfe6cf, brand = 0x8a5a00 },
  dark = { background = 0x121a14, surface = 0x1a251c, accent = 0x9ad6a0, accent_hover = 0xbbe8bf,
           focus = 0x9ad6a0, selected = 0x2c4a32, brand = 0xe8c07d },
})

-- Survives a reload of this file, unlike a local.
theme.set_appearance(gpui.g.appearance or arg[1] or "system")

gpui.api.create_autocmd("ThemeChanged", {
  callback = function(ev) print("now " .. ev.data.appearance .. ", theme " .. ev.data.theme) end,
})

local styles = {
  section = gpui.style({ flex = true, flex_col = true, gap = 2 }),
  title = gpui.style({ text_sm = true, font_weight = "semibold", text_color = "@muted" }),
  row = gpui.style({ flex = true, flex_wrap = true, gap = 2, items_center = true }),
  panel = gpui.style({ p = 3, rounded_lg = true, bg = "@surface", border_1 = true, border_color = "@border" }),
  button = gpui.style({ px = 3, py = 1, rounded_md = true, cursor = "pointer", border_1 = true,
                        border_color = "@border", bg = "@control",
                        hover = { bg = "@control_hover" }, active = { bg = "@control_active" },
                        focus = { border_color = "@focus" } }),
  primary = gpui.style({ bg = "@accent", border_color = "@accent", text_color = "@on_accent",
                         hover = { bg = "@accent_hover" }, active = { opacity = 0.8 } }),
}

local function section(title, children)
  return ui.div({ style = styles.section }, {
    ui.text(title, { style = styles.title }),
    ui.div({ style = styles.row }, children),
  })
end

local function button(id, label, selected, on_click)
  return ui.div({
    id = id, focusable = true, on_click = on_click,
    style = { styles.button, selected and styles.primary },
  }, { label })
end

-- What each color is for. `on`: the color of text that goes on it.
local COLORS = {
  { "Surfaces", { "background", "surface", "error_surface", "border", "text_selection", "on_accent" } },
  { "Rows and controls", { "hover", "selected", "control", "control_hover", "control_active" } },
  { "Fills", { "accent", "accent_hover", "focus", "error", "warning", "success" }, on = "@on_accent" },
  { "Text", { "text", "muted", "accent", "error", "warning", "success", "brand" }, text = true },
}

local function swatch(name, group)
  local value = theme.get_color(name)      -- "#rrggbb", for this appearance
  return ui.div({
    style = { w = 32, px = 2, py = 1.5, rounded_md = true, border_1 = true, border_color = "@border",
              bg = group.text and "@surface" or "@" .. name,
              text_color = group.text and "@" .. name or group.on or "@text" },
  }, {
    ui.div({ style = { text_sm = true } }, { name }),
    ui.div({ style = { text_xs = true, font_family = "Menlo" } }, { value }),
  })
end

local picked, draft = 2, "Select me"

local function samples()
  local rows = {}
  for i, name in ipairs({ "A row", "The selected row", "Another row" }) do
    rows[i] = ui.div({
      style = { flex = true, gap = 2, px = 2, py = 1, rounded_md = true, cursor = "pointer",
                bg = i == picked and "@selected" or nil,
                hover = i ~= picked and { bg = "@hover" } or nil },
      on_click = function() picked = i end,
    }, { name, ui.text("with details", { style = { text_color = "@muted" } }) })
  end
  return ui.div({ style = { flex = true, gap = 3 } }, {
    ui.div({ style = { styles.panel, flex_1 = true, flex = true, flex_col = true, gap = 1, text_sm = true } }, rows),
    ui.div({ style = { styles.panel, flex_1 = true, flex = true, flex_col = true, gap = 2, text_sm = true } }, {
      ui.input({
        id = "input", value = draft, placeholder = "A placeholder",
        style = { px = 2, py = 1, rounded_md = true, bg = "@background", border_1 = true,
                  border_color = "@border", focus = { border_color = "@focus" } },
        on_change = function(ev) draft = ev.value end,
      }),
      ui.input({
        id = "empty", placeholder = "A placeholder",
        style = { px = 2, py = 1, rounded_md = true, bg = "@background", border_1 = true,
                  border_color = "@border", focus = { border_color = "@focus" } },
      }),
      ui.text({
        "Runs: ", { "saved", color = "@success" }, ", ", { "late", color = "@warning" }, ", ",
        { "failed", color = "@error", underline = "@error" }, ", ",
        { " new ", color = "@on_accent", background_color = "@brand" },
      }),
    }),
  })
end

local function render()
  local shown, mode = theme.get_appearance()
  local modes, themes = {}, {}
  for i, name in ipairs({ "system", "light", "dark" }) do
    modes[i] = button(name, name, name == mode, function()
      gpui.g.appearance = name
      theme.set_appearance(name)
    end)
  end
  for i, name in ipairs(theme.list()) do
    themes[i] = button("theme-" .. name, name, name == theme.current(), function() theme.use(name) end)
  end
  local groups = {}
  for i, group in ipairs(COLORS) do
    local swatches = {}
    for j, name in ipairs(group[2]) do swatches[j] = swatch(name, group) end
    groups[i] = section(group[1], swatches)
  end
  -- No background or text color here: a window has the theme's.
  return ui.div({ style = { size_full = true, overflow_y_scroll = true, p = 5, flex = true, flex_col = true, gap = 4 } }, {
    ui.div({ style = { flex = true, items_center = true, gap = 2, text_sm = true } }, {
      ui.text("It is " .. shown, { style = { flex_1 = true, text_xl = true, text_color = "@brand" } }),
      ui.div({ style = styles.row }, modes),
      ui.div({ style = { w = "1px", h = 5, bg = "@border" } }),
      ui.div({ style = styles.row }, themes),
    }),
    samples(),
    ui.div({ style = { flex = true, flex_col = true, gap = 4 } }, groups),
  })
end

gpui.api.open_window({ title = "Theme", width = 860, height = 720, render = render })

-- ":" and cmd-shift-p: LuaGPUI's own panels use the same colors.
gpui.api.create_user_command("Appearance", function(ev) theme.set_appearance(ev.args) end, {
  desc = "light, dark or system",
  complete = function(arglead)
    local found = {}
    for _, mode in ipairs({ "light", "dark", "system" }) do
      if mode:find(arglead, 1, true) == 1 then found[#found + 1] = mode end
    end
    return found
  end,
})
gpui.cmdline.setup()
gpui.palette.setup({ key = "cmd-shift-p" })
