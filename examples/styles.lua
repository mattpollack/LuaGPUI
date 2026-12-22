-- luagpui examples/styles.lua: a gallery of style keys and elements.
-- Every style key is named after the gpui `Styled` method it calls.

local C = {
  base = 0x1e1e2e, surface = 0x313244, overlay = 0x45475a,
  text = 0xcdd6f4, subtle = 0xa6adc8,
  blue = 0x89b4fa, green = 0xa6e3a1, red = 0xf38ba8, yellow = 0xf9e2af, mauve = 0xcba6f7,
}
local ui = gpui.ui
local clicks = 0

-- Styles used by many elements, checked and converted once.
local styles = {
  section = gpui.style({ flex = true, flex_col = true, gap = 2 }),
  title = gpui.style({ text_sm = true, font_weight = "semibold", text_color = C.subtle }),
  samples = gpui.style({ flex = true, flex_wrap = true, gap = 3, items_center = true }),
  swatch = gpui.style({ flex = true, items_center = true, justify_center = true, size = 16,
                        bg = C.surface, text_xs = true }),
}

-- A titled section of the gallery.
local function section(title, children)
  return ui.div({ style = styles.section }, {
    ui.text(title, { style = styles.title }),
    ui.div({ style = styles.samples }, children),
  })
end

-- A small labelled box. `style` goes on top of the common one.
local function swatch(label, style)
  return ui.div({ style = { styles.swatch, style } }, { label })
end

