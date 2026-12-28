//! `cfx-lua-ls mcp`: a Model Context Protocol server on stdio for AI agents.
//! One JSON-RPC message per line in each direction (MCP 2025-06-18 stdio
//! transport); logs go to stderr. Tools: `check` (diagnostics for a file or
//! folder, optionally of unsaved text, with fixes), `lint_snippet` (code that is
//! not on disk yet), `native` (natives and library functions: side, game, docs),
//! `rules`, `resource_info` (manifest sides and imports), and over a folder of
//! resources: `exports` (a resource's exports), `members` (what an expression
//! such as `QBCore.Functions` or `lib` holds), `events` (who registers and
//! triggers an event) and `symbols` (where a global, field, export or event
//! handler is defined). `server_command` and `server_log` (`rcon.rs`) talk to the
//! running server. A scanned folder stays in memory between calls and is
//! brought up to date from the disk's sizes and modification times.

use crate::check::{self, Found};
use crate::runtime::{Side as LogSide, Watcher, report as error_report};
use cfx_lua_ide::library::{Game, Origin, Side, library};
use cfx_lua_ide::lint::{Context, LintConfig, RULES, Severity, describe};
use cfx_lua_ide::manifest::FileSide;
use cfx_lua_ide::workspace::{Stamp, Workspace};
use line_index::LineIndex;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A folder scanned by an earlier call.
struct Scanned {
    folder: PathBuf,
    stamp: Stamp,
    ws: Workspace,
}

/// The folders scanned last (two at most: a server's resources and one more).
static SCANNED: Mutex<Vec<Scanned>> = Mutex::new(Vec::new());
const MAX_SCANNED: usize = 2;

const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST: &str = "2025-06-18";

const INSTRUCTIONS: &str = "Diagnostics and API facts for FiveM Lua (CfxLua, Lua 5.4). Before writing in a file, call `context` for what it can use (its side, the globals and Config fields other files give it, exports, events). Run `check` on files you changed and fix what it reports; run `lint_snippet` on code before writing it to a file; look up a native with `native` before using it (it tells whether it is client, server or shared). Before calling another resource, ask `exports` for its exports, `members` for what a framework object holds (`QBCore.Functions`, `lib`), and `events` for who handles an event: the answers come from the server's own copies of the resources. The side of a file comes from its resource's fxmanifest.lua. Types are `---@` doc comments; under `\"cfx.strict\": \"full\"` every parameter and return needs one, and `---@event` / `---@state` / `---@export` type what crosses files. After a change, `server_command` restarts the resource on the local server (`ensure <resource>`) and shows the errors it logs; `runtime_errors` lists the script errors of the running server and of this machine's game client with their code lines; `server_log` reads the server console. The `fivem-lua` skill holds the writing rules.";

