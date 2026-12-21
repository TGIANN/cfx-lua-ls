//! The `oxmysql` plugin: oxmysql's MySQL wrapper.

mod lint;

use crate::lint::Linter;
use crate::plugin::Plugin;
use cfx_lua_syntax::SyntaxNode;

pub(crate) struct Oxmysql;

impl Plugin for Oxmysql {
    fn name(&self) -> &'static str {
        "oxmysql"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }

    fn sql_query(&self, l: &Linter<'_>, call: &SyntaxNode) -> Option<SyntaxNode> {
        lint::sql_query_arg(l, call)
    }

    fn sql_prepared(&self, l: &Linter<'_>, call: &SyntaxNode) -> bool {
        lint::prepared(l, call)
    }

    /// `MySQL.update.await('UPDATE ...')`, any `MySQL.*` call: its whole
    /// literal query.
    fn sql_statement(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<(String, crate::TextRange)> {
        if !callee.starts_with("MySQL.") {
            return None;
        }
        let (t, part) = crate::lint::Linter::args(call).first().and_then(lint::query_literal)?;
        if part {
            return None;
        }
        Some((lint::literal_text(&t, text)?.into_owned(), t.text_range()))
    }

    /// `MySQL.single.await('SELECT ...')`: the row of a whole literal query.
    fn row_class(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<String> {
        let list = match callee {
            "MySQL.single.await" | "MySQL.Sync.fetchSingle" => false,
            "MySQL.query.await" | "MySQL.Sync.fetchAll" => true,
            _ => return None,
        };
        let (t, part) = crate::lint::Linter::args(call).first().and_then(lint::query_literal)?;
        if part {
            return None;
        }
        let row = crate::sql_schema::select_row(&lint::literal_text(&t, text)?)?;
        if list { crate::sql_schema::rows_class(&row) } else { Some(row) }
    }

    /// `MySQL.scalar.await('SELECT price FROM t ...')`: the column, nil when no
    /// row matched; `COUNT(...)` of a query of aggregates only: a number.
    fn scalar(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<crate::plugin::Scalar> {
        use crate::plugin::Scalar;
        if !matches!(callee, "MySQL.scalar.await" | "MySQL.Sync.fetchScalar") {
            return None;
        }
        let (t, part) = crate::lint::Linter::args(call).first().and_then(lint::query_literal)?;
        let q = lint::literal_text(&t, text)?;
        // A column the query does not name plainly: any value.
        let any = Scalar::Type(crate::luacats::DocType::Name("any".into()));
        // `SELECT 1 FROM ...`: an existence check, nil when no row matched.
        if q.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("select"))
            && q.split_whitespace().nth(1).is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(Scalar::Type(crate::luacats::DocType::Optional(Box::new(crate::luacats::DocType::Name(
                "integer".into(),
            )))));
        }
        if lint::aggregates_only(&q, part) {
            let first = q.split_whitespace().nth(1)?.to_ascii_lowercase();
            return Some(if first.starts_with("count(") {
                Scalar::Type(crate::luacats::DocType::Name("number".into()))
            } else {
                any
            });
        }
        if part {
            return Some(any);
        }
        Some(crate::sql_schema::select_column(&q).map_or(any, |(t, c)| Scalar::Column(t, c)))
    }

    /// `MySQL.query.await('SELECT ...')`: no row matched gives an empty list,
    /// unless the query selects aggregates only. Not for other statements
    /// (an `UPDATE` gives `{ affectedRows }`) or a query of no literal.
    fn rows_may_be_empty(&self, callee: &str, call: &SyntaxNode, text: &str) -> bool {
        if !matches!(callee, "MySQL.query.await" | "MySQL.Sync.fetchAll") {
            return false;
        }
        let Some((t, part)) = crate::lint::Linter::args(call).first().and_then(lint::query_literal) else {
            return false;
        };
        let Some(q) = lint::literal_text(&t, text) else { return false };
        q.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("select"))
            && !lint::aggregates_only(&q, part)
    }

    /// `MySQL.single.await(q)`: a row or nil (no row matched), a row always
    /// when `q` selects only aggregates (`SELECT COUNT(*) FROM t`);
    /// `MySQL.query.await('SELECT ...')`: a list of rows.
    fn call_returns(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<Vec<crate::luacats::DocType>> {
        use crate::luacats::DocType;
        // The id of the inserted row, the number of rows changed.
        if matches!(callee, "MySQL.insert.await" | "MySQL.Sync.insert" | "MySQL.update.await" | "MySQL.Sync.execute") {
            return Some(vec![DocType::Name("number".into())]);
        }
        // Whether the transaction was committed.
        if matches!(callee, "MySQL.transaction.await" | "MySQL.Sync.transaction") {
            return Some(vec![DocType::Name("boolean".into())]);
        }
        let row = DocType::Generic("table".into(), vec![DocType::Name("string".into()), DocType::Name("any".into())]);
        let any = || DocType::Name("any".into());
        let query = crate::lint::Linter::args(call)
            .first()
            .and_then(lint::query_literal)
            .and_then(|(t, _)| lint::literal_text(&t, text).map(|q| q.into_owned()));
        // A list of rows, for a literal `SELECT`; a query that starts with a
        // value gives rows or a result header, a table either way.
        if matches!(callee, "MySQL.query.await" | "MySQL.Sync.fetchAll") {
            return match query {
                Some(q) => q
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| w.eq_ignore_ascii_case("select"))
                    .then(|| vec![DocType::Generic("table".into(), vec![DocType::Name("integer".into()), row])]),
                None => Some(vec![DocType::Generic("table".into(), vec![any(), any()])]),
            };
        }
        // The first column of a query that starts with a value: any value.
        if matches!(callee, "MySQL.scalar.await" | "MySQL.Sync.fetchScalar") {
            return query.is_none().then(|| vec![any()]);
        }
        if !matches!(callee, "MySQL.single.await" | "MySQL.Sync.fetchSingle") {
            return None;
        }
        let always = crate::lint::Linter::args(call)
            .first()
            .and_then(lint::query_literal)
            .and_then(|(t, part)| lint::literal_text(&t, text).map(|q| lint::aggregates_only(&q, part)))
            .unwrap_or(false);
        Some(vec![if always { row } else { DocType::Optional(Box::new(row)) }])
    }
}
