//! A value's kind and class, return pairs of calls, truthiness, and the
//! member of a type a key reads.

use super::*;

impl<'a> Infer<'a> {
    /// The kind of value a member is, as `type()` tells it apart (a class is
    /// a table, an integer a number); None when not known.
    pub(super) fn value_kind(&self, m: &T) -> Option<&'static str> {
        let k = match m {
            T::Name(c) if self.table_class(c) => "table",
            m => type_kind(m)?,
        };
        Some(match k {
            "integer" | "number" => "number",
            "string" => "string",
            "boolean" => "boolean",
            "table" => "table",
            "function" => "function",
            "nil" => "nil",
            "thread" => "thread",
            _ => "userdata",
        })
    }

    /// A `---@class` whose values are tables: not one over a basic type
    /// (`---@class Handle : integer`), the runtime's vectors and matrices
    /// (`type()` gives `vector3`, `matrix`) or `io.open`'s userdata `file*`,
    /// nor one that extends them.
    pub(super) fn table_class(&self, c: &str) -> bool {
        let mut todo = vec![c.to_string()];
        let mut seen: Vec<String> = Vec::new();
        while let Some(c) = todo.pop() {
            if c == "table" || seen.contains(&c) {
                continue;
            }
            if BASIC.contains(&c.as_str())
                || matches!(
                    c.as_str(),
                    "any" | "unknown" | "vector2" | "vector3" | "vector4" | "quat" | "matrix" | "file*"
                )
            {
                return false;
            }
            // A parent this workspace does not declare says nothing.
            let Some(def) = self.class_def(&c) else {
                if seen.is_empty() {
                    return false;
                }
                continue;
            };
            todo.extend(def.parents.iter().cloned());
            seen.push(c);
        }
        true
    }

    /// The function a call runs, when its body is in the workspace.
    pub(super) fn call_body(&self, call: &SyntaxNode) -> Option<SyntaxNode> {
        match call.kind() {
            CALL_EXPR => call.first_child().and_then(|c| self.function_body(&c)),
            METHOD_CALL_EXPR => {
                call.first_child().and_then(|c| self.method_body(&c, crate::api::method_name(call)?.text()))
            }
            _ => None,
        }
    }

    /// What the returns of `body` that `fits` (by their `rows`, as
    /// [`Self::return_pairs`] gives them) put at position `i`; None when one
    /// of them is not known.
    pub(super) fn fitting_returns(
        &self,
        body: &SyntaxNode,
        i: usize,
        rows: &[Pair],
        fits: &impl Fn(&Pair) -> bool,
    ) -> Option<T> {
        let returns: Vec<SyntaxNode> = body
            .descendants()
            .filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body))
            .collect();
        let mut vals = Vec::new();
        // The rows past the returns: the end, which gives nil.
        for (k, row) in rows.iter().enumerate() {
            if !fits(row) {
                continue;
            }
            let v = match returns.get(k) {
                Some(r) => match r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i)) {
                    Some(v) => self.expr_type(&v),
                    None => name("nil"),
                },
                None => name("nil"),
            };
            if has_unknown(&v) || mentions_any(&v) {
                return None;
            }
            vals.push(v);
        }
        (!vals.is_empty()).then(|| union(vals))
    }

    /// `string.find(s, p)`, `s:match(p)`: its values are all set (it
    /// matched) or all nil.
    pub(super) fn matched_together(&self, call: &SyntaxNode) -> bool {
        match call.kind() {
            CALL_EXPR => call.first_child().filter(|c| c.kind() == INDEX_EXPR).is_some_and(|c| {
                let path: String = self.text[c.text_range()].split_whitespace().collect();
                matches!(path.as_str(), "string.find" | "string.match")
                    && c.first_token()
                        .and_then(|t| self.ref_at(t.text_range()))
                        .is_some_and(|r| r.target == Target::Global)
            }),
            METHOD_CALL_EXPR => {
                crate::api::method_name(call).is_some_and(|m| matches!(m.text(), "find" | "match"))
                    && call.first_child().is_some_and(|o| {
                        let ms = members_of(&non_nil(self.expr_type(&o)));
                        !ms.is_empty() && ms.iter().all(|m| is(m, "string") || matches!(m, T::Str(..)))
                    })
            }
            _ => false,
        }
    }

    /// For each `return` of `body` (and the end, when it can be reached):
    /// whether position `j` is truthy and position `i` set.
    pub(super) fn return_pairs(&self, body: &SyntaxNode, i: usize, j: usize) -> Option<Vec<Pair>> {
        let mut rows = Vec::new();
        for r in body.descendants().filter(|n| n.kind() == RETURN_STAT) {
            if r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                continue;
            }
            let values: Vec<SyntaxNode> =
                r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
            // `return g()` / `return ...` as the last value: the count is open.
            if values.last().is_some_and(crate::util::multi_value) && values.len() <= i.max(j) {
                return None;
            }
            let at = |k: usize| values.get(k);
            let literal_false = at(j)
                .is_some_and(|v| v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == FALSE_KW));
            rows.push((
                at(j).map_or(Some(false), |v| self.truthy_value(v)),
                at(i).map_or(Some(false), |v| self.truthy_value(v).filter(|t| *t).or_else(|| self.set_value(v))),
                literal_false,
            ));
        }
        // No `return` at all: a stub its doc speaks for, not known.
        if rows.is_empty() {
            return None;
        }
        // The end, when it may be reached, returns nothing: no value set. A
        // row for an end never reached only makes the answer more careful.
        if !body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| self.block_ends(&b)) {
            rows.push((Some(false), Some(false), false));
        }
        Some(rows)
    }

    /// Whether a block surely leaves before its end: a `return`, `error()`,
    /// or an `if` with an `else` whose branches all do.
    pub(super) fn block_ends(&self, block: &SyntaxNode) -> bool {
        let Some(last) = block.children().last() else { return false };
        match last.kind() {
            RETURN_STAT => true,
            CALL_STAT => last
                .first_child()
                .and_then(|c| c.first_child())
                .is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit")),
            DO_STAT => last.children().find(|c| c.kind() == BLOCK).is_some_and(|b| self.block_ends(&b)),
            IF_STAT => {
                let blocks: Vec<SyntaxNode> = last
                    .children()
                    .flat_map(|c| match c.kind() {
                        BLOCK => vec![c],
                        ELSEIF_CLAUSE | ELSE_CLAUSE => c.children().filter(|b| b.kind() == BLOCK).collect(),
                        _ => Vec::new(),
                    })
                    .collect();
                last.children().any(|c| c.kind() == ELSE_CLAUSE) && blocks.iter().all(|b| self.block_ends(b))
            }
            _ => false,
        }
    }

    /// Whether a returned value is truthy: None when not known; falsy only
    /// as a literal.
    pub(super) fn truthy_value(&self, v: &SyntaxNode) -> Option<bool> {
        match v.kind() {
            PAREN_EXPR => self.truthy_value(&v.first_child()?),
            LITERAL_EXPR => match v.first_token()?.kind() {
                NIL_KW | FALSE_KW => Some(false),
                _ => Some(true),
            },
            TABLE_EXPR | FUNCTION_EXPR => Some(true),
            _ if matches!(self.guarded(v), Some(Effect::Truthy)) => Some(true),
            _ => {
                let t = self.expr_type(v);
                let parts = members_of(&t);
                // Nil only from a literal: an inferred nil may be a guess (the
                // second value of a call not known).
                if has_unknown(&t) || mentions_any(&t) || parts.is_empty() {
                    None
                } else if parts.iter().all(|m| !is(m, "nil") && !is(m, "boolean") && !matches!(m, T::Bool(false))) {
                    Some(true)
                } else {
                    None
                }
            }
        }
    }

    /// Whether a returned value is set (not nil): None when not known; nil
    /// only as a literal.
    pub(super) fn set_value(&self, v: &SyntaxNode) -> Option<bool> {
        if v.kind() == LITERAL_EXPR {
            return Some(v.first_token()?.kind() != NIL_KW);
        }
        if matches!(self.guarded(v), Some(Effect::Truthy | Effect::NonNil)) {
            return Some(true);
        }
        let t = self.expr_type(v);
        if has_unknown(&t) || mentions_any(&t) || members_of(&t).iter().all(|m| is(m, "nil")) {
            None
        } else if !maybe_nil(&t) {
            Some(true)
        } else {
            None
        }
    }

    /// A local returned after a check that leaves the function otherwise
    /// (`if not m then return nil end ... return acc, m`), its type unknown:
    /// `Truthy` or `NonNil`. Only statements before the `return` in its own
    /// and enclosing blocks of the same function, none writing it.
    pub(super) fn guarded(&self, v: &SyntaxNode) -> Option<Effect> {
        if v.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(v.first_token()?.text_range())?.target else { return None };
        let mut node = v.ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK))?;
        loop {
            let mut prev = node.prev_sibling();
            while let Some(s) = prev {
                match self.stat_effect(&s, d) {
                    Some(e @ (Effect::Truthy | Effect::NonNil)) => return Some(e),
                    // A statement that only narrows it leaves the value as it was.
                    Some(e) if writes_in(&e) => return None,
                    _ => {}
                }
                prev = s.prev_sibling();
            }
            let owner = node.parent()?.parent()?;
            node = match owner.kind() {
                FUNC_BODY | SOURCE_FILE => return None,
                // In a branch: its condition may say it (`if m then return acc, m end`).
                IF_STAT | ELSEIF_CLAUSE if owner.first_child().is_some_and(|c| self.checks(&c, d) == Some(true)) => {
                    return Some(self.guard(&owner.first_child()?, d));
                }
                ELSEIF_CLAUSE | ELSE_CLAUSE => owner.parent()?,
                _ => owner,
            };
        }
    }

    /// Whether every write of `d` in `stat` is the declaration of `d` again:
    /// `name, key = f(a)` for `local name, key = f(a)` (the same names, one
    /// call of the same text).
    pub(super) fn reruns_declaration(&self, stat: &SyntaxNode, d: usize, writes: &[&crate::names::NameRef]) -> bool {
        let Some(decl) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let text = |n: &SyntaxNode| self.text[n.text_range()].split_whitespace().collect::<String>();
        let names: Vec<String> = decl.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| text(&c)).collect();
        let Some(call) = decl
            .children()
            .find(|c| c.kind() == EXPR_LIST)
            .and_then(|l| l.first_child())
            .filter(|c| matches!(c.kind(), CALL_EXPR | METHOD_CALL_EXPR))
        else {
            return false;
        };
        let call = text(&call);
        writes.iter().all(|w| {
            let Some(assign) = crate::util::token_at(&self.root, w.range.start())
                .and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT))
            else {
                return false;
            };
            if !stat.text_range().contains_range(assign.text_range()) {
                return false;
            }
            let targets = assign.children().find(|c| c.kind() == VAR_LIST);
            let values = assign.children().find(|c| c.kind() == EXPR_LIST);
            let (Some(targets), Some(values)) = (targets, values) else { return false };
            let values: Vec<SyntaxNode> = values.children().collect();
            targets.children().map(|c| text(&c)).collect::<Vec<_>>() == names
                && values.len() == 1
                && text(&values[0]) == call
        })
    }

    /// Whether `d` of `local v, err = f()` has a sibling whose `return`
    /// pairing with it is known (see `sibling_effect`).
    pub(super) fn paired(&self, d: usize) -> bool {
        let Some(stat) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let names: Vec<TextRange> =
            stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        let Some(i) = names.iter().position(|r| r.contains_range(self.names.decls[d].range)) else { return false };
        let Some(call) = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else {
            return false;
        };
        (0..names.len()).filter(|j| *j != i).all(|j| {
            // Known when no row leaves the test or the value open.
            self.call_pairs(&call, i, j).is_some_and(|rows| rows.iter().all(|(a, b, _)| a.is_some() && b.is_some()))
        })
    }

    /// The rows pairing positions `j` (tested) and `i` of what `call`
    /// returns: from its body's `return` statements, else from another
    /// file's signatures (`---@return true, T` with `---@overload fun():
    /// false, nil`), one row each.
    pub(super) fn call_pairs(&self, call: &SyntaxNode, i: usize, j: usize) -> Pairs {
        let Some(body) = self.call_body(call) else {
            let fs = self.ext_funs(call).filter(|fs| fs.len() > 1)?;
            let at = |g: &FunType, k: usize| g.rets.get(k).map_or_else(|| name("nil"), |r| r.ty.clone());
            return Some(
                fs.iter()
                    .map(|g| {
                        let (tested, value) = (at(g, j), at(g, i));
                        (doc_truthy(self, &tested), doc_set(self, &value), matches!(tested, T::Bool(false)))
                    })
                    .collect(),
            );
        };
        let key = (body.text_range(), i, j);
        let known = self.pairs.borrow().get(&key).cloned();
        if known.as_ref().is_some_and(Option::is_none) {
            self.met_open(&MemoKey::Pair(key));
        }
        known.unwrap_or_else(|| {
            self.pairs.borrow_mut().insert(key, None);
            let (k, saved) = self.open_memo(MemoKey::Pair(key));
            let r = self.return_pairs(&body, i, j);
            self.pairs.borrow_mut().insert(key, r.clone());
            self.close_memo(&MemoKey::Pair(key), k, saved);
            r
        })
    }

    pub(super) fn condition_alias(&self, cond: &SyntaxNode, d: usize) -> Option<SyntaxNode> {
        let Target::Decl(a) = self.ref_at(cond.first_token()?.text_range())?.target else { return None };
        if a == d || self.written_decls().contains(&a) {
            return None;
        }
        let value = self.local_value(cond)?;
        if !matches!(value.kind(), BINARY_EXPR | UNARY_EXPR | PAREN_EXPR | NAME_EXPR) {
            return None;
        }
        // From the test to its use, or over the whole of a loop the use is in
        // and the test is not: `d` written late in the loop reaches the next turn.
        let outer = cond
            .ancestors()
            .filter(|n| matches!(n.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT))
            .filter(|n| !n.text_range().contains_range(value.text_range()))
            .last();
        let from = value.text_range().end();
        let to = outer.map_or(cond.text_range().start(), |l| l.text_range().end());
        let refs = &self.names.refs;
        let start = refs.partition_point(|r| r.range.start() < from);
        let written = refs[start..]
            .iter()
            .take_while(|r| r.range.start() < to)
            .any(|r| r.target == Target::Decl(d) && r.access == Access::Write);
        // Both in one function: a closure may run after `d` changed.
        let home = |n: &SyntaxNode| n.ancestors().find(|x| x.kind() == FUNC_BODY);
        (!written && home(&value) == home(cond)).then(|| Self::truth_of(value))
    }

    /// The part of `e` its truthiness comes from: `x or nil` and `x or false`
    /// are truthy just when `x` is (`key and f(key) or nil`).
    pub(super) fn truth_of(mut e: SyntaxNode) -> SyntaxNode {
        loop {
            while e.kind() == PAREN_EXPR
                && let Some(inner) = e.first_child()
            {
                e = inner;
            }
            let falsy = |n: &SyntaxNode| {
                n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| matches!(t.kind(), NIL_KW | FALSE_KW))
            };
            let or = e.kind() == BINARY_EXPR
                && e.children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))
                    .is_some_and(|t| t.kind() == OR_KW);
            match (or, e.first_child(), e.children().nth(1)) {
                (true, Some(l), Some(r)) if falsy(&r) => e = l,
                _ => return e,
            }
        }
    }

    /// The library function a local holds when its only value is the global
    /// (`local M = GetEntityMatrix`), for calls through it.
    pub(super) fn held_library_function(&self, e: &SyntaxNode) -> Option<String> {
        let v = self.local_value(e)?;
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        if v.kind() != NAME_EXPR
            || self.ref_at(v.first_token()?.text_range())?.target != Target::Global
            || self
                .names
                .refs
                .iter()
                .any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
        {
            return None;
        }
        let g = &self.text[v.text_range()];
        crate::library::library().get(g).iter().any(|i| i.function).then(|| g.to_string())
    }

    pub(super) fn local_value(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        if e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let stat = crate::util::token_at(&self.root, decl.range.start())?
            .parent_ancestors()
            .find(|a| a.kind() == LOCAL_STAT)?;
        let i = stat
            .children()
            .filter(|c| c.kind() == LOCAL_NAME)
            .position(|c| c.text_range().start() == decl.range.start())?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
    }

    /// A field of a type: class `---@field`s (parents too), `table<K, V>`,
    /// `T[]`, `{ k: T }`.
    pub(super) fn member_of_type(&self, t: &T, key: &Key) -> Option<T> {
        // Aliases may name themselves (`---@alias A A|nil`).
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return None;
        }
        self.depth.set(d + 1);
        let found = self.member_of_type_inner(t, key);
        self.depth.set(d);
        // A `readonly` field reads as its type.
        found.map(|f| match f {
            T::Generic(n, mut args) if n == crate::luacats::OP_READONLY && args.len() == 1 => args.remove(0),
            T::Optional(inner) => match *inner {
                T::Generic(n, mut args) if n == crate::luacats::OP_READONLY && args.len() == 1 => {
                    T::Optional(Box::new(args.remove(0)))
                }
                inner => T::Optional(Box::new(inner)),
            },
            f => f,
        })
    }

    /// Whether `key` of a `t` is a `readonly` field (of a table shape, a
    /// class or its parents, any member of a union).
    pub(crate) fn readonly_member(&self, t: &T, key: &Key) -> bool {
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return false;
        }
        self.depth.set(d + 1);
        let found = match t {
            T::Generic(n, args) if self.is_type_op(n) => {
                self.type_op(n, args, 0).is_some_and(|t| self.readonly_member(&t, key))
            }
            T::Optional(inner) => self.readonly_member(inner, key),
            T::Union(parts) => parts.iter().any(|p| self.readonly_member(p, key)),
            _ => self.type_fields(t).is_some_and(|fields| fields.iter().any(|f| f.key == *key && is_readonly(&f.ty))),
        };
        self.depth.set(d);
        found
    }

    pub(super) fn member_of_type_inner(&self, t: &T, key: &Key) -> Option<T> {
        match t {
            T::Generic(n, args) if self.is_type_op(n) => self.member_of_type(&self.type_op(n, args, 0)?, key),
            T::Optional(inner) => self.member_of_type(inner, key),
            T::Union(parts) => {
                let found: Vec<T> = parts.iter().filter_map(|p| self.member_of_type(p, key)).collect();
                (!found.is_empty()).then(|| union(found))
            }
            T::Array(inner) => matches!(key, Key::Index(_)).then(|| (**inner).clone()),
            // `[A, B]`: `[2]` is `B`.
            T::Tuple(items) => match key {
                Key::Index(T::Int(i)) if *i >= 1 => items.get(*i as usize - 1).cloned(),
                _ => None,
            },
            T::Generic(n, args) if n == "table" && args.len() == 2 => Some(args[1].clone()),
            T::Str(..) => self.member_of_type(&name("string"), key),
            T::Table(fields) => fields
                .iter()
                .find(|f| &f.key == key)
                .or_else(|| {
                    let Key::Index(k) = key else { return None };
                    fields
                        .iter()
                        .find(|f| matches!(&f.key, Key::Index(w) if numeric(w).is_some() && numeric(k).is_some()))
                })
                // `{ [string]: T }`: `t.x` and `t['x']`.
                .or_else(|| {
                    matches!(key, Key::Name(_) | Key::Index(T::Str(..)))
                        .then(|| fields.iter().find(|f| matches!(&f.key, Key::Index(w) if is(w, "string"))))
                        .flatten()
                })
                // `{ x?: integer }`: `t.x` is `integer?`.
                .map(|f| {
                    if f.optional && !matches!(f.ty, T::Optional(_)) {
                        T::Optional(Box::new(f.ty.clone()))
                    } else {
                        f.ty.clone()
                    }
                }),
            T::Generic(n, args) if self.class_def(n).is_some_and(|c| !c.generics.is_empty()) => {
                let c = self.class_def(n)?;
                let map: HashMap<String, T> = c.generics.iter().cloned().zip(args.iter().cloned()).collect();
                let outer = self.generic_args.replace(true);
                let t = self.member_of_type(&name(n), key);
                self.generic_args.set(outer);
                match t {
                    Some(t) => Some(subst(&t, &map, &c.generics, true)),
                    // `---@class Wrap<K, V>: { [K]: V }`: the parent with the
                    // arguments put in (`{ [string]: boolean }`), then the key.
                    None => c
                        .parent_types
                        .iter()
                        .filter(|p| table_like(p))
                        .find_map(|p| self.member_of_type(&subst(p, &map, &c.generics, true), key)),
                }
            }
            T::Name(n) => {
                if let Some(a) = self.aliases.get(n) {
                    return self.member_of_type(&a.clone(), key);
                }
                let k = match key {
                    Key::Name(k) => k.clone(),
                    Key::Index(kt) => {
                        let def = self.class_def(n)?;
                        let fits = |want: &T| match (want, kt) {
                            (w, k) if w == k => true,
                            (w, k) => numeric(w).is_some() && numeric(k).is_some() || is(w, "any"),
                        };
                        // `[2]` before any numeric key.
                        if let Some(v) = def
                            .indexes
                            .iter()
                            .find(|(want, _)| want == kt)
                            .or_else(|| def.indexes.iter().find(|(want, _)| fits(want)))
                            .map(|(_, v)| v.clone())
                        {
                            return Some(v);
                        }
                        // `---@class listB<T>: { [integer]: T }`, `: T[]`, `: table<K, V>`; a
                        // generic class named bare has `any` for its generics.
                        let (parents, generics) = (def.parent_types.clone(), def.generics.clone());
                        let found =
                            parents.iter().filter(|p| table_like(p)).find_map(|p| self.member_of_type(p, key))?;
                        if !generics.is_empty() && !self.generic_args.get() {
                            let map: HashMap<String, T> = generics.iter().map(|g| (g.clone(), name("any"))).collect();
                            return Some(subst(&found, &map, &generics, true));
                        }
                        return Some(found);
                    }
                };
                let k = &k;
                // Each class with what its generics stand for (`Bar: Foo<integer>`).
                let mut todo: Vec<(String, HashMap<String, T>)> = vec![(n.clone(), HashMap::default())];
                // A string's members: `---@class stringlib` of this file too.
                if n == "string" {
                    todo.push(("stringlib".to_string(), HashMap::default()));
                }
                let mut seen = crate::fx::HashSet::default();
                let mut chain = Vec::new();
                // `---@class Wrap<K, V>: { [K]: V }`: what a table type among the
                // parents gives, when no class on the way declares the field.
                let mut from_table: Option<T> = None;
                while let Some((c, bound)) = todo.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 32 {
                        continue;
                    }
                    chain.push(c.clone());
                    let lib;
                    let def = match self.declared_class(&c) {
                        Some(d) => d,
                        None => {
                            lib = crate::library::classes().get(&c).and_then(|v| v.first());
                            match lib {
                                Some(d) => d,
                                None => continue,
                            }
                        }
                    };
                    // What the class's generics stand for here.
                    let bind = |ty: T| {
                        // A generic class named bare (`---@type Storage`): its `T` is `any`.
                        if c == *n && !def.generics.is_empty() && !self.generic_args.get() {
                            let map: HashMap<String, T> =
                                def.generics.iter().map(|g| (g.clone(), name("any"))).collect();
                            return subst(&ty, &map, &def.generics, true);
                        }
                        if !bound.is_empty() {
                            let gens: Vec<String> = bound.keys().cloned().collect();
                            return subst(&ty, &bound, &gens, true);
                        }
                        ty
                    };
                    let same: Vec<&T> = def.fields.iter().filter(|f| &f.name == k).map(|f| &f.ty).collect();
                    if let Some(first) = same.first() {
                        // A function field declared on several lines is each of them.
                        let ty = if same.len() > 1 && same.iter().all(|t| matches!(t, T::Fun(_))) {
                            T::Union(same.iter().map(|t| (*t).clone()).collect())
                        } else {
                            (*first).clone()
                        };
                        // `---@field x self`: the class itself.
                        let ty = if is(&ty, "self") { name(n) } else { ty };
                        return Some(bind(ty));
                    }
                    if from_table.is_none() {
                        from_table = def
                            .parent_types
                            .iter()
                            .filter(|p| table_like(p))
                            .find_map(|p| self.member_of_type(&bind(p.clone()), &Key::Name(k.clone())));
                    }
                    for p in &def.parent_types {
                        match p {
                            T::Generic(pn, args) => {
                                let pg = self.class_def(pn).map(|d| d.generics.clone()).unwrap_or_default();
                                let outer: Vec<String> = bound.keys().cloned().collect();
                                let map: HashMap<String, T> =
                                    pg.into_iter().zip(args.iter().map(|a| subst(a, &bound, &outer, false))).collect();
                                todo.push((pn.clone(), map));
                            }
                            T::Name(pn) => todo.push((pn.clone(), HashMap::default())),
                            _ => {}
                        }
                    }
                    if def.parent_types.is_empty() {
                        todo.extend(def.parents.iter().map(|p| (p.clone(), HashMap::default())));
                    }
                }
                // Written on the class's variable, seen through any value of it;
                // else a `---@field [string] T` of the class.
                chain
                    .iter()
                    .find_map(|c| self.written_member(c, k))
                    // or, for another file's class, what that file writes on it.
                    .or_else(|| chain.iter().find_map(|c| self.ext_written_member(c, k)))
                    .or_else(|| {
                        chain.iter().find_map(|c| {
                            self.class_def(c).and_then(|def| {
                                def.indexes.iter().find(|(kt, _)| is(kt, "string")).map(|(_, v)| v.clone())
                            })
                        })
                    })
                    .or(from_table)
            }
            _ => None,
        }
    }
}
