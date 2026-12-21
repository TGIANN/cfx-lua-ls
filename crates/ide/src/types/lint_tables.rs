//! Tables given where a class is wanted: missing fields, shape mismatches,
//! what does not fit, and inferred signatures.

use super::*;

impl<'a> FileTypes<'a> {
    /// A table constructor where a `---@class` of this file is expected that
    /// leaves out required `---@field`s (not optional, not nil-able), parents'
    /// included: (the class, the missing names).
    pub(crate) fn missing_fields(&self, table: &SyntaxNode) -> Option<(String, Vec<String>)> {
        let inf = &self.inf;
        if inf.exhausted.get() || inf.nui_reply_value(table) {
            return None;
        }
        // `{} --@as T` is an assertion, as TypeScript's `{} as T`: the table
        // is filled later (`function T.f()`), so its fields are not checked.
        if cast_after(table).is_some() {
            return None;
        }
        let want = non_nil(inf.expected_type(table)?);
        // `cfx.strict`: a `{ a: T }` shape (or an alias of one), as TypeScript
        // checks an object literal; LuaLS does not. Not an empty `{}`: Lua
        // code gives one for "none" and fills one later.
        if let T::Table(fs) = inf.expand(&want)
            && inf.ts_strict.get()
            && !fs.is_empty()
            && table.children().next().is_some()
            && fs.iter().all(|f| matches!(f.key, Key::Name(_)))
        {
            let given = given_fields(table)?;
            let missing: Vec<String> = fs
                .iter()
                .filter_map(|f| match &f.key {
                    Key::Name(n) if !f.optional && !nil_able(&f.ty) && !given.contains(n) => Some(n.clone()),
                    _ => None,
                })
                .collect();
            return (!missing.is_empty()).then(|| (crate::luacats::view(&want), missing));
        }
        // `A|B`: the table must have what one of them needs.
        let classes: Vec<String> = match want {
            T::Name(c) => vec![c],
            T::Union(ps) => ps
                .into_iter()
                .filter(|p| !is(p, "nil"))
                .map(|p| if let T::Name(c) = p { Some(c) } else { None })
                .collect::<Option<Vec<String>>>()?,
            _ => return None,
        };
        let given = given_fields(table)?;
        let mut best: Option<(String, Vec<String>)> = None;
        for class in classes {
            let missing = self.class_missing(&class, &given)?;
            if missing.is_empty() {
                return None;
            }
            if best.as_ref().is_none_or(|(_, m)| missing.len() < m.len()) {
                best = Some((class, missing));
            }
        }
        best
    }

