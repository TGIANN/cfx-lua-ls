# Lint rules

The diagnostics `cfx-lua-ls check`, the language server and the MCP server
report, beyond syntax errors. The list and default levels are the `RULES` table
in `crates/ide/src/lint/mod.rs`; the one-line descriptions (`lint/docs.rs`) are
what SARIF output and the MCP `rules` tool show. Rules that improve code
structure are **on by default** (owner decision). Every rule can be turned off or
re-levelled in `.luarc.json` / `Lua.diagnostics` (`disable`, `severity`,
`globals`), and per line with `---@diagnostic disable-next-line: <code>`.

Sources for the rules beyond LuaLS: Manason/effective-fivem-lua, cfx forum "Best
practice: improve your resource performance" (t/105509), ESX docs "Coding
practices", electron-services "optimization", pityus.net "FiveM Lua performance
optimization", docs.fivem.net "Server security" (developers/server-security) and
"Sandbox" (developers/sandbox), FiveM's Lua `scheduler.lua`, the ox_lib API
(v3.39, read for API facts only), Roberto Ierusalimschy "Lua Performance Tips"
(Lua Programming Gems; Lua 5.1 numbers, the ratios matter).

Level: E error, W warning, I information, H hint. Fix: the quick fix that
`check --fix`, the editor and the MCP `check` tool apply.

