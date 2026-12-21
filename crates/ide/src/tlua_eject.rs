//! The one-way move from `.tlua` back to `.lua` (owner decision, 2026-12-21:
//! `.tlua` is dropped; plain Lua is checked by `cfx.strict: "full"`).
//!
//! Inline types become LuaCATS comments above their statement (`---@type`,
//! `---@param`, `---@return`, `---@generic`), an `interface` a `---@class
//! (exact)`, a `type` an `---@alias`, a `declare` the `---@event` /
//! `---@state` / `---@export` tags, a cast `--[[@as T]]`; `x!` loses its `!`.
//! `import` lines go and `export local X` / `export function f` become the
//! globals `X` / `f`: before modules a resource's files shared values through
//! globals, and they do again.

use crate::luacats::{DocType, Tag, view};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, SyntaxToken};

pub struct Ejected {
    pub text: String,
    /// The names `export` made global.
    pub exported: Vec<String>,
    /// What needs a hand (`declare global`).
    pub notes: Vec<String>,
}

fn first_token(n: &SyntaxNode) -> Option<SyntaxToken> {
    n.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !t.kind().is_trivia())
}

/// The start of the line holding `at`, and its indentation when only spaces
/// come before `at` on it.
fn line_of(text: &str, at: usize) -> (usize, Option<String>) {
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line..at];
    (line, before.chars().all(|c| c == ' ' || c == '\t').then(|| before.to_string()))
}

/// The added lines end in `\n`: a file mostly in `\r\n` gets it everywhere.
fn one_line_ending(text: &str) -> String {
    let crlf = text.matches("\r\n").count();
    if crlf * 2 <= text.matches('\n').count() {
        return text.replace("\r\n", "\n");
    }
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A callback moved to a line of its own (its tags above it) whose `end` is
/// still indented as the call was: its lines after `function` move right to
/// line up with it, as a formatter puts them. Lines inside a long string or
/// comment stay.
fn indent_callbacks(text: &str) -> String {
    let parse = cfx_lua_syntax::parse(text);
    let root = parse.syntax();
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).filter(|&s| s < text.len()).collect();
    let line_no = |at: usize| starts.partition_point(|&s| s <= at) - 1;
    let mut shift = vec![0usize; starts.len()];
    for f in root.descendants().filter(|n| n.kind() == FUNCTION_EXPR) {
        let Some(kw) = first_token(&f) else { continue };
        let Some(end) = f.last_token() else { continue };
        let (Some(kw_indent), (_, Some(end_indent))) = (line_of(text, usize::from(kw.text_range().start())).1, line_of(text, usize::from(end.text_range().start()))) else {
            continue;
        };
        if end_indent.len() >= kw_indent.len() {
            continue;
        }
        let by = kw_indent.len() - end_indent.len();
        for s in &mut shift[line_no(usize::from(kw.text_range().start())) + 1..=line_no(usize::from(end.text_range().start()))] {
            *s += by;
        }
    }
    if shift.iter().all(|&s| s == 0) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 1024);
    for (i, &s) in starts.iter().enumerate() {
        let e = starts.get(i + 1).copied().unwrap_or(text.len());
        let line = &text[s..e];
        let inside = crate::util::token_at(&root, cfx_lua_syntax::TextSize::from(s as u32)).is_some_and(|t| usize::from(t.text_range().start()) < s && t.kind() != WHITESPACE);
        if shift[i] > 0 && !inside && !line.trim().is_empty() {
            out.extend(std::iter::repeat_n(' ', shift[i]));
        }
        out.push_str(line);
    }
    out
}

/// `at` moved back over the spaces before it.
fn back_over_spaces(text: &str, at: usize) -> usize {
    at - (text[..at].len() - text[..at].trim_end_matches([' ', '\t']).len())
}

