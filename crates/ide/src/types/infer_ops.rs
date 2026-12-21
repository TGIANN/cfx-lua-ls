//! Operators and indexing, and the FiveM declarations (`---@event`,
//! `---@state`, NUI callbacks) a value takes its type from.

use super::*;

impl<'a> Infer<'a> {
    /// `---@operator` of the operand's class: its result.
    pub(super) fn operator(&self, t: &T, op: &str, other: Option<&T>) -> Option<T> {
        // `Box<string>`: the class's `T` is `string` in its operators.
        let (c, map) = match self.expand(t) {
            // A generic class named bare (`---@type Box`): its `T` stays open (`<T>`).
            T::Name(c) => {
                let gens = self.class_def(&c).map(|d| d.generics.clone()).unwrap_or_default();
                let map: HashMap<String, T> = gens.into_iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
                (c, map)
            }
            T::Generic(c, args) => {
                let gens = self.class_def(&c).map(|d| d.generics.clone()).unwrap_or_default();
                let map: HashMap<String, T> = gens.into_iter().zip(args).collect();
                (c, map)
            }
            _ => return None,
        };
        let gens: Vec<String> = map.keys().cloned().collect();
        let mut todo = vec![c];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 32 {
                continue;
            }
            let Some(def) = self.class_def(&c) else { continue };
            let ops: Vec<&(String, Option<T>, T)> = def.operators.iter().filter(|(o, _, _)| o == op).collect();
            // The overload whose operand fits, else the first.
            let fits = |p: &Option<T>| match (p, other) {
                (Some(p), Some(o)) => {
                    let parts: Vec<&T> = match p {
                        T::Union(v) => v.iter().collect(),
                        p => vec![p],
                    };
                    // `vec3: number` fits a `number` operand (LuaLS `vm.isSubType`).
                    parts.iter().any(|p| {
                        **p == *o || (numeric(p).is_some() && numeric(o).is_some()) || self.cast(o, p, 0) == Some(true)
                    })
                }
                _ => true,
            };
            if let Some((_, _, r)) = ops.iter().find(|(_, p, _)| fits(p)).or(ops.first()) {
                return Some(if gens.is_empty() { r.clone() } else { subst(r, &map, &gens, true) });
            }
            todo.extend(def.parents.iter().cloned());
        }
        None
    }

    pub(super) fn binary_type(&self, e: &SyntaxNode) -> T {
        let mut kids = e.children();
        let (Some(l), Some(r)) = (kids.next(), kids.next()) else { return unknown() };
        let Some(op) =
            e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))
        else {
            return unknown();
        };
        let op_name = match op.kind() {
            PLUS => Some("add"),
            MINUS => Some("sub"),
            STAR => Some("mul"),
            SLASH => Some("div"),
            PERCENT => Some("mod"),
            CARET => Some("pow"),
            SLASH2 => Some("idiv"),
            AMP => Some("band"),
            PIPE => Some("bor"),
            TILDE => Some("bxor"),
            SHL => Some("shl"),
            SHR => Some("shr"),
            DOT2 => Some("concat"),
            _ => None,
        };
        if let Some(name) = op_name {
            let (lt, rt) = (self.expr_type(&l), self.expr_type(&r));
            if let Some(t) = self.operator(&lt, name, Some(&rt)).or_else(|| self.operator(&rt, name, Some(&lt))) {
                return t;
            }
        }
        match op.kind() {
            EQ2 | NEQ | LT | GT | LTEQ | GTEQ => name("boolean"),
            // `a and b`: `b`, or what of `a` is falsy (`nil`, `false`).
            AND_KW => {
                let lt = self.bool_const(&l).map_or_else(|| self.expr_type(&l), T::Bool);
                if lt == T::Bool(true) {
                    return self.expr_type(&r);
                }
                if is(&lt, "nil") {
                    return lt;
                }
                let rt = self.expr_type(&r);
                if has_unknown(&lt) || mentions_any(&lt) {
                    return rt;
                }
                // `t and t[i]` with `t: T[]?`: LuaLS keeps the optional mark (`number?`).
                if let T::Optional(inner) = &lt
                    && !members_of(inner)
                        .iter()
                        .any(|m| is(m, "boolean") || matches!(m, T::Bool(false)) || is(m, "nil"))
                    && !matches!(rt, T::Optional(_) | T::Union(_))
                    && !is(&rt, "nil")
                {
                    return T::Optional(Box::new(rt));
                }
                let falsy: Vec<T> = members_of(&lt)
                    .into_iter()
                    .filter_map(|m| match m {
                        T::Name(n) if n == "nil" => Some(name("nil")),
                        T::Name(n) if n == "boolean" => Some(T::Bool(false)),
                        T::Bool(false) => Some(T::Bool(false)),
                        _ => None,
                    })
                    .collect();
                bool_union(std::iter::once(rt).chain(falsy).collect())
            }
            // `a or b`: what of `a` is truthy, and `b` when `a` may be falsy.
            OR_KW => {
                let lt = self.bool_const(&l).map_or_else(|| self.expr_type(&l), T::Bool);
                // `x or false` is `x` when truthy, else `false` (not `true`): a later
                // `y or d` drops it, as in LuaLS.
                let literal_false = r.kind() == LITERAL_EXPR && r.first_token().is_some_and(|t| t.kind() == FALSE_KW);
                let rt = if literal_false { T::Bool(false) } else { self.expr_type(&r) };
                if lt == T::Bool(false) {
                    return rt;
                }
                // `x or y` with `y` an undefined global: only what `x` is when truthy.
                if self.empty_value(&r) && !has_unknown(&lt) {
                    let ms: Vec<T> =
                        members_of(&lt).into_iter().filter(|m| !is(m, "nil") && !matches!(m, T::Bool(false))).collect();
                    if !ms.is_empty() {
                        return bool_union(ms);
                    }
                }
                if matches!(&lt, T::Name(n) if n == "nil" || n == "boolean" && self.text[l.text_range()].trim() == "false")
                {
                    return rt;
                }
                let ms = members_of(&lt);
                let falsy = |m: &T| is(m, "nil") || matches!(m, T::Bool(false));
                if has_unknown(&lt) || !ms.iter().any(|m| falsy(m) || is(m, "boolean")) {
                    return lt;
                }
                // `list or {}` with `list: T[]?`: the empty table adds no keys or
                // values (LuaLS merges it into the table type).
                let truthy: Vec<T> = ms.iter().filter(|m| !falsy(m)).cloned().collect();
                if r.kind() == TABLE_EXPR
                    && r.children().next().is_none()
                    && !truthy.is_empty()
                    && truthy.iter().all(|m| table_like(&self.expand(m)))
                {
                    return bool_union(truthy);
                }
                // `n or error('')`: a call that gives no value adds nothing.
                if matches!(r.kind(), CALL_EXPR | METHOD_CALL_EXPR) && self.call_returns(&r).is_empty() {
                    return bool_union(ms.into_iter().filter(|m| !falsy(m)).collect());
                }
                bool_union(ms.into_iter().filter(|m| !falsy(m)).chain(std::iter::once(rt)).collect())
            }
            DOT2 => {
                // A string or a number, or a union of them (`"a"|"b"`).
                let ok = |t: &T| {
                    members_of(&self.expand_aliases(t, 0))
                        .iter()
                        .all(|m| is(m, "string") || matches!(m, T::Str(..)) || numeric(m).is_some())
                };
                if ok(&self.expr_type(&l)) && ok(&self.expr_type(&r)) { name("string") } else { unknown() }
            }
            PLUS | MINUS | STAR | PERCENT => {
                match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                    (Some(true), Some(true)) => name("integer"),
                    (Some(_), Some(_)) => name("number"),
                    _ => unknown(),
                }
            }
            // LuaLS: floor division of two numbers is an integer (`7 // 2.0`
            // too, though Lua gives `3.0`).
            SLASH2 => match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("integer"),
                _ => unknown(),
            },
            SLASH | CARET => match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("number"),
                _ => unknown(),
            },
            AMP | PIPE | TILDE | SHL | SHR => match (numeric(&self.expr_type(&l)), numeric(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("integer"),
                _ => unknown(),
            },
            _ => unknown(),
        }
    }

    /// The declared type of the key a state bag's `:set('key', v)` sets.
    pub(super) fn declared_state_set(&self, call: &SyntaxNode) -> Option<&T> {
        if self.decl_states.is_empty()
            || call.kind() != METHOD_CALL_EXPR
            || crate::api::method_name(call)?.text() != "set"
        {
            return None;
        }
        let bag = crate::api::state_family(self.text, &call.first_child()?)?;
        let key = call.children().find(|c| c.kind() == ARG_LIST)?.first_child().filter(|k| k.kind() == LITERAL_EXPR)?;
        self.decl_states.get(&(bag.to_string(), crate::util::unquote(self.text[key.text_range()].trim())?.to_string()))
    }

    /// The `declare event` a call registers a handler for
    /// (`RegisterNetEvent('x', fn)`, `AddEventHandler`, `RegisterServerEvent`).
    pub(crate) fn declared_event(&self, call: &SyntaxNode) -> Option<&FunType> {
        if self.decl_events.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(&self.text[callee.text_range()], "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent")
            || matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_)))
        {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        self.decl_events.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)
    }

    /// The parameter of a `RegisterNUICallback` handler the page types that
    /// `e` names (0 `data`, 1 `cb`): `fivem/nui-callback-field` and
    /// `fivem/nui-callback-reply` report its uses there, naming the request.
    pub(crate) fn nui_handler_param(&self, e: &SyntaxNode) -> Option<usize> {
        if self.decl_nui.is_empty() || e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Param {
            return None;
        }
        let param = crate::util::token_at(&self.root, decl.range.start())?.parent()?;
        let list = param.parent().filter(|l| l.kind() == PARAM_LIST)?;
        let func = list.parent()?.parent().filter(|f| f.kind() == FUNCTION_EXPR)?;
        let args = func.parent().filter(|a| a.kind() == ARG_LIST)?;
        if args.children().position(|c| c == func) != Some(1) {
            return None;
        }
        self.declared_nui_callback(&args.parent()?)?;
        // The rules read a parameter the handler never sets.
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access != Access::Read) {
            return None;
        }
        list.children().filter(|p| p.kind() == PARAM).position(|p| p == param)
    }

    /// A table constructor given to a typed `cb(...)` of a NUI handler, or
    /// inside one (`nui_handler_param`).
    pub(super) fn nui_reply_value(&self, table: &SyntaxNode) -> bool {
        if self.decl_nui.is_empty() {
            return false;
        }
        let mut v = table.clone();
        while let Some(f) = v.parent().filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_POS | FIELD_INDEXED))
            && let Some(t) = f.parent().filter(|t| t.kind() == TABLE_EXPR)
        {
            v = t;
        }
        v.parent()
            .filter(|a| a.kind() == ARG_LIST && a.children().next().as_ref() == Some(&v))
            .and_then(|a| a.parent())
            .filter(|c| c.kind() == CALL_EXPR)
            .and_then(|c| c.first_child())
            .is_some_and(|callee| self.nui_handler_param(&callee) == Some(1))
    }

    /// The signature the resource's NUI page gives a `RegisterNUICallback`
    /// handler, by the callback's name.
    pub(crate) fn declared_nui_callback(&self, call: &SyntaxNode) -> Option<&FunType> {
        if self.decl_nui.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(&self.text[callee.text_range()], "RegisterNUICallback" | "RegisterNuiCallback")
            || matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_)))
        {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        self.decl_nui.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)
    }

    /// A `TriggerServerEvent` / `TriggerClientEvent` of a `declare event`
    /// (`TriggerServerEvent('shop:buy', item, 2)`): the declaration, and the
    /// count of arguments before the values (the name, the target).
    pub(crate) fn declared_send(&self, call: &SyntaxNode) -> Option<(&FunType, usize)> {
        if self.decl_events.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        let skip = match &self.text[callee.text_range()] {
            "TriggerServerEvent" | "TriggerEvent" => 1,
            "TriggerClientEvent" | "TriggerLatentServerEvent" => 2,
            "TriggerLatentClientEvent" => 3,
            _ => return None,
        };
        if matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_))) {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        Some((self.decl_events.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)?, skip))
    }

    /// The parameter type the `i`-th argument of a `declared_send` takes.
    pub(super) fn declared_event_arg(&self, call: &SyntaxNode, i: usize) -> Option<T> {
        let (f, skip) = self.declared_send(call)?;
        let k = i.checked_sub(skip)?;
        let p = f.params.get(k).or_else(|| f.params.last().filter(|p| p.name == "..."))?;
        let t = p.ty.clone()?;
        Some(if p.optional { T::Optional(Box::new(t)) } else { t })
    }

    /// What `object[key]` / `object.key` holds.
    pub(super) fn index_type(&self, object: &SyntaxNode, key: &Key) -> T {
        // `Player(src).state.job` with `declare state player.job: T`.
        if !self.decl_states.is_empty()
            && let Some(bag) = crate::api::state_family(self.text, object)
            && let Some(k) = match key {
                Key::Name(n) => Some(n.as_str()),
                Key::Index(T::Str(s, _)) => Some(s.as_str()),
                _ => None,
            }
            && let Some(t) = self.decl_states.get(&(bag.to_string(), k.to_string()))
        {
            return t.clone();
        }
        self.deeper(|| {
            let ot = self.expr_type(object);
            if let Some(t) = self.member_of_type(&ot, key) {
                return t;
            }
            // A table constructor's field.
            if let Some(ctor) = self.constructor(object) {
                // `t[#t]`, `t[i]`: any of its integer-keyed values.
                if let Key::Index(k) = key
                    && !matches!(k, T::Int(_))
                    && numeric(k).is_some()
                {
                    let mut vals: Vec<T> = ctor
                        .children()
                        .filter(|f| {
                            f.kind() == FIELD_POS
                                || (f.kind() == FIELD_INDEXED
                                    && f.first_child()
                                        .and_then(|k| k.first_token())
                                        .is_some_and(|t| t.kind() == NUMBER))
                        })
                        .filter_map(|f| f.children().last())
                        .map(|v| self.expr_type(&v))
                        .collect();
                    // and those the file writes under a number (`t[#t + 1] = v`).
                    vals.extend(
                        self.table_writes(object)
                            .iter()
                            .filter(|(wk, _)| match wk {
                                Some(Key::Index(w)) => numeric(w).is_some() || has_unknown(w) || mentions_any(w),
                                Some(Key::Name(_)) => false,
                                None => true,
                            })
                            .map(|(_, v)| v.clone()),
                    );
                    if !vals.is_empty() {
                        return union(vals);
                    }
                }
                if let Key::Index(k) = key
                    && !matches!(k, T::Int(_))
                    && numeric(k).is_none()
                    && let Some(t) = self.keyed_values(&ctor, &self.table_writes(object), k)
                {
                    return t;
                }
                let mut pos = 0i64;
                for f in ctor.children() {
                    let value = f.children().last();
                    let hit = match (f.kind(), key) {
                        (FIELD_NAMED, Key::Name(k)) => f
                            .children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .find(|t| t.kind() == NAME)
                            .is_some_and(|t| t.text() == k),
                        (FIELD_POS, Key::Index(T::Int(i))) => {
                            pos += 1;
                            pos == *i
                        }
                        (FIELD_INDEXED, Key::Name(k)) => {
                            f.first_child()
                                .and_then(|k2| crate::util::unquote(&self.text[k2.text_range()]).map(str::to_string))
                                .as_deref()
                                == Some(k)
                        }
                        _ => false,
                    };
                    if hit && let Some(t) = field_doc_type(self.text, &f) {
                        return t;
                    }
                    if hit && let Some(v) = value {
                        return self.expr_type(&v);
                    }
                }
            }
            // `local m = setmetatable(t, { __index = x })`: the fields of `t`,
            // then those of `x` (LuaLS treats any global `setmetatable` so).
            if let Some(call) = self.local_value(object).filter(|c| c.kind() == CALL_EXPR)
                && let Some(callee) =
                    call.first_child().filter(|c| c.kind() == NAME_EXPR && self.builtin(c) == "setmetatable")
                && callee
                    .first_token()
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Global)
            {
                let args: Vec<SyntaxNode> =
                    call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
                if let Some(t) = args.first().map(|a| self.index_type(a, key)).filter(|t| !has_unknown(t)) {
                    return t;
                }
                if let Some(meta) = args.get(1).filter(|m| m.kind() == TABLE_EXPR)
                    && let Some(index) = meta
                        .children()
                        .filter(|f| f.kind() == FIELD_NAMED)
                        .find(|f| {
                            f.children_with_tokens()
                                .filter_map(|x| x.into_token())
                                .find(|t| t.kind() == NAME)
                                .is_some_and(|t| t.text() == "__index")
                        })
                        .and_then(|f| f.children().last())
                {
                    return self.index_type(&index, key);
                }
            }
            unknown()
        })
    }

    /// A global the file never sets and the library does not know: LuaLS
    /// gives it no type at all, so it adds nothing to a union.
    pub(super) fn empty_value(&self, e: &SyntaxNode) -> bool {
        e.kind() == NAME_EXPR
            && e.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
            && has_unknown(&self.global_type(&self.text[e.text_range()]))
            && crate::library::library().get(&self.text[e.text_range()]).is_empty()
    }
}
