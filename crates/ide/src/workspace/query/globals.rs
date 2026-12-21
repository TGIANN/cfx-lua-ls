//! Globals and calls across files: names the file cannot pin down, the
//! globals other files give and their fields, calls of other files'
//! functions, and the signatures of documented functions.

use super::*;

impl Workspace {
    /// The signatures of the documented functions other files define that a
    /// file calls through a global (`Send(...)`, `UiUtility.sendNui(...)` after
    /// `UiUtility.sendNui = NuiSend`, `Obj:m(...)`), by the callee as written:
    /// the `---@overload`s, then the function itself, shaped for that call. A
    /// callee with more than one definition, or one in the file, is left out.
    /// `strict` (`cfx.strict`): a function without `---@return` returns what
    /// its own `return`s give (`FuncDef::inferred_ret`).
    /// Whether a type that resource `theirs` writes names a class that means
    /// another one in resource `home` (a class only theirs declares is read
    /// from there, `visible_classes`).
    pub(super) fn names_unclear(&self, home: usize, theirs: usize, types: &[DocType]) -> bool {
        let mut used = Vec::new();
        for t in types {
            super::super::type_names(t, &mut used);
        }
        used.iter().any(|n| match self.class_home(home, n) {
            Some(h) => Some(h) != self.class_home(theirs, n),
            // Theirs alone: only when no other resource declares it too.
            None => self.class_home(theirs, n).is_some() && self.class_unique_home(n).is_none(),
        })
    }

