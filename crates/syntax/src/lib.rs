//! Lossless CfxLua (FiveM's Lua 5.4) syntax tree.
//!
//! `parse` never fails: it always returns a tree whose text equals the input,
//! plus the syntax errors found on the way. Lua 5.5 syntax (FiveM for GTA V
//! Enhanced: `global` declarations, `local <const> x`, `...args`) is parsed
//! too; whether it is an error depends on the version the errors are read for
//! (`Parse::errors_in`).

mod build;
mod erase;
mod grammar;
mod kind;
pub mod lexer;
mod parser;
mod tlua_grammar;
mod validate;

pub use erase::{erase, erase_with};
pub use kind::{CfxLua, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};
pub use parser::Only;
pub use rowan::{GreenNode, TextRange, TextSize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub range: TextRange,
    /// Stable code, LuaLS error type names where one exists (`MISS_NAME`,
    /// `BREAK_OUTSIDE`, ...). Future LSP diagnostic code.
    pub code: &'static str,
    pub message: String,
    /// `Lua54`: Lua 5.5 syntax; `Lua55`: a rule of 5.5 `global` declarations.
    pub only: Only,
}

/// The Lua a file is read as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LuaVersion {
    /// CfxLua 5.4: FiveM for GTA V Legacy and RedM, and code meant for both.
    #[default]
    Lua54,
    /// FiveM for GTA V Enhanced (since 3 December 2026).
    Lua55,
}

#[derive(Debug, Clone)]
pub struct Parse {
    green: GreenNode,
    /// As read by Lua 5.4.
    errors: Vec<SyntaxError>,
    /// As read by Lua 5.5.
    errors55: Vec<SyntaxError>,
    /// Deeper than `DEEP_TREE`: dropped iteratively (see `Drop`).
    deep: bool,
    /// Read as `.tlua` (`parse_tlua`).
    tlua: bool,
}

/// rowan frees a green tree recursively, one stack frame per level. Long
/// `a.b.b...` / `a + a + ...` chains are valid Lua and nest without limit.
const DEEP_TREE: u32 = 1000;

impl Drop for Parse {
    /// Takes a deep tree apart top-down: each node's children are held on a heap
    /// stack while the node itself is freed, so no free recurses. Trees cloned out
    /// of `green()` / `syntax()` still free recursively when they go last.
    fn drop(&mut self) {
        if !self.deep {
            return;
        }
        let root = std::mem::replace(&mut self.green, GreenNode::new(SyntaxKind::SOURCE_FILE.into(), []));
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            stack.extend(node.children().filter_map(|c| c.into_node()).map(|n| n.to_owned()));
        }
    }
}

