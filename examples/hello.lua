-- luagpui examples/hello.lua
-- `gpui` is a preloaded global, like `vim` in Neovim: no require needed.

gpui.api.open_window({
  title = "Hello",
  width = 400,
  height = 300,
  -- Called on every gpui render of the window; returns the element tree.
  render = function(win)
    return gpui.ui.div({
      style = {
        flex = true,
        size = "full",
        justify_center = true,
        items_center = true,
        bg = 0x1e1e2e,
        text_color = 0xffffff,
        text_xl = true,
      },
    }, { "Hello from Lua" })
  end,
})
