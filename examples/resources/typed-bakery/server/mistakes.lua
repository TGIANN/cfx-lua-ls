-- Every statement below is wrong on purpose. `---@diagnostic expect-error: <code>`
-- above it says which finding it gives; one that gives none is a finding
-- itself (`unused-expect-error`), so this file shows and tests each check.
local OvenState = __tlua['typed-bakery/server/oven'].OvenState;
local flourFor = __tlua['typed-bakery/shared/recipes'].flourFor;

-- A class table of this file with a private member.




local TillState = { cash = 0 }
function TillState:open()
    return self.cash
end

local loaf = { id = 1, flavor = 'plain', weight = 800 }

-- A value of another type.
---@diagnostic expect-error: assign-type-mismatch
local count = 'three'

-- A typed local given a value of another type later.
local grams = 1
---@diagnostic expect-error: cast-local-type
grams = 'heavy'

-- A cast between types that do not fit each other.
---@diagnostic expect-error: cast-type-mismatch
local weight = 'heavy'

-- A parameter nothing types.
---@diagnostic expect-error: implicit-any
local function untyped(x)
    print(x)
end

-- A field the interface does not declare.
---@diagnostic expect-error: inject-field
loaf.colour = 'brown'

-- A private member read outside its class table and its methods.
local function peek(till)
    ---@diagnostic expect-error: invisible
    return till.cash
end

-- A table missing a required field.
---@diagnostic expect-error: missing-fields
local half = { id = 2, flavor = 'sesame' }

-- A call without its argument.
---@diagnostic expect-error: missing-parameter
print(flourFor())

-- A path that reaches the end of a function that must return.
local function noEnd(x)
    ---@diagnostic expect-error: missing-return
    if x > 1 then return x end
end

-- A function that returns a value with no return type.
---@diagnostic expect-error: missing-return-type
local function guess()
    return 1
end

-- `return` without the value the function promises.
local function nothing(x)
    if x then
        ---@diagnostic expect-error: missing-return-value
        return
    end
    return 1
end

-- A value that may be nil, used as a table.
local function takenWeight(id)
    local taken = OvenState:take(id)
    ---@diagnostic expect-error: need-check-nil
    return taken.weight
end

-- An argument of another type.
---@diagnostic expect-error: param-type-mismatch
print(flourFor('rye'))

-- An argument the function does not take.
---@diagnostic expect-error: redundant-parameter
print(flourFor('plain', 2))

-- More values than the function returns.
local function one()
    ---@diagnostic expect-error: redundant-return-value
    return 1, 2
end

-- A return of another type.
local function label()
    ---@diagnostic expect-error: return-type-mismatch
    return 1
end

-- A `readonly` member written.
---@diagnostic expect-error: type/readonly-write
loaf.id = 3

-- A type no one declares.
---@diagnostic expect-error: undefined-doc-name
local bread = nil

-- A field the type does not have.
---@diagnostic expect-error: undefined-field
print(loaf.color)

-- A global no file defines.
---@diagnostic expect-error: undefined-global
print(bakeryOpen)

-- A `---@cast` of a name that does not exist.
---@diagnostic expect-error: unknown-cast-variable
---@cast oven Loaf

-- A table made with no type keeps its constructor's shape: a field is not
-- added later (`local basket: { size: integer, label?: string }` would take
-- it). Only appending to `{}` is fine: that makes a `string[]`.
local basket = { size = 2 }
---@diagnostic expect-error: table-shape
basket.label = 'rolls'

-- A `.tlua` file sets no globals: `local`, `export`, or `declare global`.
---@diagnostic expect-error: module-global
Bakery = {}

print(takenWeight, peek, count, grams, weight, untyped, half, noEnd, guess, nothing, one, label, bread, basket)
-- built from mistakes.tlua by cfx-lua-ls
