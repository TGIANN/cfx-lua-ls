//! Completion inside `---` doc comments (LuaLS `core/completion/completion.lua`,
//! `tryluaDocCate` / `tryluaDocBySource` / `tryluaDocOfFunction`) and LuaLS's
//! fuzzy name match (`core/matchkey.lua`).

use crate::assist::{Completion, CompletionKind, FileCtx};
use crate::names::{DeclKind, Names};
use crate::selection::token_at;
use crate::types::Choice;
use crate::{Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;
use std::collections::BTreeSet;

/// LuaLS's match of typed text against a name: a prefix (any case), or every
/// typed letter found in the name with the first at its start or at a word
/// boundary (`zac` matches `zabc`).
pub(crate) fn matchkey(input: &str, other: &str) -> bool {
    if input == other || input.is_empty() {
        return true;
    }
    if input.len() > other.len() {
        return false;
    }
    valid_first(input, other) && almost_same(input, other)
}

fn valid_first(input: &str, other: &str) -> bool {
    let (Some(first), Some(o0)) = (input.chars().next(), other.chars().next()) else { return false };
    let up = first.to_ascii_uppercase();
    if up == o0.to_ascii_uppercase() {
        return true;
    }
    // The first `up` after the start: fine unless it is a capital right
    // after another. None: a word after a symbol (`a_b` for `B`), not counting
    // the first character as the symbol.
    let lower = first.to_ascii_lowercase();
    let (mut prev, mut after_symbol) = (o0, false);
    for (i, c) in other.chars().skip(1).enumerate() {
        if c == up {
            return !c.is_ascii_uppercase() || !prev.is_ascii_uppercase();
        }
        after_symbol |= i > 0 && !prev.is_ascii_alphabetic() && c == lower;
        prev = c;
    }
    up.is_ascii_uppercase() && after_symbol
}

fn almost_same(input: &str, other: &str) -> bool {
    // ASCII (nearly every name): the same without allocating.
    if input.is_ascii() && other.is_ascii() {
        let (me, ot) = (input.as_bytes(), other.as_bytes());
        if ot.get(..me.len()).is_some_and(|p| p.eq_ignore_ascii_case(me)) {
            return true;
        }
        let mut counts = [0u32; 128];
        for &c in ot {
            counts[usize::from(c.to_ascii_lowercase())] += 1;
        }
        return me.iter().all(|&c| {
            let n = &mut counts[usize::from(c.to_ascii_lowercase())];
            *n > 0 && {
                *n -= 1;
                true
            }
        });
    }
    let (me, ot) = (input.to_lowercase(), other.to_lowercase());
    if ot.starts_with(&me) {
        return true;
    }
    let mut counts = std::collections::HashMap::new();
    for c in ot.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
    }
    me.chars().all(|c| match counts.get_mut(&c) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    })
}

const DOC_TAGS: &[&str] = &[
    "class", "type", "alias", "param", "return", "field", "generic", "vararg", "overload", "deprecated", "meta", "version", "see",
    "diagnostic", "module", "async", "nodiscard", "cast", "operator", "source", "enum", "package", "private", "protected",
];

const DIAGNOSTIC_MODES: &[&str] = &["disable-next-line", "disable-line", "disable", "enable", "expect-error"];

const OPERATORS: &[&str] = &[
    "unm", "bnot", "len", "add", "sub", "mul", "div", "mod", "pow", "idiv", "band", "bor", "bxor", "shl", "shr", "concat", "call",
];

fn item(label: impl Into<String>, kind: CompletionKind) -> Completion {
    Completion { label: label.into(), kind, detail: None, deprecated: false, replace: None, insert: None, edits: Vec::new() }
}

