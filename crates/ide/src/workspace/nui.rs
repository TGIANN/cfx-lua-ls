//! A resource's NUI page, read for what its Lua code sends it and what it
//! calls back, by the page library a plugin describes (`nuiPages`): the
//! actions its listener handles (`listen<T>('x', handler)`, for the message
//! whose action key is `'x'`) with the type the handler reads, and the NUI
//! callbacks its request function calls. The page's TypeScript types are read
//! as LuaCATS types; a type this reading does not follow is `any`. The page is
//! the project folder (with `package.json`) holding the manifest's `ui_page`.

use super::ts::{Tok, fn_params, matching, next_char, skip_string, skip_template, split_top, string_arg, tokens};
use crate::fx::HashMap;
use crate::luacats::{DocType, Key, Quote, TableField};
use crate::plugin::NuiPage;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct NuiIndex {
    /// The page's project folder.
    pub root: PathBuf,
    /// The page library the sources use.
    pub page: Option<NuiPage>,
    /// Each action handled, with the type the handler reads: the name as
    /// written and the LuaCATS type (`None`: not written, or the handlers
    /// disagree).
    pub handlers: HashMap<String, Option<(String, DocType)>>,
    /// Where each action's listeners are (file, byte offset of the name).
    pub handler_sites: HashMap<String, Vec<(PathBuf, u32)>>,
    /// The NUI callbacks the page calls, each call.
    pub requests: HashMap<String, Vec<Request>>,
    /// Every listener of the page was read: the library's, with a string
    /// literal name, no other `message` listener, no source this does not read.
    pub handlers_known: bool,
    /// Every request the page makes to the client was read.
    pub calls_known: bool,
    /// The handlers get the message's data key (the type written is its type).
    pub payload_known: bool,
    /// The page's own contract, read from its types whatever library it uses:
    /// `interface NuiCallbacks { name: { data: D; reply: R } }` (`req` /
    /// `res` too) gives each callback's data and reply.
    pub contract_callbacks: HashMap<String, (DocType, DocType)>,
    /// `interface NuiMessages { action: T }`: the data each message carries.
    pub contract_messages: HashMap<String, DocType>,
}

/// One call of the page's request function.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    pub file: PathBuf,
    /// Byte offset of the callback's name.
    pub offset: u32,
    /// The type arguments written (`request<Reply, Data>('x')`), as text.
    pub generics: Vec<String>,
    pub data: Payload,
    /// The reply and data type arguments read, by the library's positions
    /// (`None`: not written, or `any` / `unknown` / `void`).
    pub reply: Option<DocType>,
    pub sent: Option<DocType>,
    /// The page uses the reply (`await`, `.then`, assigned, passed, returned),
    /// not a call standing alone.
    pub used: bool,
}

