//! Functions against their documented signatures: parameters, callbacks,
//! function statements, module shapes, class calls and casts.

use super::*;

impl<'a> FileTypes<'a> {
    /// The `---@return` lines of the function of this file a plain call
    /// reaches; None without them, or with `---@overload` / `---@generic`.
    pub(crate) fn call_doc_returns(&self, call: &SyntaxNode) -> Option<Vec<crate::luacats::FunRet>> {
        let inf = &self.inf;
        if call.kind() != CALL_EXPR {
            return None;
        }
        let body = inf.function_body(&call.first_child()?)?;
        let tags = stat_tags(inf.text, &inf.doc_stat_of(&body)?);
        if tags.iter().any(|t| matches!(t, Tag::Overload(..) | Tag::Generic { .. })) {
            return None;
        }
        let rets: Vec<crate::luacats::FunRet> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets),
                _ => None,
            })
            .flatten()
            .collect();
        (!rets.is_empty()).then_some(rets)
    }

    /// Whether a declared type surely does not fit another: (both shown).
    pub(crate) fn type_mismatch(&self, got: &T, want: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        if has_unknown(got)
            || has_unknown(want)
            || mentions_any(want)
            || inf.can_cast(got, want) != Some(false)
            || inf.exhausted.get()
        {
            return None;
        }
        Some((crate::luacats::view(got), crate::luacats::view(want)))
    }

    /// An argument of a call to a function of this file whose parameter type
    /// it surely does not fit: (the argument's type, the parameter's).
    pub(crate) fn param_mismatch(&self, arg: &SyntaxNode) -> Option<(String, String)> {
        let found = self.signature_param_mismatch(arg)?;
        // An `---@overload` of the function that takes it (LuaLS).
        let inf = &self.inf;
        let call = arg.parent()?.parent()?;
        let callee = call.first_child()?;
        let body = match call.kind() {
            CALL_EXPR => inf.function_body(&callee),
            _ => crate::api::method_name(&call).and_then(|m| inf.method_body(&callee, m.text())),
        };
        let i = arg.parent()?.children().position(|c| c == *arg)?;
        let got = inf.expr_type(arg);
        let taken = body.and_then(|b| inf.doc_stat_of(&b)).is_some_and(|st| {
            stat_tags(inf.text, &st).into_iter().any(|t| match t {
                // A `:` call passes the object as the overload's `self`.
                Tag::Overload(T::Fun(f)) => {
                    let skip =
                        usize::from(call.kind() != CALL_EXPR && f.params.first().is_some_and(|p| p.name == "self"));
                    f.params
                        .get(i + skip)
                        .is_some_and(|p| p.ty.as_ref().is_none_or(|w| inf.can_cast(&got, w) != Some(false)))
                }
                _ => false,
            })
        });
        (!taken).then_some(found)
    }

    pub(super) fn signature_param_mismatch(&self, arg: &SyntaxNode) -> Option<(String, String)> {
        let inf = &self.inf;
        if inf.exhausted.get() {
            return None;
        }
        let call = arg.parent()?.parent()?;
        let mut callee = call.first_child()?;
        if inf.nui_handler_param(&callee) == Some(1) {
            return None;
        }
        // `pcall(f, a)`: `a` against `f`'s parameters (not `f` itself).
        if let Some((f, _, shift)) =
            pcall_target(inf.text, &call).filter(|_| matches!(inf.builtin(&callee).as_ref(), "pcall" | "xpcall"))
        {
            let at = arg.parent()?.children().position(|c| c == *arg)?;
            if at < shift {
                return None;
            }
            let own = inf.function_body(&f).is_some()
                || inf.file_functions().contains_key(&inf.text[f.text_range()].split_whitespace().collect::<String>());
            if !own && inf.pcall_funs(&call).is_none() {
                return None;
            }
            callee = f;
        }
        let pcalled = callee != call.first_child()?;
        let local = pcalled
            || match call.kind() {
                // A local function, or `function M.f()` / `function F()` of this
                // file, or one of the Lua library's (`math.floor`, `ipairs`).
                CALL_EXPR => {
                    inf.function_body(&callee).is_some()
                        || {
                            let want: String = inf.text[callee.text_range()].split_whitespace().collect();
                            inf.file_functions().contains_key(&want)
                        }
                        || self.lua_library_function(&callee)
                }
                METHOD_CALL_EXPR => {
                    callee.kind() == NAME_EXPR
                        && crate::api::method_name(&call).is_some_and(|m| {
                            inf.file_functions().contains_key(&format!(
                                "{}.{}",
                                &inf.text[callee.text_range()],
                                m.text()
                            ))
                        })
                }
                _ => false,
            };
        // A value a doc types as one function (`---@param cb fun(x: T)`,
        // `---@type fun(x: T)`): its parameters (LuaLS).
        let typed_fun =
            call.kind() == CALL_EXPR && !pcalled && matches!(non_nil(inf.fun_value_type(&callee)), T::Fun(_));
        // A documented function of another file counts as the file's own, and
        // a state bag's `:set` of a declared key.
        if !local
            && !typed_fun
            && inf.ext_funs(&call).is_none()
            && inf.declared_state_set(&call).is_none()
            && inf.declared_send(&call).is_none()
        {
            return self.class_call_mismatch(&call, &callee, arg);
        }
        let library = !pcalled && call.kind() == CALL_EXPR && self.lua_library_function(&callee);
        let mut want = if library {
            let args: Vec<SyntaxNode> = arg.parent()?.children().collect();
            inf.library_arg_type(&callee, &args, args.iter().position(|c| c == arg)?)?
        } else {
            inf.expected_type(arg)?
        };
        // `---@generic T: string|table` and `---@param x T`: the bound.
        if let T::Name(g) = &want {
            let body = match call.kind() {
                CALL_EXPR => inf.function_body(&callee),
                _ => crate::api::method_name(&call).and_then(|m| inf.method_body(&callee, m.text())),
            };
            let bound = body.and_then(|b| inf.doc_stat_of(&b)).and_then(|st| {
                stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
                    Tag::Generic { names } => names.into_iter().find(|(n, _)| n == g).map(|(_, b)| b),
                    _ => None,
                })
            });
            match bound {
                Some(Some(b)) => want = b,
                Some(None) => return None,
                None => {}
            }
        }
        // A table constructor is none of an enum's table values.
        if arg.kind() == TABLE_EXPR
            && let T::Name(n) = &want
            && matches!(inf.aliases.get(n), Some(T::Generic(g, _)) if g == OPAQUE_ENUM)
        {
            return Some(("table".to_string(), n.clone()));
        }
        if let Some(found) = self.shape_mismatch(arg, &want) {
            return Some(found);
        }
        let mut got = inf.expr_type(arg);
        if let Some(lit) = literal_type(arg).filter(|_| inf.wants_literal(&want, 0)) {
            got = lit;
        }
        // A field read is not narrowed: its falsy members are left out (LuaLS).
        if arg.kind() == INDEX_EXPR {
            got = truthy(got);
        }
        // `math.ceil(os.date('%H'))`: Lua turns a string into the number a
        // library function takes. By default (LuaLS) a string counts as that
        // number unless it is a literal that is none (`math.floor('x')`);
        // `cfx.strict` asks for the `tonumber()`.
        let literal = &inf.text[arg.text_range()];
        let long = || {
            let eq = literal.strip_prefix('[')?.bytes().take_while(|&b| b == b'=').count();
            literal.get(eq + 2..literal.len().checked_sub(eq + 2)?)
        };
        let no_number = arg.kind() == LITERAL_EXPR
            && crate::util::unquote(literal).or_else(long).is_some_and(|v| !crate::util::lua_number(v));
        // What is checked; the message shows the argument's own type.
        let shown = if arg.kind() == INDEX_EXPR { truthy_shown(inf.expr_type(arg)) } else { got.clone() };
        if library
            && !inf.ts_strict.get()
            && !no_number
            && let Some(num) = members_of(&want).into_iter().find(|m| value_kind(m) == K::Num)
        {
            let coerce = |m: T| match &m {
                T::Str(v, _) if !crate::util::lua_number(v) => m,
                _ if value_kind(&m) == K::Str => num.clone(),
                _ => m,
            };
            got = union(members_of(&got).into_iter().map(coerce).collect());
        }
        // A documented function passed where a `fun(...)` is wanted: its
        // parameters and returns against that shape.
        if let T::Fun(wf) = non_nil(want.clone())
            && arg.kind() == NAME_EXPR
            && let Some(gf) = inf.function_body(arg).and_then(|b| self.documented_signature(&b))
        {
            let mismatch = !inf.exhausted.get() && self.callback_mismatch(&wf, &gf);
            return mismatch
                .then(|| (crate::luacats::view(&T::Fun(Box::new(gf))), crate::luacats::view(&non_nil(want))));
        }
        if inf.exhausted.get() || inf.can_cast(&got, &want) != Some(false) {
            return None;
        }
        Some((crate::luacats::view(&shown), crate::luacats::view(&want)))
    }

    /// A function's own doc as a `fun(...)` type: its parameters in order
    /// (untyped where no `---@param` names one) and `---@return`s. None
    /// without a `---@param` or `---@return`.
    pub(super) fn documented_signature(&self, body: &SyntaxNode) -> Option<FunType> {
        let inf = &self.inf;
        // Its doc tags, also where no statement binds it
        // (`{ f = function(x) end }`).
        let tags = inf.doc_stat_of(body).map(|s| stat_tags(inf.text, &s)).unwrap_or_default();
        if !tags.iter().any(|t| matches!(t, Tag::Param { .. } | Tag::Return { .. })) {
            return None;
        }
        let mut params = Vec::new();
        for p in body
            .children()
            .filter(|c| c.kind() == PARAM_LIST)
            .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())
        {
            let tok = p.first_token()?;
            let n = if tok.kind() == DOT3 { "...".to_string() } else { tok.text().to_string() };
            let (ty, optional) = tags
                .iter()
                .find_map(|t| match t {
                    Tag::Param { name, optional, ty, .. } if *name == n => Some((ty.clone(), *optional)),
                    _ => None,
                })
                .unwrap_or((None, false));
            params.push(crate::luacats::FunParam { name: n, ty, optional });
        }
        let rets = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets),
                _ => None,
            })
            .flatten()
            .collect();
        Some(FunType { params, rets, is_async: false })
    }

    /// A callback `got` that surely does not fit the function type `want`:
    /// a parameter not taking what `want` passes there, a parameter it
    /// requires that `want` never passes, or a return `want` cannot use.
    pub(super) fn callback_mismatch(&self, want: &FunType, got: &FunType) -> bool {
        if got.params.first().is_some_and(|p| p.name == "self") || want.params.first().is_some_and(|p| p.name == "self")
        {
            return false;
        }
        self.fun_mismatch(want, got)
    }

    /// `callback_mismatch` without its `self` guard: the parameters in the
    /// order given.
    pub(super) fn fun_mismatch(&self, want: &FunType, got: &FunType) -> bool {
        let inf = &self.inf;
        let known = |t: &T| !has_unknown(t) && !mentions_any(t) && !matches!(t, T::Name(n) if n.len() == 1);
        let open = want.params.iter().any(|p| p.name == "...");
        for (i, gp) in got.params.iter().enumerate() {
            if gp.name == "..." {
                break;
            }
            match want.params.get(i) {
                Some(wp) if wp.name == "..." => break,
                Some(wp) => {
                    if let (Some(e), Some(p)) = (&wp.ty, &gp.ty)
                        && known(e)
                        && known(p)
                    {
                        // `x?: T` takes nil too.
                        let p = if gp.optional && !maybe_nil(p) { T::Optional(Box::new(p.clone())) } else { p.clone() };
                        if inf.cast(e, &p, 0) == Some(false) {
                            return true;
                        }
                    }
                }
                // A parameter `want` never passes: nil there, which its type
                // must take.
                None if !open => {
                    if let Some(p) = &gp.ty
                        && !gp.optional
                        && known(p)
                        && !maybe_nil(p)
                    {
                        return true;
                    }
                }
                None => break,
            }
        }
        // A `void` return takes any (TypeScript: the value is ignored).
        want.rets.iter().zip(&got.rets).any(|(w, g)| {
            known(&w.ty)
                && known(&g.ty)
                && !matches!(g.ty, T::Dots)
                && !matches!(w.ty, T::Dots)
                && !is(&w.ty, "void")
                && inf.cast(&g.ty, &w.ty, 0) == Some(false)
        })
    }

    /// `function u() end` / `function h.f() end` writes a function where a
    /// `---@type` local or a class's `---@field` takes another type: as an
    /// assignment of a function value (`assign_mismatches`), (where, code,
    /// message). A global and a `:` method (`function C:__index()` over a
    /// `table` field) are left alone, as LuaLS.
    pub(crate) fn function_stat_mismatch(&self, n: &SyntaxNode) -> Option<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let fname = n.children().find(|c| c.kind() == FUNC_NAME)?;
        let parts: Vec<SyntaxToken> =
            fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let got = name("function");
        let fits = |want: &T| {
            has_unknown(want) || mentions_any(want) || inf.can_cast(&got, want) != Some(false) || inf.exhausted.get()
        };
        match parts.as_slice() {
            [one] => {
                let Some(Target::Decl(d)) = inf.ref_at(one.text_range()).map(|r| r.target) else { return None };
                // As `p = function() end`: a parameter typed only by
                // the `fun(...)` its function is passed as takes any value.
                if inf.names.decls[d].kind == DeclKind::Param
                    && !inf.strict_profile.get()
                    && inf
                        .root
                        .covering_element(inf.names.decls[d].range)
                        .into_token()
                        .filter(|tok| tok.kind() == NAME)
                        .is_some_and(|tok| inf.own_param_type(&tok).is_none())
                {
                    return None;
                }
                let want = self.declared_local(d)?;
                (!fits(&want)).then(|| {
                    (
                        one.text_range(),
                        "cast-local-type",
                        format!(
                            "This variable is defined as type `{}`. Cannot convert its type to `function`.",
                            crate::luacats::view(&want)
                        ),
                    )
                })
            }
            [object, field] if !fname.children_with_tokens().any(|e| e.kind() == COLON) => {
                let class = match inf.ref_at(object.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => non_nil(inf.decl_type(d)),
                    _ => return None,
                };
                let T::Name(class) = class else { return None };
                let want = self.class_field_type(&class, field.text())?;
                (!fits(&want)).then(|| {
                    (
                        fname.text_range(),
                        "assign-type-mismatch",
                        format!("Cannot assign `function` to `{}`.", crate::luacats::view(&want)),
                    )
                })
            }
            _ => None,
        }
    }

    /// A function whose own types (`: T`, `---@param`, `---@return`) do not
    /// fit the `fun(...)` its place gives, TypeScript's check of a function
    /// value against its target: `function A:m(x: integer)` against the
    /// `---@field` / interface member `m: fun(self: A, x: string)` (of `A` or
    /// a parent), a `function` value against the `fun` of the local, field,
    /// table field or parameter it is written to. A parameter not taking
    /// what the target passes, one it requires that the target never passes,
    /// a return the target cannot use (`callback_mismatch`). Under the
    /// strict profile and `cfx.strict` (LuaLS checks none of them).
    /// (where, the function's type, the target's), `self` left out of both
    /// for a `:` method.
    pub(crate) fn signature_mismatch(&self, n: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        if !(inf.strict_profile.get() || inf.ts_strict.get()) || inf.exhausted.get() {
            return None;
        }
        let body = n.children().find(|c| c.kind() == FUNC_BODY)?;
        let mut got = self.documented_signature(&body)?;
        let (want, colon, range) = match n.kind() {
            FUNCTION_EXPR => {
                (inf.expected_type(n).map(non_nil).and_then(one_fun)?, false, n.first_token()?.text_range())
            }
            FUNCTION_STAT => {
                let fname = n.children().find(|c| c.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> =
                    fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let [object, method] = parts.as_slice() else { return None };
                let class = match inf.ref_at(object.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => non_nil(inf.decl_type(d)),
                    _ => name(object.text()),
                };
                let T::Name(_) = class else { return None };
                let want =
                    inf.member_of_type(&class, &Key::Name(method.text().to_string())).map(non_nil).and_then(one_fun)?;
                (want, fname.children_with_tokens().any(|e| e.kind() == COLON), fname.text_range())
            }
            _ => return None,
        };
        let mut want = *want;
        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
        if colon {
            // `obj:m(x)` passes `obj` first: a member without `self` is
            // another shape.
            if !is_self(&want) {
                return None;
            }
            want.params.remove(0);
        } else if is_self(&want) && is_self(&got) {
            want.params.remove(0);
            got.params.remove(0);
        }
        self.fun_mismatch(&want, &got).then(|| {
            (range, crate::luacats::view(&T::Fun(Box::new(got))), crate::luacats::view(&T::Fun(Box::new(want))))
        })
    }

    /// `---@type Api` on `local c = Mod` (`cfx.strict`): `Mod` a local table no
    /// code assigns again, whose fields the file writes by name only (its
    /// constructor, `Mod.f = v`, `function Mod.f()`), given where an
    /// `interface` (or `(exact)` class) is expected: its fields against the
    /// type's, as TypeScript checks a value's shape. (The value's range, the
    /// code, the message.)
    pub(crate) fn module_shape_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if !(inf.strict_profile.get() || inf.ts_strict.get()) || inf.exhausted.get() {
            return out;
        }
        let values = stat
            .children()
            .find(|c| c.kind() == EXPR_LIST)
            .map(|l| l.children().filter(|v| v.kind() == NAME_EXPR).collect::<Vec<_>>())
            .unwrap_or_default();
        for value in values {
            let Some(T::Name(class)) = inf.expected_type(&value).map(non_nil) else { continue };
            if !inf.declared_class(&class).is_some_and(|d| d.exact) {
                continue;
            }
            let Some(fields) = self.module_fields(&value) else { continue };
            let given: Vec<String> = fields.iter().map(|(n, _)| n.clone()).collect();
            if let Some(missing) = self.class_missing(&class, &given).filter(|m| !m.is_empty()) {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                out.push((
                    value.text_range(),
                    "missing-fields",
                    format!("Missing required fields in type `{class}`: {list}"),
                ));
            }
            let own = &inf.text[value.text_range()];
            for (field, node) in &fields {
                let Some(member) = inf.member_of_type(&name(&class), &Key::Name(field.clone())).map(non_nil) else {
                    continue;
                };
                let body = match node.kind() {
                    FUNC_BODY => Some(node.clone()),
                    FUNCTION_EXPR | NAME_EXPR => inf.function_body(node),
                    _ => None,
                };
                let found = match (body, one_fun(member.clone())) {
                    (Some(body), Some(want)) => {
                        let Some(mut got) = self.documented_signature(&body) else { continue };
                        let mut want = *want;
                        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
                        // `function Mod:f()` takes the object first: a member
                        // without `self` is another shape.
                        let colon = body
                            .parent()
                            .and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME))
                            .is_some_and(|n| n.children_with_tokens().any(|e| e.kind() == COLON));
                        if colon {
                            if !is_self(&want) {
                                continue;
                            }
                            want.params.remove(0);
                        } else if is_self(&want) && is_self(&got) {
                            want.params.remove(0);
                            got.params.remove(0);
                        }
                        self.fun_mismatch(&want, &got).then(|| {
                            (
                                crate::luacats::view(&T::Fun(Box::new(got))),
                                crate::luacats::view(&T::Fun(Box::new(want))),
                            )
                        })
                    }
                    (None, _) if node.kind() != FUNC_BODY => {
                        let got = inf.expr_type(node);
                        (!has_unknown(&got) && !mentions_any(&got) && inf.can_cast(&got, &member) == Some(false))
                            .then(|| (crate::luacats::view(&got), crate::luacats::view(&member)))
                    }
                    _ => None,
                };
                if let Some((got, want)) = found {
                    out.push((
                        value.text_range(),
                        "assign-type-mismatch",
                        format!("Cannot assign `{own}` to `{class}`: its `{field}` is `{got}`, not `{want}`."),
                    ));
                }
            }
        }
        out
    }

    /// The fields a local table no code assigns again gets, each with its value
    /// (a `function M.f()`'s body): its constructor's named fields, `M.f = v`
    /// and `function M.f()`. None when another key or a computed one is
    /// written, or when the table is passed to a call, which may give it fields
    /// or a metatable (`setmetatable(M, { __index = Base })`, `fill(M)`).
    pub(super) fn module_fields(&self, value: &SyntaxNode) -> Option<Vec<(String, SyntaxNode)>> {
        let inf = &self.inf;
        let Target::Decl(d) = inf.ref_at(value.first_token()?.text_range())?.target else { return None };
        if inf.names.decls[d].kind != DeclKind::Local || inf.written_decls().contains(&d) {
            return None;
        }
        let table = inf.local_value(value).filter(|t| t.kind() == TABLE_EXPR)?;
        let mut out: Vec<(String, SyntaxNode)> = Vec::new();
        for f in table.children() {
            if f.kind() != FIELD_NAMED {
                return None;
            }
            let n = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?;
            out.push((n.text().to_string(), f.children().last()?));
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let n = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent())?;
            if n.parent().is_some_and(|a| a.kind() == ARG_LIST) {
                return None;
            }
            if n.kind() == FUNC_NAME {
                let field =
                    n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).nth(1)?;
                out.push((field.text().to_string(), n.parent()?.children().find(|c| c.kind() == FUNC_BODY)?));
                continue;
            }
            let Some(var) =
                n.parent().filter(|i| i.kind() == INDEX_EXPR && i.parent().is_some_and(|l| l.kind() == VAR_LIST))
            else {
                continue;
            };
            let field = crate::lint::field_name(&var)?;
            let i = var.parent()?.children().position(|c| c == var)?;
            let v = var.parent()?.parent()?.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
            out.push((field.text().to_string(), v));
        }
        Some(out)
    }

    /// `{ clip = Clip }` where the constructor's type asks for one `fun(...)`
    /// there: the function `Clip` names against it, as a function written in
    /// its place is (`signature_mismatch`).
    pub(crate) fn named_function_mismatch(&self, e: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        if !(inf.strict_profile.get() || inf.ts_strict.get())
            || inf.exhausted.get()
            || !e.parent().is_some_and(|p| matches!(p.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS))
        {
            return None;
        }
        let body = inf.function_body(e)?;
        let mut got = self.documented_signature(&body)?;
        let mut want = *inf.expected_type(e).map(non_nil).and_then(one_fun)?;
        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
        if is_self(&want) && is_self(&got) {
            want.params.remove(0);
            got.params.remove(0);
        }
        self.fun_mismatch(&want, &got).then(|| {
            (
                e.text_range(),
                crate::luacats::view(&T::Fun(Box::new(got))),
                crate::luacats::view(&T::Fun(Box::new(want))),
            )
        })
    }

    /// `C(x)` on a local `---@class C` with `---@overload fun(x: T): C`: an
    /// argument no overload takes.
    pub(super) fn class_call_mismatch(
        &self,
        call: &SyntaxNode,
        callee: &SyntaxNode,
        arg: &SyntaxNode,
    ) -> Option<(String, String)> {
        let inf = &self.inf;
        if call.kind() != CALL_EXPR || callee.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = inf.ref_at(callee.first_token()?.text_range())?.target else { return None };
        let tags = stat_tags(inf.text, &inf.decl_stat(d)?);
        if !tags.iter().any(|t| matches!(t, Tag::Class { .. })) {
            return None;
        }
        let i = arg.parent()?.children().position(|c| c == *arg)?;
        let wants: Vec<T> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => Some(f.params.get(i).map(|p| p.ty.clone())),
                _ => None,
            })
            .collect::<Option<Vec<Option<T>>>>()?
            .into_iter()
            .collect::<Option<Vec<T>>>()?;
        let got = inf.expr_type(arg);
        let first = wants.first()?.clone();
        for w in &wants {
            if has_unknown(w) || mentions_any(w) || inf.can_cast(&got, w) != Some(false) {
                return None;
            }
        }
        (!inf.exhausted.get()).then(|| (crate::luacats::view(&got), crate::luacats::view(&first)))
    }

    /// `C:f()` on `function C.f(a)` of this file: the object is passed as `a`,
    /// and does not fit its `---@param`: (the `:`, its type, the parameter's).
    pub(crate) fn self_mismatch(&self, call: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        let object = call.first_child()?;
        let m = crate::api::method_name(call)?;
        let body = inf.method_body(&object, m.text())?;
        if !inf.dot_defined(&body) {
            return None;
        }
        let want = inf.body_info(&body).params.first().cloned().flatten()?;
        let colon = call.children_with_tokens().find(|e| e.kind() == COLON)?.text_range();
        let got = inf.expr_type(&object);
        if has_unknown(&want) || mentions_any(&want) || inf.exhausted.get() || inf.cast(&got, &want, 0) != Some(false) {
            return None;
        }
        Some((colon, crate::luacats::view(&got), crate::luacats::view(&want)))
    }

    /// `---@cast x T` on a local whose doc comment declares its type, when `T`
    /// does not fit that type: (declared, `T`).
    pub(crate) fn cast_mismatch(&self, d: usize, ty: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        let declared = match decl.kind {
            DeclKind::Local => inf.decl_stat(d).is_some_and(|st| {
                stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            }),
            DeclKind::Param => true,
            _ => false,
        };
        if !declared {
            return None;
        }
        let def = inf.decl_type(d);
        if has_unknown(&def) || mentions_any(&def) || is(&def, "any") {
            return None;
        }
        // As LuaLS's `canCastType`: `T` must fit the declared type (a subclass,
        // one member of a union); nil is not checked.
        let fails = inf.cast(ty, &def, 0) == Some(false);
        (!inf.exhausted.get() && fails).then(|| (crate::luacats::view(&def), crate::luacats::view(ty)))
    }

    /// no-unknown: a local whose type nothing tells (`unknown`, not `any`).
    pub(crate) fn unknown_decl(&self, d: usize) -> bool {
        let t = self.inf.decl_type(d);
        !self.inf.exhausted.get() && is(&t, "unknown")
    }

    /// A local's type; `None` when it is not known.
    pub fn decl(&self, d: usize) -> Option<String> {
        let t = self.inf.decl_type(d);
        (!is(&t, "unknown") && !is(&t, "any")).then(|| crate::luacats::view(&t))
    }
}
