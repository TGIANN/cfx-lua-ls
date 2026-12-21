//! Edits offered for a lint in the editor only: they change what the code
//! means, so `check --fix` and the MCP tool never apply them.

use super::{Fix, Lint};
use crate::{Names, Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

/// The suggestions for one lint of the file.
pub fn suggestions(parse: &Parse, names: &Names, text: &str, lint: &Lint, cx: &crate::FileCtx) -> Vec<Fix> {
    let root = parse.syntax();
    let mut out = Vec::new();
    match lint.code {
        // `if not x then return end` above the statement that uses `x`.
        "need-check-nil" => {
            let name = &text[lint.range];
            if let Some(stat) = statement_at(&root, lint.range.start()) {
                let (at, indent) = line_start(text, stat.text_range().start());
                out.push(Fix {
                    title: format!("Add `if not {name} then return end`"),
                    edits: vec![(TextRange::empty(at), format!("{indent}if not {name} then return end\n"))],
                });
            }
        }
        // `---@field f T` in the file's own `---@class C`.
        "inject-field" => {
            let field = &text[lint.range];
            if let Some(class) = backticked(&lint.message, 0)
                && let Some(at) = class_block_end(text, class)
            {
                let ty = written_type(parse, names, text, lint.range, cx);
                out.push(Fix {
                    title: format!("Add `---@field {field} {ty}` to `{class}`"),
                    edits: vec![(TextRange::empty(at), format!("---@field {field} {ty}\n"))],
                });
            }
        }
        // `---@field f any` in the file's own `---@class C` of the value read.
        "undefined-field" => {
            let field = &text[lint.range];
            let tok = crate::util::token_at(&root, lint.range.start());
            let holder =
                tok.and_then(|t| t.parent_ancestors().find(|a| matches!(a.kind(), INDEX_EXPR | METHOD_CALL_EXPR)));
            if let Some(holder) = holder
                && let Some(object) = holder.first_child()
                && let Some(class) = cx
                    .types(parse, names, text)
                    .type_view_at(object.text_range().end() - TextSize::from(1), &crate::types::TypeSettings::default())
                && class.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
                && let Some(at) = class_block_end(text, &class)
            {
                let ty = if holder.kind() == METHOD_CALL_EXPR { "function" } else { "any" };
                out.push(Fix {
                    title: format!("Add `---@field {field} {ty}` to `{class}`"),
                    edits: vec![(
                        TextRange::empty(at),
                        format!(
                            "---@field {field} {ty}
"
                        ),
                    )],
                });
            }
        }
        // `---@cast x T` above the call that passes the name `x` / the
        // statement that assigns it (`local v = x`, `v = x`: the range is `v`).
        "param-type-mismatch" | "assign-type-mismatch" => {
            let arg = root.covering_element(lint.range);
            let arg = arg.as_node().cloned().or_else(|| arg.parent());
            let arg = if lint.code == "assign-type-mismatch" { arg.and_then(|t| assigned_value(&t)) } else { arg };
            // A local or parameter: `---@cast` names no global.
            let local = |a: &SyntaxNode| {
                names.refs.iter().any(|r| r.range == a.text_range() && matches!(r.target, crate::Target::Decl(_)))
            };
            let whole = |a: &SyntaxNode| lint.code == "assign-type-mismatch" || a.text_range() == lint.range;
            if let Some(arg) = arg.filter(|a| a.kind() == NAME_EXPR && whole(a) && local(a))
                && let Some(want) = backticked(&lint.message, 1)
                && !want.starts_with("fun(")
                && let Some(stat) = statement_at(&root, arg.text_range().start())
            {
                let name = &text[arg.text_range()];
                // Above the statement's doc lines (`---@type T`), which lead it.
                let (at, indent) = line_start(text, doc_start(text, stat.text_range().start()));
                out.push(Fix {
                    title: format!("Add `---@cast {name} {want}`"),
                    edits: vec![(TextRange::empty(at), format!("{indent}---@cast {name} {want}\n"))],
                });
            }
        }
        _ => {}
    }
    out
}

/// "Generate doc comment" on the header of a function with no `---` lines
/// above it (`function f(a)`, `local function f(a)`, `M.f = function(a)`):
/// `---@param` / `---@return` lines with the types the file shows.
pub fn generate_doc(parse: &Parse, names: &Names, text: &str, offset: TextSize, cx: &crate::FileCtx) -> Option<Fix> {
    let root = parse.syntax();
    let tok = crate::util::token_at(&root, offset)?;
    let stat = tok
        .parent_ancestors()
        .find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT))?;
    let body = stat.descendants().find(|n| n.kind() == FUNC_BODY)?;
    // `local f = function(a)` / `M.f = function(a)`: the value is the function.
    if matches!(stat.kind(), LOCAL_STAT | ASSIGN_STAT)
        && body.parent().and_then(|f| f.parent()).and_then(|l| l.parent()).as_ref() != Some(&stat)
    {
        return None;
    }
    // Only on the header: the statement's start to the end of its parameters.
    let header_end =
        body.children().find(|c| c.kind() == PARAM_LIST).map_or(body.text_range().start(), |l| l.text_range().end());
    if offset > header_end {
        return None;
    }
    // Documented: `---` lines lead the statement (inside it, as its leading
    // comments, or right above it).
    let leading = stat
        .children_with_tokens()
        .map_while(|e| e.into_token())
        .take_while(|t| matches!(t.kind(), COMMENT | WHITESPACE));
    if leading.into_iter().any(|t| t.kind() == COMMENT && t.text().starts_with("---"))
        || doc_start(text, stat.text_range().start()) != stat.text_range().start()
    {
        return None;
    }
    let lines = crate::doc_complete::doc_lines(parse, names, text, &body, cx);
    if lines.is_empty() {
        return None;
    }
    // Right above the statement's code: below a plain `--` comment it leads with.
    let first = stat
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
    let (at, indent) = line_start(text, first.text_range().start());
    let block: String = lines.iter().map(|l| format!("{indent}---{l}\n")).collect();
    Some(Fix { title: "Generate doc comment".to_string(), edits: vec![(TextRange::empty(at), block)] })
}

