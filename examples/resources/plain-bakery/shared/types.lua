-- Types every file of the resource sees. LuaCATS annotations are comments,
-- so this file runs and sets only the enum table at the bottom.

---What one bake makes.
---@alias Flavor
---| 'plain'     # white bread
---| 'sesame'    # with seeds on top
---| 'chocolate'

---A loaf on a shelf.
---@class Loaf
---@field id integer set when baked
---@field flavor Flavor
---@field weight number grams
---@field sugar? number grams of sugar (nil = none)

---A loaf with its price: `Loaf`'s fields and its own.
---@class PricedLoaf: Loaf
---@field price number

---Exactly these fields: writing another one is an error.
---@class (exact) BakeryConfig
---@field open boolean
---@field hours { from: integer, to: integer }
---@field prices table<Flavor, number>

---A box of anything.
---@class Box<T>
---@field item T
---@field packedAt integer os.time() when packed

---A function type with two returns.
---@alias Weigher fun(loaf: Loaf): number, string?

---How an order is paid: a table at run time, a type for the checker.
---@enum PayMethod
PayMethod = {
    cash = 1,
    card = 2,
}
