//! The workspace: resources (folders with an `fxmanifest.lua` / `__resource.lua`),
//! their files, the side each file runs on and the globals each file defines.
//!
//! Every resource runs in Lua states of its own, one per side, so a global is
//! visible to the files of the same resource on the same side (shared files on
//! both) and through the manifest's `@resource/file.lua` imports. Closed files keep
//! only this summary, never a tree.

pub(crate) mod items;
mod load_order;
pub(crate) mod locale;
pub(crate) mod query;
#[cfg(test)]
pub(crate) use query::distance;
mod nui;
mod ts;
mod weapons;

pub use query::{ApiItem, Exports, FileRanges, NuiAt, NuiTarget, TypeTarget, WsSymbol, WsSymbolKind};

use crate::api::FileApi;
use crate::fx::{HashMap, HashSet};
use crate::library::Game;
use crate::lint::{Context, LintConfig};
use crate::manifest::{FileSide, Manifest};
use crate::names::{Access, Names, Target};
use crate::{Parse, is_escrow};
use cfx_lua_assets::AssetType;
use cfx_lua_syntax::SyntaxKind::*;
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// Globals a file defines: `X = ...`, `function X()`, `_G.X = ...`, `_ENV.X = ...`,
/// `rawset(_G, 'X', ...)`.
pub fn global_writes(parse: &Parse, text: &str, names: &Names) -> Vec<String> {
    global_writes_in(&parse.syntax(), text, names)
}