/// "Generate class" on the name of `local name = { a = 1, ... }` (or a
/// global set so) with no `---` lines above it: a `---@class Name` (the name
/// with its first letter in capitals) and a `---@field` for each field, typed
/// from the values.
pub fn generate_class(parse: &Parse, names: &Names, text: &str, offset: TextSize, cx: &crate::FileCtx) -> Option<Fix> {
    let root = parse.syntax();
    let tok = crate::util::token_at(&root, offset)?;
    let stat = tok.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT))?;
    // One name and one value, the value a constructor; the offset on the name.
    let (targets, values): (Vec<SyntaxNode>, Vec<SyntaxNode>) = match stat.kind() {
        LOCAL_STAT => (
            stat.children().filter(|c| c.kind() == LOCAL_NAME).collect(),
            stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect(),
        ),
        _ => {
            let mut lists = stat.children().filter(|c| matches!(c.kind(), VAR_LIST | EXPR_LIST));
            (lists.next()?.children().collect(), lists.next()?.children().collect())
        }
    };
    let ([target], [table]) = (targets.as_slice(), values.as_slice()) else { return None };
    if table.kind() != TABLE_EXPR
        || !(target.kind() == LOCAL_NAME || target.kind() == NAME_EXPR)
        || !target.text_range().contains_inclusive(offset)
    {
        return None;
    }
    let leading = stat
        .children_with_tokens()
        .map_while(|e| e.into_token())
        .take_while(|t| matches!(t.kind(), COMMENT | WHITESPACE));
    if leading.into_iter().any(|t| t.kind() == COMMENT && t.text().starts_with("---"))
        || doc_start(text, stat.text_range().start()) != stat.text_range().start()
    {
        return None;
    }
    let fields = crate::types::constructor_fields(parse, names, text, table.text_range().start(), cx)?;
    let name = target.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
    let mut chars = name.text().chars();
    let class: String = chars.next()?.to_uppercase().chain(chars).collect();
    let first = stat
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
    let (at, indent) = line_start(text, first.text_range().start());
    let mut block = format!("{indent}---@class {class}\n");
    block.extend(fields.iter().map(|(f, t)| format!("{indent}---@field {f} {t}\n")));
    Some(Fix { title: format!("Generate class {class}"), edits: vec![(TextRange::empty(at), block)] })
}

