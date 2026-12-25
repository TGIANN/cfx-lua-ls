# CfxLua Language Server

**The Lua language server and linter built for FiveM.** A Rust port of
lua-language-server in a fraction of its memory, plus what FiveM code needs: `fxmanifest.lua` sides and imports, natives, exports, events, ox_lib,
QBCore, Qbox and ESX. Written in Rust.

![A server event handler: cfx-lua-ls flags a value joined into an SQL query and a client value passed to AddItem unchecked](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/security.png)

## Features

- **Reads your server the way FiveM does.** Every `fxmanifest.lua` decides
  which files run on the client, the server or both, what they import and which
  globals each file can see.
- **Light.** Checking 586 files takes about 85 MB where lua-language-server
  takes a gigabyte, and runs about 25 times faster
  ([numbers](https://github.com/TGIANN/cfx-lua-ls#speed-and-memory)).
- **164 rules.** Every LuaLS diagnostic, plus 101 of its own: code that breaks on
  Lua 5.5 (FiveM for GTA V Enhanced), client values passed
  unchecked into money and item calls, values joined into SQL text, unknown
  exports, events fired with the wrong arguments or values, natives on the
  wrong side or given a string for a number, GTA V Enhanced natives in a
  resource that also loads on Legacy,
  ox_lib's `cache` values, translation keys no language file has, item names
  your inventory does not define,
  performance traps
  ([full list](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/RULES.md)).
- **ox_lib aware.** `lib.` completes ox_lib's modules for the file's side;
  `PlayerPedId()` becomes `cache.ped` in one key.
- **Your frameworks, from your workspace.** Exports and framework objects
  (`exports['qb-core']:GetCoreObject()`, `ESX.GetPlayerFromId(src).`) complete
  with their parameters and docs; go-to-definition opens them, from Lua and
  from TypeScript resources alike. Event names complete inside
  `TriggerServerEvent('` and jump to their handlers; the values and tables
  sent are checked against what the handlers document, and a callback's
  result (`lib.callback.await`, `ESX.TriggerServerCallback`) is typed from
  what its handler returns.
- **Database rows.** The `CREATE TABLE`s of your `.sql` files type the rows
  of `MySQL.single.await` and `MySQL.query.await`: `row.` completes the
  selected columns with the Lua type oxmysql hands over. A query's `?`
  placeholders are counted against its values, a misspelt column
  (`UPDATE shop_items SET prise = ?`) gets a "did you mean `price`", and with
  `cfx.strict` a row that may be missing asks for a check.
- **State bags.** Keys set anywhere in the workspace are known, so
  `Entity(veh).state.fuelLevle` where `fuelLevel` is set is a typo.
- **NUI pages.** A TypeScript or React `ui_page` is read: Lua's `SendNUIMessage` actions,
  their data and `RegisterNUICallback` names are checked against it, complete
  from it and jump to it.
- **ai-lib aware.** `aiLib.` lists the modules of the file's side, a module of
  the other side is an error, and callback names complete and jump.
- **Natives.** Hover, completion and signature help with the native docs,
  from the data [docs.fivem.net](https://docs.fivem.net/natives/) shows,
  refreshed every week. An old native name (`AddTextComponentString`) or an
  `N_0x` hash becomes the current name in one key.
- **Types.** LuaCATS annotations across the workspace: hover, inlay hints
  (`Lua.hint.enable`, off by default, on in the screenshots) and type checks,
  classes from other files included. A mistyped type name
  (`---@param ok booleanab`) gets a "did you mean `boolean`", and a
  comparison that can never hold (`kind == 'bike'` for `'car'|'boat'`) is
  flagged, and so is `c and nil or b`, which is always `b`.
  **Generate doc comment** and **Generate class** write the missing docs.
- **As strict as TypeScript, when you want it.** `"cfx.strict": true` turns
  on the checks TypeScript's `strict` makes: a value that may be nil
  (`tonumber(s)`, `s:find(p)`, a database row) is checked before `x.y`,
  `x + 1` or `x < 1`; `if`, `type(x) == '...'`, early returns and type guards
  such as `IsFiniteNumber(x)` (inferred from the function, in any file)
  narrow it; `#5`, `{} + 1` and `string.format` with a value missing are
  flagged, and so is a field a table built in place never gets.
  `"cfx.strict": "full"` goes further, like `tsc --strict`: every parameter
  and every function that returns a value needs a type (`---@param`,
  `---@return`), and type mistakes are errors.
  `"cfx.noUncheckedIndexedAccess": true` makes `map[k]` maybe nil.
- **Formatter.** EmmyLuaCodeStyle's style, from `.editorconfig`.
- **GTA V model and animation names.** In `RequestModel`, `TaskPlayAnim` and
  the other natives that take one, in spawn helpers, model comparisons and
  config fields like ``{ model = `adder` }``, names complete from the game's
  own lists and your stream files, hover says where a name (or a hash number)
  comes from, and a clip its dictionary does not have or a mistyped model is
  flagged with a "did you mean".
- **Weapons and game references.** Weapon and component names complete with
  their in-game labels; control numbers and `~INPUT_X~` codes show their key,
  blip sprites, markers and vehicle colours their picture, and HUD colours,
  radio stations, zones, key mappings and `data_file` types what they are,
  from [the FiveM docs' game references](https://docs.fivem.net/docs/game-references/).
- **Asset viewer.** `.ydr`, `.yft`, `.ydd`, `.ytd` and `.ycd` files open with
  a click: models with their LODs and textures, texture dictionaries, and
  animation clips played on the freemode ped.
- **Stream folder audit.** **CfxLua: Check Stream Folders** lists files the
  game cannot load, files over FiveM's 16 MiB warning with their largest
  textures, file names streamed twice, and vehicles a `vehicles.meta` defines
  with no model.

![price comes from tonumber and may be nil, so price < 0 is flagged; writing not IsFiniteNumber(price) or, a guard defined in another file, clears it; a format with one value too few and an "and nil or" that always gives its right side are flagged too](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/types.gif)

![A MySQL.single.await row may be nil until it is checked; after if not item, item. completes the two columns the query selects; a misspelt column in an UPDATE gets "did you mean price"](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/database.gif)

![Hovering PlayerPedId() shows the cache.ped suggestion and the native's docs; Ctrl+. offers "Use cache.ped" and applies it](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/quick-fix.gif)

![Typing lib. lists ox_lib's modules, lib.callback. its functions, and lib.callback.await( shows the parameters and offers the workspace's event names](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/completion.gif)

![Passing the client's price into exports.ox_inventory:AddItem is flagged as you type](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/security.gif)

![Hovering joaat('WEAPON_PISTOL_MK2') and a flashlight component shows their in-game labels and hashes; -1569615261 next to GetSelectedPedWeapon reads as WEAPON_UNARMED; completion of weapon_carb offers the carbine rifles](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/weapons.gif)

![Hovering IsControlJustPressed's 38 shows INPUT_PICKUP on E; SetBlipSprite's 357 shows the garage blip's picture; ~INPUT_CONTEXT~ and ~y~ in a help text show their key and colour; completion inside SetBlipColour lists the colours by name and the 5 it inserts hovers as Yellow](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/game-refs.gif)

![Hovering an animation dictionary shows it comes from GTA V with 3 clips; the clip idle_e is flagged with "did you mean idle_a", and completion lists idle_a, idle_b and idle_c](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-names.gif)

![A casino interior .ydr turns in the viewer, an embedded texture opens, then a .ytd shows the casino's wall art](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-model.gif)

![A shadow boxing clip from a .ycd plays on a stick figure of the freemode ped while the camera turns](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-anim.gif)

![Check Stream Folders lists two texture dictionaries over 16 MiB with their largest textures, and a file streamed by two resources, in the Problems panel](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-stream.gif)

## Coming from the Lua (LuaLS) extension

Settings use LuaLS's keys (`.luarc.json`, `Lua.*`), and the diagnostic codes
and annotations are the same. Disable the Lua extension for the workspace,
or both servers run and every problem shows twice.

## With the Luau (Roblox) extension

Luau Language Server claims `.lua` files too. This extension sets
`"files.associations": { "*.lua": "lua" }` by default so they stay Lua; to open
them as Luau in a Roblox project, set `"*.lua": "luau"` in its workspace settings.

## Settings

| setting | default | |
|---|---|---|
| `cfxLuaLs.server.path` | empty | Absolute path to `cfx-lua-ls`, from user settings only (a workspace cannot choose the program that runs). Empty: the binary shipped in the extension, else `cfx-lua-ls` from an absolute `PATH` folder. When the file at the path is replaced (a new local build: `tools/dev-server.sh` in the repository), the server restarts on it. |
| `cfxLuaLs.trace.server` | `off` | `messages` / `verbose` log the protocol to the output channel. |
| `cfx.gameAssets` | `true` | `false` turns off the GTA V model and animation names (completion, hover and the three `unknown-*` rules). Set in `.luarc.json`. |
| `cfx.strict` | `false` | `true` turns on the checks TypeScript's `strict` stands for: `no-unknown`, `incomplete-signature-doc`, nil checked against declared types, table shapes field by field, oxmysql rows that may be missing. `"full"` adds the strict profile: untyped parameters (`implicit-any`) and returns (`missing-return-type`) reported, table shapes fixed where made, type mistakes as errors. Set in `.luarc.json`. |
| `cfx.noUncheckedIndexedAccess` | `false` | `true` makes `map[k]` (a key that is not a literal) a value that may be nil, as TypeScript's `noUncheckedIndexedAccess`. Set in `.luarc.json`. |
| `Lua.runtime.version` | `Lua 5.4` | `Lua 5.5` reads the files as FiveM for GTA V Enhanced: `global` declarations and the other 5.5 syntax are allowed and checked, and code 5.5 cannot compile is an error. |
| `Lua.*` | | LuaLS's settings: `Lua.diagnostics.*`, `Lua.workspace.library`, `Lua.hint.enable`, ... ([configuration](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/CONFIGURATION.md)) |

Commands: **CfxLua: Restart Language Server**, **CfxLua: Check Stream Folders**.

The same engine runs as a CLI for whole servers, a GitHub Action with code
scanning and an MCP server for AI agents: see the
[repository](https://github.com/TGIANN/cfx-lua-ls).