/// What a request sends along with the callback's name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Payload {
    /// Nothing.
    None,
    /// An object literal with plain keys: each key and the TypeScript type of
    /// a literal value (`None`: another expression).
    Fields(Vec<(String, Option<&'static str>)>),
    /// A value this does not read (a variable, a spread, a computed key).
    Unknown,
}

/// Folders of the page that hold no sources.
const SKIP: &[&str] = &["node_modules", ".git", "dist", "build", "out", "public", ".vite", "coverage"];

/// Whether a file of the page (its path inside the page) is one `index`
/// reads: a source outside the build and package folders.
pub(crate) fn is_source(rel: &Path) -> bool {
    let name = rel.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    [".ts", ".tsx", ".js", ".jsx", ".vue", ".svelte"].iter().any(|e| name.ends_with(e))
        && !rel.components().any(|c| SKIP.contains(&c.as_os_str().to_string_lossy().to_ascii_lowercase().as_str()))
}

/// The project folder of the page a `ui_page` path names: the closest folder
/// holding `package.json`, inside the resource.
pub(crate) fn page_root(resource: &Path, ui_page: &str) -> Option<PathBuf> {
    if ui_page.contains("://") {
        return None;
    }
    let mut dir = resource.join(ui_page).parent()?.to_path_buf();
    while dir.starts_with(resource) {
        if dir.join("package.json").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// A page project's build config, by its file name (`vite.config.ts`).
pub(crate) fn is_page_config(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["ts", "js", "mts", "mjs", "cts", "cjs"].iter().any(|e| n == format!("vite.config.{e}"))
}

/// A page project's build config, read once: its folder and the folders
/// its relative path strings name (`outDir: '../../res/ui/build'`).
#[derive(Debug, Clone, Default)]
pub(crate) struct PageConfig {
    project: PathBuf,
    targets: Vec<PathBuf>,
}

pub(crate) fn read_page_config(cfg: &Path) -> Option<PageConfig> {
    let project = cfg.parent()?.to_path_buf();
    let text = strip_comments(&std::fs::read_to_string(cfg).ok()?);
    let b = text.as_bytes();
    let mut targets = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !matches!(b[i], b'\'' | b'"' | b'`') {
            i += 1;
            continue;
        }
        let end = skip_string(b, i);
        let literal = text.get(i + 1..end.saturating_sub(1)).unwrap_or("");
        if literal.starts_with("./") || literal.starts_with("../") {
            targets.push(lexical(&project.join(literal)));
        }
        i = end;
    }
    Some(PageConfig { project, targets })
}

/// The project folder of a page kept outside its resource: the one whose
/// build config names the `ui_page` folder as a relative path.
pub(crate) fn built_page_root(resource: &Path, ui_page: &str, configs: &[PageConfig]) -> Option<PathBuf> {
    if ui_page.contains("://") {
        return None;
    }
    let target = lexical(resource.join(ui_page).parent()?);
    configs.iter().find(|c| c.targets.iter().any(|t| same_path(t, &target))).map(|c| c.project.clone())
}

/// A path with `.` and `..` resolved by its text.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Two paths equal, case left out on Windows and a trailing separator ignored.
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// Reads the page under `root` by the first library of `pages` its sources
/// use (two in one page: neither is trusted).
pub(crate) fn index(root: &Path, pages: &[NuiPage]) -> NuiIndex {
    let mut files = Vec::new();
    let mut unread = false;
    walk(root, &mut files, &mut unread, 0, false);
    files.sort();
    let texts: Vec<(PathBuf, String)> = files
        .into_iter()
        .filter_map(|f| super::read_capped(&f, 4 << 20).map(|b| (f, String::from_utf8_lossy(&b).into_owned())))
        .collect();
    let aliases = path_aliases(root);
    let packages: Vec<&str> = pages.iter().filter_map(|p| p.package.as_deref()).collect();
    let mut found: Vec<NuiIndex> = pages
        .iter()
        .map(|p| index_by(root, &texts, &aliases, &packages, p, unread))
        .filter(|i| !i.handlers.is_empty() || !i.requests.is_empty())
        .collect();
    let mut out = match found.len() {
        0 => NuiIndex { root: root.to_path_buf(), ..Default::default() },
        1 => found.remove(0),
        _ => {
            let mut i = found.remove(0);
            i.handlers_known = false;
            i.calls_known = false;
            i
        }
    };
    // The page's own contract, by the first library that names one the page
    // declares: it says every message and callback, whatever hooks call them.
    let decls = declarations(texts.iter().map(|(_, t)| t.as_str()));
    for p in pages {
        let (callbacks, messages, open) = contract(&decls, p);
        if callbacks.is_empty() && messages.is_empty() {
            continue;
        }
        if out.page.is_none() {
            out.page = Some(p.clone());
        }
        let iface = p.message_types.clone().unwrap_or_default();
        for (name, t) in &messages {
            out.handlers.insert(name.clone(), Some((format!("{iface}['{name}']"), t.clone())));
        }
        // `[action: string]: T` lets any other message through.
        if !messages.is_empty() && !open {
            out.handlers_known = true;
            out.payload_known = true;
        }
        out.contract_callbacks = callbacks;
        out.contract_messages = messages;
        break;
    }
    out
}

/// The callbacks (data, reply), the messages, and whether the message
/// interface takes names it does not list (`contract`).
type Contract = (HashMap<String, (DocType, DocType)>, HashMap<String, DocType>, bool);

/// The page's callback and message interfaces (see `NuiIndex`), by the names
/// `page` gives them. Data a callback does not take (`void`, `undefined`) is
/// the empty object the page sends; a reply or message of those types, like
/// `any` and `unknown`, asks for nothing (`lua_type`). The last value: the
/// message interface also takes keys it does not name.
fn contract(decls: &HashMap<String, Decl>, page: &NuiPage) -> Contract {
    let members = |name: Option<&String>| -> (Vec<(String, DocType)>, bool) {
        let Some(name) = name.filter(|n| matches!(decls.get(n.as_str()), Some(Decl::Interface(..)))) else {
            return (Vec::new(), false);
        };
        match convert(name, decls, &mut Vec::new()) {
            DocType::Table(fields) => {
                let open = fields.iter().any(|f| !matches!(f.key, Key::Name(_)));
                let named = fields.into_iter().filter_map(|f| match f.key {
                    Key::Name(n) => Some((n, f.ty)),
                    _ => None,
                });
                (named.collect(), open)
            }
            _ => (Vec::new(), false),
        }
    };
    let mut callbacks = HashMap::default();
    for (name, t) in members(page.callback_types.as_ref()).0 {
        let DocType::Table(parts) = t else { continue };
        let part = |keys: &[String]| {
            parts.iter().find(|f| matches!(&f.key, Key::Name(k) if keys.contains(k))).map(|f| f.ty.clone())
        };
        let data = match part(&page.callback_data) {
            Some(t) if is_nil(&t) => DocType::Table(Vec::new()),
            Some(t) => t,
            None => any(),
        };
        callbacks.insert(name, (data, part(&page.callback_reply).filter(|t| !vague(t)).unwrap_or_else(any)));
    }
    let (messages, open) = members(page.message_types.as_ref());
    (callbacks, messages.into_iter().map(|(n, t)| (n, if vague(&t) { any() } else { t })).collect(), open)
}

fn index_by(
    root: &Path,
    texts: &[(PathBuf, String)],
    aliases: &[Alias],
    packages: &[&str],
    page: &NuiPage,
    unread: bool,
) -> NuiIndex {
    let mut out = NuiIndex {
        root: root.to_path_buf(),
        page: Some(page.clone()),
        handlers_known: !unread,
        calls_known: !unread,
        payload_known: true,
        ..Default::default()
    };
    // The library's own hooks only: imported from it (when the plugin says
    // so), and not a listener of the same name from another package.
    let sources: Vec<&str> = texts
        .iter()
        .filter_map(|(p, t)| imported_from(t, &page.listen).filter(|s| !local(texts, aliases, packages, p, s)))
        .collect();
    if (page.imported && !sources.iter().any(|s| Some(*s) == page.package.as_deref()))
        || (page.package.is_some() && sources.iter().any(|s| Some(*s) != page.package.as_deref()))
    {
        return out;
    }
    // A request name a file of the page defines itself is the page's own
    // function (a mock's `const sendNui = ...` that emits messages to the
    // page): its calls reach no callback, in that file and in the files that
    // take the name from it (an import, a re-export between them); a file
    // that takes it from the package still calls one.
    let package = page.package.as_deref();
    let owned: Vec<&str> = page
        .other_requests
        .iter()
        .map(|(r, _)| r.as_str())
        .filter(|r| texts.iter().any(|(_, t)| own_def(t, r, package)))
        .collect();
    let mut decls: HashMap<String, Option<Decl>> = HashMap::default();
    let mut written: Vec<(String, Option<String>)> = Vec::new();
    for (file, text) in texts {
        let mut own = page.clone();
        own.other_requests
            .retain(|(r, _)| !owned.contains(&r.as_str()) || !own_binding(texts, aliases, file, text, r, package, 0));
        scan(file, text, &own, &mut out, &mut decls, &mut written);
    }
    let decls: HashMap<String, Decl> = decls.into_iter().filter_map(|(k, v)| Some((k, v?))).collect();
    let mut types: HashMap<String, Option<(String, DocType)>> = HashMap::default();
    for (name, ty) in written {
        let t = ty.filter(|_| out.payload_known).map(|t| {
            let doc = convert(&t, &decls, &mut Vec::new());
            (t, doc)
        });
        match types.get(&name) {
            Some(old) if *old != t => {
                types.insert(name, None);
            }
            Some(_) => {}
            None => {
                types.insert(name, t);
            }
        }
    }
    out.handlers = types;
    // The requests' type arguments, read now that every declaration is known.
    let typed = |r: &Request, at: Option<u8>| {
        let t = convert(r.generics.get(usize::from(at?))?, &decls, &mut Vec::new());
        (!matches!(&t, DocType::Name(n) if matches!(n.as_str(), "any" | "unknown" | "nil"))).then_some(t)
    };
    for r in out.requests.values_mut().flatten() {
        r.reply = typed(r, page.reply);
        r.sent = typed(r, page.sent);
    }
    out
}

/// The page's TypeScript files (and JavaScript under `src`); `unread`: it has
/// sources this does not read (`.vue`, `.svelte`).
fn walk(dir: &Path, out: &mut Vec<PathBuf>, unread: &mut bool, depth: usize, in_src: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth < 12 && !SKIP.contains(&name.as_str()) {
                walk(&path, out, unread, depth + 1, in_src || name == "src");
            }
        } else if name.ends_with(".ts")
            || name.ends_with(".tsx")
            || (in_src && (name.ends_with(".js") || name.ends_with(".jsx")))
        {
            if !name.contains(".test.") && !name.contains(".spec.") && !name.contains(".config.") {
                out.push(path);
            }
        } else if name.ends_with(".vue") || name.ends_with(".svelte") {
            *unread = true;
        }
    }
}

