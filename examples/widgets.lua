-- luagpui examples/widgets.lua
-- The ready-made controls in all their states. Tab moves between them, enter
-- and space press them, and the arrow keys move the radio group and the slider.

local ui = gpui.ui

local state = {
  clicks = 0, wrap = true, spell = false, wifi = true, plan = "pro", volume = 40, zoom = 1.25,
  name = "", files = { true, false, true },
}
local star = "assets/star.svg"

-- Layout ---------------------------------------------------------------------

local CARD = gpui.style({
  flex = true, flex_col = true, gap = 3, p = 4, rounded_lg = true,
  bg = "@surface", border_1 = true, border_color = "@border",
})
local COLUMN = gpui.style({ flex = true, flex_col = true, flex_1 = true, min_w = 0, gap = 4 })
local ROW = gpui.style({ flex = true, flex_wrap = true, items_center = true, gap = 2 })
local STACK = gpui.style({ flex = true, flex_col = true, items_start = true, gap = 2 })

local function row(children) return ui.div({ style = ROW }, children) end
local function stack(children) return ui.div({ style = STACK }, children) end

local function card(title, children)
  table.insert(children, 1, ui.text(title, { style = { font_weight = "semibold" } }))
  return ui.div({ style = CARD }, children)
end

local function note(text)
  return ui.text(text, { style = { text_xs = true, text_color = "@muted" } })
end

-- The controls ---------------------------------------------------------------

local function click() state.clicks = state.clicks + 1 end

local function buttons()
  return card("Buttons", {
    row({
      ui.button({ label = "Default", on_click = click }),
      ui.button({ label = "Primary", variant = "primary", on_click = click }),
      ui.button({ label = "Danger", variant = "danger", on_click = click }),
      ui.button({ label = "Ghost", variant = "ghost", on_click = click }),
    }),
    row({
      ui.button({ label = "Default", disabled = true }),
      ui.button({ label = "Primary", variant = "primary", disabled = true }),
      ui.button({ label = "Danger", variant = "danger", disabled = true }),
      ui.button({ label = "Ghost", variant = "ghost", disabled = true }),
    }),
    row({
      ui.button({ label = "Small", size = "sm", icon = star, on_click = click }),
      ui.button({ label = "Medium", icon = star, on_click = click }),
      ui.button({ label = "Large", size = "lg", icon = star, variant = "primary", on_click = click }),
    }),
    row({
      ui.button({ icon = star, size = "sm", tooltip = "Small", on_click = click }),
      ui.button({ icon = star, variant = "primary", tooltip = "Only an icon", on_click = click }),
      ui.button({ icon = star, variant = "ghost", size = "lg", tooltip = "Large", on_click = click }),
      ui.button({ label = "Own style", on_click = click,
                  style = { rounded_full = true, bg = "@success", border_color = "@success",
                            text_color = "@on_accent", hover = { bg = "@success", opacity = 0.9 } } }),
    }),
    note(("Clicked %d times"):format(state.clicks)),
  })
end

-- The first checkbox stands for the ones below it.
local function checkboxes()
  local chosen = 0
  for _, on in ipairs(state.files) do chosen = chosen + (on and 1 or 0) end
  local children = {
    ui.checkbox({ label = "All files", checked = chosen == 3, indeterminate = chosen == 1 or chosen == 2,
                  on_change = function(on) state.files = { on, on, on } end }),
  }
  for i, on in ipairs(state.files) do
    children[i + 1] = ui.checkbox({
      label = "File " .. i, checked = on, style = { ml = 6 },
      on_change = function(new) state.files[i] = new end,
    })
  end
  return card("Checkboxes", {
    stack(children),
    row({
      ui.checkbox({ label = "Disabled", disabled = true }),
      ui.checkbox({ label = "On", checked = true, disabled = true }),
      ui.checkbox({ label = "Mixed", indeterminate = true, disabled = true }),
    }),
  })
end

local function switches()
  return card("Switches", {
    stack({
      ui.switch({ label = "Wi-Fi", checked = state.wifi, on_change = function(on) state.wifi = on end }),
      ui.switch({ label = "Check spelling", checked = state.spell, on_change = function(on) state.spell = on end }),
    }),
    row({
      ui.switch({ label = "Disabled", disabled = true }),
      ui.switch({ label = "On", checked = true, disabled = true }),
    }),
  })
end

local function radios()
  return card("Radio group", {
    ui.div({ style = { flex = true, gap = 8, items_start = true } }, {
      ui.radio_group({
        value = state.plan, on_change = function(plan) state.plan = plan end,
        options = {
          { value = "free", label = "Free" },
          { value = "pro", label = "Pro" },
          { value = "team", label = "Team (sold out)", disabled = true },
          { value = "max", label = "Max" },
        },
      }),
      ui.radio_group({ value = "On", options = { "On", "Off" }, disabled = true }),
    }),
  })
end

local function sliders()
  return card("Sliders", {
    ui.slider({ value = state.volume, on_change = function(v) state.volume = v end }),
    note(("Volume %d"):format(state.volume)),
    ui.slider({ value = state.zoom, min = 0.5, max = 2, step = 0.25, on_change = function(v) state.zoom = v end }),
    note(("Zoom %.2f, in steps of 0.25"):format(state.zoom)),
    ui.slider({ value = 60, disabled = true }),
  })
end

local function bars()
  return card("Progress", {
    ui.progress({ value = state.volume }),
    ui.progress({ value = 2, max = 3, color = "@success" }),
    ui.progress({}),
    note("Without a value, the bar moves. No Lua runs for that."),
  })
end

local function fields()
  return card("Text fields", {
    ui.text_field({ id = "name", label = "Name", placeholder = "Ada Lovelace", value = state.name,
                    hint = "What should we call you?", on_change = function(ev) state.name = ev.value end }),
    ui.text_field({ id = "email", label = "Email", value = "ada@", error = "This is not an email address" }),
    ui.text_field({ label = "Account", value = "ada", disabled = true }),
  })
end

local function header()
  local shown = gpui.theme.get_appearance()
  return ui.div({ style = { flex = true, items_center = true, justify_between = true } }, {
    ui.text("Widgets", { style = { text_xl = true, font_weight = "semibold" } }),
    ui.switch({
      label = "Dark", checked = shown == "dark",
      tooltip = "The appearance of this app only",
      on_change = function(on) gpui.theme.set_appearance(on and "dark" or "light") end,
    }),
  })
end

gpui.api.open_window({
  title = "Widgets", width = 1140, height = 710, min_width = 900,
  render = function()
    return ui.div({
      id = "page",
      style = { size_full = true, flex = true, flex_col = true, gap = 4, p = 5, text_sm = true,
                overflow_y_scroll = true },
    }, {
      header(),
      ui.div({ style = { flex = true, items_start = true, gap = 4 } }, {
        ui.div({ style = COLUMN }, { buttons(), bars() }),
        ui.div({ style = COLUMN }, { checkboxes(), switches(), radios() }),
        ui.div({ style = COLUMN }, { sliders(), fields() }),
      }),
    })
  end,
})
