//! `.tlua` modules (phase T4, `docs/TLUA.md`, "Modules" and "T4 decisions"):
//! what a file exports and imports, and the edits its build makes for them.
//!
//! A module registers a table in the global `__tlua` (one per Lua state, so
//! private to the resource and side) under its path in the resource; each
//! export is written into that table after the statement that declares it and
//! after every statement that assigns it again, so the table always holds the
//! current value. An import becomes a `local` read from the table; an imported
//! export its module assigns again is read through the table at each use.

use crate::names::{Access, Names, Target};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{Parse, SyntaxNode, SyntaxToken, TextRange, TextSize};

/// The name of the registry table and of a module's own table local.
const REGISTRY: &str = "__tlua";
const OWN: &str = "__tlua_m";

/// One export of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub name: String,
    /// The declaring name token.
    pub range: TextRange,
    /// The local it is (none for a type).
    pub decl: Option<usize>,
    /// `export interface` / `export type`: erased, nothing at run time.
    pub is_type: bool,
    /// Assigned again after its declaration: importers read it through the
    /// module table at each use.
    pub live: bool,
}

/// One name of an `import`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItem {
    /// The exported name (`a` of `a as b`); empty for `* as m`.
    pub name: String,
    pub name_range: TextRange,
    /// The local it declares and that local's declaration.
    pub local: String,
    pub decl: Option<usize>,
}

/// One `import` statement.
#[derive(Debug, Clone)]
pub struct Import {
    pub stat: SyntaxNode,
    /// The path as written, unquoted (`../shared/utils`).
    pub path: String,
    pub path_range: TextRange,
    pub items: Vec<ImportItem>,
    /// `import * as m`.
    pub all: bool,
}

/// An export as importers see it (kept with the module file's summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleExport {
    pub name: String,
    pub is_type: bool,
    pub live: bool,
    /// Its type (`any` for a type export).
    pub ty: crate::luacats::DocType,
    /// The fields of its table constructor a `---@type` or a cast declares:
    /// importers check values against them as the module does.
    pub declared: Vec<String>,
    /// It is a `---@class` table: the class's own table in importers too.
    pub class_table: bool,
}

/// What an import resolved to: the module's key and its exports.
#[derive(Debug, Clone)]
pub struct Module {
    pub key: String,
    /// The module's `.tlua` file.
    pub file: std::path::PathBuf,
    pub exports: Vec<ModuleExport>,
    /// It loads after the importing file on a side both run on (an import
    /// cycle is one): its values are read through its table where they are
    /// used, as TypeScript's live bindings of a cycle.
    pub later: bool,
}

fn tokens(n: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> + '_ {
    n.children_with_tokens().filter_map(|e| e.into_token())
}

fn top_level(stat: &SyntaxNode) -> bool {
    stat.parent().filter(|b| b.kind() == BLOCK).and_then(|b| b.parent()).is_some_and(|f| f.kind() == SOURCE_FILE)
}

fn decl_at(names: &Names, range: TextRange) -> Option<usize> {
    names.decls.iter().position(|d| d.range == range)
}

/// The statement holding a write: an assignment, or `function f()` that
/// defines the name again.
fn writing_stat(token_range: TextRange, root: &SyntaxNode) -> Option<SyntaxNode> {
    let el = root.covering_element(token_range);
    let start = match el {
        rowan::NodeOrToken::Node(n) => n,
        rowan::NodeOrToken::Token(t) => t.parent()?,
    };
    start.ancestors().find(|a| matches!(a.kind(), ASSIGN_STAT | COMPOUND_ASSIGN_STAT | FUNCTION_STAT))
}