pub(crate) fn run_stdio() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle(&line) {
            // `Value`'s Display never writes a raw newline: one message per line.
            if writeln!(out, "{response}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The response to one message; `None` for notifications and responses.
pub(crate) fn handle(line: &str) -> Option<Value> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Some(error(Value::Null, -32700, "parse error"));
    };
    let id = msg.get("id").cloned()?;
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response to a request we never sent.
        return None;
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or(LATEST);
            let version = if VERSIONS.contains(&asked) { asked } else { LATEST };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "cfx-lua-ls", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let outcome = match name {
                "check" => tool_check(&args),
                "lint_snippet" => tool_snippet(&args),
                "native" => tool_native(&args),
                "rules" => tool_rules(&args),
                "resource_info" => tool_resource(&args),
                "exports" => tool_exports(&args),
                "members" => tool_members(&args),
                "events" => tool_events(&args),
                "symbols" => tool_symbols(&args),
                "context" => tool_context(&args),
                "asset" => tool_asset(&args),
                "stream_audit" => tool_stream_audit(&args),
                "server_command" => tool_server_command(&args),
                "server_log" => tool_server_log(&args),
                "runtime_errors" => tool_runtime_errors(&args),
                _ => return Some(error(id, -32602, &format!("unknown tool: {name}"))),
            };
            match outcome {
                // `format: "agent"` text goes out as itself, not escaped in JSON.
                Ok(v) => json!({
                    "content": [{ "type": "text", "text": v["agentText"].as_str().map_or_else(|| v.to_string(), str::to_string) }],
                    "structuredContent": v,
                    "isError": false,
                }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            }
        }
        _ => return Some(error(id, -32601, &format!("method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Value {
    let level = json!({
        "type": "string",
        "enum": ["error", "warning", "information", "hint"],
        "description": "Lowest severity to report (default: warning)."
    });
    json!([
        {
            "name": "check",
            "title": "Check FiveM Lua",
            "description": "Syntax errors and lint diagnostics (LuaLS rules, FiveM side / sandbox / performance rules, ox_lib suggestions) for a .lua file or a folder of resources. The resource's fxmanifest.lua decides each file's side and imports. Pass `text` to check unsaved content of `path`. Diagnostics with a quick fix carry its edits; `fix: true` (one file) also returns the text with every fix applied.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of a .lua file or a folder." },
                    "text": { "type": "string", "description": "Content to check instead of the file on disk (path must be a file)." },
                    "level": level,
                    "limit": { "type": "integer", "description": "Most diagnostics to return (default 100); counts cover all." },
                    "fix": { "type": "boolean", "description": "Return `fixedText`: the file with all non-overlapping quick fixes applied (not written)." },
                    "format": { "type": "string", "enum": ["json", "agent"], "description": "`agent`: the diagnostics as short text (by file, errors first, each with its source line and fix), in fewer tokens than the JSON list." }
                },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "lint_snippet",
            "title": "Lint a FiveM Lua snippet",
            "description": "Diagnostics for Lua code that is not in a file yet, as if it were a client, server or shared script. Globals defined by other files are unknown here: list them in `globals`. Returns `fixedText` when quick fixes apply.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": { "type": "string" },
                    "side": { "type": "string", "enum": ["client", "server", "shared"], "description": "Default: client." },
                    "plugins": { "type": "array", "items": { "type": "string", "enum": cfx_lua_ide::plugin::builtin_names() }, "description": "The libraries the manifest loads, by plugin name: their rules apply, and the globals their plugin data lists for the files the manifest imports. A global a framework hands out at run time (a core object an export returns) still goes in `globals`." },
                    "ox_lib": { "type": "boolean", "description": "Same as `plugins: [\"ox_lib\"]`." },
                    "ai_lib": { "type": "boolean", "description": "Same as `plugins: [\"ai-lib\"]`." },
                    "globals": { "type": "array", "items": { "type": "string" }, "description": "Globals defined elsewhere (Config, QBCore, ...)." },
                    "level": level
                },
                "required": ["code"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "native",
            "title": "Look up a native or library function",
            "description": "FiveM natives (GTA V, RDR3, CFX), FiveM runtime functions and the Lua 5.4 library. `name` returns the exact entry: side (client / server / shared), game and its documentation with parameters. `query` searches names (case-insensitive substring).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Exact name, e.g. GetEntityCoords or string.format." },
                    "query": { "type": "string", "description": "Part of a name." },
                    "limit": { "type": "integer", "description": "Most search results (default 20)." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "rules",
            "title": "Diagnostic rules",
            "description": "Every rule code with its default severity and what it flags; `code` for one. Rules are turned off or re-levelled in .luarc.json (`diagnostics.disable`, `diagnostics.severity`) or per line with `---@diagnostic disable-next-line: <code>`.",
            "inputSchema": { "type": "object", "properties": { "code": { "type": "string" } } },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "exports",
            "title": "A resource's exports",
            "description": "The exports another resource can call on `resource` (also a name it answers through `provide`, such as qb-core for qbx_core), read from the resources under `folder`: name, parameters, the side that registers it, `---@deprecated` advice, doc comment and defining file:line. `complete: false` means some exports cannot be known (escrow, computed names, JavaScript or .NET scripts).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Absolute path of the server's resources folder (or any folder holding the resources)." },
                    "resource": { "type": "string" },
                    "side": { "type": "string", "enum": ["client", "server"], "description": "The caller's side; exports of the other side are listed apart." }
                },
                "required": ["folder", "resource"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "members",
            "title": "Members of a Lua expression",
            "description": "What a value holds, as the editor's completion sees it at the end of `path`: `QBCore.Functions`, `QBCore` (a local set from `exports['qb-core']:GetCoreObject()`), `lib` or `lib.callback` with ox_lib, `exports.qbx_core:GetCoreObject().Functions`. Each member: name, parameters, deprecation, doc, defining file:line. Resolved through the resources under `folder`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Absolute path of the server's resources folder." },
                    "path": { "type": "string", "description": "Absolute path of the .lua file the expression is written in (its locals, side and imports apply)." },
                    "text": { "type": "string", "description": "Unsaved content of `path`." },
                    "expression": { "type": "string" }
                },
                "required": ["folder", "path", "expression"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "events",
            "title": "Event handlers and triggers",
            "description": "Where an event is registered (RegisterNetEvent / AddEventHandler) and triggered (TriggerEvent, TriggerServerEvent, TriggerClientEvent) across the resources under `folder`. `name` for one event, `query` to search names.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string" },
                    "name": { "type": "string" },
                    "query": { "type": "string", "description": "Part of an event name (case-insensitive)." },
                    "limit": { "type": "integer", "description": "Most results (default 50)." }
                },
                "required": ["folder"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "symbols",
            "title": "Find definitions",
            "description": "Where globals, their fields (`QBCore.Functions.GetPlayer`), exports and event handlers are defined across the resources under `folder`, by name (fuzzy: the query's letters in order). Each hit: name, container, kind, file:line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "description": "Most results (default 50)." }
                },
                "required": ["folder", "query"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "context",
            "title": "What a file can use",
            "description": "Call before writing code in a FiveM Lua file: in few tokens, its resource and side (client / server / shared), the libraries loaded for it, the globals the resource's other files give it with their members and signatures (Config's fields, a framework object's functions), the exports of the resource and of the resources its manifest depends on, and the resource's events with their handler and trigger counts. Saves reading the other files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of the file." },
                    "folder": { "type": "string", "description": "The server's resources folder: with it, the exports of every resource the manifest depends on are known (scanned once, then kept)." }
                },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "resource_info",
            "title": "Resource and file side",
            "description": "The resource a file belongs to: its fxmanifest.lua lists (client, server, shared, files, dependencies), its exports with the side that registers each, the file's side, whether the manifest loads it, whether ox_lib is loaded for it and the globals the file defines.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Absolute path of a file in the resource, or the resource folder." } },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "asset",
            "title": "GTA V model, animation dictionary or clip",
            "description": "Where a model, animation dictionary or clip name used in Lua comes from: GTA V's own lists (Legacy and Enhanced) and the stream files of the folder's resources. A model gets each stream file's LODs, triangle and vertex counts and embedded textures; a dictionary its clips with lengths (the stream .ycd files replace the game's dictionary of that name); a clip its length, or `found: false` when the dictionary's list is complete and lacks it. Encrypted (escrow) files are named, never read.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Absolute path of the server's resources folder (or one resource)." },
                    "kind": { "type": "string", "enum": ["model", "dict", "clip"] },
                    "name": { "type": "string", "description": "The model, dictionary or clip name as written in Lua." },
                    "dict": { "type": "string", "description": "The clip's dictionary (kind `clip`)." }
                },
                "required": ["folder", "kind", "name"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "stream_audit",
            "title": "Stream folder audit",
            "description": "Checks every resource's stream folder: files the game cannot load (stream/unreadable: empty, XML exports, extracted pages without the RSC7 header, binary saved as text, wrong version, broken data), files over FiveM's 16 MiB memory warning with their largest textures (stream/oversized), and file names streamed from two places (stream/duplicate: warning when the content differs, information for same-size copies). Encrypted files are counted, not read.",
            "inputSchema": {
                "type": "object",
                "properties": { "folder": { "type": "string", "description": "Absolute path of the server's resources folder (or one resource)." } },
                "required": ["folder"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "server_command",
            "title": "Run a server console command",
            "description": "Runs a console command on the FXServer running on this machine, over RCON, and returns what it printed and what the console and this machine's game client logged right after (script errors included). Use it to restart a resource after a change: `ensure <resource>`; after a change to fxmanifest.lua or for a new resource, `refresh` first. Restarting a resource stops the ones that depend on it: `ensure` those too. Commands act on the live server and its players: stop the server or change its data only when the user asked. Never put a secret in a command: the server logs it. Port and password come from the server's cfg files (`set rcon_password`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of a file or folder of the server (server.cfg is looked for there and in the folders above)." },
                    "command": { "type": "string", "description": "For example `ensure my-resource`." },
                    "wait": { "type": "number", "description": "Seconds after the command whose console output is included (default 1, at most 30; 0 returns the command's answer alone, at once). txAdmin writes the log every 5 s, so the call takes up to 5 s more." }
                },
                "required": ["path", "command"]
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true }
        },
        {
            "name": "runtime_errors",
            "title": "Script errors of the running game",
            "description": "The script errors the local FiveM server and the game client on this machine logged, in one list, the last first: file and line, how often and how long ago, message, call stack and the code around the line. Repeats are one entry. Errors of a resource end when it starts again, and those of a file when it is saved. After a fix: `ensure` the resource with `server_command`, use it in game, then call this with `new: true` for what came since your last call. Server errors arrive up to 5 s late.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of a file or folder of the server." },
                    "side": { "type": "string", "enum": ["client", "server"], "description": "Default: both." },
                    "resource": { "type": "string", "description": "Only errors this resource takes part in." },
                    "new": { "type": "boolean", "description": "Only errors that happened since the last call with the same `side` and `resource`." },
                    "limit": { "type": "integer", "description": "Most errors to return (default 20)." }
                },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "server_log",
            "title": "Read the server console",
            "description": "The last lines of the server console log txAdmin writes, or the last ones containing `query` (`SCRIPT ERROR`, a resource name). The file is up to 5 s behind the server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of a file or folder of the server." },
                    "query": { "type": "string", "description": "Only lines containing this text (case-insensitive)." },
                    "lines": { "type": "integer", "description": "Most lines to return (default 100)." }
                },
                "required": ["path"]
            },
            "annotations": { "readOnlyHint": true }
        }
    ])
}

/// The last occurrence told, for every `side` and `resource` asked with: an error
/// one question leaves out is still new to the next.
type Told = std::collections::HashMap<(Option<String>, Option<String>), u64>;

