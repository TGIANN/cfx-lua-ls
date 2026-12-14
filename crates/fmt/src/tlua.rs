//! `.tlua` formatting (docs/TLUA.md, phase T6): the Lua is formatted, the type
//! syntax is kept as written. Each type span (an annotation, a generic list, a
//! cast, a type-only statement, an `import`, an `export`) is replaced, the text
//! is formatted as Lua, and the spans are put back:
//!
//! - a one-line `: T` or `<T>` right after a name by `_`s that lengthen the
//!   name to the same width, so the formatter aligns `=`, trailing comments and
//!   continued parameter lists as it would with the type there; found again as
//!   the same name token by its ordinal;
//! - any other span by a block comment holding the span's line breaks, as wide
//!   as the span where the span is the wider;
//! - `export` by nothing, put back before the same `function` / `local`.
//!
//! The result must parse as `.tlua` and build to the Lua the source builds to,
//! or the file is left alone.

use cfx_lua_syntax::SyntaxKind::{self, *};
use cfx_lua_syntax::{SyntaxNode, TextRange};

const MARK: &str = "--[[@tlua:";

struct Span {
    original: String,
    /// Masked by lengthening the name before it: `(ordinal among the name
    /// tokens of the masked text, the lengthened name)`.
    fill: Option<(usize, String)>,
    /// No space before an annotation or a generic list (`x: T`, `f<T>`), none
    /// after a generic list (`f<T>(`).
    glue_before: bool,
    glue_after: bool,
}

pub(crate) struct Masked {
    pub text: String,
    spans: Vec<Span>,
    /// `export`s taken out: the ordinal, among the `function` / `local`
    /// keywords of `text`, of the keyword each stood before.
    exports: Vec<usize>,
    /// Each placeholder's range in `text` and its span's in the source.
    map: Vec<(usize, usize, usize, usize)>,
}

impl Masked {
    /// A diagnostic of `text` at `start..start + len` that `unmask` makes
    /// moot: inside a placeholder (types are as written), or the space before
    /// a glued one (`x: T`, `f<T>`) or after one (`f<T>(`).
    pub(crate) fn moot(&self, start: usize, len: usize) -> bool {
        let end = start + len;
        let touches = |b: usize| start <= b && end >= b;
        self.placeholders().any(|(ms, me, s)| (start >= ms && start < me) || (s.glue_before && touches(ms)) || (s.glue_after && touches(me)))
    }

    /// Each placeholder's range in `text`, with its span (an `export` taken
    /// out has none).
    fn placeholders(&self) -> impl Iterator<Item = (usize, usize, &Span)> {
        self.map.iter().filter(|(ms, me, ..)| ms != me).zip(&self.spans).map(|(&(ms, me, ..), s)| (ms, me, s))
    }

    /// A source offset for an offset of `text` (one inside a placeholder: its
    /// span's start).
    pub(crate) fn source_offset(&self, at: usize) -> usize {
        match self.map.iter().rev().find(|(ms, ..)| *ms <= at) {
            Some(&(_, me, os, _)) if at < me => os,
            Some(&(_, me, _, oe)) => at - me + oe,
            None => at,
        }
    }
}

fn is_statement_span(k: SyntaxKind) -> bool {
    matches!(k, TYPE_ALIAS_STAT | INTERFACE_STAT | DECLARE_STAT | IMPORT_STAT)
}

/// The spans of type syntax, outermost first, in source order. A statement's
/// span starts at its first token, after the comments above it.
fn spans(root: &SyntaxNode) -> Vec<(TextRange, SyntaxKind)> {
    let mut out: Vec<(TextRange, SyntaxKind)> = Vec::new();
    for e in root.descendants_with_tokens() {
        let range = if let Some(n) = e.as_node().filter(|n| n.kind().is_erased() || n.kind() == IMPORT_STAT) {
            let Some(start) = n.descendants_with_tokens().filter_map(|t| t.into_token()).find(|t| !t.kind().is_trivia()).map(|t| t.text_range().start()) else { continue };
            (TextRange::new(start, n.text_range().end()), n.kind())
        } else if let Some(t) = e.as_token().filter(|t| matches!(t.kind(), EXPORT_KW | BANG)) {
            (t.text_range(), t.kind())
        } else {
            continue;
        };
        if !out.last().is_some_and(|(l, _)| l.contains_range(range.0)) {
            out.push(range);
        }
    }
    out
}

