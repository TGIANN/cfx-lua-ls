-- Types are seen by every file of the resource.

---What one bake makes.
---@alias Flavor 'plain' | 'sesame' | 'chocolate'

---A loaf on a shelf.
---@class (exact) Loaf
---@field id integer set when baked
---@field flavor Flavor
---@field weight number grams
---@field sugar? number grams of sugar (nil = none)

---A loaf with its price.
---@class (exact) PricedLoaf: Loaf
---@field price number

---The loaves the oven keeps, by id.
---@alias Shelf table<integer, Loaf>

---A tray: four slots, each may be empty.
---@alias Tray [Loaf?, Loaf?, Loaf?, Loaf?]

---A box of anything.
---@class Box<T>
---@field item T
---@field packedAt integer os.time() when packed

---The bakery's settings.
---@class BakeryConfig
---@field open boolean
---@field hours { from: integer, to: integer }
---@field prices table<Flavor, number>

---A loaf no code writes once it is made.
---@alias FrozenLoaf Readonly<Loaf>

---'id' | 'flavor' | 'weight' | 'sugar'
---@alias LoafKey keyof Loaf

---A loaf someone ordered: the loaf's fields and the buyer's.
---@alias Order Loaf & { buyer: integer }

---A draft: every field may be missing.
---@alias LoafDraft Partial<Loaf>

---Only what the client shows.
---@alias LoafView Pick<Loaf, 'flavor' | 'weight'>

---Parentheses group a type.
---@alias AnyLoaves (Loaf | PricedLoaf)[]

---What a customer asks: one shape per kind.
---@alias Request { kind: 'buy', flavor: Flavor } | { kind: 'ask', question: string }

-- FiveM declarations: net events, state bags and exports, typed once for the
-- whole workspace.
---@event bakery:bake fun(flavor: Flavor, amount: integer)
---@event bakery:baked fun(loaves: Loaf[])
---@state player.apron boolean
---@state global.ovenHot boolean
---@export strict-bakery.loafCount fun(): integer
