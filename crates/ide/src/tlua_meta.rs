//! `cfx-lua-ls meta` (docs/TLUA.md, "Meta files"): what a resource's `.tlua`
//! files declare, written as LuaCATS `---@meta` files, the `.d.ts` of `.tlua`.
//! A copy without the `.tlua` sources (an escrow upload) keeps its types for
//! the code that uses it: other resources calling its exports, its own open
//! `.lua` files, and LuaLS.
//!
//! `x.tlua` gives `types/x.d.lua` (paths from the resource folder): its
//! interfaces (as `---@class (exact)`) and `type`s, the exports it registers
//! (`exports('buy', fn)`) and the global functions and typed globals it
//! defines. The workspace reads an escrowed `x.lua` as that file (`stand_in`),
//! so it keeps its place: its side, its load order, its exports. Next to an
//! open `x.lua` or the `x.tlua` it is skipped (`absorbed`): they stand for it.

use crate::luacats::{DocType, FunType, Tag, view};
use crate::workspace::Workspace;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;
use std::path::{Path, PathBuf};

/// The second line of every file `meta` writes.
pub const MARKER: &str = "-- Written by `cfx-lua-ls meta` from this resource's .tlua files: do not edit, run it again.";

/// A file to write: its path from the resource folder, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaFile {
    pub name: String,
    pub text: String,
}

/// The resource folder holding `path`.
fn resource_root(path: &Path) -> Option<&Path> {
    path.ancestors().skip(1).find(|d| d.join("fxmanifest.lua").is_file() || d.join("__resource.lua").is_file())
}

/// The meta file's path from the resource folder for a script's (`server/main.lua`
/// or `.tlua`): `types/server/main.d.lua`.
pub fn meta_name(rel: &str) -> String {
    let stem = rel.strip_suffix(".tlua").or_else(|| rel.strip_suffix(".lua")).unwrap_or(rel);
    format!("types/{stem}.d.lua")
}

fn written(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').lines().nth(1).is_some_and(|l| l.trim_end() == MARKER)
}

/// A `declare` statement in a meta file: a comment to LuaLS.
const DECLARE: &str = "---@tlua ";

/// The text of the meta file written for the script at `path`, when there is
/// one: what an escrowed script is read as, as `.tlua`, with its `declare`
/// lines opened (the same offsets).
pub fn stand_in(path: &Path) -> Option<String> {
    let root = resource_root(path)?;
    let rel = path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
    let text = std::fs::read_to_string(root.join(meta_name(&rel))).ok()?;
    if !written(&text) {
        return None;
    }
    let blank = " ".repeat(DECLARE.len());
    Some(text.split_inclusive('\n').map(|l| if let Some(rest) = l.strip_prefix(DECLARE) { format!("{blank}{rest}") } else { l.to_string() }).collect())
}

/// The text the workspace read for an escrowed script that has a meta file:
/// the offsets it holds for that script are in this text.
pub fn indexed_text(path: &Path) -> Option<String> {
    std::fs::read(path).is_ok_and(|b| b.starts_with(b"FXAP")).then(|| stand_in(path)).flatten()
}

/// Where a location in `path` is shown: for an escrowed script read as its
/// meta file, the meta file (the offsets are in it), else `path`.
pub fn shown_file(path: &Path) -> PathBuf {
    let escrowed = std::fs::read(path).is_ok_and(|b| b.starts_with(b"FXAP"));
    let meta = || {
        let root = resource_root(path)?;
        let rel = path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
        let meta = root.join(meta_name(&rel));
        std::fs::read_to_string(&meta).is_ok_and(|t| written(&t)).then_some(meta)
    };
    if escrowed && let Some(m) = meta() { m } else { path.to_path_buf() }
}

/// For a meta file `meta` wrote whose script is there (as `x.lua` or
/// `x.tlua`): that script's `x.lua`. The meta file is not read on its own then.
pub fn absorbed(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if !name.ends_with(".d.lua") {
        return None;
    }
    let root = resource_root(path)?;
    let rel = path.strip_prefix(root.join("types")).ok()?.to_string_lossy().replace('\\', "/");
    let stem = &rel[..rel.len() - ".d.lua".len()];
    let lua = root.join(format!("{stem}.lua"));
    let ours = || std::fs::read_to_string(path).is_ok_and(|t| written(&t));
    ((lua.is_file() || crate::tlua_source(&lua).is_some()) && ours()).then_some(lua)
}

