---
name: fivem-lua
description: Writing and fixing FiveM Lua (CfxLua, Lua 5.4) checked by cfx-lua-ls, including strict mode (`"cfx.strict": "full"`). Use for any work on a FiveM resource's Lua code or fxmanifest.lua: client and server scripts, natives, net events, exports, state bags, ox_lib, ESX, QBCore, Qbox.
---

# FiveM Lua with cfx-lua-ls

## Work loop

1. Before writing in a file, ask the `cfx-lua-ls` MCP tool `context` with the file's path: its side (client, server, shared), the globals other files give it with their fields and signatures (`Config`, framework objects), the exports it can call and the resource's events. Do not guess a `Config` field or a function's parameters; read them there.
2. Look a native up with the MCP tool `native` before using it: it says whether it is client, server or shared and gives its parameters.
3. After every edit, the language server reports the file's problems. Fix every error and warning before going on. Without the language server, run the MCP tool `check` with `format: "agent"`, or `cfx-lua-ls check <file> --format agent`.
4. A "Did you mean `X`?" names the closest global that exists. Check it is what you meant before taking it.
5. Do not format by hand: the plugin formats the lines you changed after each Edit or Write (`cfx-lua-ls format --hook`), with the project's `.editorconfig`.

6. To try a change on the running server, call the MCP tool `server_command` with `ensure <resource>` (`refresh` first when fxmanifest.lua changed) and read the errors it returns. `runtime_errors` with `new: true` lists what the server and the game client logged since your last look, with file, line and code.

## Lua is not JavaScript

| Do not write | Write |
|---|---|
| `a != b`, `!a`, `a && b`, `a \|\| b` | `a ~= b`, `not a`, `a and b`, `a or b` |
| `null`, `undefined` | `nil` |
| `this` | `self` (methods are declared `function T:m()` and called `t:m()`) |
| `"a" + b` | `"a" .. b` |
| `t.length`, `t.push(x)` | `#t`, `t[#t + 1] = x` |
| `t[0]` as the first item | `t[1]`: arrays start at 1 |
| `x++` | `x += 1` (CfxLua has `+=`, `-=`, `*=`, `/=`) |
| `continue` | `goto continue` with `::continue::` at the end of the loop body |
| `else if` | `elseif` (`else if` opens a second `if` that needs its own `end`) |
| `console.log` | `print` |
| a variable without `local` | `local x = ...`: a bare `x = ...` makes a global shared by the resource's whole side |

## FiveM rules

- A file runs on the side its resource's `fxmanifest.lua` lists it under: `client_scripts`, `server_scripts` or `shared_scripts`. A client native does not exist on the server, and the reverse.
- Net events: `RegisterNetEvent('res:name', function(...) end)`. On the server the sender is `source`; copy it into a local first (`local src = source`) before any `Wait`. Never trust what a client sends: check it on the server.
- Every loop that runs while the game runs has a `Wait(ms)` inside it. Use the longest wait that still works (`Wait(0)` only while drawing or reading controls every frame).
- Another resource's functions are reached through `exports['resource']:name(...)`. Ask the MCP tool `exports` (or `context`) which exist and what they take.
- Hash strings: `` `adder` `` is the compile-time hash of `adder` (CfxLua), the same as `joaat('adder')`.

## Types: LuaCATS doc comments

Types are `---@` comments above the code; FiveM runs the file as it is.

```lua
---@class Item
---@field name string
---@field price number
---@field count? integer

---@param item Item
---@param amount integer
---@return boolean ok
---@return string? why
local function buy(item, amount)
    if amount < 1 then return false, 'amount' end
    return true
end

---@type table<string, Item>
local items = {}
```

- A class with a parent: `---@class PricedItem: Item`. One that takes no field it does not declare: `---@class (exact) Item`.
- A class table and its methods: `---@class Shop` above `Shop = { items = {} }`, then `---@param ...` above `function Shop:buy(...)`.
- To add fields to another resource's class (a config type, a library object), declare a class that extends it: `---@class MyConfig: TgiannLibConfig` with the new `---@field` lines, and type the value with it. Do not assign a global just to give it a type.
- Aliases and unions: `---@alias Side 'client' | 'server'`. Generics: `---@generic T` with `---@param list T[]`, `---@return T?`.
- TypeScript's operators work in these types: `A & B`, `keyof T`, `T['k']`, `typeof x`, `Partial<T>`, `Pick<T, K>`, `Readonly<T>`, tuples `[A, B?]`, and `TypeGuard<T>` as a return to narrow the argument.
- Cast a value at the end of its line: `local row = rows[1] --@as Row`. `--[[@as Row]]` works too, inside an expression. `--@as const` keeps a table's literal values.
- `---@cast x T` changes a local's type from that line on.

## Strict mode (`"cfx.strict": "full"`)

A project with `"cfx.strict": "full"` in its `.luarc.json` is checked as `tsc --strict` checks TypeScript, and its type mistakes are errors:

- every parameter has a type: a `---@param`, or the `fun(...)` its function is passed as (a callback of `RegisterNetEvent`, `RegisterCommand`, `table.sort`, a documented function) types it (`implicit-any` otherwise);
- every function that returns a value has `---@return` (`missing-return-type`; its quick fix writes the inferred list);
- a table's fields are fixed where it is made: `local t = {}` then `t.x = 1` is an error (`table-shape`); write the field in the constructor or put `---@type { x?: integer }` above the local. A list only appended to (`t[#t + 1] = v`) is fine;
- a value that may be nil is checked before use: `if not x then return end`, `assert(x)`, or a cast when the code knows better.

Type what crosses files and resources once, in any file (a shared types file is the natural place); every sender, handler and caller in the workspace is checked against it:

```lua
---@event shop:buy fun(item: string, amount: integer)
---@state player.job { name: string, grade: integer }
---@export tgiann-shop.getPrice fun(item: string): number
```

A handler's parameters then take their types from `---@event` without a `---@param`. State bags are `player`, `entity` or `global`.

`---@diagnostic disable-next-line: <code>` silences one line; `---@diagnostic expect-error: <code>` says the next line must give that error, and is itself an error when it does not.
