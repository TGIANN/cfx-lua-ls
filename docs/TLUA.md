# Typed CfxLua (`.tlua`)

Status: draft, phase 9.T0 (2026-12-12). Nothing here is built yet.

What TypeScript is to JavaScript, `.tlua` is to CfxLua: the same language with
types written inline, checked before the code runs, and erased by a build step
that leaves plain CfxLua for FiveM. The goals, in the owner's words: catch
errors earlier, check types more strictly, and make types easier to write.

`.tlua` adds no new type system. The types are the LuaCATS types the engine
already understands (`DocType` in `crates/ide/src/luacats.rs`), so every rule,
hover and completion that works on `---@` comments works on `.tlua`, and a
`.tlua` file can use the types of any `.lua` resource (natives, ox_lib, ESX,
QBCore, tgiann-core) as they are.

## Principles

- **Superset.** Every valid CfxLua file (5.4 and 5.5 syntax) is a valid `.tlua`
  file with the same meaning, and builds to itself byte for byte. The only
  syntax that could change meaning is `expr as T` (see "Contextual words"),
  measured at zero cast-shaped uses in the corpora.
- **Erasable only.** No syntax produces run-time code: no enums, default
  parameter values, `??`, ternaries, arrow functions or string interpolation.
  The build deletes type syntax and nothing else. (TypeScript 5.8 added
  `erasableSyntaxOnly` for the same reason.)
- **Lines preserved.** Every token that survives the build keeps its line, so a
  FiveM error `@res/client/main.lua:42:` points at line 42 of `main.tlua` and no
  source map is needed. Lua errors carry the line only, so columns are not kept:
  an erased span is deleted (one space kept where two tokens would otherwise
  join), which keeps the output readable for open-source copies and customers.
- **Doc comments still work.** `---@` comments are legal in `.tlua` and mean what
  they mean in `.lua`. Tags with no inline form (below) stay comments.
- **Only what `DocType` / `Tag` can hold.** No type form is added that the
  engine has no model for.

## Example

```lua
-- shop.tlua
interface Item {
    name: string,
    price: number,
    count?: integer,
}

local function buy(src: integer, item: Item, amount: integer): boolean
    local money <const>: number = GetMoney(src)
    return money >= item.price * amount
end
```

```lua
-- shop.lua, as built (lines 2-6 are empty)






local function buy(src, item, amount)
    local money <const> = GetMoney(src)
    return money >= item.price * amount
end
```

## Where types go

| position | `.tlua` | lowered to |
|---|---|---|
| local | `local x: T = v`, `local a: A, b: B = f()` | `Type` on each name |
| local with attribute | `local x <const>: T = v`, 5.5 `local <const> x: T = v` | `Type` |
| parameter | `function f(a: T, b?: U, ...: V)` | `Param` (`b?` optional), `Vararg` |
| return | `function f(): R`, `function f(): R1, R2?` | `Return` |
| generic function | `function f<T, K: Base>(x: T): K` | `Generic` (bound after `:`) |
| function expression | `function(a: T): R ... end` | the same, on the expression |
| method | `function Shop:buy(item: string): boolean` | `self` stays implicit |
| type alias | `type Side = 'client' \| 'server'`, `type Map<V> = table<string, V>` | `Alias` |
| interface | `interface Shop<T> extends Base, Other { ... }` | `Class` + `Field`s |
| interface member | `name: T`, `opt?: T`, `[K]: V`, `private x: T`, `protected x: T` | `Field` (visibility) |
| method in an interface | `buy: fun(self: Shop, item: string): boolean` | `Field` with a `fun` type |
| cast | `expr as T` | inline cast (as `--[[@as T]]`) |

A type is any LuaCATS type expression: `string`, `A.B`, `T[]`, `A | B`, `T?`,
`table<K, V>`, `{ a: T, [K]: V }`, `[A, B]`, `fun(a: T): R`, `async fun(...)`,
string / integer / boolean literals, `` `T` `` (a generic captured from a string
argument), `(T)` for grouping.

### Tags with no inline form

They stay `---@` comments in `.tlua`. Measured on the tgiann script pack
(every `---@` line of its `.lua` files):

| tag | lines | in `.tlua` |
|---|---|---|
| `param` | 20,850 | inline |
| `field` | 12,187 | inline (interface member) |
| `return` | 8,876 | inline |
| `class` | 2,241 | inline (interface) |
| `type` | 1,769 | inline (local) |
| `diagnostic` | 490 | comment |
| `alias` | 255 | inline (`type`) |
| `private` / `protected` / `package` | 266 | inline on interface members; comment elsewhere |
| `overload` | 73 | comment |
| `cast` | 40 | comment (`---@cast x T` retypes a variable; `as` casts one expression) |
| `generic` | 19 | inline |
| `enum` | 18 | comment (the enum is a run-time table) |
| `meta` | 12 | comment |
| `deprecated`, `nodiscard`, `async`, `module`, other | few | comment |
| `--[[@as T]]` | 470 | inline (`as`) |

