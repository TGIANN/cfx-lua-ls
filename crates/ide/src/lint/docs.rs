//! One line per rule: what it flags and why. Shown by `check --format sarif`, the
//! MCP `rules` tool and docs/RULES.md.

const CORE_RULE_DOCS: &[(&str, &str)] = &[
    ("unused-local", "A local variable, function or parameter that is never read (LuaLS)."),
    ("unused-vararg", "A function takes `...` and never uses it (LuaLS)."),
    ("unused-label", "A `::label::` no `goto` jumps to (LuaLS)."),
    ("redefined-local", "A local that hides another local of the same name from an outer scope (LuaLS)."),
    ("trailing-space", "Spaces or tabs at the end of a line (LuaLS)."),
    ("empty-block", "An `if`, loop or `for` with an empty body (LuaLS)."),
    ("code-after-break", "Statements after `break` in the same block never run (LuaLS)."),
    (
        "undefined-global",
        "A global no file of the same resource and side defines, that is not in the library, `diagnostics.globals` or a manifest import. Silent when the resource has escrow files, a dynamic manifest or an import outside the workspace. Names the closest global of the library or the file (`GetPlayerPedd` → `GetPlayerPed`, `null` → `nil`, `this` → `self`) with a quick fix that `--fix` never applies.",
    ),
    (
        "lowercase-global",
        "A global set with a lower-case name that no other file of the resource reads: usually a missing `local` (LuaLS; silent when escrow files could read it).",
    ),
    ("unbalanced-assignments", "Fewer values than variables, and the last value cannot return several (LuaLS)."),
    ("redundant-value", "More values than variables: the extra values are dropped (LuaLS)."),
    ("duplicate-index", "The same key twice in one table constructor: the first value is lost (LuaLS)."),
    ("newline-call", "A line starting with `(` continues the previous line as a call (LuaLS)."),
    ("count-down-loop", "A numeric `for` from a larger to a smaller bound without a negative step never runs (LuaLS)."),
    (
        "deprecated",
        "A field, global or export whose definition in the workspace is marked `---@deprecated` (LuaLS); the message carries the definition's advice. Framework bridges mark their old API this way. A hint, still struck through, in the resource that holds the definition.",
    ),
    (
        "unreachable-code",
        "Statements after an `if` whose every branch (with an `else`) returns or calls `error`, a `do` / `repeat` block that does, or a `while true` loop without `break` (LuaLS; a `return` inside a `for` or `while` loop does not count, the loop may not run).",
    ),
    ("redundant-return", "A `return` without values as the last statement of a function (LuaLS)."),
    (
        "unused-function",
        "A function stored in a local that nothing calls, or that only other unused functions call (LuaLS).",
    ),
    (
        "ambiguity-1",
        "`a + b or 0` and `a or 0 + 1`: `or` binds looser than arithmetic and `..`, so the literal is likely in the wrong place (LuaLS; `a or 'text' .. b` is left alone, the fallback message it builds is the usual intent).",
    ),
    ("duplicate-doc-field", "A `---@field` key given twice for one class in the file (`fun` fields are overloads and may repeat) (LuaLS)."),
    ("duplicate-doc-param", "A `---@param` name given twice in one doc block (LuaLS)."),
    (
        "undefined-doc-param",
        "A `---@param` naming no parameter of the function the doc block sits on, or a block on a statement without a function (LuaLS).",
    ),
    ("doc-field-no-class", "A `---@field` in a doc block without a `---@class` above it (LuaLS)."),
    ("unknown-cast-variable", "`---@cast x` where no local `x` is visible and no global `x` is known (LuaLS)."),
    ("unknown-diag-code", "A code in `---@diagnostic` that neither LuaLS nor this server has and that is one or two letters from one of theirs: a typo (LuaLS reports every unknown code; servers run other linters too)."),
    ("unknown-operator", "A `---@operator` name LuaLS does not know (`add`, `sub`, `concat`, `call`, ...) (LuaLS)."),
    ("duplicate-doc-alias", "A `---@alias` declared twice in the file, or named like a `---@class` of the file (LuaLS)."),
    (
        "undefined-doc-class",
        "A `---@class` parent that no class of the workspace or the library declares; silent where `undefined-doc-name` is (LuaLS).",
    ),
    ("circle-doc-class", "A `---@class` that, through its parents, inherits from itself (LuaLS)."),
    ("newfield-call", "A call in a table constructor whose arguments start on a later line: `{ print\\n'a' }` is one field, `print('a')` (LuaLS)."),
    (
        "duplicate-set-field",
        "One function field of one object defined twice in the same branch of the file (`function M.f()` twice); other `if` branches and other files are left alone (LuaLS).",
    ),
    ("close-non-object", "`local x <close> = v` where `v` is a number, string or boolean, or there is no value (LuaLS)."),
    (
        "missing-return",
        "A function with a required `---@return` (not optional, not nil-able, not `any`) whose end can be reached without a `return`; an empty body is a declaration and is left alone in every file, not only `---@meta` ones (LuaLS).",
    ),
    (
        "missing-return-value",
        "A `return` with fewer values than the function's `---@return` lines require; a call or `...` last counts as enough (LuaLS).",
    ),
    ("redundant-return-value", "A `return` with more values than the function's `---@return` lines give (LuaLS)."),
    (
        "redundant-parameter",
        "More arguments than any definition of the function takes (a `:` call counts `self`). Functions of the caller's own resource (a `.tlua` import is the module's function) and the Lua library only (the library's definition of a shadowed global counts too); silent when a definition takes `...`, has `---@overload` or `---@type`, is not a plain function, or is a local assigned again (LuaLS).",
    ),
    (
        "missing-parameter",
        "Fewer arguments than every definition of the function requires: documented parameters that are not optional, nil-able or `any`, and that the body does not test for nil (`if not x`, `x or d`, `x == nil`, `type(x)`; LuaLS goes by the doc alone). A `:` method counts `self`; a call or `...` last counts as enough; only functions of the caller's own resource (LuaLS).",
    ),
    ("discard-returns", "A call statement whose function is `---@nodiscard` (a local function, a workspace function or the library's: `string.format(...)` alone) (LuaLS)."),
    (
        "param-type-mismatch",
        "An argument whose type surely does not fit the `---@param` type of a function of the same file. A documented function passed for a `fun(...)` parameter is held to that shape (its parameters take what the shape passes, it requires no more, its returns fit). Silent when either side is a type declared elsewhere, a generic, an alias or another `fun` shape, and for the rest of a file whose flow budget ran out (LuaLS). On a native: a string or function for an `integer`, `number` or `boolean` parameter, which FiveM passes as the string's address; a handle of another kind (a ped for a player, a vehicle for a ped) from a native's call or a local set once from one.",
    ),
    (
        "assign-type-mismatch",
        "A value written to a field of a `---@class` of the same file that surely does not fit the field's `---@field` type. Deviations from LuaLS: the value must be a literal, constructor, call or a fixed `---@type` local, or a name or field a doc types where none of its members fits (`a or b` and partly fitting names may be narrowed where the inference does not see; they are checked with nil, `cfx.strict`), and nil is not checked.",
    ),
    (
        "cast-local-type",
        "A local assigned a value that surely does not fit its `---@type` (or a parameter its `---@param`). Deviations from LuaLS: a local typed by its first value is not checked (`local found = false`, then `found = item`), the value must be a literal, constructor, call or a fixed `---@type` local, or a name a doc types where none of its members fits, and nil is not checked.",
    ),
    (
        "return-type-mismatch",
        "A returned literal, table or function, or a name or field a doc types where none of its members fits, that surely does not fit the function's `---@return` type at that position; other values (names, calls) and functions with `---@overload` are left alone, and nil is not checked (LuaLS).",
    ),
    (
        "missing-fields",
        "A table constructor where a `---@class` of the same file is expected (`---@type`, a `---@param`, a field) that leaves out required `---@field`s: not optional, not nil-able; parents included. Silent when a parent is declared in another file or a key is computed (LuaLS).",
    ),
    (
        "need-check-nil",
        "A local used as an object (`x.f`, `x:m()`, `x()`) or written key (`t[x] = v`) that may still be nil there: its doc comment says so (`---@type T?`, `---@param x? T`), or it is set from a call whose `---@return` may give nil (`io.open`, `tonumber`; with `cfx.strict` also an undocumented function of the file; by default not when another name of the same `local v, err = f()` is tested first), and no check before it rules nil out (`if x`, `x and`, `if not x then return end`, `type(x) == 'table'`, `assert(x)`, `while not x do x = f() end`, `x == K` with `K` never nil, a refill in the branch that saw nil, a test kept in a local: `local ok = x and f(x)`, then `if ok then x.y end`). `x?.f` is checked by the operator. Deviation from LuaLS: upvalues read inside another function are not checked, and other locals typed only by their values never are. A known gap that still warns: a loop bounded by `#(x or {})`.",
    ),
    (
        "inject-field",
        "A field written (`v.f = x`, `function v.f()`) on a value of a `---@class` that the class does not declare and no code defines on the class's own variable (`---@class C` above its `local` or global, `self` in its methods, its table constructor); on a `---@type { a: T }` local, a field its shape does not have. With `---@class (exact) C`, writes on the class's own variable and constructor fields beyond the `---@field`s too. With `cfx.strict`, a named field of a table constructor given where classes are expected (`---@type C`, a parameter) that none of them has (TypeScript's excess property check), for another file's classes too, not when the constructor shares no field with them. A global given a class by `---@type` or a cast (`G = {...} as I`) in another file is checked in every file. The object's type is taken where it is written: after `x = x or {}` it is `C|table`, and after an untyped `G = {}` earlier in the same flow (a handler sees the flow where it is written), which takes any field. Narrower than LuaLS: only classes declared in this file alone (parents too), without `[K]` index fields; a name written as a field in another file of the resource keeps it silent.",
    ),
    (
        "invisible",
        "A `---@field private` field read or written outside its class (the class's own variable, `self` in its methods, a function stored on it; in `.tlua` a `local` or global first written `{ ... } as T`; a method on a class table another file of the resource makes), or a `---@field protected` one outside the class and its subclasses. The class may be declared in any file, as in LuaLS; `Lua.doc.privateName` / `protectedName` patterns are not read.",
    ),
    (
        "await-in-sync",
        "Off by default, as in LuaLS. A call of a `---@async` function (or one taking an async function it calls) from a function not marked `---@async`; the main chunk counts as async. Async functions: those with `---@async` above them or on their header's line (`function () ---@async`), locals and parameters typed `async fun()`, and the library's `coroutine.yield`. FiveM's `Wait` is not marked async in the library, so plain `Wait` calls are not reported.",
    ),
    (
        "not-yieldable",
        "Off by default, as in LuaLS. An async function passed to a parameter that is not typed `async fun()` or `any` (and is not `...`), when the called function does not call it itself.",
    ),
    (
        "cast-type-mismatch",
        "`---@cast x T` (without `+` / `-`) on a local or parameter whose doc comment declares a type `T` does not fit, as LuaLS's `canCastType` (a subclass or one member of a union fits: `---@type string|boolean`, then `---@cast x number` does not). Locals typed only by their values are not checked. In `.tlua`, `v as T` is also checked: an error when neither `v`'s type fits `T` nor `T` fits it (TypeScript's TS2352: `5 as string`, a literal outside a literal union), each entry of a table constructor against `T`'s field; `as const` is not checked. The `.tlua` strict profile makes it an error.",
    ),
    (
        "global-in-nil-env",
        "A global read or written where `_ENV` is nil: after `local _ENV`, `local _ENV = nil` or (later in the file) `_ENV = nil`.",
    ),
    (
        "undefined-env-child",
        "A global read or written where `_ENV` holds a value typed `---@type C` that has no such field (`---@type iolib` then `_ENV = io`: `stderr` is there, `print` is not). An `_ENV` without a type annotation silences undefined-global instead.",
    ),
    (
        "incomplete-signature-doc",
        "Off by default, as in LuaLS. A function with some `---@param` / `---@return` lines that leaves out a parameter (not `self` or `_`) or a returned value. A `.tlua` file under the strict profile gets `implicit-any` and `missing-return-type` instead.",
    ),
    (
        "missing-global-doc",
        "Off by default, as in LuaLS. A global function (`function F()`, `F = function`) without a doc comment, or with parameters or returned values its doc comment does not describe.",
    ),
    (
        "missing-local-export-doc",
        "Off by default, as in LuaLS. The same for a local function stored on a local table the file returns (`M.f = f`, `return M`).",
    ),
    (
        "global-element",
        "Off by default, as in LuaLS. Any global written (`G = 1`, `function G()`) that is not in `diagnostics.globals`, the library or under a `---@class`: for code bases that keep everything local.",
    ),
    (
        "different-requires",
        "`require 'x'` naming a file that this file or another file of the resource requires under another name (`a.b` and `a/b`, `@res.a.b` from inside `res`), resolved as ox_lib's module loader does.",
    ),
    (
        "no-unknown",
        "Off by default, as in LuaLS. A local or loop variable whose type the inference cannot tell. Only locals: LuaLS also checks globals and fields.",
    ),
    (
        "implicit-any",
        "`.tlua` strict profile only (TypeScript's `noImplicitAny`): a parameter nothing types: no `: T` of its own, no `---@param` (`---@vararg T` for `...`), no `---@type fun(...)` or `---@overload` on its function, no parent class method it overrides, and no `fun(...)` its function is passed as (a local function passed by name too): a documented function's, a library function's (the `---@overload` the arguments pick: `AddEventHandler('onResourceStop', function(name) end)`; a `---@generic` bound by the other arguments: `table.sort(xs, function(a, b) end)`), a native's callback (`RegisterCommand`, `AddStateBagChangeHandler`), a plugin's (`lib.callback.register`, `lib.onCache`), or a field of the class a table is given as (`__index` of `setmetatable`). An untyped `...` gives nothing: a net event's arguments come from a client and are typed by hand. `_` and an untyped `...` are reported too, as TypeScript does (7006, 7019): write `_: any`, `...: T`.",
    ),
    (
        "missing-return-type",
        "`.tlua` strict profile only: a function that returns a value and declares no return type (`): T`, `---@return`, `---@type fun(...)` or `---@overload` on it) and is not passed or put where a `fun(...)` type is expected (a callback, a local function passed by name, `local f: fun(): number = function`, a field of a typed table), nor a method its class types (a `fun` field, a parent's method that declares its returns). TypeScript infers such a return; `.tlua` asks for it, so a function's signature is written once and checked in every caller. The quick fix (and `check --fix`) writes the inferred list when every value of it is known and not `any`, each nil-able when the end of the body can be reached; none for `return ...`.",
    ),
    ("import-not-found", "A `.tlua` `import` whose path names no `.tlua` file of the resource (relative to the importing file: `./x`, `../shared/x`), or a name the module does not export."),
    ("readonly-import", "A `.tlua` imported name assigned: an import is read-only, as in TypeScript; the module may export a function that sets it."),
    ("table-shape", "`.tlua` under the strict profile: a local made from a table constructor with no type gets a field the constructor does not list, or an element / computed key when it lists none (`local t = {}` then `t.x = 1`, `t[#t + 1] = v`, `table.insert(t, v)`). The table's type is fixed where it is made, as a TypeScript object literal's: list the field or type the local (`local t: Item[] = {}`); the fix writes the type the writes give. `function t.f()` stays allowed."),
    ("module-global", "A `.tlua` file sets a global (`X = v`, `function X()`, `_G.X = v`): a `.tlua` file is a module, so it uses `local` and shares with `export`. A global other code reads (a library's `config`) is named by `declare global X: T`; a Lua 5.5 `global` declaration is one on purpose too."),
    ("misplaced-export", "A `.tlua` `export` or `import` inside a function or block, or `export function` on a field or method (`export function M.f`): only a plain name at the top of a module."),
    ("import-order", "A `.tlua` import of a module that does not run before the importing file on a side the file runs on: not listed for that side, or listed after it (two modules importing each other is one). Modules load in fxmanifest.lua order."),
    ("declaration-conflict", "`.tlua`: a `declare event`, `declare state`, `declare export` or `declare global` whose name another declaration in the workspace (for a global: in its resource) gives another type. Neither is used: the events, states or exports of that name are checked as if undeclared."),
    ("undeclared-event", "`.tlua`, strict profile: an event sent or handled (`TriggerServerEvent`, `RegisterNetEvent`, ...) whose name starts `ns:` where the workspace declares events of `ns` (`declare event 'ns:x'(...)`) but not this one, with the closest declared name. A namespace with no declaration and a name without `:` (`playerDropped`) are not checked."),
    ("flow-budget", "A check skipped because following the flow (the narrowing of `if x then`, `x and x.y`, `assert(x)`) to it took too long: each read and each check has a budget of 20,000 statements walked back, a file 4,000,000 in all (obfuscated one-line files). Shown once a file, at the first such place; no error is reported there instead of a wrong one."),
    ("typed-after-untyped", "A `.tlua` local list with a typed local after an untyped one (`local a, b: T`): a local list is typed only up to its first local without a type, so the later type would be dropped."),
    ("fun-return-local", "A `.tlua` local list where a local whose name looks like a type (capitalised, or a built-in type name) follows a local typed `fun(...): R`: the `fun` type returns one value there, so `local f: fun(): A, B = g` declares `B` as a second local. `(fun(): A, B)` gives two returns."),
    ("too-many-locals", "A `.tlua` file whose main chunk declares more than Lua's 200 locals, imports counted: `import * as m` takes one for a whole module."),
    ("unused-expect-error", "`---@diagnostic expect-error` (TypeScript's `@ts-expect-error`; `expect-error: a, b` for some codes only) whose next line has no error or warning of those codes to silence: the suppression outlived the problem. The line's diagnostics of those codes are silenced, the index's included."),
    (
        "name-style-check",
        "Off by default, as in LuaLS. A local, parameter, function, global, table field, module, required module, `class(...)` result or `<const>` name that breaks its rule in `Lua.nameStyle.config` (EmmyLuaCodeStyle's keys: `local_name_style`, `function_name_style`, ...; `snake_case`, `upper_snake_case`, `camel_case`, `pascal_case`, `ignore` lists and `pattern` regexes with `$1` group rules). The defaults are EmmyLuaCodeStyle's: snake_case, globals and constants also UPPER_SNAKE, classes and required modules also PascalCase.",
    ),
    (
        "spell-check",
        "Off by default, as in LuaLS. A lower-case word of more than three letters in a name (`getPlayerNmae` -> `Nmae`) or in a short string that is not in LuaLS's English and Lua dictionaries or `Lua.spell.dict`. The quick fixes add the word to `Lua.spell.dict` or replace it with one of the closest dictionary words.",
    ),
    (
        "codestyle-check",
        "Off by default, as in LuaLS. Where the file differs from what the formatter would write: indentation, spaces around tokens, quote style, statement semicolons, call parentheses and the final line break, with the style of the file's `.editorconfig` (else `Lua.format.defaultConfig`).",
    ),
    (
        "unnecessary-assert",
        "Off by default; LuaLS 3.19.2 has the check but does not register it. `assert(x)` whose first argument the code fixes as never nil or false: a literal, a table or function expression, a library or native function that exists where the file runs (`assert(string.lower)`; not `unpack`, not a native of the other side). Locals, fields, lookups and calls are left alone even when their type says truthy: a `---@param x string` checked at run time may still be nil.",
    ),
    (
        "undefined-field",
        "A field read (`v.f`, `v:m()`) on a value of a `---@class` that neither the class nor its parents declare and no code writes under that name. Narrower than LuaLS: a class this file alone declares, or one only other files of the resource or of the resources it names declare (not while one of those resources has files that cannot be read), parents too, without `[K]` index fields or a basic parent such as `table`; a name written as a field anywhere in the file, in another file of the resource or in a resource it names, or a computed write in the file, keeps it silent. Also a field read on a value a doc types (with `cfx.strict` any value) as only numbers, booleans or strings (`n:upper()` on a `number`), and with `cfx.strict` a field only some classes of a union have. What a documented function of another file or an export returns (`exports.res:get()`) has its `---@return` class. Without docs, a field read on a table the resource builds from constructors only (`Config.Itmes`, or what the handlers of a callback waited for return) that is one typo away from exactly one of its fields (`Items`), with a quick fix, unless the resource writes that name, holds it as a string, or fills the table some other way (a computed key, `setmetatable`, the table handed to a function).",
    ),
    (
        "undefined-doc-name",
        "A type in a `---@type`, `---@param`, `---@return`, `---@field`, `---@class` parent, `---@alias` or `---@cast` that no `---@class`, `---@alias` or `---@enum` of the workspace or the library declares, that is not builtin and not a generic of the file (LuaLS). Another language's name (`int`, `Object`) gets Lua's; a misspelt builtin or declared name (`booleanab`, `Playre`) gets \"did you mean\" and a quick fix.",
    ),
    (
        "fivem/unknown-export",
        "`exports.res:Name()` where `res` is in the workspace, all its exports are known, and none is called `Name`: the call fails with \"No such export\".",
    ),
    (
        "fivem/unknown-event",
        "`TriggerEvent`, `TriggerServerEvent`, `TriggerClientEvent` or a latent form with a literal name no handler of the workspace registers, while a handler is registered for the same name in other letter case (`res:OpenShop` against `res:openShop`) or without quotes or spaces around it (`'\"res:open'`): event names match exactly, so the event reaches no one. A name only near another one is not reported, since most such events are for resources outside the workspace to listen to.",
    ),
    (
        "fivem/unknown-anim-clip",
        "A literal clip name passed with a literal dict (`TaskPlayAnim(ped, 'dict', 'clip')`, `PlayEntityAnim`, `GetAnimDuration`, ...) that the dict does not have. The dict's clips come from the workspace's stream `.ycd` files of that name (they replace the game's), else from GTA V's list; nothing is reported when a file cannot be read (escrow) or keeps a clip by hash only. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-model",
        "A model name that is neither a GTA V model nor a stream file of the workspace, reported only when a name within two edits exists (one for names of up to four letters), since the model may come from a resource outside the workspace. Checked: a string, `` `x` `` or `joaat('x')` / `GetHashKey('x')` in the model argument of a native (`RequestModel`, `CreateVehicle`, `IsVehicleModel`, `GetClosestObjectOfType`, ...) or of a spawn helper (`ESX.Game.SpawnVehicle`, `QBCore.Functions.SpawnVehicle`, `lib.requestModel`, `tgiCore.spawnVehicle`, ...); a hash in a table field named `model`, `...Model`, `vehicle`, `prop`, `ped` or `object`. Only completed and hovered: a plain string in such a field (it may name a phone or a display name), a `GetEntityModel(e)` comparison and the natives that ask whether an entity is a model or a model exists (`IsVehicleModel`, `IsModelValid`, ...), since asking about a model the server lacks is correct code. Not in RedM resources. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-weapon",
        "A weapon, component, ammo type or pickup name that is neither in GTA V's weapon files nor in a weapon `data_file` meta of the workspace, reported only when a game name of the same kind is within two edits. Checked: a string, `` `x` `` or `joaat('x')` / `GetHashKey('x')` in the weapon argument of a native (`GiveWeaponToPed`, `GiveWeaponComponentToPed`, `SetPedAmmoByType`, `CreatePickup`, ...), of `lib.requestWeaponAsset` and of ESX's `xPlayer.addWeapon` and its siblings. Only completed and hovered: the natives that ask (`HasPedGotWeapon`, `IsWeaponValid`, ...) and a `GetSelectedPedWeapon(ped)` comparison. Not in RedM resources. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-radio-station",
        "A radio station name that is not in the FiveM docs' list of stations (`RADIO_01_CLASS_ROCK`, ... and `OFF`), reported only when one is within two edits, in the station argument of `SetVehRadioStation`, `SetRadioToStationName`, `SetEmitterRadioStation` and the other radio natives. Not in RedM resources. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-zone",
        "A string compared with `GetNameOfZone(...)` that is no zone name of the FiveM docs' list: written in lower case (the native returns upper case, so it never matches) or within two edits of a zone name. Not in RedM resources. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-key-mapping",
        "A `RegisterKeyMapping` input mapper (`keyboard`, `mouse_button`, `pad_digitalbutton`, ...) or default key that the FiveM docs' input mapper lists do not have, reported only when a listed name is within two edits; case does not matter and an empty key (no default) is fine. Not in RedM resources. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/unknown-item",
        "An item name no item list of the workspace has, in the item argument of an inventory call (`tgiCore.addItem`, `xPlayer.addInventoryItem`, `Player.Functions.AddItem`, `exports.ox_inventory:AddItem`, `ESX.RegisterUsableItem`, ...). The lists: tgiann-inventory `data/items.json` / `data/weapons.json`, ox_inventory `data/items.lua` / `data/weapons.lua`, qb-core `QBShared.Items`, plus `INSERT INTO items` in `.sql` files and items registered at run time. Off when the workspace has no list.",
    ),
    (
        "fivem/unknown-anim-dict",
        "A literal animation dictionary (`RequestAnimDict`, `TaskPlayAnim`, ...) that is neither in GTA V nor a stream `.ycd` of the workspace, reported only when a name within two edits exists. Off with `\"cfx.gameAssets\": false`.",
    ),
    (
        "fivem/export-wrong-side",
        "An export the resource registers only on the other side: exports live in each side's Lua state, so a server script cannot call a client export or the reverse.",
    ),
    (
        "fivem/export-dot-call",
        "`exports.res.Name(a)`: exports take `self` first, so `a` is dropped; call with `:`.",
    ),
    (
        "fivem/nui-message-encoded",
        "`SendNUIMessage(json.encode(t))`: `SendNUIMessage` encodes the table itself, so the page gets a JSON string.",
    ),
    (
        "fivem/nui-message-unhandled",
        "`SendNUIMessage({ action = 'x' })` or `SendNui('x', data)` (a function sending its parameters as the message's fields) where the resource's NUI page has no listener for `'x'`, by the page library a plugin describes. Only when every listener of the page's TypeScript sources is read.",
    ),
    (
        "fivem/nui-message-type",
        "The data sent with an NUI action against the TypeScript type its listener reads (`listen<T>('x')`): a table lacking a required field or giving one the type has not, a literal of another kind.",
    ),
    (
        "fivem/nui-payload-unchecked",
        "Where `fivem/nui-message-type` cannot weigh the data sent with an NUI action: a field the page's type wants whose value's type is not settled or that is not weighed (a local written again, an operator, a field no doc types), inside nested tables too, or the whole data, so \"no mismatch\" and \"not checked\" read apart.",
    ),
    ("fivem/nui-callback-uncalled", "A `RegisterNUICallback('x')` the resource's NUI page never requests."),
    (
        "fivem/nui-callback-field",
        "A field of a `RegisterNUICallback('x', function(data, cb))` handler's `data` that the NUI page does not send for `'x'` (its requests each send an object literal or name their data type, or its `NuiCallbacks['x']` gives the data).",
    ),
    (
        "fivem/event-argument-field",
        "A field an event handler reads on a parameter (`RegisterNetEvent('res:x', function(data) ... data.y ...)`) that no trigger of the event sends (every trigger sends a table constructor there); a callback handler's against its waits.",
    ),
    (
        "fivem/nui-callback-reply",
        "A `cb(v)` in a `RegisterNUICallback('x')` handler against the reply type the NUI page waits for (its requests' `request<Reply>('x')`, all the same, or `NuiCallbacks['x']['reply']`).",
    ),
    ("fivem/manifest-missing-file", "A script, `ui_page` or `data_file` path (for the types that name a file: vehicles, handling, carcols, layouts, weapons, peds, text) in fxmanifest.lua that does not exist in the resource."),
    (
        "fivem/manifest-path-case",
        "A manifest path whose file exists with a different letter case: found on Windows, missing on a Linux server.",
    ),
    ("fivem/manifest-no-match", "A manifest glob, or a `files` entry, that matches no file of the resource."),
    (
        "fivem/manifest-missing-import",
        "`@res/file` in fxmanifest.lua where `res` is in the workspace and has no such file.",
    ),
    (
        "fivem/net-event-same-side",
        "`RegisterNetEvent` in a server file for an event that the workspace only fires with `TriggerEvent` and never sends from a client: any client can still send it.",
    ),
    (
        "fivem/event-argument-count",
        "A net trigger (`TriggerServerEvent`, `TriggerClientEvent`, the latent ones, a callback a library plugin declares) sending more arguments than the handlers of the event in the sender's resource, on the side it reaches, take. Trailing `nil` / `{}` placeholders are not counted.",
    ),
    (
        "fivem/event-missing-arguments",
        "A trigger sending fewer arguments than the handlers of the event require (a `---@param` whose type does not allow nil and that the body never tests for nil).",
    ),
    (
        "fivem/event-argument-type",
        "A trigger sending a literal string, number or boolean, a table constructor, or a name a doc types (none of its kinds fitting), where the `---@param` type of every handler of the event takes no such value (`TriggerServerEvent('shop:buy', 'apple')` to a handler documented `---@param amount integer`), and a table constructor that lacks a required field of the handlers' class or `{ a: T }` shape, or has a named field it does not.",
    ),
    (
        "fivem/wrong-side-native",
        "A client-only native in a server file or a server-only native in a client file (side from fxmanifest.lua, native side from the native docs).",
    ),
    (
        "fivem/renamed-native",
        "A native called by an old name or its `N_0x` hash name: docs.fivem.net lists it as an alias of a newer name, which the fix writes. FiveM still defines the old one.",
    ),
    (
        "fivem/enhanced-only-native",
        "A native that only works in FiveM for GTA V Enhanced, in a resource whose fxmanifest.lua `games` also lists Legacy (`gta5`, `common`), with no `IsGameEnhancedVersion()` / `gamename` convar check around the call.",
    ),
    ("fivem/backtick-hash", "A CfxLua backtick hash: hashes are written with `joaat(\"name\")` (owner decision)."),
    ("fivem/gethashkey", "`GetHashKey(x)` goes through the native bridge; `joaat(x)` is a plain Lua function."),
    ("fivem/citizen-prefix", "`Citizen.Wait` / `Citizen.CreateThread` / `Citizen.SetTimeout`: the globals without the prefix are the same functions."),
    (
        "fivem/lua55-global-name",
        "`global` as a name (local, parameter, field, method, table key, label): a reserved word in Lua 5.5, which FiveM for GTA V Enhanced runs since 3 December 2026, so the file stops compiling there. A string key (`t[\"global\"]`) still works; the quick fix writes one for fields and keys.",
    ),
    (
        "fivem/lua55-for-variable",
        "An assignment to a `for` loop's control variable (the numeric loop's variable, the first name of a generic loop), also from a closure: read only in Lua 5.5 (FiveM for GTA V Enhanced). Copy it into a local of the same name in the loop body.",
    ),
    (
        "fivem/lua55-nil-error",
        "`error()` / `error(nil)`: Lua 5.5 (FiveM for GTA V Enhanced) raises a string message in place of the nil, so a `pcall` caller that tests for a nil error sees a string.",
    ),
    ("fivem/native-distance", "`GetDistanceBetweenCoords` / `Vdist` / `Vdist2` call a native; `#(a - b)` is a vector operation in Lua."),
    ("fivem/getplayerped-self", "`GetPlayerPed(-1)`: `PlayerPedId()` (or `cache.ped` with ox_lib) returns the local ped directly."),
    (
        "fivem/loop-without-wait",
        "A `while` loop in a thread whose body can run without reaching `Wait`, a yield, `break` or `return`: it freezes the game.",
    ),
    ("fivem/invariant-native-in-loop", "`PlayerPedId()`, `PlayerId()` and the like called on every loop pass; hoist them to a local."),
    (
        "fivem/unsigned-hash",
        "An integer above 2^31 - 1 compared with a hash or used as a table key: FiveM hashes are signed 32-bit, so it never matches.",
    ),
    (
        "fivem/load-order",
        "A global still nil when a file's top-level code runs: fxmanifest.lua loads the file that defines it later (every `shared_script` first, then the side's own scripts, each list in order, the files of one glob sorted by name), or the same file defines it further down. Functions the top-level code calls run at that moment too, so a function in an earlier file reading a global a later file defines is reported at that read, naming the file whose loading calls it. Only calls, indexes and field sets count; a statement that also tests the name (`if X then`, `X or {}`) is skipped, and so are functions passed along to run later (threads, handlers).",
    ),
    (
        "fivem/unloaded-global",
        "A global defined only in a file of the resource that no script list of fxmanifest.lua loads (`files` alone does not run a file): it is nil where it is read. Silent when a `---@meta` file (definitions only) defines it, or when a loaded file of the resource runs its own code at run time (`require`, `load` of a file it reads from its own folder). Add the file to `shared_scripts`, `client_scripts` or `server_scripts`.",
    ),
    (
        "fivem/unchecked-net-arg",
        "A server net event handler (`RegisterNetEvent(name, fn)`, `AddEventHandler` for a name the file registers as a net event, or ai-lib's `aiLib.onClientEvent` / `aiLib.onClientCallback` after their first parameter, the sender's id) passing one of its parameters, read nowhere before, straight into a money, item, weapon, job or permission call (`addMoney`, `addAccountMoney`, `addInventoryItem`, `AddItem`, `setJob`, ...). The client chooses that value: check its type and range, and that the player may do it. Any earlier read of the parameter (a check, `tonumber`, a lookup) keeps it silent.",
    ),
    (
        "fivem/client-state-bag-write",
        "A client file sending a state bag change to the server: `bag:set(k, v, true)` on `GlobalState`, `LocalPlayer.state`, `Player(x).state`, `Entity(x).state` or a local holding one, or `SetStateBagValue(bag, k, v, size, true)`. A server with `sv_stateBagStrictMode true` drops every such change, and without it any client can write its own bags. Set the value on the server, from a net event whose handler checks it. `bag.k = v` stays on the client and is not reported. Off with `cfx.stateBagStrictMode: false`.",
    ),
    (
        "fivem/source-after-wait",
        "`source` read after a `Wait` / yield in an event handler: the scheduler restores the previous `source` at the first yield. Copy it to a local on the first line.",
    ),
    ("fivem/sandbox-blocked", "`os.execute`, `io.tmpfile` or `io.popen` with a command other than `ls` / `dir`: the FiveM sandbox blocks them."),
    ("fivem/sandbox-path", "A file path with `..`: the FiveM sandbox rejects it."),
    (
        "fivem/sandbox-write",
        "Writing into another resource's folder: needs `add_filesystem_permission <own> write <target>` in server.cfg.",
    ),
    ("fivem/readdir-pairs", "`pairs(io.readdir(...))`: `io.readdir` returns a handle; iterate it with `:lines()`."),
    ("fivem/sandbox-setlocale", "`os.setlocale` cannot change the locale in the FiveM sandbox."),
    (
        "fivem/sql-parameter-count",
        "A literal query of a database call whose `?` placeholders do not match the values given as a list (`'... a = ? AND b = ?', { a }`): missing ones are sent as NULL, more values than placeholders make the call fail.",
    ),
    ("fivem/unknown-state-key", "A key read on a state bag (`Entity(e).state.k`, `Player(s).state`, `LocalPlayer.state`, `GlobalState`) that no code of the workspace sets or watches, one letter or two swapped neighbours from one that is set (not the letter case or `_` alone, another framework's spelling): a typo reads nil."),
    ("fivem/unknown-column", "A column of a literal query (`INSERT INTO t (a)`, `UPDATE t SET a = ?`, `WHERE a = ?`, a `SELECT` list) that no `.sql` file of the workspace gives the table (`CREATE TABLE`, `ALTER TABLE ... ADD`), one letter or two swapped neighbours from one it has: a typo."),
    (
        "security/sql-concatenation",
        "A value joined with `..` into the query of a MySQL call (`'... WHERE id = ' .. id`): pass it as a `?` parameter, or a quote in it changes the query.",
    ),
    ("fivem/incomplete-translation", "`t('key')` with a key one `<config>.langs.<lang>` table of the resource has and another lacks: with that language the player sees `[key] Missing translation`. Only keys the code asks for count."),
    ("fivem/missing-translation", "`t('key')` (the resource's own translation function, or a function passing its first parameter to it) with a key none of the resource's `<config>.langs.<lang>` tables has."),
    ("perf/concat-in-loop", "`s = s .. x` on the same variable in a loop is quadratic; collect parts and `table.concat` them."),
    ("perf/table-insert-append", "`table.insert(t, v)` is a function call; `t[#t + 1] = v` is not."),
    ("perf/sequential-index-keys", "`{ [1] = a, [2] = b }` fills the hash part; `{ a, b }` fills the array part."),
    ("perf/constant-table-in-loop", "A constant table passed to a library function is rebuilt on every loop pass; hoist it."),
    (
        "perf/closure-in-loop",
        "A function expression passed to a Lua library function inside a loop that never waits (`table.sort(t, function ...)`), using no local of the loop (its variables or the locals of its body): the same closure is built on every iteration; create it once before the loop. Closures that capture a loop value, closures given to other APIs (event handlers, callbacks), closures stored in tables and loops with `Wait` are left alone.",
    ),
    (
        "perf/global-in-loop",
        "Off by default (several hundred hits per server, mostly loops that run once). `math.floor(x)` (math, string, table, utf8, bit32) called in a `for` loop that never waits: the global and the field are looked up on every iteration; `local floor = math.floor` before the loop. Once per name and loop.",
    ),
    ("perf/runtime-load", "`load` / `loadstring` compiles code at run time."),
    ("type/readonly-write", "`t.x = v` where `x` is a `readonly` field of `t`'s type (`.tlua` `readonly x: T`, `{ readonly x: T }`, `Readonly<T>`). The function that makes the table may fill it: a write through a local of the same function set to a `setmetatable` call, or to a table constructor that does not set that field, is not reported. TypeScript's read-only property."),
    ("type/no-overlap", "`x == 'c'` (or `~=`) where `x` can never hold the literal: neither its declared type nor its type at the test takes it (`---@param kind 'car'|'boat'`, `kind == 'bike'`; a `number` compared with a string). Only a value a doc types (a `---@param`, a `---@type` local, a `---@field`); `type(x) == 'tabel'` too. Silent on `nil` and when a member of its type is not known (TypeScript's \"no overlap\"), and a value an earlier test of the same never-written local already ruled out (`elseif kind == 'car'` after `if kind == 'car'`)."),
    ("type/bad-operand", "An operand Lua raises an error on: `'x' .. ok` with a boolean, `#n` with a number, `true + 1`, `n < '3'` (a value whose type is sure; with `cfx.strict` also a string in arithmetic)."),
    ("type/and-falsy-or", "`c and nil or b` (or `and false`): the `and` side is never truthy, so the expression is always `b`, whatever `c` is. The `a and x or y` idiom needs a truthy `x`; use an `if`."),
    ("type/format-argument", "`string.format` with a literal format: a value missing for a conversion, more values than it uses, an unknown conversion, a value a conversion raises an error on (`%d` given a boolean or `1.5`)."),
    ("style/redundant-boolean-return", "`if c then return true else return false end` is `return c` (when `c` is a boolean)."),
    ("style/string-key-access", "`t[\"name\"]` with an identifier-like key reads the same as `t.name`."),
    ("naming/local", "A local variable or function not in camelCase."),
    ("naming/const", "A `<const>` local holding a literal not in UPPER_SNAKE_CASE."),
];

/// Every rule's description: the core's, then the built-in plugins'.
pub static RULE_DOCS: std::sync::LazyLock<Vec<(&'static str, &'static str)>> = std::sync::LazyLock::new(|| {
    CORE_RULE_DOCS.iter().copied().chain(crate::plugin::builtin_rules().map(|r| (r.code, r.doc))).collect()
});

pub fn describe(code: &str) -> Option<&'static str> {
    RULE_DOCS.iter().find(|(c, _)| *c == code).map(|(_, d)| *d)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_rule_is_described() {
        for (code, _) in super::super::RULES.iter() {
            assert!(super::describe(code).is_some(), "{code}");
        }
        assert_eq!(super::RULE_DOCS.len(), super::super::RULES.len());
    }

    #[test]
    fn rules_md_lists_every_rule() {
        let md = include_str!("../../../../docs/RULES.md");
        for (code, _) in super::super::RULES.iter() {
            assert!(md.contains(&format!("| `{code}` |")), "docs/RULES.md has no row for {code}");
        }
    }
}
