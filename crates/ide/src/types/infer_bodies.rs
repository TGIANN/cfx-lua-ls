//! Class members and function bodies: written members, `---@return` bound
//! to generics, added values and what a body returns.

use super::*;

impl<'a> Infer<'a> {
    pub(super) fn class_members(&self) -> &HashMap<String, HashMap<String, Vec<SyntaxNode>>> {
        self.class_members.get_or_init(|| {
            let mut out: HashMap<String, HashMap<String, Vec<SyntaxNode>>> = HashMap::default();
            // The variables: a local's declaration, a global's name, or a field
            // of one (`self.Functions = {}`), by `var_path`. A global another
            // file binds to a class (`---@class M` / `M = {}` there) is that
            // class's table here too: `function M:f()` of this file is M's.
            let mut vars: HashMap<String, String> = HashMap::default();
            for (g, t) in &self.ext_globals {
                if let T::Name(c) = t
                    && (self.ext_classes.contains_key(c) || self.classes.contains_key(c))
                {
                    vars.insert(g.clone(), c.clone());
                }
            }
            if vars.is_empty() && !self.text.contains("@class") {
                return out;
            }
            for st in self.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                let Some(class) = class_tag(self.text, &st) else { continue };
                match st.kind() {
                    LOCAL_STAT => {
                        let Some(t) = st.children().find(|c| c.kind() == LOCAL_NAME).and_then(|n| n.first_token())
                        else {
                            continue;
                        };
                        let Some(d) = self.decl_at(t.text_range()) else { continue };
                        vars.insert(format!("#{d}"), class.clone());
                    }
                    _ => {
                        let Some(v) = st.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child()) else {
                            continue;
                        };
                        let Some(path) = self.var_path(&v) else { continue };
                        vars.insert(path, class.clone());
                    }
                }
                // `---@class A local m = { x = 1 }`.
                if let Some(table) = st
                    .children()
                    .find(|c| c.kind() == EXPR_LIST)
                    .and_then(|l| l.first_child())
                    .filter(|t| t.kind() == TABLE_EXPR)
                {
                    for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                        let (Some(k), Some(v)) = (
                            f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME),
                            f.first_child(),
                        ) else {
                            continue;
                        };
                        out.entry(class.clone()).or_default().entry(k.text().to_string()).or_default().push(v);
                    }
                }
            }
            if vars.is_empty() {
                return out;
            }
            for n in self.root.descendants() {
                match n.kind() {
                    ASSIGN_STAT => {
                        let targets: Vec<SyntaxNode> = n
                            .children()
                            .find(|c| c.kind() == VAR_LIST)
                            .map(|l| l.children().collect())
                            .unwrap_or_default();
                        let values: Vec<SyntaxNode> = n
                            .children()
                            .find(|c| c.kind() == EXPR_LIST)
                            .map(|l| l.children().collect())
                            .unwrap_or_default();
                        for (i, var) in targets.iter().enumerate() {
                            let (Some(object), Some(field)) = (var.first_child(), crate::lint::field_name(var)) else {
                                continue;
                            };
                            let Some(class) = self.var_path(&object).and_then(|p| vars.get(&p)) else { continue };
                            let Some(v) = values.get(i) else { continue };
                            out.entry(class.clone())
                                .or_default()
                                .entry(field.text().to_string())
                                .or_default()
                                .push(v.clone());
                        }
                    }
                    FUNC_NAME => {
                        let parts: Vec<SyntaxToken> = n
                            .children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .filter(|t| t.kind() == NAME)
                            .collect();
                        if let [root, middle @ .., field] = parts.as_slice()
                            && let Some(path) = self.root_path(root)
                            && let Some(class) = vars.get(&middle.iter().fold(path, |p, m| format!("{p}.{}", m.text())))
                        {
                            out.entry(class.clone())
                                .or_default()
                                .entry(field.text().to_string())
                                .or_default()
                                .push(n.clone());
                        }
                    }
                    _ => {}
                }
            }
            out
        })
    }

    /// A variable a `---@class` may be put on, as `class_members` keys it: a
    /// local (`#<decl>`), a global's name, and `.field`s after either
    /// (`self.Functions`).
    pub(super) fn var_path(&self, e: &SyntaxNode) -> Option<String> {
        match e.kind() {
            NAME_EXPR => self.root_path(&e.first_token()?),
            INDEX_EXPR => Some(format!("{}.{}", self.var_path(&e.first_child()?)?, crate::lint::field_name(e)?.text())),
            _ => None,
        }
    }

    pub(super) fn root_path(&self, t: &SyntaxToken) -> Option<String> {
        match self.ref_at(t.text_range())?.target {
            Target::Decl(d) => Some(format!("#{d}")),
            Target::Global => Some(t.text().to_string()),
        }
    }

    /// `obj.f` where `f` is a function written on the variable of `obj`'s class
    /// or a parent's (`function Parent.f()`, `Parent.f = function() end`).
    pub(super) fn member_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let object = e.first_child()?;
        let field = crate::lint::field_name(e)?;
        let T::Name(class) = non_nil(self.expr_type(&object)) else { return None };
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|m| m.get(field.text()))
                && let [v] = vs.as_slice()
            {
                return self.written_body(v);
            }
            if let Some(def) = self.classes.get(&c) {
                todo.extend(def.parents.iter().cloned());
            }
        }
        None
    }

    /// A function another file writes on a class it declares (`function A.f()`,
    /// `local a = { f = f }` under `---@class A`), as `ext_method_funs` finds it
    /// for a call, else the value it writes there (`A.SELECT = SELECT_POST`):
    /// the member `A["f"]` names.
    pub(super) fn ext_written_member(&self, class: &str, field: &str) -> Option<T> {
        if self.classes.contains_key(class) || !self.ext_classes.contains_key(class) {
            return None;
        }
        let funs = self.class_method.and_then(|lookup| lookup(class, field, false)).unwrap_or_default();
        let mut types: Vec<T> = funs.into_iter().map(|f| T::Fun(Box::new(f))).collect();
        match types.len() {
            0 => self.class_field.and_then(|lookup| lookup(class, field)),
            1 => types.pop(),
            _ => Some(T::Union(types)),
        }
    }

    /// The type of a field written on a class's variable (`function A.f()`,
    /// `A.x = 1`): the union of what is written.
    pub(super) fn written_member(&self, class: &str, field: &str) -> Option<T> {
        let values = self.class_members().get(class)?.get(field)?;
        // The constructor's value wins, then a write under `---@type`, then the rest.
        let ctor: Vec<&SyntaxNode> =
            values.iter().filter(|v| v.parent().is_some_and(|p| p.kind() == FIELD_NAMED)).collect();
        if !ctor.is_empty() {
            return Some(union(ctor.iter().map(|v| self.expr_type(v)).collect()));
        }
        // `---@class B` on the write (`self.Functions = {}`) types it as `B`.
        let typed: Vec<T> = values
            .iter()
            .filter_map(|v| {
                let st = v.parent()?.parent().filter(|s| s.kind() == ASSIGN_STAT)?;
                match crate::luacats::own(&stat_tags(self.text, &st))? {
                    crate::luacats::Own::Type(tys) => tys.first().cloned(),
                    crate::luacats::Own::Class(c) => Some(name(c)),
                }
            })
            .collect();
        if !typed.is_empty() {
            return Some(union(typed));
        }
        let types: Vec<T> = values
            .iter()
            .map(|v| if v.kind() == FUNC_NAME { self.function_name_type(v) } else { self.expr_type(v) })
            .filter(|t| !is(t, "nil"))
            .collect();
        (!types.is_empty()).then(|| union(types))
    }

    pub(super) fn file_functions(&self) -> &HashMap<String, SyntaxNode> {
        self.functions.get_or_init(|| {
            let mut out = HashMap::default();
            for s in self.root.descendants().filter(|s| s.kind() == FUNCTION_STAT) {
                let (Some(fname), Some(body)) =
                    (s.children().find(|c| c.kind() == FUNC_NAME), s.children().find(|c| c.kind() == FUNC_BODY))
                else {
                    continue;
                };
                let key: String =
                    self.text[fname.text_range()].split_whitespace().collect::<String>().replace(':', ".");
                out.entry(key).or_insert(body);
            }
            out
        })
    }

    /// The statement declaring a local.
    /// `true` / `false`, or a local given one of them and never written again.
    pub(super) fn bool_const(&self, e: &SyntaxNode) -> Option<bool> {
        let lit = |v: &SyntaxNode| match v.first_token().filter(|_| v.kind() == LITERAL_EXPR).map(|t| t.kind()) {
            Some(TRUE_KW) => Some(true),
            Some(FALSE_KW) => Some(false),
            _ => None,
        };
        match e.kind() {
            LITERAL_EXPR => lit(e),
            PAREN_EXPR => self.bool_const(&e.first_child()?),
            NAME_EXPR => {
                let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
                if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
                    return None;
                }
                let stat = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
                let range = self.names.decls[d].range;
                let i = stat
                    .children()
                    .filter(|c| c.kind() == LOCAL_NAME)
                    .position(|n| n.text_range().contains_range(range))?;
                lit(&stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?)
            }
            _ => None,
        }
    }

    /// A local given a literal and never written again: that literal (`'x'`).
    pub(super) fn const_literal(&self, e: &SyntaxNode) -> Option<T> {
        if e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            return None;
        }
        let v = first_value_of(self, d)?;
        literal_type(&v)
    }

    pub(super) fn decl_stat(&self, d: usize) -> Option<SyntaxNode> {
        // Finding the token walks the tree from the top, linear in a long block.
        if let Some(known) = self.decl_stats.borrow().get(&d) {
            return known.clone();
        }
        let decl = &self.names.decls[d];
        let tok = crate::util::token_at(&self.root, decl.range.start());
        let st = tok.and_then(|t| t.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | LOCAL_FUNCTION_STAT)));
        self.decl_stats.borrow_mut().insert(d, st.clone());
        st
    }

    pub(super) fn body_info(&self, body: &SyntaxNode) -> Callee {
        let holder = body.parent();
        let stat = holder.as_ref().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h.clone()),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        let tags = stat.as_ref().map(|s| stat_tags(self.text, s)).unwrap_or_default();
        let params: Vec<Option<T>> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .map(|p| {
                        let n = p.first_token().map(|t| t.text().to_string()).unwrap_or_default();
                        // `---@param x? T`: takes nil too (and an argument's nil
                        // does not bind a generic `T`).
                        let optional = tags
                            .iter()
                            .any(|t| matches!(t, Tag::Param { name, optional: true, ty: Some(_), .. } if *name == n));
                        if optional {
                            return param_doc_type(&tags, &n).map(|t| T::Optional(Box::new(t)));
                        }
                        // `...` under `---@vararg T`.
                        param_doc_type(&tags, &n).or_else(|| {
                            (n == "...").then(|| {
                                tags.iter().find_map(|t| match t {
                                    Tag::Vararg(ty) => Some(ty.clone()),
                                    _ => None,
                                })
                            })?
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let colon = holder.as_ref().filter(|h| h.kind() == FUNCTION_STAT).is_some_and(|_| !self.dot_defined(body));
        let self_param = colon.then(|| {
            tags.iter().find_map(|t| match t {
                Tag::Param { name: pn, ty: Some(ty), .. } if pn == "self" => Some(ty.clone()),
                _ => None,
            })
        });
        Callee { params, rets: self.body_returns(body), generics: generics(&tags), self_param }
    }

    /// The returns of a call with these arguments: generics bound from the
    /// arguments' types.
    pub(super) fn apply(&self, info: &Callee, args: &[SyntaxNode]) -> Vec<T> {
        self.bound_returns(info, args, true)
    }

    /// The returns with the generics the arguments bind; `shown` writes the
    /// unbound ones as LuaLS shows them, else they keep their names for a later
    /// binding (an iterator's state).
    pub(super) fn bound_returns(&self, info: &Callee, args: &[SyntaxNode], shown: bool) -> Vec<T> {
        if info.generics.is_empty() {
            return info.rets.clone();
        }
        let mut map = HashMap::default();
        let mut callbacks = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if let Some(Some(p)) = info.params.get(i) {
                let p = self.generic_alias(p).unwrap_or_else(|| p.clone());
                if a.kind() == FUNCTION_EXPR && matches!(non_nil(p.clone()), T::Fun(_)) {
                    callbacks.push((p, a));
                    continue;
                }
                // `{1, 2}` for a `table<K, V>`: its key and value types.
                if a.kind() == TABLE_EXPR
                    && let T::Generic(n, kv) = non_nil(p.clone())
                    && n == "table"
                    && let [k, v] = kv.as_slice()
                {
                    let (keys, vals) = self.constructor_kv(a);
                    bind(k, &keys, &info.generics, &mut map);
                    bind(v, &vals, &info.generics, &mut map);
                    continue;
                }
                // `` `T` `` given `'A'`: the type named by the string (`prefix.A`
                // for ``prefix.`T` ``).
                if let T::Code(c) = non_nil(p.clone())
                    && a.kind() == LITERAL_EXPR
                    && let Some(t) = a.first_token().filter(|t| t.kind() == STRING)
                {
                    let (prefix, g) = c.rsplit_once('`').unwrap_or(("", c.as_str()));
                    if info.generics.iter().any(|x| x == g) {
                        map.entry(g.to_string())
                            .or_insert_with(|| name(&format!("{prefix}{}", crate::util::lua_string(t.text()))));
                    }
                    continue;
                }
                bind(&p, &self.bound_arg_type(a), &info.generics, &mut map);
            }
        }
        // A function given for a `fun(x: T): U`: its documented parameters and
        // what its body returns bind `T` and `U` (after the other arguments,
        // which type its parameters).
        for (p, a) in callbacks {
            if let T::Fun(pf) = non_nil(p)
                && let Some(body) = a.children().find(|c| c.kind() == FUNC_BODY)
            {
                let toks: Vec<SyntaxToken> = body
                    .children()
                    .filter(|c| c.kind() == PARAM_LIST)
                    .flat_map(|l| {
                        l.children().filter(|p| p.kind() == PARAM).filter_map(|p| p.first_token()).collect::<Vec<_>>()
                    })
                    .collect();
                for (pp, tok) in pf.params.iter().zip(&toks) {
                    if let Some(pt) = &pp.ty
                        && tok.kind() == NAME
                    {
                        bind(pt, &self.param_type(tok), &info.generics, &mut map);
                    }
                }
                let rets = self.body_returns(&body);
                for (pr, r) in pf.rets.iter().zip(&rets) {
                    bind(&pr.ty, r, &info.generics, &mut map);
                }
            }
        }
        if !shown {
            let open: Vec<String> = info.generics.iter().filter(|g| map.contains_key(*g)).cloned().collect();
            return info.rets.iter().map(|t| subst(t, &map, &open, true)).collect();
        }
        info.rets
            .iter()
            .map(|t| {
                let r = subst(t, &map, &info.generics, true);
                // `---@return list<T>` with `---@class list<T>: {[integer]: T}`:
                // LuaLS's resolved sign carries the parent table too.
                if let T::Generic(c, args) = &r
                    && matches!(t, T::Generic(..))
                    && let Some(def) = self.class_def(c)
                    && let Some(table) = def.parent_types.iter().find(|p| matches!(p, T::Table(_)))
                {
                    let cmap: HashMap<String, T> = def.generics.iter().cloned().zip(args.iter().cloned()).collect();
                    return union(vec![r.clone(), subst(table, &cmap, &def.generics, false)]);
                }
                r
            })
            .collect()
    }

    /// What a value written into the table `same` names adds to it: nothing
    /// for one read from it (`t[new] = t[old]`, a local holding only that),
    /// the rest of `t[k] or v` (get-or-create: `local e = t[k] or {}`, later
    /// `t[k] = e`), else the whole value.
    pub(super) fn added_value(&self, v: &SyntaxNode, same: &dyn Fn(&TextRange) -> bool, depth: u8) -> Added {
        if depth > 4 {
            return Added::Whole;
        }
        match v.kind() {
            INDEX_EXPR
                if v.first_child()
                    .filter(|o| o.kind() == NAME_EXPR)
                    .and_then(|o| o.first_token())
                    .is_some_and(|t| same(&t.text_range())) =>
            {
                Added::Own
            }
            PAREN_EXPR => v.first_child().map_or(Added::Whole, |c| self.added_value(&c, same, depth + 1)),
            BINARY_EXPR if has_op(v, &[OR_KW]) => {
                let [l, r] = v.children().collect::<Vec<_>>().try_into().unwrap_or_else(|_| [v.clone(), v.clone()]);
                match (self.added_value(&l, same, depth + 1), self.added_value(&r, same, depth + 1)) {
                    (Added::Own, Added::Own) => Added::Own,
                    (Added::Own, Added::Whole) => Added::Part(self.expr_type(&r)),
                    (Added::Own, part) => part,
                    _ => Added::Whole,
                }
            }
            NAME_EXPR => {
                let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
                else {
                    return Added::Whole;
                };
                // A local set again (`=`, `+=`) may hold anything by the write.
                if self.written_decls().contains(&d) {
                    return Added::Whole;
                }
                match self.local_value(v).map(|l| self.added_value(&l, same, depth + 1)) {
                    Some(Added::Whole) | None => Added::Whole,
                    Some(a) => a,
                }
            }
            _ => Added::Whole,
        }
    }

    /// `k` is the key of a `pairs` / `next` loop over the table `same` names (`for k in pairs(t)`,
    /// `for k in next, t`): a key the table already has.
    pub(super) fn own_loop_key(&self, k: &SyntaxNode, same: &dyn Fn(&TextRange) -> bool) -> bool {
        let Some(Target::Decl(d)) = k
            .first_token()
            .filter(|_| k.kind() == NAME_EXPR)
            .and_then(|t| self.ref_at(t.text_range()))
            .map(|r| r.target)
        else {
            return false;
        };
        let Some(tok) = crate::util::token_at(&self.root, self.names.decls[d].range.start()) else { return false };
        let Some(stat) = tok.parent().filter(|p| p.kind() == GENERIC_FOR_STAT) else { return false };
        let first = stat.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME);
        if first.as_ref() != Some(&tok) {
            return false;
        }
        let exprs: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        // Only `pairs` and `next` give the keys it has; another iterator may make new ones.
        let iterator = |f: &SyntaxNode| matches!(self.builtin(f).as_ref(), "pairs" | "next");
        let table = match exprs.as_slice() {
            [call] if call.kind() == CALL_EXPR && call.first_child().is_some_and(|f| iterator(&f)) => {
                call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child())
            }
            [f, t, ..] if iterator(f) => Some(t.clone()),
            _ => None,
        };
        table.filter(|t| t.kind() == NAME_EXPR).and_then(|t| t.first_token()).is_some_and(|t| same(&t.text_range()))
    }

    /// `t[k]` on a table constructor with a key the code computes: the values
    /// of its string keys (named and `['x'] =` fields) for a `string` key, of
    /// the named ones for literal keys (`k: 'a'|'b'`), every value for an
    /// `any` key, as LuaLS. None for any other key (one of unknown type
    /// too: `local k` with no value), or when no field fits.
    /// `writes` are the file's later writes into the table (`table_writes`).
    pub(super) fn keyed_values(&self, ctor: &SyntaxNode, writes: &TableWrites, k: &T) -> Option<T> {
        let open = mentions_any(k);
        let members = members_of(&non_nil(k.clone()));
        let lits: Vec<&str> =
            members.iter().filter_map(|m| if let T::Str(s, _) = m { Some(s.as_str()) } else { None }).collect();
        if !open && !members.iter().all(|m| is(m, "string") || matches!(m, T::Str(..))) {
            return None;
        }
        let only_lits = !open && lits.len() == members.len();
        let mut vals = Vec::new();
        for f in ctor.children() {
            let Some(v) = f.children().last() else { continue };
            let field = match f.kind() {
                FIELD_NAMED => f
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string()),
                FIELD_INDEXED => {
                    f.first_child().and_then(|k2| crate::util::unquote(&self.text[k2.text_range()]).map(str::to_string))
                }
                FIELD_POS => None,
                _ => continue,
            };
            let take = match &field {
                Some(n) => open || !only_lits || lits.contains(&n.as_str()),
                None => open,
            };
            if take {
                vals.push(field_doc_type(self.text, &f).unwrap_or_else(|| self.expr_type(&v)));
            }
        }
        for (wk, v) in writes {
            let take = match wk {
                Some(Key::Name(n)) => open || !only_lits || lits.contains(&n.as_str()),
                // A number key only for an `any` read; a computed one may be any name.
                Some(Key::Index(w)) => open || numeric(w).is_none(),
                None => true,
            };
            if take {
                vals.push(v.clone());
            }
        }
        (!vals.is_empty()).then(|| union(vals))
    }

    /// The key and value types of a table constructor's fields (`nil` for `{}`).
    pub(super) fn constructor_kv(&self, ctor: &SyntaxNode) -> (T, T) {
        let mut keys = Vec::new();
        let mut vals = Vec::new();
        for f in ctor.children() {
            let Some(v) = f.children().last() else { continue };
            match f.kind() {
                FIELD_POS => keys.push(name("integer")),
                FIELD_NAMED => keys.push(name("string")),
                FIELD_INDEXED => keys.push(f.first_child().map_or_else(unknown, |k| widen(&self.expr_type(&k)))),
                _ => continue,
            }
            vals.push(self.expr_type(&v));
        }
        if keys.is_empty() {
            return (name("nil"), name("nil"));
        }
        (union(keys), union(vals))
    }

    /// `Callback<string>` of `---@alias Callback<T> fun(): T`: `fun(): string`.
    pub(super) fn generic_alias(&self, t: &T) -> Option<T> {
        let T::Generic(n, args) = t else { return None };
        let gens = self.alias_generics.get(n)?;
        let body = self.aliases.get(n)?;
        let map: HashMap<String, T> = gens.iter().cloned().zip(args.iter().cloned()).collect();
        Some(subst(body, &map, gens, false))
    }

    /// The function body a name or expression refers to, in this file.
    /// Whether what a call returns comes from a doc (`---@return`, the
    /// library, another file's documented function, a `fun()` type), not from
    /// the body of an undocumented function of this file.
    pub(super) fn documented_call(&self, call: &SyntaxNode) -> bool {
        let Some(callee) = call.first_child() else { return false };
        let body = if call.kind() == METHOD_CALL_EXPR {
            crate::api::method_name(call).and_then(|m| self.method_body(&callee, m.text()))
        } else {
            self.function_body(&callee)
        };
        let Some(body) = body else { return true };
        // The statement the function's doc sits on: `function f()`, `local
        // function f()`, `local f = function()`, `t.f = function()`.
        let stat = body
            .ancestors()
            .skip(1)
            .find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT | FIELD_NAMED));
        stat.is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Return { .. })))
    }

    pub(super) fn function_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        match e.kind() {
            FUNCTION_EXPR => e.children().find(|c| c.kind() == FUNC_BODY),
            PAREN_EXPR => self.function_body(&e.first_child()?),
            NAME_EXPR => {
                let tok = e.first_token()?;
                match self.ref_at(tok.text_range())?.target {
                    Target::Decl(d) => {
                        let decl = &self.names.decls[d];
                        let dt = crate::util::token_at(&self.root, decl.range.start())?;
                        match decl.kind {
                            // `local function f`.
                            DeclKind::LocalFunction => dt
                                .parent_ancestors()
                                .find(|a| matches!(a.kind(), LOCAL_FUNCTION_STAT | FUNCTION_STAT))?
                                .children()
                                .find(|c| c.kind() == FUNC_BODY),
                            DeclKind::Local => {
                                let f = decl.function?;
                                let fe = self.root.covering_element(f);
                                let fe = fe.as_node()?.ancestors().find(|a| a.kind() == FUNCTION_EXPR)?;
                                fe.children().find(|c| c.kind() == FUNC_BODY)
                            }
                            _ => None,
                        }
                    }
                    // `function n()` in the file.
                    Target::Global => self.file_functions().get(tok.text()).cloned(),
                }
            }
            // `C.f(...)` on `function C.f()` / `function C:f()` of this file.
            INDEX_EXPR => {
                let key: String = self.text[e.text_range()].split_whitespace().collect();
                self.file_functions()
                    .get(&key)
                    .cloned()
                    .or_else(|| self.member_body(e))
                    .or_else(|| self.local_member_body(e))
            }
            _ => None,
        }
    }

    /// `t.f` on a local table never assigned again, whose only write of `f`
    /// is a function: in its constructor (`local t = { f = function() end }`)
    /// or `t.f = function() end`.
    pub(super) fn local_member_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let Target::Decl(d) = self.ref_at(object.first_token()?.text_range())?.target else { return None };
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            return None;
        }
        let mut values: Vec<Option<SyntaxNode>> = Vec::new();
        if let Some(table) = self.local_value(&object).filter(|t| t.kind() == TABLE_EXPR) {
            for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                if f.children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .is_some_and(|n| n.text() == field.text())
                {
                    values.push(f.children().last());
                }
            }
        }
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(var) =
                crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| n.parent())
            else {
                continue;
            };
            if var.kind() != INDEX_EXPR
                || var.parent().is_none_or(|l| l.kind() != VAR_LIST)
                || crate::lint::field_name(&var).is_none_or(|f| f.text() != field.text())
            {
                continue;
            }
            let i = var.parent().and_then(|l| l.children().position(|c| c == var)).unwrap_or(0);
            values.push(
                var.parent()
                    .and_then(|l| l.parent())
                    .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
                    .and_then(|l| l.children().nth(i)),
            );
        }
        match values.as_slice() {
            [Some(f)] if f.kind() == FUNCTION_EXPR => f.children().find(|c| c.kind() == FUNC_BODY),
            // `{ f = f }` with `local function f`.
            [Some(f)] if f.kind() == NAME_EXPR => self.function_body(f),
            _ => None,
        }
    }

    /// A function's `---@return` types, else the union of its `return`
    /// statements by position.
    pub(super) fn body_returns(&self, body: &SyntaxNode) -> Vec<T> {
        let key = body.text_range();
        if let Some(known) = self.bodies.borrow().get(&key) {
            if known.is_none() {
                self.met_open(&MemoKey::Body(key));
            }
            return known.clone().unwrap_or_else(|| vec![unknown()]);
        }
        self.bodies.borrow_mut().insert(key, None);
        let (k, saved) = self.open_memo(MemoKey::Body(key));
        let d = self.depth.get();
        let t = if d >= MAX_DEPTH {
            self.guess();
            vec![unknown()]
        } else {
            self.depth.set(d + 1);
            let t = self.body_returns_inner(body);
            self.depth.set(d);
            t
        };
        if self.exhausted.get() {
            self.bodies.borrow_mut().remove(&key);
        } else {
            self.bodies.borrow_mut().insert(key, Some(t.clone()));
        }
        self.close_memo(&MemoKey::Body(key), k, saved);
        t
    }

    pub(super) fn body_returns_inner(&self, body: &SyntaxNode) -> Vec<T> {
        let holder = body.parent();
        let stat = holder.as_ref().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h.clone()),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        if let Some(stat) = stat {
            let rets: Vec<T> = stat_tags(self.text, &stat)
                .into_iter()
                .filter_map(|t| match t {
                    Tag::Return { rets, .. } => Some(rets),
                    _ => None,
                })
                .flatten()
                .map(|r| if matches!(r.ty, T::Dots) { unknown() } else { r.ty })
                .collect();
            if !rets.is_empty() {
                return rets;
            }
        }
        let mut cols: Vec<Vec<T>> = Vec::new();
        let mut empties: Vec<bool> = Vec::new();
        let mut returns = 0;
        for r in body.descendants().filter(|n| n.kind() == RETURN_STAT) {
            // Only the function's own returns.
            if r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                continue;
            }
            returns += 1;
            // `---@type A` above `return {}`.
            if let Some(Tag::Type { tys }) =
                stat_tags(self.text, &r).into_iter().find(|t| matches!(t, Tag::Type { .. }))
            {
                for (i, t) in tys.into_iter().enumerate() {
                    if cols.len() <= i {
                        cols.push(if returns > 1 { vec![name("nil")] } else { Vec::new() });
                    }
                    cols[i].push(t);
                }
                continue;
            }
            let values: Vec<SyntaxNode> =
                r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
            let last = values.last().cloned();
            let n = match last.as_ref().map(|v| v.kind()) {
                Some(CALL_EXPR | METHOD_CALL_EXPR) => {
                    values.len() - 1 + last.as_ref().map_or(0, |v| self.call_returns(v).len()).max(1)
                }
                _ => values.len(),
            };
            for i in 0..n.max(cols.len()) {
                if cols.len() <= i {
                    // Earlier returns gave nothing here.
                    cols.push(if returns > 1 { vec![name("nil")] } else { Vec::new() });
                }
                // An undefined global adds nothing (LuaLS: an empty node), but
                // `unknown` when nothing else but nil comes back.
                if values.get(i).is_some_and(|v| self.empty_value(v)) {
                    if empties.len() <= i {
                        empties.resize(i + 1, false);
                    }
                    empties[i] = true;
                    continue;
                }
                let t = if i < n { self.value_at(&values, i) } else { name("nil") };
                cols[i].push(t);
            }
        }
        for (i, col) in cols.iter_mut().enumerate() {
            if empties.get(i) == Some(&true) && col.iter().all(|t| is(t, "nil")) {
                col.insert(0, unknown());
            }
        }
        cols.into_iter().map(union).collect()
    }
}
