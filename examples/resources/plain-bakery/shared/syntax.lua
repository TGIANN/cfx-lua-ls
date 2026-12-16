-- Every statement and table form of CfxLua 5.4, in bakery terms. Each runs on
-- Lua 5.4 (FiveM for GTA V Legacy) and 5.5 (GTA V Enhanced).

---Loaves a tray holds; `<const>` makes the local read-only.
local TRAY_SIZE <const> = 4

---Flavors as a set: CfxLua's `{ .name }` is `{ name = true }`.
local SWEET = { .chocolate }

---Keys that are no names go in brackets.
local LABELS = { ['plain'] = 'Plain loaf', [1] = 'first tray' }

---How many trays `count` loaves fill.
---@param count integer
---@return integer
function TraysFor(count)
    local trays, left = 0, count
    while left > 0 do
        trays += 1
        left -= TRAY_SIZE
    end
    return trays
end

---The first flavor of `list` that is sweet, skipping empty slots.
---@param list (Flavor|false)[]
---@param note? string printed when one is found
---@return Flavor?
function FirstSweet(list, note)
    local found = nil
    for i = 1, #list do
        local flavor = list[i]
        if not flavor then
            goto continue
        elseif SWEET[flavor] then
            found = flavor
            break
        else
            print(LABELS[flavor] or flavor)
        end
        ::continue::
    end
    if found and note then print(note) end
    return found
end

---Halves `grams` until it is under `limit`; runs at least once.
---@param grams number
---@param limit number
---@return number
function Halve(grams, limit)
    repeat
        grams = grams / 2
    until grams < limit;
    return grams
end

---`?.` reads a field of a value that may be nil: nil when it is.
---@param config? { hours?: { from: integer } }
---@return integer?
function OpensAt(config)
    return config?.hours?.from
end