/// The type of the value written to the field at `range`, for a declaration.
fn written_type(parse: &Parse, names: &Names, text: &str, range: TextRange, cx: &crate::FileCtx) -> String {
    value_of_field(&parse.syntax(), range).map_or("any".to_string(), |v| match v.kind() {
        LITERAL_EXPR => match v.first_token().map(|t| t.kind()) {
            Some(STRING) => "string".into(),
            Some(NUMBER) => widened(&text[v.text_range()]),
            Some(TRUE_KW | FALSE_KW) => "boolean".into(),
            _ => "any".into(),
        },
        TABLE_EXPR => "table".into(),
        FUNCTION_EXPR => "function".into(),
        _ => cx.types(parse, names, text).written_view(&v),
    })
}

/// The value a `local` / assignment statement gives the target `t`.
fn assigned_value(t: &SyntaxNode) -> Option<SyntaxNode> {
    let stat = t.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT))?;
    let targets: Vec<SyntaxNode> = match stat.kind() {
        LOCAL_STAT => stat.children().filter(|c| c.kind() == LOCAL_NAME).collect(),
        _ => stat.children().find(|c| c.kind() == VAR_LIST)?.children().collect(),
    };
    let i = targets.iter().position(|x| x.text_range().contains_range(t.text_range()))?;
    stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
}

/// Where the `---` lines right above the statement at `offset` begin (their
/// first non-blank character), else `offset`.
fn doc_start(text: &str, offset: TextSize) -> TextSize {
    let line_of = |o: usize| text[..o].rfind('\n').map_or(0, |i| i + 1);
    let mut start = line_of(usize::from(offset));
    let mut found = None;
    while start > 0 {
        let prev = line_of(start - 1);
        let line = &text[prev..start];
        if !line.trim_start().starts_with("---") {
            break;
        }
        found = Some(prev + (line.len() - line.trim_start().len()));
        start = prev;
    }
    found.map_or(offset, |o| TextSize::from(o as u32))
}

/// The `n`th backticked part of a message.
fn backticked(message: &str, n: usize) -> Option<&str> {
    message.split('`').skip(1).step_by(2).nth(n)
}

/// The innermost statement (a child of a block) at `offset`.
fn statement_at(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxNode> {
    let tok = crate::util::token_at(root, offset)?;
    tok.parent_ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK))
}

/// The start of the line holding `offset`, and its indentation, when only
/// whitespace stands before `offset` on it.
fn line_start(text: &str, offset: TextSize) -> (TextSize, String) {
    let o = usize::from(offset);
    let start = text[..o].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[start..o];
    if before.trim().is_empty() { (TextSize::from(start as u32), before.to_string()) } else { (offset, String::new()) }
}

/// Where a new `---@field` line goes: after the last `---` line of the doc
/// block that declares `---@class name` in this file.
fn class_block_end(text: &str, name: &str) -> Option<TextSize> {
    let mut offset = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        offset += line.len();
        let t = line.trim_start();
        let declares = t
            .strip_prefix("---@class")
            .map(str::trim_start)
            .map(|r| r.strip_prefix("(exact)").map_or(r, str::trim_start))
            .is_some_and(|r| {
                r.strip_prefix(name).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == ':' || c == '<')
                })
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
    let tok = crate::util::token_at(root, range.start())?;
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