pub(crate) fn mask(text: &str) -> Option<Masked> {
    if text.contains(MARK) {
        return None;
    }
    let parse = cfx_lua_syntax::parse_tlua(text);
    if !parse.errors().is_empty() {
        return None;
    }
    let root = parse.syntax();
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut map = Vec::new();
    let mut exports = Vec::new();
    let mut from = 0;
    for (r, kind) in spans_with_kinds(&root)? {
        let (a, b) = (usize::from(r.start()), usize::from(r.end()));
        if kind == EXPORT_KW {
            // `export function f`: the keyword and the spaces after it go; the
            // `function` / `local` after it is counted when `text` is done.
            let rest = &text[b..];
            let b2 = b + rest.len() - rest.trim_start_matches([' ', '\t']).len();
            out.push_str(&text[from..a]);
            exports.push(out.len());
            map.push((out.len(), out.len(), a, b2));
            from = b2;
            continue;
        }
        let original = &text[a..b];
        out.push_str(&text[from..a]);
        let start = out.len();
        let after_name = root.token_at_offset(r.start()).left_biased().is_some_and(|t| t.kind() == NAME && t.text_range().end() == r.start());
        if matches!(kind, TYPE_ANNOT | GENERIC_PARAMS) && after_name && original.is_ascii() && !original.contains('\n') {
            out.push_str(&"_".repeat(original.len()));
            spans.push(Span { original: original.to_string(), fill: Some((0, String::new())), glue_before: false, glue_after: false });
        } else {
            // The span's own line breaks: a CRLF file stays CRLF.
            let breaks: String = original.match_indices('\n').map(|(i, _)| if original[..i].ends_with('\r') { "\r\n" } else { "\n" }).collect();
            let mark = format!("{MARK}{}", spans.len());
            let pad = if breaks.is_empty() { original.chars().count().saturating_sub(mark.len() + 2) } else { 0 };
            out.push_str(&format!("{mark}{}{breaks}]]", " ".repeat(pad)));
            spans.push(Span { original: original.to_string(), fill: None, glue_before: matches!(kind, TYPE_ANNOT | GENERIC_PARAMS | BANG), glue_after: kind == GENERIC_PARAMS });
        }
        map.push((start, out.len(), a, b));
        from = b;
    }
    out.push_str(&text[from..]);
    // Each lengthened name by its ordinal.
    let names: Vec<(usize, usize)> = tokens_of(&out, NAME).collect();
    for (s, &(_, end, ..)) in spans.iter_mut().zip(map.iter().filter(|(ms, me, ..)| ms != me)) {
        if let Some(fill) = &mut s.fill {
            let i = names.iter().position(|&(_, e)| e == end)?;
            *fill = (i, out[names[i].0..names[i].1].to_string());
        }
    }
    // Each `export`'s keyword by its ordinal.
    let starts: Vec<usize> = function_or_local(&out).map(|(s, _)| s).collect();
    let exports = exports.into_iter().map(|at| starts.iter().position(|&s| s == at)).collect::<Option<Vec<usize>>>()?;
    Some(Masked { text: out, spans, map, exports })
}

/// `spans`, refusing a type statement or a cast a `(` follows: in Lua the
/// comment left in its place would let the `(` call the expression before it
/// (the build puts a `;` there; the formatter would indent the line as a
/// continuation).
fn spans_with_kinds(root: &SyntaxNode) -> Option<Vec<(TextRange, SyntaxKind)>> {
    let list = spans(root);
    for (r, kind) in &list {
        if is_statement_span(*kind) || *kind == AS_TYPE {
            let next = root.token_at_offset(r.end()).right_biased().into_iter().chain(std::iter::successors(root.token_at_offset(r.end()).right_biased(), cfx_lua_syntax::next_token)).find(|t| !t.kind().is_trivia() && t.text_range().start() >= r.end());
            if next.is_some_and(|t| t.kind() == L_PAREN) {
                return None;
            }
        }
    }
    Some(list)
}

