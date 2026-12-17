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
                out.push(Fix { title: format!("Add `if not {name} then return end`"), edits: vec![(TextRange::empty(at), format!("{indent}if not {name} then return end\n"))] });
            }
        }
        // `.tlua`: the member in the file's own `interface C`.
        "inject-field" if parse.is_tlua() && backticked(&lint.message, 0).is_some_and(|c| interface_body(&root, c).is_some()) => {
            let class = backticked(&lint.message, 0).unwrap_or_default();
            if let Some(fix) = add_interface_member(parse, names, text, class, lint.range, cx) {
                out.push(fix);
            }
        }
        // `.tlua`: the members the constructor lacks.
        "missing-fields" if parse.is_tlua() => {
            if let Some(fix) = add_missing_members(parse, text, lint.range.start()) {
                out.push(fix);
            }
        }
        // `---@field f T` in the file's own `---@class C`.
        "inject-field" => {
            let field = &text[lint.range];
            if let Some(class) = backticked(&lint.message, 0)
                && let Some(at) = class_block_end(text, class)
            {
                let ty = written_type(parse, names, text, lint.range, cx);
                out.push(Fix { title: format!("Add `---@field {field} {ty}` to `{class}`"), edits: vec![(TextRange::empty(at), format!("---@field {field} {ty}\n"))] });
            }
        }
        // `---@field f any` in the file's own `---@class C` of the value read.
        "undefined-field" => {
            let field = &text[lint.range];
            let tok = crate::util::token_at(&root, lint.range.start());
            let holder = tok.and_then(|t| t.parent_ancestors().find(|a| matches!(a.kind(), INDEX_EXPR | METHOD_CALL_EXPR)));
            if let Some(holder) = holder
                && let Some(object) = holder.first_child()
                && let Some(class) = cx.types(parse, names, text).type_view_at(object.text_range().end() - TextSize::from(1), &crate::types::TypeSettings::default())
                && class.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
                && let Some(at) = class_block_end(text, &class)
            {
                let ty = if holder.kind() == METHOD_CALL_EXPR { "function" } else { "any" };
                out.push(Fix { title: format!("Add `---@field {field} {ty}` to `{class}`"), edits: vec![(TextRange::empty(at), format!("---@field {field} {ty}
"))] });
            }
        }
        // `---@cast x T` above the call that passes the name `x` / the
        // statement that assigns it (`local v = x`, `v = x`: the range is `v`).
        "param-type-mismatch" | "assign-type-mismatch" => {
            let arg = root.covering_element(lint.range);
            let arg = arg.as_node().cloned().or_else(|| arg.parent());
            let arg = if lint.code == "assign-type-mismatch" { arg.and_then(|t| assigned_value(&t)) } else { arg };
            // A local or parameter: `---@cast` names no global.
            let local = |a: &SyntaxNode| names.refs.iter().any(|r| r.range == a.text_range() && matches!(r.target, crate::Target::Decl(_)));
            let whole = |a: &SyntaxNode| lint.code == "assign-type-mismatch" || a.text_range() == lint.range;
            if let Some(arg) = arg.filter(|a| a.kind() == NAME_EXPR && whole(a) && local(a))
                && let Some(want) = backticked(&lint.message, 1)
                && !want.starts_with("fun(")
                && let Some(stat) = statement_at(&root, arg.text_range().start())
            {
                let name = &text[arg.text_range()];
                // Above the statement's doc lines (`---@type T`), which lead it.
                let (at, indent) = line_start(text, doc_start(text, stat.text_range().start()));
                out.push(Fix { title: format!("Add `---@cast {name} {want}`"), edits: vec![(TextRange::empty(at), format!("{indent}---@cast {name} {want}\n"))] });
            }
        }
        _ => {}
    }
    out
}

/// "Generate doc comment" on the header of a function with no `---` lines
/// above it (`function f(a)`, `local function f(a)`, `M.f = function(a)`):
/// `---@param` / `---@return` lines with the types the file shows.
///
/// In a `.tlua` file "Add types": the same types written inline, after each
/// parameter with none and after the parameter list when it has no return
/// type.
pub fn generate_doc(parse: &Parse, names: &Names, text: &str, offset: TextSize, cx: &crate::FileCtx) -> Option<Fix> {
    let root = parse.syntax();
    let tok = crate::util::token_at(&root, offset)?;
    let stat = tok.parent_ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT))?;
    let body = stat.descendants().find(|n| n.kind() == FUNC_BODY)?;
    // `local f = function(a)` / `M.f = function(a)`: the value is the function.
    if matches!(stat.kind(), LOCAL_STAT | ASSIGN_STAT) && body.parent().and_then(|f| f.parent()).and_then(|l| l.parent()).as_ref() != Some(&stat) {
        return None;
    }
    // Only on the header: the statement's start to the end of its parameters.
    let header_end = body.children().find(|c| c.kind() == PARAM_LIST).map_or(body.text_range().start(), |l| l.text_range().end());
    if offset > header_end {
        return None;
    }
    // Documented: `---` lines lead the statement (inside it, as its leading
    // comments, or right above it).
    let leading = stat.children_with_tokens().map_while(|e| e.into_token()).take_while(|t| matches!(t.kind(), COMMENT | WHITESPACE));
    if leading.into_iter().any(|t| t.kind() == COMMENT && t.text().starts_with("---")) || doc_start(text, stat.text_range().start()) != stat.text_range().start() {
        return None;
    }
    if parse.is_tlua() {
        return inline_types(parse, names, text, &body, cx);
    }
    let lines = crate::doc_complete::doc_lines(parse, names, text, &body, cx);
    if lines.is_empty() {
        return None;
    }
    // Right above the statement's code: below a plain `--` comment it leads with.
    let first = stat.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
    let (at, indent) = line_start(text, first.text_range().start());
    let block: String = lines.iter().map(|l| format!("{indent}---{l}\n")).collect();
    Some(Fix { title: "Generate doc comment".to_string(), edits: vec![(TextRange::empty(at), block)] })
}

/// "Generate class" on the name of `local name = { a = 1, ... }` (or a
/// global set so) with no `---` lines above it: a `---@class Name` (the name
/// with its first letter in capitals) and a `---@field` for each field, typed
/// from the values.
///
/// In a `.tlua` file an `interface` instead, and the local typed with it
/// (`local shop: Shop = {...}`; a global's table cast, `Shop = {...} as Shop`).
pub fn generate_class(parse: &Parse, names: &Names, text: &str, offset: TextSize, cx: &crate::FileCtx) -> Option<Fix> {
    let root = parse.syntax();
    let tok = crate::util::token_at(&root, offset)?;
    let stat = tok.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT))?;
    // One name and one value, the value a constructor; the offset on the name.
    let (targets, values): (Vec<SyntaxNode>, Vec<SyntaxNode>) = match stat.kind() {
        LOCAL_STAT => (stat.children().filter(|c| c.kind() == LOCAL_NAME).collect(), stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect()),
        _ => {
            let mut lists = stat.children().filter(|c| matches!(c.kind(), VAR_LIST | EXPR_LIST));
            (lists.next()?.children().collect(), lists.next()?.children().collect())
        }
    };
    let ([target], [table]) = (targets.as_slice(), values.as_slice()) else { return None };
    if table.kind() != TABLE_EXPR || !(target.kind() == LOCAL_NAME || target.kind() == NAME_EXPR) || !target.text_range().contains_inclusive(offset) {
        return None;
    }
    let leading = stat.children_with_tokens().map_while(|e| e.into_token()).take_while(|t| matches!(t.kind(), COMMENT | WHITESPACE));
    if leading.into_iter().any(|t| t.kind() == COMMENT && t.text().starts_with("---")) || doc_start(text, stat.text_range().start()) != stat.text_range().start() {
        return None;
    }
    let fields = crate::types::constructor_fields(parse, names, text, table.text_range().start(), cx)?;
    let name = target.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
    let mut chars = name.text().chars();
    let class: String = chars.next()?.to_uppercase().chain(chars).collect();
    let first = stat.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
    let (at, indent) = line_start(text, first.text_range().start());
    if parse.is_tlua() {
        // Already typed: `local shop: Shop = {...}`.
        if target.children().any(|c| c.kind() == TYPE_ANNOT) {
            return None;
        }
        let members: Option<String> = fields.iter().map(|(f, t)| crate::tlua_migrate::inline_type(t).map(|t| format!("{indent}    {f}: {t}\n"))).collect();
        let block = format!("{indent}interface {class} {{\n{}{indent}}}\n", members?);
        let typed = if target.kind() == LOCAL_NAME {
            (TextRange::empty(target.text_range().end()), format!(": {class}"))
        } else {
            (TextRange::empty(table.text_range().end()), format!(" as {class}"))
        };
        return Some(Fix { title: format!("Generate interface {class}"), edits: vec![(TextRange::empty(at), block), typed] });
    }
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
        _ => cx.types(parse, names, text).type_view_at(v.text_range().start(), &crate::types::TypeSettings::default()).map_or("any".to_string(), |t| widened(&t)),
    })
}