    /// The types other files declare for globals a file uses (`---@type Cfg`
    /// above `Config = ...`), by name: every such write the file's state sees.
    /// A global no other file declares is left out.
    pub(crate) fn ext_globals(
        &self,
        path: &Path,
        side: Option<FileSide>,
        overlay: &api::FileApi,
        globals: &[String],
    ) -> Vec<(String, DocType)> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let mut out = Vec::new();
        for g in globals {
            q.budget.set(BUDGET);
            let mut vals = Vec::new();
            q.resolve(&Ref::Global(g.clone()), &cx, &mut vals);
            let mut types: Vec<DocType> = Vec::new();
            for v in &vals {
                let Val::Anchor(a) = v else { continue };
                if !matches!(a.base, Base::Global { .. }) || !a.path.is_empty() {
                    continue;
                }
                for (d, dcx) in q.defs(a, false) {
                    // Its own `---@type` or cast, not a documented value it is
                    // given (`G = param`), which leaves out its other writes.
                    let Ref::Doc(t) = &d.value else { continue };
                    if !d.cast && !d.doc.lines().any(|l| l.trim_start().starts_with("@type")) {
                        continue;
                    }
                    if dcx.file == k || types.contains(t) {
                        continue;
                    }
                    if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&dcx.file).and_then(|e| e.resource))
                        && home != theirs
                        && self.names_unclear(home, theirs, std::slice::from_ref(t))
                    {
                        continue;
                    }
                    types.push(t.clone());
                }
                // `---@class M` / `M = {}` in another file binds the global
                // to the class (LuaLS): `self` in `function M:f()` here.
                for (file, dcx) in q.anchor_files(a) {
                    if file == k.as_str() {
                        continue;
                    }
                    let Some(api) = q.api(file) else { continue };
                    for (_, c) in api.class_binds.iter().filter(|(o, _)| matches!(o, api::Owner::Global(n) if n == g)) {
                        let t = DocType::Name(c.clone());
                        if !types.contains(&t)
                            && (cx.res == dcx.res
                                || !cx
                                    .res
                                    .zip(dcx.res)
                                    .is_some_and(|(h, t2)| self.names_unclear(h, t2, std::slice::from_ref(&t))))
                        {
                            types.push(t);
                        }
                    }
                }
            }
            if types.is_empty() {
                types = self.given_global_type(&q, &k, &cx, &vals);
            }
            match types.len() {
                0 => {}
                1 => out.push((g.clone(), types.remove(0))),
                _ => out.push((g.clone(), DocType::Union(types))),
            }
        }
        out
    }

    /// The globals of `globals` that no other file of the file's state writes,
    /// whole or a field of (`G = v`, `G.x = v`, `G[k] = v`).
    pub(crate) fn globals_only_here(
        &self,
        path: &Path,
        side: Option<FileSide>,
        overlay: &api::FileApi,
        globals: &[String],
    ) -> Vec<String> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let files = q.state_files(cx.res, cx.side);
        globals
            .iter()
            .filter(|g| {
                !files
                    .iter()
                    .any(|f| *f != k.as_str() && self.global_owners.get(g.as_str()).is_some_and(|o| o.contains(*f)))
            })
            .cloned()
            .collect()
    }

    /// What a global no file declares is given, when only other files write
    /// it and every write gives a class (a call's documented return, an
    /// export's: `G = mk()`, `Social = exports.lib:Social()`) or a type of its
    /// own (`written_type`); one other value (a table, a parameter, an
    /// unknown call) leaves it untyped.
    pub(super) fn given_global_type(&self, q: &Q, k: &str, cx: &Cx, vals: &[Val]) -> Vec<DocType> {
        let mut types: Vec<DocType> = Vec::new();
        for v in vals {
            let Val::Anchor(a) = v else { return Vec::new() };
            if !matches!(a.base, Base::Global { .. }) || !a.path.is_empty() {
                return Vec::new();
            }
            for (d, dcx) in q.defs(a, false) {
                // A file that writes it reads its own value (one bridge file
                // of several, loaded at run time).
                if dcx.file == k {
                    return Vec::new();
                }
                let mut given = Vec::new();
                match (&d.value, written_type(d, q.ws.game_of(&dcx.file), dcx.side, &|| q.ws.bridge_of(&dcx.file))) {
                    // A literal (`G = 5`), not a parameter of that type; or a
                    // library call (`tostring(x)`).
                    (Ref::Doc(_), Some(t)) if q.api(&dcx.file).is_some_and(|a| a.literal_defs.contains(&d.offset)) => {
                        given.push(t)
                    }
                    (Ref::Call(_), Some(t)) => given.push(t),
                    // A call's value only: a documented parameter given to a
                    // global is left out on purpose (`global_from_a_typed_local`).
                    (Ref::Call(_) | Ref::Method(..), None) => {
                        let mut out = Vec::new();
                        q.resolve(&d.value, &dcx, &mut out);
                        for o in &out {
                            match o {
                                Val::Anchor(Anchor { base: Base::Class { name, .. }, path }) if path.is_empty() => {
                                    given.push(DocType::Name(name.clone()))
                                }
                                _ => return Vec::new(),
                            }
                        }
                    }
                    _ => return Vec::new(),
                }
                if given.is_empty() {
                    return Vec::new();
                }
                for t in given {
                    if let (Some(home), Some(theirs)) = (cx.res, dcx.res)
                        && home != theirs
                        && self.names_unclear(home, theirs, std::slice::from_ref(&t))
                    {
                        return Vec::new();
                    }
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
        }
        types
    }

    /// `Config.text.title` where every write of that field has a type of its
    /// own (`written_type`): those types, keyed by the path as the file writes
    /// it. A field any write gives another value (a parameter, a table) stays
    /// unknown.
    /// The second list: the paths whose type a `---@type` or a cast declares.
    pub(crate) fn ext_global_fields(
        &self,
        path: &Path,
        side: Option<FileSide>,
        overlay: &api::FileApi,
        reads: &[String],
    ) -> (Vec<(String, DocType)>, Vec<String>) {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let mut out = Vec::new();
        let mut declared_paths = Vec::new();
        'read: for read in reads {
            q.budget.set(BUDGET);
            let mut parts = read.split('.');
            let Some(root) = parts.next() else { continue };
            let r = parts.fold(Ref::Global(root.to_string()), |r, f| Ref::Field(Box::new(r), f.to_string()));
            let mut vals = Vec::new();
            q.resolve(&r, &cx, &mut vals);
            let mut types: Vec<DocType> = Vec::new();
            let mut all_declared = true;
            for v in &vals {
                let Val::Anchor(a) = v else { continue 'read };
                // Through each table the path passes (`Other.s.deep` in `Other = { s = { deep = true } }`).
                let mut anchors = vec![a.clone()];
                let mut i = 0;
                while i < anchors.len() && anchors.len() < 16 {
                    for alias in q.aliases(&anchors[i], true) {
                        if !anchors.contains(&alias) {
                            anchors.push(alias);
                        }
                    }
                    i += 1;
                }
                let defs: Vec<(&Def, Cx)> = anchors.iter().flat_map(|a| q.defs(a, false)).collect();
                // A field declared with `---@type` is that type, whatever is
                // written to it later (as in LuaLS).
                let declared: Vec<DocType> =
                    defs.iter().filter_map(|(d, _)| declared_type(d).or_else(|| cast_type(d))).collect();
                if !declared.is_empty() {
                    for t in declared {
                        if !types.contains(&t) {
                            types.push(t);
                        }
                    }
                    continue;
                }
                all_declared = false;
                for (d, dcx) in defs {
                    let Some(t) = written_type_in(&q, d, &dcx.file, dcx.side) else { continue 'read };
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
            // `integer` and `number` together read as `number`.
            if types.iter().any(|t| matches!(t, DocType::Name(n) if n == "number")) {
                types.retain(|t| !matches!(t, DocType::Name(n) if n == "integer"));
            }
            if !types.is_empty() && all_declared {
                declared_paths.push(read.clone());
            }
            match types.len() {
                0 => {}
                1 => out.push((read.clone(), types.remove(0))),
                _ => out.push((read.clone(), DocType::Union(types))),
            }
        }
        (out, declared_paths)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ext_calls(
        &self,
        path: &Path,
        side: Option<FileSide>,
        overlay: &api::FileApi,
        text: &str,
        names: &crate::Names,
        parse: &crate::Parse,
        strict: bool,
    ) -> Vec<(String, Vec<FunType>)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out: Vec<(String, Vec<FunType>)> = Vec::new();
        let mut tried: HashSet<String> = HashSet::default();
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let declared = self.declared(path, overlay);
        // Callbacks waited for: the waiting function as documented, with what
        // the callback's handlers return.
        let mut callbacks: Vec<(String, String)> = Vec::new();
        // `pcall(F, a)` calls `F` too; `F.g` read as a value (`local f =
        // F.g`, `{ g = F.g }`) is kept for its signature, keyed as the callee
        // it would be.
        let sites =
            parse.syntax().descendants().filter(|n| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)).flat_map(|c| {
                let inner =
                    crate::types::pcall_target(text, &c).map(|(f, key, shift)| (c.clone(), Some((f, key, shift))));
                std::iter::once((c, None)).chain(inner)
            });
        let reads = parse.syntax().descendants().filter(crate::types::is_value_read).filter_map(|e| {
            let key = crate::types::callee_key(text, names, &e)?;
            Some((e.clone(), Some((e, key, 0))))
        });
        for (call, pcalled) in sites.chain(reads) {
            if self.cancelled() {
                break;
            }
            let value_read = call.kind() == INDEX_EXPR;
            let key = match &pcalled {
                Some((_, key, _)) => key.clone(),
                None => {
                    let Some(key) = crate::types::ext_call_key(text, names, &call) else { continue };
                    if let Some(cb) = crate::types::callback_key(text, &call)
                        && !callbacks.iter().any(|(c, _)| *c == cb)
                    {
                        callbacks.push((cb, key.clone()));
                    }
                    key
                }
            };
            if tried.contains(&key) {
                continue;
            }
            let Some(callee) = (match &pcalled {
                Some((f, _, _)) => Some(f.clone()),
                None => call.first_child(),
            }) else {
                continue;
            };
            let method_call = pcalled.is_none() && call.kind() == METHOD_CALL_EXPR;
            // A native or Lua library function.
            if !method_call && library_arity(names, &callee).is_some() {
                continue;
            }
            // No argument to check: kept for what it returns.
            let no_args = !value_read
                && call
                    .children()
                    .find(|c| c.kind() == ARG_LIST)
                    .is_none_or(|a| a.children().nth(pcalled.as_ref().map_or(0, |p| p.2)).is_none());
            let Some((root, mut fields)) = self.callee_chain(&cx, text, names, &callee) else { continue };
            // A local of the same name (the callee is keyed by its text) is not the
            // global; a lone local holding a function is followed (`local send = F`).
            match root {
                Ref::Global(_) => {}
                Ref::Local(d) if crate::types::keyed_local(names, d as usize, &key) => {}
                _ => continue,
            }
            // A local inside a function is kept only as its first value
            // (`local api = exports.res` in a handler): that value.
            let root = match root {
                Ref::Local(d) => overlay
                    .inner
                    .binary_search_by_key(&d, |(x, _)| *x)
                    .ok()
                    .map_or(Ref::Local(d), |i| overlay.inner[i].1.clone()),
                r => r,
            };
            tried.insert(key.clone());
            // `exports.res:f(a)`: the `:` passes the proxy, which FiveM drops, so
            // `a` is f's first parameter; `exports.res.f(a)` loses `a` (left alone).
            q.budget.set(BUDGET);
            let object = fields
                .iter()
                .take(fields.len().saturating_sub(usize::from(!method_call)))
                .fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
            let export_call = q.is_exports_proxy(&object, &cx);
            if export_call && !method_call {
                continue;
            }
            // `declare export 'res'.name(a: T): R`: what the call takes and gives,
            // over what the resource's code says.
            if export_call
                && let Some(m) = api::method_name(&call)
                && let Ref::Field(_, res) = &object
                && let Some((.., f)) = declared.exports.iter().find(|(r, n, _)| r == res && n == m.text())
            {
                out.push((key.clone(), vec![f.clone()]));
                continue;
            }
            if method_call {
                let Some(m) = api::method_name(&call) else { continue };
                fields.push(m.text().to_string());
            }
            let r = fields.iter().fold(root, |r, f| Ref::Field(Box::new(r), f.clone()));
            let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
            q.funcs_of_ref(&r, &cx, &mut found, &mut HashSet::default());
            // The same function reached more than once (`Core` set in a client and a
            // shared file); different functions only when their signatures agree.
            let mut defs: Vec<&(&FuncDef, Cx)> = Vec::new();
            for d in &found {
                if !defs.iter().any(|e| e.1.file == d.1.file && e.0.offset == d.0.offset) {
                    defs.push(d);
                }
            }
            // An export known only by its doc type (a TypeScript export's
            // signature): every value the callee may hold is that one type.
            if defs.is_empty() {
                let mut found = Vec::new();
                q.resolve(&r, &cx, &mut found);
                // `exports.res:f`: the values the export holds.
                let mut vals = Vec::new();
                for v in found {
                    match v {
                        Val::Anchor(Anchor { base: Base::Global { name, side, .. }, path })
                            if name == "exports" && path.len() == 2 =>
                        {
                            for (value, vcx) in q.export_values(&path[0], &path[1], side) {
                                q.resolve(&value, &vcx, &mut vals);
                            }
                        }
                        // `Api.f` where `---@class Api` sits on `Api = {}`: the
                        // class's `---@field f fun(...)`.
                        Val::Anchor(a) => {
                            let funs = q.class_field_funs(&a, cx.side);
                            if funs.is_empty() {
                                vals.push(Val::Anchor(a));
                            } else {
                                vals.extend(funs);
                            }
                        }
                        v => vals.push(v),
                    }
                }
                let funs: Vec<&FunType> =
                    vals.iter().filter_map(|v| if let Val::Fun(f, _) = v { Some(f.as_ref()) } else { None }).collect();
                if let Some(&g) = funs.first()
                    && funs.len() == vals.len()
                    && funs.iter().all(|h| *h == g)
                    && (g.params.iter().any(|p| p.ty.is_some()) || !g.rets.is_empty())
                {
                    if no_args && g.rets.is_empty() {
                        tried.remove(&key);
                        continue;
                    }
                    let mut funs = vec![g.clone()];
                    // `obj:f(x)` on a `fun(self, x)` field: the `:` fills `self`.
                    if !export_call {
                        shift_self(&mut funs, false, method_call);
                    }
                    out.push((key, funs));
                }
                continue;
            }
            let Some(&&(f, _)) = defs.first() else { continue };
            // A type guard, under its own key (`Infer::guard_effect`).
            if let Some((i, ty)) = f
                .guard
                .clone()
                .filter(|_| !defs.iter().any(|d| d.1.file == k) && defs.iter().all(|d| d.0.guard == f.guard))
            {
                let p = crate::luacats::FunParam { name: i.to_string(), ty: Some(ty), optional: false };
                out.push((
                    format!("{key} guard"),
                    vec![FunType { params: vec![p], rets: Vec::new(), is_async: false }],
                ));
            }
            let Some(mut funs) = self.signatures(&q, &k, &cx, &r, &defs, strict) else { continue };
            // A `---@field` of the table's class is one more definition (a
            // server-only signature beside a client function, read from a
            // shared file): checked only when it agrees.
            let mut found = Vec::new();
            q.resolve(&r, &cx, &mut found);
            let agree = found.into_iter().all(|v| match v {
                Val::Anchor(a) => {
                    q.class_field_funs(&a, cx.side).iter().all(|g| matches!(g, Val::Fun(g, _) if funs.contains(g)))
                }
                _ => true,
            });
            if !agree {
                continue;
            }
            if no_args && funs.iter().all(|g| g.rets.is_empty()) {
                // A later call with arguments may still need the parameters.
                tried.remove(&key);
                continue;
            }
            if !export_call {
                shift_self(&mut funs, f.method, method_call);
            }
            out.push((key, funs));
        }
        for (cb, key) in callbacks {
            let Some(rets) = q.callback_returns(&cx, &cb) else { continue };
            let rets: Vec<_> =
                rets.into_iter().map(|t| crate::luacats::FunRet { ty: t, name: None, optional: false }).collect();
            // Any arguments when the waiting function has no docs: the handler's
            // parameters are checked by fivem/event-argument-*.
            let any = || {
                vec![FunType {
                    params: vec![crate::luacats::FunParam { name: "...".to_string(), ty: None, optional: true }],
                    rets: Vec::new(),
                    is_async: false,
                }]
            };
            let mut funs = out.iter().find(|(k, _)| *k == key).map_or_else(any, |(_, f)| f.clone());
            for g in &mut funs {
                g.rets = rets.clone();
            }
            out.push((cb, funs));
        }
        // A library's own annotations that are wrong (`Plugin::fixed_returns`).
        for (key, funs) in &mut out {
            if let Some(rets) = crate::plugins::ALL.iter().find_map(|p| p.fixed_returns(key)) {
                for f in funs.iter_mut() {
                    f.rets = rets
                        .iter()
                        .map(|t| crate::luacats::FunRet { ty: t.clone(), name: None, optional: false })
                        .collect();
                }
            }
        }
        out
    }

    /// What calling one of `defs` (the functions `r` may hold, the first
    /// standing for all) gives, as its docs say; None when the file itself
    /// defines one, none is documented, they disagree, or a name in them means
    /// another class in the caller's resource.
    pub(super) fn signatures(
        &self,
        q: &Q<'_>,
        k: &str,
        cx: &Cx,
        r: &Ref,
        defs: &[&(&FuncDef, Cx)],
        strict: bool,
    ) -> Option<Vec<FunType>> {
        let &&(f, ref fcx) = defs.first()?;
        let inferred = |f: &FuncDef| if strict && f.returns.is_empty() { f.inferred_ret.clone() } else { None };
        if defs.iter().any(|d| d.1.file == k)
            || (f.param_types.is_empty() && f.overloads.is_empty() && f.returns.is_empty() && inferred(f).is_none())
        {
            return None;
        }
        let signature = |f: &FuncDef| -> Vec<FunType> {
            let own = FunType {
                params: f
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let ty = f.param_types.get(i).cloned().flatten();
                        // With `---@overload`s the shorter calls are theirs: the
                        // function itself takes what its doc says (LuaLS picks by
                        // it), not what its body tests for nil.
                        let nil_ok = f.overloads.is_empty() && f.nil_ok.get(i).copied().unwrap_or(false);
                        let optional = nil_ok || matches!(ty, Some(DocType::Optional(_)));
                        crate::luacats::FunParam { name: n.clone(), ty, optional }
                    })
                    .collect(),
                rets: f
                    .returns
                    .iter()
                    .cloned()
                    .chain(inferred(f))
                    // No `---@return` and no type read from a `return` that gives a
                    // value (`return count`): it gives something unknown, not nothing.
                    .chain(
                        (f.returns.is_empty() && inferred(f).is_none() && f.ret.is_some())
                            .then(|| DocType::Name("unknown".to_string())),
                    )
                    .map(|ty| crate::luacats::FunRet { ty, name: None, optional: false })
                    .collect(),
                is_async: false,
            };
            f.overloads.iter().cloned().chain(std::iter::once(own)).collect()
        };
        let mut funs = signature(f);
        if defs.iter().skip(1).any(|d| d.0.method != f.method || signature(d.0) != funs) {
            return None;
        }
        // A function of another resource (`@lib/file.lua`, an export) names its
        // types as that resource sees them: left out when a name means another
        // class here. A class only theirs declares is read from there
        // (`visible_classes`).
        if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&fcx.file).and_then(|e| e.resource))
            && home != theirs
        {
            let types: Vec<DocType> = funs.iter().map(|g| DocType::Fun(Box::new(g.clone()))).collect();
            if self.names_unclear(home, theirs, &types) {
                return None;
            }
        }
        // What it returns only when every value the callee may hold is one
        // of the functions found.
        if funs.iter().any(|g| !g.rets.is_empty()) && !q.funcs_complete(r, cx, &mut HashSet::default()) {
            for g in &mut funs {
                g.rets.clear();
            }
        }
        Some(funs)
    }
}