/// Completion when `offset` is inside a `---` comment: None elsewhere, and in a
/// doc comment where nothing applies.
pub(crate) fn complete(parse: &Parse, names: &Names, text: &str, offset: TextSize, cx: FileCtx) -> Option<Vec<Completion>> {
    let root = parse.syntax();
    if parse.is_tlua()
        && let Some(items) = inline_type(&root, text, offset, cx)
    {
        return Some(items);
    }
    let tok = token_at(&root, offset).left_biased().filter(|t| t.kind() == COMMENT && t.text_range().start() < offset)?;
    let start = usize::from(tok.text_range().start());
    let line = &text[start..usize::from(offset)];
    let after = line.strip_prefix("---")?;
    // `---` / `--- ` above a function: its doc lines.
    if after.trim().is_empty() {
        return function_doc(parse, names, text, offset).map(|c| vec![c]);
    }
    let body = after.trim_start().strip_prefix('@')?;
    let tag_len = body.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
    let (tag, rest) = body.split_at(tag_len);
    if rest.is_empty() {
        return Some(DOC_TAGS.iter().filter(|t| matchkey(tag, t)).map(|t| item(*t, CompletionKind::Event)).collect());
    }
    // The word being typed at the end of the line (`A.B` included).
    let word_len = rest.bytes().rev().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')).count();
    let word = &rest[rest.len() - word_len..];
    let before = rest[..rest.len() - word_len].trim_start();
    let word_range = TextRange::new(offset - TextSize::from(word_len as u32), offset);
    let types = |exclude: Option<&str>| type_names(&root, text, cx, word, word_range, exclude);
    match tag {
        "class" => {
            // `---@class B : A, Z|`: the parents.
            let own = before.split(|c: char| c == ':' || c.is_whitespace()).find(|s| !s.is_empty()).unwrap_or("");
            // The file's classes, read once.
            let own_classes: std::collections::HashSet<String> = crate::api::doc_classes(text).into_iter().map(|c| c.name).collect();
            before.contains(':').then(|| types(Some(own)).into_iter().filter(|c| c.kind == CompletionKind::Class && class_name(&own_classes, cx, &c.label)).collect())
        }
        "type" | "return" | "see" | "vararg" | "overload" => Some(types(None)),
        "param" | "field" | "alias" | "generic" if !before.is_empty() => Some(types(None)),
        "param" => Some(param_names(&root, offset, word)),
        "cast" if before.is_empty() => Some(visible_locals(parse, names, offset, word)),
        "operator" if before.is_empty() => Some(OPERATORS.iter().filter(|o| matchkey(word, o)).map(|o| item(*o, CompletionKind::Operator)).collect()),
        "diagnostic" => {
            if before.contains(':') {
                let codes: BTreeSet<&str> = crate::lint::diagnostic_names().collect();
                Some(codes.into_iter().filter(|c| matchkey(word, c)).map(|c| item(c, CompletionKind::Value)).collect())
            } else {
                Some(DIAGNOSTIC_MODES.iter().filter(|m| matchkey(word, m)).map(|m| item(*m, CompletionKind::Enum)).collect())
            }
        }
        _ => None,
    }
}

/// A name no script uses, typed at the cursor to parse the position as an
/// expression.
const PROBE: &str = "__cfx_lua_ls_probe";