gpui.api.open_window({
  title = "Styles",
  width = 760,
  height = 640,
  render = function(win)
    return ui.div({
      style = { size_full = true, bg = C.base, text_color = C.text, font_family = "Helvetica" },
    }, {
      -- The whole page scrolls vertically; it gets an element id automatically.
      ui.div({ style = { size_full = true, overflow_y_scroll = true, p = 6,
                         flex = true, flex_col = true, gap = 6 } }, {

        ui.text({
          { "LuaGPUI ", font_weight = "bold" },
          { "style gallery", color = C.mauve, italic = true },
        }, { style = { text_3xl = true } }),

        section("Text sizes and decoration", {
          ui.text("xs", { style = { text_xs = true } }),
          ui.text("sm", { style = { text_sm = true } }),
          ui.text("base", { style = { text_base = true } }),
          ui.text("lg", { style = { text_lg = true } }),
          ui.text("xl", { style = { text_xl = true } }),
          ui.text("2xl", { style = { text_2xl = true } }),
          ui.text("20px", { style = { text_size = "20px" } }),
          ui.text("italic", { style = { italic = true } }),
          ui.text("underline", { style = { underline = true, text_decoration_color = C.red } }),
          ui.text("line_through", { style = { line_through = true } }),
          ui.text("thin", { style = { font_weight = "thin" } }),
          ui.text("black", { style = { font_weight = 900 } }),
          ui.text("Menlo", { style = { font_family = "Menlo" } }),
        }),

        section("Text runs and alignment", {
          ui.text({
            "Runs mix ",
            { "colors", color = C.green },
            ", ",
            { "weights", font_weight = "bold" },
            ", ",
            { "backgrounds", background_color = C.overlay },
            ", ",
            { "underlines", underline = C.yellow },
            " and ",
            { "strikethrough", strikethrough = true },
            ".",
          }),
          ui.text("left", { style = { w = 32, bg = C.surface, text_align = "left" } }),
          ui.text("center", { style = { w = 32, bg = C.surface, text_align = "center" } }),
          ui.text("right", { style = { w = 32, bg = C.surface, text_align = "right" } }),
          ui.text("A long line that is truncated with an ellipsis",
            { style = { w = 48, truncate = true, bg = C.surface } }),
          ui.text("line_height 2rem", { style = { line_height = "2rem", bg = C.surface } }),
        }),

        section("Rounded corners and borders", {
          swatch("none", { rounded_none = true }),
          swatch("sm", { rounded_sm = true }),
          swatch("lg", { rounded_lg = true }),
          swatch("full", { rounded_full = true }),
          swatch("tl", { rounded_tl = "16px" }),
          swatch("t_xl", { rounded_t_xl = true }),
          swatch("br_lg", { rounded_br_lg = true }),
          swatch("b1", { border_1 = true, border_color = C.blue }),
          swatch("b4", { border_4 = true, border_color = C.green }),
          swatch("t2", { border_t_2 = true, border_color = C.red }),
          swatch("x2", { border_x_2 = true, border_color = C.yellow }),
          swatch("dash", { border_2 = true, border_dashed = true, border_color = C.mauve }),
        }),

        section("Shadows and opacity", {
          -- On a light panel: a shadow is hard to see on a dark one.
          ui.div({ style = { flex = true, gap = 6, p = 5, bg = C.subtle } }, {
            swatch("sm", { shadow_sm = true, bg = C.overlay }),
            swatch("md", { shadow_md = true, bg = C.overlay }),
            swatch("lg", { shadow_lg = true, bg = C.overlay }),
            swatch("xl", { shadow_xl = true, bg = C.overlay }),
          }),
          swatch("1.0", { bg = C.blue, text_color = C.base }),
          swatch("0.6", { bg = C.blue, text_color = C.base, opacity = 0.6 }),
          swatch("0.3", { bg = C.blue, text_color = C.base, opacity = 0.3 }),
        }),

        section("Flex: grow, shrink, basis, justify", {
          ui.div({ style = { flex = true, w = 96, gap = 1, p = 1, bg = C.surface } }, {
            ui.div({ style = { flex_grow = 1, h = 6, bg = C.blue } }),
            ui.div({ style = { flex_grow = 2, h = 6, bg = C.green } }),
            ui.div({ style = { flex_basis = "20%", flex_shrink_0 = true, h = 6, bg = C.red } }),
          }),
          ui.div({ style = { flex = true, justify_between = true, w = 64, p = 1, bg = C.surface } }, {
            ui.div({ style = { size = 4, bg = C.yellow } }),
            ui.div({ style = { size = 4, bg = C.yellow } }),
            ui.div({ style = { size = 4, bg = C.yellow } }),
          }),
          ui.div({ style = { flex = true, flex_col = true, items_end = true, gap_y = 1,
                             w = 24, p = 1, bg = C.surface } }, {
            ui.div({ style = { w = 8, h = 2, bg = C.mauve } }),
            ui.div({ style = { w = 16, h = 2, bg = C.mauve } }),
            ui.div({ style = { w_1_2 = true, h = 2, bg = C.mauve } }),
          }),
        }),

        section("Position, spacing and visibility", {
          ui.div({ style = { relative = true, size = 24, bg = C.surface } }, {
            ui.div({ style = { absolute = true, top = 1, left = 1, size = 4, bg = C.red } }),
            ui.div({ style = { absolute = true, bottom = 1, right = 1, size = 4, bg = C.green } }),
            ui.div({ style = { absolute = true, inset = "40%", bg = C.blue } }),
          }),
          ui.div({ style = { bg = C.surface } }, {
            ui.div({ style = { mt = 2, ml = 4, px = 3, py = 1, bg = C.overlay } }, { "mt ml px py" }),
          }),
          ui.div({ style = { flex = true, gap = 1 } }, {
            swatch("visible"),
            swatch("hidden", { invisible = true }),
            ui.text("<- invisible keeps its space", { style = { self_center = true, text_xs = true } }),
          }),
        }),

        section("Hover, active and cursors (click the button)", {
          ui.div({
            style = {
              px = 4, py = 2, rounded_md = true, bg = C.blue, text_color = C.base,
              cursor = "pointer",
              hover = { bg = C.mauve, shadow_md = true },
              active = { bg = C.green, opacity = 0.8 },
            },
            on_click = function() clicks = clicks + 1 end,
          }, { "Clicked " .. clicks .. " times" }),
          swatch("text", { cursor_text = true, hover = { bg = C.overlay } }),
          swatch("grab", { cursor_grab = true, hover = { bg = C.overlay } }),
          swatch("no", { cursor_not_allowed = true, hover = { bg = C.red, text_color = C.base } }),
        }),

        section("SVG icons and images", {
          ui.svg({ path = "assets/star.svg", style = { size = 8, text_color = C.yellow } }),
          ui.svg({ path = "assets/heart.svg", style = { size = 8, text_color = C.red,
                                                        hover = { text_color = C.mauve } } }),
          ui.svg({ path = "assets/star.svg", style = { size = 12, text_color = C.blue } }),
          ui.img({ src = "assets/star.svg", style = { size = 12, rounded_md = true, bg = C.surface } }),
        }),

        section("Scrolling (overflow_x_scroll)", {
          ui.div({ style = { flex = true, gap = 2, w = 96, p = 2, bg = C.surface,
                             overflow_x_scroll = true } }, (function()
            local items = {}
            for i = 1, 20 do
              items[i] = swatch(tostring(i), { flex_shrink_0 = true, bg = C.overlay })
            end
            return items
          end)()),
        }),
      }),
    })
  end,
})
