-- The oven: a class table with methods. `private`, `protected` and
-- `package` fields are readable only in the class's own code.

---@class Oven
---@field private nextId integer
---@field protected heat integer degrees
---@field package log string[] read by this file only
---@field public shelf table<integer, Loaf>
Oven = {
    nextId = 1,
    heat = 180,
    log = {},
    shelf = {},
}

---Bakes one loaf and keeps it on the shelf.
---@param flavor Flavor
---@return Loaf
function Oven:bake(flavor)
    ---@type Loaf
    local loaf = { id = self.nextId, flavor = flavor, weight = FlourFor(flavor) * 1.6 }
    self.nextId = self.nextId + 1
    self.shelf[loaf.id] = loaf
    self:note(('baked %s'):format(flavor))
    return loaf
end

---Writes a line to the oven's log; other files may not call it.
---@private
---@param line string
function Oven:note(line)
    self.log[#self.log + 1] = line
end

---Takes a loaf off the shelf.
---@param id integer
---@return Loaf?
function Oven:take(id)
    local loaf = self.shelf[id]
    self.shelf[id] = nil
    return loaf
end

---Loaves on the shelf.
---@return integer
function Oven:count()
    local n = 0
    for _ in pairs(self.shelf) do
        n = n + 1
    end
    return n
end

---Bakes slowly: it waits, so it runs only in a thread.
---@async
---@param flavor Flavor
---@return Loaf
function Oven:bakeSlowly(flavor)
    Wait(1000)
    return self:bake(flavor)
end

---A smaller oven: an `Oven` with a heat limit of its own.
---@class SmallOven: Oven
---@field limit integer
SmallOven = setmetatable({ limit = 200 }, { __index = Oven })

---A subclass reads its parent's `protected` field.
---@return boolean
function SmallOven:tooHot()
    return self.heat > self.limit
end