/// The literal values the position takes (`"a"` of `---@param x "a"|"b"`), and
/// whether they stand alone: in a string (re-quoted with its quote) or before
/// anything is typed. In a table constructor, the keys its type lacks, alone.
pub(crate) fn values(parse: &Parse, names: &Names, text: &str, offset: TextSize) -> Option<(Vec<Completion>, bool)> {
    let root = parse.syntax();
    if let Some(tok) = token_at(&root, offset).left_biased().filter(|t| t.kind() == STRING && t.text_range().start() < offset) {
        let raw = tok.text();
        let q = raw.chars().next()?;
        // Past the closing quote.
        if raw.len() >= 2 && raw.ends_with(q) && tok.text_range().end() == offset {
            return None;
        }
        // Only where a value goes: a call argument, after `=` / `==`, an entry
        // or an index.
        let holder = tok.parent()?;
        let spot = match holder.kind() {
            ARG_LIST => true,
            LITERAL_EXPR => holder.parent().is_some_and(|p| matches!(p.kind(), ARG_LIST | BINARY_EXPR | EXPR_LIST | FIELD_POS | FIELD_NAMED | FIELD_INDEXED | INDEX_EXPR)),
            _ => false,
        };
        if !spot {
            return None;
        }
        let types = crate::types::FileTypes::new(parse, names, text);
        let typed = crate::util::lua_string(raw);
        // `f 'x'`: the call's only argument.
        if holder.kind() == ARG_LIST {
            let call = holder.parent()?;
            let items: Vec<Completion> = types.bare_arg_choices(&call).into_iter().filter_map(|c| value_item(c, &typed, q, tok.text_range())).collect();
            return (!items.is_empty()).then_some((items, true));
        }
        let lit = Some(holder).filter(|p| p.kind() == LITERAL_EXPR)?;
        // `t['|']`: the fields of `t`, quoted.
        if let Some(index) = lit.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() != Some(&lit))
            && let Some(object) = index.first_child()
        {
            let items: Vec<Completion> = types
                .member_items(&object)
                .0
                .into_iter()
                .filter(|(n, _)| matchkey(&typed, n))
                .map(|(n, _)| Completion {
                    label: quote(&n, q),
                    kind: CompletionKind::Field,
                    detail: None,
                    deprecated: false,
                    replace: Some(tok.text_range()),
                    insert: None,
                    edits: Vec::new(),
                })
                .collect();
            return (!items.is_empty()).then_some((items, true));
        }
        let choices = types.value_choices(&lit);
        let items: Vec<Completion> = choices.into_iter().filter_map(|c| value_item(c, &typed, q, tok.text_range())).collect();
        return (!items.is_empty()).then_some((items, true));
    }
    let end = usize::from(offset);
    let typed = text[..end].bytes().rev().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
    // Only where a value or a key goes: after `(`, `,`, `=`, `{` or `;` (the
    // re-parse below costs a whole file).
    let before = text[..end - typed].trim_end();
    if !before.ends_with(['(', ',', '=', '{', ';']) || before.is_empty() {
        return None;
    }
    // The token before, read from the tree as it is: in a table constructor
    // with no type asked for (a data table) nothing is offered, and `local x
    // = |` takes no value list; neither needs the re-parse.
    let prev = token_at(&root, TextSize::from(before.len() as u32)).left_biased();
    if let Some(p) = prev.as_ref().and_then(|t| t.parent()) {
        let table = match p.kind() {
            TABLE_EXPR => Some(p.clone()),
            FIELD_NAMED | FIELD_INDEXED => p.parent().filter(|t| t.kind() == TABLE_EXPR),
            LOCAL_STAT => return None,
            _ => None,
        };
        if let Some(t) = table
            && !crate::types::FileTypes::new(parse, names, text).wants_type(&t)
        {
            return None;
        }
    }
    let probe = format!("{}{PROBE}{}", &text[..end], &text[end..]);
    let parse = crate::parse_dialect(&probe, parse.is_tlua());
    let tok = token_at(&parse.syntax(), offset).right_biased().filter(|t| t.kind() == NAME && t.text().ends_with(PROBE))?;
    let e = tok.parent().filter(|p| p.kind() == NAME_EXPR)?;
    let names = crate::names::names(&parse, &probe);
    let types = crate::types::FileTypes::new(&parse, &names, &probe);
    // An entry of a table constructor: the keys its type still lacks
    // (`y?` for an optional one).
    // Only where a key may start: after `{`, `,` or `;` (`{aaa |}` is not).
    let key_spot = text[..end - typed].trim_end().ends_with(['{', ',', ';']);
    if let Some(table) = e.parent().filter(|f| f.kind() == FIELD_POS && key_spot).and_then(|f| f.parent()).filter(|t| t.kind() == TABLE_EXPR) {
        let word = &text[end - typed..end];
        let keys: Vec<Completion> = types
            .table_keys(&table)
            .into_iter()
            .filter(|(k, _)| matchkey(word, k))
            .map(|(k, optional)| item(if optional { format!("{k}?") } else { k }, CompletionKind::Property))
            .collect();
        if !keys.is_empty() {
            return Some((keys, true));
        }
    }
    let items: Vec<Completion> = types
        .value_choices(&e)
        .into_iter()
        .map(|c| match c {
            Choice::Str(s) => item(quote(&s, '"'), CompletionKind::EnumMember),
            Choice::Code(c) => item(c, CompletionKind::EnumMember),
            Choice::Fun { label, params } => fun_item(label, &params),
        })
        .collect();
    (!items.is_empty()).then_some((items, typed == 0))
}

/// A `fun(a, b)` the position takes, written out as a function.
fn fun_item(label: String, params: &[String]) -> Completion {
    let mut c = item(label, CompletionKind::Function);
    c.insert = Some(format!("function ({})\nend", params.join(", ")));
    c
}

/// A value in a string with quote `q`: a string matching what is typed is
/// written with that quote over the whole string.
fn value_item(c: Choice, typed: &str, q: char, string: TextRange) -> Option<Completion> {
    Some(match c {
        Choice::Str(s) if matchkey(typed, &s) => {
            Completion { label: quote(&s, q), kind: CompletionKind::EnumMember, detail: None, deprecated: false, replace: Some(string), insert: None, edits: Vec::new() }
        }
        Choice::Str(s) => item(quote(&s, '"'), CompletionKind::EnumMember),
        Choice::Code(c) => item(c, CompletionKind::EnumMember),
        Choice::Fun { label, params } => fun_item(label, &params),
    })
}

