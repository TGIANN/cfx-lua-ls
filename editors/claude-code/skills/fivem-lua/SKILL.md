---
name: fivem-lua
description: Writing and fixing FiveM Lua (CfxLua, Lua 5.4) and typed `.tlua` files checked by cfx-lua-ls. Use for any work on a FiveM resource's Lua or `.tlua` code, fxmanifest.lua or fxmanifest.tlua: client and server scripts, natives, net events, exports, state bags, ox_lib, ESX, QBCore, Qbox.
---

# FiveM Lua and `.tlua` with cfx-lua-ls

## Work loop

1. Before writing in a file, ask the `cfx-lua-ls` MCP tool `context` with the file's path: its side (client, server, shared), the globals other files give it with their fields and signatures (`Config`, framework objects), the exports it can call and the resource's events. Do not guess a `Config` field or a function's parameters; read them there.
2. Look a native up with the MCP tool `native` before using it: it says whether it is client, server or shared and gives its parameters.
3. After every edit, the language server reports the file's problems. Fix every error and warning before going on. Without the language server, run the MCP tool `check` with `format: "agent"`, or `cfx-lua-ls check <file> --format agent`.
4. A "Did you mean `X`?" names the closest global that exists. Check it is what you meant before taking it.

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

## `.tlua`: typed CfxLua

A `.tlua` file is CfxLua with TypeScript-style types written inline. The build deletes the types and writes the `.lua` file FiveM runs, on the same lines. Every valid `.lua` file is valid `.tlua`.

- Edit the `.tlua` source, never the `.lua` built from it: a built file ends with the line `-- built from x.tlua by cfx-lua-ls`. In a project (a `src` folder holding `fxmanifest.tlua`), `src/client/main.tlua` builds to `client/main.lua` and `src/fxmanifest.tlua` to `fxmanifest.lua`.
- The editor builds on save. Outside an editor: `cfx-lua-ls build <folder>`. A file with errors is not built.
- Types:
  - locals, parameters and returns: `local x: number = 1`, `function f(a: string, b?: integer, ...: any): boolean, string?`
  - methods: `function Shop:buy(item: string): boolean`
  - aliases: `type Side = 'client' | 'server'`
  - interfaces (exact: under the strict profile a field the interface lacks is an error):

    ```lua
    interface Item {
        name: string,
        price: number,
        count?: integer,
    }
    ```

  - a class table: `local Shop = { items = {} } as Shop`, then `function Shop:buy(...)`
  - generics: `function first<T>(list: T[]): T?`
  - casts: `value as T`
  - non-nil: `x!` takes nil away from `x`
- Not in `.tlua` (no syntax that makes run-time code): enums, default parameter values, `??`, `?:` ternaries, arrow functions, string interpolation.
- Modules: a `.tlua` file sets no globals. Share code between files of a resource with `export` and `import`:

  ```lua
  -- shared/utils.tlua
  export interface Item { name: string, price: number }
  export function getPrice(item: Item): number return item.price end

  -- client/shop.tlua
  import { getPrice, Item } from '../shared/utils'
  ```

  A global that other code must read by name is declared: `declare global config: PhoneConfig`.
- FiveM declarations, written once in any `.tlua` file (a shared one is the natural place), check every sender and handler:

  ```lua
  declare event 'shop:buy'(item: string, amount: integer)
  declare state player.job: { name: string, grade: integer }
  declare export 'tgiann-shop'.getPrice(item: string): number
  ```

- `---@` doc comments keep working in `.tlua`, for the tags with no inline form (`---@diagnostic`, `---@overload`, `---@enum`, `---@deprecated`).
