-- Every statement below is wrong on purpose. `---@diagnostic expect-error: <code>`
-- above it says which finding it gives; one that gives none is a finding
-- itself (`unused-expect-error`). Nothing here fails at run time.

---@type Loaf
local loaf = { id = 1, flavor = 'plain', weight = 800 }

-- A value of another type.
---@type integer
---@diagnostic expect-error: assign-type-mismatch
local count = 'three'

-- A typed local given a value of another type later.
---@type integer
local grams = 1
---@diagnostic expect-error: cast-local-type
grams = 'heavy'

-- A field the class does not declare.
---@diagnostic expect-error: inject-field
loaf.colour = 'brown'

-- A private member read outside its class's own table and methods (the
-- class is of this file: `invisible` reads only those).
---@class Till
---@field private cash integer
local Till = { cash = 0 }

---@param till Till
---@return integer
local function peek(till)
    ---@diagnostic expect-error: invisible
    return till.cash
end

-- A table missing a required field.
---@type Loaf
---@diagnostic expect-error: missing-fields
local half = { id = 2, flavor = 'sesame' }

-- A call without its argument, and one with an extra one.
---@diagnostic expect-error: missing-parameter
print(FlourFor())
---@diagnostic expect-error: redundant-parameter
print(FlourFor('plain', 2))

-- A path that reaches the end of a function that must return.
---@param x integer
---@return integer
local function noEnd(x)
    ---@diagnostic expect-error: missing-return
    if x > 1 then return x end
end

-- `return` without the value the function promises.
---@param x boolean
---@return integer
local function nothing(x)
    if x then
        ---@diagnostic expect-error: missing-return-value
        return
    end
    return 1
end

-- More values than the function returns (and so more than its doc names).
---@return integer
local function one()
    ---@diagnostic expect-error: redundant-return-value, incomplete-signature-doc
    return 1, 2
end

-- A return of another type.
---@return string
local function label()
    ---@diagnostic expect-error: return-type-mismatch
    return 1
end

-- A value that may be nil, used as a table.
---@param id integer
---@return number
local function takenWeight(id)
    local taken = Oven:take(id)
    ---@diagnostic expect-error: need-check-nil
    return taken.weight
end

-- An argument of another type.
---@diagnostic expect-error: param-type-mismatch
print(FlourFor('rye'))

-- A type no one declares.
---@diagnostic expect-error: undefined-doc-name
---@type Bread?
local bread = nil

-- A field the class does not have.
---@diagnostic expect-error: undefined-field
print(loaf.color)

-- A global no file defines.
---@diagnostic expect-error: undefined-global
print(bakeryOpen)

-- A `---@cast` of a name that does not exist.
---@diagnostic expect-error: unknown-cast-variable
---@cast oven Loaf

-- The result of a `---@nodiscard` function dropped.
---@diagnostic expect-error: discard-returns
PriceOf(loaf)

-- LuaLS reads `---@vararg`, but a signature wants `---@param ...`.
---@vararg integer
---@return integer
---@diagnostic expect-error: incomplete-signature-doc
local function count3(...)
    return select('#', ...)
end

-- FiveM: what runs on the wrong side, or breaks on Lua 5.5 (GTA V
-- Enhanced). Inside a function nothing calls, so the file still loads.
local function fivem()
    -- A client-only native in a server file.
    ---@diagnostic expect-error: fivem/wrong-side-native
    print(PlayerPedId())
    -- An event name in the wrong letter case: it reaches no one.
    ---@diagnostic expect-error: fivem/unknown-event
    TriggerClientEvent('plain-bakery:Baked', -1, {})
    -- A state bag key nothing sets or declares.
    ---@diagnostic expect-error: fivem/unknown-state-key
    print(GlobalState.bakeryOpn)
    -- Exports take `self` first: `:` passes it, `.` does not.
    ---@diagnostic expect-error: fivem/export-dot-call
    print(exports['plain-bakery'].loafCount(1))
    -- `global` is a keyword in Lua 5.5.
    ---@diagnostic expect-error: fivem/lua55-global-name
    local global = 1
    -- Lua 5.5 makes a `for` loop's variable read-only.
    for i = 1, 2 do
        ---@diagnostic expect-error: fivem/lua55-for-variable, fivem/lua55-global-name
        i = i + global
    end
end

-- `source` is the player only until the handler first waits.
RegisterNetEvent('plain-bakery:late', function()
    Wait(0)
    ---@diagnostic expect-error: fivem/source-after-wait
    print(source)
end)

print(fivem, Till, peek, count, grams, half, noEnd, nothing, one, label, takenWeight, bread, count3)