/// A string's content as a literal in quote `q` (a backslash is kept: the
/// content holds `\ddd` for bytes that are not UTF-8).
fn quote(s: &str, q: char) -> String {
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Whether `name` is a class (not an alias or enum) for `---@class X: name`.
fn class_name(own: &std::collections::HashSet<String>, cx: FileCtx, name: &str) -> bool {
    own.contains(name)
        || crate::library::classes().contains_key(name)
        || cx.ws.is_some_and(|(ws, _)| ws.has_class(name))
}

/// Class, alias and enum names: the file's, the workspace's and the library's.
/// The type names at a position of an inline type (`.tlua`): in a type name,
/// or before one is typed after the `:` of an annotation or field, `as`,
/// `extends`, `|`, `<` or a `,` of type arguments.
fn inline_type(root: &SyntaxNode, text: &str, offset: TextSize, cx: FileCtx) -> Option<Vec<Completion>> {
    let tok = root.token_at_offset(offset).left_biased()?;
    let range = if tok.kind() == NAME
        && let Some(name) = tok.parent().filter(|p| p.kind() == TYPE_NAME)
    {
        TextRange::new(name.text_range().start(), offset)
    } else {
        // By offset: `prev_token` stops at an empty node (the body of `): end`).
        let mut prev = Some(tok);
        while let Some(t) = prev.as_ref().filter(|t| t.kind().is_trivia()) {
            let start = t.text_range().start();
            prev = (start > TextSize::from(0)).then(|| root.token_at_offset(start).left_biased()).flatten();
        }
        let prev = prev?;
        let in_type = |k| {
            matches!(
                k,
                TYPE_ANNOT | TYPE_FIELD | TYPE_FUN_PARAM | TYPE_RETURNS | AS_TYPE | CAST_EXPR | TYPE_UNION | TYPE_ARGS | INTERFACE_EXTENDS | GENERIC_PARAM
            )
        };
        let opens = matches!(prev.kind(), COLON | AS_KW | EXTENDS_KW | PIPE | LT | COMMA);
        if !opens || !prev.parent().is_some_and(|p| in_type(p.kind())) || prev.text_range().end() > offset {
            return None;
        }
        TextRange::empty(offset)
    };
    let word = &text[range];
    let mut items = type_names(root, text, cx, word, range, None);
    let generics: BTreeSet<String> = crate::tlua::generic_names(root).into_iter().filter(|g| matchkey(word, g)).collect();
    items.extend(generics.into_iter().map(|g| item(g, CompletionKind::Class)));
    Some(items)
}

fn type_names(root: &SyntaxNode, text: &str, cx: FileCtx, word: &str, range: TextRange, exclude: Option<&str>) -> Vec<Completion> {
    let mut all: BTreeSet<String> = BTreeSet::new();
    all.extend(crate::api::doc_classes(text).into_iter().map(|c| c.name));
    // `.tlua`: the file's interfaces and `type` aliases.
    if text.contains("interface") {
        all.extend(crate::tlua::interfaces(root).into_iter().map(|c| c.name));
    }
    if text.contains("type") {
        all.extend(crate::tlua::type_aliases(root).into_iter().map(|(n, ..)| n));
    }
    for line in text.lines() {
        let t = line.trim_start();
        for tag in ["---@alias", "---@enum"] {
            if let Some(rest) = t.strip_prefix(tag).filter(|r| r.starts_with([' ', '\t'])) {
                let rest = rest.trim_start();
                // `---@enum (key) Name`.
                let rest = if rest.starts_with('(') { rest.split_once(')').map_or("", |(_, r)| r.trim_start()) } else { rest };
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-')).collect();
                if !name.is_empty() {
                    all.insert(name);
                }
            }
        }
    }
    all.extend(crate::library::classes().keys().cloned());
    if let Some((ws, _)) = cx.ws {
        all.extend(ws.doc_type_names());
    }
    all.into_iter()
        .filter(|n| Some(n.as_str()) != exclude && matchkey(word, n))
        .map(|n| {
            let replace = n.contains(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).then_some(range);
            Completion { label: n, kind: CompletionKind::Class, detail: None, deprecated: false, replace, insert: None, edits: Vec::new() }
        })
        .collect()
}

/// The function a doc block sits on: the first one starting after `offset`.
fn next_function(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
    root.descendants().filter(|n| n.kind() == FUNC_BODY).find(|b| b.text_range().start() > offset)
}

/// The parameter names of a function body (`self` first for `function a:b()`).
fn params(body: &SyntaxNode) -> Vec<String> {
    let mut out = Vec::new();
    let method = body.parent().is_some_and(|h| {
        h.kind() == FUNCTION_STAT && h.children().find(|c| c.kind() == FUNC_NAME).is_some_and(|n| n.children_with_tokens().any(|t| t.kind() == COLON))
    });
    if method {
        out.push("self".to_string());
    }
    for p in body.children().filter(|c| c.kind() == PARAM_LIST).flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>()) {
        if let Some(t) = p.first_token() {
            out.push(t.text().to_string());
        }
    }
    out
}

