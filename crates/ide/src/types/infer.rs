//! The inference core: memo and depth caps, a token's and a declaration's
//! type, the values written to a name and what a call's last value gives.

use super::*;

impl<'a> Infer<'a> {
    /// A new flow budget for the next read or check; none once `FLOW_TOTAL`
    /// is spent (then the answer is false: stop).
    pub(super) fn fresh_flow(&self) -> bool {
        if self.flow_total.get() == 0 {
            self.exhausted.set(true);
            return false;
        }
        self.flow_budget.set(FLOW_BUDGET);
        self.exhausted.set(false);
        true
    }

    /// The item a whole-file check is on, each with its own budget: what the
    /// one before gave is dropped if its budget ran out (its answers may miss
    /// a narrowing), and the place noted for the `flow-budget` notice. False:
    /// the file's total is spent.
    pub(super) fn next_item<X>(&self, out: &mut Vec<X>, item: &mut Option<(usize, TextRange)>, at: TextRange) -> bool {
        self.end_items(out, item.take());
        if !self.fresh_flow() {
            return false;
        }
        *item = Some((out.len(), at));
        true
    }

    pub(super) fn end_items<X>(&self, out: &mut Vec<X>, item: Option<(usize, TextRange)>) {
        if let Some((mark, at)) = item
            && self.exhausted.get()
        {
            out.truncate(mark);
            self.gave_up(at);
        }
    }

    /// The first place a check was skipped for its budget.
    pub(super) fn gave_up(&self, at: TextRange) {
        if self.skipped_at.get().is_none() {
            self.skipped_at.set(Some(at));
        }
    }

