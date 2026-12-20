# Typed CfxLua (`.tlua`)

Status: T0 (this spec) reviewed, T1 (parser, `build`, `watch`) and T2 built,
2026-12-12: `check` and the language server read `.tlua`, check its inline
types as they check `---@` comments, and give the editor features of a
comment's type names on inline ones. T3 under way: the strict profile,
contextual typing, `expect-error` and the build stopping on strict errors are
built (2026-12-13, see "Strict profile" and "Build"), and the interface
rules (see "Interfaces and class tables").

A worked example of every form: [`examples/resources/typed-bakery`](../examples/README.md).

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
  file with the same meaning, and builds to itself byte for byte apart from the
  build marker (see "Build"). The only syntax that could change meaning is
  `expr as T` (see "Contextual words"), measured at zero cast-shaped uses in
  the corpora.
- **Erasable only.** No syntax produces run-time code: no enums, default
  parameter values, `??`, ternaries, arrow functions or string interpolation.
  The build deletes type syntax and nothing else. (TypeScript 5.8 added
  `erasableSyntaxOnly` for the same reason.)
- **Lines preserved.** Every token that survives the build keeps its line, so a
  FiveM error `@res/client/main.lua:42:` points at line 42 of `main.tlua` and no
  source map is needed. Lua errors carry the line only, so columns are not kept:
  an erased span is deleted with the spaces before it (one space put back
  where two tokens would otherwise join, every newline inside it kept), which
  keeps the output readable for open-source copies and customers.
- **Same parse.** The built file's syntax tree is the source's minus the type
  nodes. Where deleting a span would let the next line continue an expression
  (Lua's newline-call ambiguity: `local x = v as T`, a `type`, `interface`
  or `declare` statement, followed by a line that starts with `(`), the build
  writes `;` in its place: an empty statement, no run-time code. The module
  line ends with `;` for the same reason, and an import does where the next
  code starts with `(` (elsewhere its line is left empty or holds its locals).
- **Doc comments still work.** `---@` comments are legal in `.tlua` and mean what
  they mean in `.lua`. Tags with no inline form (below) stay comments.
- **Every type form has an engine model.** A form the engine cannot check is
  not added. A form has a `---@` spelling where LuaLS, EmmyLua or ours has
  one, so `migrate` and `meta` carry it; the few `.tlua`-only forms (those the
  `.lua` column of "TypeScript parity" says have none) are checked in the
  `.tlua` file and `meta` writes them as the nearest type the `.lua` side can
  hold. (Until 2026-12-14 this read "only what `DocType` / `Tag` can hold";
  the owner's TypeScript parity goal widened it: type operators are now
  `DocType`s the engine expands.)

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

`shop.lua`, as built: the comment stays, the interface leaves lines 2-6 empty,
and the marker line (see "Build") follows the last line. This pair is a test
(`tlua_tests.rs`, `spec_example`).

```lua
-- shop.tlua






local function buy(src, item, amount)
    local money <const> = GetMoney(src)
    return money >= item.price * amount
end
```

## Where types go

| position | `.tlua` | lowered to |
|---|---|---|
| local | `local x: T = v`, `local a: A, b: B = f()`, `local x: T` | `Type` on each name |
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
| cast | `expr as T`; the type ends at the first token that cannot continue it, and the cast binds looser than any operator (`a + b as T` casts `a + b`) | inline cast (as `--[[@as T]]`) |

A type is any LuaCATS type expression: `string`, `A.B`, `T[]`, `A | B`, `T?`,
`table<K, V>`, `{ a: T, [K]: V }`, `[A, B]`, `fun(a: T): R`, `async fun(...)`,
string / integer / boolean literals, `` `T` `` (a generic captured from a string
argument), `(T)` for grouping.

### Tags with no inline form

They stay `---@` comments in `.tlua`. Measured on the tgiann script pack: every
`---@` line of its `.lua` files that starts with the tag (47,098 lines), plus
`---@type` written after code on the same line (251):

| tag | lines | in `.tlua` |
|---|---|---|
| `param` | 20,850 | inline |
| `field` | 12,187 | inline (interface member; 48 of them carry `private` / `protected`) |
| `return` | 8,876 | inline |
| `class` | 2,241 | inline (interface) |
| `type` above a `local` | 1,291 | inline |
| `type` after a `local` on its line | 225 | inline |
| `type` above a field or table-constructor field (`a.b = v`, `{ k = v }`) | 299 | inline (`v as T`; a constructor with fields of a class type stays a comment) |
| `type` above an assignment to a name (a global, or a local set again) | 165 | inline (`v as T`), as above |
| `type` above `return`, other, or after a non-`local` | 40 | comment |
| `diagnostic` | 490 | comment |
| `private` / `protected` / `package` above a function | 266 | comment |
| `alias` | 255 | inline (`type`) |
| `overload` | 73 | comment |
| `cast` | 40 | comment (`---@cast x T` retypes a variable; in `.tlua` flow narrowing, `x!` and `(e) as T` replace it) |
| `generic` | 19 | inline |
| `enum` | 18 | comment (the enum is a run-time table) |
| `meta` | 12 | comment |
| `deprecated`, `nodiscard`, `async`, `module`, other | few | comment |
| `--[[@as T]]` | 470 | inline (`as`) |

A cast is checked: `v as T` where neither `v`'s type nor `T` fits the other
is `cast-type-mismatch` (TypeScript's 2352), a constructor entry by entry,
and a literal outside a literal union too (TypeScript widens it and lets it
through). A field the constructor lacks is not reported.

A cast on a written value declares the field, as the tag above it does:
`a.b = v as T` and `{ k = v as T }` give the field `T` for later writes
(checked), for reads in the file and for importers. `a.b: T` would read as a
method call, so the type goes on the value.

The inline forms cover about 97 % of the pack's leading doc lines (45,719 of
47,098). What stays a comment is mostly typed fields, typed globals, method
visibility and `diagnostic`.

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
= {} }` would be `missing-fields` (no `buy` yet), as in TypeScript. The class
table still implements its interface, as TypeScript's `class Shop implements
Shop` does: a required `fun` member of the interface itself that neither the
constructor nor a write on the table in any file of the resource (or a file
importing it) gives is `missing-fields` on the cast. An ox_lib class (`local C =
Class('C') as C`) is checked the same way; a parent's members are checked where
the parent's class table is cast, and data fields are not asked (an instance
sets them in its constructor). A method
whose own types do not fit its member (`function Shop:buy(name: integer)`, a
`string` return) is `assign-type-mismatch`, as is any function written to a
`fun` its place gives (a typed local, `Shop.buy = function`, a table field, an
argument); `self` is left out for a `:` method, fewer parameters, wider ones
and a target ending in `...` fit. A method defined on the value that its
interface does not declare is `inject-field`, as TypeScript requires methods
to be declared, and so is any field the interface lacks: an interface is
closed in every file of the resource, not only its own. `---@class` above
`local Shop = {}` keeps working for code that prefers it.

The first `{ ... } as T` written to a `local` or a global (not a parameter)
makes it `T`'s class table in other files too, as a `---@class` above it
does: a value reached through it (an import, a global another file sets, a
table another resource gets from an export) has `T`'s members. Unlike a
`---@class` table, a write of a field `T` lacks is `inject-field` in every
file and defines nothing (a read of it is `undefined-field`), and the file does not become one of `T`'s files (its own findings stay
with the file that declares `T`); a `---@class` of the same name keeps its own
table open, as in LuaLS.

A global state table takes an interface the same way, and that is the form
to prefer over typing its fields one by one (decided 2026-12-14):

```lua
interface ClientState {
    records: table<integer, Record>, -- every record
    spawned: table<integer, Record>,
}

