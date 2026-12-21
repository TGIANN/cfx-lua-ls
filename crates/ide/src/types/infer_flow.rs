//! A name's type where it is read: the writes that reach it, the tests that
//! narrow it (`if x`, `type(x) == ...`, `#t`, index tests, guards) and casts.

use super::*;

impl<'a> Infer<'a> {
    /// A local read at `e`: the last write before it in the same or an
    /// enclosing block, narrowed by the checks around it (`if x then`,
    /// `x and x.y`, `if not x then return end`, `assert(x)`) and widened by
    /// writes inside earlier branches. Loops and closures are not followed back.
    pub(super) fn read_type(&self, e: &SyntaxNode, d: usize) -> T {
        let mut effects: Vec<Effect> = Vec::new();
        let mut node = e.clone();
        // The read is in a function nested in the one declaring the local:
        // the outermost such function.
        let mut closure = false;
        let mut outer: Option<TextRange> = None;
        // The base is the declaration's value (not a later write's).
        let mut from_decl = true;
        let base = 'walk: loop {
            let Some(parent) = node.parent() else { break self.decl_type(d) };
            match parent.kind() {
                BLOCK => {
                    for c in [self.cast_of(&node, d), self.detached_cast(&node, d)].into_iter().flatten() {
                        effects.push(c);
                    }
                    if let Some(last) = node.prev_sibling() {
                        let (set, more) = match self.scan_back(last, d) {
                            Ok(scan) => scan,
                            Err(partial) => {
                                effects.extend(partial);
                                break 'walk self.decl_type(d);
                            }
                        };
                        effects.extend(more);
                        if let Some((t, declared)) = set {
                            from_decl = declared;
                            break 'walk t;
                        }
                    }
                    let Some(owner) = parent.parent() else { break self.decl_type(d) };
                    match owner.kind() {
                        IF_STAT | ELSEIF_CLAUSE if owner.first_child().is_some_and(|c| self.contradicts(&c, d)) => {
                            effects.push(Effect::Never)
                        }
                        IF_STAT | ELSEIF_CLAUSE
                            if let Some(f) = owner.first_child().and_then(|c| self.field_effect(&c, d, true)) =>
                        {
                            effects.push(f)
                        }
                        ELSE_CLAUSE
                            if let Some(i) =
                                owner.parent().filter(|i| !i.children().any(|c| c.kind() == ELSEIF_CLAUSE))
                                && let Some(f) = i.first_child().and_then(|c| self.field_effect(&c, d, false)) =>
                        {
                            effects.push(f)
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT
                            if let Some(t) = owner.first_child().and_then(|c| self.type_check(&c, d)) =>
                        {
                            effects.push(Effect::Narrow(t))
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT
                            if let Some(f) = owner.first_child().and_then(|c| self.type_effect(&c, d, true)) =>
                        {
                            effects.push(f)
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT
                            if let Some(c) = owner.first_child().filter(|c| self.checks(c, d) == Some(true)) =>
                        {
                            effects.push(self.guard(&c, d))
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT
                            if let Some(f) = owner.first_child().and_then(|c| self.falsy_when(&c, d, true)) =>
                        {
                            effects.push(f)
                        }
                        ELSE_CLAUSE => {
                            let conds: Vec<SyntaxNode> = owner
                                .parent()
                                .into_iter()
                                .flat_map(|i| {
                                    std::iter::once(i.first_child()).chain(
                                        i.children().filter(|c| c.kind() == ELSEIF_CLAUSE).map(|c| c.first_child()),
                                    )
                                })
                                .flatten()
                                .collect();
                            effects.extend(self.all_false(&conds, d));
                        }
                        FUNC_BODY
                            if self.names.decls[d].range.start() >= owner.text_range().start()
                                && owner.text_range().contains_range(self.names.decls[d].range) =>
                        {
                            break self.decl_type(d);
                        }
                        FUNC_BODY => {
                            closure = true;
                            outer = Some(owner.text_range());
                        }
                        SOURCE_FILE => break self.decl_type(d),
                        _ => {}
                    }
                }
                BINARY_EXPR => {
                    let op = parent
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .find(|t| matches!(t.kind(), AND_KW | OR_KW))
                        .map(|t| t.kind());
                    let left = parent.first_child();
                    // `if n ---@cast n table and n.type` (the cast on its own line
                    // between the operands).
                    if left.as_ref() != Some(&node) {
                        let lines: Vec<(TextSize, &str)> = parent
                            .children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .filter(|t| t.kind() == COMMENT && t.text_range().end() <= node.text_range().start())
                            .filter_map(|t| {
                                self.text[t.text_range()]
                                    .strip_prefix("--")
                                    .map(|rest| (t.text_range().start() + TextSize::from(2), rest))
                            })
                            .collect();
                        if lines.iter().any(|(_, l)| l.contains("@cast"))
                            && let Some(c) = self
                                .cast_in(crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect(), d)
                        {
                            effects.push(c);
                        }
                    }
                    if left.as_ref() != Some(&node)
                        && let Some(l) = left
                    {
                        match (op, self.checks(&l, d)) {
                            // `sh.kind == 'circle' and sh.radius`, `d.show and d.seconds`.
                            (Some(AND_KW), _) if let Some(f) = self.field_effect(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.field_effect(&l, d, false) => effects.push(f),
                            // `type(x) == 'string' and joaat(x) or x`: the `and` side always
                            // truthy, the `or` side runs only when its test was false.
                            (Some(OR_KW), _) if let Some(f) = self.and_test_false(&l, d) => effects.push(f),
                            // `type(x) == 'string' and x`.
                            (Some(AND_KW), _) if let Some(t) = self.type_check(&l, d) => {
                                effects.push(Effect::Narrow(t))
                            }
                            // `type(x) ~= 'table' or #x`.
                            (Some(OR_KW), _)
                                if let Some(f) =
                                    self.type_effect(&l, d, false).filter(|f| matches!(f, Effect::Narrow(_))) =>
                            {
                                effects.push(f)
                            }
                            // `not ok or not res or res.x` (`cfx.strict`): what the test
                            // says beyond nil too (`ok` of `pcall` leaves no error text).
                            (Some(AND_KW), Some(true)) | (Some(OR_KW), Some(false)) => {
                                let g = self.guard(&l, d);
                                match self.type_effect(&l, d, op == Some(AND_KW)).filter(|_| self.ts_strict.get()) {
                                    Some(f) => effects.push(Effect::Then(vec![g, f])),
                                    None => effects.push(g),
                                }
                            }
                            // `not x and x`, `x or x`.
                            (Some(AND_KW), _) if let Some(f) = self.falsy_when(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.falsy_when(&l, d, false) => effects.push(f),
                            // `err == nil and v.x`, `k == 'a' and ...`: one way only.
                            (Some(AND_KW), _) if let Some(f) = self.type_effect(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.type_effect(&l, d, false) => effects.push(f),
                            _ => {}
                        }
                    }
                }
                // In an `elseif` (its condition or block) the conditions before it were false.
                ELSEIF_CLAUSE => {
                    let earlier = parent.parent().into_iter().flat_map(|i| {
                        let before = parent.text_range().start();
                        std::iter::once(i.first_child()).chain(
                            i.children()
                                .filter(move |c| c.kind() == ELSEIF_CLAUSE && c.text_range().start() < before)
                                .map(|c| c.first_child()),
                        )
                    });
                    let earlier: Vec<SyntaxNode> = earlier.flatten().collect();
                    effects.extend(self.all_false(&earlier, d));
                }
                FUNC_BODY if parent.text_range().contains_range(self.names.decls[d].range) => break self.decl_type(d),
                _ => {}
            }
            node = parent;
        };
        // In a closure, a local declared without a value is what its first
        // write in the declaring function gives (LuaLS).
        let base = if closure && is(&base, UNSET) { self.first_write(d) } else { base };
        // `local x = false`: narrowed as the literal (`x and x.y` leaves
        // nothing, as LuaLS), shown as `boolean`.
        let false_init = from_decl && self.false_init(d);
        let base = if false_init { T::Bool(false) } else { base };
        // A closure runs later: it also sees what other functions write
        // (`local pos = 0`, `pos = GetEntityCoords(ped)` in a handler) and
        // what its own function writes after it.
        // With `cfx.strict` only: LuaLS shows the closure the first value.
        let base = match outer.filter(|_| self.ts_strict.get()) {
            // `any` takes in the rest (`nil|any` is `any`).
            Some(at) => match self.unseen_writes(d, at) {
                Some(w) if mentions_any(&w) => name("any"),
                Some(w) => union(vec![base, w]),
                None => base,
            },
            None => base,
        };
        let mut t = base;
        for x in effects.into_iter().rev() {
            t = self.apply_effect(t, x);
        }
        if false_init {
            t = union(
                members_of(&t).into_iter().map(|m| if m == T::Bool(false) { name("boolean") } else { m }).collect(),
            );
        }
        if is(&t, UNSET) { unknown() } else { t }
    }

    /// `local x = false`: the declaration of local `d` gives it the literal.
    pub(super) fn false_init(&self, d: usize) -> bool {
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return false;
        }
        let Some(stat) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let locals: Vec<TextRange> = stat
            .children()
            .filter(|c| c.kind() == LOCAL_NAME)
            .filter_map(|c| c.first_token())
            .map(|t| t.text_range())
            .collect();
        let Some(i) = locals.iter().position(|r| *r == decl.range) else { return false };
        stat.children()
            .find(|c| c.kind() == EXPR_LIST)
            .and_then(|l| l.children().nth(i))
            .is_some_and(|v| v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == FALSE_KW))
            && stat_tags(self.text, &stat).iter().all(|t| !matches!(t, Tag::Type { .. } | Tag::Class { .. }))
    }

    /// Local type `t` after effect `x` (see [`Effect`]).
    pub(super) fn apply_effect(&self, t: T, x: Effect) -> T {
        match x {
            // `x ~= nil` on a bare nil: no value gets there, as `truthy`.
            Effect::NonNil if is(&t, "nil") => unknown(),
            Effect::NonNil => non_nil(t),
            Effect::Truthy => truthy(t),
            Effect::Falsy => falsy(t, false),
            Effect::Nil => falsy(t, true),
            Effect::Also(v) => union(std::iter::once(t).chain(v).filter(|t| !is(t, UNSET)).collect()),
            Effect::Drop(c) => {
                let parts: Vec<T> =
                    members_of(&t).iter().flat_map(|m| members_of(&self.expand(m))).filter(|m| *m != c).collect();
                if parts.is_empty() { t } else { union(parts) }
            }
            Effect::Split => match t {
                T::Optional(inner) => {
                    union(members_of(&inner).into_iter().chain(std::iter::once(name("nil"))).collect())
                }
                // `local x` with nothing in it: the `== nil` branch is nil, the
                // other has nothing left (LuaLS: `unknown|nil`).
                t if is(&t, UNSET) => T::Union(vec![unknown(), name("nil")]),
                t => t,
            },
            Effect::Never => unknown(),
            Effect::Then(xs) => xs.into_iter().fold(t, |t, x| self.apply_effect(t, x)),
            Effect::Any(xs) => {
                let all: Vec<T> = xs.into_iter().map(|x| self.apply_effect(t.clone(), x)).collect();
                // A `local x` no branch set counts for nothing next to one a
                // branch set, as `Also` leaves it out.
                if all.iter().any(|t| !is(t, UNSET)) {
                    union(all.into_iter().filter(|t| !is(t, UNSET)).collect())
                } else {
                    union(all)
                }
            }
            Effect::Fill(v) => union(std::iter::once(non_nil(t)).chain(v).filter(|t| !is(t, UNSET)).collect()),
            // `x == 'a' or x == 'b'` on `'a'|'b'|'c'`: the literals tested; a
            // member that is no literal (`string`) stays as it is.
            Effect::Narrow(n) if members_of(&n).iter().all(|l| matches!(l, T::Str(..) | T::Int(_) | T::Bool(_))) => {
                let lits = members_of(&n);
                let parts = members_of(&non_nil(t.clone()));
                let kept: Vec<T> = parts
                    .into_iter()
                    .filter(|m| match m {
                        T::Str(..) | T::Int(_) | T::Bool(_) => lits.contains(m),
                        _ => lits.iter().any(|l| {
                            type_kind(l).is_some_and(|k| {
                                type_kind(m) == Some(k) || (k == "integer" && type_kind(m) == Some("number"))
                            })
                        }),
                    })
                    .collect();
                if kept.is_empty() { union(lits.iter().map(widen).collect()) } else { union(kept) }
            }
            // `type(x) == 'table' or type(x) == 'string'`: each test keeps its own.
            Effect::Narrow(T::Union(ns)) => {
                union(ns.into_iter().map(|n| self.apply_effect(t.clone(), Effect::Narrow(n))).collect())
            }
            Effect::Narrow(n) => {
                // The members of the known type that the check keeps.
                let fits = |m: &T| {
                    let kind = match m {
                        T::Fun(_) => Some("function"),
                        T::Str(..) => Some("string"),
                        T::Bool(_) => Some("boolean"),
                        T::Int(_) => Some("integer"),
                        T::Table(_) | T::Array(_) | T::Tuple(_) => Some("table"),
                        T::Generic(g, _) if g == "table" => Some("table"),
                        // A `---@class` value is a table: `type(x) == 'table'` keeps it.
                        T::Name(c) if self.table_class(c) => Some("table"),
                        _ => None,
                    };
                    *m == n
                        || is(&n, "number") && numeric(m).is_some()
                        || kind.is_some_and(|k| is(&n, k) || (k == "integer" && is(&n, "number")))
                };
                let parts: Vec<T> = match non_nil(t.clone()) {
                    T::Union(ps) => ps,
                    m => vec![m],
                };
                let parts = self.open_aliases(parts);
                let kept: Vec<T> = parts.into_iter().filter(fits).collect();
                if kept.is_empty() { n } else { union(kept) }
            }
            Effect::Within(vals) => {
                let vals = self.open_aliases(members_of(&vals));
                let kinds: Vec<&str> = vals.iter().filter_map(|v| self.value_kind(v)).collect();
                // A value of no known kind may be any member.
                if kinds.len() < vals.len() {
                    return t;
                }
                let nil = vals.iter().any(|v| is(v, "nil"));
                let parts = self.open_aliases(members_of(&non_nil(t.clone())));
                let count = parts.len();
                // A member of no known kind stays: it may be any of the values.
                let kept: Vec<T> =
                    parts.into_iter().filter(|m| self.value_kind(m).is_none_or(|k| kinds.contains(&k))).collect();
                if (kept.len() == count && (nil || !nil_able(&t))) || kept.is_empty() && !nil {
                    return t;
                }
                union(kept.into_iter().chain(nil.then(|| name("nil"))).collect())
            }
            Effect::Exclude(n) => {
                // The members surely of the type tested go (`integer` with `number`).
                let gone = |m: &T| {
                    *m == n
                        || type_kind(m).is_some_and(|k| is(&n, k) || (k == "integer" && is(&n, "number")))
                        || is(&n, "table") && matches!(m, T::Name(c) if self.table_class(c))
                        || is(&n, "number") && numeric(m).is_some()
                };
                let parts: Vec<T> = match t.clone() {
                    T::Union(ps) => ps,
                    T::Optional(inner) => members_of(&inner).into_iter().chain(std::iter::once(name("nil"))).collect(),
                    m => vec![m],
                };
                let parts = self.open_aliases(parts);
                let count = parts.len();
                let kept: Vec<T> = parts.into_iter().filter(|m| !gone(m)).collect();
                if kept.len() == count {
                    return t;
                }
                match kept.is_empty() {
                    // `'a'|'b'` after `x == 'a' or x == 'b'` was false: nothing is
                    // left (TypeScript's `never`), as `Effect::Never`.
                    true if matches!(n, T::Str(..) | T::Int(_) | T::Bool(_)) => unknown(),
                    true => t,
                    false => union(kept),
                }
            }
            Effect::Cast(ops) => {
                let mut t = t;
                for (op, c) in ops {
                    t = match op {
                        '+' => union(vec![t, c]),
                        '?' => match t {
                            T::Optional(_) => t,
                            t => T::Optional(Box::new(t)),
                        },
                        '-' => {
                            let gone = |p: &T| *p == c;
                            match t {
                                T::Optional(inner) if is(&c, "nil") => *inner,
                                T::Union(parts) => union(parts.into_iter().filter(|p| !gone(p)).collect()),
                                t => t,
                            }
                        }
                        _ => c,
                    };
                }
                t
            }
            Effect::Set(t) => t,
            Effect::Either(f, v) => {
                union(std::iter::once(self.apply_effect(t, *f)).chain(v).filter(|t| !is(t, UNSET)).collect())
            }
        }
    }

    /// The value of the first write to local `d` when it is in the function
    /// that declares `d`, else unknown.
    /// What the writes to `d` a closure at `at` cannot follow give: those in
    /// another function than the declaring one, and those of the declaring
    /// function after the closure (none inside it). None for a local with a
    /// declared type, or a parameter.
    pub(super) fn unseen_writes(&self, d: usize, at: TextRange) -> Option<T> {
        // `local items ---@type Item[]`: the declared type holds everywhere.
        let declared = self.names.decls[d].kind != DeclKind::Local
            || self.decl_stat(d).is_some_and(|st| {
                stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            });
        if declared {
            return None;
        }
        // Still being widened: what it holds is not known yet.
        if let Some(&(_, l)) = self.widening.borrow().iter().find(|(w, _)| *w == d) {
            self.guess();
            self.low.set(self.low.get().min(l));
            return None;
        }
        self.widening.borrow_mut().push((d, self.level.get()));
        let found = self.unseen_writes_inner(d, at);
        self.widening.borrow_mut().retain(|(w, _)| *w != d);
        found
    }

    pub(super) fn unseen_writes_inner(&self, d: usize, at: TextRange) -> Option<T> {
        let home = |pos: TextSize| {
            crate::util::token_at(&self.root, pos)
                .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
                .map(|b| b.text_range())
        };
        let decl_home = home(self.names.decls[d].range.start());
        let mut found = Vec::new();
        for w in self.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            if at.contains_range(w.range) || (home(w.range.start()) == decl_home && w.range.start() < at.start()) {
                continue;
            }
            let v = crate::util::token_at(&self.root, w.range.start())
                .and_then(|t| t.parent())
                .and_then(|e| if e.kind() == FUNC_NAME { Some(name("function")) } else { self.assigned_value(&e) })
                .unwrap_or_else(unknown);
            // A value not typed adds nothing known (it would make every use
            // `unknown`).
            if !has_unknown(&v) {
                found.push(v);
            }
        }
        (!found.is_empty()).then(|| union(found))
    }

    pub(super) fn first_write(&self, d: usize) -> T {
        let decl = self.names.decls[d].range;
        let home = |at: TextSize| {
            crate::util::token_at(&self.root, at).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
        };
        let Some(w) = self.names.refs.iter().find(|r| r.target == Target::Decl(d) && r.access == Access::Write) else {
            return unknown();
        };
        if home(w.range.start()) != home(decl.start()) {
            return unknown();
        }
        crate::util::token_at(&self.root, w.range.start())
            .and_then(|t| t.parent())
            // `function f() end` sets it too.
            .and_then(|e| if e.kind() == FUNC_NAME { Some(name("function")) } else { self.assigned_value(&e) })
            .unwrap_or_else(unknown)
    }

    /// Whether `cond` being true means local `d` is set (`Some(true)`: `x`,
    /// `x ~= nil`, `x and ...`) or nil (`Some(false)`: `not x`, `x == nil`).
    pub(super) fn checks(&self, cond: &SyntaxNode, d: usize) -> Option<bool> {
        let is_d = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR
                && n.first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d))
        };
        match cond.kind() {
            PAREN_EXPR => self.checks(&cond.first_child()?, d),
            NAME_EXPR if is_d(cond) => Some(true),
            NAME_EXPR => self.checks(&self.condition_alias(cond, d)?, d),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => {
                self.checks(&cond.first_child()?, d).map(|b| !b)
            }
            // `x?.f` / `x?:m()` true: `x` is set (as `x and x.f`).
            INDEX_EXPR | METHOD_CALL_EXPR if cond.children_with_tokens().any(|c| c.kind() == QUESTION) => {
                self.checks(&cond.first_child()?, d).filter(|&b| b)
            }
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
                    .kind();
                let nil_side = |a: &SyntaxNode, b: &SyntaxNode| {
                    is_d(a) && b.kind() == LITERAL_EXPR && b.first_token().is_some_and(|t| t.kind() == NIL_KW)
                };
                match op {
                    AND_KW => match (self.checks(&l, d), self.checks(&r, d)) {
                        (Some(true), _) | (_, Some(true)) => Some(true),
                        (Some(false), Some(false)) => Some(false),
                        _ => None,
                    },
                    // `not x or ...` false: every side is false. `type(x) == 'a' or type(x) == 'b'`: x is set.
                    OR_KW => match (self.checks(&l, d), self.checks(&r, d)) {
                        (Some(false), _) | (_, Some(false)) => Some(false),
                        (Some(true), Some(true)) => Some(true),
                        _ => None,
                    },
                    NEQ if nil_side(&l, &r) || nil_side(&r, &l) => Some(true),
                    EQ2 if nil_side(&l, &r) || nil_side(&r, &l) => Some(false),
                    // `type(x) == 'table'` true, `type(x) ~= 'table'` false: x is set.
                    EQ2 | NEQ if let Some(lit) = self.type_test(&l, &r, d).or_else(|| self.type_test(&r, &l, d)) => {
                        Some((op == EQ2) != (lit == "nil"))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// An index that may find nothing and no earlier condition of the
    /// function rules out (see `index_tested`): a map read with
    /// `cfx.noUncheckedIndexedAccess`, a first row with `cfx.strict`.
    pub(super) fn index_may_miss(&self, e: &SyntaxNode) -> bool {
        (self.unchecked_index.get() && self.map_read(e) && !self.index_tested(e, TextSize::from(0), false))
            || self.rows_index(e)
    }

    /// Whether code of `e`'s function between `from` and `e` tests the index
    /// `e`: its same text in a condition or an `and` / `or` / `assert` /
    /// `not`, or written (`map[k] = map[k] or {}`); with `list`, also the
    /// length of the indexed name or a call given it (`#rows == 0`,
    /// `next(rows)`, `table.empty(rows)`), or a local holding that length
    /// (`local n = #rows` ... `if n == 0`). Code outside the range is skipped.
    pub(super) fn index_tested(&self, e: &SyntaxNode, from: TextSize, list: bool) -> bool {
        let Some(object) = e.first_child() else { return false };
        let me: String = self.text[e.text_range()].split_whitespace().collect();
        let name = self.text[object.text_range()].trim();
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).unwrap_or_else(|| self.root.clone());
        let (start, end) = (home.text_range().start().max(from), e.text_range().start());
        // The list's own local (`rows`), not another of the same name.
        let target = |c: &SyntaxNode| c.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target);
        let list_target = (object.kind() == NAME_EXPR).then(|| target(&object)).flatten();
        let same = |c: &SyntaxNode| match list_target {
            Some(t) => c.kind() == NAME_EXPR && target(c) == Some(t),
            None => self.text[c.text_range()].trim() == name,
        };
        // `value`: a length (`#rows`, `n` of `local n = #rows`), a test only
        // in a comparison (`#rows == 0`, `(#rows) > 0`), guarded from there.
        let guarded = |n: &SyntaxNode, value: bool| {
            let top = if value {
                match self
                    .length_value(n)
                    .parent()
                    .filter(|p| p.kind() == BINARY_EXPR && has_op(p, &[EQ2, NEQ, LT, LTEQ, GT, GTEQ]))
                {
                    Some(cmp) => cmp,
                    None => return false,
                }
            } else {
                n.clone()
            };
            top.ancestors().take_while(|a| a != &home).any(|a| {
                let p = a.parent();
                let cond = p.as_ref().is_some_and(|p| match p.kind() {
                    IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => p.first_child().as_ref() == Some(&a),
                    // `repeat ... until cond`: the condition comes last.
                    REPEAT_STAT => p.last_child().as_ref() == Some(&a),
                    _ => false,
                });
                let joined = a.kind() == BINARY_EXPR && has_op(&a, &[AND_KW, OR_KW]);
                let not = a.kind() == UNARY_EXPR && a.first_token().is_some_and(|t| t.kind() == NOT_KW);
                let assert = a.kind() == CALL_EXPR && a.first_child().is_some_and(|c| self.builtin(&c) == "assert");
                // The index itself written (`map[k] = map[k] or {}`).
                let written = &a == n && p.is_some_and(|p| p.kind() == VAR_LIST);
                cond || joined || not || assert || written
            })
        };
        let is_len = |n: &SyntaxNode| {
            n.first_token().is_some_and(|t| t.kind() == HASH) && n.first_child().is_some_and(|c| same(&c))
        };
        // Locals set to the length (`local n = #rows`).
        let mut lens: Vec<usize> = Vec::new();
        let mut walk = home.preorder();
        while let Some(event) = walk.next() {
            let rowan::WalkEvent::Enter(n) = event else { continue };
            let r = n.text_range();
            if r.end() <= start || r.start() >= end {
                walk.skip_subtree();
                continue;
            }
            if r.start() < start || r.end() > end {
                continue;
            }
            let (hit, value) = match n.kind() {
                INDEX_EXPR => (
                    self.text[r].split_whitespace().collect::<String>() == me
                        && n.first_child().is_some_and(|c| same(&c)),
                    false,
                ),
                UNARY_EXPR if list && is_len(&n) => {
                    if let Some(d) = self.length_local(&n) {
                        lens.push(d);
                    }
                    (true, true)
                }
                // Still the length: not written between the two.
                NAME_EXPR if list => {
                    let to = target(&n);
                    let held = lens.iter().any(|&d| {
                        to == Some(Target::Decl(d))
                            && !self.names.refs.iter().any(|w| {
                                w.target == Target::Decl(d)
                                    && matches!(w.access, Access::Write | Access::ReadWrite)
                                    // Before the use, or in a loop around it: the next turn.
                                    && (w.range.start() < r.start() || n.ancestors().take_while(|a| a != &home).any(|a| matches!(a.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT) && a.text_range().contains_range(w.range)))
                            })
                    });
                    (held, true)
                }
                CALL_EXPR if list => (
                    n.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()).is_some_and(|a| same(&a)),
                    false,
                ),
                _ => (false, false),
            };
            if hit && guarded(&n, value) {
                return true;
            }
        }
        false
    }

    /// The outermost expression whose value is still the length `len` (or 0 /
    /// nil when the list is missing): through `(...)`, `x and #rows`,
    /// `#rows or e` (a number is never false) and `(x and #rows) or 0`.
    pub(super) fn length_value(&self, len: &SyntaxNode) -> SyntaxNode {
        let zero = |e: Option<SyntaxNode>| {
            e.is_some_and(|e| e.kind() == LITERAL_EXPR && self.text[e.text_range()].trim() == "0")
        };
        let (mut v, mut pure) = (len.clone(), true);
        while let Some(p) = v.parent() {
            let first = p.first_child().as_ref() == Some(&v);
            if p.kind() == PAREN_EXPR {
            } else if p.kind() == BINARY_EXPR && has_op(&p, &[AND_KW]) && !first {
                pure = false;
            } else if p.kind() == BINARY_EXPR && has_op(&p, &[OR_KW]) && first && (pure || zero(p.last_child())) {
                pure = true;
            } else {
                break;
            }
            v = p;
        }
        v
    }

    /// The local `#rows` is the value of (`local a, n = x, #rows`: `n`; also
    /// `(#rows)` and `rows and #rows or 0`).
    pub(super) fn length_local(&self, len: &SyntaxNode) -> Option<usize> {
        let value = self.length_value(len);
        let list = value.parent().filter(|l| l.kind() == EXPR_LIST)?;
        let stat = list.parent().filter(|l| l.kind() == LOCAL_STAT)?;
        let i = list.children().position(|c| c == value)?;
        let local = stat.children().filter(|c| c.kind() == LOCAL_NAME).nth(i)?;
        // The name, not one of its attribute (`local <const> n`).
        let name = local.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?;
        self.decl_at(name.text_range())
    }

    /// `cfx.strict`: `rows[1]` of a local holding a list of rows that may be
    /// empty (a plugin's `SELECT` call), never written again and read in the
    /// function that declares it, which no earlier condition tests after the
    /// call (see `index_tested`).
    pub(super) fn rows_index(&self, e: &SyntaxNode) -> bool {
        if !self.ts_strict.get() || e.kind() != INDEX_EXPR || !e.children_with_tokens().any(|c| c.kind() == L_BRACK) {
            return false;
        }
        let (Some(object), Some(key)) = (e.first_child(), e.children().nth(1)) else { return false };
        if key.kind() != LITERAL_EXPR || key.first_token().is_none_or(|t| t.kind() != NUMBER) {
            return false;
        }
        let call =
            match object.kind() {
                // `MySQL.query.await(q)[1]`: straight from the call.
                CALL_EXPR => object,
                NAME_EXPR => {
                    let Some(Target::Decl(d)) =
                        object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
                    else {
                        return false;
                    };
                    // An upvalue: the code between the call and this function's calls is
                    // not followed (as `need-check-nil`). Written again: another value.
                    let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                    if home.is_some_and(|b| !b.contains_range(self.names.decls[d].range))
                        || self.names.refs.iter().any(|r| {
                            r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite)
                        })
                    {
                        return false;
                    }
                    let Some(call) = call_of(self, d).filter(|c| c.kind() == CALL_EXPR) else { return false };
                    call
                }
                _ => return false,
            };
        let Some(callee) = call.first_child().filter(|c| c.kind() == INDEX_EXPR) else { return false };
        // The system's own table, not a local of the same name.
        let root = callee.first_token().and_then(|t| self.ref_at(t.text_range()));
        if root.is_some_and(|r| r.target != Target::Global) {
            return false;
        }
        let path: String = self.text[callee.text_range()].split_whitespace().collect();
        if !crate::plugins::ALL.iter().any(|p| p.rows_may_be_empty(&path, &call, self.text)) {
            return false;
        }
        !self.index_tested(e, call.text_range().end(), true)
    }

