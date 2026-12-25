<p align="center">
  <img src="editors/vscode/images/icon.png" width="112" alt="">
</p>

<h1 align="center">cfx-lua-ls</h1>

<p align="center">
  <b>The Lua language server and linter built for FiveM.</b><br>
  It reads your whole server, catches the bugs that cost money, and stays light.
</p>

<p align="center">
  <a href="https://marketplace.visualstudio.com/items?itemName=tgiann.cfx-lua-ls"><img src="https://img.shields.io/badge/VS%20Code-Marketplace-0B1220?logo=visualstudiocode&logoColor=white" alt="VS Code Marketplace"></a>
  <a href="https://open-vsx.org/extension/tgiann/cfx-lua-ls"><img src="https://img.shields.io/open-vsx/v/tgiann/cfx-lua-ls?label=Open%20VSX&color=0B1220" alt="Open VSX"></a>
  <a href="https://github.com/TGIANN/cfx-lua-ls/actions/workflows/ci.yml"><img src="https://github.com/TGIANN/cfx-lua-ls/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-0B1220" alt="MIT"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#see-it-work">See it work</a> ·
  <a href="docs/FEATURES.md">All features</a> ·
  <a href="docs/RULES.md">Rules</a> ·
  <a href="docs/CONFIGURATION.md">Configuration</a>
</p>

![cfx-lua-ls reads fxmanifest.lua, Lua, SQL, NUI and stream files, and works in the editor, on the command line, in GitHub Actions and for AI agents over MCP](docs/images/overview.png)

## Install

**VS Code:** press `Ctrl+P` and run

```
ext install tgiann.cfx-lua-ls
```

**Cursor, VSCodium, Windsurf:** search for **CfxLua Language Server** ([Open VSX](https://open-vsx.org/extension/tgiann/cfx-lua-ls)).
**Zed:** [dev extension](editors/zed/README.md). **Any LSP editor:** [download](https://github.com/TGIANN/cfx-lua-ls/releases) and run `cfx-lua-ls lsp`.

Turn off the Lua (LuaLS) extension, or every problem shows twice.

## See it work

### Stop exploits while you type

Client values that reach money or items unchecked, and SQL built from strings.

![In a server event handler, passing the client's price into exports.ox_inventory:AddItem is flagged at once, with the reason on hover and in the Problems panel](docs/images/security.gif)

### Your server, autocompleted

ox_lib, ESX, QBCore, Qbox, exports and events, read from your own resources.

![Typing lib. lists ox_lib's modules, lib.callback. its functions, and lib.callback.await( shows the parameters and offers the workspace's event names](docs/images/completion.gif)

### One-key fixes

`PlayerPedId()` becomes `cache.ped`.

![Hovering PlayerPedId() shows the cache.ped suggestion and the native's docs; Ctrl+. offers "Use cache.ped" and applies it](docs/images/quick-fix.gif)

### It knows your database

Columns complete from your `.sql` files, and typos are caught.

![A MySQL.single.await row may be nil until it is checked; after if not item, item. completes the two columns the query selects; a misspelt column in an UPDATE gets "did you mean price"](docs/images/database.gif)

### Types as strict as you want

Nil checks and type checks like TypeScript's `strict`.

![price comes from tonumber and may be nil, so price < 0 is flagged; writing not IsFiniteNumber(price) or, a guard defined in another file, clears it; a format with one value too few and an "and nil or" that always gives its right side are flagged too](docs/images/types.gif)

### It knows GTA V

Models, animations and weapons, checked against the game.

![Hovering an animation dictionary shows it comes from GTA V with 3 clips; the clip idle_e is flagged with "did you mean idle_a", and completion lists idle_a, idle_b and idle_c](docs/images/asset-names.gif)

### No more magic numbers

Hover a control, blip or colour to see what it is.

![Hovering IsControlJustPressed's 38 shows INPUT_PICKUP on E; SetBlipSprite's 357 shows the garage blip's picture; ~INPUT_CONTEXT~ and ~y~ in a help text show their key and colour; completion inside SetBlipColour lists the colours by name and the 5 it inserts hovers as Yellow](docs/images/game-refs.gif)

### Open models and animations in the editor

Click a `.ydr`, `.ytd` or `.ycd` file.

| Models | Animations |
|---|---|
| ![A casino interior .ydr turns in the viewer, an embedded texture opens, then a .ytd shows the casino's wall art](docs/images/asset-model.gif) | ![A shadow boxing clip from a .ycd plays on a stick figure of the freemode ped while the camera turns](docs/images/asset-anim.gif) |

## 25 times faster

![Checking 586 Lua files: cfx-lua-ls takes 1.8 s and 84 MB, lua-language-server 45 s and 1,035 MB](docs/images/speed.png)

[How it was measured](docs/FEATURES.md#speed-and-memory)

## More

| | |
|---|---|
| [**All features**](docs/FEATURES.md) | natives, state bags, NUI, items, stream folder audit |
| [**170+ rules**](docs/RULES.md) | what each one flags and why |
| [**Configuration**](docs/CONFIGURATION.md) | `.luarc.json`, strict mode; LuaLS settings work as they are |
| [**Check a whole server**](docs/CLI.md) | `cfx-lua-ls check path/to/resources`, and a GitHub Action |
| [**AI agents**](docs/MCP.md) | MCP server and Claude Code plugin |
| [**Your own framework**](docs/PLUGINS.md) | describe it in a JSON plugin |
| [**Examples**](examples/README.md) | small resources that show the checks firing |

<details>
<summary>Build from source</summary>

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

</details>

## License

MIT. Behaviour, tests and library definitions come from lua-language-server,
EmmyLuaCodeStyle and fivem-lls-addon, all MIT; see [NOTICE](NOTICE).