The editor also offers edits that change what the code means, never applied
by `check --fix` or the MCP tool: `need-check-nil` "Add `if not x then return
end`" above the statement, `inject-field` "Add `---@field f T`" to the class
when this file declares it (`T` from the value written), `undefined-field` "Add
`---@field f any`" (`function` for a method call) to the class of the value
read when this file declares it, `param-type-mismatch` on a name "Add
`---@cast x T`" above the call, `assign-type-mismatch` of a local given a name
(`local v = x`, `v = x`) "Add `---@cast x T`" above the statement and its doc
lines. On the header of a function with no `---` lines (`function f(a)`,
`local function f(a)`, `M.f = function(a)`) "Generate doc comment" writes
`---@param` and `---@return` lines with the types the file shows: a parameter
is what the file's calls pass (`integer` and `number` as `number`, `p?` when
a call leaves it out or passes nil, `any` when unknown, wider than three types
or passed on from a call), a return what its `return` statements give with
those parameter types. The same lines fill the `---` snippet above a function.
On the name of `local name = { a = 1, ... }` (or a global set to one) with no
`---` lines above, "Generate class" writes `---@class Name` (the name with a
capital first letter) and a `---@field` for each field, typed from its value
(`any` when unknown or too long); not for positional fields or several names.

## How resources are read

- Each resource and side is its own Lua state. A global is visible to the files
  of the same resource on the same side (shared files on both), and through
  manifest imports (`@ox_lib/init.lua`, `@oxmysql/lib/MySQL.lua`, `@es_extended/...`,
  `@qb-core/...`, `@qbx_core/...`, any `@res/file.lua` in the workspace).
- `undefined-global` is silent for a resource with escrow (`FXAP`) files, a
  dynamic manifest, or an import outside the workspace or encrypted: the names
  those define cannot be known.
- Files no manifest loads are skipped by `check` (`--all-files` checks them),
  unless the resource loads modules itself (`require`, `load`, `lib.load`) or
  another manifest imports them.
- Escrow files and files with syntax errors get no lint and are never fixed.
- A field of a global that other files of the resource (or the resources its
  manifest names) set (`Config.distance = 5.0` in `config.lua`, read in
  `client.lua`) has the type of those writes: a `---@type` above a write wins,
  then literals and calls of Lua or FiveM functions with one documented result
  (`GetConvar`, `vector3`); `integer` and `number` together read as `number`.
  A write of any other value (a parameter, a table, a function's result)
  leaves it unknown, as does a key no file writes. A table such a field holds
  is not iterated: `pairs(Config.list)` still gives unknown keys and values.
- A `---@class` whose `---@field`s server files and client files declare apart
  (a library whose functions differ per side) shows, in completion, hover and
  type checks, only the fields of the side the asking file runs on; a shared
  file sees both.

## LuaLS rules

| id | flags | level | fix |
|---|---|---|---|
| `undefined-global` | a global no visible file defines, not in the library or `diagnostics.globals` | W | |
| `lowercase-global` | a global set with a lower-case name no other file of the resource reads (usually a missing `local`) | I | |
| `unused-local` | a local, local function or parameter never read; `diagnostics.unusedLocalExclude` globs are skipped, and so is a `.tlua` `export local` / `export function` (its importers read it) | H | |
| `unused-vararg` | `...` never used | H | |
| `unused-label` | a label no `goto` jumps to | H | |
| `redefined-local` | a local hiding an outer local of the same name | H | |
| `trailing-space` | spaces at the end of a line | H | |
| `empty-block` | an `if` / loop with an empty body | H | |
| `code-after-break` | statements after `break` | H | |
| `unbalanced-assignments` | fewer values than variables, last value single-valued | W | |
| `redundant-value` | more values than variables | W | |
| `duplicate-index` | the same key twice in a table constructor | W | |
| `newline-call` | a line starting with `(` continues the previous line as a call | W | |
| `count-down-loop` | `for i = 10, 1` without a negative step | W | |
| `deprecated` | a field, global or export whose definition in the workspace is marked `---@deprecated`; the message carries the definition's advice (Qbox's qb bridge marks its old API this way); with `cfx.lualsCompat` also a library global of another Lua version (`unpack`, kept by CfxLua). In the resource that holds the definition it is a hint, still struck through, not a warning (ox_lib still uses the `lib.vehicle` it deprecates for others) | W | |
| `unreachable-code` | statements after an `if` whose every branch (with an `else`) returns or calls `error` / `os.exit`, a `do` / `repeat` block that does, a call of `error` / `os.exit` itself, or a `while true` loop without `break`; unlike LuaLS a `return` inside a `for` / `while` loop does not count | H | |
| `redundant-return` | a `return` without values as the last statement of a function | H | |
| `unused-function` | a function stored in a local that nothing calls, or that only other unused functions call | H | |
| `ambiguity-1` | `a + b or 0`, `a or 0 + 1`: `or` binds looser than arithmetic and `..`; unlike LuaLS `a or "text" .. b` is left alone | W | |
| `duplicate-doc-field` | a `---@field` key given twice for one class in the file; `fun` fields are overloads and may repeat | W | |
| `duplicate-doc-param` | a `---@param` name given twice in one doc block | W | |
| `undefined-doc-param` | a `---@param` naming no parameter of any function that starts on the line after the block (each binds the first function there with that parameter; `self` counts for `function t:m()`, a vararg function takes only `---@param ...`), or a block with no function on that line | W | |
| `doc-field-no-class` | a `---@field` in a doc block without a `---@class` above it | W | |
| `unknown-cast-variable` | `---@cast x` where no local `x` is visible and no global `x` is known | W | |
| `import-not-found` | A `.tlua` `import` whose path names no `.tlua` file of the resource (relative to the importing file: `./x`, `../shared/x`), or a name the module does not export. ([TLUA.md](TLUA.md), "Modules") | E | |
| `readonly-import` | A `.tlua` imported name assigned: an import is read-only, as in TypeScript; the module may export a function that sets it. | E | |
| `misplaced-export` | A `.tlua` `export` or `import` inside a function or block, or `export function` on a field or method (`export function M.f`): only a plain name at the top of a module. | E | |
| `import-order` | A `.tlua` import of a module that does not run before the importing file on a side the file runs on: not listed for that side, or listed after it and read while the file loads (a module listed after it and read only inside functions is read through its table at each use, so two modules may import each other). Modules load in fxmanifest.lua order. | E | |
| `declaration-conflict` | `.tlua`: a `declare event`, `declare state` or `declare export` whose name another declaration in the workspace gives another type. Neither is used: that event, state or export is checked as if undeclared. | E | |
| `undeclared-event` | `.tlua`, strict profile: an event sent or handled (`TriggerServerEvent`, `RegisterNetEvent`, ...) whose name starts `ns:` where the workspace declares events of `ns` (`declare event 'ns:x'(...)`) but not this one, with the closest declared name. A namespace with no declaration and a name without `:` (`playerDropped`) are not checked. | E | |
| `flow-budget` | A check skipped because following the flow (the narrowing of `if x then`, `x and x.y`, `assert(x)`) to it took too long: each read and each check has a budget of 20,000 statements walked back, a file 4,000,000 in all (obfuscated one-line files). Shown once a file, at the first such place; no error is reported there instead of a wrong one. | I | |
| `typed-after-untyped` | A `.tlua` local list with a typed local after an untyped one (`local a, b: T`): a local list is typed only up to its first local without a type, so the later type would be dropped. | E | |
| `fun-return-local` | A `.tlua` local list where a local whose name looks like a type (capitalised, or a built-in type name) follows a local typed `fun(...): R`: the `fun` type returns one value there, so `local f: fun(): A, B = g` declares `B` as a second local. `(fun(): A, B)` gives two returns. | W | |
| `too-many-locals` | A `.tlua` file whose main chunk declares more than Lua's 200 locals, imports counted: `import * as m` takes one for a whole module. | E | |
| `unused-expect-error` | `---@diagnostic expect-error` (TypeScript's `@ts-expect-error`; `expect-error: a, b` for some codes only) whose next line has no error or warning of those codes to silence: the suppression outlived the problem. The line's diagnostics of those codes are silenced, the index's included. | W | |
| `unknown-diag-code` | a code in `---@diagnostic` that neither LuaLS nor this server has and that is one or two letters from one of theirs (a typo); unlike LuaLS other codes are left alone, servers run other linters too (Qbox's `unused-argument`); `cfx.lualsCompat` reports every unknown code | W | |
| `unknown-operator` | a `---@operator` name LuaLS does not know | W | |
| `duplicate-doc-alias` | a `---@alias` declared twice in the file, or named like a `---@class` of the file | W | |
| `undefined-doc-class` | a `---@class` parent that no class of the workspace or the library declares, with "did you mean" and a quick fix as `undefined-doc-name`; silent where `undefined-doc-name` is | W | |
| `circle-doc-class` | a `---@class` that, through its parents, inherits from itself | W | |
| `newfield-call` | a call in a table constructor whose arguments start on a later line (`{ print`, then `'a' }` on the next line, is `print('a')`) | W | |
| `duplicate-set-field` | one function field of one object defined twice in the same branch of the file; other `if` branches and other files are left alone | W | |
| `close-non-object` | `local x <close> = v` where `v` is a number, string or boolean, or there is no value | W | |
| `missing-return` | a function with a required `---@return` (not optional, not nil-able, not `any`) whose end can be reached without a `return` (an `if` chain ending the body that returns for every literal of a value's type, `if k == 'car' then ... elseif k == 'boat' then ... end` for `k: 'car'|'boat'`, cannot fall through; when it leaves members out the message names them, nil of `k?` too, as TypeScript's exhaustiveness); an empty body is a declaration, in every file (LuaLS: `---@meta` files only; `cfx.lualsCompat` checks it) | W | |
| `missing-return-value` | a `return` with fewer values than the `---@return` lines require; a call or `...` last counts as enough | W | |
| `redundant-return-value` | a `return` with more values than the `---@return` lines give | W | |
| `redundant-parameter` | more arguments than any definition of the function takes (a `:` call counts `self`; the `fun` type a class or interface declares for the member is one more definition); functions of the caller's own resource (a `.tlua` `import { f }` / `import * as m` call is the module's function), the Lua library and `exports.res:f()` (the function the export registers; the `:` does not count, FiveM drops the proxy; only when every export of the resource is known, and not for a trailing `...` or call that may forward nothing), silent on `...`, `---@overload`, `---@type`, values that are not plain functions and locals assigned again | W | |
| `missing-parameter` | fewer arguments than every definition requires (documented, not optional, nil-able or `any`, and not tested for nil in the body: LuaLS goes by the doc alone); a call or `...` last counts as enough; own resource only (imports as above), and `exports.res:f()` as above | W | |
| `discard-returns` | a call statement whose function is `---@nodiscard` (a local function, a workspace function or the library's, such as `string.format(...)` alone) | W | |
| `param-type-mismatch` | an argument whose type surely does not fit the `---@param` type of a function of the same file or of Lua's own library (`math.floor('x')`, `ipairs(5)`, `table.remove(t, false)`; the overload the argument count picks, a generic bound by the other arguments, `table.insert(names, 5)` with `names: string[]`, or else its bound; a string where a library function takes a number, which Lua turns into one at run time (`math.ceil(os.date('%H'))`, `math.random(0, '99')`), only with `cfx.strict`, a literal that is no number (`math.floor('x')`) always; `os.date` with a literal format gives a string, with `'*t'` / `'!*t'` the `osdate` table); aliases and `---@enum`s of literal values are checked by their members (a table constructor is none of an enum's table values), a literal argument by its value, a `---@generic T: B` parameter by its bound, `C:f()` on `function C.f(a)` passes `C` as `a` (reported at the `:`), `C(x)` on a `---@class C` against its `---@overload`s, table shapes field by field, `pcall(f, a)` / `xpcall(f, h, a)` with `a` against `f`'s parameters (`f` of this file or another); a `---@param x? T` takes nil with nil checked; the classes of the resource's other files and of the resources its manifest names count as declared (the file's own declaration of a name wins); a documented function of another file of the resource or a resource it names, called through a global (`F(x)`, `A.b(x)`, `A:m(x)`, or a field set to it, `U.send = F`), a local the file declares once and never rewrites (`local send = F`) or an export (`exports.res:f(x)`, also through a name holding `exports['res']`; the `:` passes the proxy, not a parameter, and `exports.res.f(x)` is left alone), is checked by the `---@overload` (or the function) the arguments pick; a function defined more than once (client and server copies) only when every definition has the same signature; a function with its own `---@param` / `---@return` passed for a `fun(...)` parameter is held to that shape (a parameter not taking what the shape passes there, one it requires that the shape never passes, a return the shape cannot use; not an inline `function` whose types come from the shape, nor a shape with `...`), other `fun` shapes are left alone; a GTA V or CFX native: a string or function given for an `integer`, `number` or `boolean` parameter (FiveM passes a string as its address; a hash takes a string, nil and booleans pass as 0 / 1, a table its `__data`), a name only when it is a local never written after its declaration; the check stops at a vector, and at a value of unknown type on a `number` parameter (a vector may start there). Also a handle of another kind than the native takes (docs.fivem.net's `Ped`, `Vehicle`, `Object`, `Entity`, `Player`, `Cam`, `Blip`, `Pickup`; a ped, vehicle or object fits an entity and an entity any of them), the value a native's call or a local set once from one, on a known side; a player is a handle on the client only (`DisablePlayerFiring(PlayerPedId(), true)`, `SetPedArmour(GetVehiclePedIsIn(ped), 100)`); network ids too (`VehToNet`, `PedToNet`, `ObjToNet`, `NetworkGetNetworkIdFromEntity` give one, a parameter named `netId` / `netHandle` takes one: `IsVehicleDamaged(VehToNet(veh))`), and on the client a player's server id (`GetPlayerServerId` gives one, a `serverId` parameter takes one: `GetPlayerPed(GetPlayerServerId(id))`) | W | |
| `assign-type-mismatch` | a value given to a `---@type` local where it is declared, a value written to a field of a `---@class` of the same file that surely does not fit its `---@field` type (or the `---@type` written above another assignment of that field), or a table constructor entry that does not fit the type the constructor is declared with (`---@type T[]`, a field's type, `{ x: T, [1]: U }`, a parameter's type); the value must be a literal, constructor, call or fixed `---@type` local, or a name or field a doc types (a `---@param`, a `---@type` local, a `---@field`; not an upvalue written somewhere) when none of its members fits (`string\|number` given for `string` is a narrowing the flow may have missed; a class given for another class may still have its fields: both are checked only with nil checked, `cfx.strict`); nil is not checked. With `cfx.strict` and in `.tlua` (LuaLS checks none of them): a function whose own types (`: T`, `---@param`, `---@return`) do not fit the `fun(...)` it is written to, TypeScript's check of a function value against its target: `function A:m(x: integer)` against the `---@field` / `interface` member `m: fun(self: A, x: string)` of `A` or a parent, a `function` value given to a `fun`-typed local, field (`A.m = function`), table field or parameter; a parameter not taking what the target passes there (`x?: T` takes nil), one it requires that the target never passes, a return the target cannot use; fewer parameters, wider ones and a target ending in `...` fit | W | |
| `cast-local-type` | a local assigned a value that surely does not fit its `---@type` (a parameter: its `---@param`); a `---@type` above the assignment gives the value's type, a literal keeps its value against literal types (`---@type 1\|2`), a fractional number does not fit `integer`, `table<K, V>` compares its arguments; a local typed by its first value is not checked (LuaLS checks it; so does `cfx.lualsCompat`), `a or b` values are left alone, names too unless a doc types them and none of their members fits (as `assign-type-mismatch`) (`a and b` is checked: `n and tostring(n)` is `string?`) (`type.checkTableShape` checks a local table constructor field by field), nil is not checked (unless `type.weakNilCheck` is `false` or `cfx.lualsCompat` is on), `number` and `integer` fit each other otherwise (`type.castNumberToInteger` lets a `number` fit `integer` always; `type.weakUnionCheck` lets a union fit when one member does) | W | |
| `return-type-mismatch` | a returned literal, table or function that surely does not fit the `---@return` type at that position, a name or field a doc types where none of its members fits (as `assign-type-mismatch`), or a call returned last whose own `---@return` lines (a function of this file) do not fit the positions from there on; other names, calls and `---@overload` functions are left alone, nil is not checked | W | |
| `missing-fields` | a `.tlua` class table (`T = { ... } as I`, ox_lib's `Class('C') as I`) that no file of the resource completes: a required `fun` member of the interface itself that neither its constructor nor a write on it gives (TypeScript's `implements`); a table constructor where a `---@class` (or a union of them: the table must fit one) is expected, a `---@type` on a `return` included, that leaves out required `---@field`s (parents included, a class's own `---@field x? T` hiding a parent's `x`, `---@field [1] T` too); the class may be declared in the file, another file of the resource or a resource its manifest names (declarations of one name in one resource are merged, `(partial)` honoured); silent when a parent is declared elsewhere or a key is computed; with `cfx.strict` (not LuaLS) also a non-empty constructor given where a `{ a: T }` shape (or an alias of one) is expected that leaves out a field neither `?` nor nil-able, as TypeScript checks an object literal (an empty `{}` stays silent: Lua code gives one for "none" and fills one later) | W | |
| `need-check-nil` | a local used as an object, callee or written key (with `cfx.strict` also as an operand nil fails: arithmetic, bitwise, `..`, `<` / `<=` / `>` / `>=`, `-x`, `#x`) that may still be nil there, or with `cfx.strict` a call whose `---@return` or library signature may give nil used that way straight away (`find().x`, `tonumber(s) + 1`): its `---@type T?` / `---@param x? T` says so, or it is set from a call (its own value, or the last one spreading over it: `local ok, v = f()`) whose `---@return` says it may give nil (`io.open`, `tonumber`, a documented function; with nil checked, `cfx.strict`, also what an undocumented function of the file returns, and `MySQL.single.await` unless its query selects aggregates only, and `rows[1]` of `local rows = MySQL.query.await('SELECT ...')` (or of the call itself) unless a condition before it tests `rows[1]` or the list (`#rows` or a local holding it, any call given it); the test of another name of the same `local v, err = f()` says what `v` is when `f`'s own `return` statements pair them, a call of a type guard narrows what it is given (`if IsFiniteNumber(x) then x + 1`, `not isText(x) or #x`, with a function of this file or another whose body is one `return type(v) == 'number' and ...`, or `type(v) == 'string' or type(v) == 'table'`), or when `f` is `string.find` / `string.match` (`s:find(p)`), whose values are all set or all nil (`local from, to = s:find(',')` then `while from do ... to + 1`; every later write of either from such a call too), or for another file's function its signatures (`---@return true, T` with `---@overload fun(): false, nil`, one row each; several fitting signatures give each position the union of theirs) (`if err then return end` after `return nil, 'why'` / `return v, nil`: set; `if not err then return end`: nil, reported; a returned local counts as set after a check that leaves otherwise: `if not m then return nil end ... return acc, m`), otherwise by default not when such a name is tested in a condition (`if`, `while`, `assert`, an `and` / `or` operand: `hit ~= nil and normal.x`) before the use; with `cfx.noUncheckedIndexedAccess`, `local v = map[k]`, `v = map[k]` and `map[k].x` itself too), and no check before it rules nil out (`if x then ... else x = v end`, `x == K` with `K` never nil or false, a refill in the branch that saw nil, every branch of an `if` that goes on past it having ruled nil out, when the `if`'s conditions do not test `x` and `x` is a local of the same function (`if c then x = f(); if not x then return end else x = g() end`), `if not x then x = f(); if not x then return end end`) (a loop that ends only once it is set counts: `while not x do x = f() end`, `repeat ... until x`, without `break`); upvalues in other functions are not checked; a test kept in a local counts (`local ok = x and f(x)`, `if ok then x.y`) while that local is never written again, `x` is not written between the two (nor anywhere in a loop that holds the use but not the test: the next turn reads it) and both are in one function | W | |
| `undefined-field` | a field read on a value of a `---@class` that the class (parents included) does not declare and no code writes; a vector swizzle naming a component no member of the vector's type has (`p.w` on a `vector3`, `v.z` on a `vector2`; the vector's type from a contract, not read as a test such as `coords.w or 0.0`); with `cfx.strict` a key a local table never gets (`local Cfg = { shops = ... }`, `Cfg.shopz`: built from named fields only, never assigned again, used only by field name, `pairs` / `#` / `print`, so nothing else can add a key); a class this file alone declares, or one only other files of the resource or of the resources its manifest names declare (their declarations merged; silent while a resource declaring it, or the file's own, has a file that cannot be read: escrow, a dynamic manifest), without `[K]` index fields or a basic parent; also a field read on a value a doc types as a `{ a: T }` shape (an alias of one, or a union of them) without `[K]` fields when none has it and no code writes the name (LuaLS too); also `X.C` on an `---@enum X` of named fields, a field of neither class of a `---@generic T: A|B`, a field read on a value that is only numbers, booleans and strings (`n:upper()` on a `number`, a field strings lack on a `string`; by default a value a doc types: a `---@param`, a `---@type` local, a `---@field`; with `cfx.strict` any value; a computed write in the file does not hide it), and with `cfx.strict` a field only some members of a union have (`sh.r` on `Circle|Square`, after the checks that narrow it: `if sh.kind == 'circle' then return end` leaves the square, `sh.kind == 'circle' and sh.r`, and a field every member declares that is falsy in some of them only: `if d.show then`, `d.show and d.secs`, `if not d.show then return end` on `Shown|Hidden` whose `show` is `true` in one class and `false` in the other, as TypeScript narrows; a number, boolean or string member lacks every field but a string's library functions, whatever the code writes: `res.v` on `Box|string`, the second value of `local ok, res = pcall(get)` before `if ok`); in the branch where `ok` is false that value is the error and is not checked; a name written as a field in the resource or a resource it names, or in the file on a value not known to be of another class, keeps it silent; `assert(type(x) == 'T')` narrows as `if` does, and a class value stays itself after `type(x) == 'table'`; a value a documented function of another file returns (`GetCfg()`, `exports.res:get()`) carries its `---@return` class, read from the exporting resource when only it declares that class, unless another value the callee may hold is not a known function or the return names a generic. Also, without docs, a field read on a table of the resource (`Config.Itmes`) or on what a callback waited for returns (`lib.callback.await('shop:data')`: the other side's handlers' tables) that is one typo away from exactly one field it has, also through a local inside a function by its first value when nothing writes it again (`local r = exports.res:get()` in a thread) (`Items`; two typos from six letters, first letter the same, case or swapped neighbours count as one), with a quick fix: only when every value the table may hold is a table constructor the resource has (not a call's result, a parameter, a local set again) and no file of the resource or of one it names writes that name or holds it as a string (`cache:set('seat', i)`), nor fills the table some other way (a computed key `t[k] = v`, also through a local or `self` in a method of it, `function cache:set(k, v) self[k] = v end`; `setmetatable`, `rawset`; the table handed to a function other than a Lua or FiveM library one) | W | |
| `inject-field` | a field written on a value of a `---@class` that the class does not declare and no code defines on the class's own variable (its constructor, `self` in its methods); a field beyond a `---@type { a: T }` shape; with `cfx.strict` (not LuaLS's own switches), a named field of a table constructor given where classes are expected (`---@type C`, a parameter, a field) that none of them has and no code defines on the class's own variable (TypeScript's excess property check), also for classes other files of the resource or the resources it names declare (when their files can be read), silent when the constructor shares no field with the classes (a doc that does not describe it, as ox_target's `OxTargetOption`); with `(exact)`, writes on the class's own variable too; only classes declared in this file alone, but an `(exact)` class or a `.tlua` `interface` wherever it is declared (when those files can be read; LuaLS too), in `.tlua` with the message "`Shop` has no field `extra`: declare it in `Shop`."; a global given a class by `---@type` or a cast (`G = {...} as I`) in another file, in every file, with its type where it is written: after an untyped `G = {}` earlier in the same flow (a handler sees the flow where it is written) it is a `table` too, which takes any field | W | |
| `invisible` | a `---@field private` field (`.tlua`: a `private` interface member) used outside its class, a `protected` one outside the class and its subclasses; the class's own code is its variable or a path a `---@class` is set on (`lib.ped`), `self` in its methods and functions stored on it, and in `.tlua` a `local` or global first written `{ ... } as T` (the class table an interface's methods sit on), in any file of the resource (a method written on a class table another file makes is the class's code); classes of other files and resources too, as in LuaLS; a field the class's own table is given (constructor, `C.f = v`, `self.f = v`) is its own and hides a parent's private one; `Lua.doc.privateName` / `protectedName` globs (`m_*`) make a field without its own visibility private / protected: a `---@field` or a field of the class's own table (constructor, `C.f = v`, `self.f = v` in its methods); case-sensitive, as LuaLS; with `Lua.doc.regengine` `lua` they are Lua patterns found anywhere in the name (`string.find`, `^_[%w_]*_$`), a malformed one matches nothing; a `---@field package` field, a field written on the class under `---@package`, or one named by a `Lua.doc.packageName` glob, used from a file other than the one declaring it (the class declared only in other files, parents followed) | W | |
| `await-in-sync` | off by default (as in LuaLS): a `---@async` function called from a function not marked `---@async` | W | |
| `not-yieldable` | off by default (as in LuaLS): an async function passed to a parameter not typed `async fun()` / `any` | W | |
| `cast-type-mismatch` | `---@cast x T` on a local whose doc type `T` does not fit (a subclass or a union member does). `.tlua`: also `v as T` when neither type fits the other (TypeScript's TS2352), checked entry by entry in a table constructor (`{ size = 'big' } as Meta`); `as const` is not checked. An error in the `.tlua` strict profile. | W | |
| `global-in-nil-env` | a global used where `_ENV` is nil (`local _ENV`, `_ENV = nil` earlier) | W | |
| `undefined-env-child` | a global used where `_ENV` holds a `---@type C` value without that field | I | |
| `incomplete-signature-doc` | off by default (as in LuaLS): `---@param` / `---@return` lines leaving out a parameter or returned value; in `.tlua` an inline type documents its parameter or return as the tag does, so a migrated file keeps the `.lua` findings; a `.tlua` file under the strict profile gets `implicit-any` and `missing-return-type` instead | W | |
| `implicit-any` | `.tlua` strict profile only (TypeScript's `noImplicitAny`): a parameter nothing types: no `: T` of its own, no `---@param` (`---@vararg T` for `...`), no `---@type fun(...)` or `---@overload` on its function, no parent class method it overrides, and no `fun(...)` its function is passed as (a local function passed by name too): a documented function's, a library function's (the `---@overload` the arguments pick: `AddEventHandler('onResourceStop', function(name) end)`; a `---@generic` bound by the other arguments: `table.sort(xs, function(a, b) end)`), a native's callback (`RegisterCommand`, `AddStateBagChangeHandler`), a plugin's (`lib.callback.register`, `lib.onCache`), or a field of the class a table is given as (`__index` of `setmetatable`). An untyped `...` gives nothing: a net event's arguments come from a client and are typed by hand. `_` and an untyped `...` are reported too (TypeScript's 7006 and 7019): `_: any`, `...: T`. ([TLUA.md](TLUA.md)) | E | |
| `missing-return-type` | `.tlua` strict profile only: a function that returns a value and declares no return type (`): T`, `---@return`, `---@type fun(...)`, `---@overload`), unless it is passed or put where a `fun(...)` type is expected (a local function passed by name too) or is a method its class types (a `fun` field, a parent's method that declares its returns). The fix writes the inferred list when every value is known and not `any`, nil-able when the body's end can be reached; none for `return ...`. ([TLUA.md](TLUA.md)) | E | yes |
| `missing-global-doc` | off by default (as in LuaLS): a global function without docs, or with undescribed parameters / returns | W | |
| `missing-local-export-doc` | off by default (as in LuaLS): the same for local functions the file's returned table exposes | W | |
| `global-element` | off by default (as in LuaLS): any global written outside `diagnostics.globals` | W | |
| `different-requires` | one file required under two names in a resource (`a.b` / `a/b`) | W | |
| `no-unknown` | off by default (as in LuaLS): a local whose type the inference cannot tell; unlike LuaLS, `source` read in the body of a function given to `RegisterNetEvent` / `AddEventHandler` / `RegisterServerEvent` is an `integer` (a net event's sender; a local event's is a string the code does not read), and a CFX native whose docs lay out its `object` result returns that list (`GetGamePool` `integer[]`, `GetStateBagKeys` `string[]`, `GetStateBagValue` `any`); `..` of a string literal union (`"a"|"b"`) is a `string` | W | |
| `name-style-check` | off by default (as in LuaLS): a name that breaks its `Lua.nameStyle.config` rule (EmmyLuaCodeStyle's `NameStyleChecker`, its quirks too: only the first name of a top-level `local a, b` and never a numeric `for` index); `pattern` rules use Rust's `regex` syntax, which has no look-around or back-references (such a pattern counts as `off`, as an invalid one does in LuaLS); same findings as LuaLS 3.19.2 on 158 server files, with and without a config | W | |
| `spell-check` | off by default (as in LuaLS): a word of a name or short string missing from LuaLS's dictionaries and `Lua.spell.dict`; quick fixes: add to `Lua.spell.dict` (offered to clients that send `initializationOptions.spellAddWord`, as the VS Code extension does; other editors get the replacements only) and up to 14 closest words; same findings as LuaLS 3.19.2 on 158 server files | I | |
| `codestyle-check` | off by default (as in LuaLS): where the text differs from the formatter's output (EmmyLuaCodeStyle's `CodeStyleChecker`), with the file's `.editorconfig` or `Lua.format.defaultConfig`; same messages and ranges as LuaLS 3.19.2 on 158 server files with the default style and on 42 of them under four other `.editorconfig`s (tabs, quote styles, semicolon modes, call parentheses, no final newline), except "must end with new line", which LuaLS ends one column past the end of the file | W | |
| `unnecessary-assert` | off by default: `assert(x)` with an always-truthy `x`; LuaLS 3.19.2 has this check but leaves it unregistered (its positive test is disabled over `assert(arg[1])`), so only a configured severity turns it on here. Narrower than LuaLS's: only a literal, a table or function expression, or a library or native function that exists where the file runs (`local lower = assert(string.lower)`; not `unpack` and other Lua versions' globals, not a native of the other side, not one the file assigns); LuaLS's type-based version also flags locals, fields, lookups and calls, and on the test servers those were the asserts guarding `CLASSES[invType]`, `instances[i]`, `---@param` values checked at run time and a local assigned in a loop | W | |
| `undefined-doc-name` | a type in a doc tag that no `---@class` / `---@alias` / `---@enum` of the workspace or the library declares (`int`, `float`, `object`, `Object` get Lua's name in the message; a misspelt name gets "did you mean": a builtin (`booleanab`, `String`) or a declared class, alias or enum (`Playre`, starting with the same letter, two edits away only from six letters); either comes with a quick fix); when the resource, or one it depends on or imports `@res/` files from, has escrow files or is outside the workspace, only lowercase names of those two kinds against builtins are reported, which no file can declare | W | |

## FiveM API

| id | flags | level | fix |
|---|---|---|---|
| `fivem/wrong-side-native` | a client-only native in a server file or the reverse (manifest side + native apiset); the three client natives FiveM for GTA V Enhanced also has on the server (`BreakOffVehicleWheel`, ...) are fine in a server file of a resource listing `gta5enhanced` | E | |
| `fivem/renamed-native` | a native called by an old name (`GetVehicleCurrentAcceleration`) or its hash name (`N_0x...`) that docs.fivem.net lists as an alias; FiveM still defines it (`codegen_out_lua.lua`), the fix writes the current name. Shown struck through. Data: `tools/gen_native_facts.py` | I | yes |
| `fivem/enhanced-only-native` | a native docs.fivem.net marks "only works in FiveM for GTA V Enhanced" when fxmanifest.lua `games` lists Legacy: with only `gta5` it never works; with `gta5` and `gta5enhanced` (or `common`) it needs a check first: inside an `if` / `and` on `IsGameEnhancedVersion()`, the `gamename` convar or a name the file sets from one, or after `if not <check> then return end`. Also an Enhanced-only server use of the three natives above | W | |
| `fivem/backtick-hash` | a CfxLua hash string `` `name` `` (owner decision: hashes are written with `joaat`) | W | `joaat("name")` |
| `fivem/gethashkey` | `GetHashKey(x)` | I | `joaat(x)` |
| `fivem/citizen-prefix` | `Citizen.Wait`, `Citizen.CreateThread`, `Citizen.SetTimeout` | H | drop the prefix |
| `fivem/native-distance` | `GetDistanceBetweenCoords`, `Vdist`, `Vdist2` | W | |
| `fivem/getplayerped-self` | `GetPlayerPed(-1)` | W | `PlayerPedId()` (or `cache.ped` with ox_lib) |
| `fivem/loop-without-wait` | a `while` loop in a thread whose body (nested functions excluded) can run without reaching `Wait` / `coroutine.yield` / `break` / `return` | W | |
| `fivem/invariant-native-in-loop` | `PlayerPedId()`, `PlayerId()`, `GetPlayerServerId(PlayerId())` inside a loop body | I | |
| `fivem/unsigned-hash` | an integer above 2^31 - 1 compared with a hash or used as a table key (FiveM hashes are signed 32-bit); not when compared with a field the server's game events send unsigned (`weaponDamageEvent` `weaponType`, `ptFxEvent` `effectHash` / `assetHash`, `startNetworkSyncedSceneEvent` `cameraAnimHash` / `animDictHash`) | W | signed value |
| `fivem/source-after-wait` | `source` read after a `Wait` / yield in an event handler (the scheduler restores the previous `source` at the first yield) | W | |
| `fivem/unchecked-net-arg` | a server net event handler (also ai-lib's `aiLib.onClientEvent` / `aiLib.onClientCallback`, whose first parameter is the sender's id) passing a parameter it never read before into a money, item, weapon, job or permission call (`addMoney`, `addAccountMoney`, `addInventoryItem`, `AddItem`, `setJob`, ...); for `setJob` only the job and grade, not the duty flag | W | |
| `fivem/client-state-bag-write` | a client file sending a state bag change to the server: `bag:set(k, v, true)` on `GlobalState`, `LocalPlayer.state`, `Player(x).state`, `Entity(x).state` or a local holding one, or `SetStateBagValue(bag, k, v, size, true)`; a server with `sv_stateBagStrictMode` drops them all. Not `bag.k = v` (local on a client), a replicate argument other than the literal `true`, or a shared file. Off with `cfx.stateBagStrictMode: false` | W | |
| `fivem/load-order` | a global still nil when a file's top-level code runs: fxmanifest.lua loads the file that defines it later (every `shared_script` first, then the side's own scripts, each list in order, a glob's files sorted by name, an `@res/file` import in its place), or the file defines it further down; functions the top-level code calls (local ones and global ones such as `A.number` through `local A = G`) are followed, and the read inside them is reported, naming the file whose loading calls it. Only calls, indexes and field sets; a statement that also tests the name (`if X then`, `X = X or {}`) and functions passed along to run later are skipped | E | |
| `fivem/unloaded-global` | a global read in a file the manifest loads but defined only in a file of the resource that no script list loads (`files` alone does not run a file, it only lets the resource read it or others import it); nil where it is read unless code loads that file at run time. Silent with a dynamic manifest, escrow files, when a loaded file, an `@res/file` import or a `---@meta` file (definitions only, never run) defines it too, or when a loaded file of the resource runs its own code at run time (`require`, `lib.load` / `lib.require`, `load` of a `LoadResourceFile` that does not name another resource by a literal) | W | |

## Lua 5.5 (FiveM for GTA V Enhanced)

FiveM for GTA V Enhanced runs Lua 5.5 since 3 December 2026; Legacy and RedM
stay on Lua 5.4. These rules flag code that runs on 5.4 but does not compile,
or behaves differently, on 5.5, so a resource that passes them runs on both
(the manual's "Incompatibilities in the Language" and Cfx's announcement). They
are off in RedM resources (`game 'rdr3'`). Stock Lua 5.5 builds with
`LUA_COMPAT_GLOBAL`, which keeps `global` a plain name; Cfx's announcement says
`global` is reserved in FiveM, and the rule follows the announcement. The
fourth change, a chain of `__call` metamethods limited to 15 objects, cannot be
seen in the source and has no rule. With `"runtime.version": "Lua 5.5"` (a
resource for Enhanced only) the file is read as 5.5: `global` declarations and
the other 5.5 syntax are allowed and checked, and the two rules marked W are
errors unless their level is set
([CONFIGURATION.md](CONFIGURATION.md#runtimeversion)).

| id | flags | level | fix |
|---|---|---|---|
| `fivem/lua55-global-name` | `global` as a name: local, parameter, global, field (`t.global`), method, table key (`{ global = 1 }`), label | W | `["global"]` for fields and keys |
| `fivem/lua55-for-variable` | an assignment (also `+=`, also from a closure) to a `for` loop's control variable: the numeric loop's variable, the first name of a generic loop (`k` in `for k, v in pairs(t)`, not `v`) | W | |
| `fivem/lua55-nil-error` | `error()` / `error(nil)`: 5.5 raises a string message in place of the nil, so `pcall` returns `false, "<message>"` | H | |

## Exports, NUI and frameworks

The export rules read the exporting resource from the workspace: its
`exports('name', fn)` calls, manifest `export` / `server_export` entries,
`exports(k, v)` loops over a table, wrappers that register
`__cfx_export_<res>_%s`, `provide` and the literal `exports('name', ...)` calls
of its JavaScript scripts. They stay silent when the resource is not in the
workspace or its exports cannot all be known (escrow files, a dynamic manifest,
a computed export name, a .NET script). The framework rules were checked against
the qb-core and qbx_core sources; nothing from them is built in.

| id | flags | level | fix |
|---|---|---|---|
| `fivem/unknown-export` | `exports.res:Name()` where `res` has no export `Name` (fails with "No such export"), with a "did you mean" | W | |
| `fivem/unknown-anim-clip` | A literal clip its literal dict does not have (stream `.ycd` files of that name first, else GTA V's list), with a "did you mean"; silent when the dict cannot be read in full. Off with `"cfx.gameAssets": false` | W | |
| `fivem/unknown-model` | A model that is neither a GTA V model nor a stream file of the workspace, only when a name within two edits exists (one for names of up to four letters). Checked: string, `` `x` `` and `joaat('x')` in the model argument of 112 natives and of the ESX, QBCore, ox_lib and tgiann-core spawn helpers, a hash in a table field named `model`, `...Model`, `vehicle`, `prop`, `ped` or `object`. Completion and hover only: a plain string in such a field (it may be a phone or display name), a `GetEntityModel(e)` comparison and `IsVehicleModel`, `IsPedModel`, `IsPedInModel`, `IsEntityTouchingModel`, `IsModelValid`, `IsModelInCdimage` (asking about a model the server lacks is correct code). A name that differs from the suggestion only in its trailing number (`tampa5` for `tampa3`) also asks whether the resource that streams it is missing. Not in RedM resources. Off with `"cfx.gameAssets": false` | H | |
| `fivem/unknown-anim-dict` | A literal dict that is neither in GTA V nor a stream `.ycd` of the workspace, only when a name within two edits exists. Off with `"cfx.gameAssets": false` | H | |
| `fivem/unknown-weapon` | A weapon, vehicle weapon, gadget, component, ammo type or pickup name that is neither in GTA V's weapon files (the `<Name>` items of the game's weapon, ammo, pickup and loadout metas, Legacy and Enhanced) nor in a weapon `data_file` meta of the workspace (`WEAPONINFO_FILE`, `WEAPONCOMPONENTSINFO_FILE`, ...), only when a game name of the same kind is within two edits. Checked: string, `` `x` `` and `joaat('x')` in the weapon, component, ammo and pickup arguments of 90 natives (`GiveWeaponToPed`, `GiveWeaponComponentToPed`, `SetPedAmmoByType`, `CreatePickup`, ...), `lib.requestWeaponAsset`, `ESX.GetWeapon(Label)` and ESX's `xPlayer.addWeapon` family. Only completed and hovered: the natives that ask (`HasPedGotWeapon`, `IsWeaponValid`, ...), a `GetSelectedPedWeapon(ped)` / `GetPedCauseOfDeath(ped)` comparison, and a game weapon name written anywhere else (a config, an inventory item, whose item hover comes first). Hover gives the in-game label (FiveM docs) and the hash; a number in a weapon position names the weapon. Not in RedM resources. Off with `"cfx.gameAssets": false` | H | |
| `fivem/unknown-radio-station` | A radio station name that is not in the FiveM docs' station list (`RADIO_01_CLASS_ROCK`, ..., and `OFF`), only when one is within two edits: the station argument of `SetVehRadioStation`, `SetRadioToStationName`, `SetEmitterRadioStation`, `LockRadioStation` and the other radio natives. Hover gives the station's in-game name. A hint: a resource can add stations of its own. Not in RedM resources. Off with `"cfx.gameAssets": false` | H | |
| `fivem/unknown-zone` | A string compared with `GetNameOfZone(...)` that no zone of the FiveM docs' list has: lower case (the native returns upper case, so the test is never true) or within two edits of a zone name. Hover gives the zone's full name. Not in RedM resources. Off with `"cfx.gameAssets": false` | W | |
| `fivem/unknown-key-mapping` | A `RegisterKeyMapping` input mapper or default key that the FiveM docs' input mapper lists do not have, only when a listed one is within two edits. Case does not matter; an empty key (no default) and a one-character key are not checked. Hover names the key, completion lists the mapper's keys. Not in RedM resources. Off with `"cfx.gameAssets": false` | H | |
| `fivem/unknown-item` | An item name that no item list of the workspace has, in the item argument of an inventory call: `tgiCore.addItem` / `removeItem` / `getItemByName` / `itemName` / `CreateUseableItem` / `search` and the stash calls, `xPlayer.addInventoryItem` (and `removeInventoryItem`, `getInventoryItem`, `canCarryItem`, `hasItem`) `Player.Functions.AddItem` (and `RemoveItem`, `GetItemByName`, `HasItem`) and tgiann-lib's `xPlayer:addItem` (and `removeItem`, `getItemByName`, `search`) on a player held in a local, `QBCore.Functions.CreateUseableItem`, `ESX.RegisterUsableItem`, and the exports of ox_inventory, tgiann-inventory and qb-inventory (`AddItem`, `RemoveItem`, `Search`, `GetItemCount`, `HasItem`, ...; the item position by side) when that inventory is in the workspace. A table of names (`HasItem({ 'a', 'b' })`, `{ a = 1 }`) is checked name by name. The lists: tgiann-inventory's `data/items.json` and `data/weapons.json` (or the older `itemsData` table), ox_inventory's `data/items.lua` and the `Weapons`, `Components` and `Ammo` tables of `data/weapons.lua`, qb-core's `QBShared.Items`; names `INSERT INTO items` statements in `.sql` files add, and so do items registered at run time (`QBCore.Functions.AddItem('x', ...)`, `AddItems`, `exports['qb-core']:AddItem`). Names are compared without case, as the inventories do. Off when the workspace has no list or a list has a computed key; a resource that defines such a method itself (es_extended, qb-core, its own `self.Functions.RemoveItem`) is not checked for it | W | |
| `fivem/export-wrong-side` | an export `res` registers only on the other side (each side's Lua state has its own exports) | E | |
| `fivem/export-dot-call` | `exports.res.Name(a)`: exports take `self` first (`function(self, ...)` in scheduler.lua), so `a` is lost | W | `:` |
| `fivem/nui-message-encoded` | `SendNUIMessage(json.encode(t))`: `SendNUIMessage` encodes the table itself, the page gets a string | I | |
| `fivem/nui-message-unhandled` | `SendNUIMessage({ action = 'x' })`, or a call to a function sending it with two of its parameters (`SendNui('x', data)`), where the resource's NUI page (the TypeScript project with `package.json` holding `ui_page`, or a project elsewhere in the workspace whose `vite.config` names the `ui_page` folder as a relative path, its build output) has no `useNuiEvent('x')`, or no member `x` in the page's `interface NuiMessages` when it declares one (`messageTypes` in [PLUGINS.md](PLUGINS.md)), with "did you mean". The page library comes from a plugin (`nuiPages` in [PLUGINS.md](PLUGINS.md); built in: `fivem-nui-react`'s `useNuiEvent` / `fetchNui`, also the React boilerplate's own hook when it matches `.action`; `fivem-nui-react-lib`'s `useNuiEvent(app, 'x')` for `{ method = 'x' }`). Only when every listener of the page is read: the library's with a string name, none imported from another package, no other `message` listener, no `.vue` or `.svelte` source (JavaScript under `src` is read) | W | |
| `fivem/nui-message-type` | the `data` sent with an action against the type its `useNuiEvent<T>('x')` (or `(d: T) =>`) reads, as `fivem/event-argument-type` checks a handler's `---@param`: a table constructor lacking a required field, giving one the type has not, or a field a literal that does not fit (`{ id = 'x' }` for `id: number`; a field given a call, an operator or a local is not checked); as `data` itself, a literal of another kind or any other value (a call, an operator, a local) whose type surely does not fit. The page's `interface NuiMessages` member types an action when the page declares one. The page's `interface`s and `type`s are read as LuaCATS types (`T \| undefined` and `x?:` optional, `T[]`, `Record<K, V>`, `extends`); comments in a type are skipped; generics, intersections, `typeof` and types from packages are `any`; a type a page file imports under another name (`import { Mode as M } from './types'`) is read as the declared one. Not when the page's own hook hands the handler the whole message | W | |
| `fivem/nui-callback-uncalled` | a `RegisterNUICallback('x')` the page never calls with `fetchNui('x')`, with "did you mean"; only when every request of the page is read (no direct `fetch`, `$.post` or `axios`) | H | |
| `fivem/nui-callback-field` | (The handler's `data` and `cb` also take the page's types, `data` what the requests send and `cb` a `fun(reply?: R)`, or the page's `interface NuiCallbacks` member `{ data: D; reply: R }`, so the type rules check them; their uses in the handler, `data.x` and `cb(v)`, are this rule's and `fivem/nui-callback-reply`'s, the type rules leave them.) `data.x` in a `RegisterNUICallback('x', function(data, cb))` handler where none of the page's `fetchNui('x', ...)` sends `x`, with "did you mean". Each request must send an object literal with plain keys (`{ id, count: 2 }`) or name its data type (`fetchNui<Reply, Data>`, by the plugin's `dataType`); one sending a variable, a spread or a computed key keeps it quiet, as does a handler that assigns `data`. A field the handler writes counts as sent. A request with nothing sends no data | W | |
| `fivem/event-argument-field` | a field an event handler reads on a parameter (`RegisterNetEvent('res:buy', function(data) ... data.itme ...)`) that no trigger of the event sends there, with the near name when one is close; a callback's handler too, against its waits (`lib.callback.register('res:buy', function(source, data))` and `lib.callback.await('res:buy', false, { ... })`, ESX's and QBCore's after `source, cb`); only when the event's name is a literal no other string repeats and no TypeScript source names, it starts with the handler's resource name (`res:`: another resource's escrow files cannot be read), that resource can be read, every trigger of the event is a `Trigger*Event` sending a table constructor of named keys at that place (not a name, not after a call or `...` that spreads), and the handler does not write the parameter | W | |
| `fivem/nui-callback-reply` | `cb(v)` in a `RegisterNUICallback('x')` handler against the reply type the page waits for (`await fetchNui<Reply>('x')`, by the plugin's `replyType`, or the `reply` of the page's `NuiCallbacks['x']`), as `fivem/nui-message-type` checks data. Only requests that use the reply count (`await`, `.then`, assigned, passed, returned; a call standing alone does not wait), and they must all write the same type; `any`, `unknown`, `void` and types the reading does not follow are not checked | W | |
| `qb/unchecked-player` | a player from `Functions.GetPlayer` / `GetPlayerByCitizenId` (QBCore object or `exports.qbx_core`) indexed before a nil check: both return `nil` for a player who is not loaded or has left (often safe where the player is known loaded, such as a usable-item callback) | I | |
| `esx/unchecked-player` | a player from `ESX.GetPlayerFromId` / `GetPlayerFromIdentifier` indexed before a nil check (`xPlayer.addMoney`): both return `nil` for a player who is not loaded or has left; most likely with an id the client sent or an identifier of a player who may be offline | I | |
| `tgiann/unchecked-player` | a player from `tgiCore.getPlayer` / `getPlayerById` (or `tgiLib.*`) indexed, or given to another `tgiCore.*` function (`tgiCore.getCid(xPlayer)`; tgiann-core v4 indexes it, while tgiann-lib v5's `tgiLib.*` return nil for a nil player and are not counted), before a nil check: they hand back the framework's getter, `nil` for a player who is not loaded or has left | I | |
| `esx/shared-object-event` | `TriggerEvent('esx:getSharedObject', cb)` where the workspace's `es_extended` exports `getSharedObject` (ESX Legacy 1.12.4 and 1.13.4 still answer the event in `shared/main.lua`; 1.12.4 prints a warning on each use) | I | |
| `qb/core-object-event` | `TriggerEvent('QBCore:GetObject', cb)` where no file handles the event and the resource answering `qb-core` is fully known (qbx_core has no handler; qb-core has one, sometimes with extra checks the export skips, so no automatic fix) | W | |
| `fivem/unknown-event` | a trigger (`TriggerEvent`, `TriggerServerEvent`, `TriggerClientEvent`, the latent forms) of a literal name no handler registers, while one is registered in other letter case (`res:OpenShop` / `res:openShop`) or without quotes or spaces around it (`'"res:open'`): event names match exactly, the event reaches no one. Names only near another one are not reported | W | |
| `fivem/event-argument-count` | a net trigger (`TriggerServerEvent('e', ...)`, `TriggerClientEvent('e', target, ...)`, the latent forms, and a callback waited for: `lib.callback.await('e', delay, ...)` and `lib.callback('e', delay, cb, ...)` against the handlers' parameters after `source`, `ESX.TriggerServerCallback('e', cb, ...)` / `QBCore.Functions.TriggerCallback` after `source, cb`; a QBCore call without its result function, `TriggerCallback('e', 1)`, sends what follows the name, and one with a name or a call there is not checked) sending more arguments than the handlers of `e` on the side it reaches take (a shared file's handler counts on both). Not `TriggerEvent`: a local event is often a hook other resources read more of. Silent unless the name is a literal no other string names, every handler is a function of the sender's resource without `...` and all of them take the same arguments, and neither the sender, the handlers nor the resource the name starts with is escrowed or found twice. Trailing `nil` / `{}` placeholders are not counted (`TriggerClientEvent('x:refresh', src, {})` to a handler without parameters), and TypeScript handlers of the name silence it. Qbox Lua's code of the same name | W | |
| `fivem/event-missing-arguments` | a trigger (`TriggerEvent` too; from a shared file it reaches both sides) sending fewer arguments than the handlers require, on the same conditions; a parameter is required as for `missing-parameter` (its `---@param` type does not allow nil and the body never tests it for nil), so an undocumented parameter left out is not reported. Silent when the last argument is a call or `...`. Qbox Lua's code of the same name | W | |
| `fivem/event-argument-type` | a trigger sending a literal string, number or boolean, a table constructor (or a local set to one that nothing else reads, writes or fills and no doc types: found at the name sent), or a name or field a doc types (`---@param name string` sent where the handler takes `number`; only when none of its type's kinds fits), where the `---@param` type of every handler of the event takes no such value; also a table constructor sent where every handler takes a class (another file's or resource's too) or a `{ a: T }` shape, that lacks a required field (not optional, not nil-able), has a named field the type does not (only when it shares one with it; not with a computed key or a class with `[K]` fields), or has a field value that surely does not fit; any other value (a call, an operator, a local no doc types) is checked by what the type engine finds it is, as a parameter checks it (nil-able values and a table given for a class under `cfx.strict` only); on the conditions of `fivem/event-argument-count` (every handler a documented function of the sender's resource), silent on a parameter whose type has a class, alias or `any` member | W | |
| `fivem/net-event-same-side` | `RegisterNetEvent('x', ...)` in a server file when the workspace fires `x` only with `TriggerEvent` and no client sends it (`TriggerServerEvent`): a net event accepts any client's call, so code meant for the server alone becomes callable by players. Silent when the name appears in another string (a wrapper argument, a table of names) or an escrow file may send it | I | |

## fxmanifest.lua

Each manifest's literal entries checked against the resource folder on disk
(URLs and paths with `\` skipped).

| id | flags | level | fix |
|---|---|---|---|
| `fivem/manifest-missing-file` | a script, `ui_page` or `data_file` path that does not exist. Data files are looked up only for the types whose path names a file of the resource (`VEHICLE_METADATA_FILE`, `HANDLING_FILE`, `CARCOLS_FILE`, `VEHICLE_VARIATION_FILE`, `VEHICLE_LAYOUTS_FILE`, `DLC_TEXT_FILE`, the weapon and ped metadata files, ...): `DLC_ITYP_REQUEST` names a streamed `.ytyp`, `AUDIO_WAVEPACK` a folder, the audio `.dat` types a file with another extension | E | |
| `fivem/manifest-path-case` | the file exists with another letter case (works on Windows, not on a Linux server) | W | |
| `fivem/manifest-no-match` | a glob, or a `files` entry, matching no file (a `data_file` glob such as `data/**/carcols.meta` too) | W | |
| `fivem/manifest-missing-import` | `@res/file` where `res` is in the workspace and has no such file | E | |

## FiveM sandbox

From docs.fivem.net "Sandbox": what the server's Lua sandbox blocks or limits.

| id | flags | level | fix |
|---|---|---|---|
| `fivem/sandbox-blocked` | `os.execute`, `io.tmpfile`, `io.popen` with a command other than `ls` / `dir` | E | |
| `fivem/sandbox-path` | a constant file path with a `..` segment | E | |
| `fivem/sandbox-write` | writing into another resource's folder (needs `add_filesystem_permission` in server.cfg) | W | |
| `fivem/readdir-pairs` | `pairs(io.readdir(...))`: it returns a handle, iterate with `:lines()` | E | |
| `fivem/sandbox-setlocale` | `os.setlocale` (cannot change the locale in the sandbox) | W | |

## Database

| id | flags | level | fix |
|---|---|---|---|
| `fivem/sql-parameter-count` | a literal query of a database call (the calls `security/sql-concatenation` reads) whose `?` placeholders do not match the values given as a table constructor (`'... a = ? AND b = ?', { a }`): the driver sends missing ones as NULL, and fails on more values than placeholders (a query without any ignores them); `??` (a column name) counts once, a prepared statement (`MySQL.prepare`, `MySQL.rawExecute`) counts every `?` and is checked only for missing values. Not with named values (`{ id = 1 }`), a list of lists (a batch) or a call or `...` last in the list | W | |
| `fivem/unknown-column` | a column a literal query of a database call names (`INSERT INTO t (a, b)`, `ON DUPLICATE KEY UPDATE a = ...`, `UPDATE t SET a = ?`, `WHERE a = ?` / `IN` / `LIKE`, a plain `SELECT` list; one table, no join or subquery) that the workspace never gives the table (each `CREATE TABLE` of it and `ALTER TABLE ... ADD`, `ADD (...)`, `CHANGE` and `RENAME COLUMN`, in a `.sql` file or in a SQL string of a Lua file), a typo of one it has: one letter off or two neighbours swapped, two letters from eight on (`prise` for `price`, `nmae` for `name`; a trailing number alone differing and names under four letters are left alone, as columns the code may add at run time) | W | |
| `fivem/unknown-state-key` | a key read on a state bag (`Entity(e).state.fuelLevle`, `Player(src).state`, `LocalPlayer.state`, `GlobalState.x` / `['x']`) that no file of the workspace sets (`bag.k = v`, `bag.k += v`, `bag:set('k', v, true)`, `SetStateBagValue(bag, 'k', ...)`, a JavaScript script's `state.set('k', ...)`) or watches (`AddStateBagChangeHandler('k', ...)`), one letter or two swapped neighbours from exactly one key that is (four letters or more; a trailing number, the letter case or `_` alone differing is left alone, as another framework's key read for compatibility, `isdead` / `inv_busy`; a key set by a name, `bag[k] = v`, may be any name-like string literal of the workspace or start as a key built from a literal does, `'status_' .. n`, on that kind of bag: global, player or entity, or any kind for a bag of unknown kind given a `replicated` flag, `bag:set(k, v, true)`; such a key may also be an everyday word the workspace holds as a string, so a read one letter from it, `doors` for `door`, is then left alone) | W | |
| `security/sql-concatenation` | a value joined with `..` into the query of an oxmysql or mysql-async call (`MySQL.query`, `MySQL.single.await`, `MySQL.Async.fetchAll`, `exports.oxmysql:execute`...): an operand after a comparison (`=`, `<`, `>`, `LIKE`), inside a quoted SQL string, or in a `VALUES (` / `IN (` list. A table or column name (`FROM ` .. t, `SELECT a, ` .. c, `INSERT INTO t (` .. cols) is not a value; numbers (`tonumber(x)`, `#t`, arithmetic) and a list alone in its parentheses (`IN (` .. placeholders .. `)`, almost always `?, ?`) are left alone, as is an operand the chain already used as a name (`SET ` .. c .. ` = ` .. c .. ` + 1`). Qbox Lua's code of the same name | W | |

## ox_lib

Only where the manifest loads `@ox_lib/init.lua` for the file's side.

| id | flags | level | fix |
|---|---|---|---|
| `ox/missing-locale` | `locale('key')` (a literal key) where none of the resource's `locales/*.json` files has `key` (nested objects flattened with `.`, as ox_lib reads them); ox_lib then shows the key itself. Only in a file the manifest lists and no other resource imports with `@res/file.lua`, in a resource that loads `@ox_lib/init.lua`, keeps the default folder (no `locales_path`), defines no `locale` of its own and does not call `lib.getLocale` | W | |
| `esx/missing-locale` | `_U('key')`, `_('key')`, `Translate('key')` or `TranslateCap('key')` (a literal key) where no ESX locale table of the resource has `key`: neither a `Locales['<lang>'] = { ... }` in any of its files nor a table a `locales/*.lua` file returns (the two ways es_extended's `Translate` reads them; every language counts, so a key one language has is never reported); ESX then shows `Translation [<lang>][key] does not exist`. Only in a resource that loads `@es_extended/locale.lua`, defines none of the four functions itself, and writes every table with literal keys (a computed key or `Locales` written another way turns the rule off for the resource); same file conditions as `ox/missing-locale` | W | |
| `esx/incomplete-locale` | `_U('key')` (and `_`, `Translate`, `TranslateCap`) with a key some ESX locale table of the resource has and another language lacks: with that language chosen ESX shows `Translation [<lang>][key] does not exist`. Languages are the `Locales['<lang>']` tables and the tables `locales/<lang>.lua` files return; only keys the code asks for count, so a key left in one language and used nowhere is not reported. Same conditions as `esx/missing-locale`, and off when a file writes a language whose name is computed. A hint: community translations of ESX resources often lag | H | |
| `qb/missing-locale` | `Lang:t('key')` (a literal key) where none of the resource's `Locale:new({ phrases = ... })`, `Lang:extend(...)` or `Lang:replace(...)` tables has `key` (nested tables joined with `.`, as `Locale:extend` does; every language counts); qb-core prints `Missing phrase for key` and returns the key itself. Only in a resource that loads `@qb-core/shared/locale.lua` and makes a locale; `phrases` must be a table or a name the same file binds only to tables; same file conditions as `ox/missing-locale` | W | |
| `fivem/missing-translation` | a resource's own translation function: `t('key')` where the resource defines the global `t` (in its own files or in a file its manifest imports from another resource, such as `@tgiann-lib/lib/lang.lua`) and writes `<config>.langs.<lang> = { ... }` tables (the tgiann layout), and no such table has `key` (every language counts; a nested table counts both as `key` and as `key.sub`, since such a `t` may split the key at its dots). Also the first argument of a global function of the resource that passes its first parameter straight to `t` (`function Notify(msg, ...) notif(t(msg, ...)) end`, an imported file's too), on the side that definition runs (an `if IsDuplicityVersion()` branch counts; a definition of the same name that does not pass it to `t` and runs on the same side turns that name off); same file conditions as `ox/missing-locale` | W | |
| `fivem/incomplete-translation` | `t('key')` (or a function passing its first parameter to `t`, as for `fivem/missing-translation`) with a key one `<config>.langs.<lang>` table of the resource has and another lacks: with that language chosen the player sees `[key] Missing translation` (a language file left empty, or a key added to one language only). Only keys the code asks for count. Off when a file writes a language whose name is computed | W | |
| `ox/cache-ped` | `PlayerPedId()` | I | `cache.ped` |
| `ox/cache-playerid` | `PlayerId()` | I | `cache.playerId` |
| `ox/cache-serverid` | `GetPlayerServerId(PlayerId())` | I | `cache.serverId` |
| `ox/cache-vehicle` | `GetVehiclePedIsIn(<own ped>, false)` (`cache.vehicle` is `false` on foot, not `0`) | I | |
| `ox/cache-weapon` | `GetSelectedPedWeapon(<own ped>)` (`cache.weapon` is `false` when unarmed) | H | |
| `ox/cache-resource` | `GetCurrentResourceName()` | I | `cache.resource` |
| `ox/request-asset` | a request-and-wait loop for a model / dict / asset that only requests, waits and checks the clock (a loop that also calls anything else, a cancel key or a loading overlay, is left alone) | I | |
| `ox/callback` | ESX / QBCore callbacks | H | |
| `ox/notify` | native or framework notifications | H | |
| `ox/text-ui` | per-frame help text | H | |
| `ox/progress` | framework progress bars | H | |
| `ox/closest` | entity pool scans that measure distances, framework closest-entity helpers | H | |
| `ox/keybind` | key polling in a loop, `RegisterKeyMapping`; not in a loop that draws (`Draw*`), blocks controls (`DisableControlAction`) or calls a `*ThisFrame` native every frame anyway | H | |
| `ox/add-command` | manual `chat:addSuggestion` in a server file that does not use `lib.addCommand` (server only) | H | |
| `ox/raycast` | hand-rolled asynchronous shape tests (`StartShapeTestLosProbe`; not the synchronous probe, read in the same frame) | H | |

## ai-lib

Where `aiLib` comes from ai-lib: a resource that loads `@ai-lib/init.lua`, or one
that carries a copy (ai-core's `bridge/lib/`). ai-lib loads `aiLib.<name>` on
first use from `lua/<side>/<name>.lua`, else `lua/shared/<name>.lua`; that layout
gives each module its side, and `aiLib.` completes only the modules of the
file's side.

| id | flags | level | fix |
|---|---|---|---|
| `ai/wrong-side` | `aiLib.<name>` in a client file when ai-lib has the module only on the server, or the reverse (ai-lib raises an error on first use). Shared files are left alone: they can test `aiLib.side` | E | |
| `ai/cache-ped` | `PlayerPedId()` in a client file | I | `aiLib.cache.ped` |
| `ai/cache-playerid` | `PlayerId()` | I | `aiLib.cache.playerId` |
| `ai/cache-serverid` | `GetPlayerServerId(PlayerId())` | I | `aiLib.cache.serverId` |
| `ai/cache-vehicle` | `GetVehiclePedIsIn(<own ped>, false)` (`aiLib.cache.vehicle` is `false` on foot, not `0`) | I | |
| `ai/cache-weapon` | `GetSelectedPedWeapon(<own ped>)` (`aiLib.cache.weapon` is `false` when unarmed) | H | |

With ox_lib loaded as well, these replace `ox/cache-ped`, `ox/cache-playerid`,
`ox/cache-serverid`, `ox/cache-vehicle` and `ox/cache-weapon`. ai-lib's own
files (`init.lua`, `lua/`) are left alone.

## Lua performance

| id | flags | level | fix |
|---|---|---|---|
| `perf/concat-in-loop` | `s = s .. x` on the same variable inside a loop (quadratic); not a local declared in that loop, which starts over on every iteration | W | |
| `perf/table-insert-append` | `table.insert(t, v)` with two arguments | H | `t[#t + 1] = v` |
| `perf/sequential-index-keys` | `{ [1] = a, [2] = b, ... }` (goes to the hash part) | I | `{ a, b, ... }` |
| `perf/constant-table-in-loop` | a constant table passed to a library function inside a loop body | H | |
| `perf/closure-in-loop` | a function passed to a Lua library function (`table.sort`, `string.gsub`, `pcall`) in a loop that never waits, using no local of the loop | H | |
| `perf/global-in-loop` | off by default: `math.floor(x)` (math, string, table, utf8, bit32) called in a `for` loop that never waits, once per name and loop | H | |
| `perf/runtime-load` | `load` / `loadstring` with a non-constant chunk | I | |

## Type checks beyond LuaLS

| id | flags | level | fix |
|---|---|---|---|
| `type/readonly-write` | `t.x = v` where `x` is a `readonly` field of `t`'s type (`.tlua` `readonly x: T` in an interface or table type, `---@type { readonly x: T }`, `Readonly<T>`); a write through a local of the same function set to a `setmetatable` call, or to a table constructor that does not set that field, is the table being made and is not reported (`as const` makes none). An error under the `.tlua` strict profile. TypeScript's read-only property | W | |
| `type/no-overlap` | `x == 'c'` or `x ~= 'c'` (a string, number or boolean literal) where `x` can never hold the literal: neither its declared type nor its type at the test takes it (`---@param kind 'car'\|'boat'` then `kind == 'bike'`, a `number` compared with a string, a field's literal union); only a value a doc types (a `---@param`, a `---@type` local, a `---@field`: an inferred type misses writes elsewhere), silent on `nil` and when a member of the type is unknown, `any`, a generic or not a basic type or class; also `type(x) == 'tabel'`, a name one or two edits from one `type()` gives (CfxLua's own, `vector3`, are left alone); also a value an earlier test of the same local in the same function already ruled out (`if kind == 'car' then ... elseif kind == 'car'`, `if kind == 'boat' then return end` then `kind == 'boat'`), only for a local or parameter never written after its declaration. TypeScript's "no overlap"; `---@diagnostic disable-next-line: impossible-comparison` (EmmyLua's name for it) silences it too | W | |
| `type/bad-operand` | an operand Lua raises an error on: a boolean, function or table in arithmetic, `..` or `<` / `<=` / `>` / `>=`, `#` on a number, boolean or function, a number ordered against a string (`n < '3'`); only a value whose type a contract gives (a literal, a doc-typed local or class field not written earlier in the function, a documented call, a local set once from a literal or a documented call); by default when every member but nil fails, with `cfx.strict` when one does, and a string in arithmetic (converted at run time) | W | |
| `type/format-argument` | `string.format(fmt, ...)` or `('...'):format(...)` with a literal format: fewer values than conversions (Lua raises an error), more values than it uses (left out), a conversion Lua does not know or a lone `%`, a value a conversion raises an error on (`%d` / `%x` / `%c` given a number literal with a fraction, a number conversion given a boolean, function or table, `%q` a table or function; a value whose type a contract gives, as `type/bad-operand`; with `cfx.strict` also a string, converted at run time) | W | |
| `type/and-falsy-or` | `c and nil or b` / `c and false or b`: always `b`, since the `and` side is never truthy (`url:find('^nui') and nil or baseOf(url)` never gives nil); the `a and x or y` idiom needs a truthy `x` | W | |

## Readability and naming

| id | flags | level | fix |
|---|---|---|---|
| `style/redundant-boolean-return` | `if c then return true else return false end` with a boolean `c` | H | `return c` |
| `style/string-key-access` | `t["name"]` with an identifier-like key (not on `exports`) | H | `t.name` |
| `naming/local` | a local variable or local function not in camelCase | I | rename |
| `naming/const` | a `<const>` local holding a literal not in UPPER_SNAKE | I | |

## Stream folders

Not lint: `cfx-lua-ls stream <folder>`, the editor command "CfxLua: Check
Stream Folders" (findings in the Problems panel on the stream files) and the MCP
`stream_audit` tool check every resource's `stream/` and `stream_enhanced/`
folders on request (a `stream_enhanced/` file is compared only with other
`stream_enhanced/` files, the Enhanced file version is expected there and the
size of a file of that version is not read). Only the
header and the system pages of each file are read; escrow files are counted.
The table is `RULES` in `crates/ide/src/stream_audit.rs`.

| Code | What | Level |
|---|---|---|
| `stream/unreadable` | A file the game cannot load: empty, an XML export, inflated pages without the `RSC7` header (an extracted copy), binary data saved as text (`EF BF BD` in place of bytes), a version GTA V Legacy does not have, broken or cut compressed data | E |
| `stream/oversized` | More than 16 MiB of physical (graphics pages) or virtual (system pages) memory, the sizes FiveM's "Oversized assets can and WILL lead to streaming issues" warning prints (equal on all 274 files of corpus A it warned about and that are still the same); the textures, their total and the three largest are listed | W |
| `stream/duplicate` | The same file name (with extension) streamed from two places, once per name: warning when the sizes differ (the game keeps one, such as two maps replacing the same `ymap` / `ybn`), information when every copy has the same size (players download each) | W / I |
| `stream/vehicle-without-model` | A `vehicles.meta` that a `VEHICLE_METADATA_FILE` data file of its resource names (`CVehicleModelInfo__InitDataList`) defines a vehicle whose `modelName` is neither a `.yft` in a stream folder of the workspace nor a GTA V model: spawning it gives nothing. One finding per file, naming the vehicles | W |

## Syntax messages

- `..=` gets its own message ("`..=` is not supported in CfxLua; write `s = s .. x`")
  instead of the generic error; the ESX docs list it as a Lua 5.4 feature, but FiveM
  does not build the patch for it.

## Not adopted

Advice from the sources that is wrong or conflicts with our conventions:

- `fivem/client-net-no-source-check` (a client net handler that never tests
  `source`): the same page says client checks "can be easily be overridden"
  and cheats trigger events in any context; the boundary is the server, which
  `fivem/unchecked-net-arg` covers. A hint on nearly every client handler
  would bury the rest.
- `fivem/source-65535` (flagging a client handler that compares `source` with
  `65535`): docs.fivem.net "Server security" recommends exactly that check
  (`if source ~= 65535 then return end`; the server sends `65535`).

- `table.remove(t, i)` replaced by `t[i] = nil` (ESX): leaves a hole in the array.
- "`#t` is O(n)" (effective-fivem-lua): it is O(log n); a running count is still
  faster in an append loop.
- `if GetInvokingResource() then return end` as net event protection: not verified; the FiveM "Server security" page does not mention it.
- Event naming `resource:side:event` and "past tense" event names: style, varies by
  project; no diagnostic.
- Function-size, parameter-count and "no boolean parameters" advice: judgement
  calls, no diagnostic.
