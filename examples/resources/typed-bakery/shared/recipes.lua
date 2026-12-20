__tlua = __tlua or {} local __tlua_m = __tlua['typed-bakery/shared/recipes'] or {} __tlua['typed-bakery/shared/recipes'] = __tlua_m; -- A module: the files that use it import its exports by name. The build
-- resolves the imports, so nothing is loaded at run time.

---Every flavor, a tuple of literals.
local FLAVORS = { 'plain', 'sesame', 'chocolate' } __tlua_m.FLAVORS = FLAVORS;

---Grams of flour per flavor.
local RECIPES = {
    plain = 500,
    sesame = 520,
    chocolate = 480,
}

---The recipe table's own type: { plain: integer, sesame: integer, chocolate: integer }.


---Flour for one loaf.
local function flourFor(flavor)
    return RECIPES[flavor]
end __tlua_m.flourFor = flourFor;

---Is `v` a flavor? A call in a condition narrows `v`.
local function isFlavor(v)
    return v == 'plain' or v == 'sesame' or v == 'chocolate'
end __tlua_m.isFlavor = isFlavor;

---Stops unless `v` is a loaf; after the call `v` is a Loaf.
local function assertLoaf(v)
    assert(type(v) == 'table' and math.type(v.id) == 'integer', 'not a loaf')
end __tlua_m.assertLoaf = assertLoaf;

---The first item of a list.
local function first(list)
    return list[1]
end __tlua_m.first = first;

---The heavier of two loaves, of any loaf type.
local function heavier(a, b)
    if a.weight >= b.weight then return a end
    return b
end __tlua_m.heavier = heavier;

---Adds up any number of weights.
local function total(...)
    local sum = 0.0
    for i = 1, select('#', ...) do
        sum += select(i, ...)
    end
    return sum
end __tlua_m.total = total;

---The loaves of a list one by one.
local function each(list)
    local i = 0
    return function()
        i += 1
        return list[i]
    end
end __tlua_m.each = each;
-- built from recipes.tlua by cfx-lua-ls
