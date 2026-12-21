//! Tables of the `CREATE TABLE` statements in `.sql` files, and the row a
//! plain single-table `SELECT` gives: its fields by name, typed from the
//! table's columns as the database driver hands them to Lua.

use crate::luacats::DocType;

/// The class name a row of a query is known by: the table and, for a list of
/// columns, each field as `name=column` (`column` empty for an expression).
const ROW_CLASS: &str = "sql.row:";
/// The class name of the list of rows a query gives: its elements (`[]`)
/// are the row class of the same name.
const ROWS_CLASS: &str = "sql.rows:";

/// The name prefix of the columns an `ALTER TABLE t ADD` gives `t`: kept
/// apart from the tables, read only for the names a table may have.
pub(crate) const ALTERED: &str = "alter:";

/// A table: its lower-case name and columns.
pub(crate) type Table = (String, Vec<Column>);
/// A row's fields as (name, column), `None` for every column of the table.
pub(crate) type RowFields = Option<Vec<(String, String)>>;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Column {
    pub name: String,
    pub ty: DocType,
}

/// The tables `text` creates, by lower-case name, with their columns.
pub(crate) fn tables(text: &str) -> Vec<Table> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("create table") {
        let start = from + i + "create table".len();
        from = start;
        let rest = lower[start..].trim_start();
        let rest = rest.strip_prefix("if not exists").map_or(rest, str::trim_start);
        let at = lower.len() - rest.len();
        let Some(open) = lower[at..].find('(').map(|o| at + o) else { break };
        let name = lower[at..open]
            .trim()
            .rsplit('.')
            .next()
            .unwrap_or("")
            .trim_matches(|c| matches!(c, '`' | '"' | '\'' | ' '));
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        let Some(items) = top_level_items(&text[open + 1..]) else { continue };
        // `PRIMARY KEY (a, b)`: never NULL.
        let keys: Vec<String> = items
            .iter()
            .filter_map(|it| it.trim().to_ascii_lowercase().strip_prefix("primary key").map(str::to_string))
            .flat_map(|k| {
                k.split([',', '(', ')'])
                    .map(|c| c.trim().trim_matches('`').to_string())
                    .filter(|c| !c.is_empty())
                    .collect::<Vec<_>>()
            })
            .collect();
        let columns: Vec<Column> = items.iter().filter_map(|it| column(it, &keys)).collect();
        if !columns.is_empty() {
            out.push((name.to_string(), columns));
        }
    }
    // `ALTER TABLE t ADD [COLUMN] [IF NOT EXISTS] c TYPE, ADD ...`, and the
    // names `CHANGE` and `RENAME COLUMN` give.
    // The next word from `at`, after any blank: where it ends, and itself.
    let word = |at: usize| {
        let s = lower.len() - lower[at..].trim_start().len();
        let e = lower[s..].find(|c: char| !c.is_ascii_alphabetic()).map_or(lower.len(), |e| s + e);
        (e, &lower[s..e])
    };
    let mut from = 0;
    while let Some(i) = lower[from..].find("alter") {
        let at = from + i;
        from = at + "alter".len();
        if lower[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        // `ALTER [ONLINE | IGNORE] TABLE [IF EXISTS] t`.
        let (mut start, mut w) = word(from);
        while matches!(w, "online" | "ignore") {
            (start, w) = word(start);
        }
        if w != "table" {
            continue;
        }
        if let (e, "if") = word(start)
            && let (e, "exists") = word(e)
        {
            start = e;
        }
        let end = lower[start..].find(';').map_or(lower.len(), |e| start + e);
        let stmt = text[start..end].trim_start();
        let Some(name) = stmt
            .split_whitespace()
            .next()
            .and_then(|w| w.rsplit('.').next())
            .map(|w| w.trim_matches(|c| matches!(c, '`' | '"' | '\'')).to_ascii_lowercase())
        else {
            continue;
        };
        let mut columns = Vec::new();
        let ident = |w: &str| {
            let c = w.trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')' | ','));
            let skip =
                ["index", "key", "primary", "unique", "constraint", "foreign", "fulltext", "spatial", "partition"];
            (!c.is_empty()
                && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                && !skip.contains(&c.to_ascii_lowercase().as_str()))
            .then(|| Column { name: c.to_string(), ty: DocType::Name("any".into()) })
        };
        for (n, part) in split_top(stmt).into_iter().enumerate() {
            let words: Vec<&str> = part.split_whitespace().collect();
            let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
            // The clause's keyword: its first word, after the table's name in
            // the first clause (not a word of a `COMMENT 'we change it'`).
            let k = match (n, lower.get(1).map(String::as_str)) {
                // `ALTER TABLE t [WAIT n | NOWAIT] ADD ...`.
                (0, Some("nowait")) => 2,
                (0, Some("wait")) => 3,
                (0, _) => 1,
                _ => 0,
            };
            let at = |w: &str| (lower.get(k).is_some_and(|x| x == w)).then_some(k);
            let skip = |mut i: usize, opt: &[&str]| {
                if lower.get(i..i + opt.len()).is_some_and(|ws| ws.iter().zip(opt).all(|(a, b)| a == b)) {
                    i += opt.len();
                }
                i
            };
            // `RENAME COLUMN a TO b`: `b`.
            if let Some(r) = at("rename").filter(|&r| {
                lower.get(r + 1).is_some_and(|w| w == "column") && lower.get(r + 3).is_some_and(|w| w == "to")
            }) {
                columns.extend(words.get(r + 4).and_then(|w| ident(w)));
            // `CHANGE [COLUMN] [IF EXISTS] a b TYPE`: `b`.
            } else if let Some(c) = at("change") {
                let i = skip(skip(c + 1, &["column"]), &["if", "exists"]);
                columns.extend(words.get(i + 1).and_then(|w| ident(w)));
            // `ADD [COLUMN] [IF NOT EXISTS] c TYPE` or `ADD (c TYPE, d TYPE)`.
            } else if let Some(a) = at("add") {
                let i = skip(skip(a + 1, &["column"]), &["if", "not", "exists"]);
                let rest = words.get(i..).map(|w| w.join(" ")).unwrap_or_default();
                match rest.strip_prefix('(') {
                    Some(list) => columns.extend(
                        top_level_items(list)
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|it| it.split_whitespace().next().and_then(ident)),
                    ),
                    None => columns.extend(words.get(i).and_then(|w| ident(w))),
                }
            }
        }
        if !columns.is_empty() {
            out.push((format!("{ALTERED}{name}"), columns));
        }
    }
    out
}

