//! A resource's TypeScript sources, read for what Lua code reaches: the exports
//! they register and the events they handle or send. Not a parser: a scan that
//! steps over comments, strings, template literals and regular expressions and
//! reads calls whose first argument is a string literal.

use crate::fx::HashMap;
use crate::manifest::FileSide;
use std::path::{Path, PathBuf};

/// One export a TypeScript file registers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TsExport {
    pub name: String,
    /// `provideExport('qb-core', 'Name', fn)`: answered for that resource name.
    pub provided: Option<String>,
    pub side: FileSide,
    pub file: PathBuf,
    /// Byte offset of the name's string literal.
    pub offset: u32,
    /// (name, TypeScript type, optional); `None` when the value is not an
    /// inline function.
    pub params: Option<Vec<(String, Option<String>, bool)>>,
    /// The JSDoc comment above the call, without its `*`s.
    pub doc: String,
    /// The return type written (`None` for an `async` function: Lua gets no
    /// value it can wait on in a way this follows).
    pub ret_text: Option<String>,
    /// The parameters' and the return's types as LuaCATS types, read with the
    /// resource's type declarations (`None`: not written or not followed).
    pub param_types: Vec<Option<crate::luacats::DocType>>,
    pub ret: Option<crate::luacats::DocType>,
}

/// One event a TypeScript file handles or sends (the net event it travels as:
/// `aicore:cb:<name>` for the lib's callbacks).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TsEvent {
    pub name: String,
    pub side: FileSide,
    pub file: PathBuf,
    pub offset: u32,
    pub handler: bool,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct TsIndex {
    pub exports: Vec<TsExport>,
    pub events: Vec<TsEvent>,
}

/// Folders that hold no resource code (dependencies, build output, the NUI).
const SKIP: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "build",
    "out",
    "web",
    "ui",
    "nui",
    "html",
    "stream",
    "stream_enhanced",
    "test",
    "tests",
    "__tests__",
];

/// Whether a changed file is one `index` reads, from its path inside the
/// resource (`rel`, `/` separators).
pub(crate) fn is_source(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let Some(name) = parts.pop() else { return false };
    (name.ends_with(".ts") || name.ends_with(".tsx") || name.ends_with(".mts") || name.ends_with(".cts"))
        && !name.ends_with(".d.ts")
        && !name.contains(".test.")
        && !name.contains(".spec.")
        && !parts.iter().any(|p| SKIP.contains(p))
}

/// The TypeScript files of a resource, with the side their path names.
fn sources(root: &Path) -> Vec<(PathBuf, FileSide)> {
    fn go(dir: &Path, side: FileSide, out: &mut Vec<(PathBuf, FileSide)>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 12 && !SKIP.contains(&name.as_str()) {
                    let side = match (side, name.as_str()) {
                        (FileSide::Unknown, "client") => FileSide::Client,
                        (FileSide::Unknown, "server") => FileSide::Server,
                        (FileSide::Unknown, "shared" | "common") => FileSide::Shared,
                        (s, _) => s,
                    };
                    go(&path, side, out, depth + 1);
                }
            } else if (name.ends_with(".ts")
                || name.ends_with(".tsx")
                || name.ends_with(".mts")
                || name.ends_with(".cts"))
                && !name.ends_with(".d.ts")
                && !name.contains(".test.")
                && !name.contains(".spec.")
            {
                out.push((path, side));
            }
        }
    }
    let mut out = Vec::new();
    go(root, FileSide::Unknown, &mut out, 0);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The names a file imports from a package (`import { A, B as C } from
/// "pkg"`, `import D from "pkg"`; a path starting with `.` or `/` is the
/// resource's own).
fn package_imports(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("import ") {
        let at_start = i == 0 || rest.as_bytes()[i - 1] == b'\n';
        rest = &rest[i + 7..];
        if !at_start {
            continue;
        }
        let Some(from) = rest.find(" from ") else { break };
        let head = &rest[..from];
        let spec = rest[from + 6..].trim_start();
        if head.contains(';') || !spec.starts_with(['"', '\'']) || spec[1..].starts_with(['.', '/']) {
            continue;
        }
        let head = head.trim().trim_start_matches("type ").trim();
        let (default, braces) = match head.find('{') {
            Some(b) => (&head[..b], head[b + 1..].split('}').next().unwrap_or("")),
            None => (head, ""),
        };
        for part in default.split(',').chain(braces.split(',')) {
            let local = part.trim().trim_start_matches("type ").rsplit(" as ").next().unwrap_or("").trim();
            if !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
                out.push(local.to_string());
            }
        }
    }
    out
}

