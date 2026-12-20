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
use crate::library::Game;
use crate::lint::{Context, LintConfig};
use crate::manifest::{FileSide, Manifest};
use crate::names::{Access, Names, Target};
use crate::{Parse, TextRange, is_escrow};
use cfx_lua_assets::AssetType;
use cfx_lua_syntax::SyntaxKind::*;
use rayon::prelude::*;
use crate::fx::{HashMap, HashSet};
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
                crate::lint::field_name(n).is_some_and(|f| f.text() == "_G") && n.first_child().is_some_and(|o| is_env(text, names, &o))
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
    /// A `.tlua` module's exports.
    module: Vec<crate::tlua_modules::ModuleExport>,
    /// The text of a module that imports others: its exports are typed again
    /// with its imports' types when an importer reads them
    /// (`Workspace::module_of`).
    module_src: Option<std::sync::Arc<str>>,
    /// That module's import paths, as written.
    module_deps: Vec<String>,
    /// A `---@meta` file: definitions only, never run.
    meta: bool,
}

/// What other modules are typed against of a file: what it defines.
#[derive(Debug, Default)]
struct Defines {
    globals: HashSet<String>,
    escrow: bool,
    api: FileApi,
    module: Vec<crate::tlua_modules::ModuleExport>,
}

impl Defines {
    fn of(e: &FileEntry) -> Defines {
        Defines { globals: e.globals.clone(), escrow: e.escrow, api: e.api.clone(), module: e.module.clone() }
    }

