//! Edits offered for a lint in the editor only: they change what the code
//! means, so `check --fix` and the MCP tool never apply them.

use super::{Fix, Lint};
use crate::{Names, Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

/// The suggestions for one lint of the file.
pub fn suggestions(parse: &Parse, names: &Names, text: &str, lint: &Lint) -> Vec<Fix> {
    let root = parse.syntax();
    let mut out = Vec::new();
    match lint.code {
        // `if not x then return end` above the statement that uses `x`.
        "need-check-nil" => {
            let name = &text[lint.range];
            if let Some(stat) = statement_at(&root, lint.range.start()) {
                let (at, indent) = line_start(text, stat.text_range().start());
                out.push(Fix { title: format!("Add `if not {name} then return end`"), edits: vec![(TextRange::empty(at), format!("{indent}if not {name} then return end\n"))] });
            }
        }
        // `---@field f T` in the file's own `---@class C`.
        "inject-field" => {
            let field = &text[lint.range];
            if let Some(class) = backticked(&lint.message, 0)
                && let Some(at) = class_block_end(text, class)
            {
                let ty = value_of_field(&root, lint.range).map_or("any".to_string(), |v| match v.kind() {
                    LITERAL_EXPR => match v.first_token().map(|t| t.kind()) {
                        Some(STRING) => "string".into(),
                        Some(NUMBER) => widened(&text[v.text_range()]),
                        Some(TRUE_KW | FALSE_KW) => "boolean".into(),
                        _ => "any".into(),
                    },
                    TABLE_EXPR => "table".into(),
                    FUNCTION_EXPR => "function".into(),
                    _ => crate::types::type_at(parse, names, text, v.text_range().start()).map_or("any".to_string(), |t| widened(&t)),
                });
                out.push(Fix { title: format!("Add `---@field {field} {ty}` to `{class}`"), edits: vec![(TextRange::empty(at), format!("---@field {field} {ty}\n"))] });
            }
        }
        // `---@cast x T` above the call that passes the name `x`.
        "param-type-mismatch" => {
            let arg = root.covering_element(lint.range);
            let arg = arg.as_node().cloned().or_else(|| arg.parent());
            // A local or parameter: `---@cast` names no global.
            let local = |a: &SyntaxNode| names.refs.iter().any(|r| r.range == a.text_range() && matches!(r.target, crate::Target::Decl(_)));
            if let Some(arg) = arg.filter(|a| a.kind() == NAME_EXPR && a.text_range() == lint.range && local(a))
                && let Some(want) = backticked(&lint.message, 1)
                && !want.starts_with("fun(")
                && let Some(stat) = statement_at(&root, arg.text_range().start())
            {
                let name = &text[arg.text_range()];
                let (at, indent) = line_start(text, stat.text_range().start());
                out.push(Fix { title: format!("Add `---@cast {name} {want}`"), edits: vec![(TextRange::empty(at), format!("{indent}---@cast {name} {want}\n"))] });
            }
        }
        _ => {}
    }
    out
}

/// The `n`th backticked part of a message.
fn backticked(message: &str, n: usize) -> Option<&str> {
    message.split('`').skip(1).step_by(2).nth(n)
}

/// The innermost statement (a child of a block) at `offset`.
fn statement_at(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
    let tok = root.token_at_offset(offset).right_biased()?;
    tok.parent_ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK))
}

/// The start of the line holding `offset`, and its indentation, when only
/// whitespace stands before `offset` on it.
fn line_start(text: &str, offset: TextSize) -> (TextSize, String) {
    let o = usize::from(offset);
    let start = text[..o].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[start..o];
    if before.trim().is_empty() {
        (TextSize::from(start as u32), before.to_string())
    } else {
        (offset, String::new())
    }
}

/// Where a new `---@field` line goes: after the last `---` line of the doc
/// block that declares `---@class name` in this file.
fn class_block_end(text: &str, name: &str) -> Option<TextSize> {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        offset += line.len();
        let t = line.trim_start();
        let declares = t.strip_prefix("---@class").map(str::trim_start).map(|r| r.strip_prefix("(exact)").map_or(r, str::trim_start)).is_some_and(|r| {
            r.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == ':' || c == '<'))
        });
        if !declares {
            continue;
        }
        while let Some(next) = lines.peek() {
            let t = next.trim_start();
            if !t.starts_with("---@field") && !t.starts_with("---|") {
                break;
            }
            offset += next.len();
            lines.next();
        }
        // The last line may lack its newline.
        return text[..offset].ends_with('\n').then_some(TextSize::from(offset as u32));
    }
    None
}

/// The value written to the field at `range`: `obj.f = v`, `{ f = v }`.
fn value_of_field(root: &SyntaxNode, range: TextRange) -> Option<SyntaxNode> {
    let tok = root.token_at_offset(range.start()).right_biased()?;
    let holder = tok.parent_ancestors().find(|a| matches!(a.kind(), INDEX_EXPR | FIELD_NAMED))?;
    if holder.kind() == FIELD_NAMED {
        return holder.children().last().filter(|v| v.text_range().start() > range.end());
    }
    let list = holder.parent().filter(|p| p.kind() == VAR_LIST)?;
    let i = list.children().position(|c| c == holder)?;
    list.parent()?.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
}

/// A value's type as a field type: a literal widened to its kind, an
/// unknown or long one as `any`.
fn widened(t: &str) -> String {
    let t = t.trim();
    if t.starts_with('"') || t.starts_with('\'') {
        return "string".into();
    }
    if t == "true" || t == "false" {
        return "boolean".into();
    }
    if t.parse::<i64>().is_ok() {
        return "integer".into();
    }
    if t.parse::<f64>().is_ok() {
        return "number".into();
    }
    if t.is_empty() || t.contains("unknown") || t.contains('\n') || t.len() > 60 || t == "nil" {
        return "any".into();
    }
    t.to_string()
}
