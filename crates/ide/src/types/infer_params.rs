//! Parameters and arguments: `self`, a parameter's type from its docs or the
//! callback it is passed as, the type an argument is expected to have,
//! overloads, inherited docs, varargs and `for` loop variables.

use super::*;

impl<'a> Infer<'a> {
    /// `self` in `function obj:m()`: the type of `obj`.
    pub(super) fn self_type(&self, colon: &SyntaxToken) -> T {
        let Some(func_name) = colon.parent().filter(|p| p.kind() == FUNC_NAME) else { return unknown() };
        // `---@param self list<T>` above `function list:foo()`: the function's
        // own generics stay open (`<T>`); a bare generic says nothing.
        if let Some(stat) = func_name.parent() {
            let tags = stat_tags(self.text, &stat);
            let gens = generics(&tags);
            if let Some(t) = tags.into_iter().find_map(|t| match t {
                Tag::Param { name, ty: Some(ty), .. } if name == "self" => Some(ty),
                _ => None,
            }) && !matches!(&t, T::Name(n) if gens.contains(n))
            {
                let open: HashMap<String, T> = gens.iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
                return subst(&t, &open, &gens, false);
            }
        }
        let parts: Vec<SyntaxToken> =
            func_name.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let Some(first) = parts.first() else { return unknown() };
        if parts.len() > 2 {
            return unknown();
        }
        match self.ref_at(first.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) => self.decl_type(d),
            Some(Target::Global) => self.global_type(first.text()),
            None => unknown(),
        }
    }

    /// A parameter: its `---@param` type, else `any`.
    pub(super) fn param_type(&self, tok: &SyntaxToken) -> T {
        self.given_param_type(tok).unwrap_or_else(|| name("any"))
    }

    /// A parameter's type, when something gives one: its own, else the
    /// `fun(...)` the function is passed as.
    pub(super) fn given_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        self.own_param_type(tok).or_else(|| self.context_param_type(tok))
    }

    /// The type the parameter's own doc or annotation gives (or the parent
    /// class's method it overrides): the one LuaLS holds a reassignment to.
    pub(super) fn own_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        // Lua 5.5's named varargs `...args`: a table of them.
        if tok.kind() == NAME
            && tok.parent().is_some_and(|p| p.kind() == PARAM && p.first_token().is_some_and(|t| t.kind() == DOT3))
        {
            return Some(name("table"));
        }
        let body = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        let stat = match holder.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(holder.clone()),
            FUNCTION_EXPR => holder.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == holder)
            }),
            _ => None,
        };
        let pname = tok.text();
        let index = body.children().find(|c| c.kind() == PARAM_LIST).and_then(|l| {
            l.children().filter(|p| p.kind() == PARAM).position(|p| p.first_token().as_ref() == Some(tok))
        });
        // The `---@param` LuaLS binds to this function: the block above the
        // line its `function` starts on (a statement, a table field, a call
        // argument), the first function there with this parameter. It wins
        // over the type a table's class gives the field.
        for tag in crate::docbind::function_tags(&self.root, self.text, &body) {
            match tag {
                Tag::Param { name: n, ty: Some(t), optional, .. } if n == pname => {
                    return Some(if optional { T::Optional(Box::new(t)) } else { t });
                }
                // `---@vararg T` for `...`.
                Tag::Vararg(t) if pname == "..." => return Some(t),
                _ => {}
            }
        }
        if let Some(stat) = &stat {
            let tags = stat_tags(self.text, stat);
            // `---@type fun(x: number)` on the function.
            for tag in &tags {
                if let Tag::Type { tys } = tag
                    && let (Some(T::Fun(f)), Some(i)) = (tys.first(), index)
                    && let Some(t) = f.params.get(i).and_then(|p| p.ty.clone())
                {
                    return Some(t);
                }
            }
            // `---@overload fun(a: string)` / `fun(a: number)`: any of them. A
            // method's (`function C:m(a)`) may start with `self` (LuaLS skips it).
            if let Some(i) = index {
                let method = holder.kind() == FUNCTION_STAT
                    && holder
                        .children()
                        .find(|c| c.kind() == FUNC_NAME)
                        .is_some_and(|n| n.children_with_tokens().any(|t| t.kind() == COLON));
                let from: Vec<T> = tags
                    .iter()
                    .filter_map(|t| match t {
                        Tag::Overload(T::Fun(f)) => {
                            let skip = usize::from(method && f.params.first().is_some_and(|p| p.name == "self"));
                            f.params.get(i + skip).and_then(|p| p.ty.clone())
                        }
                        _ => None,
                    })
                    .collect();
                if !from.is_empty() {
                    return Some(union(from));
                }
            }
        }
        // An override: `function B:f(x)` takes `x` from a parent class's `A:f`.
        if holder.kind() == FUNCTION_STAT
            && let Some(i) = index
            && let Some(t) = self.inherited_param(&holder, &body, i)
        {
            return Some(t);
        }
        None
    }

    /// The `fun(...)` types a function is passed or put as: a function
    /// expression's expected type; for a local function, the ones where it
    /// is passed by name (`work(cb)`).
    pub(crate) fn context_funs(&self, holder: &SyntaxNode) -> Vec<FunType> {
        match holder.kind() {
            FUNCTION_EXPR => self.expected_type(holder).and_then(one_fun).map(|f| *f).into_iter().collect(),
            LOCAL_FUNCTION_STAT => {
                let Some(d) = holder
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == NAME)
                    .and_then(|t| self.decl_at(t.text_range()))
                else {
                    return Vec::new();
                };
                let args = self.local_args.get_or_init(|| {
                    let mut out: HashMap<usize, Vec<SyntaxNode>> = HashMap::default();
                    for r in &self.names.refs {
                        if let Target::Decl(d) = r.target
                            && let Some(e) =
                                self.root.covering_element(r.range).ancestors().find(|a| a.kind() == NAME_EXPR)
                            && e.parent().is_some_and(|p| p.kind() == ARG_LIST)
                        {
                            out.entry(d).or_default().push(e);
                        }
                    }
                    out
                });
                args.get(&d)
                    .into_iter()
                    .flatten()
                    .filter_map(|e| self.expected_type(e).and_then(one_fun).map(|f| *f))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The type a parameter takes from where its function is passed or put
    /// (`f(function(x) end)` with `f` taking a `fun(x: integer)`).
    pub(super) fn context_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        let body = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        let index = body.children().find(|c| c.kind() == PARAM_LIST).and_then(|l| {
            l.children().filter(|p| p.kind() == PARAM).position(|p| p.first_token().as_ref() == Some(tok))
        });
        if let Some(i) = index
            && let Some(t) = self.context_funs(&holder).iter().find_map(|f| context_param(f, i))
        {
            return Some(t);
        }
        None
    }

    /// The type a function of the library asks for at a function or table
    /// argument (`setmetatable(t, { __index = function(t, k) end })`):
    /// its `---@param`, or the `---@overload` the arguments pick (by the event
    /// name of `AddEventHandler`).
    pub(super) fn library_callback_type(&self, e: &SyntaxNode, parent: &SyntaxNode) -> Option<T> {
        let call = parent.parent().filter(|c| c.kind() == CALL_EXPR)?;
        let callee = call.first_child()?;
        let mut root = callee.clone();
        while root.kind() == INDEX_EXPR && root.children_with_tokens().any(|c| c.kind() == DOT) {
            root = root.first_child()?;
        }
        if root.kind() != NAME_EXPR
            || !root.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        {
            return None;
        }
        let path: String = self.text[callee.text_range()].split_whitespace().collect();
        let item =
            crate::library::function_for(&path, self.game.get(), self.side.get()).map(crate::library::resolved)?;
        let doc = item.doc?;
        let args: Vec<SyntaxNode> = parent.children().collect();
        let i = args.iter().position(|a| a == e)?;
        // `table.sort(xs, function(a, b) end)`: the other arguments bind `T`.
        if crate::library::file_text(item.file)[doc].contains("@generic") {
            return self.library_arg_type(&callee, &args, i);
        }
        let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
        let mut own = FunType { params: Vec::new(), rets: Vec::new(), is_async: false };
        let mut funs = Vec::new();
        for t in tags.into_iter().map(|t| t.tag) {
            match t {
                Tag::Param { name, optional, ty, .. } => {
                    own.params.push(crate::luacats::FunParam { name, ty, optional })
                }
                Tag::Overload(T::Fun(f)) => funs.push(*f),
                _ => {}
            }
        }
        funs.push(own);
        let (kept, _) = self.choose_overload(funs, Vec::new(), true, &args, None)?;
        agreed(kept.iter().map(|f| f.params.get(i).and_then(fun_param_type)))
    }

    /// `expected_type` of an argument (`parent`: its `ARG_LIST`).
    pub(super) fn expected_arg(&self, e: &SyntaxNode, parent: &SyntaxNode) -> Option<T> {
        let call = parent.parent()?;
        let mut i = parent.children().position(|c| c == *e)?;
        let mut callee = call.first_child()?;
        // `RegisterNetEvent('shop:buy', function(item, amount) end)` with
        // `declare event 'shop:buy'(item: string, amount: integer)`.
        if i == 1
            && e.kind() == FUNCTION_EXPR
            && let Some(f) = self.declared_event(&call)
        {
            return Some(T::Fun(Box::new(f.clone())));
        }
        // `RegisterNUICallback('buy', function(data, cb) end)`: what the NUI
        // page sends and waits for.
        if i == 1
            && e.kind() == FUNCTION_EXPR
            && let Some(f) = self.declared_nui_callback(&call)
        {
            return Some(T::Fun(Box::new(f.clone())));
        }
        // `Player(src).state:set('job', v, true)` with `declare state player.job: T`.
        if i == 1
            && let Some(t) = self.declared_state_set(&call)
        {
            return Some(t.clone());
        }
        // `TriggerServerEvent('shop:buy', item, 2)` with `declare event`.
        if let Some(t) = self.declared_event_arg(&call, i) {
            return Some(t);
        }
        // `pcall(work, fn)`, `xpcall(work, handler, fn)`.
        let args: Vec<SyntaxNode> = parent.children().collect();
        let mut shift = 0;
        match self.builtin(&callee).as_ref() {
            "pcall" if i >= 1 => {
                callee = args[0].clone();
                i -= 1;
                shift = 1;
            }
            "xpcall" if i >= 2 => {
                callee = args[0].clone();
                i -= 2;
                shift = 2;
            }
            _ => {}
        }
        // `pcall(F, a)` with `F` a documented function of another file.
        if shift > 0
            && let Some((fs, _)) = self.pcall_funs(&call)
        {
            let (kept, _) = self.choose_overload(fs, Vec::new(), true, &args[shift..], None)?;
            return agreed(kept.iter().map(|f| f.params.get(i).and_then(fun_param_type)));
        }
        // `f(1, function(a) end)` with `---@overload fun(a: 1, c: fun(x: number))`;
        // `send('open', { ... })` with `---@overload fun(a: 'open', d: Open)`.
        if call.kind() == CALL_EXPR
            && matches!(e.kind(), FUNCTION_EXPR | TABLE_EXPR)
            && let Some((kept, _)) = self.overloads_kept(&callee, &args)
            && let [only] = kept.as_slice()
            && let Some(t) = only.params.get(i).and_then(|p| p.ty.clone())
        {
            return Some(t);
        }
        // `obj:on('died', function(i) end)` with `on` declared several times.
        if call.kind() == METHOD_CALL_EXPR
            && e.kind() == FUNCTION_EXPR
            && let Some(m) = crate::api::method_name(&call)
            && let Some(fs) = field_funs(&self.index_type(&callee, &Key::Name(m.text().to_string())))
            && let Some((kept, _)) = self.choose_overload(fs, Vec::new(), false, &args, Some(self.expr_type(&callee)))
            && let [only] = kept.as_slice()
            && let Some(t) = only.params.get(i + 1).and_then(|p| p.ty.clone())
        {
            return Some(t);
        }
        // A function of another file: the overload the arguments pick; its
        // `---@generic` names (`<T>` here) bound by the other arguments, as
        // for this file's own.
        if let Some(fs) = self.ext_funs(&call) {
            let (kept, _) = self.choose_overload(fs, Vec::new(), true, &args, None)?;
            return agreed(kept.iter().map(|f| {
                let want = f.params.get(i).and_then(fun_param_type)?;
                let mut gens = Vec::new();
                open_generics(&T::Fun(Box::new(f.clone())), &mut gens);
                if gens.is_empty() || !matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR) {
                    return Some(want);
                }
                let mut map = HashMap::default();
                for (j, a) in args.iter().enumerate() {
                    if j != i
                        && a.kind() != FUNCTION_EXPR
                        && let Some(p) = f.params.get(j).and_then(|p| p.ty.as_ref())
                    {
                        bind(p, &self.bound_arg_type(a), &gens, &mut map);
                    }
                }
                for g in &gens {
                    map.entry(g.clone()).or_insert_with(unknown);
                }
                Some(subst(&want, &map, &gens, true))
            }));
        }
        let info = if call.kind() == METHOD_CALL_EXPR {
            let m = crate::api::method_name(&call)?;
            // `function C.f(a, b)` called as `C:f(b)`: the object is `a`.
            if self.method_body(&callee, m.text()).is_some_and(|b| self.dot_defined(&b)) {
                i += 1;
            }
            match self.method_info(&callee, m.text()) {
                Some(info) => info,
                // No body here (an interface's member, a `---@field`): its
                // `fun(...)`, the object taking the first parameter.
                None => {
                    let T::Fun(f) = non_nil(self.index_type(&callee, &Key::Name(m.text().to_string()))) else {
                        return None;
                    };
                    return f.params.get(i + 1).and_then(fun_param_type);
                }
            }
        } else {
            match self.callee_info(&callee) {
                Some(info) => info,
                None => self.class_overload_info(&callee)?,
            }
        };
        // Past the listed parameters: the `...` one, for the rest.
        let vararg = || {
            let body = self.function_body(&callee)?;
            let last =
                body.children().find(|c| c.kind() == PARAM_LIST)?.children().filter(|p| p.kind() == PARAM).last()?;
            (last.first_token()?.text() == "...").then(|| info.params.last().cloned().flatten())?
        };
        let want = match info.params.get(i) {
            Some(p) => p.clone(),
            None => vararg(),
        }?;
        // `---@generic T`, `f(t, function(v) end)` with `t: T[]`: the other
        // arguments bind it (and the object of `obj:f(cb)` a `self: T`);
        // one left unbound is `unknown`.
        if !info.generics.is_empty() && matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR) {
            let mut map = HashMap::default();
            if call.kind() == METHOD_CALL_EXPR
                && let Some(Some(sp)) = &info.self_param
            {
                bind(sp, &self.expr_type(&callee), &info.generics, &mut map);
            }
            for (j, a) in args.iter().enumerate() {
                if j != i
                    && a.kind() != FUNCTION_EXPR
                    && let Some(Some(p)) = info.params.get(j)
                {
                    bind(p, &self.bound_arg_type(a), &info.generics, &mut map);
                }
            }
            for g in &info.generics {
                map.entry(g.clone()).or_insert_with(unknown);
            }
            return Some(subst(&want, &map, &info.generics, true));
        }
        Some(want)
    }

    /// The type the position of an expression asks for: a `fun(...)`
    /// parameter of the function called, the value type of a `---@type`
    /// table, the declared type of the local.
    pub(super) fn expected_type(&self, e: &SyntaxNode) -> Option<T> {
        let parent = e.parent()?;
        match parent.kind() {
            ARG_LIST => {
                let found = self.expected_arg(e, &parent);
                // A callback of a system's function whose code says only
                // `function` (`lib.callback.register(name, cb)`): the plugin's
                // `fun(...)`; also for a local function given by name.
                if matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR)
                    && !matches!(found, Some(T::Fun(_)))
                    && let Some(call) = parent.parent().filter(|c| c.kind() == CALL_EXPR)
                    && let Some(callee) = call.first_child()
                    && let Some(i) = parent.children().position(|c| c == *e)
                    && let Some(t) = crate::plugins::ALL
                        .iter()
                        .find_map(|p| p.callback_type(&self.text[callee.text_range()], i, self.side.get()))
                {
                    return Some(t);
                }
                // A function of the library (`RegisterNUICallback`, a native,
                // `AddEventHandler('onResourceStop', ...)` by its overload).
                if matches!(e.kind(), FUNCTION_EXPR | TABLE_EXPR | NAME_EXPR)
                    && found.is_none()
                    && let Some(t) = self.library_callback_type(e, &parent)
                {
                    return Some(t);
                }
                found
            }
            FIELD_NAMED | FIELD_INDEXED | FIELD_POS => {
                let ctor = parent.parent()?;
                let outer = self.expected_type(&ctor)?;
                let key = match parent.kind() {
                    FIELD_NAMED => Key::Name(
                        parent
                            .children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .find(|t| t.kind() == NAME)?
                            .text()
                            .to_string(),
                    ),
                    // `{ f }` is `[1] = f`.
                    FIELD_POS => Key::Index(name("integer")),
                    _ => Key::Index(parent.first_child().map_or_else(unknown, |k| self.expr_type(&k))),
                };
                self.member_of_type(&outer, &key)
            }
            EXPR_LIST => {
                let stat = parent.parent()?;
                // `return function(x) end` under `---@return fun(x: integer)`.
                if stat.kind() == RETURN_STAT {
                    let i = parent.children().position(|c| c == *e)?;
                    if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                        Tag::Type { tys } => tys.into_iter().nth(i),
                        _ => None,
                    }) {
                        return Some(t);
                    }
                    let body = stat.ancestors().find(|a| a.kind() == FUNC_BODY)?;
                    let holder = self.doc_stat_of(&body)?;
                    return stat_tags(self.text, &holder)
                        .into_iter()
                        .filter_map(|t| match t {
                            Tag::Return { rets, .. } => Some(rets),
                            _ => None,
                        })
                        .flatten()
                        .nth(i)
                        .map(|r| r.ty);
                }
                if !matches!(stat.kind(), LOCAL_STAT | ASSIGN_STAT) {
                    return None;
                }
                if parent.first_child().as_ref() == Some(e)
                    && let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                        Tag::Type { tys } => tys.into_iter().next(),
                        _ => None,
                    })
                {
                    return Some(t);
                }
                // `X.f = function(a) end`: the type of the field written, as
                // LuaLS types `a` from `---@field f fun(a: string)`.
                if stat.kind() != ASSIGN_STAT || e.kind() != FUNCTION_EXPR {
                    return None;
                }
                let i = parent.children().position(|c| c == *e)?;
                let var = stat
                    .children()
                    .find(|c| c.kind() == VAR_LIST)?
                    .children()
                    .nth(i)
                    .filter(|v| v.kind() == INDEX_EXPR)?;
                let field = crate::lint::field_name(&var)?;
                self.member_of_type(&self.expr_type(&var.first_child()?), &Key::Name(field.text().to_string()))
            }
            _ => None,
        }
    }

    /// A value of a class called: the first `---@overload fun(...)` written in
    /// the class's doc block (`---@class A` / `---@overload fun(x: T)`).
    pub(super) fn class_overload_info(&self, callee: &SyntaxNode) -> Option<Callee> {
        if !self.text.contains("@overload") {
            return None;
        }
        let T::Name(class) = non_nil(self.expr_type(callee)) else { return None };
        if !self.classes.contains_key(&class) {
            return None;
        }
        let mut lines = self.text.lines().map(str::trim_start).skip_while(|l| {
            l.strip_prefix("---@class")
                .map(str::trim_start)
                .and_then(|r| r.split(|c: char| c.is_whitespace() || c == ':').next())
                != Some(class.as_str())
        });
        lines.next()?;
        for l in lines.take_while(|l| l.starts_with("---")) {
            if let Some(rest) = l.strip_prefix("---@overload") {
                let (tags, _) =
                    crate::luacats::parse_block(&format!("---@overload {}", rest.trim()), TextSize::from(0));
                if let Some(T::Fun(f)) = tags.into_iter().find_map(|t| match t.tag {
                    Tag::Overload(t) => Some(t),
                    _ => None,
                }) {
                    return Some(Callee {
                        params: f.params.iter().map(|p| p.ty.clone()).collect(),
                        rets: Vec::new(),
                        generics: Vec::new(),
                        self_param: None,
                    });
                }
            }
        }
        None
    }

    /// A call of a function of the file with `---@overload`s: the returns of
    /// the first overload, then the function itself, that the arguments fit
    /// (count and types). None without overloads or when none fits.
    pub(super) fn overload_returns(&self, callee: &SyntaxNode, args: &[SyntaxNode]) -> Option<Vec<T>> {
        let (kept, gens) = self.overloads_kept(callee, args)?;
        Some(self.kept_returns(&kept, gens, args))
    }

    /// What a call gives when it may reach any of `kept`: each one's
    /// returns, a position the union of theirs.
    pub(super) fn kept_returns(&self, kept: &[FunType], gens: Vec<String>, args: &[SyntaxNode]) -> Vec<T> {
        let all: Vec<Vec<T>> = kept
            .iter()
            .map(|f| {
                self.apply(
                    &Callee {
                        params: f.params.iter().map(|p| p.ty.clone()).collect(),
                        rets: fun_rets(f),
                        generics: gens.clone(),
                        self_param: None,
                    },
                    args,
                )
            })
            .collect();
        if let [one] = all.as_slice() {
            return one.clone();
        }
        let n = all.iter().map(Vec::len).max().unwrap_or(0);
        (0..n).map(|i| union(all.iter().filter_map(|r| r.get(i).cloned()).collect())).collect()
    }

    /// `A()` on a `---@class A` local or global with `---@overload`s: the first
    /// overload's returns, `self` as the class.
    pub(super) fn class_call_returns(&self, callee: &SyntaxNode) -> Option<Vec<T>> {
        if callee.kind() != NAME_EXPR {
            return None;
        }
        let stat = match self.ref_at(callee.first_token()?.text_range())?.target {
            Target::Decl(d) => self.decl_stat(d)?,
            Target::Global => self
                .class_globals
                .get_or_init(|| {
                    let mut out = HashMap::default();
                    for s in self.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
                        if let Some(v) = s.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child())
                            && class_tag(self.text, &s).is_some()
                        {
                            out.entry(self.text[v.text_range()].to_string()).or_insert(s);
                        }
                    }
                    out
                })
                .get(&self.text[callee.text_range()])?
                .clone(),
        };
        let tags = stat_tags(self.text, &stat);
        let Some(crate::luacats::Own::Class(class)) = crate::luacats::own(&tags) else { return None };
        let class = class.to_string();
        let f = tags.iter().find_map(|t| match t {
            Tag::Overload(T::Fun(f)) => Some(f.clone()),
            _ => None,
        })?;
        Some(fun_rets(&f).into_iter().map(|r| if is(&r, "self") { name(&class) } else { r }).collect())
    }

    /// The `fun`s of a function with `---@overload`s (itself included) that a
    /// call with these arguments may reach, and the function's generics.
    pub(super) fn overloads_kept(
        &self,
        callee: &SyntaxNode,
        args: &[SyntaxNode],
    ) -> Option<(Vec<FunType>, Vec<String>)> {
        let Some(body) = self.function_body(callee) else {
            // A field declared several times (`---@field on fun(...)` lines).
            return self.choose_overload(field_funs(&self.expr_type(callee))?, Vec::new(), false, args, None);
        };
        self.body_overloads_kept(&body, args, false)
    }

    /// `overloads_kept` of a function body. `receiver`: a `:` call of a
    /// `function C:m()`, whose overloads' leading `self` is the object.
    pub(super) fn body_overloads_kept(
        &self,
        body: &SyntaxNode,
        args: &[SyntaxNode],
        receiver: bool,
    ) -> Option<(Vec<FunType>, Vec<String>)> {
        let stat = self.doc_stat_of(body)?;
        let tags = stat_tags(self.text, &stat);
        let mut candidates: Vec<FunType> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => {
                    let mut f = (**f).clone();
                    if receiver && f.params.first().is_some_and(|p| p.name == "self") {
                        f.params.remove(0);
                    }
                    Some(f)
                }
                _ => None,
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        // The function itself, as a `fun` of its parameters and returns.
        let info = self.body_info(body);
        let names: Vec<(String, bool)> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .map(|t| {
                        let optional = tags
                            .iter()
                            .any(|g| matches!(g, Tag::Param { name, optional: true, .. } if name == t.text()));
                        (t.text().to_string(), optional)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let own = FunType {
            params: names
                .into_iter()
                .zip(info.params.iter())
                .map(|((n, optional), ty)| crate::luacats::FunParam { name: n, ty: ty.clone(), optional })
                .collect(),
            rets: info
                .rets
                .iter()
                .map(|t| crate::luacats::FunRet { ty: t.clone(), name: None, optional: false })
                .collect(),
            is_async: false,
        };
        candidates.push(own);
        self.choose_overload(candidates, generics(&tags), true, args, None)
    }

    /// LuaLS's choice among the overloads of a call. `own`: the last candidate
    /// is the function itself; `object`: the value `obj:f()` passes first.
    pub(super) fn choose_overload(
        &self,
        mut candidates: Vec<FunType>,
        gens: Vec<String>,
        own: bool,
        args: &[SyntaxNode],
        object: Option<T>,
    ) -> Option<(Vec<FunType>, Vec<String>)> {
        // `'"died"'`: a string type written with its quotes inside is the literal.
        for f in &mut candidates {
            for p in &mut f.params {
                if let Some(T::Str(s, _)) = &mut p.ty
                    && s.len() >= 2
                    && (s.starts_with('"') && s.ends_with('"') || s.starts_with('\'') && s.ends_with('\''))
                {
                    *s = s[1..s.len() - 1].to_string();
                }
            }
        }
        // A literal argument as its literal type: `'y'` does not fit `a: 'x'`.
        let literal = |a: &SyntaxNode| -> Option<T> {
            let tok = a.first_token().filter(|_| a.kind() == LITERAL_EXPR)?;
            match tok.kind() {
                STRING => Some(T::Str(crate::util::unquote(tok.text())?.to_string(), Default::default())),
                NUMBER => tok.text().parse::<i64>().ok().map(T::Int),
                TRUE_KW => Some(T::Bool(true)),
                FALSE_KW => Some(T::Bool(false)),
                _ => None,
            }
        };
        let mut arg_types: Vec<T> = object
            .into_iter()
            .chain(
                args.iter().map(|a| literal(a).or_else(|| self.const_literal(a)).unwrap_or_else(|| self.expr_type(a))),
            )
            .collect();
        // A call last gives all its values (none at all for `f(g())` when `g`
        // returns nothing).
        if let Some(last) = args.last()
            && matches!(last.kind(), CALL_EXPR | METHOD_CALL_EXPR)
        {
            arg_types.pop();
            let rets = self.call_returns(last);
            if !(rets.len() == 1 && has_unknown(&rets[0])) {
                arg_types.extend(rets);
            } else {
                arg_types.push(unknown());
            }
        }
        let literal_mismatch = |a: &T, p: &T| match (a, p) {
            (T::Str(x, _), T::Str(y, _)) => x != y,
            (T::Int(x), T::Int(y)) => x != y,
            (T::Bool(x), T::Bool(y)) => x != y,
            (T::Str(..) | T::Int(_) | T::Bool(_), T::Union(parts)) => {
                parts.iter().all(|q| matches!(q, T::Str(..) | T::Int(_) | T::Bool(_)) && *q != *a)
            }
            _ => false,
        };
        // LuaLS: the overloads the argument count fits; among several, those
        // whose parameters all take the arguments, the ones matching a literal
        // argument exactly (`a: 'y'` for `'y'`) first; the returns of every
        // overload left.
        let counts = |f: &FunType| {
            let vararg = f.params.last().is_some_and(|p| p.name == "...");
            let fixed = f.params.len() - usize::from(vararg);
            let required = f
                .params
                .iter()
                .filter(|p| {
                    p.name != "..." && !p.optional && !p.ty.as_ref().is_some_and(|t| matches!(t, T::Optional(_)))
                })
                .count();
            arg_types.len() >= required && (vararg || arg_types.len() <= fixed)
        };
        let takes = |f: &FunType| {
            arg_types.iter().zip(&f.params).all(|(a, p)| match &p.ty {
                // A generic takes anything.
                Some(T::Name(g)) if gens.contains(g) => true,
                // `nil` for an optional one (`data?: table`) is leaving it out.
                Some(pt) if p.name != "..." => {
                    (p.optional && is(a, "nil"))
                        || (!literal_mismatch(a, pt) && self.cast(&widen(a), pt, 0) != Some(false))
                }
                _ => true,
            })
        };
        let score = |f: &FunType| -> f64 {
            let mut score = 0.0;
            for (a, p) in arg_types.iter().zip(&f.params) {
                let lits: Vec<&T> = match &p.ty {
                    Some(T::Union(ps)) => {
                        ps.iter().filter(|q| matches!(q, T::Str(..) | T::Int(_) | T::Bool(_))).collect()
                    }
                    Some(q @ (T::Str(..) | T::Int(_) | T::Bool(_))) => vec![q],
                    _ => Vec::new(),
                };
                if !lits.is_empty() && lits.contains(&a) {
                    score += 1.0 / lits.len() as f64;
                }
            }
            score
        };
        let own_vararg = own && candidates.last().is_some_and(|f| f.params.last().is_some_and(|p| p.name == "..."));
        let last = candidates.len() - 1;
        let counted: Vec<(usize, &FunType)> = candidates.iter().enumerate().filter(|(_, f)| counts(f)).collect();
        let kept: Vec<&FunType> = match counted.as_slice() {
            [] => return None,
            [(_, f)] => vec![*f],
            many => {
                let scores: Vec<Option<f64>> =
                    many.iter().map(|(i, f)| ((*i != last || !own_vararg) && takes(f)).then(|| score(f))).collect();
                match scores.iter().flatten().cloned().reduce(f64::max) {
                    // None takes them: the first the count fits.
                    None => vec![many[0].1],
                    Some(max) => {
                        many.iter().zip(&scores).filter(|(_, s)| **s == Some(max)).map(|((_, f), _)| *f).collect()
                    }
                }
            }
        };
        let kept: Vec<FunType> = kept.into_iter().cloned().collect();
        Some((kept, gens))
    }

    /// The classes `function B:f()` takes its method from, nearest first: the
    /// class of `B` (its declared type, else its name: `---@type A` on `a`
    /// and `function a:f(x)`) and the parents; with the method's name.
    pub(super) fn method_classes(&self, stat: &SyntaxNode) -> Option<(Vec<String>, String)> {
        let fname = stat.children().find(|c| c.kind() == FUNC_NAME)?;
        let parts: Vec<SyntaxToken> =
            fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let [object, method] = parts.as_slice() else { return None };
        let class = match self.ref_at(object.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) => match non_nil(self.decl_type(d)) {
                T::Name(c) => c,
                _ => return None,
            },
            _ => object.text().to_string(),
        };
        self.class_def(&class)?;
        let mut todo = vec![class];
        let mut seen: Vec<String> = Vec::new();
        while let Some(p) = todo.pop() {
            if seen.contains(&p) || seen.len() > 16 {
                continue;
            }
            if let Some(def) = self.class_def(&p) {
                todo.extend(def.parents.iter().cloned());
            }
            seen.push(p);
        }
        Some((seen, method.text().to_string()))
    }

    /// `function B:f()` whose returns its class gives: the same method of a
    /// parent that declares them (`---@return`), or a declared field
    /// of the class or a parent typed as a `fun` with returns.
    pub(crate) fn inherited_return(&self, stat: &SyntaxNode, body: &SyntaxNode) -> bool {
        let Some((classes, method)) = self.method_classes(stat) else { return false };
        classes.iter().any(|p| {
            self.file_functions().get(&format!("{p}.{method}")).filter(|b| *b != body).is_some_and(|other| {
                crate::docbind::function_tags(&self.root, self.text, other)
                    .iter()
                    .any(|t| matches!(t, Tag::Return { .. }))
            }) || self.class_def(p).is_some_and(|d| {
                d.fields
                    .iter()
                    .any(|f| f.name == method && matches!(non_nil(f.ty.clone()), T::Fun(g) if !g.rets.is_empty()))
            })
        })
    }

    /// Parameter `i` of the same method on the class of `function B:f()` or a
    /// parent of it (`function A:f(x)` with `---@param x number`), when typed.
    pub(super) fn inherited_param(&self, stat: &SyntaxNode, body: &SyntaxNode, i: usize) -> Option<T> {
        let (classes, method) = self.method_classes(stat)?;
        let colon = stat
            .children()
            .find(|c| c.kind() == FUNC_NAME)
            .is_some_and(|n| n.children_with_tokens().any(|e| e.kind() == COLON));
        for p in &classes {
            if let Some(other) = self.file_functions().get(&format!("{p}.{method}")).filter(|b| *b != body)
                && let Some(tok) = other
                    .children()
                    .find(|c| c.kind() == PARAM_LIST)
                    .and_then(|l| l.children().filter(|c| c.kind() == PARAM).nth(i))
                    .and_then(|p| p.first_token())
                && tok.kind() == NAME
            {
                // Bounded: classes that inherit each other lead back here.
                let t = self.deeper(|| self.param_type(&tok));
                if !is(&t, "any") && !is(&t, "unknown") {
                    return Some(t);
                }
            }
            // A field of the class typed as a `fun` (`---@field f fun(self: A, x: string)`,
            // `---@type fun(...)` above `A.f = nil`).
            if let Some(T::Fun(f)) = self.member_of_type(&name(p), &Key::Name(method.clone())).map(non_nil) {
                let skip = usize::from(colon && f.params.first().is_some_and(|q| q.name == "self"));
                if let Some(t) = f.params.get(i + skip).and_then(|q| q.ty.clone())
                    && !is(&t, "any")
                {
                    return Some(t);
                }
            }
        }
        None
    }

    /// The statement whose doc comment a function body takes: its own
    /// `function` statement, or the `local f = function` holding it.
    pub(super) fn doc_stat_of(&self, body: &SyntaxNode) -> Option<SyntaxNode> {
        let h = body.parent()?;
        match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == h)
            }),
            _ => None,
        }
    }

    /// An argument's type for binding generics: a list constructor
    /// (`{ 'a', 'b' }`) is a list of its items (LuaLS), where its own type is
    /// only `table`.
    pub(super) fn bound_arg_type(&self, a: &SyntaxNode) -> T {
        if a.kind() == TABLE_EXPR {
            let fields: Vec<SyntaxNode> = a.children().collect();
            if !fields.is_empty()
                && fields
                    .iter()
                    .all(|f| f.kind() == FIELD_POS && f.first_child().is_some_and(|v| v.kind() != VARARG_EXPR))
            {
                let items: Vec<T> = fields.iter().filter_map(|f| f.first_child()).map(|v| self.expr_type(&v)).collect();
                return T::Array(Box::new(union(items)));
            }
        }
        self.expr_type(a)
    }

    /// `...` inside a function whose doc says `---@param ... T` (or
    /// `---@vararg T`): `T`.
    pub(super) fn vararg_type(&self, e: &SyntaxNode) -> T {
        let Some(body) = e.ancestors().find(|a| a.kind() == FUNC_BODY) else { return unknown() };
        self.doc_stat_of(&body)
            .map(|s| stat_tags(self.text, &s))
            .unwrap_or_default()
            .into_iter()
            .find_map(|t| match t {
                Tag::Param { name, ty: Some(ty), .. } if name == "..." => Some(ty),
                Tag::Vararg(ty) => Some(ty),
                _ => None,
            })
            .unwrap_or_else(unknown)
    }

    /// Numeric `for` variables are integers; `pairs` / `ipairs` give the
    /// table's keys and values.
    pub(super) fn for_var_type(&self, tok: &SyntaxToken) -> T {
        let Some(stat) = tok.parent() else { return unknown() };
        if stat.kind() == NUMERIC_FOR_STAT {
            // `---@type integerA` above the loop.
            if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                Tag::Type { tys } => tys.into_iter().next(),
                _ => None,
            }) {
                return t;
            }
            return name("integer");
        }
        if stat.kind() != GENERIC_FOR_STAT {
            return unknown();
        }
        // `---@param k T` above the loop types its variable.
        if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
            Tag::Param { name, ty: Some(ty), .. } if name == tok.text() => Some(ty),
            _ => None,
        }) {
            return t;
        }
        let vars: Vec<SyntaxToken> = stat
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .take_while(|t| t.kind() != IN_KW)
            .filter(|t| t.kind() == NAME)
            .collect();
        let i = vars.iter().position(|t| t == tok).unwrap_or(0);
        let exprs: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let Some(call) = exprs.first().cloned() else { return unknown() };
        // `for k, v in f, t`: the iterator and its state given directly.
        if exprs.len() >= 2 {
            let Some(info) = self.callee_info(&call) else { return unknown() };
            return self.iterate(&info, &self.expr_type(&exprs[1]), i);
        }
        if call.kind() != CALL_EXPR {
            let Some(info) = self.callee_info(&call) else { return unknown() };
            return self.iterate(&info, &unknown(), i);
        }
        let callee = call.first_child().map(|c| self.text[c.text_range()].to_string()).unwrap_or_default();
        // An iterator factory of the file (`---@return fun(...)`).
        if let Some(c) = call.first_child()
            && let Some(info) = self.callee_info(&c)
        {
            let args: Vec<SyntaxNode> =
                call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
            let rets = self.bound_returns(&info, &args, false);
            if let Some(iter) = rets.first().and_then(fun_info) {
                let state = rets.get(1).cloned().unwrap_or_else(unknown);
                let mut iter = iter;
                iter.generics = info.generics.clone();
                return self.iterate(&iter, &state, i);
            }
        }
        // One whose returns are known otherwise (Lua's `utf8.codes`, another
        // file's documented function).
        if !matches!(callee.as_str(), "pairs" | "ipairs") {
            let rets = self.call_returns(&call);
            if let Some(iter) = rets.first().and_then(fun_info) {
                return self.iterate(&iter, &rets.get(1).cloned().unwrap_or_else(unknown), i);
            }
        }
        let Some(arg) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else {
            return unknown();
        };
        let (k, v) = self.key_value_types(&arg);
        match (callee.as_str(), i) {
            ("ipairs", 0) => name("integer"),
            ("ipairs", 1) => v.1,
            ("pairs", 0) => k,
            ("pairs", 1) => v.0,
            _ => unknown(),
        }
    }

    /// The `i`th value an iterator gives over `state`.
    pub(super) fn iterate(&self, iter: &Callee, state: &T, i: usize) -> T {
        let mut map = HashMap::default();
        // Names the iterator's own types leave open bind from the state.
        let mut gens = iter.generics.clone();
        if gens.is_empty() {
            for p in iter.params.iter().flatten() {
                open_names(p, &mut gens, self);
            }
        }
        if let Some(Some(p)) = iter.params.first() {
            bind(p, &self.expand(state), &gens, &mut map);
            // `fun(t: V[])` over a class with a `[integer]` field.
            if let T::Array(e) = p
                && let Some(item) = self.member_of_type(state, &Key::Index(name("integer")))
            {
                bind(e, &item, &gens, &mut map);
            }
        }
        // LuaLS drops nil from every loop variable.
        non_nil(iter.rets.get(i).map_or_else(|| name("nil"), |t| subst(t, &map, &gens, true)))
    }
}