/// A type declaration: `interface` (its members and the types it extends) or
/// `type` (its type).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Decl {
    Interface(String, Vec<String>),
    Alias(String),
}

/// An import source inside the page (relative, `@/`, `~/`, absolute, or a
/// path alias of its `tsconfig`). Where an alias may also stand for a package
/// (a catch-all `"*"` matches every name, a named one may override a NUI
/// library's, `packages`), the source is the page's only when the alias
/// names one of its files: TypeScript falls back to the package when the
/// target does not exist. Only the files the walk read count (the disk is
/// never searched, a `tsconfig` may point anywhere): a catch-all into a
/// folder outside them reads as a package.
fn local(texts: &[(PathBuf, String)], aliases: &[Alias], packages: &[&str], from: &Path, src: &str) -> bool {
    if src.starts_with('.') || src.starts_with("@/") || src.starts_with("~/") || src.starts_with('/') {
        return true;
    }
    let library = packages.iter().any(|p| src == *p || src.strip_prefix(p).is_some_and(|r| r.starts_with('/')));
    let named = aliases.iter().any(|a| !a.pattern.starts_with('*') && a.apply(src).is_some());
    if named && !library {
        return true;
    }
    aliases.iter().any(|a| a.apply(src).is_some()) && resolve(texts, aliases, from, src).is_some()
}

/// A `compilerOptions.paths` entry of the page's `tsconfig`: `@mock/*` to
/// `<page>/src/mock/*` (the folders of its targets, absolute).
#[derive(Debug)]
pub(super) struct Alias {
    pattern: String,
    targets: Vec<PathBuf>,
}

impl Alias {
    /// The paths `src` names through this alias, when it matches: `*` takes
    /// the rest of the name, a pattern without one matches only itself.
    fn apply(&self, src: &str) -> Option<Vec<PathBuf>> {
        let rest = match self.pattern.split_once('*') {
            Some((pre, post)) => src.strip_prefix(pre)?.strip_suffix(post)?,
            None if src == self.pattern => "",
            None => return None,
        };
        Some(self.targets.iter().map(|t| PathBuf::from(t.to_string_lossy().replacen('*', rest, 1))).collect())
    }
}

/// The path aliases of the page under `root`: `tsconfig.json` and
/// `tsconfig.app.json` (where a Vite template keeps them), their relative
/// `extends` followed, the longest pattern first as TypeScript picks.
pub(super) fn path_aliases(root: &Path) -> Vec<Alias> {
    fn read(file: &Path, depth: usize, out: &mut Vec<Alias>) {
        let Some(json) =
            std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&jsonc(&t)).ok())
        else {
            return;
        };
        let dir = file.parent().unwrap_or(Path::new(""));
        if depth < 4
            && let Some(base) = json.get("extends").and_then(|e| e.as_str()).filter(|e| e.starts_with('.'))
        {
            // `./tsconfig.base` names `tsconfig.base.json`.
            let base = if base.ends_with(".json") { base.to_string() } else { format!("{base}.json") };
            read(&dir.join(base), depth + 1, out);
        }
        let options = json.get("compilerOptions");
        let base = dir.join(options.and_then(|o| o.get("baseUrl")).and_then(|b| b.as_str()).unwrap_or("."));
        let Some(paths) = options.and_then(|o| o.get("paths")).and_then(|p| p.as_object()) else { return };
        for (pattern, targets) in paths {
            let targets =
                targets.as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(|t| base.join(t)).collect();
            out.retain(|a| a.pattern != *pattern);
            out.push(Alias { pattern: pattern.clone(), targets });
        }
    }
    let mut out = Vec::new();
    for name in ["tsconfig.json", "tsconfig.app.json"] {
        read(&root.join(name), 0, &mut out);
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.pattern.split('*').next().map_or(0, str::len)));
    out
}