/// The exports of a file, in source order.
pub fn exports(parse: &Parse, names: &Names) -> Vec<Export> {
    let root = parse.syntax();
    let mut out = Vec::new();
    for stat in root.descendants().filter(|s| tokens(s).any(|t| t.kind() == EXPORT_KW)) {
        match stat.kind() {
            LOCAL_FUNCTION_STAT => {
                let Some(name) = tokens(&stat).find(|t| t.kind() == NAME) else { continue };
                let decl = decl_at(names, name.text_range());
                out.push(Export { name: name.text().to_string(), range: name.text_range(), decl, is_type: false, live: false });
            }
            FUNCTION_STAT => {
                let Some(fname) = stat.children().find(|c| c.kind() == FUNC_NAME) else { continue };
                let parts: Vec<SyntaxToken> = tokens(&fname).filter(|t| t.kind() == NAME).collect();
                let [name] = parts.as_slice() else { continue };
                let decl = decl_at(names, name.text_range());
                out.push(Export { name: name.text().to_string(), range: name.text_range(), decl, is_type: false, live: false });
            }
            LOCAL_STAT => {
                for ln in stat.children().filter(|c| c.kind() == LOCAL_NAME) {
                    let Some(name) = tokens(&ln).find(|t| t.kind() == NAME) else { continue };
                    let decl = decl_at(names, name.text_range());
                    out.push(Export { name: name.text().to_string(), range: name.text_range(), decl, is_type: false, live: false });
                }
            }
            TYPE_ALIAS_STAT | INTERFACE_STAT => {
                if let Some(name) = tokens(&stat).find(|t| t.kind() == NAME) {
                    out.push(Export { name: name.text().to_string(), range: name.text_range(), decl: None, is_type: true, live: false });
                }
            }
            _ => {}
        }
    }
    for e in &mut out {
        let Some(d) = e.decl else { continue };
        e.live = names.refs.iter().any(|r| r.target == Target::Decl(d) && writes(r.access) && r.range != e.range);
    }
    out
}

/// The `import` statements of a file.
pub fn imports(parse: &Parse, names: &Names) -> Vec<Import> {
    let mut out = Vec::new();
    for stat in parse.syntax().descendants().filter(|s| s.kind() == IMPORT_STAT) {
        let Some(path) = tokens(&stat).find(|t| t.kind() == STRING) else { continue };
        let Some(text) = crate::util::unquote(path.text()) else { continue };
        let mut items = Vec::new();
        let mut all = false;
        for item in stat.children().filter(|c| c.kind() == IMPORT_ITEM) {
            let names_of: Vec<SyntaxToken> = tokens(&item).filter(|t| t.kind() == NAME).collect();
            let Some(local) = names_of.last() else { continue };
            let star = tokens(&item).any(|t| t.kind() == STAR);
            all |= star;
            let (name, name_range) = if star { (String::new(), local.text_range()) } else { (names_of[0].text().to_string(), names_of[0].text_range()) };
            items.push(ImportItem { name, name_range, local: local.text().to_string(), decl: decl_at(names, local.text_range()) });
        }
        out.push(Import { stat: stat.clone(), path: text.to_string(), path_range: path.text_range(), items, all });
    }
    out
}

