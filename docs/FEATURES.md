# Features

Everything cfx-lua-ls does, in detail. The short, visual version is the
[README](../README.md).

## What it knows about FiveM

[Your workspace](#your-workspace-is-the-library) ·
[ox_lib and ai-lib](#ox_lib-and-ai-lib) ·
[Events](#events-and-callbacks) ·
[NUI](#nui) ·
[Database](#database) ·
[State bags](#state-bags) ·
[Natives](#natives) ·
[Types](#types-close-to-typescript) ·
[Rules](#rules)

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

![Typing lib. lists ox_lib's modules, lib.callback. its functions, and lib.callback.await( shows the parameters and offers the workspace's event names](images/completion.gif)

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

![Hovering PlayerPedId() shows the cache.ped suggestion and the native's docs; Ctrl+. offers "Use cache.ped" and applies it](images/quick-fix.gif)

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

![A MySQL.single.await row may be nil until it is checked; after if not item, item. completes the two columns the query selects; a misspelt column in an UPDATE gets "did you mean price"](images/database.gif)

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

Set `"cfx.strict": true` ([configuration](CONFIGURATION.md#cfxstrict))
and they work the way TypeScript's `strict` does:

![price comes from tonumber and may be nil, so price < 0 is flagged; writing not IsFiniteNumber(price) or, a guard defined in another file, clears it; a format with one value too few and an "and nil or" that always gives its right side are flagged too](images/types.gif)

| TypeScript | cfx-lua-ls with `cfx.strict` |
|---|---|
| `strictNullChecks` | a value that may be nil is checked before `x.y`, `x + 1`, `#x`, `x < 1` and `..`: `tonumber(s)`, `s:find(p)`, a database row, `pcall`'s second value |
| narrowing (`if (x)`, `typeof x === 'number'`, `===`) | `if x`, `type(x) == 'number'`, `x == 'a'`, early `return`s, `x = x or {}`; values of `s:find(p)` narrow together |
| type predicates (`x is number`) | inferred: `function IsFiniteNumber(v) return type(v) == 'number' and ... end` narrows its argument, from any file; or declared: `---@return TypeGuard<T>` |
| `noUncheckedIndexedAccess` | `"cfx.noUncheckedIndexedAccess": true`: `map[k]` may be nil |
| operator type errors | `#5`, `{} + 1`, `'a' < 1`, concatenating a table (`type/bad-operand`) |
| excess and misspelt properties | a field a table built in place never gets (`Shop.opne` on `{ open = false }`), `.w` on a `vector3` |
| exhaustive `switch` | `missing-return` knows a chain of `if kind == 'car'` / `'boat'` covers `'car'\|'boat'` |
| template literal checks | `string.format` and `('%d'):format(...)`: missing or extra values, a non-number for `%d` (`type/format-argument`) |
| unreachable code | after `do return end`, an `if` whose every branch returns, `error()` |
| `noImplicitAny` | `no-unknown`: a value whose type cannot be inferred |

TypeScript's type operators work in every mode, in `---@` types: `A & B`, `keyof T`, `T['k']`, `typeof x`, `Partial<T>` and the other utility types, `readonly` fields and `as const` (`local t = { ... } --@as const`).

Some mistakes are caught in every mode: a comparison that can never hold
(`kind == 'bike'` where `kind` is `'car'|'boat'`, `type(x) == 'tabel'`), and
`c and nil or b`, which is always `b` (`type/and-falsy-or`).

![The Problems panel lists a misspelt state bag key, a field the Shop table never gets, a row that may be nil, a misspelt SQL column, a format with a value missing and an "and nil or" that is always its right side](images/type-problems.png)

Quick fixes write the missing doc: **Generate doc comment** on an undocumented
function (typed from the file), **Generate class** on a table constructor, and
`---@field`, `---@cast` or `if not x then return end` for the findings they
answer. A mistyped type name (`---@param ok booleanab`) gets a "did you mean".

#### Strict mode (`"cfx.strict": "full"`)

The same `.lua` files, checked as `tsc --strict` checks TypeScript: every
parameter and every function that returns a value has a type (`---@param`,
`---@return`), a table's shape is fixed where it is made, and type mistakes
are errors. Net events, state bags and exports are typed once for the whole
workspace:

```lua
---@event shop:buy fun(item: string, amount: integer)
---@state player.job { name: string, grade: integer }
---@export shop.getPrice fun(item: string): number

-- `item` and `amount` take their types from `---@event`.
RegisterNetEvent('shop:buy', function(item, amount)
    local price = exports.shop:getPrice(item) --@as integer
    print(price * amount)
end)
```

A value is cast at the end of its line with `--@as T` (as `--[[@as T]]`).
See [docs/CONFIGURATION.md](CONFIGURATION.md#cfxstrict-full) and
[`examples/resources/strict-bakery`](../examples/resources/strict-bakery).

### Rules

Every LuaLS diagnostic, plus more than 100 of its own, reported as you type:

![In a server event handler, passing the client's price into exports.ox_inventory:AddItem is flagged at once, with the reason on hover and in the Problems panel](images/security.gif)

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
[docs/RULES.md](RULES.md).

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

![Hovering an animation dictionary shows it comes from GTA V with 3 clips; the clip idle_e is flagged with "did you mean idle_a", and completion lists idle_a, idle_b and idle_c](images/asset-names.gif)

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

![Hovering joaat('WEAPON_PISTOL_MK2') and a flashlight component shows their in-game labels and hashes; -1569615261 next to GetSelectedPedWeapon reads as WEAPON_UNARMED; completion of weapon_carb offers the carbine rifles](images/weapons.gif)

![Hovering IsControlJustPressed's 38 shows INPUT_PICKUP on E; SetBlipSprite's 357 shows the garage blip's picture; ~INPUT_CONTEXT~ and ~y~ in a help text show their key and colour; completion inside SetBlipColour lists the colours by name and the 5 it inserts hovers as Yellow](images/game-refs.gif)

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

![A casino interior .ydr turns in the viewer, an embedded texture opens, then a .ytd shows the casino's wall art](images/asset-model.gif)

![A shadow boxing clip from a .ycd plays on a stick figure of the freemode ped while the camera turns](images/asset-anim.gif)

**Stream folder audit.** **CfxLua: Check Stream Folders** in the editor (or
`cfx-lua-ls stream`, or the MCP `stream_audit` tool) checks every resource's
`stream/` and `stream_enhanced/` folders: files the game cannot load, files over
FiveM's 16 MiB memory warning with their largest textures, the same file name
streamed from two resources, and vehicles a `vehicles.meta` defines with no
model to spawn. A `stream_enhanced/` file is the GTA V Enhanced copy of its
`stream/` namesake: the two are not duplicates, and its Enhanced file version
is not reported (the size of such a file is not read; its `stream/` copy's is).

![Check Stream Folders lists two texture dictionaries over 16 MiB with their largest textures, and a file streamed by two resources, in the Problems panel](images/asset-stream.gif)

## Runtime errors on their lines

While your local server runs, the script errors it logs, and the ones the FiveM
client on your machine logs, show up in the editor as they happen: on the line
that failed, in the Problems panel, with the call stack to click through and how
many times it happened. An error goes away when its file is saved or its
resource starts again. (After the editor is opened again, a server error whose
file was saved shows until that restart: the server still runs the old code.)

Nothing to set up: the server's errors come from the console log txAdmin writes
(every five seconds, so they can be that late), the client's from
`%LOCALAPPDATA%\FiveM\FiveM.app\logs`. Only resources in the open folder are
shown, and only your own game client, while it is on this server: other players' errors stay on their
machines. Errors in escrowed files and in code run from a string have no line to
show. `"cfx.runtimeErrors": false` in `.luarc.json` turns it off.

AI agents get the same list from the MCP tool [`runtime_errors`](MCP.md).

## Your local server

**CfxLua: Restart This Resource on the Server** restarts the resource of the
open file, and **CfxLua: Run Server Command...** sends any console command. The
answer, and what the console and your game client logged in the second after it
(script errors included), appear in the **FiveM Server** output. The same from a terminal is
[`cfx-lua-ls rcon`](CLI.md#run-a-server-command); for AI agents it is the MCP
tools [`server_command` and `server_log`](MCP.md).

It needs one line in the server's `server.cfg`, or in a cfg that file `exec`s,
and a server restart:

```cfg
set rcon_password "a-long-password"
```

Without `set`, FXServer ignores the line. The server is found from the file's
path: the nearest `server.cfg` above it gives the password and the port
(`endpoint_add_udp`). Commands only go to `127.0.0.1`, never to another machine,
and the password is never shown. RCON itself answers on the server's public
port: use a long password. The console log is the one txAdmin writes; without
txAdmin only the command's own answer is shown. txAdmin writes that file every
five seconds, so the log part can take that long to appear.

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
([configuration](CONFIGURATION.md#cfxlualscompat)).
