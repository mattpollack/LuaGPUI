-- Colors, measures and shared styles. Edit them while the app runs with --watch.
-- Colors are names of the theme, so the browser is light or dark like the system.
-- The command :Appearance forces one.

-- Colors of our own, next to those that every app has (see "Themes" in README.md).
gpui.theme.set_colors({
  folder = { light = 0x1d57d8, dark = 0x89b4fa },
  file = { light = 0x6b7090, dark = 0x9399b2 },
  image = { light = 0x2d7d22, dark = 0xa6e3a1 },
  -- Behind images: both black and white drawings show on it.
  backing = 0x9399a8,
})

local M = {
  mono = "Menlo",
  row_height = "26px",
  size_width = "72px",
  date_width = "132px",
}

M.input = gpui.style({
  px = 2.5, py = 1, rounded_md = true, bg = "@surface", border_1 = true,
  border_color = "@border", focus = { border_color = "@focus" },
})

M.pane = gpui.style({
  min_w = 0, overflow_hidden = true, bg = "@surface",
  rounded_lg = true, border_1 = true, border_color = "@border",
})

-- The top line of a pane.
M.header = gpui.style({
  flex = true, flex_none = true, py = 1.5, text_xs = true,
  border_b_1 = true, border_color = "@border",
})

-- An entry of the list.
local row = {
  size_full = true, flex = true, items_center = true, px = 3, rounded_md = true,
  text_color = "@muted",
}
M.row = gpui.style({ row, hover = { bg = "@hover" } })
M.selected_row = gpui.style({ row, bg = "@selected" })

-- Text that takes the space that is left, and is cut off there.
M.line = gpui.style({ flex_1 = true, min_w = 0, truncate = true })

-- A column with everything in the middle.
M.centered = gpui.style({
  flex = true, flex_col = true, gap = 3, items_center = true, justify_center = true,
  text_color = "@muted",
})

return M