/// The body (`TYPE_TABLE`) of the file's `interface name`.
fn interface_body(root: &SyntaxNode, name: &str) -> Option<SyntaxNode> {
    root.descendants()
        .filter(|n| n.kind() == INTERFACE_STAT)
        .find(|n| n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == name))?
        .children()
        .find(|c| c.kind() == TYPE_TABLE)
}

/// Edits putting `members` (each a member's text) into a table: before its
/// closing brace, one per line in a table written over several lines (as
/// indented as its first entry, `,` after each when its entries have one),
/// else after its last entry on the line.
fn append_members(text: &str, table: &SyntaxNode, entries: &[SyntaxNode], members: &[String], sep: &str) -> Option<Vec<(TextRange, String)>> {
    let close = table.last_token().filter(|t| t.kind() == R_CURLY)?;
    let inner = &text[table.text_range()];
    if !inner.contains('\n') {
        let at = entries.last().map_or(table.text_range().start() + TextSize::from(1), |e| e.text_range().end());
        let after_last = text[usize::from(at)..usize::from(close.text_range().start())].trim();
        let lead = if entries.is_empty() { " " } else if after_last.starts_with([',', ';']) { "" } else { ", " };
        let at = if after_last.starts_with([',', ';']) { at + TextSize::from(1) } else { at };
        let body = members.join(", ");
        let tail = if entries.is_empty() { " " } else { "" };
        let lead = if lead.is_empty() { " " } else { lead };
        return Some(vec![(TextRange::empty(at), format!("{lead}{body}{tail}"))]);
    }
    // The closing brace on its own line, or after the last entry.
    let o = usize::from(close.text_range().start());
    let close_start = text[..o].rfind('\n').map_or(0, |i| i + 1);
    let own_line = text[close_start..o].trim().is_empty();
    let close_indent = if own_line { text[close_start..o].to_string() } else { text[close_start..].chars().take_while(|c| matches!(c, ' ' | '\t')).collect() };
    let indent = match entries.first().map(|e| line_start(text, e.text_range().start())) {
        Some((_, i)) if !i.is_empty() => i,
        _ => format!("{close_indent}    "),
    };
    // A separator after each entry when the last one has it (or one is needed).
    let last_sep = entries.last().map(|e| {
        let rest = &text[usize::from(e.text_range().end())..usize::from(close.text_range().start())];
        rest.trim_start().starts_with([',', ';'])
    });
    let mut edits = Vec::new();
    let each = if last_sep == Some(true) || sep == "," { "," } else { "" };
    if let (Some(e), Some(false)) = (entries.last(), last_sep)
        && !each.is_empty()
    {
        edits.push((TextRange::empty(e.text_range().end()), ",".to_string()));
    }
    let block: String = members.iter().map(|m| format!("{indent}{m}{each}\n")).collect();
    if own_line {
        edits.push((TextRange::empty(TextSize::from(close_start as u32)), block));
    } else {
        edits.push((TextRange::empty(close.text_range().start()), format!("\n{block}{close_indent}")));
    }
    Some(edits)
}

