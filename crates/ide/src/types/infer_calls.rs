//! What a call returns: the callee's docs or body, `pcall`, methods found by
//! name or arguments, and functions written on classes.

use super::*;

impl<'a> Infer<'a> {
    /// Every value a call returns.
    pub(super) fn call_returns(&self, call: &SyntaxNode) -> Vec<T> {
        let Some(callee) = call.first_child() else { return Vec::new() };
        let args: Vec<SyntaxNode> =
            call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
        if call.kind() == METHOD_CALL_EXPR {
            let Some(m) = crate::api::method_name(call) else { return vec![unknown()] };
            let object = self.expr_type(&callee);
            let own = self.method_info(&callee, m.text()).or_else(|| self.method_by_args(&object, m.text(), &args));
            // A documented method of another file: its signature, with a
            // `---@generic` bound from the receiver, before the member's bare type.
            if own.is_none()
                && let Some(rs) = self.ext_returns(call, &args)
            {
                return rs.into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect();
            }
            // `---@overload fun(self: C, ...)` of a `function C:m()` of this
            // file: the returns of the ones the arguments fit (LuaLS).
            if own.is_some()
                && let Some(body) = self.method_body(&callee, m.text())
                && body
                    .parent()
                    .and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME))
                    .is_some_and(|f| f.children_with_tokens().any(|e| e.kind() == COLON))
                && let Some((kept, gens)) = self.body_overloads_kept(&body, &args, true)
            {
                return self
                    .kept_returns(&kept, gens, &args)
                    .into_iter()
                    .map(|t| if is(&t, "self") { object.clone() } else { t })
                    .collect();
            }
            let info = own.or_else(|| {
                let ft = self.index_type(&callee, &Key::Name(m.text().to_string()));
                fun_info(&ft)
            });
            // `s:upper()` on a string: Lua's `string.upper`.
            if info.is_none() {
                let ms = members_of(&non_nil(object.clone()));
                if !ms.is_empty()
                    && ms.iter().all(|t| is(t, "string") || matches!(t, T::Str(..)))
                    && let Some(item) = crate::library::library()
                        .get(&format!("string.{}", m.text()))
                        .iter()
                        .find(|i| i.function)
                        .map(crate::library::resolved)
                {
                    return crate::library::returns(item);
                }
            }
            // `exports.res:f()`: what the export's `---@return` says; `self`
            // (the receiver, as `shift_self` names it) is the object.
            let Some(mut info) = info else {
                return self.ext_returns(call, &args).map_or_else(
                    || vec![unknown()],
                    |rs| rs.into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect(),
                );
            };
            // `function C.new(class)` called as `C:new()` (or on a subclass):
            // the object is the first argument, and a `---@generic T` its
            // parameter names (`class: T | OxClass`) binds to its type.
            if let Some(body) = self.method_body(&callee, m.text())
                && body
                    .parent()
                    .and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME))
                    .is_some_and(|f| !f.children_with_tokens().any(|e| e.kind() == COLON))
                && body
                    .children()
                    .find(|c| c.kind() == PARAM_LIST)
                    .and_then(|l| l.children().find(|c| c.kind() == PARAM))
                    .and_then(|p| p.first_token())
                    .is_some_and(|t| t.kind() == NAME)
                && !info.params.is_empty()
            {
                let first = info.params.remove(0);
                let mut map = HashMap::default();
                if let Some(p) = &first {
                    let mut tops = Vec::new();
                    match p {
                        T::Union(ms) => tops.extend(ms.iter().cloned()),
                        t => tops.push(t.clone()),
                    }
                    for g in tops
                        .iter()
                        .filter_map(|t| if let T::Name(g) = t { Some(g) } else { None })
                        .filter(|g| info.generics.contains(g))
                    {
                        map.insert(g.clone(), object.clone());
                    }
                }
                if !map.is_empty() {
                    let only: Vec<String> = map.keys().cloned().collect();
                    info.rets = info.rets.iter().map(|r| subst(r, &map, &only, true)).collect();
                    info.generics.retain(|x| !map.contains_key(x));
                }
            }
            // `b:getValue()` on a `Box<string>`: `---@return T` is `string`.
            if let T::Generic(c, args) = non_nil(object.clone())
                && let Some(def) = self.class_def(&c)
                && !def.generics.is_empty()
            {
                let map: HashMap<String, T> = def.generics.iter().cloned().zip(args).collect();
                let gens = def.generics.clone();
                info.rets = info.rets.iter().map(|r| subst(r, &map, &gens, true)).collect();
            }
            // `function C:f()` with `---@generic T` / `---@param self T`.
            if let Some(Some(T::Name(g))) = info.self_param.take()
                && info.generics.contains(&g)
            {
                let map: HashMap<String, T> = HashMap::from_iter([(g.clone(), object.clone())]);
                let only = [g.clone()];
                info.rets = info.rets.iter().map(|r| subst(r, &map, &only, true)).collect();
                info.generics.retain(|x| *x != g);
            }
            return self
                .apply(&info, &args)
                .into_iter()
                .map(|t| if is(&t, "self") { object.clone() } else { t })
                .collect();
        }
        // `os.date('%H')`: a literal format gives a string, `'*t'` the table.
        if callee.kind() == INDEX_EXPR
            && self.text[callee.text_range()].split_whitespace().collect::<String>() == "os.date"
            && callee
                .first_token()
                .and_then(|t| self.ref_at(t.text_range()))
                .is_some_and(|r| r.target == Target::Global)
        {
            let format = args.first().map(|a| {
                (a.kind() == LITERAL_EXPR)
                    .then(|| crate::util::unquote(&self.text[a.text_range()]).map(str::to_string))
                    .flatten()
            });
            match format {
                None => return vec![name("string")],
                Some(Some(f)) => {
                    return vec![name(if f.trim_start_matches('!').starts_with("*t") { "osdate" } else { "string" })];
                }
                Some(None) => {}
            }
        }
        // `runtime.special` names (`xx.require`) count as the builtin they stand for.
        let mapped = self.builtin(&callee);
        let special = !self.special.borrow().is_empty()
            && mapped != self.text[callee.text_range()].split_whitespace().collect::<String>();
        // `local M = GetEntityMatrix`, never written again: `M()` is that call.
        let held = self.held_library_function(&callee);
        let callee_name = held.clone().or_else(|| (callee.kind() == NAME_EXPR || special).then(|| mapped.into_owned()));
        let global = special
            || held.is_some()
            || callee
                .first_token()
                .and_then(|t| self.ref_at(t.text_range()))
                .is_some_and(|r| r.target == Target::Global);
        if global && let Some(n) = callee_name.as_deref() {
            match n {
                "setmetatable" => return vec![args.first().map_or_else(unknown, |a| self.expr_type(a))],
                // `require 'utf8'`: the library module's table.
                "require"
                    if let Some(c) = callee
                        .parent()
                        .and_then(|c| c.children().find(|a| a.kind() == ARG_LIST))
                        .and_then(|a| {
                            a.descendants_with_tokens()
                                .filter_map(|e| e.into_token())
                                .find(|t| !matches!(t.kind(), L_PAREN | WHITESPACE))
                        })
                        .filter(|t| t.kind() == STRING)
                        .and_then(|t| crate::util::unquote(t.text()).map(str::to_string))
                        .and_then(|m| crate::library::global_class(&m)) =>
                {
                    return vec![name(&c)];
                }
                "pcall" | "xpcall" => {
                    if args.is_empty() {
                        return vec![name("boolean")];
                    }
                    let mut out = vec![name("boolean")];
                    let inner = self.pcall_rets(call);
                    // `cfx.strict`: the second value is the error when `ok` is false
                    // (a message, or what `error()` was given); `if ok` takes it out.
                    if self.ts_strict.get()
                        // Not for a function that gives nothing (or only nil) first.
                        && let Some(rs) = inner.as_ref().filter(|rs| {
                            !rs.iter().any(has_unknown) && !rs.iter().any(mentions_any) && rs.first().is_some_and(|r| !members_of(r).iter().all(|m| is(m, "nil")))
                        })
                    {
                        let first = rs.first().cloned().unwrap_or_else(|| name("nil"));
                        out.push(union(vec![first, name("string")]));
                        out.extend(rs.iter().skip(1).cloned());
                        return out;
                    }
                    let inner = inner.unwrap_or_else(|| vec![name("any")]);
                    out.extend(if inner.is_empty() { vec![name("any")] } else { inner });
                    return out;
                }
                _ => {}
            }
        }
        if let Some(rets) = self.overload_returns(&callee, &args) {
            return rets;
        }
        // `cfx.strict`: a system's function whose code does not say (a plugin's).
        if self.ts_strict.get() && global && callee.kind() == INDEX_EXPR {
            let path: String = self.text[callee.text_range()].split_whitespace().collect();
            if let Some(rets) = crate::plugins::ALL.iter().find_map(|p| p.call_returns(&path, call, self.text)) {
                return rets;
            }
            // The first column of the first row: nil when no row matched.
            match crate::plugins::ALL.iter().find_map(|p| p.scalar(&path, call, self.text)) {
                Some(crate::plugin::Scalar::Type(t)) => return vec![t],
                Some(crate::plugin::Scalar::Column(table, column)) => {
                    // A column the workspace's `.sql` files do not create: any value.
                    let t = self.sql_column.and_then(|f| f(&table, &column)).unwrap_or_else(|| name("any"));
                    return vec![if matches!(t, T::Optional(_)) || is(&t, "any") {
                        t
                    } else {
                        T::Optional(Box::new(t))
                    }];
                }
                None => {}
            }
        }
        // `---@class A` / `---@overload fun(): self` on the local `A`, called.
        if let Some(rets) = self.class_call_returns(&callee) {
            return rets;
        }
        // A documented function of another file (`GetCfg()`).
        if let Some(rets) = self.ext_returns(call, &args) {
            return rets;
        }
        if let Some(info) = self.callee_info(&callee) {
            // `f 'A'` for `---@param t `T``: the bare string names the type.
            if args.is_empty()
                && !info.generics.is_empty()
                && let Some(Some(T::Code(c))) = info.params.first()
                && let Some(t) = call
                    .children()
                    .find(|c| c.kind() == ARG_LIST)
                    .and_then(|l| l.first_token())
                    .filter(|t| t.kind() == STRING)
            {
                let (prefix, g) = c.rsplit_once('`').unwrap_or(("", c.as_str()));
                let map: HashMap<String, T> = HashMap::from_iter([(
                    g.to_string(),
                    name(&format!("{prefix}{}", crate::util::lua_string(t.text()))),
                )]);
                return info.rets.iter().map(|r| subst(r, &map, &info.generics, true)).collect();
            }
            return self.apply(&info, &args);
        }
        // `---@operator call: A`.
        if let Some(t) = self.operator(&self.expr_type(&callee), "call", None) {
            return vec![t];
        }
        // A function of the library: `print`, or a module's `io.open`.
        let lib_name = callee_name.or_else(|| {
            let t: String = self.text[callee.text_range()].split_whitespace().collect();
            (callee.kind() == INDEX_EXPR
                && t.split('.').all(|w| !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '_')))
            .then_some(t)
        });
        if global
            && let Some(n) = lib_name
            && let Some(item) =
                crate::library::function_for(&n, self.game.get(), self.side.get()).map(crate::library::resolved)
        {
            // `---@generic K, V` (`next`): the arguments bind them, an unbound
            // one is nil.
            if let Some(doc) = item.doc
                && crate::library::file_text(item.file)[doc].contains("@generic")
            {
                let (tags, _) =
                    crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
                let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
                let gens = generics(&tags);
                if !gens.is_empty() {
                    let params = tags
                        .iter()
                        .filter_map(|t| match t {
                            Tag::Param { ty, optional, .. } => {
                                Some(ty.clone().map(|t| if *optional { T::Optional(Box::new(t)) } else { t }))
                            }
                            _ => None,
                        })
                        .collect();
                    let rets = crate::library::returns(item)
                        .into_iter()
                        .map(|r| if matches!(r, T::Dots) { unknown() } else { r })
                        .collect();
                    let info = Callee { params, rets, generics: gens.clone(), self_param: None };
                    // `apply` writes an unbound one inside another type as `<K>`:
                    // nil when no argument or only table constructors were given
                    // (`next()`, `next({})`), else unknown (`next(t)`, `t` untyped).
                    let open: Vec<String> = gens.iter().map(|g| format!("<{g}>")).collect();
                    let empty = args.iter().all(|a| a.kind() == TABLE_EXPR);
                    let fill = if empty { name("nil") } else { unknown() };
                    let map: HashMap<String, T> = open.iter().map(|g| (g.clone(), fill.clone())).collect();
                    return self
                        .apply(&info, &args)
                        .into_iter()
                        .map(|r| match subst(&r, &map, &open, true) {
                            T::Optional(i) if is(&i, "nil") || has_unknown(&i) => *i,
                            t => t,
                        })
                        .collect();
                }
            }
            // `---@overload`s (`vector(x, y, z)` is a `vector3`): what the one
            // the arguments pick returns, when those kept agree.
            if let Some(doc) = item.doc
                && crate::library::file_text(item.file)[doc].contains("@overload")
            {
                let (tags, _) =
                    crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
                let mut own = FunType { params: Vec::new(), rets: Vec::new(), is_async: false };
                let mut funs = Vec::new();
                for t in tags.into_iter().map(|t| t.tag) {
                    match t {
                        Tag::Param { name, optional, ty, .. } => {
                            own.params.push(crate::luacats::FunParam { name, ty, optional })
                        }
                        Tag::Return { rets, .. } => own.rets.extend(rets),
                        Tag::Overload(T::Fun(f)) => funs.push(*f),
                        _ => {}
                    }
                }
                funs.push(own);
                if let Some((kept, _)) = self.choose_overload(funs, Vec::new(), true, &args, None) {
                    let all: Vec<Vec<T>> = kept.iter().map(fun_rets).collect();
                    if let Some(first) = all.first().filter(|r| !r.is_empty())
                        && all.iter().all(|r| r == first)
                    {
                        return first.clone();
                    }
                }
            }
            return crate::library::returns_for(&n, self.game.get(), self.side.get(), || self.bridge.get());
        }
        vec![unknown()]
    }

    /// What a documented function of another file returns (`ext_calls`): its
    /// `---@return`s, by the overload the arguments pick when they all agree.
    /// None without a `---@return` (not documented is not "returns nothing");
    /// a return naming a type this file cannot resolve (a `---@generic T`, a
    /// class no resource it sees declares) is unknown.
    pub(super) fn ext_returns(&self, call: &SyntaxNode, args: &[SyntaxNode]) -> Option<Vec<T>> {
        let fs = self.ext_funs(call)?;
        let (kept, _) = self.choose_overload(fs, Vec::new(), true, args, None)?;
        // Another file's `---@generic T` reaches here as `<T>`: the arguments
        // bind it (`Ident(5)` is an integer).
        let all: Vec<Vec<T>> = kept
            .iter()
            .map(|f| {
                let mut gens = Vec::new();
                open_generics(&T::Fun(Box::new(f.clone())), &mut gens);
                if gens.is_empty() {
                    return fun_rets(f);
                }
                let info = Callee {
                    params: f.params.iter().map(|p| p.ty.clone()).collect(),
                    rets: fun_rets(f),
                    generics: gens,
                    self_param: None,
                };
                self.apply(&info, args)
            })
            .collect();
        all.first().filter(|r| !r.is_empty())?;
        // `self` of a `:` call is the receiver (the caller maps it).
        let method = call.kind() == METHOD_CALL_EXPR;
        let resolved = |t: &T| {
            let mut open = Vec::new();
            open_names(t, &mut open, self);
            open.retain(|n| !(method && n == "self"));
            if open.is_empty() { t.clone() } else { unknown() }
        };
        // Several signatures fit (`---@return true, T` and `---@overload fun():
        // false, nil`): each position any of theirs, nil where one gives less.
        let len = all.iter().map(Vec::len).max().unwrap_or(0);
        if all.iter().any(|r| r.is_empty()) {
            return None;
        }
        Some(
            (0..len)
                .map(|k| union(all.iter().map(|r| r.get(k).map_or_else(|| name("nil"), resolved)).collect()))
                .collect(),
        )
    }

    /// What `f` of `pcall(f, ...)` / `xpcall(f, h, ...)` returns: a function
    /// of this file, or another file's documented one.
    pub(super) fn pcall_rets(&self, call: &SyntaxNode) -> Option<Vec<T>> {
        if !matches!(self.builtin(&call.first_child()?).as_ref(), "pcall" | "xpcall") {
            return None;
        }
        let f = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        // A `---@generic` function's returns depend on the arguments.
        if let Some(info) = self.callee_info(&f) {
            return info.generics.is_empty().then_some(info.rets);
        }
        self.callable_returns(&f).or_else(|| {
            let (fs, _) = self.pcall_funs(call)?;
            let first = fs.last()?.rets.iter().map(|r| r.ty.clone()).collect::<Vec<T>>();
            // No returns kept: not known (`ext_calls` drops them when the
            // value may be another function), not "returns nothing".
            if first.is_empty() || !fs.iter().all(|g| g.rets.iter().map(|r| r.ty.clone()).collect::<Vec<T>>() == first)
            {
                return None;
            }
            // A name this file cannot resolve (a `---@generic T` the arguments
            // bind, which `pcall` does not pass on): not known, as for this
            // file's own generic functions.
            let mut open = Vec::new();
            for t in &first {
                open_names(t, &mut open, self);
            }
            open.is_empty().then_some(first)
        })
    }

    /// What calling the value of `f` returns, arguments not considered.
    pub(super) fn callable_returns(&self, f: &SyntaxNode) -> Option<Vec<T>> {
        self.callee_info(f).map(|i| i.rets)
    }

    /// A callee's parameter types, returns and generic names: a function of the
    /// file (its `---@param` / `---@return`, else its `return` statements) or a
    /// `fun(...)` type.
    /// The signatures `ext_calls` holds for a call, unless the file defines
    /// the callee itself.
    pub(super) fn ext_funs(&self, call: &SyntaxNode) -> Option<Vec<FunType>> {
        let callee = call.first_child()?;
        if !self.ext_calls.is_empty()
            && let Some(key) = ext_call_key(self.text, self.names, call)
            && let Some(funs) = self.ext_funs_at(&callee, &key, callback_key(self.text, call))
        {
            return Some(funs);
        }
        self.ext_method_funs(call, &callee)
    }

    /// `v:m()` or `v.f()` on a value of one class another file declares and
    /// writes `m` / `f` on (or on a parent), which the file neither declares
    /// nor gives the function itself.
    pub(super) fn ext_method_funs(&self, call: &SyntaxNode, callee: &SyntaxNode) -> Option<Vec<FunType>> {
        let lookup = self.class_method?;
        let method_call = call.kind() == METHOD_CALL_EXPR;
        let (object, m) = if method_call {
            (callee.clone(), crate::api::method_name(call)?)
        } else if callee.kind() == INDEX_EXPR {
            (callee.first_child()?, crate::lint::field_name(callee)?)
        } else {
            return None;
        };
        let object = &object;
        let T::Name(class) = non_nil(self.expr_type(object)) else { return None };
        // A class of this file goes on to its parents of other files
        // (`---@class Mgr : OxClass` and `Mgr:new()`).
        if !(self.ext_classes.contains_key(&class) || self.classes.contains_key(&class))
            || self.method_body(object, m.text()).is_some()
        {
            return None;
        }
        // The class's own method first, then its parents'.
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(funs) = lookup(&c, m.text(), method_call) {
                return Some(funs);
            }
            if let Some(def) = self.classes.get(&c).or_else(|| self.ext_classes.get(&c)) {
                todo.extend(def.parents.iter().rev().cloned());
            }
        }
        None
    }

    /// The signatures `ext_calls` holds for `f` of `pcall(f, ...)`, and the
    /// arguments before `f`'s own.
    pub(super) fn pcall_funs(&self, call: &SyntaxNode) -> Option<(Vec<FunType>, usize)> {
        if self.ext_calls.is_empty() {
            return None;
        }
        let (f, key, shift) = pcall_target(self.text, call)?;
        if !matches!(self.builtin(&call.first_child()?).as_ref(), "pcall" | "xpcall") {
            return None;
        }
        Some((self.ext_funs_at(&f, &key, None)?, shift))
    }

    pub(super) fn ext_funs_at(&self, callee: &SyntaxNode, key: &str, cb: Option<String>) -> Option<Vec<FunType>> {
        if self.function_body(callee).is_some() || self.file_functions().contains_key(&key.replace(':', ".")) {
            return None;
        }
        // The root name is the global here, or the file's one local of that name
        // (`local send = NuiSend`), not a local shadowing either.
        let funs = cb.and_then(|k| self.ext_calls.get(&k)).or_else(|| self.ext_calls.get(key))?;
        let root = callee.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
        match self.ref_at(root.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) if !keyed_local(self.names, d, key) => None,
            _ => Some(funs.clone()),
        }
    }

    pub(super) fn callee_info(&self, f: &SyntaxNode) -> Option<Callee> {
        if let Some(body) = self.function_body(f) {
            let mut info = self.body_info(&body);
            if let Some(sp) = info.self_param.take() {
                info.params.insert(0, sp);
            }
            // `---@type fun(x: integer)` above `local f = function(x) end`:
            // the declared parameters, where the function's own say nothing
            // (LuaLS).
            if info.params.iter().all(Option::is_none)
                && f.kind() == NAME_EXPR
                && let Some(declared) =
                    fun_info(&non_nil(self.expr_type(f))).filter(|d| d.params.iter().any(Option::is_some))
            {
                return Some(declared);
            }
            return Some(info);
        }
        let ft = self.fun_value_type(f);
        let mut info = fun_info(&ft)?;
        // `---@generic K` on the local holding the `fun` type.
        if f.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = f.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
            && let Some(stat) = self.decl_stat(d)
        {
            info.generics = generics(&stat_tags(self.text, &stat));
        }
        // A `fun` a generic call returned with its generics unbound (`<K>`):
        // this call binds them.
        if info.generics.is_empty() {
            let mut open = Vec::new();
            open_generics(&ft, &mut open);
            info.generics = open;
        }
        Some(info)
    }

    /// The type of a called value, a type operator put out (`local f:
    /// Api['clip']`: the `fun` it stands for).
    pub(super) fn fun_value_type(&self, f: &SyntaxNode) -> T {
        let ft = self.expr_type(f);
        match non_nil(ft.clone()) {
            T::Generic(n, _) if self.is_type_op(&n) => self.expand(&ft),
            _ => ft,
        }
    }

    /// `obj:m()` where the file has `function obj:m()` / `function obj.m()`.
    pub(super) fn method_info(&self, object: &SyntaxNode, m: &str) -> Option<Callee> {
        let body = self.method_body(object, m)?;
        Some(self.body_info(&body))
    }

    /// `Scan` of the statements from `last` back to its block's start for
    /// local `d`. Kept per statement: the reads down a long run of statements
    /// each stop where the scan of the read before it ended, instead of
    /// walking back to the top again. Not kept when a read inside it ran out
    /// of flow budget: that answer is cut short and dropped with its item,
    /// the next item reads again with a budget of its own.
    /// Err: the flow budget ran out, with what the statements scanned so far do.
    pub(super) fn scan_back(&self, last: SyntaxNode, d: usize) -> Result<Scan, Vec<Effect>> {
        let key = (last.text_range(), d);
        let guesses = self.guesses.get();
        let mut effects = Vec::new();
        let mut prev = Some(last);
        let scan = 'scan: loop {
            let Some(s) = prev else { break (None, effects) };
            if let Some((set, more)) = self.scans.borrow().get(&(s.text_range(), d)) {
                effects.extend(more.iter().cloned());
                break (set.clone(), effects);
            }
            let (b, total) = (self.flow_budget.get(), self.flow_total.get());
            if b == 0 || total == 0 {
                self.exhausted.set(true);
                return Err(effects);
            }
            self.flow_budget.set(b - 1);
            self.flow_total.set(total - 1);
            // A `do ... end` block runs straight through: its statements, last first.
            let mut stats = vec![s.clone()];
            while let Some(i) = stats.iter().position(|x| x.kind() == DO_STAT) {
                let inner: Vec<SyntaxNode> =
                    stats[i].children().find(|c| c.kind() == BLOCK).map(|b| b.children().collect()).unwrap_or_default();
                stats.splice(i..=i, inner.into_iter().rev());
            }
            for st in &stats {
                match self.stat_effect(st, d) {
                    Some(Effect::Set(t)) => break 'scan (Some((t, self.decl_stat(d).as_ref() == Some(st))), effects),
                    Some(x) => effects.push(x),
                    None => {}
                }
                for c in [self.cast_of(st, d), self.detached_cast(st, d)].into_iter().flatten() {
                    effects.push(c);
                }
            }
            prev = s.prev_sibling();
        };
        // Kept only when all it read was final: another read would see the
        // answers then known.
        if !self.exhausted.get() && self.guesses.get() == guesses {
            self.scans.borrow_mut().insert(key, scan.clone());
        }
        Ok(scan)
    }

    /// The body of `function O.m()` / `function O:m()` of this file, for `O:m()`.
    pub(super) fn method_body(&self, object: &SyntaxNode, m: &str) -> Option<SyntaxNode> {
        if object.kind() == NAME_EXPR {
            let obj = &self.text[object.text_range()];
            if let Some(b) = self.file_functions().get(&format!("{obj}.{m}")) {
                return Some(b.clone());
            }
        }
        let class = match non_nil(self.expr_type(object)) {
            T::Name(c) | T::Generic(c, _) => c,
            _ => return None,
        };
        self.class_member_body(&class, m)
    }

    /// `function A:f(s)` written more than once on a class (or a parent):
    /// the first whose documented parameters take the arguments.
    pub(super) fn method_by_args(&self, object: &T, m: &str, args: &[SyntaxNode]) -> Option<Callee> {
        let (T::Name(class) | T::Generic(class, _)) = non_nil(object.clone()) else { return None };
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|f| f.get(m)).filter(|vs| vs.len() > 1) {
                return vs
                    .iter()
                    .filter(|v| v.kind() == FUNC_NAME)
                    .filter_map(|v| v.parent()?.children().find(|c| c.kind() == FUNC_BODY))
                    .map(|b| self.body_info(&b))
                    .find(|info| {
                        args.iter().zip(&info.params).all(|(a, p)| match p {
                            Some(p) if !info.generics.iter().any(|g| is(p, g)) => {
                                self.cast(&widen(&self.expr_type(a)), p, 0) != Some(false)
                            }
                            _ => true,
                        })
                    });
            }
            if let Some(def) = self.classes.get(&c) {
                todo.extend(def.parents.iter().cloned());
            }
        }
        None
    }

    /// The function a class member's written value is: `function A.f()`, a
    /// `function` in the constructor, a local or global function it names
    /// (`{ f = f }`) or a `function M.f()` of this file (`{ f = M.f }`; only
    /// by its name, a member of a class is not followed again).
    pub(super) fn written_body(&self, v: &SyntaxNode) -> Option<SyntaxNode> {
        match v.kind() {
            FUNC_NAME => v.parent()?.children().find(|c| c.kind() == FUNC_BODY),
            FUNCTION_EXPR => v.children().find(|c| c.kind() == FUNC_BODY),
            NAME_EXPR => self.function_body(v),
            INDEX_EXPR => {
                let key: String = self.text[v.text_range()].split_whitespace().collect();
                self.file_functions().get(&key).cloned()
            }
            _ => None,
        }
    }

    /// The function written on the variable of a class (or a parent) as `m`.
    pub(super) fn class_member_body(&self, class: &str, m: &str) -> Option<SyntaxNode> {
        let mut todo = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|f| f.get(m))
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

    /// `function C.f()` (not `function C:f()`).
    pub(super) fn dot_defined(&self, body: &SyntaxNode) -> bool {
        body.parent()
            .filter(|s| s.kind() == FUNCTION_STAT)
            .and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME))
            .is_some_and(|f| !f.children_with_tokens().any(|e| e.kind() == COLON))
    }

    /// A name of a local that a `---@type` / `---@class` declares and nothing
    /// writes again: its type does not depend on the flow.
    /// The locals written after their declaration.
    pub(super) fn written_decls(&self) -> &crate::fx::HashSet<usize> {
        self.written.get_or_init(|| {
            self.names
                .refs
                .iter()
                .filter(|r| matches!(r.access, Access::Write | Access::ReadWrite))
                .filter_map(|r| match r.target {
                    Target::Decl(d) => Some(d),
                    Target::Global => None,
                })
                .collect()
        })
    }

    pub(super) fn fixed_doc_local(&self, e: &SyntaxNode) -> bool {
        if e.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else {
            return false;
        };
        let written = self.written_decls();
        self.names.decls[d].kind == DeclKind::Local
            && !written.contains(&d)
            && self.decl_stat(d).is_some_and(|st| {
                stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            })
    }
}
