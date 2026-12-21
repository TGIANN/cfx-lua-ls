//! What a condition or a statement does to the types that flow past it:
//! type tests, field effects, branches, `return` / `error` leaving a block.

use super::*;

impl<'a> Infer<'a> {
    /// `type(x) == 'string'` (either side): the type named.
    /// `type(x)` compared with the string `lit`: that string.
    pub(super) fn type_test(&self, call: &SyntaxNode, lit: &SyntaxNode, d: usize) -> Option<String> {
        if call.kind() != CALL_EXPR || self.builtin(&call.first_child()?) != "type" {
            return None;
        }
        let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        let is_d = arg.kind() == NAME_EXPR
            && arg.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d));
        if !is_d || lit.kind() != LITERAL_EXPR {
            return None;
        }
        crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string)
    }

    /// `not x and x`: both that `x` is nil and that it is set.
    pub(super) fn contradicts(&self, cond: &SyntaxNode, d: usize) -> bool {
        let mut c = cond.clone();
        while c.kind() == PAREN_EXPR
            && let Some(i) = c.first_child()
        {
            c = i;
        }
        if c.kind() != BINARY_EXPR
            || !c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| t.kind() == AND_KW)
        {
            return false;
        }
        let sides: Vec<Option<bool>> = c.children().map(|k| self.checks(&k, d)).collect();
        sides.contains(&Some(true)) && sides.contains(&Some(false))
    }

    /// `obj.type == 'a'` (`truth`: the condition held) where exactly one class
    /// of `obj`'s type has a `type` field taking `'a'`: that class, or not it
    /// (LuaLS keeps it when the field takes other values too).
    pub(super) fn field_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        match cond.kind() {
            PAREN_EXPR => return self.field_effect(&cond.first_child()?, d, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => {
                return self.field_effect(&cond.first_child()?, d, !truth);
            }
            INDEX_EXPR if self.ts_strict.get() => return self.field_truth_effect(cond, d, truth),
            BINARY_EXPR => {}
            _ => return None,
        }
        let mut kids = cond.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let op = cond
            .children_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
            .kind();
        if op == AND_KW {
            return if truth {
                self.field_effect(&l, d, true).or_else(|| self.field_effect(&r, d, true))
            } else {
                None
            };
        }
        if !matches!(op, EQ2 | NEQ) {
            return None;
        }
        let (field, lit) = if l.kind() == LITERAL_EXPR { (r, l) } else { (l, r) };
        let lit = literal_type(&lit)?;
        if field.kind() != INDEX_EXPR {
            return None;
        }
        let object = field.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        if object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) != Some(Target::Decl(d)) {
            return None;
        }
        let key = field.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).last()?;
        let mut hits = Vec::new();
        for m in members_of(&self.decl_type(d)).iter().flat_map(|m| members_of(&self.expand(m))) {
            let T::Name(c) = &m else { continue };
            let Some(f) = self.class_def(c).and_then(|def| def.fields.iter().find(|f| f.name == key.text()).cloned())
            else {
                continue;
            };
            let vals = members_of(&self.expand(&f.ty));
            if vals.contains(&lit) {
                hits.push((m.clone(), vals.len() > 1));
            }
        }
        let [(class, in_union)] = hits.as_slice() else { return None };
        if (op == EQ2) == truth {
            Some(Effect::Narrow(class.clone()))
        } else {
            (!in_union).then(|| Effect::Drop(class.clone()))
        }
    }

    /// `if obj.show then` (`cfx.strict`, as TypeScript narrows on a truthy
    /// discriminant): the classes of `obj`'s type whose `show` can be truthy
    /// (`truth`) or falsy; the one class left, or the one class ruled out.
    /// Every class must declare the field.
    pub(super) fn field_truth_effect(&self, field: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let object = field.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        if object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) != Some(Target::Decl(d)) {
            return None;
        }
        let key = crate::lint::field_name(field)?;
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let members: Vec<T> = members_of(&self.decl_type(d))
            .iter()
            .flat_map(|m| members_of(&self.expand(m)))
            .filter(|m| !is(m, "nil"))
            .collect();
        if members.len() < 2 {
            return None;
        }
        for m in members {
            let T::Name(c) = &m else { return None };
            let f = self.class_def(c)?.fields.iter().find(|f| f.name == key.text()).cloned()?;
            let vals = members_of(&self.expand(&f.ty));
            let falsy = |v: &T| {
                matches!(v, T::Bool(false)) || is(v, "nil") || is(v, "boolean") || is(v, "any") || is(v, "unknown")
            };
            let fits = if truth {
                vals.iter().any(|v| !matches!(v, T::Bool(false)) && !is(v, "nil"))
            } else {
                vals.iter().any(falsy)
            };
            if fits { kept.push(m) } else { dropped.push(m) }
        }
        match (kept.as_slice(), dropped.as_slice()) {
            ([one], [_, ..]) => Some(Effect::Narrow(one.clone())),
            ([_, _, ..], [one]) => Some(Effect::Drop(one.clone())),
            _ => None,
        }
    }

    pub(super) fn type_check(&self, cond: &SyntaxNode, d: usize) -> Option<T> {
        if cond.kind() == PAREN_EXPR {
            return self.type_check(&cond.first_child()?, d);
        }
        if cond.kind() == NAME_EXPR {
            return self.type_check(&self.condition_alias(cond, d)?, d);
        }
        if cond.kind() != BINARY_EXPR {
            return None;
        }
        let mut kids = cond.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let op = cond
            .children_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
            .kind();
        // `x ~= nil and type(x) == 'number'`: both sides hold.
        if op == AND_KW {
            return self.type_check(&l, d).or_else(|| self.type_check(&r, d));
        }
        // `type(x) == 'integer' or type(x) == 'boolean'`: either.
        if op == OR_KW {
            return Some(union(vec![self.type_check(&l, d)?, self.type_check(&r, d)?]));
        }
        if op != EQ2 {
            return None;
        }
        let is_d = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR
                && n.first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d))
        };
        // `x == 1`: the literal (LuaLS narrows to its name; a union of literals,
        // `'a'|'b'|'c'`, keeps the one tested, see `Effect::Narrow`).
        for (a, b) in [(&l, &r), (&r, &l)] {
            if is_d(a)
                && let Some(t) = literal_type(b)
            {
                return Some(t);
            }
        }
        let side = |call: &SyntaxNode, lit: &SyntaxNode| -> Option<T> {
            // `local tp = type(x)`, then `tp == 'integer'`.
            let call = if call.kind() == NAME_EXPR { self.local_value(call)? } else { call.clone() };
            let call = &call;
            if call.kind() != CALL_EXPR || self.builtin(&call.first_child()?) != "type" {
                return None;
            }
            let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
            let is_d = arg.kind() == NAME_EXPR
                && arg
                    .first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d));
            if !is_d {
                return None;
            }
            crate::util::unquote(&self.text[lit.text_range()]).map(name)
        };
        side(&l, &r).or_else(|| side(&r, &l))
    }

    /// What a `type(x)` test, or a comparison of `x` with a literal, having the
    /// value `truth` says of local `d`: `Narrow` (`type(x) ~= 'string'` false,
    /// `x ~= 'a'` false), `Exclude` (`type(x) == 'table'` false, `x == 'a'`
    /// false: `'a'|'b'` is `'b'`); `nil` tests are left to `checks`.
    pub(super) fn type_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        // Both sides hold: what each says, in turn.
        let both = |a: Option<Effect>, b: Option<Effect>| match (a, b) {
            (Some(a), Some(b)) => Some(Effect::Then(vec![a, b])),
            (a, b) => a.or(b),
        };
        match cond.kind() {
            PAREN_EXPR => self.type_effect(&cond.first_child()?, d, truth),
            NAME_EXPR => match self.condition_alias(cond, d) {
                Some(a) => self.type_effect(&a, d, truth),
                None => self.sibling_effect(cond, d, truth),
            },
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => {
                self.type_effect(&cond.first_child()?, d, !truth)
            }
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
                    .kind();
                // `err == nil` / `err ~= nil`: as `not err` / `err` for a
                // sibling whose values are never `false`.
                if matches!(op, EQ2 | NEQ) {
                    let nil = |n: &SyntaxNode| {
                        n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| t.kind() == NIL_KW)
                    };
                    let other = if nil(&r) {
                        Some(&l)
                    } else if nil(&l) {
                        Some(&r)
                    } else {
                        None
                    };
                    if let Some(o) = other.filter(|o| o.kind() == NAME_EXPR)
                        && let Some(f) = self.sibling_effect_nil(o, d, (op == NEQ) == truth)
                    {
                        return Some(f);
                    }
                }
                // Both sides true, or both false: what each says, a nil test
                // included (`not x or x == ''` false: set, and not `''`).
                let sides = |v: bool| {
                    let (a, b) = (self.type_effect(&l, d, v), self.type_effect(&r, d, v));
                    if a.is_none() && b.is_none() {
                        return None;
                    }
                    let nil = |s: &SyntaxNode| (self.checks(s, d) == Some(v)).then(|| self.guard(s, d));
                    both(a.or_else(|| nil(&l)), b.or_else(|| nil(&r)))
                };
                match op {
                    AND_KW if truth => sides(true),
                    OR_KW if !truth => sides(false),
                    // `x == 'a' or x == K` true: one side held, each says x is set.
                    OR_KW => match (self.type_effect(&l, d, true)?, self.type_effect(&r, d, true)?) {
                        (a @ (Effect::Narrow(_) | Effect::Truthy), b @ (Effect::Narrow(_) | Effect::Truthy)) => {
                            Some(Effect::Any(vec![a, b]))
                        }
                        _ => None,
                    },
                    EQ2 | NEQ => {
                        let is_d = |n: &SyntaxNode| {
                            n.kind() == NAME_EXPR
                                && n.first_token()
                                    .and_then(|t| self.ref_at(t.text_range()))
                                    .is_some_and(|r| r.target == Target::Decl(d))
                        };
                        if let Some(lit) =
                            [(&l, &r), (&r, &l)].into_iter().find(|(a, _)| is_d(a)).and_then(|(_, b)| literal_type(b))
                        {
                            return Some(if (op == EQ2) == truth { Effect::Narrow(lit) } else { Effect::Exclude(lit) });
                        }
                        // `x == K` true, with `K` never nil or false: x is set (only
                        // that way round: `x ~= K` says nothing of x being nil).
                        if (op == EQ2) == truth
                            && [(&l, &r), (&r, &l)]
                                .into_iter()
                                .any(|(a, b)| is_d(a) && !is_d(b) && self.surely_truthy(b))
                        {
                            return Some(Effect::Truthy);
                        }
                        let lit = self.type_name_test(&l, &r, d).or_else(|| self.type_name_test(&r, &l, d))?;
                        if lit == "nil" {
                            return None;
                        }
                        Some(if (op == EQ2) == truth {
                            Effect::Narrow(name(&lit))
                        } else {
                            Effect::Exclude(name(&lit))
                        })
                    }
                    _ => None,
                }
            }
            CALL_EXPR => self.guard_effect(cond, d, truth),
            _ => None,
        }
    }

    /// `isNumber(x)` with `local function isNumber(v) return type(v) ==
    /// 'number' and v == v end`: what the function's one `return` says of
    /// the parameter `x` is given as, said of `x` (a type guard).
    pub(super) fn guard_effect(&self, call: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let depth = self.depth.get();
        if depth >= MAX_DEPTH {
            self.guess();
            return None;
        }
        let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
        let k = args.iter().position(|a| {
            a.kind() == NAME_EXPR
                && a.first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d))
        })?;
        let callee = call.first_child()?;
        // A declared predicate (`TypeGuard<T>`): `T` when true, nothing when
        // false (EmmyLua narrows only the true branch).
        if let Some(r) = self.callee_info(&callee).and_then(|c| c.rets.into_iter().next())
            && let Some((i, t)) = self.predicate(&r)
        {
            return (i == k && truth).then_some(Effect::Narrow(t));
        }
        // A function of another file: the guard its summary holds.
        let Some(body) = self.function_body(&callee) else {
            let key = format!("{} guard", ext_call_key(self.text, self.names, call)?);
            let g = self.ext_funs_at(&callee, &key, None)?;
            let p = g.first()?.params.first()?;
            return (truth && p.name.parse::<usize>().ok()? == k).then(|| p.ty.clone().map(Effect::Narrow)).flatten();
        };
        let stats: Vec<SyntaxNode> = body.children().find(|c| c.kind() == BLOCK)?.children().collect();
        let [ret] = stats.as_slice() else { return None };
        let values: Vec<SyntaxNode> =
            ret.children().find(|c| c.kind() == EXPR_LIST).filter(|_| ret.kind() == RETURN_STAT)?.children().collect();
        let [e] = values.as_slice() else { return None };
        let param =
            body.children().find(|c| c.kind() == PARAM_LIST)?.children().filter(|p| p.kind() == PARAM).nth(k)?;
        let pd = self.decl_at(param.first_token().filter(|t| t.kind() == NAME)?.text_range())?;
        self.depth.set(depth + 1);
        let effect = self.type_effect(e, pd, truth);
        self.depth.set(depth);
        // Only what holds of any value: a type, truthiness.
        effect.filter(|f| {
            matches!(
                f,
                Effect::Narrow(_)
                    | Effect::Exclude(_)
                    | Effect::Truthy
                    | Effect::NonNil
                    | Effect::Then(_)
                    | Effect::Any(_)
            )
        })
    }

    /// The type of the value a `typeof x` names: a local of the file's top
    /// level (its doc type, else its value's), else a global. None when unknown.
    pub(super) fn value_type_by_name(&self, x: &str) -> Option<T> {
        let block = self.root.children().find(|c| c.kind() == BLOCK)?;
        for stat in block.children().filter(|s| matches!(s.kind(), LOCAL_STAT | LOCAL_FUNCTION_STAT)) {
            // `local function f()`: its signature.
            if stat.kind() == LOCAL_FUNCTION_STAT {
                if stat
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == NAME)
                    .is_some_and(|t| t.text() == x)
                {
                    return self.body_fun(&stat.children().find(|c| c.kind() == FUNC_BODY)?);
                }
                continue;
            }
            let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
            let Some(i) = names.iter().position(|n| self.text[n.text_range()].split_whitespace().next() == Some(x))
            else {
                continue;
            };
            if let Some(t) = match crate::luacats::own(&stat_tags(self.text, &stat)) {
                Some(crate::luacats::Own::Type(tys)) => tys.get(i).cloned(),
                Some(crate::luacats::Own::Class(c)) if i == 0 => Some(name(c)),
                _ => None,
            } && !is(&t, "const")
                && !matches!(&t, T::Generic(n, a) if n == crate::luacats::OP_TYPEOF && a.first().is_some_and(|p| matches!(p, T::Name(p) if p.split('.').next() == Some(x))))
            {
                return Some(t);
            }
            let value = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
            let shape = self.value_shape(&value, 0);
            // A table no code assigns again, built in steps: the fields the
            // file writes on it by name too (`M.x = v`, `function M.f()`,
            // `function M:m()`), as its own reads see them.
            return match (shape, self.decl_at(names[i].first_token()?.text_range())) {
                (Some(T::Table(fields)), Some(d))
                    if value.kind() == TABLE_EXPR && !self.written_decls().contains(&d) =>
                {
                    let mut fields = self.written_fields(d, fields);
                    // Keys the code cannot name (`M[k] = v`, a metatable):
                    // any other key reads as `any`.
                    if self.keys_unnamed(d) {
                        fields.push(crate::luacats::TableField {
                            key: Key::Index(name("string")),
                            ty: name("any"),
                            optional: false,
                        });
                    }
                    Some(T::Table(fields))
                }
                (shape, _) => shape,
            };
        }
        // `function F()` of this file: its signature.
        if let Some(body) = self.file_functions().get(x) {
            return self.body_fun(body);
        }
        // A global this file writes: its value; another file's: its type there.
        let write = self
            .names
            .refs
            .iter()
            .find(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == x);
        let e = write.and_then(|w| crate::util::token_at(&self.root, w.range.start())).and_then(|t| t.parent());
        match e.and_then(|e| self.write_value(&e)) {
            Some(value) => self.value_shape(&value, 0),
            None => Some(self.global_type(x)).filter(|t| !has_unknown(t)),
        }
    }

    /// Whether code may give local table `d` keys no name shows: a computed
    /// write (`M[k] = v`, `self[k] = v` in `function M:m()`), or `M` given to
    /// a call other than `KEY_SAFE_CALLS` (`setmetatable`, `rawset`, a mixin).
    pub(super) fn keys_unnamed(&self, d: usize) -> bool {
        self.names.refs.iter().filter(|r| r.target == Target::Decl(d)).any(|r| {
            let Some(user) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else {
                return false;
            };
            if user.kind() == FUNC_NAME {
                return self.self_keys(&user).is_none();
            }
            let Some(at) = user.parent() else { return false };
            match at.kind() {
                INDEX_EXPR => {
                    at.first_child().as_ref() == Some(&user)
                        && at.parent().is_some_and(|p| p.kind() == VAR_LIST)
                        && crate::lint::field_name(&at).is_none()
                }
                ARG_LIST => !self.arg_keeps_keys(&user, &at),
                _ => false,
            }
        })
    }

    /// Whether a table given as argument `arg` of the call `list` belongs to
    /// keeps its keys: `KEY_SAFE_CALLS`, and the metatable of
    /// `setmetatable(obj, M)` (only `obj` gets one); not a local of that name.
    pub(super) fn arg_keeps_keys(&self, arg: &SyntaxNode, list: &SyntaxNode) -> bool {
        let Some(callee) = list.parent().and_then(|c| c.first_child()) else { return false };
        if callee
            .first_token()
            .and_then(|t| self.ref_at(t.text_range()))
            .is_some_and(|r| matches!(r.target, Target::Decl(_)))
        {
            return false;
        }
        let name = self.builtin(&callee);
        KEY_SAFE_CALLS.contains(&&*name) || (name == "setmetatable" && list.first_child().as_ref() != Some(arg))
    }

    /// The keys `function M:m()` (`fname`) writes on `self` by name; None
    /// when it may give it others (`self[k] = v`, `self` passed on, returned
    /// or stored). Empty for `function M.f()` and for `function M.sub:m()`,
    /// whose `self` is `M.sub`.
    pub(super) fn self_keys(&self, fname: &SyntaxNode) -> Option<Vec<String>> {
        if fname.children_with_tokens().filter(|e| e.kind() == NAME).count() != 2 {
            return Some(Vec::new());
        }
        let Some(colon) = fname.children_with_tokens().find(|e| e.kind() == COLON) else { return Some(Vec::new()) };
        let Some(me) =
            self.names.decls.iter().position(|d| d.kind == DeclKind::SelfParam && d.range == colon.text_range())
        else {
            return Some(Vec::new());
        };
        let mut keys = Vec::new();
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(me)) {
            let user = crate::util::token_at(&self.root, r.range.start())?.parent()?;
            let at = user.parent()?;
            match at.kind() {
                INDEX_EXPR if at.first_child().as_ref() == Some(&user) => {
                    if at.parent().is_some_and(|p| p.kind() == VAR_LIST) {
                        keys.push(crate::lint::field_name(&at)?.text().to_string());
                    }
                }
                METHOD_CALL_EXPR if at.first_child().as_ref() == Some(&user) => {}
                ARG_LIST if self.arg_keeps_keys(&user, &at) => {}
                _ => return None,
            }
        }
        Some(keys)
    }

    /// `fields` (a local table's constructor), then each field the file writes
    /// on local `d` by name, first write kept: `function M.f()` / `M:m()` as
    /// its signature (a method takes `self` first), `M.x = v` as `v`'s type.
    pub(super) fn written_fields(
        &self,
        d: usize,
        mut fields: Vec<crate::luacats::TableField>,
    ) -> Vec<crate::luacats::TableField> {
        let mut writes: Vec<(TextSize, String, SyntaxNode)> = self
            .name_field_writes()
            .iter()
            .filter(|(k, _)| !k.is_empty())
            .flat_map(|(k, ws)| {
                ws.iter()
                    .filter(|(r, _)| self.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d)))
                    .map(move |(_, n)| (n.text_range().start(), k.clone(), n.clone()))
            })
            .collect();
        writes.sort_by_key(|(at, ..)| *at);
        for (_, key, node) in writes {
            if fields.iter().any(|f| matches!(&f.key, Key::Name(k) if *k == key)) {
                continue;
            }
            let ty = if node.kind() == FUNC_NAME {
                let method = node.children_with_tokens().any(|e| e.kind() == COLON);
                let body = node.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_BODY));
                match body.and_then(|b| self.body_fun(&b)) {
                    Some(T::Fun(mut f)) if method => {
                        f.params.insert(
                            0,
                            crate::luacats::FunParam { name: "self".to_string(), ty: None, optional: false },
                        );
                        Some(T::Fun(f))
                    }
                    t => t,
                }
            } else {
                let list = node.parent();
                let i = list.as_ref().and_then(|l| l.children().position(|c| c == node));
                let value = list
                    .and_then(|l| l.parent())
                    .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
                    .and_then(|e| e.children().nth(i?));
                value.and_then(|v| self.value_shape(&v, 1)).map(|t| widen_deep(&t))
            };
            fields.push(crate::luacats::TableField {
                key: Key::Name(key),
                ty: ty.unwrap_or_else(unknown),
                optional: false,
            });
        }
        fields
    }

    /// A function's signature as a `fun(...)` type, from its docs or inline
    /// types (None for a generic one).
    pub(super) fn body_fun(&self, body: &SyntaxNode) -> Option<T> {
        let info = self.body_info(body);
        if !info.generics.is_empty() {
            return None;
        }
        let names = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .map(|t| t.text().to_string())
                    .collect()
            })
            .unwrap_or_else(Vec::new);
        let params = names
            .into_iter()
            .zip(info.params)
            .map(|(n, ty)| crate::luacats::FunParam { optional: matches!(ty, Some(T::Optional(_))), name: n, ty })
            .collect();
        let rets = info.rets.into_iter().map(|ty| crate::luacats::FunRet { ty, name: None, optional: false }).collect();
        Some(T::Fun(Box::new(FunType { params, rets, is_async: false })))
    }

    /// `v as const`: a table constructor as a shape of `readonly` fields that
    /// keep their literal types (`{ kind = 'car' }` is `{ readonly kind: 'car' }`),
    /// a list as a tuple; any other value as the engine types it.
    pub(super) fn const_shape(&self, v: &SyntaxNode, depth: usize) -> T {
        let v = unwrap_value(v.clone());
        if v.kind() != TABLE_EXPR || depth > 8 {
            return const_literal(&v).unwrap_or_else(|| self.expr_type_inner(&v));
        }
        let fields: Vec<SyntaxNode> = v.children().collect();
        if !fields.is_empty() && fields.iter().all(|f| f.kind() == FIELD_POS) {
            return T::Tuple(
                fields.iter().filter_map(|f| f.first_child()).map(|x| self.const_shape(&x, depth + 1)).collect(),
            );
        }
        let mut out = Vec::new();
        let mut pos = 0;
        for f in &fields {
            let Some(key) = const_key(f, &mut pos) else { continue };
            let Some(value) = f.children().last() else { continue };
            out.push(crate::luacats::TableField {
                key,
                ty: readonly(self.const_shape(&value, depth + 1)),
                optional: false,
            });
        }
        T::Table(out)
    }

    /// A value's type as `typeof` gives it: a table constructor as its shape
    /// (field values widened, `{ n = 5 }` is `{ n: integer }`), anything else
    /// as the engine types it.
    pub(super) fn value_shape(&self, v: &SyntaxNode, depth: usize) -> Option<T> {
        // `as const` keeps its literals.
        if cast_after(v).is_some() {
            return Some(self.expr_type(v)).filter(|t| !has_unknown(t));
        }
        // A function, or a name of a local one (`{ add = add }`): its
        // signature.
        if matches!(v.kind(), FUNCTION_EXPR | NAME_EXPR)
            && let Some(t) = self.function_body(v).and_then(|b| self.body_fun(&b))
        {
            return Some(t);
        }
        if v.kind() != TABLE_EXPR || depth > 8 {
            let t = self.expr_type(v);
            // `true` / `false` as `boolean`, as the literals of a mutable field.
            let t = if is(&t, "true") || is(&t, "false") { name("boolean") } else { t };
            return Some(t).filter(|t| !has_unknown(t));
        }
        let mut fields = Vec::new();
        for f in v.children().filter(|f| f.kind() == FIELD_NAMED) {
            let Some(key) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else {
                continue;
            };
            let Some(value) = f.children().last() else { continue };
            let ty = self.value_shape(&value, depth + 1).map_or_else(unknown, |t| widen_deep(&t));
            fields.push(crate::luacats::TableField { key: Key::Name(key.text().to_string()), ty, optional: false });
        }
        Some(T::Table(fields))
    }

    /// The parameter a return type says something of, and its type:
    /// `TypeGuard<T>` (EmmyLua's, of the first parameter).
    pub(super) fn predicate(&self, r: &T) -> Option<(usize, T)> {
        match r {
            T::Generic(n, args) if n == "TypeGuard" && self.is_type_op(n) => Some((0, args.first()?.clone())),
            _ => None,
        }
    }

    /// `type(x)` (or a local holding it) compared with a string: that string.
    pub(super) fn type_name_test(&self, call: &SyntaxNode, lit: &SyntaxNode, d: usize) -> Option<String> {
        let call = if call.kind() == NAME_EXPR { self.local_value(call)? } else { call.clone() };
        if lit.kind() != LITERAL_EXPR {
            return None;
        }
        self.type_test(&call, lit, d)
    }

    /// `if c then x = f(); if not x then return end else ... end` where no
    /// condition tests `x`: what each branch that goes on past the `if` leaves
    /// at its end (its statements' effects in order), together; a branch that
    /// returns, breaks or raises adds nothing, a missing `else` the type before
    /// the `if`. None when no branch does anything to `x`, or `x` is an upvalue.
    pub(super) fn branches_effect(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        // An upvalue's type on entry leaves out what its own function writes:
        // only a local of the function the `if` is in.
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        if crate::util::token_at(&self.root, self.names.decls[d].range.start())
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
            != home
        {
            return None;
        }
        let conds: Vec<SyntaxNode> = std::iter::once(s.first_child()?)
            .chain(s.children().filter(|c| c.kind() == ELSEIF_CLAUSE).filter_map(|c| c.first_child()))
            .collect();
        if conds.iter().any(|c| {
            self.checks(c, d).is_some()
                || self.type_effect(c, d, true).is_some()
                || self.field_effect(c, d, true).is_some()
        }) {
            return None;
        }
        let blocks: Vec<SyntaxNode> = std::iter::once(s.children().find(|c| c.kind() == BLOCK)?)
            .chain(
                s.children()
                    .filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE))
                    .filter_map(|c| c.children().find(|b| b.kind() == BLOCK)),
            )
            .collect();
        let has_else = s.children().any(|c| c.kind() == ELSE_CLAUSE);
        let mut any = false;
        let mut kept: Vec<Effect> = Vec::new();
        for block in &blocks {
            let stats: Vec<SyntaxNode> = block.children().collect();
            let leaves = stats.last().is_some_and(|l| {
                matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                    || l.kind() == CALL_STAT
                        && l.first_child()
                            .and_then(|c| c.first_child())
                            .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
            });
            // Casts are left out: a cast in a branch may name a local of the
            // branch that hides `x`.
            let effects: Vec<Effect> = stats.iter().filter_map(|st| self.stat_effect(st, d)).collect();
            any |= !effects.is_empty();
            if !leaves {
                kept.push(Effect::Then(effects));
            }
        }
        if !has_else {
            kept.push(Effect::Then(Vec::new()));
        }
        (any && !kept.is_empty()).then_some(Effect::Any(kept))
    }

    /// What a condition tells of local `d` where it held (`truth`) or did
    /// not: a type or field test, a truthiness test (`x`, `not x`, `x ~=
    /// nil`); None when it tells nothing.
    pub(super) fn cond_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        if let Some(f) = self.type_effect(cond, d, truth).or_else(|| self.field_effect(cond, d, truth)) {
            return Some(f);
        }
        match (self.checks(cond, d)?, truth) {
            // Held: `x` / `x ~= nil` set it; not held: `not x` / `x == nil` did.
            (true, true) | (false, false) => Some(self.guard(cond, d)),
            // `x` alone not held: falsy.
            (true, false) if cond.kind() == NAME_EXPR && self.condition_alias(cond, d).is_none() => Some(Effect::Falsy),
            _ => None,
        }
    }

    /// `if` / `elseif` / `else` with a branch that never falls through, or
    /// with branches that write `d`: after it, one of the branches that fall
    /// through ran, each entered with the conditions before it not held and
    /// its own held, then its own statements (`if name then ... else return
    /// end` leaves `name` set, `if ok then err = 'x' else err = 'y' end` the
    /// two writes). `writes`: the branches write `d`, followed only for a
    /// local of the function the `if` is in.
    pub(super) fn falling_branches_effect(&self, s: &SyntaxNode, d: usize, writes: bool) -> Option<Effect> {
        let leaves = |block: &SyntaxNode| {
            block.children().last().is_some_and(|l| {
                matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                    || l.kind() == CALL_STAT
                        && l.first_child()
                            .and_then(|c| c.first_child())
                            .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
            })
        };
        let block_of = |c: &SyntaxNode| c.children().find(|b| b.kind() == BLOCK);
        // (condition, block) of `if` and each `elseif`, then the `else` block.
        let mut arms: Vec<(SyntaxNode, SyntaxNode)> = vec![(s.first_child()?, block_of(s)?)];
        for c in s.children().filter(|c| c.kind() == ELSEIF_CLAUSE) {
            arms.push((c.first_child()?, block_of(&c)?));
        }
        let else_block = s.children().find(|c| c.kind() == ELSE_CLAUSE).and_then(|c| block_of(&c));
        if !writes && !arms.iter().map(|(_, b)| b).chain(else_block.as_ref()).any(leaves) {
            return None;
        }
        // Conditions that say nothing of `d`: `branches_effect`.
        if !arms.iter().any(|(c, _)| self.cond_effect(c, d, true).is_some() || self.cond_effect(c, d, false).is_some())
        {
            return None;
        }
        // What a branch's statements do, as `branches_effect` takes them:
        // only for a local of the function the `if` is in.
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        let own = crate::util::token_at(&self.root, self.names.decls[d].range.start())
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
            == home;
        if writes && !own {
            return None;
        }
        let inner = |block: &SyntaxNode| -> Vec<Effect> {
            if own { block.children().filter_map(|st| self.stat_effect(&st, d)).collect() } else { Vec::new() }
        };
        let mut kept = Vec::new();
        let mut before: Vec<Effect> = Vec::new();
        for (cond, block) in &arms {
            if !leaves(block) {
                let mut steps = before.clone();
                steps.extend(self.cond_effect(cond, d, true));
                steps.extend(inner(block));
                kept.push(Effect::Then(steps));
            }
            before.extend(self.cond_effect(cond, d, false));
        }
        match &else_block {
            Some(block) if leaves(block) => {}
            Some(block) => {
                before.extend(inner(block));
                kept.push(Effect::Then(before));
            }
            None => kept.push(Effect::Then(before)),
        }
        (!kept.is_empty()).then_some(Effect::Any(kept))
    }

    /// What `if cond then <block> end` with a `block` that never falls
    /// through tells of local `d` after it: Some(None) when nothing, None when
    /// the block falls through.
    pub(super) fn leaving_effect(&self, cond: &SyntaxNode, block: &SyntaxNode, d: usize) -> Option<Option<Effect>> {
        let last = block.children().last()?;
        let jumps = matches!(last.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT);
        let stops = last.kind() == CALL_STAT
            && last
                .first_child()
                .and_then(|c| c.first_child())
                .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"));
        if !jumps && !stops {
            return None;
        }
        if let Some(f) = self.type_effect(cond, d, false).or_else(|| self.field_effect(cond, d, false)) {
            return Some(Some(f));
        }
        match self.checks(cond, d) {
            Some(false) => Some(Some(self.guard(cond, d))),
            Some(true) if jumps && cond.kind() == NAME_EXPR && self.condition_alias(cond, d).is_none() => {
                Some(Some(Effect::Falsy))
            }
            _ => Some(None),
        }
    }

    /// What statement `s` does to local `d` (see [`Effect`]).
    pub(super) fn stat_effect(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        let r = s.text_range();
        let from = self.names.refs.partition_point(|x| x.range.start() < r.start());
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        let writes: Vec<&crate::names::NameRef> = self.names.refs[from..]
            .iter()
            .take_while(|x| x.range.end() <= r.end())
            .filter(|x| x.target == Target::Decl(d) && x.access == Access::Write)
            // A write inside a function defined here runs later, if at all.
            .filter(|x| {
                crate::util::token_at(&self.root, x.range.start())
                    .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
                    == home
            })
            .collect();
        let declares = self.names.decls[d].range;
        // `local function f`: the function; nothing before it can set `f`.
        if s.kind() == LOCAL_FUNCTION_STAT && r.contains_range(declares) {
            return Some(Effect::Set(self.decl_type(d)));
        }
        if s.kind() == LOCAL_STAT && r.contains_range(declares) {
            // `local x` with no value and no type: nothing is known yet.
            if s.children().all(|c| c.kind() != EXPR_LIST)
                && !stat_tags(self.text, s).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            {
                return Some(Effect::Set(name(UNSET)));
            }
            return Some(Effect::Set(self.decl_type(d)));
        }
        // A local with a declared type (`---@type Sh[]?`, `local s: Sh[]?`).
        let typed = self.names.decls[d].kind == DeclKind::Local
            && self.decl_stat(d).is_some_and(|st| {
                stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            });
        let value_of = |w: &crate::names::NameRef| {
            let e = crate::util::token_at(&self.root, w.range.start()).and_then(|t| t.parent())?;
            // Given a table constructor (`shares = {}`): the declared type
            // without nil, as LuaLS keeps it, not the constructor's `table`.
            if typed && self.write_value(&e).is_some_and(|v| v.kind() == TABLE_EXPR) {
                let want = self.decl_type(d);
                if !has_unknown(&want) {
                    return Some(non_nil(want));
                }
            }
            let t = self.assigned_value(&e)?;
            // `x = false` leaves `false`, not `boolean`: `if x then` after it
            // does not run (as in LuaLS, which still shows `x = true` as `boolean`).
            if is(&t, "boolean") && self.write_value(&e).as_ref().and_then(literal_type) == Some(T::Bool(false)) {
                return Some(T::Bool(false));
            }
            Some(t)
        };
        match s.kind() {
            // `do ... end` runs straight through: its statements in turn (not when a
            // `goto` may skip some of them).
            DO_STAT if !s.descendants().any(|n| matches!(n.kind(), GOTO_STAT | LABEL_STAT)) => {
                let block = s.children().find(|c| c.kind() == BLOCK)?;
                let effects: Vec<Effect> = block.children().filter_map(|st| self.stat_effect(&st, d)).collect();
                (!effects.is_empty()).then_some(Effect::Then(effects))
            }
            FUNCTION_STAT if !writes.is_empty() => Some(Effect::Set(name("function"))),
            ASSIGN_STAT => {
                // The last write of the statement is what stays.
                let w = writes.last()?;
                Some(value_of(w).map_or_else(|| Effect::Set(unknown()), Effect::Set))
            }
            IF_STAT => {
                let cond = s.first_child()?;
                let then = s.children().find(|c| c.kind() == BLOCK)?;
                let simple = !s.children().any(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE));
                // `else` without writes to it: after the `if`, only the else ran.
                let plain_else = !s.children().any(|c| c.kind() == ELSEIF_CLAUSE) && writes.is_empty();
                // The branch never falls through: it returns, breaks, or stops
                // the script (`error()`).
                let then_leaves = then.children().last().is_some_and(|l| {
                    matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                        || l.kind() == CALL_STAT
                            && l.first_child()
                                .and_then(|c| c.first_child())
                                .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
                });
                // `if c1 then return elseif c2 then return end` with no `else`:
                // after it, as after `if c1 then return end if c2 then return end`.
                if !simple
                    && writes.is_empty()
                    && !s.children().any(|c| c.kind() == ELSE_CLAUSE)
                    && let Some(steps) = std::iter::once(Some(s.clone()))
                        .chain(s.children().filter(|c| c.kind() == ELSEIF_CLAUSE).map(Some))
                        .map(|clause| {
                            let clause = clause?;
                            let block = clause.children().find(|c| c.kind() == BLOCK)?;
                            self.leaving_effect(&clause.first_child()?, &block, d)
                        })
                        .collect::<Option<Vec<_>>>()
                {
                    return Some(Effect::Then(steps.into_iter().flatten().collect()));
                }
                // `if type(x) ~= 'string' then return end`: a string after it
                // (`if not name then error() end`: `key` of `local name, key = f()`).
                if simple
                    && writes.is_empty()
                    && then_leaves
                    && let Some(f) = self.type_effect(&cond, d, false)
                {
                    return Some(f);
                }
                // `if sh.kind == 'circle' then return end`: not the circle after it.
                if simple
                    && writes.is_empty()
                    && then_leaves
                    && let Some(f) = self.field_effect(&cond, d, false)
                {
                    return Some(f);
                }
                // `if type(x) == 'string' then x = joaat(x) end`: the branch ends with
                // its last write (a statement of the branch itself, not a nested one).
                if simple
                    && let Some(last) = writes.last()
                    && writes.iter().all(|w| {
                        crate::util::token_at(&self.root, w.range.start())
                            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT))
                            .and_then(|a| a.parent())
                            .as_ref()
                            == Some(&then)
                    })
                    && let Some(f) = self.type_effect(&cond, d, false)
                    && let Some(v) = value_of(last)
                {
                    return Some(Effect::Either(Box::new(f), vec![v]));
                }
                // Every write in the branch that saw nil: the other branches saw it
                // set and leave it so (`if x == nil then x = f() elseif x > 3 then ... end`).
                let fills_then = !writes.is_empty() && writes.iter().all(|w| then.text_range().contains_range(w.range));
                if (simple || plain_else || fills_then) && self.checks(&cond, d) == Some(false) {
                    let last = then.children().last();
                    let leaves = last.as_ref().is_some_and(|l| {
                        matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                            || l.kind() == CALL_STAT
                                && l.first_child()
                                    .and_then(|c| c.first_child())
                                    .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
                    });
                    if leaves {
                        return Some(self.guard(&cond, d));
                    }
                    if fills_then {
                        // `if not x then x = f(); if not x then return end end`: what
                        // the branch's own statements after its last write say.
                        let last = writes.last().and_then(|w| {
                            crate::util::token_at(&self.root, w.range.start())?
                                .parent_ancestors()
                                .find(|a| a.kind() == ASSIGN_STAT)
                        });
                        if let Some(last) = last.filter(|a| a.parent().as_ref() == Some(&then))
                            && let Some(mut t) = writes.last().and_then(|w| value_of(w))
                        {
                            for st in last.siblings(rowan::Direction::Next).skip(1) {
                                match self.stat_effect(&st, d) {
                                    Some(Effect::Set(x)) => t = x,
                                    Some(e) => t = self.apply_effect(t, e),
                                    None => {}
                                }
                            }
                            return Some(Effect::Fill(vec![t]));
                        }
                        // The last write sits in a nested block (`if c then x = a else x = b
                        // end`): filled when the branch's statements, run from nil, leave
                        // no nil.
                        let mut t = name("nil");
                        for st in then.children() {
                            match self.stat_effect(&st, d) {
                                Some(Effect::Set(x)) => t = x,
                                Some(e) => t = self.apply_effect(t, e),
                                None => {}
                            }
                        }
                        if !nil_able(&t) && !is(&t, UNSET) {
                            return Some(Effect::Fill(vec![t]));
                        }
                    }
                }
                // `if x then ... else x = V end`, `if not x then x = V else ... end`:
                // set either way, by the branch where it was nil writing it last.
                if let Some(else_block) = s
                    .children()
                    .find(|c| c.kind() == ELSE_CLAUSE)
                    .and_then(|e| e.children().find(|c| c.kind() == BLOCK))
                    && !s.children().any(|c| c.kind() == ELSEIF_CLAUSE)
                    && !writes.is_empty()
                    && let Some(filled) = match self.checks(&cond, d) {
                        Some(true) => Some(&else_block),
                        Some(false) => Some(&then),
                        None => None,
                    }
                    && writes.iter().all(|w| {
                        crate::util::token_at(&self.root, w.range.start())
                            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT))
                            .and_then(|a| a.parent())
                            .as_ref()
                            == Some(filled)
                    })
                {
                    return Some(Effect::Fill(writes.iter().filter_map(|w| value_of(w)).collect()));
                }
                // `if t then return end` with `t` itself: falsy after it. Not
                // through `local v = t and t.x` (`v` false leaves `t` open).
                let joined = |c: &SyntaxNode| {
                    let mut c = c.clone();
                    while c.kind() == PAREN_EXPR
                        && let Some(inner) = c.first_child()
                    {
                        c = inner;
                    }
                    c.kind() == BINARY_EXPR
                        && c.children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .any(|t| matches!(t.kind(), AND_KW | OR_KW))
                };
                if simple
                    && writes.is_empty()
                    && cond.kind() == NAME_EXPR
                    && self.checks(&cond, d) == Some(true)
                    && !self.condition_alias(&cond, d).is_some_and(|a| joined(&a))
                    && then.children().last().is_some_and(|l| matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT))
                {
                    return Some(Effect::Falsy);
                }
                // `x ~= nil` / `x == nil` (a truthiness test keeps `T?`).
                let mut c = cond.clone();
                while c.kind() == PAREN_EXPR
                    && let Some(inner) = c.first_child()
                {
                    c = inner;
                }
                let nil_compare = c.kind() == BINARY_EXPR
                    && c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), EQ2 | NEQ))
                    && c.children()
                        .any(|k| k.kind() == LITERAL_EXPR && k.first_token().is_some_and(|t| t.kind() == NIL_KW))
                    && self.checks(&c, d).is_some();
                if writes.is_empty() && nil_compare {
                    return Some(Effect::Split);
                }
                if let Some(f) = self.falling_branches_effect(s, d, !writes.is_empty()) {
                    return Some(f);
                }
                if let Some(f) = self.branches_effect(s, d) {
                    return Some(f);
                }
                (!writes.is_empty()).then(|| Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()))
            }
            CALL_STAT => {
                let call = s.first_child()?;
                let callee = call.first_child()?;
                if self.builtin(&callee) == "assert"
                    && let Some(a) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child())
                {
                    // `assert(type(x) == 'string')` first: it is a check of x too.
                    if let Some(t) = self.type_check(&a, d) {
                        return Some(Effect::Narrow(t));
                    }
                    if self.checks(&a, d) == Some(true) {
                        return Some(self.guard(&a, d));
                    }
                    // `assert(name)`: `key` of `local name, key = f()` too.
                    if let Some(f) = self.type_effect(&a, d, true) {
                        return Some(f);
                    }
                }
                None
            }
            // `while x == nil do ... end`: the loop ends when its condition is
            // false (no `break` in it, writes of nil only).
            WHILE_STAT
                if s.first_child().is_some_and(|c| self.checks(&c, d) == Some(false))
                    && !s.descendants().any(|n| n.kind() == BREAK_STAT)
                    && writes.iter().all(|w| value_of(w).is_some_and(|v| is(&v, "nil"))) =>
            {
                Some(self.guard(&s.first_child()?, d))
            }
            // `while not name do name, key = f() end` after `local name, key =
            // f()`: the loop only runs the declaration's call again, so when it
            // ends the pairing holds as after the declaration.
            WHILE_STAT
                if !s.descendants().any(|n| matches!(n.kind(), BREAK_STAT | GOTO_STAT))
                    && !writes.is_empty()
                    && self.reruns_declaration(s, d, &writes)
                    && let Some(f) = s.first_child().and_then(|c| self.type_effect(&c, d, false)) =>
            {
                Some(Effect::Then(vec![Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()), f]))
            }
            // `while not x do x = f() end`, `repeat x = f() until x`: what the
            // loop writes, then set (no `break`, every value written known).
            WHILE_STAT | REPEAT_STAT
                if !s.descendants().any(|n| n.kind() == BREAK_STAT)
                    && !writes.is_empty()
                    && writes.iter().all(|w| value_of(w).is_some()) =>
            {
                let cond = if s.kind() == WHILE_STAT { s.first_child()? } else { s.children().last()? };
                let wanted = if s.kind() == WHILE_STAT { Some(false) } else { Some(true) };
                if cond.kind() == BLOCK || self.checks(&cond, d) != wanted {
                    return Some(Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()));
                }
                Some(Effect::Then(vec![
                    Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()),
                    self.guard(&cond, d),
                ]))
            }
            _ => (!writes.is_empty()).then(|| Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect())),
        }
    }
}