/// "Add `m` to `C`": a member for the method or field the lint names, typed
/// from the method's header or the value written.
fn add_interface_member(parse: &Parse, names: &Names, text: &str, class: &str, range: TextRange, cx: &crate::FileCtx) -> Option<Fix> {
    let root = parse.syntax();
    let body = interface_body(&root, class)?;
    let field = &text[range];
    let tok = crate::util::token_at(&root, range.start())?;
    let func = tok.parent_ancestors().find(|a| a.kind() == FUNCTION_STAT).filter(|f| f.children().any(|c| c.kind() == FUNC_NAME && c.text_range().contains_range(range)));
    let ty = match func {
        Some(f) => {
            let fbody = f.children().find(|c| c.kind() == FUNC_BODY)?;
            let method = f.children().find(|c| c.kind() == FUNC_NAME).is_some_and(|n| text[n.text_range()].contains(':'));
            let params = fbody.children().find(|c| c.kind() == PARAM_LIST)?;
            let mut ps: Vec<String> = if method { vec![format!("self: {class}")] } else { Vec::new() };
            for p in params.children().filter(|c| c.kind() == PARAM) {
                let name = crate::util::param_name(&p);
                let annot = p.children().find(|c| c.kind() == TYPE_ANNOT).map(|a| text[a.text_range()].trim().to_string());
                ps.push(match annot {
                    Some(a) => format!("{name}{a}"),
                    None => format!("{name}: any"),
                });
            }
            let rets = fbody.children().find(|c| c.kind() == TYPE_ANNOT).map(|a| text[a.text_range()].trim().to_string()).unwrap_or_default();
            let fun = format!("fun({}){rets}", ps.join(", "));
            // `fun(): A, B` would read `B` as the next member.
            if rets.contains(',') { format!("({fun})") } else { fun }
        }
        None => crate::tlua_migrate::inline_type(&written_type(parse, names, text, range, cx)).unwrap_or_else(|| "any".to_string()),
    };
    let entries: Vec<SyntaxNode> = body.children().collect();
    let edits = append_members(text, &body, &entries, &[format!("{field}: {ty}")], "")?;
    Some(Fix { title: format!("Add `{field}` to interface `{class}`"), edits })
}

