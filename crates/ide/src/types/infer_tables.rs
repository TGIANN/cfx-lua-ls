//! Tables: constructor keys and values, the writes that fill a table,
//! constructors of classes and globals, and casts (`--@as T`).

use super::*;

impl<'a> Infer<'a> {
    /// A table's key type and value types (`(all values, positional values)`).
    pub(super) fn key_value_types(&self, e: &SyntaxNode) -> (T, (T, T)) {
        // `x or {}`: the empty table adds no keys or values.
        if e.kind() == BINARY_EXPR
            && has_op(e, &[OR_KW])
            && let [l, r] = e.children().collect::<Vec<_>>().as_slice()
            && r.kind() == TABLE_EXPR
            && r.children().next().is_none()
        {
            // `T[]|nil` too: what `x` is when it is there.
            match self.expand(&non_nil(self.expr_type(l))) {
                T::Generic(n, args) if n == "table" && args.len() == 2 => {
                    return (args[0].clone(), (args[1].clone(), args[1].clone()));
                }
                T::Array(inner) => return (name("integer"), ((*inner).clone(), (*inner).clone())),
                _ => return self.key_value_types(l),
            }
        }
        let t = self.expr_type(e);
        match self.expand(&t) {
            T::Generic(n, args) if n == "table" && args.len() == 2 => {
                return (args[0].clone(), (args[1].clone(), args[1].clone()));
            }
            T::Array(inner) => return (name("integer"), ((*inner).clone(), (*inner).clone())),
            // A shape (a field another statement or module set to a constructor:
            // `M.LIST = { 'a' }`): its keys and values.
            T::Table(fields) if !fields.is_empty() && self.constructor(e).is_none() => {
                let mut keys = Vec::new();
                let (mut all, mut pos) = (Vec::new(), Vec::new());
                for f in fields {
                    match &f.key {
                        Key::Name(_) => keys.push(name("string")),
                        Key::Index(k) => {
                            let int = matches!(k, T::Int(_)) || is(k, "integer");
                            keys.push(if int { name("integer") } else { k.clone() });
                            if int {
                                pos.push(f.ty.clone());
                            }
                        }
                    }
                    all.push(f.ty.clone());
                }
                let opt = |v: Vec<T>| if v.is_empty() { unknown() } else { union(v) };
                return (opt(keys), (opt(all), opt(pos)));
            }
            _ => {}
        }
        let Some(ctor) = self.constructor(e) else { return (unknown(), (unknown(), unknown())) };
        // A list written in the loop (`ipairs({ 'a', 'b' })`) never changes:
        // its strings keep their literal types.
        let inline = e.kind() == TABLE_EXPR;
        let mut keys = Vec::new();
        let (mut all, mut pos) = (Vec::new(), Vec::new());
        for f in ctor.children() {
            let v = f
                .children()
                .last()
                .map(|v| {
                    literal_type(&v).filter(|t| inline && matches!(t, T::Str(..))).unwrap_or_else(|| self.expr_type(&v))
                })
                .unwrap_or_else(unknown);
            match f.kind() {
                FIELD_NAMED => keys.push(name("string")),
                FIELD_POS => {
                    keys.push(name("integer"));
                    pos.push(v.clone());
                }
                FIELD_INDEXED => keys.push(f.first_child().map(|k| self.expr_type(&k)).unwrap_or_else(unknown)),
                _ => continue,
            }
            all.push(v);
        }
        for (k, v) in self.table_writes(e) {
            match k {
                Some(Key::Name(_)) => keys.push(name("string")),
                Some(Key::Index(k)) => {
                    if numeric(&k).is_some() {
                        pos.push(v.clone());
                    }
                    keys.push(widen(&k));
                }
                // A key it already has: any of its values.
                None => pos.push(v.clone()),
            }
            all.push(v);
        }
        let opt = |v: Vec<T>| if v.is_empty() { unknown() } else { union(v) };
        (opt(keys), (opt(all), opt(pos)))
    }

