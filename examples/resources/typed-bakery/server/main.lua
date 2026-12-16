local OvenState, fail, log = __tlua['typed-bakery/server/oven'].OvenState, __tlua['typed-bakery/server/oven'].fail, __tlua['typed-bakery/server/oven'].log;
local recipes = __tlua['typed-bakery/shared/recipes'];

-- The handler's parameters take their types from `declare event`.
RegisterNetEvent('bakery:bake', function(flavor, amount)
    local src = source
    -- A client sends anything: check what it sent. `isFlavor` narrows.
    if not recipes.isFlavor(flavor) or math.type(amount) ~= 'integer' then return end
    local baked = {}
    for _ = 1, math.min(amount, 4) do
        baked[#baked + 1] = OvenState:bake(flavor)
    end
    TriggerClientEvent('bakery:baked', src, baked)
    log(('%d loaves for %d'):format(#baked, src))
end)

-- Checked against `declare export`.
exports('loafCount', function()
    return OvenState:count()
end)

-- State bags: reads and writes are checked against `declare state`.
AddEventHandler('playerJoining', function()
    Player(source).state:set('apron', false, true)
end)
GlobalState.ovenHot = true

---Checked against the interface; the value keeps its own literal types.
local config = {
    open = true,
    hours = { from = 6, to = 22 },
    prices = { plain = 2, sesame = 3, chocolate = 4 },
}

---The price of the first loaf of a box.
local function priceOfBox(box)
    local loaf = recipes.first(box.item)
    if not loaf then return 0 end
    return loaf.price
end

---A loaf taken from the oven; a missing one stops the caller.
local function weightOf(id)
    local loaf = OvenState:take(id)
    if not loaf then return fail('no loaf ' .. id) end
    return loaf.weight
end

---`x!` takes nil away from a value the code knows is there.
local function firstWeight(tray)
    return tray[1].weight
end

---Each kind of request handled: no path reaches the end.
local function answer(req)
    if req.kind == 'buy' then
        return ('one %s loaf'):format(req.flavor)
    end
    return ('we open at %d: %s'):format(config.hours.from, req.question)
end

---A loaf as the client shows it.
local function view(loaf)
    return { flavor = loaf.flavor, weight = loaf.weight }
end

---The heavier of two loaves, by a weigher given as a value.
local weigh = function(loaf)
    return loaf.weight, nil
end

-- An export of this resource, typed by `declare export`.
RegisterCommand('loaves', function()
    print(('%d loaves'):format(exports['typed-bakery']:loafCount()))
end, true)

print(priceOfBox, weightOf, firstWeight, answer, view, weigh, recipes.total(1, 2, 3), recipes.heavier)
-- built from main.tlua by cfx-lua-ls