/// The comma-separated items up to the closing parenthesis, quotes skipped.
fn top_level_items(body: &str) -> Option<Vec<&str>> {
    let mut items = Vec::new();
    let (mut depth, mut start, mut quote) = (0i32, 0, None::<char>);
    for (i, c) in body.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => {
                items.push(&body[start..i]);
                return Some(items);
            }
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                items.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    None
}

/// A column definition (`` `money` DECIMAL(10,2) NOT NULL ``); keys and
/// constraints give none.
fn column(item: &str, keys: &[String]) -> Option<Column> {
    let item = item.trim();
    let (name, rest) = match item.strip_prefix('`') {
        Some(r) => r.split_once('`')?,
        None => item.split_once(char::is_whitespace)?,
    };
    let first = name.to_ascii_lowercase();
    if item.starts_with(|c: char| c != '`')
        && matches!(
            first.as_str(),
            "primary" | "key" | "unique" | "index" | "constraint" | "foreign" | "fulltext" | "check" | "spatial"
        )
    {
        return None;
    }
    let rest = rest.trim_start().to_ascii_lowercase();
    let base: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let args =
        rest[base.len()..].trim_start().strip_prefix('(').and_then(|a| a.split_once(')')).map_or("", |(a, _)| a.trim());
    let ty = lua_type(&base, args)?;
    let nullable = !rest.contains("not null")
        && !rest.contains("primary key")
        && !rest.contains("auto_increment")
        && !keys.iter().any(|k| k.eq_ignore_ascii_case(name));
    let ty = if nullable && ty != DocType::Name("any".into()) { DocType::Optional(Box::new(ty)) } else { ty };
    Some(Column { name: name.to_string(), ty })
}