pub(crate) fn global_writes_in(root: &cfx_lua_syntax::SyntaxNode, text: &str, names: &Names) -> Vec<String> {
    let mut out: Vec<String> = names
        .refs
        .iter()
        .filter(|r| r.target == Target::Global && r.access == Access::Write)
        .map(|r| text[r.range].to_string())
        .chain(names.declared_globals.iter().map(|r| text[*r].to_string()))
        .collect();
    // `_G`, `_ENV`, `_ENV._G`, `_G._G._G`.
    fn is_env(text: &str, names: &Names, n: &cfx_lua_syntax::SyntaxNode) -> bool {
        match n.kind() {
            NAME_EXPR => {
                matches!(&text[n.text_range()], "_G" | "_ENV")
                    && names.refs.iter().any(|r| r.range == n.text_range() && r.target == Target::Global)
            }
            INDEX_EXPR => {
                crate::lint::field_name(n).is_some_and(|f| f.text() == "_G")
                    && n.first_child().is_some_and(|o| is_env(text, names, &o))
            }
            _ => false,
        }
    }
    let is_env = |n: &cfx_lua_syntax::SyntaxNode| is_env(text, names, n);
    for node in root.descendants() {
        match node.kind() {
            INDEX_EXPR if node.parent().is_some_and(|p| p.kind() == VAR_LIST) => {
                if node.first_child().is_some_and(|o| is_env(&o))
                    && let Some(field) = crate::lint::field_name(&node)
                {
                    out.push(field.text().to_string());
                }
            }
            CALL_EXPR => {
                let callee = node.first_child();
                if callee.as_ref().is_some_and(|c| &text[c.text_range()] == "rawset")
                    && let Some(args) = node.children().find(|c| c.kind() == ARG_LIST)
                {
                    let a: Vec<_> = args.children().collect();
                    if a.len() == 3
                        && is_env(&a[0])
                        && a[1].kind() == LITERAL_EXPR
                        && let Some(s) = crate::util::unquote(text[a[1].text_range()].trim())
                    {
                        out.push(s.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Globals a file reads or changes a field of, without defining them.
fn global_uses(text: &str, names: &Names) -> HashSet<String> {
    names
        .refs
        .iter()
        .filter(|r| r.target == Target::Global && r.access != Access::Write)
        .map(|r| text[r.range].to_string())
        .collect()
}

/// A path as a map key: `/` separators, lower case on Windows.
pub fn key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

#[derive(Debug, Default)]
struct FileEntry {
    path: PathBuf,
    resource: Option<usize>,
    /// Relative to the resource folder, `/` separators.
    rel: String,
    /// The side the manifest gives it (kept: matching the manifest's globs
    /// again for every file of a state, in every query, was most of the time).
    side: FileSide,
    globals: HashSet<String>,
    uses: HashSet<String>,
    escrow: bool,
    api: FileApi,
    facts: crate::plugin::PluginFacts,
    items: items::Facts,
    load: load_order::Facts,
    /// Loads Lua code at run time: `None` when it does not; else the resources
    /// it reads the code from by name (`LoadResourceFile('res', ...)`), empty when
    /// it may be its own (`require`, a non-literal resource, no file read).
    runs_from: Option<Vec<String>>,
    /// A `---@meta` file: definitions only, never run.
    meta: bool,
}

#[derive(Debug)]
struct Resource {
    root: PathBuf,
    name: String,
    manifest: Manifest,
    escrow: bool,
    /// A file of the resource loads Lua code at run time.
    loader: bool,
    files: Vec<String>,
    /// Exports registered by the resource's JavaScript scripts, by side.
    js_exports: Vec<(String, FileSide)>,
    /// A script whose exports cannot be read (a computed name in JavaScript, a
    /// glob over JavaScript files, a .NET assembly, a Lua script missing on disk).
    foreign: bool,
    /// State bag keys its JavaScript scripts set (see `js_state_keys`).
    js_state_keys: Vec<String>,
    /// The name-like quoted strings of its JavaScript scripts: keys a state
    /// bag written by a name may take (an event's argument).
    js_names: HashSet<String>,
    /// What its TypeScript sources register (a resource with a `tsconfig.json`
    /// or `package.json`, built into the JavaScript the manifest loads).
    ts: ts::TsIndex,
    /// Its `ui_page`'s TypeScript project: what the page handles and calls.
    nui: Option<nui::NuiIndex>,
}

/// The NUI page project of a resource's manifest, read by the page libraries
/// the plugins describe.
fn nui_of(
    root: &Path,
    manifest: &Manifest,
    pages: &[crate::plugin::NuiPage],
    configs: &[nui::PageConfig],
) -> Option<nui::NuiIndex> {
    if pages.is_empty() {
        return None;
    }
    let page = manifest.entries.iter().find(|e| e.kind == crate::manifest::EntryKind::UiPage)?;
    nui::page_root(root, &page.value)
        .or_else(|| nui::built_page_root(root, &page.value, configs))
        .map(|r| nui::index(&r, pages))
}

/// `exports('name', ...)` in a JavaScript file: the literal names, and whether
/// some name is computed.
fn js_exports(text: &str) -> (Vec<String>, bool) {
    let (mut names, mut dynamic) = (Vec::new(), text.contains("__cfx_export_"));
    let b = text.as_bytes();
    // `t=exports` / `(exports)` / `t=globalThis.exports`: the function under another name (minified
    // bundles), so the names it registers are not literal `exports(` calls.
    let (mut at, mut line_start) = (0, 0);
    while let Some(i) = text[at..].find("exports") {
        let s = at + i;
        if let Some(n) = text[at..s].rfind('\n') {
            line_start = at + n + 1;
        }
        at = s + "exports".len();
        // `globalThis.exports` is the same function; `module.exports` is not.
        let global = text[..s].ends_with("global.") || text[..s].ends_with("globalThis.");
        let word_before = !global
            && s > 0
            && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b'$' || b[s - 1] == b'.');
        let next = text[at..].trim_start_matches([' ', '\t']).chars().next();
        let word_after = text[at..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        let line = text[line_start..s].trim_start();
        let comment = line.starts_with("//")
            || line.starts_with("* ")
            || line.strip_prefix("/*").is_some_and(|rest| !rest.contains("*/"));
        let taken = !comment && matches!(next, Some(',' | ')' | ';' | '}' | ']' | '\r' | '\n') | None);
        if !word_before && !word_after && taken {
            dynamic = true;
        }
    }
    let mut at = 0;
    while let Some(i) = text[at..].find("exports(") {
        let s = at + i;
        at = s + "exports(".len();
        // `exports(` itself, `global.exports(`, `globalThis.exports(`; not `module.exports(`.
        let before = &text[..s];
        let prefixed = before.ends_with("global.") || before.ends_with("globalThis.");
        if !prefixed
            && s > 0
            && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b'.' || b[s - 1] == b'$')
        {
            continue;
        }
        let rest = text[at..].trim_start();
        match rest.chars().next() {
            Some(q @ ('\'' | '"')) => match rest[1..].find(q) {
                Some(end) => names.push(rest[1..1 + end].to_string()),
                None => dynamic = true,
            },
            _ => dynamic = true,
        }
    }
    (names, dynamic)
}

/// A regular file's bytes, `None` above `max` (checked on the open handle and
/// while reading, so a file growing in between cannot pass).
fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() > max {
        return None;
    }
    let mut bytes = Vec::with_capacity(m.len() as usize);
    f.take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

/// The words of a doc comment line that may name a type (`Opts`, `Nui.Faq`).
fn doc_words(line: &str, out: &mut Vec<String>) {
    let mut word = String::new();
    for ch in line.chars().chain(std::iter::once(' ')) {
        if ch.is_alphanumeric() || ch == '_' || (ch == '.' && !word.is_empty()) {
            word.push(ch);
        } else if !word.is_empty() {
            let w = std::mem::take(&mut word);
            let w = w.trim_end_matches('.');
            if w.starts_with(|c: char| c.is_alphabetic() || c == '_') {
                out.push(w.to_string());
            }
        }
    }
}

/// The names a doc type mentions.
pub(super) fn type_names(t: &crate::luacats::DocType, out: &mut Vec<String>) {
    use crate::luacats::DocType as D;
    match t {
        D::Name(n) => out.push(n.clone()),
        D::Generic(n, args) => {
            out.push(n.clone());
            args.iter().for_each(|a| type_names(a, out));
        }
        D::Array(i) | D::Optional(i) => type_names(i, out),
        D::Union(ts) | D::Tuple(ts) => ts.iter().for_each(|a| type_names(a, out)),
        D::Fun(f) => {
            f.params.iter().filter_map(|p| p.ty.as_ref()).for_each(|a| type_names(a, out));
            f.rets.iter().for_each(|r| type_names(&r.ty, out));
        }
        D::Table(fields) => fields.iter().for_each(|f| type_names(&f.ty, out)),
        D::Str(..) | D::Int(_) | D::Bool(_) | D::Code(_) | D::Dots => {}
    }
}

/// State bag keys a JavaScript script sets (`Player(src).state.set('k', v,
/// true)`, `state.k = v`, `GlobalState['k'] = v`); for one that is no literal,
/// `open_state_key` of the bag's family when the receiver is a bag
/// (`GlobalState`, `LocalPlayer.state`, `Player(x).state`, `Entity(x).state`).
fn js_state_keys(text: &str) -> Vec<String> {
    // A key is short: every look ahead stays within 256 bytes.
    fn near(s: &str) -> &str {
        &s[..s.floor_char_boundary(256)]
    }
    let quoted = |s: &str| {
        let q = s.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
        let body = &s[1..1 + near(&s[1..]).find(q)?];
        (!body.contains("${")).then(|| body.to_string())
    };
    let assigned = |s: &str| s.trim_start().strip_prefix('=').is_some_and(|r| !r.starts_with('='));
    let (lower, b) = (text.to_ascii_lowercase(), text.as_bytes());
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("state") {
        let (start, end) = (at + i, at + i + "state".len());
        at = end;
        // The receiver's family: `GlobalState`, `LocalPlayer.state`, or
        // `Player(...)` / `Entity(...)` before `.state`.
        let before = &text[..start];
        let family = if before.ends_with("Global") {
            Some("global")
        } else if before.ends_with("LocalPlayer.") {
            Some("player")
        } else if let Some(call) = before.strip_suffix(").") {
            // The `(` matching the call's `)`, within 256 bytes so a minified
            // file full of `).state` stays linear.
            let from = call.len().saturating_sub(256);
            let mut depth = 1;
            let open = call.as_bytes()[from..].iter().rposition(|&c| {
                depth += match c {
                    b')' => 1,
                    b'(' => -1,
                    _ => 0,
                };
                depth == 0
            });
            let callee = open.map_or("", |i| call[..from + i].trim_end());
            if callee.ends_with("Player") && !callee.ends_with("LocalPlayer") {
                Some("player")
            } else if callee.ends_with("Entity") {
                Some("entity")
            } else {
                None
            }
        } else {
            None
        };
        if b.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')) {
            continue;
        }
        let rest = &text[end..];
        let key = if let Some(r) = rest.strip_prefix(".set(") {
            quoted(r.trim_start())
        } else if let Some(r) = rest.strip_prefix('.') {
            let name: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$')).collect();
            if name.is_empty() || !assigned(&r[name.len()..]) {
                continue;
            }
            Some(name)
        } else if let Some(r) = rest.strip_prefix('[') {
            // The `]` matching this `[` (`state[KEYS[i]]`).
            let mut depth = 1;
            let Some(close) = near(r).bytes().position(|c| {
                depth += match c {
                    b'[' => 1,
                    b']' => -1,
                    _ => 0,
                };
                depth == 0
            }) else {
                continue;
            };
            if !assigned(&r[close + 1..]) {
                continue;
            }
            quoted(r[..close].trim())
        } else {
            continue;
        };
        out.extend(key.or_else(|| family.map(crate::api::open_state_key)));
    }
    out
}

/// The name-like quoted strings of a JavaScript script (`'engineOn'`), four
/// to 64 characters: what a state bag key written by a name may be.
fn js_names(text: &str, out: &mut HashSet<String>) {
    for (i, q) in text.char_indices().filter(|(_, c)| matches!(c, '\'' | '"')) {
        let body = &text[i + 1..];
        let len = body.bytes().take(65).take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
        if (4..=64).contains(&len) && body[len..].starts_with(q) && !out.contains(&body[..len]) {
            out.insert(body[..len].to_string());
        }
    }
}

/// The exports of a resource's non-Lua scripts, whether some cannot be read,
/// the state bag keys they set (see `js_state_keys`) and their name-like
/// strings (see `js_names`).
fn foreign_scripts(root: &Path, manifest: &Manifest) -> Foreign {
    let mut out = Vec::new();
    let mut keys = Vec::new();
    let mut names_held = HashSet::default();
    let mut foreign = false;
    for (list, side) in [
        (&manifest.client, FileSide::Client),
        (&manifest.server, FileSide::Server),
        (&manifest.shared, FileSide::Shared),
    ] {
        // A Lua script the manifest names but the folder lacks: its exports are
        // unknown.
        for entry in
            list.iter().filter(|e| !e.starts_with('@') && !e.contains('*') && e.to_ascii_lowercase().ends_with(".lua"))
        {
            let inside = !entry.contains('\\')
                && Path::new(entry.as_str())
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
            if !inside || !root.join(entry).is_file() {
                foreign = true;
            }
        }
        for entry in list.iter().filter(|e| !e.starts_with('@') && !e.to_ascii_lowercase().ends_with(".lua")) {
            // Only plain relative paths inside the resource: a manifest from an
            // opened folder must not make the server read `C:\...` or `\\host\share`.
            let inside = !entry.contains('\\')
                && Path::new(entry.as_str())
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
            if !entry.to_ascii_lowercase().ends_with(".js") || entry.contains('*') || !inside {
                foreign = true;
                continue;
            }
            match read_capped(&root.join(entry), 32 << 20) {
                Some(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let (names, dynamic) = js_exports(&text);
                    foreign |= dynamic;
                    out.extend(names.into_iter().map(|n| (n, side)));
                    keys.extend(js_state_keys(&text));
                    js_names(&text, &mut names_held);
                }
                None => foreign = true,
            }
        }
    }
    keys.sort_unstable();
    keys.dedup();
    Foreign { exports: out, foreign, state_keys: keys, names: names_held }
}

/// What `foreign_scripts` reads.
struct Foreign {
    exports: Vec<(String, FileSide)>,
    foreign: bool,
    state_keys: Vec<String>,
    names: HashSet<String>,
}

/// A file, its text and the summary of that text (`Workspace::file_overlay`).
type Overlay = (PathBuf, std::sync::Arc<str>, std::sync::Arc<FileApi>);

/// Says whether the editor sent something. Only asked, never changed by a
/// check: a panic in one leaves it whole.
type Asked = std::sync::Arc<std::panic::AssertUnwindSafe<Box<dyn Fn() -> bool + Send + Sync>>>;

/// What says a long check should stop (the editor sent something), asked only
/// while `Workspace::cancellable` runs one.
#[derive(Default, Clone)]
pub struct Cancel {
    asked: Option<Asked>,
    on: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancel")
    }
}

#[derive(Debug, Default)]
pub struct Workspace {
    folders: Vec<PathBuf>,
    /// The page projects' build configs (`vite.config.ts`) the scan found: a
    /// page kept outside its resource names the resource's `ui_page` folder
    /// as its build output (read once).
    page_configs: Vec<nui::PageConfig>,
    /// LuaLS's `Lua.workspace.library`: read for definitions only.
    library: Vec<PathBuf>,
    resources: Vec<Resource>,
    /// Resource by folder key and by lower-case name.
    by_root: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
    files: HashMap<String, FileEntry>,
    /// Names some file documents as `---@deprecated`, with the number of files.
    deprecated: HashMap<String, usize>,
    /// `__cfx_export_...` literals, with the number of files.
    export_events: HashMap<String, usize>,
    /// Resource names found in more than one folder: which copy runs is unknown.
    duplicate_names: HashSet<String>,
    /// Event names, with the number of files that send them to the server, fire
    /// them with `TriggerEvent`, or name them in another string literal.
    server_bound: HashMap<String, usize>,
    fired_locally: HashMap<String, usize>,
    event_strings: HashMap<String, usize>,
    /// Class name to the files that declare it or bind a value to it.
    classes: HashMap<String, Vec<String>>,
    /// `---@alias` / `---@enum` name to the files that declare it.
    alias_files: HashMap<String, Vec<String>>,
    /// Global name to the files that define it or a field of it, or bind a
    /// class to it: the only files a lookup of the global reads.
    pub(crate) global_owners: HashMap<String, HashSet<String>>,
    /// Event name to the files that pass it a handler function.
    event_handler_files: HashMap<String, Vec<String>>,
    /// The files with `---@event`, `---@state` or `---@export` tags.
    declaring: Vec<String>,
    /// State bag keys set or watched, with the files doing it.
    state_key_files: HashMap<String, Vec<String>>,
    /// Name-like string literals (`'isDead'`), with the number of files
    /// holding each: the keys a state bag written by a name may get.
    name_strings: HashMap<String, usize>,
    /// `table.column` created or added by a Lua file's SQL string, with the files.
    sql_column_files: HashMap<String, Vec<String>>,
    /// `---@alias` / `---@enum` names, with the number of files.
    doc_names: HashMap<String, usize>,
    /// Event names TypeScript sources handle or send: the event rules that
    /// count handlers or senders stay silent on them.
    ts_events: HashSet<String>,
    /// Model and animation files in each resource's `stream/` folder, by
    /// lower-case name without the extension (names only: no file is opened).
    stream: HashMap<String, Vec<StreamFile>>,
    /// Item lists in JSON and items SQL files insert, by file key.
    item_files: HashMap<String, items::ItemFile>,
    /// The tables `.sql` files create, by file key: the resource and the tables.
    sql_tables: HashMap<String, (usize, Vec<crate::sql_schema::Table>)>,
    /// Built on first use; reset when an item list changes.
    item_index: std::sync::OnceLock<Option<std::sync::Arc<items::ItemIndex>>>,
    /// Weapon names of the resources' weapon data files, read on first use;
    /// reset when a manifest or a `.meta` file changes.
    weapon_names: std::sync::OnceLock<std::sync::Arc<HashSet<String>>>,
    /// `fivem/load-order` results per (resource, server side), built on first use;
    /// reset when a file or a manifest changes.
    load_order: std::sync::Mutex<HashMap<(usize, bool), std::sync::Arc<load_order::Results>>>,
    /// Each file's place in its resource's load order per (resource, server
    /// side), built on first use; reset when a manifest changes or a file
    /// comes or goes.
    load_positions: std::sync::Mutex<HashMap<(usize, bool), std::sync::Arc<load_order::Positions>>>,
    /// The last file summary a request on the editor's text worked out
    /// (`file_overlay`), with the file and the text it is of.
    overlay: std::sync::Mutex<Option<Overlay>>,
    /// The plugins in force (`crate::plugin`).
    plugins: std::sync::Arc<crate::plugin::Plugins>,
    /// When a check run by `cancellable` stops early.
    cancel: Cancel,
}

/// A `.ydr`, `.yft` or `.ycd` file a resource streams.
#[derive(Debug, Clone)]
struct StreamFile {
    resource: usize,
    ty: AssetType,
    /// Relative to the resource folder, `/` separators.
    rel: Box<str>,
}

type StreamHits = Vec<(String, AssetType, String)>;

/// A resource's stream folders: `stream/`, and `stream_enhanced/` with the
/// same files converted for GTA V Enhanced.
pub const STREAM_DIRS: [&str; 2] = ["stream", "stream_enhanced"];

/// The files of one name to show: a `stream_enhanced/` file is left out when
/// its resource has a `stream/` file of that name and type (its Legacy copy).
fn stream_shown(files: &[StreamFile]) -> impl Iterator<Item = &StreamFile> {
    let enhanced = |f: &StreamFile| !f.rel.starts_with("stream/");
    files.iter().filter(move |f| {
        !enhanced(f) || !files.iter().any(|g| !enhanced(g) && g.resource == f.resource && g.ty == f.ty)
    })
}

/// The model and animation files under `dir`, as (lower-case stem, type, path
/// relative to the resource). `_hi` copies of `.yft` are the high detail LOD of
/// another model, not a model name.
fn stream_walk(dir: &Path, rel: &str, out: &mut StreamHits) {
    for e in dir_entries(dir) {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(t) = e.file_type() else { continue };
        let r = format!("{rel}/{name}");
        if t.is_dir() {
            stream_walk(&e.path(), &r, out);
        } else if let Some(ty @ (AssetType::Ydr | AssetType::Yft | AssetType::Ycd)) =
            AssetType::from_path(Path::new(name.as_ref()))
        {
            let stem = name.rsplit_once('.').map_or(name.as_ref(), |(s, _)| s).to_ascii_lowercase();
            if !(ty == AssetType::Yft && stem.ends_with("_hi")) {
                out.push((stem, ty, r));
            }
        }
    }
}

/// What lint needs to know about one file.
#[derive(Debug, Clone)]
pub struct FileInfo {
    pub side: FileSide,
    pub game: Game,
    /// The GTA V builds the manifest's `game` list names.
    pub gta_builds: Option<crate::manifest::GtaBuilds>,
    /// The manifest names GTA V and RedM.
    pub both_games: bool,
    /// How its native calls reach Lua (`Workspace::bridge`).
    pub bridge: crate::manifest::NativeBridge,
    pub resource: Option<String>,
    pub globals_unknown: bool,
    pub manifest: bool,
    /// The resource's manifest loads the file (always true outside resources).
    pub loaded: bool,
}

/// A TypeScript source by its name (`.ts`, `.tsx`, `.mts`, `.cts`).
fn is_ts(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".ts") || n.ends_with(".tsx") || n.ends_with(".mts") || n.ends_with(".cts")
}

/// A TypeScript source, or another source a NUI page may hold.
fn is_ts_or_page(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    is_ts(&n) || [".js", ".jsx", ".vue", ".svelte"].iter().any(|e| n.ends_with(e))
}

/// A folder no scan enters: packages, streamed assets, and dot folders (`.git`,
/// `.vscode`, `.claude`: tools, not resources; LuaLS reads them unless the
/// root's `.gitignore` names them).
pub fn skipped_dir(name: &str) -> bool {
    matches!(name, "node_modules" | "stream" | "stream_enhanced") || name.starts_with('.')
}

/// The entries of a folder in the order NTFS lists them (each character folded
/// to its one upper-case character), on every file system: the order of
/// resources and files, and which of two of one name is kept, do not depend
/// on the disk.
fn dir_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    entries.sort_by_cached_key(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let folded: String = name
            .chars()
            .map(|c| {
                let mut up = c.to_uppercase();
                match (up.next(), up.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            })
            .collect();
        (folded, name)
    });
    entries
}

fn walk(
    dir: &Path,
    manifests: &mut Vec<PathBuf>,
    lua: &mut Vec<PathBuf>,
    sql: &mut Vec<PathBuf>,
    pages: &mut Vec<PathBuf>,
) {
    let found = walk_in(dir);
    manifests.extend(found.manifests);
    lua.extend(found.lua);
    sql.extend(found.sql);
    pages.extend(found.pages);
}

/// What [`walk`] finds, in the order of the folders' entries.
#[derive(Default)]
struct Found {
    manifests: Vec<PathBuf>,
    lua: Vec<PathBuf>,
    sql: Vec<PathBuf>,
    pages: Vec<PathBuf>,
}

impl Found {
    fn append(&mut self, other: Found) {
        self.manifests.extend(other.manifests);
        self.lua.extend(other.lua);
        self.sql.extend(other.sql);
        self.pages.extend(other.pages);
    }
}

/// [`walk`]. The entries are read in parallel.
fn walk_in(dir: &Path) -> Found {
    let entries = dir_entries(dir);
    let parts: Vec<Found> = entries
        .par_iter()
        .map(|entry| {
            let mut found = Found::default();
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if !skipped_dir(&name) {
                    found = walk_in(&path);
                }
            } else if name.eq_ignore_ascii_case("fxmanifest.lua") || name.eq_ignore_ascii_case("__resource.lua") {
                found.manifests.push(path.clone());
                found.lua.push(path);
            } else if name.to_ascii_lowercase().ends_with(".lua") {
                found.lua.push(path);
            } else if name.to_ascii_lowercase().ends_with(".sql") {
                // Items ESX resources insert.
                found.sql.push(path);
            } else if nui::is_page_config(&name) {
                // A page project that may build into a resource's `ui_page`.
                found.pages.push(path);
            }
            found
        })
        .collect();
    let mut all = Found::default();
    for part in parts {
        all.append(part);
    }
    all
}

/// What a folder holds on disk: each manifest, Lua, TypeScript and SQL file and
/// item list (`items.json`, `weapons.json`) with its size and modification time. Two equal stamps mean nothing a scan reads has
/// changed (JavaScript files aside).
pub type Stamp = Vec<(PathBuf, u64, Option<std::time::SystemTime>)>;

/// The stamp of the folders, sorted by path.
pub fn stamp(folders: &[PathBuf]) -> Stamp {
    // The same files `walk` finds; sizes and times from the directory listing
    // (no file is opened).
    fn go(dir: &Path, out: &mut Stamp) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(t) = entry.file_type() else { continue };
            if t.is_dir() {
                if !skipped_dir(&name) {
                    go(&entry.path(), out);
                }
            } else if name.to_ascii_lowercase().ends_with(".lua")
                || is_ts(&name)
                || name.to_ascii_lowercase().ends_with(".sql")
                || matches!(name.as_ref(), "items.json" | "weapons.json")
            {
                let m = entry.metadata().ok();
                let (len, time) = m.map_or((0, None), |m| (m.len(), m.modified().ok()));
                out.push((entry.path(), len, time));
            }
        }
    }
    let mut out = Vec::new();
    for f in folders {
        go(f, &mut out);
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

struct Summary {
    globals: HashSet<String>,
    uses: HashSet<String>,
    escrow: bool,
    api: FileApi,
    /// Loads Lua code at run time (`load`, `require`, `lib.load`, `lib.require`):
    /// files its manifest does not list may still run.
    loader: bool,
    runs_from: Option<Vec<String>>,
    facts: crate::plugin::PluginFacts,
    items: items::Facts,
    load: load_order::Facts,
    meta: bool,
}

/// The resources `LoadResourceFile('res', ...)` calls name, lowercased; empty when
/// one names it otherwise (`GetCurrentResourceName()`, a variable) or none is made,
/// so the code `load` runs may be the file's own resource's.
fn load_sources(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices("LoadResourceFile(") {
        let rest = text[at + "LoadResourceFile(".len()..].trim_start();
        let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else { return Vec::new() };
        let Some(end) = rest[1..].find(q) else { return Vec::new() };
        out.push(rest[1..1 + end].to_lowercase());
    }
    out
}

fn summarize(text: &str) -> Summary {
    if is_escrow(text) {
        return Summary {
            globals: HashSet::default(),
            uses: HashSet::default(),
            escrow: true,
            loader: false,
            runs_from: None,
            api: FileApi::default(),
            facts: crate::plugin::PluginFacts::default(),
            items: items::Facts::default(),
            load: load_order::Facts::default(),
            meta: false,
        };
    }
    let parse = crate::parse(text);
    let names = crate::names(&parse, text);
    let uses = global_uses(text, &names);
    // `load` / `require`, or a plugin's loader (`Plugin::loads_code`).
    let module_loader = uses.contains("require") || crate::plugins::ALL.iter().any(|p| p.loads_code(text));
    let loader = module_loader || uses.contains("load");
    let runs_from = if module_loader {
        Some(Vec::new())
    } else if uses.contains("load") {
        Some(load_sources(text))
    } else {
        None
    };
    let api = crate::api::file_api(&parse, text, &names);
    let facts = crate::plugin::PluginFacts::read(text, &parse.syntax());
    let items = items::Facts::read(text, &parse.syntax());
    let load = load_order::Facts::read(&parse.syntax(), text, &names);
    Summary {
        globals: global_writes(&parse, text, &names).into_iter().collect(),
        uses,
        escrow: false,
        loader,
        runs_from,
        api,
        facts,
        items,
        load,
        meta: crate::lint::is_meta(text),
    }
}

const MANIFEST_RULES: &[&str] = &[
    "unused-local",
    "unused-vararg",
    "unused-label",
    "redefined-local",
    "trailing-space",
    "empty-block",
    "code-after-break",
    "unbalanced-assignments",
    "redundant-value",
    "duplicate-index",
    "newline-call",
];

/// The files under a resource folder, relative with `/`, in their real case.
pub(crate) fn resource_files(root: &Path) -> Vec<String> {
    const MAX: usize = 50_000;
    fn go(dir: &Path, rel: &str, out: &mut Vec<String>) {
        for entry in dir_entries(dir) {
            if out.len() >= MAX {
                return;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if !matches!(name.as_str(), "node_modules" | ".git") {
                    go(&entry.path(), &r, out);
                }
            } else {
                out.push(r);
            }
        }
    }
    let mut out = Vec::new();
    go(root, "", &mut out);
    out
}

impl Workspace {
    /// A manifest's entries checked against the disk: missing scripts, a
    /// different letter case, globs matching nothing, `@res/file` imports of a
    /// workspace resource that has no such file.
    fn manifest_lints(&self, path: &Path, parse: &Parse, text: &str, config: &LintConfig) -> Vec<crate::lint::Lint> {
        use crate::manifest::EntryKind;
        let m = Manifest::parse(parse, text);
        let Some(root) = path.parent().map(Path::to_path_buf) else { return Vec::new() };
        let root = root.as_path();
        let mut out = Vec::new();
        let mut push = |code: &'static str, range: crate::TextRange, message: String| {
            if let Some(l) = crate::lint::make(code, range, message, None, config) {
                out.push(l);
            }
        };
        let mut files: Option<Vec<String>> = None;
        let mut imported: HashMap<String, Option<Vec<String>>> = HashMap::default();
        for e in &m.entries {
            let v = e.value.trim().trim_start_matches("./");
            if v.is_empty() || v.ends_with('/') || v.contains("://") || v.contains('\\') {
                continue;
            }
            // `@res/path`: another resource's file.
            if let Some(rest) = v.strip_prefix('@') {
                let Some((res, file)) = rest.split_once('/') else { continue };
                if e.kind == EntryKind::Files || file.contains('*') || file.contains('?') {
                    continue;
                }
                let list = imported.entry(res.to_ascii_lowercase()).or_insert_with(|| {
                    let id = self.by_name.get(&res.to_ascii_lowercase())?;
                    Some(resource_files(&self.resources[*id].root))
                });
                let Some(list) = list else { continue };
                if !list.iter().any(|f| f.eq_ignore_ascii_case(file)) {
                    push("fivem/manifest-missing-import", e.range, format!("`{res}` has no file `{file}`."));
                }
                continue;
            }
            // `resource_files` does not list `node_modules`: such entries are
            // checked on the disk itself, globs into it not at all.
            if v.split('/').any(|part| part == "node_modules") {
                let plain = Path::new(v).components().all(|c| matches!(c, std::path::Component::Normal(_)));
                if plain && !v.contains('*') && !v.contains('?') && !root.join(v).exists() {
                    push("fivem/manifest-missing-file", e.range, format!("`{v}` does not exist in the resource."));
                }
                continue;
            }
            let files = files.get_or_insert_with(|| resource_files(root));
            if v.contains('*') || v.contains('?') {
                if !files.iter().any(|f| crate::manifest::glob(v, f)) {
                    push("fivem/manifest-no-match", e.range, format!("`{v}` matches no file of the resource."));
                }
                continue;
            }
            if files.iter().any(|f| f == v) {
                continue;
            }
            if let Some(real) = files.iter().find(|f| f.eq_ignore_ascii_case(v)) {
                push(
                    "fivem/manifest-path-case",
                    e.range,
                    format!(
                        "The file is `{real}`: Windows finds it, a Linux server (case-sensitive file names) does not."
                    ),
                );
                continue;
            }
            match e.kind {
                EntryKind::Files => {
                    push("fivem/manifest-no-match", e.range, format!("`{v}` matches no file of the resource."))
                }
                _ => push("fivem/manifest-missing-file", e.range, format!("`{v}` does not exist in the resource.")),
            }
        }
        out
    }
}

