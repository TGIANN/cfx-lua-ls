__tlua = __tlua or {} local __tlua_m = __tlua['typed-bakery/server/oven'] or {} __tlua['typed-bakery/server/oven'] = __tlua_m; local flourFor = __tlua['typed-bakery/shared/recipes'].flourFor

---The oven: one table with its methods, typed by an interface. A method
---the interface does not declare, or a field it lacks, is an error.









---`as` types a table built in steps: the methods come below.
local OvenState = { shelf = {}, nextId = 1 } __tlua_m.OvenState = OvenState;

function OvenState:bake(flavor)
    local loaf = { id = self.nextId, flavor = flavor, weight = flourFor(flavor) * 1.6 }
    self.nextId += 1
    self.shelf[loaf.id] = loaf
    return loaf
end

function OvenState:take(id)
    local loaf = self.shelf[id]
    self.shelf[id] = nil
    return loaf
end

function OvenState:count()
    local n = 0
    for _ in pairs(self.shelf) do
        n += 1
    end
    return n
end

---Raises: a call of it never comes back.
local function fail(why)
    error(why)
end __tlua_m.fail = fail;

---Prints a line; it gives no value.
local function log(msg)
    print(('[bakery] %s'):format(msg))
end __tlua_m.log = log;
-- built from oven.tlua by cfx-lua-ls