fn tags_lines(tags: &[Tag]) -> Vec<String> {
    let mut out = Vec::new();
    // `function(_, _, id)`: LuaLS takes one `---@param _`.
    let mut seen = Vec::new();
    for t in tags {
        if let Tag::Param { name, .. } = t {
            if seen.contains(name) {
                continue;
            }
            seen.push(name.clone());
        }
        match t {
            Tag::Generic { names } => {
                let g: Vec<String> = names.iter().map(|(n, b)| b.as_ref().map_or(n.clone(), |b| format!("{n}: {}", view(b)))).collect();
                out.push(format!("---@generic {}", g.join(", ")));
            }
            Tag::Type { tys } => out.push(format!("---@type {}", tys.iter().map(view).collect::<Vec<_>>().join(", "))),
            Tag::Param { name, optional, ty, .. } => {
                let q = if *optional { "?" } else { "" };
                out.push(format!("---@param {name}{q} {}", ty.as_ref().map_or("any".to_string(), view)));
            }
            Tag::Return { rets, .. } => {
                let r: Vec<String> = rets
                    .iter()
                    .map(|r| {
                        let ty = view(&r.ty);
                        let q = if r.optional && !ty.ends_with('?') { "?" } else { "" };
                        let name = r.name.as_ref().map(|n| format!(" {n}")).unwrap_or_default();
                        format!("{ty}{q}{name}")
                    })
                    .collect();
                out.push(format!("---@return {}", r.join(", ")));
            }
            _ => {}
        }
    }
    out
}

fn class_lines(c: &crate::api::ClassDef) -> Vec<String> {
    let g = if c.generics.is_empty() { String::new() } else { format!("<{}>", c.generics.join(", ")) };
    let parents: Vec<String> = c.parent_types.iter().map(view).collect();
    let extends = if parents.is_empty() { String::new() } else { format!(" : {}", parents.join(", ")) };
    let mut out = vec![format!("---@class (exact) {}{g}{extends}", c.name)];
    for f in &c.fields {
        let (q, ty) = match &f.ty {
            DocType::Optional(inner) => ("?", view(inner)),
            ty => ("", view(ty)),
        };
        let desc = f.desc.lines().map(str::trim).filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" ");
        let desc = if desc.is_empty() { String::new() } else { format!(" {desc}") };
        out.push(format!("---@field {}{q} {ty}{desc}", f.name));
    }
    for (k, v) in &c.indexes {
        out.push(format!("---@field [{}] {}", view(k), view(v)));
    }
    out
}

/// How a file makes the global `declare global X: T` names: `_G.X = X` after
/// `local X = v` (or `export local X`, `local function X`), `X = v`, or `_G.X = v`.
struct GlobalDef {
    /// The statement the global's `---@type` goes above.
    def: SyntaxNode,
    /// `local X = v`: its `local` goes (an `export local` loses it anyway).
    local: Option<SyntaxToken>,
    /// The definition is typed inline already (`local X: T`).
    typed: bool,
    /// `_G.X = X`: deleted, plain Lua sets a global by name.
    copy: Option<SyntaxNode>,
}

fn global_definition(root: &SyntaxNode, name: &str) -> Option<GlobalDef> {
    let top = root.children().find(|c| c.kind() == BLOCK).unwrap_or_else(|| root.clone());
    let target = |s: &SyntaxNode| s.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()).map(|v| v.text().to_string());
    let value = |s: &SyntaxNode| s.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.text().to_string().trim().to_string());
    let stats: Vec<SyntaxNode> = top.children().collect();
    let g = format!("_G.{name}");
    let copy = stats.iter().find(|s| s.kind() == ASSIGN_STAT && target(s).as_deref() == Some(g.as_str()) && value(s).as_deref() == Some(name)).cloned();
    let local = stats.iter().find(|s| {
        let own = |t: &SyntaxToken| t.kind() == NAME && t.text() == name;
        (s.kind() == LOCAL_FUNCTION_STAT && s.children_with_tokens().filter_map(|e| e.into_token()).any(|t| own(&t))) || s.kind() == LOCAL_STAT && {
            let names: Vec<SyntaxNode> = s.children().filter(|c| c.kind() == LOCAL_NAME).collect();
            names.len() == 1 && names[0].children_with_tokens().filter_map(|e| e.into_token()).any(|t| t.kind() == NAME && t.text() == name)
        }
    });
    if let (Some(copy), Some(def)) = (copy.clone(), local) {
        let toks: Vec<SyntaxToken> = def.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| !t.kind().is_trivia()).collect();
        let exported = toks.first().is_some_and(|t| t.kind() == EXPORT_KW);
        // A function's type is its own `---@param`/`---@return` lines.
        let typed = def.kind() == LOCAL_FUNCTION_STAT || def.children().any(|l| l.kind() == LOCAL_NAME && l.children().any(|c| c.kind() == TYPE_ANNOT));
        return Some(GlobalDef { def: def.clone(), local: (!exported).then(|| toks.first().cloned()).flatten(), typed, copy: Some(copy) });
    }
    let plain = stats.iter().find(|s| s.kind() == ASSIGN_STAT && target(s).as_deref() == Some(name)).cloned();
    plain.or_else(|| stats.iter().find(|s| s.kind() == ASSIGN_STAT && target(s).as_deref() == Some(g.as_str())).cloned()).map(|def| GlobalDef { def, local: None, typed: false, copy: None })
}