pub fn is_manifest(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("fxmanifest.lua") || n.eq_ignore_ascii_case("__resource.lua"))
}

/// Lints a file in the workspace.
pub fn lint_file(
    ws: &Workspace,
    path: &Path,
    parse: &Parse,
    text: &str,
    names: &Names,
    config: &LintConfig,
) -> Vec<crate::lint::Lint> {
    let all = lint_file_as(ws, path, parse, text, names, config, None);
    // A shared file's `if IsDuplicityVersion()` branches run on one side: each
    // is checked as a file of that side would be (its classes, globals and
    // the functions other files write there).
    let regions = match ws.info(path).side {
        FileSide::Shared | FileSide::Unknown => crate::branch::side_regions(text, &parse.syntax()),
        _ => Vec::new(),
    };
    if regions.is_empty() {
        return all;
    }
    let mut out: Vec<crate::lint::Lint> =
        all.into_iter().filter(|l| crate::branch::side_at(&regions, l.range.start()).is_none()).collect();
    for side in [FileSide::Client, FileSide::Server] {
        if regions.iter().any(|&(_, s)| s == side) {
            let lints = lint_file_as(ws, path, parse, text, names, config, Some(side));
            out.extend(lints.into_iter().filter(|l| crate::branch::side_at(&regions, l.range.start()) == Some(side)));
        }
    }
    out.sort_by_key(|d| (d.range.start(), d.range.end()));
    let mut told = false;
    out.retain(|l| l.code != "flow-budget" || !std::mem::replace(&mut told, true));
    out
}

