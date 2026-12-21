---@type Shelf
local shelf = {}

-- Typed by `---@event bakery:baked fun(loaves: Loaf[])`.
RegisterNetEvent('bakery:baked', function(loaves)
    for loaf in Recipes.each(loaves) do
        shelf[loaf.id] = loaf
    end
    local top = Recipes.first(loaves)
    if top then
        print(('first loaf: %s, %d g'):format(top.flavor, top.weight))
    end
end)

-- The callback's parameters come from `RegisterCommand`'s own type.
RegisterCommand('bake', function(_, args)
    local flavor = args[1] or FLAVORS[1]
    if not Recipes.isFlavor(flavor) then return end
    TriggerServerEvent('bakery:bake', flavor, 2)
end, false)

-- `table.sort` types the comparison from the list it sorts.
---@return Loaf[]
local function sorted()
    ---@type Loaf[]
    local list = {}
    for _, loaf in pairs(shelf) do
        list[#list + 1] = loaf
    end
    table.sort(list, function(a, b) return a.weight < b.weight end)
    return list
end

-- A state bag read: `boolean`, as declared.
---@return boolean
local function wearsApron()
    return LocalPlayer.state.apron == true
end

---A list only appended to is an array of what it gets: `number[]`.
local weights = {}
for _, loaf in ipairs(sorted()) do
    weights[#weights + 1] = loaf.weight
end

print(wearsApron(), #weights)