/// The exports and events of a resource's TypeScript sources.
pub(crate) fn index(root: &Path) -> TsIndex {
    let mut out = TsIndex::default();
    let mut texts = Vec::new();
    for (file, side) in sources(root) {
        let Some(bytes) = super::read_capped(&file, 4 << 20) else { continue };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        scan(&text, &file, side, &mut out);
        texts.push((file, text));
    }
    // The exports' types, read with every declaration of the resource; a name
    // the export's file takes from a package is not followed (another file
    // may declare one of the same name).
    if out.exports.iter().any(|e| e.ret_text.is_some() || e.params.iter().flatten().any(|(_, t, _)| t.is_some())) {
        let decls = super::nui::declarations(texts.iter().map(|(_, t)| t.as_str()));
        let mut own: HashMap<PathBuf, HashMap<String, super::nui::Decl>> = HashMap::default();
        for e in &mut out.exports {
            let decls = match texts
                .iter()
                .find(|(f, _)| *f == e.file)
                .map(|(_, t)| package_imports(t))
                .filter(|n| n.iter().any(|n| decls.contains_key(n)))
            {
                Some(names) => own.entry(e.file.clone()).or_insert_with(|| {
                    decls.iter().filter(|(k, _)| !names.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
                }),
                None => &decls,
            };
            // `import { Mode as M } from './types'`: the file's `M` is `Mode`.
            let renames =
                texts.iter().find(|(f, _)| *f == e.file).map(|(_, t)| super::nui::local_aliases(t)).unwrap_or_default();
            let ty = |t: &str| super::nui::lua_type(&super::nui::unalias(t, &renames), decls);
            e.param_types = e
                .params
                .iter()
                .flatten()
                .map(|(n, t, _)| t.as_deref().filter(|_| !n.starts_with("...")).and_then(ty))
                .collect();
            e.ret = e.ret_text.as_deref().and_then(ty);
        }
    }
    out
}

/// The calls a scan reads, with what the first string names.
enum Kind {
    /// `registerExport(name, fn)` (also under the first letter's other case).
    Export {
        twin: bool,
    },
    /// `provideExport(resource, name, fn)`.
    Provide,
    Handler,
    Trigger,
    CallbackHandler,
    CallbackTrigger,
}

fn kind(name: &str) -> Option<Kind> {
    Some(match name {
        "exports" => Kind::Export { twin: false },
        "registerExport" => Kind::Export { twin: true },
        "provideExport" => Kind::Provide,
        "on"
        | "onNet"
        | "addEventListener"
        | "addNetEventListener"
        | "AddEventHandler"
        | "RegisterNetEvent"
        | "onClientEvent"
        | "onServerEvent" => Kind::Handler,
        "emit"
        | "emitNet"
        | "TriggerEvent"
        | "TriggerServerEvent"
        | "TriggerClientEvent"
        | "TriggerLatentServerEvent"
        | "TriggerLatentClientEvent" => Kind::Trigger,
        "onClientCallback" | "onServerCallback" => Kind::CallbackHandler,
        "triggerServerCallback" | "triggerClientCallback" => Kind::CallbackTrigger,
        _ => return None,
    })
}

/// What `tokens` meets in code: a word with the byte and the word before it
/// (`prev` is `.` for a member, `"` after a string), or a `/** */` comment.
pub(super) enum Tok<'a> {
    Word { word: &'a str, start: usize, end: usize, prev: u8, prev_word: &'a str },
    Doc { comment: &'a str, end: usize },
}

/// Walks a TypeScript file's words, stepping over comments, strings, template
/// literals and regular expressions.
pub(super) fn tokens<'a>(text: &'a str, mut f: impl FnMut(Tok<'a>)) {
    let b = text.as_bytes();
    let mut i = 0;
    // The last significant byte (decides whether a `/` starts a regular
    // expression) and the word right before.
    let mut prev: u8 = b';';
    let mut prev_word: &str = "";
    while i < b.len() {
        let c = b[i];
        match c {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = text[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                if b.get(i + 2) == Some(&b'*') {
                    f(Tok::Doc { comment: &text[i..end], end });
                }
                i = end;
            }
            b'\'' | b'"' => {
                i = skip_string(b, i);
                prev = b'"';
            }
            b'`' => {
                i = skip_template(b, i);
                prev = b'"';
            }
            b'/' if regex_allowed(prev, prev_word) => {
                i = skip_regex(b, i);
                prev = b'"';
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'$' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                    i += 1;
                }
                let word = &text[start..i];
                f(Tok::Word { word, start, end: i, prev, prev_word });
                prev = b'a';
                prev_word = word;
                continue;
            }
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            _ => {
                prev = c;
                i += 1;
            }
        }
        prev_word = "";
    }
}

