//! The `.tlua` build: the source with its type syntax deleted (`docs/TLUA.md`).
//!
//! - Every node `SyntaxKind::is_erased` names goes, comments inside it too. The
//!   comments directly above a `type` / `interface` statement (inside its node)
//!   stay, as every other comment does: a licence header is not lost.
//! - Each line break inside a deleted span is kept, so every token that stays
//!   keeps its line and a FiveM error points at the same line of the `.tlua`.
//! - The spaces before a deleted span go with it (`y as T` builds to `y`); a
//!   space is put back where two tokens would otherwise run together.
//! - Where a deleted cast, type or `declare` statement would let the next `(`
//!   continue the expression before it (Lua reads `v` newline `(g)(x)` as one
//!   call), a `;` takes its place.

use crate::Parse;
use crate::SyntaxKind::{self, *};
use rowan::{TextRange, TextSize};
use rowan::{GreenNodeData, GreenTokenData, NodeOrToken};

struct Piece<'a> {
    kind: SyntaxKind,
    text: &'a str,
    erased: bool,
    /// The last token of a deleted cast, type or `declare` statement.
    ends_statement_span: bool,
}

/// The CfxLua a `.tlua` parse builds to. Only meaningful for a parse without
/// errors.
pub fn erase(parse: &Parse) -> String {
    erase_with(parse, &[])
}

/// `erase` with the module rewrites of phase T4 (`docs/TLUA.md`, "T4
/// decisions"): each `(range, text)` puts `text` in place of the source
/// range, which starts and ends on token boundaries of text the build keeps;
/// an empty range inserts there (at the end of the source too). Edits are
/// given in source order and do not overlap.
pub fn erase_with(parse: &Parse, edits: &[(TextRange, String)]) -> String {
    let pieces = flatten(parse.green());
    let mut out = String::with_capacity(pieces.iter().map(|p| p.text.len()).sum());
    let mut deleted = false;
    let mut erasing = false;
    let mut at = TextSize::from(0);
    let mut next = 0;
    // Source up to here is replaced (inside a non-empty edit).
    let mut skip_to = TextSize::from(0);
    for (i, piece) in pieces.iter().enumerate() {
        let start = at;
        at += TextSize::of(piece.text);
        while let Some((range, text)) = edits.get(next).filter(|(r, _)| r.start() == start) {
            out.push_str(text);
            skip_to = skip_to.max(range.end());
            next += 1;
        }
        if start < skip_to {
            continue;
        }
        if piece.erased {
            if !erasing {
                // Only whitespace tokens end in spaces: this trims the one before the span.
                out.truncate(out.trim_end_matches([' ', '\t']).len());
                erasing = true;
            }
            deleted |= !piece.kind.is_trivia() || !piece.text.trim().is_empty();
            out.extend(piece.text.chars().filter(|c| matches!(c, '\n' | '\r')));
            if piece.ends_statement_span && next_real(&pieces[i + 1..]) == Some(L_PAREN) {
                out.push(';');
            }
            continue;
        }
        erasing = false;
        if deleted {
            deleted = false;
            if let (Some(a), Some(b)) = (out.chars().last(), piece.text.chars().next())
                && joins(a, b)
            {
                out.push(' ');
            }
        }
        out.push_str(piece.text);
    }
    for (_, text) in &edits[next..] {
        out.push_str(text);
    }
    out
}

/// The kind of the next token the build keeps, trivia skipped.
fn next_real(pieces: &[Piece]) -> Option<SyntaxKind> {
    pieces.iter().find(|p| !p.erased && !p.kind.is_trivia()).map(|p| p.kind)
}

/// Two characters that would lex as one token, or start a comment or a long
/// string, when written side by side.
fn joins(a: char, b: char) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    (word(a) && word(b))
        || (a.is_ascii_digit() && b == '.')
        || (a == '.' && (b == '.' || b.is_ascii_digit()))
        || matches!(
            (a, b),
            ('-', '-') | ('[', '[' | '=') | ('=' | '~' | '<' | '>', '=') | ('<', '<') | ('>', '>') | ('/', '/' | '*') | (':', ':')
        )
}

/// Every token of the tree in order, marked with whether the build deletes it.
fn flatten(root: &GreenNodeData) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    // (children, erased, kind of the erased node that started here)
    let mut stack: Vec<(rowan::Children<'_>, bool, Option<SyntaxKind>)> = vec![(root.children(), false, None)];
    while let Some((children, erased, _)) = stack.last_mut() {
        let erased = *erased;
        match children.next() {
            Some(NodeOrToken::Node(node)) => {
                let kind = kind_of(node.kind());
                let starts = !erased && kind.is_erased();
                let mut children = node.children();
                if starts && kind.attaches_comments() {
                    // The trivia before the statement's first token stays.
                    while let Some(NodeOrToken::Token(t)) = children.clone().next()
                        && kind_of(t.kind()).is_trivia()
                    {
                        out.push(piece(t, false));
                        children.next();
                    }
                }
                stack.push((children, erased || starts, starts.then_some(kind)));
            }
            // The `!` of `x!`.
            Some(NodeOrToken::Token(token)) => out.push(piece(token, erased || kind_of(token.kind()) == BANG)),
            None => {
                let (_, _, started) = stack.pop().expect("frame");
                if let Some(kind) = started
                    && matches!(kind, AS_TYPE | TYPE_ALIAS_STAT | INTERFACE_STAT | DECLARE_STAT)
                    && let Some(last) = out.last_mut()
                {
                    last.ends_statement_span = true;
                }
            }
        }
    }
    out
}

fn piece(token: &GreenTokenData, erased: bool) -> Piece<'_> {
    Piece { kind: kind_of(token.kind()), text: token.text(), erased, ends_statement_span: false }
}

fn kind_of(raw: rowan::SyntaxKind) -> SyntaxKind {
    <crate::CfxLua as rowan::Language>::kind_from_raw(raw)
}