/// The servers asked about.
static WATCHED: Mutex<Vec<(Watcher, Told)>> = Mutex::new(Vec::new());

fn tool_runtime_errors(args: &Value) -> Result<Value, String> {
    let path = Path::new(args["path"].as_str().ok_or("`path` is required")?);
    let side = match args["side"].as_str() {
        None => None,
        Some("client") => Some(LogSide::Client),
        Some("server") => Some(LogSide::Server),
        Some(s) => return Err(format!("unknown side `{s}`: client or server")),
    };
    let resource = args["resource"].as_str();
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let root = crate::rcon::Server::find(path)?.root;
    let mut all = WATCHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let i = match all.iter().position(|(w, _)| w.root() == root) {
        Some(i) => i,
        None => {
            all.push((Watcher::new(path)?, Told::new()));
            all.len() - 1
        }
    };
    let (watcher, told) = &mut all[i];
    watcher.read();
    let asked = (args["side"].as_str().map(String::from), resource.map(String::from));
    let new = args["new"].as_bool() == Some(true);
    let from = if new { told.get(&asked).copied().unwrap_or(0) } else { 0 };
    let mut found: Vec<_> = watcher
        .errors()
        .filter(|e| e.seen > from && side.is_none_or(|s| e.side == s))
        .filter(|e| resource.is_none_or(|r| e.of_resource(r)))
        .collect();
    // New errors past the limit are for the next call: the oldest go first.
    let mut until = watcher.seen();
    let left = if new { found.len().saturating_sub(limit) } else { 0 };
    if left > 0 {
        found.sort_by_key(|e| e.seen);
        found.truncate(limit);
        until = found.last().map_or(from, |e| e.seen);
    }
    let mut text = if found.is_empty() { "No script errors.".into() } else { error_report(watcher, &found, limit) };
    for (s, what) in [
        (LogSide::Server, "No txAdmin console log was found: server errors are unknown."),
        (LogSide::Client, "No FiveM client log was found on this machine: client errors are unknown."),
    ] {
        if !watcher.has(s) && side.is_none_or(|asked| asked == s) {
            text += &format!("\n{what}");
        }
    }
    if left > 0 {
        text += &format!("\n({left} more new errors: call again)");
    }
    told.insert(asked, until);
    if watcher.client_elsewhere() && side != Some(LogSide::Server) {
        text += "\nThe game client on this machine is on another server: its errors are left out.";
    }
    Ok(json!({ "agentText": text }))
}

fn tool_server_command(args: &Value) -> Result<Value, String> {
    let path = args["path"].as_str().ok_or("`path` is required")?;
    let command = args["command"].as_str().ok_or("`command` is required")?;
    let wait = args["wait"].as_f64().unwrap_or(crate::rcon::DEFAULT_WAIT);
    Ok(json!({ "agentText": crate::rcon::command(Path::new(path), command, wait)? }))
}

fn tool_server_log(args: &Value) -> Result<Value, String> {
    let path = args["path"].as_str().ok_or("`path` is required")?;
    let lines = args["lines"].as_u64().unwrap_or(100) as usize;
    Ok(json!({ "agentText": crate::rcon::log_tail(Path::new(path), lines, args["query"].as_str())? }))
}

/// A path under `folder`, with forward slashes.
fn rel_slash(folder: &Path, p: &Path) -> String {
    p.strip_prefix(folder).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn tool_stream_audit(args: &Value) -> Result<Value, String> {
    with_folder(args, |folder, ws| {
        ws.reindex_stream();
        let r = cfx_lua_ide::stream_audit::audit(ws);
        let findings: Vec<Value> = r
            .findings
            .iter()
            .map(|f| json!({ "file": rel_slash(folder, &f.path), "resource": f.resource, "code": f.code, "severity": crate::check::severity_name(f.severity), "message": f.message }))
            .collect();
        let mib = |n: u64| (n as f64 / f64::from(1 << 20)).round();
        Ok(
            json!({ "files": r.files, "encrypted": r.encrypted, "physicalMiB": mib(r.physical_bytes), "virtualMiB": mib(r.virtual_bytes), "findings": findings }),
        )
    })
}

fn tool_asset(args: &Value) -> Result<Value, String> {
    use cfx_lua_assets::AssetType;
    use cfx_lua_assets::game::game;
    use cfx_lua_ide::assets::{ClipList, dict_clips, drawable_summary, is_encrypted, stream_drawable};
    let name = args["name"].as_str().ok_or("`name` is required")?;
    let kind = args["kind"].as_str().ok_or("`kind` is required")?;
    with_folder(args, |folder, ws| {
        // The stamp covers Lua files only: stream files are listed again.
        ws.reindex_stream();
        let stream = |dicts: bool| -> Vec<Value> {
            ws.stream_files(name)
                .into_iter()
                .filter(|(_, _, ty)| (*ty == AssetType::Ycd) == dicts)
                .map(|(p, resource, ty)| {
                    let mut o = json!({ "resource": resource, "file": rel_slash(folder, &p) });
                    if is_encrypted(&p) {
                        o["encrypted"] = json!(true);
                    } else if let Some(d) = stream_drawable(&p, ty) {
                        o["summary"] = json!(drawable_summary(&d));
                    }
                    o
                })
                .collect()
        };
        let clips = |list: &ClipList| -> Value {
            json!(list.clips.iter().map(|(n, s)| json!({ "name": n, "seconds": s })).collect::<Vec<_>>())
        };
        Ok(match kind {
            "model" => json!({ "name": name, "gta": game().has_model(name), "stream": stream(false) }),
            "dict" => {
                let mut o = json!({ "name": name, "gta": game().dict(name).is_some(), "stream": stream(true) });
                if let Some(list) = dict_clips(ws, name) {
                    o["clipsFrom"] = json!(if list.stream { "stream" } else { "gta" });
                    o["complete"] = json!(list.complete);
                    o["clips"] = clips(&list);
                }
                o
            }
            "clip" => {
                let dict = args["dict"].as_str().ok_or("`dict` is required for a clip")?;
                let list = dict_clips(ws, dict).ok_or_else(|| {
                    format!("`{dict}` is neither in GTA V nor a readable stream file of {}", folder.display())
                })?;
                let mut o =
                    json!({ "name": name, "dict": dict, "clipsFrom": if list.stream { "stream" } else { "gta" } });
                match list.seconds(name) {
                    Some(secs) => {
                        o["found"] = json!(true);
                        o["seconds"] = json!(secs);
                    }
                    None => o["found"] = if list.complete { json!(false) } else { Value::Null },
                }
                o
            }
            _ => return Err(format!("unknown kind `{kind}`: model, dict or clip")),
        })
    })
}

fn level(args: &Value, default: Severity) -> Result<Severity, String> {
    match args["level"].as_str() {
        None => Ok(default),
        Some(s) => Severity::parse(s).ok_or_else(|| format!("unknown level `{s}`")),
    }
}

fn side_name(s: FileSide) -> &'static str {
    match s {
        FileSide::Client => "client",
        FileSide::Server => "server",
        FileSide::Shared => "shared",
        FileSide::Unknown => "unknown",
    }
}

