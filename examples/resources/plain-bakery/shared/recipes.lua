-- Functions every side uses. Plain Lua has no modules: these are globals of
-- the resource, PascalCase, defined before the files that call them.

---Grams of flour per flavor.
---@type table<Flavor, integer>
local RECIPES = {
    plain = 500,
    sesame = 520,
    chocolate = 480,
}

---Flour for one loaf.
---@param flavor Flavor
---@return integer grams
function FlourFor(flavor)
    return RECIPES[flavor]
end

---The old name of `FlourFor`: a call of it is reported.
---@see FlourFor
---@deprecated use FlourFor
---@param flavor Flavor
---@return integer
function FlourOf(flavor)
    return FlourFor(flavor)
end

---Is `v` a flavor?
---@param v any
---@return boolean
function IsFlavor(v)
    return v == 'plain' or v == 'sesame' or v == 'chocolate'
end

---The first item of a list: the type of the list's items.
---@generic T
---@param list T[]
---@return T?
function First(list)
    return list[1]
end

---Sum of any count of numbers.
---@param ... number
---@return number
function Total(...)
    local sum = 0
    for _, n in ipairs({ ... }) do
        sum = sum + n
    end
    return sum
end

---One loaf by id, or every loaf when no id is given.
---@overload fun(shelf: table<integer, Loaf>): Loaf[]
---@param shelf table<integer, Loaf>
---@param id integer
---@return Loaf?
function Find(shelf, id)
    if id then
        return shelf[id]
    end
    local all = {}
    for _, loaf in pairs(shelf) do
        all[#all + 1] = loaf
    end
    return all
end

---A price: dropping it is a mistake.
---@nodiscard
---@param loaf Loaf
---@return integer
function PriceOf(loaf)
    return math.floor(loaf.weight / 10)
end

---Grams that add with `+`.
---@class Grams
---@field value number
---@operator add(Grams): Grams
local GramsMeta = {}

---@param value number
---@return Grams
function Grams(value)
    return setmetatable({ value = value }, GramsMeta)
end

GramsMeta.__index = GramsMeta
---@param a Grams
---@param b Grams
---@return Grams
GramsMeta.__add = function(a, b)
    return Grams(a.value + b.value)
end