/// JSON with comments and trailing commas (a `tsconfig`) as plain JSON.
fn jsonc(text: &str) -> String {
    let text = strip_comments(text);
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut kept = 0;
    while i < b.len() {
        match b[i] {
            b'"' => i = skip_string(b, i),
            b',' if text[i + 1..].trim_start().starts_with(['}', ']']) => {
                out.push_str(&text[kept..i]);
                i += 1;
                kept = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&text[kept..]);
    out
}

/// The file defines `name` itself, not as a wrapper that takes the name from
/// the package too and hands it on (`function fetchNuiRetry(name) {
/// retryFromPackage(name) }`).
fn own_def(text: &str, name: &str, package: Option<&str>) -> bool {
    (text.contains(&format!("function {name}")) || text.contains(&format!("{name} =")))
        && imported_from(text, name) != package
}

/// `name` in this file is the page's own function: defined here, or taken
/// (imported, re-exported, through an `export * from` barrel of a file it
/// imports from) from a file of the page where it is. A source this does not
/// read (the package, another npm package, a path alias) is not: a call it
/// cannot place is counted.
fn own_binding(
    texts: &[(PathBuf, String)],
    aliases: &[Alias],
    file: &Path,
    text: &str,
    name: &str,
    package: Option<&str>,
    depth: usize,
) -> bool {
    if own_def(text, name, package) {
        return true;
    }
    let from = |src: &str| {
        resolve(texts, aliases, file, src)
            .is_some_and(|(next, t)| depth < 8 && own_binding(texts, aliases, next, t, name, package, depth + 1))
    };
    match bound_from(text, name) {
        Some(src) => from(src),
        // A barrel's `export *` binds nothing in the file itself.
        None => depth > 0 && star_exports(text).any(from),
    }
}

/// The sources of the file's `export * from 'x'` lines.
fn star_exports(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|l| {
        let rest = l
            .trim_start()
            .strip_prefix("export")?
            .trim_start()
            .strip_prefix('*')?
            .trim_start()
            .strip_prefix("from")?
            .trim_start();
        let q = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        rest[1..].split(q).next()
    })
}

/// Where the file takes `name` from: a named import (`import { name }`,
/// `{ x as name }`), a default one (`import name from`, `import name, {
/// ... } from`) or a re-export (`export { name } from`).
fn bound_from<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    fn quoted(s: &str) -> Option<&str> {
        let s = s.trim_start();
        let q = s.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        s[1..].split(q).next()
    }
    if let Some(src) = imported_from(text, name) {
        return Some(src);
    }
    let word =
        |head: &str| head.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).any(|w| w == name);
    for line in text.lines().map(str::trim_start) {
        if let Some((head, tail)) = line.strip_prefix("import ").and_then(|l| l.split_once(" from ")) {
            if head.split(',').next().is_some_and(|d| d.trim() == name) {
                return quoted(tail);
            }
        } else if let Some((head, tail)) = line.strip_prefix("export ").and_then(|l| l.split_once(" from "))
            && head.contains('{')
            && word(head)
        {
            return quoted(tail);
        }
    }
    None
}

/// The page file a local import source names (`./x`, `../x/index`, `@/x`
/// and `~/x` from the page's `src`, a `tsconfig` path alias), with the usual
/// extensions.
fn resolve<'t>(
    texts: &'t [(PathBuf, String)],
    aliases: &[Alias],
    from: &Path,
    src: &str,
) -> Option<(&'t Path, &'t str)> {
    let normal = |p: &Path| {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    out.pop();
                }
                c => out.push(c),
            }
        }
        out
    };
    // An alias of the page's `tsconfig` first: it may name `@/` too.
    let bases = match aliases.iter().find_map(|a| a.apply(src)) {
        Some(targets) => targets,
        None => vec![match src.strip_prefix("@/").or_else(|| src.strip_prefix("~/")) {
            Some(rest) => from.ancestors().find(|a| a.file_name().is_some_and(|n| n == "src"))?.join(rest),
            None if src.starts_with('.') => from.parent()?.join(src),
            None => return None,
        }],
    };
    let ends = ["", ".ts", ".tsx", ".js", ".jsx", "/index.ts", "/index.tsx", "/index.js", "/index.jsx"];
    bases.iter().find_map(|base| {
        let base = normal(base);
        let text = base.display().to_string();
        let mut wanted: Vec<PathBuf> = ends.iter().map(|e| PathBuf::from(format!("{text}{e}"))).collect();
        // An ESM import names the built `.js`: its source is the `.ts`.
        if let Some(stem) = text.strip_suffix(".js").or_else(|| text.strip_suffix(".jsx")) {
            wanted.extend([".ts", ".tsx"].iter().map(|e| PathBuf::from(format!("{stem}{e}"))));
        }
        texts.iter().find(|(p, _)| wanted.contains(&normal(p))).map(|(p, t)| (p.as_path(), t.as_str()))
    })
}

/// Where an `import { ... name ... } from 'x'` of the file takes `name` from.
fn imported_from<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = text;
    while let Some(i) = rest.find("import") {
        let after = &rest[i + "import".len()..];
        let Some(from) = after.find("from") else { break };
        let names = &after[..from];
        if names.contains('{')
            && names.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).any(|w| w == name)
        {
            let src = after[from + 4..].trim_start();
            let q = src.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            return src[1..].split(q).next();
        }
        rest = after;
    }
    None
}

