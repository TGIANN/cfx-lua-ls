# Configuration

cfx-lua-ls reads lua-language-server's own settings: `.luarc.json` in the
workspace, and `Lua.*` in the editor. A project already set up for LuaLS works
unchanged.

## Rules

The rules (LuaLS's, FiveM API, sandbox, ox_lib suggestions, performance, naming)
are listed in [RULES.md](RULES.md). Turn them off or change their level in
`.luarc.json` with LuaLS's own keys:

```json
{
  "diagnostics.disable": ["fivem/citizen-prefix"],
  "diagnostics.severity": { "naming/local": "hint" },
  "diagnostics.globals": ["Config"]
}
```

or per line with `---@diagnostic disable-next-line: <code>`. `diagnostics.neededFileStatus`
turns a rule on (`"Any"`, `"Opened"`) or off (`"None"`), and
`diagnostics.groupSeverity` / `diagnostics.groupFileStatus` do the same for
LuaLS's groups (`codestyle`, `unused`, `type-check`, ...), with LuaLS's
precedence: a group's value beats a code's own unless that ends in `!`.

## LuaLS switches

LuaLS's type switches are read too: `type.weakNilCheck`, `type.weakUnionCheck`,
`type.castNumberToInteger`, `type.checkTableShape`,
`diagnostics.unusedLocalExclude`, `doc.privateName` / `doc.protectedName` /
`doc.packageName` / `doc.regengine`, `runtime.special` (`{ "xx.assert": "assert" }`: a name that
acts as `assert`, `error`, `os.exit`, `type`, `setmetatable`, `pcall`, `xpcall`,
`rawset` or `require` does), `nameStyle.config` and `spell.dict` (for the
`name-style-check` and `spell-check` codes), `format.defaultConfig` (the style
`codestyle-check` compares with when no `.editorconfig` applies), and in the
editor `hover.expandAlias` and `hint.enable` (inlay hints: parameter names and
local types, off by default).

## `cfx.plugins`

JSON plugin files that teach the server a framework, core or inventory: the globals an import defines, item calls, inventory exports and money / item / job setters. Paths are relative to the `.luarc.json`. See [PLUGINS.md](PLUGINS.md).

## `cfx.lualsCompat`

By default this server is narrower than LuaLS in a few places where it would
guess on FiveM code; `"cfx.lualsCompat": true` gives LuaLS's own behaviour
there: nil is checked against declared types (unless `type.weakNilCheck` is
set), a local keeps the type of its first value (`cast-local-type`), library
globals of another Lua version (`unpack`) are `deprecated`, an empty function
body still needs its `---@return` values, and every unknown code in
`---@diagnostic` is reported.

## `cfx.strict`

`true` turns on the checks TypeScript's `strict` stands for, where no other
setting gives them: `no-unknown` (a local whose type cannot be told, as
`noImplicitAny`), `incomplete-signature-doc` (a `---@param` / `---@return`
block that leaves something out), nil checked against declared types (as
`type.weakNilCheck: false`) and table shapes checked field by field (as
`type.checkTableShape: true`), and the checks only TypeScript makes: a table
constructor given for a class with a field the class does not have (the
excess property check, `inject-field`), a field only some members of a union
have (classes, or a class with a number, boolean or string: `Box|string`) and
a field of a number, boolean or string on any value (`undefined-field`), and
the second value of `pcall(f)` typed as what `f` returns or the error
(`Box|string`) until `ok` is tested. A value that may be nil is also checked
where an operator needs a value (`n + 1`, `'x' .. s`, `n < 3`, `#t`), and a
call that may give nil where its result is used at once (`find().x`,
`tonumber(s) + 1`), as TypeScript's "possibly undefined". A function
running later (a thread, a handler) reads an upvalue as anything another
function writes to it (`local pos = 0`, `pos = GetEntityCoords(ped)` in an
event), not only its first value. A local table built from named fields that nothing else can
add to is closed: `Cfg.shopz` for `local Cfg = { shops = ... }` is an
undefined field, as an object literal's type in TypeScript. Also as TypeScript does: a constructor
given for a `{ a: T }` shape that leaves out a required field
(`missing-fields`), a union narrowed by a field that is truthy in some of its
classes only (`if d.show then`, `d.show and d.secs`), and a function of another
file (an export included) without `---@return` returning what its own
`return`s give, when each is a literal, a table constructor, a comparison,
`not`, `..` or `#` and the body ends with one (`return nil` / `return` add
`nil`; any other value leaves it unknown). `MySQL.single.await` (oxmysql) gives a
row or nil, so `need-check-nil` asks for a check before `row.name`; a query
of aggregates only (`SELECT COUNT(*) FROM t`, no `GROUP BY`) always gives a
row. The list `MySQL.query.await('SELECT ...')` gives may be empty, so
`rows[1].name`, `MySQL.query.await(q)[1].name` and `local row = rows[1]` before
`row.name` ask for a check too, unless an earlier condition tests `rows[1]` or
the list (`#rows == 0`, a local holding `#rows`, `next(rows)`, any call given it). `MySQL.scalar.await('SELECT price FROM t')`
gives the column's type or nil; `SELECT COUNT(*)` with no `GROUP BY` always
gives a number. A rule's own `diagnostics.severity`,
`diagnostics.disable` or the `type.*` setting still wins. Off by default.

For every project at once, put it in the VS Code user settings, where the
`cfx.*` keys sit under `Lua.`. On code without annotations most strict findings
are `no-unknown` and `incomplete-signature-doc`; turned down to hints, the
rest stay warnings:

```json
{
  "Lua.cfx.strict": true,
  "Lua.diagnostics.severity": { "no-unknown": "Hint", "incomplete-signature-doc": "Hint" }
}
```

### `"cfx.strict": "full"`

Everything `true` turns on, plus the strict profile, as `tsc --strict`
checks a TypeScript project: the type checks (`assign-type-mismatch`,
`param-type-mismatch`, `need-check-nil`, `undefined-field`, ... the
`STRICT_CODES` list in `crates/ide/src/lint/mod.rs`) are errors, and

- `implicit-any`: a parameter nothing types (no `---@param`, no `fun(...)`
  it is passed as, no class method it overrides);
- `missing-return-type`: a function that returns a value without
  `---@return` (its quick fix writes the inferred list);
- `table-shape`: a local made from a table constructor with no type gets a
  field later (`local t = {}` then `t.x = 1`); its fix writes the
  `---@type` the writes give. A list only appended to is an array of what it
  gets;
- `undeclared-event`: an event of a namespace the workspace declares with
  `---@event ns:x fun(...)` that is not one of them.

The FiveM declaration tags type what crosses files and resources, for every
file of the workspace: `---@event shop:buy fun(item: string, amount: integer)`
types a net event's handlers and triggers, `---@state player.job { name:
string }` a state bag key (`player`, `entity` or `global`), `---@export
shop.getPrice fun(item: string): number` an export. A value cast at the end of
its line is written `local row = rows[1] --@as Row`, as `--[[@as Row]]`.

`examples/resources/strict-bakery` is a resource in this mode, with a
mistakes file showing each strict check.

## `cfx.noUncheckedIndexedAccess`

`true` makes `local v = map[k]` and `v = map[k]` (a key that is not a
literal, on a `table<K, V>`, a `{ [K]: V }` or a class with `---@field [K] V`)
a `V` that may be nil, so `need-check-nil` asks for a check before `v.x`, as
TypeScript's `noUncheckedIndexedAccess`; `map[k].x`, `map[k]:m()` and
`map[k]()` themselves too, unless an earlier condition of the function tests
the same `map[k]` (`if map[k] then`, `map[k] and map[k].x`, `assert(map[k])`,
`if not map[k] then return end`) or it was written. Arrays (`T[]`) are left
out: `t[i]` in `for i = 1, #t` is set; so is `t[k]` in `for k in pairs(t)`.
Not part of `cfx.strict` (in TypeScript neither): a read that the code knows is
there (`R[key]` for a key taken from `R` elsewhere) warns too; on the test
corpora it gives several hundred findings. Off by default.