/// Reads one file into `out`.
pub(crate) fn scan(text: &str, file: &Path, side: FileSide, out: &mut TsIndex) {
    let b = text.as_bytes();
    // The last JSDoc comment and where it ended.
    let mut doc: Option<(String, usize)> = None;
    tokens(text, |t| match t {
        Tok::Doc { comment, end } => doc = Some((jsdoc(comment), end)),
        Tok::Word { word, start, end, prev, prev_word } => {
            let member = prev == b'.';
            // `globalThis.exports(` / `global.exports(`.
            let global_member = member
                && word == "exports"
                && (text[..start].ends_with("globalThis.") || text[..start].ends_with("global."));
            if (!member || global_member)
                && prev_word != "function"
                && let Some(k) = kind(word)
                && let Some(open) = next_char(b, end).filter(|&j| b[j] == b'(')
            {
                let doc_text =
                    doc.as_ref().filter(|(_, e)| only_space_or_export(&text[*e..start])).map(|(d, _)| d.clone());
                call(text, open, k, doc_text.unwrap_or_default(), file, side, out);
            }
        }
    });
}

/// Reads the arguments of a call (`open` is its `(`).
fn call(text: &str, open: usize, k: Kind, doc: String, file: &Path, side: FileSide, out: &mut TsIndex) {
    let b = text.as_bytes();
    let Some((first, first_at, after)) = string_arg(text, open + 1) else { return };
    let event = |name: String, handler: bool, out: &mut TsIndex| {
        out.events.push(TsEvent { name, side, file: file.to_path_buf(), offset: first_at as u32, handler });
    };
    match k {
        Kind::Handler => event(first, true, out),
        Kind::Trigger => event(first, false, out),
        Kind::CallbackHandler => event(format!("{}{first}", crate::plugin::callback_prefix()), true, out),
        Kind::CallbackTrigger => event(format!("{}{first}", crate::plugin::callback_prefix()), false, out),
        Kind::Export { twin } => {
            let sig = next_char(b, after).filter(|&j| b[j] == b',').and_then(|j| value_signature(text, j + 1));
            let (params, ret_text) = (sig.as_ref().map(|s| s.params.clone()), sig.as_ref().and_then(lua_ret));
            let mut names = vec![first.clone()];
            if twin && let Some(c) = first.chars().next() {
                let other: String =
                    if c.is_uppercase() { c.to_lowercase().collect() } else { c.to_uppercase().collect() };
                let twin = format!("{other}{}", &first[c.len_utf8()..]);
                if twin != first {
                    names.push(twin);
                }
            }
            for name in names {
                out.exports.push(TsExport {
                    name,
                    provided: None,
                    side,
                    file: file.to_path_buf(),
                    offset: first_at as u32,
                    params: params.clone(),
                    doc: doc.clone(),
                    ret_text: ret_text.clone(),
                    param_types: Vec::new(),
                    ret: None,
                });
            }
        }
        Kind::Provide => {
            let Some((name, name_at, after)) =
                next_char(b, after).filter(|&j| b[j] == b',').and_then(|j| string_arg(text, j + 1))
            else {
                return;
            };
            let sig = next_char(b, after).filter(|&j| b[j] == b',').and_then(|j| value_signature(text, j + 1));
            let (params, ret_text) = (sig.as_ref().map(|s| s.params.clone()), sig.as_ref().and_then(lua_ret));
            out.exports.push(TsExport {
                name,
                provided: Some(first),
                side,
                file: file.to_path_buf(),
                offset: name_at as u32,
                params,
                doc,
                ret_text,
                param_types: Vec::new(),
                ret: None,
            });
        }
    }
}