/// The `.tlua` files under a resource folder.
pub fn tlua_files(root: &Path) -> Vec<PathBuf> {
    fn go(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !crate::workspace::skipped_dir(&name.to_string_lossy()) {
                    go(&p, out);
                }
            } else if crate::is_tlua(&p) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    go(root, &mut out);
    out.sort();
    out
}

/// The meta files of the resource at `root`, one per `.tlua` file that
/// declares something, as `ws` (which has read the resource) sees it. A file
/// that does not parse is left out.
pub fn meta_files(ws: &Workspace, root: &Path) -> Vec<MetaFile> {
    let files = tlua_files(root);
    let Some((_, name, _)) = files.first().and_then(|f| ws.resource(f)) else { return Vec::new() };
    let exports = ws.exports_on(name, crate::manifest::FileSide::Shared);
    let mut out = Vec::new();
    for path in &files {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let parse = crate::parse_file(path, &text);
        if !parse.errors().is_empty() {
            continue;
        }
        let tree = parse.syntax();
        let mut body = String::new();
        for c in crate::tlua::interfaces(&tree) {
            body.push_str(&class_text(&c));
        }
        for (alias, generics, ty) in crate::tlua::type_aliases(&tree) {
            let g = if generics.is_empty() { String::new() } else { format!("<{}>", generics.join(", ")) };
            body.push_str(&format!("\n---@alias {alias}{g} {}\n", view(&ty)));
        }
        let names = crate::names(&parse, &text);
        let info = ws.info(path);
        let types = crate::FileCtx { game: info.game, side: info.side, bridge: info.bridge, ws: None }.types(&parse, &names, &text);
        body.push_str(&globals_text(&tree, &names, &text));
        // The other globals it sets, with the type they are given.
        let emitted = written_globals(&body);
        let mut rest: Vec<String> = ws.globals_of(path).into_iter().filter(|g| !emitted.contains(g)).collect();
        rest.sort();
        for g in rest {
            let at = names.refs.iter().find(|r| r.target == crate::names::Target::Global && r.access == crate::names::Access::Write && text[r.range] == *g);
            // The value's type (a call's result, not the callee), else the
            // name's (`function G() end`). A table's shape only when every
            // value is a literal (`globals_text`, `as const`); a first `nil`
            // says nothing of what is set later.
            let ty = at
                .and_then(|r| match written_value(&tree, r.range) {
                    Some(v) => Some(types.value_view(&v, &crate::types::TypeSettings::default())).filter(|t| !t.contains('{') && t != "nil"),
                    None => types.type_view_at(r.range.start(), &crate::types::TypeSettings::default()),
                })
                .filter(|t| t != "any" && t != "unknown");
            let doc = ty.and_then(|t| crate::tlua_migrate::inline_type(&t).map(|_| t)).map(|t| format!("---@type {t}\n")).unwrap_or_default();
            body.push_str(&format!("\n{doc}{g} = nil\n"));
        }
        // The exports this file registers.
        for item in exports.iter().flat_map(|e| e.items.iter().chain(&e.other_side)) {
            if !item.location.as_ref().is_some_and(|(p, _)| crate::workspace::key(p) == crate::workspace::key(path)) {
                continue;
            }
            let ty = item.ty.as_deref().and_then(crate::luacats::parse_type);
            body.push_str(&format!("\n{}", doc_lines(&item.doc)));
            match ty {
                Some(DocType::Fun(f)) => {
                    let params: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
                    body.push_str(&format!("{}exports('{}', function({}) end)\n", fun_doc(&f), item.name, params.join(", ")));
                }
                Some(ty) => body.push_str(&format!("do\n    ---@type {}\n    local value\n    exports('{}', value)\nend\n", view(&ty), item.name)),
                None => body.push_str(&format!("exports('{}', nil)\n", item.name)),
            }
        }
        // Names it computes: the list is not known in full.
        if ws.computed_exports(path) {
            body.push_str("\n---@type string\nlocal computed\nexports(computed, nil)\n");
        }
        // Its `declare` statements, as comments LuaLS skips.
        for d in tree.descendants().filter(|n| n.kind() == DECLARE_STAT) {
            body.push('\n');
            for line in text[d.text_range()].lines() {
                body.push_str(&format!("{DECLARE}{line}\n"));
            }
        }
        if body.is_empty() {
            continue;
        }
        // In a project, the place of the `.lua` it builds to (`src` left out).
        let rel = crate::manifest_name(path).strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        out.push(MetaFile { name: meta_name(&rel), text: format!("---@meta\n{MARKER}\n{body}") });
    }
    out
}

