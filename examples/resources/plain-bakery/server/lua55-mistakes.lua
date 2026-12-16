-- Code that compiles on CfxLua 5.4 (GTA V Legacy) but not on Lua 5.5 (GTA V
-- Enhanced). fxmanifest.lua does not load this file, so the resource still
-- starts on both; `check --all-files` reads it.

-- `global` is a keyword in Lua 5.5.
---@diagnostic expect-error: fivem/lua55-global-name
local global = 1

-- Lua 5.5 makes a `for` loop's variable read-only.
for i = 1, 2 do
    ---@diagnostic expect-error: fivem/lua55-for-variable, fivem/lua55-global-name
    i = i + global
end
