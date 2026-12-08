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

    /// `MySQL.single.await('SELECT ...')`: the row of a whole literal query.
    fn row_class(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<String> {
        if !matches!(callee, "MySQL.single.await" | "MySQL.Sync.fetchSingle") {
            return None;
        }
        let (t, part) = crate::lint::Linter::args(call).first().and_then(lint::query_literal)?;
        if part {
            return None;
        }
        crate::sql_schema::select_row(crate::util::unquote(&text[t.text_range()])?)
    }

    /// `MySQL.single.await(q)`: a row or nil (no row matched), a row always
    /// when `q` selects only aggregates (`SELECT COUNT(*) FROM t`).
    fn call_returns(&self, callee: &str, call: &SyntaxNode, text: &str) -> Option<Vec<crate::luacats::DocType>> {
        use crate::luacats::DocType;
        if !matches!(callee, "MySQL.single.await" | "MySQL.Sync.fetchSingle") {
            return None;
        }
        let row = DocType::Generic("table".into(), vec![DocType::Name("string".into()), DocType::Name("any".into())]);
        let always = crate::lint::Linter::args(call).first().and_then(lint::query_literal).and_then(|(t, part)| crate::util::unquote(&text[t.text_range()]).map(|q| lint::aggregates_only(q, part))).unwrap_or(false);
        Some(vec![if always { row } else { DocType::Optional(Box::new(row)) }])
    }
}