/// Reads one file: its handlers, calls and type declarations (a name declared
/// twice is `None`).
fn scan(
    file: &Path,
    text: &str,
    page: &NuiPage,
    out: &mut NuiIndex,
    decls: &mut HashMap<String, Option<Decl>>,
    written: &mut Vec<(String, Option<String>)>,
) {
    let b = text.as_bytes();
    let renames = local_aliases(text);
    let (listen, request) = (page.listen.as_str(), page.request.as_str());
    // The file defines the listener or the request itself (the boilerplate's
    // own hook): its own `message` listener and `fetch` are the hook's.
    let defines = |name: &str| text.contains(&format!("function {name}")) || text.contains(&format!("{name} ="));
    let (hook, own_request) = (defines(listen), defines(request));
    // A hook of the page's own: it matches the message's action key, and hands
    // the handler the data key (not the whole message, as some do).
    let (action, data) = (page.action.as_str(), page.data.as_str());
    if hook && !(text.contains(&format!(".{action}")) || text.contains(&format!("{{ {action}"))) {
        out.handlers_known = false;
    }
    if hook
        && ![format!(".data.{data}"), format!("{data} }} = event.data"), format!("{data}}} = event.data")]
            .iter()
            .any(|p| text.contains(p.as_str()))
    {
        out.payload_known = false;
    }
    tokens(text, |t| {
        let Tok::Word { word, end, prev, prev_word, .. } = t else { return };
        if prev == b'.' && !matches!(word, "post" | "onmessage" | "addEventListener") {
            return;
        }
        match word {
            "interface" | "type" if prev_word.is_empty() || prev_word == "export" || prev_word == "declare" => {
                if let Some((name, decl)) = declaration(text, end, word == "interface") {
                    decls.entry(name).and_modify(|d| *d = None).or_insert(Some(decl));
                }
            }
            w if (w == listen || w == request || page.other_requests.iter().any(|(r, _)| r == w))
                && prev_word != "function" =>
            {
                // `listen<T>(` / `request<T>(`: a call (not the import or the
                // definition).
                let Some(mut at) = next_char(b, end) else { return };
                let mut generic = None;
                if b[at] == b'<' {
                    let Some(close) = matching(b, at, b'<', b'>') else { return };
                    generic = Some(text[at + 1..close].trim().to_string());
                    let Some(n) = next_char(b, close + 1) else { return };
                    at = n;
                }
                if b[at] != b'(' {
                    return;
                }
                // The strings before the name (`listen('app', 'x', ...)`).
                let mut first = at + 1;
                let other = page.other_requests.iter().find(|(r, _)| r == w).map(|(_, n)| *n);
                for _ in 0..if w == listen { page.name_arg } else { other.unwrap_or(0) } {
                    match string_arg(text, first).and_then(|(_, _, a)| next_char(b, a)).filter(|&j| b[j] == b',') {
                        Some(j) => first = j + 1,
                        None => {
                            if w == listen {
                                out.handlers_known = false;
                            } else {
                                out.calls_known = false;
                            }
                            return;
                        }
                    }
                }
                let Some((name, start, after)) = string_arg(text, first) else {
                    if w == listen {
                        out.handlers_known = false;
                    } else {
                        out.calls_known = false;
                    }
                    return;
                };
                if w != listen {
                    let generics = generic
                        .as_deref()
                        .map(|g| split_top(g).into_iter().map(|t| unalias(t.trim(), &renames)).collect())
                        .unwrap_or_default();
                    let data = if other.is_some() { Payload::Unknown } else { payload(text, after) };
                    let then =
                        matching(b, at, b'(', b')').and_then(|c| next_char(b, c + 1)).is_some_and(|j| b[j] == b'.');
                    let used = other.is_none()
                        && (then
                            || matches!(prev_word, "await" | "return" | "yield")
                            || (prev_word.is_empty()
                                && matches!(prev, b'=' | b'(' | b',' | b':' | b'?' | b'[' | b'>' | b'&' | b'|')));
                    out.requests.entry(name).or_default().push(Request {
                        file: file.to_path_buf(),
                        offset: start as u32,
                        generics,
                        data,
                        reply: None,
                        sent: None,
                        used,
                    });
                    return;
                }
                out.handler_sites.entry(name.clone()).or_default().push((file.to_path_buf(), start as u32));
                // The type: `listen<T>`, else the handler's parameter.
                let ty = generic.or_else(|| {
                    let comma = next_char(b, after).filter(|&j| b[j] == b',')?;
                    fn_params(text, comma + 1)?.into_iter().next()?.1
                });
                written.push((name, ty.map(|t| unalias(&t, &renames))));
            }
            "addEventListener" => {
                let message = next_char(b, end)
                    .filter(|&j| b[j] == b'(')
                    .and_then(|j| string_arg(text, j + 1))
                    .is_some_and(|(n, ..)| n == "message");
                if message && !hook {
                    out.handlers_known = false;
                }
            }
            "onmessage" => out.handlers_known = false,
            // `post` only as a call (`axios.post(`, `$.post(`): a field or a
            // variable of that name (`res.post`) sends nothing.
            "post" if !own_request && next_char(b, end).is_some_and(|j| matches!(b[j], b'(' | b'<')) => {
                out.calls_known = false
            }
            "fetch" | "GetParentResourceName" | "axios" if !own_request => out.calls_known = false,
            _ => {}
        }
    });
}

/// What a request sends after the name whose string ends at `after`: nothing
/// (`)`), an object literal with plain keys, or a value this does not read.
/// `import { Mode as M } from './types'` (a file of the page, not a
/// package): `(M, Mode)`, so the file's `M` reads as the declared `Mode`.
pub(super) fn local_aliases(text: &str) -> Vec<(String, String)> {
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("import ") {
        let at_start = i == 0 || rest.as_bytes()[i - 1] == b'\n';
        rest = &rest[i + 7..];
        let Some(from) = rest.find(" from ") else { break };
        let (head, spec) = (&rest[..from], rest[from + 6..].trim_start());
        let local =
            spec.get(1..).is_some_and(|s| s.starts_with(['.', '/']) || s.starts_with("@/") || s.starts_with("~/"));
        if !at_start || head.contains(';') || !local {
            continue;
        }
        let Some(open) = head.find('{') else { continue };
        for part in head[open + 1..].split('}').next().unwrap_or("").split(',') {
            if let Some((name, alias)) = part.trim().trim_start_matches("type ").split_once(" as ")
                && ident(name.trim())
                && ident(alias.trim())
            {
                out.push((alias.trim().to_string(), name.trim().to_string()));
            }
        }
    }
    out
}

/// A type text of the file with its import aliases (see [`local_aliases`])
/// written as the names they stand for.
pub(super) fn unalias(ty: &str, renames: &[(String, String)]) -> String {
    if renames.is_empty() {
        return ty.to_string();
    }
    let mut out = String::with_capacity(ty.len());
    let mut word = String::new();
    for c in ty.chars().map(Some).chain([None]) {
        if let Some(c) = c.filter(|c| c.is_alphanumeric() || matches!(c, '_' | '$')) {
            word.push(c);
            continue;
        }
        out.push_str(renames.iter().find(|(alias, _)| *alias == word).map_or(word.as_str(), |(_, name)| name.as_str()));
        word.clear();
        out.extend(c);
    }
    out
}

