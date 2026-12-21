//! What completion, hover and signature help show for a value: its kinds,
//! members, table keys, choices, shapes and signatures.

use super::*;

impl<'a> FileTypes<'a> {
    /// What a value surely is, as FiveM's native bridge sees it: each member
    /// of its type as `number`, `string`, `boolean`, `nil`, `table`, `function`
    /// or `vector`. None when one member is anything else (a class, `any`, a
    /// type the inference cannot tell).
    pub(crate) fn value_kinds(&self, e: &SyntaxNode) -> Option<Vec<&'static str>> {
        let t = self.inf.expr_type(e);
        if self.inf.exhausted.get() {
            return None;
        }
        let mut out: Vec<&'static str> = Vec::new();
        for m in members_of(&t) {
            let kind = match &m {
                T::Int(_) => "number",
                T::Str(..) => "string",
                T::Bool(_) => "boolean",
                T::Fun(_) => "function",
                T::Table(_) | T::Array(_) | T::Tuple(_) => "table",
                T::Generic(n, _) if n == "table" => "table",
                T::Name(n) => match n.as_str() {
                    "number" | "integer" => "number",
                    "string" => "string",
                    "boolean" => "boolean",
                    "nil" => "nil",
                    "table" => "table",
                    "function" => "function",
                    "vector2" | "vector3" | "vector4" | "quat" => "vector",
                    _ => return None,
                },
                _ => return None,
            };
            if !out.contains(&kind) {
                out.push(kind);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The expression is a string (`('%s'):`, a local holding one).
    pub(crate) fn is_string(&self, e: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(e));
        is(&t, "string") || matches!(t, T::Str(..))
    }

    /// The fields completion offers after `e.` by its type: a class's
    /// `---@field`s with its parents' (Field), a shape's names, the entries of
    /// the table constructor the local was declared with (Enum for a literal
    /// value, Function for a function). Private fields show only on the class's
    /// own variable, protected ones on a variable of the class or a child
    /// class it declares. The second list: the fields hidden that way.
    pub(crate) fn member_items(&self, e: &SyntaxNode) -> (Vec<(String, MemberKind)>, Vec<String>) {
        use crate::luacats::Visibility;
        let inf = &self.inf;
        let mut out: Vec<(String, MemberKind)> = Vec::new();
        let mut hidden = Vec::new();
        let decl = (e.kind() == NAME_EXPR)
            .then(|| e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target))
            .flatten()
            .and_then(|t| match t {
                Target::Decl(d) => Some(d),
                Target::Global => None,
            });
        // `---@class B` on the variable's own statement.
        let own = decl.and_then(|d| inf.decl_stat(d)).and_then(|s| class_tag(inf.text, &s));
        let mut t = inf.expand_aliases(&non_nil(inf.expr_type(e)), 0);
        // A table global of the library (`utf8`): its class.
        if has_unknown(&t)
            && e.kind() == NAME_EXPR
            && decl.is_none()
            && let Some(c) = crate::library::global_class(&inf.text[e.text_range()])
        {
            t = name(&c);
        }
        if let T::Name(class) | T::Generic(class, _) = &t {
            let mut stack = vec![class.clone()];
            let mut seen: Vec<String> = Vec::new();
            while let Some(c) = stack.pop() {
                if seen.contains(&c) || seen.len() > 16 {
                    continue;
                }
                let defs: Vec<&crate::api::ClassDef> = match inf.classes.get(&c) {
                    Some(d) => vec![d],
                    None => crate::library::classes().get(&c).map(|v| v.iter().collect()).unwrap_or_default(),
                };
                for def in defs {
                    for f in &def.fields {
                        let visible = match f.visibility {
                            Some(Visibility::Private) => own.as_deref() == Some(def.name.as_str()),
                            Some(Visibility::Protected) => own.is_some() && own.as_deref() == Some(class.as_str()),
                            _ => true,
                        };
                        if !visible {
                            hidden.push(f.name.clone());
                        } else if !out.iter().any(|(n, _)| *n == f.name) {
                            out.push((f.name.clone(), MemberKind::Field));
                        }
                    }
                    // `---@field ['with quotes'] integer`.
                    for (k, _) in &def.indexes {
                        if let T::Str(s, _) = k
                            && !out.iter().any(|(n, _)| n == s)
                        {
                            out.push((s.clone(), MemberKind::Field));
                        }
                    }
                    stack.extend(def.parents.iter().rev().cloned());
                }
                seen.push(c);
            }
        }
        if let T::Table(shape) = &t {
            for f in shape {
                let name = match &f.key {
                    Key::Name(n) => n.clone(),
                    Key::Index(T::Int(i)) => i.to_string(),
                    Key::Index(T::Str(s, _)) => s.clone(),
                    _ => continue,
                };
                out.push((name, MemberKind::Field));
            }
        }
        let value = decl
            .and_then(|d| inf.decl_stat(d))
            .filter(|s| s.kind() == LOCAL_STAT)
            .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
            .and_then(|l| l.first_child());
        // `setmetatable(t, mt)` with `mt.__index = mt`: what the metatable's
        // `__index` table holds.
        if let Some(call) = value.as_ref().filter(|v| v.kind() == CALL_EXPR)
            && call.first_child().is_some_and(|c| inf.builtin(&c) == "setmetatable")
            && let Some(mt) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().nth(1))
            && let Some(Target::Decl(m)) = mt.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
        {
            let written = self.local_fields(m);
            if let Some(Some(index)) = written.iter().find(|(n, _)| n == "__index").map(|(_, v)| v.clone())
                && let Some(Target::Decl(target)) =
                    index.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
            {
                for (n, _) in self.local_fields(target) {
                    if !out.iter().any(|(o, _)| *o == n) {
                        out.push((n, MemberKind::Field));
                    }
                }
            }
        }
        // The constructor the local was declared with.
        if let Some(table) = value.filter(|t| t.kind() == TABLE_EXPR) {
            for f in table.children() {
                let key = match f.kind() {
                    FIELD_NAMED => f
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .find(|t| t.kind() == NAME)
                        .map(|t| t.text().to_string()),
                    FIELD_INDEXED => f
                        .first_child()
                        .filter(|k| k.kind() == LITERAL_EXPR)
                        .and_then(|k| k.first_token())
                        .filter(|t| t.kind() == STRING)
                        .map(|t| crate::util::lua_string(t.text())),
                    _ => None,
                };
                let (Some(key), Some(v)) = (key, f.children().last()) else { continue };
                let kind = match v.kind() {
                    LITERAL_EXPR if v.first_token().is_some_and(|t| t.kind() != NIL_KW) => MemberKind::Enum,
                    FUNCTION_EXPR => MemberKind::Function,
                    _ => MemberKind::Field,
                };
                if !out.iter().any(|(n, _)| *n == key) {
                    out.push((key, kind));
                }
            }
        }
        (out, hidden)
    }

    /// The fields a local's table gets: its constructor's and `x.f = v`
    /// writes, with the value when it is a name (`mt.__index = mt`).
    pub(super) fn local_fields(&self, d: usize) -> Vec<(String, Option<SyntaxNode>)> {
        let inf = &self.inf;
        let mut out: Vec<(String, Option<SyntaxNode>)> = Vec::new();
        if let Some(table) = inf
            .decl_stat(d)
            .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
            .and_then(|l| l.first_child())
            .filter(|t| t.kind() == TABLE_EXPR)
        {
            for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                if let Some(n) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) {
                    out.push((n.text().to_string(), f.children().last().filter(|v| v.kind() == NAME_EXPR)));
                }
            }
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(var) =
                crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| n.parent())
            else {
                continue;
            };
            if var.kind() != INDEX_EXPR || var.parent().is_none_or(|l| l.kind() != VAR_LIST) {
                continue;
            }
            let Some(field) = crate::lint::field_name(&var) else { continue };
            let stat = var.parent().and_then(|l| l.parent());
            let i = var.parent().and_then(|l| l.children().position(|c| c == var)).unwrap_or(0);
            let v = stat
                .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
                .and_then(|l| l.children().nth(i))
                .filter(|v| v.kind() == NAME_EXPR);
            out.push((field.text().to_string(), v));
        }
        out
    }

    /// The keys a table constructor may still get from the type its position
    /// asks for (a class's `---@field`s with its parents', a `{ x: T }`
    /// shape's names), sorted, each with whether it is optional.
    /// Whether the position of a table constructor asks for a type.
    pub(crate) fn wants_type(&self, table: &SyntaxNode) -> bool {
        self.inf.expected_type(table).is_some()
    }

    pub(crate) fn table_keys(&self, table: &SyntaxNode) -> Vec<(String, bool)> {
        let inf = &self.inf;
        let Some(want) = inf.expected_type(table) else { return Vec::new() };
        let want = inf.expand_aliases(&non_nil(want), 0);
        let mut keys: Vec<(String, bool)> = Vec::new();
        match &want {
            // A class of the library (`iolib`).
            T::Name(class) if !inf.classes.contains_key(class) => {
                for def in crate::library::classes().get(class).into_iter().flatten() {
                    for f in def.fields.iter().filter(|f| f.visibility.is_none()) {
                        if !keys.iter().any(|(n, _)| *n == f.name) {
                            keys.push((f.name.clone(), matches!(f.ty, T::Optional(_))));
                        }
                    }
                }
            }
            T::Name(class) => {
                let mut stack = vec![class.clone()];
                let mut seen = Vec::new();
                while let Some(c) = stack.pop() {
                    if seen.contains(&c) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = inf.classes.get(&c) else { continue };
                    for f in def.fields.iter().filter(|f| f.visibility.is_none()) {
                        if !keys.iter().any(|(n, _)| *n == f.name) {
                            keys.push((f.name.clone(), matches!(f.ty, T::Optional(_))));
                        }
                    }
                    stack.extend(def.parents.iter().rev().cloned());
                    seen.push(c);
                }
            }
            T::Table(shape) => {
                for f in shape {
                    if let Key::Name(n) = &f.key {
                        keys.push((n.clone(), f.optional || matches!(f.ty, T::Optional(_))));
                    }
                }
            }
            _ => {}
        }
        let written: Vec<String> = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .filter_map(|f| {
                f.children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string())
            })
            .collect();
        keys.retain(|(n, _)| !written.contains(n));
        keys.sort();
        keys
    }

    /// The literal values the position of `e` takes (LuaLS's enum completion):
    /// a call argument, the right side of `==` / `~=`, an assigned value, a
    /// constructor entry. `"a"` of `"a"|"b"` through aliases (the library's
    /// too), and an `---@enum`'s fields (`T.x`) and values, or its keys for
    /// `---@enum(key)`.
    pub(crate) fn value_choices(&self, e: &SyntaxNode) -> Vec<Choice> {
        let inf = &self.inf;
        let Some(want) = inf.value_want(e) else { return Vec::new() };
        self.choices_of(&want)
    }

    /// The values of `f 'x'`'s string, the call's only argument.
    pub(crate) fn bare_arg_choices(&self, call: &SyntaxNode) -> Vec<Choice> {
        let inf = &self.inf;
        let Some(callee) = call.first_child() else { return Vec::new() };
        let want = if call.kind() == CALL_EXPR
            && inf.function_body(&callee).is_none()
            && let Some(t) = inf.library_param(&callee, 0)
        {
            Some(t)
        } else {
            inf.callee_info(&callee).and_then(|i| i.params.first().cloned().flatten())
        };
        want.map(|w| self.choices_of(&w)).unwrap_or_default()
    }

    pub(super) fn choices_of(&self, want: &T) -> Vec<Choice> {
        let inf = &self.inf;
        let mut out = Vec::new();
        inf.choices(want, &mut out, 0);
        let mut seen = crate::fx::HashSet::default();
        out.retain(|c| seen.insert(c.clone()));
        out
    }

    /// The fields LuaLS's hover lists under a local (`core/hover/table.lua`):
    /// the entries of its constructor, the fields read or written on it, its
    /// class's `---@field`s and the members written on the class's own
    /// variables (parents' too), a shape's or a tuple's members. Private and
    /// protected members show only where LuaLS shows them. Sorted as LuaLS
    /// sorts them (names, then `[keys]`, `_names` last; by value when every
    /// entry is a number), `key: type = literal`; past `HOVER_FIELDS` a last
    /// `...(+n)`. None when there are none, or the value is a string.
    pub(crate) fn hover_fields(&self, d: usize, shown: Option<&str>, row: Option<T>) -> Option<Vec<String>> {
        let inf = &self.inf;
        let mut shape = Shape::default();
        let own = inf.decl_stat(d).and_then(|s| class_tag(inf.text, &s));
        self.local_shape(d, &mut shape, None);
        self.metatable_shape(d, &mut shape);
        let mut t = inf.expand_aliases(&non_nil(inf.decl_type(d)), 0);
        // A database row only the workspace types: its columns in place of
        // the unknown fields the file reads on it.
        if (has_unknown(&t) || is(&t, "any") || is_row_class(&t))
            && let Some(r) = row
        {
            t = r;
        }
        // The type the hover shows when the file alone does not know it (a
        // class of the workspace or the library).
        if (has_unknown(&t) || is(&t, "any"))
            && let Some(c) =
                shown.filter(|c| inf.classes.contains_key(*c) || crate::library::classes().contains_key(*c))
        {
            t = name(c);
        }
        if is(&t, "string") || matches!(t, T::Str(..)) {
            return None;
        }
        self.type_shape(&t, own.as_deref(), &mut shape, Some(d));
        shape.lines(self)
    }

    /// A type as LuaLS's hover shows it: aliases expanded, union members in
    /// LuaLS's order.
    pub(crate) fn hover_view(&self, t: &T) -> String {
        if !self.inf.expand_alias.get() {
            return infer_view(t, 5);
        }
        infer_view(&expand_with(t, &self.inf.aliases, 0), 5)
    }

    /// `hover.expandAlias` off: hover shows an alias by its name.
    pub(crate) fn expand_alias(self, on: bool) -> Self {
        self.inf.expand_alias.set(on);
        self
    }

    /// The shape of the class `self` stands for in a method of it.
    pub(crate) fn class_hover_fields(&self, class: &str) -> Option<Vec<String>> {
        let mut shape = Shape::default();
        self.type_shape(&name(class), Some(class), &mut shape, None);
        shape.lines(self)
    }

    /// What a local's own table holds: its constructor's entries and the
    /// fields read or written on it (`t.x = v`, `function t.f()`, `t.y`).
    pub(super) fn local_shape(&self, d: usize, shape: &mut Shape, class: Option<&str>) {
        let inf = &self.inf;
        if let Some(st) = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)
            && let Some(index) = st
                .children()
                .filter(|c| c.kind() == LOCAL_NAME)
                .position(|n| n.text_range().contains_range(inf.names.decls[d].range))
            && let Some(table) = st
                .children()
                .find(|c| c.kind() == EXPR_LIST)
                .and_then(|l| l.children().nth(index))
                .filter(|v| v.kind() == TABLE_EXPR)
        {
            self.constructor_shape(&table, shape);
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(tok) = crate::util::token_at(&inf.root, r.range.start()) else { continue };
            let Some(e) = tok.parent().filter(|p| p.kind() == NAME_EXPR) else {
                // `function t.f()` / `function t:f()`.
                if let Some(fname) = tok.parent().filter(|p| p.kind() == FUNC_NAME)
                    && fname.first_token().as_ref() == Some(&tok)
                {
                    let parts: Vec<SyntaxToken> = fname
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .filter(|t| t.kind() == NAME)
                        .collect();
                    if let [_, f] = parts.as_slice()
                        && let Some(stat) = fname.parent()
                    {
                        let vis = stat_tags(inf.text, &stat).into_iter().find_map(|t| match t {
                            Tag::Visibility(v) => Some(v),
                            _ => None,
                        });
                        let e = shape.entry(f.text().to_string());
                        e.types.push(name("function"));
                        e.visibility = e.visibility.or(vis);
                        e.class = e.class.clone().or(class.map(str::to_string));
                    }
                }
                continue;
            };
            let Some(parent) = e.parent() else { continue };
            if !matches!(parent.kind(), INDEX_EXPR | METHOD_CALL_EXPR) || parent.first_child().as_ref() != Some(&e) {
                continue;
            }
            let key = if parent.kind() == METHOD_CALL_EXPR {
                crate::api::method_name(&parent).map(|t| t.text().to_string())
            } else {
                match crate::lint::field_name(&parent) {
                    Some(n) => Some(n.text().to_string()),
                    None => parent.children().nth(1).and_then(|k| self.key_text(&k)),
                }
            };
            let Some(key) = key else { continue };
            // Written: `t.x = v` (a `---@type` above it gives the type).
            let mut value = None;
            let mut doc = None;
            let mut vis = None;
            if let Some(vars) = parent.parent().filter(|p| p.kind() == VAR_LIST)
                && let Some(stat) = vars.parent().filter(|s| s.kind() == ASSIGN_STAT)
            {
                let i = vars.children().position(|v| v == parent).unwrap_or(0);
                value = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i));
                for t in stat_tags(inf.text, &stat) {
                    match t {
                        Tag::Type { tys } if doc.is_none() => doc = tys.into_iter().next(),
                        Tag::Visibility(v) => vis = Some(v),
                        _ => {}
                    }
                }
            }
            let entry = shape.entry(key);
            entry.class = entry.class.clone().or(class.map(str::to_string));
            entry.visibility = entry.visibility.or(vis);
            match (doc, value) {
                (Some(t), _) => entry.types.push(t),
                (None, Some(v)) => entry.values.push(v),
                (None, None) => {}
            }
        }
    }

    /// `[k]` of a constructor or an index, by its literal value: written
    /// literals and the constants names hold (`[enum.a]`), not computed keys.
    pub(super) fn key_text(&self, k: &SyntaxNode) -> Option<String> {
        if !matches!(k.kind(), LITERAL_EXPR | UNARY_EXPR | NAME_EXPR | INDEX_EXPR | PAREN_EXPR)
            || (k.kind() == UNARY_EXPR && k.first_token().is_some_and(|t| t.kind() == HASH))
        {
            return None;
        }
        let v = crate::consts::literal_shown(&self.inf.root, self.inf.names, self.inf.text, k)?;
        Some(format!("[{v}]"))
    }

    pub(super) fn constructor_shape(&self, table: &SyntaxNode, shape: &mut Shape) {
        let mut position = 0;
        for f in table.children() {
            let (key, value) = match f.kind() {
                FIELD_NAMED => {
                    let Some(name) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)
                    else {
                        continue;
                    };
                    (name.text().to_string(), f.children().last())
                }
                FIELD_INDEXED => {
                    let parts: Vec<SyntaxNode> = f.children().collect();
                    let [k, v] = parts.as_slice() else { continue };
                    let Some(k) = self.key_text(k) else { continue };
                    (k, Some(v.clone()))
                }
                // `...` has no key of its own.
                FIELD_POS if f.first_child().is_some_and(|v| v.kind() == VARARG_EXPR) => continue,
                FIELD_POS => {
                    position += 1;
                    (format!("[{position}]"), f.children().next())
                }
                _ => continue,
            };
            if f.kind() != FIELD_POS
                && let Some(t) = field_doc_type(self.inf.text, &f)
            {
                let entry = shape.entry(key);
                entry.types.push(t);
                entry.typed_values.extend(value);
            } else if let Some(v) = value {
                shape.entry(key).values.push(v);
            }
        }
    }

    /// The members a type gives: a class's (with its parents'), a shape's, a
    /// tuple's.
    pub(super) fn type_shape(&self, t: &T, own: Option<&str>, shape: &mut Shape, skip: Option<usize>) {
        use crate::luacats::Visibility;
        let inf = &self.inf;
        match t {
            T::Name(class) | T::Generic(class, _)
                if inf.classes.contains_key(class) || crate::library::classes().contains_key(class) =>
            {
                // Parents of the variable's own class, for `---@protected`.
                let own_line = own.map(|o| self.class_line(o)).unwrap_or_default();
                for c in self.class_line(class) {
                    let defs: Vec<&crate::api::ClassDef> = match inf.classes.get(&c) {
                        Some(d) => vec![d],
                        None => crate::library::classes().get(&c).map(|v| v.iter().collect()).unwrap_or_default(),
                    };
                    for def in defs {
                        for f in &def.fields {
                            let (ty, optional) = match &f.ty {
                                T::Optional(i) => ((**i).clone(), true),
                                t => (t.clone(), false),
                            };
                            let e = shape.entry(f.name.clone());
                            // A child's `---@field` hides its parent's.
                            if e.declared {
                                continue;
                            }
                            e.declared = true;
                            e.types.push(ty);
                            e.optional |= optional;
                            e.visibility = e.visibility.or(f.visibility);
                            e.class = e.class.clone().or(Some(c.clone()));
                        }
                        for (k, v) in &def.indexes {
                            let key = match k {
                                T::Int(i) => format!("[{i}]"),
                                T::Str(s, _) => s.clone(),
                                _ => continue,
                            };
                            let (ty, optional) = match v {
                                T::Optional(i) => ((**i).clone(), true),
                                t => (t.clone(), false),
                            };
                            let e = shape.entry(key);
                            e.types.push(ty);
                            e.optional |= optional;
                        }
                    }
                    // The functions a library class's table holds (`utf8.char`).
                    if !inf.classes.contains_key(&c) {
                        for (k, ty) in crate::library::class_members(&c) {
                            let e = shape.entry(k);
                            if e.types.is_empty() && e.values.is_empty() {
                                e.declared = true;
                                e.class = e.class.clone().or(Some(c.clone()));
                                match ty {
                                    T::Optional(i) => {
                                        e.types.push(*i);
                                        e.optional = true;
                                    }
                                    t => e.types.push(t),
                                }
                            }
                        }
                    }
                    // Members written on the class's own variables.
                    for (i, decl) in inf.names.decls.iter().enumerate() {
                        if Some(i) == skip || !matches!(decl.kind, DeclKind::Local) {
                            continue;
                        }
                        let own_variable = |s: SyntaxNode| matches!(crate::luacats::own(&stat_tags(inf.text, &s)), Some(crate::luacats::Own::Class(n)) if n == c.as_str());
                        if inf.decl_stat(i).is_some_and(own_variable) {
                            self.local_shape(i, shape, Some(&c));
                        }
                    }
                }
                // Hide what the variable may not see.
                shape.entries.retain(|(_, e)| match (e.visibility, &e.class) {
                    (Some(Visibility::Private), Some(c)) => own == Some(c.as_str()),
                    (Some(Visibility::Protected), Some(c)) => own_line.contains(c),
                    _ => true,
                });
            }
            T::Tuple(items) => {
                for (i, ty) in items.iter().enumerate() {
                    shape.entry(format!("[{}]", i + 1)).types.push(ty.clone());
                }
            }
            T::Table(fields) => {
                for f in fields {
                    let key = match &f.key {
                        Key::Name(n) => n.clone(),
                        Key::Index(k) => format!("[{}]", crate::luacats::view(k)),
                    };
                    let e = shape.entry(key);
                    e.types.push(f.ty.clone());
                    e.optional |= f.optional;
                }
            }
            _ => {}
        }
    }

    /// A class and its parents, nearest first.
    pub(super) fn class_line(&self, class: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut stack = vec![class.to_string()];
        while let Some(c) = stack.pop() {
            if out.contains(&c) || out.len() > 16 {
                continue;
            }
            let parents: Vec<String> = match self.inf.classes.get(&c) {
                Some(d) => d.parents.clone(),
                None => crate::library::classes()
                    .get(&c)
                    .map(|v| v.iter().flat_map(|d| d.parents.clone()).collect())
                    .unwrap_or_default(),
            };
            stack.extend(parents.into_iter().rev());
            out.push(c);
        }
        out
    }

    /// A function's signature as LuaLS's hover writes it: `(a: any, b?: T,
    /// ...any)`, its return lines (`  -> T`, `  2. name: T`) and whether it
    /// is `---@async`.
    pub(crate) fn signature(&self, body: &SyntaxNode) -> (String, Vec<String>, bool) {
        let inf = &self.inf;
        let stat = body.parent().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        let tags = stat.map(|s| stat_tags(inf.text, &s)).unwrap_or_default();
        let mut params = Vec::new();
        for p in body
            .children()
            .filter(|c| c.kind() == PARAM_LIST)
            .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())
        {
            let Some(tok) = p.first_token() else { continue };
            if tok.kind() == DOT3 {
                let ty = tags
                    .iter()
                    .find_map(|t| match t {
                        Tag::Param { name, ty: Some(ty), .. } if name == "..." => Some(crate::luacats::view(ty)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "any".to_string());
                // Lua 5.5 names the varargs: `...args: T`.
                match p.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME) {
                    Some(name) => params.push(format!("...{}: {ty}", name.text())),
                    None => params.push(format!("...{ty}")),
                }
                continue;
            }
            params.push(match inf.param_type(&tok) {
                T::Optional(i) => format!("{}?: {}", tok.text(), crate::luacats::view(&i)),
                t => format!("{}: {}", tok.text(), crate::luacats::view(&t)),
            });
        }
        let doc: Vec<crate::luacats::FunRet> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        // A generic of the function shows open: `x: <T>`.
        let generics: Vec<String> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.iter().map(|(g, _)| g.clone()).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect();
        let open = |t: &T| {
            if generics.is_empty() {
                return crate::luacats::view(t);
            }
            let map: HashMap<String, T> = generics.iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
            crate::luacats::view(&subst(t, &map, &generics, true))
        };
        for (p, raw) in params.iter_mut().zip(
            body.children()
                .filter(|c| c.kind() == PARAM_LIST)
                .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>()),
        ) {
            if let Some(tok) = raw.first_token().filter(|t| t.kind() == NAME)
                && !generics.is_empty()
            {
                *p = match inf.param_type(&tok) {
                    T::Optional(i) => format!("{}?: {}", tok.text(), open(&i)),
                    t => format!("{}: {}", tok.text(), open(&t)),
                };
            }
        }
        let rets: Vec<(Option<String>, String)> = if doc.is_empty() {
            // `return y()` of a function nothing knows gives no value.
            let unknown_calls = body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| {
                let rs: Vec<SyntaxNode> = b
                    .descendants()
                    .filter(|n| {
                        n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)
                    })
                    .collect();
                !rs.is_empty()
                    && rs.iter().all(|r| {
                        r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().last()).is_some_and(
                            |e| {
                                e.kind() == CALL_EXPR
                                    && e.first_child()
                                        .filter(|c| c.kind() == NAME_EXPR)
                                        .and_then(|c| c.first_token())
                                        .is_some_and(|t| {
                                            inf.ref_at(t.text_range()).is_some_and(|r| r.target == Target::Global)
                                                && crate::library::library().get(t.text()).is_empty()
                                                && !inf.file_functions().contains_key(t.text())
                                        })
                            },
                        )
                    })
            });
            let found = inf.body_returns(body);
            if unknown_calls && found.iter().all(|t| is(t, "unknown")) {
                Vec::new()
            } else {
                found.iter().map(|t| (None, open(t))).collect()
            }
        } else {
            doc.into_iter()
                .map(|r| {
                    let ty =
                        if r.optional && !matches!(r.ty, T::Optional(_)) { T::Optional(Box::new(r.ty)) } else { r.ty };
                    if ty == T::Dots { (Some("...".to_string()), "unknown".to_string()) } else { (r.name, open(&ty)) }
                })
                .collect()
        };
        let lines = rets
            .into_iter()
            .enumerate()
            .map(|(i, (n, ty))| {
                let head = if i == 0 { "  -> ".to_string() } else { format!("  {}. ", i + 1) };
                match n.as_deref() {
                    Some("...") => format!("{head}...{ty}"),
                    Some(n) => format!("{head}{n}: {ty}"),
                    None => format!("{head}{ty}"),
                }
            })
            .collect();
        let is_async = tags.iter().any(|t| matches!(t, Tag::Async));
        (format!("({})", params.join(", ")), lines, is_async)
    }
}