/// "Add the missing members" on `{...} as T`, or the constructor of a typed
/// local a `missing-fields` lint is on: each required member of the file's
/// interface `T` (and its parents in the file) the constructor lacks, with a
/// value of its type to replace.
pub fn add_missing_members(parse: &Parse, text: &str, offset: TextSize) -> Option<Fix> {
    if !parse.is_tlua() {
        return None;
    }
    let root = parse.syntax();
    let tok = crate::util::token_at(&root, offset)?;
    let (table, ty) = tok.parent_ancestors().find_map(|a| match a.kind() {
        CAST_EXPR => {
            let table = a.first_child().filter(|c| c.kind() == TABLE_EXPR)?;
            let ty = a.children().find(|c| c.kind() == AS_TYPE).and_then(|t| t.children().find_map(|c| crate::tlua::doc_type(&c)))?;
            Some((table, ty))
        }
        LOCAL_STAT => {
            let names: Vec<SyntaxNode> = a.children().filter(|c| c.kind() == LOCAL_NAME).collect();
            let values: Vec<SyntaxNode> = a.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
            let ([name], [table]) = (names.as_slice(), values.as_slice()) else { return None };
            let ty = crate::tlua::annotation(name).map(|(t, _)| t)?;
            (table.kind() == TABLE_EXPR && table.text_range().contains_inclusive(offset)).then(|| (table.clone(), ty))
        }
        _ => None,
    })?;
    let crate::luacats::DocType::Name(name) = ty else { return None };
    let classes = crate::tlua::interfaces(&root);
    // The members, the interface's own first, then its parents' in the file.
    let mut fields: Vec<crate::api::DocField> = Vec::new();
    let mut todo = vec![name.clone()];
    let mut seen: Vec<String> = Vec::new();
    while let Some(n) = todo.pop() {
        if seen.contains(&n) {
            continue;
        }
        // Declared elsewhere (or a parent that is): its members are not known here.
        let c = classes.iter().find(|c| c.name == n)?;
        let new: Vec<crate::api::DocField> = c.fields.iter().filter(|f| !fields.iter().any(|g| g.name == f.name)).cloned().collect();
        fields.extend(new);
        todo.extend(c.parents.iter().rev().cloned());
        seen.push(n);
    }
    let entries: Vec<SyntaxNode> = table.children().filter(|c| matches!(c.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS)).collect();
    let have: Vec<String> = entries
        .iter()
        .filter(|e| e.kind() == FIELD_NAMED)
        .filter_map(|e| e.children_with_tokens().filter_map(|t| t.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()))
        .collect();
    let missing: Vec<String> = fields
        .iter()
        .filter(|f| !matches!(f.ty, crate::luacats::DocType::Optional(_)) && !have.contains(&f.name))
        .map(|f| format!("{} = {}", f.name, placeholder(&f.ty, &classes)))
        .collect();
    if missing.is_empty() {
        return None;
    }
    let edits = append_members(text, &table, &entries, &missing, ",")?;
    Some(Fix { title: format!("Add the missing members of `{name}`"), edits })
}