fn payload(text: &str, after: usize) -> Payload {
    let b = text.as_bytes();
    let Some(j) = next_char(b, after) else { return Payload::Unknown };
    if b[j] == b')' {
        return Payload::None;
    }
    if b[j] != b',' {
        return Payload::Unknown;
    }
    let Some(open) = next_char(b, j + 1) else { return Payload::Unknown };
    if b[open] != b'{' {
        return Payload::Unknown;
    }
    let Some(close) = matching(b, open, b'{', b'}') else { return Payload::Unknown };
    let body = strip_comments(&text[open + 1..close]);
    let mut fields = Vec::new();
    for entry in split_values(&body).into_iter().map(str::trim).filter(|e| !e.is_empty()) {
        // `key: value` or the shorthand `key`; a spread, a computed or quoted
        // key, or a method is not read.
        let (key, value) = match entry.find(':') {
            Some(i) => (entry[..i].trim(), Some(entry[i + 1..].trim())),
            None => (entry, None),
        };
        if key.is_empty()
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
            || key.as_bytes()[0].is_ascii_digit()
        {
            return Payload::Unknown;
        }
        fields.push((key.to_string(), value.and_then(literal_type)));
    }
    Payload::Fields(fields)
}

/// The type of a value that is one literal and nothing more (`'a'`, `-1.5`,
/// `true`); `'a'.length` or `0 < n` are not typed.
fn literal_type(v: &str) -> Option<&'static str> {
    let b = v.as_bytes();
    match b.first()? {
        q @ (b'\'' | b'"') => (b.len() > 1 && b[b.len() - 1] == *q && skip_string(b, 0) == b.len()).then_some("string"),
        b'`' => (b.len() > 1 && b[b.len() - 1] == b'`' && skip_template(b, 0) == b.len()).then_some("string"),
        _ if v == "true" || v == "false" => Some("boolean"),
        _ => {
            let n = v.strip_prefix('-').unwrap_or(v).as_bytes();
            (n.first().is_some_and(u8::is_ascii_digit)
                && n.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_')))
            .then_some("number")
        }
    }
}

/// The entries of an object literal's body, at its top-level commas: in a
/// value `<` and `>` compare (`a > b ? x : y`), they open no brackets.
fn split_values(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, 0);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'\'' | b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'`' => {
                i = skip_template(b, i);
                continue;
            }
            b',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

/// The text without its `//` and `/* */` comments (strings kept).
fn strip_comments(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut kept = 0;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_string(b, i);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                out.push_str(&s[kept..i]);
                i = s[i..].find('\n').map_or(b.len(), |n| i + n);
                kept = i;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&s[kept..i]);
                i = s[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                kept = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&s[kept.min(b.len())..]);
    out
}

/// The type declarations of a set of TypeScript sources (a name declared
/// twice is left out).
pub(super) fn declarations<'a>(texts: impl IntoIterator<Item = &'a str>) -> HashMap<String, Decl> {
    let mut decls: HashMap<String, Option<Decl>> = HashMap::default();
    for text in texts {
        tokens(text, |t| {
            let Tok::Word { word, end, prev_word, .. } = t else { return };
            if matches!(word, "interface" | "type")
                && (prev_word.is_empty() || prev_word == "export" || prev_word == "declare")
                && let Some((name, decl)) = declaration(text, end, word == "interface")
            {
                decls.entry(name).and_modify(|d| *d = None).or_insert(Some(decl));
            }
        });
    }
    decls.into_iter().filter_map(|(k, v)| Some((k, v?))).collect()
}

/// A TypeScript type as a LuaCATS type (`None`: one this does not follow, or
/// `any` / `unknown` / `void`).
pub(super) fn lua_type(ts: &str, decls: &HashMap<String, Decl>) -> Option<DocType> {
    let t = convert(ts, decls, &mut Vec::new());
    (!vague(&t)).then_some(t)
}

/// A page type that asks nothing of the Lua side: `any`, `unknown`, and
/// `void` / `undefined` (read as `nil`).
fn vague(t: &DocType) -> bool {
    matches!(t, DocType::Name(n) if matches!(n.as_str(), "any" | "unknown" | "nil"))
}

