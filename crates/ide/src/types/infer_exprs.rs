//! Aliases, type operators (`keyof`, `typeof`, `Partial`, ...), a global's
//! type and an expression's type.

use super::*;

impl<'a> Infer<'a> {
    /// Members that name a union alias (`---@alias L string|table`) become
    /// its members, for a type test to keep or drop each.
    pub(super) fn open_aliases(&self, parts: Vec<T>) -> Vec<T> {
        parts
            .into_iter()
            .flat_map(|m| match &m {
                T::Name(n) if matches!(self.aliases.get(n), Some(T::Union(_) | T::Optional(_))) => {
                    members_of(&self.expand(&m))
                }
                _ => vec![m],
            })
            .collect()
    }

    pub(super) fn expand(&self, t: &T) -> T {
        match t {
            // An alias of an operator (`type MT = typeof M`): what it stands for.
            T::Name(n) => match self.aliases.get(n) {
                Some(body @ T::Generic(op, _)) if self.is_type_op(op) => self.expand(body),
                Some(body) => body.clone(),
                None => t.clone(),
            },
            T::Optional(inner) => self.expand(inner),
            // What the operator stands for, expanded under the same depth
            // guard (`---@type typeof x` above `local x` names itself).
            T::Generic(n, args) if self.is_type_op(n) => {
                let d = self.depth.get();
                if d >= MAX_DEPTH {
                    self.guess();
                    return t.clone();
                }
                self.depth.set(d + 1);
                let found = self.type_op(n, args, 0).map(|r| self.expand(&r));
                self.depth.set(d);
                found.unwrap_or_else(|| t.clone())
            }
            _ => t.clone(),
        }
    }

    /// `A & B`, `keyof T`, `T['k']` and TypeScript's utility types
    /// (`Partial<T>`), unless a class or alias of that name is declared.
    pub(super) fn is_type_op(&self, n: &str) -> bool {
        n.starts_with('@')
            || (crate::luacats::UTILITY_TYPES.contains(&n)
                && self.class_def(n).is_none()
                && !self.aliases.contains_key(n))
    }

    /// A type operator as the type it stands for, in the forms the engine
    /// knows (a table shape, a union, a field's type); None when an operand
    /// is not known here.
    /// `depth`: the cast depth of the caller, which the casts inside go on
    /// from (they never restart at 0).
    pub(super) fn type_op(&self, n: &str, args: &[T], depth: usize) -> Option<T> {
        let d = self.depth.get();
        if d >= MAX_DEPTH || depth > 8 {
            self.guess();
            return None;
        }
        self.depth.set(d + 1);
        let found = self.type_op_inner(n, args, depth);
        self.depth.set(d);
        found
    }