/// A string literal argument starting at or after `at` (whitespace and
/// comments skipped): its value, its offset and the byte after it. A template
/// with `${` is not a literal.
pub(super) fn string_arg(text: &str, at: usize) -> Option<(String, usize, usize)> {
    let b = text.as_bytes();
    let s = next_char(b, at)?;
    let q = b[s];
    if !matches!(q, b'\'' | b'"' | b'`') {
        return None;
    }
    let end = if q == b'`' { skip_template(b, s) } else { skip_string(b, s) };
    let inner = text.get(s + 1..end.checked_sub(1)?)?;
    if inner.contains('\\')
        || inner.contains('\n')
        || (q == b'`' && inner.contains("${"))
        || inner.is_empty()
        || inner.len() > 200
    {
        return None;
    }
    Some((inner.to_string(), s, end))
}

/// The return type Lua gets: FiveM waits for a `Promise<T>` an export
/// returns (an `async` one too) and hands Lua the `T` (tested on a server,
/// 2026-12-08: a call in a thread got the value of one that waits).
fn lua_ret(s: &Signature) -> Option<String> {
    let r = s.ret.as_deref()?.trim();
    let balanced = |x: &str| {
        let mut depth = 0i32;
        x.chars().all(|c| {
            depth += match c {
                '<' => 1,
                '>' => -1,
                _ => 0,
            };
            depth >= 0
        }) && depth == 0
    };
    match r.strip_prefix("Promise<").and_then(|x| x.strip_suffix('>')) {
        Some(inner) if balanced(inner) => Some(inner.trim().to_string()),
        Some(_) => None,
        None if r.starts_with("Promise") => None,
        None => Some(r.to_string()),
    }
}

/// The signature of an export's value: an inline function, or a name the
/// file defines as one (`function name(`, `const name = (` / `function`).
fn value_signature(text: &str, at: usize) -> Option<Signature> {
    if let Some(s) = fn_signature(text, at) {
        return Some(s);
    }
    let b = text.as_bytes();
    let s = next_char(b, at)?;
    let len = text[s..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(text.len() - s);
    if len == 0 || next_char(b, s + len).is_none_or(|j| b[j] != b')') {
        return None;
    }
    let name = &text[s..s + len];
    // The one definition of the name in the file.
    let mut found = None;
    let mut count = 0;
    tokens(text, |t| {
        let Tok::Word { word, end, prev_word, .. } = t else { return };
        if word != name {
            return;
        }
        let at = if prev_word == "function" {
            Some(end)
        } else if matches!(prev_word, "const" | "let" | "var") {
            // A function value: `(`, `<T>(`, `async`, `function` or `a =>`
            // (not a call such as `wrap(inner)`).
            next_char(b, end).filter(|&j| b[j] == b'=' && b.get(j + 1) != Some(&b'=')).map(|j| j + 1).filter(|&v| {
                let Some(s) = next_char(b, v) else { return false };
                let word = text[s..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                    .unwrap_or(text.len() - s);
                matches!(b[s], b'(' | b'<')
                    || matches!(&text[s..s + word], "async" | "function")
                    || (word > 0 && next_char(b, s + word).is_some_and(|k| text[k..].starts_with("=>")))
            })
        } else {
            None
        };
        if let Some(at) = at {
            count += 1;
            found = Some(at);
        }
    });
    if count != 1 {
        return None;
    }
    // After `function name` or `name =`: the parameters, or the value.
    fn_signature(text, found?)
}

/// The parameters of an inline function value (`(a: number, b?) => ...`,
/// `async (a) =>`, `function (a) {`, `a => ...`).
pub(super) fn fn_params(text: &str, at: usize) -> Option<Vec<(String, Option<String>, bool)>> {
    fn_signature(text, at).map(|s| s.params)
}

/// An inline function value's signature.
pub(super) struct Signature {
    /// (name, TypeScript type, optional).
    pub params: Vec<(String, Option<String>, bool)>,
    /// The return type written (`): T =>`, `): T {`).
    pub ret: Option<String>,
}

pub(super) fn fn_signature(text: &str, at: usize) -> Option<Signature> {
    let b = text.as_bytes();
    let mut s = next_char(b, at)?;
    for kw in ["async", "function"] {
        if text[s..].starts_with(kw) && b.get(s + kw.len()).is_some_and(|c| !c.is_ascii_alphanumeric() && *c != b'_') {
            s = next_char(b, s + kw.len())?;
        }
    }
    // `function name(`, `a => ...`; a generic `<T>(` below.
    if b.get(s).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$') {
        let rest = &text[s..];
        let word_len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(rest.len());
        let after = next_char(b, s + word_len)?;
        if b[after] == b'=' && b.get(after + 1) == Some(&b'>') {
            return Some(Signature { params: vec![(rest[..word_len].to_string(), None, false)], ret: None });
        }
        s = after;
    }
    if b.get(s) == Some(&b'<') {
        s = next_char(b, matching(b, s, b'<', b'>')? + 1)?;
    }
    if b.get(s) != Some(&b'(') {
        return None;
    }
    let close = matching(b, s, b'(', b')')?;
    let mut params = Vec::new();
    for part in split_top(&text[s + 1..close]) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let (p, rest) = match p.strip_prefix("...") {
            Some(r) => (r, true),
            None => (p, false),
        };
        let name_end = p.find([':', '=', '?']).unwrap_or(p.len());
        let name = p[..name_end].trim();
        // A destructured parameter: one value, named after its shape.
        let name = if name.starts_with('{') || name.starts_with('[') { "options" } else { name };
        let after = &p[name_end..];
        let optional = after.starts_with('?') || split_top_eq(after).is_some();
        let ty = after
            .trim_start_matches('?')
            .strip_prefix(':')
            .map(|t| split_top_eq(t).map_or(t, |i| &t[..i]).trim().to_string())
            .filter(|t| !t.is_empty());
        params.push((if rest { format!("...{name}") } else { name.to_string() }, ty, optional || rest));
    }
    Some(Signature { params, ret: return_type(text, close + 1) })
}

