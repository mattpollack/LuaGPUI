-- luagpui examples/store.lua
-- Shared state: a shop whose parts are components that all use one store. No
-- props and no notify: a component re-renders when a field that it read
-- changes. Every box shows how often it was rendered.

-- In gpui.g, so it survives hot reload (try --watch).
gpui.g.shop = gpui.g.shop or gpui.store({
  cart = {},            -- count by product name
  discount = false,
  status = "Nothing ordered yet",
  ordering = false,
})
local shop = gpui.g.shop

local PRODUCTS = {
  { name = "Apples", price = 3 },
  { name = "Pears", price = 4 },
  { name = "Plums", price = 5 },
}

-- Actions. They don't know who shows what they change.

local function add(name, n)
  shop.cart[name] = math.max(0, (shop.cart[name] or 0) + n)
  shop.cart = shop.cart    -- changed in place: the assignment tells the readers
end

local function order()
  if shop.ordering then return end
  shop.ordering, shop.status = true, "Ordering ..."
  gpui.async.run(function()
    gpui.async.sleep(1000)
    shop.cart, shop.ordering, shop.status = {}, false, "Ordered. Thank you!"
    return false    -- only the store changed: the window needn't re-render
  end)
end

-- Views.

local function button(opts)
  local on_click = opts.on_click
  opts.on_click = function()
    on_click()
    return false    -- the store re-renders what depends on it
  end
  return gpui.ui.button(opts)
end

local function box(self, children)
  self.renders = (self.renders or 0) + 1
  children[#children + 1] = gpui.ui.text("rendered " .. self.renders .. "x",
    { style = { text_sm = true, text_color = "@muted" } })
  return gpui.ui.div({
    style = { flex = true, items_center = true, gap = 3, p = 3, rounded_md = true,
              bg = "@surface", border_1 = true, border_color = "@border" },
  }, children)
end

local Products = gpui.component({
  name = "Products",
  render = function(self)    -- reads `cart`
    local rows = {}
    for i, product in ipairs(PRODUCTS) do
      local in_cart = (shop.cart[product.name] or 0) > 0
      rows[i] = gpui.ui.div({ style = { flex = true, items_center = true, gap = 2 } }, {
        gpui.ui.text(product.name .. ", " .. product.price .. " €", { style = { w = 24 } }),
        button({ label = "−", size = "sm", disabled = not in_cart, on_click = function() add(product.name, -1) end }),
        gpui.ui.text(tostring(shop.cart[product.name] or 0), { style = { w = 6, text_center = true } }),
        button({ label = "+", size = "sm", on_click = function() add(product.name, 1) end }),
      })
    end
    return box(self, { gpui.ui.div({ style = { flex = true, flex_col = true, gap = 2 } }, rows) })
  end,
})

local Total = gpui.component({
  name = "Total",
  render = function(self)    -- reads `cart` and `discount`
    local total = 0
    for _, product in ipairs(PRODUCTS) do
      total = total + product.price * (shop.cart[product.name] or 0)
    end
    if shop.discount then total = total * 0.9 end
    return box(self, { ("Total: %.2f €"):format(total) })
  end,
})

local Discount = gpui.component({
  name = "Discount",
  render = function(self)    -- reads `discount`
    return box(self, {
      gpui.ui.switch({ label = "10% off", checked = shop.discount, on_change = function(on)
        shop.discount = on
        return false
      end }),
    })
  end,
})

local Status = gpui.component({
  name = "Status",
  render = function(self)    -- reads `status` and `ordering`
    return box(self, {
      button({ label = "Order", variant = "primary", disabled = shop.ordering, on_click = order }),
      shop.status,
    })
  end,
})

gpui.api.open_window({
  title = "Store",
  width = 460,
  height = 400,
  render = function()
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 2, p = 4, size = "full" },
    }, { Products(), Total(), Discount(), Status() })
  end,
})
