-- Every statement below is wrong on purpose. `---@diagnostic expect-error: <code>`
-- above it says which finding it gives; one that gives none is a finding
-- itself (`unused-expect-error`), so this file shows and tests each check.

---A till with a private member.
---@class (exact) Till
---@field private cash integer
local Till = { cash = 0 }

---@return integer
function Till:open()
    return self.cash
end

---@type Loaf
local loaf = { id = 1, flavor = 'plain', weight = 800 }

---@type FrozenLoaf
local frozen = { id = 2, flavor = 'plain', weight = 700 }

-- A value of another type.
---@type integer
---@diagnostic expect-error: assign-type-mismatch
local count = 'three'

-- A typed local given a value of another type later.
---@type integer
local grams = 1
---@diagnostic expect-error: cast-local-type
grams = 'heavy'

-- A cast between types that do not fit each other.
---@type string
local heavy = 'heavy'
---@diagnostic expect-error: cast-type-mismatch
---@cast heavy number

-- A parameter nothing types.
---@diagnostic expect-error: implicit-any
local function untyped(x)
    print(x)
end

-- A field the class does not declare.
---@diagnostic expect-error: inject-field
loaf.colour = 'brown'

-- A private member read outside its class and its methods.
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

-- A call without its argument.
---@diagnostic expect-error: missing-parameter
print(Recipes.flourFor())

-- A path that reaches the end of a function that must return.
---@param x integer
---@return integer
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
---@param x boolean
---@return integer
local function nothing(x)
    if x then
        ---@diagnostic expect-error: missing-return-value
        return
    end
    return 1
end

-- A value that may be nil, used as a table.
---@param id integer
---@return number
local function takenWeight(id)
    local taken = OvenState:take(id)
    ---@diagnostic expect-error: need-check-nil
    return taken.weight
end

-- An argument of another type.
---@diagnostic expect-error: param-type-mismatch
print(Recipes.flourFor('rye'))

-- An argument the function does not take.
---@diagnostic expect-error: redundant-parameter
print(Recipes.flourFor('plain', 2))

-- More values than the function returns.
---@return integer
local function one()
    ---@diagnostic expect-error: redundant-return-value
    return 1, 2
end

-- A return of another type.
---@return string
local function label()
    ---@diagnostic expect-error: return-type-mismatch
    return 1
end

-- A `Readonly` value's field written.
---@diagnostic expect-error: type/readonly-write
frozen.id = 3

-- A type no one declares.
---@diagnostic expect-error: undefined-doc-name
---@type Bread?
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
-- added later (`---@type { size: integer, label?: string }` above it would
-- take it). Only appending to `{}` is fine: that makes a `string[]`.
local basket = { size = 2 }
---@diagnostic expect-error: table-shape
basket.label = 'rolls'

print(Till, frozen, takenWeight, peek, count, grams, heavy, untyped, half, noEnd, guess, nothing, one, label, bread, basket)
