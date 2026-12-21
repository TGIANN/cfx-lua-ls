-- Shared by both sides: a global table of functions.

---Every flavor, a tuple of literals.
FLAVORS = { 'plain', 'sesame', 'chocolate' } --@as const

---Grams of flour per flavor.
local RECIPES = {
    plain = 500,
    sesame = 520,
    chocolate = 480,
}

---The recipe table's own type: { plain: integer, sesame: integer, chocolate: integer }.
---@alias RecipeTable typeof RECIPES

Recipes = {}

---Flour for one loaf.
---@param flavor Flavor
---@return number
function Recipes.flourFor(flavor)
    return RECIPES[flavor]
end

---Is `v` a flavor? A call in a condition narrows `v`.
---@param v any
---@return TypeGuard<Flavor>
function Recipes.isFlavor(v)
    return v == 'plain' or v == 'sesame' or v == 'chocolate'
end

---The first item of a list.
---@generic T
---@param list T[]
---@return T?
function Recipes.first(list)
    return list[1]
end

---The heavier of two loaves, of any loaf type.
---@generic T: Loaf
---@param a T
---@param b T
---@return T
function Recipes.heavier(a, b)
    if a.weight >= b.weight then return a end
    return b
end

---Adds up any number of weights.
---@param ... number
---@return number
function Recipes.total(...)
    local sum = 0.0
    for i = 1, select('#', ...) do
        sum += select(i, ...)
    end
    return sum
end

---The loaves of a list one by one.
---@generic T
---@param list T[]
---@return fun(): T?
function Recipes.each(list)
    local i = 0
    return function()
        i += 1
        return list[i]
    end
end