    pub(super) fn type_op_inner(&self, n: &str, args: &[T], depth: usize) -> Option<T> {
        use crate::luacats::{OP_AND, OP_INDEX, OP_KEYOF, OP_READONLY, OP_TYPEOF, TableField};
        let first = args.first()?;
        // The string literals of a key type (`'a'|'b'`).
        let names = |k: &T| -> Option<Vec<String>> {
            members_of(&self.expand(k))
                .into_iter()
                .map(|m| match m {
                    T::Str(s, _) => Some(s),
                    _ => None,
                })
                .collect()
        };
        let shape = |fields: Vec<TableField>| Some(T::Table(fields));
        let nonempty = |parts: Vec<T>| if parts.is_empty() { name("never") } else { union(parts) };
        Some(match n {
            OP_KEYOF => nonempty(
                self.type_fields(first)?
                    .into_iter()
                    .filter_map(|f| match f.key {
                        Key::Name(k) => Some(T::Str(k, crate::luacats::Quote(false))),
                        _ => None,
                    })
                    .collect(),
            ),
            OP_INDEX => {
                let mut found = Vec::new();
                for k in members_of(&self.expand(args.get(1)?)) {
                    let key = match k {
                        T::Str(s, _) => Key::Name(s),
                        k => Key::Index(k),
                    };
                    // `Api['f']` of another file's class: also what that file writes on it.
                    let ext = || match (first, &key) {
                        (T::Name(c), Key::Name(k)) => self.ext_written_member(c, k),
                        _ => None,
                    };
                    found.push(self.member_of_type(first, &key).or_else(ext)?);
                }
                nonempty(found)
            }
            OP_AND => {
                let mut out: Vec<TableField> = Vec::new();
                for a in args {
                    for f in self.type_fields(a)? {
                        match out.iter_mut().find(|o| o.key == f.key) {
                            // Both have it: the narrower type (`string & 'a'` is `'a'`).
                            Some(o) => {
                                if self.cast(&f.ty, &o.ty, depth + 1) == Some(true) {
                                    o.ty = f.ty;
                                }
                                o.optional &= f.optional;
                            }
                            None => out.push(f),
                        }
                    }
                }
                return shape(out);
            }
            "Partial" => {
                return shape(
                    self.type_fields(first)?.into_iter().map(|f| TableField { optional: true, ..f }).collect(),
                );
            }
            "Required" => {
                return shape(
                    self.type_fields(first)?
                        .into_iter()
                        .map(|f| TableField { optional: false, ty: non_nil(f.ty), ..f })
                        .collect(),
                );
            }
            OP_READONLY => first.clone(),
            OP_TYPEOF => {
                let T::Name(path) = first else { return None };
                let mut parts = path.split('.');
                let mut t = self.value_type_by_name(parts.next()?)?;
                for p in parts {
                    t = self.member_of_type(&t, &Key::Name(p.to_string()))?;
                }
                t
            }
            // A type predicate is the `boolean` the function returns.
            "TypeGuard" => name("boolean"),
            "Readonly" => match self.type_fields(first) {
                Some(fields) => {
                    return shape(fields.into_iter().map(|f| TableField { ty: readonly(f.ty), ..f }).collect());
                }
                None => first.clone(),
            },
            "Pick" | "Omit" => {
                let keep = names(args.get(1)?)?;
                let pick = n == "Pick";
                return shape(
                    self.type_fields(first)?
                        .into_iter()
                        .filter(|f| matches!(&f.key, Key::Name(k) if keep.contains(k)) == pick)
                        .collect(),
                );
            }
            "Record" => match names(first) {
                Some(keys) => {
                    let v = args.get(1)?.clone();
                    return shape(
                        keys.into_iter()
                            .map(|k| TableField { key: Key::Name(k), ty: v.clone(), optional: false })
                            .collect(),
                    );
                }
                None => T::Generic("table".to_string(), vec![first.clone(), args.get(1)?.clone()]),
            },
            "Exclude" | "Extract" => {
                let e = args.get(1)?;
                let keep = n == "Extract";
                nonempty(
                    members_of(&self.expand(first))
                        .into_iter()
                        .filter(|m| (self.cast(m, e, depth + 1) == Some(true)) == keep)
                        .collect(),
                )
            }
            "NonNullable" => non_nil(self.expand(first)),
            "ReturnType" => match self.expand(first) {
                T::Fun(f) => f.rets.first().map(|r| r.ty.clone()).unwrap_or_else(|| name("nil")),
                _ => return None,
            },
            "Parameters" => match self.expand(first) {
                T::Fun(f) => T::Tuple(f.params.iter().map(|p| p.ty.clone().unwrap_or_else(|| name("any"))).collect()),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// The named fields of a table shape or a class (parents included, the
    /// nearest first), for the type operators.
    pub(super) fn type_fields(&self, t: &T) -> Option<Vec<crate::luacats::TableField>> {
        use crate::luacats::TableField;
        match self.expand(t) {
            T::Table(fields) => Some(fields),
            T::Name(c) => {
                self.class_def(&c)?;
                let mut out: Vec<TableField> = Vec::new();
                let mut todo = vec![c];
                let mut seen = crate::fx::HashSet::default();
                while let Some(c) = todo.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = self.class_def(&c) else { continue };
                    for f in &def.fields {
                        if out.iter().any(|o| matches!(&o.key, Key::Name(k) if *k == f.name)) {
                            continue;
                        }
                        let (ty, optional) = match &f.ty {
                            T::Optional(inner) => ((**inner).clone(), true),
                            ty => (ty.clone(), false),
                        };
                        out.push(TableField { key: Key::Name(f.name.clone()), ty, optional });
                    }
                    todo.extend(def.parents.iter().rev().cloned());
                }
                Some(out)
            }
            _ => None,
        }
    }

    pub(super) fn global_type(&self, global: &str) -> T {
        if let Some(known) = self.globals.borrow().get(global) {
            if known.is_none() {
                self.met_open(&MemoKey::Global(global.to_string()));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.globals.borrow_mut().insert(global.to_string(), None);
        let (k, saved) = self.open_memo(MemoKey::Global(global.to_string()));
        let t = self.global_type_inner(global);
        if self.exhausted.get() {
            self.globals.borrow_mut().remove(global);
        } else {
            self.globals.borrow_mut().insert(global.to_string(), Some(t.clone()));
        }
        self.close_memo(&MemoKey::Global(global.to_string()), k, saved);
        t
    }

    pub(super) fn global_type_inner(&self, global: &str) -> T {
        if let Some(t) = self.ext_globals.get(global) {
            return t.clone();
        }
        self.deeper(|| {
            let mut parts = Vec::new();
            for r in
                self.names.refs.iter().filter(|r| {
                    r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == global
                })
            {
                let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else {
                    continue;
                };
                if let Some(v) = self.assigned_value(&e) {
                    parts.push(v);
                } else if e.kind() == FUNC_NAME {
                    // `function Y() end`, wherever it is in the file.
                    parts.push(name("function"));
                }
            }
            // `rawset(_G, 'Name', value)`.
            for call in self.root.descendants().filter(|n| n.kind() == CALL_EXPR) {
                let Some(callee) = call.first_child() else { continue };
                if self.builtin(&callee) != "rawset" {
                    continue;
                }
                let args: Vec<SyntaxNode> =
                    call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
                if args.len() == 3
                    && &self.text[args[0].text_range()] == "_G"
                    && crate::util::unquote(&self.text[args[1].text_range()]) == Some(global)
                {
                    let tags = call
                        .ancestors()
                        .find(|a| a.kind() == CALL_STAT)
                        .map(|s| stat_tags(self.text, &s))
                        .unwrap_or_default();
                    match tags.into_iter().find_map(|t| match t {
                        Tag::Class { name: c, .. } => Some(c),
                        _ => None,
                    }) {
                        Some(c) => parts.push(name(&c)),
                        None => parts.push(self.expr_type(&args[2])),
                    }
                }
            }
            if parts.is_empty() {
                // The library's declared type for a global it defines.
                if let Some(item) = crate::library::library().get(global).iter().find(|i| i.function) {
                    let _ = item;
                    return name("function");
                }
                // A table global of the library (`math`): its class (`mathlib`).
                // Not `_G`: its fields are every global, set in any file.
                if global != "_G"
                    && let Some(c) = crate::library::global_class(global)
                {
                    return name(&c);
                }
                return unknown();
            }
            union(parts)
        })
    }

    pub(super) fn expr_type(&self, e: &SyntaxNode) -> T {
        let key = (e.text_range(), e.kind());
        if let Some(known) = self.exprs.borrow().get(&key) {
            if known.is_none() {
                self.met_open(&MemoKey::Expr(key));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.exprs.borrow_mut().insert(key, None);
        let (k, saved) = self.open_memo(MemoKey::Expr(key));
        let t = match self.cast_after(e) {
            // `--[[@as const]]`: the value's literal shape.
            Some(t) if is(&t, "const") => self.deeper(|| self.const_shape(e, 0)),
            Some(t) => t,
            None => self.deeper(|| self.expr_type_inner(e)),
        };
        self.exprs.borrow_mut().insert(key, Some(t.clone()));
        self.close_memo(&MemoKey::Expr(key), k, saved);
        t
    }

    pub(super) fn cast_after(&self, e: &SyntaxNode) -> Option<T> {
        cast_after(e)
    }

    pub(super) fn expr_type_inner(&self, e: &SyntaxNode) -> T {
        match e.kind() {
            LITERAL_EXPR => e.first_token().and_then(|t| token_kind_type(&t)).unwrap_or_else(unknown),
            // `{...}` alone is an array of what `...` holds.
            TABLE_EXPR => match e.children().collect::<Vec<_>>().as_slice() {
                [f] if f.kind() == FIELD_POS && f.first_child().is_some_and(|v| v.kind() == VARARG_EXPR) => {
                    T::Array(Box::new(self.vararg_type(f)))
                }
                _ => name("table"),
            },
            FUNCTION_EXPR => name("function"),
            VARARG_EXPR => self.vararg_type(e),
            PAREN_EXPR => e.first_child().map_or_else(unknown, |c| self.expr_type(&c)),
            NAME_EXPR => {
                let Some(tok) = e.first_token() else { return unknown() };
                match self.ref_at(tok.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => self.read_type(e, d),
                    Some(Target::Global) => self.global_read(e, tok.text()),
                    None => unknown(),
                }
            }
            UNARY_EXPR => {
                let op = e.first_token().map(|t| t.kind());
                let operand = e.first_child().map(|c| self.expr_type(&c));
                let op_name = match op {
                    Some(MINUS) => "unm",
                    Some(HASH) => "len",
                    Some(TILDE) => "bnot",
                    _ => "",
                };
                if let Some(t) = operand.as_ref().and_then(|o| self.operator(o, op_name, None)) {
                    return t;
                }
                match op {
                    Some(NOT_KW) => name("boolean"),
                    Some(HASH) => name("integer"),
                    Some(TILDE) => name("integer"),
                    Some(MINUS) => match operand.as_ref().and_then(numeric) {
                        Some(true) => name("integer"),
                        _ => name("number"),
                    },
                    _ => unknown(),
                }
            }
            BINARY_EXPR => self.binary_type(e),
            CALL_EXPR | METHOD_CALL_EXPR => self.call_returns(e).into_iter().next().unwrap_or_else(|| name("nil")),
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return unknown() };
                // `exports['res']` / `exports.res`: the resource's export proxy, a
                // table its calls are typed through.
                if crate::api::exports_key(self.text, self.names, e).is_some() {
                    return name("table");
                }
                let key = match crate::lint::field_name(e) {
                    Some(f) => Key::Name(f.text().to_string()),
                    None => match e.children().nth(1) {
                        Some(k) if k.kind() == LITERAL_EXPR => {
                            let s = &self.text[k.text_range()];
                            match crate::util::unquote(s) {
                                Some(v) => Key::Name(v.to_string()),
                                None => Key::Index(s.parse::<i64>().map(T::Int).unwrap_or_else(|_| self.expr_type(&k))),
                            }
                        }
                        Some(k) => Key::Index(self.expr_type(&k)),
                        None => return unknown(),
                    },
                };
                let t = self.index_type(&object, &key);
                if has_unknown(&t)
                    && let Some(w) = self.path_write(e)
                {
                    return w;
                }
                // A field a system's code sets under a computed key.
                if has_unknown(&t)
                    && let Key::Name(field) = &key
                    && let Some(f) = self.system_field(&object, field)
                {
                    return self.global_field_guarded(e, &object, field, f, true);
                }
                // A field other files set to literals (`Workspace::ext_global_fields`).
                if has_unknown(&t)
                    && let Some(f) = global_field_path(self.text, self.names, e).and_then(|p| self.ext_globals.get(&p))
                {
                    return match &key {
                        Key::Name(field) if object.kind() == NAME_EXPR => {
                            self.global_field_guarded(e, &object, field, f.clone(), false)
                        }
                        _ => f.clone(),
                    };
                }
                // A function another file writes on a global table, read as a
                // value (`local f = Ed.find`): its one signature.
                if has_unknown(&t)
                    && !self.ext_calls.is_empty()
                    && is_value_read(e)
                    && let Some(key) = callee_key(self.text, self.names, e)
                    && let Some([f]) = self.ext_funs_at(e, &key, None).as_deref()
                {
                    return T::Fun(Box::new(f.clone()));
                }
                // A function of a library table read as a value (`math.floor`).
                if has_unknown(&t)
                    && let Some(path) = global_field_path(self.text, self.names, e)
                    && crate::library::library().get(&path).iter().any(|i| i.function)
                {
                    return name("function");
                }
                match self.field_guard(e).or_else(|| self.field_flow(e, &t)) {
                    Some(f) if !has_unknown(&t) => self.apply_effect(t, f),
                    _ => t,
                }
            }
            _ => unknown(),
        }
    }
}
