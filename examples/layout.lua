-- luagpui examples/layout.lua
-- The elements for layout: row, column, grid, overlay, scroll, center, expand, spacer
-- and divider. The window is a small mail app made of nothing else; its folder
-- "Layout" shows each of them alone.

local ui = gpui.ui

local folders = {
  { name = "Inbox", unread = 3 }, { name = "Sent" }, { name = "Archive", unread = 128 }, { name = "Empty" },
  { name = "Layout" },
}
local state = { folder = "Inbox", mail = 1, dark = gpui.theme.get_appearance() == "dark" }

local people = { "Ada Lovelace", "Alan Turing", "Grace Hopper", "Edsger Dijkstra", "Barbara Liskov" }
local subjects = { "Notes on the engine", "A question that is much too long for the narrow list it is shown in", "Lunch?" }
local function mail(i)
  return { from = people[i % #people + 1], subject = subjects[i % #subjects + 1] }
end

local function muted(text) return ui.text(text, { style = { text_xs = true, text_color = "@muted" } }) end
local function strong(text) return ui.text(text, { style = { font_weight = "semibold" } }) end

local function avatar(name)
  return ui.overlay({ align = "bottom_right" }, {
    ui.center({ width = 8, height = 8, style = { rounded_full = true, bg = "@accent", text_color = "@on_accent" } },
      name:sub(1, 1)),
    ui.div({ style = { size = "10px", rounded_full = true, bg = "@success", border_2 = true, border_color = "@surface" } }),
  })
end

local function mail_row(i)
  local m = mail(i)
  return ui.row({
    gap = 2, padding_x = 2, height = "48px", id = "mail" .. i,
    on_click = function() state.mail = i end,
    style = { w_full = true, bg = state.mail == i and "@selected" or nil, hover = { bg = "@hover" } },
  }, {
    avatar(m.from),
    ui.column({ grow = true }, {
      ui.text(m.from, { style = { truncate = true } }),
      ui.text(m.subject, { style = { truncate = true, text_xs = true, text_color = "@muted" } }),
    }),
    muted("12:" .. 10 + i % 50),
  })
end

local function reader()
  local m = mail(state.mail)
  return ui.column({ grow = true }, {
    ui.row({ gap = 3, padding = 4 }, {
      avatar(m.from),
      ui.column({ grow = true, strong(m.subject), muted("From " .. m.from) }),
      ui.button({ label = "Reply", variant = "primary" }),
    }),
    ui.divider(),
    ui.scroll({ id = "text", padding = 4, gap = 3 }, {
      ("This text scrolls when the window is too small for it. "):rep(20),
      ("The line above and the title stay where they are. "):rep(20),
    }),
  })
end

-- Each element alone ------------------------------------------------------------------

local function box(label, style)
  return ui.center({ padding = 2, fill = false, style = {
    { bg = "@control", border_1 = true, border_color = "@border", rounded = "6px" }, style or {},
  } }, label)
end

local function sample(title, content)
  return ui.column({ gap = 2 }, {
    muted(title),
    ui.column({ padding = 2, content, style = { border_1 = true, border_dashed = true, border_color = "@control_border", rounded = "8px" } }),
  })
end

local function samples()
  return ui.scroll({ id = "samples", padding = 4 }, ui.grid({ columns = 2, gap = 4 }, {
    sample("row({ gap = 2 })", ui.row({ gap = 2, box("A"), box("B"), box("C") })),
    sample("row({ justify = \"between\" })", ui.row({ justify = "between", box("A"), box("B"), box("C") })),
    sample("row with a spacer()", ui.row({ gap = 2, box("A"), box("B"), ui.spacer(), box("C") })),
    sample("row, grow = true and 2", ui.row({ gap = 2,
      ui.column({ grow = true, box("1") }), ui.column({ grow = 2, box("2") }) })),
    sample("column({ gap = 2 })", ui.column({ gap = 2, box("A"), box("B") })),
    sample("column({ align = \"end\" })", ui.column({ gap = 2, align = "end", box("A"), box("wider") })),
    sample("grid({ columns = 3 })", ui.grid({ columns = 3, gap = 2,
      box("A"), box("B"), box("C"), box("two columns", { col_span = 2 }), box("D") })),
    sample("overlay({ align = \"top_right\" })", ui.overlay({ align = "top_right", height = "76px",
      box("below", { size_full = true }), box("above", { bg = "@accent", text_color = "@on_accent" }) })),
    sample("row with a divider()", ui.row({ gap = 2, box("A"), ui.divider(), box("B") })),
    sample("scroll({ axis = \"x\" })", ui.scroll({ id = "across", axis = "x", gap = 2, height = "40px",
      box("A long one"), box("Another long one"), box("Yet another long one"), box("The last long one") })),
  }))
end

-- The window ---------------------------------------------------------------------------

local function sidebar()
  local rows = {}
  for i, folder in ipairs(folders) do
    rows[i] = ui.row({
      id = folder.name, padding_x = 2, padding_y = 1, on_click = function() state.folder = folder.name end,
      style = { rounded = "6px", bg = state.folder == folder.name and "@selected" or nil, hover = { bg = "@hover" } },
    }, { folder.name, ui.spacer(), folder.unread and muted(folder.unread) or false })
  end
  return ui.scroll({ id = "folders", width = "160px", padding = 2, gap = 0.5 }, rows)
end

local function content()
  if state.folder == "Layout" then return samples() end
  if state.folder == "Empty" then
    return ui.center({ gap = 2, strong("Nothing here"), muted("New mail will show up in this folder.") })
  end
  return ui.row({ grow = true, align = "stretch" }, {
    ui.expand({ width = "280px" }, ui.list({ id = "mails", count = 500, item_height = "48px", render_item = mail_row })),
    ui.divider(),
    reader(),
  })
end

gpui.api.open_window({
  title = "Layout", width = 960, height = 640,
  render = function()
    return ui.column({
      style = { text_sm = true },
      ui.row({ gap = 3, padding = 2, style = { bg = "@surface" } }, {
        strong("Mail"), ui.spacer(),
        ui.switch({ label = "Dark", checked = state.dark, on_change = function(on)
          state.dark = on
          gpui.theme.set_appearance(on and "dark" or "light")
        end }),
      }),
      ui.divider(),
      ui.row({ grow = true, align = "stretch", sidebar(), ui.divider(), content() }),
      ui.divider(),
      ui.row({ height = "24px", padding_x = 2, muted(state.folder), ui.spacer(), muted("Online") }),
    })
  end,
})