/// A statement's whole lines, with the plain `--` comment lines directly above it.
fn statement_lines(text: &str, stat: &SyntaxNode) -> (usize, usize) {
    let start = first_token(stat).map_or(usize::from(stat.text_range().start()), |t| usize::from(t.text_range().start()));
    let (mut line, _) = line_of(text, start);
    while line > 0 {
        let prev = text[..line - 1].rfind('\n').map_or(0, |i| i + 1);
        let l = text[prev..line].trim();
        if l.starts_with("--") && !l.starts_with("---") {
            line = prev;
        } else {
            break;
        }
    }
    let end = usize::from(stat.text_range().end());
    let rest = &text[end..];
    (line, end + rest.find('\n').map_or(rest.len(), |i| i + 1))
}

fn declare_lines(n: &SyntaxNode, notes: &mut Vec<String>, typed: &mut Vec<(GlobalDef, String)>) -> Vec<String> {
    let d = crate::tlua::declarations(n);
    let mut out = Vec::new();
    for (name, f, _) in d.events {
        out.push(format!("---@event {name} {}", view(&DocType::Fun(Box::new(f)))));
    }
    for (bag, key, ty) in d.states {
        out.push(format!("---@state {bag}.{key} {}", view(&ty)));
    }
    for (res, name, f) in d.exports {
        out.push(format!("---@export {res}.{name} {}", view(&DocType::Fun(Box::new(f)))));
    }
    for (name, ty, _) in d.globals {
        match n.ancestors().last().and_then(|root| global_definition(&root, &name)) {
            Some(def) => typed.push((def, format!("---@type {}", view(&ty)))),
            None => {
                notes.push(format!("`declare global {name}: {}`: put `---@type {}` above the global's definition", view(&ty), view(&ty)));
                out.push(format!("-- declare global {name}: {}", view(&ty)));
            }
        }
    }
    out
}

/// The function a statement's doc comment binds (as `tlua::bound_function`).
fn bound_by_statement(f: &SyntaxNode) -> bool {
    f.parent().filter(|p| p.kind() == EXPR_LIST).is_some_and(|list| {
        list.first_child().as_ref() == Some(f) && list.parent().is_some_and(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT))
    })
}

/// Runs of blank lines (the deleted `import` and `declare` lines leave them)
/// become one, the file starts with its first line of text and ends with one
/// line break. Only the
/// whitespace between tokens changes: a long string keeps its lines.
fn tidy_blank_lines(text: &str) -> String {
    let parse = cfx_lua_syntax::parse(text);
    let mut out = String::with_capacity(text.len());
    let mut first = true;
    for t in parse.syntax().descendants_with_tokens().filter_map(|e| e.into_token()) {
        if t.kind() != WHITESPACE {
            out.push_str(t.text());
            first = false;
            continue;
        }
        let ws = t.text();
        let newlines = ws.matches('\n').count();
        let crlf = ws.contains("\r\n");
        let eol = if crlf { "\r\n" } else { "\n" };
        let indent = &ws[ws.rfind('\n').map_or(0, |i| i + 1)..];
        if first {
            // Before the first token: only its indentation.
            out.push_str(if newlines > 0 { indent } else { ws });
        } else if newlines > 2 {
            out.push_str(&format!("{eol}{eol}{indent}"));
        } else {
            out.push_str(ws);
        }
    }
    let body = out.trim_end_matches([' ', '\t', '\r', '\n']).len();
    if body < out.len() {
        let eol = if out[body..].contains("\r\n") { "\r\n" } else { "\n" };
        out.truncate(body);
        out.push_str(eol);
    }
    out
}

