# Examples

Two small FiveM resources that do the same thing, a bakery, in the two ways
cfx-lua-ls checks Lua:

| Resource | Checked as | Shows |
|---|---|---|
| [`plain-bakery`](resources/plain-bakery) | `.lua` with LuaCATS annotations, `cfx.strict` | every annotation (`---@class` exact, generic and with parents, `---@field` visibility, `---@alias` values, `---@enum`, `---@generic`, `---@overload`, `---@vararg`, `---@cast`, `---@operator`, `---@deprecated`, `---@nodiscard`, `---@async`, `---@meta` (a definitions file: here the shape of another resource's export), `---@see`, `--[[@as T]]`), every CfxLua statement ([`shared/syntax.lua`](resources/plain-bakery/shared/syntax.lua): `<const>`, `{ .name }` sets, `?.`, `+=`, `goto`) |
| [`strict-bakery`](resources/strict-bakery) | `.lua` under the strict profile (`"cfx.strict": "full"` in its `.luarc.json`) | tuples, `keyof`, `A & B`, `Partial` / `Pick` / `Readonly`, `typeof`, `--@as T` and `--@as const`, `TypeGuard<T>`, `never`, `---@event` / `---@state` / `---@export` |

Both use net events, an export, state bags and a command, the way a real
resource does.

## The mistakes files

`server/mistakes.lua` of each resource and `plain-bakery/server/lua55-mistakes.lua`
hold one wrong statement per check, each under the finding it gives:

```lua
-- A value of another type.
---@type integer
---@diagnostic expect-error: assign-type-mismatch
local count = 'three'
```

`---@diagnostic expect-error: <code>` silences that error or warning on the
next line, and is itself an error (`unused-expect-error`) when the line gives
none, like TypeScript's `// @ts-expect-error`. So a clean run proves every
check still fires. Hints (`deprecated`, `unused-local`) cannot be expected.

`lua55-mistakes.lua` is not in the manifest: it does not compile on Lua 5.5.
`check --all-files` reads it. The mistakes files the manifest loads keep what
would fail at run time inside a function nothing calls, so both resources
start.

## Running them

```sh
cfx-lua-ls check examples/resources/plain-bakery --strict --level hint --all-files   # 0 diagnostics
cfx-lua-ls check examples/resources/strict-bakery --level hint --all-files           # 0 diagnostics
```

`crates/cfx-lua-ls/tests/examples.rs` checks both resources and fails when an
example stops using a syntax form, a LuaCATS tag or a check of the strict
profile. When you add one of those to cfx-lua-ls, add it to an example.

What the manifests load runs on CfxLua 5.4 (GTA V Legacy) and Lua 5.5 (GTA
V Enhanced).
