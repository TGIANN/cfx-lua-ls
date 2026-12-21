---The oven: one table with its methods. A field the class does not
---declare is an error.
---@class (exact) Oven
---@field shelf Shelf
---@field private nextId integer only the oven's own methods read it
OvenState = { shelf = {}, nextId = 1 }

---@param flavor Flavor
---@return Loaf
function OvenState:bake(flavor)
    ---@type Loaf
    local loaf = { id = self.nextId, flavor = flavor, weight = Recipes.flourFor(flavor) * 1.6 }
    self.nextId += 1
    self.shelf[loaf.id] = loaf
    return loaf
end

---@param id integer
---@return Loaf?
function OvenState:take(id)
    local loaf = self.shelf[id]
    self.shelf[id] = nil
    return loaf
end

---@return integer
function OvenState:count()
    local n = 0
    for _ in pairs(self.shelf) do
        n += 1
    end
    return n
end

---Raises: a call of it never comes back.
---@param why string
---@return never
function Fail(why)
    error(why)
end

---Prints a line; it gives no value.
---@param msg string
function Log(msg)
    print(('[bakery] %s'):format(msg))
end