impl Parse {
    pub fn syntax(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn green(&self) -> &GreenNode {
        &self.green
    }

    /// The errors as Lua 5.4 reads the file.
    pub fn errors(&self) -> &[SyntaxError] {
        &self.errors
    }

    pub fn errors_in(&self, version: LuaVersion) -> &[SyntaxError] {
        match version {
            LuaVersion::Lua54 => &self.errors,
            LuaVersion::Lua55 => &self.errors55,
        }
    }

    /// Read as `.tlua`: a text derived from the file (a probe, a copy with a
    /// line added) is parsed in the same dialect with `parse_dialect`.
    pub fn is_tlua(&self) -> bool {
        self.tlua
    }

    /// Indented tree dump, used by tests.
    pub fn debug_tree(&self) -> String {
        format!("{:#?}", self.syntax())
    }
}

/// Parse a `.lua` file.
/// The token before `t`, across empty nodes (rowan's `prev_token` stops at one:
/// the empty body of `function f(): end`).
pub fn prev_token(t: &SyntaxToken) -> Option<SyntaxToken> {
    let mut el: SyntaxElement = t.clone().into();
    loop {
        let sibling = loop {
            match el.prev_sibling_or_token() {
                Some(s) => break s,
                None => el = el.parent()?.into(),
            }
        };
        match sibling {
            rowan::NodeOrToken::Token(t) => return Some(t),
            rowan::NodeOrToken::Node(n) => match last_token(&n) {
                Some(t) => return Some(t),
                None => el = n.into(),
            },
        }
    }
}

/// A node's last token; rowan's `last_token` stops at an empty last child.
pub fn last_token(n: &SyntaxNode) -> Option<SyntaxToken> {
    n.children_with_tokens().collect::<Vec<_>>().into_iter().rev().find_map(|c| match c {
        rowan::NodeOrToken::Token(t) => Some(t),
        rowan::NodeOrToken::Node(n) => last_token(&n),
    })
}

/// A node's first token; rowan's `first_token` stops at an empty first child.
pub fn first_token(n: &SyntaxNode) -> Option<SyntaxToken> {
    n.children_with_tokens().find_map(|c| match c {
        rowan::NodeOrToken::Token(t) => Some(t),
        rowan::NodeOrToken::Node(n) => first_token(&n),
    })
}

/// The token after `t`, across empty nodes (see `prev_token`).
pub fn next_token(t: &SyntaxToken) -> Option<SyntaxToken> {
    let mut el: SyntaxElement = t.clone().into();
    loop {
        let sibling = loop {
            match el.next_sibling_or_token() {
                Some(s) => break s,
                None => el = el.parent()?.into(),
            }
        };
        match sibling {
            rowan::NodeOrToken::Token(t) => return Some(t),
            rowan::NodeOrToken::Node(n) => match first_token(&n) {
                Some(t) => return Some(t),
                None => el = n.into(),
            },
        }
    }
}

pub fn parse(text: &str) -> Parse {
    parse_as(text, false)
}

/// Parse a `.tlua` file: CfxLua with inline types (`docs/TLUA.md`).
pub fn parse_tlua(text: &str) -> Parse {
    parse_as(text, true)
}

/// `parse_tlua` when `tlua`, else `parse`.
pub fn parse_dialect(text: &str, tlua: bool) -> Parse {
    parse_as(text, tlua)
}

fn parse_as(text: &str, tlua: bool) -> Parse {
    let (mut tokens, mut lex_errors) = lexer::tokenize(text);
    // `.tlua`: `x!` (a `!` is no CfxLua symbol, so this takes no Lua away; the
    // lexer reads it as a mistaken `not`).
    if tlua && text.contains('!') {
        let mut at = 0usize;
        for t in tokens.iter_mut() {
            let len = usize::from(t.len);
            if t.kind == SyntaxKind::NOT_KW && &text[at..at + len] == "!" {
                t.kind = SyntaxKind::BANG;
                lex_errors.retain(|e| usize::from(e.range.start()) != at);
            }
            at += len;
        }
    }
    // The non-trivia tokens: kind, index in `tokens`, the word it is, and (`.tlua`)
    // whether a line break comes before it.
    let mut kinds = Vec::with_capacity(tokens.len());
    let mut index = Vec::with_capacity(tokens.len());
    let mut words = Vec::with_capacity(tokens.len());
    let mut newline_before = Vec::new();
    let mut line_break = false;
    let mut offset = 0usize;
    for (i, t) in tokens.iter().enumerate() {
        let len = usize::from(t.len);
        if t.kind.is_trivia() {
            line_break |= tlua && text[offset..offset + len].contains(['\n', '\r']);
        } else {
            kinds.push(t.kind);
            index.push(i);
            let word = if t.kind == SyntaxKind::NAME { parser::Word::of(&text[offset..offset + len], tlua) } else { parser::Word::None };
            words.push(word);
            if tlua {
                newline_before.push(std::mem::take(&mut line_break));
            }
        }
        offset += len;
    }
    let mut p = parser::Parser::new(kinds, words, newline_before, tlua);
    grammar::source_file(&mut p);
    if !p.splits.is_empty() {
        (tokens, index) = split_tokens(&tokens, &p.tokens, &p.splits);
    }
    let globals = p.remaps.iter().any(|&(_, kind)| kind == SyntaxKind::GLOBAL_KW);
    for &(pos, kind) in &p.remaps {
        tokens[index[pos]].kind = kind;
    }
    let (green, mut errors, depth) = build::build(text, &tokens, p.events, p.errors);
    validate::validate(&green, &mut errors, globals);
    errors.extend(lex_errors.into_iter().map(|e| SyntaxError { range: e.range, code: e.code, message: e.message, only: Only::Any }));
    errors.sort_by_key(|e| e.range.start());
    let errors55 = errors.iter().filter(|e| e.only != Only::Lua54).cloned().collect();
    errors.retain(|e| e.only != Only::Lua55);
    Parse { green, errors, errors55, deep: depth > DEEP_TREE, tlua }
}

/// The lexer's tokens with the ones the parser split (`>>` closing two generic
/// lists) cut in pieces, and the new index of each non-trivia token. `kinds` is
/// the parser's token list after the splits; `splits` holds, for each split, the
/// index of the original non-trivia token.
fn split_tokens(tokens: &[lexer::Token], kinds: &[SyntaxKind], splits: &[usize]) -> (Vec<lexer::Token>, Vec<usize>) {
    let mut out = Vec::with_capacity(tokens.len() + splits.len());
    let mut index = Vec::with_capacity(kinds.len());
    let (mut real, mut at, mut s) = (0usize, 0usize, 0usize);
    for t in tokens {
        if t.kind.is_trivia() {
            out.push(*t);
            continue;
        }
        let mut cuts = 0u32;
        while splits.get(s) == Some(&real) {
            cuts += 1;
            s += 1;
        }
        // Every piece but the last is one `>`.
        for _ in 0..cuts {
            index.push(out.len());
            out.push(lexer::Token { kind: kinds[at], len: TextSize::from(1) });
            at += 1;
        }
        index.push(out.len());
        out.push(lexer::Token { kind: kinds[at], len: t.len - TextSize::from(cuts) });
        at += 1;
        real += 1;
    }
    (out, index)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tlua_tests;