pub fn eject(text: &str) -> Result<Ejected, String> {
    let parse = cfx_lua_syntax::parse_tlua(text);
    if let Some(e) = parse.errors().first() {
        return Err(format!("syntax error: {e:?}"));
    }
    let root = parse.syntax();
    // (start, end, text): an insertion has start == end.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut exported = Vec::new();
    let mut notes = Vec::new();
    // `declare global X: T`: the `---@type T` goes above `X = v`.
    let mut typed: Vec<(GlobalDef, String)> = Vec::new();
    let at = |n: &SyntaxNode| first_token(n).map_or(usize::from(n.text_range().start()), |t| usize::from(t.text_range().start()));
    // Lines put above the statement starting at `start` (its own line).
    let above = |edits: &mut Vec<(usize, usize, String)>, start: usize, lines: Vec<String>| -> Result<(), String> {
        if lines.is_empty() {
            return Ok(());
        }
        let (line, indent) = line_of(text, start);
        let Some(indent) = indent else { return Err(format!("a typed statement does not start its line (offset {start})")) };
        edits.push((line, line, lines.iter().map(|l| format!("{indent}{l}\n")).collect()));
        Ok(())
    };
    // A statement replaced by doc lines (or by nothing): from its first token
    // to its end; the line goes too when nothing is left on it.
    let replace = |edits: &mut Vec<(usize, usize, String)>, n: &SyntaxNode, lines: Vec<String>| -> Result<(), String> {
        let start = at(n);
        let end = usize::from(n.text_range().end());
        let (line, indent) = line_of(text, start);
        let indent = indent.ok_or_else(|| format!("a type statement does not start its line (offset {start})"))?;
        if lines.is_empty() {
            let rest = &text[end..];
            let eol = rest.find('\n').map_or(rest.len(), |i| i + 1);
            if rest[..eol].trim().is_empty() {
                edits.push((line, end + eol, String::new()));
                return Ok(());
            }
            edits.push((start, end, String::new()));
            return Ok(());
        }
        let body: Vec<String> = lines.iter().enumerate().map(|(i, l)| if i == 0 { l.clone() } else { format!("{indent}{l}") }).collect();
        edits.push((start, end, body.join("\n")));
        Ok(())
    };
    let mut walk = root.preorder();
    while let Some(ev) = walk.next() {
        let rowan::WalkEvent::Enter(n) = ev else { continue };
        match n.kind() {
            INTERFACE_STAT => {
                let lines = crate::tlua::interfaces(&n).iter().flat_map(class_lines).collect();
                replace(&mut edits, &n, lines)?;
                walk.skip_subtree();
            }
            TYPE_ALIAS_STAT => {
                let lines = crate::tlua::type_aliases(&n)
                    .into_iter()
                    .map(|(name, g, ty)| {
                        let g = if g.is_empty() { String::new() } else { format!("<{}>", g.join(", ")) };
                        format!("---@alias {name}{g} {}", view(&ty))
                    })
                    .collect();
                replace(&mut edits, &n, lines)?;
                walk.skip_subtree();
            }
            DECLARE_STAT => {
                let lines = declare_lines(&n, &mut notes, &mut typed);
                replace(&mut edits, &n, lines)?;
                walk.skip_subtree();
            }
            IMPORT_STAT => {
                replace(&mut edits, &n, Vec::new())?;
                walk.skip_subtree();
            }
            TYPE_ANNOT | GENERIC_PARAMS => {
                let start = usize::from(n.text_range().start());
                edits.push((back_over_spaces(text, start), usize::from(n.text_range().end()), String::new()));
                walk.skip_subtree();
            }
            AS_TYPE => {
                let ty = n.children().find_map(|c| crate::tlua::doc_type(&c)).ok_or("a cast without a type")?;
                let start = usize::from(n.text_range().start());
                let cast = n.parent().ok_or("a cast outside an expression")?;
                let expr = cast.first_child().ok_or("a cast of nothing")?;
                let ty = view(&ty);
                let end = usize::from(n.text_range().end());
                let rest = &text[end..];
                let line_end = rest[..rest.find('\n').unwrap_or(rest.len())].trim().is_empty();
                // `--@as T` ends the line; inside it, `--[[@as T]]` (`--[=[@as T[]]=]`
                // when a `]]` in the type would end `--[[`).
                let eq = if ty.contains(']') { "=" } else { "" };
                let comment = if line_end { format!(" --@as {ty}") } else { format!(" --[{eq}[@as {ty}]{eq}]") };
                if matches!(expr.kind(), BINARY_EXPR | UNARY_EXPR) {
                    let e = at(&expr);
                    edits.push((e, e, "(".to_string()));
                    edits.push((back_over_spaces(text, start), usize::from(n.text_range().end()), format!("){comment}")));
                } else {
                    edits.push((back_over_spaces(text, start), usize::from(n.text_range().end()), comment));
                }
                walk.skip_subtree();
            }
            NON_NULL_EXPR => {
                if let Some(bang) = n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == BANG).last() {
                    edits.push((usize::from(bang.text_range().start()), usize::from(bang.text_range().end()), String::new()));
                }
            }
            SATISFIES_EXPR => return Err("`satisfies` has no LuaCATS form".to_string()),
            LOCAL_STAT | FUNCTION_STAT | LOCAL_FUNCTION_STAT | ASSIGN_STAT => {
                above(&mut edits, at(&n), tags_lines(&crate::tlua::stat_tags(&n)))?;
                // `export local X` -> `X`, `export function f` -> `function f`.
                let toks: Vec<SyntaxToken> = n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| !t.kind().is_trivia()).collect();
                if toks.first().is_some_and(|t| t.kind() == EXPORT_KW) {
                    let export = &toks[0];
                    let mut end = usize::from(export.text_range().end());
                    if n.kind() == LOCAL_STAT {
                        let local = toks.get(1).filter(|t| t.kind() == LOCAL_KW).ok_or("`export` without `local`")?;
                        end = usize::from(local.text_range().end());
                        for name in n.children().filter(|c| c.kind() == LOCAL_NAME) {
                            if let Some(t) = name.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME) {
                                exported.push(t.text().to_string());
                            }
                            // `<const>` / `<close>`: a global takes none.
                            if let Some(a) = name.children().find(|c| c.kind() == ATTRIB) {
                                edits.push((back_over_spaces(text, usize::from(a.text_range().start())), usize::from(a.text_range().end()), String::new()));
                            }
                        }
                        // `export local X: T` with no value: `X = nil`.
                        if !n.children().any(|c| c.kind() == EXPR_LIST) {
                            let end = usize::from(n.text_range().end());
                            edits.push((end, end, " = nil".to_string()));
                        }
                    } else if let Some(f) = n.children().find(|c| c.kind() == FUNC_NAME) {
                        exported.push(f.text().to_string().trim().to_string());
                    }
                    let rest = &text[end..];
                    end += rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    edits.push((usize::from(export.text_range().start()), end, String::new()));
                }
            }
            FUNCTION_EXPR if !bound_by_statement(&n) => {
                let Some(body) = n.children().find(|c| c.kind() == FUNC_BODY) else { continue };
                let lines = tags_lines(&crate::tlua::function_tags(&body));
                if lines.is_empty() {
                    continue;
                }
                let kw = at(&n);
                let (line, indent) = line_of(text, kw);
                // A table field `f = function`: the lines go above the field.
                let field = n.parent().filter(|p| p.kind() == FIELD_NAMED).map(|f| at(&f)).filter(|&f| line_of(text, f).1.is_some());
                match (indent, field) {
                    (Some(_), _) => above(&mut edits, kw, lines)?,
                    (None, Some(f)) => above(&mut edits, f, lines)?,
                    (None, None) => {
                        // A callback in a call: break the line before `function`.
                        let indent: String = text[line..].chars().take_while(|c| *c == ' ' || *c == '\t').collect::<String>() + "    ";
                        let body: String = lines.iter().map(|l| format!("\n{indent}{l}")).collect();
                        edits.push((back_over_spaces(text, kw), kw, format!("{body}\n{indent}")));
                    }
                }
            }
            _ => {}
        }
    }
    for (g, line) in typed {
        if !g.typed {
            above(&mut edits, at(&g.def), vec![line])?;
        }
        if let Some(local) = g.local {
            let s = usize::from(local.text_range().start());
            let rest = &text[usize::from(local.text_range().end())..];
            edits.push((s, usize::from(local.text_range().end()) + rest.len() - rest.trim_start_matches([' ', '\t']).len(), String::new()));
        }
        if let Some(copy) = g.copy {
            let (s, e) = statement_lines(text, &copy);
            edits.push((s, e, String::new()));
        }
    }
    // `---@tlua nostrict` on the first line: no meaning in `.lua`.
    if text.starts_with("---@tlua") {
        let eol = text.find('\n').map_or(text.len(), |i| i + 1);
        edits.push((0, eol, String::new()));
    }
    // Insertions before replacements at the same place.
    edits.sort_by_key(|(s, e, _)| (*s, *e));
    let mut out = String::with_capacity(text.len() + 4096);
    let mut pos = 0;
    for (s, e, t) in &edits {
        if *s < pos {
            return Err(format!("overlapping edits at offset {s}"));
        }
        out.push_str(&text[pos..*s]);
        out.push_str(t);
        pos = *e;
    }
    out.push_str(&text[pos..]);
    let out = one_line_ending(&tidy_blank_lines(&indent_callbacks(&out)));
    let check = cfx_lua_syntax::parse(&out);
    if let Some(e) = check.errors().first() {
        let at = usize::from(e.range.start()).min(out.len());
        let from = out[..at].char_indices().rev().nth(160).map_or(0, |(i, _)| i);
        let to = out[at..].char_indices().nth(60).map_or(out.len(), |(i, _)| at + i);
        return Err(format!("the result is not Lua: {}: {}\n----\n{}<<HERE>>{}\n----", e.code, e.message, &out[from..at], &out[at..to]));
    }
    Ok(Ejected { text: out, exported, notes })
}

