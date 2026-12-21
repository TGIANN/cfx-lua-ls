//! Resource-wide checks: misspelt fields, `require`s that differ, call
//! arity, export arity, state bag keys, SQL columns, `nodiscard`, circular
//! classes, undefined doc names and unknown events.

use super::*;

impl Workspace {
    /// The file that alone may use `class.field` (or a parent's), when the
    /// field is package-visible there and `here` is another file; None if
    /// `here` declares the class or the field is not package-visible.
    pub(super) fn package_field(
        &self,
        q: &Q,
        res: Option<usize>,
        here: &str,
        class: &str,
        field: &str,
        config: &crate::lint::LintConfig,
    ) -> Option<String> {
        let named = |n: &str| {
            config.package_names.iter().any(|g| {
                if config.lua_name_patterns { crate::luapat::find(n, g) } else { crate::manifest::glob_exact(g, n) }
            })
        };
        let mut todo = vec![class.to_string()];
        let mut seen = HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let files = q.class_files(&c, res);
            if files.contains(&here) {
                return None;
            }
            for file in files {
                let Some(api) = q.api(file) else { continue };
                for def in api.classes.iter().filter(|d| d.name == c) {
                    if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                        return (f.visibility == Some(crate::luacats::Visibility::Package) || named(field))
                            .then(|| file.to_string());
                    }
                    todo.extend(def.parents.iter().cloned());
                }
                for (owner, _) in api.class_binds.iter().filter(|(_, b)| *b == c) {
                    if let Some(d) = api.defs_of(owner).iter().find(|d| d.path.len() == 1 && d.path[0] == field) {
                        let tagged = d.doc.lines().any(|l| l.trim_start().starts_with("@package"));
                        return (tagged || named(field)).then(|| file.to_string());
                    }
                }
            }
        }
        None
    }

    /// undefined-field on a table no doc types: a field read (`Config.Itmes`)
    /// that none of the table's constructors and assignments gives, that no
    /// file of the resource (or of one it names) writes under that name, and
    /// that is a typo of exactly one of the table's fields (`Items`), with it.
    /// Nothing when a file the table may come from cannot be read (`unknown`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn misspelt_fields(
        &self,
        q: &Q,
        cx: &Cx,
        k: &str,
        parse: &crate::Parse,
        text: &str,
        names: &crate::Names,
        unknown: bool,
        strict: bool,
    ) -> Vec<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        if unknown || cx.res.is_none() || !text.contains('.') {
            return out;
        }
        let lib = crate::library::library();
        // By chain: the table's field names and what it resolves to.
        type Shape = Option<(Vec<String>, Vec<Anchor>)>;
        let mut tables: HashMap<String, Shape> = HashMap::default();
        // The same table seen from another file (a global from another side).
        let same = |a: &Anchor, b: &Anchor| {
            a.path == b.path
                && match (&a.base, &b.base) {
                    (Base::Global { res: r1, name: n1, .. }, Base::Global { res: r2, name: n2, .. }) => {
                        r1 == r2 && n1 == n2
                    }
                    (x, y) => x == y,
                }
        };
        let mut written: Option<HashSet<&str>> = None;
        // With `cfx.strict` the file's own pass reports the direct fields of a
        // local table it knows every key of (`closed_table_field`).
        let types = std::cell::OnceCell::new();
        let closed =
            |d: usize| strict && types.get_or_init(|| crate::types::FileTypes::new(parse, names, text)).closes(d);
        for n in parse.syntax().descendants().filter(|n| n.kind() == INDEX_EXPR) {
            let Some(f) = crate::lint::field_name(&n) else { continue };
            // A write (`t.x = 1`, `t.x += 1`) gives the field.
            if n.parent().is_some_and(|p| matches!(p.kind(), VAR_LIST | COMPOUND_ASSIGN_STAT)) {
                continue;
            }
            let Some((mut root, fields)) = crate::assist::chain(text, names, &n) else { continue };
            let Some((last, parent)) = fields.split_last() else { continue };
            match &root {
                // A library table (`string.x`): the workspace adds to it, it does not make it.
                Ref::Global(g) if g == "exports" || g == "_G" || lib.get(g).iter().next().is_some() => continue,
                Ref::Global(_) => {}
                // A local inside a function: its first value (`local r =
                // exports.x:get()` in a thread), when nothing writes it again.
                Ref::Local(d) if parent.is_empty() && closed(*d as usize) => continue,
                Ref::Local(d) => {
                    if let Some(first) = q
                        .api(k)
                        .and_then(|a| a.inner.binary_search_by_key(d, |(x, _)| *x).ok().map(|i| a.inner[i].1.clone()))
                    {
                        let d = *d as usize;
                        if names.refs.iter().any(|r| {
                            r.target == crate::names::Target::Decl(d) && r.access != crate::names::Access::Read
                        }) {
                            continue;
                        }
                        root = first;
                    }
                }
                _ => continue,
            }
            let members = tables.entry(format!("{root:?}{parent:?}")).or_insert_with(|| {
                q.budget.set(BUDGET);
                let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
                let mut vals = Vec::new();
                q.resolve(&r, cx, &mut vals);
                // Only tables: not a function's value, not a doc type; and
                // every value the chain may hold known (`x = f()` is not).
                if vals.is_empty()
                    || vals.iter().any(|v| !matches!(v, Val::Anchor(_)))
                    || !q.tables_complete(&r, cx, &mut HashSet::default())
                {
                    return None;
                }
                let mut ms = Vec::new();
                let mut seen = HashSet::default();
                for v in &vals {
                    if let Val::Anchor(a) = v {
                        q.members(a, &mut ms, &mut seen);
                    }
                }
                // Cut short: the list may miss fields. `[]`: a computed write.
                if ms.is_empty()
                    || ms.len() >= MAX_MEMBERS
                    || q.budget.get() == 0
                    || vals.iter().any(|v| matches!(v, Val::Anchor(a) if q.computed_write(a, &mut HashSet::default())))
                {
                    return None;
                }
                let anchors: Vec<Anchor> =
                    vals.into_iter().filter_map(|v| if let Val::Anchor(a) = v { Some(a) } else { None }).collect();
                Some((ms.into_iter().map(|m| m.name).collect::<Vec<_>>(), anchors))
            });
            let Some((members, anchors)) = members.as_ref() else { continue };
            if members.iter().any(|m| m == last) {
                continue;
            }
            let written = written.get_or_insert_with(|| {
                let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
                self.files
                    .iter()
                    .filter(|(f, e)| {
                        e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r)) || f.as_str() == k
                    })
                    .filter_map(|(f, _)| q.api(f))
                    .chain(q.api(k))
                    .flat_map(|a| {
                        a.defs
                            .iter()
                            .filter_map(|d| d.path.last().map(String::as_str))
                            .chain(a.name_strings.iter().map(String::as_str))
                    })
                    .collect()
            });
            if written.contains(last.as_str()) {
                continue;
            }
            let Some(near) = near_field(last, members) else { continue };
            // Handed to a function that may add to it (only now: rare).
            let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
            let given = self
                .files
                .iter()
                .filter(|(f, e)| {
                    e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r)) || f.as_str() == k
                })
                .any(|(f, _)| {
                    let fcx = q.cx_of(f, cx.side);
                    q.api(f).is_some_and(|a| {
                        // And a computed write through a local (`local d = Config; d[k] = v`).
                        let computed = a
                            .defs
                            .iter()
                            .filter(|d| matches!(d.owner, Owner::Local(_)) && d.path.last().is_some_and(|n| n == "[]"))
                            .filter_map(|d| {
                                let start = a.defs.iter().find(|s| s.owner == d.owner && s.path.is_empty())?;
                                Some(
                                    d.path[..d.path.len() - 1]
                                        .iter()
                                        .fold(start.value.clone(), |r, f| Ref::Field(Box::new(r), f.clone())),
                                )
                            });
                        a.passed.iter().cloned().chain(computed).any(|p| {
                            q.budget.set(BUDGET);
                            let mut vs = Vec::new();
                            q.resolve(&p, &fcx, &mut vs);
                            vs.iter().any(|v| matches!(v, Val::Anchor(a) if anchors.iter().any(|b| same(a, b))))
                        })
                    })
                });
            if !given {
                out.push((f.text_range(), near));
            }
        }
        out
    }

    /// different-requires: `require 'x'` naming a file that this file or
    /// another file of the resource requires under another name (`a.b` and
    /// `a/b`, `@res.a` from inside `res`).
    pub(super) fn different_requires(
        &self,
        q: &Q,
        cx: &Cx,
        k: &str,
        parse: &crate::Parse,
        text: &str,
        names: &crate::Names,
    ) -> Vec<crate::TextRange> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let mut mine: Vec<(crate::TextRange, String)> = Vec::new();
        for call in parse.syntax().descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) =
                call.first_child().filter(|c| c.kind() == NAME_EXPR && &text[c.text_range()] == "require")
            else {
                continue;
            };
            if callee.first_token().is_some_and(|t| {
                names.refs.iter().any(|r| r.range == t.text_range() && r.target != crate::names::Target::Global)
            }) {
                continue;
            }
            // `require('x')` holds a literal expression, `require 'x'` the string itself.
            let Some(args) = call.children().find(|c| c.kind() == ARG_LIST) else { continue };
            let tok = args.children_with_tokens().find_map(|e| match e {
                rowan::NodeOrToken::Node(n) => n.first_token().filter(|_| n.kind() == LITERAL_EXPR),
                rowan::NodeOrToken::Token(t) => (t.kind() == STRING).then_some(t),
            });
            let Some(tok) = tok else { continue };
            let Some(lit) = crate::util::unquote(tok.text()).map(str::to_string) else { continue };
            mine.push((tok.text_range(), lit));
        }
        if mine.is_empty() {
            return out;
        }
        fn walk(r: &Ref, out: &mut Vec<String>) {
            match r {
                Ref::Require(m) => out.push(m.clone()),
                Ref::Field(b, _) | Ref::Call(b) | Ref::Method(b, _) => walk(b, out),
                _ => {}
            }
        }
        // The names other files of the resource use, by the file they reach.
        let mut seen: HashMap<&str, String> = HashMap::default();
        let others = cx.res.map(|r| self.resources[r].files.as_slice()).unwrap_or_default();
        for f in others.iter().filter(|f| f.as_str() != k) {
            let Some(api) = q.api(f) else { continue };
            let mut lits = Vec::new();
            for d in &api.defs {
                walk(&d.value, &mut lits);
            }
            if let Some(r) = &api.ret {
                walk(r, &mut lits);
            }
            let fcx = Cx { file: f.clone(), res: cx.res, side: cx.side };
            for lit in lits {
                if let Some(target) = q.module(&lit, &fcx) {
                    seen.entry(target).or_insert(lit);
                }
            }
        }
        for (range, lit) in mine {
            let Some(target) = q.module(&lit, cx) else { continue };
            match seen.get(target) {
                Some(other) if *other != lit => out.push(range),
                Some(_) => {}
                None => {
                    seen.insert(target, lit);
                }
            }
        }
        out
    }

    /// redundant-parameter and missing-parameter for one call, against every
    /// definition of the function it calls (a call on a `:` method counts
    /// `self`). Silent unless every definition is a function of the workspace
    /// without `...`, `---@overload` or `---@type`; the Lua library's own
    /// functions are checked for extra arguments only.
    pub(super) fn arity_lints(
        &self,
        q: &Q,
        cx: &Cx,
        text: &str,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        arities: &mut ArityCx,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let Some(callee) = call.first_child() else { return out };
        let Some(args) = call.children().find(|c| c.kind() == ARG_LIST) else { return out };
        // `f'x'` and `f{...}` pass one argument.
        let parens = args.first_token().is_some_and(|t| t.kind() == L_PAREN);
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let ranges: Vec<crate::TextRange> =
            if parens { values.iter().map(|v| v.text_range()).collect() } else { vec![args.text_range()] };
        let method_call = call.kind() == METHOD_CALL_EXPR;
        // `exports.res:f(a)`: FiveM drops the proxy the `:` passes, so `a` is
        // f's first parameter (`exports.res.f(a)` is `fivem/export-dot-call`).
        let export_res = if method_call {
            api::exports_resource_in(text, names, &callee, cx.res.map(|id| self.resources[id].name.as_str()))
        } else {
            None
        };
        let export_call = method_call && api::exports_key(text, names, &callee).is_some();
        let target = if method_call {
            let Some(m) = api::method_name(call) else { return out };
            self.callee_chain(cx, text, names, &callee).map(|(root, mut fields)| {
                fields.push(m.text().to_string());
                (root, fields)
            })
        } else {
            crate::assist::chain(text, names, &callee)
        };
        let Some((root, fields)) = target else { return out };
        // A local called by name: a function it was declared with, never assigned
        // again (`local ok, f = pcall(...)` then `f = function() end` is not known).
        if let (Ref::Local(d), true) = (&root, fields.is_empty()) {
            let decl = &names.decls[*d as usize];
            let declared = matches!(decl.kind, crate::names::DeclKind::LocalFunction) || decl.function.is_some();
            if !declared || arities.written.contains(&(*d as usize)) {
                return out;
            }
        }
        let key = (root, fields, method_call);
        let known = match arities.known.get(&key) {
            Some(k) => *k,
            None => {
                q.budget.set(BUDGET);
                // The library's definition of a global counts too (`print = function() end`
                // does not make `print(a)` wrong: the library's `print` takes `...`).
                let lib = if method_call { None } else { library_arity(names, &callee) };
                let arity = match &export_res {
                    Some(res) => self.export_arity(q, cx, res, &key.0, &key.1),
                    None => q.arity(cx, &key.0, &key.1),
                };
                let k = match (arity, lib) {
                    (Arity::Unknown, _) | (_, Some((None, _))) => None,
                    (Arity::Known(max, min), None) => Some((max, min)),
                    (Arity::Known(max, _), Some((Some(n), _))) => Some((max.max(n), 0)),
                    (Arity::NotFound, Some((Some(n), crate::library::Origin::Lua))) => Some((n, 0)),
                    (Arity::NotFound, _) => None,
                };
                arities.known.insert(key, k);
                k
            }
        };
        let Some((max, min)) = known else { return out };
        let shift = usize::from(method_call && !export_call);
        let count = ranges.len() + shift;
        let open = parens && values.last().is_some_and(crate::util::multi_value);
        // `exports.res:Close(...)`: what it forwards may be nothing.
        if count > max && !(export_call && open && count - 1 <= max) {
            let msg =
                format!("This function expects a maximum of {max} argument(s) but instead it is receiving {count}.");
            for r in ranges.iter().skip(max.saturating_sub(shift)) {
                out.push(("redundant-parameter", *r, msg.clone()));
            }
        }
        if count < min && !open {
            let msg = format!("This function requires {min} argument(s) but instead it is receiving {count}.");
            out.push(("missing-parameter", call.text_range(), msg));
        }
        out
    }

    /// `exports.res:f`: the arity of the function the export registers, when
    /// every registration found agrees (no `...`, `---@overload` or method).
    pub(super) fn export_arity(&self, q: &Q, cx: &Cx, res: &str, root: &Ref, fields: &[String]) -> Arity {
        // Every export of the resource known (no escrow file, no computed name).
        if !q.exports_raw(res).is_some_and(|raw| raw.3) {
            return Arity::Unknown;
        }
        let r = fields.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
        q.funcs_of_ref(&r, cx, &mut found, &mut HashSet::default());
        let mut arity = None;
        for (f, _) in &found {
            if f.method || !f.overloads.is_empty() {
                return Arity::Unknown;
            }
            let Some(a) = func_arity(f) else { return Arity::Unknown };
            if arity.is_some_and(|x| x != a) {
                return Arity::Unknown;
            }
            arity = Some(a);
        }
        arity.map_or(Arity::Unknown, |(max, min)| Arity::Known(max, min))
    }

    /// fivem/unknown-state-key: a key read on a state bag that no file sets
    /// (`bag.k = v`, `bag:set('k', ...)`) or watches
    /// (`AddStateBagChangeHandler('k', ...)`), one letter or two swapped
    /// neighbours from one that is set (names of four letters or more; a
    /// trailing number, the letter case or `_` alone differing is left
    /// alone: another framework's key read for compatibility).
    pub(super) fn near_state_key(&self, key: &str, family: &str, overlay: &api::FileApi) -> Option<String> {
        let js = || self.resources.iter().flat_map(|r| r.js_state_keys.iter().map(String::as_str));
        let known = |k: &str| {
            overlay.state_keys.iter().any(|x| x == k) || self.state_key_files.contains_key(k) || js().any(|x| x == k)
        };
        if key.len() < 4 || known(key) {
            return None;
        }
        let stem = |s: &str| s.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
        // `isDead` / `isdead` / `is_dead`: another framework's spelling of the
        // same key (read for compatibility), not a typo.
        let fold = |s: &str| s.replace('_', "").to_lowercase();
        let swapped = |a: &str, b: &str| {
            let (a, b): (Vec<char>, Vec<char>) =
                (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
            a.len() == b.len() && {
                let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                matches!(diff.as_slice(), [i, j] if *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i])
            }
        };
        let mut near: Vec<&str> = self
            .state_key_files
            .keys()
            .map(String::as_str)
            .chain(overlay.state_keys.iter().map(String::as_str))
            .chain(js())
            // Not an `open_state_key`: it stands for keys, it is none.
            .filter(|k| {
                !k.starts_with('*')
                    && stem(k) != stem(key)
                    && fold(k) != fold(key)
                    && (swapped(k, key) || distance(k, key) == 1)
            })
            .collect();
        near.sort_unstable();
        near.dedup();
        let [one] = near.as_slice() else { return None };
        // A key written by a name (`Player(src).state[k] = v`, `bag:set(k, v,
        // true)`) on this kind of bag or one of unknown kind: it may be any
        // name-like string of the workspace (a key table, an event's or an
        // export's argument), or start as a key built from a literal does.
        let opens = self
            .state_key_files
            .keys()
            .map(String::as_str)
            .chain(overlay.state_keys.iter().map(String::as_str))
            .chain(js())
            .filter(|k| k.starts_with('*'));
        let held = || {
            self.name_strings.contains_key(key)
                || overlay.name_strings.iter().any(|s| s == key)
                || self.resources.iter().any(|r| r.js_names.contains(key))
        };
        for open in opens {
            let (kind, prefix) = open[1..].split_once(':').map_or((&open[1..], None), |(f, p)| (f, Some(p)));
            if kind != family && kind != "any" {
                continue;
            }
            match prefix {
                Some(p) if key.starts_with(p) => return None,
                None if held() => return None,
                _ => {}
            }
        }
        Some(one.to_string())
    }

    /// The columns a statement names that no `.sql` file of the workspace
    /// gives the table (`CREATE TABLE`, `ALTER TABLE ... ADD`), each a typo
    /// of one it has: one letter off or two neighbours swapped (two letters
    /// for a name of eight or more); a column the code adds at run time is
    /// rarely that close. The trailing number alone differing (`slot2`,
    /// `slot1`) and names under four letters are left alone.
    pub(super) fn unknown_columns(
        &self,
        sql: &str,
        lit: crate::TextRange,
        text: &str,
        res: Option<usize>,
    ) -> Vec<(crate::TextRange, String)> {
        let mut out = Vec::new();
        let Some((table, used)) = crate::sql_schema::column_uses(sql) else { return out };
        if self.sql_columns(&table, res).is_none() {
            return out;
        }
        let columns = self.sql_column_names(&table);
        let source = &text[lit];
        let mut seen: Vec<&str> = Vec::new();
        for c in &used {
            // A column a Lua file adds at run time (`ALTER TABLE ... ADD` in a query string) is one too.
            let added = self.sql_column_files.contains_key(&format!(
                "{}.{}",
                table.to_ascii_lowercase(),
                c.to_ascii_lowercase()
            ));
            if added || columns.iter().any(|x| x.eq_ignore_ascii_case(c)) || seen.contains(&c.as_str()) || c.len() < 4 {
                continue;
            }
            seen.push(c);
            let stem = |s: &str| s.trim_end_matches(|ch: char| ch.is_ascii_digit()).to_ascii_lowercase();
            let swapped = |a: &str, b: &str| {
                let (a, b): (Vec<char>, Vec<char>) =
                    (a.to_ascii_lowercase().chars().collect(), b.to_ascii_lowercase().chars().collect());
                a.len() == b.len() && {
                    let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                    matches!(diff.as_slice(), [i, j] if *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i])
                }
            };
            let allowed = if c.len() >= 8 { 2 } else { 1 };
            let near = columns
                .iter()
                .map(|x| (if swapped(x, c) { 1 } else { distance(x, c) }, *x))
                .filter(|(d, n)| *d <= allowed && stem(n) != stem(c))
                .min_by_key(|(d, _)| *d);
            let Some((_, near)) = near else { continue };
            // The name in the literal, as a whole word.
            let at = source.match_indices(c.as_str()).find(|(i, _)| {
                let before = source[..*i].chars().next_back();
                let after = source[i + c.len()..].chars().next();
                !before.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                    && !after.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            });
            let range = match at {
                Some((i, _)) => crate::TextRange::at(
                    lit.start() + crate::TextSize::from(i as u32),
                    crate::TextSize::from(c.len() as u32),
                ),
                None => lit,
            };
            out.push((range, format!("Unknown column `{c}` of `{table}`: did you mean `{near}`? (the table as a `.sql` file of the workspace creates it)")));
        }
        out
    }

    /// The function a call calls is `---@nodiscard`: a local function of the
    /// file, a function of the workspace, or one of the library.
    pub(super) fn no_discard(
        &self,
        q: &Q,
        cx: &Cx,
        text: &str,
        parse: &crate::Parse,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
    ) -> bool {
        use cfx_lua_syntax::SyntaxKind::*;
        let Some(callee) = call.first_child() else { return false };
        let target = match call.kind() {
            METHOD_CALL_EXPR => {
                if api::exports_key(text, names, &callee).is_some() {
                    return false;
                }
                let Some(m) = api::method_name(call) else { return false };
                crate::assist::chain(text, names, &callee).map(|(root, mut fields)| {
                    fields.push(m.text().to_string());
                    (root, fields)
                })
            }
            _ => crate::assist::chain(text, names, &callee),
        };
        let Some((root, fields)) = target else { return false };
        if let (Ref::Local(d), true) = (&root, fields.is_empty()) {
            let decl = &names.decls[*d as usize];
            let stat = crate::util::token_at(&parse.syntax(), decl.range.start()).and_then(|t| {
                t.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_FUNCTION_STAT | FUNCTION_STAT | LOCAL_STAT))
            });
            return stat
                .is_some_and(|s| api::leading_doc(text, s.text_range()).lines().any(|l| l.trim() == "@nodiscard"));
        }
        if call.kind() == CALL_EXPR
            && let Some(path) = crate::assist::expr_path(names, &callee)
        {
            let lib = crate::library::library();
            if let Some(item) = lib.get(&path).iter().find(|i| i.function) {
                return lib.doc(item).lines().any(|l| l.trim() == "@nodiscard");
            }
        }
        q.budget.set(BUDGET);
        q.member_item(cx, &root, &fields).is_some_and(|i| i.doc.lines().any(|l| l.trim() == "@nodiscard"))
    }

    /// `---@class A : B` lines of the file whose class, through its parents,
    /// inherits from itself.
    pub(super) fn circular_classes(
        &self,
        root: &cfx_lua_syntax::SyntaxNode,
        text: &str,
        q: &Q,
        res: Option<usize>,
    ) -> Vec<crate::TextRange> {
        use crate::luacats::{DocType, Tag};
        let mut out = Vec::new();
        for g in crate::lint::code_doc_groups(root, text) {
            for t in &g.tags {
                let Tag::Class { name, parents, .. } = &t.tag else { continue };
                if parents.is_empty() {
                    continue;
                }
                let direct: Vec<String> = parents
                    .iter()
                    .filter_map(|p| match p {
                        DocType::Name(n) | DocType::Generic(n, _) => Some(n.clone()),
                        _ => None,
                    })
                    .collect();
                // Walk the parents; at most 64 classes.
                let mut seen: HashSet<String> = HashSet::default();
                let mut stack = direct;
                let mut circular = false;
                while let Some(c) = stack.pop() {
                    if c == *name {
                        circular = true;
                        break;
                    }
                    if seen.len() > 64 || !seen.insert(c.clone()) {
                        continue;
                    }
                    for (def, _) in q.class_defs(&c, res) {
                        stack.extend(def.parents.iter().cloned());
                    }
                }
                if circular && let Some(n) = t.name {
                    let line = &text[crate::TextRange::new(n.start(), t.range.end())];
                    out.push(crate::TextRange::at(n.start(), crate::TextSize::of(line.trim_end())));
                }
            }
        }
        out
    }

    /// Type names in the file's doc comments that no `---@class`, `---@alias`
    /// or `---@enum` of the workspace or the library declares, that are not
    /// builtin and not a generic the file declares.
    /// The third value: the name is a class's parent (`undefined-doc-class`).
    pub(super) fn undefined_doc_names(
        &self,
        root: &cfx_lua_syntax::SyntaxNode,
        text: &str,
        overlay: &api::FileApi,
    ) -> Vec<(crate::TextRange, String, bool)> {
        use crate::luacats::{DocType, Key, Tag};
        fn walk<'t>(t: &'t DocType, out: &mut Vec<&'t str>) {
            match t {
                DocType::Name(n) => out.push(n),
                // `typeof x`: `x` is a value, not a type.
                DocType::Generic(n, _) if n == crate::luacats::OP_TYPEOF => {}
                DocType::Generic(n, args) => {
                    // `A & B`, `keyof T`, `T['k']`; `Partial<T>` and the
                    // other utility types are known names.
                    if !n.starts_with('@') && !crate::luacats::UTILITY_TYPES.contains(&n.as_str()) {
                        out.push(n);
                    }
                    args.iter().for_each(|a| walk(a, out));
                }
                DocType::Array(i) | DocType::Optional(i) => walk(i, out),
                DocType::Union(ps) | DocType::Tuple(ps) => ps.iter().for_each(|p| walk(p, out)),
                DocType::Fun(f) => {
                    f.params.iter().filter_map(|p| p.ty.as_ref()).for_each(|p| walk(p, out));
                    f.rets.iter().for_each(|r| walk(&r.ty, out));
                }
                DocType::Table(fields) => {
                    for f in fields {
                        if let Key::Index(k) = &f.key {
                            walk(k, out);
                        }
                        walk(&f.ty, out);
                    }
                }
                _ => {}
            }
        }
        const BUILTIN: &[&str] = &[
            "nil",
            "any",
            "unknown",
            "never",
            "void",
            "boolean",
            "true",
            "false",
            "number",
            "integer",
            "string",
            "table",
            "function",
            "thread",
            "userdata",
            "lightuserdata",
            "self",
            "...",
            "fun",
            // `as const`, `--[[@as const]]`.
            "const",
        ];
        let tags: Vec<crate::luacats::DocTag> =
            crate::lint::code_doc_groups(root, text).into_iter().flat_map(|g| g.tags).collect();
        let mut generics: HashSet<&str> = HashSet::default();
        for t in &tags {
            match &t.tag {
                Tag::Generic { names } => generics.extend(names.iter().map(|(n, _)| n.as_str())),
                Tag::Class { generics: g, .. } | Tag::Alias { generics: g, .. } => {
                    generics.extend(g.iter().map(String::as_str))
                }
                _ => {}
            }
        }
        let lib = crate::library::doc_names();
        // The text as it is now: it may not be the one the index read.
        let own: HashSet<&str> = overlay
            .classes
            .iter()
            .map(|c| c.name.as_str())
            .chain(overlay.doc_names.iter().map(String::as_str))
            .collect();
        let mut out = Vec::new();
        for t in &tags {
            let mut used = Vec::new();
            let parent = matches!(t.tag, Tag::Class { .. });
            match &t.tag {
                Tag::Class { parents, .. } => parents.iter().for_each(|p| walk(p, &mut used)),
                Tag::Field { key, ty, .. } => {
                    if let Key::Index(k) = key {
                        walk(k, &mut used);
                    }
                    walk(ty, &mut used);
                }
                Tag::Param { ty: Some(ty), .. } | Tag::AliasValue { ty, .. } | Tag::Overload(ty) | Tag::Vararg(ty) => {
                    walk(ty, &mut used)
                }
                Tag::Alias { ty: Some(ty), .. } => walk(ty, &mut used),
                Tag::Return { rets, .. } => rets.iter().for_each(|r| walk(&r.ty, &mut used)),
                Tag::Type { tys } => tys.iter().for_each(|ty| walk(ty, &mut used)),
                Tag::Cast { ops, .. } => ops.iter().for_each(|(_, ty)| walk(ty, &mut used)),
                Tag::Generic { names } => names.iter().filter_map(|(_, b)| b.as_ref()).for_each(|b| walk(b, &mut used)),
                _ => {}
            }
            let mut seen: HashMap<&str, usize> = HashMap::default();
            for n in used {
                // The n-th use of a name in the line is its n-th whole-word match.
                let nth = {
                    let c = seen.entry(n).or_insert(0);
                    *c += 1;
                    *c - 1
                };
                if BUILTIN.contains(&n)
                    || generics.contains(n)
                    || own.contains(n)
                    || self.classes.contains_key(n)
                    || self.doc_names.contains_key(n)
                    || lib.contains(n)
                {
                    continue;
                }
                // The name's place in the line.
                let line = &text[t.range];
                let found = line
                    .match_indices(n)
                    .filter(|(i, _)| {
                        let before = line[..*i].chars().next_back();
                        let after = line[i + n.len()..].chars().next();
                        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
                        !word(before) && !word(after)
                    })
                    .nth(nth);
                let range = found.map_or(t.range, |(i, _)| {
                    crate::TextRange::at(t.range.start() + crate::TextSize::from(i as u32), crate::TextSize::of(n))
                });
                if !out.iter().any(|(r, _, _)| *r == range) {
                    out.push((range, n.to_string(), parent));
                }
            }
        }
        out
    }

    /// fivem/unknown-event: a trigger of a literal name no handler of the
    /// workspace registers, while one registers it in other letter case or
    /// without the quotes or spaces around it (`'"res:open'`). Event names
    /// match exactly: the event reaches no one. Names only near another
    /// (`chat:addSuggestion`, `res:onReady`) are not reported: most are
    /// events for resources outside the workspace to listen to.
    /// `handled`: the handled names by their folded form, built once a file.
    pub(super) fn unknown_event_lint(
        &self,
        text: &str,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        overlay: &api::FileApi,
        handled: &mut Option<HashMap<String, Vec<String>>>,
    ) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(
            &text[callee.text_range()],
            "TriggerEvent"
                | "TriggerServerEvent"
                | "TriggerClientEvent"
                | "TriggerLatentServerEvent"
                | "TriggerLatentClientEvent"
        ) || !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()))
        {
            return None;
        }
        let first =
            call.children().find(|c| c.kind() == ARG_LIST)?.children().next().filter(|a| a.kind() == LITERAL_EXPR)?;
        let name =
            crate::util::unquote(text[first.text_range()].trim()).filter(|n| !n.contains('\\') && !n.is_empty())?;
        let ts_handlers =
            || self.resources.iter().flat_map(|r| &r.ts.events).filter(|e| e.handler).map(|e| e.name.as_str());
        let own = || overlay.event_handlers.iter().map(|(e, ..)| e.as_str());
        if self.event_handler_files.contains_key(name) || own().any(|e| e == name) || ts_handlers().any(|e| e == name) {
            return None;
        }
        let fold =
            |n: &str| n.trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`')).to_lowercase();
        let map = handled.get_or_insert_with(|| {
            let mut m: HashMap<String, Vec<String>> = HashMap::default();
            for n in self.event_handler_files.keys().map(String::as_str).chain(own()).chain(ts_handlers()) {
                let v = m.entry(fold(n)).or_default();
                if !v.iter().any(|x| x == n) {
                    v.push(n.to_string());
                }
            }
            for v in m.values_mut() {
                v.sort();
            }
            m
        });
        let found = map.get(&fold(name))?.iter().find(|n| *n != name)?;
        let why = if found.eq_ignore_ascii_case(name) {
            "event names are case-sensitive"
        } else {
            "without the quotes or spaces"
        };
        Some((
            first.text_range(),
            format!("No handler is registered for `{name}`, but `{found}` has one ({why}): this event reaches no one."),
        ))
    }
}