/// The formatted text with the spans put back; `None` when one is missing or
/// not as it was masked. For a range, `range_from` is where its first line
/// starts in `text`: the spans outside it are not there.
pub(crate) fn unmask(formatted: &str, m: &Masked, range_from: Option<usize>) -> Option<String> {
    let only_some = range_from.is_some();
    // In a range the tokens before it are not in `formatted`.
    let before = |found: &mut dyn Iterator<Item = (usize, usize)>| range_from.map_or(0, |at| found.take_while(|&(s, _)| s < at).count());
    let nl = if formatted.contains("\r\n") { "\r\n" } else { "\n" };
    let line_ends = |s: &str| if nl == "\r\n" { s.replace("\r\n", "\n").replace('\n', "\r\n") } else { s.replace("\r\n", "\n") };
    // (start, end, text) in `formatted`.
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    if !m.exports.is_empty() {
        let skipped = before(&mut function_or_local(&m.text));
        let starts: Vec<usize> = function_or_local(formatted).map(|(s, _)| s).collect();
        for &k in &m.exports {
            let Some(local) = k.checked_sub(skipped) else { continue };
            match starts.get(local) {
                Some(&at) => edits.push((at, at, "export ".to_string())),
                None if only_some => {}
                None => return None,
            }
        }
    }
    if m.spans.iter().any(|s| s.fill.is_some()) {
        let skipped = before(&mut tokens_of(&m.text, NAME));
        let names: Vec<(usize, usize)> = tokens_of(formatted, NAME).collect();
        for s in &m.spans {
            let Some((ordinal, name)) = &s.fill else { continue };
            let Some(local) = ordinal.checked_sub(skipped) else { continue };
            match names.get(local) {
                Some(&(a, b)) if formatted[a..b] == *name => edits.push((a, b, format!("{}{}", &name[..name.len() - s.original.len()], s.original))),
                None if only_some => {}
                _ => return None,
            }
        }
    }
    let mut from = 0;
    for (i, s) in m.spans.iter().enumerate().filter(|(_, s)| s.fill.is_none()) {
        let head = format!("{MARK}{i}");
        let Some(at) = find_mark(&formatted[from..], &head).map(|a| from + a) else {
            if only_some {
                continue;
            }
            return None;
        };
        let mut end = at + formatted[at..].find("]]")? + 2;
        // Glued to the token before it, or one space after it; at a line
        // start the formatter's indentation stays.
        let line_start = formatted[..at].rfind('\n').map_or(0, |i| i + 1);
        let kept = formatted[line_start..at].trim_end_matches([' ', '\t']).len();
        let (start, lead) = if s.glue_before || !formatted[line_start..line_start + kept].trim().is_empty() {
            (line_start + kept, if s.glue_before { "" } else { " " })
        } else {
            (at, "")
        };
        if s.glue_after {
            let rest = &formatted[end..];
            end += rest.len() - rest.trim_start_matches([' ', '\t']).len();
        }
        edits.push((start, end, format!("{lead}{}", line_ends(&s.original))));
        from = end;
    }
    edits.sort_by_key(|&(a, b, _)| (a, b));
    let mut out = String::with_capacity(formatted.len() + m.spans.iter().map(|s| s.original.len()).sum::<usize>());
    let mut at = 0;
    for (a, b, text) in edits {
        if a < at {
            return None;
        }
        out.push_str(&formatted[at..a]);
        out.push_str(&text);
        at = b;
    }
    out.push_str(&formatted[at..]);
    Some(out)
}

/// The `(start, end)` of each token of `kind` in a Lua text.
fn tokens_of(text: &str, kind: SyntaxKind) -> impl Iterator<Item = (usize, usize)> + use<> {
    cfx_lua_syntax::parse(text)
        .syntax()
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == kind)
        .map(|t| (usize::from(t.text_range().start()), usize::from(t.text_range().end())))
        .collect::<Vec<_>>()
        .into_iter()
}

/// Each `function` and `local` keyword of a Lua text, in order.
fn function_or_local(text: &str) -> impl Iterator<Item = (usize, usize)> + use<> {
    let mut all: Vec<(usize, usize)> = tokens_of(text, FUNCTION_KW).chain(tokens_of(text, LOCAL_KW)).collect();
    all.sort();
    all.into_iter()
}

/// The placeholder `head` ends a number: `--[[@tlua:1` is not `--[[@tlua:12`.
fn find_mark(text: &str, head: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find(head) {
        let at = from + i;
        if !text[at + head.len()..].starts_with(|c: char| c.is_ascii_digit()) {
            return Some(at);
        }
        from = at + head.len();
    }
    None
}

/// The result is `.tlua` without errors and builds to the Lua tokens the
/// source builds to.
pub(crate) fn same_build(source: &str, result: &str) -> bool {
    let p = cfx_lua_syntax::parse_tlua(result);
    if !p.errors().is_empty() {
        return false;
    }
    let tokens = |s: &str| -> Vec<(SyntaxKind, String)> {
        cfx_lua_syntax::parse(&cfx_lua_syntax::erase(&cfx_lua_syntax::parse_tlua(s)))
            .syntax()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| !t.kind().is_trivia())
            .map(|t| (t.kind(), t.text().to_string()))
            .collect()
    };
    // The types too (`import` / `export` stay in the build's input).
    tokens(source) == tokens(result) && types(source) == types(result)
}

/// Each type span of a `.tlua` text, its spaces taken out.
pub(crate) fn types(text: &str) -> Vec<String> {
    spans(&cfx_lua_syntax::parse_tlua(text).syntax()).into_iter().map(|(r, _)| text[r].split_whitespace().collect()).collect()
}