    /// `map[k]` with a key that is not a literal, on a `table<K, V>`, a
    /// `{ [K]: V }` or a class with `---@field [K] V` (not an array: `t[i]`
    /// in `for i = 1, #t` is set).
    pub(super) fn map_read(&self, e: &SyntaxNode) -> bool {
        if e.kind() != INDEX_EXPR || !e.children_with_tokens().any(|c| c.kind() == L_BRACK) {
            return false;
        }
        let (Some(object), Some(key)) = (e.first_child(), e.children().nth(1)) else { return false };
        if key.kind() == LITERAL_EXPR || self.own_pairs_key(&object, &key) {
            return false;
        }
        match non_nil(self.expr_type(&object)) {
            T::Generic(g, args) => g == "table" && args.len() == 2,
            T::Table(fields) => fields.iter().any(|f| matches!(f.key, Key::Index(_))),
            T::Name(c) => self.class_def(&c).is_some_and(|d| !d.indexes.is_empty()),
            _ => false,
        }
    }

    /// `for k in pairs(t) do ... t[k] ... end`: a key of the table itself
    /// (`k` not written in the loop; `t` the same text).
    pub(super) fn own_pairs_key(&self, object: &SyntaxNode, key: &SyntaxNode) -> bool {
        if key.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = key.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
        else {
            return false;
        };
        let decl = &self.names.decls[d];
        let Some(tok) = crate::util::token_at(&self.root, decl.range.start()) else { return false };
        let Some(lp) = tok.parent_ancestors().find(|a| a.kind() == GENERIC_FOR_STAT) else { return false };
        // The first name of the loop.
        if lp
            .descendants_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| t.kind() == NAME)
            .map(|t| t.text_range())
            != Some(decl.range)
        {
            return false;
        }
        let Some(iter) = lp.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else {
            return false;
        };
        let Some(callee) = iter.first_child().filter(|_| iter.kind() == CALL_EXPR) else { return false };
        if !matches!(self.builtin(&callee).as_ref(), "pairs" | "ipairs") {
            return false;
        }
        let Some(over) = iter.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else {
            return false;
        };
        let text = |n: &SyntaxNode| self.text[n.text_range()].split_whitespace().collect::<String>();
        let written = self
            .names
            .refs
            .iter()
            .any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite));
        text(&over) == text(object) && !written
    }

    /// A value that is never nil or false: a string or number literal, or
    /// a value whose known type has neither.
    /// For `a and b or ...` with `b` always truthy: what `a` being false says
    /// of local `d` (a type test only).
    pub(super) fn and_test_false(&self, l: &SyntaxNode, d: usize) -> Option<Effect> {
        if l.kind() != BINARY_EXPR || !has_op(l, &[AND_KW]) {
            return None;
        }
        let (a, b) = (l.first_child()?, l.last_child()?);
        let truthy = self.surely_truthy(&b)
            || (matches!(b.kind(), CALL_EXPR | METHOD_CALL_EXPR) && {
                let t = self.expr_type(&b);
                !has_unknown(&t) && !mentions_any(&t) && always_truthy(&t)
            });
        if !truthy {
            return None;
        }
        self.type_effect(&a, d, false)
    }

    pub(super) fn surely_truthy(&self, e: &SyntaxNode) -> bool {
        if e.kind() == LITERAL_EXPR {
            return e.first_token().is_some_and(|t| matches!(t.kind(), STRING | NUMBER | TRUE_KW));
        }
        if !matches!(e.kind(), NAME_EXPR | INDEX_EXPR | PAREN_EXPR) {
            return false;
        }
        let t = self.expr_type(e);
        !has_unknown(&t)
            && !mentions_any(&t)
            && members_of(&t).iter().all(|m| !is(m, "nil") && !is(m, "boolean") && !matches!(m, T::Bool(false)))
    }

    /// What `cond` having the value `truth` says of local `d` being falsy:
    /// `Falsy` (`x` false, `not x` true), `Nil` (`x == nil` true).
    pub(super) fn falsy_when(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let is_d = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR
                && n.first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d))
        };
        match cond.kind() {
            PAREN_EXPR => self.falsy_when(&cond.first_child()?, d, truth),
            NAME_EXPR if is_d(cond) => (!truth).then_some(Effect::Falsy),
            NAME_EXPR => self.falsy_when(&self.condition_alias(cond, d)?, d, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => {
                self.falsy_when(&cond.first_child()?, d, !truth)
            }
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
                    .kind();
                let nil_side = |a: &SyntaxNode, b: &SyntaxNode| {
                    is_d(a) && b.kind() == LITERAL_EXPR && b.first_token().is_some_and(|t| t.kind() == NIL_KW)
                };
                match op {
                    // Both sides true, or both false.
                    AND_KW if truth => self.falsy_when(&l, d, true).or_else(|| self.falsy_when(&r, d, true)),
                    OR_KW if !truth => self.falsy_when(&l, d, false).or_else(|| self.falsy_when(&r, d, false)),
                    EQ2 if truth && (nil_side(&l, &r) || nil_side(&r, &l)) => Some(Effect::Nil),
                    NEQ if !truth && (nil_side(&l, &r) || nil_side(&r, &l)) => Some(Effect::Nil),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a condition that `checks` local `d` guarantees: truthiness, or
    /// only not-nil when it compares with nil (`x ~= nil` keeps `false`).
    pub(super) fn guard(&self, cond: &SyntaxNode, d: usize) -> Effect {
        fn by_truth(inf: &Infer, c: &SyntaxNode, d: usize) -> bool {
            match c.kind() {
                PAREN_EXPR | UNARY_EXPR => c.first_child().is_some_and(|i| by_truth(inf, &i, d)),
                NAME_EXPR => inf.condition_alias(c, d).is_none_or(|e| by_truth(inf, &e, d)),
                // `x == nil` says nothing of `false`; `a and b` / `a or b` as their sides.
                BINARY_EXPR => {
                    c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), AND_KW | OR_KW))
                        && c.children().any(|k| inf.checks(&k, d).is_some() && by_truth(inf, &k, d))
                }
                _ => false,
            }
        }
        if by_truth(self, cond, d) { Effect::Truthy } else { Effect::NonNil }
    }

    /// `---@cast` of local `d` in the comments `s` starts with.
    pub(super) fn cast_of(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        self.cast_in(stat_tags(self.text, s), d)
    }

    /// `---@cast` lines standing alone (blank lines around them) right before
    /// the statement `s`.
    pub(super) fn detached_cast(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        self.cast_in(self.detached_tags(s), d)
    }

    /// The doc tags of comment lines standing alone right before `s`.
    pub(super) fn detached_tags(&self, s: &SyntaxNode) -> Vec<Tag> {
        let mut lines = Vec::new();
        let mut at = s.prev_sibling_or_token();
        while let Some(rowan::NodeOrToken::Token(t)) = at {
            match t.kind() {
                COMMENT => {
                    if let Some(rest) = self.text[t.text_range()].strip_prefix("--") {
                        lines.push((t.text_range().start() + TextSize::from(2), rest));
                    }
                }
                WHITESPACE => {}
                _ => break,
            }
            at = t.prev_sibling_or_token();
        }
        if !lines.iter().any(|(_, l)| l.contains("@cast")) {
            return Vec::new();
        }
        lines.reverse();
        crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect()
    }

    pub(super) fn cast_in(&self, tags: Vec<Tag>, d: usize) -> Option<Effect> {
        let decl = &self.names.decls[d];
        let n = &self.text[decl.range];
        let ops: Vec<(char, T)> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Cast { name, ops } if name == n => Some(ops),
                _ => None,
            })
            .flatten()
            .collect();
        (!ops.is_empty()).then_some(Effect::Cast(ops))
    }
}