/// `---@param |`: the names of the function below, and all of them at once.
fn param_names(root: &SyntaxNode, offset: TextSize, word: &str) -> Vec<Completion> {
    let Some(body) = next_function(root, offset) else { return Vec::new() };
    let names = params(&body);
    let mut out: Vec<Completion> = names.iter().filter(|n| matchkey(word, n)).map(|n| item(n.clone(), CompletionKind::Interface)).collect();
    let own: Vec<&String> = names.iter().filter(|n| *n != "self").collect();
    if word.is_empty() && own.len() > 1 {
        out.insert(0, item(own.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "), CompletionKind::Snippet));
    }
    out
}

/// The `---@param` names written above the function of a parameter list
/// (`function f(|)` under `---@param xyz T`), and all of them at once.
pub(crate) fn documented_params(text: &str, list: &SyntaxNode, word: &str) -> Vec<Completion> {
    let Some(stat) = list.ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT)) else { return Vec::new() };
    let mut names: Vec<String> = Vec::new();
    for t in stat.children_with_tokens().filter_map(|e| e.into_token()).take_while(|t| t.kind().is_trivia()) {
        if t.kind() != COMMENT {
            continue;
        }
        let line = &text[t.text_range()];
        if let Some(rest) = line.strip_prefix("---@param").filter(|r| r.starts_with([' ', '\t'])) {
            let name: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.')).collect();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut out: Vec<Completion> = names.iter().filter(|n| matchkey(word, n)).map(|n| item(n.clone(), CompletionKind::Interface)).collect();
    if names.len() > 1 {
        out.insert(0, item(names.join(", "), CompletionKind::Snippet));
    }
    out
}

/// `---@cast |`: the locals seen here.
fn visible_locals(parse: &Parse, names: &Names, offset: TextSize, word: &str) -> Vec<Completion> {
    let mut seen = BTreeSet::new();
    names
        .decls
        .iter()
        .filter(|d| d.kind != DeclKind::Label && d.range.end() <= offset && matchkey(word, &d.name))
        // A comment at the end of the file lies after the file's block.
        .filter(|d| crate::assist::scope(parse, d).is_some_and(|s| s.contains_inclusive(offset) || (s.start() == TextSize::from(0) && s.end() <= offset)))
        .filter(|d| seen.insert(d.name.clone()))
        .map(|d| item(d.name.clone(), CompletionKind::Local))
        .collect()
}

/// `---|` above a function: `---@param` lines for its parameters and a
/// `---@return`, as one snippet.
fn function_doc(parse: &Parse, names: &Names, text: &str, offset: TextSize) -> Option<Completion> {
    let root = parse.syntax();
    let body = next_function(&root, offset)?;
    // Only the function right below the comment.
    let holder = body.parent()?;
    let stat = holder.ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT))?;
    if !stat.text_range().contains(offset) && stat.text_range().start() < offset {
        return None;
    }
    // The types the file shows (its calls, its `return` statements), else `any`.
    let lines = doc_lines(parse, names, text, &body);
    if lines.is_empty() {
        return None;
    }
    let mut c = item(lines.join("\n---"), CompletionKind::Snippet);
    c.detail = Some("doc comment".to_string());
    Some(c)
}