/// `lint_file`, with the file read as one of `side` when given.
fn lint_file_as(
    ws: &Workspace,
    path: &Path,
    parse: &Parse,
    text: &str,
    names: &Names,
    config: &LintConfig,
    side: Option<FileSide>,
) -> Vec<crate::lint::Lint> {
    let config = &*config.for_file();
    let info = ws.info(path);
    let defined = |n: &str| ws.defined_elsewhere(path, n);
    let used = |n: &str| ws.used_elsewhere(path, n);
    let unloaded = |n: &str| ws.unloaded_definer(path, n);
    let sql_column = |t: &str, c: &str| ws.sql_column(path, t, c);
    let methods = std::cell::RefCell::new(HashMap::default());
    let class_method =
        |c: &str, m: &str, call: bool| ws.class_method_cached(&methods, path, side, c, m, call, config.strict);
    let fields = std::cell::RefCell::new(HashMap::default());
    let class_field = |c: &str, f: &str| ws.class_field_cached(&fields, path, side, c, f);
    let mut aliases = ws.visible_aliases(path);
    // The file's current summary (the index may hold an older copy).
    let overlay = crate::api::file_api(parse, text, names);
    let calls =
        if info.manifest { Vec::new() } else { ws.ext_calls(path, side, &overlay, text, names, parse, config.strict) };
    // The globals the file uses that the Lua library and natives do not define.
    let mut file_globals: Vec<String> = Vec::new();
    for r in names.refs.iter().filter(|r| r.target == crate::names::Target::Global) {
        let g = &text[r.range];
        if !file_globals.iter().any(|u| u == g) && crate::library::library().get(g).is_empty() {
            file_globals.push(g.to_string());
        }
    }
    // A global only a type names (`typeof Config`): its type from other files.
    for g in if text.contains("typeof") { crate::types::typeof_heads(&parse.syntax()) } else { Vec::new() } {
        if !file_globals.contains(&g) && !names.decls.iter().any(|d| d.name == g) {
            file_globals.push(g);
        }
    }
    if ws.cancelled() {
        return Vec::new();
    }
    let mut globals = if info.manifest { Vec::new() } else { ws.ext_globals(path, side, &overlay, &file_globals) };
    // A file of the resource that cannot be read (escrow) may write any of them.
    let globals_only_here = if info.manifest || info.globals_unknown {
        Vec::new()
    } else {
        ws.globals_only_here(path, side, &overlay, &file_globals)
    };
    let mut declared_fields = Vec::new();
    if !info.manifest {
        let reads = crate::types::global_field_reads(parse, text, names, &file_globals, &globals);
        let (fields, declared) = ws.ext_global_fields(path, side, &overlay, &reads);
        globals.extend(fields);
        declared_fields = declared;
    }
    let declared = ws.declared(path, &overlay);
    // The classes the declarations name (`---@event x fun(item: Item)`),
    // which a file sending or handling the event need not name.
    let mut named = globals.clone();
    named
        .extend(declared.events.iter().map(|(n, f, _)| (n.clone(), crate::luacats::DocType::Fun(Box::new(f.clone())))));
    named.extend(declared.states.iter().map(|(_, n, t)| (n.clone(), t.clone())));
    named.extend(
        declared.exports.iter().map(|(_, n, f)| (n.clone(), crate::luacats::DocType::Fun(Box::new(f.clone())))),
    );
    let classes = ws.visible_classes(path, side, text, &aliases, &calls, &named);
    let far = ws.far_aliases(&aliases, &calls, &named, &classes);
    aliases.extend(far);
    if ws.cancelled() {
        return Vec::new();
    }
    let ctx = Context {
        side: side.unwrap_or(info.side),
        game: info.game,
        gta_builds: info.gta_builds,
        both_games: info.both_games,
        bridge: info.bridge,
        resource: info.resource.as_deref(),
        active: ws.active_plugins_for(path, &info),
        plugins: ws.plugins(),
        defined_elsewhere: &defined,
        used_elsewhere: &used,
        unloaded_definer: &unloaded,
        sql_column: &sql_column,
        class_method: &class_method,
        class_field: &class_field,
        globals_unknown: info.globals_unknown,
        aliases: &aliases,
        classes: &classes,
        calls: &calls,
        globals: &globals,
        declared_fields: &declared_fields,
        globals_only_here: &globals_only_here,
        declared: &declared,
        config,
    };
    let mut lints = crate::lint::lint(parse, text, names, &ctx);
    if info.manifest {
        // A manifest's calls are metadata directives in an environment of their own:
        // only the rules about the Lua itself apply, and the manifest's own.
        let mut lints: Vec<_> = lints.into_iter().filter(|l| MANIFEST_RULES.contains(&l.code)).collect();
        let extra = ws.manifest_lints(path, parse, text, config);
        if !extra.is_empty() {
            lints.extend(crate::lint::suppress(parse, text, extra));
            lints.sort_by_key(|d| (d.range.start(), d.range.end()));
        }
        return lints;
    }
    if ws.cancelled() {
        return Vec::new();
    }
    let mut extra = ws.api_lints(path, parse, text, names, &overlay, config, &calls, &globals, &declared_fields, side);
    if ws.cancelled() {
        return Vec::new();
    }
    extra.extend(
        ws.load_order_lints(path)
            .into_iter()
            .filter_map(|(range, message)| crate::lint::make("fivem/load-order", range, message, None, config)),
    );
    if !extra.is_empty() {
        lints.extend(crate::lint::suppress(parse, text, extra));
        lints.sort_by_key(|d| (d.range.start(), d.range.end()));
    }
    // One `flow-budget` notice a file: the first place.
    let mut told = false;
    lints.retain(|l| l.code != "flow-budget" || !std::mem::replace(&mut told, true));
    crate::lint::expect_errors(text, parse, lints, config)
}

/// Adds a second declaration of a class (`---@class C` in another file) to
/// the first.
fn merge_class(have: &mut crate::api::ClassDef, c: &crate::api::ClassDef) {
    have.fields.extend(c.fields.iter().cloned());
    have.parents.extend(c.parents.iter().cloned());
    have.parent_types.extend(c.parent_types.iter().cloned());
    have.operators.extend(c.operators.iter().cloned());
    have.indexes.extend(c.indexes.iter().cloned());
    have.exact |= c.exact;
    have.partial |= c.partial;
}

mod files;
mod lookup;
#[cfg(test)]
mod tests;