    /// What the file writes into the table the name `holder` holds besides
    /// its constructor (`t.x = v`, `t[k] = v`, `function t.f() end`), in file
    /// order: each write's key and value type, for reads that stand for any of
    /// the table's values. A `nil` write removes, it adds no value (nor does
    /// the nil of `t[k] = c and v or nil`). The key is None for one the table
    /// already has (`for k in pairs(t) do t[k] = v end`). Only a plain name
    /// (`M.LIST[k] = v` is not followed).
    pub(super) fn table_writes(&self, holder: &SyntaxNode) -> TableWrites {
        let Some(tok) = holder.first_token().filter(|_| holder.kind() == NAME_EXPR) else { return Vec::new() };
        let Some(target) = self.ref_at(tok.text_range()).map(|r| r.target) else { return Vec::new() };
        // A global's references carry no name: the write's must match.
        let id = match target {
            Target::Decl(d) => (Some(d), String::new()),
            Target::Global => (None, tok.text().to_string()),
        };
        if let Some(w) = self.table_writes.borrow().get(&id) {
            if self.collecting.borrow().contains(&id) {
                self.guess();
            }
            return w.clone();
        }
        // A write whose value reads the table being collected (`local v =
        // t[a]` then `t[b] = f(v)`) sees an unknown value of it, as an
        // expression inside its own typing does: not the constructor's alone,
        // which would depend on which read came first.
        self.table_writes.borrow_mut().insert(id.clone(), vec![(None, unknown())]);
        self.collecting.borrow_mut().insert(id.clone());
        let same = |r: &TextRange| {
            self.ref_at(*r).is_some_and(|x| x.target == target) && (id.0.is_some() || self.text[*r] == id.1)
        };
        let mut found: Vec<(TextRange, &SyntaxNode)> =
            self.name_field_writes().values().flatten().filter(|(r, _)| same(r)).map(|(r, v)| (*r, v)).collect();
        found.sort_by_key(|(r, _)| r.start());
        let mut out = Vec::new();
        for (_, var) in found {
            if var.kind() == FUNC_NAME {
                if let Some(f) =
                    var.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).last()
                {
                    out.push((Some(Key::Name(f.text().to_string())), name("function")));
                }
                continue;
            }
            // The value first: a removal (`t[k] = nil`) is passed over before
            // its key, often the loop's own variable, is typed. What the table
            // already holds adds nothing (`added_value`).
            let v = match self.write_value(var).map(|w| self.added_value(&w, &same, 0)) {
                Some(Added::Own) => continue,
                Some(Added::Part(t)) => Some(t),
                Some(Added::Whole) | None => self.assigned_value(var),
            };
            let Some(v) = v.map(non_nil).filter(|v| !is(v, "nil")) else { continue };
            let key = match crate::lint::field_name(var) {
                Some(f) => Some(Key::Name(f.text().to_string())),
                None => {
                    let Some(k) = var.children().nth(1) else { continue };
                    match crate::util::unquote(&self.text[k.text_range()]).filter(|_| k.kind() == LITERAL_EXPR) {
                        Some(n) => Some(Key::Name(n.to_string())),
                        // Typing it would read the table being collected.
                        None if self.own_loop_key(&k, &same) => None,
                        None => Some(Key::Index(self.expr_type(&k))),
                    }
                }
            };
            out.push((key, v));
        }
        self.collecting.borrow_mut().remove(&id);
        if self.exhausted.get() {
            self.table_writes.borrow_mut().remove(&id);
        } else {
            self.table_writes.borrow_mut().insert(id, out.clone());
        }
        out
    }

    /// The table constructor an expression holds (a literal, or a local or
    /// global set to one).
    pub(super) fn constructor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        match e.kind() {
            TABLE_EXPR => Some(e.clone()),
            PAREN_EXPR => self.constructor(&e.first_child()?),
            NAME_EXPR => {
                let tok = e.first_token()?;
                let d = match self.ref_at(tok.text_range())?.target {
                    Target::Decl(d) => d,
                    Target::Global => return self.global_ctor(tok.text()),
                };
                let decl = &self.names.decls[d];
                if decl.kind != DeclKind::Local {
                    return None;
                }
                let dt = crate::util::token_at(&self.root, decl.range.start())?;
                let stat = dt.parent_ancestors().find(|a| a.kind() == LOCAL_STAT)?;
                let i = stat
                    .children()
                    .filter(|c| c.kind() == LOCAL_NAME)
                    .position(|c| c.text_range().start() == decl.range.start())?;
                let v = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
                match v.kind() {
                    TABLE_EXPR => Some(v),
                    // `local area = AREA`: the table the other local holds (always
                    // declared before this one, so the chain ends).
                    NAME_EXPR => self.constructor(&v),
                    _ => None,
                }
            }
            INDEX_EXPR => self.written_ctor(e),
            _ => None,
        }
    }

    /// The constructor a global holds when the file sets it once, to a
    /// constructor with no `---@type` or `---@class` over it (`KIND = { ... }`):
    /// read as a local's. Only when no other file writes it or a field of it
    /// (`globals_only_here`): their values would be missing. Its type stays
    /// what the global is given (`global_type`), only loops and reads take this.
    pub(super) fn global_ctor(&self, g: &str) -> Option<SyntaxNode> {
        if !self.globals_only_here.contains(g) {
            return None;
        }
        let mut writes = self
            .names
            .refs
            .iter()
            .filter(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == g);
        let w = writes.next()?;
        if writes.next().is_some() {
            return None;
        }
        let target = crate::util::token_at(&self.root, w.range.start())?.parent().filter(|t| t.kind() == NAME_EXPR)?;
        let list = target.parent().filter(|l| l.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|s| s.kind() == ASSIGN_STAT)?;
        if stat_tags(self.text, &stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return None;
        }
        let i = list.children().position(|c| c == target)?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)
    }

    /// `M.LIST` where the file writes `M.LIST = { ... }` once, on the same
    /// local or global `M`, and nowhere else: that constructor.
    pub(super) fn written_ctor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let field = crate::lint::field_name(e)?;
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let target = self.ref_at(object.first_token()?.text_range())?.target;
        let mut found = None;
        for (r, var) in self.name_field_writes().get(field.text()).into_iter().flatten() {
            if var.kind() != INDEX_EXPR || self.ref_at(*r).is_none_or(|r| r.target != target) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            let list = var.parent()?;
            let i = list.children().position(|c| c == *var)?;
            found = Some(list.parent()?.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?);
        }
        found.filter(|v| v.kind() == TABLE_EXPR)
    }

    /// Aliases replaced by what they name (once).
    /// Whether a value of type `c` fits where `p` is declared, in LuaLS's order
    /// (`vm.isSubType`, default settings): `None` when it cannot be told here
    /// (a type declared in another file, a generic, an alias, `fun` shapes).
    /// LuaLS `vm.canCastType`, what the type mismatch rules ask: `cast`, and
    /// a declaration that is only `nil` takes any value.
    pub(super) fn can_cast(&self, c: &T, p: &T) -> Option<bool> {
        if members_of(p).iter().all(|m| is(m, "nil")) {
            return Some(true);
        }
        self.cast(c, p, 0)
    }

    pub(super) fn cast(&self, c: &T, p: &T, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        // `Partial<T>`, `A & B`, `keyof T`: what they stand for.
        if let T::Generic(n, args) = c
            && self.is_type_op(n)
        {
            return self.cast(&self.type_op(n, args, depth + 1)?, p, depth + 1);
        }
        if let T::Generic(n, args) = p
            && self.is_type_op(n)
        {
            return self.cast(c, &self.type_op(n, args, depth + 1)?, depth + 1);
        }
        // `---@alias`, `---@enum`: their members.
        if let T::Name(n) = c
            && let Some(a) = self.aliases.get(n)
        {
            return self.cast(a, p, depth + 1);
        }
        if let T::Name(n) = p
            && let Some(a) = self.aliases.get(n)
        {
            if matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) {
                return None;
            }
            return self.cast(c, a, depth + 1);
        }
        // Every member of the value must fit.
        let all = |parts: &[T]| {
            let mut unsure = false;
            // `Lua.type.weakUnionCheck`: one member that fits is enough.
            let weak = self.weak_union.get() && parts.len() > 1;
            let mut any = false;
            for m in parts {
                match self.cast(m, p, depth + 1) {
                    Some(false) if !weak => return Some(false),
                    Some(false) => {}
                    None => unsure = true,
                    Some(true) => any = true,
                }
            }
            if weak && any {
                return Some(true);
            }
            if weak && !unsure {
                return Some(false);
            }
            if unsure { None } else { Some(true) }
        };
        // A value the inference could not fully tell.
        if depth == 0 && has_unknown(c) {
            return None;
        }
        // nil is not checked (LuaLS's `Lua.type.weakNilCheck`): the code may
        // test for it where the inference does not see.
        match c {
            T::Union(ms) => return all(ms),
            T::Optional(inner) if self.strict_nil.get() => return all(&[(**inner).clone(), name("nil")]),
            T::Optional(inner) => return self.cast(inner, p, depth + 1),
            _ => {}
        }
        if is(c, "nil") && self.strict_nil.get() {
            return self.takes_nil(p, depth);
        }
        if is(c, "nil") || is(c, "any") {
            return Some(true);
        }
        // What the inference could not tell.
        if is(c, "unknown") {
            return None;
        }
        // One member of the declaration is enough.
        let any = |parts: &[T]| {
            let mut unsure = false;
            for m in parts {
                match self.cast(c, m, depth + 1) {
                    Some(true) => return Some(true),
                    None => unsure = true,
                    Some(false) => {}
                }
            }
            if unsure { None } else { Some(false) }
        };
        match p {
            T::Union(ms) => return any(ms),
            T::Optional(inner) => return any(&[(**inner).clone(), name("nil")]),
            _ => {}
        }
        if is(p, "any") || is(p, "unknown") {
            return Some(true);
        }
        // `never` fits everything and takes only itself (what an exhaustive
        // check leaves is unknown here, so it is not reported); `void` takes
        // no value.
        if is(c, "never") {
            return Some(true);
        }
        if is(p, "never") || is(p, "void") {
            return Some(is(c, "void"));
        }
        match (c, p) {
            (T::Str(a, _), T::Str(b, _)) => return Some(a == b),
            (T::Int(a), T::Int(b)) => return Some(a == b),
            (T::Bool(a), T::Bool(b)) => return Some(a == b),
            _ => {}
        }
        if let (T::Generic(a, x), T::Generic(b, y)) = (c, p)
            && a == "table"
            && b == "table"
            && x.len() == 2
            && y.len() == 2
        {
            let mut unsure = false;
            for (m, w) in x.iter().zip(y) {
                match self.cast(m, w, depth + 1) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            return if unsure { None } else { Some(true) };
        }
        // `{ x: number }` where `{ x: number, y: number }` is declared: every
        // field the declaration needs must be there and fit.
        if let (T::Table(have), T::Table(want)) = (c, p) {
            let mut unsure = false;
            for w in want.iter().filter(|w| !w.optional && !maybe_nil(&w.ty)) {
                // `[1]` is one of `[number]`; a name is one of `[string]`.
                let same = |h: &crate::luacats::TableField| match (&h.key, &w.key) {
                    (a, b) if a == b => true,
                    (Key::Index(a), Key::Index(b)) => numeric(a).is_some() && numeric(b).is_some(),
                    (Key::Name(_), Key::Index(b)) => is(b, "string"),
                    _ => false,
                };
                let Some(h) = have.iter().find(|h| same(h)) else { return Some(false) };
                match self.cast(&h.ty, &w.ty, depth + 1) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            return if unsure { None } else { Some(true) };
        }
        let (ck, pk) = (self.cast_kind(c), self.cast_kind(p));
        // A literal declaration (`'a'|'b'`) takes a value of its base type only
        // when the value's literal is known.
        if matches!(p, T::Str(..) | T::Int(_) | T::Bool(_)) {
            return match (&ck, &pk) {
                (Kind::Basic(a), Kind::Basic(b))
                    if a == b || matches!((*a, *b), ("integer", "number") | ("number", "integer")) =>
                {
                    None
                }
                (Kind::Basic(_), Kind::Basic(_)) => Some(false),
                _ => None,
            };
        }
        match (ck, pk) {
            (Kind::Unknown, _) | (_, Kind::Unknown) => None,
            // A table with `__call` is callable.
            (Kind::Basic("table"), Kind::Basic("function")) => None,
            (Kind::Basic(a), Kind::Basic(b)) => {
                Some(a == b || matches!((a, b), ("integer", "number") | ("number", "integer")))
            }
            (Kind::Class(_), Kind::Basic("table")) | (Kind::Basic("table"), Kind::Class(_)) => Some(true),
            (Kind::Class(x), Kind::Class(y)) => {
                if x == y {
                    return Some(true);
                }
                self.class_extends(&x, &|n| n == y, 0)
            }
            (Kind::Class(x), Kind::Basic(b)) => self.class_extends(&x, &|n| n == b, 0),
            // `---@class A: string` takes a string.
            (Kind::Basic(a), Kind::Class(y)) => self.class_extends(&y, &|n| n == a, 0),
        }
    }

    /// Whether a declared type takes nil (`T?`, `T|nil`, `any`); `None` when
    /// it cannot be told.
    pub(super) fn takes_nil(&self, p: &T, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        match p {
            T::Optional(_) => Some(true),
            T::Union(ps) => {
                let mut unsure = false;
                for m in ps {
                    match self.takes_nil(m, depth + 1) {
                        Some(true) => return Some(true),
                        None => unsure = true,
                        Some(false) => {}
                    }
                }
                if unsure { None } else { Some(false) }
            }
            T::Name(n) if matches!(n.as_str(), "nil" | "any" | "unknown") => Some(true),
            T::Name(n) if let Some(a) = self.aliases.get(n) => self.takes_nil(a, depth + 1),
            T::Name(n) if BASIC.contains(&n.as_str()) || self.declared_class(n).is_some() => Some(false),
            T::Table(_) | T::Array(_) | T::Tuple(_) | T::Fun(_) | T::Str(..) | T::Int(_) | T::Bool(_) => Some(false),
            T::Generic(n, _) if n == "table" => Some(false),
            _ => None,
        }
    }

    /// Whether a class of this file has a parent `want` (at any depth): `None`
    /// when a parent is not a class of this file or a basic type.
    pub(super) fn class_extends(&self, class: &str, want: &dyn Fn(&str) -> bool, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        let def = self.declared_class(class)?;
        let mut unsure = false;
        for parent in &def.parents {
            if want(parent) {
                return Some(true);
            }
            if BASIC.contains(&parent.as_str()) {
                continue;
            }
            match self.class_extends(parent, want, depth + 1) {
                Some(true) => return Some(true),
                None => unsure = true,
                Some(false) => {}
            }
        }
        if unsure { None } else { Some(false) }
    }

    pub(super) fn cast_kind(&self, t: &T) -> Kind {
        match t {
            T::Name(n) => match BASIC.iter().find(|b| **b == n) {
                Some(b) => Kind::Basic(b),
                None if self.declared_class(n).is_some() && !self.aliases.contains_key(n) => Kind::Class(n.clone()),
                None => Kind::Unknown,
            },
            T::Str(..) => Kind::Basic("string"),
            T::Int(_) => Kind::Basic("integer"),
            T::Bool(_) => Kind::Basic("boolean"),
            T::Table(_) | T::Array(_) | T::Tuple(_) => Kind::Basic("table"),
            T::Generic(n, _) if n == "table" => Kind::Basic("table"),
            T::Fun(_) => Kind::Basic("function"),
            _ => Kind::Unknown,
        }
    }

    /// Whether a type names a literal (`1`, `'a'`, `true`) among its members,
    /// through aliases and enums.
    pub(super) fn wants_literal(&self, t: &T, depth: usize) -> bool {
        match t {
            T::Str(..) | T::Int(_) | T::Bool(_) => true,
            T::Optional(i) => self.wants_literal(i, depth),
            T::Union(ps) => ps.iter().any(|p| self.wants_literal(p, depth)),
            T::Name(n) if depth < 8 => self.aliases.get(n).is_some_and(|a| self.wants_literal(a, depth + 1)),
            T::Generic(n, args) if depth < 8 && self.is_type_op(n) => {
                self.type_op(n, args, 0).is_some_and(|a| self.wants_literal(&a, depth + 1))
            }
            _ => false,
        }
    }
}