/// `@param` / `@return` lines (without `---`) for a function's doc block.
pub(crate) fn doc_lines(parse: &Parse, names: &Names, text: &str, body: &SyntaxNode) -> Vec<String> {
    let Some((ps, rets)) = crate::types::inferred_signature(parse, names, text, body.text_range().start()) else {
        return params(body).into_iter().filter(|p| p != "self").map(|p| format!("@param {p} any")).collect();
    };
    let mut lines: Vec<String> = ps.into_iter().map(|(p, t, opt)| format!("@param {p}{} {t}", if opt { "?" } else { "" })).collect();
    lines.extend(rets.into_iter().map(|r| format!("@return {r}")));
    lines
}

#[cfg(test)]
mod tests {
    use super::matchkey;

    /// The type names `inline_type` offers at `$` (of `Rec`, `T` and
    /// `string`), `None` where the position is not in a type.
    fn inline(src: &str) -> Option<Vec<String>> {
        let at = src.find('$').unwrap();
        let text = src.replacen('$', "", 1);
        let p = crate::parse_dialect(&text, true);
        let cx = crate::FileCtx::plain(crate::library::Game::Gta5, crate::manifest::FileSide::Unknown);
        let items = super::inline_type(&p.syntax(), &text, crate::TextSize::from(at as u32), cx)?;
        Some(items.into_iter().map(|c| c.label).filter(|l| matches!(l.as_str(), "Rec" | "T" | "string")).collect())
    }

    #[test]
    fn inline_type_names() {
        let rec = "interface Rec { a: integer }\n";
        let all = Some(vec!["Rec".to_string(), "string".to_string()]);
        for at in ["local function h(r: $) end", "local x: string | $", "local x: table<string, $>", "interface B extends $ {}", "interface C {\n    b: $\n}", "local function h(r: Rec): $ end"] {
            assert_eq!(inline(&format!("{rec}{at}\n")), all, "{at}");
        }
        assert_eq!(inline(&format!("{rec}local function h(r: Re$) end\n")), Some(vec!["Rec".to_string()]));
        assert_eq!(inline(&format!("{rec}local function h<T>(r: $) end\n")), Some(vec!["Rec".to_string(), "string".to_string(), "T".to_string()]));
        // Code, not a type.
        for at in ["local o = {}\no:$", "local o = { k = $ }", "print($)"] {
            assert_eq!(inline(&format!("{rec}{at}\n")), None, "{at}");
        }
    }

    /// The match as first written (allocating), to check the faster one
    /// against.
    fn matchkey_ref(input: &str, other: &str) -> bool {
        if input == other || input.is_empty() {
            return true;
        }
        if input.len() > other.len() {
            return false;
        }
        let (Some(first), Some(o0)) = (input.chars().next(), other.chars().next()) else { return false };
        let up = first.to_ascii_uppercase();
        let valid_first = up == o0.to_ascii_uppercase() || {
            let ob: Vec<char> = other.chars().collect();
            match ob.iter().skip(1).position(|&c| c == up).map(|p| p + 1) {
                None => up.is_ascii_uppercase() && ob.windows(2).skip(1).any(|w| !w[0].is_ascii_alphabetic() && w[1] == first.to_ascii_lowercase()),
                Some(pos) => !ob[pos].is_ascii_uppercase() || !ob[pos - 1].is_ascii_uppercase(),
            }
        };
        let (me, ot) = (input.to_lowercase(), other.to_lowercase());
        let almost = ot.starts_with(&me) || {
            let mut counts = std::collections::HashMap::new();
            for c in ot.chars() {
                *counts.entry(c).or_insert(0usize) += 1;
            }
            me.chars().all(|c| match counts.get_mut(&c) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    true
                }
                _ => false,
            })
        };
        valid_first && almost
    }

    #[test]
    fn matchkey_same_as_reference() {
        let words = [
            "a", "A", "ab", "zac", "zabc", "GetEntityCoords", "getentitycoords", "gec", "GEC", "Gec", "b", "B", "a_b", "a_B", "_b", "x1", "1x",
            "PlayerPedId", "ped", "Ped", "PPI", "pPi", "isDead", "IsDead", "dead", "D", "d_e_a_d", "ABC", "AbC", "aBc", "CB", "cb", "ğüş", "Ğ",
            "aĞb", "_", "__", "a__b", "Config", "cfg", "CFG", "ConfigItems", "ci", "CI", "Ci", "items", "Itmes", "seat", "sat", "set", "tset",
        ];
        for a in words {
            for b in words {
                assert_eq!(matchkey(a, b), matchkey_ref(a, b), "{a:?} {b:?}");
            }
        }
    }
}

