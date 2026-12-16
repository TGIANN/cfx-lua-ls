# Examples

Two small FiveM resources that do the same thing, a bakery, in the two ways
cfx-lua-ls reads Lua:

| Resource | Written in | Shows |
|---|---|---|
| [`typed-bakery`](resources/typed-bakery) | `.tlua`, typed CfxLua ([TLUA.md](../docs/TLUA.md)) | interfaces, type aliases, generics, unions and tuples, `keyof`, `Partial` / `Pick`, casts with `as`, `as const`, `satisfies`, `x!`, type guards (`v is T`, `asserts v is T`), `never` / `void`, modules (`import` / `export`), `declare event` / `state` / `export` |
| [`plain-bakery`](resources/plain-bakery) | `.lua` with LuaCATS annotations | every annotation (`---@class` exact, generic and with parents, `---@field` visibility, `---@alias` values, `---@enum`, `---@generic`, `---@overload`, `---@vararg`, `---@cast`, `---@operator`, `---@deprecated`, `---@nodiscard`, `---@async`, `---@meta` (a definitions file: here the shape of another resource's export), `---@see`, `--[[@as T]]`), every CfxLua statement ([`shared/syntax.lua`](resources/plain-bakery/shared/syntax.lua): `<const>`, `{ .name }` sets, `?.`, `+=`, `goto`) |

Both use net events, an export, state bags and a command, the way a real
resource does.

## The mistakes files

`server/mistakes.tlua`, `server/module-mistakes.tlua`,
`server/mistakes.lua` and `server/lua55-mistakes.lua` hold one wrong
statement per check, each under the finding it gives:

```lua
-- A value of another type.
---@diagnostic expect-error: assign-type-mismatch
local count: integer = 'three'
```

`---@diagnostic expect-error: <code>` silences that error or warning on the
next line, and is itself an error (`unused-expect-error`) when the line gives
none, like TypeScript's `// @ts-expect-error`. So a clean run proves every
check still fires. Hints (`deprecated`, `unused-local`) cannot be expected.

`module-mistakes.tlua` is not in the manifest: `build` refuses a module it
cannot write, so it has no `.lua`. `lua55-mistakes.lua` is not either: it
does not compile on Lua 5.5. `check --all-files` reads both. The mistakes
files the manifest loads keep what would fail at run time inside a function
nothing calls, so both resources start.

## Running them

```sh
cfx-lua-ls check examples/resources --strict --level hint --all-files   # 0 diagnostics
cfx-lua-ls build examples/resources/typed-bakery            # writes the .lua files
```

The `.lua` file next to each `.tlua` file is the build output and is committed,
so the resource runs as it is. `crates/cfx-lua-ls/tests/examples.rs` checks
both resources, compares the committed `.lua` files with a fresh build, and
fails when an example stops using a syntax form, a LuaCATS tag or a check of
the `.tlua` strict profile. When you add one of those to cfx-lua-ls, add it to
an example.

What the manifests load runs on CfxLua 5.4 (GTA V Legacy) and Lua 5.5 (GTA
V Enhanced).
