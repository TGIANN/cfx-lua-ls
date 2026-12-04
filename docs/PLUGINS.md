# Plugins

cfx-lua-ls itself knows FiveM (natives, fxmanifest, events, exports, NUI,
state bags, game assets) and Lua. Everything about a library, framework, core or
inventory comes from a plugin. The built-in plugins live in
[crates/ide/src/plugins](../crates/ide/src/plugins), one folder per system, each
with its data (`plugin.json`) and, as the move goes on, its rules:

`ox_lib`, `ai-lib`, `oxmysql`, `es_extended`, `qb-core`, `qbx_core`,
`tgiann-core`, `ox_inventory`, `tgiann-inventory`, `qb-inventory`, and
`common-setters` (money, item and job setters many frameworks share).

Your own framework, core or inventory is added with a JSON plugin: the globals
an `@resource/file.lua` import defines, the calls that take an item name, an
inventory's exports, the setters a client value must not reach unchecked. The
rules pick it up; nothing in the server changes. A JSON plugin is data only: it
never runs code. The built-in `plugin.json` files are examples of every key.

The JSON format is experimental: version 1 may still change before it is
released.

## Using a JSON plugin

Name the files in `.luarc.json`, relative to its folder:

```json
{
  "cfx.plugins": ["plugins/my-core.json"]
}
```

A plugin is read again when `.luarc.json` changes;
after editing only the plugin file, save `.luarc.json` or restart the server. A
broken plugin is left out and a wrong entry skipped; the reason goes to the
server's log (the `check` command prints it).

## Format

```json
{
  "format": 1,
  "name": "my-core",
  "description": "My core's import, item calls and money setters.",
  "imports": {
    "@my-core/import.lua": ["MyCore"]
  },
  "itemCalls": {
    "MyCore.giveItem": 1,
    "MyCore.hasItem": { "arg": 1, "list": true }
  },
  "inventories": {
    "my-inventory": {
      "AddItem": { "server": 1 },
      "Search": { "server": 2, "client": 1, "list": true }
    }
  },
  "netArgSinks": ["grantCash", "setRank"]
}
```

| Key | What it does |
|---|---|
| `format` | Required, `1`. A plugin of another format is left out. |
| `name`, `description` | For people; not read. |
| `imports` | `@resource/file.lua` -> the globals it defines. Added to what the workspace's copy of the file shows, and used alone when that resource is not in the workspace. An import whose globals are unknown turns `undefined-global` off for the files that load it; once a plugin names them, other unknown names there are reported, so list every global the file defines. |
| `itemCalls` | A call path as written (`MyCore.giveItem`) -> the item name's argument (0 = first). `{ "arg": n, "list": true }` when a table of names is accepted too. `fivem/unknown-item` checks the names there, and hover and completion offer the workspace's items. |
| `inventories` | An inventory resource -> its exports that take an item name: the argument on the server and on the client side (leave a side out when it has none), and `list` as above. Read only when the resource is in the workspace. |
| `netArgSinks` | Method or function names (any case) that give a player money, items, weapons, a job or permissions: `fivem/unchecked-net-arg` reports a server net event parameter passed into one unread. |

The item lists themselves (`tgiann-inventory/data/items.json`, ox_inventory's
`data/items.lua`, `QBShared.Items`, an SQL `INSERT INTO items`) are read from the
workspace, not from JSON plugins.

What a JSON plugin cannot do yet: rules that need logic (ox_lib's `cache.*`
suggestions, ai-lib's handlers, the player-object checks of ESX and QB) are
written in Rust in the built-in plugins. Ask for a key in an issue when your
system needs one.
