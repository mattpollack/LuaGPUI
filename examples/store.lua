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

local function button(label, on_click)
  return gpui.ui.div({
    style = { px = 3, py = 1, rounded_md = true, cursor_pointer = true,
              bg = 0x89b4fa, text_color = 0x1e1e2e, active = { opacity = 0.8 } },
    on_click = function()
      on_click()
      return false    -- the store re-renders what depends on it
    end,
  }, { label })
end

local function box(self, children)
  self.renders = (self.renders or 0) + 1
  children[#children + 1] = gpui.ui.text("rendered " .. self.renders .. "x",
    { style = { text_sm = true, text_color = 0x7f849c } })
  return gpui.ui.div({
    style = { flex = true, items_center = true, gap = 3, p = 3, rounded_md = true, bg = 0x313244 },
  }, children)
end

local Products = gpui.component({
  name = "Products",
  render = function(self)    -- reads `cart`
    local rows = {}
    for i, product in ipairs(PRODUCTS) do
      rows[i] = gpui.ui.div({ style = { flex = true, items_center = true, gap = 2 } }, {
        gpui.ui.text(product.name .. ", " .. product.price .. " €", { style = { w = 24 } }),
        button("-", function() add(product.name, -1) end),
        gpui.ui.text(tostring(shop.cart[product.name] or 0), { style = { w = 6, text_center = true } }),
        button("+", function() add(product.name, 1) end),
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
      button(shop.discount and "Remove 10% off" or "10% off", function() shop.discount = not shop.discount end),
    })
  end,
})

local Status = gpui.component({
  name = "Status",
  render = function(self)    -- reads `status`
    return box(self, { button("Order", order), shop.status })
  end,
})

gpui.api.open_window({
  title = "Store",
  width = 460,
  height = 380,
  render = function()
    return gpui.ui.div({
      style = { flex = true, flex_col = true, gap = 2, p = 4, size = "full",
                bg = 0x1e1e2e, text_color = 0xcdd6f4 },
    }, { Products(), Total(), Discount(), Status() })
  end,
})