/// Where the value written to the name at `range` starts (`x = value`).
fn written_value(root: &SyntaxNode, range: cfx_lua_syntax::TextRange) -> Option<SyntaxNode> {
    let target = root.covering_element(range).into_node().or_else(|| root.covering_element(range).parent())?;
    let target = target.ancestors().find(|n| n.parent().is_some_and(|p| p.kind() == VAR_LIST))?;
    let stat = target.parent()?.parent().filter(|s| s.kind() == ASSIGN_STAT)?;
    let i = target.parent()?.children().position(|c| c == target)?;
    let values = stat.children().find(|c| c.kind() == EXPR_LIST)?;
    values.children().nth(i)
}

/// The globals a meta body sets.
fn written_globals(body: &str) -> std::collections::HashSet<String> {
    let parse = crate::parse_dialect(body, false);
    let names = crate::names(&parse, body);
    crate::workspace::global_writes(&parse, body, &names).into_iter().collect()
}

/// An interface as a `---@class (exact)` block.
fn class_text(c: &crate::api::ClassDef) -> String {
    let g = if c.generics.is_empty() { String::new() } else { format!("<{}>", c.generics.join(", ")) };
    let parents: Vec<String> = c.parent_types.iter().map(view).collect();
    let extends = if parents.is_empty() { String::new() } else { format!(" : {}", parents.join(", ")) };
    let mut s = format!("\n---@class (exact) {}{g}{extends}\n", c.name);
    for f in &c.fields {
        let (q, ty) = match &f.ty {
            DocType::Optional(inner) => ("?", view(inner)),
            ty => ("", view(ty)),
        };
        let desc = f.desc.lines().next().map(|d| format!(" {d}")).unwrap_or_default();
        s.push_str(&format!("---@field {}{q} {ty}{desc}\n", f.name));
    }
    for (k, v) in &c.indexes {
        s.push_str(&format!("---@field [{}] {}\n", view(k), view(v)));
    }
    s
}

/// A doc's text lines (not its tags) as `---` lines.
fn doc_lines(doc: &str) -> String {
    doc.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('@')).map(|l| format!("---{l}\n")).collect()
}

/// `---@param` / `---@return` lines for a function type.
fn fun_doc(f: &FunType) -> String {
    let mut s = String::new();
    for p in &f.params {
        let q = if p.optional { "?" } else { "" };
        s.push_str(&format!("---@param {}{q} {}\n", p.name, p.ty.as_ref().map_or("any".to_string(), view)));
    }
    for r in &f.rets {
        let q = if r.optional { "?" } else { "" };
        let name = r.name.as_ref().map(|n| format!(" {n}")).unwrap_or_default();
        s.push_str(&format!("---@return {}{q}{name}\n", view(&r.ty)));
    }
    s
}

