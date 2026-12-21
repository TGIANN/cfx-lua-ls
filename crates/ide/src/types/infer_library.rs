//! What a library parameter wants, literal choices (enums, aliases) and the
//! alias names shown for a view.

use super::*;

impl<'a> Infer<'a> {
    /// The type a value written at `e` should have, for `value_choices`.
    pub(super) fn value_want(&self, e: &SyntaxNode) -> Option<T> {
        let parent = e.parent()?;
        match parent.kind() {
            BINARY_EXPR => {
                let op = parent
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| matches!(t.kind(), EQ2 | NEQ))?;
                let lhs = parent.first_child().filter(|l| l != e && l.text_range().end() <= op.text_range().start())?;
                Some(self.held_type(&lhs))
            }
            EXPR_LIST if parent.parent().is_some_and(|s| s.kind() == ASSIGN_STAT) => {
                let i = parent.children().position(|c| c == *e)?;
                let var = parent.parent()?.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i)?;
                Some(self.held_type(&var))
            }
            ARG_LIST => {
                let call = parent.parent()?;
                let i = parent.children().position(|c| c == *e)?;
                let callee = call.first_child()?;
                if call.kind() == CALL_EXPR
                    && self.function_body(&callee).is_none()
                    && let Some(t) = self.library_param(&callee, i)
                {
                    return Some(t);
                }
                let method = call.kind() == METHOD_CALL_EXPR;
                let body = if method {
                    crate::api::method_name(&call).and_then(|m| self.method_body(&callee, m.text()))
                } else {
                    self.function_body(&callee)
                };
                let mut all: Vec<T> = self.expected_type(e).into_iter().collect();
                // `obj:m(|)` with a `fun(self, x: T)` field: its parameter.
                if all.is_empty()
                    && method
                    && body.is_none()
                    && let Some(m) = crate::api::method_name(&call)
                    && let Some(T::Fun(f)) =
                        self.member_of_type(&non_nil(self.expr_type(&callee)), &Key::Name(m.text().to_string()))
                    && let Some(t) = f.params.get(i + 1).and_then(|p| p.ty.clone())
                {
                    all.push(t);
                }
                // The `---@overload`s of the function: theirs too.
                if let Some(stat) = body.as_ref().and_then(|b| self.doc_stat_of(b)) {
                    for t in stat_tags(self.text, &stat) {
                        if let Tag::Overload(T::Fun(f)) = t {
                            let skip = usize::from(method && f.params.first().is_some_and(|p| p.name == "self"));
                            if let Some(ty) = f.params.get(i + skip).and_then(|p| p.ty.clone()) {
                                all.push(ty);
                            }
                        }
                    }
                }
                (!all.is_empty()).then(|| union(all))
            }
            _ => self.expected_type(e),
        }
    }

    /// The type a variable holds by its declaration (`---@type` on a local),
    /// else by what reads it here.
    pub(super) fn held_type(&self, v: &SyntaxNode) -> T {
        if v.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
        {
            let t = self.decl_type(d);
            if !has_unknown(&t) {
                return t;
            }
        }
        self.expr_type(v)
    }

    /// The type a library function takes for argument `i` of this call: its
    /// `---@param` lines and each `---@overload` the number of arguments fits,
    /// joined (`table.insert(t, v)` takes the two-parameter overload). A
    /// generic is bound by the other arguments (`table.insert(names, v)` with
    /// `names: string[]` takes a string), else stands for its bound (`ipairs`
    /// takes a table). None when one of them leaves it untyped or unbound.
    pub(super) fn library_arg_type(&self, callee: &SyntaxNode, args: &[SyntaxNode], i: usize) -> Option<T> {
        let path = dotted(callee)?;
        let lib = crate::library::library();
        let item = lib.get(&path).iter().map(crate::library::resolved).find(|i| i.doc.is_some())?;
        let (tags, _) =
            crate::luacats::parse_block(&crate::library::file_text(item.file)[item.doc?], TextSize::from(0));
        let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
        let bounds: Vec<(String, Option<T>)> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        let gens: Vec<String> = bounds.iter().map(|(g, _)| g.clone()).collect();
        let generic = |ty: T, sig: &[(String, Option<T>, bool)]| -> Option<T> {
            if gens.is_empty() || subst(&ty, &HashMap::default(), &gens, false) == ty {
                return Some(ty);
            }
            let mut map = HashMap::default();
            for (j, a) in args.iter().enumerate() {
                if j != i
                    && let Some((_, Some(p), _)) = sig.get(j)
                {
                    // An argument outside a generic's bound binds nothing
                    // (`math.max(s, 1)` with a string `s`: `Number` is the
                    // `1`'s, and `s` is the one that does not fit).
                    let got = self.expr_type(a);
                    let mut one = HashMap::default();
                    bind(p, &got, &gens, &mut one);
                    let fits = one.iter().all(|(g, t)| {
                        bounds
                            .iter()
                            .find(|(b, _)| b == g)
                            .and_then(|(_, b)| b.as_ref())
                            .is_none_or(|b| self.cast(t, b, 0) != Some(false))
                    });
                    if fits {
                        bind(p, &got, &gens, &mut map);
                    }
                }
            }
            match &ty {
                T::Name(g) if !map.contains_key(g) => bounds.iter().find(|(b, _)| b == g).and_then(|(_, b)| b.clone()),
                _ => {
                    // Every generic it names bound (`table.unpack(t)` binds none).
                    let unbound = gens.iter().any(|g| {
                        !map.contains_key(g) && subst(&ty, &HashMap::default(), std::slice::from_ref(g), false) != ty
                    });
                    let t = subst(&ty, &map, &gens, true);
                    (!unbound && !has_unknown(&t)).then_some(t)
                }
            }
        };
        // (name, type, optional) per parameter, for the main signature and each overload.
        let mut sigs: Vec<Vec<(String, Option<T>, bool)>> = vec![
            tags.iter()
                .filter_map(|t| match t {
                    Tag::Param { name, ty, optional, .. } => Some((name.clone(), ty.clone(), *optional)),
                    _ => None,
                })
                .collect(),
        ];
        for t in &tags {
            if let Tag::Overload(T::Fun(f)) = t {
                sigs.push(f.params.iter().map(|p| (p.name.clone(), p.ty.clone(), p.optional)).collect());
            }
        }
        // A call or `...` last gives any number of values.
        let open = args.last().is_some_and(crate::util::multi_value);
        let n = args.len();
        let mut found = Vec::new();
        for sig in sigs {
            let vararg = sig.last().is_some_and(|(name, _, _)| name == "...");
            let fixed = sig.len() - usize::from(vararg);
            let required = sig
                .iter()
                .take(fixed)
                .rposition(|(_, t, o)| !o && !t.as_ref().is_some_and(maybe_nil))
                .map_or(0, |p| p + 1);
            let fits = (n <= fixed || vararg || (open && n - 1 <= fixed)) && (n >= required || open);
            if !fits {
                continue;
            }
            let ty = if i < fixed {
                sig[i].1.clone()
            } else if vararg {
                sig.last()?.1.clone()
            } else {
                None
            };
            found.push(generic(ty?, &sig)?);
        }
        (!found.is_empty()).then(|| union(found))
    }

    /// The `---@param` type of a library function's `i`th argument (`...` for
    /// the rest).
    pub(super) fn library_param(&self, callee: &SyntaxNode, i: usize) -> Option<T> {
        let path = dotted(callee)?;
        if callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target != Target::Global) {
            return None;
        }
        let lib = crate::library::library();
        let item = lib.get(&path).iter().map(crate::library::resolved).find(|i| i.doc.is_some())?;
        let r = item.doc?;
        let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[r], TextSize::from(0));
        let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
        // `---@overload fun(opt: "collect")` lines only (`collectgarbage`): theirs.
        let overloads: Vec<T> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => f.params.get(i).and_then(|p| p.ty.clone()),
                _ => None,
            })
            .collect();
        let params: Vec<(String, Option<T>)> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Param { name, ty, .. } => Some((name, ty)),
                _ => None,
            })
            .collect();
        if params.is_empty() && !overloads.is_empty() {
            return Some(union(overloads));
        }
        match params.get(i) {
            Some((n, t)) if n != "..." => t.clone(),
            _ => params.last().filter(|(n, _)| n == "...").and_then(|(_, t)| t.clone()),
        }
    }

    /// The literal values of a type, for `value_choices`.
    pub(super) fn choices(&self, t: &T, out: &mut Vec<Choice>, depth: usize) {
        if depth > 8 {
            return;
        }
        match t {
            T::Str(s, _) => {
                // `'"aaa"'`: LuaLS reads the inner quotes as the string's.
                let s = crate::util::unquote(s).unwrap_or(s);
                out.push(Choice::Str(s.to_string()));
            }
            T::Int(i) => out.push(Choice::Code(i.to_string())),
            T::Bool(b) => out.push(Choice::Code(b.to_string())),
            T::Code(c) => out.push(Choice::Code(c.clone())),
            // A function: one written out (`function (a, b) end`).
            T::Fun(f) => {
                let params: Vec<String> = f.params.iter().map(|p| p.name.clone()).collect();
                out.push(Choice::Fun { label: crate::luacats::view(t), params });
            }
            T::Union(ps) => ps.iter().for_each(|p| self.choices(p, out, depth + 1)),
            T::Optional(x) => self.choices(x, out, depth + 1),
            T::Name(n) => {
                if let Some(a) = self.aliases.get(n) {
                    if !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) {
                        self.choices(a, out, depth + 1);
                    }
                } else if let Some(a) = crate::library::aliases().get(n) {
                    self.choices(a, out, depth + 1);
                }
                self.enum_choices(n, out);
            }
            _ => {}
        }
    }

    /// An `---@enum` of the file: `T.x` and the values, or the keys.
    pub(super) fn enum_choices(&self, name: &str, out: &mut Vec<Choice>) {
        if !self.text.contains("@enum") {
            return;
        }
        for st in self.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(key) = stat_tags(self.text, &st).into_iter().find_map(|t| match t {
                Tag::Enum { name: n, key } if n == name => Some(key),
                _ => None,
            }) else {
                continue;
            };
            let Some(table) = st
                .children()
                .find(|c| c.kind() == EXPR_LIST)
                .and_then(|l| l.first_child())
                .filter(|t| t.kind() == TABLE_EXPR)
            else {
                continue;
            };
            let holder =
                st.children().find(|c| matches!(c.kind(), LOCAL_NAME | VAR_LIST)).and_then(|h| match h.kind() {
                    LOCAL_NAME => h.first_token().map(|t| t.text().to_string()),
                    _ => h.first_child().map(|v| self.text[v.text_range()].trim().to_string()),
                });
            let mut values = Vec::new();
            for f in table.children().filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_INDEXED)) {
                let k = match f.kind() {
                    FIELD_NAMED => f
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .find(|t| t.kind() == NAME)
                        .map(|t| t.text().to_string()),
                    _ => f
                        .first_child()
                        .filter(|k| k.kind() == LITERAL_EXPR)
                        .and_then(|k| k.first_token())
                        .filter(|t| t.kind() == STRING)
                        .map(|t| crate::util::lua_string(t.text())),
                };
                let (Some(k), Some(v)) = (k, f.children().last()) else { continue };
                if key {
                    out.push(Choice::Str(k));
                    continue;
                }
                if let Some(h) = &holder {
                    out.push(Choice::Code(format!("{h}.{k}")));
                }
                if let Some(c) = self.literal_choice(&v) {
                    values.push(c);
                }
            }
            out.extend(values);
        }
    }

    /// The literal a value is, through a local holding one (`x = x`).
    pub(super) fn literal_choice(&self, v: &SyntaxNode) -> Option<Choice> {
        let v = if v.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
        {
            self.decl_stat(d)?.children().find(|c| c.kind() == EXPR_LIST)?.first_child()?
        } else {
            v.clone()
        };
        if v.kind() != LITERAL_EXPR {
            return None;
        }
        let t = v.first_token()?;
        Some(match t.kind() {
            STRING => Choice::Str(crate::util::lua_string(t.text())),
            _ => Choice::Code(t.text().to_string()),
        })
    }

    /// Aliases replaced by what they stand for, members too (`A|B`).
    /// Aliases expanded for a view, as LuaLS does: the declared alias resolves
    /// to its value, whose aliases expand once more; an alias met again
    /// inside itself stays a name, or leaves a union (`---@alias A 'x' | A`).
    pub(super) fn view_aliases(&self, t: &T) -> T {
        let alias =
            |n: &str| self.aliases.get(n).filter(|a| !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM)).cloned();
        match t {
            T::Name(n) if let Some(a) = alias(n) => {
                let mut stack = Vec::new();
                let out = self.view_aliases_in(&a, &mut stack, 0);
                // A union naming itself: its own name leaves too.
                match out {
                    T::Union(ps) => union(ps.into_iter().filter(|p| !matches!(p, T::Name(m) if m == n)).collect()),
                    x => x,
                }
            }
            t => self.view_aliases_in(t, &mut Vec::new(), 0),
        }
    }

    pub(super) fn view_aliases_in(&self, t: &T, stack: &mut Vec<String>, depth: usize) -> T {
        if depth > 8 {
            return t.clone();
        }
        match t {
            T::Name(n) => match self.aliases.get(n) {
                Some(a) if !stack.contains(n) && !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) => {
                    stack.push(n.clone());
                    let out = self.view_aliases_in(&a.clone(), stack, depth + 1);
                    stack.pop();
                    out
                }
                _ => t.clone(),
            },
            T::Union(ps) => {
                let mut out = Vec::new();
                for p in ps {
                    if matches!(p, T::Name(m) if stack.contains(m)) {
                        continue;
                    }
                    match self.view_aliases_in(p, stack, depth + 1) {
                        T::Union(inner) => out.extend(inner),
                        x => out.push(x),
                    }
                }
                T::Union(out)
            }
            T::Optional(inner) => T::Optional(Box::new(self.view_aliases_in(inner, stack, depth + 1))),
            // `---@alias xxx xxx[]`, `---@alias f fun(x: f)`: the name inside expands once.
            T::Array(e) if matches!(&**e, T::Name(m) if self.aliases.contains_key(m)) => T::Array(Box::new(self.view_aliases_in(e, stack, depth + 1))),
            T::Fun(f) if f.params.iter().any(|p| matches!(&p.ty, Some(T::Name(m)) if self.aliases.get(m).is_some_and(|a| matches!(a, T::Fun(_) | T::Array(_))))) => {
                let mut f = (**f).clone();
                for p in &mut f.params {
                    if let Some(ty @ T::Name(_)) = &p.ty {
                        p.ty = Some(self.view_aliases_in(&ty.clone(), stack, depth + 1));
                    }
                }
                T::Fun(Box::new(f))
            }
            t => t.clone(),
        }
    }

    pub(super) fn expand_aliases(&self, t: &T, depth: usize) -> T {
        if depth > 8 {
            return t.clone();
        }
        match t {
            T::Name(n) => match self.aliases.get(n) {
                Some(a) if !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) => self.expand_aliases(a, depth + 1),
                _ => t.clone(),
            },
            T::Union(ps) => {
                let mut out = Vec::new();
                for p in ps {
                    match self.expand_aliases(p, depth + 1) {
                        T::Union(inner) => out.extend(inner),
                        x => out.push(x),
                    }
                }
                T::Union(out)
            }
            T::Optional(inner) => T::Optional(Box::new(self.expand_aliases(inner, depth + 1))),
            t => t.clone(),
        }
    }
}
