//! oxmysql's query calls, and mysql-async's that oxmysql also provides.

use crate::lint::Linter;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

/// The query argument of an oxmysql / mysql-async call: `MySQL.query(q)`,
/// `MySQL.single.await(q)`, `MySQL.Async.fetchAll(q)`, `exports.oxmysql:execute(q)`.
pub(super) fn sql_query_arg(l: &Linter, call: &SyntaxNode) -> Option<SyntaxNode> {
    let callee = call.first_child()?;
    let ok = match call.kind() {
        CALL_EXPR => {
            let path = l.callee(call)?;
            let mut parts = path.split('.');
            parts.next() == Some("MySQL") && {
                let rest: Vec<&str> = parts.collect();
                let rest: &[&str] = match rest.as_slice() {
                    ["Async" | "Sync", f] => &[*f][..],
                    [f, "await"] => &[*f][..],
                    [f] => &[*f][..],
                    _ => &[],
                };
                matches!(
                    rest,
                    ["query"
                        | "single"
                        | "scalar"
                        | "insert"
                        | "update"
                        | "prepare"
                        | "rawExecute"
                        | "execute"
                        | "fetchAll"
                        | "fetchScalar"
                        | "fetchSingle"]
                )
            }
        }
        METHOD_CALL_EXPR => {
            let object = l.src(callee.text_range()).replace(char::is_whitespace, "");
            let root = callee.descendants().find(|d| d.kind() == NAME_EXPR);
            root.is_some_and(|r| l.src(r.text_range()) == "exports" && l.is_global_name(&r))
                && matches!(object.as_str(), "exports.oxmysql" | "exports['oxmysql']" | "exports[\"oxmysql\"]")
        }
        _ => false,
    };
    if !ok {
        return None;
    }
    Linter::args(call).into_iter().next()
}

/// `MySQL.prepare` and `MySQL.rawExecute` (and the export methods of the same
/// names) run a prepared statement.
pub(super) fn prepared(l: &Linter, call: &SyntaxNode) -> bool {
    let name = match call.kind() {
        CALL_EXPR => l.callee(call).and_then(|p| p.split('.').nth(1).map(str::to_string)),
        _ => crate::api::method_name(call).map(|m| m.text().to_string()),
    };
    matches!(name.as_deref(), Some("prepare" | "rawExecute"))
}

/// The string literal a query is: itself, the format of `('...'):format(...)`,
/// or the start of `'...' .. x` (with `true` for a start only).
pub(super) fn query_literal(q: &SyntaxNode) -> Option<(cfx_lua_syntax::SyntaxToken, bool)> {
    let mut part = false;
    let lit = match q.kind() {
        LITERAL_EXPR => q.clone(),
        BINARY_EXPR if q.children_with_tokens().any(|e| e.as_token().is_some_and(|t| t.text() == "..")) => {
            part = true;
            q.first_child().filter(|o| o.kind() == LITERAL_EXPR)?
        }
        METHOD_CALL_EXPR if crate::api::method_name(q).is_some_and(|m| m.text() == "format") => {
            let mut o = q.first_child()?;
            while o.kind() == PAREN_EXPR {
                o = o.first_child()?;
            }
            o.kind().eq(&LITERAL_EXPR).then_some(o)?
        }
        _ => return None,
    };
    lit.first_token().filter(|t| matches!(t.kind(), STRING | LONG_STRING)).map(|t| (t, part))
}

/// The query a literal of `query_literal` holds, its comments blanked.
pub(super) fn literal_text<'a>(t: &cfx_lua_syntax::SyntaxToken, text: &'a str) -> Option<std::borrow::Cow<'a, str>> {
    let s = &text[t.text_range()];
    if t.kind() == LONG_STRING {
        return Some(without_comments(crate::util::long_body(s)?));
    }
    // The string's value (`\n`, `\'` decoded): the SQL the server gets.
    let body = crate::util::unquote(s)?;
    if !body.contains('\\') {
        return Some(without_comments(body));
    }
    Some(std::borrow::Cow::Owned(without_comments(&crate::util::lua_string(s)).into_owned()))
}

/// `sql` with each comment (`-- `, `#`, `/* */`) turned into a space; quoted
/// text is kept.
fn without_comments(sql: &str) -> std::borrow::Cow<'_, str> {
    if !sql.contains("--") && !sql.contains('#') && !sql.contains("/*") {
        return std::borrow::Cow::Borrowed(sql);
    }
    let b = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let (mut i, mut from) = (0, 0);
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'#' | b'-'
                if b[i] == b'#'
                    || (b.get(i + 1) == Some(&b'-') && b.get(i + 2).is_none_or(|c| c.is_ascii_whitespace())) =>
            {
                out.push_str(&sql[from..i]);
                i = sql[i..].find('\n').map_or(b.len(), |n| i + n);
                out.push(' ');
                from = i;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&sql[from..i]);
                i = sql[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                out.push(' ');
                from = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&sql[from.min(sql.len())..]);
    std::borrow::Cow::Owned(out)
}

/// A `SELECT` of aggregates only, without `GROUP BY` (or without `FROM`):
/// it gives one row even when nothing matches.
/// `part`: `sql` is only the start of the query, so its `FROM` must be there.
pub(super) fn aggregates_only(sql: &str, part: bool) -> bool {
    let q: String = sql.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(rest) = q.strip_prefix("select ") else { return false };
    if q.contains("group by") || q.contains(" having ") || q.contains(" limit 0") {
        return false;
    }
    // The select list: up to the `FROM` outside parentheses (not one of a
    // subquery); none gives one row.
    let mut items = Vec::new();
    let (mut depth, mut start, mut from) = (0i32, 0, false);
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                items.push(&rest[start..i]);
                start = i + 1;
            }
            ' ' if depth == 0 && rest[i..].starts_with(" from ") => {
                from = true;
                items.push(&rest[start..i]);
                break;
            }
            _ => {}
        }
    }
    if !from {
        return !part;
    }
    items.iter().all(|item| {
        let item = item.trim();
        ["count(", "sum(", "max(", "min(", "avg(", "group_concat("].iter().any(|f| item.starts_with(f))
            || (["coalesce(", "ifnull("].iter().any(|f| item.starts_with(f))
                && ["count(", "sum(", "max(", "min(", "avg("].iter().any(|f| item.contains(f)))
    })
}