/// The module key an import path names from a file of the resource, both
/// as paths in the resource with `/`: `../shared/utils` from
/// `client/shop.tlua` is `shared/utils`. `None` for a path that is not
/// relative (`./`, `../`) or leaves the resource.
pub fn resolve(from: &str, path: &str) -> Option<String> {
    if !(path.starts_with("./") || path.starts_with("../")) {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for p in path.split('/') {
        match p {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    let key = parts.join("/");
    let key = key.strip_suffix(".tlua").unwrap_or(&key).to_string();
    (!key.is_empty()).then_some(key)
}

/// A file's module key: its path in the resource without the extension.
pub fn key_of(rel: &str) -> String {
    let rel = rel.replace('\\', "/");
    rel.strip_suffix(".tlua").or_else(|| rel.strip_suffix(".lua")).unwrap_or(&rel).to_string()
}

/// A problem with a file's modules, for the editor and the build:
/// (range, code, message).
pub type Problem = (TextRange, &'static str, String);

/// The problems of a file's exports and imports. `modules[i]` is what
/// `imports[i]` resolved to (`None`: no such module).
pub fn problems(parse: &Parse, names: &Names, imports: &[Import], modules: &[Option<Module>]) -> Vec<Problem> {
    let mut out = Vec::new();
    for stat in parse.syntax().descendants().filter(|s| tokens(s).any(|t| t.kind() == EXPORT_KW)) {
        let Some(kw) = tokens(&stat).find(|t| t.kind() == EXPORT_KW) else { continue };
        if !top_level(&stat) {
            out.push((kw.text_range(), "misplaced-export", "`export` stands only at the top of a module, outside any function or block.".to_string()));
        } else if stat.kind() == FUNCTION_STAT
            && stat.children().find(|c| c.kind() == FUNC_NAME).is_some_and(|f| tokens(&f).filter(|t| t.kind() == NAME).count() != 1)
        {
            out.push((kw.text_range(), "misplaced-export", "Only a plain name is exported: `export function f`, not a field or method.".to_string()));
        }
    }
    for stat in parse.syntax().descendants().filter(|s| s.kind() == IMPORT_STAT && !top_level(s)) {
        out.push((stat.text_range(), "misplaced-export", "`import` stands only at the top of a module, outside any function or block.".to_string()));
    }
    for (imp, module) in imports.iter().zip(modules) {
        let Some(module) = module else {
            out.push((imp.path_range, "import-not-found", format!("No module `{}`: an import names a `.tlua` file of the resource, relative to this one and in its exact case (`./x`, `../shared/x`).", imp.path)));
            continue;
        };
        for item in imp.items.iter().filter(|i| !i.name.is_empty()) {
            if !module.exports.iter().any(|e| e.name == item.name) {
                out.push((item.name_range, "import-not-found", format!("`{}` exports no `{}`.", imp.path, item.name)));
            }
        }
        for item in imp.items.iter().filter(|i| module.exports.iter().any(|e| e.name == i.name && e.is_type)) {
            let Some(d) = item.decl else { continue };
            for r in names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
                out.push((r.range, "import-not-found", format!("`{}` is a type: it has no value at run time.", item.local)));
            }
        }
        for item in &imp.items {
            let Some(d) = item.decl else { continue };
            for r in names.refs.iter().filter(|r| r.target == Target::Decl(d) && writes(r.access)) {
                out.push((r.range, "readonly-import", format!("`{}` is imported: it cannot be assigned here; its module may export a function that sets it.", item.local)));
            }
        }
    }
    out
}

/// A Lua string literal of a module key (a folder name may hold `'`).
fn quoted(key: &str) -> String {
    format!("'{}'", key.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// `x = ...` and `x += ...` both set `x`.
fn writes(access: Access) -> bool {
    matches!(access, Access::Write | Access::ReadWrite)
}

/// The edits the build makes for a file's modules (`cfx_lua_syntax::erase_with`),
/// in source order. `key`: the file's own module key.
pub fn build_edits(parse: &Parse, names: &Names, key: &str, imports: &[Import], modules: &[Option<Module>]) -> Vec<(TextRange, String)> {
    let root = parse.syntax();
    let own = exports(parse, names);
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    let at = |o: TextSize| TextRange::empty(o);
    let values: Vec<&Export> = own.iter().filter(|e| !e.is_type).collect();
    if !values.is_empty() {
        // At the start of the first line, after a BOM and a `#!` line (Lua
        // reads those only at the very start of the file). Not before the
        // first code: a `---@` block above it would then describe the
        // module line (a doc comment after code on its line still belongs
        // to the next statement, as in LuaLS).
        let text = root.text().to_string();
        let bom = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
        let start = if text[bom..].starts_with('#') { text[bom..].find('\n').map_or(text.len(), |i| bom + i + 1) } else { bom };
        let start = TextSize::try_from(start).unwrap_or_default();
        // The table may exist already: a file loading before the module
        // that imports it made it (`later` below).
        edits.push((at(start), format!("{REGISTRY} = {REGISTRY} or {{}} local {OWN} = {REGISTRY}[{k}] or {{}} {REGISTRY}[{k}] = {OWN}; ", k = quoted(key))));
    }
    let write = |name: &str| format!(" {OWN}.{name} = {name};");
    // `export` itself: `local` in front of a function, nothing before `local`.
    for stat in root.descendants().filter(|s| matches!(s.kind(), FUNCTION_STAT | LOCAL_STAT | LOCAL_FUNCTION_STAT)) {
        let Some(kw) = tokens(&stat).find(|t| t.kind() == EXPORT_KW) else { continue };
        if stat.kind() == FUNCTION_STAT {
            edits.push((kw.text_range(), "local".to_string()));
        } else {
            // `export local`: the word and the spaces after it go; a line
            // break stays.
            let end = cfx_lua_syntax::next_token(&kw)
                .filter(|t| t.kind() == WHITESPACE && !t.text().contains('\n'))
                .map_or(kw.text_range().end(), |w| w.text_range().end());
            edits.push((TextRange::new(kw.text_range().start(), end), String::new()));
        }
        let declared: String = values.iter().filter(|e| stat.text_range().contains_range(e.range)).map(|e| write(&e.name)).collect();
        if !declared.is_empty() {
            edits.push((at(stat.text_range().end()), declared));
        }
    }
    // Each statement assigning an export again writes it into the table.
    let mut again: Vec<(TextSize, String)> = Vec::new();
    for e in values.iter().filter(|e| e.live) {
        let Some(d) = e.decl else { continue };
        for r in names.refs.iter().filter(|r| r.target == Target::Decl(d) && writes(r.access) && r.range != e.range) {
            let Some(stat) = writing_stat(r.range, &root) else { continue };
            let end = stat.text_range().end();
            if !again.iter().any(|(o, n)| *o == end && *n == e.name) {
                again.push((end, e.name.clone()));
            }
        }
    }
    for (o, name) in again {
        edits.push((at(o), write(&name)));
    }
    let mut aliases: Vec<String> = Vec::new();
    for (imp, module) in imports.iter().zip(modules) {
        let Some(module) = module else { continue };
        let table = format!("{REGISTRY}[{}]", quoted(&module.key));
        let Some(kw) = tokens(&imp.stat).find(|t| t.kind() == IMPORT_KW) else { continue };
        let span = TextRange::new(kw.text_range().start(), imp.stat.text_range().end());
        let export = |name: &str| module.exports.iter().find(|e| e.name == name);
        // Values read through the module's table (a module that loads later,
        // an export assigned again): the table in a local of the file, made
        // here when the module has not loaded yet, so a read is one field of
        // a local, what a global costs.
        let through: Vec<&ImportItem> = imp.items.iter().filter(|i| export(&i.name).is_some_and(|e| !e.is_type && (e.live || module.later))).collect();
        let alias = if imp.all && module.later {
            imp.items.first().map(|i| i.local.clone())
        } else if !imp.all && !through.is_empty() {
            let stem: String = module.key.rsplit('/').next().unwrap_or("m").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let mut name = format!("__{stem}");
            let mut n = 1;
            while aliases.contains(&name) || names.decls.iter().any(|d| d.name == name) {
                n += 1;
                name = format!("__{stem}{n}");
            }
            aliases.push(name.clone());
            Some(name)
        } else {
            None
        };
        let made = |local: &str| {
            if module.later {
                format!("{REGISTRY} = {REGISTRY} or {{}} local {local} = {table} or {{}} {table} = {local}")
            } else {
                format!("local {local} = {table}")
            }
        };
        let replacement = if imp.all {
            match (&alias, imp.items.first()) {
                (Some(a), _) => made(a),
                (None, Some(i)) => format!("local {} = {table}", i.local),
                (None, None) => String::new(),
            }
        } else {
            let kept: Vec<&ImportItem> = imp.items.iter().filter(|i| !module.later && export(&i.name).is_some_and(|e| !e.is_type && !e.live)).collect();
            let direct = if kept.is_empty() {
                String::new()
            } else {
                let locals: Vec<&str> = kept.iter().map(|i| i.local.as_str()).collect();
                let reads: Vec<String> = kept.iter().map(|i| format!("{table}.{}", i.name)).collect();
                format!("local {} = {}", locals.join(", "), reads.join(", "))
            };
            match (&alias, direct.is_empty()) {
                (Some(a), true) => made(a),
                (Some(a), false) => format!("{} {direct}", made(a)),
                (None, _) => direct,
            }
        };
        // An import written over several lines keeps them: every line after
        // it stays where it was. A `;` only where the next code starts with
        // `(`: it keeps that line from calling what the import leaves (an
        // empty one too: the line before it).
        let breaks = "\n".repeat(imp.stat.text().to_string()[usize::from(span.start() - imp.stat.text_range().start())..].matches('\n').count());
        let mut next = imp.stat.last_token().and_then(|t| cfx_lua_syntax::next_token(&t));
        while let Some(t) = next.clone().filter(|t| t.kind().is_trivia()) {
            next = cfx_lua_syntax::next_token(&t);
        }
        let semi = if next.is_some_and(|t| t.kind() == L_PAREN) { ";" } else { "" };
        edits.push((span, replacement + semi + &breaks));
        // An export its module assigns again, or any value of a module that
        // loads later: read through the table.
        let Some(alias) = alias.filter(|_| !imp.all) else { continue };
        for item in through {
            let Some(d) = item.decl else { continue };
            let read = format!("{alias}.{}", item.name);
            for r in names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Read) {
                edits.push((r.range, read.clone()));
            }
        }
    }
    edits.sort_by_key(|(r, _)| (r.start(), !r.is_empty()));
    edits
}

/// The locals the built file's main chunk declares, against Lua's limit of
/// 200 (`import * as` takes one for a whole module).
pub fn main_chunk_locals(parse: &Parse, names: &Names) -> usize {
    let root = parse.syntax();
    let own = usize::from(exports(parse, names).iter().any(|e| !e.is_type));
    own + names
        .decls
        .iter()
        .filter(|d| matches!(d.kind, crate::names::DeclKind::Local | crate::names::DeclKind::LocalFunction))
        .filter(|d| {
            let el = root.covering_element(d.owner);
            let node = match el {
                rowan::NodeOrToken::Node(n) => Some(n),
                rowan::NodeOrToken::Token(t) => t.parent(),
            };
            node.and_then(|n| n.ancestors().find(|a| a.text_range() == d.owner)).is_some_and(|s| top_level(&s))
        })
        .count()
}
