-- Client: the event the server sends, a command and a state bag.

---@type table<integer, Loaf>
local shelf = {}

---@param loaves Loaf[]
RegisterNetEvent('plain-bakery:baked', function(loaves)
    for _, loaf in ipairs(loaves) do
        shelf[loaf.id] = loaf
    end
    local top = First(loaves)
    if top then
        print(('first loaf: %s, %d g'):format(top.flavor, top.weight))
    end
end)

-- The callback's parameters come from `RegisterCommand`'s own type.
RegisterCommand('bake', function(_, args)
    local flavor = args[1] or 'plain'
    if not IsFlavor(flavor) then return end
    TriggerServerEvent('plain-bakery:bake', flavor, 2)
end, false)

-- A state bag the server sets.
AddStateBagChangeHandler('apron', ('player:%s'):format(GetPlayerServerId(PlayerId())), function(_, _, value)
    print(('apron: %s'):format(value))
end)

---@return boolean
local function wearsApron()
    return LocalPlayer.state.apron == true
end

print(wearsApron(), #Find(shelf))