    fn same(&self, s: &Summary) -> bool {
        self.globals == s.globals && self.escrow == s.escrow && self.api.same_shape(&s.api) && self.module == s.module
    }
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
fn nui_of(root: &Path, manifest: &Manifest, pages: &[crate::plugin::NuiPage], configs: &[nui::PageConfig]) -> Option<nui::NuiIndex> {
    if pages.is_empty() {
        return None;
    }
    let page = manifest.entries.iter().find(|e| e.kind == crate::manifest::EntryKind::UiPage)?;
    nui::page_root(root, &page.value).or_else(|| nui::built_page_root(root, &page.value, configs)).map(|r| nui::index(&r, pages))
}

/// `exports('name', ...)` in a JavaScript file: the literal names, and whether
/// some name is computed.
fn js_exports(text: &str) -> (Vec<String>, bool) {
    let (mut names, mut dynamic) = (Vec::new(), text.contains("__cfx_export_"));
    let b = text.as_bytes();
    // `t=exports` / `(exports)`: the function under another name (minified
    // bundles), so the names it registers are not literal `exports(` calls.
    let mut at = 0;
    while let Some(i) = text[at..].find("exports") {
        let s = at + i;
        at = s + "exports".len();
        let word_before = s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b'$' || b[s - 1] == b'.');
        let next = text[at..].trim_start().chars().next();
        let word_after = text[at..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        if !word_before && !word_after && matches!(next, Some(',' | ')' | ';' | '}' | ']') | None) {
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
        if !prefixed && s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_' || b[s - 1] == b'.' || b[s - 1] == b'$') {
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
    for (list, side) in [(&manifest.client, FileSide::Client), (&manifest.server, FileSide::Server), (&manifest.shared, FileSide::Shared)] {
        // A Lua script the manifest names but the folder lacks: its exports are
        // unknown. A `x.tlua` stands for the `x.lua` it builds to.
        for entry in list.iter().filter(|e| !e.starts_with('@') && !e.contains('*') && e.to_ascii_lowercase().ends_with(".lua")) {
            let inside = !entry.contains('\\')
                && Path::new(entry.as_str()).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
            if !inside || !(root.join(entry).is_file() || crate::tlua_source_in(root, &root.join(entry)).is_some() || root.join(entry).with_extension("tlua").is_file()) {
                foreign = true;
            }
        }
        for entry in list.iter().filter(|e| !e.starts_with('@') && !e.to_ascii_lowercase().ends_with(".lua")) {
            // Only plain relative paths inside the resource: a manifest from an
            // opened folder must not make the server read `C:\...` or `\\host\share`.
            let inside = !entry.contains('\\')
                && Path::new(entry.as_str()).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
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
    /// The files with `.tlua` `declare` statements.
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
    /// `module_file` per (resource folder, module key): the disk asked once
    /// until a file comes or goes.
    module_files: std::sync::Mutex<HashMap<(PathBuf, String), PathBuf>>,
    /// `tlua_source` of the `.lua` files manifests list, kept as `module_files`.
    tlua_sources: std::sync::Mutex<HashMap<PathBuf, Option<PathBuf>>>,
    /// The module edited last, while its importers' typed exports wait to be
    /// confirmed (`Suspect`).
    suspect: std::sync::Mutex<Option<Suspect>>,
    /// What the files with syntax errors defined when they last parsed: the
    /// modules typed meanwhile were typed against it.
    baselines: HashMap<String, Defines>,
    /// The exports of modules that import others, typed with those imports
    /// (`Workspace::module_of`), by file key; reset when a file changes.
    modules_typed: std::sync::Mutex<HashMap<String, std::sync::Arc<TypedModule>>>,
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
    files.iter().filter(move |f| !enhanced(f) || !files.iter().any(|g| !enhanced(g) && g.resource == f.resource && g.ty == f.ty))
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
        } else if let Some(ty @ (AssetType::Ydr | AssetType::Yft | AssetType::Ycd)) = AssetType::from_path(Path::new(name.as_ref())) {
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

fn walk(dir: &Path, manifests: &mut Vec<PathBuf>, lua: &mut Vec<PathBuf>, sql: &mut Vec<PathBuf>, pages: &mut Vec<PathBuf>) {
    let project = dir.ancestors().find(|a| dir_has_project(a));
    let found = walk_in(dir, project);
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

/// [`walk`]; `project`: the resource folder of the `.tlua` project the folder
/// is in, whose `.lua` files may be built from its `src` folder. The entries
/// are read in parallel (each `.lua` file costs a few file checks).
fn walk_in(dir: &Path, project: Option<&Path>) -> Found {
    let entries = dir_entries(dir);
    let here = entries.iter().any(|e| e.file_name().eq_ignore_ascii_case("fxmanifest.lua")) && dir_has_project(dir);
    let project = if here { Some(dir) } else { project };
    let parts: Vec<Found> = entries
        .par_iter()
        .map(|entry| {
            let mut found = Found::default();
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if !skipped_dir(&name) {
                    found = walk_in(&path, project);
                }
            } else if name.eq_ignore_ascii_case("fxmanifest.lua") || name.eq_ignore_ascii_case("__resource.lua") {
                found.manifests.push(path.clone());
                found.lua.push(path);
            } else if name.to_ascii_lowercase().ends_with(".lua") {
                let built = path.with_extension("tlua").is_file() || project.is_some_and(|r| crate::tlua_source_in(r, &path).is_some());
                if !built && crate::tlua_meta::absorbed(&path).is_none() {
                    found.lua.push(path);
                }
            } else if crate::is_tlua(&path) {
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
                || name.to_ascii_lowercase().ends_with(".tlua")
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

/// A `.lua` with a `.tlua` next to it: the build's output. The `.tlua` stands for
/// it, so its definitions are not counted twice and its diagnostics are not
/// reported (they belong to the source).
pub fn built_from_tlua(path: &Path) -> bool {
    crate::tlua_source(path).is_some()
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
    module: Vec<crate::tlua_modules::ModuleExport>,
    module_src: Option<std::sync::Arc<str>>,
    module_deps: Vec<String>,
    meta: bool,
    /// The text has syntax errors (typed half way, most often).
    broken: bool,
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

fn summarize(path: &Path, text: &str) -> Summary {
    summarize_as(path, text, crate::is_tlua(path))
}

fn summarize_as(path: &Path, text: &str, tlua: bool) -> Summary {
    // An escrowed script built from `.tlua`: what `cfx-lua-ls meta` wrote for
    // it, its `declare` lines opened (`tlua_meta::stand_in`).
    if is_escrow(text)
        && let Some(meta) = crate::tlua_meta::stand_in(path)
    {
        return summarize_as(path, &meta, true);
    }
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
            module: Vec::new(),
            module_src: None,
            module_deps: Vec::new(),
            meta: false,
            broken: false,
        };
    }
    let parse = crate::parse_dialect(text, tlua);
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
    let module = if parse.is_tlua() && text.contains("export") { module_exports(&parse, &names, text, &ImportTypes::default(), None, &[], &crate::FileCtx::plain(Game::Gta5, FileSide::Unknown)).0 } else { Vec::new() };
    // `type X = typeof v`: other files see `X` as `v` is here (`Workspace::aliases_of`).
    let typeof_aliases = parse.is_tlua() && api.aliases.iter().any(|(_, t)| mentions_typeof(t));
    let module_deps: Vec<String> = if module.is_empty() && !typeof_aliases { Vec::new() } else { crate::tlua_modules::imports(&parse, &names).into_iter().map(|i| i.path).collect() };
    // Kept for `typed_module`: the exports are typed again in the file's own
    // context (its side, game, native bridge), which the summary cannot know.
    let module_src = (!module.is_empty() || typeof_aliases).then(|| std::sync::Arc::from(text));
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
        module,
        module_src,
        module_deps,
        meta: crate::lint::is_meta(text),
        broken: !parse.errors().is_empty(),
    }
}

/// What a `.tlua` file's imports give it.
#[derive(Default)]
struct ImportTypes {
    /// The imported locals' types, by the start of each name.
    types: Vec<(cfx_lua_syntax::TextSize, crate::luacats::DocType)>,
    /// The imported locals that are a module's `---@class` table.
    classes: Vec<cfx_lua_syntax::TextSize>,
    /// Types imported by name: used in type positions only, never unused.
    type_imports: Vec<TextRange>,
    /// The fields the modules' constructors declare, as `local.field`.
    declared: Vec<String>,
}

fn import_types(names: &crate::names::Names, text: &str, imports: &[crate::tlua_modules::Import], modules: &[Option<crate::tlua_modules::Module>]) -> ImportTypes {
    let mut out = ImportTypes::default();
    for (imp, m) in imports.iter().zip(modules) {
        let Some(m) = m else { continue };
        for item in &imp.items {
            let Some(d) = item.decl else { continue };
            let at = names.decls[d].range.start();
            if m.exports.iter().any(|e| e.name == item.name && e.is_type) {
                out.type_imports.push(names.decls[d].range);
            }
            if imp.all {
                let fields = m
                    .exports
                    .iter()
                    .filter(|e| !e.is_type)
                    .map(|e| crate::luacats::TableField { key: crate::luacats::Key::Name(e.name.clone()), ty: e.ty.clone(), optional: false })
                    .collect();
                out.types.push((at, crate::luacats::DocType::Table(fields)));
            } else if let Some(e) = m.exports.iter().find(|e| e.name == item.name && !e.is_type) {
                out.types.push((at, e.ty.clone()));
                if e.class_table {
                    out.classes.push(at);
                }
                let local = &text[names.decls[d].range];
                out.declared.extend(e.declared.iter().map(|f| format!("{local}.{f}")));
            }
        }
    }
    out
}

/// Whether a type has a `typeof x` in it.
fn mentions_typeof(t: &crate::luacats::DocType) -> bool {
    use crate::luacats::DocType;
    match t {
        DocType::Generic(n, a) => n == crate::luacats::OP_TYPEOF || a.iter().any(mentions_typeof),
        DocType::Array(i) | DocType::Optional(i) => mentions_typeof(i),
        DocType::Union(ms) | DocType::Tuple(ms) => ms.iter().any(mentions_typeof),
        DocType::Table(fs) => fs.iter().any(|f| mentions_typeof(&f.ty)),
        DocType::Fun(f) => f.params.iter().filter_map(|p| p.ty.as_ref()).any(mentions_typeof) || f.rets.iter().any(|r| mentions_typeof(&r.ty)),
        _ => false,
    }
}

/// A `.tlua` module's exports with their types, as importers see them, given
/// the types of its own imports (`ImportTypes`); and `aliases` with each
/// `typeof x` of the file resolved there.
fn module_exports(
    parse: &crate::Parse,
    names: &crate::names::Names,
    text: &str,
    imports: &ImportTypes,
    workspace: Option<ModuleContext<'_>>,
    aliases: &[(String, crate::luacats::DocType)],
    cx: &crate::FileCtx,
) -> (Vec<crate::tlua_modules::ModuleExport>, Vec<(String, crate::luacats::DocType)>) {
    let exports = crate::tlua_modules::exports(parse, names);
    let mut ft = cx.typed(crate::types::FileTypes::from_root(parse.syntax(), names, text)).with_imports(&imports.types).with_import_classes(&imports.classes);
    if let Some((defs, methods, fields, calls)) = workspace {
        ft = ft.with_classes(defs).with_methods(methods).with_class_fields(fields).with_calls(calls);
    }
    let types = ft.export_types(&exports);
    let aliases = aliases.iter().map(|(n, t)| (n.clone(), if mentions_typeof(t) { ft.resolve_typeofs(t) } else { t.clone() })).collect();
    let exports = exports
        .into_iter()
        .map(|e| {
            let ty = types.iter().find(|(n, _)| *n == e.name).map_or_else(|| crate::luacats::DocType::Name("any".to_string()), |(_, t)| t.clone());
            let declared = e.decl.map(|d| ft.declared_fields_of(d)).unwrap_or_default();
            let class_table = e.decl.and_then(|d| ft.decl_class(d)).is_some();
            crate::tlua_modules::ModuleExport { name: e.name, is_type: e.is_type, live: e.live, ty, declared, class_table }
        })
        .collect();
    (exports, aliases)
}

/// What the workspace gives a module's typing: the classes it sees, their
/// methods and fields, other files' function signatures.
type ModuleContext<'a> = (&'a [crate::api::ClassDef], &'a crate::types::ClassMethod<'a>, &'a crate::types::ClassField<'a>, &'a [(String, Vec<crate::luacats::FunType>)]);

/// An edited module whose importers kept their typed exports: they stay
/// right while the module types as it did (`before`), which the first one
/// asked for checks, as TypeScript keeps a file's dependents while its
/// declaration output is the same.
#[derive(Debug)]
struct Suspect {
    file: String,
    before: std::sync::Arc<TypedModule>,
    importers: HashSet<String>,
}

/// A module typed with its imports (`Workspace::typed_module`).
#[derive(Debug, Default, PartialEq)]
struct TypedModule {
    exports: Vec<crate::tlua_modules::ModuleExport>,
    aliases: Vec<(String, crate::luacats::DocType)>,
}

impl Workspace {
    /// Reads every resource and Lua file under the folders.
    pub fn scan(folders: &[PathBuf]) -> Workspace {
        Workspace::scan_with(folders, &[])
    }

    /// [`Workspace::scan`], then the resources under `library` (LuaLS's
    /// `Lua.workspace.library`, such as a copy of ox_lib or tgiann-core next to a
    /// single opened resource) that no workspace resource shares a name with: the
    /// workspace's own copy wins and the library one is not read, so it neither
    /// shadows it nor makes the name a duplicate. Lua files outside a library
    /// resource are left out.
    pub fn scan_with(folders: &[PathBuf], library: &[PathBuf]) -> Workspace {
        crate::plugins::forget_text(None);
        let mut ws = Workspace { folders: folders.to_vec(), ..Workspace::default() };
        let (mut manifests, mut lua, mut sql, mut pages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for f in folders {
            walk(f, &mut manifests, &mut lua, &mut sql, &mut pages);
        }
        ws.page_configs = pages.par_iter().filter_map(|p| nui::read_page_config(p)).collect();
        ws.add(manifests, lua, sql);
        ws.add_library(library);
        ws
    }

    /// Reads the resources under `library` as [`Workspace::scan_with`] does, into
    /// a workspace already scanned.
    pub fn add_library(&mut self, library: &[PathBuf]) {
        self.library.extend(library.iter().cloned());
        let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
        for f in library {
            walk(f, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
        }
        let mut roots: Vec<PathBuf> = manifests
            .iter()
            .filter_map(|m| m.parent())
            .filter(|r| r.file_name().is_some_and(|n| !self.by_name.contains_key(&n.to_string_lossy().to_lowercase())))
            .map(Path::to_path_buf)
            .collect();
        roots.dedup();
        manifests.retain(|m| m.parent().is_some_and(|r| roots.iter().any(|k| k == r)));
        lua.retain(|p| roots.iter().any(|r| p.starts_with(r)));
        sql.retain(|p| roots.iter().any(|r| p.starts_with(r)));
        self.add(manifests, lua, sql);
    }

    /// Resources of the workspace's own folders, library ones left out.
    pub fn own_resource_count(&self) -> usize {
        self.resources.iter().filter(|r| !self.library.iter().any(|l| r.root.starts_with(l))).count()
    }

    fn add(&mut self, manifests: Vec<PathBuf>, lua: Vec<PathBuf>, sql: Vec<PathBuf>) {
        let first_new = self.resources.len();
        // Resources: when two manifests nest, the deepest folder owns a file.
        let pages = self.plugins.data.nui_pages.clone();
        let configs = self.page_configs.clone();
        let parsed: Vec<(PathBuf, Manifest, ts::TsIndex, Option<nui::NuiIndex>)> = manifests
            .par_iter()
            .filter_map(|m| {
                let text = std::fs::read_to_string(m).ok()?;
                let parse = crate::parse(&text);
                let root = m.parent()?.to_path_buf();
                let typescript = root.join("tsconfig.json").is_file() || root.join("package.json").is_file();
                let ts = if typescript { ts::index(&root) } else { ts::TsIndex::default() };
                let manifest = Manifest::parse_file(m, &parse, &text);
                let nui = nui_of(&root, &manifest, &pages, &configs);
                Some((root, manifest, ts, nui))
            })
            .collect();
        for (root, manifest, ts, nui) in parsed {
            let k = key(&root);
            if self.by_root.contains_key(&k) {
                // `fxmanifest.lua` wins over `__resource.lua`; keep the first.
                continue;
            }
            // `check .` from inside a resource: the folder's own name.
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .or_else(|| root.canonicalize().ok()?.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let id = self.resources.len();
            let Foreign { exports: js_exports, foreign, state_keys: js_state_keys, names: js_names } = foreign_scripts(&root, &manifest);
            self.ts_events.extend(ts.events.iter().map(|e| e.name.clone()));
            self.resources.push(Resource {
                root,
                name: name.clone(),
                manifest,
                escrow: false,
                loader: false,
                files: Vec::new(),
                js_exports,
                foreign,
                js_state_keys,
                js_names,
                ts,
                nui,
            });
            self.by_root.insert(k, id);
            if self.by_name.contains_key(&name.to_lowercase()) {
                self.duplicate_names.insert(name.to_lowercase());
            }
            self.by_name.entry(name.to_lowercase()).or_insert(id);
        }
        let summaries: Vec<(PathBuf, Summary)> = lua
            .par_iter()
            .filter_map(|p| {
                let bytes = std::fs::read(p).ok()?;
                Some((p.clone(), summarize(p, &String::from_utf8_lossy(&bytes))))
            })
            .collect();
        for (path, s) in summaries {
            self.insert(&path, s);
        }
        let ids: Vec<usize> = (first_new..self.resources.len()).filter(|&id| !self.nested(id)).collect();
        let streams: Vec<(usize, StreamHits)> = ids
            .par_iter()
            .copied()
            .map(|id| {
                let mut out = Vec::new();
                for d in STREAM_DIRS {
                    stream_walk(&self.resources[id].root.join(d), d, &mut out);
                }
                (id, out)
            })
            .collect();
        for (resource, files) in streams {
            for (stem, ty, rel) in files {
                self.stream.entry(stem).or_default().push(StreamFile { resource, ty, rel: rel.into() });
            }
        }
        self.read_item_files(&ids, &sql);
        self.read_sql_tables(&ids, &sql);
    }

    /// Reads every resource's stream folders again (the MCP server, which has
    /// no file watcher, before it answers about stream files).
    pub fn reindex_stream(&mut self) {
        let ids: Vec<usize> = (0..self.resources.len()).filter(|&id| !self.nested(id)).collect();
        let streams: Vec<(usize, StreamHits)> = ids
            .into_par_iter()
            .map(|id| {
                let mut out = Vec::new();
                for d in STREAM_DIRS {
                    stream_walk(&self.resources[id].root.join(d), d, &mut out);
                }
                (id, out)
            })
            .collect();
        self.stream.clear();
        for (resource, files) in streams {
            for (stem, ty, rel) in files {
                self.stream.entry(stem).or_default().push(StreamFile { resource, ty, rel: rel.into() });
            }
        }
    }

    /// A model or animation file created (`exists`) or deleted under a
    /// resource's stream folder; `true` when the index changed.
    pub fn update_stream(&mut self, path: &Path, exists: bool) -> bool {
        let Some(ty @ (AssetType::Ydr | AssetType::Yft | AssetType::Ycd)) = AssetType::from_path(path) else { return false };
        let Some((resource, rel)) = self.resource_of(path) else { return false };
        if !STREAM_DIRS.iter().any(|d| rel.strip_prefix(d).is_some_and(|r| r.starts_with('/'))) || self.nested(resource) {
            return false;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s).to_ascii_lowercase();
        if ty == AssetType::Yft && stem.ends_with("_hi") {
            return false;
        }
        let files = self.stream.entry(stem.clone()).or_default();
        let at = files.iter().position(|f| f.resource == resource && *f.rel == *rel);
        let changed = match (at, exists) {
            (None, true) => {
                files.push(StreamFile { resource, ty, rel: rel.into() });
                true
            }
            (Some(i), false) => {
                files.swap_remove(i);
                true
            }
            _ => false,
        };
        if files.is_empty() {
            self.stream.remove(&stem);
        }
        changed
    }

    /// The stream files named `name` (no extension, any case): path, resource
    /// name and type.
    pub fn stream_files(&self, name: &str) -> Vec<(PathBuf, &str, AssetType)> {
        let Some(files) = self.stream.get(&name.to_ascii_lowercase()) else { return Vec::new() };
        stream_shown(files)
            .map(|f| {
                let r = &self.resources[f.resource];
                (r.root.join(&*f.rel), r.name.as_str(), f.ty)
            })
            .collect()
    }

    /// Names of streamed models (`.ydr` / `.yft`) or, with `dicts`, animation
    /// dictionaries (`.ycd`), with the number of files.
    pub fn stream_names(&self, dicts: bool) -> Vec<(&str, usize)> {
        self.stream
            .iter()
            .filter_map(|(n, files)| {
                let count = stream_shown(files).filter(|f| (f.ty == AssetType::Ycd) == dicts).count();
                (count > 0).then_some((n.as_str(), count))
            })
            .collect()
    }

    /// Name and folder of every resource FiveM can start: not one inside
    /// another resource's folder (the server does not look there, so its
    /// `stream/` is not streamed either).
    /// Each resource (nested ones aside) with its `data_file` entries.
    pub fn resource_data_files(&self) -> impl Iterator<Item = (&str, &Path, &[(String, String)])> {
        (0..self.resources.len()).filter(|&id| !self.nested(id)).map(|id| {
            let r = &self.resources[id];
            (r.name.as_str(), r.root.as_path(), r.manifest.data_files.as_slice())
        })
    }

    pub fn resource_roots(&self) -> impl Iterator<Item = (&str, &Path)> {
        (0..self.resources.len()).filter(|&id| !self.nested(id)).map(|id| (self.resources[id].name.as_str(), self.resources[id].root.as_path()))
    }

    fn nested(&self, id: usize) -> bool {
        self.resources[id].root.ancestors().skip(1).any(|d| self.by_root.contains_key(&key(d)))
    }

    /// A `.tlua` file's key in the `__tlua` registry (its resource's name and
    /// its path there, without the extension: two resources loading one file
    /// through `@res/file` keep it apart) and the modules its imports name;
    /// `None` for an import no `.tlua` file of the resource answers. A module
    /// is read as the editor has it (`update`).
    pub fn tlua_imports(&self, path: &Path, imports: &[crate::tlua_modules::Import]) -> (Option<String>, Vec<Option<crate::tlua_modules::Module>>) {
        self.tlua_imports_in(path, imports, None)
    }

    /// `tlua_imports`; for `typing`, the module whose exports are being typed,
    /// a module that imports it back (an import cycle) gives its own summary.
    fn tlua_imports_in(&self, path: &Path, imports: &[crate::tlua_modules::Import], typing: Option<&str>) -> (Option<String>, Vec<Option<crate::tlua_modules::Module>>) {
        // A module's place is that of the `.lua` it builds to: in a project
        // its `src` folder is left out.
        let Some((id, rel)) = self.resource_of(&crate::manifest_name(path)) else { return (None, vec![None; imports.len()]) };
        let r = &self.resources[id];
        let modules = imports
            .iter()
            .map(|imp| {
                let k = crate::tlua_modules::resolve(&rel, &imp.path)?;
                let file = self.module_file(&r.root, &k);
                let entry = self.files.get(&key(&file))?;
                // Case counts, as on a Linux server: on Windows `./Utils` finds
                // `utils.tlua`, but its table is registered as `utils`.
                if crate::tlua_modules::key_of(&entry.rel) != k {
                    return None;
                }
                let later = [FileSide::Client, FileSide::Server]
                    .into_iter()
                    .any(|side| self.load_position(path, side).zip(self.load_position(&file, side)).is_some_and(|(here, there)| there >= here));
                let exports = match typing {
                    Some(m) if self.module_reaches(&key(&file), m) => entry.module.clone(),
                    _ => self.module_of(&file, entry),
                };
                Some(crate::tlua_modules::Module { key: format!("{}/{k}", r.name), file, exports, later })
            })
            .collect();
        (Some(format!("{}/{}", r.name, crate::tlua_modules::key_of(&rel))), modules)
    }

    /// A module's exports as importers see them: typed again in the module's
    /// own context, with its imports' types (cached in `modules_typed`).
    /// Modules in one import cycle read each other's own summaries, so the
    /// result does not depend on where the walk starts.
    fn module_of(&self, file: &Path, entry: &FileEntry) -> Vec<crate::tlua_modules::ModuleExport> {
        self.typed_module(file, entry).exports.clone()
    }

    /// The `---@alias` / `type` declarations of a file as other files see them:
    /// a `typeof x` in one is what `x` is in that file, typed with its imports.
    fn aliases_of(&self, f: &str) -> Vec<(String, crate::luacats::DocType)> {
        let Some(entry) = self.files.get(f) else { return Vec::new() };
        if entry.module_src.is_none() || !entry.api.aliases.iter().any(|(_, t)| mentions_typeof(t)) {
            return entry.api.aliases.clone();
        }
        self.typed_module(&entry.path, entry).aliases.clone()
    }

    /// `module_of` and `aliases_of`: the module typed again with its imports'
    /// types (cached in `modules_typed`).
    fn typed_module(&self, file: &Path, entry: &FileEntry) -> std::sync::Arc<TypedModule> {
        let raw = || std::sync::Arc::new(TypedModule { exports: entry.module.clone(), aliases: entry.api.aliases.clone() });
        let Some(src) = &entry.module_src else { return raw() };
        let k = key(file);
        self.confirm_suspect(&k);
        if let Some(done) = self.modules_typed.lock().unwrap().get(&k) {
            return done.clone();
        }
        if self.cancelled() {
            return raw();
        }
        let parse = crate::parse_dialect(src, true);
        let names = crate::names(&parse, src);
        let imports = crate::tlua_modules::imports(&parse, &names);
        let (_, modules) = self.tlua_imports_in(&entry.path, &imports, Some(&k));
        if self.cancelled() {
            return raw();
        }
        let typed = import_types(&names, src, &imports, &modules);
        // The classes' methods and fields from the workspace (`Ctl.new()` of an
        // imported class table, a library's `Class:new()`), as the module's own
        // lint reads them on the shared view.
        let methods = std::cell::RefCell::new(HashMap::default());
        let class_method = |c: &str, m: &str, call: bool| self.class_method_cached(&methods, &entry.path, None, c, m, call, false);
        let fields = std::cell::RefCell::new(HashMap::default());
        let class_field = |c: &str, f: &str| self.class_field_cached(&fields, &entry.path, None, c, f);
        let named: Vec<(String, crate::luacats::DocType)> = typed.types.iter().map(|(_, t)| (String::new(), t.clone())).collect();
        // Other files' aliases as written: one whose `typeof` is resolved in
        // its own file could lead back here (two files' aliases reading each
        // other), and the result must not depend on which was typed first.
        let classes = self.visible_classes(&entry.path, None, src, &self.visible_aliases_in(&entry.path, false), &[], &named);
        // Other files' functions it reads (`{ find = Ed.find }`), documented
        // returns only.
        let calls = self.ext_calls(&entry.path, None, &entry.api, src, &names, &parse, false);
        if self.cancelled() {
            return raw();
        }
        // Typed in the module's own context, as its own checks type it
        // (`info`'s game, side and bridge).
        let cx = match entry.resource.map(|r| &self.resources[r]) {
            Some(r) => crate::FileCtx { game: r.manifest.game(), side: r.manifest.side(&entry.rel), bridge: self.bridge(r, &entry.rel), ws: None },
            None => crate::FileCtx::plain(Game::Gta5, FileSide::Unknown),
        };
        let (exports, aliases) = module_exports(&parse, &names, src, &typed, Some((&classes, &class_method, &class_field, &calls)), &entry.api.aliases, &cx);
        let out = std::sync::Arc::new(TypedModule { exports, aliases });
        // Typed with imports cut short: right only for this check, which is
        // thrown away.
        if !self.cancelled() {
            self.modules_typed.lock().unwrap().insert(k, out.clone());
        }
        out
    }

    /// Whether the module at file key `from` imports the one at `to`, directly
    /// or through other modules.
    fn module_reaches(&self, from: &str, to: &str) -> bool {
        let mut seen: HashSet<String> = HashSet::default();
        let mut todo = vec![from.to_string()];
        while let Some(k) = todo.pop() {
            if k == to {
                return true;
            }
            if !seen.insert(k.clone()) {
                continue;
            }
            let Some(e) = self.files.get(&k) else { continue };
            let Some(r) = e.resource.map(|id| &self.resources[id]) else { continue };
            for p in &e.module_deps {
                if let Some(m) = crate::tlua_modules::resolve(&e.rel, p) {
                    todo.push(key(&self.module_file(&r.root, &m)));
                }
            }
        }
        false
    }

    /// The imports of a `.tlua` file whose module does not run before it on a
    /// side it runs on: not loaded there, or loaded later (an import cycle is
    /// one): (the import's path, message).
    pub fn tlua_order_problems(&self, path: &Path, text: &str, imports: &[crate::tlua_modules::Import], modules: &[Option<crate::tlua_modules::Module>], names: &Names) -> Vec<(TextRange, String)> {
        let mut out = Vec::new();
        // What runs while the file loads: top-level code and the local
        // functions it calls (`load_order`).
        let Some(root) = imports.first().and_then(|i| i.stat.ancestors().last()) else { return out };
        let at_load_reads = load_order::load_time_reads(&root, text, names);
        for (imp, m) in imports.iter().zip(modules) {
            let Some(m) = m else { continue };
            // A module that loads later is fine while its values are read only
            // in functions that run after every file has loaded.
            let at_load = imp
                .items
                .iter()
                .filter_map(|i| i.decl)
                .any(|d| names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Read && at_load_reads.contains(&r.range)));
            for (side, name) in [(FileSide::Client, "client"), (FileSide::Server, "server")] {
                let Some(here) = self.load_position(path, side) else { continue };
                match self.load_position(&m.file, side) {
                    None => out.push((imp.path_range, format!("`{}` is not loaded on the {name} side, where this file runs: list it in fxmanifest.lua.", imp.path))),
                    Some(there) if there >= here && at_load => out.push((
                        imp.path_range,
                        format!("`{}` loads after this file on the {name} side (or imports it back) and this file reads it while it loads: list it before this file in fxmanifest.lua, or read it inside a function.", imp.path),
                    )),
                    _ => {}
                }
            }
        }
        out
    }

    fn resource_of(&self, path: &Path) -> Option<(usize, String)> {
        let mut dir = path.parent();
        while let Some(d) = dir {
            if let Some(&id) = self.by_root.get(&key(d)) {
                let rel = path.strip_prefix(&self.resources[id].root).ok()?.to_string_lossy().replace('\\', "/");
                return Some((id, rel));
            }
            dir = d.parent();
        }
        None
    }

    /// The summary of a file's text as the editor holds it
    /// (`api::file_api_full`), kept for the next request on the same text:
    /// completion, hover, signature help and definition at one position each
    /// read it.
    pub(crate) fn file_overlay(&self, file: &Path, parse: &Parse, text: &str, names: &Names) -> std::sync::Arc<FileApi> {
        if let Some((p, t, api)) = &*self.overlay.lock().unwrap()
            && p == file
            && **t == *text
        {
            return api.clone();
        }
        let api = std::sync::Arc::new(crate::api::file_api_full(parse, text, names));
        *self.overlay.lock().unwrap() = Some((file.to_path_buf(), std::sync::Arc::from(text), api.clone()));
        api
    }

    fn insert(&mut self, path: &Path, s: Summary) {
        let Summary { globals, uses, escrow, loader, runs_from, api, facts, items, load, module, module_src, module_deps, meta, broken: _ } = s;
        self.load_order = Default::default();
        self.modules_typed = Default::default();
        self.suspect = Default::default();
        let k = key(path);
        let old = self.files.remove(&k);
        if let Some(old) = &old {
            self.forget(&k, &old.api);
        } else {
            self.load_positions = Default::default();
            self.module_files = Default::default();
            self.tlua_sources = Default::default();
        }
        // A file known already keeps its path as the disk gave it: an editor
        // may name it in another case on Windows (`UTILS.tlua`), and the
        // name is what imports and the manifest match.
        let disk = old.as_ref().map(|o| o.path.clone());
        let path = disk.as_deref().unwrap_or(path);
        // Item lists are plugin item facts.
        if old.map_or(items != items::Facts::default() || facts.has_items(), |o| o.items != items || !o.facts.same_items(&facts)) {
            self.item_index = Default::default();
        }
        for n in api.classes.iter().map(|c| &c.name).chain(api.class_binds.iter().filter(|(o, _)| !api.cast_binds.contains(o)).map(|(_, c)| c)) {
            let files = self.classes.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for (n, _) in &api.aliases {
            let files = self.alias_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in api.global_owners() {
            self.global_owners.entry(n.to_string()).or_default().insert(k.clone());
        }
        for (n, ..) in &api.event_handlers {
            let files = self.event_handler_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        if !api.declared.is_empty() && !self.declaring.contains(&k) {
            self.declaring.push(k.clone());
        }
        for n in &api.state_keys {
            let files = self.state_key_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in &api.sql_columns {
            let files = self.sql_column_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in api.deprecated_names() {
            *self.deprecated.entry(n.to_string()).or_insert(0) += 1;
        }
        for n in &api.name_strings {
            *self.name_strings.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.doc_names {
            *self.doc_names.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.export_events {
            *self.export_events.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.server_bound {
            *self.server_bound.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.fired_locally {
            *self.fired_locally.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.event_strings {
            *self.event_strings.entry(n.clone()).or_insert(0) += 1;
        }
        // `x.tlua` takes the manifest entry of the `x.lua` it builds to.
        let (resource, rel) = match self.resource_of(&crate::manifest_name(path)) {
            Some((id, rel)) => (Some(id), rel),
            None => (None, String::new()),
        };
        let mut side = FileSide::Unknown;
        if let Some(id) = resource {
            let r = &mut self.resources[id];
            r.escrow |= escrow;
            r.loader |= loader;
            if !r.files.contains(&k) {
                r.files.push(k.clone());
            }
            side = r.manifest.side(&rel);
        }
        self.files
            .insert(k, FileEntry { path: path.to_path_buf(), resource, rel, side, globals, uses, escrow, api, facts, items, load, runs_from, module, module_src, module_deps, meta });
    }

    /// A deleted file; `true` when other files' diagnostics may change. A deleted
    /// manifest rescans the workspace (resource ids would shift otherwise).
    pub fn remove(&mut self, path: &Path) -> bool {
        let changed = self.remove_entry(path);
        // A deleted `x.tlua`: the `x.lua` built from it stands for itself again.
        if crate::is_tlua(path) {
            let lua = crate::tlua_output(path);
            if let Ok(bytes) = std::fs::read(&lua) {
                return self.update(&lua, &String::from_utf8_lossy(&bytes)) || changed;
            }
        }
        changed
    }

    fn remove_entry(&mut self, path: &Path) -> bool {
        crate::plugins::forget_text(Some(path));
        if is_manifest(path) {
            self.rescan();
            return true;
        }
        if is_ts_or_page(&path.to_string_lossy()) {
            return self.update_ts(path);
        }
        let k = key(path);
        self.sql_tables.remove(&k);
        let list = self.item_files.remove(&k).is_some();
        if list {
            self.item_index = Default::default();
        }
        let Some(e) = self.files.remove(&k) else { return list };
        self.load_positions = Default::default();
        self.module_files = Default::default();
        self.tlua_sources = Default::default();
        self.load_order = Default::default();
        self.forget(&k, &e.api);
        if e.items != items::Facts::default() || e.facts.has_items() {
            self.item_index = Default::default();
        }
        if let Some(id) = e.resource {
            self.resources[id].files.retain(|f| *f != k);
        }
        !e.globals.is_empty() || !e.uses.is_empty() || e.api != FileApi::default()
    }

    /// Drops a summary's names from the workspace-wide counts.
    fn forget(&mut self, k: &str, api: &FileApi) {
        if !api.declared.is_empty() {
            self.declaring.retain(|f| f != k);
        }
        for n in api.global_owners() {
            if let Some(files) = self.global_owners.get_mut(n) {
                files.remove(k);
                if files.is_empty() {
                    self.global_owners.remove(n);
                }
            }
        }
        for n in api.classes.iter().map(|c| &c.name).chain(api.class_binds.iter().filter(|(o, _)| !api.cast_binds.contains(o)).map(|(_, c)| c)) {
            if let Some(files) = self.classes.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.classes.remove(n);
                }
            }
        }
        for (n, _) in &api.aliases {
            if let Some(files) = self.alias_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.alias_files.remove(n);
                }
            }
        }
        for (n, ..) in &api.event_handlers {
            if let Some(files) = self.event_handler_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.event_handler_files.remove(n);
                }
            }
        }
        for n in &api.state_keys {
            if let Some(files) = self.state_key_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.state_key_files.remove(n);
                }
            }
        }
        for n in &api.sql_columns {
            if let Some(files) = self.sql_column_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.sql_column_files.remove(n);
                }
            }
        }
        fn dec(map: &mut HashMap<String, usize>, n: &str) {
            if let Some(c) = map.get_mut(n) {
                *c -= 1;
                if *c == 0 {
                    map.remove(n);
                }
            }
        }
        for n in api.deprecated_names() {
            dec(&mut self.deprecated, n);
        }
        for n in &api.name_strings {
            dec(&mut self.name_strings, n);
        }
        for n in &api.doc_names {
            dec(&mut self.doc_names, n);
        }
        for n in &api.export_events {
            dec(&mut self.export_events, n);
        }
        for n in &api.server_bound {
            dec(&mut self.server_bound, n);
        }
        for n in &api.fired_locally {
            dec(&mut self.fired_locally, n);
        }
        for n in &api.event_strings {
            dec(&mut self.event_strings, n);
        }
    }

    /// Brings a scanned workspace up to date with the disk: changed and new Lua
    /// files are read again, deleted ones dropped; a changed, new or deleted
    /// manifest rescans everything.
    pub fn refresh(&mut self, old: &Stamp, new: &Stamp) {
        let before: HashMap<&Path, (u64, Option<std::time::SystemTime>)> = old.iter().map(|(p, l, t)| (p.as_path(), (*l, *t))).collect();
        let after: HashMap<&Path, (u64, Option<std::time::SystemTime>)> = new.iter().map(|(p, l, t)| (p.as_path(), (*l, *t))).collect();
        let changed: Vec<&Path> = after.iter().filter(|(p, s)| before.get(*p) != Some(*s)).map(|(p, _)| *p).collect();
        let gone: Vec<&Path> = before.keys().filter(|p| !after.contains_key(*p)).copied().collect();
        if changed.iter().chain(&gone).any(|p| is_manifest(p)) {
            self.rescan();
            return;
        }
        for p in gone {
            self.remove(p);
        }
        for p in changed {
            if is_ts(&p.to_string_lossy()) {
                self.update_ts(p);
            } else if let Ok(bytes) = std::fs::read(p) {
                self.update(p, &String::from_utf8_lossy(&bytes));
            }
        }
    }

    /// A file outside the workspace folders: loads the resource around it once.
    pub fn ensure(&mut self, path: &Path) {
        if self.files.contains_key(&key(path)) {
            return;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if self.by_root.contains_key(&key(d)) {
                break;
            }
            if d.join("fxmanifest.lua").is_file() || d.join("__resource.lua").is_file() {
                let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
                walk(d, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
                self.add(manifests, lua, sql);
                break;
            }
            dir = d.parent();
        }
    }

    /// A TypeScript file changed, appeared or was deleted: its resource's
    /// TypeScript index is read again. `true` when the exports or events changed.
    pub fn update_ts(&mut self, path: &Path) -> bool {
        // A page kept outside its resource: the resource it builds into.
        let Some((id, rel)) = self.resource_of(path).or_else(|| {
            let id = self.resources.iter().position(|r| r.nui.as_ref().is_some_and(|n| !n.root.starts_with(&r.root) && path.starts_with(&n.root)))?;
            Some((id, String::new()))
        }) else {
            return false;
        };
        // A source of the NUI page (a page whose `package.json` is the
        // resource's own holds the resource's other sources too).
        let mut page_changed = false;
        if let Some(page) = self.resources[id].nui.as_ref().map(|n| n.root.clone())
            && path.strip_prefix(&page).is_ok_and(nui::is_source)
        {
            let index = nui::index(&page, &self.plugins.data.nui_pages);
            let r = &mut self.resources[id];
            if r.nui.as_ref() != Some(&index) {
                r.nui = Some(index);
                page_changed = true;
            }
        }
        if !ts::is_source(&rel) {
            return page_changed;
        }
        let root = &self.resources[id].root;
        if !(root.join("tsconfig.json").is_file() || root.join("package.json").is_file()) {
            return page_changed;
        }
        let index = ts::index(root);
        let r = &mut self.resources[id];
        if r.ts.exports == index.exports && r.ts.events == index.events {
            return page_changed;
        }
        r.ts = index;
        self.ts_events = self.resources.iter().flat_map(|r| &r.ts.events).map(|e| e.name.clone()).collect();
        true
    }

    /// A file's new text (an open document): its globals, or the manifest.
    /// `true` when other files' diagnostics may change (new globals, a manifest).
    pub fn update(&mut self, path: &Path, text: &str) -> bool {
        crate::plugins::forget_text(Some(path));
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if (name == "fxmanifest.lua" || name == "__resource.lua")
            && let Some(dir) = path.parent()
        {
            let parse = crate::parse(text);
            let manifest = Manifest::parse_file(path, &parse, text);
            self.weapon_names = Default::default();
            self.load_order = Default::default();
            self.load_positions = Default::default();
            self.module_files = Default::default();
            self.tlua_sources = Default::default();
            match self.by_root.get(&key(dir)) {
                Some(&id) => {
                    let r = &mut self.resources[id];
                    Foreign { exports: r.js_exports, foreign: r.foreign, state_keys: r.js_state_keys, names: r.js_names } = foreign_scripts(&r.root, &manifest);
                    r.manifest = manifest;
                    for f in &self.resources[id].files {
                        if let Some(e) = self.files.get_mut(f) {
                            e.side = self.resources[id].manifest.side(&e.rel);
                        }
                    }
                }
                None => {
                    // A new resource: rescan its folder.
                    let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
                    walk(dir, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
                    self.add(manifests, lua, sql);
                }
            }
            self.insert(path, summarize(path, text));
            return true;
        }
        if built_from_tlua(path) {
            return false;
        }
        // A meta file `cfx-lua-ls meta` wrote: an escrowed script it stands in
        // for reads it again.
        if let Some(lua) = crate::tlua_meta::absorbed(path) {
            return match std::fs::read_to_string(&lua) {
                Ok(t) if is_escrow(&t) && self.files.contains_key(&key(&lua)) => self.update(&lua, &t),
                _ => false,
            };
        }
        // A new `x.tlua` stands for the `x.lua` indexed so far.
        // (A project's `fxmanifest.tlua` leaves the manifest it builds to alone.)
        let replaced = crate::is_tlua(path) && !is_manifest(&crate::tlua_output(path)) && self.files.contains_key(&key(&crate::tlua_output(path))) && {
            self.remove_entry(&crate::tlua_output(path));
            true
        };
        let s = summarize(path, text);
        // What typing a module reads of other files: their definitions, not
        // what they use. A file typed half way (syntax errors) changes none
        // of them: the other modules keep seeing what it defined when it last
        // parsed, as TypeScript keeps a broken file's last declarations, and
        // once it parses again it is compared with that.
        let k = key(path);
        let broken = s.broken && self.files.contains_key(&k);
        if broken && !self.baselines.contains_key(&k) {
            let before = self.files.get(&k).map(Defines::of).unwrap_or_default();
            self.baselines.insert(k.clone(), before);
        }
        let defines_same = broken
            || match self.baselines.remove(&k) {
                Some(before) => before.same(&s),
                None => self.files.get(&k).is_some_and(|e| Defines::of(e).same(&s)),
            };
        let changed = self
            .files
            .get(&key(path))
            .is_none_or(|e| {
                e.globals != s.globals
                    || e.uses != s.uses
                    || e.escrow != s.escrow
                    || !e.api.same_shape(&s.api)
                    || e.facts != s.facts
                    || e.items != s.items
                    || !e.load.same_shape(&s.load)
                    || e.module != s.module
            });
        // An edit that defines nothing new (a function body) leaves the
        // modules it cannot reach typed: only it and the modules importing
        // it, directly or not, are typed again.
        let typed = (defines_same && !replaced).then(|| std::mem::take(&mut *self.modules_typed.lock().unwrap()));
        let suspect = self.suspect.lock().unwrap().take();
        self.insert(path, s);
        match typed {
            // Every module is typed again, against what the files define now.
            None => self.baselines.clear(),
            // The modules keep the file's exports as it last parsed.
            Some(typed) if broken => {
                *self.suspect.lock().unwrap() = suspect;
                *self.modules_typed.lock().unwrap() = typed;
            }
            Some(mut typed) => {
            let mut importers = self.module_importers(&k);
            importers.remove(&k);
            // The module's typed exports before this edit: those its importers
            // were typed against (from an earlier edit still unconfirmed).
            let before = match suspect {
                Some(sus) if sus.file == k => Some(sus.before),
                Some(sus) => {
                    typed.retain(|f, _| !sus.importers.contains(f));
                    typed.get(&k).cloned()
                }
                None => typed.get(&k).cloned(),
            };
            typed.remove(&k);
            // Not typed: the modules typed meanwhile read its summary (it
            // imports nothing, or they are in an import cycle with it), which
            // defines the same. A module leaves the cache only with the
            // modules importing it.
            if let Some(before) = before
                && !importers.is_empty()
            {
                *self.suspect.lock().unwrap() = Some(Suspect { file: k, before, importers });
            }
            *self.modules_typed.lock().unwrap() = typed;
            }
        }
        // A Lua item list a JSON plugin names, as the editor has it.
        let list = !self.plugins.data.item_lists.is_empty() && self.update_item_text(path, Some(text));
        changed || list || replaced
    }

    /// Before an importer of the module edited last is read from the cache:
    /// types the module again, and keeps its importers' typed exports when it
    /// types as before, else drops them.
    fn confirm_suspect(&self, k: &str) {
        // Taken out while the module is typed: an import cycle leads back to
        // its importers, which are read as kept meanwhile.
        let sus = {
            let mut held = self.suspect.lock().unwrap();
            match held.as_ref() {
                Some(sus) if sus.importers.contains(k) => held.take(),
                _ => None,
            }
        };
        let Some(sus) = sus else { return };
        let same = match self.files.get(&sus.file) {
            Some(entry) => {
                let now = self.typed_module(&entry.path, entry);
                if self.cancelled() {
                    // Typed with imports cut short: decided by a later check.
                    *self.suspect.lock().unwrap() = Some(sus);
                    return;
                }
                *now == *sus.before
            }
            None => false,
        };
        if !same {
            self.modules_typed.lock().unwrap().retain(|f, _| !sus.importers.contains(f));
        }
    }

    /// The file keys of a module and of the modules of its resource that
    /// import it, directly or through others.
    fn module_importers(&self, file: &str) -> HashSet<String> {
        let mut out = HashSet::from_iter([file.to_string()]);
        let Some(e) = self.files.get(file) else { return out };
        let Some(id) = e.resource else { return out };
        let mut modules = vec![crate::tlua_modules::key_of(&e.rel)];
        let mut grew = true;
        while grew {
            grew = false;
            for f in &self.resources[id].files {
                let Some(m) = self.files.get(f) else { continue };
                if m.module_deps.is_empty() || out.contains(f) {
                    continue;
                }
                let imports = m.module_deps.iter().filter_map(|p| crate::tlua_modules::resolve(&m.rel, p));
                if imports.into_iter().any(|k| modules.iter().any(|x| x.eq_ignore_ascii_case(&k))) {
                    out.insert(f.clone());
                    modules.push(crate::tlua_modules::key_of(&m.rel));
                    grew = true;
                }
            }
        }
        out
    }

    /// Scans the folders again, keeping the plugins in force.
    fn rescan(&mut self) {
        let plugins = self.plugins.clone();
        let cancel = self.cancel.clone();
        *self = Workspace::scan_with(&self.folders, &self.library);
        self.cancel = cancel;
        let pages = plugins.data.nui_pages != self.plugins.data.nui_pages;
        self.plugins = plugins;
        if !self.plugins.data.item_lists.is_empty() {
            self.reread_user_lists();
        }
        if pages {
            self.reread_nui_pages();
        }
    }

    /// Every resource's NUI page, read again by the plugins in force.
    fn reread_nui_pages(&mut self) {
        let pages = self.plugins.data.nui_pages.clone();
        for r in &mut self.resources {
            r.nui = nui_of(&r.root, &r.manifest, &pages, &self.page_configs);
        }
    }

    /// `module_file`, asked of the disk once until a file comes or goes.
    pub(crate) fn module_file(&self, root: &Path, k: &str) -> PathBuf {
        let slot = (root.to_path_buf(), k.to_string());
        if let Some(p) = self.module_files.lock().unwrap().get(&slot) {
            return p.clone();
        }
        let p = module_file(root, k);
        self.module_files.lock().unwrap().insert(slot, p.clone());
        p
    }

    /// Sets what says a check run by `cancellable` should stop.
    pub fn set_cancel(&mut self, asked: impl Fn() -> bool + Send + Sync + 'static) {
        self.cancel.asked = Some(std::sync::Arc::new(std::panic::AssertUnwindSafe(Box::new(asked))));
    }

    /// Runs `f`; `None` when it was told to stop on the way (its result is
    /// partial and thrown away; nothing partial was cached).
    pub fn cancellable<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        use std::sync::atomic::Ordering;
        self.cancel.on.store(true, Ordering::Relaxed);
        let out = f();
        let stopped = self.cancelled();
        self.cancel.on.store(false, Ordering::Relaxed);
        (!stopped).then_some(out)
    }

    /// A check run by `cancellable` was told to stop.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.on.load(std::sync::atomic::Ordering::Relaxed) && self.cancel.asked.as_ref().is_some_and(|a| (a.0)())
    }

    /// The plugins in force.
    pub fn plugins(&self) -> &crate::plugin::Plugins {
        &self.plugins
    }

    /// Puts the built-in plugins and the user's JSON plugins (a label, the text)
    /// in force; returns what was wrong with the latter.
    pub fn set_plugins(&mut self, user: &[(String, String)]) -> Vec<String> {
        let (plugins, errors) = crate::plugin::Plugins::with_user(user);
        let lists = plugins.data.item_lists != self.plugins.data.item_lists;
        let pages = plugins.data.nui_pages != self.plugins.data.nui_pages;
        self.plugins = std::sync::Arc::new(plugins);
        self.load_order = Default::default();
        if lists {
            self.reread_user_lists();
        }
        if pages {
            self.reread_nui_pages();
        }
        errors
    }

    /// Whether a file of the workspace handles an event (`AddEventHandler`,
    /// `RegisterNetEvent` with a handler...).
    pub(crate) fn handles_event(&self, event: &str) -> bool {
        self.files.values().any(|e| e.api.events_handled.iter().any(|(e, _)| e == event))
    }

    /// The built-in plugins active for a file.
    pub fn active_plugins(&self, path: &Path) -> crate::plugin::Active {
        self.active_plugins_for(path, &self.info(path))
    }

    pub(crate) fn active_plugins_for(&self, path: &Path, info: &FileInfo) -> crate::plugin::Active {
        crate::plugins::ALL
            .iter()
            .enumerate()
            .filter(|(_, p)| p.active(self, path, info))
            .fold(crate::plugin::Active::default(), |a, (i, _)| a.with(i))
    }

    /// Whether the file's manifest loads an `@res/file` import for the file's side.
    pub(crate) fn loads_import(&self, path: &Path, entry: &str) -> bool {
        let Some(e) = self.files.get(&key(path)) else { return false };
        let Some(id) = e.resource else { return false };
        let r = &self.resources[id];
        r.manifest.loads_import(entry, r.manifest.side(&e.rel))
    }

    pub fn info(&self, path: &Path) -> FileInfo {
        let entry = self.files.get(&key(path));
        let Some((r, rel)) = entry.and_then(|e| Some((&self.resources[e.resource?], e.rel.as_str()))) else {
            return FileInfo {
                side: FileSide::Unknown,
                game: Game::Gta5,
                gta_builds: None,
                both_games: false,
                bridge: crate::manifest::NativeBridge::Old,
                resource: None,
                globals_unknown: false,
                manifest: is_manifest(&crate::manifest_name(path)),
                loaded: true,
            };
        };
        let side = r.manifest.side(rel);
        let imports_unknown = self.imports(r, side).iter().any(|i| i.is_none());
        FileInfo {
            side,
            game: r.manifest.game(),
            gta_builds: r.manifest.gta_builds(),
            both_games: r.manifest.both_games(),
            bridge: self.bridge(r, rel),
            resource: Some(r.name.clone()),
            globals_unknown: r.escrow || r.manifest.dynamic || imports_unknown,
            manifest: is_manifest(&crate::manifest_name(path)),
            loaded: is_manifest(&crate::manifest_name(path)) || r.loader || r.manifest.loads(rel) || self.imported(&r.name, rel),
        }
    }

    /// Whether a type the file names may be declared where the index cannot
    /// read it: its own resource has escrow files, a dynamic manifest or an
    /// import outside the workspace, or a resource it depends on or imports from
    /// has escrow files (tgiann-core's classes live in its escrow files on some
    /// servers).
    pub(crate) fn doc_types_hidden(&self, path: &Path) -> bool {
        if self.info(path).globals_unknown {
            return true;
        }
        let Some(r) = self.files.get(&key(path)).and_then(|e| e.resource) else { return false };
        self.related(r).into_iter().any(|i| self.resources[i].escrow)
    }

    /// The `---@alias` / `---@enum` types the other files of a file's resource
    /// declare, then those of the resources its manifest names; the first of a
    /// name wins.
    pub(crate) fn visible_aliases(&self, path: &Path) -> Vec<(String, crate::luacats::DocType)> {
        self.visible_aliases_in(path, true)
    }

    /// `visible_aliases`, with each `typeof` resolved in its own file
    /// (`aliases_of`) when `resolved`, else as the file wrote it.
    fn visible_aliases_in(&self, path: &Path, resolved: bool) -> Vec<(String, crate::luacats::DocType)> {
        let k = key(path);
        let Some(r) = self.files.get(&k).and_then(|e| e.resource) else { return Vec::new() };
        let mut out: Vec<(String, crate::luacats::DocType)> = Vec::new();
        for res in std::iter::once(r).chain(self.related(r)) {
            for f in self.resources[res].files.iter().filter(|f| **f != k) {
                let aliases = if resolved { self.aliases_of(f) } else { self.files.get(f).map(|e| e.api.aliases.clone()).unwrap_or_default() };
                for (n, t) in aliases {
                    if !out.iter().any(|(o, _)| *o == n) {
                        out.push((n, t));
                    }
                }
            }
        }
        out
    }

    /// The `---@alias` types that the types `named` mention (what other
    /// resources' functions and values give the file: an export's
    /// `---@return Key|nil`) and `have` lacks, each from the one resource that
    /// declares it, with the aliases those name in turn. LuaLS sees every
    /// alias of the workspace; a name two resources declare is left out.
    pub(crate) fn far_aliases(
        &self,
        have: &[(String, crate::luacats::DocType)],
        calls: &[(String, Vec<crate::luacats::FunType>)],
        named: &[(String, crate::luacats::DocType)],
        classes: &[crate::api::ClassDef],
    ) -> Vec<(String, crate::luacats::DocType)> {
        let mut todo: Vec<String> = Vec::new();
        for f in calls.iter().flat_map(|(_, fs)| fs) {
            type_names(&crate::luacats::DocType::Fun(Box::new(f.clone())), &mut todo);
        }
        for (_, t) in named {
            type_names(t, &mut todo);
        }
        for c in classes {
            for f in &c.fields {
                type_names(&f.ty, &mut todo);
            }
        }
        let mut out: Vec<(String, crate::luacats::DocType)> = Vec::new();
        while let Some(name) = todo.pop() {
            if have.iter().chain(out.iter()).any(|(n, _)| *n == name) {
                continue;
            }
            let Some(files) = self.alias_files.get(&name) else { continue };
            let mut homes = files.iter().filter_map(|f| self.files.get(f).and_then(|e| e.resource));
            let Some(first) = homes.next() else { continue };
            if !homes.all(|r| r == first) {
                continue;
            }
            let Some(t) = files.iter().find_map(|f| self.aliases_of(f).into_iter().find(|(n, _)| *n == name).map(|(_, t)| t)) else {
                continue;
            };
            type_names(&t, &mut todo);
            out.push((name, t));
        }
        out
    }

    /// What the resource's NUI page calls back, as the handler's signature:
    /// `RegisterNUICallback('x', function(data, cb))` takes the data the page's
    /// requests for `x` send (an object literal's keys, or the data type they
    /// name; several requests, any of them) and a `cb` taking the reply they
    /// wait for, when every request that uses it names the same type; the
    /// page's `interface NuiCallbacks` wins over its requests. What the page
    /// does not say is `any`. From the requests only when every request of the
    /// page was read.
    pub(crate) fn nui_callbacks(&self, path: &Path) -> Vec<(String, crate::luacats::FunType)> {
        use crate::luacats::{DocType, FunParam, FunRet, FunType, Key, TableField};
        let Some(index) = self.files.get(&key(path)).and_then(|e| e.resource).and_then(|r| self.resources[r].nui.as_ref()) else {
            return Vec::new();
        };
        let handler = |data: DocType, reply: DocType| {
            let cb = FunType { params: vec![FunParam { name: "reply".into(), ty: Some(reply), optional: true }], rets: Vec::new(), is_async: false };
            FunType {
                params: vec![
                    FunParam { name: "data".into(), ty: Some(data), optional: false },
                    FunParam { name: "cb".into(), ty: Some(DocType::Fun(Box::new(cb))), optional: false },
                ],
                rets: vec![FunRet { ty: DocType::Name("any".into()), name: None, optional: true }],
                is_async: false,
            }
        };
        // The page's `NuiCallbacks` first: it says what each request sends.
        let mut out: Vec<(String, FunType)> = index.contract_callbacks.iter().map(|(n, (d, r))| (n.clone(), handler(d.clone(), r.clone()))).collect();
        if !index.calls_known {
            out.sort_by(|a, b| a.0.cmp(&b.0));
            return out;
        }
        let reply_at = index.page.as_ref().and_then(|p| p.reply);
        let any = || DocType::Name("any".into());
        out.extend(index
            .requests
            .iter()
            .filter(|(name, _)| !index.contract_callbacks.contains_key(*name))
            .map(|(name, requests)| {
                let mut sent: Vec<DocType> = Vec::new();
                for r in requests {
                    let t = match (&r.sent, &r.data) {
                        (Some(t), _) => t.clone(),
                        (None, nui::Payload::Fields(f)) => DocType::Table(
                            f.iter().map(|(k, t)| TableField { key: Key::Name(k.clone()), ty: t.map_or_else(any, |t| DocType::Name(t.into())), optional: false }).collect(),
                        ),
                        // No data: the page sends an empty object.
                        (None, nui::Payload::None) => DocType::Table(Vec::new()),
                        (None, nui::Payload::Unknown) => any(),
                    };
                    if !sent.contains(&t) {
                        sent.push(t);
                    }
                }
                let data = if sent.iter().any(|t| *t == any()) || sent.is_empty() {
                    any()
                } else if sent.len() == 1 {
                    sent.remove(0)
                } else {
                    DocType::Union(sent)
                };
                let used: Vec<&nui::Request> = requests.iter().filter(|r| r.used).collect();
                let replies: Vec<&DocType> = used.iter().filter_map(|r| r.generics.get(usize::from(reply_at?)).and(r.reply.as_ref())).collect();
                let reply = if !replies.is_empty() && replies.len() == used.len() && replies.iter().all(|t| *t == replies[0]) { replies[0].clone() } else { any() };
                (name.clone(), handler(data, reply))
            }));
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The `declare` statements of the workspace, the file's own (`overlay`,
    /// its text as edited) first. A name declared twice with different types
    /// is left out: which one holds is not known.
    pub(crate) fn declared(&self, path: &Path, overlay: &FileApi) -> crate::api::Declared {
        let k = key(path);
        let resource = self.resource_of(path).map(|(i, _)| i);
        let all = std::iter::once((true, &overlay.declared)).chain(
            self.declaring
                .iter()
                .filter(|f| **f != k)
                .filter_map(|f| self.files.get(f).map(|e| (resource.is_some() && e.resource == resource, &e.api.declared))),
        );
        let mut out = crate::api::Declared::default();
        let (mut events_off, mut states_off, mut exports_off, mut globals_off) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (own_resource, d) in all {
            // A global lives in its resource's Lua state.
            for (n, t, at) in d.globals.iter().filter(|_| own_resource) {
                match out.globals.iter().find(|(o, ..)| o == n) {
                    Some((_, u, _)) if u != t => globals_off.push(n.clone()),
                    Some(_) => {}
                    None => out.globals.push((n.clone(), t.clone(), *at)),
                }
            }
            for (n, f, at) in &d.events {
                match out.events.iter().find(|(o, ..)| o == n) {
                    Some((_, g, _)) if g != f => events_off.push(n.clone()),
                    Some(_) => {}
                    None => out.events.push((n.clone(), f.clone(), *at)),
                }
            }
            for (b, n, t) in &d.states {
                match out.states.iter().find(|(ob, o, _)| ob == b && o == n) {
                    Some((.., u)) if u != t => states_off.push((b.clone(), n.clone())),
                    Some(_) => {}
                    None => out.states.push((b.clone(), n.clone(), t.clone())),
                }
            }
            for (r, n, f) in &d.exports {
                match out.exports.iter().find(|(or, o, _)| or == r && o == n) {
                    Some((.., g)) if g != f => exports_off.push((r.clone(), n.clone())),
                    Some(_) => {}
                    None => out.exports.push((r.clone(), n.clone(), f.clone())),
                }
            }
        }
        out.conflicts = events_off.iter().map(|n| format!("event {n}")).collect();
        out.conflicts.extend(states_off.iter().map(|(b, n)| format!("state {b}.{n}")));
        out.conflicts.extend(exports_off.iter().map(|(r, n)| format!("export {r}.{n}")));
        out.conflicts.extend(globals_off.iter().map(|n| format!("global {n}")));
        out.globals.retain(|(n, ..)| !globals_off.contains(n));
        out.events.retain(|(n, ..)| !events_off.contains(n));
        out.states.retain(|(b, n, _)| !states_off.iter().any(|(ob, o)| ob == b && o == n));
        out.exports.retain(|(r, n, _)| !exports_off.iter().any(|(or, o)| or == r && o == n));
        if self.info(path).side != FileSide::Server {
            out.nui_callbacks = self.nui_callbacks(path);
        }
        out
    }

    /// The `---@class`es a file may use from the resource's files, then from the
    /// resources its manifest names: those its doc comments, `aliases` and the
    /// signatures of `calls` name, with the classes their fields and parents name in turn. A name
    /// belongs to the first resource declaring it, and its declarations there
    /// are merged (as in one file). The file's own classes win over these.
    pub(crate) fn visible_classes(
        &self,
        path: &Path,
        side: Option<FileSide>,
        text: &str,
        aliases: &[(String, crate::luacats::DocType)],
        calls: &[(String, Vec<crate::luacats::FunType>)],
        globals: &[(String, crate::luacats::DocType)],
    ) -> Vec<crate::api::ClassDef> {
        let k = key(path);
        let Some(r) = self.files.get(&k).and_then(|e| e.resource) else { return Vec::new() };
        // A client file never sees what a server file declares, and the other way round.
        let side = side.unwrap_or_else(|| self.files.get(&k).map_or(FileSide::Unknown, |e| e.side));
        let resources: Vec<usize> = std::iter::once(r).chain(self.related(r)).collect();
        let mut todo: Vec<String> = Vec::new();
        // `.tlua` names types in the code itself: every word may be one (only
        // names some file declares as a class are looked up).
        let tlua = crate::is_tlua(path);
        for line in text.lines().map(str::trim_start).filter(|l| tlua || l.starts_with("---")) {
            doc_words(line, &mut todo);
        }
        for (_, t) in aliases {
            type_names(t, &mut todo);
        }
        // The types other files' functions return may be classes of a resource
        // this one does not name (an export's): `far` lets those be read there.
        let mut far: Vec<String> = Vec::new();
        for f in calls.iter().flat_map(|(_, fs)| fs) {
            type_names(&crate::luacats::DocType::Fun(Box::new(f.clone())), &mut far);
        }
        for (_, t) in globals {
            type_names(t, &mut far);
        }
        let mut todo: Vec<(String, bool)> = todo.into_iter().map(|n| (n, false)).chain(far.into_iter().map(|n| (n, true))).collect();
        if todo.is_empty() {
            return Vec::new();
        }
        // Most doc words are prose: look up only names some file declares.
        let declared: HashSet<&str> = resources
            .iter()
            .flat_map(|&res| self.resources[res].files.iter())
            .filter_map(|f| self.files.get(f))
            .flat_map(|e| e.api.classes.iter().map(|c| c.name.as_str()))
            .collect();
        let mut seen: HashSet<String> = HashSet::default();
        let mut out: Vec<crate::api::ClassDef> = Vec::new();
        while let Some((name, far)) = todo.pop() {
            if seen.contains(&name) {
                continue;
            }
            // A class none of those declares, but one other resource alone does:
            // the type an export of that resource returns, and the types its
            // fields name. Not a doc word of the file (`---@type Shop` where only
            // an unrelated resource declares `Shop`).
            let near = declared.contains(name.as_str());
            // The resource's own declaration wins; else the resources it names
            // may each declare a part of it (a library's class, fields another
            // library adds), merged.
            let homes: Vec<usize> = if near {
                match self.class_in(r, &name, side) {
                    Some(_) => vec![r],
                    None => resources[1..].iter().copied().filter(|&res| self.class_in(res, &name, side).is_some()).collect(),
                }
            } else if far {
                self.class_unique_home(&name).into_iter().collect()
            } else {
                Vec::new()
            };
            let c = homes.iter().filter_map(|&res| self.class_in(res, &name, side)).reduce(|mut have, c| {
                merge_class(&mut have, &c);
                have
            });
            let Some(c) = c else { continue };
            seen.insert(name);
            let far = far && !near;
            todo.extend(c.parents.iter().map(|p| (p.clone(), far)));
            let mut names = Vec::new();
            for f in &c.fields {
                type_names(&f.ty, &mut names);
            }
            for (key, value) in &c.indexes {
                type_names(key, &mut names);
                type_names(value, &mut names);
            }
            // The functions its files write on it (`local api = { f = function(): T end }`,
            // `function Api.f()`): what they take and return, which a call reads.
            for &res in &homes {
                self.written_member_type_names(res, &c.name, &mut names);
            }
            todo.extend(names.into_iter().map(|n| (n, far)));
            out.push(c);
        }
        out
    }

    /// The type names in the signatures of the functions a resource's files
    /// write on the values `---@class class` binds (a constructor field, a
    /// `function api.f()`, a named local function given as a field).
    fn written_member_type_names(&self, res: usize, class: &str, out: &mut Vec<String>) {
        use crate::api::{Owner, Ref};
        for e in self.resources[res].files.iter().filter_map(|f| self.files.get(f)) {
            let api = &e.api;
            let func_of = |v: &Ref| match v {
                Ref::Func(i) => api.funcs.get(*i as usize),
                Ref::Local(d) => api.defs.iter().find_map(|x| match (&x.owner, x.path.is_empty(), &x.value) {
                    (Owner::Local(o), true, Ref::Func(i)) if o == d => api.funcs.get(*i as usize),
                    _ => None,
                }),
                _ => None,
            };
            for (owner, _) in api.class_binds.iter().filter(|(_, c)| c == class) {
                for f in api.defs.iter().filter(|x| x.owner == *owner && x.path.len() == 1).filter_map(|x| func_of(&x.value)) {
                    for t in f.param_types.iter().flatten().chain(&f.returns).chain(&f.inferred_ret) {
                        type_names(t, out);
                    }
                }
            }
        }
    }

    /// A resource's `---@class name`, its declarations in every file merged.
    /// The resource whose `---@class name` a file of resource `r` sees: its
    /// own, else the first resource its manifest names that declares it.
    pub(crate) fn class_home(&self, r: usize, name: &str) -> Option<usize> {
        std::iter::once(r).chain(self.related(r)).find(|&res| {
            self.resources[res].files.iter().any(|f| self.files.get(f).is_some_and(|e| e.api.classes.iter().any(|c| c.name == name)))
        })
    }

    /// The one resource whose files declare `---@class name`; None when none
    /// or several do.
    fn class_unique_home(&self, name: &str) -> Option<usize> {
        let mut homes = self.classes.get(name)?.iter().filter_map(|f| self.files.get(f).and_then(|e| e.resource));
        let first = homes.next()?;
        homes.all(|r| r == first).then_some(first)
    }

    /// A resource's declaration of a class, merged across its files. A file on
    /// one side takes the declarations of the files it runs with when they
    /// declare the class (the same class often types each side's functions: a
    /// client file does not take a server file's fields), else every file's (a
    /// type one side declares and the other receives).
    fn class_in(&self, res: usize, name: &str, side: FileSide) -> Option<crate::api::ClassDef> {
        let dynamic = self.resources[res].manifest.dynamic;
        let visible = |other: FileSide| match side {
            FileSide::Client => other != FileSide::Server,
            FileSide::Server => other != FileSide::Client,
            FileSide::Shared | FileSide::Unknown => true,
        };
        self.class_in_files(res, name, |e| dynamic || visible(e.side)).or_else(|| self.class_in_files(res, name, |_| true))
    }

    fn class_in_files(&self, res: usize, name: &str, keep: impl Fn(&FileEntry) -> bool) -> Option<crate::api::ClassDef> {
        // The files declaring the name (`classes`), in the resource's order:
        // its declarations merge in that order.
        let files = &self.resources[res].files;
        let mut homes: Vec<(usize, &FileEntry)> = self
            .classes
            .get(name)?
            .iter()
            .filter_map(|f| self.files.get(f).filter(|e| e.resource == Some(res)).and_then(|e| Some((files.iter().position(|g| g == f)?, e))))
            .collect();
        homes.sort_by_key(|(at, _)| *at);
        let mut found: Option<crate::api::ClassDef> = None;
        for e in homes.into_iter().map(|(_, e)| e).filter(|e| keep(e)) {
            for c in e.api.classes.iter().filter(|c| c.name == name) {
                match found.as_mut() {
                    Some(have) => merge_class(have, c),
                    None => found = Some(c.clone()),
                }
            }
        }
        found
    }

    /// The resources a resource's manifest names: `dependency` entries and the
    /// resources of its `@res/file.lua` imports, in the workspace.
    pub(crate) fn related(&self, res: usize) -> Vec<usize> {
        let m = &self.resources[res].manifest;
        let imported = [&m.shared, &m.client, &m.server]
            .into_iter()
            .flatten()
            .filter_map(|p| p.strip_prefix('@'))
            .filter_map(|p| p.split('/').next());
        let mut out: Vec<usize> = Vec::new();
        for i in m.dependencies.iter().map(String::as_str).chain(imported).filter_map(|n| self.by_name.get(&n.to_lowercase()).copied()) {
            if i != res && !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }

    /// Whether a manifest imports the file (`@resource/rel`).
    fn imported(&self, resource: &str, rel: &str) -> bool {
        self.importers(resource, rel).next().is_some()
    }

    /// The resources whose scripts list `rel` of `resource` as `@resource/rel`.
    fn importers<'s>(&'s self, resource: &str, rel: &'s str) -> impl Iterator<Item = &'s Resource> + 's {
        let prefix = format!("@{}/", resource.to_lowercase());
        self.resources.iter().filter(move |r| {
            let m = &r.manifest;
            [&m.shared, &m.client, &m.server].into_iter().flatten().any(|p| {
                p.get(..prefix.len()).is_some_and(|h| h.eq_ignore_ascii_case(&prefix))
                    && p.get(prefix.len()..).is_some_and(|rest| !rest.is_empty() && crate::manifest::glob(rest, rel))
            })
        })
    }

    /// The game whose natives the file at `path` (a path or its `key`) calls.
    pub(crate) fn game_of(&self, path: &str) -> Game {
        self.files.get(&key(Path::new(path))).and_then(|e| e.resource).map_or(Game::Gta5, |r| self.resources[r].manifest.game())
    }

    /// `bridge` of the file at `path` (a path or its `key`).
    pub(crate) fn bridge_of(&self, path: &str) -> crate::manifest::NativeBridge {
        match self.files.get(&key(Path::new(path))).and_then(|e| Some((&self.resources[e.resource?], e.rel.as_str()))) {
            Some((r, rel)) => self.bridge(r, rel),
            None => crate::manifest::NativeBridge::Old,
        }
    }

    /// How the natives a file calls reach Lua: by the manifests that load it,
    /// its own and those importing it (`@res/file`), each running it in its
    /// own Lua state. A file no script list of its own names (a `files {}`
    /// module, ox_lib's `imports/`) runs in whatever resource loads it: either
    /// bridge, unless importers name it.
    fn bridge(&self, r: &Resource, rel: &str) -> crate::manifest::NativeBridge {
        use crate::manifest::NativeBridge;
        let mut modes: Vec<bool> = self.importers(&r.name, rel).map(|o| o.manifest.oal).collect();
        if r.manifest.dynamic || r.manifest.side(rel) != crate::manifest::FileSide::Unknown {
            modes.push(r.manifest.oal);
        }
        if modes.is_empty() {
            return NativeBridge::Both;
        }
        match (modes.iter().all(|m| *m), modes.iter().any(|m| *m)) {
            (true, _) => NativeBridge::Typed,
            (false, false) => NativeBridge::Old,
            (false, true) => NativeBridge::Both,
        }
    }

    /// The manifest's `@res/file` entries for a side: the globals each one
    /// defines, `None` when it is neither in the workspace nor a known file.
    fn imports(&self, r: &Resource, side: FileSide) -> Vec<Option<HashSet<String>>> {
        let m = &r.manifest;
        let lists: Vec<&Vec<String>> = match side {
            FileSide::Client => vec![&m.shared, &m.client],
            FileSide::Server => vec![&m.shared, &m.server],
            _ => vec![&m.shared, &m.client, &m.server],
        };
        lists
            .into_iter()
            .flatten()
            .filter(|p| p.starts_with('@'))
            .map(|p| {
                let lower = p.to_lowercase();
                // What the plugins know a file defines, added to what the workspace's
                // copy shows (and used alone when the resource is not here).
                let known: Option<HashSet<String>> = self.plugins.data.imports.get(&lower).cloned();
                let found = match (known, self.import_globals(p)) {
                    (Some(mut k), Some(w)) => {
                        k.extend(w);
                        Some(k)
                    }
                    (k, w) => k.or(w),
                };
                let startup = self.startup_globals(p, side);
                match found {
                    Some(mut k) => {
                        k.extend(startup);
                        Some(k)
                    }
                    None if !startup.is_empty() => Some(startup),
                    None => None,
                }
            })
            .collect()
    }

    /// The globals the files an `@res/file` entry runs at start on `side`
    /// define (`Plugin::init_runs`: ox_lib's `Class`, the tgiann-lib admin
    /// lib's modules), for the workspace's copy of the resource.
    fn startup_globals(&self, entry: &str, side: FileSide) -> HashSet<String> {
        let mut out = HashSet::default();
        let Some((res, file)) = entry[1..].split_once('/') else { return out };
        let Some(&id) = self.by_name.get(&res.to_lowercase()) else { return out };
        let rr = &self.resources[id];
        for path in crate::plugins::ALL.iter().flat_map(|p| p.init_runs(&rr.root, file, side)) {
            if let Some(e) = self.listed_file(&rr.root.join(path)).filter(|e| !e.escrow) {
                out.extend(e.globals.iter().cloned());
            }
        }
        out
    }

    /// `Plugin::init_defers`: the globals only the files an `@res/file` entry
    /// runs later define, with the global function whose call runs them.
    pub(crate) fn deferred_globals(&self, entry: &str, side: FileSide) -> Vec<(&'static str, HashSet<String>)> {
        let mut out = Vec::new();
        let Some((res, file)) = entry[1..].split_once('/') else { return out };
        let Some(&id) = self.by_name.get(&res.to_lowercase()) else { return out };
        let rr = &self.resources[id];
        let globals = |path: &str| self.listed_file(&rr.root.join(path)).filter(|e| !e.escrow).map(|e| e.globals.clone()).unwrap_or_default();
        for p in crate::plugins::ALL {
            let Some((call, later)) = p.init_defers(&rr.root, file, side) else { continue };
            let mut now = self.import_globals(entry).unwrap_or_default();
            for path in p.init_runs(&rr.root, file, side).iter().filter(|x| !later.contains(x)) {
                now.extend(globals(path));
            }
            let only: HashSet<String> = later.iter().flat_map(|x| globals(x)).filter(|g| !now.contains(g)).collect();
            if !only.is_empty() {
                out.push((call, only));
            }
        }
        out
    }

    /// The globals of the workspace's copy of an `@res/file` entry; `None` when it
    /// is missing or escrow (its globals cannot be read).
    fn import_globals(&self, entry: &str) -> Option<HashSet<String>> {
        let (res, file) = entry[1..].split_once('/')?;
        let id = *self.by_name.get(&res.to_lowercase())?;
        let rr = &self.resources[id];
        if file.contains('*') {
            // A glob over another resource: every matching file.
            let mut all = HashSet::default();
            for f in &rr.files {
                if let Some(e) = self.files.get(f)
                    && crate::manifest::glob(file, &e.rel)
                {
                    if e.escrow {
                        return None;
                    }
                    all.extend(e.globals.iter().cloned());
                }
            }
            return Some(all);
        }
        self.listed_file(&rr.root.join(file)).filter(|e| !e.escrow).map(|e| e.globals.clone())
    }

    /// The file a manifest path names: for `x.lua`, the `x.tlua` it is built
    /// from when there is one.
    fn listed_file(&self, path: &Path) -> Option<&FileEntry> {
        self.files.get(&key(path)).or_else(|| {
            let mut sources = self.tlua_sources.lock().unwrap();
            let source = sources.entry(path.to_path_buf()).or_insert_with(|| crate::tlua_source(path)).clone();
            drop(sources);
            source.and_then(|t| self.files.get(&key(&t)))
        })
    }

    /// Whether another file the file can see defines the global.
    pub fn defined_elsewhere(&self, path: &Path, name: &str) -> bool {
        self.in_other_files(path, |e| e.globals.contains(name)).unwrap_or(false)
            || self.import_defines(path, name)
    }

    /// Whether another file that shares the file's Lua state reads the global (a
    /// lowercase global used across files is meant to be global). Escrow files can
    /// read anything, so a resource with them counts as using every global.
    pub fn used_elsewhere(&self, path: &Path, name: &str) -> bool {
        let escrow = self.files.get(&key(path)).and_then(|e| e.resource).is_some_and(|id| self.resources[id].escrow);
        escrow || self.in_other_files(path, |e| e.uses.contains(name)).unwrap_or(false)
    }

    /// The columns the workspace's `.sql` files give a table: the resource's
    /// own file first, then by file, the same pick each time.
    pub(crate) fn sql_columns(&self, table: &str, res: Option<usize>) -> Option<&[crate::sql_schema::Column]> {
        let mut found = self.sql_tables.iter().filter_map(|(k, (r, ts))| ts.iter().find(|(t, _)| *t == table).map(|(_, cs)| (Some(*r) != res, k, cs))).collect::<Vec<_>>();
        found.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        found.first().map(|(_, _, cs)| cs.as_slice())
    }

    /// Every column name a `.sql` file of the workspace gives `table`: each
    /// `CREATE TABLE` of it and each `ALTER TABLE ... ADD`.
    pub(crate) fn sql_column_names(&self, table: &str) -> Vec<&str> {
        let altered = format!("{}{table}", crate::sql_schema::ALTERED);
        self.sql_tables.values().flat_map(|(_, ts)| ts.iter()).filter(|(t, _)| *t == table || *t == altered).flat_map(|(_, cs)| cs.iter().map(|c| c.name.as_str())).collect()
    }

    /// The type a file's database driver gives a column (see `sql_columns`);
    /// none for a table or column no `.sql` file declares.
    pub(crate) fn sql_column(&self, path: &Path, table: &str, column: &str) -> Option<crate::luacats::DocType> {
        let res = self.files.get(&key(path)).and_then(|e| e.resource);
        self.sql_columns(table, res)?.iter().find(|c| c.name.eq_ignore_ascii_case(column)).map(|c| c.ty.clone())
    }

    /// The file defining a global, relative to the resource, when only files no
    /// script list loads define it for a file the manifest does load (a dynamic
    /// manifest, an import or a `---@meta` file that defines it gives `None`).
    pub fn unloaded_definer(&self, path: &Path, name: &str) -> Option<String> {
        let k = key(path);
        let entry = self.files.get(&k)?;
        let r = &self.resources[entry.resource?];
        if r.manifest.dynamic || entry.side == FileSide::Unknown || self.import_defines(path, name) {
            return None;
        }
        let mut unloaded = None;
        let mut runs_own = false;
        for f in &r.files {
            let Some(e) = self.files.get(f) else { continue };
            // the asking file may be the one that loads it
            if e.side != FileSide::Unknown
                && e.runs_from.as_ref().is_some_and(|from| from.is_empty() || from.iter().any(|n| n.eq_ignore_ascii_case(&r.name)))
            {
                runs_own = true;
            }
            if *f == k || !e.globals.contains(name) {
                continue;
            }
            // A `---@meta` file declares what something else sets.
            if e.meta {
                return None;
            }
            match e.side {
                FileSide::Unknown => unloaded = unloaded.or_else(|| Some(e.rel.clone())),
                // a loaded file defines it on the asking file's side
                s if s == FileSide::Shared || entry.side == FileSide::Shared || s == entry.side => return None,
                _ => {}
            }
        }
        // A loaded file that runs the resource's own code at run time may load it.
        if runs_own { None } else { unloaded }
    }

    fn import_defines(&self, path: &Path, name: &str) -> bool {
        let Some(entry) = self.files.get(&key(path)) else { return false };
        let Some(id) = entry.resource else { return false };
        let r = &self.resources[id];
        self.imports(r, entry.side).iter().flatten().any(|g| g.contains(name))
    }

    /// Whether a file sharing a Lua state with the file (same resource and side,
    /// shared files on both; loose files outside resources with each other)
    /// matches. `None` for an unknown file.
    fn in_other_files(&self, path: &Path, pred: impl Fn(&FileEntry) -> bool) -> Option<bool> {
        let k = key(path);
        let entry = self.files.get(&k)?;
        let Some(id) = entry.resource else {
            return Some(self.files.iter().any(|(fk, e)| e.resource.is_none() && *fk != k && pred(e)));
        };
        let r = &self.resources[id];
        let side = entry.side;
        let visible = |other: FileSide| match side {
            FileSide::Client => matches!(other, FileSide::Client | FileSide::Shared | FileSide::Unknown),
            FileSide::Server => matches!(other, FileSide::Server | FileSide::Shared | FileSide::Unknown),
            FileSide::Shared | FileSide::Unknown => true,
        };
        Some(r.files.iter().any(|f| {
            *f != k
                && self.files.get(f).is_some_and(|e| {
                    pred(e) && (r.manifest.dynamic || visible(e.side))
                })
        }))
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Every known Lua file that is not escrow, for `check`.
    pub fn lua_files(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.files.values().filter(|e| !e.escrow).map(|e| e.path.clone()).collect();
        out.sort();
        out
    }

    /// The resource folder and manifest of a file, for tools that describe it.
    pub fn resource(&self, path: &Path) -> Option<(&Path, &str, &Manifest)> {
        let r = &self.resources[self.files.get(&key(path))?.resource?];
        Some((&r.root, &r.name, &r.manifest))
    }

    /// Whether a file registers exports under names it computes, or through a
    /// function that does.
    pub fn computed_exports(&self, path: &Path) -> bool {
        self.files.get(&key(path)).is_some_and(|e| e.api.dynamic_exports || !e.api.dynamic_export_calls.is_empty())
    }

    /// The globals a file defines.
    pub fn globals_of(&self, path: &Path) -> Vec<String> {
        let mut g: Vec<String> = self.files.get(&key(path)).map(|e| e.globals.iter().cloned().collect()).unwrap_or_default();
        g.sort();
        g
    }

    /// The resources the workspace's manifests import (`@ox_lib/init.lua`) or
    /// depend on (`dependencies`) that it does not hold, lower case. Server
    /// constraints such as `/onesync` are not resources.
    pub fn missing_imports(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &self.resources {
            let m = &r.manifest;
            let imports = m.client.iter().chain(&m.server).chain(&m.shared).filter_map(|s| s.strip_prefix('@')?.split('/').next());
            for name in imports.chain(m.dependencies.iter().map(String::as_str)) {
                let name = name.trim().to_lowercase();
                if name.is_empty() || name.starts_with('/') || self.by_name.contains_key(&name) || out.contains(&name) {
                    continue;
                }
                out.push(name);
            }
        }
        out
    }

    pub fn resource_count(&self) -> usize {
        self.resources.len()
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

/// A `.tlua` module's file: the source of the `.lua` its key names, next to
/// it or in the project's `src` folder.
fn module_file(root: &Path, key: &str) -> PathBuf {
    let lua = root.join(format!("{key}.lua"));
    crate::tlua_source_in(root, &lua).unwrap_or_else(|| lua.with_extension("tlua"))
}

/// A resource folder that is a `.tlua` project (`src/fxmanifest.tlua`).
fn dir_has_project(root: &Path) -> bool {
    root.join(crate::PROJECT_SRC).join("fxmanifest.tlua").is_file()
}

/// The files under a resource folder, relative with `/`, in their real case.
pub(crate) fn resource_files(root: &Path) -> Vec<String> {
    const MAX: usize = 50_000;
    fn go(root: &Path, dir: &Path, rel: &str, out: &mut Vec<String>) {
        for entry in dir_entries(dir) {
            if out.len() >= MAX {
                return;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if !matches!(name.as_str(), "node_modules" | ".git") {
                    go(root, &entry.path(), &r, out);
                }
            } else {
                // `x.tlua` builds to `x.lua`: the manifest may list it before
                // the first build.
                let built = crate::is_tlua(Path::new(&name)) && !crate::tlua_output(&entry.path()).exists();
                out.push(r.clone());
                if built {
                    // In a project, `src/a.tlua` builds to `a.lua`.
                    let lua = format!("{}lua", &r[..r.len() - 4]);
                    let project = lua.strip_prefix(&format!("{}/", crate::PROJECT_SRC)).filter(|_| dir_has_project(root));
                    out.push(project.map_or(lua.clone(), str::to_string));
                }
            }
        }
    }
    let mut out = Vec::new();
    go(root, root, "", &mut out);
    out
}

impl Workspace {
    /// A manifest's entries checked against the disk: missing scripts, a
    /// different letter case, globs matching nothing, `@res/file` imports of a
    /// workspace resource that has no such file.
    fn manifest_lints(&self, path: &Path, parse: &Parse, text: &str, config: &LintConfig) -> Vec<crate::lint::Lint> {
        use crate::manifest::EntryKind;
        let m = Manifest::parse(parse, text);
        // A project's `src/fxmanifest.tlua` names the files of the folder it builds into.
        let Some(root) = crate::manifest_name(path).parent().map(Path::to_path_buf) else { return Vec::new() };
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
                    format!("The file is `{real}`: Windows finds it, a Linux server (case-sensitive file names) does not."),
                );
                continue;
            }
            match e.kind {
                EntryKind::Files => push("fivem/manifest-no-match", e.range, format!("`{v}` matches no file of the resource.")),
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
    let mut out: Vec<crate::lint::Lint> = all.into_iter().filter(|l| crate::branch::side_at(&regions, l.range.start()).is_none()).collect();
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
    let config = &*config.for_file(parse, text);
    let info = ws.info(path);
    let defined = |n: &str| ws.defined_elsewhere(path, n);
    let used = |n: &str| ws.used_elsewhere(path, n);
    let unloaded = |n: &str| ws.unloaded_definer(path, n);
    let sql_column = |t: &str, c: &str| ws.sql_column(path, t, c);
    let methods = std::cell::RefCell::new(HashMap::default());
    let class_method = |c: &str, m: &str, call: bool| ws.class_method_cached(&methods, path, side, c, m, call, config.strict);
    let fields = std::cell::RefCell::new(HashMap::default());
    let class_field = |c: &str, f: &str| ws.class_field_cached(&fields, path, side, c, f);
    let mut aliases = ws.visible_aliases(path);
    // The file's current summary (the index may hold an older copy).
    let overlay = crate::api::file_api(parse, text, names);
    let calls = if info.manifest { Vec::new() } else { ws.ext_calls(path, side, &overlay, text, names, parse, config.strict) };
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
    let globals_only_here = if info.manifest || info.globals_unknown { Vec::new() } else { ws.globals_only_here(path, side, &overlay, &file_globals) };
    let mut declared_fields = Vec::new();
    if !info.manifest {
        let reads = crate::types::global_field_reads(parse, text, names, &file_globals, &globals);
        let (fields, declared) = ws.ext_global_fields(path, side, &overlay, &reads);
        globals.extend(fields);
        declared_fields = declared;
    }
    let declared = ws.declared(path, &overlay);
    // `.tlua` modules: the imported locals' types, and the problems of the
    // file's imports and exports.
    let tlua_imports = if parse.is_tlua() { crate::tlua_modules::imports(parse, names) } else { Vec::new() };
    let (_, modules) = if tlua_imports.is_empty() { (None, Vec::new()) } else { ws.tlua_imports(path, &tlua_imports) };
    if ws.cancelled() {
        return Vec::new();
    }
    let ImportTypes { types: import_types, classes: import_classes, type_imports, declared: imported_fields } = import_types(names, text, &tlua_imports, &modules);
    declared_fields.extend(imported_fields);
    // The classes the declarations name (`declare event 'x'(item: Item)`),
    // which a file sending or handling the event need not name, and those
    // of the imported values (a `---@class` table a module exports).
    let mut named = globals.clone();
    named.extend(import_types.iter().map(|(_, t)| (String::new(), t.clone())));
    named.extend(declared.events.iter().map(|(n, f, _)| (n.clone(), crate::luacats::DocType::Fun(Box::new(f.clone())))));
    named.extend(declared.states.iter().map(|(_, n, t)| (n.clone(), t.clone())));
    named.extend(declared.exports.iter().map(|(_, n, f)| (n.clone(), crate::luacats::DocType::Fun(Box::new(f.clone())))));
    let classes = ws.visible_classes(path, side, text, &aliases, &calls, &named);
    let far = ws.far_aliases(&aliases, &calls, &named, &classes);
    aliases.extend(far);
    if ws.cancelled() {
        return Vec::new();
    }
    let mut module_problems = Vec::new();
    if parse.is_tlua() {
        module_problems = crate::tlua_modules::problems(parse, names, &tlua_imports, &modules);
        module_problems.extend(ws.tlua_order_problems(path, text, &tlua_imports, &modules, names).into_iter().map(|(r, m)| (r, "import-order", m)));
        let locals = crate::tlua_modules::main_chunk_locals(parse, names);
        if locals > 200 {
            module_problems.push((TextRange::empty(0.into()), "too-many-locals", format!("The main chunk declares {locals} locals, over Lua's 200: import whole modules with `import * as m`.")));
        }
    }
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
        imports: &import_types,
        import_classes: &import_classes,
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
    lints.retain(|l| !(l.code == "unused-local" && type_imports.contains(&l.range)));
    let mut extra = ws.api_lints(path, parse, text, names, &overlay, config, &calls, &globals, &declared_fields, &import_types, &import_classes, side);
    if ws.cancelled() {
        return Vec::new();
    }
    extra.extend(ws.load_order_lints(path).into_iter().filter_map(|(range, message)| crate::lint::make("fivem/load-order", range, message, None, config)));
    extra.extend(module_problems.into_iter().filter_map(|(range, code, message)| crate::lint::make(code, range, message, None, config)));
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
    have.interface |= c.interface;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn exact_class_of_another_file_takes_no_new_field() {
        let root = std::env::temp_dir().join(format!("cfx-ws-exact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'types.lua', 'shop.lua', 'old.lua' }\n");
        write(&root, "app/types.tlua", "interface Shop { name: string }\n---@class (exact) Cart\n---@field n integer\nlocal Cart = {}\nCart.flag = false\n");
        // `flag` is written on the class's own table: declared.
        let tlua = "local s: Shop = { name = 'a' }\ns.price = 1\nlocal c: Cart = { n = 1 }\nc.extra = true\nc.flag = true\n";
        write(&root, "app/shop.tlua", tlua);
        let lua = "---@type Cart\nlocal c = { n = 1 }\nc.extra = true\n";
        write(&root, "app/old.lua", lua);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |rel: &str, text: &str| -> Vec<(String, String)> {
            let path = root.join(rel);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let config = LintConfig::default();
            let config = config.for_file(&p, text);
            lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "inject-field").map(|l| (text[l.range].to_string(), l.message)).collect()
        };
        let t = found("app/shop.tlua", tlua);
        assert_eq!(t.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), ["price", "extra"], "{t:?}");
        assert!(t[0].1.contains("`Shop` has no field `price`: declare it in `Shop`"), "{t:?}");
        // `.lua` keeps LuaLS's wording.
        let l = found("app/old.lua", lua);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(!l[0].1.contains("declare it in"), "{l:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn method_call_global_takes_the_class_new_gives() {
        let root = std::env::temp_dir().join(format!("cfx-ws-g1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_script 'class.lua'\n");
        write(
            &root,
            "lib/class.lua",
            "---@class OxClass\nlocal mixins = {}\n---@generic T\n---@param class T | OxClass\n---@return T\nfunction mixins.new(class, ...) return class end\n---@return OxClass\nfunction Class(name) return mixins end\n",
        );
        write(&root, "app/fxmanifest.lua", "client_scripts { 'state.lua', 'state2.lua', 'main.lua' }\n");
        write(
            &root,
            "app/state.tlua",
            "---@class Mgr : OxClass\nlocal Mgr = Class('Mgr')\nfunction Mgr:track(key: string, cb: fun(veh: number, value: any)) end\nmgr = Mgr:new()\n",
        );
        // The same class as an interface (`interface Mgr2 extends OxClass`,
        // `Class('Mgr2') as Mgr2`): `new` gives it too.
        write(
            &root,
            "app/state2.tlua",
            "interface Mgr2 extends OxClass { track: fun(self: Mgr2, key: string, cb: fun(veh: number, value: any)) }\nlocal Mgr2 = Class('Mgr2') as Mgr2\nfunction Mgr2:track(key: string, cb: fun(veh: number, value: any)) end\nmgr2 = Mgr2:new()\n",
        );
        let text = "mgr:track('k', function(veh, value) end)\nmgr2:track('k', function(veh2, value2) end)\n";
        write(&root, "app/main.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/main.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "implicit-any").map(|l| &text[l.range]).collect();
        assert!(found.is_empty(), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn global_constructor_another_file_writes_is_not_read_as_a_local_one() {
        // `Items = { ... }` looped in its file: its values are the
        // constructor's only while no other file writes the global or a field.
        let root = std::env::temp_dir().join(format!("cfx-ws-gctor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'items.lua', 'more.lua' }\n");
        let text = "Items = { bread = 'b' }\nfor _, it in pairs(Items) do\n    local n = it + 1\n    print(n)\nend\n";
        write(&root, "app/items.lua", text);
        let path = root.join("app/items.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let codes = |ws: &Workspace| -> Vec<String> { lint_file(ws, &path, &p, text, &n, &LintConfig { strict: true, ..LintConfig::default() }).into_iter().map(|l| l.code.to_string()).filter(|c| c == "type/bad-operand").collect() };
        write(&root, "app/more.lua", "print(Items)\n");
        assert_eq!(codes(&Workspace::scan(std::slice::from_ref(&root))), ["type/bad-operand"]);
        write(&root, "app/more.lua", "Items.water = 5\n");
        assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
        write(&root, "app/more.lua", "---@param k string\nlocal function add(k) Items[k] = 5 end\nadd('x')\n");
        assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
        // An escrowed file may write it.
        write(&root, "app/more.lua", "FXAP\u{1}\u{2}");
        assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn method_overload_of_another_file_takes_the_receiver_as_self() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ovl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'reg.lua', 'use.lua' }\n");
        write(
            &root,
            "app/reg.lua",
            "---@alias InvId number|string\n---@class Inv\n---@field invId InvId\n---@class ClotheInv : Inv\n---@field invId number\n\n---@class Registry\nlocal Registry = {}\nRegistry.__index = Registry\n---@overload fun(self: Registry, id: InvId, kind: \"clothe\"): ClotheInv?\n---@param id InvId\n---@param kind? string\n---@return Inv?\nfunction Registry:get(id, kind) return nil end\n---@return Registry\nfunction Registry:new() return setmetatable({}, self) end\nInvs = Registry:new()\n",
        );
        // `Invs:get(1, 'clothe')` picks the overload (its `self` is the
        // receiver), as LuaLS does; `Invs:get(1)` the function itself.
        let text = "---@param src number\nlocal function sync(src) print(src) end\nlocal a = Invs:get(1, 'clothe')\nif a then sync(a.invId) end\nlocal b = Invs:get(1)\nif b then sync(b.invId) end\n";
        write(&root, "app/use.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/use.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lines: Vec<usize> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect();
        assert_eq!(lines, [6], "{lines:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `(line, code, text)` of a file's diagnostics of `codes`, the file read
    /// with its own profile (`.tlua` strict unless `nostrict`).
    fn coded(root: &Path, rel: &str, codes: &[&str]) -> Vec<(usize, String, String)> {
        let ws = Workspace::scan(&[root.to_path_buf()]);
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        let p = crate::parse_file(&path, &text);
        let n = crate::names(&p, &text);
        let base = LintConfig::default();
        let config = base.for_file(&p, &text);
        lint_file(&ws, &path, &p, &text, &n, &config)
            .into_iter()
            .filter(|l| codes.contains(&l.code))
            .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code.to_string(), text[l.range].to_string()))
            .collect()
    }

    #[test]
    fn declared_globals() {
        let root = std::env::temp_dir().join(format!("cfx-ws-declglobal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "shop/fxmanifest.lua", "shared_script 'decl.lua'\nserver_script 'server.lua'\n");
        write(&root, "shop/decl.tlua", "interface Conf { price: integer }\ndeclare global Config: Conf\nConfig = { price = 1 }\n");
        write(&root, "shop/server.tlua", "local p: string = Config.price\nprint(Config.nope, p)\nUndeclared = 1\nConfig = 5\n");
        write(&root, "phone/fxmanifest.lua", "client_script 'client.lua'\n");
        write(&root, "phone/client.tlua", "Config = 1\n");
        let codes = ["module-global", "assign-type-mismatch", "undefined-field", "declaration-conflict"];
        let at = |l: usize, c: &str, s: &str| (l, c.to_string(), s.to_string());
        // The declared name is written and read with its type in the resource;
        // another name, or the same name in another resource, is a global.
        assert_eq!(coded(&root, "shop/decl.tlua", &codes), []);
        assert_eq!(
            coded(&root, "shop/server.tlua", &codes),
            [at(1, "assign-type-mismatch", "p: string"), at(2, "undefined-field", "nope"), at(3, "module-global", "Undeclared"), at(4, "assign-type-mismatch", "Config")]
        );
        assert_eq!(coded(&root, "phone/client.tlua", &codes), [at(1, "module-global", "Config")]);
        // Declared twice with different types: an error at both.
        write(&root, "shop/decl2.tlua", "declare global Config: string\n");
        assert_eq!(coded(&root, "shop/decl2.tlua", &codes), [at(1, "declaration-conflict", "Config")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn declared_events_states_and_exports() {
        let root = std::env::temp_dir().join(format!("cfx-ws-declare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // The declarations in the shop's shared file; another resource uses them.
        write(&root, "shop/fxmanifest.lua", "shared_script 'decl.lua'\nserver_script 'server.lua'\n");
        write(
            &root,
            "shop/decl.tlua",
            "declare event 'shop:buy'(item: string, amount: integer)\ndeclare event 'shop:open'()\ndeclare state player.job: { name: string, grade: integer }\ndeclare state global.weather: string\ndeclare export 'shop'.getPrice(item: string): number\n",
        );
        write(&root, "shop/server.tlua", "RegisterNetEvent('shop:buy', function(item, amount)\n    local n: integer = item\n    print(n, amount)\nend)\nPlayer(1).state:set('job', 5, true)\nGlobalState:set('weather', 'rain', true)\nPlayer(1).state.job = { name = 'cop', grade = 1 }\n");
        write(&root, "phone/fxmanifest.lua", "client_script 'client.lua'\nserver_script 'server.lua'\n");
        write(
            &root,
            "phone/client.lua",
            "TriggerServerEvent('shop:buy', 'apple', 2)\nTriggerServerEvent('shop:buy', 'apple', 'two')\nTriggerServerEvent('shop:buy', 'apple', 2, 3)\nTriggerServerEvent('shop:buy', 'apple')\n---@type number\nlocal w = GlobalState.weather\nprint(w, LocalPlayer.state.jobb)\nTriggerServerEvent('shop:buy', 'apple', tostring(w))\n",
        );
        write(
            &root,
            "phone/server.tlua",
            "local p = exports['shop']:getPrice(5)\nlocal g: string = Player(1).state.job.grade\nPlayer(1).state.job = 5\nTriggerClientEvent('shop:bye', -1)\nTriggerEvent('esx:playerLoaded')\nAddEventHandler('playerDropped', function() end)\nprint(p, g)\nlocal buy = 'shop:buy'\nTriggerEvent(buy, 'apple', 'x')\nlocal bye = 'shop:byee'\nTriggerEvent(bye)\n",
        );
        let codes = ["assign-type-mismatch", "param-type-mismatch", "fivem/event-argument-count", "fivem/event-argument-type", "fivem/event-missing-arguments", "undeclared-event", "implicit-any"];
        let at = |l: usize, c: &str, s: &str| (l, c.to_string(), s.to_string());
        // The handler's parameters take the declared types (no `implicit-any`);
        // `:set` and a write take the key's type.
        assert_eq!(coded(&root, "shop/server.tlua", &codes), [at(2, "assign-type-mismatch", "n: integer"), at(5, "param-type-mismatch", "5")]);
        // Triggers against the declaration, though no handler is in the
        // sender's resource, the values as a call's arguments; a declared
        // state read in a `.lua` file.
        assert_eq!(
            coded(&root, "phone/client.lua", &codes),
            [
                at(2, "param-type-mismatch", "'two'"),
                at(3, "fivem/event-argument-count", "3"),
                at(4, "fivem/event-missing-arguments", "TriggerServerEvent('shop:buy', 'apple')"),
                at(6, "assign-type-mismatch", "w"),
                at(8, "param-type-mismatch", "tostring(w)")
            ]
        );
        assert_eq!(
            coded(&root, "phone/server.tlua", &codes),
            [
                at(1, "param-type-mismatch", "5"),
                at(2, "assign-type-mismatch", "g: string"),
                at(3, "assign-type-mismatch", "Player(1).state.job"),
                at(4, "undeclared-event", "'shop:bye'"),
                // A name in a local given one string and never written again.
                at(9, "param-type-mismatch", "'x'"),
                at(11, "undeclared-event", "bye")
            ]
        );
        // A name declared twice with different types: an error at both, and
        // neither is used (the trigger is checked as undeclared, not as
        // `undeclared-event`).
        write(&root, "other/fxmanifest.lua", "shared_script 'decl.lua'\n");
        write(&root, "other/decl.tlua", "declare event 'shop:open'(x: integer)\ndeclare event 'shop:buy'(item: string, amount: integer)\n");
        write(&root, "phone/server.tlua", "TriggerEvent('shop:open', 'a')\nTriggerEvent('shop:buy', 'apple', 'x')\n");
        let conflict = ["declaration-conflict", "undeclared-event", "param-type-mismatch"];
        assert_eq!(coded(&root, "other/decl.tlua", &conflict), [at(1, "declaration-conflict", "'shop:open'")]);
        assert_eq!(coded(&root, "shop/decl.tlua", &conflict), [at(2, "declaration-conflict", "'shop:open'")]);
        assert_eq!(coded(&root, "phone/server.tlua", &conflict), [at(2, "param-type-mismatch", "'x'")]);
        std::fs::remove_dir_all(root.join("other")).unwrap();
        // A class a declaration names is seen by a sender that never names it.
        write(&root, "shop/gift.tlua", "interface Gift { id: integer, name: string }\ndeclare event 'shop:gift'(g: Gift)\n");
        write(&root, "phone/client.lua", "TriggerServerEvent('shop:gift', { id = 1 })\n");
        assert_eq!(coded(&root, "phone/client.lua", &["missing-fields"]), [at(1, "missing-fields", "{ id = 1 }")]);
        // `undeclared-event` is the strict profile's: not in `.lua`, not with
        // `nostrict`.
        write(&root, "phone/server.tlua", "---@tlua nostrict\nTriggerClientEvent('shop:bye', -1)\n");
        assert_eq!(coded(&root, "phone/server.tlua", &["undeclared-event"]), []);
        write(&root, "phone/client.lua", "TriggerServerEvent('shop:bye')\n");
        assert_eq!(coded(&root, "phone/client.lua", &["undeclared-event"]), []);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tlua_write_on_another_files_class_is_injection() {
        let root = std::env::temp_dir().join(format!("cfx-ws-tluainj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'conv.lua', 'sms.lua' }\n");
        write(&root, "app/conv.lua", "---@class Conv\n---@field rate number\nlocal Conv = {}\nreturn Conv\n");
        // A plain (not exact) class of a `.lua` file, written through a typed
        // `.tlua` parameter: `noGain` is injected, `rate` is declared.
        let text = "local function f(c: Conv)\n    c.rate = 1\n    c.noGain = true\nend\nreturn f\n";
        write(&root, "app/sms.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/sms.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "inject-field").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["noGain"], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn field_written_on_a_class_global_elsewhere_is_no_injection() {
        let root = std::env::temp_dir().join(format!("cfx-ws-clsglobal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'player.lua'\nclient_script 'client.lua'\nserver_script 'server.lua'\n");
        write(&root, "app/player.lua", "Framework = {}\n---@class Player\nFramework.Player = { Name = '' }\n");
        write(&root, "app/client.lua", "Framework.Player.Identifier = 'x'\n");
        // `Identifier` is written on `Framework.Player` (the class's own table)
        // in another file: defined, as LuaLS says; `source` is not.
        let text = "---@param p Player\nlocal function fill(p)\n    p.Identifier = 'y'\n    p.source = 1\nend\nreturn fill\n";
        write(&root, "app/server.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/server.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "inject-field").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["source"], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inline_callback_against_another_files_generic() {
        let root = std::env::temp_dir().join(format!("cfx-ws-cbgen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'lib.lua', 'a.lua' }\n");
        write(
            &root,
            "app/lib.lua",
            "---@generic Item\n---@param list Item[]\n---@param each fun(item: Item): boolean\n---@return boolean\nfunction Every(list, each) for _, v in ipairs(list) do if not each(v) then return false end end return true end\n",
        );
        // `Item` bound by the list: a callback taking `Foo` fits, one taking
        // `string` is a wrong argument.
        let text = "interface Foo { n: integer }\nlocal xs: Foo[] = {}\nEvery(xs, function(item: Foo): boolean return item.n > 0 end)\nEvery(xs, function(item: string): boolean return item ~= '' end)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let lines: Vec<usize> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect();
        assert_eq!(lines, [4], "{lines:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn flow_budget_is_per_check() {
        let root = std::env::temp_dir().join(format!("cfx-ws-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'x.lua' }\n");
        let head = "---@class P\n---@field a integer\n\n---@param p P\nlocal function f(p)\n    local v\n";
        let ws_lints = |text: &str| {
            write(&root, "app/x.lua", text);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            lint_file(&ws, &root.join("app/x.lua"), &p, text, &n, &LintConfig::default())
                .into_iter()
                .filter(|l| matches!(l.code, "undefined-field" | "flow-budget"))
                .map(|l| (l.code, text[..l.range.start().into()].lines().count()))
                .collect::<Vec<_>>()
        };
        // 400 reads, each walking back over the ones before it: more than one
        // budget in all, each within its own. The typo at the end is found.
        let many = format!("{head}{}    return p.lable\nend\nreturn f\n", "    v = p.a\n".repeat(400));
        assert_eq!(ws_lints(&many), [("undefined-field", 407)]);
        // One read walking back over more than a budget: no answer from a
        // half-followed flow, a notice there instead.
        let long = format!("{head}{}    return p.lable\nend\nreturn f\n", "    v = 1\n".repeat(25_000));
        assert_eq!(ws_lints(&long), [("flow-budget", 25_007)]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn need_check_nil_on_each_local_of_a_list() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ncnlist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'set.lua', 'a.lua' }\n");
        write(
            &root,
            "app/set.lua",
            "---@class Slot\n---@field h integer\n\n---@class Set\nlocal Set = {}\nSet.__index = Set\n---@return Set\nfunction Set:new() return setmetatable({}, self) end\n---@param hand integer\n---@return Slot|nil\nfunction Set:mySlot(hand) return nil end\n\nLinks = Set:new()\n",
        );
        // Both locals of one statement, the second read on the right of `or`
        // (LuaLS reports both).
        let text = "local r, l = Links:mySlot(1), Links:mySlot(2)\nlocal x = r.h ~= 1 or l.h ~= 2\nprint(x)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "need-check-nil").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["r", "l"], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tlua_imports_carry_their_types() {
        let root = std::env::temp_dir().join(format!("cfx-ws-imports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'utils.lua'\nshared_script 'shop.lua'\n");
        write(&root, "app/utils.tlua", "export function double(n: integer): integer return n * 2 end\nexport local NAME = 'shop'\nexport interface Item { name: string }\n");
        let text = "import { double, NAME, missing, Item } from './utils'\nlocal s: string = double(2)\nlocal n: integer = NAME\ndouble = nil\nlocal it: Item = { name = 'a' }\nprint(s, n, it)\n";
        write(&root, "app/shop.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/shop.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "import-not-found" | "readonly-import" | "undefined-global" | "unused-local" | "import-order"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(
            found,
            [("unused-local", "missing"), ("import-not-found", "missing"), ("assign-type-mismatch", "s: string"), ("assign-type-mismatch", "n: integer"), ("readonly-import", "double")]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An exported table carries the fields its module writes on it after the
    /// constructor (`function M.f`, `M.x = v`): a call through the import is
    /// checked, and a callback given to it takes its parameter types.
    #[test]
    fn tlua_imported_table_carries_the_fields_its_module_writes() {
        let root = std::env::temp_dir().join(format!("cfx-ws-import-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\n");
        write(&root, "app/a.tlua", "export local M = {\n    ---@type table<number, string>\n    names = {},\n}\n\nfunction M.each(cb: fun(x: number)): number\n    cb(1)\n    return 1\nend\nM.name = 'shop'\nfunction M.count() return 1 end\nlocal function size(): integer return 1 end\nM.size = size\n");
        let text = "import { M } from './a'\n\nlocal n: string = M.each(function(x) print(x + 1) end)\nlocal s: string = M.name\nlocal c: string = M.count()\nlocal z: string = M.size()\nlocal w: integer = M.names[1]\nlocal v: integer = M.names\nprint(n, s, c, z, w, v)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "implicit-any" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "n: string"), ("assign-type-mismatch", "c: string"), ("assign-type-mismatch", "z: string"), ("assign-type-mismatch", "w: integer"), ("assign-type-mismatch", "v: integer")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A function another resource writes on its class returns a class the
    /// calling file never names (`local api = { send = function(): Result end }`
    /// under `---@class Api`): the call still gives that class.
    #[test]
    fn far_class_member_returns_a_class_the_file_does_not_name() {
        let root = std::env::temp_dir().join(format!("cfx-ws-far-member-ret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "---@class SendResult\n---@field ok boolean\n\nlocal function named(n: number): SendResult return { ok = n > 0 } end\n\n---@class LibApi\nlocal api = {\n    inline = function(n: number): SendResult return { ok = n > 0 } end,\n    named = named,\n}\nexports('Api', function(): LibApi return api end)\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nserver_script 'a.lua'\n");
        let text = "---@param api LibApi\nlocal function f(api)\n    local a = api.inline(1)\n    local b = api.named(1)\n    local s: string = api.inline(1)\n    print(a, b, s)\nend\nf(exports['lib']:Api())\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A method a third file writes on a class's table (the global the class
    /// binds, or the module table an import names) is the class's: a value of
    /// the class calls it with its parameters and returns (LuaLS).
    #[test]
    fn class_method_written_in_a_third_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-class-third-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'gm.lua', 'gg.lua', 'gh.lua', 'm.lua', 'g.lua', 'h.lua' }\n");
        write(&root, "app/gm.lua", "---@class GMsg\nGMessenger = {}\n");
        write(&root, "app/gg.lua", "---@param owner string\n---@return number? id\nfunction GMessenger:create(owner)\n    if owner == '' then return nil end\n    return 1\nend\n");
        write(&root, "app/gh.lua", "function GMessenger:handle()\n    local id = self:create(5)\n    print(id)\nend\n");
        write(&root, "app/m.tlua", "---@class Msg\nexport local Messenger = {}\n");
        write(&root, "app/g.tlua", "import { Messenger } from './m'\n\nfunction Messenger:create(owner: string): number?\n    if owner == '' then return nil end\n    return 1\nend\n");
        write(&root, "app/h.tlua", "import { Messenger } from './m'\n\nfunction Messenger:handle()\n    local id = self:create(5)\n    print(id)\nend\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        for file in ["app/gh.lua", "app/h.tlua"] {
            let path = root.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            let p = crate::parse_file(&path, &text);
            let n = crate::names(&p, &text);
            let config = config.for_file(&p, &text);
            let found: Vec<(&str, String)> = lint_file(&ws, &path, &p, &text, &n, &config)
                .into_iter()
                .filter(|l| matches!(l.code, "no-unknown" | "param-type-mismatch"))
                .map(|l| (l.code, text[l.range].to_string()))
                .collect();
            assert_eq!(found, [("param-type-mismatch", "5".to_string())], "{file}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A documented method of another file without `---@return` whose
    /// `return` gives a value no type is read from (`return count`) gives
    /// something unknown, not nothing; one that returns nothing still gives nil.
    #[test]
    fn method_returning_a_local_without_return_doc() {
        let root = std::env::temp_dir().join(format!("cfx-ws-method-local-return-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'c.lua', 'm.lua', 'u.lua' }\n");
        write(&root, "app/c.lua", "---@class Shelf\nShelf = {}\n");
        write(&root, "app/m.lua", "---@param kind string\nfunction Shelf:stock(kind)\n    local count = #kind\n    return count\nend\n\n---@param kind string\nfunction Shelf:show(kind)\n    print(kind)\nend\n");
        write(&root, "app/u.lua", "---@param n number\n---@return number\nlocal function take(n) return n end\n\n---@type Shelf\nlocal q = Shelf\ntake(q:stock('a'))\ntake(q:show('a'))\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let path = root.join("app/u.lua");
        let text = std::fs::read_to_string(&path).unwrap();
        let p = crate::parse_file(&path, &text);
        let n = crate::names(&p, &text);
        let config = config.for_file(&p, &text);
        let found: Vec<String> = lint_file(&ws, &path, &p, &text, &n, &config).into_iter().filter(|l| l.code == "param-type-mismatch").map(|l| text[l.range].to_string()).collect();
        assert_eq!(found, ["q:show('a')"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A field another file writes on a class table with a local of its own
    /// as the value (`P.SELECT = SELECT_POST`) is what that local holds, for
    /// a global class and for an exported one; the class stays closed.
    #[test]
    fn class_field_written_from_a_local_of_another_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-class-field-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'g.lua', 'm.lua', 'r.lua', 'a.lua' }\n");
        write(&root, "app/g.lua", "local SELECT_POST = [[SELECT 1]]\nlocal PAGE = 20\n---@class Posts\nPosts = {}\nPosts.SELECT = SELECT_POST\nPosts.PAGE = PAGE\n");
        write(&root, "app/m.tlua", "local SELECT_POST = 'SELECT 1'\nlocal PAGE = 20\n\n---@class Parts\nexport local P = {}\nP.SELECT = SELECT_POST\nP.PAGE = PAGE\n");
        write(&root, "app/r.lua", "local a = Posts.SELECT .. ' x'\nlocal b = Posts.PAGE\nprint(a, b)\n");
        write(&root, "app/a.tlua", "import { P } from './m'\nlocal a = P.SELECT .. ' x'\nlocal b = P.PAGE\nprint(a, b, P.tbas)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        for (file, want) in [("app/r.lua", Vec::new()), ("app/a.tlua", vec![("undefined-field", "tbas")])] {
            let path = root.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            let p = crate::parse_file(&path, &text);
            let n = crate::names(&p, &text);
            let config = config.for_file(&p, &text);
            let found: Vec<(&str, String)> = lint_file(&ws, &path, &p, &text, &n, &config)
                .into_iter()
                .filter(|l| matches!(l.code, "no-unknown" | "undefined-field"))
                .map(|l| (l.code, text[l.range].to_string()))
                .collect();
            let want: Vec<(&str, String)> = want.into_iter().map(|(c, s)| (c, s.to_string())).collect();
            assert_eq!(found, want, "{file}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A function a module writes on its exported class (`function P.ring()`)
    /// read as a value by an importer (`local ring = P.ring`): that function,
    /// as a call of it already is.
    #[test]
    fn tlua_imported_class_member_read_as_a_value() {
        let root = std::env::temp_dir().join(format!("cfx-ws-import-member-value-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'm.lua'\nclient_script 'a.lua'\n");
        write(&root, "app/m.tlua", "---@class Parts\n---@field files table<string, table>\nexport local P = { files = {} }\n\nfunction P.ring(path: string): table\n    return { path = path }\nend\n");
        let text = "import { P } from './m'\nlocal ring = P.ring\nlocal n: number = ring('x')\nprint(n)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "n: number")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `---@type` above a field the module writes (`M.META = { ... }`): the
    /// importer reads the field with that type, as the module does.
    #[test]
    fn tlua_imported_field_keeps_its_written_type() {
        let root = std::env::temp_dir().join(format!("cfx-ws-import-typed-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\n");
        write(&root, "app/a.tlua", "---@class Meta\n---@field size number\n\nexport local M = {}\n---@type table<string, Meta>\nM.META = {\n    a = { size = 1 },\n}\n");
        let text = "import { M } from './a'\n\nlocal function f(id: string)\n    local meta = M.META[id]\n    local s: string = meta.size\n    print(s)\nend\nf('a')\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A member another resource's class gets from its table (`---@class Api`
    /// on `local api = { clip = clip }`, `function Api.f()`): read as a value
    /// and through `Api["clip"]` it is the function, as it is when called.
    #[test]
    fn tlua_far_class_member_read_as_a_value() {
        let root = std::env::temp_dir().join(format!("cfx-ws-far-member-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "local function clip(text: string): string return text end\n\n---@class LibApi\nlocal api = { clip = clip }\nfunction api.count(): integer return 1 end\n\nexports('Api', function(): LibApi return api end)\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nserver_script 'a.lua'\n");
        let text = "declare export 'lib'.Api(): LibApi\nlocal api = exports['lib']:Api()\nlocal f: LibApi[\"clip\"] = api.clip\nlocal g = api.count\nlocal a: integer = f('x')\nlocal b: string = g()\nprint(a, b)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "undefined-field"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "a: integer"), ("assign-type-mismatch", "b: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `exports[RES]` with a local given the resource name once and never
    /// assigned again is `exports['res']`: its calls are typed and checked.
    #[test]
    fn export_through_a_fixed_local_resource_name() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "interface Acc { id: integer }\nexports('GetAcc', function(id: integer): Acc return { id = id } end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local LIB = 'lib'\nlocal acc = exports[LIB]:GetAcc(1)\nlocal s: string = acc.id\nexports[LIB]:GetAcc('x')\nprint(s)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string"), ("param-type-mismatch", "'x'")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `local api = exports.res` inside a function: its calls are the
    /// resource's exports, as with the proxy in a local of the file.
    #[test]
    fn export_proxy_in_a_local_of_a_function() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-inner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "interface Acc { id: integer }\nexports('GetAcc', function(id: integer): Acc return { id = id } end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local function f()\n    local api = exports['lib']\n    local acc = api:GetAcc(1)\n    local s: string = acc.id\n    api:GetAcc('x')\n    print(s)\nend\nf()\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string"), ("param-type-mismatch", "'x'")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The same local name set once in two functions: each call is typed by
    /// its own local, not dropped as ambiguous.
    #[test]
    fn same_local_name_in_two_functions() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "interface Acc { id: integer }\nexports('GetAcc', function(id: integer): Acc return { id = id } end)\nexports('Count', function(): integer return 1 end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local function f()\n    local api = exports['lib']\n    local s: string = api:GetAcc(1).id\n    print(s)\nend\nlocal function g()\n    local api = exports['lib']\n    local b: boolean = api:Count()\n    print(b)\nend\nf()\ng()\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string"), ("assign-type-mismatch", "b: boolean")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An export's return naming an `---@alias` only its own resource
    /// declares: the caller sees the alias's type.
    #[test]
    fn alias_of_an_exporting_resource() {
        let root = std::env::temp_dir().join(format!("cfx-ws-far-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_scripts { 'types.lua', 'e.lua' }\n");
        write(&root, "lib/types.lua", "---@alias LibKey \"A\" | \"B\"\n\n---@class LibInfo\n---@field key LibKey\n");
        write(&root, "lib/e.lua", "---@return integer, LibKey|nil\nexports('Get', function() return 1, nil end)\n---@return LibInfo\nexports('Info', function() return { key = 'A' } end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local n, k = exports.lib:Get()\nprint(n, k)\nlocal c: boolean = exports.lib:Info().key\nprint(c)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "c: boolean")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `declare export` wins over the resource's code for a call through a
    /// local holding the proxy too.
    #[test]
    fn declared_export_through_a_local() {
        let root = std::env::temp_dir().join(format!("cfx-ws-declared-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "exports('Get', function(): string return 'a' end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        write(&root, "app/types.tlua", "declare export 'lib'.Get(): integer\n");
        let text = "local function f()\n    local api = exports['lib']\n    local s: string = api:Get()\n    print(s)\nend\nf()\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `exports[GetCurrentResourceName()]` and a system's name for the running
    /// resource (`cache.resource`) reach the file's own exports: a `declare
    /// export` of a JavaScript one and a Lua one.
    #[test]
    fn own_resource_exports_are_typed() {
        let root = std::env::temp_dir().join(format!("cfx-ws-own-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "server_scripts { 'e.js', 'x.lua', 'a.lua' }\n");
        write(&root, "r/e.js", "exports('getName', () => 'x');\n");
        write(&root, "r/x.tlua", "exports('count', function(): integer return 1 end)\n");
        let text = "declare export 'r'.getName(): string\n\nlocal function f()\n    local a: integer = exports[GetCurrentResourceName()]:getName()\n    local b: integer = exports[cache.resource]:getName()\n    local c: string = exports[GetCurrentResourceName()]:count()\n    local d: integer = exports['r']:getName()\n    return a, b, c, d\nend\nreturn f\n";
        write(&root, "r/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let found: Vec<usize> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
            .iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| text[..l.range.start().into()].lines().count())
            .collect();
        assert_eq!(found, [4, 5, 6, 7], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A module's export built from its own imports (a call of an imported
    /// function, `new` of an imported class table) has its type in the
    /// modules that import it; modules in an import cycle still type.
    /// `export local function` carries its signature in the module's summary,
    /// as `export function` does: a module that exports its result types it.
    #[test]
    fn tlua_export_local_function_keeps_its_signature() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-local-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        write(&root, "r/a.tlua", "export local function num(n: integer): integer\n    return n\nend\n");
        write(&root, "r/b.tlua", "import { num } from './a'\nexport local N = num(1)\n");
        let text = "import { num } from './a'\nimport { N } from './b'\n\nlocal x: string = N\nprint(x, num('s'))\n";
        write(&root, "r/c.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/c.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let found: Vec<(usize, &str)> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
            .iter()
            .filter(|l| l.code.contains("type-mismatch"))
            .map(|l| (text[..l.range.start().into()].lines().count(), l.code))
            .collect();
        assert_eq!(found, [(4, "assign-type-mismatch"), (5, "param-type-mismatch")], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A module that imports nothing is typed in its own context too: its
    /// exports follow its native bridge as its own checks do.
    #[test]
    fn a_modules_exports_follow_its_native_bridge() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_scripts { 'a.lua', 'c.lua' }\n");
        write(&root, "r/a.tlua", "export local MALE = IsPedMale(1)\n");
        let text = "import { MALE } from './a'\n\nif MALE == 1 then print(1) end\n";
        write(&root, "r/c.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/c.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).iter().filter(|l| l.code.contains("overlap")).map(|l| l.code).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, ["type/no-overlap"]);
    }

    #[test]
    fn tlua_export_from_imports_is_typed() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-imports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua', 'x.lua', 'y.lua', 'c.lua' }\n");
        write(&root, "r/a.tlua", "export function num(): integer\n    return 1\nend\n\n---@class Ctl\nexport local Ctl = {}\n\nfunction Ctl.new(): Ctl\n    return setmetatable({}, { __index = Ctl })\nend\n");
        write(&root, "r/b.tlua", "import { num, Ctl } from './a'\nexport local N = num()\nexport local C = Ctl.new()\n");
        // x and y import each other.
        write(&root, "r/x.tlua", "import { num } from './a'\nimport { Y } from './y'\nexport local X = num()\nexport local XY = Y\n");
        write(&root, "r/y.tlua", "import { X } from './x'\nexport local Y = X\n");
        let text = "import { N, C } from './b'\nimport { X } from './x'\nimport { Y } from './y'\n\nlocal n: string = N\nlocal c: string = C\nlocal x: string = X\nlocal y: string = Y\nprint(n, c, x, y)\n";
        write(&root, "r/c.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/c.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let strict = LintConfig { strict: true, ..Default::default() };
        let found: Vec<(usize, String)> = lint_file(&ws, &path, &p, text, &n, &strict)
            .iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (text[..l.range.start().into()].lines().count(), l.message.clone()))
            .collect();
        let lines: Vec<usize> = found.iter().map(|(l, _)| *l).collect();
        assert_eq!(lines, [5, 6, 7], "{found:?}");
        assert!(found[1].1.contains("`Ctl`"), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A resource's export proxy (`exports['res']`, `exports.res`) is a table.
    #[test]
    fn export_proxy_is_a_table() {
        let root = std::env::temp_dir().join(format!("cfx-ws-proxy-table-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.tlua", "exports('Get', function(): string return 'a' end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local a = exports['lib']\nlocal b = exports.lib\nprint(a, b)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "no-unknown")
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, []);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `io.readdir` is CfxLua's, and `_G.X` reads a global another file sets:
    /// neither is an undefined field of the library's `iolib` / `_G`.
    #[test]
    fn cfxlua_io_readdir_and_g_fields() {
        let root = std::env::temp_dir().join(format!("cfx-ws-readdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua' }\n");
        write(&root, "app/a.lua", "_G.SOME_SETTINGS = { KEY = 1 }\n");
        let text = "---@param path string\nlocal function list(path)\n    local dir = io.readdir(path)\n    if dir then\n        for line in dir:lines() do print(line) end\n        dir:close()\n    end\n    print(_G.SOME_SETTINGS.KEY)\nend\nlist('x')\n";
        write(&root, "app/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, []);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A `---@class` on a table built inside a function: its members are the
    /// functions it holds, as with one at the top of the file.
    #[test]
    fn class_on_a_table_built_in_a_function() {
        let root = std::env::temp_dir().join(format!("cfx-ws-inner-class-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "---@param n integer\n---@return InnerApi\nlocal function build(n)\n    ---@param x integer\n    ---@return integer\n    local function f(x) return x + n end\n    ---@class InnerApi\n    local api = { f = f }\n    return api\nend\n---@class Holder\n---@field api InnerApi\n---@type Holder\nlocal h = { api = build(1) }\n---@type string\nlocal r = h.api.f(2)\nlocal M = {}\n---@return integer\nfunction M.g() return 1 end\n---@class TopApi\nlocal top = { g = M.g }\n---@type string\nlocal s = top.g()\nprint(r, s)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "r"), ("assign-type-mismatch", "s")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A function given by name to a `fun`-typed member (`{ clip = Clip }`)
    /// is checked as one written in its place.
    #[test]
    fn tlua_named_function_in_a_fun_member_is_checked() {
        let root = std::env::temp_dir().join(format!("cfx-ws-named-fun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "interface I {\n    clip: (fun(t: string): string),\n    ok: (fun(t: string): string),\n}\nlocal function Clip(t: integer): integer return t end\nlocal function Ok(t: string): string return t end\nlocal api: I = { clip = Clip, ok = Ok }\nprint(api)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "Clip")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A local module table given where an `interface` is expected is
    /// checked by its fields (constructor, `M.f = v`, `function M:f()`), as
    /// TypeScript checks a value's shape; a computed key, or the table passed to a call
    /// (`setmetatable`, a helper that fills it), leaves it alone.
    #[test]
    fn tlua_module_table_given_for_an_interface() {
        let root = std::env::temp_dir().join(format!("cfx-ws-module-shape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "interface Api11 {\n    h: (fun(self: Api11, x: integer): integer),\n    k: integer,\n    v: string,\n}\nlocal Mod = { k = 1 }\nfunction Mod:h(x: integer): integer\n    return x + self.k\nend\nMod.v = \"s\"\nlocal c: Api11 = Mod\nlocal Bad = { k = \"x\", v = \"s\", h = function(self: Api11, x: integer): integer return x end }\nlocal d: Api11 = Bad\nlocal Other = {}\nlocal key = \"k\"\nOther[key] = 1\nlocal e: Api11 = Other\nlocal Short = {}\nfunction Short.h(self: Api11, x: integer): integer return x end\nlocal f: Api11 = Short\nlocal Base = { k = 1, v = \"s\" }\nlocal Meta = {}\nsetmetatable(Meta, { __index = Base })\nfunction Meta.h(self: Api11, x: integer): integer return x end\nlocal g: Api11 = Meta\nlocal function fill(t: { [string]: any }) t.k = 1 t.v = \"s\" end\nlocal Filled = {}\nfill(Filled)\nfunction Filled.h(self: Api11, x: integer): integer return x end\nlocal h: Api11 = Filled\nprint(c, d, e, f, g, h)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "missing-fields"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "Bad"), ("missing-fields", "Short")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `type X = typeof v` with `v` built from an imported module: another
    /// resource naming `X` (`declare export 'res'.F(): X`) sees what `v` is in
    /// the declaring file, typed with its imports.
    #[test]
    fn tlua_typeof_alias_crosses_resources() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "resa/fxmanifest.lua", "server_scripts { 'm.lua', 'a.lua' }\n");
        write(&root, "resa/m.tlua", "export local ModA = {}\nfunction ModA.f(x: integer): integer\n    return x\nend\n");
        write(&root, "resa/a.tlua", "import { ModA } from './m'\nlocal v = { a = ModA }\ntype X11 = typeof v\nexports('F', function(): X11 return v end)\n");
        write(&root, "resb/fxmanifest.lua", "server_scripts { 'b.lua' }\n");
        let text = "declare export 'resa'.F(): X11\nlocal r = exports.resa:F()\nlocal n: string = r.a.f(1)\nprint(n)\n";
        write(&root, "resb/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("resb/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "n: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `typeof api` with `api = { add = add }`: a field holding a local
    /// function is that function's signature, in the file and through an
    /// export in another resource.
    #[test]
    fn tlua_typeof_of_a_table_of_local_functions() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-fns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "resa/fxmanifest.lua", "server_script 'a.lua'\n");
        write(&root, "resa/a.tlua", "local function add(a: integer): integer return a end\nlocal name = function(id: number): string? return tostring(id) end\nlocal api = { add = add, name = name }\ntype Api14 = typeof api\nexports('Get', function(): Api14 return api end)\n");
        write(&root, "resb/fxmanifest.lua", "server_script 'b.lua'\n");
        let text = "declare export 'resa'.Get(): Api14\nlocal a: Api14 = exports.resa:Get()\na.add(\"x\")\nlocal s: string = a.name(1)\nprint(s)\n";
        write(&root, "resb/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("resb/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("param-type-mismatch", "\"x\""), ("assign-type-mismatch", "s: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `type Posts = typeof Posts` as a field type of an export's interface:
    /// a call through a global of another resource holding the export's
    /// result reaches the functions of the value the alias names.
    #[test]
    fn typeof_alias_field_reaches_the_value_through_a_global() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_scripts { 'posts.lua', 'api.lua' }\n");
        write(&root, "lib/posts.tlua", "export local Posts16 = {}\ntype Posts16 = typeof Posts16\nfunction Posts16.count(app: string): integer return #app end\n");
        write(&root, "lib/api.tlua", "import { Posts16 } from './posts'\ninterface Social16 {\n    posts: Posts16\n}\nlocal social: Social16 = { posts = Posts16 }\nexports('Social', function(): Social16 return social end)\n");
        write(&root, "user/fxmanifest.lua", "server_scripts { 'main.lua', 'use.lua' }\n");
        write(&root, "user/main.lua", "Lib16 = exports['lib']\nSocial16 = Lib16:Social()\n");
        let text = "---@type string\nlocal n = Social16.posts.count('a')\nprint(n)\n";
        write(&root, "user/use.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("user/use.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "n")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A module table's field typed by a cast (`by = {} as T` in its
    /// constructor, `M.ids = {...} as T`) is `T` in an importer, as a
    /// `---@type` above it is.
    #[test]
    fn cast_constructor_field_of_a_module_in_an_importer() {
        let root = std::env::temp_dir().join(format!("cfx-ws-cast-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'm.lua', 'b.lua' }\n");
        write(&root, "app/m.tlua", "export local S18 = {\n    by = {} as table<number, string>,\n}\nS18.ids = { a = 'x' } as table<string, string>\n");
        let text = "import { S18 } from './m'\nlocal y: number = S18.by[1]\nlocal z: number = S18.ids[\"a\"]\nlocal function f(k: string)\n    local v = S18.ids[k]\n    local w: number = S18.ids[k]\n    return v, w\nend\nprint(y, z, f)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "y: number"), ("assign-type-mismatch", "z: number"), ("assign-type-mismatch", "w: number")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Another file's function whose body returns no value gives nil:
    /// `return Log(...)` is an early exit, not a value to type; a function
    /// whose returns that file does not tell stays unknown.
    #[test]
    fn another_files_function_without_returns_gives_nil() {
        let root = std::env::temp_dir().join(format!("cfx-ws-void-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'log.lua', 'b.lua' }\n");
        write(&root, "app/log.tlua", "function Log19(...: any)\n    print(...)\nend\nfunction Get19(n: number)\n    return n\nend\n");
        let text = "local function f(x: number)\n    if x > 1 then return Log19('x') end\n    print(x)\nend\nlocal function g(x: number)\n    if x > 1 then return Get19(x) end\n    print(x)\nend\nprint(f, g)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "missing-return-type").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["g"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Another file's function with `---@overload`s: a call picks by the
    /// documented parameters, as in the function's own file; the body testing
    /// a parameter for nil does not make the function itself fit fewer
    /// arguments.
    #[test]
    fn another_files_overload_is_picked_by_documented_parameters() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ext-overload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua' }\n");
        write(&root, "app/a.lua", "---@overload fun(s: string): string[]\n---@param s string\n---@param id integer\n---@return integer?\nfunction Find22(s, id)\n    if id then return id end\n    return { s }\nend\n");
        let text = "---@type string[]\nlocal all = Find22('x')\n---@type integer?\nlocal one = Find22('x', 1)\nprint(all, one)\n";
        write(&root, "app/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let found: Vec<String> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().map(|l| format!("{} {}", l.code, &text[l.range])).collect();
        assert!(found.is_empty(), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `.tlua`'s class table (`local T = { ... } as T`): its methods are the
    /// interface's own code, as those of a table under `---@class T` are.
    #[test]
    fn tlua_private_member_is_visible_in_the_class_tables_methods() {
        let root = std::env::temp_dir().join(format!("cfx-ws-class-table-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua' }\n");
        let text = "interface Oven21 {\n    private nextId: integer\n    bake: fun(self: Oven21): integer\n}\nlocal OvenState = nil\nOvenState = { nextId = 1 } as Oven21\nfunction OvenState:bake(): integer\n    self.nextId = self.nextId + 1\n    return OvenState.nextId\nend\nOvenG21 = nil\nOvenG21 = { nextId = 1 } as Oven21\nfunction OvenG21:bake(): integer\n    return self.nextId + OvenG21.nextId\nend\nlocal OvenL = { nextId = 1 } as Oven21\nfunction OvenL:bake(): integer\n    return self.nextId\nend\nlocal function swap(o: { nextId: integer }): integer\n    o = { nextId = 2 } as Oven21\n    return o.nextId\nend\nprint(swap)\nlocal function peek(o: Oven21): integer\n    return o.nextId\nend\nprint(peek)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        // Only the reads outside the class tables' own code: a parameter given
        // a cast table is no class table.
        let outside: Vec<(&str, u32)> = text.match_indices("o.nextId").map(|(i, _)| ("invisible", (i + 2) as u32)).collect();
        // (`OvenG21` is a global class table: `module-global` too, not this test's subject.)
        let found: Vec<(&str, u32)> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code != "module-global").map(|l| (l.code, u32::from(l.range.start()))).collect();
        assert_eq!(found, outside);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A function whose body only raises (`error`) never returns: no nil
    /// for `x or Fail20()`.
    #[test]
    fn another_files_function_that_only_raises_gives_no_nil() {
        let root = std::env::temp_dir().join(format!("cfx-ws-raise-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'fail.lua', 'b.lua' }\n");
        write(&root, "app/fail.tlua", "function Fail20(why: string)\n    error(why)\nend\nfunction Each20(list: string[])\n    for _, v in ipairs(list) do\n        error(v)\n    end\nend\n");
        let text = "local function get(t: { v: { a: number }? }): number\n    local v: { a: number } = Fail20('no v')\n    return v.a + (t.v and 1 or 0)\nend\nprint(get)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<String> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().map(|l| format!("{} {}", l.code, &text[l.range])).collect();
        assert!(found.is_empty(), "{found:?}");
        // A loop that may run no time reaches the end: nil.
        let loops = "local v: { a: number } = Each20({})\nprint(v)\n";
        write(&root, "app/b.tlua", loops);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse_file(&path, loops);
        let n = crate::names(&p, loops);
        let found: Vec<&str> = lint_file(&ws, &path, &p, loops, &n, &config).into_iter().map(|l| l.code).collect();
        assert_eq!(found, ["assign-type-mismatch"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A function another file writes on a global table, read as a value
    /// (`local f = Ed.find`, `{ find = Ed.find }`): its signature.
    #[test]
    fn global_table_function_read_as_a_value() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ext-fn-value-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'ed.lua', 'a.lua' }\n");
        write(&root, "app/ed.tlua", "Ed15 = {}\nfunction Ed15.find(q: string): { id: string }[] return { { id = q } } end\n");
        let text = "local f = Ed15.find\nlocal api = { find = Ed15.find }\ntype Api15 = typeof api\nlocal c: Api15 = api\nlocal a: string = f(\"x\")\nlocal d: string = c.find(\"x\")\nprint(a, d)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "a: string"), ("assign-type-mismatch", "d: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `typeof api` with `api = { find = Ed.find }` (another file's function)
    /// read from another resource: the function's signature.
    #[test]
    fn typeof_of_another_files_function_crosses_resources() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-ext-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_scripts { 'ed.lua', 'a.lua' }\n");
        write(&root, "lib/ed.tlua", "Ed17 = {}\nfunction Ed17.find(q: string): { id: string }[] return { { id = q } } end\n");
        write(&root, "lib/a.tlua", "local api = { find = Ed17.find }\ntype Api17 = typeof api\nexports('Get', function(): Api17 return api end)\n");
        write(&root, "user/fxmanifest.lua", "server_script 'b.lua'\n");
        let text = "declare export 'lib'.Get(): Api17\nlocal f: Api17[\"find\"] = exports.lib:Get().find\nlocal d: string = f(\"x\")\nprint(d)\n";
        write(&root, "user/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("user/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "d: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `typeof M` of a module table built in steps (`function M.f()`,
    /// `M.x = v`, `function M:m()`): the fields the file writes on it by name.
    /// The shape is open: a field it lacks (`p.nope`) is not checked here
    /// (ROADMAP, open gaps).
    #[test]
    fn tlua_typeof_of_a_module_table_built_in_steps() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local Posts = { max = 2 }\nfunction Posts.count(app: string): integer return #app end\nfunction Posts:size(): integer return self.max end\nPosts.limit = 5\ntype PostsT = typeof Posts\nlocal p: PostsT = Posts\np.count(1)\nlocal s: string = p.limit\nlocal n: string = p:size()\nprint(s, n)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch" | "undefined-field" | "missing-parameter" | "redundant-parameter"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("param-type-mismatch", "1"), ("assign-type-mismatch", "s: string"), ("assign-type-mismatch", "n: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A field an importing file writes on a module's exported table
    /// (`function M.helper()` in `b.tlua`) is a field of that table there:
    /// its calls are checked, as the module's own fields are.
    #[test]
    fn importer_fields_on_a_module_table() {
        let root = std::env::temp_dir().join(format!("cfx-ws-importer-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'm.lua', 'b.lua' }\n");
        write(&root, "app/m.tlua", "export local M = {}\nfunction M.own(x: integer): integer return x end\n");
        let text = "import { M } from './m'\nfunction M.helper(x: integer): integer return x end\nlocal a: string = M.own(1)\nlocal b: string = M.helper(1)\nM.helper(1, 2)\nprint(a, b)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let mut found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "redundant-parameter"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        found.sort();
        assert_eq!(found, [("assign-type-mismatch", "a: string"), ("assign-type-mismatch", "b: string"), ("redundant-parameter", "2")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A field a client file writes on a shared module's table is that
    /// table's on the client only: a server file does not see it.
    #[test]
    fn importer_fields_keep_their_side() {
        let root = std::env::temp_dir().join(format!("cfx-ws-importer-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'm.lua'\nclient_scripts { 'c.lua', 'd.lua' }\nserver_script 's.lua'\n");
        write(&root, "app/m.tlua", "export local M = {}\n");
        write(&root, "app/c.tlua", "import { M } from './m'\nfunction M.clientOnly(a: integer) print(a) end\n");
        let call = "import { M } from './m'\nM.clientOnly(1, 2)\n";
        write(&root, "app/d.tlua", call);
        write(&root, "app/s.tlua", call);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |rel: &str| -> Vec<&'static str> {
            let path = root.join(rel);
            let p = crate::parse_file(&path, call);
            let n = crate::names(&p, call);
            let config = LintConfig::default();
            let config = config.for_file(&p, call);
            lint_file(&ws, &path, &p, call, &n, &config).into_iter().map(|l| l.code).filter(|c| *c == "redundant-parameter").collect()
        };
        assert_eq!(found("app/d.tlua"), ["redundant-parameter"]);
        assert_eq!(found("app/s.tlua"), Vec::<&str>::new());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Two files whose `typeof` aliases name each other's: each is resolved
    /// in its own file with the other's alias as written, the same whichever
    /// is typed first, and the walk ends.
    #[test]
    fn tlua_typeof_aliases_reading_each_other() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-mutual-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        write(&root, "app/a.tlua", "export local va = { n = 1 }\nlocal wa = { b = 1 as B1 }\ntype A1 = typeof wa\nexports('A', function(): A1 return wa end)\n");
        write(&root, "app/b.tlua", "export local vb = { s = 'x' }\nlocal wb = { a = 1 as A1 }\ntype B1 = typeof wb\nexports('B', function(): B1 return wb end)\n");
        let text = "local x: A1 = exports.app:A()\nlocal y: B1 = exports.app:B()\nlocal s: string = x.b\nlocal t: string = y.a\nprint(s, t)\n";
        write(&root, "app/c.tlua", text);
        let path = root.join("app/c.tlua");
        let run = || {
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let mut config = LintConfig { strict: true, ..LintConfig::default() };
            config.make_strict(false);
            let config = config.for_file(&p, text);
            let mut found: Vec<(&str, String)> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().map(|l| (l.code, text[l.range].to_string())).collect();
            found.sort();
            found
        };
        let first = run();
        for _ in 0..4 {
            assert_eq!(run(), first);
        }
        assert!(first.iter().any(|(c, r)| *c == "assign-type-mismatch" && r == "s: string"), "{first:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A class value fits an `interface` that has every field it needs
    /// (TypeScript's structural check), not one that needs another, nor one
    /// whose optional field it has with another type, nor an all-optional
    /// one it shares no field with (TypeScript's weak type check).
    #[test]
    fn tlua_class_fits_an_interface_by_its_fields() {
        let root = std::env::temp_dir().join(format!("cfx-ws-fits-interface-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "---@class Rep12\n---@field id number\n---@field reason string\n\ninterface Item12 extends Rep12 {\n    target?: string\n}\ninterface Need12 extends Rep12 {\n    extra: string\n}\n---@class Num12\n---@field id number\n---@field reason string\n---@field target number\ninterface Weak12 {\n    only?: string\n}\n---@class Ctl12\nlocal Ctl12 = {}\nfunction Ctl12:run() end\nlocal function ctl(): Ctl12 return Ctl12 end\nlocal m: Weak12 = ctl()\nprint(m)\nlocal function list(): Rep12[] return {} end\nlocal function nums(): Num12[] return {} end\nfor _, r in ipairs(list()) do\n    local a: Item12 = r\n    local b: Need12 = r\n    local w: Weak12 = r\n    print(a, b, w)\nend\nfor _, n in ipairs(nums()) do\n    local c: Item12 = n\n    print(c)\nend\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["m: Weak12", "b: Need12", "w: Weak12", "c: Item12"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `---@class (exact)` stays nominal: only an `interface` is a shape.
    #[test]
    fn exact_class_is_not_structural() {
        let root = std::env::temp_dir().join(format!("cfx-ws-exact-nominal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "---@class (exact) Box13\n---@field id number\n\n---@class Tag13\n---@field id number\n\n---@param b Box13\nlocal function take(b) print(b) end\n---@type Tag13\nlocal t = { id = 1 }\ntake(t)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "param-type-mismatch").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["t"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A value typed `I["f"]` is called as the `fun` the member is.
    #[test]
    fn tlua_indexed_type_value_is_callable() {
        let root = std::env::temp_dir().join(format!("cfx-ws-index-call-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "interface I {\n    clip: (fun(t: string): string)\n}\nlocal function make(): I return { clip = function(t: string): string return t end } end\nlocal f: I[\"clip\"] = make().clip\nlocal a: integer = f('x')\nlocal b: string? = f('x')\nf(1)\nprint(a, b)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "a: integer"), ("param-type-mismatch", "1")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A list or map written on a module table after its constructor
    /// (`M.LIST = { 'a' }`) gives `ipairs` / `pairs` its key and value types,
    /// in the module and through the import. A loop variable given straight to
    /// a typed local is not checked (a plain name is, only when a doc types
    /// it), so its methods show the type.
    #[test]
    fn tlua_loop_over_a_written_module_field() {
        let root = std::env::temp_dir().join(format!("cfx-ws-loop-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'a.lua'\nclient_script 'b.lua'\n");
        write(&root, "app/a.tlua", "export local M = {}\nM.LIST = { 'a', 'b' }\nM.MAP = { a = 'x' }\n");
        let text = "import { M } from './a'\nfor _, id in ipairs(M.LIST) do\n    local n: integer = id:upper()\n    print(n)\nend\nfor k, v in pairs(M.MAP) do\n    local a: integer = k:upper()\n    local b: boolean = v:len()\n    print(a, b)\nend\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "n: integer"), ("assign-type-mismatch", "a: integer"), ("assign-type-mismatch", "b: boolean")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A module that loads after its importer (an import cycle): reading it
    /// inside a function is fine and builds to a read through its table at
    /// that use; reading it while the file loads is `import-order`.
    #[test]
    fn module_loaded_later_is_read_through_its_table() {
        let root = std::env::temp_dir().join(format!("cfx-ws-later-module-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua' }\n");
        write(&root, "app/b.tlua", "import { useA } from './a'\nexport local B = {}\nfunction B.f(): number return 1 end\nprint(useA)\n");
        let text = "import { B } from './b'\nexport function useA(): number return B.f() end\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let lint = |text: &str| {
            let path = root.join("app/a.tlua");
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let imports = crate::tlua_modules::imports(&p, &n);
            let (_, modules) = ws.tlua_imports(&path, &imports);
            let order = ws.tlua_order_problems(&path, text, &imports, &modules, &n).len();
            (order, crate::tlua_modules::build_edits(&p, &n, "app/a", &imports, &modules))
        };
        let (order, edits) = lint(text);
        assert_eq!(order, 0);
        // The import makes the table (b has not loaded) and keeps it in a
        // local; a use reads one field of it.
        let built: Vec<&str> = edits.iter().map(|(_, s)| s.as_str()).filter(|s| s.contains("__b")).collect();
        assert_eq!(built, ["__tlua = __tlua or {} local __b = __tlua['app/b'] or {} __tlua['app/b'] = __b", "__b.B"], "{edits:?}");
        assert!(edits.iter().all(|(_, s)| !s.starts_with("local B")), "{edits:?}");
        let (order, _) = lint("import { B } from './b'\nprint(B)\n");
        assert_eq!(order, 1);
        // A local function the top-level code calls runs while the file loads.
        let (order, _) = lint("import { B } from './b'\nlocal function setup() return B.f() end\nsetup()\n");
        assert_eq!(order, 1);
        let (order, _) = lint("import { B } from './b'\nlocal function setup() return B.f() end\nCreateThread(function() setup() end)\n");
        assert_eq!(order, 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An exported table a `---@class` names is that class in importers, with
    /// the fields the class declares.
    #[test]
    fn exported_class_table_is_its_class() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-class-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        write(&root, "app/a.tlua", "---@class Parts\n---@field tabs { order: number }[]\nexport local P = { tabs = {} }\n");
        let text = "import { P } from './a'\ntable.sort(P.tabs, function(a, b) return a.order < b.order end)\nlocal x: string = P.tabs\nprint(x, P.tbas)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "implicit-any" | "undefined-field"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "x: string"), ("undefined-field", "tbas")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A method another file adds to an imported class table is the class's,
    /// as when the table is a global.
    #[test]
    fn method_added_to_an_imported_class_table() {
        let root = std::env::temp_dir().join(format!("cfx-ws-import-class-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        write(&root, "app/a.tlua", "---@class Msg\nexport local Msg = {}\nMsg.__index = Msg\nfunction Msg.new(): Msg return setmetatable({}, Msg) end\n");
        write(&root, "app/b.tlua", "import { Msg } from './a'\nfunction Msg:two(): string return 'x' end\n");
        let text = "import { Msg } from './a'\nlocal m = Msg.new()\nprint(m:two(), m:three())\n";
        write(&root, "app/c.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let lint = |rel: &str, text: &str| {
            let path = root.join(rel);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| matches!(l.code, "undefined-field" | "inject-field")).map(|l| text[l.range].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(lint("app/c.tlua", text), ["three"]);
        // Defining it there is no injection: the import is the class's table.
        assert_eq!(lint("app/b.tlua", "import { Msg } from './a'\nfunction Msg:two(): string return 'x' end\n"), Vec::<String>::new());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A module table another resource gets through an export keeps what the
    /// module writes on it: a callback given to its function takes types.
    #[test]
    fn exported_module_table_reaches_other_resources() {
        let root = std::env::temp_dir().join(format!("cfx-ws-export-module-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_scripts { 'a.lua', 'e.lua' }\n");
        write(&root, "lib/a.tlua", "interface Ad { cb: fun(x: number) }\nexport local M = {}\nfunction M.reg(ad: Ad) print(ad) end\n");
        write(&root, "lib/e.tlua", "import { M } from './a'\nexports('Get', function() return M end)\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nserver_script 's.lua'\n");
        let text = "local L = exports['lib']:Get()\nL.reg({ cb = function(x) print(x) end })\n";
        write(&root, "app/s.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "implicit-any").map(|l| &text[l.range]).collect();
        assert!(found.is_empty(), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A `.tlua` interface's `fun` member is called from another resource
    /// through a global another file sets, as a `---@class`'s `---@field` is.
    #[test]
    fn interface_member_written_by_an_importer_in_a_project() {
        // `src/` layout: the importer's module path names `src/m.tlua`.
        let root = std::env::temp_dir().join(format!("cfx-ws-project-iface-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'm.lua', 'b.lua' }\n");
        write(&root, "app/src/fxmanifest.tlua", "server_scripts { 'm.lua', 'b.lua' }\n");
        let text = "interface M50 { a: fun(): integer, b: fun(): integer }\nexport local M50 = {} as M50\nfunction M50.a(): integer return 1 end\n";
        write(&root, "app/src/m.tlua", text);
        write(&root, "app/src/b.tlua", "import { M50 } from './m'\nfunction M50.b(): integer return 2 end\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/src/m.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let found: Vec<String> = lint_file(&ws, &path, &p, text, &n, &config.for_file(&p, text)).into_iter().filter(|l| l.code == "missing-fields").map(|l| l.message).collect();
        assert!(found.is_empty(), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An edit that changes what a module's export types as reaches the
    /// modules typed with it, here through another module; edits that type
    /// it as before leave them right.
    #[test]
    fn a_body_edit_that_retypes_an_export_reaches_importers_of_importers() {
        let root = std::env::temp_dir().join(format!("cfx-ws-suspect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'b.lua', 'a.lua', 'c.lua' }\n");
        let b = "local function f() return 1 end\nexport local n = f()\n";
        write(&root, "app/b.tlua", b);
        write(&root, "app/a.tlua", "import { n } from './b'\nexport local m = n\n");
        let c = "import { m } from './a'\nlocal x: string = m\nprint(x)\n";
        write(&root, "app/c.tlua", c);
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.tlua");
        let mismatches = |ws: &Workspace| {
            let p = crate::parse_file(&path, c);
            let n = crate::names(&p, c);
            lint_file(ws, &path, &p, c, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").count()
        };
        assert_eq!(mismatches(&ws), 1);
        ws.update(&root.join("app/b.tlua"), "local function f() return 'a' end\nexport local n = f()\n");
        assert_eq!(mismatches(&ws), 0);
        // And an edit that types as before keeps them.
        ws.update(&root.join("app/b.tlua"), "local function f() return 'b' end\nexport local n = f()\n");
        assert_eq!(mismatches(&ws), 0);
        ws.update(&root.join("app/b.tlua"), b);
        assert_eq!(mismatches(&ws), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// While a module has syntax errors the modules importing it see what it
    /// exported when it last parsed; once it parses again they see the new.
    #[test]
    fn importers_see_a_broken_module_as_it_last_parsed() {
        let root = std::env::temp_dir().join(format!("cfx-ws-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'b.lua', 'a.lua', 'c.lua' }\n");
        write(&root, "app/b.tlua", "export local n = 1\n");
        write(&root, "app/a.tlua", "import { n } from './b'\nexport local m = n\n");
        let c = "import { m } from './a'\nlocal x: string = m\nprint(x)\n";
        write(&root, "app/c.tlua", c);
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.tlua");
        let b = root.join("app/b.tlua");
        let mismatches = |ws: &Workspace| {
            let p = crate::parse_file(&path, c);
            let n = crate::names(&p, c);
            lint_file(ws, &path, &p, c, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").count()
        };
        assert_eq!(mismatches(&ws), 1);
        for (text, want) in [
            ("export local n = \n", 1),
            ("export local n = 'a'\n", 0),
            ("export local n = 'a' +\n", 0),
            ("export local n = 'a'\n", 0),
            ("export local n = 1 +\n", 0),
            ("export local n = 1\n", 1),
        ] {
            ws.update(&b, text);
            assert_eq!(mismatches(&ws), want, "{text:?}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn interface_member_through_a_global_of_another_resource() {
        let root = std::env::temp_dir().join(format!("cfx-ws-iface-member-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 'a.lua'\n");
        write(&root, "lib/a.tlua", "interface Logins33 {\n    accountsOf: fun(app: string, id: number): number[],\n}\nexport local Logins33 = {} as Logins33\nfunction Logins33.accountsOf(app: string, id: number): number[]\n    print(app, id)\n    return {}\nend\ninterface Bans33 { count: fun(): integer }\nBans33 = {} as Bans33\nfunction Bans33.count(): integer return 0 end\ninterface Api33 { logins: Logins33, bans: Bans33 }\nlocal api: Api33 = { logins = Logins33, bans = Bans33 }\nexports('Get', function(): Api33 return api end)\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nserver_scripts { 'main.lua', 'use.lua' }\n");
        write(&root, "app/main.lua", "Api = exports['lib']:Get()\n");
        let text = "---@type string\nlocal a = Api.logins.accountsOf('x', 1)\n---@type string\nlocal b = Api.bans.count()\nprint(a, b)\n";
        write(&root, "app/use.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/use.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["a", "b"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A top-level local typed by what it is given (a call, a method call)
    /// carries that type to a global other files read.
    #[test]
    fn local_typed_by_its_value_reaches_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-ws-local-value-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua' }\n");
        write(
            &root,
            "app/a.tlua",
            "interface Box40 { each: fun(self: Box40, cb: fun(v: integer)), copy: fun(self: Box40): Box40 }\nlocal function make(): Box40\n    return nil as any\nend\nlocal b = make()\nB40 = b\nlocal c = b:copy()\nC40 = c\nD40 = b:copy()\n",
        );
        let text = "B40:each(function(v)\n    local s: string = v\nend)\nC40:each(function(w)\n    local s: string = w\nend)\nD40:each(function(x)\n    local s: string = x\nend)\n";
        write(&root, "app/b.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "implicit-any"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        assert_eq!(found, [("assign-type-mismatch", "s: string"), ("assign-type-mismatch", "s: string"), ("assign-type-mismatch", "s: string")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A class table (`{ ... } as I`, an ox_lib `Class('C') as I`) implements
    /// each required `fun` member of its interface somewhere in the resource:
    /// its constructor, a write on it in any file. A parent's members are its
    /// own class table's to implement.
    #[test]
    fn class_table_implements_its_interface() {
        let root = std::env::temp_dir().join(format!("cfx-ws-implements-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_script 'class.lua'\n");
        write(
            &root,
            "lib/class.lua",
            "---@class OxClass\nlocal mixins = {}\n---@generic T\n---@param class T | OxClass\n---@return T\nfunction mixins.new(class, ...) return class end\n---@return OxClass\nfunction Class(name, parent) return mixins end\n",
        );
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nshared_script '@lib/class.lua'\nserver_scripts { 'a.lua', 'b.lua' }\n");
        let a = "interface M44 { f: fun(): integer, g: fun(): integer, h?: fun(), n: integer }\nG44 = {} as M44\nfunction G44.f(): integer return 1 end\nH44 = {} as M44\nfunction H44.f(): integer return 1 end\nlocal l = { f = function(): integer return 1 end } as M44\nprint(l)\ninterface C44 extends OxClass { run: fun(self: C44), stop: fun(self: C44) }\nlocal C44 = Class('C44') as C44\nfunction C44:run() end\ninterface D44 extends C44 {}\nlocal D44 = Class('D44', C44) as D44\nprint(D44)\n";
        write(&root, "app/a.tlua", a);
        let b = "function G44.g(): integer return 2 end\n";
        write(&root, "app/b.tlua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, a);
        let n = crate::names(&p, a);
        let found: Vec<(String, &str)> = lint_file(&ws, &path, &p, a, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "missing-fields")
            .map(|l| (l.message.clone(), &a[l.range]))
            .collect();
        let m = |t: &str, f: &str| format!("Missing required fields in type `{t}`: `{f}`");
        assert_eq!(
            found,
            [(m("M44", "g"), "{} as M44"), (m("M44", "g"), "{ f = function(): integer return 1 end } as M44"), (m("C44", "stop"), "Class('C44') as C44")]
        );
        // A method written through `import * as m` (`function m.E44.g()`)
        // implements it too.
        let e = "interface E44 { f: fun(): integer, g: fun(): integer }\nexport local E44 = {} as E44\nfunction E44.f(): integer return 1 end\n";
        std::fs::write(root.join("app/e.tlua"), e).unwrap();
        std::fs::write(root.join("app/n.tlua"), "import * as m from './e'\nfunction m.E44.g(): integer return 2 end\n").unwrap();
        std::fs::write(root.join("app/fxmanifest.lua"), "dependency 'lib'\nshared_script '@lib/class.lua'\nserver_scripts { 'a.lua', 'b.lua', 'e.lua', 'n.lua' }\n").unwrap();
        let ws2 = Workspace::scan(std::slice::from_ref(&root));
        let epath = root.join("app/e.tlua");
        let ep = crate::parse_file(&epath, e);
        let en = crate::names(&ep, e);
        let got: Vec<String> = lint_file(&ws2, &epath, &ep, e, &en, &LintConfig::default()).into_iter().filter(|l| l.code == "missing-fields").map(|l| l.message).collect();
        assert!(got.is_empty(), "{got:?}");
        // Written on another module's `E44`: not this one's.
        std::fs::write(root.join("app/o.tlua"), "export local E44 = {}\n").unwrap();
        std::fs::write(root.join("app/n.tlua"), "import * as m from './o'\nfunction m.E44.g(): integer return 2 end\n").unwrap();
        std::fs::write(root.join("app/fxmanifest.lua"), "dependency 'lib'\nshared_script '@lib/class.lua'\nserver_scripts { 'a.lua', 'b.lua', 'e.lua', 'o.lua', 'n.lua' }\n").unwrap();
        let ws3 = Workspace::scan(std::slice::from_ref(&root));
        let got: Vec<String> = lint_file(&ws3, &epath, &ep, e, &en, &LintConfig::default()).into_iter().filter(|l| l.code == "missing-fields").map(|l| l.message).collect();
        assert_eq!(got, ["Missing required fields in type `E44`: `g`"]);
        // `---@tlua nostrict`: checked as the `.lua` file was, no shape check.
        let loose = format!("---@tlua nostrict\n{a}");
        let p = crate::parse_file(&path, &loose);
        let n = crate::names(&p, &loose);
        assert!(lint_file(&ws, &path, &p, &loose, &n, &LintConfig::default()).iter().all(|l| l.code != "missing-fields"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `private` / `protected` across files: a method written on the class
    /// table (`function T:m()`) is the class's own code in any file of the
    /// resource; any other read of the field is `invisible`, in the file
    /// declaring the class and in another (`.tlua` interface, `.lua` class).
    #[test]
    fn private_field_read_in_another_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-invisible-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua', 'd.lua' }\n");
        let a = "interface Acc45 { private n: integer, protected m: integer, get: fun(self: Acc45): integer, peek: fun(self: Acc45): integer }\nAcc45 = { n = 0, m = 0 } as Acc45\nfunction Acc45:get(): integer return self.n end\nlocal function f(x: Acc45) print(x.n) end\nprint(f)\n";
        write(&root, "app/a.tlua", a);
        let b = "function Acc45:peek(): integer return self.n + self.m end\nlocal function g(x: Acc45) print(x.n, x.m, x:get()) end\nprint(g)\n";
        write(&root, "app/b.tlua", b);
        let c = "---@class Pv46\n---@field private s integer\nPv46 = { s = 1 }\nfunction Pv46:own() return self.s end\n";
        write(&root, "app/c.lua", c);
        let d = "function Pv46:more() return self.s end\n---@param p Pv46\nlocal function h(p) return p.s end\nprint(h)\n";
        write(&root, "app/d.lua", d);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<String> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "invisible").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(found("a.tlua", a), ["n"]);
        assert_eq!(found("b.tlua", b), ["n", "m"]);
        assert_eq!(found("c.lua", c), Vec::<String>::new());
        assert_eq!(found("d.lua", d), ["s"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `invisible` on the shapes class tables take: an ox_lib `Class('C') as
    /// C` (its methods read a private member, a child's `self:super()` a
    /// protected one, a child's read of the parent's private member is not
    /// its code), an exported one written in the file importing it, and a
    /// library's class table the resource extends.
    #[test]
    fn private_field_on_class_tables_of_every_shape() {
        let root = std::env::temp_dir().join(format!("cfx-ws-invisible-shapes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_scripts { 'class.lua', 'base.lua' }\n");
        write(
            &root,
            "lib/class.lua",
            "---@class OxClass\n---@field protected super? fun(self: OxClass, ...: any)\nlocal mixins = {}\n---@return OxClass\nfunction Class(name, parent) return mixins end\n",
        );
        write(&root, "lib/base.lua", "---@class Base50\n---@field private q integer\nBase50 = { q = 1 }\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nshared_scripts { '@lib/class.lua', '@lib/base.lua' }\nserver_scripts { 'e.lua', 'f.lua' }\n");
        let e = "interface Pr49 extends OxClass { private k: integer, run: fun(self: Pr49): integer, more: fun(self: Pr49): integer }\nexport local Pr49 = Class('Pr49') as Pr49\nfunction Pr49:run(): integer return self.k end\ninterface Ch49 extends Pr49 { go: fun(self: Ch49): integer }\nlocal Ch49 = Class('Ch49', Pr49) as Ch49\nfunction Ch49:go(): integer self:super() return self.k end\nfunction Base50:extra() return self.q end\n";
        write(&root, "app/e.tlua", e);
        let f = "import { Pr49 } from './e'\nfunction Pr49:more(): integer return self.k end\nlocal function z(p: Pr49): integer return p.k end\nprint(z)\n";
        write(&root, "app/f.tlua", f);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<String> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "invisible").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(found("e.tlua", e), ["k"]);
        assert_eq!(found("f.tlua", f), ["k"]);
        // A field a subclass's table writes is the subclass's own, as in
        // LuaLS (its definition hides the parent's private one): in the file
        // and where another file of the resource reads it.
        let g = "---@class Sub53 : Base50\nSub53 = {}\nSub53.q = 2\nprint(Sub53.q)\n---@type Base50\nlocal b\nprint(b.q)\n";
        let h = "print(Sub53.q)\n---@type Sub53\nlocal s\nprint(s.q)\n";
        std::fs::write(root.join("app/g.lua"), g).unwrap();
        std::fs::write(root.join("app/h.lua"), h).unwrap();
        std::fs::write(root.join("app/fxmanifest.lua"), "dependency 'lib'\nshared_scripts { '@lib/class.lua', '@lib/base.lua' }\nserver_scripts { 'e.lua', 'f.lua', 'g.lua', 'h.lua' }\n").unwrap();
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<String> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "invisible").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(found("g.lua", g), ["q"]);
        assert_eq!(found("h.lua", h), Vec::<String>::new());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `p: MT` with `type MT = typeof M` is checked as `p: typeof M`: a key
    /// the table does not have is `undefined-field`. A table code gives keys
    /// no name shows (`C[k] = v`, `setmetatable`, `rawset`) reads any key.
    #[test]
    fn typeof_alias_shape_is_closed() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.tlua', 'b.tlua' }\n");
        // A key another file writes by name on a global table read through `typeof`.
        write(&root, "app/b.tlua", "G.later = 2\n");
        let a = "G = { a = 1 }\ntype GT = typeof G\nlocal function g(x: GT): integer return x.later end\ntype K = keyof typeof M\nlocal key: K = 'nope4'\nprint(g, key)\nlocal M = {}\nM.x = 1\nfunction M.f(): integer return 1 end\ntype MT = typeof M\nlocal function use(p: MT, q: typeof M): integer return p.nope1 + q.nope2 + p.x + p.f() end\nlocal k = 'dyn'\nlocal C = { a = 1 }\nC[k] = 2\ntype CT = typeof C\nlocal S = { a = 1 }\nsetmetatable(S, { __index = function() return 1 end })\ntype ST = typeof S\nlocal W = { a = 1 }\nrawset(W, k, 1)\nlocal function mixin(t: table): nil print(t) end\nlocal X = { a = 1 }\nmixin(X)\nlocal function open(c: CT, s: ST, w: typeof W, x: typeof X): integer return c.dyn + s.other + w.dyn + c.a + x.base end\nlocal Y = { a = 1 }\nprint(setmetatable({}, Y), json.encode(Y))\nlocal function shut(y: typeof Y): integer return y.nope3 end\nprint(use, open, shut)\n";
        write(&root, "app/a.tlua", a);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, a);
        let n = crate::names(&p, a);
        let got: Vec<&str> = lint_file(&ws, &path, &p, a, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "undefined-field").map(|l| &a[l.range]).collect();
        assert_eq!(got, ["nope1", "nope2", "nope3"]);
        // An alias of another operator (`keyof`) opens too.
        let mismatch: Vec<&str> = lint_file(&ws, &path, &p, a, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| &a[l.range]).collect();
        assert_eq!(mismatch, ["key: K"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A folder's files are taken in name order, as Windows lists them.
    #[test]
    fn files_are_walked_in_name_order() {
        let root = std::env::temp_dir().join(format!("cfx-ws-walk-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for f in ["r/B.lua", "r/a_b.lua", "r/sub/x.lua", "r/ab.lua", "r/fxmanifest.lua", "r/a.lua", "r/sub-a/y.lua", "r/straße.lua", "r/strasse2.lua"] {
            write(&root, f, "");
        }
        let (mut manifests, mut lua, mut sql, mut pages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        walk(&root, &mut manifests, &mut lua, &mut sql, &mut pages);
        let got: Vec<String> = lua.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
        // `ß` has no one-letter upper case: it stays, after the ASCII letters.
        assert_eq!(got, ["r/a.lua", "r/ab.lua", "r/a_b.lua", "r/B.lua", "r/fxmanifest.lua", "r/strasse2.lua", "r/straße.lua", "r/sub/x.lua", "r/sub-a/y.lua"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A global another file sets from a call (`G5 = mk()`, an export
    /// `exports.lib:Social()`, through a global holding the exports `Lib =
    /// exports.lib`): every write gives a class, so other files read it as
    /// that class (LuaLS for the local function; it does not know exports).
    /// A global some write gives another value stays untyped.
    #[test]
    fn global_set_from_a_call_in_another_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-call-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_scripts { 's.lua' }\n");
        write(&root, "lib/s.lua", "---@class SocialApi\n---@field count integer\nlocal api = { count = 1 }\n---@return SocialApi\nlocal function Social() return api end\nexports('Social', Social)\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nserver_scripts { 'a.lua', 'c.lua', 'b.lua', 'e.lua', 'f.lua' }\n");
        write(
            &root,
            "app/a.lua",
            "---@return SocialApi\nlocal function mk() return { count = 1 } end\nG5 = mk()\nMixed = mk()\nSocial3 = exports.lib:Social()\nLib = exports.lib\nSocial = Lib:Social()\nOpen = mk()\nUnknown = mk()\n",
        );
        write(&root, "app/c.lua", "Mixed = 5\nOpen = {}\nUnknown = Lib:Other()\n");
        let b = "print(G5.nope, Social3.nope, Social.nope, Mixed.nope, G5.count)\n";
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.lua");
        let p = crate::parse_file(&path, b);
        let n = crate::names(&p, b);
        let got: Vec<String> = lint_file(&ws, &path, &p, b, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| b[..usize::from(l.range.start())].rsplit(['(', ' ']).next().unwrap_or_default().trim_end_matches('.').to_string())
            .collect();
        // `Mixed` is `SocialApi|integer`: no field on either.
        assert_eq!(got, ["G5", "Social3", "Social", "Mixed"]);
        let overlay = crate::api::file_api(&p, b, &n);
        // `Open` and `Unknown` have one write that gives no class (a table,
        // an unknown export): untyped.
        let globals = ws.ext_globals(&path, None, &overlay, &["G5".to_string(), "Mixed".to_string(), "Lib".to_string(), "Open".to_string(), "Unknown".to_string()]);
        let view: Vec<(String, String)> = globals.iter().map(|(g, t)| (g.clone(), crate::luacats::view(t))).collect();
        assert_eq!(view, [("G5".to_string(), "SocialApi".to_string()), ("Mixed".to_string(), "SocialApi|integer".to_string())]);
        // A file that writes the global itself reads its own value (one
        // bridge file of several loaded at run time): no other file's call
        // joins it, under `cfx.strict` either.
        write(&root, "app/f.lua", "---@class BrB\n---@field items table\nlocal BrB = {}\n---@return BrB\nfunction BrB.new() return setmetatable({}, { __index = BrB }) end\nActive = BrB.new()\n");
        let e = "---@class BrA\n---@field inventories table\nlocal BrA = {}\n---@return BrA\nfunction BrA.new() return setmetatable({}, { __index = BrA }) end\nActive = BrA.new()\nRegisterNetEvent('x', function() Active.inventories.x = 1 end)\n";
        write(&root, "app/e.lua", e);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/e.lua");
        let p = crate::parse_file(&path, e);
        let n = crate::names(&p, e);
        let strict = LintConfig { strict: true, ..LintConfig::default() };
        let got: Vec<String> = lint_file(&ws, &path, &p, e, &n, &strict).into_iter().filter(|l| l.code == "undefined-field").map(|l| l.message).collect();
        assert!(got.is_empty(), "{got:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A field a `---@type` or a cast declares on a table that is no class
    /// (`L.list = {} as Item[]`, `---@type Item[]` above `G.list = {}`):
    /// another write of it is checked against that type, in the file and,
    /// for a global, in the other files of the resource (LuaLS checks a
    /// local's).
    #[test]
    fn write_to_a_declared_field_of_a_plain_table() {
        let root = std::env::temp_dir().join(format!("cfx-ws-declared-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        let a = "interface Item { n: integer }\nG = {}\nG.list = {} as Item[]\nG.list = 5\nlocal L = {}\nL.list = {} as Item[]\nL.list = 'x'\nL.list = {}\nlocal M = {}\nM.list = 'y'\nprint(L, M)\n";
        write(&root, "app/a.tlua", a);
        let b = "G.list = true\nG.other = 1\n";
        write(&root, "app/b.tlua", b);
        let c = "---@class Thing\n---@field n integer\nlocal Thing = {}\nlocal T = {}\n---@type Thing[]\nT.list = {}\nT.list = 'z'\nprint(T, Thing)\n";
        write(&root, "app/c.lua", c);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<(String, String)> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| (text[l.range].to_string(), l.message)).collect()
        };
        assert_eq!(
            found("a.tlua", a),
            [
                ("G.list".to_string(), "Cannot assign `integer` to `Item[]`.".to_string()),
                ("L.list".to_string(), "Cannot assign `string` to `Item[]`.".to_string())
            ]
        );
        assert_eq!(found("b.tlua", b), [("G.list".to_string(), "Cannot assign `boolean` to `Item[]`.".to_string())]);
        assert_eq!(found("c.lua", c), [("T.list".to_string(), "Cannot assign `string` to `Thing[]`.".to_string())]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// inject-field on a union of classes: a field no member has, unless a
    /// member is `table` / `any` (LuaLS's `skipCheckClass`); a primitive
    /// member has no fields. The message names the union, as LuaLS.
    #[test]
    fn inject_field_on_a_union_of_classes() {
        let root = std::env::temp_dir().join(format!("cfx-ws-union-inject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua' }\n");
        let src = "---@class A1\n---@field x integer\n---@class L1\n---@field y integer\n\n---@param a A1|L1\n---@param b A1|L1\n---@param c A1|table\n---@param d A1|any\n---@param s A1|string\n---@param n A1|L1|nil\nlocal function f(a, b, c, d, s, n)\n    a.za = 1\n    b.x = 2\n    c.zc = 1\n    d.zd = 1\n    s.zs = 1\n    n.zn = 1\nend\nf({ x = 1 }, { x = 1 }, {}, 1, 's', nil)\n";
        write(&root, "app/a.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.lua");
        let p = crate::parse_file(&path, src);
        let n = crate::names(&p, src);
        let got: Vec<(String, String)> = lint_file(&ws, &path, &p, src, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "inject-field").map(|l| (src[l.range].to_string(), l.message)).collect();
        let names: Vec<&str> = got.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(names, ["za", "zs", "zn"], "{got:?}");
        assert_eq!(got[0].1, "Fields cannot be injected into the reference of `A1|L1` for `za`. To do so, use `---@class` for `a`.");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A class table on a path (`lib.ped = lib.class('Ped')` under `---@class
    /// Ped : OxClass`): its own code reads the parent's protected members
    /// (`lib.ped.__name`), as LuaLS's `getDefinedClass` on the path; a value
    /// only typed as the class does not.
    #[test]
    fn protected_field_on_path_class_tables() {
        let root = std::env::temp_dir().join(format!("cfx-ws-invisible-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'class.lua', 'cls.lua' }\nclient_scripts { 'foo.lua' }\n");
        write(
            &root,
            "app/class.lua",
            "---@class OxClass\n---@field protected __name string\n---@field protected super? fun(self: OxClass, ...: any)\nlocal mixins = {}\nlib = {}\n---@return OxClass\nfunction lib.class(name, parent) return mixins end\n",
        );
        let cls = "---@class Ped : OxClass\nlib.ped = lib.class('Ped')\nlib.ped.type = lib.ped.__name\n";
        write(&root, "app/cls.lua", cls);
        let foo = "---@type Ped\nlocal x\nprint(x.__name)\n";
        write(&root, "app/foo.lua", foo);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<String> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "invisible").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(found("cls.lua", cls), Vec::<String>::new());
        assert_eq!(found("foo.lua", foo), ["__name"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A class table another file casts to an interface leaves the findings
    /// of the interface's own file as they are. A field written on it is
    /// `inject-field` there and defines nothing: a read of it elsewhere is
    /// `undefined-field`.
    #[test]
    fn cast_table_of_another_file_keeps_the_interface_closed() {
        let root = std::env::temp_dir().join(format!("cfx-ws-cast-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        let a = "interface I35 { private p: integer, n: integer }\nlocal function f(x: I35)\n    print(x.p, x.nn)\nend\nprint(f)\nH35 = { n = 3 } as I35\nH35.more = 1\n";
        write(&root, "app/a.tlua", a);
        let b = "local v = { n = 1 } as I35\nG35 = { n = 2 } as I35\nG35.extra = 1\nprint(v)\n";
        write(&root, "app/b.tlua", b);
        let c = "print(G35.extra, H35.more)\n";
        write(&root, "app/c.tlua", c);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str, text: &str| -> Vec<(String, String)> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
                .into_iter()
                .filter(|l| matches!(l.code, "invisible" | "undefined-field" | "inject-field"))
                .map(|l| (l.code.to_string(), text[l.range].to_string()))
                .collect()
        };
        let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
        assert_eq!(found("a.tlua", a), [pair("invisible", "p"), pair("undefined-field", "nn"), pair("inject-field", "more")]);
        assert_eq!(found("b.tlua", b), [pair("inject-field", "extra")]);
        assert_eq!(found("c.tlua", c), [pair("undefined-field", "extra"), pair("undefined-field", "more")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A write on the table a `---@class` binds stays a definition when an
    /// `interface` of the same name adds members to the class (the class is
    /// open, as in LuaLS); on an interface's own class table it is an injection.
    #[test]
    fn interface_merged_with_a_class_stays_open() {
        let root = std::env::temp_dir().join(format!("cfx-ws-iface-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua', 'd.lua' }\n");
        write(&root, "app/a.lua", "---@class Panel34\nPanel34G = {}\n");
        // A `---@class` above a cast table: the comment's open class.
        write(&root, "app/d.tlua", "---@class Desk34\nDesk34G = {} as Desk34\nlocal t = {} as table\nprint(t)\n");
        write(&root, "app/b.tlua", "interface Panel34 { tools: integer }\ninterface Shut34 { n: integer }\nShut34G = { n = 1 } as Shut34\n");
        let text = "Panel34G.isAdmin = 1\nShut34G.extra = 1\nDesk34G.open = 1\n";
        write(&root, "app/c.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "inject-field").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["extra"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A value of a class another file binds to a local takes the class's
    /// functions written there with `.` as well as its `:` methods.
    #[test]
    fn dot_functions_of_a_class_of_another_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-dot-class-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\n");
        write(&root, "app/a.lua", "---@class C\nlocal C = {}\n---@return number\nfunction C.get() return 1 end\n---@return number\nfunction C:name() return 2 end\nreturn C\n");
        let text = "---@param x C\nlocal function f(x)\n    ---@type string\n    local s = x.get()\n    ---@type string\n    local t = x:name()\n    print(s, t)\nend\nprint(f)\n";
        write(&root, "app/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/b.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| &text[l.range]).collect();
        assert_eq!(found.len(), 2, "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A global's fields come from the files that define them, kept up to
    /// date as a file changes or goes.
    #[test]
    fn global_fields_follow_the_files_that_define_them() {
        let root = std::env::temp_dir().join(format!("cfx-ws-owners-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'\nshared_script 'b.lua'\nshared_script 'c.lua'\nshared_script 'd.lua'\n");
        write(&root, "app/a.lua", "Shop = {}\nfunction Shop.buy() return 1 end\n");
        write(&root, "app/b.lua", "function Shop.sell() return 2 end\n");
        write(&root, "app/c.lua", "print(Shop)\n");
        write(&root, "app/d.lua", "print(1)\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let c = root.join("app/c.lua");
        let fields = |ws: &Workspace| -> Vec<String> {
            ws.api_members(&c, None, &crate::api::Ref::Global("Shop".into()), &[]).into_iter().map(|m| m.name).collect()
        };
        assert_eq!(fields(&ws), ["buy", "sell"]);
        ws.update(&root.join("app/a.lua"), "Shop = {}\nfunction Shop.rent() return 1 end\n");
        assert_eq!(fields(&ws), ["rent", "sell"]);
        ws.remove(&root.join("app/b.lua"));
        assert_eq!(fields(&ws), ["rent"]);
        // A file that starts to define one.
        ws.update(&root.join("app/d.lua"), "function Shop.lend() return 3 end\n");
        assert_eq!(fields(&ws), ["lend", "rent"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Windows: an editor that opens `utils.tlua` as `UTILS.tlua` does not
    /// rename the module (imports of `./utils` still find it).
    #[cfg(windows)]
    #[test]
    fn a_module_opened_in_another_case_keeps_its_name() {
        let root = std::env::temp_dir().join(format!("cfx-ws-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'utils.lua'\nshared_script 'shop.lua'\n");
        let utils = "export function double(n: integer): integer return n * 2 end\n";
        write(&root, "app/utils.tlua", utils);
        let text = "import { double } from './utils'\nprint(double(2))\n";
        write(&root, "app/shop.tlua", text);
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        ws.update(&root.join("app/UTILS.tlua"), utils);
        let path = root.join("app/shop.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "import-not-found").map(|l| &text[l.range]).collect();
        assert!(found.is_empty(), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn expect_error_silences_the_next_line() {
        let root = std::env::temp_dir().join(format!("cfx-ws-expect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.tlua'\n");
        let text = "---@diagnostic expect-error\nlocal a: integer = 'x'\n---@diagnostic expect-error: undefined-global\nlocal b: integer = 'y'\n---@diagnostic expect-error\nlocal c: integer = 1\nprint(a, b, c)\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.tlua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let config = config.for_file(&p, text);
        let found: Vec<(&str, &str, crate::lint::Severity)> = lint_file(&ws, &path, &p, text, &n, &config)
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "unused-expect-error"))
            .map(|l| (l.code, &text[l.range], l.severity))
            .collect();
        // The first is silenced; the second names another code, so its line
        // keeps the error and the directive has nothing to do; the third's line
        // is fine.
        let e = crate::lint::Severity::Error;
        assert_eq!(
            found,
            [
                ("unused-expect-error", "---@diagnostic expect-error: undefined-global", e),
                ("assign-type-mismatch", "b: integer", e),
                ("unused-expect-error", "---@diagnostic expect-error", e)
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tlua_files_stand_for_the_lua_they_build_to() {
        let root = std::env::temp_dir().join(format!("cfx-ws-tlua-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'shared.lua'\nclient_script 'client.lua'\n");
        // shared.tlua is built (shared.lua next to it); client.tlua is not yet.
        write(&root, "app/shared.tlua", "Shared = {}\nfunction Shared.price(item: string): number return 1 end\n");
        write(&root, "app/shared.lua", "Shared = {}\nfunction Shared.price(item) return 1 end\n-- built from shared.tlua by cfx-lua-ls\n");
        write(&root, "app/client.tlua", "local p: number = Shared.price('bread')\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let files: Vec<String> = ws.lua_files().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        // The built shared.lua is not indexed: its definitions would count twice.
        assert_eq!(files, ["client.tlua", "fxmanifest.lua", "shared.tlua"]);
        let client = root.join("app/client.tlua");
        let info = ws.info(&client);
        assert!(info.loaded);
        assert_eq!(info.side, FileSide::Client);
        assert!(ws.defined_elsewhere(&client, "Shared"));
        // The manifest's client.lua is there once client.tlua is built.
        let manifest = root.join("app/fxmanifest.lua");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let lints = ws.manifest_lints(&manifest, &crate::parse(&text), &text, &LintConfig::default());
        assert!(lints.iter().all(|l| l.code != "fivem/manifest-missing-file"), "{:?}", lints.iter().map(|l| &l.message).collect::<Vec<_>>());
        // Opening the built file does not index it either.
        assert!(!ws.update(&root.join("app/shared.lua"), "Other = 1\n"));
        assert!(!ws.defined_elsewhere(&client, "Other"));
        // A `.tlua` written next to an indexed `.lua` takes its place, and gives
        // it back when deleted.
        write(&root, "app/more.lua", "More = 1\n");
        write(&root, "app/fxmanifest.lua", "shared_script 'shared.lua'\nclient_scripts { 'client.lua', 'more.lua' }\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        assert!(ws.defined_elsewhere(&client, "More"));
        write(&root, "app/more.tlua", "MoreTyped = 1\n");
        assert!(ws.update(&root.join("app/more.tlua"), "MoreTyped = 1\n"));
        assert!(!ws.defined_elsewhere(&client, "More") && ws.defined_elsewhere(&client, "MoreTyped"));
        std::fs::remove_file(root.join("app/more.tlua")).unwrap();
        assert!(ws.remove(&root.join("app/more.tlua")));
        assert!(ws.defined_elsewhere(&client, "More") && !ws.defined_elsewhere(&client, "MoreTyped"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tlua_inline_types_are_checked() {
        let root = std::env::temp_dir().join(format!("cfx-ws-tlua-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'types.lua', 'client.lua' }\n");
        // An interface of another file of the resource.
        write(&root, "app/types.tlua", "interface Item { name: string, price: number }\ntype Id = string | integer\n");
        let code = [
            "local function buy(item: string, amount: integer): boolean return #item > amount end",
            "local n: string = buy('water', 1)",
            "buy('bread', 'two')",
            "RegisterNetEvent('shop:buy', function(item: Item, id: Id) print(item.nam, id) end)",
            "table.sort({}, function(a: Item, b: Item): boolean return a.price end)",
            "local function each(f: fun(i: Item)) f({ name = 'a', price = 1 }) end",
            "each(function(i) print(i.cost) end)",
            "local function price(item: Item): number if item.name == '' then return 'free' end end",
            "print(n, price)",
            "local it = json.decode('{}') as Item",
            "local bad: Iten = it",
            "print(it.nmae, bad)",
        ];
        write(&root, "app/client.tlua", &(code.join("\n") + "\n"));
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let client = root.join("app/client.tlua");
        let text = std::fs::read_to_string(&client).unwrap();
        let p = crate::parse_file(&client, &text);
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        let n = crate::names(&p, &text);
        let lints = lint_file(&ws, &client, &p, &text, &n, &LintConfig::default());
        let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
        let mut found: Vec<(usize, &str)> = lints.iter().filter(|l| l.severity <= crate::lint::Severity::Warning).map(|l| (line(l), l.code)).collect();
        found.sort();
        assert_eq!(
            found,
            [
                (2, "assign-type-mismatch"),
                (3, "param-type-mismatch"),
                (4, "undefined-field"),
                (5, "return-type-mismatch"),
                (7, "undefined-field"),
                (8, "missing-return"),
                (8, "return-type-mismatch"),
                (11, "undefined-doc-name"),
                (12, "undefined-field"),
            ],
            "{:?}",
            lints.iter().map(|l| (line(l), l.code, &l.message)).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tlua_migrated_files_lint_as_their_lua_did() {
        // What `cfx-lua-ls migrate` writes (a `---@tlua` line above `---@meta`,
        // a backtick generic) and a `<T>` list a comment line names.
        let root = std::env::temp_dir().join(format!("cfx-ws-tlua-migrated-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'meta.lua', 'client.lua' }\n");
        write(&root, "app/meta.tlua", "---@tlua nostrict\n---@meta\nlocal function stub(data: string): number end\nreturn stub\n");
        let code = "---@tlua nostrict\n---@param x T the value\nfunction id<T>(x): T return x end\nfunction make<T>(name: `T`): T return name end\nprint(id(1), make('a'))\n";
        write(&root, "app/client.tlua", code);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        for f in ["app/meta.tlua", "app/client.tlua"] {
            let path = root.join(f);
            let text = std::fs::read_to_string(&path).unwrap();
            let p = crate::parse_file(&path, &text);
            assert!(p.errors().is_empty(), "{:?}", p.errors());
            let n = crate::names(&p, &text);
            let lints = lint_file(&ws, &path, &p, &text, &n, &LintConfig::default());
            let found: Vec<_> = lints.iter().filter(|l| matches!(l.code, "unused-local" | "undefined-doc-name" | "fivem/backtick-hash")).map(|l| (l.code, &l.message)).collect();
            assert!(found.is_empty(), "{f}: {found:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// G3: a parameter typed by its context: a declared event's handler, a doc
    /// block above a function passed as an argument.
    #[test]
    fn parameters_typed_by_their_context() {
        let root = std::env::temp_dir().join(format!("cfx-ws-g3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "shop/fxmanifest.lua", "shared_script 'decl.lua'\nserver_script 'server.lua'\nserver_script 'doc.lua'\n");
        write(&root, "shop/decl.tlua", "interface Item { name: string }\ndeclare event 'shop:add'(item: Item)\n");
        write(&root, "shop/server.lua", "RegisterNetEvent('shop:add', function(item)\n    print(item.name, item.nope)\nend)\n");
        write(
            &root,
            "shop/doc.lua",
            "---@class Foo\n---@field y integer\n\nAddEventHandler('x',\n---@param b Foo\nfunction(b) print(b.y, b.nope) end)\n",
        );
        let codes = ["undefined-field"];
        let at = |l: usize, c: &str, s: &str| (l, c.to_string(), s.to_string());
        assert_eq!(coded(&root, "shop/server.lua", &codes), [at(2, "undefined-field", "nope")]);
        assert_eq!(coded(&root, "shop/doc.lua", &codes), [at(6, "undefined-field", "nope")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With `cfx.strict`, a field read on a boolean or number is reported (as
    /// LuaLS), but not behind `x and` on a `local x = false`, which leaves
    /// nothing (LuaLS: the literal is narrowed away), in a closure too. The
    /// file names a declared event, so the check runs on it.
    #[test]
    fn field_read_behind_a_false_local() {
        let root = std::env::temp_dir().join(format!("cfx-ws-false-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "ev/fxmanifest.lua", "shared_script 'shared/t.tlua'\n");
        write(&root, "ev/shared/t.tlua", "interface Pub {\n    id: integer\n}\n\ndeclare event 'ev:add'(data: Pub)\n");
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\n");
        let text = "local C = false\nif C and C.E then end\nprint(C.F)\nlocal N = 1\nprint(N.G)\nfunction A()\n    if C and C.H then print(C.I) end\nend\nfunction B(x)\n    C = x.Opt\nend\n-- ev:add\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let config = LintConfig { strict: true, ..Default::default() };
        let lints = lint_file(&ws, &root.join("app/c.lua"), &p, text, &n, &config);
        let found: Vec<&str> = lints.iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["F", "G"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// G9: a shape a `---@return` gives, read through `pcall` and `ipairs`,
    /// takes no new field, from this file or another; a constructor's table
    /// takes any.
    #[test]
    fn inject_field_on_a_returned_shape() {
        let root = std::env::temp_dir().join(format!("cfx-ws-g9-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "org/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\nserver_script 'c.lua'\n");
        write(&root, "org/a.lua", "---@return { id: string }[]\nfunction GetOrgs() return {} end\n");
        let read = "local ok, orgs = pcall(GetOrgs)\nif ok then\n    for _, org in ipairs(orgs) do\n        org.circles = 1\n    end\nend\nlocal t = { id = 'a' }\nt.circles = 1\n";
        write(&root, "org/b.lua", read);
        let own = read.replace("circles", "rings").replace("GetOrgs", "getOrgs");
        write(&root, "org/c.lua", &format!("---@return {{ id: string }}[]\nlocal function getOrgs() return {{}} end\n{own}"));
        let codes = ["inject-field"];
        let at = |l: usize, c: &str, s: &str| (l, c.to_string(), s.to_string());
        assert_eq!(coded(&root, "org/b.lua", &codes), [at(4, "inject-field", "circles")]);
        assert_eq!(coded(&root, "org/c.lua", &codes), [at(6, "inject-field", "rings")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// G2: a class whose parent another file declares is checked against a
    /// basic type; with a parent declared nowhere it is left alone (the
    /// parent is `undefined-doc-class` already).
    #[test]
    fn class_with_a_parent_of_another_file() {
        let base = std::env::temp_dir().join(format!("cfx-ws-g2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let main = "---@class Mgr : OxClass\n---@field name string\n\n---@param m Mgr\nlocal function f(m)\n    ---@type integer\n    local i = m\n    print(i)\nend\nreturn f\n";
        for (dir, parent) in [("a", "---@class OxClass\n---@field id integer\nOxBase = {}\n"), ("b", "")] {
            write(&base, &format!("{dir}/app/fxmanifest.lua"), "shared_script 'base.lua'\nserver_script 'main.lua'\n");
            write(&base, &format!("{dir}/app/base.lua"), parent);
            write(&base, &format!("{dir}/app/main.lua"), main);
        }
        let codes = |dir: &str| -> Vec<&'static str> {
            let root = base.join(dir);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let path = root.join("app/main.lua");
            let p = crate::parse(main);
            let n = crate::names(&p, main);
            lint_file(&ws, &path, &p, main, &n, &LintConfig::default()).into_iter().map(|l| l.code).collect()
        };
        assert!(codes("a").contains(&"assign-type-mismatch"), "{:?}", codes("a"));
        let b = codes("b");
        assert!(b.contains(&"undefined-doc-class") && !b.contains(&"assign-type-mismatch"), "{b:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `cfx-lua-ls meta`: a copy of a resource with its `.tlua` sources gone and
    /// its built files escrowed gives the code that uses it the diagnostics and
    /// export types the sources give.
    #[test]
    fn tlua_meta_files_stand_for_the_sources() {
        let base = std::env::temp_dir().join(format!("cfx-ws-tlua-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, meta) = (base.join("src"), base.join("meta"));
        let lib_manifest = "fx_version 'cerulean'\ngame 'gta5'\nserver_script 'server/main.lua'\nclient_script 'client/main.lua'\nshared_script 'open/*.lua'\n";
        let server = "interface Order { item: string, amount?: integer }\ntype Kind = 'food' | 'drink'\nlocal function buy(order: Order, kind: Kind): boolean return order.item ~= '' and kind ~= nil end\nexports('buy', buy)\nfunction LibPrice(item: string): number return #item end\nLibConfig = { tax = 0.2 } as { tax: number }\n\
LibData = { count = 0 }\nLibFn = function(x: string): string return x end\nif GetConvar('a', '') == '' then LibFlag = 1 end\nLib = {}\nfunction Lib:m(n: integer): integer return n end\nexports('cfg', LibConfig)\n\
declare event 'lib:buy'(item: string, amount: integer)\n";
        let client = "exports('open', function(id: integer): string return tostring(id) end)\n";
        // An open file of the resource that uses its globals.
        let open = "local p = LibPrice(5)\nprint(p, LibConfig.taks)\nprint(LibData.count, LibFn(1), LibFlag + 1, Lib:m('x'))\n";
        let sapp = "local ok = exports.lib:buy({ item = 'water', amount = 'two' }, 'snack')\nlocal s = exports.lib:open(1)\nprint(ok, s, exports.lib:cfg(), exports.lib:nope(), exports.dyn:anything())\nTriggerEvent('lib:buy', 'water', 'two')\nTriggerEvent('lib:buy', 'water')\n";
        let capp = "local s = exports.lib:open('x')\nlocal ok = exports.lib:buy({ item = 'a' }, 'food')\nprint(s, ok)\n";
        for root in [&src, &meta] {
            write(root, "lib/fxmanifest.lua", lib_manifest);
            write(root, "lib/open/use.lua", open);
            write(root, "sapp/fxmanifest.lua", "server_script 'main.lua'\ndependency 'lib'\n");
            write(root, "dyn/fxmanifest.lua", "server_script 'main.lua'\n");
            write(root, "sapp/main.lua", sapp);
            write(root, "capp/fxmanifest.lua", "client_script 'main.lua'\ndependency 'lib'\n");
            write(root, "capp/main.lua", capp);
        }
        write(&src, "lib/server/main.tlua", server);
        write(&src, "lib/client/main.tlua", client);
        // Export names it computes: the list is not known in full.
        write(&src, "dyn/main.tlua", "for _, n in ipairs({ 'a' }) do\n    exports(n, function(): integer return 1 end)\nend\n");
        let ws = Workspace::scan(std::slice::from_ref(&src));
        let files = crate::tlua_meta::meta_files(&ws, &src.join("lib"));
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["types/client/main.d.lua", "types/server/main.d.lua"], "{files:#?}");
        let dyn_files = crate::tlua_meta::meta_files(&ws, &src.join("dyn"));
        assert_eq!(dyn_files.len(), 1, "{dyn_files:#?}");
        // The copy: escrowed builds, the meta files, no sources.
        write(&meta, "lib/server/main.lua", "FXAP\u{1}\u{2}");
        write(&meta, "lib/client/main.lua", "FXAP\u{1}\u{2}");
        write(&meta, "dyn/main.lua", "FXAP\u{1}\u{2}");
        write(&meta, &format!("dyn/{}", dyn_files[0].name), &dyn_files[0].text);
        // A file of the same name the tool did not write is read on its own.
        write(&src, "lib/types/other.d.lua", "---@meta\nOtherLib = {}\n");
        write(&src, "lib/other.lua", "print(1)\n");
        for f in &files {
            write(&meta, &format!("lib/{}", f.name), &f.text);
            // Next to the sources they are skipped: nothing counts twice.
            write(&src, &format!("lib/{}", f.name), &f.text);
        }
        let found = |root: &Path| -> Vec<(String, usize, &'static str)> {
            let ws = Workspace::scan(std::slice::from_ref(&root.to_path_buf()));
            let mut out = Vec::new();
            for f in ["sapp/main.lua", "capp/main.lua", "lib/open/use.lua"] {
                let path = root.join(f);
                let text = std::fs::read_to_string(&path).unwrap();
                let p = crate::parse_file(&path, &text);
                let n = crate::names(&p, &text);
                for l in lint_file(&ws, &path, &p, &text, &n, &LintConfig::default()) {
                    if l.severity <= crate::lint::Severity::Warning {
                        out.push((f.to_string(), text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code));
                    }
                }
            }
            for (f, name) in [("sapp/main.lua", "buy"), ("capp/main.lua", "open")] {
                let item = ws.export_item(&root.join(f), "lib", name).unwrap();
                out.push((format!("{name}: {}", item.ty.unwrap_or_default()), 0, "type"));
            }
            out.sort();
            out
        };
        let with_sources = found(&src);
        assert!(with_sources.iter().any(|(_, _, c)| *c == "fivem/export-wrong-side"), "{with_sources:?}");
        assert!(with_sources.iter().any(|(_, _, c)| *c == "param-type-mismatch"), "{with_sources:?}");
        assert_eq!(found(&meta), with_sources);
        // A meta file written again: the escrowed script it stands in for reads it.
        let mut ws = Workspace::scan(std::slice::from_ref(&meta));
        let user = meta.join("sapp/main.lua");
        assert!(ws.export_item(&user, "lib", "buy").is_some());
        let server_meta = meta.join("lib/types/server/main.d.lua");
        let text = std::fs::read_to_string(&server_meta).unwrap();
        let cut = text.replace("exports('buy'", "local _ = ('buy'");
        write(&meta, "lib/types/server/main.d.lua", &cut);
        assert!(ws.update(&server_meta, &cut));
        assert!(ws.export_item(&user, "lib", "buy").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tlua_functions_reach_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-ws-tlua-xf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "a/fxmanifest.lua", "server_scripts { 'lib.lua', 'use.lua' }\n");
        write(&root, "b/fxmanifest.lua", "server_script 'use.lua'\ndependency 'a'\n");
        write(
            &root,
            "a/lib.tlua",
            "function Price(item: string, n: integer): number return n end\nShop = { buy = function(item: string): boolean return true end }\nexports('GetPrice', function(item: string): number return 1 end)\n",
        );
        write(&root, "a/use.tlua", "local s: string = Price('x', 'y')\nprint(s, Shop.buy(5))\n");
        write(&root, "b/use.tlua", "local q: string = exports.a:GetPrice(5)\nprint(q)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let codes = |rel: &str| {
            let path = root.join(rel);
            let text = std::fs::read_to_string(&path).unwrap();
            let p = crate::parse_file(&path, &text);
            let n = crate::names(&p, &text);
            let mut found: Vec<(usize, &'static str)> = lint_file(&ws, &path, &p, &text, &n, &LintConfig::default())
                .iter()
                .filter(|l| l.severity <= crate::lint::Severity::Warning)
                .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code))
                .collect();
            found.sort();
            found
        };
        // A global function, a function in a table field, an export of another resource.
        assert_eq!(codes("a/use.tlua"), [(1, "assign-type-mismatch"), (1, "param-type-mismatch"), (2, "param-type-mismatch")]);
        assert_eq!(codes("b/use.tlua"), [(1, "assign-type-mismatch"), (1, "param-type-mismatch")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn class_fields_across_files() {
        let root = std::env::temp_dir().join(format!("cfx-ws-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "server_scripts { 'type.lua', 'class.lua', 'use.lua', 'set.lua' }\n");
        write(&root, "r/type.lua", "---@class Rec\n---@field gen integer\n---@class Other\n---@field gen integer\n");
        write(&root, "r/class.lua", "---@class Game\nGame = {}\nfunction Game:leave()\n    self.emptySince = os.time()\nend\n");
        write(
            &root,
            "r/use.lua",
            "---@return Rec\nlocal function get() return { gen = 1 } end\n\
             ---@param rec Rec\n---@param u Rec|Other\n---@param g Game\nlocal function f(rec, u, g)\n\
             print(rec.ceil, u.stat, get().tone4, g.emptySince)\n\
             rec.gen = 'new'\n\
             local t = {}\nt[1] = {}\nend\nreturn f\n",
        );
        write(&root, "r/set.lua", "---@param rec Rec\nlocal function h(rec, k)\n    rec[k] = 1\n    print(rec.any)\nend\nreturn h\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |rel: &str| {
            let path = root.join(rel);
            let text = std::fs::read_to_string(&path).unwrap();
            let p = crate::parse_file(&path, &text);
            let n = crate::names(&p, &text);
            lint_file(&ws, &path, &p, &text, &n, &LintConfig::default())
                .iter()
                .filter(|l| matches!(l.code, "undefined-field" | "assign-type-mismatch"))
                .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code, text[l.range].to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(found("r/set.lua"), []);
        let found = found("r/use.lua");
        // A computed write on another table hides nothing; `rec[k] = v` may set
        // any field of `Rec`. A union none of whose classes has the field, a
        // documented call's result, a field of a class of another file written
        // wrong, a field a method of another file writes on `self` (known).
        assert_eq!(
            found,
            [
                (7, "undefined-field", "ceil".to_string()),
                (7, "undefined-field", "stat".to_string()),
                (7, "undefined-field", "tone4".to_string()),
                (8, "assign-type-mismatch", "rec.gen".to_string()),
            ],
            "{found:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn branches_of_a_shared_file_read_their_side() {
        // `Api` declares `notif` per side: a field on the server, a documented
        // function the client writes. A shared file's `if not
        // IsDuplicityVersion()` branch runs on the client, its `else` and a
        // function after an early `return` on the server.
        let root = std::env::temp_dir().join(format!("cfx-ws-branch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "shared_scripts { 'import.lua', 'sh.lua' }\nclient_scripts { 'c_types.lua', 'c_notif.lua' }\nserver_scripts { 's_types.lua' }\n");
        write(&root, "r/import.lua", "---@class Api\nApi = {}\n");
        write(&root, "r/c_types.lua", "---@class Api\n---@field get fun(): string?\n");
        write(&root, "r/c_notif.lua", "---@param msg string\n---@param kind? string\n---@param time? number\nApi.notif = function(msg, kind, time) print(msg, kind, time) end\n");
        write(&root, "r/s_types.lua", "---@class Player\n\n---@class Api\n---@field notif fun(player: Player|integer, text: string, kind?: string, time?: integer)\n");
        let text = "if not IsDuplicityVersion() then\n    ---@param msg string\n    ---@param kind? string\n    ---@param time? integer\n    function Notify(msg, kind, time)\n        Api.notif(msg, kind, time)\n    end\nelse\n    ---@param src integer\n    ---@param msg string\n    function NotifyPlayer(src, msg)\n        Api.notif(src, msg)\n    end\nend\n\nlocal function wrong()\n    if IsDuplicityVersion() then return end\n    Api.notif(1, 'x')\nend\nreturn wrong\n";
        write(&root, "r/sh.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/sh.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let strict = LintConfig { strict: true, ..Default::default() };
        let found: Vec<(usize, &str)> = lint_file(&ws, &path, &p, text, &n, &strict)
            .iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| (text[..l.range.start().into()].lines().count(), l.code))
            .collect();
        // Only the call after the early return is wrong: it runs on the
        // client, whose `msg` gets an integer.
        assert_eq!(found, [(18, "param-type-mismatch")], "{found:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn class_fields_follow_the_side() {
        // `Api` types each side's functions in its own file: the client file
        // does not take the server's `notif`. `Def` only the server declares:
        // the client file that receives one still reads it.
        let root = std::env::temp_dir().join(format!("cfx-ws-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "client_scripts { 'c_types.lua', 'c.lua' }\nserver_scripts { 's_types.lua' }\n");
        write(&root, "r/s_types.lua", "---@class Api\n---@field notif fun(player: integer, text: string)\n---@class Def\n---@field x integer\n");
        write(&root, "r/c_types.lua", "---@class Api\n---@field get fun(): integer\n");
        write(&root, "r/c.lua", "---@param a Api\n---@param d Def\nlocal function f(a, d)\n    ---@param msg string\n    a.notif = function(msg) print(msg) end\n    print(d.x, d.y)\nend\nreturn f\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("r/c.lua");
        let text = std::fs::read_to_string(&path).unwrap();
        let p = crate::parse_file(&path, &text);
        let n = crate::names(&p, &text);
        let strict = LintConfig { strict: true, ..Default::default() };
        let found: Vec<(&str, String)> = lint_file(&ws, &path, &p, &text, &n, &strict)
            .iter()
            .filter(|l| matches!(l.code, "undefined-field" | "assign-type-mismatch"))
            .map(|l| (l.code, text[l.range].to_string()))
            .collect();
        assert_eq!(found, [("undefined-field", "y".to_string())], "{found:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The admin lib's side modules load at the script's `AdminPanel.Define`
    /// call: their globals are nil in code that runs before it.
    #[test]
    fn load_order_admin_lib_side_modules_wait_for_define() {
        let root = std::env::temp_dir().join(format!("cfx-ws-order-admin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
        write(
            &root,
            "tgiann-lib/adminPanel/init.lua",
            "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = { \"server/budget.lua\" },\n}\nprint(MODULES)\n",
        );
        write(&root, "tgiann-lib/adminPanel/shared/main.lua", "AdminShared = {}\n");
        write(&root, "tgiann-lib/adminPanel/server/budget.lua", "AdminBudget = {}\n");
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@tgiann-lib/adminPanel/init.lua', 'early.lua', 'schema.lua' }\nserver_script 'server.lua'\n");
        write(&root, "app/early.lua", "print(AdminShared.a, AdminBudget.b)\n");
        write(&root, "app/schema.lua", "print(AdminBudget.c)\nAdminPanel.Define({})\nprint(AdminBudget.d)\n");
        write(&root, "app/server.lua", "print(AdminBudget.e)\n");
        // No load-time `AdminPanel.Define` call: the order is not known, nothing is reported.
        write(&root, "other/fxmanifest.lua", "shared_scripts { '@tgiann-lib/adminPanel/init.lua', 'early.lua' }\n");
        write(&root, "other/early.lua", "print(AdminBudget.b)\nCreateThread(function() AdminPanel.Define({}) end)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let at = |rel: &str| {
            let path = root.join(rel);
            let text = std::fs::read_to_string(&path).unwrap();
            ws.load_order_lints(&path).into_iter().map(|(r, m)| (text[..r.start().into()].lines().count().max(1), text[r].to_string(), m)).collect::<Vec<_>>()
        };
        let early = at("app/early.lua");
        assert_eq!(early.iter().map(|(_, n, _)| n.as_str()).collect::<Vec<_>>(), ["AdminBudget"], "{early:?}");
        assert!(early[0].2.contains("AdminPanel.Define") && early[0].2.contains("schema.lua"), "{}", early[0].2);
        let schema: Vec<usize> = at("app/schema.lua").into_iter().map(|(l, _, _)| l).collect();
        assert_eq!(schema, [1]);
        assert!(at("app/server.lua").is_empty());
        assert!(at("other/early.lua").is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn load_order_reports_globals_defined_later() {
        let root = std::env::temp_dir().join(format!("cfx-ws-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root,
            "app/fxmanifest.lua",
            "shared_scripts { 'fields.lua', 'tabs/*.lua', 'main.lua' }\nclient_script 'client.lua'\nserver_scripts { 'server/b.lua', 'server/a.lua' }\n",
        );
        // fields.lua: a helper that, through a local function, reads `t`.
        write(&root, "app/fields.lua", "Fields = {}\nlocal A = Fields\nlocal function unit(k) return t(k) end\nfunction A.number(k) return { unit = unit(k) } end\nfunction A.later() return t('x') end\n");
        // A tab file calls it while loading: `t` (main.lua) is not there yet.
        write(&root, "app/tabs/one.lua", "local A = Fields\nTabs = Tabs or {}\nTabs.one = { A.number('k') }\nCreateThread(function() print(t('y')) end)\nif Main then Main.go() end\n");
        write(&root, "app/main.lua", "function t(k) return k end\nMain = {}\n");
        write(&root, "app/client.lua", "print(t('ok'), A_LATER)\n");
        // server/b.lua loads before server/a.lua (manifest order, not names).
        write(&root, "app/server/b.lua", "ServerA.run()\nEarly()\nfunction Early() end\n");
        write(&root, "app/server/a.lua", "ServerA = { run = function() end }\nlocal function load() Save() end\nfunction Save() end\nload()\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let at = |rel: &str| {
            let path = root.join(rel);
            let text = std::fs::read_to_string(&path).unwrap();
            ws.load_order_lints(&path).into_iter().map(|(r, m)| (text[r].to_string(), m)).collect::<Vec<_>>()
        };
        let fields = at("app/fields.lua");
        // Reported once, at the read inside the local function, naming the tab file; `A.later` is never called.
        assert_eq!(fields.len(), 1, "{fields:?}");
        assert_eq!(fields[0].0, "t");
        assert!(fields[0].1.contains("tabs/one.lua") && fields[0].1.contains("Fields.number") && fields[0].1.contains("main.lua"), "{}", fields[0].1);
        // Guarded, run later, or defined earlier in the file: silent.
        assert!(at("app/tabs/one.lua").is_empty(), "{:?}", at("app/tabs/one.lua"));
        assert!(at("app/client.lua").is_empty());
        let b: Vec<String> = at("app/server/b.lua").into_iter().map(|(n, _)| n).collect();
        assert_eq!(b, ["ServerA", "Early"]);
        // A local function runs when it is called, not where it is written.
        assert!(at("app/server/a.lua").is_empty(), "{:?}", at("app/server/a.lua"));
        // Moving code does not change other files' findings; a new call does.
        let main = root.join("app/main.lua");
        assert!(!ws.update(&main, "

function t(k) return k end
Main = {}
"));
        assert!(ws.update(&main, "function t(k) return k end
Main = {}
Fields.number('z')
"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A class one imported resource declares and another imported resource
    /// adds fields to: a file that sees both sees every field.
    #[test]
    fn class_fields_of_several_imported_resources_merge() {
        let root = std::env::temp_dir().join(format!("cfx-ws-class-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "liba/fxmanifest.lua", "shared_script 'init.lua'\n");
        write(&root, "liba/init.lua", "---@class Lib\nLib = {}\n");
        write(&root, "libb/fxmanifest.lua", "shared_script 'x.lua'\n");
        write(&root, "libb/x.lua", "---@class Lib\n---@field Tools ToolsApi\n\n---@class ToolsApi\n---@field Round fun(): integer\n");
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@liba/init.lua', '@libb/x.lua' }\nclient_script 'c.lua'\n");
        let text = "---@type string\nlocal s = Lib.Tools.Round()\nprint(s)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse_file(&path, text);
        let n = crate::names(&p, text);
        let base = LintConfig::default();
        let config = base.for_file(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config).into_iter().map(|l| (l.code, &text[l.range])).collect();
        assert_eq!(found, [("assign-type-mismatch", "s")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// tgiann-lib's admin lib: `@tgiann-lib/adminPanel/init.lua` loads the
    /// modules its `MODULES` table lists, the shared ones and those of the
    /// importer's side, so their `AdminPanel.*` functions are typed.
    #[test]
    fn tgiann_admin_lib_modules_are_seen() {
        let root = std::env::temp_dir().join(format!("cfx-ws-admin-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
        write(
            &root,
            "tgiann-lib/adminPanel/init.lua",
            "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = {\n        \"server/main.lua\",\n    },\n    client = { \"client/tools.lua\" },\n}\nprint(MODULES)\n",
        );
        write(&root, "tgiann-lib/adminPanel/shared/main.lua", "---@return integer\nfunction AdminPanel.Count() return 1 end\n");
        write(&root, "tgiann-lib/adminPanel/server/main.lua", "---@return integer\nfunction AdminPanel.ServerCount() return 1 end\n");
        write(&root, "tgiann-lib/adminPanel/client/tools.lua", "---@return integer\nfunction AdminPanel.ClientCount() return 1 end\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@tgiann-lib/adminPanel/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n");
        let body = "---@type string\nlocal a = AdminPanel.Count()\n---@type string\nlocal b = AdminPanel.ServerCount()\n---@type string\nlocal c = AdminPanel.ClientCount()\nprint(a, b, c)\n";
        write(&root, "app/server.lua", body);
        write(&root, "app/client.lua", body);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str| -> Vec<String> {
            let path = root.join(file);
            let p = crate::parse_file(&path, body);
            let n = crate::names(&p, body);
            let mut config = LintConfig { strict: true, ..LintConfig::default() };
            config.make_strict(false);
            let config = config.for_file(&p, body);
            lint_file(&ws, &path, &p, body, &n, &config).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| body[l.range].to_string()).collect()
        };
        assert_eq!(found("app/server.lua"), ["a", "b"]);
        assert_eq!(found("app/client.lua"), ["a", "c"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// ox_lib loads `lib.<name>` from `imports/<name>/<side>.lua` by
    /// `lib.context`, through a `load` of a path it builds: a module's client
    /// file is not a definition on the server, so a server call gets the
    /// server file's signature even where the client's differs.
    #[test]
    fn ox_lib_module_of_the_other_side_is_not_a_definition() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ox-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "ox_lib/fxmanifest.lua", "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**/client.lua', 'imports/**/shared.lua' }\n");
        write(&root, "ox_lib/init.lua", "lib = {}\n");
        // Its own `lib.x = fn` is also exported (`__newindex`), so an importer's
        // `lib.x` reaches its state's definitions.
        write(&root, "ox_lib/resource/init.lua", "lib = { context = IsDuplicityVersion() and 'server' or 'client' }\nlib = setmetatable(lib, {\n    __newindex = function(self, key, fn)\n        rawset(self, key, fn)\n        AddEventHandler(('__cfx_export_ox_lib_%s'):format(key), function(setCB) setCB(fn) end)\n    end,\n    __index = function(self, key)\n        local chunk = LoadResourceFile(GetCurrentResourceName(), ('imports/%s/%s.lua'):format(key, self.context))\n        return chunk and load(chunk)()\n    end,\n})\n");
        write(&root, "ox_lib/imports/near/client.lua", "---@param x number\n---@param mine? boolean\n---@return { id: number }[]\nfunction lib.near(x, mine) return {} end\n\nreturn lib.near\n");
        write(&root, "ox_lib/imports/near/server.lua", "---@param x number\n---@return { id: number }[]\nfunction lib.near(x) return {} end\n\nreturn lib.near\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@ox_lib/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n");
        let found = |file: &str, body: &str| -> Vec<String> {
            write(&root, file, body);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let path = root.join(file);
            let p = crate::parse_file(&path, body);
            let n = crate::names(&p, body);
            let mut config = LintConfig { strict: true, ..LintConfig::default() };
            config.make_strict(false);
            config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
            let config = config.for_file(&p, body);
            lint_file(&ws, &path, &p, body, &n, &config).into_iter().filter(|l| l.code == "no-unknown").map(|l| body[l.range].to_string()).collect()
        };
        let body = "local list = lib.near(1)\nfor _, v in ipairs(list) do print(v.id) end\n";
        assert_eq!(found("app/server.lua", body), Vec::<String>::new());
        assert_eq!(found("app/client.lua", body), Vec::<String>::new());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `lib.raycast.fromCoords` documents `hit` as `boolean` but returns the
    /// shape test's integer: callers get `integer` (`Plugin::fixed_returns`).
    #[test]
    fn ox_lib_raycast_hit_is_an_integer() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ox-raycast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "ox_lib/fxmanifest.lua", "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**/client.lua' }\n");
        write(&root, "ox_lib/init.lua", "lib = {}\n");
        write(&root, "ox_lib/resource/init.lua", "lib = {}\n");
        write(&root, "ox_lib/imports/raycast/client.lua", "lib.raycast = {}\n---@param coords vector3\n---@param destination vector3\n---@return boolean hit\n---@return number entityHit\nfunction lib.raycast.fromCoords(coords, destination)\n    local _, hit, _, _, entity = GetShapeTestResult(1)\n    return hit, entity\nend\n\nreturn lib.raycast\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@ox_lib/init.lua'\nclient_script 'client.lua'\n");
        let body = "local hit = lib.raycast.fromCoords(vector3(0, 0, 0), vector3(1, 1, 1))\nprint(hit == 1, hit == true)\n";
        write(&root, "app/client.lua", body);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/client.lua");
        let p = crate::parse_file(&path, body);
        let n = crate::names(&p, body);
        let found: Vec<String> = lint_file(&ws, &path, &p, body, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "type/no-overlap").map(|l| body[l.range].to_string()).collect();
        assert_eq!(found, ["hit == true"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The globals the admin lib's modules define are defined in a script
    /// that loads `@tgiann-lib/adminPanel/init.lua`, on the modules' side.
    #[test]
    fn tgiann_admin_lib_module_globals_are_defined() {
        let root = std::env::temp_dir().join(format!("cfx-ws-admin-globals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
        write(
            &root,
            "tgiann-lib/adminPanel/init.lua",
            "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = {\n        \"server/budget.lua\",\n    },\n}\nprint(MODULES)\n",
        );
        write(&root, "tgiann-lib/adminPanel/shared/main.lua", "AdminShared = 1\n");
        write(&root, "tgiann-lib/adminPanel/server/budget.lua", "AdminBudget = {}\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@tgiann-lib/adminPanel/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n");
        let body = "print(AdminShared, AdminBudget)\n";
        write(&root, "app/server.lua", body);
        write(&root, "app/client.lua", body);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |file: &str| -> Vec<String> {
            let path = root.join(file);
            let p = crate::parse_file(&path, body);
            let n = crate::names(&p, body);
            let config = LintConfig::default();
            let config = config.for_file(&p, body);
            lint_file(&ws, &path, &p, body, &n, &config).into_iter().filter(|l| l.code == "undefined-global").map(|l| body[l.range].to_string()).collect()
        };
        assert!(found("app/server.lua").is_empty(), "{:?}", found("app/server.lua"));
        assert_eq!(found("app/client.lua"), ["AdminBudget"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ox_lib_startup_modules_define_globals() {
        let root = std::env::temp_dir().join(format!("cfx-ws-ox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "ox_lib/fxmanifest.lua", "shared_script 'init.lua'\nfiles { 'init.lua', 'require.lua', 'imports/**', 'modules/*.lua' }\n");
        write(&root, "ox_lib/init.lua", "lib = {}\nload(LoadResourceFile('ox_lib', 'require.lua'), '@@ox_lib/require.lua')()\n");
        write(&root, "ox_lib/imports/array/shared.lua", "lib.array = Class('Array')\n");
        write(&root, "ox_lib/require.lua", "-- require 'Ox.Commented'\nrequire 'Ox.Class'\nreturn require\n");
        write(&root, "ox_lib/modules/Class.lua", "local function Class(name) return {} end\n_ENV.Class = Class\nreturn Class\n");
        write(&root, "ox_lib/modules/Other.lua", "Other = 1\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@ox_lib/init.lua'\nclient_script 'client.lua'\n");
        write(&root, "app/client.lua", "local Thing = Class('Thing')\nprint(Thing, Other)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let client = root.join("app/client.lua");
        assert!(ws.defined_elsewhere(&client, "Class"));
        // Only what require.lua requires at start: modules/Other.lua is not loaded.
        assert!(!ws.defined_elsewhere(&client, "Other"));
        // An ox_lib without the module (before 3.43): Class stays undefined.
        write(&root, "ox_lib/require.lua", "return require\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert!(!ws.defined_elsewhere(&client, "Class"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sides_globals_and_imports() {
        let root = std::env::temp_dir().join(format!("cfx-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib_res/shared/util.lua", "Util = {}\n");
        write(&root, "lib_res/fxmanifest.lua", "shared_script 'shared/util.lua'\n");
        write(
            &root,
            "app/fxmanifest.lua",
            "shared_scripts { '@ox_lib/init.lua', '@lib_res/shared/util.lua', 'config.lua' }\nclient_script 'client.lua'\nserver_script 'server.lua'\n",
        );
        write(&root, "app/config.lua", "Config = {}\n_G.Shared = 1\n");
        write(&root, "app/client.lua", "ClientOnly = 1\nprint(Config, Util, Shared, lib)\n");
        write(&root, "app/server.lua", "print(ClientOnly)\nlocal function f() return helper end\nprint(f)\n");
        write(&root, "app/s2.lua", "function helper() end\nfunction alone() end\n");
        write(&root, "loose/a.lua", "Loose = 1\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(ws.resource_count(), 2);
        let client = root.join("app/client.lua");
        let server = root.join("app/server.lua");
        let info = ws.info(&client);
        assert_eq!((info.side, ws.active_plugins(&client).has("ox_lib"), info.globals_unknown), (FileSide::Client, true, false));
        assert_eq!(info.resource.as_deref(), Some("app"));
        assert!(ws.defined_elsewhere(&client, "Config"));
        assert!(ws.defined_elsewhere(&client, "Shared"));
        assert!(ws.defined_elsewhere(&client, "Util"));
        assert!(ws.defined_elsewhere(&client, "lib"));
        // A client global is not visible on the server.
        assert!(!ws.defined_elsewhere(&server, "ClientOnly"));
        let text = std::fs::read_to_string(&server).unwrap();
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let lints = lint_file(&ws, &server, &p, &text, &n, &LintConfig::default());
        assert!(lints.iter().any(|l| l.code == "undefined-global" && &text[l.range] == "ClientOnly"));
        // `helper` is read by server.lua: global on purpose; `alone` is not.
        let s2 = root.join("app/s2.lua");
        let text = std::fs::read_to_string(&s2).unwrap();
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let lints = lint_file(&ws, &s2, &p, &text, &n, &LintConfig::default());
        let lower: Vec<&str> = lints.iter().filter(|l| l.code == "lowercase-global").map(|l| &text[l.range]).collect();
        assert_eq!(lower, ["alone"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn global_from_a_file_no_script_list_loads() {
        let root = std::env::temp_dir().join(format!("cfx-wsunl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root,
            "app/fxmanifest.lua",
            "shared_scripts { 'shared/main.lua', 'shared/other.lua' }\nserver_script 'server.lua'\nfiles { 'lib/*.lua' }\n",
        );
        write(&root, "app/lib/helpers.lua", "function IsReady() return true end\nfunction Both() end\n");
        write(&root, "app/shared/main.lua", "function Both() end\n");
        write(&root, "app/shared/other.lua", "print(1)\n");
        write(&root, "app/server.lua", "print(IsReady(), Both())\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("app/server.lua");
        let text = std::fs::read_to_string(&server).unwrap();
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let lints = lint_file(&ws, &server, &p, &text, &n, &LintConfig::default());
        let hits: Vec<&str> = lints.iter().filter(|l| l.code == "fivem/unloaded-global").map(|l| &text[l.range]).collect();
        assert_eq!(hits, ["IsReady"]);
        assert!(lints.iter().any(|l| l.message.contains("lib/helpers.lua")));
        // A `---@meta` file is definitions only: what it declares is set by
        // other means, so it is never a file the manifest forgot.
        write(&root, "app/meta/sign.lua", "---@meta\n---@type string\nSign = ''\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(ws.unloaded_definer(&server, "Sign"), None);
        std::fs::remove_file(root.join("app/meta/sign.lua")).unwrap();
        // The unloaded file itself is not checked against the manifest.
        assert_eq!(ws.unloaded_definer(&root.join("app/lib/helpers.lua"), "Both"), None);
        // Code read from another resource does not load the resource's own files...
        write(&root, "app/shared/other.lua", "local c = LoadResourceFile('other_res', 'init.lua')\nlocal f = c and load(c)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(ws.unloaded_definer(&server, "IsReady").as_deref(), Some("lib/helpers.lua"));
        // ...code read from its own folder may.
        write(&root, "app/shared/other.lua", "local c = LoadResourceFile(GetCurrentResourceName(), 'lib/helpers.lua')\nlocal f = c and load(c)\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(ws.unloaded_definer(&server, "IsReady"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn returns_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-wsret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // An export of a resource the caller does not name, with a class only
        // it declares; a generic and an unresolved return.
        write(&root, "lib/fxmanifest.lua", "server_script 'server.lua'\n");
        write(
            &root,
            "lib/server.lua",
            "---@class LibItem\n---@field name string\n---@return LibItem\nlocal function getItem() return { name = 'a' } end\nexports('getItem', getItem)\n---@generic T\n---@param v T\n---@return T\nlocal function echo(v) return v end\nexports('echo', echo)\n---@return Missing\nlocal function odd() return {} end\nexports('odd', odd)\n",
        );
        // Escrow files: its classes may hold anything.
        write(&root, "locked/fxmanifest.lua", "server_scripts { 'server.lua', 'x.lua' }\n");
        write(&root, "locked/server.lua", "---@class Thing\n---@field a integer\n---@return Thing\nlocal function getThing() return { a = 1 } end\nexports('getThing', getThing)\n");
        write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
        std::fs::write(root.join("locked/.fxap"), "x").unwrap();
        // A global function of another file, and one a second file sets to a
        // value not followed: what that one returns is not known.
        write(&root, "app/fxmanifest.lua", "server_scripts { 'shared.lua', 'other.lua', 'main.lua' }\n");
        write(&root, "app/shared.lua", "---@class AppCfg\n---@field debug boolean\n---@return AppCfg\nfunction GetCfg() return { debug = false } end\n---@return AppCfg\nfunction GetMixed() return { debug = true } end\n");
        write(&root, "app/other.lua", "GetMixed = SomeFramework.Get\n");
        let text = "local it = exports.lib:getItem()\nprint(it.nme)\nlocal e = exports.lib:echo(5)\nprint(e.zz)\nlocal o = exports.lib:odd()\nprint(o.zz)\nlocal c = GetCfg()\nprint(c.debugg)\nlocal l = exports.locked:getThing()\nprint(l.zz)\nlocal m = GetMixed()\nprint(m.zz, it.name)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| &text[l.range])
            .collect();
        // `e` is never assigned again: it holds the `5` the generic export returns.
        assert_eq!(found, ["nme", "zz", "debugg"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn returns_of_global_table_functions() {
        let root = std::env::temp_dir().join(format!("cfx-wstabret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // Functions on a global table another file of the resource defines; a
        // table whose constructor sets the field to a value not followed: what
        // it returns is not known. A generic one through `pcall` gives `any`.
        write(&root, "app/fxmanifest.lua", "shared_script 'shared.lua'\nclient_script 'main.lua'\n");
        write(&root, "app/shared.lua", "Meter = {}\n---@return number\nfunction Meter.level() return 4 end\n---@param n number\n---@return number\nfunction Meter.twice(n) return n * 2 end\nGauge = { level = SomeFramework.Get }\n---@return number\nfunction Gauge.level() return 4 end\n---@generic T\n---@param cb fun(): T?\n---@return T\nfunction Meter.waitFor(cb) return cb() end\n");
        let text = "local a = Meter.level()\nlocal b = Meter.twice(2)\nlocal c = Gauge.level()\nlocal ok, d = pcall(Meter.waitFor, function() return 1 end)\nprint(a, b, c, ok, d)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig::default();
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let found: Vec<&str> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config).into_iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect();
        assert_eq!(found, ["c"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn narrowing_inside_every_branch_holds_after_the_if() {
        let root = std::env::temp_dir().join(format!("cfx-wsbranches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'main.lua'\n");
        let head = "---@class Acc\nlocal Acc = {}\n---@return Acc?\nlocal function find() return nil end\n---@return Acc\nlocal function make() return Acc end\n---@param a Acc\nlocal function use(a) return a end\n";
        // Each branch that goes on rules nil out; one that returns or raises adds
        // nothing. Without an `else` the value from before the `if` gets through.
        let text = format!(
            "{head}---@param login boolean\nlocal function setup(login)\n    local account\n    if login then\n        account = find()\n        if not account then return end\n    else\n        account = find()\n        if not account then error('no') end\n    end\n    use(account)\n    local other = find()\n    if login then\n        if not other then return end\n    else\n        return\n    end\n    use(other)\n    local open = find()\n    if login then\n        if not open then return end\n    end\n    use(open)\n    local q\n    if login then\n        q = find()\n        if not q then return end\n    elseif Acc then\n        q = find()\n        if not q then return end\n    else\n        q = make()\n    end\n    use(q)\n    local p\n    if login then\n        p = make()\n    elseif Acc then\n        p = make()\n    end\n    use(p)\n    local r\n    if login then\n        r = find()\n    elseif Acc then\n        r = find()\n    end\n    use(r)\nend\n\n---@class Spot\n---@field z number\n\nlocal last\n---@param pos Spot\n---@param dead boolean\nlocal function tick(pos, dead)\n    if dead then\n        last = pos\n        return\n    end\n    if last then\n        local rise = pos.z - last.z\n        print(rise)\n    end\n    last = pos\nend\nreturn setup, tick\n"
        );
        write(&root, "app/main.lua", &text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, &text, &n, &config);
        // An `elseif` chain every branch sets; one without `else` whose unset
        // way adds nothing (no `<unset>`, no nil); an upvalue a returning branch
        // writes keeps that value for the read below it.
        let mismatches: Vec<_> = lints.iter().filter(|l| l.code == "param-type-mismatch").collect();
        assert_eq!(mismatches.iter().map(|l| &text[l.range]).collect::<Vec<_>>(), ["open", "r"]);
        assert!(mismatches.iter().all(|l| !l.message.contains("<unset>")), "{mismatches:?}");
        assert!(!lints.iter().any(|l| l.code == "no-unknown" && &text[l.range] == "rise"), "{lints:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_false_written_in_a_branch_stays_false() {
        let root = std::env::temp_dir().join(format!("cfx-wsfalse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 'main.lua'\n");
        // `id = false` in a branch: `if id then` below gets only the number.
        let text = "---@param n number\nlocal function use(n) print(n) end\n---@param on boolean\n---@param x integer|false\nlocal function t(on, x)\n    local id = x\n    if not on then id = false end\n    if id then use(id) end\n    local flag = x and true\n    if on then flag = true end\n    if not flag then print(flag) end\nend\nprint(t)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
        assert!(!lints.iter().any(|l| l.code == "param-type-mismatch"), "{lints:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn methods_of_other_files_classes_on_any_value() {
        let root = std::env::temp_dir().join(format!("cfx-wsmethods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A class with methods in a file another resource imports.
        write(&root, "lib/fxmanifest.lua", "files { 'p.lua' }\n");
        write(
            &root,
            "lib/p.lua",
            "---@class Acct\n---@field id integer\nlocal Acct = {}\n\n---@param account string\n---@return number\nfunction Acct:balance(account) return 0 end\n\n---@return string\nfunction Acct.label(self) return '' end\n\n---@return Acct?\nfunction FindAcct() return nil end\n\n---@class Vip : Acct\nlocal Vip = setmetatable({}, { __index = Acct })\n\n---@return boolean\nfunction Vip:perk() return true end\n",
        );
        write(&root, "app/fxmanifest.lua", "server_scripts { '@lib/p.lua', 'main.lua' }\n");
        // Values of the class a text key cannot name: a `---@type` local inside a
        // function (the same name in two functions), a parameter, a narrowed
        // `Acct?`, and a `.`-written method called with `:`.
        let text = "local function a()\n    ---@type Acct\n    local acc = {}\n    local x = acc:balance('cash')\n    local y = acc:label()\n    print(x, y)\nend\nlocal function b()\n    ---@type Acct\n    local acc = {}\n    local z = acc:balance('bank')\n    print(z)\nend\n---@param p Acct\nlocal function c(p)\n    local w = p:balance('cash')\n    print(w)\nend\nlocal function d()\n    local f = FindAcct()\n    if not f then return end\n    local v = f:balance('cash')\n    local bad = f:balance(5)\n    print(v, bad)\nend\nlocal function e()\n    ---@type Vip\n    local vip = {}\n    local u = vip:perk()\n    local s = vip:balance('cash')\n    print(u, s)\nend\nprint(a, b, c, d, e)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..Default::default() };
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
        let of = |code: &str| lints.iter().filter(|l| l.code == code).map(|l| &text[l.range]).collect::<Vec<_>>();
        assert_eq!(of("no-unknown"), Vec::<&str>::new());
        assert_eq!(of("param-type-mismatch"), ["5"]);
        // A file declaring the class itself keeps its own view.
        let text = "---@class Acct\nlocal Mine = {}\nlocal function g()\n    ---@type Acct\n    local acc = {}\n    local x = acc:balance('cash')\n    print(x)\nend\nprint(Mine, g)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
        assert_eq!(lints.iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect::<Vec<_>>(), ["x"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn class_field_functions_of_a_table_another_file_or_resource_fills() {
        let root = std::env::temp_dir().join(format!("cfx-wsfieldfuns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A library whose table is filled at run time: its functions are only
        // `---@field`s, one name typed differently on each side.
        write(&root, "lib/fxmanifest.lua", "shared_script 'shared.lua'\nserver_script 'sv.lua'\nclient_script 'cl.lua'\n");
        write(&root, "lib/shared.lua", "---@class Api\n---@field label fun(id: integer): string\n---@field obj fun(self: Api, n: integer): boolean\nApi = {}\nexports('get', function() return Api end)\n");
        write(&root, "lib/sv.lua", "---@class Api\n---@field job fun(player: integer): string\n");
        write(&root, "lib/cl.lua", "---@class Api\n---@field job fun(): boolean\n");
        // A script holding the library's table under its own global.
        write(&root, "app/fxmanifest.lua", "shared_script 'init.lua'\nserver_script 'sv.lua'\nclient_script 'cl.lua'\n");
        write(&root, "app/init.lua", "L = exports.lib:get()\n");
        let lint = |file: &str, text: &str| {
            write(&root, file, text);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
            config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
            let lints = lint_file(&ws, &root.join(file), &p, text, &n, &config);
            lints.iter().map(|l| (l.code.to_string(), text[l.range].to_string())).collect::<Vec<_>>()
        };
        let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
        let sv = "local a = L.job(1)\nlocal b = L.label(2)\nlocal c = L:obj(3)\nlocal bad = L:obj('x')\nlocal n = a + b\nprint(c, bad, n)\n";
        assert_eq!(
            lint("app/sv.lua", sv),
            [pair("param-type-mismatch", "'x'"), pair("no-unknown", "n"), pair("type/bad-operand", "a"), pair("type/bad-operand", "b")]
        );
        let cl = "local a = L.job()\nlocal n = a + 1\nprint(n)\n";
        assert_eq!(lint("app/cl.lua", cl), [pair("no-unknown", "n"), pair("type/bad-operand", "a")]);
        // Completion on each side: that side's fields and the shared ones.
        write(&root, "lib/sv.lua", "---@class Api\n---@field job fun(player: integer): string\n---@field pay fun(player: integer)\n");
        write(&root, "lib/cl.lua", "---@class Api\n---@field job fun(): boolean\n---@field hud fun()\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let complete = |file: &str| {
            let mut items: Vec<(String, String)> = ws
                .members_of_expression(&root.join(file), "", "L")
                .unwrap_or_default()
                .into_iter()
                .map(|i| (i.name, i.params.unwrap_or_default().join(",")))
                .collect();
            items.sort();
            items
        };
        let names = |items: &[(String, String)]| items.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let sv = complete("app/sv.lua");
        assert_eq!(names(&sv), ["job", "label", "obj", "pay"], "{sv:?}");
        assert!(sv[0].1.contains("player"), "{sv:?}");
        let cl = complete("app/cl.lua");
        assert_eq!(names(&cl), ["hud", "job", "label", "obj"], "{cl:?}");
        assert!(!cl[1].1.contains("player"), "{cl:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_shared_file_calls_a_function_each_side_types_apart() {
        let root = std::env::temp_dir().join(format!("cfx-wssplitsig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // The client defines the function; the server has only a `---@field`
        // with another first parameter. The script imports the library's table
        // under the library's own name.
        write(&root, "lib/fxmanifest.lua", "shared_script 'shared.lua'\nserver_script 'classes/sv.lua'\nclient_scripts { 'classes/cl.lua', 'cl.lua' }\nfiles { 'init.lua' }\n");
        write(&root, "lib/shared.lua", "---@class Api\nApi = {}\n---@return table?\nlocal function get() return next(Api) and Api or nil end\nexports('get', get)\n");
        write(&root, "lib/classes/cl.lua", "---@class Api\n---@field job fun(): boolean\n");
        write(&root, "lib/classes/sv.lua", "---@class Api\n---@field job fun(player: integer): string\n---@field say fun(player: integer, msg: string, kind?: string)\n");
        write(&root, "lib/cl.lua", "---@param msg string\n---@param kind? 'info'|'error'\n---@param ms? number\nApi.say = function(msg, kind, ms)\n    print(msg, kind, ms)\nend\n");
        write(&root, "lib/init.lua", "Api = exports['lib']:get()\n");
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@lib/init.lua', 'sh.lua' }\nclient_script 'cl.lua'\nserver_script 'sv.lua'\n");
        let lint = |file: &str, text: &str| {
            write(&root, file, text);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            let config = LintConfig::default();
            let lints = lint_file(&ws, &root.join(file), &p, text, &n, &config);
            lints.iter().filter(|l| l.code == "param-type-mismatch").map(|l| text[l.range].to_string()).collect::<Vec<_>>()
        };
        // A shared file may run on either side: neither signature is checked.
        assert_eq!(lint("app/sh.lua", "Api.say(1, 'a', 'error')\n"), Vec::<String>::new());
        // The client's own.
        assert_eq!(lint("app/cl.lua", "Api.say('a', 'error', 'x')\n"), ["'x'"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_module_the_resource_loads_has_its_shared_imports() {
        let root = std::env::temp_dir().join(format!("cfx-wsmodimport-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@ox_lib/init.lua' }\nclient_script 'client/main.lua'\nfiles { 'client/api.lua' }\n");
        write(&root, "app/client/main.lua", "local api = lib.load('client.api')\nprint(api)\n");
        let text = "if Zones then print(Zones[1]) end\nreturn {}\n";
        write(&root, "app/client/api.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = lint_file(&ws, &root.join("app/client/api.lua"), &p, text, &n, &LintConfig::default());
        assert!(!lints.iter().any(|l| l.code == "undefined-global"), "{lints:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inject_field_follows_the_flow_of_a_typed_global() {
        // A typed global's field writes are checked where the global is a
        // `State` at that point: `G = {}` earlier in the same flow makes it a
        // `table` (LuaLS), a write later or in another function does not; an
        // earlier `if` does when each branch that goes on sets it; `G = nil`
        // gives back `State`; a handler sees the flow where it is written; a
        // `for` body counts as run, a `while` one does not. `G = G or {}`
        // (b1) is reported: LuaLS 3.19.2 gives no stable answer there.
        let root = std::env::temp_dir().join(format!("cfx-ws-globalflow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua', 'c.lua', 'd.lua', 'e.lua', 'f.lua', 'g.lua', 'h.lua', 'i.lua', 'j.lua', 'k.lua', 'l.lua', 'm.lua', 'n.lua', 'o.lua' }\n");
        write(&root, "app/a.lua", "---@class State\n---@field count integer\n\n---@type State\nTyped = { count = 0 }\n\nA1, B1 = 1, {} --[[@as State]]\n---@alias Al State\n\n---@type Al\nAli = { count = 0 }\n");
        let files = [
            ("b.lua", "Typed = Typed or {}\nTyped.b1 = 1\n"),
            ("c.lua", "B1.c1 = 1\n"),
            ("d.lua", "Typed.d1 = 1\nTyped = {}\n"),
            ("e.lua", "Typed = {}\nTyped.e1 = 1\nif Typed then Typed.e2 = 1 end\n"),
            ("f.lua", "function F()\n    Typed.f1 = 1\nend\nTyped = {}\n"),
            ("g.lua", "if X then Typed = {} end\nTyped.g1 = 1\n"),
            ("h.lua", "Typed = {}\nRegisterNetEvent('e', function() Typed.h1 = 1 end)\nlocal function f() Typed.h2 = 1 end\n"),
            ("i.lua", "Typed = {}\nTyped = require 'x'\nTyped.i1 = 1\nTyped = nil\nTyped.i2 = 1\n"),
            ("j.lua", "Ali.j1 = 1\nrepeat Typed = {} until Typed.j2\ndo Typed = {} end\nTyped.j3 = 1\n"),
            ("k.lua", "if X then Typed = {} elseif Y then error('y') else Typed = {} end\nTyped.k1 = 1\nif X then Typed = nil else Typed = {} end\nTyped.k2 = 1\n"),
            ("l.lua", "Typed = {}\nif X then Typed = require 'x' end\nTyped.l1 = 1\nlocal function f()\n    if X then Typed = {} end\n    Typed.l2 = 1\nend\n"),
            // An alias of the class types its reads too.
            ("m.lua", "---@type string\nlocal m1 = Ali.count\nprint(m1)\n"),
            ("n.lua", "for _ = 1, 3 do Typed = {} end\nTyped.n1 = 1\n"),
            ("o.lua", "while X do Typed = {} end\nTyped.o1 = 1\n"),
        ];
        for (f, t) in files {
            write(&root, &format!("app/{f}"), t);
        }
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let mut found = Vec::new();
        for (f, text) in files {
            let path = root.join("app").join(f);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            found.extend(lint_file(&ws, &path, &p, text, &n, &LintConfig::default()).into_iter().filter(|l| l.code == "inject-field" || l.code == "assign-type-mismatch").map(|l| text[l.range].to_string()));
        }
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["b1", "c1", "d1", "f1", "g1", "i2", "j1", "k2", "m1", "o1"]);
    }

    #[test]
    fn unknown_callee_returns_unknown_past_the_first() {
        // A function nothing types (a field copied in a loop, an untyped
        // table's) may give any number of values: the second is `unknown`, not
        // nil (LuaLS). A known function's missing values stay nil.
        let root = std::env::temp_dir().join(format!("cfx-ws-unknowncallee-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua' }\n");
        let a = "local M = {}\n---@return number x, number y\nfunction M.f() return 1, 2 end\nlocal api = {}\nfor k, v in pairs(M) do api[k] = v end\n---@param s number\nlocal function use(s) return s end\nlocal a, b = api.f()\nlocal t = {}\nlocal c, d = t.g()\nlocal function one() return 1 end\nlocal j, k = one()\n---@type function\nlocal fn\nlocal m, o = fn()\nprint(use(a), use(b), use(c), use(d), use(k), j, m, use(o))\n-- A comment after a constructor's closing line is not its field's type (LuaLS).\nlocal L = {\n    one = 'x', ---@type number\n    multi = {\n        1,\n    }, ---@type number\n}\nprint(use(L.one), use(L.multi))\n";
        write(&root, "app/a.lua", a);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/a.lua");
        let p = crate::parse_file(&path, a);
        let n = crate::names(&p, a);
        let mut config = LintConfig::default();
        config.make_strict(false);
        let found: Vec<&str> = lint_file(&ws, &path, &p, a, &n, &config).into_iter().filter(|l| l.code == "param-type-mismatch").map(|l| &a[l.range]).collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["k", "L.multi"]);
    }

    /// A global's `---@type` in the meta file follows the file's native
    /// bridge, as its own checks do.
    #[test]
    fn meta_types_a_global_by_the_native_bridge() {
        let root = std::env::temp_dir().join(format!("cfx-ws-metabridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (res, oal) in [("typed", "use_experimental_fxv2_oal 'yes'\n"), ("old", "")] {
            write(&root, &format!("{res}/fxmanifest.lua"), &format!("{oal}client_script 'a.lua'\n"));
            write(&root, &format!("{res}/a.tlua"), "Male = IsPedMale(1)\nCache = nil\nList = {}\n");
        }
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let meta = |res: &str| crate::tlua_meta::meta_files(&ws, &root.join(res)).first().map(|f| f.text.clone()).unwrap_or_default();
        let (typed, old) = (meta("typed"), meta("old"));
        let _ = std::fs::remove_dir_all(&root);
        assert!(typed.contains("---@type boolean\nMale = nil"), "{typed}");
        // A first `nil` gives no type; a table constructor is a `table`.
        assert!(typed.contains("\nCache = nil") && !typed.contains("---@type nil") && typed.contains("---@type table\nList = nil"), "{typed}");
        assert!(old.contains("integer") && !old.contains("---@type boolean\n"), "{old}");
    }

    #[test]
    fn meta_writes_an_as_const_global_as_its_shape() {
        let root = std::env::temp_dir().join(format!("cfx-ws-metaconst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'\n");
        write(&root, "app/a.tlua", "Kinds = { car = 'car', n = 1 } as const\nLoose = { at = os.time() } as const\nMixed = { 'a', n = -1, f = 1.5 } as const\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let files = crate::tlua_meta::meta_files(&ws, &root.join("app"));
        let text = files.first().map(|f| f.text.as_str()).unwrap_or_default();
        assert!(text.contains("---@type { readonly car: 'car', readonly n: 1 }\nKinds = nil"), "{text}");
        // A value that is not a literal: set, with no type (never `const`).
        assert!(!text.contains("const") && text.contains("Mixed = nil\n\nLoose = nil"), "{text}");
        // A negative number is a literal; a positional value is `[n]`.
        assert!(text.contains("---@type { readonly [1]: 'a', readonly n: -1, readonly f: number }\nMixed = nil"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn typeof_and_as_const_reach_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typeof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        write(&root, "app/a.tlua", "interface Conf { radius: number }\n---@type Conf\nConfig = { radius = 2.5 }\nKinds = { car = 'car', boat = 'boat' } as const\n");
        // A global named only in a type, and an `as const` global.
        let b = "local g: typeof Config = { radius = 'far' }\nlocal k: (typeof Kinds)[keyof typeof Kinds] = 'plane'\nlocal ok: (typeof Kinds)[keyof typeof Kinds] = 'boat'\nKinds.car = 'x'\nprint(g, k, ok)\n";
        write(&root, "app/b.tlua", b);
        let c = "---@type typeof Config\nlocal c = { radius = 'near' }\nprint(c)\n";
        write(&root, "app/c.lua", c);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let config = LintConfig::default();
        let found = |file: &str, text: &str| -> Vec<(String, String)> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let config = config.for_file(&p, text);
            lint_file(&ws, &path, &p, text, &n, &config)
                .into_iter()
                .filter(|l| matches!(l.code, "assign-type-mismatch" | "type/readonly-write" | "undefined-global"))
                .map(|l| (l.code.to_string(), text[l.range].split([':', ' ']).next().unwrap_or_default().to_string()))
                .collect()
        };
        let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
        assert_eq!(found("b.tlua", b), [pair("assign-type-mismatch", "radius"), pair("assign-type-mismatch", "k"), pair("type/readonly-write", "Kinds.car")]);
        assert_eq!(found("c.lua", c), [pair("assign-type-mismatch", "radius")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn typed_globals_are_closed_and_checked_in_every_file() {
        let root = std::env::temp_dir().join(format!("cfx-ws-typedglobals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'c.lua', 'e.lua' }\nclient_scripts { 'b.lua', 'd.lua' }\n");
        // An interface given to a global by a `---@type` or by a cast: its
        // fields are checked and it takes no new one, in its file and others.
        let a = "interface Rec { id: integer }\ninterface State {\n    records: table<integer, Rec>,\n    count: integer,\n}\n---@type State\nTyped = { records = {}, count = 0 }\nCast = { records = {}, count = 0 } as State\nTyped.extra0 = 1\nCast.extra1 = 1\n";
        write(&root, "app/a.tlua", a);
        let b = "Typed.extra2 = 1\nfunction Cast.f() end\nlocal c1: string = Cast.count\nlocal c2: string = Cast.records[1].id\nlocal c3: boolean = Cast.records[1]\nlocal c4 = Cast.recrods\nprint(c1, c2, c3, c4)\n";
        write(&root, "app/b.tlua", b);
        // Fields typed one by one: read directly too. A field set to a
        // literal is not declared: `Cfg.mode == 'x'` stays unchecked.
        let c = "---@class Item\n---@field id integer\n\nG = {\n    s = 'x', ---@type string the name\n    r = {}, ---@type table<integer, Item>\n}\nCfg = { mode = false }\n";
        write(&root, "app/c.lua", c);
        let d = "---@type integer\nlocal d1 = G.s\n---@type boolean\nlocal d2 = G.r\n---@type string\nlocal d3 = G.r[1]\nif Cfg.mode == 'x' then print(d1, d2, d3) end\n";
        write(&root, "app/d.lua", d);
        // A file that sets the global itself, untyped: its writes there see a
        // `table` and inject nothing (LuaLS), the other files' writes still do.
        let e = "Typed = {}\nTyped.own = 1\n";
        write(&root, "app/e.lua", e);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let config = LintConfig::default();
        let found = |file: &str, text: &str| -> Vec<(String, String)> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let config = config.for_file(&p, text);
            lint_file(&ws, &path, &p, text, &n, &config)
                .into_iter()
                .filter(|l| matches!(l.code, "inject-field" | "assign-type-mismatch" | "undefined-field" | "type/no-overlap"))
                .map(|l| (l.code.to_string(), text[l.range].split(':').next().unwrap_or_default().to_string()))
                .collect()
        };
        let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
        assert_eq!(found("a.tlua", a), [pair("inject-field", "extra0"), pair("inject-field", "extra1")]);
        assert_eq!(
            found("b.tlua", b),
            [
                pair("inject-field", "extra2"),
                pair("inject-field", "f"),
                pair("assign-type-mismatch", "c1"),
                pair("assign-type-mismatch", "c2"),
                pair("assign-type-mismatch", "c3"),
                pair("undefined-field", "recrods"),
            ]
        );
        assert!(found("e.lua", e).is_empty());
        assert_eq!(found("d.lua", d), [pair("assign-type-mismatch", "d1"), pair("assign-type-mismatch", "d2"), pair("assign-type-mismatch", "d3")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn declared_types_of_table_fields() {
        let root = std::env::temp_dir().join(format!("cfx-ws-fieldtypes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'c.tlua' }\nclient_scripts { 'b.lua', 'd.tlua' }\n");
        // A field's type: a `---@type` above it, one after it on its line
        // (after the comma, or before the `}`), a cast; on a global table and
        // a local one, read in the same file and in another.
        let fields = "    ---@type table<integer, Rec>\n    lead = {},\n    trail = {}, ---@type table<integer, Rec> every record (carried or not)\n    cast = {} --[[@as table<integer, Rec>]],\n    last = {} ---@type table<integer, Rec> the rest: few\n";
        let a = format!(
            "---@class Rec\n---@field id integer\n\nG = {{\n{fields}}}\nlocal L = {{\n{fields}}}\n\n---@type string\nlocal g1 = G.lead[1].id\n---@type string\nlocal g2 = G.trail[1].id\n---@type string\nlocal g3 = G.cast[1].id\n---@type string\nlocal g4 = G.last[1].id\n---@type string\nlocal l1 = L.lead[1].id\n---@type string\nlocal l2 = L.trail[1].id\n---@type string\nlocal l3 = L.cast[1].id\n---@type string\nlocal l4 = L.last[1].id\nprint(g1, g2, g3, g4, l1, l2, l3, l4)\n"
        );
        write(&root, "app/a.lua", &(a.clone() + "W = { inner = 1 } --[[@as table]]\n"));
        let b = "---@type string\nlocal o1 = G.lead[1].id\n---@type string\nlocal o2 = G.trail[1].id\n---@type string\nlocal o3 = G.cast[1].id\n---@type string\nlocal o4 = G.last[1].id\nprint(o1, o2, o3, o4)\n";
        write(&root, "app/b.lua", b);
        let c = "T = {\n    cast = {} as table<integer, Rec>,\n    plain = {},\n}\nlocal t1: string = T.cast[1].id\nprint(t1)\n";
        write(&root, "app/c.tlua", c);
        let d = "local t2: string = T.cast[1].id\nlocal t3: string = T.plain[1]\nprint(t2, t3)\n";
        write(&root, "app/d.tlua", d);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let config = LintConfig::default();
        let mismatched = |file: &str, text: &str| -> Vec<String> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            let config = config.for_file(&p, text);
            lint_file(&ws, &path, &p, text, &n, &config).into_iter().filter(|l| l.code == "assign-type-mismatch").map(|l| text[l.range].split(':').next().unwrap_or_default().to_string()).collect()
        };
        assert_eq!(mismatched("a.lua", &(a.clone() + "W = { inner = 1 } --[[@as table]]\n")), ["g1", "g2", "g3", "g4", "l1", "l2", "l3", "l4"]);
        assert_eq!(mismatched("b.lua", b), ["o1", "o2", "o3", "o4"]);
        assert_eq!(mismatched("c.tlua", c), ["t1"]);
        // `plain` has no declared type: nothing to check.
        assert_eq!(mismatched("d.tlua", d), ["t2"]);
        // A cast that says less than the value keeps the table's fields.
        let members = ws.api_members(&root.join("app/b.lua"), None, &crate::api::Ref::Global("W".into()), &[]);
        assert!(members.iter().any(|m| m.name == "inner"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn global_fields_other_files_set_to_literals() {
        let root = std::env::temp_dir().join(format!("cfx-wsglobalfields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'config.lua'\nclient_script 'main.lua'\n");
        write(
            &root,
            "app/config.lua",
            "Cfg = LoadCfg()\nCfg.distance = 15.0\nCfg.count = 3\nCfg.mixed = 1\nCfg.mixed = 2.5\nCfg.text = { title = 'Shop', deep = { on = true } }\nCfg.convar = GetConvar('a', 'b')\nCfg.mode = {\n    ---@type 'day'|'night'|false\n    forced = false,\n}\nfunction SetDynamic(v) Cfg.dynamic = v end\nCfg.mine = 1\n",
        );
        // Literal fields, nested ones, a library function's result, a field's
        // own `---@type`, a field a parameter is written to, a field this file
        // writes too, and one nobody sets.
        let text = "local function f()\n    local a = Cfg.distance\n    local b = Cfg.count\n    local c = Cfg.mixed\n    local d = Cfg.text.title\n    local e = Cfg.text.deep.on\n    local g = Cfg.dynamic\n    local h = Cfg.mine\n    local i = Cfg.missing\n    local j = Cfg.convar\n    local m = Cfg.mode.forced\n    if m then UseMode(m) end\n    return a + b + c, d .. j, e, g, h, i\nend\nCfg.mine = {}\n---@param mode 'day'|'night'\nfunction UseMode(mode) print(mode) end\nprint(f)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
        let codes = lints.iter().map(|l| (l.code.to_string(), text[l.range].to_string())).collect::<Vec<_>>();
        let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
        // `h`: the file's own write (`Cfg.mine = {}`) types it, not the literal.
        assert_eq!(codes, [pair("no-unknown", "g"), pair("no-unknown", "i")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn declared_types_of_other_files_globals() {
        let root = std::env::temp_dir().join(format!("cfx-wsglobals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // Globals another file of the resource declares with `---@type`; one
        // only the server sees; one only another resource declares.
        write(&root, "app/fxmanifest.lua", "shared_script 'shared.lua'\nserver_scripts { 'server.lua', 'srv.lua' }\nclient_script 'main.lua'\n");
        write(&root, "app/shared.lua", "---@class AppSettings\n---@field debug boolean\n\n---@type AppSettings\nSettings = LoadSettings()\n---@type table<string, boolean>\nSpeaking = {}\n");
        write(&root, "app/server.lua", "---@type AppSettings\nServerOnly = LoadSettings()\n---@param s string\nfunction SetPicked(s) Picked = s end\nPicked = nil\n");
        write(&root, "other/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "other/c.lua", "---@type AppSettings\nForeign = LoadSettings()\n");
        // A read, a misspelled field, a local of the same name, and a write
        // after the read: the declared type stays the global's type.
        let text = "local a = Settings.debug\nlocal b = Settings.debugg\nlocal c = Speaking['x']\nlocal d = ServerOnly.debugg\nlocal e = Foreign.debugg\nlocal function f()\n    local Settings = {}\n    return Settings.zz\nend\nSettings = Settings\nprint(a, b, c, d, e, f())\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, ..Default::default() };
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
        let of = |code: &str| lints.iter().filter(|l| l.code == code).map(|l| &text[l.range]).collect::<Vec<_>>();
        assert_eq!(of("undefined-field"), ["debugg"]);
        assert_eq!(of("no-unknown"), ["b", "d", "e"]);
        // A global given a documented value (`Picked = s`) and nil elsewhere:
        // not declared, so not typed by that value.
        let text = "local p = Picked\nprint(p)\n";
        write(&root, "app/srv.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = lint_file(&ws, &root.join("app/srv.lua"), &p, text, &n, &config);
        assert_eq!(lints.iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect::<Vec<_>>(), ["p"]);
        // A resource with escrow files: its classes may hold anything.
        write(&root, "locked/fxmanifest.lua", "shared_scripts { 'shared.lua', 'x.lua' }\nclient_script 'main.lua'\n");
        write(&root, "locked/shared.lua", "---@class LockedCfg\n---@field debug boolean\n\n---@type LockedCfg\nLockedSettings = LoadSettings()\n");
        write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
        std::fs::write(root.join("locked/.fxap"), "x").unwrap();
        let text = "print(LockedSettings.debugg)\n";
        write(&root, "locked/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = lint_file(&ws, &root.join("locked/main.lua"), &p, text, &n, &config);
        assert!(!lints.iter().any(|l| l.code == "undefined-field"), "{lints:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn callback_result_functions() {
        let root = std::env::temp_dir().join(format!("cfx-cbresult-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "shop/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(
            &root,
            "shop/s.lua",
            "lib.callback.register('shop:ox', function(source) return { name = 'a' } end)\nESX.RegisterServerCallback('shop:esx', function(source, cb)\n  local data = { plate = 'X' }\n  cb(data)\nend)\nQBCore.Functions.CreateCallback('shop:qb', function(source, cb)\n  cb({ level = 1 })\nend)\nESX.RegisterServerCallback('shop:mix', function(source, cb, x)\n  if x then cb({ amount = 1 }) else cb(GetOther()) end\nend)\nESX.RegisterServerCallback('shop:nil', function(source, cb, x)\n  if x then cb(false) end\n  cb({ total = 1 })\nend)\n",
        );
        let text = "lib.callback('shop:ox', false, function(res) print(res.nmae, res.name) end)\nESX.TriggerServerCallback('shop:esx', function(res) print(res.plaet, res.plate) end)\nQBCore.Functions.TriggerCallback('shop:qb', function(r) print(r.levle, r.level) end)\nESX.TriggerServerCallback('shop:mix', function(m) print(m.amont) end, 1)\nESX.TriggerServerCallback('shop:nil', function(m) print(m.totl) end, 1)\n";
        write(&root, "shop/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = lint_file(&ws, &root.join("shop/c.lua"), &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| &text[l.range])
            .collect();
        let s_api = ws.files.values().find(|f| f.path.ends_with("s.lua")).map(|f| format!("{:?}", f.api.callback_sent)).unwrap_or_default();
        assert_eq!(found, ["nmae", "plaet", "levle", "totl"], "{s_api}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn callback_results_and_arguments() {
        let root = std::env::temp_dir().join(format!("cfx-wscb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // ox_lib: what the server's handler returns is what the client waits
        // for; the arguments sent against the handler's after `source`.
        // ESX: the arguments only (the result goes to `cb`).
        write(&root, "shop/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(
            &root,
            "shop/s.lua",
            "lib.callback.register('shop:data', function(source, id)\n  return { price = 10, stock = 2 }\nend)\nlib.callback.register('shop:mixed', function(source)\n  if source then return GetOther() end\n  return { amount = 1 }\nend)\n---@param source number\n---@param amount integer\nlib.callback.register('shop:buy', function(source, amount) return true end)\nlocal ESX = exports.es_extended:getSharedObject()\n---@param source number\n---@param cb function\n---@param amount integer\nESX.RegisterServerCallback('shop:sell', function(source, cb, amount) cb(true) end)\n---@class ShopItem\n---@field price integer\n---@param source number\n---@return ShopItem\nlib.callback.register('shop:item', function(source) return { price = 1 } end)\n---@param source number\n---@param cb function\n---@param amount integer\nQBCore.Functions.CreateCallback('shop:qb', function(source, cb, amount) cb(true) end)\n",
        );
        // A documented handler: its `---@return` reaches the type inference.
        let text = "local d = lib.callback.await('shop:data', false, 1)\nprint(d.prce, d.stock)\nlocal m = lib.callback.await('shop:mixed', false)\nprint(m.amont)\nlib.callback.await('shop:buy', false, 1, 2)\nlib.callback.await('shop:buy', false, 'x')\nlocal ESX = exports.es_extended:getSharedObject()\nESX.TriggerServerCallback('shop:sell', function() end, 1, 2)\nESX.TriggerServerCallback('shop:sell', function() end, 1)\n---@param x string\nlocal function g(x) end\nlocal it = lib.callback.await('shop:item', false)\ng(it.price)\nQBCore.Functions.TriggerCallback('shop:qb', function() end, 1)\nQBCore.Functions.TriggerCallback('shop:qb', 1)\nQBCore.Functions.TriggerCallback('shop:qb', 'x')\nQBCore.Functions.TriggerCallback('shop:qb', g, 'y')\nCreateThread(function()\n  local d2 = lib.callback.await('shop:data', false, 1)\n  print(d2.prce)\n  local d3 = lib.callback.await('shop:data', false, 1)\n  d3 = {}\n  print(d3.prce)\nend)\n";
        write(&root, "shop/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(&str, &str)> = lint_file(&ws, &root.join("shop/c.lua"), &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-field" || l.code == "param-type-mismatch" || l.code.starts_with("fivem/event-argument"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        let want = [
            ("undefined-field", "prce"),
            ("fivem/event-argument-count", "2"),
            ("fivem/event-argument-type", "'x'"),
            ("fivem/event-argument-count", "2"),
            ("param-type-mismatch", "it.price"),
            // QBCore without the result function: what follows the name is sent;
            // a name there may be the function (not checked).
            ("fivem/event-argument-type", "'x'"),
            // Inside a function too, unless the local is written again.
            ("undefined-field", "prce"),
        ];
        assert_eq!(found, want);
        // Completion on what is waited for.
        let items = ws.members_of_expression(&root.join("shop/c.lua"), text, "d").unwrap_or_default();
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["price", "stock"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn misspelt_table_fields() {
        let root = std::env::temp_dir().join(format!("cfx-wsshape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A config without docs: a field one typo away from one it has is
        // flagged with the fix. Not a field set elsewhere, through a string key,
        // on a global also set from a call, a local set again, nor far names.
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'config.lua', 'other.lua', 'main.lua' }\n");
        write(&root, "app/config.lua", "Config = {}\nConfig.Items = { water = 1 }\nConfig.Locale = 'en'\nConfig.Language = { idrr = 'a', err = 'b' }\nPlayer = { job = 1 }\ncache = {}\nfunction cache:set(k, v) self[k] = v end\nA = { water = 1 }\nB = { water = 1 }\nC = { water = 1 }\nD = { water = 1 }\nE = { water = 1 }\nfunction E:put(k, v) self[k] = v end\nF = { water = 1 }\nfunction F:put(k, v) rawset(self, k, v) end\nH = { water = 1 }\n");
        // Filled some other way: a computed key, a metatable, a function given
        // it, a computed key through a local, or through `self` in a method.
        write(&root, "app/other.lua", "Config.Extra = 1\nPlayer = GetIt()\ncache:set('seat', 1)\nfor k, v in pairs(GetData()) do A[k] = v end\nsetmetatable(B, mt)\nMerge(C, GetData())\nlocal d = D\nd[GetKey()] = 1\nlocal o = setmetatable({}, H)\nprint(o)\n");
        let text = "print(Config.Itmes, Config.Language.iderr, Config.Items.watr, Config.Extr)\nprint(Config.Extra, Config.Other, Player.jobs, cache.seat)\nprint(A.watr, B.watr, C.watr, D.watr, E.watr, F.watr, cache.sat, H.watr)\nlocal t = {}\nt = GetT()\nt.speed = 1\nprint(t.sped)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(&str, String)> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| (&text[l.range], l.fix.map(|f| f.edits[0].1.clone()).unwrap_or_default()))
            .collect();
        // `H` is only the metatable of `setmetatable({}, H)`: still checked.
        let want = [("Itmes", "Items"), ("iderr", "idrr"), ("watr", "water"), ("Extr", "Extra"), ("watr", "water")];
        assert_eq!(found, want.map(|(a, b)| (a, b.to_string())));
        // Outside a resource: nothing.
        write(&root, "loose/main.lua", text);
        let loose = lint_file(&ws, &root.join("loose/main.lua"), &p, text, &n, &LintConfig::default());
        assert!(loose.iter().all(|l| l.code != "undefined-field"), "{loose:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn classes_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-wscls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_script 'types.lua'\n");
        write(&root, "lib/types.lua", "---@class Theme\n---@field color string\n---@class Opts\n---@field other number\n");
        write(&root, "app/fxmanifest.lua", "dependency 'lib'\nshared_scripts { 'shared/type.lua', 'shared/more.lua' }\nclient_script 'client.lua'\n");
        write(
            &root,
            "app/shared/type.lua",
            "---@class Opts\n---@field id integer\n---@field inner Inner\n---@class Inner\n---@field on boolean\n---@class (partial) Part: Opts\n---@field extra? string\n",
        );
        // A class declared in two files of the resource is one class.
        write(&root, "app/shared/more.lua", "---@class Opts\n---@field name string\n");
        let text = "---@type Opts\nlocal a = { id = 1, name = 'x', inner = { on = true } }\n---@type Opts\nlocal b = { id = 1 }\n---@type Opts\nlocal c = { id = 'x', name = 'n', inner = { on = true } }\n---@type Part\nlocal d = { extra = 'e' }\n---@type Opts\nlocal e = { id = 1, name = 'n', inner = { on = 5 } }\n---@type Theme\nlocal f = {}\na.later = 1\nprint(a, b, c, d, e, f, a.method)\n";
        write(&root, "app/client.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/client.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
        let found: Vec<(usize, &str)> = all.iter().filter(|l| !matches!(l.code, "unused-local" | "lowercase-global")).map(|l| (line(l), l.code)).collect();
        // The resource's own `Opts` wins over lib's; lib's `Theme` is known too;
        // `a.later` (written here) is not undefined, but injected into `Opts`
        // (LuaLS says so too: `a` is a reference, not the class's own table);
        // `a.method`, which no declaration of `Opts` has and no file writes, is undefined.
        assert_eq!(found, [(4, "missing-fields"), (6, "assign-type-mismatch"), (10, "assign-type-mismatch"), (12, "missing-fields"), (13, "inject-field"), (14, "undefined-field")], "{found:?}");
        let b = all.iter().find(|l| line(l) == 4).map(|l| l.message.as_str()).unwrap_or_default();
        assert!(b.contains("`name`") && b.contains("`inner`") && !b.contains("`other`"), "{b}");
        // A field of a class another file declares: undefined unless a file of
        // the resource (or one it names) writes it; `assert(type(x) == ...)`
        // narrows.
        write(&root, "app/shared/more.lua", "---@class Opts\n---@field name string\nOpts = {}\nfunction Opts:added() end\n---@class Cfg\nCfg = { debug = true }\n");
        let text = "---@param o Opts\nlocal function f(o)\n    print(o.name, o:added(), o.nope, o.other)\n    assert(type(o) == 'string')\n    return o:upper()\nend\n---@param o Opts\nlocal function g(o)\n    assert(type(o) == 'table')\n    return o.name, o.gone\nend\n---@type Cfg\nlocal c = Cfg\nprint(f, g, c.debug)\n";
        write(&root, "app/client.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        let undefined: Vec<&str> = all.iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
        // `type(o) == 'table'` keeps the class.
        assert_eq!(undefined, ["nope", "other", "gone"], "{all:?}");
        // A class of a resource with a file that cannot be read: it may add fields.
        write(&root, "lib/fxmanifest.lua", "shared_scripts { 'types.lua', 'locked.lua' }\n");
        write(&root, "lib/locked.lua", "FXAP\u{1}\u{2}");
        let text = "---@type Theme\nlocal t = GetTheme()\nprint(t.color, t.size)\n";
        write(&root, "app/client.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        assert!(all.iter().all(|l| l.code != "undefined-field"), "{all:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn calls_to_functions_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-wscall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'contract.lua', 'ui.lua', 'main.lua' }\n");
        write(
            &root,
            "app/contract.lua",
            "---@class Msg.Open\n---@field id integer\n---@field name string\n---@alias Action 'open'|'hide'\n---@overload fun(action: 'open', data: Msg.Open)\n---@overload fun(action: 'hide')\n---@param action Action\n---@param data? any\nfunction NuiSend(action, data) end\n---@param o Msg.Open\nfunction SendOpts(o) end\nObj = {}\n---@param n integer\nfunction Obj:add(n) end\nfunction Loose(a) end\n",
        );
        // The NUI contract pattern: the function reaches the callers through a field.
        write(&root, "app/ui.lua", "UiUtility = {}\nUiUtility.sendNui = NuiSend\n");
        let text = "UiUtility.sendNui('open', { id = 1 })\nUiUtility.sendNui('open', { id = 'x', name = 'n' })\nUiUtility.sendNui('bad')\nNuiSend('open', { id = 1, name = 'n' })\nNuiSend('hide')\nSendOpts({ id = 2 })\nObj:add('x')\nObj.add(Obj, 3)\nLoose({})\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/main.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
        let found: Vec<(usize, &str)> = all.iter().map(|l| (line(l), l.code)).collect();
        assert_eq!(
            found,
            [(1, "missing-fields"), (2, "assign-type-mismatch"), (3, "param-type-mismatch"), (6, "missing-fields"), (7, "param-type-mismatch")],
            "{all:?}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn calls_through_an_exports_alias() {
        let root = std::env::temp_dir().join(format!("cfx-wsexp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "core/fxmanifest.lua", "shared_script 'import.lua'
client_script 'client.lua'
server_script 'server.lua'
");
        write(
            &root,
            "core/import.lua",
            "Core = {}
local function getCore()
    return next(Core) and Core or nil
end
exports('getCore', getCore)
---@param n integer
local function thing(n) return n end
exports('Thing', thing)
",
        );
        write(&root, "core/client.lua", "---@param msg string
Core.notif = function(msg) print(msg) end
");
        write(&root, "core/server.lua", "---@param src number
---@param msg string
Core.notif = function(src, msg) print(src, msg) end
");
        write(&root, "app/fxmanifest.lua", "dependency 'core'
shared_script 'config.lua'
client_script 'c.lua'
server_script 's.lua'
");
        write(&root, "app/config.lua", "CoreExports = exports['core']
");
        let lints = |file: &str, text: &str| {
            write(&root, &format!("app/{file}"), text);
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            let all = lint_file(&ws, &root.join("app").join(file), &p, text, &n, &LintConfig::default());
            all.iter().filter(|l| l.code == "param-type-mismatch").map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1).collect::<Vec<_>>()
        };
        // The `:` of an export call passes the proxy, not a parameter; a shared
        // file's export returns the caller's side of `Core`.
        assert_eq!(lints("c.lua", "Core = CoreExports:getCore()
Core.notif(1)
Core.notif('a')
CoreExports:Thing('x')
CoreExports:Thing(2)
"), [2, 4]);
        assert_eq!(lints("s.lua", "Core = CoreExports:getCore()
Core.notif(1, 2)
Core.notif(1, 'a')
"), [2]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn calls_through_a_lone_local_and_repeated_definitions() {
        let root = std::env::temp_dir().join(format!("cfx-wsrep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua', 'main.lua' }\n");
        // `Twice` twice with one signature; `Apart` with two.
        write(&root, "app/a.lua", "---@param n integer\nfunction Twice(n) end\n---@param n integer\nfunction Apart(n) end\n");
        write(&root, "app/b.lua", "---@param n integer\nfunction Twice(n) end\n---@param s string\nfunction Apart(s) end\n");
        let text = "Twice('x')\nApart('x')\nlocal send = Twice\nsend('y')\nlocal function f()\n    local g = Twice\n    g('z')\nend\nlocal function h()\n    local g = Apart\n    g('w')\nend\nprint(f, h)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/main.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
        let found: Vec<(usize, &str)> = all.iter().filter(|l| l.code == "param-type-mismatch").map(|l| (line(l), l.code)).collect();
        // `g` is declared twice in the file: each call is keyed by its own
        // declaration; `Apart`'s two signatures disagree, so none is used.
        assert_eq!(found, [(1, "param-type-mismatch"), (4, "param-type-mismatch"), (7, "param-type-mismatch")], "{all:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn calls_to_other_files_keep_their_own_names() {
        let root = std::env::temp_dir().join(format!("cfx-wscall2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // `Opts` of lib is not the app's `Opts`.
        write(&root, "lib/fxmanifest.lua", "shared_script 'types.lua'\n");
        write(&root, "lib/types.lua", "---@class Opts\n---@field other number\n---@param o Opts\nfunction LibSend(o) end\n");
        // The file runs in app too (`@lib/types.lua`).
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@lib/types.lua', 'shared.lua' }\nclient_script 'client.lua'\n");
        // A doc block above a blank line is not the function's.
        write(&root, "app/shared.lua", "---@class Opts\n---@field id integer\n---@param a string\n\nfunction Loose(a) end\n---@param n integer\nfunction Num(n) end\n");
        let text = "LibSend({ other = 1 })\nLoose(1)\nlocal function f(Num) Num('x') end\nf(print)\nNum('y')\n";
        write(&root, "app/client.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/client.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
        let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
        let found: Vec<(usize, &str)> = all.iter().map(|l| (line(l), l.code)).collect();
        // Only the global `Num` (line 5); the parameter `Num` shadows it on line 3.
        assert_eq!(found, [(5, "param-type-mismatch")], "{all:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
