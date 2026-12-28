# CfxLua Language Server

**The Lua language server and linter built for FiveM.** It reads your whole
server, catches the bugs that cost money, and stays light. Nothing else to install.

![cfx-lua-ls reads fxmanifest.lua, Lua, SQL, NUI and stream files, and works in the editor, on the command line, in GitHub Actions and for AI agents over MCP](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/overview.png)

### Stop exploits while you type

Client values that reach money or items unchecked, and SQL built from strings.

![In a server event handler, passing the client's price into exports.ox_inventory:AddItem is flagged at once, with the reason on hover and in the Problems panel](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/security.gif)

### Your server, autocompleted

ox_lib, ESX, QBCore, Qbox, exports and events, read from your own resources.

![Typing lib. lists ox_lib's modules, lib.callback. its functions, and lib.callback.await( shows the parameters and offers the workspace's event names](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/completion.gif)

### One-key fixes

`PlayerPedId()` becomes `cache.ped`.

![Hovering PlayerPedId() shows the cache.ped suggestion and the native's docs; Ctrl+. offers "Use cache.ped" and applies it](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/quick-fix.gif)

### It knows your database

Columns complete from your `.sql` files, and typos are caught.

![A MySQL.single.await row may be nil until it is checked; after if not item, item. completes the two columns the query selects; a misspelt column in an UPDATE gets "did you mean price"](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/database.gif)

### Types as strict as you want

Nil checks and type checks like TypeScript's `strict`.

![price comes from tonumber and may be nil, so price < 0 is flagged; writing not IsFiniteNumber(price) or, a guard defined in another file, clears it; a format with one value too few and an "and nil or" that always gives its right side are flagged too](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/types.gif)

### It knows GTA V

Models, animations and weapons, checked against the game.

![Hovering an animation dictionary shows it comes from GTA V with 3 clips; the clip idle_e is flagged with "did you mean idle_a", and completion lists idle_a, idle_b and idle_c](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-names.gif)

### No more magic numbers

Hover a control, blip or colour to see what it is.

![Hovering IsControlJustPressed's 38 shows INPUT_PICKUP on E; SetBlipSprite's 357 shows the garage blip's picture; ~INPUT_CONTEXT~ and ~y~ in a help text show their key and colour; completion inside SetBlipColour lists the colours by name and the 5 it inserts hovers as Yellow](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/game-refs.gif)

### Open models and animations in the editor

Click a `.ydr`, `.ytd` or `.ycd` file.

| Models | Animations |
|---|---|
| ![A casino interior .ydr turns in the viewer, an embedded texture opens, then a .ytd shows the casino's wall art](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-model.gif) | ![A shadow boxing clip from a .ycd plays on a stick figure of the freemode ped while the camera turns](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/asset-anim.gif) |

## 25 times faster

![Checking 586 Lua files: cfx-lua-ls takes 1.8 s and 84 MB, lua-language-server 45 s and 1,035 MB](https://raw.githubusercontent.com/TGIANN/cfx-lua-ls/main/docs/images/speed.png)

## More

[All features](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/FEATURES.md) ·
[170+ rules](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/RULES.md) ·
[Configuration](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/CONFIGURATION.md) ·
[CLI and GitHub Action](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/CLI.md) ·
[AI agents (MCP)](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/MCP.md)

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
| `cfx.runtimeErrors` | `true` | `false` stops showing the script errors of your running server and game client on their lines. Set in `.luarc.json`. |
| `cfx.strict` | `false` | `true` turns on the checks TypeScript's `strict` stands for: `no-unknown`, `incomplete-signature-doc`, nil checked against declared types, table shapes field by field, oxmysql rows that may be missing. `"full"` adds the strict profile: untyped parameters (`implicit-any`) and returns (`missing-return-type`) reported, table shapes fixed where made, type mistakes as errors. Set in `.luarc.json`. |
| `cfx.noUncheckedIndexedAccess` | `false` | `true` makes `map[k]` (a key that is not a literal) a value that may be nil, as TypeScript's `noUncheckedIndexedAccess`. Set in `.luarc.json`. |
| `Lua.runtime.version` | `Lua 5.4` | `Lua 5.5` reads the files as FiveM for GTA V Enhanced: `global` declarations and the other 5.5 syntax are allowed and checked, and code 5.5 cannot compile is an error. |
| `Lua.*` | | LuaLS's settings: `Lua.diagnostics.*`, `Lua.workspace.library`, `Lua.hint.enable`, ... ([configuration](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/CONFIGURATION.md)) |

Commands: **CfxLua: Restart Language Server**, **CfxLua: Check Stream Folders**,
**CfxLua: Restart This Resource on the Server**, **CfxLua: Run Server Command...**
([RCON setup](https://github.com/TGIANN/cfx-lua-ls/blob/main/docs/FEATURES.md#your-local-server)).
