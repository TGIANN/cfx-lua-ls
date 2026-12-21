-- The handler's parameters take their types from `---@event`.
RegisterNetEvent('bakery:bake', function(flavor, amount)
    local src = source
    -- A client sends anything: check what it sent. `isFlavor` narrows.
    if not Recipes.isFlavor(flavor) or math.type(amount) ~= 'integer' then return end
    ---@type Loaf[]
    local baked = {}
    for _ = 1, math.min(amount, 4) do
        baked[#baked + 1] = OvenState:bake(flavor)
    end
    TriggerClientEvent('bakery:baked', src, baked)
    Log(('%d loaves for %d'):format(#baked, src))
end)

-- Checked against `---@export`.
---@return integer
local function loafCount()
    return OvenState:count()
end
exports('loafCount', loafCount)

-- State bags: reads and writes are checked against `---@state`.
AddEventHandler('playerJoining', function()
    Player(source).state:set('apron', false, true)
end)
GlobalState.ovenHot = true

-- A `do` block keeps its locals to itself.
do
    local hot = GlobalState.ovenHot
    Log(hot and 'oven hot' or 'oven cold')
end

---@type BakeryConfig
local config = {
    open = true,
    hours = { from = 6, to = 22 },
    prices = { plain = 2, sesame = 3, chocolate = 4 },
}

---The price of the first loaf of a box.
---@param box Box<PricedLoaf[]>
---@return number
local function priceOfBox(box)
    local loaf = Recipes.first(box.item)
    if not loaf then return 0 end
    return loaf.price
end

---A loaf taken from the oven; a missing one stops the caller.
---@param id integer
---@return number
local function weightOf(id)
    local loaf = OvenState:take(id)
    if not loaf then return Fail('no loaf ' .. id) end
    return loaf.weight
end

---The first slot, which the caller knows is filled: `--@as` says so.
---@param tray Tray
---@return number
local function firstWeight(tray)
    local loaf = tray[1] --@as Loaf
    return loaf.weight
end

---Each kind of request handled: no path reaches the end.
---@param req Request
---@return string
local function answer(req)
    if req.kind == 'buy' then
        return ('one %s loaf'):format(req.flavor)
    end
    return ('we open at %d: %s'):format(config.hours.from, req.question)
end

---A loaf as the client shows it.
---@param loaf Loaf
---@return LoafView
local function view(loaf)
    return { flavor = loaf.flavor, weight = loaf.weight }
end

-- An export of this resource, typed by `---@export`.
RegisterCommand('loaves', function()
    print(('%d loaves'):format(exports['strict-bakery']:loafCount()))
end, true)

print(priceOfBox, weightOf, firstWeight, answer, view, Recipes.total(1, 2, 3), Recipes.heavier)