The inline forms cover about 99 % of the pack's doc lines.

`---@alias` member lines (`---| 'a' # description`) have no inline form for
their descriptions; an alias that needs them stays a comment.

### Interfaces and class tables

An `interface` declares a shape and is read as an exact class: under the strict
profile a field that the interface does not declare is an error, written or
read. The usual class-table pattern becomes:

```lua
interface Shop {
    items: table<string, Item>,
    buy: fun(self: Shop, name: string): boolean,
}

local Shop = { items = {} } as Shop

function Shop:buy(name: string): boolean   -- checked against the interface
    return self.items[name] ~= nil
end
```

`as` is needed where the table is built in steps: `local Shop: Shop = { items
= {} }` would be `missing-fields` (no `buy` yet), as in TypeScript. A method
defined on the value that its interface does not declare is `inject-field`, as
TypeScript requires methods to be declared. `---@class`
above `local Shop = {}` keeps working for code that prefers it.

## Grammar notes

The type grammar moves out of comments and into the CfxLua parser, which
reaches places a comment line never did. Each item below is a parser test in
phase T1.

- **`:` is a type only after a declared name.** After a `local` name (and its
  attribute), a parameter name, or the `)` of a function head. A method call
  `a:b()` is an expression and never stands at those positions; in
  `function A:b(`, the `:` is inside the function name, before the `(`.
- **`?` (`QUESTION` token).** In a type, `?` closes the type (`T?`, `b?:`).
  Safe navigation `?.` / `?[` only follows an expression, and no type is
  followed by `.` or `[` after its `?`.
- **Generic `<` after a function name** is not valid Lua, so it cannot collide
  with `<const>` / `<close>`, which follow a `local` name.
- **Closing a generic list.** The lexer reads `>>`, `>=` and `>>=` as one
  token (`SHR`, `GTEQ`, `SHR_EQ`). In `table<string, list<T>>` and
  `local m: Map<T>= v` the parser splits the token where a generic list closes.
- **A `fun` type with several returns inside a list** (parameters, generic
  arguments, table fields) is wrapped in parentheses: `(cb: (fun(): A, B))`.
  Without them `fun(): A, b: B` would read `b` as a second return.
- **Backticks.** In a type, the CfxLua hash string `` `T` `` (`HASH_STRING`) is
  read as the LuaCATS generic capture `` `T` ``.
- **A return type ends** at the first token that cannot continue a type. A `(`
  after a complete type never continues it, so a body that starts with
  `(f)(x)` still parses as it does in Lua.

### Contextual words

`type`, `interface`, `declare` and `as` stay valid names (`type(x)` is
everywhere). Following the way 5.5's `global` is read:

- `type` declares an alias only at the start of a statement, followed by a name
  and then `=` or `<`.
- `interface` only at the start of a statement, followed by a name and then
  `{`, `<` or `extends`.
- `declare` only at the start of a statement, followed by a name (phase T4).
- `as` is a cast when it follows a complete expression on the same line and a
  type follows it.

Measured over corpora A, B, D and E (13,847 files, comments and strings removed):
`type` at a statement start followed by `Name =` / `Name <`: 0. `declare` and
`interface` as names: 0. `as` as a name: 13, all in one obfuscated loader that
declares it as a local (`local a, b, ..., as`), never after an expression. The
superset check of phase T1 proves the rest.

## Build

- `cfx-lua-ls build <paths>` writes `x.lua` next to each `x.tlua`;
  `cfx-lua-ls watch <paths>` rebuilds on save. `fxmanifest.lua` lists the
  `.lua` files, as today.
- A file with a syntax error, or under the strict profile a type error, is not
  written: the old `.lua` stays and the build exits non-zero.
- Type-only statements (`type`, `interface`, later `declare`) become empty
  lines. Doc comments are kept.
- A marker comment `-- built from x.tlua by cfx-lua-ls` is appended after the
  last line (no line moves). The workspace ignores a `.lua` that has a `.tlua`
  next to it, so definitions are not counted twice.
- Phase T5: a `---@meta` file next to the build output, so plain `.lua`
  resources see the types of a `.tlua` resource's exports and globals (the
  `.d.ts` of `.tlua`).

## Checking

### Lowering: from syntax nodes, not from synthesized comments

Type syntax nodes are lowered straight to `Tag` / `DocType`, anchored to the
node they type. Writing synthesized `---@` comments into a shadow file and
checking that was considered and rejected:

- Doc comments are read from raw comment text at about 30 call sites
  (`api.rs`, `assist.rs`, `doc_complete.rs`, `lint/`, `types.rs`,
  `workspace/query.rs`, `workspace/query/refs.rs`; the calls in `library/`
  and the library reads in `types.rs` only see the embedded library). A shadow file would need an offset map through every
  feature that reports a position.
- The engine does not bind a doc block to a function expression inside call
  arguments or a table field (measured 2026-12-12; LuaLS binds the call
  argument case). That is exactly where event handlers and callbacks are
  typed.

So phase T2 adds a seam: a per-file source of doc tags. For `.lua` it is
today's comment scan; for `.tlua` it is the comment scan plus the lowered
tags. The call sites above move to it one by one, each with its tests green.

### Strict profile (phase T3)

`.tlua` files are checked under a strict profile, much like TypeScript's
`strict`:

| TypeScript | `.tlua` |
|---|---|
| `noImplicitAny` | a parameter with no type and no contextual type is an error |
| assignability | a value that may not fit is an error, not only one that surely does not |
| `strictNullChecks` | `T` excludes nil, `T?` includes it, and a use of `T?` needs narrowing |
| excess property checks | `inject-field` / `undefined-field` on interfaces are errors |
| exhaustiveness | an `if` chain over a literal union that misses a member and has no `else` is an error where a value must be returned |
| errors stop the emit | any error stops the build for that file |

**Contextual typing.** A function expression passed where a `fun(...)` type is
expected takes its parameter types from it, so callback parameters need no
annotation. This works for `lib.callback.register`, `RegisterNUICallback`, an
`fun` field of an interface and, after T4, for declared events.

### FiveM declarations (phase T4, draft)

TypeScript knows nothing about events, exports or state bags. `.tlua` can
declare them once, in a shared file; the declarations are type-only and are
erased:

```lua
declare event 'shop:buy'(item: string, amount: integer)
declare state player.job: { name: string, grade: integer }
declare export 'tgiann-shop'.getPrice(item: string): number
```

With these:
- `TriggerServerEvent('shop:buy', 5)` is an error.
- The parameters of `RegisterNetEvent('shop:buy', function(item, amount) ... end)`
  are typed from the declaration.
- `Player(src).state.job.grade` is typed.
- An event name that is not declared is an error under the strict profile.

The existing rules `fivem/event-argument-*`, `fivem/unknown-state-key` and
`fivem/unknown-export` read the declarations as one more source. The exact
syntax is decided in T4.

## Invariants and checks

- **Superset (T1).** Every `.lua` of corpora A-E read as `.tlua` gets no syntax
  error it did not have as `.lua` and builds to itself byte for byte.
- **Erasure (T1).** Hand-written fixtures: the output parses as CfxLua with no
  errors; every surviving token keeps its line; the output's token stream is
  the input's minus the type tokens.
- **Equivalence (T2).** A `.tlua` fixture and the same code with `---@`
  comments give the same diagnostics, hovers and completions. Parameters of
  function expressions are excluded until the bind gap above is fixed.
- **Migration (T5).** `cfx-lua-ls migrate` turns `---@` comments into inline
  types where a form exists; the built file's token stream equals the
  original's, comments ignored.
- **Trial set.** Two scripts and a slice of a library (listed in
  `CLAUDE.local.md`), chosen for doc density and FiveM surface: events, state
  bags, NUI callbacks, exports, classes. They are converted by hand in T2-T3 to
  measure what strict mode finds and what it costs. Nothing from them enters
  the repo; fixtures are written by hand.

## Phases

| phase | content | check |
|---|---|---|
| T0 | this spec, trial set | owner review |
| T1 | parser (`.tlua` dialect of `cfx-lua-syntax`), erasing emitter, `build` / `watch` | superset and erasure checks, grammar-note tests |
| T2 | lowering to `Tag` / `DocType`, the doc-tag seam, LSP on `.tlua` | equivalence check, gate on corpus A unchanged |
| T3 | strict profile, contextual typing | rule tests with negative cases, trial set run, every finding read |
| T4 | `declare event` / `state` / `export` | rule tests, trial set run |
| T5 | `---@meta` emit, `migrate`, VS Code grammar, formatter | migration check, formatter corpus check |

## Open decisions (owner)

- Do tgiann scripts ship `.tlua` sources? Files customers edit (`config.lua`,
  `editable.lua`) stay `.lua` either way.
- Escrow: `.tlua` sources excluded from the Portal upload, or listed in
  `escrow_ignore`.
- Run-time sugar (`??`, default parameters, interpolation) is out of v1; it
  breaks "erasable only" and needs its own design if wanted later.
