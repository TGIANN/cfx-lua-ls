//! Which function a doc block's `---@param` and `---@return` lines describe,
//! as LuaLS binds them (`bindDocWithSources`): a block binds to what starts on
//! the line right after its last line, at any depth. A `---@param p` goes to
//! the first function on that line with a parameter `p` (a function without
//! one does not take it); a `---@return` to the first function on the line.
//! The types and the doc lints both read the binding from here.

use crate::luacats::Tag;
use crate::{TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;
use rowan::{NodeOrToken, WalkEvent};

/// Where a function starts: its `function` keyword.
fn function_start(body: &SyntaxNode) -> Option<TextSize> {
    let holder = body.parent()?;
    holder
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == FUNCTION_KW)
        .map(|t| t.text_range().start())
}

/// The line holding `at`, without its line break.
pub(crate) fn line_of(text: &str, at: TextSize) -> TextRange {
    let i = usize::from(at).min(text.len());
    let start = text[..i].rfind('\n').map_or(0, |n| n + 1);
    let end = text[i..].find('\n').map_or(text.len(), |n| i + n);
    TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
}

/// The functions (their `FUNC_BODY`) whose `function` keyword is on `line`,
/// in source order.
pub(crate) fn line_functions(root: &SyntaxNode, line: TextRange) -> Vec<SyntaxNode> {
    if !root.text_range().contains_range(line) {
        return Vec::new();
    }
    let top = match root.covering_element(line) {
        NodeOrToken::Node(n) => n,
        NodeOrToken::Token(t) => match t.parent() {
            Some(p) => p,
            None => return Vec::new(),
        },
    };
    let mut out: Vec<(TextSize, SyntaxNode)> = Vec::new();
    let mut walk = top.preorder();
    while let Some(event) = walk.next() {
        let WalkEvent::Enter(n) = event else { continue };
        let r = n.text_range();
        if r.end() <= line.start() || r.start() >= line.end() {
            walk.skip_subtree();
            continue;
        }
        if n.kind() == FUNC_BODY
            && let Some(at) = function_start(&n).filter(|at| line.contains(*at))
        {
            out.push((at, n));
        }
    }
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, n)| n).collect()
}

/// Whether a `---@param name` names a parameter of the function: `...` the
/// vararg, `self` a method's.
fn has_param(body: &SyntaxNode, name: &str) -> bool {
    let named = body
        .children()
        .filter(|c| c.kind() == PARAM_LIST)
        .flat_map(|l| l.children().filter(|p| p.kind() == PARAM))
        .any(|p| cfx_lua_syntax::first_token(&p).is_some_and(|t| t.text() == name));
    named
        || (name == "self"
            && body.parent().is_some_and(|h| {
                h.kind() == FUNCTION_STAT
                    && h.children()
                        .any(|c| c.kind() == FUNC_NAME && c.children_with_tokens().any(|t| t.kind() == COLON))
            }))
}

/// Of one line's functions, the one a `---@param name` above the line binds.
pub(crate) fn param_binder<'a>(funcs: &'a [SyntaxNode], name: &str) -> Option<&'a SyntaxNode> {
    funcs.iter().find(|b| has_param(b, name))
}

/// The doc block right above `line`: its `--` comment lines, each a line of
/// its own, up to a blank line or code. A comment after code on the line
/// above (`on('a', ---@param p T`) is a block of its own; its code is
/// returned too: LuaLS binds such a block to that code first.
fn block_above<'a>(root: &SyntaxNode, text: &'a str, line: TextRange) -> (Vec<(TextSize, &'a str)>, Option<TextRange>) {
    let comment =
        |at: TextSize| crate::util::token_at(root, at).filter(|t| t.kind() == COMMENT && t.text_range().start() == at);
    let mut lines = Vec::new();
    let mut end = usize::from(line.start());
    while end > 0 {
        let above = line_of(text, TextSize::from((end - 1) as u32));
        let body = &text[above];
        let trimmed = body.trim_start();
        let at = above.start() + TextSize::of(&body[..body.len() - trimmed.len()]);
        if !trimmed.starts_with("--") {
            // `code ---@param p T`: only right above the line.
            if lines.is_empty()
                && let Some(i) = body.find("--")
                && let Some(tok) = comment(above.start() + TextSize::from(i as u32))
            {
                let at = tok.text_range().start();
                return (
                    vec![(
                        at + TextSize::from(2),
                        &text[TextRange::new(at + TextSize::from(2), tok.text_range().end())],
                    )],
                    Some(TextRange::new(above.start(), at)),
                );
            }
            break;
        }
        // A real comment token (not `--` inside a long string) that is a line comment.
        let Some(tok) = comment(at) else { break };
        lines.push((at + TextSize::from(2), &text[TextRange::new(at + TextSize::from(2), tok.text_range().end())]));
        end = usize::from(above.start());
    }
    lines.reverse();
    (lines, None)
}

/// The `---@param`, `---@return` and `---@generic` lines of the doc block
/// above `body`'s line that LuaLS binds to `body`.
pub(crate) fn function_tags(root: &SyntaxNode, text: &str, body: &SyntaxNode) -> Vec<Tag> {
    let Some(start) = function_start(body) else { return Vec::new() };
    let line = line_of(text, start);
    let (lines, before) = block_above(root, text, line);
    if lines.is_empty() {
        return Vec::new();
    }
    // A block after code binds the functions before it on its line first.
    let earlier = before.map(|r| line_functions(root, r)).unwrap_or_default();
    let funcs: Vec<SyntaxNode> = if earlier.is_empty() { line_functions(root, line) } else { earlier };
    let first = funcs.first() == Some(body);
    crate::luacats::parse_lines(lines)
        .0
        .into_iter()
        .map(|t| t.tag)
        .filter(|t| match t {
            Tag::Param { name, .. } => param_binder(&funcs, name) == Some(body),
            // `---@vararg T` binds as `---@param ... T` does.
            Tag::Vararg(_) => param_binder(&funcs, "...") == Some(body),
            Tag::Return { .. } | Tag::Generic { .. } => first,
            _ => false,
        })
        .collect()
}