/// What the driver gives Lua for a column type: dates as epoch milliseconds,
/// `TINYINT(1)` / `BIT(1)` as booleans, `DECIMAL` as a string. `JSON` is a
/// string on MariaDB (an alias of `LONGTEXT`) but decoded on MySQL: `any`.
fn lua_type(base: &str, args: &str) -> Option<DocType> {
    let name = match base {
        "" => return None,
        "tinyint" | "bit" if args == "1" => "boolean",
        "bool" | "boolean" => "boolean",
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "float" | "double" | "real" | "year" => {
            "number"
        }
        "datetime" | "timestamp" | "date" => "number",
        "decimal" | "numeric" | "dec" | "fixed" => "string",
        "char" | "varchar" | "text" | "tinytext" | "mediumtext" | "longtext" | "enum" | "set" | "uuid" => "string",
        _ => "any",
    };
    Some(DocType::Name(name.into()))
}

/// The row class of a plain `SELECT` from one table: `SELECT *` or a list of
/// columns and `expr AS name`; joins, subqueries and unions give none.
pub(crate) fn select_row(sql: &str) -> Option<String> {
    let q: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = q.to_ascii_lowercase();
    let rest = lower.strip_prefix("select ")?;
    if lower.contains(" join ")
        || lower.contains(" union ")
        || lower[7..].contains("select ")
        || rest.starts_with("distinct ")
    {
        return None;
    }
    let from = rest.find(" from ")?;
    let list = &q[7..7 + from];
    let after = &lower[7 + from + " from ".len()..];
    let table_word = after.split([' ', ';']).next()?;
    if table_word.contains(',') || table_word.contains('(') {
        return None;
    }
    let table = table_word.rsplit('.').next()?.trim_matches('`');
    // `FROM users u`: the alias may qualify columns.
    let alias = after[table_word.len()..]
        .split_whitespace()
        .next()
        .filter(|w| !matches!(*w, "where" | "order" | "limit" | "group" | "having" | "for" | "lock" | "as"));
    if table.is_empty() || after[table_word.len()..].trim_start().starts_with(',') {
        return None;
    }
    if list.trim() == "*" {
        return Some(format!("{ROW_CLASS}{table}"));
    }
    let mut fields = Vec::new();
    for item in split_top(list) {
        let item = item.trim();
        let low = item.to_ascii_lowercase();
        let (expr, name) = match low.rfind(" as ") {
            Some(i) => (&item[..i], item[i + 4..].trim().trim_matches(|c| matches!(c, '`' | '"' | '\''))),
            None => (item, ""),
        };
        let expr = expr.trim();
        let plain = expr.rsplit('.').next().map(|c| c.trim_matches('`')).filter(|c| {
            !c.is_empty()
                && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                && expr.split('.').count() <= 2
                && expr.split('.').nth(1).is_none_or(|_| {
                    let q = expr.split('.').next().unwrap_or("").trim_matches('`').to_ascii_lowercase();
                    q == table || alias.is_some_and(|a| a == q)
                })
        });
        match (name, plain) {
            ("", Some(c)) => fields.push(format!("{c}={c}")),
            ("", None) => return None,
            (n, c) if n.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') => {
                fields.push(format!("{n}={}", c.unwrap_or("")))
            }
            _ => return None,
        }
    }
    Some(format!("{ROW_CLASS}{table}:{}", fields.join(",")))
}

