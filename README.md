<p align="center">
  <img src="editors/vscode/images/icon.png" width="112" alt="">
</p>

<h1 align="center">cfx-lua-ls</h1>

<p align="center">
  <b>The Lua language server and linter built for FiveM.</b><br>
  A Rust port of lua-language-server in a fraction of its memory, plus what FiveM code needs.
</p>

<p align="center">
  <a href="https://marketplace.visualstudio.com/items?itemName=tgiann.cfx-lua-ls"><img src="https://img.shields.io/badge/VS%20Code-Marketplace-0B1220?logo=visualstudiocode&logoColor=white" alt="VS Code Marketplace"></a>
  <a href="https://open-vsx.org/extension/tgiann/cfx-lua-ls"><img src="https://img.shields.io/open-vsx/v/tgiann/cfx-lua-ls?label=Open%20VSX&color=0B1220" alt="Open VSX"></a>
  <a href="https://github.com/TGIANN/cfx-lua-ls/actions/workflows/ci.yml"><img src="https://github.com/TGIANN/cfx-lua-ls/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-0B1220" alt="MIT"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#what-it-knows-about-fivem">Features</a> ·
  <a href="#models-animations-and-stream-files">Assets</a> ·
  <a href="#check-a-whole-server">CLI</a> ·
  <a href="#in-github-actions">GitHub Actions</a> ·
  <a href="#for-ai-agents-mcp">MCP</a> ·
  <a href="docs/RULES.md">Rules</a>
</p>

![A server event handler in VS Code: cfx-lua-ls flags a value joined into an SQL query and a client value passed to AddItem unchecked](docs/images/security.png)

Examples: [`examples/`](examples/README.md) has two small resources, one in
typed `.tlua` and one in `.lua` with LuaCATS, plus a mistakes file per
dialect that shows each check firing.

## Why cfx-lua-ls

- **It reads your server the way FiveM does.** Every `fxmanifest.lua` decides
  which files run on the client, the server or both, what they import
  (`@ox_lib/init.lua`, `@oxmysql/...`, your framework) and which globals each
  file can see. Exports and events are followed across resources.