/// `interface Name extends A, B { ... }` / `type Name = ...` after the
/// keyword; generic declarations are left out (their parameters are not
/// followed).
fn declaration(text: &str, at: usize, interface: bool) -> Option<(String, Decl)> {
    let b = text.as_bytes();
    let s = next_char(b, at)?;
    let len = text[s..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(text.len() - s);
    if len == 0 {
        return None;
    }
    let name = text[s..s + len].to_string();
    let after = next_char(b, s + len)?;
    if b[after] == b'<' {
        return None;
    }
    if interface {
        let open = text[after..].find('{').map(|i| after + i)?;
        let head = text[after..open].trim();
        let parents = match head.strip_prefix("extends") {
            Some(list) => list.split(',').map(|p| p.trim().to_string()).collect(),
            None if head.is_empty() => Vec::new(),
            None => return None,
        };
        let close = matching(b, open, b'{', b'}')?;
        return Some((name, Decl::Interface(strip_comments(&text[open + 1..close]), parents)));
    }
    if b[after] != b'=' {
        return None;
    }
    Some((name, Decl::Alias(strip_comments(&type_text(text, after + 1)?))))
}

/// The type after a `type X =`: to a `;` or the end of a line outside
/// brackets, where the next line does not go on with `|` / `&`.
fn type_text(text: &str, at: usize) -> Option<String> {
    let b = text.as_bytes();
    let mut depth = 0i32;
    let mut i = at;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_string(b, i);
                continue;
            }
            b'{' | b'(' | b'[' | b'<' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b'>' if i == 0 || b[i - 1] != b'=' => depth -= 1,
            b';' if depth <= 0 => break,
            b'\n' if depth <= 0 => {
                let done = text[at..i].trim();
                let next = text[i..].trim_start();
                if !done.is_empty() && !done.ends_with(['|', '&', '=', ':', ',']) && !next.starts_with(['|', '&']) {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let t = text[at..i].trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Splits on `sep` outside brackets and strings.
fn split_at(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_string(b, i);
                continue;
            }
            b'{' | b'(' | b'[' | b'<' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b'>' if i == 0 || b[i - 1] != b'=' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn any() -> DocType {
    DocType::Name("any".to_string())
}

fn is_nil(t: &DocType) -> bool {
    matches!(t, DocType::Name(n) if n == "nil")
}

/// A TypeScript type as a LuaCATS type. `seen`: the declarations being read
/// (a type naming itself is `any`).
fn convert(s: &str, decls: &HashMap<String, Decl>, seen: &mut Vec<String>) -> DocType {
    let s = s.trim().trim_start_matches(['|', '&']).trim();
    if s.is_empty() || seen.len() > 6 {
        return any();
    }
    let members = split_at(s, b'|');
    if members.len() > 1 {
        let mut out: Vec<DocType> = Vec::new();
        for m in members {
            let t = convert(m, decls, seen);
            if is_nil(&t) && out.iter().any(is_nil) {
                continue;
            }
            if matches!(&t, DocType::Name(n) if n == "any") {
                return any();
            }
            if !out.contains(&t) {
                out.push(t);
            }
        }
        return if out.len() == 1 { out.remove(0) } else { DocType::Union(out) };
    }
    if split_at(s, b'&').len() > 1 || s.starts_with("keyof") || s.starts_with("typeof") || s.contains(" extends ") {
        return any();
    }
    if split_at(s, b'=').iter().any(|p| p.starts_with('>')) {
        return DocType::Name("function".to_string());
    }
    if let Some(inner) = s.strip_suffix("[]") {
        return DocType::Array(Box::new(convert(inner, decls, seen)));
    }
    if s.starts_with('(') && s.ends_with(')') {
        return convert(&s[1..s.len() - 1], decls, seen);
    }
    if s.starts_with('{') && s.ends_with('}') {
        return object(&s[1..s.len() - 1], &[], decls, seen);
    }
    if s.starts_with('[') && s.ends_with(']') {
        return DocType::Tuple(
            split_at(&s[1..s.len() - 1], b',')
                .into_iter()
                .filter(|p| !p.trim().is_empty())
                .map(|p| convert(p, decls, seen))
                .collect(),
        );
    }
    if let Some(q) = s.chars().next().filter(|c| matches!(c, '\'' | '"')) {
        return match s[1..].strip_suffix(q) {
            Some(v) if !v.contains(['\\', q]) => DocType::Str(v.to_string(), Quote(q == '"')),
            _ => any(),
        };
    }
    if let Ok(n) = s.parse::<i64>() {
        return DocType::Int(n);
    }
    if s.parse::<f64>().is_ok() {
        return DocType::Name("number".to_string());
    }
    match s {
        "string" | "number" | "boolean" | "function" => return DocType::Name(s.to_string()),
        "true" | "false" => return DocType::Bool(s == "true"),
        "null" | "undefined" | "void" => return DocType::Name("nil".to_string()),
        "bigint" => return DocType::Name("integer".to_string()),
        "object" | "Object" => return DocType::Name("table".to_string()),
        "Function" => return DocType::Name("function".to_string()),
        _ => {}
    }
    if let Some(open) = s.find('<').filter(|_| s.ends_with('>')) {
        let args = split_at(&s[open + 1..s.len() - 1], b',');
        return match (&s[..open], args.as_slice()) {
            ("Array" | "ReadonlyArray", [t]) => DocType::Array(Box::new(convert(t, decls, seen))),
            ("Record", [k, v]) => {
                DocType::Generic("table".to_string(), vec![convert(k, decls, seen), convert(v, decls, seen)])
            }
            _ => any(),
        };
    }
    let Some(decl) = decls.get(s).filter(|_| !seen.iter().any(|n| n == s)) else { return any() };
    seen.push(s.to_string());
    let t = match decl {
        Decl::Alias(t) => convert(t, decls, seen),
        Decl::Interface(body, parents) => object(body, parents, decls, seen),
    };
    seen.pop();
    t
}

/// An object type's members (and those of the interfaces it extends) as a
/// table type; `any` when one is not read (a method, a computed key).
fn object(body: &str, parents: &[String], decls: &HashMap<String, Decl>, seen: &mut Vec<String>) -> DocType {
    let mut fields: Vec<TableField> = Vec::new();
    for p in parents {
        match convert(p, decls, seen) {
            DocType::Table(f) => fields.extend(f),
            _ => return any(),
        }
    }
    let members = split_at(body, b';').into_iter().flat_map(|m| split_at(m, b',')).flat_map(|m| split_at(m, b'\n'));
    // A member split over lines is joined back.
    let mut joined: Vec<String> = Vec::new();
    for m in members {
        let t = m.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        match joined.last_mut() {
            Some(last) if t.starts_with(['|', '&']) || last.trim_end().ends_with([':', '|', '&']) => {
                last.push(' ');
                last.push_str(t);
            }
            _ => joined.push(t.to_string()),
        }
    }
    for m in joined {
        let m = m.trim().trim_start_matches("readonly ").trim();
        // `[key: string]: V`: a table keyed by what the index takes.
        if let Some(rest) = m.strip_prefix('[') {
            let Some(close) = rest.find(']') else { return any() };
            let key = rest[..close].split(':').nth(1).map_or_else(any, |k| convert(k, decls, seen));
            let Some(value) = rest[close + 1..].trim().strip_prefix(':') else { return any() };
            fields.push(TableField { key: Key::Index(key), ty: convert(value, decls, seen), optional: true });
            continue;
        }
        // `'hud:update': T`: a quoted name is read to its closing quote.
        let name_len = match m.as_bytes().first() {
            Some(b'"' | b'\'') => skip_string(m.as_bytes(), 0),
            _ => m.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(m.len()),
        };
        let name = m[..name_len].trim_matches(['"', '\'']).to_string();
        let rest = m[name_len..].trim_start();
        let (optional, rest) = match rest.strip_prefix('?') {
            Some(r) => (true, r.trim_start()),
            None => (false, rest),
        };
        if name.is_empty() {
            return any();
        }
        let ty = match rest.strip_prefix(':') {
            Some(t) => convert(t, decls, seen),
            // `name(a: T): R`: a method.
            None if rest.starts_with(['(', '<']) => DocType::Name("function".to_string()),
            None => return any(),
        };
        // A value that may be `undefined` may be left out of a Lua table.
        let optional = optional || is_nil(&ty) || matches!(&ty, DocType::Union(m) if m.iter().any(is_nil));
        fields.retain(|f| f.key != Key::Name(name.clone()));
        fields.push(TableField { key: Key::Name(name), ty, optional });
    }
    DocType::Table(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(files: &[(&str, &str)]) -> NuiIndex {
        let root = std::env::temp_dir().join(format!("cfx-nui-{}-{}", std::process::id(), files.len()));
        let _ = std::fs::remove_dir_all(&root);
        for (p, t) in files {
            let path = root.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, t).unwrap();
        }
        let out = index(&root, &crate::plugin::Plugins::builtin().data.nui_pages);
        std::fs::remove_dir_all(&root).unwrap();
        out
    }

    fn shown(i: &NuiIndex, action: &str) -> String {
        crate::luacats::view(&i.handlers[action].as_ref().unwrap().1)
    }

    #[test]
    fn sent_object_values_compare() {
        // `>` in a value compares: it opens no bracket, so `v` is read.
        let text = "send('rotate', { h: a > b ? a > c : undefined, v: `${x > y}`, w: 1 });";
        let at = text.find("'rotate'").unwrap() + "'rotate'".len();
        let Payload::Fields(fields) = payload(text, at) else { panic!("not read") };
        let keys: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["h", "v", "w"]);
    }

    #[test]
    fn handlers_calls_and_types() {
        let i = read(&[
            (
                "src/types.ts",
                "export interface Base { id: number }\nexport interface Open extends Base {\n  label: string;\n  icon?: string\n  kind: 'a' | \"b\"\n  items: Item[]\n  extra: string | undefined\n}\ntype Item = {\n  name: string,\n  count: number,\n}\nexport type Mode =\n  | 'on'\n  | 'off';\n",
            ),
            (
                "src/App.tsx",
                "import { useNuiEvent, fetchNui } from 'fivem-nui-react';\nimport type { Open, Mode } from './types';\n// useNuiEvent('commented', () => {})\nuseNuiEvent<Open>('open', (d) => set(d));\nuseNuiEvent('mode', (m: Mode) => {});\nuseNuiEvent<Record<string, number>>('counts', () => {});\nuseNuiEvent('close', () => {});\nfetchNui<boolean>('uiLoaded');\nconst s = 'fetchNui(\"notACall\")';\n",
            ),
            ("vite.config.ts", "export default { fetch: 1 }"),
        ]);
        assert!(i.handlers_known && i.calls_known, "{i:?}");
        let mut names: Vec<&String> = i.handlers.keys().collect();
        names.sort();
        assert_eq!(names, ["close", "counts", "mode", "open"]);
        assert_eq!(
            shown(&i, "open"),
            "{ id: number, label: string, icon?: string, kind: 'a'|\"b\", items: { name: string, count: number }[], extra?: string|nil }"
        );
        assert_eq!(i.handlers["open"].as_ref().unwrap().0, "Open");
        assert_eq!(shown(&i, "mode"), "'on'|'off'");
        assert_eq!(shown(&i, "counts"), "table<string, number>");
        assert!(i.handlers["close"].is_none());
        assert_eq!(i.requests.keys().collect::<Vec<_>>(), ["uiLoaded"]);
    }

    #[test]
    fn listeners_not_read() {
        // Another library's `useNuiEvent(app, name)`, a raw listener, a Vue page.
        assert!(!read(&[("src/App.tsx", "useNuiEvent(APP, 'open', () => {});\n")]).handlers_known);
        assert!(!read(&[("src/App.tsx", "window.addEventListener('message', (e) => {});\n")]).handlers_known);
        assert!(!read(&[("src/App.vue", "<script></script>")]).handlers_known);
        // The boilerplate's own hook: its listener is the hook's.
        let hook = "export const useNuiEvent = <T,>(action: string, handler: (data: T) => void) => {\n  window.addEventListener('message', (e) => { if (e.data.action === action) handler(e.data.data) });\n};\nexport async function fetchNui<T>(name: string, data?: unknown): Promise<T> {\n  return (await fetch(`https://${GetParentResourceName()}/${name}`)).json();\n}\n";
        let i =
            read(&[("src/hooks.ts", hook), ("src/App.tsx", "useNuiEvent<number>('n', () => {});\nfetchNui('go');\n")]);
        assert!(i.handlers_known && i.calls_known, "{i:?}");
        // A hook handing the handler the whole message: names, but no types.
        let whole = "export function useNuiEvent<T>(action: string, handler: (m: T) => void) {\n  window.addEventListener('message', (event) => { const data = event.data; if (data.action === action) handler(data) });\n}\n";
        let i = read(&[("src/nui.ts", whole), ("src/App.tsx", "useNuiEvent<{ data: number }>('n', () => {});\n")]);
        assert!(i.handlers_known && !i.payload_known && i.handlers["n"].is_none(), "{i:?}");
        // A request this does not read.
        assert!(!read(&[("src/App.tsx", "fetch(`https://${GetParentResourceName()}/go`);\n")]).calls_known);
        assert!(!read(&[("src/App.tsx", "axios.post(`https://x/go`, {});\n$.post('https://x/go');\n")]).calls_known);
        // A field or a variable named `post` is not a request.
        let i = read(&[
            ("src/hooks.ts", hook),
            ("src/App.tsx", "const post = res.post;\nconst { post: p } = res;\nfetchNui('go', { id: post.id });\n"),
        ]);
        assert!(i.calls_known, "{i:?}");
    }
}
