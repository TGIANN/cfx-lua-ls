local FLAVORS, first, isFlavor, each = __tlua['typed-bakery/shared/recipes'].FLAVORS, __tlua['typed-bakery/shared/recipes'].first, __tlua['typed-bakery/shared/recipes'].isFlavor, __tlua['typed-bakery/shared/recipes'].each;

local shelf = {}

-- Typed by `declare event 'bakery:baked'(loaves: Loaf[])`.
RegisterNetEvent('bakery:baked', function(loaves)
    for loaf in each(loaves) do
        shelf[loaf.id] = loaf
    end
    local top = first(loaves)
    if top then
        print(('first loaf: %s, %d g'):format(top.flavor, top.weight))
    end
end)

-- The callback's parameters come from `RegisterCommand`'s own type.
RegisterCommand('bake', function(_, args)
    local flavor = args[1] or FLAVORS[1]
    if not isFlavor(flavor) then return end
    TriggerServerEvent('bakery:bake', flavor, 2)
end, false)

-- `table.sort` types the comparison from the list it sorts.
local function sorted()
    local list = {}
    for _, loaf in pairs(shelf) do
        list[#list + 1] = loaf
    end
    table.sort(list, function(a, b) return a.weight < b.weight end)
    return list
end

-- A state bag read: `boolean`, as declared.
local function wearsApron()
    return LocalPlayer.state.apron == true
end

---A typed number list.
local weights = {}
for _, loaf in ipairs(sorted()) do
    weights[#weights + 1] = loaf.weight
end

print(wearsApron(), #weights)
-- built from main.tlua by cfx-lua-ls