/// A value of type `ty` to start from: `''`, `0`, `false`, `{}`, a function,
/// the literal of a literal type; `nil` where none is known.
fn placeholder(ty: &crate::luacats::DocType, classes: &[crate::api::ClassDef]) -> String {
    use crate::luacats::DocType as T;
    match ty {
        T::Name(n) => match n.as_str() {
            "string" => "''".into(),
            "number" | "integer" => "0".into(),
            "boolean" => "false".into(),
            "table" => "{}".into(),
            "function" => "function() end".into(),
            n if classes.iter().any(|c| c.name == n) => "{}".into(),
            _ => "nil".into(),
        },
        T::Generic(..) | T::Array(_) | T::Table(_) | T::Tuple(_) => "{}".into(),
        T::Fun(_) => "function() end".into(),
        T::Str(..) | T::Int(_) | T::Bool(_) => crate::luacats::view(ty),
        T::Union(ms) => ms.iter().find(|m| !matches!(m, T::Name(n) if n == "nil")).map_or("nil".into(), |m| placeholder(m, classes)),
        _ => "nil".into(),
    }
}

/// `generate_doc` in a `.tlua` file: the inferred types inline, where the
/// header has none. `None` when nothing is left to write or a type has no
/// inline form.
fn inline_types(parse: &Parse, names: &Names, text: &str, body: &SyntaxNode, cx: &crate::FileCtx) -> Option<Fix> {
    let (ps, rets) = crate::types::inferred_signature(parse, names, text, body.text_range().start(), cx)?;
    let list = body.children().find(|c| c.kind() == PARAM_LIST)?;
    let mut edits = Vec::new();
    for p in list.children().filter(|c| c.kind() == PARAM) {
        if p.children().any(|c| c.kind() == TYPE_ANNOT) {
            continue;
        }
        let name = p.text().to_string();
        let Some((_, t, opt)) = ps.iter().find(|(n, ..)| *n == name.trim()) else { continue };
        let t = crate::tlua_migrate::inline_type(t)?;
        edits.push((TextRange::empty(p.text_range().end()), format!("{}: {t}", if *opt { "?" } else { "" })));
    }
    let typed_returns = body.children().any(|c| c.kind() == TYPE_ANNOT);
    if !typed_returns && !rets.is_empty() {
        let ts: Option<Vec<String>> = rets.iter().map(|r| crate::tlua_migrate::inline_type(r)).collect();
        edits.push((TextRange::empty(list.text_range().end()), format!(": {}", ts?.join(", "))));
    }
    (!edits.is_empty()).then(|| Fix { title: "Add types".to_string(), edits })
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