    pub(super) fn inferred_signature(&self, body: &SyntaxNode) -> (Vec<InferredParam>, Vec<String>) {
        let inf = &self.inf;
        let params: Vec<String> = body
            .children()
            .filter(|c| c.kind() == PARAM_LIST)
            .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())
            .filter_map(|p| p.first_token().map(|t| t.text().to_string()))
            .collect();
        let mut seen: Vec<Vec<T>> = vec![Vec::new(); params.len()];
        let mut open = vec![false; params.len()];
        let mut short = vec![false; params.len()];
        for call in inf.root.descendants().filter(|n| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)) {
            let Some(callee) = call.first_child() else { continue };
            let target = match call.kind() {
                CALL_EXPR => inf.function_body(&callee),
                _ => crate::api::method_name(&call)
                    .and_then(|m| inf.method_body(&callee, m.text()))
                    .filter(|b| !inf.dot_defined(b)),
            };
            // `A.m(obj, x)` on `function A:m(x)`: its arguments are shifted.
            let colon = body.parent().is_some_and(|h| h.kind() == FUNCTION_STAT) && !inf.dot_defined(body);
            if target.as_ref() != Some(body) || (call.kind() == CALL_EXPR && colon) {
                continue;
            }
            let Some(list) = call.children().find(|c| c.kind() == ARG_LIST) else { continue };
            let args: Vec<SyntaxNode> = if list.first_token().is_some_and(|t| t.kind() == L_PAREN) {
                list.children().collect()
            } else {
                vec![list.clone()]
            };
            for k in 0..params.len() {
                match args.get(k) {
                    // `f(g())`: the rest may be anything.
                    Some(a) if k + 1 == args.len() && crate::util::multi_value(a) => open[k] = true,
                    Some(a) => seen[k].push(widen_deep(&inf.expr_type(a))),
                    None if args.last().is_some_and(crate::util::multi_value) => open[k] = true,
                    None => short[k] = true,
                }
            }
        }
        let shown = |t: &T| -> Option<String> {
            let parts = members_of(&non_nil(t.clone()));
            if parts.is_empty() || has_unknown(t) || mentions_any(t) || parts.len() > 3 {
                return None;
            }
            let v = crate::luacats::view(&non_nil(t.clone()));
            (!v.contains('\n') && v.len() <= 60).then_some(v)
        };
        let params = params
            .into_iter()
            .enumerate()
            .map(|(k, p)| {
                if p == "..." || open[k] || seen[k].is_empty() {
                    return (p, "any".to_string(), false);
                }
                let mut t = union(seen[k].clone());
                // `1` and `0.5` passed: a `number`.
                if members_of(&t).iter().any(|m| is(m, "number")) {
                    t = union(members_of(&t).into_iter().filter(|m| !is(m, "integer")).collect());
                }
                let optional = short[k] || maybe_nil(&t);
                match shown(&t) {
                    Some(v) => (p, v, optional),
                    None => (p, "any".to_string(), false),
                }
            })
            .collect();
        let returns = body.descendants().any(|n| {
            n.kind() == RETURN_STAT
                && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)
                && n.children().any(|c| c.kind() == EXPR_LIST)
        });
        let rets = if returns {
            inf.body_returns(body)
                .iter()
                .map(|t| {
                    let w = widen_deep(t);
                    match shown(&w) {
                        Some(v) if maybe_nil(&w) => format!("{v}?"),
                        Some(v) => v,
                        None if members_of(&w).iter().all(|m| is(m, "nil")) && !has_unknown(&w) => "nil".to_string(),
                        None => "any".to_string(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        (params, rets)
    }

    /// A table constructor against a type it is sent as (an event handler's
    /// `---@param`): the required fields it leaves out, and its named fields
    /// the type does not have (only when it shares one with the type). A
    /// class (another file's too) or a `{ a: T }` shape; None for anything
    /// else, a computed key, a class with `[K]` fields.
    pub(crate) fn table_against(&self, table: &SyntaxNode, want: &T) -> Option<TableFit> {
        let inf = &self.inf;
        if table.kind() != TABLE_EXPR || inf.exhausted.get() {
            return None;
        }
        let given = given_fields(table)?;
        let (missing, known): (Vec<String>, crate::fx::HashSet<String>) = match non_nil(want.clone()) {
            T::Name(c) => {
                if inf.class_def(&c).is_some_and(|d| !d.indexes.is_empty()) {
                    return None;
                }
                let missing = self.class_missing(&c, &given)?;
                let (_, fields) = self.class_chain(&c)?;
                (missing, fields)
            }
            T::Table(shape) => {
                let mut missing = Vec::new();
                let mut known = crate::fx::HashSet::default();
                for f in &shape {
                    let Key::Name(n) = &f.key else { return None };
                    known.insert(n.clone());
                    if !f.optional && !maybe_nil(&f.ty) && !given.contains(n) {
                        missing.push(n.clone());
                    }
                }
                (missing, known)
            }
            _ => return None,
        };
        let named: Vec<SyntaxToken> = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
            .collect();
        let excess = if named.iter().any(|t| known.contains(t.text())) {
            named.iter().filter(|t| !known.contains(t.text())).map(|t| (t.text_range(), t.text().to_string())).collect()
        } else {
            Vec::new()
        };
        Some((missing, excess))
    }

    /// The required fields of a class of this file (parents included) not in
    /// `given`; None when the class or a parent is not all known here.
    pub(super) fn class_missing(&self, class: &str, given: &[String]) -> Option<Vec<String>> {
        let inf = &self.inf;
        let class = class.to_string();
        let own = inf.declared_class(&class)?;
        let mut required: Vec<String> = Vec::new();
        // `---@class (partial) B: A`: A's fields are not required.
        let partial = own.partial
            || inf.text.lines().any(|l| {
                let t = l.trim_start().trim_start_matches('-').trim_start();
                t.starts_with("@class")
                    && t.contains("partial")
                    && t.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).any(|w| w == class)
            });
        let mut stack = vec![class.clone()];
        let mut seen = crate::fx::HashSet::default();
        let mut declared = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            // A parent declared outside the resource may add fields: not told.
            let def = inf.declared_class(&c)?;
            for f in &def.fields {
                // A class's own `---@field x? T` hides a parent's required `x`.
                if declared.insert(f.name.clone()) && !nil_able(&f.ty) {
                    required.push(f.name.clone());
                }
            }
            // `---@field [1] string`.
            for (k, v) in &def.indexes {
                if let T::Int(n) = k
                    && !nil_able(v)
                {
                    required.push(format!("[{n}]"));
                }
            }
            if !partial {
                stack.extend(def.parents.iter().filter(|p| !BASIC.contains(&p.as_str())).cloned());
            }
        }
        Some(required.into_iter().filter(|r| !given.contains(r)).collect())
    }

    /// `Lua.type.checkTableShape`: a local holding an untyped table
    /// constructor, given where a `---@class` of this file is expected, that
    /// lacks a required field or holds one of another type (nested
    /// constructors checked the same way).
    pub(crate) fn shape_mismatch(&self, e: &SyntaxNode, want: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        if !inf.table_shape.get() || e.kind() != NAME_EXPR {
            return None;
        }
        let T::Name(class) = non_nil(want.clone()) else { return None };
        inf.declared_class(&class)?;
        let Target::Decl(d) = inf.ref_at(e.first_token()?.text_range())?.target else { return None };
        let stat = inf.decl_stat(d)?;
        if stat_tags(inf.text, &stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return None;
        }
        let table = first_value_of(inf, d).filter(|t| t.kind() == TABLE_EXPR)?;
        // Built in steps: `entry.id = f()` after the constructor, in its function
        // and before the call, gives the table that field too; only a statement of
        // a block around the call, so it runs before the call on every path.
        let home = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        // `do ... end` runs straight through; a `repeat` body runs before its `until`.
        // A `goto` of this function between the constructor and the write
        // may skip it when its label (the one of its name in a block around
        // it) comes after the write; a label it cannot find counts as one.
        let own = stat.ancestors().find(|a| a.kind() == FUNC_BODY);
        let body = own.clone().unwrap_or_else(|| inf.root.clone());
        let mine = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY) == own;
        let label = |n: &SyntaxNode| {
            n.children_with_tokens()
                .filter_map(|x| x.into_token())
                .find(|t| t.kind() == NAME)
                .map(|t| t.text().to_string())
        };
        let labels: Vec<(Option<String>, TextSize, TextRange)> = body
            .descendants()
            .filter(|n| n.kind() == LABEL_STAT && mine(n))
            .filter_map(|n| Some((label(&n), n.text_range().start(), n.parent()?.text_range())))
            .collect();
        let gotos: Vec<(TextRange, Option<String>)> = body
            .descendants()
            .filter(|n| n.kind() == GOTO_STAT && mine(n))
            .map(|n| (n.text_range(), label(&n)))
            .collect();
        let around = |n: &SyntaxNode| {
            let at = n.text_range().start();
            let skips = |g: &TextRange, to: &Option<String>| {
                labels
                    .iter()
                    .find(|(l, _, block)| to.is_some() && l == to && block.contains_range(*g))
                    .is_none_or(|(_, p, _)| *p > at)
            };
            if gotos.iter().any(|(g, to)| g.start() >= table.text_range().end() && g.end() <= at && skips(g, to)) {
                return false;
            }
            let mut block = n.parent();
            while let Some(b) = block {
                if e.ancestors().any(|a| a == b) {
                    return true;
                }
                let Some(owner) = b.parent() else { return false };
                match owner.kind() {
                    DO_STAT => block = owner.parent(),
                    REPEAT_STAT => return e.ancestors().any(|a| a == owner),
                    _ => return false,
                }
            }
            false
        };
        let later: Vec<(String, Option<SyntaxNode>)> = inf
            .names
            .refs
            .iter()
            .filter(|r| {
                r.target == Target::Decl(d)
                    && r.range.start() >= table.text_range().end()
                    && r.range.end() <= e.text_range().start()
            })
            .filter_map(|r| {
                let object = crate::util::token_at(&inf.root, r.range.start())?.parent()?;
                let index =
                    object.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&object))?;
                let field = crate::lint::field_name(&index)?;
                let targets = index.parent().filter(|p| p.kind() == VAR_LIST)?;
                let assign =
                    targets.parent().filter(|p| p.kind() == ASSIGN_STAT && home(p) == home(&stat) && around(p))?;
                let at = targets.children().position(|c| c == index)?;
                let value = assign.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(at));
                Some((field.text().to_string(), value))
            })
            .collect();
        self.table_misfits(&table, &class, 0, &later).then(|| ("table".to_string(), class))
    }

    pub(super) fn table_misfits(
        &self,
        table: &SyntaxNode,
        class: &str,
        depth: usize,
        later: &[(String, Option<SyntaxNode>)],
    ) -> bool {
        let inf = &self.inf;
        if depth > 8 {
            return false;
        }
        let mut given = Vec::new();
        let mut values: Vec<(String, SyntaxNode)> = Vec::new();
        for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
            let Some(n) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else {
                continue;
            };
            given.push(n.text().to_string());
            if let Some(v) = f.first_child() {
                values.push((n.text().to_string(), v));
            }
        }
        for (n, v) in later {
            given.push(n.clone());
            if let Some(v) = v {
                values.push((n.clone(), v.clone()));
            }
        }
        if self.class_missing(class, &given).is_none_or(|m| !m.is_empty()) {
            return self.class_missing(class, &given).is_some();
        }
        for (name, v) in values {
            let Some(ty) = self.class_field_type(class, &name) else { continue };
            if v.kind() == TABLE_EXPR
                && let T::Name(inner) = non_nil(ty.clone())
                && inf.declared_class(&inner).is_some()
            {
                if self.table_misfits(&v, &inner, depth + 1, &[]) {
                    return true;
                }
                continue;
            }
            let got = inf.expr_type(&v);
            if !has_unknown(&ty) && !mentions_any(&ty) && inf.cast(&got, &ty, 0) == Some(false) {
                return true;
            }
        }
        false
    }

    /// The `---@field` type of a class of this file or a parent of it.
    pub(super) fn class_field_type(&self, class: &str, field: &str) -> Option<T> {
        let inf = &self.inf;
        let mut stack = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let def = inf.declared_class(&c)?;
            if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                return Some(f.ty.clone());
            }
            stack.extend(def.parents.iter().cloned());
        }
        None
    }
}