/// Diagnostics most severe first, capped, with counts over all of them.
fn report(mut found: Vec<Found>, base: &Path, limit: usize, files: usize) -> Value {
    found.sort_by(|a, b| (a.severity, &a.file, a.range).cmp(&(b.severity, &b.file, b.range)));
    let mut by_code = serde_json::Map::new();
    for f in &found {
        let n = by_code.get(&f.code).and_then(Value::as_u64).unwrap_or(0);
        by_code.insert(f.code.clone(), json!(n + 1));
    }
    let mut by_severity = serde_json::Map::new();
    for s in [Severity::Error, Severity::Warning, Severity::Information, Severity::Hint] {
        by_severity.insert(check::severity_name(s).into(), json!(found.iter().filter(|f| f.severity == s).count()));
    }
    let list: Vec<Value> = found.iter().take(limit).map(|f| check::to_json(f, base)).collect();
    json!({
        "diagnostics": list,
        "summary": {
            "files": files,
            "total": found.len(),
            "truncated": found.len() > limit,
            "bySeverity": by_severity,
            "byCode": by_code,
        }
    })
}

fn tool_check(args: &Value) -> Result<Value, String> {
    let path = PathBuf::from(args["path"].as_str().ok_or("`path` is required")?);
    let text = args["text"].as_str();
    if text.is_none() && !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    if text.is_some() && path.is_dir() {
        return Err("`text` needs `path` to be a file".into());
    }
    let min = level(args, Severity::Warning)?;
    let limit = args["limit"].as_u64().unwrap_or(100) as usize;
    let config = crate::config::load_for(&path);
    let (mut ws, mut files) = if path.is_dir() {
        check::load(std::slice::from_ref(&path))
    } else {
        let mut ws = cfx_lua_ide::workspace::Workspace::default();
        ws.ensure(&path);
        (ws, vec![path.clone()])
    };
    crate::config::use_plugins(&mut ws, &config);
    if path.is_dir() {
        files.retain(|f| ws.info(f).loaded);
    }
    if let Some(t) = text {
        ws.update(&path, t);
    }
    let read = |f: &Path| -> String {
        match text {
            Some(t) if f == path => t.to_string(),
            _ => std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
        }
    };
    let found: Vec<Found> = files
        .par_iter()
        .flat_map_iter(|f| check::diagnose(&ws, f, &read(f), &config))
        .filter(|f| f.severity <= min)
        .collect();
    let base = if path.is_dir() { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
    let agent = args["format"].as_str() == Some("agent");
    let text = agent.then(|| check::agent_text(&found, &base, limit));
    let mut out = report(found, &base, limit, files.len());
    if let Some(t) = text {
        out = json!({ "agentText": t, "summary": out["summary"].clone() });
    }
    if args["fix"].as_bool() == Some(true) && path.is_file() {
        let source = read(&path);
        let fixed = check::fix_text(&ws, &path, &source, &config, min);
        out["fixedText"] = fixed.as_ref().map_or(Value::Null, |(t, _)| json!(t));
        out["fixesApplied"] = json!(fixed.map_or(0, |(_, n)| n));
    }
    Ok(out)
}

fn tool_snippet(args: &Value) -> Result<Value, String> {
    let code = args["code"].as_str().ok_or("`code` is required")?;
    let side = match args["side"].as_str().unwrap_or("client") {
        "client" => FileSide::Client,
        "server" => FileSide::Server,
        "shared" => FileSide::Shared,
        s => return Err(format!("unknown side `{s}`")),
    };
    let min = level(args, Severity::Hint)?;
    let mut config = LintConfig::default();
    if let Some(list) = args["globals"].as_array() {
        config.globals.extend(list.iter().filter_map(|g| g.as_str().map(str::to_string)));
    }
    let mut named: Vec<String> =
        args["plugins"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
    // The older flags for two of them.
    for (flag, name) in [("ox_lib", "ox_lib"), ("ai_lib", "ai-lib")] {
        if args[flag].as_bool() == Some(true) && !named.iter().any(|n| n == name) {
            named.push(name.into());
        }
    }
    let known = cfx_lua_ide::plugin::builtin_names();
    if let Some(bad) = named.iter().find(|n| !known.contains(&n.as_str())) {
        return Err(format!("unknown plugin `{bad}`; built-in: {}", known.join(", ")));
    }
    for n in &named {
        config.globals.extend(cfx_lua_ide::plugin::import_globals(n));
    }
    let parse = cfx_lua_ide::parse(code);
    let names = cfx_lua_ide::names(&parse, code);
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    let ctx =
        Context { side, active: cfx_lua_ide::plugin::Active::named(&named), config: &config, ..Default::default() };
    let lints = cfx_lua_ide::lint::lint(&parse, code, &names, &ctx);
    let index = LineIndex::new(code);
    let file = PathBuf::from("snippet.lua");
    let mut found: Vec<Found> = cfx_lua_ide::syntax_diagnostics(&parse, config.lua_version)
        .into_iter()
        .map(|d| Found {
            file: file.clone(),
            range: check::span(&index, code, d.range),
            severity: Severity::Error,
            code: d.code,
            message: d.message,
            fix: None,
        })
        .collect();
    found.extend(lints.iter().filter(|l| l.severity <= min).map(|l| check::found(&file, &index, code, l)));
    let mut out = report(found, Path::new(""), 500, 1);
    if parse.errors_in(config.lua_version).is_empty() {
        let fixable: Vec<_> = lints.into_iter().filter(|l| l.severity <= min).collect();
        let (text, n) = cfx_lua_ide::lint::apply_fixes(code, &fixable);
        if n > 0 {
            out["fixedText"] = json!(text);
            out["fixesApplied"] = json!(n);
        }
    }
    Ok(out)
}

fn item_json(name: &str, item: &cfx_lua_ide::library::LibItem, doc: bool) -> Value {
    let side = match (item.origin, item.side) {
        (Origin::Native, Side::Client) => "client",
        (Origin::Native, Side::Server) => "server",
        _ => "shared",
    };
    let game = match item.game {
        Game::Gta5 => "gta5",
        Game::Rdr3 => "rdr3",
        Game::Any => "any",
    };
    let origin = match item.origin {
        Origin::Lua => "lua",
        Origin::Runtime => "fivem-runtime",
        Origin::Native => "native",
    };
    let mut v = json!({ "name": name, "side": side, "game": game, "kind": origin, "function": item.function });
    if doc {
        v["doc"] = json!(library().doc(item));
        let text = cfx_lua_ide::library::file_text(item.file);
        // The declaration line (`function GetEntityCoords(entity, alive) end`).
        let decl = text[item.range.start().into()..].lines().next().unwrap_or_default();
        v["declaration"] =
            json!(if item.function { format!("function {}", decl.trim()) } else { decl.trim().to_string() });
    }
    v
}

fn tool_native(args: &Value) -> Result<Value, String> {
    let lib = library();
    if let Some(name) = args["name"].as_str() {
        let mut items: Vec<Value> = lib.get(name).iter().map(|i| item_json(name, i, true)).collect();
        if items.is_empty() {
            // Case-insensitive exact match.
            if let Some((n, list)) = lib.names().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
                items = list.iter().map(|i| item_json(n, i, true)).collect();
            }
        }
        if !items.is_empty() {
            return Ok(json!({ "entries": items }));
        }
        if args["query"].is_null() {
            return Err(format!("no native or library function named `{name}`; try `query`"));
        }
    }
    let query = args["query"].as_str().ok_or("`name` or `query` is required")?.to_lowercase();
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let mut hits: Vec<(bool, &str, &cfx_lua_ide::library::LibItem)> = lib
        .names()
        .filter_map(|(n, list)| {
            let lower = n.to_lowercase();
            lower.contains(&query).then(|| (!lower.starts_with(&query), n, &list[0]))
        })
        .collect();
    hits.sort_by(|a, b| (a.0, a.1.len(), a.1).cmp(&(b.0, b.1.len(), b.1)));
    let total = hits.len();
    let list: Vec<Value> = hits.into_iter().take(limit).map(|(_, n, i)| item_json(n, i, false)).collect();
    Ok(json!({ "matches": list, "total": total }))
}

fn tool_rules(args: &Value) -> Result<Value, String> {
    let entry = |code: &str, s: Option<Severity>| {
        json!({
            "code": code,
            "defaultSeverity": s.map_or("off", check::severity_name),
            "description": describe(code).unwrap_or_default(),
        })
    };
    match args["code"].as_str() {
        Some(code) => {
            RULES.iter().find(|(c, _)| *c == code).map(|(c, s)| entry(c, *s)).ok_or_else(|| format!("no rule `{code}`"))
        }
        None => Ok(json!({ "rules": RULES.iter().map(|(c, s)| entry(c, *s)).collect::<Vec<_>>() })),
    }
}

/// Runs `f` over the workspace of `args.folder`: the one kept from an earlier
/// call, refreshed from the disk, or a new scan.
fn with_folder<T>(args: &Value, f: impl FnOnce(&Path, &mut Workspace) -> Result<T, String>) -> Result<T, String> {
    let folder = PathBuf::from(args["folder"].as_str().ok_or("`folder` is required")?);
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let stamp = cfx_lua_ide::workspace::stamp(std::slice::from_ref(&folder));
    let mut scanned = SCANNED.lock().unwrap_or_else(|e| e.into_inner());
    let i = match scanned.iter().position(|s| s.folder == folder) {
        Some(i) => {
            let s = &mut scanned[i];
            if s.stamp != stamp {
                s.ws.refresh(&s.stamp, &stamp);
                s.stamp = stamp;
            }
            i
        }
        None => {
            if scanned.len() >= MAX_SCANNED {
                scanned.remove(0);
            }
            let mut ws = Workspace::scan(std::slice::from_ref(&folder));
            crate::config::use_plugins(&mut ws, &crate::config::load_for(&folder));
            scanned.push(Scanned { folder: folder.clone(), stamp, ws });
            scanned.len() - 1
        }
    };
    f(&folder, &mut scanned[i].ws)
}

/// `file:line` relative to `base`, 1-based.
fn place(base: &Path, file: &Path, offset: u32) -> String {
    let line =
        std::fs::read(file).map(|b| b.iter().take(offset as usize).filter(|c| **c == b'\n').count() + 1).unwrap_or(0);
    let rel = file.strip_prefix(base).unwrap_or(file).to_string_lossy().replace('\\', "/");
    format!("{rel}:{line}")
}

fn api_item_json(base: &Path, i: &cfx_lua_ide::workspace::ApiItem) -> Value {
    let mut v = json!({ "name": i.name, "signature": i.signature() });
    if let Some(d) = i.deprecated() {
        v["deprecated"] = json!(d);
    }
    if !i.doc.is_empty() {
        v["doc"] = json!(i.doc);
    }
    if let Some((f, o)) = &i.location {
        v["defined"] = json!(place(base, f, *o));
    }
    if i.side != FileSide::Unknown {
        v["side"] = json!(side_name(i.side));
    }
    v
}

fn tool_exports(args: &Value) -> Result<Value, String> {
    with_folder(args, |folder, ws| exports_in(args, folder, ws))
}

fn exports_in(args: &Value, folder: &Path, ws: &mut Workspace) -> Result<Value, String> {
    let resource = args["resource"].as_str().ok_or("`resource` is required")?;
    let side = match args["side"].as_str() {
        Some("client") => FileSide::Client,
        Some("server") => FileSide::Server,
        _ => FileSide::Unknown,
    };
    let e = ws
        .exports_on(resource, side)
        .ok_or_else(|| format!("no resource under {} is or provides `{resource}`", folder.display()))?;
    let mut out = json!({
        "resource": e.resource,
        "complete": e.complete,
        "exports": e.items.iter().map(|i| api_item_json(folder, i)).collect::<Vec<_>>(),
    });
    if !e.other_side.is_empty() {
        out["otherSide"] = json!(e.other_side.iter().map(|i| api_item_json(folder, i)).collect::<Vec<_>>());
    }
    Ok(out)
}

fn tool_members(args: &Value) -> Result<Value, String> {
    with_folder(args, |folder, ws| members_in(args, folder, ws))
}

fn members_in(args: &Value, folder: &Path, ws: &mut Workspace) -> Result<Value, String> {
    let path = PathBuf::from(args["path"].as_str().ok_or("`path` is required")?);
    let expression = args["expression"].as_str().ok_or("`expression` is required")?;
    let text = match args["text"].as_str() {
        Some(t) => t.to_string(),
        None => {
            String::from_utf8_lossy(&std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?).into_owned()
        }
    };
    ws.ensure(&path);
    let items = ws
        .members_of_expression(&path, &text, expression)
        .ok_or_else(|| format!("`{expression}` resolves to nothing known at the end of {}", path.display()))?;
    Ok(
        json!({ "expression": expression, "members": items.iter().map(|i| api_item_json(folder, i)).collect::<Vec<_>>() }),
    )
}

fn tool_events(args: &Value) -> Result<Value, String> {
    with_folder(args, |folder, ws| events_in(args, folder, ws))
}

fn events_in(args: &Value, folder: &Path, ws: &mut Workspace) -> Result<Value, String> {
    let limit = args["limit"].as_u64().unwrap_or(50) as usize;
    if let Some(name) = args["name"].as_str() {
        let sites = ws.event_sites(name);
        if sites.is_empty() {
            return Err(format!("no file under {} registers or triggers `{name}`", folder.display()));
        }
        let list = |handled: bool| -> Vec<String> {
            sites.iter().filter(|s| s.2 == handled).take(limit).map(|(f, o, _)| place(folder, f, *o)).collect()
        };
        return Ok(json!({ "event": name, "registered": list(true), "triggered": list(false) }));
    }
    let query = args["query"].as_str().ok_or("`name` or `query` is required")?.to_lowercase();
    let hits: Vec<Value> = ws
        .event_names()
        .into_iter()
        .filter(|(n, _, _)| n.to_lowercase().contains(&query))
        .map(|(n, h, t)| json!({ "event": n, "handlers": h, "triggers": t }))
        .collect();
    let total = hits.len();
    Ok(json!({ "matches": hits.into_iter().take(limit).collect::<Vec<_>>(), "total": total }))
}

fn tool_symbols(args: &Value) -> Result<Value, String> {
    with_folder(args, |folder, ws| {
        let query = args["query"].as_str().ok_or("`query` is required")?;
        let limit = args["limit"].as_u64().unwrap_or(50) as usize;
        let hits: Vec<Value> = ws
            .symbols(query, limit)
            .iter()
            .map(|s| {
                let kind = match s.kind {
                    cfx_lua_ide::workspace::WsSymbolKind::Function => "function",
                    cfx_lua_ide::workspace::WsSymbolKind::Variable => "variable",
                    cfx_lua_ide::workspace::WsSymbolKind::Field => "field",
                    cfx_lua_ide::workspace::WsSymbolKind::Export => "export",
                    cfx_lua_ide::workspace::WsSymbolKind::Event => "event",
                };
                json!({ "name": s.name, "container": s.container, "kind": kind, "defined": place(folder, &s.path, s.offset) })
            })
            .collect();
        Ok(json!({ "query": query, "symbols": hits }))
    })
}

fn tool_context(args: &Value) -> Result<Value, String> {
    let path = PathBuf::from(args["path"].as_str().ok_or("`path` is required")?);
    if !path.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if args["folder"].is_string() {
        with_folder(args, |_, ws| context_of(&path, ws))
    } else {
        let mut ws = Workspace::default();
        ws.ensure(&path);
        crate::config::use_plugins(&mut ws, &crate::config::load_for(&path));
        context_of(&path, &mut ws)
    }
}

/// What an agent needs before writing in `path`, in few tokens: its resource and
/// side, the globals other files give it (with their members), the exports it
/// can call and the events of its resource.
fn context_of(path: &Path, ws: &mut Workspace) -> Result<Value, String> {
    use std::fmt::Write;
    const GLOBALS: usize = 60;
    const MEMBERS: usize = 25;
    ws.ensure(path);
    let text =
        String::from_utf8_lossy(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?).into_owned();
    if cfx_lua_ide::is_escrow(&text) {
        return Err(format!("{} is an escrow (encrypted) file: it is never read", path.display()));
    }
    let info = ws.info(path);
    let Some((root, name, m)) = ws.resource(path).map(|(r, n, m)| (r.to_path_buf(), n.to_string(), m.clone())) else {
        return Err(format!("{} is not inside a resource (no fxmanifest.lua above it)", path.display()));
    };
    let side = info.side;
    let mut out = String::new();
    let active = ws.active_plugins(path);
    let _ = writeln!(
        out,
        "resource {name}: {} file{}{}",
        side_name(side),
        if info.loaded { "" } else { " (no manifest list loads it)" },
        if active.names().is_empty() { String::new() } else { format!(", libraries: {}", active.names().join(", ")) }
    );
    // Globals of the resource's other files this side sees.
    let sees = |other: FileSide| {
        other == FileSide::Shared
            || other == side
            || matches!(side, FileSide::Unknown | FileSide::Shared) && other != FileSide::Unknown
    };
    let mut globals: Vec<String> = ws
        .lua_files()
        .into_iter()
        .filter(|f| f != path && f.starts_with(&root))
        .filter(|f| {
            let i = ws.info(f);
            i.loaded && sees(i.side)
        })
        .flat_map(|f| ws.globals_of(&f))
        .collect();
    globals.sort();
    globals.dedup();
    if !globals.is_empty() {
        let _ = writeln!(out, "globals from other files ({}):", globals.len());
        let shown: Vec<String> = globals.iter().take(GLOBALS).cloned().collect();
        for (g, (item, members)) in shown.iter().zip(ws.globals_overview(path, &text, &shown)) {
            if members.is_empty() {
                let _ = writeln!(out, "  {}", item.as_ref().map_or_else(|| g.clone(), item_short));
                continue;
            }
            let list: Vec<String> = members.iter().take(MEMBERS).map(item_short).collect();
            let more = if members.len() > MEMBERS { format!(", +{}", members.len() - MEMBERS) } else { String::new() };
            let _ = writeln!(out, "  {g}: {}{more}", list.join(", "));
        }
        if globals.len() > GLOBALS {
            let _ = writeln!(out, "  ... {} more", globals.len() - GLOBALS);
        }
    }
    // Exports: the resource's own, and those of the resources its manifest names.
    let mut sources = vec![name.clone()];
    sources.extend(m.dependencies.iter().cloned());
    for r in sources {
        let Some(e) = ws.exports_on(&r, side) else { continue };
        if e.items.is_empty() {
            continue;
        }
        let list: Vec<String> = e.items.iter().take(GLOBALS).map(item_short).collect();
        let _ = writeln!(
            out,
            "exports[\"{}\"]{}: {}",
            e.resource,
            if e.complete { "" } else { " (some unknown)" },
            list.join(", ")
        );
    }
    // Events whose handlers or triggers are in the resource.
    let mut events: Vec<String> = Vec::new();
    for (ev, _, _) in ws.event_names() {
        let sites = ws.event_sites(&ev);
        let (handled, sent) = sites
            .iter()
            .filter(|(f, ..)| f.starts_with(&root))
            .fold((0, 0), |(h, t), (_, _, is_handler)| if *is_handler { (h + 1, t) } else { (h, t + 1) });
        if handled + sent > 0 {
            events.push(format!("{ev} ({handled} handlers, {sent} triggers)"));
        }
    }
    if !events.is_empty() {
        let _ = writeln!(
            out,
            "events ({}): {}",
            events.len(),
            events.iter().take(GLOBALS).cloned().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(json!({ "agentText": out, "resource": name, "side": side_name(side) }))
}

/// `name(a, b)`, `name: type` or `name`.
fn item_short(i: &cfx_lua_ide::workspace::ApiItem) -> String {
    match (&i.params, &i.ty) {
        (Some(p), _) => format!("{}{}({})", if i.method { ":" } else { "" }, i.name, p.join(", ")),
        (None, Some(t)) if t.len() <= 40 => format!("{}: {t}", i.name),
        _ => i.name.clone(),
    }
}

fn tool_resource(args: &Value) -> Result<Value, String> {
    let given = PathBuf::from(args["path"].as_str().ok_or("`path` is required")?);
    let file = if given.is_dir() { given.join("fxmanifest.lua") } else { given.clone() };
    let mut ws = cfx_lua_ide::workspace::Workspace::default();
    ws.ensure(&file);
    let Some((root, name, m)) = ws.resource(&file) else {
        return Err(format!("{} is not inside a resource (no fxmanifest.lua above it)", given.display()));
    };
    let mut out = json!({
        "resource": name,
        "root": root.to_string_lossy(),
        "manifest": {
            "client": m.client, "server": m.server, "shared": m.shared, "files": m.files,
            "dependencies": m.dependencies, "games": m.games, "dynamic": m.dynamic,
        },
    });
    let name = name.to_string();
    if let Some(e) = ws.exports_on(&name, FileSide::Unknown) {
        let list: Vec<Value> = e
            .items
            .iter()
            .map(|i| json!({ "name": i.name, "signature": i.signature(), "side": side_name(i.side) }))
            .collect();
        out["exports"] = json!(list);
        out["exportsComplete"] = json!(e.complete);
    }
    if given.is_file() {
        let info = ws.info(&given);
        let active = ws.active_plugins(&given);
        out["file"] = json!({
            "side": side_name(info.side),
            "loaded": info.loaded,
            "oxLib": active.has("ox_lib"),
            "plugins": active.names(),
            "globalsUnknown": info.globals_unknown,
            "globalsDefined": ws.globals_of(&given),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tool: &str, args: Value) -> Value {
        let line =
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
        handle(&line.to_string()).unwrap()["result"].clone()
    }

    #[test]
    fn asset_and_stream_audit() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-assets-{}", std::process::id()));
        for (res, files) in [
            ("app", &[("my_prop.ydr", &b"FXAP\x01"[..]), ("empty.ydr", b""), ("shared.ytd", b"RSC7\x0d\0\0\0")][..]),
            ("other", &[("shared.ytd", &b"RSC7"[..])][..]),
        ] {
            std::fs::create_dir_all(root.join(res).join("stream")).unwrap();
            std::fs::write(root.join(res).join("fxmanifest.lua"), "client_script 'c.lua'\n").unwrap();
            for (name, bytes) in files {
                std::fs::write(root.join(res).join("stream").join(name), bytes).unwrap();
            }
        }
        let folder = root.to_string_lossy().to_string();
        let s = |r: Value| r["structuredContent"].clone();

        let r = s(call("asset", json!({ "folder": folder, "kind": "model", "name": "prop_cs_burger_01" })));
        assert_eq!((r["gta"].as_bool(), r["stream"].as_array().map(Vec::len)), (Some(true), Some(0)), "{r}");
        let r = s(call("asset", json!({ "folder": folder, "kind": "model", "name": "MY_PROP" })));
        assert_eq!(
            r["stream"][0],
            json!({ "resource": "app", "file": "app/stream/my_prop.ydr", "encrypted": true }),
            "{r}"
        );
        let r =
            s(call("asset", json!({ "folder": folder, "kind": "clip", "dict": "cellphone@self", "name": "selfie" })));
        assert_eq!((r["found"].as_bool(), r["clipsFrom"].as_str()), (Some(true), Some("gta")), "{r}");
        assert!((r["seconds"].as_f64().unwrap() - 2.4).abs() < 0.01, "{r}");
        let r = s(call("asset", json!({ "folder": folder, "kind": "clip", "dict": "cellphone@self", "name": "nope" })));
        assert_eq!(r["found"], false, "{r}");

        let r = s(call("stream_audit", json!({ "folder": folder })));
        assert_eq!((r["files"].as_u64(), r["encrypted"].as_u64()), (Some(4), Some(1)), "{r}");
        let found: Vec<(&str, &str, &str)> = r["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["code"].as_str().unwrap(), f["severity"].as_str().unwrap(), f["file"].as_str().unwrap()))
            .collect();
        assert!(found.contains(&("stream/unreadable", "error", "app/stream/empty.ydr")), "{r}");
        assert!(found.contains(&("stream/duplicate", "warning", "app/stream/shared.ytd")), "{r}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn context_refuses_an_escrow_file() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-escrow-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("fxmanifest.lua"), "client_script 'c.lua'\n").unwrap();
        std::fs::write(root.join("c.lua"), b"FXAP\x01\x02").unwrap();
        let r = call("context", json!({ "path": root.join("c.lua").to_string_lossy() }));
        assert_eq!(r["isError"], true, "{r}");
        assert!(r.to_string().contains("escrow"), "{r}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn new_runtime_errors_are_told_once() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("resources")).unwrap();
        std::fs::create_dir_all(root.join("default/logs")).unwrap();
        std::fs::write(root.join("server.cfg"), "").unwrap();
        let config = json!({ "server": { "dataPath": root.to_string_lossy() } });
        std::fs::write(root.join("default/config.json"), config.to_string()).unwrap();
        let log: String = ["a", "b", "c"].map(|n| format!("[ x] SCRIPT ERROR: @{n}/x.lua:1: {n}\n")).concat();
        std::fs::write(root.join("default/logs/fxserver.log"), log).unwrap();
        let ask = |extra: Value| {
            let mut args = json!({ "path": root.to_string_lossy(), "side": "server", "new": true, "limit": 2 });
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            call("runtime_errors", args)["content"][0]["text"].as_str().unwrap().to_string()
        };
        let first = ask(json!({}));
        assert!(first.contains("@a/") && first.contains("@b/") && first.contains("(1 more new errors"), "{first}");
        let second = ask(json!({}));
        assert!(second.contains("@c/") && !second.contains("@a/"), "{second}");
        assert_eq!(ask(json!({})), "No script errors.");
        // What another question asks for is still new to it.
        assert!(ask(json!({ "resource": "a" })).contains("@a/"));
        assert!(ask(json!({ "new": false })).contains("(1 more)"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn protocol() {
        let init = handle(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        // Unknown versions get ours; notifications get no answer.
        let init =
            handle(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#)
                .unwrap();
        assert_eq!(init["result"]["protocolVersion"], LATEST);
        assert!(handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let list = handle(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 15);
        assert_eq!(handle("{nope").unwrap()["error"]["code"], -32700);
        assert_eq!(handle(r#"{"jsonrpc":"2.0","id":3,"method":"x"}"#).unwrap()["error"]["code"], -32601);
        let bad = handle(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope"}}"#).unwrap();
        assert_eq!(bad["error"]["code"], -32602);
        // A failing tool is a result with isError.
        let r = call("check", json!({ "path": "Z:/does/not/exist.lua" }));
        assert_eq!(r["isError"], true);
    }

    #[test]
    fn snippet_native_rules() {
        let r = call(
            "lint_snippet",
            json!({ "code": "local ped = PlayerPedId()\nprint(ped, Config)\n", "ox_lib": true, "globals": ["Config"] }),
        );
        let s = &r["structuredContent"];
        assert_eq!(s["diagnostics"][0]["code"], "ox/cache-ped", "{s}");
        assert_eq!(s["fixedText"], "local ped = cache.ped\nprint(ped, Config)\n");
        let r = call("lint_snippet", json!({ "code": "local p = PlayerPedId()\nprint(p)\n", "side": "server" }));
        assert_eq!(r["structuredContent"]["diagnostics"][0]["code"], "fivem/wrong-side-native");
        // `plugins` names any built-in plugin: its rules and its files' globals.
        let code = "local ped = PlayerPedId()\nprint(ped, ESX, MySQL, noop)\n";
        let r = call("lint_snippet", json!({ "code": code, "plugins": ["ox_lib", "es_extended", "oxmysql"] }));
        let codes: Vec<_> = r["structuredContent"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(codes, ["ox/cache-ped"], "{r}");
        let r = call("lint_snippet", json!({ "code": code, "plugins": ["nope"] }));
        assert_eq!(r["isError"], true);
        let r = call("native", json!({ "name": "GetEntityCoords" }));
        // A GTA V client native and a CFX server one share the name.
        let entries = r["structuredContent"]["entries"].as_array().unwrap().clone();
        let sides: Vec<(&str, &str)> =
            entries.iter().map(|e| (e["side"].as_str().unwrap(), e["game"].as_str().unwrap())).collect();
        assert!(sides.contains(&("client", "gta5")) && sides.contains(&("server", "any")), "{sides:?}");
        assert!(entries[0]["declaration"].as_str().unwrap().starts_with("function GetEntityCoords("));
        let r = call("native", json!({ "query": "entitycoords", "limit": 3 }));
        assert_eq!(r["structuredContent"]["matches"].as_array().unwrap().len(), 3);
        let r = call("rules", json!({ "code": "fivem/source-after-wait" }));
        assert_eq!(r["structuredContent"]["defaultSeverity"], "warning");
    }

    #[test]
    fn check_and_resource_info() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-{}", std::process::id()));
        let res = root.join("app");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("fxmanifest.lua"), "client_script 'c.lua'\nserver_script 's.lua'\n").unwrap();
        std::fs::write(res.join("c.lua"), "Shared = 1\n").unwrap();
        std::fs::write(res.join("s.lua"), "print(Shared)\n").unwrap();
        let r = call("check", json!({ "path": root.to_string_lossy() }));
        let s = &r["structuredContent"];
        assert_eq!(s["summary"]["byCode"]["undefined-global"], 1, "{s}");
        assert_eq!(s["diagnostics"][0]["file"], "app/s.lua");
        // `format: "agent"`: short text, sent as itself.
        let r = call("check", json!({ "path": root.to_string_lossy(), "format": "agent" }));
        assert_eq!(
            r["content"][0]["text"],
            "app/s.lua\n  1:7 warning [undefined-global] Undefined global `Shared`.\n    > print(Shared)\n",
            "{r}"
        );
        // Unsaved text replaces the file.
        let file = res.join("s.lua");
        let r = call(
            "check",
            json!({ "path": file.to_string_lossy(), "text": "local x = GetHashKey('a')\nprint(x)\n", "level": "hint", "fix": true }),
        );
        let s = &r["structuredContent"];
        assert_eq!(s["fixedText"], "local x = joaat('a')\nprint(x)\n", "{s}");
        let r = call("resource_info", json!({ "path": file.to_string_lossy() }));
        let s = &r["structuredContent"];
        assert_eq!((s["resource"].as_str(), s["file"]["side"].as_str()), (Some("app"), Some("server")), "{s}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn context_lists_what_a_file_can_use() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-context-{}", std::process::id()));
        let res = root.join("shop");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(
            res.join("fxmanifest.lua"),
            "shared_script 'config.lua'\nclient_scripts { 'util.lua', 'main.lua' }\nserver_script 's.lua'\n",
        )
        .unwrap();
        std::fs::write(res.join("config.lua"), "Config = { price = 5, items = {} }\n").unwrap();
        std::fs::write(res.join("util.lua"), "function Buy(item, count) end\nexports('Open', function(shop) end)\n")
            .unwrap();
        std::fs::write(res.join("main.lua"), "RegisterNetEvent('shop:bought', function() end)\n").unwrap();
        std::fs::write(res.join("s.lua"), "function ServerOnly() end\nexports('GetPrice', function(item) return 1 end)\nTriggerClientEvent('shop:bought', -1)\n").unwrap();
        let r = call("context", json!({ "path": res.join("main.lua").to_string_lossy() }));
        let text = r["content"][0]["text"].as_str().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(text.starts_with("resource shop: client file\n"), "{text}");
        assert!(text.contains("\n  Buy(item, count)\n"), "{text}");
        assert!(text.contains("\n  Config: items, price: integer\n"), "{text}");
        // A server global is not the client's.
        assert!(!text.contains("ServerOnly"), "{text}");
        // Exports the client can call: not the server's `GetPrice`.
        assert!(text.contains("exports[\"shop\"]: Open(shop)\n"), "{text}");
        assert!(text.contains("shop:bought (1 handlers, 1 triggers)"), "{text}");
    }

    #[test]
    fn exports_members_events() {
        let root = std::env::temp_dir().join(format!("cfx-mcp-api-{}", std::process::id()));
        let core = root.join("core");
        let app = root.join("app");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(core.join("fxmanifest.lua"), "server_script 's.lua'\nclient_script 'c.lua'\n").unwrap();
        std::fs::write(
            core.join("s.lua"),
            "Core = { Functions = {} }\n---Gets a player.\nfunction Core.Functions.GetPlayer(src) end\n---@deprecated use GetPlayer\nfunction Core.Functions.Old() end\nexports('GetCoreObject', function() return Core end)\nRegisterNetEvent('core:hello', function() end)\n",
        )
        .unwrap();
        std::fs::write(core.join("c.lua"), "exports('Notify', function(text) end)\nTriggerServerEvent('core:hello')\n")
            .unwrap();
        std::fs::write(app.join("fxmanifest.lua"), "server_script 's.lua'\n").unwrap();
        std::fs::write(app.join("s.lua"), "local C = exports.core:GetCoreObject()\n").unwrap();
        let folder = root.to_string_lossy().to_string();

        let r = call("exports", json!({ "folder": folder, "resource": "core", "side": "server" }));
        let s = &r["structuredContent"];
        assert_eq!(s["exports"][0]["name"], "GetCoreObject", "{s}");
        assert_eq!(s["otherSide"][0]["signature"], "Notify(text)", "{s}");
        assert_eq!(s["otherSide"][0]["side"], "client");
        assert_eq!(s["complete"], true);

        let file = app.join("s.lua");
        let r =
            call("members", json!({ "folder": folder, "path": file.to_string_lossy(), "expression": "C.Functions" }));
        let s = &r["structuredContent"];
        assert_eq!(s["members"][0]["signature"], "GetPlayer(src)", "{s}");
        assert_eq!(s["members"][0]["doc"], "Gets a player.");
        assert_eq!(s["members"][0]["defined"], "core/s.lua:3");
        assert_eq!(s["members"][1]["deprecated"], "use GetPlayer");
        let r = call(
            "members",
            json!({ "folder": folder, "path": file.to_string_lossy(), "expression": "exports.core:GetCoreObject()" }),
        );
        assert_eq!(r["structuredContent"]["members"][0]["name"], "Functions", "{r}");

        let r = call("events", json!({ "folder": folder, "name": "core:hello" }));
        let s = &r["structuredContent"];
        assert_eq!(
            (s["registered"][0].as_str(), s["triggered"][0].as_str()),
            (Some("core/s.lua:7"), Some("core/c.lua:2")),
            "{s}"
        );
        let r = call("events", json!({ "folder": folder, "query": "HELLO" }));
        assert_eq!(r["structuredContent"]["total"], 1);

        let r = call("symbols", json!({ "folder": folder, "query": "getplayer" }));
        let s = &r["structuredContent"]["symbols"][0];
        assert_eq!(
            (s["name"].as_str(), s["container"].as_str(), s["kind"].as_str()),
            (Some("GetPlayer"), Some("Core.Functions"), Some("function")),
            "{r}"
        );
        assert_eq!(s["defined"], "core/s.lua:3");
        let r = call("symbols", json!({ "folder": folder, "query": "core:hel" }));
        assert_eq!(r["structuredContent"]["symbols"][0]["kind"], "event", "{r}");

        // The kept workspace follows the disk: a new export, then a deleted file.
        std::fs::write(core.join("c.lua"), "exports('Notify', function(text) end)\nexports('Toast', function() end)\n")
            .unwrap();
        let r = call("exports", json!({ "folder": folder, "resource": "core", "side": "client" }));
        let names: Vec<&str> =
            r["structuredContent"]["exports"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
        assert!(names.contains(&"Toast"), "{r}");
        std::fs::remove_file(core.join("c.lua")).unwrap();
        let r = call("exports", json!({ "folder": folder, "resource": "core", "side": "client" }));
        assert!(r["structuredContent"]["otherSide"].is_array() && !r.to_string().contains("Toast"), "{r}");

        let r = call("resource_info", json!({ "path": core.join("s.lua").to_string_lossy() }));
        assert_eq!(r["structuredContent"]["exports"][0]["name"], "GetCoreObject", "{r}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
