-- luagpui examples/widgets.lua
-- The ready-made controls in all their states. Tab moves between them, enter
-- and space press them, and the arrow keys move the radio group and the slider.
-- The tabs show the controls, what opens (menus, dropdowns, popups, a dialog),
-- and a table with a million rows next to split panes.

local ui = gpui.ui

local state = {
  clicks = 0, wrap = true, spell = false, wifi = true, plan = "pro", volume = 40, zoom = 1.25,
  name = "", files = { true, false, true },
  page = "controls", fruit = "pear", month = nil, popup = false, dialog = false, last = "nothing yet",
  sort_by = "name", show = { grid = true }, documents = { "Notes", "Budget", "Ideas" }, document = "Notes",
  split = "62%", details = 150, selected = 3, sort = { key = "id" }, widths = { id = 90, size = 110 },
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

local function controls()
  return ui.div({ style = { flex = true, items_start = true, gap = 4 } }, {
    ui.div({ style = COLUMN }, { buttons(), bars() }),
    ui.div({ style = COLUMN }, { checkboxes(), switches(), radios() }),
    ui.div({ style = COLUMN }, { sliders(), fields() }),
  })
end

-- What opens -----------------------------------------------------------------

local function did(what) return function() state.last = what end end

--- One list of items for the button, the context menu and gpui.menu.popup.
local function menu_items()
  local function sort_by(key, label)
    return { label = label, checked = state.sort_by == key, rhs = function() state.sort_by = key end }
  end
  return {
    { label = "New file", keys = "cmd-n", rhs = did("New file") },
    { label = "Open…", keys = "cmd-o", rhs = did("Open") },
    { label = "Save", keys = "cmd-s", disabled = true, rhs = did("Save") },
    "-",
    { label = "Sort by", items = { sort_by("name", "Name"), sort_by("size", "Size"), sort_by("date", "Date") } },
    { label = "Show grid", checked = state.show.grid, rhs = function() state.show.grid = not state.show.grid end },
    "-",
    { label = "Move to trash", keys = "cmd-backspace", rhs = did("Move to trash") },
  }
end

local function menus()
  return card("Menus", {
    row({
      ui.menu_button({ label = "File", items = menu_items }),
      ui.menu_button({ label = "Add", variant = "primary", items = {
        { label = "Folder", rhs = did("Add a folder") }, { label = "Tag", rhs = did("Add a tag") },
      } }),
      ui.menu_button({ label = "Disabled", disabled = true, items = {} }),
      ui.menu_button({ icon = star, variant = "ghost", tooltip = "A button with an icon", items = menu_items }),
    }),
    ui.div({
      context_menu = menu_items,
      style = { flex = true, items_center = true, justify_center = true, h = 24, rounded_md = true,
                border_1 = true, border_dashed = true, border_color = "@control_border", text_color = "@muted" },
    }, "Right click here"),
    note("Last: " .. state.last .. ", sorted by " .. state.sort_by),
  })
end

local MONTHS = { "January", "February", "March", "April", "May", "June", "July", "August", "September",
                 "October", "November", "December" }

local function dropdowns()
  return card("Dropdowns", {
    ui.dropdown({
      value = state.fruit, on_change = function(fruit) state.fruit = fruit end,
      options = {
        { value = "apple", label = "Apple" }, { value = "pear", label = "Pear" },
        { value = "plum", label = "Plum (sold out)", disabled = true }, { value = "quince", label = "Quince" },
      },
    }),
    ui.dropdown({ value = state.month, options = MONTHS, placeholder = "Choose a month",
                  on_change = function(month) state.month = month end }),
    ui.dropdown({ value = "Fixed", options = { "Fixed" }, disabled = true }),
    note("Type the first letters, or use the arrows."),
  })
end

local function popups()
  return card("Popups and dialogs", {
    row({
      ui.button({
        label = "Popup", on_click = function() state.popup = true end,
        popup = state.popup and {
          on_close = function() state.popup = false end,
          content = ui.div({ style = { flex = true, flex_col = true, gap = 3, w = 56 } }, {
            ui.text_field({ label = "Name", placeholder = "Untitled" }),
            ui.checkbox({ label = "Show the grid", checked = state.show.grid,
                          on_change = function(on) state.show.grid = on end }),
          }),
        },
      }),
      ui.button({ label = "Dialog", variant = "danger", on_click = function() state.dialog = true end }),
    }),
    note("A popup is an option of any element. A dialog dims the window."),
    -- It can be anywhere in the tree.
    state.dialog and ui.dialog({
      title = "Move 3 files to the trash?",
      content = "You can put them back from there. Files on other disks are deleted right away.",
      on_close = function() state.dialog = false end,
      buttons = {
        { label = "Cancel" },
        { label = "Move to trash", variant = "danger", default = true, on_click = function()
          state.dialog, state.last = false, "Move to trash"
        end },
      },
    }),
  })
end

local function documents()
  local tabs = {}
  for i, name in ipairs(state.documents) do tabs[i] = { value = name, icon = star } end
  tabs[#tabs + 1] = { value = "locked", label = "Locked", disabled = true, closable = false }
  return card("Tabs", {
    ui.tabs({
      tabs = tabs, value = state.document, style = { px = 0 },
      on_change = function(name) state.document = name end,
      on_close = function(name)
        for i, other in ipairs(state.documents) do
          if other == name then
            table.remove(state.documents, i)
            if state.document == name then state.document = state.documents[i] or state.documents[i - 1] end
          end
        end
      end,
    }),
    note(state.document and "This is " .. state.document or "All closed"),
    ui.button({ label = "New tab", size = "sm", style = { self_start = true }, on_click = function()
      state.clicks = state.clicks + 1
      state.document = "Tab " .. state.clicks
      table.insert(state.documents, state.document)
    end }),
  })
end

local function openers()
  return ui.div({ style = { flex = true, items_start = true, gap = 4 } }, {
    ui.div({ style = COLUMN }, { menus(), popups() }),
    ui.div({ style = COLUMN }, { dropdowns(), documents() }),
  })
end

-- Table and split panes ------------------------------------------------------

local COUNT = 1000000
local KINDS = { "Document", "Picture", "Song", "Film" }

--- Row `i`, made up when it is shown. With a real list, sort that in on_sort.
local function get_row(i)
  local id = state.sort.key == "id" and state.sort.desc and COUNT + 1 - i or i
  return { id = id, name = "Item " .. id, kind = KINDS[id % #KINDS + 1], size = id * 7919 % 100000 }
end

local function panes()
  local item = get_row(state.selected)
  return ui.split({
    size = state.split, min_first = 420, min_second = 160, on_change = function(size) state.split = size end,
    style = { rounded_lg = true, border_1 = true, border_color = "@border", bg = "@surface", overflow_hidden = true },
    first = ui.table({
      style = { rounded_l = "7px" },   -- the focus ring follows the corners of the card
      columns = {
        { key = "id", title = "No.", width = state.widths.id, align = "right" },
        { key = "name", title = "Name" },
        { key = "kind", title = "Kind", sortable = false, cell = function(row)
          return ui.text(row.kind, { style = { text_color = "@muted" } })
        end },
        { key = "size", title = "Size", width = state.widths.size, align = "right", sortable = false },
      },
      count = COUNT, get_row = get_row,
      selected = state.selected, on_select = function(i) state.selected = i end,
      on_activate = function(i) state.last = "Open item " .. i end,
      sort = state.sort, on_sort = function(key, desc) state.sort = { key = key, desc = desc } end,
      on_resize = function(key, width) state.widths[key] = width end,
      row_options = function(_, i)
        return { context_menu = function()
          state.selected = i
          return { { label = "Open", rhs = did("Open item " .. i) }, { label = "Rename", rhs = did("Rename") } }
        end }
      end,
    }),
    second = ui.split({
      axis = "column", size = state.details, on_change = function(size) state.details = size end,
      first = ui.div({ style = { p = 4, flex = true, flex_col = true, gap = 2 } }, {
        ui.text(item.name, { style = { font_weight = "semibold" } }),
        note(("%s, %d KB"):format(item.kind, item.size)),
      }),
      second = ui.div({ style = { p = 4 } }, {
        note("Drag the lines between the panes, or the ones in the header. Last: " .. state.last),
      }),
    }),
  })
end

-- The window -----------------------------------------------------------------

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

local PAGES = { controls = controls, openers = openers, panes = panes }

gpui.api.open_window({
  title = "Widgets", width = 1140, height = 760, min_width = 900,
  render = function()
    return ui.div({
      style = { size_full = true, flex = true, flex_col = true, gap = 4, p = 5, text_sm = true },
    }, {
      header(),
      ui.tabs({
        value = state.page, on_change = function(page) state.page = page end, style = { px = 0 },
        tabs = {
          { value = "controls", label = "Controls" }, { value = "openers", label = "Menus and dialogs" },
          { value = "panes", label = "Table and panes" },
        },
      }),
      ui.div({ id = state.page, style = { flex_1 = true, min_h = 0, overflow_y_scroll = true } }, {
        PAGES[state.page](),
      }),
    })
  end,
})