client = { records = {}, spawned = {} } as ClientState
```

The cast is the global's type in every file of the resource, as a `---@type
ClientState` above it is (TypeScript's `const client = {...} as ClientState`):
its reads are checked there (`client.recrods` is `undefined-field`, a wrong
`client.records[id]` is `assign-type-mismatch`), and a field or method another
file adds (`client.extra = 1`, `function client.f() end`) is `inject-field`.
As in TypeScript, `as` does not ask for every member; a `---@type` comment
above the global does (`missing-fields`). A field typed alone, with a
`---@type` above it or after it on its line (`records = {}, ---@type T`) or a
cast (`records = {} as T`), is checked too, read directly or through an
index, but the table around it stays open.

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
- **A `fun` type returns one value unless the whole type is in
  parentheses:** `cb: (fun(): A, B)`. Without them `fun(): A, b: B` in a
  parameter list, or `local f: fun(): A, g = ...`, would read the next name as
  a second return. A function head has no such limit:
  `function f(): A, B?`. `local f: fun(): A, B = g` therefore declares two
  locals, `f` and `B`; LuaCATS writers write exactly this, so
  `fun-return-local` reports a local whose name looks like a type there
  (capitalised or a built-in type name), and `migrate` (T6) writes the
  parentheses.
- **Members need no separator.** In a table type and an interface body, `,`
  and `;` between members are optional, one member per line as in a TypeScript
  interface. A keyword names a member only right before its `:` (`end:
  number`). A token that starts no member ends the body, so an unclosed `{`
  reports once.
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
- `declare` only at the start of a statement, followed by `event`, `state` or
  `export` in one of the forms of "FiveM declarations".
- `as` is a cast when it follows a complete expression on the same line and a
  type follows it on that line. `x as` ending the line, before the end of the
  file or a name or keyword (which Lua could not read after a lone `as`
  either), is a cast with its type missing: an error at `as`, and completion
  offers types there. Before anything else (`x as` newline `(y)`) it stays
  Lua, a call of `as`.
- `satisfies` is read as `as` is, and only with its type on the line.
- In a type: `keyof` before a name, `{` or `(`; `typeof` before a name on the
  same line; `readonly` before a field's key (`readonly: T` names a field);
  `v is T` and `asserts v is T` as a function's first return type, on one
  line, and not before `(` (`function f(): T is(x)` is a return type and a
  call of `is`).
- `x!` takes nil from a value on the line it ends on. `!` is no CfxLua symbol,
  so this reads no Lua differently; any other `!` is a syntax error.

Measured over corpora A-E (15,873 files, comments and strings removed):
`type` at a statement start followed by `Name =` / `Name <`: 0. `declare` and
`interface` as names: 0. `as` as a name: 26, all in two minified files of one
library, present in two corpora (a local, a parameter, an index, an operand,
`return as`), never right after a complete expression. The superset check of
phase T1 proves the rest.

## Build

- `cfx-lua-ls build <paths>` writes `x.lua` next to each `x.tlua`;
  `cfx-lua-ls watch <paths>` rebuilds on save. `fxmanifest.lua` lists the
  `.lua` files, as today.
- A file with a syntax error, or under the strict profile a type error, is not
  written: the old `.lua` stays and the build exits non-zero. Types are
  checked as the editor checks them, against the server the path is in: the
  `resources` folder next to the nearest `server.cfg` above it, so
  `@ox_lib/init.lua` and other resources' files resolve. `--root <folder>`
  (repeatable) names it instead; a path outside every root is read as a root
  of its own. The settings are those of the nearest `.luarc.json` above the
  first path, as the editor reads them. The build prints how many strict
  errors each file's `---@diagnostic` lines silence. `watch` keeps the index:
  on any change under its paths (a `.tlua`, or a `.lua` that is no build) it
  updates it, builds the saved `.tlua` at once (about a second on the phone's
  231 files), then every other `.tlua` again, as one file's types can break or
  mend another's; a change in another resource is seen after a restart.
  Files are checked and built in parallel against one index, as `check` reads
  them (the phone: 4 minutes one by one, 20 seconds now, most of it reading
  the server's resources); each file's lines print together, in order.
- Type-only statements (`type`, `interface`, `declare`) become empty
  lines. Comments are kept, those directly above such a statement too (a
  licence header is never lost); comments inside a type go with it.
- `build` re-parses what it wrote as CfxLua and writes nothing if that fails,
  so a fault of the build never reaches FiveM.
- `build` reads the file as the settings' `runtime.version` says (Lua 5.4
  when unset); `--lua 5.4|5.5` overrides it.
- A marker comment `-- built from x.tlua by cfx-lua-ls` is appended after the
  last line (no line moves). `build` refuses to overwrite an `x.lua` that lacks
  it, so a hand-written file next to a new `.tlua` is never lost. From T2 the
  workspace ignores a `.lua` that has a `.tlua` next to it, so definitions are
  not counted twice (in T1 `check` still reads the built file). Such a `.lua` reports no diagnostics, in the editor or in
  `check`: its problems are the source's.
- The language server builds a `.tlua` when the editor saves it
  (`Lua.cfx.buildOnSave`, on by default), with the build's rules, against
  the index it already holds: a file is written in milliseconds. When the
  saved file's build changed, the files whose build reads it are built
  with it: a module's importers (an export now assigned again is read
  through the table), every file of a project for its `fxmanifest.tlua`
  (the load order). Those are built without their strict errors stopping
  them, their code did not change. A saved file with errors is not
  written; the editor says so. `watch` stays for building outside an editor.
- `watch` polls the modification times of the `.tlua` and `.lua` files under its paths
  every 300 ms; point it at a resource, not a whole server. Every changed
  file, `.tlua` too, is read into the index before anything is built, so a
  file built first is checked against the new types of one built later.
- `build`, `watch` and `migrate` skip the folders the workspace scan skips:
  `node_modules`, `stream` and every dot folder (`.git`, `.claude`).
- `cfx-lua-ls meta` writes the `---@meta` files that keep a resource's types
  in a copy without its `.tlua` files (see "Meta files" below).

### Project layout (2026-12-20)

Owner request: sources apart from the built Lua. A resource folder whose
`src` folder holds `fxmanifest.tlua` is a project:

```
my-script/
  fxmanifest.lua        <- built from src/fxmanifest.tlua
  client/main.lua       <- built from src/client/main.tlua
  shared/utils.lua      <- built
  stream/, web/, data/  <- as in any resource
  src/
    fxmanifest.tlua     <- the manifest, written as today (paths name the .lua files)
    client/main.tlua
    shared/utils.tlua
```

- `src/a/b.tlua` builds to `a/b.lua` in the resource folder,
  `src/fxmanifest.tlua` to `fxmanifest.lua`; elsewhere `x.tlua` still builds
  next to itself. One function (`tlua_output` / `tlua_source`) maps the two
  ways for the build, `watch`, the editor's index, manifest checks, module
  keys and meta files.
- A module's key is where it is built (`my-script/shared/utils`), and an
  import path is relative to the importing `.tlua` inside `src`, so moving
  a resource into this layout changes no import and no built line.
- The manifest source is named `fxmanifest.tlua` on purpose: a
  `src/fxmanifest.lua` would make the scan read `src` as a resource of its
  own. It is checked as a manifest against the files it builds into, and
  built like any `.tlua` (types erased, marker line). The build writes it
  first and reads the workspace again, so a project's first build already
  knows its resource; `build src` reads the resource around it.
- The built manifest's script lists (`shared_scripts`, `client_scripts`,
  `server_scripts`) are ordered by the build: a glob (`"client/*.lua"`) is
  written out as the files it matches (the built place of each `src`
  source and the `.lua` files outside `src`), and a module is listed before
  every file importing a value from it, so the import builds to a local
  instead of a read through the module's table. Everything else keeps the
  order written (an `@resource/...` entry, a file no import orders, the
  lists themselves); in an import cycle the file written first goes first,
  which keeps every read made while loading valid. A glob's comments go with
  its first file. Write the source manifest with globs and in the order that
  reads best; a new file is listed by its glob on the next build. The built
  manifest's lines do not match the source's (one line per file). After it
  changes, `refresh` on the server.
- The built `fxmanifest.lua` and the other built files report nothing
  (their problems are the sources'). A hand-written `fxmanifest.lua` is never
  overwritten (no marker): `cfx-lua-ls migrate --project <resource>` makes
  the move, each `.tlua` to the same path under `src`, the manifest copied
  to `src/fxmanifest.tlua` and marked as its build; the built `.lua` files
  stay, unchanged (tgiann-siren-control: every `.lua` byte-identical).
- The folder name is `src`, fixed for now; another name needs a project
  setting (owner's call).
- **Escrow.** `src` must not be uploaded at all, nor be in `escrow_ignore`
  (that would ship the sources unencrypted). Portal Push already leaves
  `.tlua` files out of escrow uploads; for a project it has to leave out the
  `src` folder (`src/fxmanifest.tlua` included): a Portal Push change.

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
- A doc block binds to the functions that start on the line right after it,
  at any depth, as LuaLS binds it (`docbind.rs`, read by the types and the
  doc lints alike): a `---@param p` to the first function on that line with
  a parameter `p` (`---@param p Player` above
  `RegisterNetEvent('x', function(p)`, above `go = function(p)` in a table,
  above a call argument), a `---@return` to the first function there. A
  function that starts on a later line is not the block's; its
  `---@param` lines are `undefined-doc-param`.

What T2 built (`crates/ide/src/tlua.rs`): the seam sits at the few producers
the readers share, not at each reader.

- A type node lowers to the `DocType` the same type in a `---@type` comment
  gives (tested type by type against the comment parser).
- A statement's tags (`types::stat_tags`, the index's `Builder::stat_tags`)
  are its comment tags with its inline ones; an inline type wins over a
  comment's for the same local, parameter or return list, and the comment's
  description stays.
- A function's own annotations type it wherever it is: a callback in a call
  is checked, as a `---@param` comment right above the argument is.
- `interface` is a class `---@class (exact)` declares, `type` an alias; other
  files see them as they see comment classes. Inline return types get the
  `---@return` checks (`return-type-mismatch`, `missing-return`, ...), type
  names `undefined-doc-name` with "did you mean", `x as T` is a `T`.
- `local a, b: T`: `---@type` lists locals in order, so the lowered tag takes
  the typed locals up to the first one without a type; a typed local after
  an untyped one is not typed: `typed-after-untyped` reports it (an error,
  so the build stops rather than drop the type).
- A type name gives what it gives in a comment, in the same functions
  (`workspace/query/refs.rs`, `assist.rs`, `doc_complete.rs`): hover,
  definition, references, rename (an interface member is a class field),
  completion after `:`, `|`, `<`, `,`, `extends` and in a name. Colours:
  semantic tokens for type names, interfaces, generics, members and the
  parameters of `fun`; the editor's grammar is Lua's. Definition and a hover
  from another file are new for comment type names too (LuaLS has both).
  Generics shadow a class of their name in the whole file, not only in their
  declaration. On the name an `interface` declares the hover shows the class
  (TypeScript); on `---@class A` it shows nothing (LuaLS).
- Formatting, `codestyle-check`, `check --fix` and the generate code actions
  work on `.tlua` since T6 ("Tools (phase T6)").

`check` on `.lua` is unchanged by T2: byte-identical output on corpora A and
D. In the editor `.lua` gains two things LuaLS has: definition on a comment's
type name, and its hover when the type is declared in another file.

Gate run after each step: every error-free `.lua` of corpus D copied as
`.tlua` with `: any` on every local and parameter and `: ...` on every
function gives the plain copy's diagnostics except what `any` silences
(4,786 files; 6,570 against 6,538: 34 type diagnostics gone, 2 added by an
engine bug in field-write narrowing that a `---@param x any` in `.lua` shows
too). The editor features over the same copy (`gate` example, 9,981 files):
no panic, no bad range.

### Strict profile (phase T3)

`.tlua` files are checked under a strict profile, much like TypeScript's
`strict`:

| TypeScript | `.tlua` |
|---|---|
| `noImplicitAny` | a parameter with no type and no contextual type is an error, `_` and `...` included |
| (inferred returns) | a function that returns a value declares its return type unless a contextual `fun(...)` type gives it (`missing-return-type`): TypeScript infers it, `.tlua` asks, so every signature is written once and other files check against it |
| assignability | a value that may not fit is an error, not only one that surely does not |
| `strictNullChecks` | `T` excludes nil, `T?` includes it, and a use of `T?` needs narrowing |
| excess property checks | `inject-field` / `undefined-field` on interfaces are errors |
| object literal types | a table local with no type has its constructor's shape: a field it does not list, or a computed key when it lists none, added later is an error (`table-shape`); type it where it is made (`local map: table<string, Item> = {}`). `local list = {}` given only elements (`list[#list + 1] = v`, `list[i] = v`, `table.insert`) is an evolving array: `E[]`, E what it is given |
| exhaustiveness | an `if` chain over a literal union that misses a member and has no `else` is an error where a value must be returned; `local n: never = v` after the chain is an error while a member is left |
| `readonly` | a write to a `readonly` field (`type/readonly-write`) is an error |
| errors stop the emit | any error stops the build for that file |

**Contextual typing.** A function expression passed where a `fun(...)` type is
expected takes its parameter types from it, so callback parameters need no
annotation. This works for `lib.callback.register`, `RegisterNUICallback`, an
`fun` field of an interface and declared events.

**Built (2026-12-12).**
- The profile is a configuration `for_file` derives for each `.tlua` file:
  `cfx.strict` plus `type.checkTableShape`, and the codes TypeScript stops on
  (`TLUA_STRICT_CODES`: the type, nil, field, parameter and return checks,
  `undefined-global`, `implicit-any`) raised to errors. A code the project
  turns off or sets to `"None"` stays off. `---@tlua nostrict` on the first
  line and `"tlua.strict": false` give the file the project's configuration
  unchanged.
- `table-shape` (owner request, 2026-12-18; built 2026-12-20): a `.tlua`
  local made from a table constructor, with no `: T` or `as T`, has the
  constructor's shape as a TypeScript object literal has: `local t = {}`
  then `t.x = 1` or `t[k] = v` is an error at each write. A constructor
  with elements or computed keys is an array or map and takes more of
  them. As TypeScript's evolving array, `local t = {}` given only elements
  (`t[#t + 1] = v`, `t[i] = v` with a number `i`, `table.insert(t, v)`) is
  `E[]`, E what it is given (2026-12-20, from tgiann-phone, which fills most
  lists this way; a list also written another way is reported at every write). A
  function put in a field (`function M.f()`, `M.f = f`, `M.f = function()
  end`, or any value whose type is a function, `M.f = Other.f`) declares
  it and stays allowed: a module table's functions. The fix writes the type the
  writes give, when every value is known: `E[]` for appends,
  `table<K, V>` for computed keys, `{ a: A, b?: B }` for fields (a field the
  constructor lacks is optional); none for a table its functions are put in
  (the type would have to list them) or a local after an untyped one of its
  list. `migrate --tlua` applies these fixes after it writes the files, so
  a converted resource starts typed; `check --fix` applies them too. Luau
  instead leaves a literal table open until it leaves its scope; the owner
  asked for the TypeScript rule. On tgiann-phone (a copy outside the
  server, so library values untyped) 118 locals were typed by the fix with
  no new diagnostic; 312 writes are left for hand typing, mostly lists of
  table constructors and module tables with functions.
- `implicit-any` reports a parameter nothing types, `_` and `...` too, as
  TypeScript does (7006, 7019): `_: any`, `...: T`.
- `missing-return-type` (2026-12-16) reports a function that returns a
  value with no `): T`, `---@return`, `---@type fun(...)` or `---@overload`,
  unless it is passed or put where a `fun(...)` type is expected (a
  callback, a field of a typed table, `local f: fun(): R = function`).
  `return f()` of a function that returns nothing is an early exit, not a
  value. Its fix (editor and `check --fix`) writes the inferred list when
  every value is known and not `any`, nil as `?`, `integer` inside `number`;
  a bare `table` (a constructor) gets no fix: an interface keeps its
  fields. `check --fix` lets only this rule's fix change a `.tlua` file's
  types. Why it is asked although TypeScript infers: the per-file API reads
  another file's returns only from literals, so a written return type is what
  callers in other files and resources check against.
- Where a callback's parameters take their types: a documented function's
  `fun(...)` (optional or in a union with non-functions too: `hud?:
  fun(st)`, `__index: table|fun(t, k)`); a library function's `---@param`, or
  the `---@overload` its arguments pick, so `AddEventHandler` has one
  overload per event of docs.fivem.net's event list (`onResourceStop`,
  `playerDropped`, `entityRemoved`, `gameEventTriggered`, ...; checked
  against the docs, events the docs do not list left out) and other names
  keep the plain signature; a library generic, bound by the other arguments
  (`table.sort(list, function(a, b))` with `list: Foo[]`); the callbacks of
  natives the generator types (`CALLBACKS` in `tools/gen_natives.py`, each
  from the native's description or example: `RegisterCommand`,
  `AddStateBagChangeHandler`, `RegisterNuiCallback`,
  `AddConvarChangeListener`, `SetHttpHandler`); and a plugin's (`Plugin::callback_type`: ox_lib's
  `lib.callback.register`, whose handler takes `source: integer` on the
  server, and `lib.onCache`). A `fun(t, k)` that names parameters without
  types gives them `any`; an untyped `...` gives nothing, so the arguments of
  a net event or a `lib.callback` stay errors until they are typed: they come
  from the other side and are typed by hand (T5 types them from
  `declare event`).
- A parameter typed only by its context and then written another type
  (`args = table.concat(args, ' ')` in a `RegisterCommand` handler) is a
  `cast-local-type` error under the profile, as in TypeScript; plain `.lua`
  is silent there, as LuaLS is, with `cfx.strict` too (a common Lua idiom:
  15 such writes over corpora A-E, ox_lib's `response = json.decode(response)`
  among them).
- Hover and inlay hints do not know a file's side yet: there a server
  `lib.callback.register` handler's `source` shows untyped (less, not
  wrong).
- Measured on corpus D as typed `.tlua` (every type `any`): the profile adds
  103 diagnostics, none removed: 74 `need-check-nil` (a library call that may
  give nil, `tonumber(s)`, used straight away: `strictNullChecks`), 21
  `implicit-any`, all in the trial files, 6 `param-type-mismatch`, 1
  `assign-type-mismatch`, 1 `cast-local-type`. Corpora A and D as `.lua`:
  one diagnostic more on A (`tgiann-supplyruns`, a callback in an optional
  `fun?` field now typed from it, as LuaLS does), D unchanged but its trial
  files; `check` on D as fast as before (35-38 s both).
- Trial run (the three trial scripts in `.tlua`, strict): 31 findings before
  contextual typing, 12 after, all `implicit-any`: 8 arguments from the other
  side (7 net event parameters, 1 `lib.callback.register` argument) and 2
  framework events (`esx:playerLoaded`, `QBCore:Server:PlayerLoaded`), all
  T5 material; 2 from an inference gap: `vehicleState`, a global another
  file sets to `VehicleStateManager:new()`, is untyped where LuaLS types it.
  The inference now types `Class:new()` (ROADMAP, "generics of another
  file"); the global's value goes through the index, which does not tell a
  `:` call from a `.` one yet (Open gaps).

### FiveM declarations (phase T5)

TypeScript knows nothing about events, exports or state bags. `.tlua` declares
them once, in any `.tlua` file of the workspace (a shared file is the natural
place); the declarations are type-only and are erased to empty lines:

```lua
declare event 'shop:buy'(item: string, amount: integer)
declare state player.job: { name: string, grade: integer }
declare state global.weather: string
declare export 'tgiann-shop'.getPrice(item: string): number
declare global config: PhoneConfig
```

- **Syntax.** `declare` is a word only at the start of a statement and only in
  `.tlua`, followed by `event` and a string and `(`, `state` and `bag.key`, or
  `export` and a string, `.` and a name. Anything else stays Lua (`declare(x)`,
  `declare 'x'`, `declare state = 1`). An event takes a parameter list as a `fun`
  type does (optional parameters, `...`) and no return: a net event returns
  nothing to its sender. A state names its bag: `player` (`Player(src).state`,
  `LocalPlayer.state`), `entity` (`Entity(e).state`) or `global`
  (`GlobalState`); another bag name is a syntax error.
- **Where they are seen.** In every file of the workspace, `.lua` too: a
  declaration is a doc, as a `---@class` of another file is, and so are the
  classes it names (a sender of `declare event 'x'(item: Item)` need not
  name `Item` for `missing-fields`). A name declared twice with different
  types is an error at each declaration (`declaration-conflict`) and
  neither is used, rather than one picked by load order.
- **Events.**
  - The name is a string literal or a local given one and never assigned
    again (`local addEvent = 'shop:add'`, then `TriggerClientEvent(addEvent,
    -1, data)`).
  - The handler of `RegisterNetEvent` / `AddEventHandler` /
    `RegisterServerEvent` takes its parameter types from the declaration,
    so it needs no annotation (no `implicit-any`).
  - The values a `TriggerServerEvent`, `TriggerClientEvent`, `TriggerEvent`
    or a latent trigger sends are checked as a call's arguments against the
    declaration (`param-type-mismatch`, `tostring(id)` sent for `integer`
    included); too many or too few are `fivem/event-argument-count` and
    `fivem/event-missing-arguments`, as with handlers found in the
    workspace. The declaration wins over the handlers: it is checked even
    when no handler is in the workspace (another resource, another server).
    A client still sends anything: a server handler keeps its own checks.
  - Under the strict profile an event name in a namespace that has
    declarations but is not one of them is an error (`undeclared-event`,
    with the closest declared name): `'shop:byu'` when `shop:` events are
    declared. A namespace with no declarations is left alone, so framework
    events (`esx:playerLoaded`) need none. A name declared twice is left to
    `declaration-conflict`.
  - Hover on an event name shows its declaration; go to definition goes to
    it first.
- **States.** A read (`Player(src).state.job`, `GlobalState.weather`) has the
  declared type; a write and `:set('job', v, true)` are checked against it.
  A field of the declared shape read straight from the bag is checked
  (`state.job.grade`); one read through a local holding the shape is not, as
  any shape a call gives is not (conservative, the same as before T5).
- **Exports.** `exports['tgiann-shop']:getPrice(x)` is checked against the
  declaration (arguments, return type), which wins over the function the
  workspace finds. `fivem/unknown-export` is unchanged: when the resource is
  in the workspace and has no such export the call really fails at run time,
  declared or not.
- **Globals (2026-12-20).** A `.tlua` file is a module and sets no globals
  (`module-global`, an error: `X = v`, `function X()`, `_G.X = v`; the first
  write of a name offers "Make `X` local"). A global that other code reads
  by name, such as the `config` a library file loaded into the resource
  reads, is named by `declare global name: T`: the files of the declaring
  file's resource (one Lua state) may then write it, every write is checked
  against `T` (`assign-type-mismatch`) and every read has type `T`, as a
  `---@type` above its definition gives it. Another resource's files do not
  see it. Declared twice with different types is `declaration-conflict`.
  Plain `.lua` files keep their globals. Teal's `global` and TypeScript's
  `declare global` are the models; a Lua 5.5 `global` declaration is
  accepted as on purpose.
- **Handlers.** A field of a handler's parameter typed by the declaration
  (`function(item) print(item.nope) end`) is checked against its interface,
  in `.lua` files too.
- **Not covered.** A library's callbacks (`exports.ox_target:addLocalEntity`
  options' `canInteract` / `onSelect`, `lib.addCommand`) are not events: their
  parameters are typed by the library's docs or by hand. Net event
  parameters a handler annotates itself keep its own types.
- **Trial (2026-12-13).** The three trial scripts declare their net
  events (`tgiann-exit-sleeping` 7, `tgiann-ped-scale` 1,
  `tgiann-siren-control` 1); each builds to the same `.lua` but the erased
  lines (no code line added) and starts on a test server with no script error;
  in game, a logout and login wrote and deleted exit-sleeping's row. Errors
  injected in copies, all found: a string for `integer` from the client, a
  `tostring(id)` sent through the local holding the event name, a
  misspelt name in that local, a missing argument, a misspelt literal name
  (exit-sleeping); `'danger'` for the notify type (ped-scale); a table for
  the state value (siren-control).

## Tools (phase T6)

### Migration

`cfx-lua-ls migrate [--dry-run] <file-or-folder>...` turns a `.lua` file's
`---@` comments into inline types: it writes `x.tlua` next to `x.lua` and
rewrites `x.lua` as that file's build (with the marker line, so `build`
owns it from then on). `--dry-run` writes nothing and prints the same summary.

- **What moves inline.** `---@param` (`a: T`, `a?: T`), `---@return` (all of a
  function's returns or none, as their order is their meaning), `---@generic`
  (one `<...>` list for all of a function's generic lines), `---@type` on a
  one-name `local`, the block above a call with one function argument
  (`exports('x', function(a) end)`, bound to that function as the checker
  binds it), and a one-line `---@alias` with a plain name at statement
  level (`type Name<T> = T`). A type is written as the comment wrote it when
  the inline grammar reads that text as the same type, else as the checker
  shows it; a function type in a list, or one with several returns, is put in
  parentheses.
- **What stays a comment.** A tag with a description (on its line or the next
  `---` line), `---@class` / `---@field` / `---@overload` and the other tags
  with no inline form, an alias with members (`---|`) or a dotted name, a name
  with two `---@param` lines, `---@generic` lines while a line that stays a
  comment names one of their names, tags inside an expression (a table field,
  a call argument), and any type the inline grammar would read differently.
- **The file.** `---@tlua nostrict` is put on the first line (after a BOM):
  migrated code is checked as it was before, and strict is turned on file by
  file. A `---@meta` line after it still makes the file a meta file.
- **Left alone.** Manifests, escrow files, files that already have a `.tlua`,
  built files, and files with syntax errors.
- **The check.** Each result must parse as `.tlua` without errors and its
  build must have the original's tokens (comments aside); a file that fails
  is not written ("not valid .tlua; please report this file", exit code 1).
  `crates/ide/examples/migrate_probe.rs` prints why for one file.

**Finishing a `.tlua` file.** `migrate --tlua <file-or-folder>...` takes only
`.tlua` files and rewrites them in place (no `.lua` is touched; build them
afterwards):

- A tag with a description moves inline too, and its description becomes doc
  text in the same block, written like the block's other text lines:
  `` ---`ref`: profile id or handle. `` for a parameter, ``---Returns `ok`,
  `err` (an error lang key).`` for the returns (names, then each tag's
  description), `---every id seen.` for a `---@type` on a local.
- A tag the code already types inline is dropped (the inline type wins, as it
  does in checking).
- `---@type T` after a table field or a one-name `local` on its line
  (`records = {}, ---@type T desc`) becomes `records = {} as T, -- desc` /
  `local x: T = v -- desc`, under the rules of the tag above it.
- `e --[[@as T]]` becomes `e as T` (`as const` too): the comment casts the
  outermost expression that ends right before it, which is what `as` casts.
  An operand of a larger expression (`a --[[@as T]] + 1`) keeps its comment:
  the parentheses it would need change the built tokens. A written cast is
  checked (`cast-type-mismatch`, `undefined-doc-name`), a comment one is not,
  so converting can surface a wrong type that was there.
- A free-standing `---@class` (a blank line or the end after its block) with
  only `---@field` lines becomes an `interface` (`extends` for its parents,
  `name?:`, `[K]:`, `private` / `protected`, a field's description as a `---`
  line above its member; a keyword is a member name there). This closes it:
  an interface is exact, so a field another file writes that it lacks is
  `inject-field`. A `(partial)` class and one with a `package` field stay.
- A class on a table (`---@class X` above `local X = {}` or `X = {}` at the
  top of the file, an ox_lib `Class("X")` / `Class("X", Parent)`) becomes an
  `interface X` the table is cast to (`local X = {} as X`), as TypeScript
  writes a class's shape. Its members, in this order: the values written on
  the table (`X.MAX = 20` is `MAX: integer`; a cast, a function's
  signature, a typed local or a literal gives the type), its `---@field`s,
  then the functions written on it (`function X:m(a: A): R` is `m: fun(self:
  X, a: A): R`; a `self.x = v` in a method is a value too) in every file of
  the resource: by name for a global, through
  `import { X }` for an export. A member a parent in the same files already
  has is not declared again. A class whose writes it cannot all type stays a
  `---@class` and is printed with why: an untyped parameter, a function
  that returns a value without its return type, a value it cannot type,
  `X[k] =`, `X.a.b =` for a member it lacks, the same function written
  twice, a write from a `.lua` file or through `import * as`, a table built
  with fields, a class inside a block, values of different types (every
  write types the member: `integer` with `number` is `number`, a `nil`
  makes it optional), a required `fun` field nothing writes on the table
  (set on instances, the class table would lack it), a file of the
  resource it cannot read (any class: a write in it is not seen, so fix
  the syntax error first). A parameter's annotation types a value written
  from it (`self.n = n` with `n: integer`; `s?: string` gives `string?`),
  and `T?` with `T` or `nil` is one optional member `x?: T`.
- A fun with several returns inside another type is written in parentheses
  (`table<K, (fun(): A, B)>`); an interface member keeps its tag's type text.
- A one-line `---@alias X T text` becomes `type X = T` with `---text.` above.
- A `---@type T` above a table constructor field (`{ k = v }`) or an
  assignment (`a.b = v`, `G = v`) becomes `v as T`. A constructor with fields
  keeps the tag unless `T` is a map or a list and no entry is a table: the
  tag also asks the constructor for every required field of `T`, a cast does
  not.
- The check: the file's build has the same tokens before and after.

Measured 2026-12-13 on corpora A-E (3,738 files with tags, 45,388 tags
inline, 14,481 kept as comments, 182 files with syntax errors skipped): 0
files fail the check. On copies of B-E migrated for real, `check` gives the
same diagnostics before and after (lines aside) in all four (B 30,327, C
24,985, D 6,625, E 4,348 lines), and every migrated file builds.

### Formatting

A `.tlua` file is formatted as Lua with its type syntax kept as written
(`cfx_lua_fmt::format_tlua`, `crates/fmt/src/tlua.rs`): each type span is
replaced, the text is formatted with the `.lua` formatter, and the spans are
put back.

- A one-line `: T` or `<T>` right after a name is replaced by `_`s that make
  the name as wide as name and type together, so `=`, trailing comments and
  continued parameter lists align as they would with the type there. Any other
  span becomes a block comment with the span's line breaks, as wide as the
  span where the span is the wider. `export` is taken out and put back before
  the same `function` / `local`.
- An annotation and a generic list stay glued to the name before them
  (`x: T`, `f<T>(`); a cast or a type statement gets one space before it.
- The result must parse as `.tlua`, build to the tokens the source builds to,
  and keep every type span's text (spaces aside), or the file is left alone.
  A type statement or a cast that ends a statement right before a `(` is left
  alone too (the build puts a `;` there).
- Range formatting works the same way; the lines are counted as LSP counts
  them (`\r\n`, `\n`, a lone `\r`).
- `codestyle-check` reports what the formatter would change in the Lua, at the
  source's offsets, and nothing inside a type or at its glued edges.
- Like the `.lua` formatter (and LuaLS's), a line it breaks lazily may change
  again on a second run; the type text only makes some lines long enough to
  reach that.

### Fixes and code actions

- `check --fix` applies fixes to `.tlua` files: the rules that offer fixes skip
  type syntax, and a result that no longer parses or whose types changed is
  not written.
- "Add types" on a function header writes the inferred types inline, after
  each parameter that has none and after the parameter list when it has no
  return type; nothing when a type has no inline form.
- "Generate interface" on a table constructor writes an `interface` above it
  and types the local (`local shop: Shop = {...}`; a global's table is cast,
  `Shop = {...} as Shop`).
- "Add `m` to interface `Shop`" on `inject-field` when the interface is in the
  file: a method's member is typed from its header (`buy: fun(self: Shop, n:
  integer): boolean`, `any` for a parameter with no type), a field's from the
  value written.
- "Add the missing members of `Item`" on `{...} as Item` (a code action, as a
  cast reports nothing) and on `missing-fields` for a typed local: each
  required member the constructor lacks, the interface's own and its parents'
  in the file, with a value to replace (`''`, `0`, `false`, `{}`, a literal
  type's value, else `nil`). Nothing when the interface or a parent is
  declared in another file.

### Meta files

`cfx-lua-ls meta <folder>...` writes, for each resource with `.tlua` files,
`types/x.d.lua` for each `x.tlua` that declares something (paths from the
resource folder): a LuaCATS `---@meta` file with
- its interfaces (as `---@class (exact)`) and `type`s (as `---@alias`);
- the global functions it defines (`function F(...)`, `function T:m(...)`,
  `F = function(...)`) with their `---@param` / `---@return` lines, and the
  other globals it sets with the type they get (`---@type T`, none when
  nothing is known);
- the exports it registers: a function's as `exports('buy', function(item,
  amount) end)` under its doc lines, another value's with its type; a file
  that computes export names gets an export with a computed name too, so
  the list stays incomplete as it is with the sources;
- its `declare` statements, as `---@tlua declare ...` lines LuaLS skips.

They are the `.d.ts` of `.tlua`: they go with a copy that has no `.tlua`
files, such as an escrow upload, and keep its types for the code that uses
it. Asset Escrow encrypts every Lua file `escrow_ignore` does not name, so the
manifest needs `escrow_ignore { 'types/**' }`; `meta` says so when it is
missing.

- An escrowed `x.lua` with a `types/x.d.lua` that `meta` wrote is read as that
  file: it keeps its place in the manifest (its side, its load order), so
  other resources get the same diagnostics on its exports and globals as
  with the sources (`export-wrong-side` included, where an escrow file
  otherwise makes the export list incomplete), and its own open files the
  same on its globals, and its `declare` statements hold. Hover shows the
  types; go to definition and references open the meta file; a rename
  edits neither the escrowed script nor its meta file (run `meta` again).
- Next to an open `x.lua` or the `x.tlua` the meta file is skipped: they
  stand for it, so nothing counts twice.
- The second line marks the files `meta` writes; a run removes the ones it
  wrote earlier that no `.tlua` gives any more, and leaves other files in
  `types/` alone. It refuses a resource whose manifest would load `types/`
  (FiveM would run the meta file).
- LuaLS reads them as meta files too (the exports as calls it does not type).

### Editor grammar

The VS Code extension colours `.tlua` with `tlua/tlua.tmLanguage.json`, on top
of the Lua grammar: `export`, `type` statements, `interface` blocks, `declare`,
`import`, generic lists, annotations on locals, parameters and returns, and
casts. `npm run test:grammar` (`tlua/grammar.test.mjs`) tokenizes samples with
the real TextMate engine and checks each type span's scopes.

### Explorer

The build writes `x.lua` next to `x.tlua` (the manifest, Portal Push's escrow
filter and runtime line numbers depend on it), so the extension hides the
pair instead of moving it: its `configurationDefaults` turn on
`explorer.fileNesting` with `*.tlua` -> `${capture}.lua`, collapsed. VS Code
merges an object default into its own, so its other nesting patterns stay. A
user setting overrides any of the three.

## Modules (phase T4)

`import` / `export` as in TypeScript, resolved by the build: nothing is loaded
at run time, so it works in escrow, which `require` (ox_lib,
`cfxlua-require`) cannot: those read the module with `LoadResourceFile` and
compile it with `load`, and escrowed files allow neither.

```lua
-- shared/utils.tlua
export interface Item { name: string, price: number }
export function getPrice(item: Item): number return item.price end
export local TAX = 0.18

-- client/shop.tlua
import { getPrice, Item, TAX } from '../shared/utils'
import * as utils from '../shared/utils'
```

- **Each module stays its own `.lua`**, listed in `fxmanifest.lua` as today, so
  escrow encrypts it and FiveM loads it like any script. Bundling modules into
  the files that import them was rejected: lines would move, and five
  importers would get five copies with five states. A module runs once and is
  shared, as in TypeScript.
- **`export`** writes, at the end of the module's last line (no line moves), the
  exported values into a table private to the resource (one Lua state per
  resource and side, so a global table is private). Exported types are
  erased.
- **`import { a }`** becomes `local a = <module table>.a` on the same line. A
  call through it is a call of a local, the fastest access in Lua; today's
  sharing through globals (`Utils.f()`) costs a global and a field read per
  call, `lib.require` a local and a field read. `import * as m` takes one local.
- **Live exports.** A local copy keeps the value it had at import time. An
  export the module assigns again after its first value (`count = count + 1`)
  is read from the module table at every use instead, so importers see the new
  value (TypeScript's live bindings): the import keeps that table in a local
  (`local __utils = __tlua['res/shared/utils']`) and a use reads one field of
  it (`__utils.count`), what a global costs. Changing a table's contents needs
  nothing: tables are references.
- **Checks by the build:**
  - a module loads before every file that reads its values while loading,
    by the order of `fxmanifest.lua` (`fivem/load-order` reads it already).
    A module that loads later (an import cycle is one) may be imported when
    its values are read only inside functions: they run after every file
    has loaded, and the build reads them through the module table at each
    use, as TypeScript's live bindings of a cycle. The import makes that
    table when the module has not loaded yet (the module fills the same one)
    and keeps it in a local, so a use is one field read, what a global costs;
    a manifest that lists modules before their importers turns those reads
    into locals;
  - a client file imports nothing that only the server loads, and the reverse;
  - the 200-locals limit of a file's main chunk: past it, the build says so
    and points at `import * as`.
- **Privacy (checked 2026-12-20, owner question).** `export` is not FiveM's
  `exports`: it writes into `__tlua`, a global of the resource's own Lua
  state (one per resource and side), which no other resource can read. A
  module is therefore private to its resource, as a file of a TypeScript
  package is to the package; only a call of FiveM's `exports('name', fn)`
  opens a function to other resources, and `.tlua` changes nothing there.
  Escrow keeps working: the registry is built into the `.lua` files, nothing
  is loaded at run time.
- **Other resources.** Each resource is its own Lua state, so a module cannot
  be shared across resources: a resource reaches another's functions
  through `exports['res']`, typed by `declare export` (T5).
- Plain `.lua` files export nothing; sharing through globals keeps working,
  and `lib.require` stays an ordinary function.

### T4 decisions (2026-12-13)

- **Types stay resource-wide.** An `interface` or `type` is seen by every file
  of the resource, as a `---@class` is; `export interface` / `export type` are
  accepted and mean the same, and a type named in an `import` is erased.
  Gating types behind `export` would change what T2 and T3 check and buys
  nothing a Lua resource needs.
- **Syntax.** `import { a, b as c } from 'path'` and `import * as m from
  'path'`: `from` and the string must be on the line the `}` or the name ends,
  as `as` must; otherwise the words stay Lua (`import {a}` / `from 'x'` is two
  calls in Lua). `export` stands before `function`, `local`, `interface` or
  `type` at the start of a statement. The path is relative to the importing
  file (`./x`, `../shared/utils`), without extension, and names a `.tlua` file
  of the same resource in its exact case: `./Utils` does not find
  `utils.tlua`, on Windows as on a Linux server.
- **What the build writes.** The registry is the global table `__tlua`, one
  per Lua state; a module's key is its resource's name and its path there
  without extension (`shop/shared/utils`), so a resource that also loads
  another one's file through an `@res/file` entry keeps the two apart.
  - A module's line 1 starts with `local __tlua_m = {} __tlua = __tlua or {}
    __tlua['shop/shared/utils'] = __tlua_m; ` (line 1's columns move, no line
    does). It goes after a BOM and a `#!` line, which Lua reads only at the
    very start, and before any comment there: a `---@` block keeps describing
    the code under it (LuaLS binds a doc comment after code on its line to
    the next statement, probed). A `'` or `\` in the key is escaped.
  - `export function f` builds to `local function f`; `export local` and
    `export local function` drop the word. After the statement that declares an export, and after every
    statement that assigns it again (found by name resolution, so a shadowing
    local is left alone), the build appends ` __tlua_m.f = f` on the same
    line. A module table therefore always holds the current value: live
    exports need nothing more. `x += 1` is an assignment too.
  - `import { a, b as c } from 'x'` builds to `local a, c =
    __tlua['x'].a, __tlua['x'].b;` on its line (an import that takes no local
    leaves `;`); an imported export that its
    module assigns again is read through the table at each use (`a` builds to
    `__tlua['x'].a`), and so is not in the `local`. `import * as m` builds to
    `local m = __tlua['x'];`. An import written over several lines keeps them
    (the `local` stands on the first, the rest stay empty), and a type named in
    an import takes no local.
  - An imported name is read-only: writing it (`=` or `+=`) is an error, as
    in TypeScript.
- **What the editor and the build report** (all errors, `docs/RULES.md`):
  `import-not-found` (no such module, no such export, a type read as a
  value), `readonly-import`, `misplaced-export` (`export` or `import` inside a
  function or block, `export function M.f`), `import-order` (a module not
  loaded on a side the file runs on, or loaded after it while the file
  reads it as it loads) and `too-many-locals` (Lua's 200 in the main chunk). The editor reads a
  module as it has it open and checks every importer again when a module's
  exports change; the build refuses the file on any of them, whatever
  `---@diagnostic` says, as its output would not run.
- **Imported types.** An imported value has the type its module gives it: a
  function its signature, a local its type. A type import needs no `import`
  at all (types are resource-wide), and one used only in type positions is
  not an unused local.
  An export built from what the module itself imports (`export local V =
  make()` with `make` imported, or `C:new()` inherited from a library class)
  is unknown to its importers for now, though
  the module types it (ROADMAP, Open gaps); naming its type
  (`export local V: integer = make()`) carries it.
- **Erasure invariant, restated for T4.** Every token that stays keeps its
  line; the output's tree is the input's minus the type nodes, with these
  rewrites only: `export` deleted (or `function` given `local` in its place),
  an import statement replaced by its `local`, the appended ` __tlua_m.x = x`
  writes, line 1's prefix, and imported reads of live exports through the
  table. Fixtures compare exactly that.

## TypeScript parity

The owner's goal (2026-12-14): `.tlua` and plain Lua typing work like
TypeScript, with every TypeScript feature that fits Lua. Rows: each page of
the handbook (its Type Manipulation pages one by one, the type features of
the others) and each flag `strict` turns on (the list of the tsconfig
reference, read 2026-12-14). Status: **built**;
**open** (planned, not built yet); **out** (with the reason). The `.lua`
column is the `---@` spelling; LuaLS and EmmyLua were checked for one first
(EmmyLua has `A & B` and `---@cast x -nil`; neither has `keyof`, indexed
access, utility types, type predicates or `satisfies`).

| TypeScript | `.tlua` | `.lua` | status |
|---|---|---|---|
| primitives, arrays, `any`, optional / rest parameters | `x: T[]`, `a?: T`, `...: T` | `---@param`, `---@type` | built |
| object types, optional properties, index signatures, tuples | `{ a?: T, [K]: V }`, `[A, B]` | the same in `---@type` | built |
| unions, literal types, type aliases, interfaces, `extends` | `type`, `interface` | `---@alias`, `---@class` | built |
| generic functions, constraints, generic interfaces and aliases | `<T: C>` | `---@generic T: C` | built |
| `as` casts | `x as T` | `--[[@as T]]`, `---@cast` | built |
| narrowing: `typeof` (`type(x)`), truthiness, equality, discriminated unions, `assert` | | | built |
| exhaustiveness | `missing-return` names the unhandled member | | built |
| `private` / `protected` | `private x: T` | `---@field private x T` | built |
| `noImplicitAny`, `strictNullChecks`, excess property checks | strict profile | `cfx.strict` | built |
| `noImplicitThis` | | | built: `self` is a parameter of `:` methods only; elsewhere it is an undefined global (`undefined-global`, an error under the strict profile) |
| `strictFunctionTypes` | | | built in part: a callback whose parameter type is unrelated (`fun(x: string)` for `fun(x: number)`) is a mismatch; one with a narrower parameter (`fun(x: integer)` for `fun(x: number)`) is accepted, as LuaLS does |
| `useUnknownInCatchVariables` | | | out: the error value of `pcall` is `any` in LuaLS's library; typing it `unknown` would report every existing use of `err` |
| `alwaysStrict`, `strictBuiltinIteratorReturn` | | | out: JavaScript's sloppy mode and iterator protocol have no Lua counterpart |
| function overloads | `---@overload fun(...)` (a comment) | `---@overload` | built: a call takes the parameters and the return type of the overload its arguments pick |
| `never`, `void` | `: never`, `: void` | `---@return never`, `---@return void` | built: only `never` fits a `never` (what an exhaustive check leaves is not reported), and a function declared `void` returns no value (`return-type-mismatch`); a function type returning `void` (`fun(): void`, a `---@type fun(): void` value) takes a function that returns anything, as in TypeScript |
| contextual typing of callbacks | | | built |
| `this` parameter | `self` | `---@param self T` | built |
| intersection `A & B` | `A & B` | `---@type A & B` | built: the fields of both, a field in both gets the narrower type |
| `keyof T` | `keyof T` | `---@type keyof T` | built: the union of `T`'s field names |
| indexed access `T['k']`, `T[K]` | `T['k']` (`[` on the type's line) | `---@type T['k']` (no space before `[`) | built |
| utility types `Partial`, `Required`, `Readonly`, `Pick`, `Omit`, `Record`, `Exclude`, `Extract`, `NonNullable`, `ReturnType`, `Parameters` | `Partial<T>` | `---@type Partial<T>` | built; a class or alias of the same name wins; `Readonly<T>` makes every field `readonly` |
| non-null assertion `x!` | `x!` (on the line the value ends on) | `---@cast x -?` | built: the value's type without `nil`; the build drops the `!` (no Lua symbol, so no `.lua` reads differently) |
| `satisfies T` | `v satisfies T` | none (a `---@type` local checks the same) | built: `v` is checked against `T` (a table field by field, a function as a callback typed by `T`) and keeps its own type |
| `readonly` members | `readonly x: T` (interfaces, table types) | `---@type { readonly x: T }`, `Readonly<T>`; no `---@field` spelling (neither LuaLS nor EmmyLua has one, and `---@field readonly T desc` already names a field `readonly`) | built: `type/readonly-write` on a write (an error under the strict profile); the function that makes the table fills it (a local of that function set to `setmetatable(...)`, or to a table constructor that does not set the field, typed or not). `meta` writes an interface's `readonly` field as a plain `---@field` |
| type predicates `v is T` | `(v: any): v is T` (any parameter) | `---@return TypeGuard<T>` (EmmyLua's, of the first parameter) | built: a call tested in a condition narrows the argument to `T` when true; when false, `v is T` takes `T` away (TypeScript) and `TypeGuard<T>` leaves it (EmmyLua narrows only the true branch). Without one, the guard is still inferred from a one-`return` body. `meta` writes `v is T` of the first parameter as `TypeGuard<T>`, of a later one as `boolean` |
| `asserts v is T` | `(v: any): asserts v is T` | none (neither LuaLS nor EmmyLua has one) | built: after a call statement the argument is a `T`; the function needs no `return`. `asserts v` alone is not read (`: asserts x` stays a return type and a body). `meta` writes it as `---@return nil` |
| generic parameter defaults `<T = D>` | | | out: a default applies to a type argument left out, and Lua has none to leave out: calls take no type arguments (`f<string>(x)` is a comparison) and a generic class is written with its arguments (`Box<string>`; a bare `Box` reads as `Box<any>`). Neither LuaLS nor EmmyLua has a spelling |
| `typeof x` in a type | `typeof x`, `typeof Config.sub` | `---@type typeof x` (ours: neither LuaLS nor EmmyLua has one) | built: a local of the file's top level (its doc type, else a table constructor as its shape with widened fields), a global the file writes, or a global another file types (`---@type`, a cast, `as const`); another file's untyped global gives no type (no finding), as everywhere. A function (`local function f`, `function F`, `local f = function`) gives its signature, so `ReturnType<typeof f>` works. A local or local function read only by `typeof` (in a type or a `---@` comment) is not unused. A rename of the local does not edit the `typeof` |
| `as const` | `v as const` | `v --[[@as const]]` (ours) | built: a table constructor becomes a shape of `readonly` fields with literal types (a list a tuple), so `(typeof Kinds)[keyof typeof Kinds]` is the union of its values. Other files and `meta` see a global's shape when every value in it is a literal (`-1` is one; a fractional number is `number`; a positional value next to named ones is `[n]`) |
| `const` type parameters | | | out: they only keep literals of an argument when the type is inferred; `as const` at the value does the same |
| call signatures, `object`, `Function` | `fun(a: T): R` | the same | built (`table` and `function` are the `object` and `Function`) |
| construct signatures `new (...)` | | | out: Lua has no `new`; a constructor is a function returning the type |
| `readonly T[]`, readonly tuples | | | out: `table.insert` and `table.remove` take any table, so only `t[i] = v` could be held back; `Readonly<T>` covers named fields |
| `unknown` used without narrowing | | | out: `unknown` is LuaLS's name for a type the engine could not infer; a declared `unknown` cannot be told from one, so TypeScript's rule would report every value whose type is not known. Strict's `no-unknown` and `any` cover the use |
| `noUncheckedIndexedAccess` | `"cfx.noUncheckedIndexedAccess": true` | the same | built (an option of its own, off by default, as in TypeScript where `strict` does not turn it on) |
| mapped types, conditional types, `infer`, template literal types, `Uppercase` and the other intrinsic string types | | | out: they compute types from types; neither LuaLS nor EmmyLua can spell them, and the utility types above cover the common uses |
| explicit type arguments `f<string>(x)` | | | out: `f < string > (x)` is valid Lua (two comparisons) |
| enums, `const enum` | | | out: they emit run-time code; `---@enum` stays a comment |
| classes, constructors, `abstract`, accessors, `implements` | | | out: Lua has tables, not classes; interfaces cover the type side |
| `in` / `instanceof` narrowing | | | out: no Lua operator; `type()` and field tests are the Lua forms |
| `Promise`, `Awaited`, `bigint`, `symbol`, `using`, decorators | | | out: no Lua counterpart (`async fun` covers coroutines) |
| `strictBindCallApply`, `strictPropertyInitialization`, `noImplicitOverride` | | | out: no `bind`, constructors or `override` in Lua |
| namespaces, declaration merging, triple-slash directives | | | out: `import` / `export` and the workspace index cover them |

How the operators work: `A & B`, `keyof T` and `T['k']` are kept as a
`DocType::Generic` under a name no doc can write (`@and`, `@keyof`,
`@index`), and the utility types under their own names; the engine expands
each to a table shape, a union or a field's type where an operand is known
(`types.rs` `type_op`), and leaves it unsure (no finding) where not. `missing-fields`
on such a shape is a strict-profile check, as for any `{ a: T }` shape.

## Invariants and checks

- **Superset (T1).** Every `.lua` of corpora A-E read as `.tlua` gets no syntax
  error it did not have as `.lua` and builds to itself byte for byte, marker
  aside. This is parse and erase only, with the checker off: an untyped file
  fails the strict profile (see "Open decisions").
- **Erasure (T1).** Hand-written fixtures: the output parses as CfxLua with no
  errors; every surviving token keeps its line; the output's syntax tree is
  the input's minus the type nodes (plus the `;` of "Same parse"), so a
  newline-call cannot slip in.
- **Equivalence (T2).** A `.tlua` fixture and the same code with `---@`
  comments give the same diagnostics, hovers and completions, parameters of
  function expressions in call arguments and table fields included.
- **Migration (T6).** `cfx-lua-ls migrate` turns `---@` comments into inline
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
| T4 | `import` / `export` (see "Modules") | build tests: lines kept, load order, cycles, sides, live exports; a trial script split into modules runs in game |
| T5 | `declare event` / `state` / `export` | rule tests, trial set run |
| T6 | `---@meta` emit, `migrate`, VS Code grammar, formatter | migration check, formatter corpus check |

## Decisions (owner, 2026-12-12)

- **Interfaces work as in TypeScript.** `interface` is exact; a method is
  declared in the interface and its definition (`function Shop:buy`) is
  checked against it. A method the interface lacks is an error.
- **Untyped Lua is usable.** A value from Lua code with no `---@` type
  (framework code, other resources, plain `.lua` files) is `any` under the
  strict profile: it can be passed and assigned anywhere, as TypeScript treats
  untyped JavaScript. Without this a `.tlua` file could not work with the plain
  Lua around it.
- **Strict can be turned off** per project (configuration) and per file.
- **`---@diagnostic` silences strict errors**, as it silences any other
  diagnostic.
- **Turning strict off.** Per project: `"tlua.strict": false` in
  `.luarc.json`. Per file: `---@tlua nostrict` on the first line. A `.tlua`
  file with strict off is checked as a `.lua` file is today (warnings), and
  its build stops on syntax errors only.
- **Expected errors.** Besides `---@diagnostic`, `---@diagnostic expect-error`
  (TypeScript's `@ts-expect-error`) silences the next line and is itself an
  error when that line has nothing to silence, so a stale suppression shows.
  The build prints how many strict errors each file silences.
- **Less double writing.** Quick fixes in T6: "add this method to the
  interface" on a method the interface lacks, and "add the missing members" on
  a value cast to an interface.
- **Distribution.** `.tlua` sources never go into an escrow upload: FiveM
  cannot encrypt them, and shipping them would hand out the source escrow
  exists to protect. Escrow uploads carry the built `.lua` only. Open-source
  copies carry both. Every tgiann script with `.tlua` files has a
  `.vscode/extensions.json` that recommends the cfx-lua-ls extension. (Portal
  Push has to filter `.tlua` out of escrow uploads; that change belongs to
  Portal Push, not this repo.)
- Run-time sugar (`??`, default parameters, interpolation) is out of v1; it
  breaks "erasable only" and needs its own design if wanted later.