#[cfg(test)]
mod tests {
    use super::eject;

    #[test]
    fn types_become_luacats() {
        let src = "\
interface Item {
    --- The label shown.
    label: string,
    price?: integer,
}
type Side = 'client' | 'server'
declare event 'shop:buy'(item: string, amount: integer)
import { getPrice } from '../shared/utils'

export local TAX <const>: number = 0.18
export local Store: Item
local count: integer, name: string = 0, 'x'
export local config: Item = GetConfig()
-- Also a global for other files.
_G.config = config
declare global config: Item
local Api = { n = 1 }
_G.Api = Api
declare global Api: Item
local function hook(n: number)
    return n
end
_G.hook = hook
declare global hook: typeof hook

export function buy(item: Item, n?: integer): boolean, string?
    local p = getPrice(item) as integer
    local q = p + 1 as number
    local list = {} as string[]
    print(tostring(p as number), list)
    return q > 0, nil
end

RegisterNetEvent('shop:buy', function(item: string, amount: integer)
    print(item!, amount)
    local s = [[
keep]]
    CreateThread(function(n: integer)
        print(n, s)
    end)
end)
";
        let e = eject(src).unwrap();
        assert_eq!(
            e.text,
            "\
---@class (exact) Item
---@field label string The label shown.
---@field price? integer
---@alias Side 'client'|'server'
---@event shop:buy fun(item: string, amount: integer)

---@type number
TAX = 0.18
---@type Item
Store = nil
---@type integer, string
local count, name = 0, 'x'
---@type Item
config = GetConfig()
---@type Item
Api = { n = 1 }
---@param n number
function hook(n)
    return n
end

---@param item Item
---@param n? integer
---@return boolean, string?
function buy(item, n)
    local p = getPrice(item) --@as integer
    local q = (p + 1) --@as number
    local list = {} --@as string[]
    print(tostring(p --[[@as number]]), list)
    return q > 0, nil
end

RegisterNetEvent('shop:buy',
    ---@param item string
    ---@param amount integer
    function(item, amount)
        print(item, amount)
        local s = [[
keep]]
        CreateThread(
            ---@param n integer
            function(n)
                print(n, s)
            end)
    end)
"
        );
        assert_eq!(e.exported, vec!["TAX", "Store", "config", "buy"]);
    }
}