/// The return type after a parameter list's `)`: `: T` up to the body (`=>`
/// or `{`; an object type `{ ... }` is the type itself).
fn return_type(text: &str, at: usize) -> Option<String> {
    let b = text.as_bytes();
    let colon = next_char(b, at).filter(|&j| b[j] == b':')?;
    let start = next_char(b, colon + 1)?;
    if b[start] == b'{' {
        let close = matching(b, start, b'{', b'}')?;
        return Some(text[start..=close].to_string());
    }
    let mut depth = 0i32;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_string(b, i);
                continue;
            }
            b'(' | b'[' | b'<' => depth += 1,
            b')' | b']' => depth -= 1,
            b'>' if b[i - 1] != b'=' => depth -= 1,
            b'=' if depth == 0 && b.get(i + 1) == Some(&b'>') => break,
            b'{' | b';' | b',' | b'\n' if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    let t = text[start..i].trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Splits on commas outside brackets, braces, parentheses and generics.
pub(super) fn split_top(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, 0);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'>' if i > 0 && b[i - 1] != b'=' => depth -= 1,
            b'\'' | b'"' => {
                i = skip_string(b, i);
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

/// The `=` of a default value, outside brackets (not `=>`).
fn split_top_eq(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'>' if i > 0 && b[i - 1] != b'=' => depth -= 1,
            b'=' if depth == 0
                && b.get(i + 1) != Some(&b'>')
                && (i == 0 || !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>')) =>
            {
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

/// The index of the bracket closing the one at `open`.
pub(super) fn matching(b: &[u8], open: usize, l: u8, r: u8) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            c if c == l => depth += 1,
            c if c == r && !(r == b'>' && i > 0 && b[i - 1] == b'=') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'\'' | b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'`' => {
                i = skip_template(b, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The first byte at or after `at` that is not whitespace or a comment.
pub(super) fn next_char(b: &[u8], mut at: usize) -> Option<usize> {
    while at < b.len() {
        match b[at] {
            c if c.is_ascii_whitespace() => at += 1,
            b'/' if b.get(at + 1) == Some(&b'/') => {
                while at < b.len() && b[at] != b'\n' {
                    at += 1;
                }
            }
            b'/' if b.get(at + 1) == Some(&b'*') => {
                at += 2;
                while at + 1 < b.len() && !(b[at] == b'*' && b[at + 1] == b'/') {
                    at += 1;
                }
                at += 2;
            }
            _ => return Some(at),
        }
    }
    None
}

/// The byte after a quoted string starting at `at`.
pub(super) fn skip_string(b: &[u8], at: usize) -> usize {
    let q = b[at];
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == q => return i + 1,
            b'\n' => return i,
            _ => i += 1,
        }
    }
    b.len()
}

/// The byte after a template literal starting at `at`, its `${...}` included.
pub(super) fn skip_template(b: &[u8], at: usize) -> usize {
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => return i + 1,
            b'$' if b.get(i + 1) == Some(&b'{') => {
                // The expression up to its closing brace.
                let mut depth = 0;
                i += 1;
                while i < b.len() {
                    match b[i] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        b'\'' | b'"' => {
                            i = skip_string(b, i);
                            continue;
                        }
                        b'`' => {
                            i = skip_template(b, i);
                            continue;
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    b.len()
}

/// Whether a `/` after this byte (or keyword) starts a regular expression.
fn regex_allowed(prev: u8, word: &str) -> bool {
    if !word.is_empty() {
        return matches!(
            word,
            "return"
                | "typeof"
                | "case"
                | "do"
                | "else"
                | "in"
                | "of"
                | "new"
                | "delete"
                | "void"
                | "throw"
                | "yield"
                | "await"
        );
    }
    matches!(
        prev,
        b'(' | b','
            | b'='
            | b':'
            | b'['
            | b'!'
            | b'&'
            | b'|'
            | b'?'
            | b'{'
            | b'}'
            | b';'
            | b'+'
            | b'-'
            | b'*'
            | b'%'
            | b'<'
            | b'>'
            | b'~'
            | b'^'
    )
}

/// The byte after a regular expression literal starting at `at`.
fn skip_regex(b: &[u8], at: usize) -> usize {
    let mut i = at + 1;
    let mut class = false;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'[' => {
                class = true;
                i += 1;
            }
            b']' => {
                class = false;
                i += 1;
            }
            b'/' if !class => {
                i += 1;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return i;
            }
            b'\n' => return i,
            _ => i += 1,
        }
    }
    b.len()
}

/// Only whitespace and `export` between a doc comment and a call.
fn only_space_or_export(s: &str) -> bool {
    s.split_whitespace().all(|w| w == "export")
}

/// A `/** ... */` comment's text: lines without their leading `*`.
fn jsdoc(comment: &str) -> String {
    let inner = comment.trim_start_matches("/**").trim_end_matches("*/");
    inner
        .lines()
        .map(|l| l.trim().trim_start_matches('*').trim())
        .skip_while(|l| l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> TsIndex {
        let mut out = TsIndex::default();
        scan(text, Path::new("x.ts"), FileSide::Server, &mut out);
        out
    }

    #[test]
    fn exports_and_events() {
        let text = r#"
import { registerExport, provideExport } from "@aicore8/lib/server";
// registerExport("Commented", () => 1);
const s = "registerExport('InString', 1)";
const t = `onNet("in:template", ${f("x")})`;
const r = /registerExport\("InRegex"/g;
/** Adds money.
 * @param source the player */
registerExport(
  "AddMoney",
  (source: number, account: string, amount = 0, reason?: string): boolean => true,
);
export function x() {}
registerExport("getCore", getCore);
exports('Plain', async function (a, { b }, ...rest: unknown[]) {});
provideExport("qb-core", "GetCoreObject", () => core);
obj.registerExport("Member", 1);
function registerExport(name: string) {}
onNet("app:buy", (item: string) => {});
emitNet("app:done", source, 1);
on(`__cfx_export_${res}_x`, () => {});
onClientCallback("app:shop", { args: ([a]) => [a] }, (source, a) => a);
triggerServerCallback("app:other", []);
"#;
        let x = run(text);
        let names: Vec<(&str, Option<&str>)> =
            x.exports.iter().map(|e| (e.name.as_str(), e.provided.as_deref())).collect();
        assert_eq!(
            names,
            [
                ("AddMoney", None),
                ("addMoney", None),
                ("getCore", None),
                ("GetCore", None),
                ("Plain", None),
                ("GetCoreObject", Some("qb-core"))
            ]
        );
        let add = &x.exports[0];
        assert_eq!(add.doc, "Adds money.\n@param source the player");
        let p: Vec<(&str, Option<&str>, bool)> =
            add.params.as_ref().unwrap().iter().map(|(n, t, o)| (n.as_str(), t.as_deref(), *o)).collect();
        assert_eq!(
            p,
            [
                ("source", Some("number"), false),
                ("account", Some("string"), false),
                ("amount", None, true),
                ("reason", Some("string"), true)
            ]
        );
        assert!(x.exports[2].params.is_none());
        let p: Vec<&str> = x.exports[4].params.as_ref().unwrap().iter().map(|(n, ..)| n.as_str()).collect();
        assert_eq!(p, ["a", "options", "...rest"]);
        let events: Vec<(&str, bool)> = x.events.iter().map(|e| (e.name.as_str(), e.handler)).collect();
        assert_eq!(
            events,
            [("app:buy", true), ("app:done", false), ("aicore:cb:app:shop", true), ("aicore:cb:app:other", false)]
        );
        assert_eq!(&text[add.offset as usize..add.offset as usize + 10], "\"AddMoney\"");
    }
}
