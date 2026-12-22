-- Colors, measures and shared styles. Edit them while the app runs with --watch.
-- The styles are here, and not in the files that use them, because reloading
-- this file makes them again with the new colors.
local M = {
  bg = 0x181825,
  panel = 0x1e1e2e,
  raised = 0x313244,
  border = 0x313244,
  text = 0xcdd6f4,
  muted = 0x7f849c,
  accent = 0x89b4fa,
  selected = 0x3b4261,
  error = 0xf38ba8,

  folder = 0x89b4fa,
  file = 0x9399b2,
  image = 0xa6e3a1,

  mono = "Menlo",
  row_height = "26px",
  size_width = "72px",
  date_width = "132px",
}

M.input = gpui.style({
  px = 2.5, py = 1, rounded_md = true, bg = M.panel, border_1 = true,
  border_color = M.border, focus = { border_color = M.accent },
})

M.pane = gpui.style({
  min_w = 0, overflow_hidden = true, bg = M.panel,
  rounded_lg = true, border_1 = true, border_color = M.border,
})

-- The top line of a pane.
M.header = gpui.style({
  flex = true, flex_none = true, py = 1.5, text_xs = true,
  border_b_1 = true, border_color = M.border,
})

-- An entry of the list.
local row = {
  size_full = true, flex = true, items_center = true, px = 3, rounded_md = true,
  text_color = M.muted,
}
M.row = gpui.style({ row, hover = { bg = M.raised } })
M.selected_row = gpui.style({ row, bg = M.selected })

-- Text that takes the space that is left, and is cut off there.
M.line = gpui.style({ flex_1 = true, min_w = 0, truncate = true })

-- A column with everything in the middle.
M.centered = gpui.style({
  flex = true, flex_col = true, gap = 3, items_center = true, justify_center = true,
  text_color = M.muted,
})

return M