    pub(super) fn new(root: SyntaxNode, names: &'a Names, text: &'a str) -> Infer<'a> {
        // A class declared in several blocks of the file is one class.
        let mut classes: HashMap<String, crate::api::ClassDef> = HashMap::default();
        for c in crate::api::doc_classes(text) {
            match classes.get_mut(&c.name) {
                Some(have) => {
                    have.fields.extend(c.fields);
                    have.parents.extend(c.parents);
                    have.operators.extend(c.operators);
                    have.indexes.extend(c.indexes);
                    have.exact |= c.exact;
                    have.partial |= c.partial;
                }
                None => {
                    classes.insert(c.name.clone(), c);
                }
            }
        }
        let (mut aliases, alias_generics) = doc_aliases(text);
        aliases.extend(enum_aliases(&root, text));
        Infer {
            text,
            names,
            root,
            classes,
            ext_classes: HashMap::default(),
            ext_calls: HashMap::default(),
            decl_events: HashMap::default(),
            decl_nui: HashMap::default(),
            decl_states: HashMap::default(),
            decl_globals: HashMap::default(),
            ext_globals: HashMap::default(),
            declared_fields: Default::default(),
            globals_only_here: Default::default(),
            sql_column: None,
            class_method: None,
            class_field: None,
            aliases,
            alias_generics,
            depth: Cell::new(0),
            flow_budget: Cell::new(FLOW_BUDGET),
            exhausted: Cell::new(false),
            flow_total: Cell::new(FLOW_TOTAL),
            skipped_at: Cell::new(None),
            functions: std::cell::OnceCell::new(),
            class_members: std::cell::OnceCell::new(),
            path_writes: std::cell::OnceCell::new(),
            global_writes: Default::default(),
            global_marks: Default::default(),
            cast_names: Default::default(),
            yields: Default::default(),
            class_vars: std::cell::OnceCell::new(),
            written: std::cell::OnceCell::new(),
            reach: std::cell::OnceCell::new(),
            name_field_writes: std::cell::OnceCell::new(),
            table_writes: RefCell::default(),
            local_args: std::cell::OnceCell::new(),
            typed_fields: std::cell::OnceCell::new(),
            decl_stats: RefCell::default(),
            strict_nil: Cell::new(false),
            special: RefCell::new(Vec::new()),
            expand_alias: Cell::new(true),
            first_value: Cell::new(false),
            infer_params: Cell::new(false),
            generic_args: Cell::new(false),
            class_globals: std::cell::OnceCell::new(),
            weak_union: Cell::new(false),
            number_to_integer: Cell::new(false),
            table_shape: Cell::new(false),
            unchecked_index: Cell::new(false),
            ts_strict: Cell::new(false),
            strict_profile: Cell::new(false),
            side: Cell::new(crate::manifest::FileSide::Unknown),
            bridge: Cell::new(crate::manifest::NativeBridge::Old),
            game: Cell::new(crate::library::Game::Gta5),
            widening: RefCell::new(Vec::new()),
            level: Cell::new(0),
            low: Cell::new(usize::MAX),
            open: RefCell::default(),
            provisional: RefCell::default(),
            decls: RefCell::default(),
            globals: RefCell::default(),
            bodies: RefCell::default(),
            pairs: RefCell::default(),
            exprs: RefCell::default(),
            scans: RefCell::default(),
            guesses: Cell::new(0),
            collecting: RefCell::default(),
        }
    }

    /// An answer given before it is known (see `guesses`).
    pub(super) fn guess(&self) {
        self.guesses.set(self.guesses.get() + 1);
    }

    /// A memo answer met while it is still being worked out: what it gives
    /// now is not final for the answers worked out inside it.
    pub(super) fn met_open(&self, key: &MemoKey) {
        self.guess();
        if let Some(&l) = self.open.borrow().get(key) {
            self.low.set(self.low.get().min(l));
        }
    }

    /// Starts working out the memo answer `key`: its level, and the `low`
    /// of the answer around it.
    pub(super) fn open_memo(&self, key: MemoKey) -> (usize, usize) {
        let k = self.level.get() + 1;
        self.level.set(k);
        self.open.borrow_mut().insert(key, k);
        (k, self.low.replace(usize::MAX))
    }

    /// Ends the memo answer `key` opened at level `k`. One that met an
    /// answer around it still being worked out (`local mode = Load()`, with
    /// `Load` reading `mode` through `current()`: `current()` meets `mode`)
    /// is kept only until that answer is done; then it and the others kept
    /// for it are dropped, so a later read works them out with what is then
    /// known.
    pub(super) fn close_memo(&self, key: &MemoKey, k: usize, saved: usize) {
        let met = self.low.get();
        self.open.borrow_mut().remove(key);
        self.level.set(k - 1);
        let fin = met >= k;
        if !fin {
            self.provisional.borrow_mut().push((met, key.clone()));
        }
        self.low.set(saved.min(if fin { usize::MAX } else { met }));
        // The answers kept while this one was worked out.
        let gone: Vec<MemoKey> = {
            let mut p = self.provisional.borrow_mut();
            let (drop, keep): (Vec<_>, Vec<_>) = p.drain(..).partition(|(l, _)| *l >= k);
            *p = keep;
            drop.into_iter().map(|(_, key)| key).collect()
        };
        for key in gone {
            match key {
                MemoKey::Decl(d) => _ = self.decls.borrow_mut().remove(&d),
                MemoKey::Global(g) => _ = self.globals.borrow_mut().remove(&g),
                MemoKey::Expr(e) => _ = self.exprs.borrow_mut().remove(&e),
                MemoKey::Body(b) => _ = self.bodies.borrow_mut().remove(&b),
                MemoKey::Pair(p) => _ = self.pairs.borrow_mut().remove(&p),
            }
        }
    }

    /// Runs `f` one level deeper, or gives `unknown` past the cap.
    pub(super) fn deeper(&self, f: impl FnOnce() -> T) -> T {
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return unknown();
        }
        self.depth.set(d + 1);
        let t = f();
        self.depth.set(d);
        t
    }

    pub(super) fn decl_at(&self, r: TextRange) -> Option<usize> {
        self.names.decls.iter().position(|d| d.range == r && d.kind != DeclKind::SelfParam)
    }

    pub(super) fn ref_at(&self, r: TextRange) -> Option<&crate::names::NameRef> {
        let i = self.names.refs.binary_search_by_key(&r.start(), |x| x.range.start()).ok()?;
        Some(&self.names.refs[i])
    }

    pub(super) fn token_type(&self, tok: &SyntaxToken) -> Option<T> {
        let parent = tok.parent()?;
        if tok.kind() == FUNCTION_KW {
            if parent.kind() != FUNCTION_EXPR {
                return Some(name("function"));
            }
            // The `fun(...)` the place it is given to expects (LuaLS).
            if let Some(t @ T::Fun(_)) = self.expected_type(&parent).map(non_nil) {
                return Some(t);
            }
            return Some(self.expr_type(&parent));
        }
        // The `{` of a table given where a class is expected: that class.
        if tok.kind() == L_CURLY && parent.kind() == TABLE_EXPR {
            return self.expected_type(&parent).filter(|t| !has_unknown(t));
        }
        if tok.kind() != NAME {
            return None;
        }
        // A local `---@enum A` sits on: LuaLS shows it as `enum A`.
        if matches!(parent.kind(), LOCAL_NAME | NAME_EXPR)
            && let Some(d) = self.decl_at(tok.text_range()).or_else(|| match self.ref_at(tok.text_range())?.target {
                Target::Decl(d) => Some(d),
                Target::Global => None,
            })
            && let Some(e) = self.decl_stat(d).and_then(|st| {
                stat_tags(self.text, &st).into_iter().find_map(|t| match t {
                    Tag::Enum { name: n, .. } => Some(n),
                    _ => None,
                })
            })
        {
            return Some(name(&format!("enum {e}")));
        }
        Some(match parent.kind() {
            LOCAL_NAME | PARAM | NUMERIC_FOR_STAT | GENERIC_FOR_STAT => self.decl_type(self.decl_at(tok.text_range())?),
            LOCAL_FUNCTION_STAT | FUNC_NAME => self.function_name_type(&parent),
            NAME_EXPR => {
                let r = self.ref_at(tok.text_range());
                if let Some(r) = r.filter(|r| r.access == Access::Write) {
                    // `t = {}` with `---@type table<number, boolean>` on the local: a
                    // table written takes the declared type.
                    if let Target::Decl(d) = r.target
                        && self.write_value(&parent).is_some_and(|v| v.kind() == TABLE_EXPR)
                        && self
                            .decl_stat(d)
                            .is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. })))
                    {
                        return Some(self.decl_type(d));
                    }
                    if let Some(v) = self.assigned_value(&parent) {
                        return Some(v);
                    }
                }
                self.expr_type(&parent)
            }
            INDEX_EXPR => {
                // `m.x = true` where the class declares `x`: the declared type.
                if self.assigned_value(&parent).is_some()
                    && let Some(object) = parent.first_child()
                    && let T::Name(c) = non_nil(self.expr_type(&object))
                    && let Some(f) =
                        self.class_def(&c).and_then(|def| def.fields.iter().find(|f| f.name == tok.text()).cloned())
                {
                    return Some(f.ty);
                }
                if let Some(v) = self.assigned_value(&parent) {
                    // `mt.x = nil`: LuaLS shows the field as `unknown`.
                    return Some(if is(&v, "nil") { unknown() } else { v });
                }
                self.expr_type(&parent)
            }
            METHOD_CALL_EXPR => {
                let object = parent.first_child()?;
                let t = self.index_type(&object, &Key::Name(tok.text().to_string()));
                if is(&t, "unknown") { name("function") } else { t }
            }
            FIELD_NAMED => match parent.children().last() {
                Some(v) => self.expr_type(&v),
                // `{ x = , }` while typing: the field the table's place declares.
                None => parent
                    .parent()
                    .filter(|t| t.kind() == TABLE_EXPR)
                    .and_then(|t| self.expected_type(&t))
                    .and_then(|t| self.member_of_type(&t, &Key::Name(tok.text().to_string())))
                    .unwrap_or_else(unknown),
            },
            _ => return None,
        })
    }

    /// `function f()`, `function a.b()`, `local function f()`.
    pub(super) fn function_name_type(&self, n: &SyntaxNode) -> T {
        let stat = if n.kind() == FUNC_NAME { n.parent() } else { Some(n.clone()) };
        if let Some(stat) = stat {
            for tag in stat_tags(self.text, &stat) {
                if let Tag::Type { tys } = tag
                    && let Some(t) = tys.into_iter().next()
                {
                    return t;
                }
            }
        }
        name("function")
    }

    /// The type a system's plugin gives `global.field` (`cache.serverId`):
    /// a value its code sets under a computed key, as its documentation gives it.
    pub(super) fn system_field(&self, object: &SyntaxNode, field: &str) -> Option<T> {
        if object.kind() != NAME_EXPR
            || !object
                .first_token()
                .and_then(|t| self.ref_at(t.text_range()))
                .is_some_and(|r| r.target == Target::Global)
        {
            return None;
        }
        let path = format!("{}.{field}", &self.text[object.text_range()]);
        crate::plugins::ALL.iter().find_map(|p| p.global_field(&path))
    }

    /// The value written by the assignment whose target is `target`.
    /// A global whose type a doc gives: another file's (`ext_globals`) or a
    /// `---@type` / `---@class` above a statement of this file that sets it.
    pub(super) fn declared_global(&self, global: &str) -> bool {
        self.ext_globals.contains_key(global)
            || self
                .names
                .refs
                .iter()
                .filter(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == global)
                .any(|r| {
                    let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else {
                        return false;
                    };
                    let Some(list) = e.parent().filter(|p| p.kind() == VAR_LIST) else { return false };
                    list.first_child().as_ref() == Some(&e)
                        && list
                            .parent()
                            .filter(|p| p.kind() == ASSIGN_STAT)
                            .is_some_and(|stat| crate::luacats::own(&stat_tags(self.text, &stat)).is_some())
                })
    }

    pub(super) fn assigned_value(&self, target: &SyntaxNode) -> Option<T> {
        let list = target.parent().filter(|p| p.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
        let i = list.children().position(|c| c == *target)?;
        let values: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        if i == 0 {
            match crate::luacats::own(&stat_tags(self.text, &stat)) {
                Some(crate::luacats::Own::Class(c)) => return Some(name(c)),
                Some(crate::luacats::Own::Type(tys)) => return Some(tys[0].clone()),
                None => {}
            }
        }
        // `cfx.noUncheckedIndexedAccess`: `v = map[k]` may be nil.
        if let Some(v) = values.get(i).filter(|v| self.index_may_miss(v)) {
            return Some(union(vec![self.expr_type(v), name("nil")]));
        }
        Some(self.value_at(&values, i))
    }

    /// Strict profile, TypeScript's evolving array: a local with no type made from
    /// `{}` and only ever given elements (`t[#t + 1] = v`, `t[i] = v` with a
    /// number `i`, `table.insert(t, v)`) is `E[]`, E what they give. The appended values; None when the
    /// local is anything else, or written another way.
    pub(crate) fn appended_values(&self, d: usize) -> Option<Vec<SyntaxNode>> {
        if !self.strict_profile.get() {
            return None;
        }
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let tok = crate::util::token_at(&self.root, decl.range.start())?;
        let local = tok.parent().filter(|p| p.kind() == LOCAL_NAME)?;
        let stat = local.parent().filter(|p| p.kind() == LOCAL_STAT)?;
        let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|c| c == local)?;
        // Typed by a doc, as `decl_type` reads it: the class on the first local,
        // the `---@type` entry at its place.
        if stat_tags(self.text, &stat).iter().any(|t| match t {
            Tag::Class { .. } => i == 0,
            Tag::Type { tys } => tys.get(i).is_some(),
            _ => false,
        }) {
            return None;
        }
        let table =
            stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)?;
        if table.children().any(|c| matches!(c.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS)) {
            return None;
        }
        let mut out = Vec::new();
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            if r.access == Access::Write {
                return None;
            }
            let parent = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent())?;
            if parent.kind() == FUNC_NAME {
                return None;
            }
            let Some(up) = parent.parent().filter(|_| parent.kind() == NAME_EXPR) else { continue };
            // `table.insert(t, v)`, `table.insert(t, i, v)`
            if up.kind() == ARG_LIST
                && up.children().next().as_ref() == Some(&parent)
                && up.parent().and_then(|c| c.first_child()).is_some_and(|f| self.builtin(&f) == "table.insert")
            {
                out.push(up.children().last().filter(|v| *v != parent)?);
                continue;
            }
            // `t[k] = v`: only a number `k` (`t[#t + 1]`, `t[i]`).
            if up.kind() == INDEX_EXPR
                && up.first_child().as_ref() == Some(&parent)
                && up.parent().is_some_and(|p| p.kind() == VAR_LIST)
            {
                let key = up.children().nth(1)?;
                let append = key.kind() == BINARY_EXPR
                    && self.text[key.text_range()].split_whitespace().collect::<String>()
                        == format!("#{}+1", tok.text());
                let k = widen(&non_nil(self.expr_type(&key)));
                if !append && !(is(&k, "integer") || is(&k, "number")) {
                    return None;
                }
                out.push(self.write_value(&up)?);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The expression written to an assignment target, when it has its own.
    pub(super) fn write_value(&self, target: &SyntaxNode) -> Option<SyntaxNode> {
        let list = target.parent().filter(|p| p.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
        let i = list.children().position(|c| c == *target)?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
    }

    /// The `i`th value of an expression list (the last expression spreads).
    pub(super) fn value_at(&self, values: &[SyntaxNode], i: usize) -> T {
        let Some(last) = values.len().checked_sub(1) else { return name("nil") };
        if i < last {
            return self.expr_type(&values[i]);
        }
        let k = i - last;
        if let Some(t) = self.cast_after(&values[last]) {
            // `--[[@as const]]`: the value's literal shape.
            let t = if is(&t, "const") { self.expr_type(&values[last]) } else { t };
            return if k == 0 { t } else { name("nil") };
        }
        let inner = &values[last];
        match inner.kind() {
            CALL_EXPR | METHOD_CALL_EXPR => self
                .call_returns(inner)
                .get(k)
                .cloned()
                .or_else(|| self.call_tail(inner))
                .unwrap_or_else(|| name("nil")),
            VARARG_EXPR => self.vararg_type(inner),
            _ if k == 0 => self.expr_type(&values[last]),
            _ => name("nil"),
        }
    }

    /// What a call gives past its listed returns: the type a `---@return T ...`
    /// (or `fun(): ...: T`) repeats, `unknown` for `---@return ...` or a
    /// function whose `return` ends in `...` or a call; None: nil.
    pub(super) fn call_tail(&self, call: &SyntaxNode) -> Option<T> {
        let callee = call.first_child()?;
        let tail = |rets: &[crate::luacats::FunRet]| -> Option<T> {
            let last = rets.last()?;
            match &last.ty {
                T::Dots => Some(unknown()),
                t if last.name.as_deref() == Some("...") => Some(t.clone()),
                _ => None,
            }
        };
        let body = if call.kind() == METHOD_CALL_EXPR {
            crate::api::method_name(call).and_then(|m| self.method_body(&callee, m.text()))
        } else {
            self.function_body(&callee)
        };
        if let Some(body) = body {
            if let Some(stat) = self.doc_stat_of(&body) {
                let rets: Vec<crate::luacats::FunRet> = stat_tags(self.text, &stat)
                    .into_iter()
                    .filter_map(|t| match t {
                        Tag::Return { rets, .. } => Some(rets),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                if !rets.is_empty() {
                    return tail(&rets);
                }
            }
            // `return a, ...` / `return a, f()`; with another `return` of fixed
            // values also nil (LuaLS: `unknown|nil`).
            let own: Vec<SyntaxNode> = body
                .descendants()
                .filter(|n| {
                    n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(&body)
                })
                .collect();
            let is_open = |r: &SyntaxNode| {
                r.children()
                    .find(|c| c.kind() == EXPR_LIST)
                    .and_then(|l| l.children().last())
                    .is_some_and(|v| crate::util::multi_value(&v))
            };
            if !own.iter().any(is_open) {
                return None;
            }
            return Some(if own.iter().all(is_open) { unknown() } else { T::Union(vec![unknown(), name("nil")]) });
        }
        // A function of the library (`string.match(s, p)`, `s:match(p)` on a
        // string): what its `---@return T ...` repeats.
        let lib_path = if call.kind() == METHOD_CALL_EXPR {
            let ms = members_of(&non_nil(self.expr_type(&callee)));
            (!ms.is_empty() && ms.iter().all(|t| is(t, "string") || matches!(t, T::Str(..))))
                .then(|| crate::api::method_name(call).map(|m| format!("string.{}", m.text())))
                .flatten()
        } else {
            let global = matches!(callee.kind(), NAME_EXPR | INDEX_EXPR)
                && callee
                    .first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Global);
            global.then(|| self.text[callee.text_range()].split_whitespace().collect())
        };
        if let Some(item) =
            lib_path.and_then(|p| crate::library::function_for(&p, self.game.get(), self.side.get()).cloned())
        {
            return tail(&crate::library::return_list(&item));
        }
        match non_nil(self.expr_type(&callee)) {
            T::Fun(f) => tail(&f.rets),
            // A value nothing types, or a bare `function` (not the library's,
            // whose returns are listed), may return any number of values (LuaLS).
            t if members_of(&t).iter().any(|m| is(m, "unknown") || is(m, "any") || is(m, "function"))
                && crate::library::library().get(&self.text[callee.text_range()]).is_empty() =>
            {
                Some(unknown())
            }
            _ => None,
        }
    }

    pub(super) fn decl_type(&self, d: usize) -> T {
        if let Some(known) = self.decls.borrow().get(&d) {
            if known.is_none() {
                self.met_open(&MemoKey::Decl(d));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.decls.borrow_mut().insert(d, None);
        let (k, saved) = self.open_memo(MemoKey::Decl(d));
        let t = self.deeper(|| self.decl_type_inner(d));
        // `---@type _, number`: LuaLS gives `_` no type.
        let t = if is(&t, "_") { unknown() } else { t };
        // An answer the budget cut short is not kept: a later read with its
        // own budget works it out again.
        if self.exhausted.get() {
            self.decls.borrow_mut().remove(&d);
        } else {
            self.decls.borrow_mut().insert(d, Some(t.clone()));
        }
        self.close_memo(&MemoKey::Decl(d), k, saved);
        t
    }

    pub(super) fn decl_type_inner(&self, d: usize) -> T {
        let decl = &self.names.decls[d];
        let Some(tok) = crate::util::token_at(&self.root, decl.range.start()) else { return unknown() };
        match decl.kind {
            DeclKind::LocalFunction => name("function"),
            DeclKind::Label => unknown(),
            DeclKind::SelfParam => self.self_type(&tok),
            DeclKind::Param => self.param_type(&tok),
            DeclKind::ForVar => self.for_var_type(&tok),
            DeclKind::Local => {
                let Some(stat) = tok.parent_ancestors().find(|a| a.kind() == LOCAL_STAT) else { return unknown() };
                let locals: Vec<SyntaxToken> =
                    stat.children().filter(|c| c.kind() == LOCAL_NAME).filter_map(|c| c.first_token()).collect();
                let i = locals.iter().position(|t| t.text_range() == decl.range).unwrap_or(0);
                if i == 0 {
                    // Of several `---@class` lines the last one is the variable's.
                    if let Some(c) = class_tag(self.text, &stat) {
                        return name(&c);
                    }
                    for tag in stat_tags(self.text, &stat) {
                        if let Tag::Type { tys } = tag
                            && let Some(t) = tys.into_iter().next()
                        {
                            return t;
                        }
                    }
                } else {
                    for tag in stat_tags(self.text, &stat) {
                        if let Tag::Type { tys } = tag
                            && let Some(t) = tys.get(i)
                        {
                            return t.clone();
                        }
                    }
                }
                let values: Vec<SyntaxNode> =
                    stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                if let Some(appended) = self.appended_values(d) {
                    return T::Array(Box::new(union(
                        appended.iter().map(|v| widen_deep(&self.expr_type(v))).collect(),
                    )));
                }
                if !values.is_empty() {
                    let t = self.value_at(&values, i);
                    // `cfx.noUncheckedIndexedAccess`: `local v = map[k]` may find no entry.
                    if values.get(i).is_some_and(|v| self.index_may_miss(v)) && !has_unknown(&t) && !mentions_any(&t) {
                        return union(vec![t, name("nil")]);
                    }
                    return t;
                }
                // Declared empty: the first value written to it.
                for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
                    let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else {
                        continue;
                    };
                    if let Some(v) = self.assigned_value(&e) {
                        return v;
                    }
                }
                unknown()
            }
        }
    }

    /// What every condition in `conds` being false says of `d`.
    pub(super) fn all_false(&self, conds: &[SyntaxNode], d: usize) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(c) = conds.iter().find(|c| self.checks(c, d) == Some(false)) {
            out.push(self.guard(c, d));
        } else if let Some(f) = conds.iter().find_map(|c| self.falsy_when(c, d, false)) {
            out.push(f);
        }
        // `type(x) == 'table'` false: not a table.
        out.extend(conds.iter().filter_map(|c| self.type_effect(c, d, false)));
        out
    }
}