/// The table a plain one-table statement uses and the columns it names:
/// `INSERT INTO t (a, b)` (and `ON DUPLICATE KEY UPDATE a = ...`), `UPDATE t
/// SET a = ? WHERE b = ?`, `DELETE FROM t WHERE a = ?`, `SELECT a FROM t
/// WHERE b = ?`. Joins, unions and subqueries give none.
pub(crate) fn column_uses(sql: &str) -> Option<(String, Vec<String>)> {
    let q: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = q.to_ascii_lowercase();
    if lower.contains(" join ")
        || lower.contains(" union ")
        || lower.matches("select ").count() > usize::from(lower.starts_with("select "))
    {
        return None;
    }
    let ident = |w: &str| {
        let w = w.trim_matches('`');
        (!w.is_empty()
            && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !w.starts_with(|c: char| c.is_ascii_digit()))
        .then(|| w.to_string())
    };
    let table_at = |rest: &str| -> Option<(String, usize)> {
        let word = rest.split([' ', '(', ';']).next()?;
        Some((ident(word.rsplit('.').next()?)?.to_ascii_lowercase(), word.len()))
    };
    let mut cols = Vec::new();
    let table;
    if let Some(rest) = lower
        .strip_prefix("insert into ")
        .or_else(|| lower.strip_prefix("insert ignore into "))
        .or_else(|| lower.strip_prefix("replace into "))
    {
        let (t, len) = table_at(rest)?;
        table = t;
        let at = q.len() - rest.len() + len;
        let after = q[at..].trim_start();
        if let Some(list) = after.strip_prefix('(') {
            for c in list.split(')').next()?.split(',') {
                cols.push(ident(c.trim())?);
            }
        }
        if let Some(i) = lower.find(" on duplicate key update ") {
            cols.extend(condition_columns(&q[i + " on duplicate key update ".len()..]));
        }
    } else if let Some(rest) = lower.strip_prefix("update ") {
        let (t, _) = table_at(rest)?;
        table = t;
        let set = lower.find(" set ")?;
        cols.extend(condition_columns(&q[set + 5..]));
    } else if let Some(rest) = lower.strip_prefix("delete from ") {
        let (t, _) = table_at(rest)?;
        table = t;
        if let Some(w) = lower.find(" where ") {
            cols.extend(condition_columns(&q[w + 7..]));
        }
    } else if lower.starts_with("select ") {
        let (t, fields) = parse_row_class(&select_row(&q)?)?;
        table = t;
        cols.extend(fields.into_iter().flatten().map(|(_, c)| c).filter(|c| !c.is_empty()));
        if let Some(w) = lower.find(" where ") {
            cols.extend(condition_columns(&q[w + 7..]));
        }
    } else {
        return None;
    }
    Some((table, cols))
}

/// The columns a `SET` list or a `WHERE` condition compares or assigns:
/// each name right before `=`, `<`, `>`, `!=`, `IN`, `LIKE`, `IS`,
/// `BETWEEN` (`t.name` as `name`), up to `ORDER BY` / `LIMIT` / `GROUP BY`.
fn condition_columns(cond: &str) -> Vec<String> {
    const KEYWORDS: [&str; 12] =
        ["and", "or", "not", "null", "values", "where", "set", "true", "false", "interval", "is", "in"];
    let lower = cond.to_ascii_lowercase();
    let end = ["order by", "limit ", "group by", "for update"]
        .iter()
        .filter_map(|k| lower.find(k))
        .min()
        .unwrap_or(cond.len());
    let cond = &cond[..end];
    let b = cond.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == b'\'' || c == b'"' {
            quote = Some(c);
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c == b'`' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'`' | b'.')) {
                i += 1;
            }
            let word = &cond[start..i];
            let rest = cond[i..].trim_start().to_ascii_lowercase();
            let compared = ["=", "<", ">", "!="].iter().any(|o| rest.starts_with(o))
                || ["in ", "in(", "like ", "is ", "between ", "not "].iter().any(|o| rest.starts_with(o));
            let name = word.rsplit('.').next().unwrap_or("").trim_matches('`');
            if compared
                && !rest.starts_with('(')
                && !name.is_empty()
                && !KEYWORDS.contains(&name.to_ascii_lowercase().as_str())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                out.push(name.to_string());
            }
            continue;
        }
        i += 1;
    }
    out
}

fn split_top(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in list.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&list[start..]);
    out
}

