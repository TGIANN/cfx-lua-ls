# For AI agents (MCP)

`cfx-lua-ls mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server over stdio, so an agent can lint code before writing it and look up
natives, exports and events instead of guessing them.

**Claude Code plugin.** Put `cfx-lua-ls` from
[Releases](https://github.com/TGIANN/cfx-lua-ls/releases) on your `PATH`, then:

```sh
/plugin install cfx-lua-ls --marketplace TGIANN/cfx-lua-ls
```

The plugin ([editors/claude-code](../editors/claude-code)) runs the language
server for `.lua` files, so Claude sees each file's problems right after it
edits it, and the MCP tools below, and adds a FiveM Lua writing guide (the `fivem-lua` skill). It takes `.lua` files over from the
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
| `server_command` | runs a console command on the local server (`ensure my-resource`) and returns its answer with the errors logged after it |
| `runtime_errors` | the script errors of the running server and of this machine's game client: file and line, count, call stack, the code around the line; `new: true` for what came since the last call |
| `server_log` | the end of the server console log, or its last lines with a text |

`server_command` is the only tool that changes anything: it is marked destructive,
so a client that asks before such tools asks here. Allow it by name rather than
with a wildcard over the whole server. It works once the server has
`set rcon_password` ([setup](FEATURES.md#your-local-server)).