/// The global functions a file defines at its top level and the globals it
/// gives a type there (`Config = {...} as Config`), as declarations.
fn globals_text(root: &SyntaxNode, names: &crate::Names, text: &str) -> String {
    let Some(block) = root.children().find(|c| c.kind() == BLOCK) else { return String::new() };
    let local = |name: &str| names.decls.iter().any(|d| d.name == name && matches!(d.kind, crate::names::DeclKind::Local | crate::names::DeclKind::LocalFunction));
    let mut tables: Vec<String> = Vec::new();
    let mut out = String::new();
    for stat in block.children() {
        match stat.kind() {
            FUNCTION_STAT if !stat.children_with_tokens().any(|e| e.kind() == EXPORT_KW) => {
                let Some(fname) = stat.children().find(|c| c.kind() == FUNC_NAME) else { continue };
                let full = text[fname.text_range()].split_whitespace().collect::<String>();
                let root_name = full.split(['.', ':']).next().unwrap_or_default().to_string();
                if local(&root_name) {
                    continue;
                }
                let Some(body) = stat.children().find(|c| c.kind() == FUNC_BODY) else { continue };
                let params: Vec<String> = body
                    .children()
                    .find(|c| c.kind() == PARAM_LIST)
                    .map(|l| l.children().filter(|c| c.kind() == PARAM).map(|p| crate::util::param_name(&p)).collect())
                    .unwrap_or_default();
                let mut s = String::new();
                if full.contains(['.', ':']) && !tables.contains(&root_name) {
                    s.push_str(&format!("\n{root_name} = {root_name} or {{}}\n"));
                    tables.push(root_name);
                }
                s.push('\n');
                s.push_str(&tags_text(&crate::tlua::function_tags(&body)));
                s.push_str(&format!("function {full}({}) end\n", params.join(", ")));
                out.push_str(&s);
            }
            ASSIGN_STAT => {
                let lists: Vec<SyntaxNode> = stat.children().filter(|c| matches!(c.kind(), VAR_LIST | EXPR_LIST)).collect();
                let [targets, values] = lists.as_slice() else { continue };
                let (targets, values): (Vec<SyntaxNode>, Vec<SyntaxNode>) = (targets.children().collect(), values.children().collect());
                let ([t], [v]) = (targets.as_slice(), values.as_slice()) else { continue };
                let name = text[t.text_range()].trim().to_string();
                if t.kind() != NAME_EXPR || local(&name) {
                    continue;
                }
                // `F = function(...) end`: as `function F(...) end`.
                if v.kind() == FUNCTION_EXPR
                    && let Some(body) = v.children().find(|c| c.kind() == FUNC_BODY)
                {
                    let params: Vec<String> = body
                        .children()
                        .find(|c| c.kind() == PARAM_LIST)
                        .map(|l| l.children().filter(|c| c.kind() == PARAM).map(|p| crate::util::param_name(&p)).collect())
                        .unwrap_or_default();
                    out.push_str(&format!("\n{}function {name}({}) end\n", tags_text(&crate::tlua::function_tags(&body)), params.join(", ")));
                    tables.push(name);
                    continue;
                }
                if v.kind() != CAST_EXPR {
                    continue;
                }
                let Some(ty) = v.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c))) else { continue };
                // `as const`: the literal shape (no `---@type` when a value is
                // not a literal).
                let ty = if ty == crate::luacats::DocType::Name("const".to_string()) {
                    match v.first_child().and_then(|x| crate::types::const_literal_shape(&x, 0)) {
                        Some(t) => t,
                        None => continue,
                    }
                } else {
                    ty
                };
                out.push_str(&format!("\n---@type {}\n{name} = nil\n", view(&ty)));
                tables.push(name);
            }
            _ => {}
        }
    }
    out
}

/// A function's tags as `---@` lines.
fn tags_text(tags: &[Tag]) -> String {
    let mut s = String::new();
    for t in tags {
        match t {
            Tag::Generic { names } => {
                let g: Vec<String> = names.iter().map(|(n, b)| b.as_ref().map_or(n.clone(), |b| format!("{n}: {}", view(b)))).collect();
                s.push_str(&format!("---@generic {}\n", g.join(", ")));
            }
            Tag::Param { name, optional, ty, .. } => {
                let q = if *optional { "?" } else { "" };
                s.push_str(&format!("---@param {name}{q} {}\n", ty.as_ref().map_or("any".to_string(), view)));
            }
            Tag::Return { rets, .. } => {
                let r: Vec<String> = rets.iter().map(|r| format!("{}{}", view(&r.ty), if r.optional { "?" } else { "" })).collect();
                s.push_str(&format!("---@return {}\n", r.join(", ")));
            }
            _ => {}
        }
    }
    s
}