## `runtime.version`

`"Lua 5.4"` (the default) reads files as CfxLua 5.4: FiveM for GTA V Legacy,
RedM, and code meant to run on both builds. Lua 5.5 syntax (`global`
declarations, `local <const> x`, `...args`) is a syntax error there, and the
`fivem/lua55-*` rules warn about code that breaks on 5.5.

`"Lua 5.5"` reads them as FiveM for GTA V Enhanced does since 3 December 2026:
the 5.5 syntax is allowed and its compile errors are reported (a name not
declared in the scope of a `global` declaration, an assignment to a
`<const>` global, `<close>` on a global), and the `fivem/lua55-*` rules that
stop a file compiling are errors, unless their level is set. Any other value
means 5.4.

```json
{ "runtime.version": "Lua 5.5" }
```

## `cfx.gameAssets`

On by default. Model and animation names in native arguments
(`RequestModel`, `CreateObject`, `RequestAnimDict`, `TaskPlayAnim`, ...),
models in spawn helpers, in ``GetEntityModel(e) == `x``` and in config fields
named like a model complete from GTA V's own names and the workspace's stream
files, hover says where a name comes from (the game, or which resource streams
it, a clip's length, the model a number hashes to), and `fivem/unknown-model`, `fivem/unknown-anim-dict` and
`fivem/unknown-anim-clip` check them. `"cfx.gameAssets": false` turns all of
it off.

## `cfx.runtimeErrors`

On by default: the editor shows the script errors the local server and this
machine's FiveM client log, on their lines
([FEATURES.md](FEATURES.md#runtime-errors-on-their-lines)).
`"cfx.runtimeErrors": false` turns it off.

## `cfx.stateBagStrictMode`

On by default: the server is taken to run with `sv_stateBagStrictMode true`,
which drops every state bag change a client sends (player, entity and global
bags). `fivem/client-state-bag-write` then reports a client file that sends one
(`bag:set(k, v, true)`, `SetStateBagValue(bag, k, v, size, true)`): set the
value on the server instead. `"cfx.stateBagStrictMode": false` turns the check
off for a server that takes client writes.

## Libraries outside the workspace

When you open a single resource, point `Lua.workspace.library` at folders that
hold the resources it builds on (a copy of ox_lib, your core resource): their
definitions show in hover and completion, they are not diagnosed, and a
workspace resource of the same name wins over its library copy.

## `check` options

| option | |
|---|---|
| `--format text\|json\|sarif\|agent` | SARIF 2.1.0 for GitHub code scanning; `agent`: grouped by file with the source line and fix, for AI agents |
| `--level <severity>` | lowest level reported (default `warning`) |
| `--fail-on <severity>` | exit 1 at this level or above (default `error`, `warning` with `--strict`) |
| `--strict` | as `"cfx.strict": true` ([below](#cfxstrict)), and warnings fail the run |
| `--coverage` | type coverage: the share of locals whose type is known (the locals `no-unknown` looks at), overall and for the ten resources with the most locals of unknown type; in `json` under `summary.coverage` |
| `--min-coverage <percent>` | `--coverage`, and exit 1 when it is lower |
| `--fix` | apply the quick fixes in place |
| `--all-files` | also check files no manifest loads |