- **It is light.** Checking 586 files takes about 85 MB where
  lua-language-server takes a gigabyte, and runs about 25 times faster
  (see [the numbers](#speed-and-memory)).
- **It catches the bugs that cost a server.** Client values passed straight
  into money and item calls, values joined into SQL text, exports that do not
  exist, events fired with the wrong arguments, natives on the wrong side or
  given a string where they take a number, GTA V Enhanced natives in a resource
  that also loads on Legacy.
- **It knows GTA V's assets.** Model and animation names are checked against
  the game and your stream folders, stream files open in a built-in viewer
  (models, textures, animations played on the freemode ped), and stream files
  that are too big or streamed twice are reported.
- **It speaks LuaLS.** Settings use LuaLS's keys (`.luarc.json`, `Lua.*`),
  the diagnostic codes and LuaCATS annotations are the same, and it passes
  LuaLS's own test cases ([details](#luals-compatibility)).
- **One engine, four places.** The editor, a CLI for whole servers, a GitHub
  Action with code scanning, and an MCP server for AI agents.

## Install

| where | how |
|---|---|
| VS Code | [Marketplace](https://marketplace.visualstudio.com/items?itemName=tgiann.cfx-lua-ls), or `ext install tgiann.cfx-lua-ls` in Quick Open |
| Cursor, VSCodium, Windsurf | [Open VSX](https://open-vsx.org/extension/tgiann/cfx-lua-ls): search for **CfxLua Language Server** |
| Zed | the dev extension in [editors/zed](editors/zed/README.md) |
| any LSP editor | download `cfx-lua-ls` from [Releases](https://github.com/TGIANN/cfx-lua-ls/releases) and run `cfx-lua-ls lsp` (stdio) |
| from source | `cargo build --release` |

The extension ships the server for Windows, Linux and macOS (Intel and Apple
silicon); there is nothing else to install. Turn off the Lua (LuaLS) extension
in the same workspace, or every problem shows twice.

## What it knows about FiveM

[Your workspace](#your-workspace-is-the-library) ·
[ox_lib and ai-lib](#ox_lib-and-ai-lib) ·
[Events](#events-and-callbacks) ·
[NUI](#nui) ·
[Database](#database) ·
[State bags](#state-bags) ·
[Natives](#natives) ·
[Types](#types-close-to-typescript) ·
[169 rules](#169-rules)

### Your workspace is the library

Nothing from a framework is built in. The server reads the QBCore, Qbox, ESX
and ox_lib copies in your workspace, so what you see is what your server runs.

- `exports.res:` lists `res`'s exports, also through `provide` (on a Qbox
  server `exports['qb-core']:` lists what qbx_core registers for it).
- `local QBCore = exports['qb-core']:GetCoreObject()` completes
  `QBCore.Functions.` with the parameters, docs and `---@deprecated` notes of
  the real definitions; go-to-definition opens them.
- A TypeScript resource counts too: its `exports(...)` reach Lua callers with
  their parameter and return types, read from its own `interface` and `type`
  declarations (an `async` export's `Promise<T>` arrives as `T`).

![Typing lib. lists ox_lib's modules, lib.callback. its functions, and lib.callback.await( shows the parameters and offers the workspace's event names](docs/images/completion.gif)

### ox_lib and ai-lib

- With `@ox_lib/init.lua` in the manifest, `lib.` lists the modules the file's
  side can load.
- A call ox_lib already caches is pointed out and fixed in one key:
  `PlayerPedId()` becomes `cache.ped`, `GetVehiclePedIsIn(cache.ped, false)`
  becomes `cache.vehicle`.
- ai-lib (`@ai-lib/init.lua`, or a copy such as ai-core's `bridge/lib/`) gets
  the same: `aiLib.` lists the modules of the file's side, reading one of the
  other side is an error, and `aiLib.triggerServerCallback('` completes and
  jumps to the callback's `aiLib.onClientCallback`.

![Hovering PlayerPedId() shows the cache.ped suggestion and the native's docs; Ctrl+. offers "Use cache.ped" and applies it](docs/images/quick-fix.gif)

### Events and callbacks

Event names complete inside `TriggerServerEvent('` and the other event calls,
and go-to-definition jumps from a trigger to its handlers. Then they are
checked like function calls:

```lua
-- server
---@param item string
---@param amount integer
RegisterNetEvent('shop:buy', function(item, amount) ... end)
lib.callback.register('shop:info', function(source) return { plate = 'ABC' } end)

-- client
TriggerServerEvent('shop:buy', item)         -- the handlers of `shop:buy` require 2 arguments, 1 is sent
TriggerEvent('shop:OpenShop')                -- no handler; `shop:openShop` has one (names are case-sensitive)
local res = lib.callback.await('shop:info')
print(res.plaet)                             -- undefined field `plaet`: did you mean `plate`?
```

A callback's result (`lib.callback.await`, the result function of
`lib.callback`, `ESX.TriggerServerCallback` and
`QBCore.Functions.TriggerCallback`) has the type of what its handlers return or
hand to `cb`. Values sent to an event are checked against the types its handlers
document.

### NUI

When the resource's `ui_page` is a React or TypeScript project (`fivem-nui-react`'s
hooks, the boilerplate's, `fivem-nui-react-lib`'s), the Lua side is checked
against the page:

- `SendNUIMessage({ action = '` completes the page's actions, `data = {` the
  fields its listener reads;
- an action the page has no listener for, data its listener's type does not
  take, and a `RegisterNUICallback` the page never calls are reported;
- hover shows the page's type, go-to-definition opens the listener.

### Database

The tables your `.sql` files create type the rows oxmysql gives back.

![A MySQL.single.await row may be nil until it is checked; after if not item, item. completes the two columns the query selects; a misspelt column in an UPDATE gets "did you mean price"](docs/images/database.gif)

- `MySQL.single.await('SELECT label, price FROM shop_items ...')` gives a row
  whose `label` and `price` complete and hover with the Lua type oxmysql hands
  over (`DATETIME` a number of milliseconds, `DECIMAL` a string, `TINYINT(1)` a
  boolean, `?` for a column that may be `NULL`). Each row of
  `MySQL.query.await` is typed the same way (`rows[1]`, `for _, row in
  ipairs(rows)`); `MySQL.scalar.await` takes its column's type, `SELECT
  COUNT(*)` is a number. The rows a callback receives and `MySQL.prepare`
  are not typed yet.
- A misspelt column (a letter off, or two letters swapped) is flagged in
  `INSERT`, `UPDATE ... SET`, `WHERE` and the `SELECT` list
  (`fivem/unknown-column`), counting the columns `ALTER TABLE` adds, renames
  or changes, in a `.sql` file or in a query string the scripts run.
- A literal query's `?` placeholders are counted against the values given, and
  a value joined into the query text is a security warning.
- With `cfx.strict` a row may be nil until it is checked, as in the GIF.

Only a whole literal query from one table counts (no `JOIN`), from a
`CREATE TABLE` in a `.sql` file inside a resource.

### State bags

Keys set anywhere in the workspace (`Entity(e).state:set('k', ...)`,
`bag.k = v`, `bag.k += 1`, `SetStateBagValue`, `AddStateBagChangeHandler('k',
...)`, JavaScript scripts too) are known, so a read one letter off is a typo.
A key set by a name (`Player(src).state[key] = v`) may be any name-like
string of the workspace, or start as a key built from a literal does
(`'status_' .. name`), on that kind of bag:

```lua
Entity(veh).state:set('fuelLevel', 80, true)  -- server
print(Entity(veh).state.fuelLevle)            -- client: nobody sets `fuelLevle`, `fuelLevel` is set
```

`isDead` / `isdead` / `is_dead` are left alone: that is usually another
framework's key, read on purpose.

### Natives

- Hover, completion and signature help for every GTA V, RDR3 and CFX native,
  regenerated every week from what [docs.fivem.net](https://docs.fivem.net/natives/)
  shows.
- A client-only native in a server file, or the reverse, is an error.
- A native called by an old name (`AddTextComponentString`) or its `N_0x` hash
  gets its current name in one key.
- A string or a function given where a native takes a number
  (`AddExplosion(x, y, z, 'EXPLOSION_GRENADE', ...)`) is flagged: FiveM would
  pass it on as garbage.
- The manifest's `game` / `games` lines say which GTA V builds a resource runs
  on: a GTA V Enhanced native in a resource that also loads on Legacy is
  reported unless it runs behind `IsGameEnhancedVersion()` (client) or the
  `gamename` convar (server).

### Types, close to TypeScript

LuaCATS annotations (`---@class`, `---@type`, `---@param`, ...) are read across
the workspace: completion after any expression, types on hover, inlay hints
(`Lua.hint.enable`), and LuaLS's type checks. By default the checks stay quiet
where they would only be guessing, as LuaLS does.

Set `"cfx.strict": true` ([configuration](docs/CONFIGURATION.md#cfxstrict))
and they work the way TypeScript's `strict` does:

![price comes from tonumber and may be nil, so price < 0 is flagged; writing not IsFiniteNumber(price) or, a guard defined in another file, clears it; a format with one value too few and an "and nil or" that always gives its right side are flagged too](docs/images/types.gif)

| TypeScript | cfx-lua-ls with `cfx.strict` |
|---|---|
| `strictNullChecks` | a value that may be nil is checked before `x.y`, `x + 1`, `#x`, `x < 1` and `..`: `tonumber(s)`, `s:find(p)`, a database row, `pcall`'s second value |
| narrowing (`if (x)`, `typeof x === 'number'`, `===`) | `if x`, `type(x) == 'number'`, `x == 'a'`, early `return`s, `x = x or {}`; values of `s:find(p)` narrow together |
| type predicates (`x is number`) | inferred: `function IsFiniteNumber(v) return type(v) == 'number' and ... end` narrows its argument, from any file; or declared: `---@return TypeGuard<T>`, `.tlua` `(v: any): v is T` and `asserts v is T` |
| `noUncheckedIndexedAccess` | `"cfx.noUncheckedIndexedAccess": true`: `map[k]` may be nil |
| operator type errors | `#5`, `{} + 1`, `'a' < 1`, concatenating a table (`type/bad-operand`) |
| excess and misspelt properties | a field a table built in place never gets (`Shop.opne` on `{ open = false }`), `.w` on a `vector3` |
| exhaustive `switch` | `missing-return` knows a chain of `if kind == 'car'` / `'boat'` covers `'car'\|'boat'` |
| template literal checks | `string.format` and `('%d'):format(...)`: missing or extra values, a non-number for `%d` (`type/format-argument`) |
| unreachable code | after `do return end`, an `if` whose every branch returns, `error()` |
| `noImplicitAny` | `no-unknown`: a value whose type cannot be inferred |

TypeScript's type operators work in every mode, in `---@` types and in `.tlua`: `A & B`, `keyof T`, `T['k']`, `typeof x`, `Partial<T>` and the other utility types, `readonly` fields and `as const`; `.tlua` adds `satisfies`, `x!` and `v is T` predicates. The full list, with what is left out and why, is in [docs/TLUA.md](docs/TLUA.md#typescript-parity).

Some mistakes are caught in every mode: a comparison that can never hold
(`kind == 'bike'` where `kind` is `'car'|'boat'`, `type(x) == 'tabel'`), and
`c and nil or b`, which is always `b` (`type/and-falsy-or`).

![The Problems panel lists a misspelt state bag key, a field the Shop table never gets, a row that may be nil, a misspelt SQL column, a format with a value missing and an "and nil or" that is always its right side](docs/images/type-problems.png)

Quick fixes write the missing doc: **Generate doc comment** on an undocumented
function (typed from the file), **Generate class** on a table constructor, and
`---@field`, `---@cast` or `if not x then return end` for the findings they
answer. A mistyped type name (`---@param ok booleanab`) gets a "did you mean".

#### Typed CfxLua (`.tlua`)

`.tlua` is to CfxLua what TypeScript is to JavaScript: the same code with the
types inline, built to plain `.lua` that FiveM runs, with nothing but the types
taken out (lines stay where they were).

```lua
interface Item { name: string, price: number }

local function buy(item: Item, amount: integer): boolean
    return amount > 0 and item.price > 0
end

exports('buy', buy)
```

`.tlua` files are checked in the strict profile (turn it off per file with
`---@tlua nostrict`), get completion, hover, formatting and the quick fixes
above in their inline form, and can `import` from other files. On the command
line, `cfx-lua-ls build` / `watch` write the `.lua` files, `migrate` turns a
`.lua` file's `---@` comments into a `.tlua`, and `meta` writes the `---@meta`
files that keep a resource's types in an escrow upload. The full spec is in
[docs/TLUA.md](docs/TLUA.md).

### 169 rules

Every LuaLS diagnostic, plus 106 of its own, reported as you type:

![In a server event handler, passing the client's price into exports.ox_inventory:AddItem is flagged at once, with the reason on hover and in the Problems panel](docs/images/security.gif)

| group | examples |
|---|---|
| security | `fivem/unchecked-net-arg`, `security/sql-concatenation`, `qb/unchecked-player`, `esx/unchecked-player`, `tgiann/unchecked-player`, `fivem/net-event-same-side` |
| FiveM API | `fivem/unknown-export`, `fivem/wrong-side-native`, `fivem/event-argument-count`, `fivem/event-argument-type`, `fivem/event-argument-field`, `fivem/unknown-event`, `fivem/unknown-state-key`, `fivem/manifest-missing-file` |
| NUI | `fivem/nui-message-unhandled`, `fivem/nui-message-type`, `fivem/nui-payload-unchecked`, `fivem/nui-callback-uncalled`, `fivem/nui-callback-field`, `fivem/nui-callback-reply` |
| database | `fivem/unknown-column`, `fivem/sql-parameter-count`, `need-check-nil` on oxmysql rows (`cfx.strict`) |
| natives | `fivem/renamed-native`, `fivem/enhanced-only-native`, `param-type-mismatch` on native arguments |
| game assets and items | `fivem/unknown-anim-clip`, `fivem/unknown-model`, `fivem/unknown-anim-dict`, `fivem/unknown-weapon`, `fivem/unknown-item`, `fivem/unknown-key-mapping`, `fivem/unknown-radio-station`, `fivem/unknown-zone` |
| types | `type/no-overlap`, `type/and-falsy-or`, `type/bad-operand`, `type/format-argument`, and with `cfx.strict` LuaLS's type checks the way TypeScript's `strict` makes them |
| Lua 5.5 (GTA V Enhanced) | `fivem/lua55-global-name`, `fivem/lua55-for-variable`, `fivem/lua55-nil-error` |
| ox_lib | `ox/cache-ped`, `ox/cache-vehicle`, `ox/callback`, ... |
| translations | `ox/missing-locale`, `esx/missing-locale`, `qb/missing-locale`, `fivem/missing-translation` |
| ai-lib | `ai/wrong-side`, `ai/cache-ped`, `ai/cache-vehicle`, ... |
| performance | `perf/concat-in-loop`, `perf/closure-in-loop`, `perf/table-insert-append`, ... |
| frameworks | `qb/core-object-event`, `esx/shared-object-event`, and the frameworks' own `---@deprecated` notes |

The full list, with what each rule flags and where it comes from, is in
[docs/RULES.md](docs/RULES.md).

## Models, animations and stream files

**Names checked against the game.** Inside `RequestModel`, `CreateObject`,
`RequestAnimDict`, `TaskPlayAnim` and the other natives that take one, model
and animation names complete from GTA V's own lists and the workspace's stream
files. Models are also read in backticks and `joaat('x')`, in the ESX, QBCore,
ox_lib and tgiann-core spawn helpers, compared with `GetEntityModel`, and in
config fields such as ``{ model = `adder` }``. Hover says where a name comes
from (the game, or the resource that streams it), what a dictionary holds, and
which model a number like `-1216765807` is; a clip its dictionary does not
have is a warning with a "did you mean", a model one letter or two off a known
one a hint. On by default; `"cfx.gameAssets": false` turns it off.

![Hovering an animation dictionary shows it comes from GTA V with 3 clips; the clip idle_e is flagged with "did you mean idle_a", and completion lists idle_a, idle_b and idle_c](docs/images/asset-names.gif)

**Weapons and the FiveM game references.** Weapon, component, ammo and pickup
names in `GiveWeaponToPed`, `GiveWeaponComponentToPed`, `CreatePickup` and 90
other natives complete from GTA V's weapon files and your weapon metas, with
the in-game label and hash on hover. The numbers and names that
[docs.fivem.net/docs/game-references](https://docs.fivem.net/docs/game-references/)
lists are read where they are used:

- controls in `IsControlJustPressed(0, 38)` and the other control natives, and
  `~INPUT_CONTEXT~` in a help text, show their key and pad button;
- blip sprites and colours, marker and checkpoint types, and vehicle colours
  show their name and the docs' picture;
- HUD colours, gamer tag components, profile settings, radio stations, zone
  names, `data_file` types and `~r~`-style text colours say what they are;
- `RegisterKeyMapping` mappers and keys complete and hover.

An empty argument (`SetBlipSprite(blip, |`) lists the ids by name. A radio
station, a zone compared with `GetNameOfZone(...)`, or a key mapping a letter
or two off a listed one is flagged with a "did you mean".

![Hovering joaat('WEAPON_PISTOL_MK2') and a flashlight component shows their in-game labels and hashes; -1569615261 next to GetSelectedPedWeapon reads as WEAPON_UNARMED; completion of weapon_carb offers the carbine rifles](docs/images/weapons.gif)

![Hovering IsControlJustPressed's 38 shows INPUT_PICKUP on E; SetBlipSprite's 357 shows the garage blip's picture; ~INPUT_CONTEXT~ and ~y~ in a help text show their key and colour; completion inside SetBlipColour lists the colours by name and the 5 it inserts hovers as Yellow](docs/images/game-refs.gif)

**Item names checked against your inventory.** The item given to
`tgiCore.addItem`, `xPlayer.addInventoryItem`, `Player.Functions.AddItem`,
`exports.ox_inventory:AddItem` and the other item calls is looked up in the
workspace's item lists: tgiann-inventory's `data/items.json`, ox_inventory's
`data/items.lua` and `data/weapons.lua`, qb-core's `QBShared.Items`, and the
items ESX resources insert with SQL. A name no list has is a warning, with a
"did you mean" when one is close: the usual cause is a script whose items were
never added to the inventory. Hover shows an item's label, weight and list;
completion offers the list's names.

**Stream files open in the editor.** Click a `.ydr`, `.yft`, `.ydd`, `.ytd` or
`.ycd` file and it opens in the asset viewer: a model with its LODs, triangle
counts and embedded textures, a texture dictionary, or an animation dictionary
whose clips play on the freemode ped. Escrow-encrypted files are named, never
read.

![A casino interior .ydr turns in the viewer, an embedded texture opens, then a .ytd shows the casino's wall art](docs/images/asset-model.gif)

![A shadow boxing clip from a .ycd plays on a stick figure of the freemode ped while the camera turns](docs/images/asset-anim.gif)

**Stream folder audit.** **CfxLua: Check Stream Folders** in the editor (or
`cfx-lua-ls stream`, or the MCP `stream_audit` tool) checks every resource's
`stream/` and `stream_enhanced/` folders: files the game cannot load, files over
FiveM's 16 MiB memory warning with their largest textures, the same file name
streamed from two resources, and vehicles a `vehicles.meta` defines with no
model to spawn. A `stream_enhanced/` file is the GTA V Enhanced copy of its
`stream/` namesake: the two are not duplicates, and its Enhanced file version
is not reported (the size of such a file is not read; its `stream/` copy's is).

![Check Stream Folders lists two texture dictionaries over 16 MiB with their largest textures, and a file streamed by two resources, in the Problems panel](docs/images/asset-stream.gif)

## Speed and memory

`--check` on the same 586 Lua files (6.7 MB) of a production server's own
scripts, back to back on the same machine (the escrow-encrypted files of that
server left out, so both read the same files):

| | time | peak memory |
|---|---|---|
| lua-language-server 3.19.2 | 45 s (43-47) | 1,010-1,060 MB |
| **cfx-lua-ls** (main, December 2026) | **1.8 s (1.7-1.9)** | **81-87 MB** |

Windows, 16 threads, a desktop with other programs open; median wall time with
the range in brackets (3 LuaLS runs, 6 cfx-lua-ls runs), peak working set
summed over the process and its children. GTA V's model and animation names
(`cfx.gameAssets`) are part of the cfx-lua-ls figure; without them it is about
75 MB.
Commands: `lua-language-server --check=<dir> --checklevel=Warning` and
`cfx-lua-ls check <dir> --all-files --level warning`.

## Check a whole server

```sh
cfx-lua-ls check path/to/resources
```

Every resource is read with its manifest; escrow-encrypted files are skipped.
`--format sarif` writes SARIF 2.1.0, `--fix` applies the quick fixes in place,
`--fail-on <level>` sets the exit code for CI, `--strict` turns on the stricter
type checks and fails on warnings, `--coverage` reports how many locals have a
known type (`--min-coverage 90` fails under 90 %). All options are in
[docs/CONFIGURATION.md](docs/CONFIGURATION.md#check-options).

```sh
cfx-lua-ls stream path/to/resources
```

checks the stream folders: unreadable, oversized and duplicate files
(`--format text|json`, `--fail-on error|warning`).

### In GitHub Actions

The repository is also an action: it downloads a released `cfx-lua-ls`, checks
the paths given, sends the results to code scanning and fails the step at the
chosen level.

```yaml
permissions:
  contents: read
  security-events: write
steps:
  - uses: actions/checkout@v4
  - uses: TGIANN/cfx-lua-ls@v1
    with:
      path: resources      # folders or files, separated by spaces (default .)
      fail-on: error       # error, warning, information, hint or none
      sarif: true          # upload to code scanning
```

## For AI agents (MCP)

`cfx-lua-ls mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio, so an agent can lint code before writing it and look up
natives, exports and events instead of guessing them.

**Claude Code plugin.** Put `cfx-lua-ls` from
[Releases](https://github.com/TGIANN/cfx-lua-ls/releases) on your `PATH`, then:

```sh
/plugin install cfx-lua-ls --marketplace TGIANN/cfx-lua-ls
```

The plugin ([editors/claude-code](editors/claude-code)) runs the language
server for `.lua` and `.tlua` files, so Claude sees each file's problems right
after it edits it, and the MCP tools below, and adds a FiveM Lua and `.tlua`
writing guide (the `fivem-lua` skill). It takes `.lua` files over from the
`lua-lsp` plugin: the first server registered for an extension wins, so
uninstall `lua-lsp` to be sure. Without the plugin, add the MCP server alone:

```sh
claude mcp add cfx-lua-ls -- /path/to/cfx-lua-ls mcp
```

**Other agents.** `cfx-lua-ls agents <folder>` writes the same guide into the
folder's `AGENTS.md` (Codex, Cursor, Copilot and others read it) between two
marker lines, replacing them on the next run, and makes `CLAUDE.md` import it.

`check --format agent` prints findings for an agent to read: grouped by file,
each with its source line and its fix, 50 at most.

| tool | |
|---|---|
| `context` | what a file can use: its side, the globals other files give it (with fields and signatures), the exports of its resource and dependencies, the resource's events |
| `check` | diagnostics for a file or folder, or for unsaved text; optional fixed text |
| `lint_snippet` | lint code before it is written to a file (side, the plugins it runs with, known globals) |
| `native` | a native by name or a search: side, game, parameters, docs |
| `rules` | what each rule flags and why |
| `resource_info` | a file's resource, side, manifest imports and globals |
| `exports` | a resource's exports, from the server's own copy: parameters, side, deprecation, docs, file:line |
| `members` | what an expression holds at the end of a file (`QBCore.Functions`, `lib.callback`) |
| `events` | where an event is registered and triggered, or a search over event names |
| `asset` | where a model, animation dictionary or clip comes from (GTA V or a stream file), with LODs, textures and clip lengths |
| `stream_audit` | unreadable, oversized and duplicate files in the stream folders |

## LuaLS compatibility

cfx-lua-ls is a from-scratch Rust port of
[lua-language-server](https://github.com/LuaLS/lua-language-server), checked
against LuaLS's own test cases:

| LuaLS test set | passing | not scored |
|---|---|---|
| type inference | 609 / 609 | 1 (a `??` operator CfxLua does not have) |
| diagnostics | 538 / 538 | |
| hover | 185 / 185, word for word | 8 (Chinese locale text, plain Lua 5.4's `utf8` / `_G`, `//` comments, a hover on `global *`) |
| completion | 209 / 209 | |
| names (definition, references, rename) | 123 / 136 | 13, each with its reason in the test |

Every LuaLS diagnostic code is implemented, the ones LuaLS ships off stay off,
and `codestyle-check`, `name-style-check` and `spell-check` give LuaLS's
findings on real server code. The formatter follows EmmyLuaCodeStyle and reads
`.editorconfig`. Where a check would guess on FiveM code it is narrower than
LuaLS by default; `"cfx.lualsCompat": true` restores LuaLS's behaviour
([configuration](docs/CONFIGURATION.md#cfxlualscompat)).

## Configuration

`.luarc.json` and the editor's `Lua.*` settings, with LuaLS's keys:

```json
{
  "diagnostics.disable": ["fivem/citizen-prefix"],
  "diagnostics.globals": ["Config"]
}
```

`"cfx.gameAssets": false` turns off the model and animation names, and
`"runtime.version": "Lua 5.5"` reads a resource made only for GTA V Enhanced
as Lua 5.5. Rule levels,
groups, LuaLS's type switches, `Lua.workspace.library` and the `check` options: [docs/CONFIGURATION.md](docs/CONFIGURATION.md).

The core knows FiveM and Lua; ox_lib, ESX, QB, Qbox, tgiann-core and the
inventories come in as plugins. Your own framework, core or inventory: describe
its imports, item calls and money setters in a JSON plugin and name it in
`"cfx.plugins"`, no code change ([docs/PLUGINS.md](docs/PLUGINS.md)).

## Build from source

```sh
cargo build --release            # the server: target/release/cfx-lua-ls
cd editors/vscode
npm ci
npm run typecheck
npm run build                    # the extension
```

Run VS Code with `--extensionDevelopmentPath=<repo>/editors/vscode` and set
`cfxLuaLs.server.path` to `<repo>/target/release/cfx-lua-ls(.exe)`. The plan,
the design decisions and what is still open are in
[docs/ROADMAP.md](docs/ROADMAP.md).

## License

MIT. Behaviour, tests and library definitions come from lua-language-server,
EmmyLuaCodeStyle and fivem-lls-addon, all MIT; see [NOTICE](NOTICE).
