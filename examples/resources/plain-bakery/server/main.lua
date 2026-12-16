-- Server: a net event, an export, state bags and a typed config.

---@type BakeryConfig
local config = {
    open = true,
    hours = { from = 8, to = 20 },
    prices = { plain = 10, sesame = 12, chocolate = 15 },
}

-- A client sends a flavor and a count: check both before using them.
RegisterNetEvent('plain-bakery:bake', function(flavor, count)
    local src = source
    if not config.open or not IsFlavor(flavor) or math.type(count) ~= 'integer' or count < 1 or count > 4 then
        return
    end
    ---@cast flavor Flavor
    ---@type Loaf[]
    local loaves = {}
    for _ = 1, count do
        loaves[#loaves + 1] = Oven:bake(flavor)
    end
    Player(src).state:set('apron', true, true)
    TriggerClientEvent('plain-bakery:baked', src, loaves)
end)

-- Another resource reads this with exports['plain-bakery']:loafCount().
exports('loafCount', function()
    return Oven:count()
end)

GlobalState.bakeryOpen = config.open

---The price of a loaf, with sesame a little dearer.
---@param loaf Loaf
---@return number
local function priceOf(loaf)
    return config.prices[loaf.flavor] + PriceOf(loaf) / 100
end

---A boxed loaf.
---@param loaf Loaf
---@return Box<Loaf>
local function pack(loaf)
    return { item = loaf, packedAt = os.time() }
end

---@type Weigher
local function weigh(loaf)
    return loaf.weight, nil
end

-- `--[[@as T]]` types one value in an expression.
local first = First(Find(Oven.shelf)) --[[@as Loaf?]]
local sum = Grams(1) + Grams(2)
---@diagnostic disable-next-line: deprecated
local old = FlourOf('plain')

---The sign over the door, from another resource when it runs; its type
---comes from meta/sign.lua.
---@return Sign?
local function doorSign()
    if GetResourceState('signs') ~= 'started' then
        return nil
    end
    return exports.signs:getSign('bakery')
end

print(doorSign, priceOf, pack, weigh, first, sum.value, old, Total(1, 2), PayMethod.card, SmallOven)