/// The table and column a plain `SELECT col FROM t` gives first (what
/// a driver's scalar call returns); none for `SELECT *` or an expression.
pub(crate) fn select_column(sql: &str) -> Option<(String, String)> {
    let (table, fields) = parse_row_class(&select_row(sql)?)?;
    let (_, column) = fields?.into_iter().next()?;
    (!column.is_empty()).then_some((table, column))
}

/// The row class holding one column of a table, as its field of the same name.
pub(crate) fn column_row(table: &str, column: &str) -> String {
    format!("{ROW_CLASS}{table}:{column}={column}")
}

/// The list class of a row class.
pub(crate) fn rows_class(row: &str) -> Option<String> {
    row.strip_prefix(ROW_CLASS).map(|r| format!("{ROWS_CLASS}{r}"))
}

/// The row class of a list class.
pub(crate) fn rows_element(name: &str) -> Option<String> {
    name.strip_prefix(ROWS_CLASS).map(|r| format!("{ROW_CLASS}{r}"))
}

/// A row class name: the lower-case table and its fields as (name, column),
/// `None` for every column of the table.
pub(crate) fn parse_row_class(name: &str) -> Option<(String, RowFields)> {
    let rest = name.strip_prefix(ROW_CLASS)?;
    Some(match rest.split_once(':') {
        Some((t, fields)) => (
            t.to_ascii_lowercase(),
            Some(
                fields
                    .split(',')
                    .filter_map(|f| f.split_once('='))
                    .map(|(n, c)| (n.to_string(), c.to_string()))
                    .collect(),
            ),
        ),
        None => (rest.to_ascii_lowercase(), None),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_table_columns() {
        let sql = "CREATE TABLE IF NOT EXISTS `users` (\n  `identifier` VARCHAR(60) NOT NULL,\n  `money` DECIMAL(10,2) DEFAULT 0,\n  `admin` TINYINT(1) NOT NULL DEFAULT 0,\n  `level` INT(11) NOT NULL,\n  `last_seen` DATETIME NULL,\n  `skin` LONGTEXT,\n  `note` VARCHAR(10) COMMENT 'a, b',\n  `data` JSON,\n  `owner` VARCHAR(60),\n  PRIMARY KEY (`identifier`, `owner`),\n  KEY `idx` (`level`)\n) ENGINE=InnoDB;\ncreate table bans (id int auto_increment, reason text not null, primary key (id));";
        let t = tables(sql);
        let view: Vec<(String, Vec<(String, String)>)> = t
            .iter()
            .map(|(n, cs)| (n.clone(), cs.iter().map(|c| (c.name.clone(), crate::luacats::view(&c.ty))).collect()))
            .collect();
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            view,
            [
                (
                    "users".to_string(),
                    vec![
                        s("identifier", "string"),
                        s("money", "string?"),
                        s("admin", "boolean"),
                        s("level", "number"),
                        s("last_seen", "number?"),
                        s("skin", "string?"),
                        s("note", "string?"),
                        s("data", "any"),
                        s("owner", "string")
                    ]
                ),
                ("bans".to_string(), vec![s("id", "number"), s("reason", "string")]),
            ]
        );
    }

    #[test]
    fn select_rows() {
        assert_eq!(select_row("SELECT * FROM users WHERE identifier = ?").as_deref(), Some("sql.row:users"));
        assert_eq!(
            select_row("SELECT firstname, `lastname`, u.job AS work, COUNT(*) AS n FROM `users` u WHERE x = ?")
                .as_deref(),
            Some("sql.row:users:firstname=firstname,lastname=lastname,work=job,n=")
        );
        assert_eq!(select_row("SELECT a FROM t JOIN u ON t.id = u.id"), None);
        assert_eq!(select_row("SELECT a FROM t, u"), None);
        assert_eq!(select_row("SELECT a + 1 FROM t"), None);
        assert_eq!(select_column("SELECT `Price`, name FROM Shop WHERE x = ?"), Some(("shop".into(), "Price".into())));
        assert_eq!(select_column("SELECT * FROM shop"), None);
        assert_eq!(select_column("SELECT COUNT(*) AS n FROM shop"), None);
        assert_eq!(select_row("SELECT (SELECT 1 FROM u) AS x FROM t"), None);
        assert_eq!(rows_element(&rows_class("sql.row:t:a=a").unwrap()).as_deref(), Some("sql.row:t:a=a"));
        assert_eq!(
            parse_row_class("sql.row:Users:a=b,c="),
            Some(("users".into(), Some(vec![("a".into(), "b".into()), ("c".into(), String::new())])))
        );
    }
}

#[cfg(test)]
mod column_tests {
    use super::column_uses;

    #[test]
    fn statements_name_their_columns() {
        assert_eq!(
            column_uses("INSERT INTO shops (name, prise) VALUES (?, ?)"),
            Some(("shops".into(), vec!["name".into(), "prise".into()]))
        );
        assert_eq!(
            column_uses("UPDATE `shops` SET prise = ?, stock = stock - 1 WHERE id = ? AND owner IN (?)"),
            Some(("shops".into(), vec!["prise".into(), "stock".into(), "id".into(), "owner".into()]))
        );
        assert_eq!(
            column_uses("SELECT id FROM shops WHERE nmae = ? ORDER BY id"),
            Some(("shops".into(), vec!["id".into(), "nmae".into()]))
        );
        assert_eq!(
            column_uses("DELETE FROM shops WHERE id = ? AND name LIKE 'a=b'"),
            Some(("shops".into(), vec!["id".into(), "name".into()]))
        );
        assert_eq!(
            column_uses("INSERT INTO t (a) VALUES (?) ON DUPLICATE KEY UPDATE a = VALUES(a)"),
            Some(("t".into(), vec!["a".into(), "a".into()]))
        );
        assert_eq!(column_uses("SELECT a FROM t JOIN u ON u.id = t.id"), None);
        let t = super::tables(
            "CREATE TABLE users (id INT);\nALTER TABLE `users` ADD COLUMN `skin` LONGTEXT NULL, ADD IF NOT EXISTS sex VARCHAR(1), ADD INDEX (id);",
        );
        assert_eq!(
            t.iter()
                .map(|(n, cs)| format!("{n}:{}", cs.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(",")))
                .collect::<Vec<_>>(),
            ["users:id", "alter:users:skin,sex"]
        );
        assert_eq!(column_uses("SELECT a FROM t WHERE id IN (SELECT id FROM u)"), None);
        // The names a column takes by `RENAME COLUMN`, `CHANGE` and a list in `ADD (...)`.
        let t = super::tables(
            "ALTER TABLE users RENAME COLUMN firstname TO first_name;\nALTER TABLE users CHANGE COLUMN IF EXISTS position positions LONGTEXT;\nALTER TABLE users ADD (jobs LONGTEXT, `skin` LONGTEXT, PRIMARY KEY (id));\nAlter Table IF EXISTS shops ADD COLUMN levels INT COMMENT 'we change this', MODIFY rank INT COMMENT 'add later';\nALTER ONLINE TABLE cars ADD models INT;\nALTER IGNORE TABLE cars ADD plates INT;\nALTER\nTABLE  IF  EXISTS cars ADD grades INT;\nALTER ONLINE IGNORE TABLE cars ADD flags INT;\nALTER TABLE cars WAIT 5 ADD waited INT;\nALTER TABLE cars NOWAIT ADD now INT;\nSELECT altered FROM t;",
        );
        assert_eq!(
            t.iter()
                .map(|(n, cs)| format!("{n}:{}", cs.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(",")))
                .collect::<Vec<_>>(),
            [
                "alter:users:first_name",
                "alter:users:positions",
                "alter:users:jobs,skin",
                "alter:shops:levels",
                "alter:cars:models",
                "alter:cars:plates",
                "alter:cars:grades",
                "alter:cars:flags",
                "alter:cars:waited",
                "alter:cars:now"
            ]
        );
    }
}
