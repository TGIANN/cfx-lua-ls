//! Assignments against declared types: locals, fields, class writes,
//! `readonly` and table constructors checked against a class.

use super::*;

impl<'a> FileTypes<'a> {
    /// A name or field read whose type a doc gives and the flow walk follows:
    /// a `---@param` parameter, a `---@type` local, a `---@field` of a class
    /// (`(x)` too). An upvalue written somewhere counts only where the read
    /// keeps its declared type: the code between its writes and this read is
    /// not followed.
    pub(crate) fn doc_typed_value(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match e.kind() {
            PAREN_EXPR => e.first_child().is_some_and(|i| self.doc_typed_value(&i)),
            NAME_EXPR => {
                let Some(target) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else {
                    return false;
                };
                let d = match target {
                    Target::Decl(d) => d,
                    // A global a `---@type` or `---@class` declares, in this file
                    // or another: its type wherever it is read, as in LuaLS.
                    Target::Global => return inf.declared_global(&inf.text[e.text_range()]),
                };
                let decl = &inf.names.decls[d];
                let declared =
                    matches!(decl.kind, DeclKind::Local | DeclKind::Param).then(|| self.declared_local(d)).flatten();
                let Some(want) = declared else { return self.settled_name(d) };
                let inner = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                let Some(inner) = inner.filter(|b| !b.contains_range(decl.range)) else { return true };
                if !inf.written_decls().contains(&d) {
                    return true;
                }
                // An upvalue another function writes: its declared type holds
                // at every read. A narrowing at the read is followed when a
                // write in the read's own function always runs before it (a
                // statement before the read in a block around it): the flow
                // walk ends there, as for a global. A write on a branch or in
                // a closure leaves the rest to code outside, which is not walked.
                let at = e.text_range().start();
                let from = inf.names.refs.partition_point(|r| r.range.start() < inner.start());
                let written_here = inf.names.refs[from..]
                    .iter()
                    .take_while(|r| r.range.start() < at)
                    .filter(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
                    .any(|r| {
                        let Some(n) = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()) else {
                            return false;
                        };
                        let stat = n
                            .parent()
                            .filter(|p| p.kind() == VAR_LIST)
                            .and_then(|l| l.parent())
                            .unwrap_or_else(|| n.parent().unwrap_or(n));
                        matches!(stat.kind(), ASSIGN_STAT | COMPOUND_ASSIGN_STAT)
                            && stat.text_range().end() <= at
                            && stat.parent().is_some_and(|b| {
                                b.kind() == BLOCK
                                    && b.text_range().contains_range(e.text_range())
                                    && b.ancestors()
                                        .find(|a| a.kind() == FUNC_BODY)
                                        .is_some_and(|f| f.text_range() == inner)
                            })
                    });
                written_here || inf.expr_type(e) == want
            }
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return false };
                // `t[k]` of a `table<K, V>`, `V[]` or `{ [K]: V }` a doc gives.
                let Some(field) = crate::lint::field_name(e) else {
                    return table_like(&non_nil(inf.expr_type(&object))) && self.doc_typed_value(&object);
                };
                // `t.a` of a `table<string, V>` or `{ [string]: V }` a doc gives, as `t['a']`.
                let string_map = match non_nil(inf.expr_type(&object)) {
                    T::Generic(n, args) => n == "table" && args.first().is_some_and(|k| is(k, "string")),
                    T::Table(fields) => fields.iter().any(|f| matches!(&f.key, Key::Index(k) if is(k, "string"))),
                    _ => false,
                };
                if string_map && self.doc_typed_value(&object) {
                    return true;
                }
                // `Player(src).state.job` with `declare state player.job: T`.
                if let Some(bag) = crate::api::state_family(inf.text, &object)
                    && inf.decl_states.contains_key(&(bag.to_string(), field.text().to_string()))
                {
                    return true;
                }
                // A global table's field a `---@type` or a cast declares.
                if global_field_path(inf.text, inf.names, e).is_some_and(|p| inf.declared_fields.contains(&p)) {
                    return true;
                }
                // A global's field a system types (`Plugin::global_field`), where
                // the read starts from that type (narrowed or not): the script
                // has no table of its own there and writes neither the global
                // nor the field anywhere in the file (a handler's write may run
                // before any read, so where it stands says nothing).
                if inf.system_field(&object, field.text()).is_some()
                    && has_unknown(&inf.index_type(&object, &Key::Name(field.text().to_string())))
                    && inf
                        .global_changes(&format!("{}.{}", &inf.text[object.text_range()], field.text()), None)
                        .is_empty()
                {
                    return true;
                }
                // A constructor field no code writes again, holding a value of a
                // fixed type (`---@class A` `local a = { n = 1 }`, then `a.n`).
                if self.settled_field(&object, field.text()) {
                    return true;
                }
                // A constructor field with its own `---@type` or a cast.
                if let Some(ctor) = inf.constructor(&object)
                    && ctor.children().filter(|f| f.kind() == FIELD_NAMED).any(|f| {
                        f.children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .find(|t| t.kind() == NAME)
                            .is_some_and(|t| t.text() == field.text())
                            && (field_doc_type(inf.text, &f).is_some()
                                || f.children().last().is_some_and(|v| cast_after(&v).is_some()))
                    })
                {
                    return true;
                }
                // `---@type Al` with `---@alias Al State`: the class's;
                // `Partial<State>`, `A & B`: the shape they stand for.
                let ot = inf.expand_aliases(&non_nil(inf.expr_type(&object)), 0);
                let ot = match &ot {
                    T::Generic(n, _) if inf.is_type_op(n) => inf.expand(&ot),
                    _ => ot,
                };
                match ot {
                    // A field of the class or of a parent (`Item: Base`).
                    T::Name(c) | T::Generic(c, _) => {
                        let mut stack = vec![c];
                        let mut seen = crate::fx::HashSet::default();
                        while let Some(c) = stack.pop() {
                            if !seen.insert(c.clone()) || seen.len() > 16 {
                                continue;
                            }
                            let Some(def) = inf.class_def(&c) else { continue };
                            if def.fields.iter().any(|f| f.name == field.text()) {
                                return true;
                            }
                            stack.extend(def.parents.iter().cloned());
                        }
                        false
                    }
                    // A field of a shape a doc gives the object (`state.job.grade`),
                    // or of what a call returns.
                    T::Table(fields) => {
                        fields.iter().any(|f| f.key == Key::Name(field.text().to_string()))
                            && (self.doc_typed_value(&object) || self.value_field(&object, field.text()))
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// `o.f` where `o` is a local no code assigns again, `f` a field of its
    /// constructor that no `o.f = v`, `function o.f()` or `o[k] = v` writes
    /// again, holding a literal, a call, a function or a doc-typed value: the
    /// field's type stands as a doc's would (LuaLS reads it so).
    pub(super) fn settled_field(&self, object: &SyntaxNode, field: &str) -> bool {
        let inf = &self.inf;
        if object.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = object.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
        else {
            return false;
        };
        if inf.names.decls[d].kind != DeclKind::Local || inf.written_decls().contains(&d) {
            return false;
        }
        let Some(table) = inf.local_value(object).filter(|t| t.kind() == TABLE_EXPR) else { return false };
        let Some(v) = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .find(|f| {
                f.children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .is_some_and(|t| t.text() == field)
            })
            .and_then(|f| f.children().last())
        else {
            return false;
        };
        // `o.f = v`, `o[k] = v`, `function o.f()`, `function o:f()`.
        let writes = inf.name_field_writes();
        let written = [field, ""]
            .iter()
            .filter_map(|f| writes.get(*f))
            .flatten()
            .any(|(r, _)| inf.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d)));
        if written {
            return false;
        }
        match v.kind() {
            LITERAL_EXPR => v.first_token().is_some_and(|t| t.kind() != NIL_KW),
            CALL_EXPR | METHOD_CALL_EXPR | FUNCTION_EXPR => true,
            // `local function f`, never assigned again.
            NAME_EXPR => {
                let local_function = v.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| matches!(r.target, Target::Decl(f) if inf.names.decls[f].kind == DeclKind::LocalFunction && !inf.written_decls().contains(&f)));
                local_function || self.doc_typed_value(&v)
            }
            INDEX_EXPR => self.doc_typed_value(&v),
            _ => false,
        }
    }

    /// `f().x`, or `o.x` where `o` is a local no code assigns again set to a
    /// call or to a doc-typed value (`local p = config.bar`) and no `o.x = v`,
    /// `o[k] = v` or `function o.x()` writes `x`: the field of what the callee
    /// returns or of that value, weighed as the call or the value itself is.
    pub(super) fn value_field(&self, object: &SyntaxNode, field: &str) -> bool {
        let inf = &self.inf;
        let call = |n: &SyntaxNode| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR);
        if call(object) {
            return true;
        }
        if object.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = object.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
        else {
            return false;
        };
        if inf.names.decls[d].kind != DeclKind::Local
            || inf.written_decls().contains(&d)
            || !inf.local_value(object).is_some_and(|v| call(&v) || self.doc_typed_value(&v))
        {
            return false;
        }
        let writes = inf.name_field_writes();
        ![field, ""]
            .iter()
            .filter_map(|f| writes.get(*f))
            .flatten()
            .any(|(r, _)| inf.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d)))
    }

    /// `value_mismatch_in` for a `doc_typed_value`: only when none of its
    /// members other than nil fits (`string|number` given for `string` is
    /// left alone, as a narrowing the flow walk misses would leave it), unless
    /// nil is checked (`cfx.strict`, `type.weakNilCheck` off), which takes
    /// every mismatch.
    pub(crate) fn doc_value_mismatch(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let found = self.value_mismatch_in(e, want, drop_nil)?;
        if self.inf.strict_nil.get() {
            return Some(found);
        }
        self.surely_misfits(e, want).then_some(found)
    }

    /// No member of what `e` holds, nil left out, can be a `want`.
    pub(super) fn surely_misfits(&self, e: &SyntaxNode, want: &T) -> bool {
        let inf = &self.inf;
        let mut got = inf.expr_type(e);
        if e.kind() == INDEX_EXPR {
            got = truthy(got);
        }
        // A class given for another class may still have its fields (Lua
        // tables are not nominal): left to `cfx.strict`.
        let class = |m: &T| matches!(m, T::Name(c) | T::Generic(c, _) if !BASIC.contains(&c.as_str()) && c != "table" && inf.class_def(c).is_some());
        let wants_class = members_of(&inf.expand(want)).iter().any(class);
        let parts: Vec<T> = members_of(&got).into_iter().filter(|m| !is(m, "nil")).collect();
        let parts = inf.open_aliases(parts);
        !parts.is_empty() && parts.iter().all(|m| !(wants_class && class(m)) && inf.cast(m, want, 0) == Some(false))
    }

    /// How a constructor's entry is weighed against the type its slot takes:
    /// one answer for the mismatch check and for the list of entries left
    /// unchecked, so an entry is in exactly one of them.
    pub(super) fn weighed(&self, value: &SyntaxNode) -> Weighed {
        let inf = &self.inf;
        if matches!(value.kind(), LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR)
            || inf.fixed_doc_local(value)
        {
            Weighed::Plain
        } else if self.doc_typed_value(value) {
            Weighed::Doc
        } else if self.weigh_inferred && self.settled(value) && self.inferred_sound(value) {
            Weighed::Inferred
        } else {
            Weighed::Not
        }
    }

    /// Whether what the engine infers for `e` is all it can hold at run
    /// time: built of literals, calls, operators, tables, doc-typed values
    /// and locals holding a string, number or boolean that only the function
    /// reading them writes. A comparison is a boolean whatever its sides; a
    /// global, a field no doc types, a local another function writes or a
    /// table local (any function may set its fields) may hold what this file
    /// does not show.
    pub(super) fn inferred_sound(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match e.kind() {
            LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR | TABLE_EXPR => true,
            PAREN_EXPR => e.first_child().is_some_and(|i| self.inferred_sound(&i)),
            BINARY_EXPR => {
                matches!(bin_op(e), Some(EQ2 | NEQ | LT | LTEQ | GT | GTEQ))
                    || e.children().all(|c| self.inferred_sound(&c))
            }
            NAME_EXPR => {
                if inf.fixed_doc_local(e) || self.doc_typed_value(e) {
                    return true;
                }
                let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                else {
                    return false;
                };
                let decl = &inf.names.decls[d];
                if decl.kind != DeclKind::Local {
                    return false;
                }
                let scalar = |m: &T| {
                    matches!(m, T::Str(..) | T::Int(_) | T::Bool(_))
                        || ["string", "number", "integer", "boolean"].iter().any(|n| is(m, n))
                };
                if !members_of(&non_nil(inf.expr_type(e))).iter().all(scalar) {
                    return false;
                }
                let func = |at: TextRange| {
                    inf.root.covering_element(at).ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range())
                };
                let here = func(e.text_range());
                func(decl.range) == here
                    && inf.names.refs.iter().all(|r| {
                        r.target != Target::Decl(d)
                            || !matches!(r.access, Access::Write | Access::ReadWrite)
                            || func(r.range) == here
                    })
            }
            _ => self.doc_typed_value(e),
        }
    }

    /// `e` only inferred, against `want`: reported when no member of its
    /// type fits, in strict mode too.
    pub(super) fn inferred_value_mismatch(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let found = self.value_mismatch_in(e, want, drop_nil)?;
        self.surely_misfits(e, want).then_some(found)
    }

    /// `drop_nil`: the slot takes nil whatever its type (`{ a, nil }`, `t[1] = v`).
    pub(super) fn value_mismatch_in(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let inf = &self.inf;
        if inf.exhausted.get() {
            return None;
        }
        if let Some(found) = self.shape_mismatch(e, want) {
            return Some(found);
        }
        let mut got = inf.expr_type(e);
        // `x = 3` under `---@type 1|2`: the literal, not `integer`.
        if let Some(lit) = literal_type(e).filter(|_| inf.wants_literal(want, 0)) {
            got = lit;
        }
        if inf.exhausted.get() {
            return None;
        }
        // A field read is not narrowed: its falsy members are left out (LuaLS).
        let mut shown = None;
        if matches!(e.kind(), INDEX_EXPR) {
            shown = Some(truthy_shown(got.clone()));
            got = truthy(got);
        }
        if drop_nil {
            if is(&got, "nil") {
                return None;
            }
            got = non_nil(got);
        }
        // `1.5` where only `integer` fits (LuaLS: a float is not an integer).
        if fractional_literal(e) && float_misfits(want) && !inf.number_to_integer.get() {
            return Some(("number".to_string(), crate::luacats::view(want)));
        }
        if inf.can_cast(&got, want) != Some(false) {
            return None;
        }
        Some((crate::luacats::view(shown.as_ref().unwrap_or(&got)), crate::luacats::view(want)))
    }

    /// The writes of an assignment that surely do not fit: (target, code,
    /// message). A local keeps the type it was declared with (`cast-local-type`);
    /// a field of a `---@class` (of any file, parents included) takes its
    /// `---@field` type (`assign-type-mismatch`).
    pub(crate) fn assign_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let vars: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == VAR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        let values: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        let stat_types: Vec<T> = stat_tags(inf.text, stat)
            .into_iter()
            .find_map(|t| match t {
                Tag::Type { tys } => Some(tys),
                _ => None,
            })
            .unwrap_or_default();
        for (i, var) in vars.iter().enumerate() {
            // `---@type string` above `x = f()`: the comment says what is written.
            if let Some(got) = stat_types.get(i).filter(|t| !has_unknown(t) && !mentions_any(t))
                && var.kind() == NAME_EXPR
                && let Some(Target::Decl(d)) =
                    var.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                && let Some(want) = self.declared_local(d)
            {
                // A declared `number` may be fractional: it does not fit `integer`.
                let float = is(got, "number") && float_misfits(&want) && !inf.number_to_integer.get();
                if (float || inf.can_cast(got, &want) == Some(false)) && !inf.exhausted.get() {
                    let (got, want) = (crate::luacats::view(got), crate::luacats::view(&want));
                    out.push((
                        var.text_range(),
                        "cast-local-type",
                        format!("This variable is defined as type `{want}`. Cannot convert its type to `{got}`."),
                    ));
                }
                continue;
            }
            // A call last spreads; only plain one-to-one values are checked, and
            // not names or `a or b` (the flow inference may miss a narrowing);
            // `n and tostring(n)` is (`string?` when `n` may be nil).
            let Some(value) = values.get(i).filter(|v| {
                !(i + 1 == values.len()
                    && vars.len() > values.len()
                    && matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR))
            }) else {
                continue;
            };
            let and = var.kind() == NAME_EXPR
                && value.kind() == BINARY_EXPR
                && value.children_with_tokens().filter_map(|x| x.into_token()).any(|t| t.kind() == AND_KW);
            let plain = matches!(
                value.kind(),
                LITERAL_EXPR | TABLE_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR
            ) || and
                || inf.fixed_doc_local(value)
                || (inf.table_shape.get() && value.kind() == NAME_EXPR);
            // A parameter, local or field a doc types: see `doc_value_mismatch`.
            let doc_only = !plain && self.doc_typed_value(value);
            if !plain && !doc_only {
                continue;
            }
            let mismatch = |value: &SyntaxNode, want: &T, drop_nil: bool| {
                if doc_only {
                    self.doc_value_mismatch(value, want, drop_nil)
                } else {
                    self.value_mismatch_in(value, want, drop_nil)
                }
            };
            if inf.exhausted.get() {
                return out;
            }
            let nil_value = value.kind() == LITERAL_EXPR && value.first_token().is_some_and(|t| t.kind() == NIL_KW);
            if nil_value && (var.kind() == INDEX_EXPR || !stat_types.is_empty()) {
                continue;
            }
            match var.kind() {
                NAME_EXPR => {
                    let target = var.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target);
                    // `G = v` with `declare global G: T`.
                    if target == Some(Target::Global)
                        && let Some(want) = inf.decl_globals.get(&inf.text[var.text_range()])
                    {
                        if let Some((got, want)) = mismatch(value, want, false) {
                            out.push((
                                var.text_range(),
                                "assign-type-mismatch",
                                format!("Cannot assign `{got}` to `{want}`."),
                            ));
                        }
                        continue;
                    }
                    let Some(Target::Decl(d)) = target else { continue };
                    // Only a local whose type a doc comment declares: one typed by its
                    // first value is reused freely (`local found = false`, then
                    // `found = item`), and one declared empty takes every value.
                    let decl = &inf.names.decls[d];
                    if decl.kind == DeclKind::Local {
                        let tagged = inf.decl_stat(d).is_some_and(|st| {
                            stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
                        });
                        if !tagged && !inf.first_value.get() {
                            continue;
                        }
                        if !tagged {
                            // LuaLS: the type of its first value, widened (`0` is `integer`).
                            let Some(init) = first_value_of(inf, d) else { continue };
                            let want = widen_deep(&inf.expr_type(&init));
                            if has_unknown(&want)
                                || mentions_any(&want)
                                || is(&want, "nil")
                                || (nil_value && init.kind() == TABLE_EXPR)
                            {
                                continue;
                            }
                            if let Some((got, want)) = mismatch(value, &want, false) {
                                out.push((
                                    var.text_range(),
                                    "cast-local-type",
                                    format!(
                                        "This variable is defined as type `{want}`. Cannot convert its type to `{got}`."
                                    ),
                                ));
                            }
                            continue;
                        }
                    } else if decl.kind != DeclKind::Param {
                        continue;
                    } else if !inf.strict_profile.get()
                        && inf
                            .root
                            .covering_element(decl.range)
                            .into_token()
                            .filter(|tok| tok.kind() == NAME)
                            .is_some_and(|tok| inf.own_param_type(&tok).is_none())
                    {
                        // LuaLS: a parameter typed only by the `fun(...)` its
                        // function is passed as takes any value (`args =
                        // table.concat(args)`, a common Lua idiom, so with
                        // `cfx.strict` too); the strict profile holds it to that type (TS).
                        continue;
                    }
                    let want = inf.decl_type(d);
                    if is(&want, "nil") || has_unknown(&want) {
                        continue;
                    }
                    if let Some((got, want)) = mismatch(value, &want, false) {
                        out.push((
                            var.text_range(),
                            "cast-local-type",
                            format!("This variable is defined as type `{want}`. Cannot convert its type to `{got}`."),
                        ));
                    }
                }
                INDEX_EXPR => {
                    let (Some(object), Some(field)) = (var.first_child(), crate::lint::field_name(var)) else {
                        continue;
                    };
                    // `Player(src).state.job = v` with `declare state player.job: T`.
                    if let Some(bag) = crate::api::state_family(inf.text, &object)
                        && let Some(want) = inf.decl_states.get(&(bag.to_string(), field.text().to_string()))
                    {
                        if let Some((got, want)) = mismatch(value, want, false) {
                            out.push((
                                var.text_range(),
                                "assign-type-mismatch",
                                format!("Cannot assign `{got}` to `{want}`."),
                            ));
                        }
                        continue;
                    }
                    let class_want = match non_nil(inf.expr_type(&object)) {
                        T::Name(class) => self
                            .class_field_type(&class, field.text())
                            .or_else(|| self.typed_field(&class, field.text()))
                            .or_else(|| self.written_field(&class, field.text(), &object)),
                        _ => None,
                    };
                    let Some(want) = class_want.or_else(|| self.declared_field_type(var, stat)) else { continue };
                    if has_unknown(&want) || mentions_any(&want) {
                        continue;
                    }
                    // `t[k] = v`: the slot takes nil.
                    let bracket = var.children_with_tokens().any(|e| e.kind() == L_BRACK);
                    if let Some((got, want)) = mismatch(value, &want, bracket) {
                        out.push((
                            var.text_range(),
                            "assign-type-mismatch",
                            format!("Cannot assign `{got}` to `{want}`."),
                        ));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The values of `---@type T` `local x = v` that surely do not fit:
    /// (the name, its type, the declared one). The values checked are those
    /// of `assign_mismatches`.
    /// Writes to a `readonly` field: (target, field). The function that
    /// makes the table may fill it: a write through a local of the same
    /// function set to a `setmetatable` call, or to a table constructor that
    /// does not set that field (a cast of either too), is not one; `as const`
    /// makes none.
    pub(crate) fn readonly_writes(&self, stat: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let Some(vars) = stat.children().find(|c| c.kind() == VAR_LIST) else { return Vec::new() };
        let scope = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY);
        let mut out = Vec::new();
        for var in vars.children().filter(|v| v.kind() == INDEX_EXPR) {
            let (Some(obj), Some(field)) = (var.first_child(), crate::lint::field_name(&var)) else { continue };
            let key = Key::Name(field.text().to_string());
            if !inf.readonly_member(&inf.expr_type(&obj), &key) {
                continue;
            }
            let making = if obj.kind() == NAME_EXPR
                && let Some(Target::Decl(d)) =
                    obj.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                && let Some(decl) = inf.decl_stat(d)
                && scope(&decl) == scope(stat)
                && let Some(raw) = decl.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child())
                && !is_const_cast(&raw)
                && let value = unwrap_value(raw)
                && ((value.kind() == TABLE_EXPR && !sets_field(&value, field.text()))
                    || (value.kind() == CALL_EXPR
                        && value.first_child().is_some_and(|c| inf.text[c.text_range()].trim() == "setmetatable")))
            {
                true
            } else {
                false
            };
            if !making {
                out.push((var.text_range(), field.text().to_string()));
            }
        }
        out
    }

    pub(crate) fn local_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let tags = stat_tags(inf.text, stat);
        // `---@class B` above `local b = a`: `b` is a `B`.
        let (class, tys) = match crate::luacats::own(&tags) {
            Some(crate::luacats::Own::Class(c)) => (
                tags.iter()
                    .any(|t| matches!(t, Tag::Class { name, generics, .. } if name == c && generics.is_empty()))
                    .then(|| c.to_string()),
                None,
            ),
            Some(crate::luacats::Own::Type(tys)) => (None, Some(tys.to_vec())),
            None => (None, None),
        };
        let Some(tys) = tys else {
            let Some(class) = class else { return out };
            let (Some(target), Some(value)) = (
                stat.children().find(|c| c.kind() == LOCAL_NAME),
                stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()),
            ) else {
                return out;
            };
            // `setmetatable({}, { __index = a })`: what `a` is.
            let value = match setmetatable_index(inf, &value) {
                Some(index) => index,
                None => value,
            };
            if !inf.fixed_doc_local(&value) {
                return out;
            }
            let (want, got) = (name(&class), inf.expr_type(&value));
            // Only classes unrelated either way (`---@class Child: Parent` on a parent's value is left alone).
            if !inf.exhausted.get()
                && inf.cast(&got, &want, 0) == Some(false)
                && inf.cast(&want, &got, 0) == Some(false)
            {
                out.push((target.text_range(), crate::luacats::view(&got), crate::luacats::view(&want)));
            }
            return out;
        };
        let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
        let values: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        for ((name, value), want) in names.iter().zip(&values).zip(&tys) {
            let plain =
                matches!(value.kind(), LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR)
                    || inf.fixed_doc_local(value);
            if !plain && !self.doc_typed_value(value) {
                continue;
            }
            if is(want, "nil") || has_unknown(want) || mentions_any(want) {
                continue;
            }
            let found =
                if plain { self.value_mismatch(value, want) } else { self.doc_value_mismatch(value, want, false) };
            if let Some((got, want)) = found {
                out.push((name.text_range(), got, want));
            }
        }
        out
    }

    /// The type a doc comment declares for a local (`---@type`, `---@class`)
    /// or a parameter (`---@param`); None for a local typed by its value.
    /// A local or loop variable no code assigns again, whose value has a known
    /// type that no later write can widen (not a table, which may get fields,
    /// nor a function): its value's type stands as a doc's would
    /// (`for _, id in ipairs(ids)` with `ids: string[]`, `local n = count()`).
    pub(super) fn settled_name(&self, d: usize) -> bool {
        let inf = &self.inf;
        if !matches!(inf.names.decls[d].kind, DeclKind::Local | DeclKind::ForVar) || inf.written_decls().contains(&d) {
            return false;
        }
        let t = non_nil(inf.decl_type(d));
        let members = inf.open_aliases(members_of(&t));
        !members.is_empty()
            && !has_unknown(&t)
            && !mentions_any(&t)
            && members.iter().all(|m| !table_like(m) && !matches!(m, T::Fun(_) | T::Tuple(_)) && !matches!(m, T::Name(n) if matches!(n.as_str(), "nil" | "table" | "function" | "userdata" | "thread")))
    }

    /// A local whose statement carries `---@type` or `---@class`.
    pub(crate) fn local_doc_typed(&self, d: usize) -> bool {
        let inf = &self.inf;
        inf.decl_stat(d).is_some_and(|st| {
            stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
        })
    }

    pub(super) fn declared_local(&self, d: usize) -> Option<T> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        let tagged = match decl.kind {
            DeclKind::Local => inf.decl_stat(d).is_some_and(|st| {
                stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
            }),
            DeclKind::Param => true,
            _ => false,
        };
        let want = inf.decl_type(d);
        (tagged && !is(&want, "nil") && !has_unknown(&want) && !mentions_any(&want)).then_some(want)
    }

    /// The type of a field the class's own variable is given in this file
    /// (`---@class A local m = { x = 1 }`, `m.x = 1`): the union of the
    /// values, when each is a literal, constructor or function. A write on
    /// the variable itself is checked against its constructor alone.
    pub(super) fn written_field(&self, class: &str, field: &str, object: &SyntaxNode) -> Option<T> {
        let globals = self.globals.get_or_init(|| self.global_classes_inner());
        let own = |o: &SyntaxNode| {
            o.kind() == NAME_EXPR
                && o.first_token().is_some_and(|t| self.token_class(&t, globals).as_deref() == Some(class))
        };
        let constructor_only = own(object);
        let key = (class.to_string(), field.to_string(), constructor_only);
        if let Some(known) = self.written.borrow().get(&key) {
            return known.clone();
        }
        let inf = &self.inf;
        let mut found: Vec<T> = Vec::new();
        let t = 'found: {
            for (ctor, v) in self.class_writes().get(class).and_then(|m| m.get(field)).into_iter().flatten() {
                if constructor_only && !ctor {
                    continue;
                }
                match v.as_ref().map(|v| (v.kind(), v)) {
                    Some((LITERAL_EXPR, v)) if v.first_token().is_some_and(|t| t.kind() == NIL_KW) => {}
                    Some((LITERAL_EXPR | TABLE_EXPR | FUNCTION_EXPR, v)) => found.push(inf.expr_type(v)),
                    _ => break 'found None,
                }
            }
            if found.is_empty() || found.iter().any(|t| has_unknown(t) || mentions_any(t)) {
                break 'found None;
            }
            Some(union(found.iter().map(widen).collect()))
        };
        self.written.borrow_mut().insert(key, t.clone());
        t
    }

    /// What the file writes on each class's fields, in order: entries of the
    /// constructor under `---@class C` (true) and `v.f = x` on a value `v` of
    /// the class (false; None when the statement has no value for it).
    pub(super) fn class_writes(&self) -> &ClassWrites {
        self.class_writes.get_or_init(|| {
            let inf = &self.inf;
            let globals = self.globals.get_or_init(|| self.global_classes_inner());
            let mut out: ClassWrites = HashMap::default();
            for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                let values: Vec<SyntaxNode> =
                    st.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                if let Some(class) = class_tag(inf.text, &st)
                    && let Some(table) = values.first().filter(|v| v.kind() == TABLE_EXPR)
                {
                    for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                        if let Some(name) =
                            f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)
                            && let Some(v) = f.first_child()
                        {
                            out.entry(class.clone())
                                .or_default()
                                .entry(name.text().to_string())
                                .or_default()
                                .push((true, Some(v)));
                        }
                    }
                }
                if st.kind() != ASSIGN_STAT {
                    continue;
                }
                let vars: Vec<SyntaxNode> =
                    st.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                for (i, var) in vars.iter().enumerate() {
                    if var.kind() == INDEX_EXPR
                        && let Some(field) = crate::lint::field_name(var)
                        && let Some(o) = var.first_child().filter(|o| o.kind() == NAME_EXPR)
                        && let Some(class) = o.first_token().and_then(|t| self.token_class(&t, globals))
                    {
                        out.entry(class)
                            .or_default()
                            .entry(field.text().to_string())
                            .or_default()
                            .push((false, values.get(i).cloned()));
                    }
                }
            }
            out
        })
    }

    /// The type a `---@type` comment gives a field of a class of this file where
    /// it is written (`---@type integer` above `m.x = 1`, `m` a value of `class`).
    pub(super) fn typed_field(&self, class: &str, field: &str) -> Option<T> {
        let inf = &self.inf;
        if !inf.classes.contains_key(class) {
            return None;
        }
        self.typed_fields()
            .get(field)?
            .iter()
            .find_map(|(object, ty)| (non_nil(inf.expr_type(object)) == T::Name(class.to_string())).then(|| ty.clone()))
    }

    /// The type a `---@type` or a cast declares for a field of a table that
    /// is no class, written elsewhere (`L.list = {} as Item[]`, `---@type T`
    /// above `G.list = {}`): of the same local or global in this file (not
    /// the statement `stat` itself), else for a global what another file of
    /// the resource declares (`Infer::declared_fields`).
    pub(super) fn declared_field_type(&self, var: &SyntaxNode, stat: &SyntaxNode) -> Option<T> {
        let inf = &self.inf;
        let object = var.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(var)?;
        let target = inf.ref_at(object.first_token()?.text_range())?.target;
        let same = |o: &SyntaxNode| {
            o.kind() == NAME_EXPR
                && o.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) == Some(target)
                && (target != Target::Global || inf.text[o.text_range()] == inf.text[object.text_range()])
                && o.ancestors().find(|a| a.kind() == ASSIGN_STAT).as_ref() != Some(stat)
        };
        // A write with its own `---@type` or cast declares the field itself.
        if self.typed_fields().get(field.text()).is_some_and(|ws| {
            ws.iter().any(|(o, _)| o.ancestors().find(|a| a.kind() == ASSIGN_STAT).as_ref() == Some(stat))
        }) {
            return None;
        }
        if let Some(t) = self
            .typed_fields()
            .get(field.text())
            .and_then(|ws| ws.iter().find(|(o, _)| same(o)))
            .map(|(_, t)| t.clone())
        {
            return Some(t);
        }
        let path = global_field_path(inf.text, inf.names, var)?;
        inf.declared_fields.contains(&path).then(|| inf.ext_globals.get(&path).cloned()).flatten()
    }

    /// The fields a `---@type` or a cast types where they are written
    /// (`---@type integer` above `m.x = 1`, `m.x = v as T`), by field name:
    /// the object written on and the type.
    pub(super) fn typed_fields(&self) -> &HashMap<String, Vec<(SyntaxNode, T)>> {
        let inf = &self.inf;
        inf.typed_fields.get_or_init(|| {
            let mut out: HashMap<String, Vec<(SyntaxNode, T)>> = HashMap::default();
            for stat in inf.root.descendants().filter(|n| n.kind() == ASSIGN_STAT) {
                // Only statements that start with a comment carry a `---@type`.
                if stat.first_token().is_none_or(|t| t.kind() != COMMENT) {
                    continue;
                }
                let Some(var) = stat.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()) else {
                    continue;
                };
                let (Some(f), Some(object)) =
                    (crate::lint::field_name(&var).filter(|_| var.kind() == INDEX_EXPR), var.first_child())
                else {
                    continue;
                };
                let tagged = stat_tags(inf.text, &stat).into_iter().find_map(|t| match t {
                    Tag::Type { tys } => tys.into_iter().next(),
                    _ => None,
                });
                if let Some(ty) = tagged {
                    out.entry(f.text().to_string()).or_default().push((object, ty));
                }
            }
            out
        })
    }

    /// The entries of a table constructor whose value surely does not fit the
    /// type the constructor is declared with (`---@type T[]`, a `---@field`,
    /// `{ x: T, [1]: U }`): (where, its type, the declared one). `{ v }` is
    /// `[1] = v`; the values checked are those of `assign_mismatches`.
    pub(crate) fn field_mismatches(&self, table: &SyntaxNode) -> Vec<(TextRange, String, String)> {
        if self.inf.nui_reply_value(table) {
            return Vec::new();
        }
        match self.inf.expected_type(table) {
            Some(outer) => self.field_mismatches_against(table, &outer),
            None => Vec::new(),
        }
    }

    /// The table constructor a sent value is: the value itself, or a local
    /// set to one that nothing else reads, writes or fills and no doc types
    /// (`local data = { ... }` then `send(data)`; a `---@type` local is
    /// checked by its type).
    pub(crate) fn sent_constructor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let inf = &self.inf;
        if e.kind() == TABLE_EXPR {
            return Some(e.clone());
        }
        let tok = e.first_token().filter(|_| e.kind() == NAME_EXPR)?;
        let Target::Decl(d) = inf.ref_at(tok.text_range())?.target else { return None };
        if inf.decl_stat(d).is_some_and(|st| {
            stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
        }) {
            return None;
        }
        // `---@cast data T` types it too.
        let cast = |t: &SyntaxToken| {
            t.kind() == COMMENT
                && t.text()
                    .trim_start_matches('-')
                    .trim_start()
                    .strip_prefix("@cast")
                    .and_then(|r| r.split_whitespace().next())
                    == Some(tok.text())
        };
        if inf.text.contains("@cast")
            && inf.root.descendants_with_tokens().filter_map(|x| x.into_token()).any(|t| cast(&t))
        {
            return None;
        }
        let mut refs = inf.names.refs.iter().filter(|r| r.target == Target::Decl(d));
        let only = refs.next().filter(|r| r.range == tok.text_range() && r.access == crate::names::Access::Read)?;
        (refs.next().is_none() && only.range == tok.text_range()).then(|| inf.constructor(e))?
    }

    /// `field_mismatches` against a type the constructor is sent as (an
    /// event handler's `---@param`, the data a NUI page reads).
    pub(crate) fn field_mismatches_against(&self, table: &SyntaxNode, outer: &T) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let outer = outer.clone();
        if has_unknown(&outer) || mentions_any(&outer) {
            return out;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let tokens: Vec<SyntaxToken> = field.children_with_tokens().filter_map(|x| x.into_token()).collect();
            let (key, value, at) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    let at = v.text_range();
                    (Key::Index(T::Int(pos)), v, at)
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (tokens.iter().find(|t| t.kind() == NAME), field.first_child()) else {
                        continue;
                    };
                    (Key::Name(k.text().to_string()), v, k.text_range())
                }
                FIELD_INDEXED => {
                    let nodes: Vec<SyntaxNode> = field.children().collect();
                    let (Some(k), Some(v)) = (nodes.first(), nodes.get(1)) else { continue };
                    let (Some(open), Some(close)) =
                        (tokens.iter().find(|t| t.kind() == L_BRACK), tokens.iter().find(|t| t.kind() == R_BRACK))
                    else {
                        continue;
                    };
                    let lit = k.first_token().filter(|_| k.kind() == LITERAL_EXPR);
                    let key = match lit.as_ref().map(|t| (t.kind(), t.text())) {
                        Some((NUMBER, n)) => match n.parse::<i64>() {
                            Ok(i) => Key::Index(T::Int(i)),
                            Err(_) => continue,
                        },
                        Some((STRING, s)) => match crate::util::unquote(s) {
                            Some(s) if crate::names::is_name(s) => Key::Name(s.to_string()),
                            _ => continue,
                        },
                        Some(_) => continue,
                        None => Key::Index(inf.expr_type(k)),
                    };
                    (key, v.clone(), TextRange::new(open.text_range().start(), close.text_range().end()))
                }
                _ => continue,
            };
            // As an assignment weighs it: a parameter, local or field a doc
            // types only when no member of its type fits.
            let how = self.weighed(&value);
            if how == Weighed::Not {
                continue;
            }
            let Some(want) = inf.member_of_type(&outer, &key) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) {
                continue;
            }
            let drop_nil = field.kind() == FIELD_POS;
            let found = match how {
                Weighed::Plain => self.value_mismatch_in(&value, &want, drop_nil),
                Weighed::Doc => self.doc_value_mismatch(&value, &want, drop_nil),
                Weighed::Inferred | Weighed::Not => self.inferred_value_mismatch(&value, &want, drop_nil),
            };
            if let Some((got, want)) = found {
                out.push((at, got, want));
            }
        }
        out
    }

    /// The table constructors inside a constructor sent as `outer` (`{ a =
    /// { ... } }`, the entries of `{ { ... } }`), each with the type its
    /// field takes there and its key as shown (`a`, `[2]`).
    pub(crate) fn nested_against(&self, table: &SyntaxNode, outer: &T) -> Vec<(SyntaxNode, T, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let (key, value, shown) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    (Key::Index(T::Int(pos)), v, format!("[{pos}]"))
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (
                        field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME),
                        field.first_child(),
                    ) else {
                        continue;
                    };
                    (Key::Name(k.text().to_string()), v, k.text().to_string())
                }
                _ => continue,
            };
            // `{} --[[@as T]]`: typed by its writer, not by the field.
            if inf.cast_after(&value).is_some() {
                continue;
            }
            if value.kind() != TABLE_EXPR {
                continue;
            }
            let Some(want) = inf.member_of_type(outer, &key).map(non_nil) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) {
                continue;
            }
            out.push((value, want, shown));
        }
        out
    }

    /// The fields of a constructor sent as `outer` that `table_sent` does not
    /// weigh: the type wants something there, and the value is one whose type
    /// is not settled (a parameter no doc types, a call of unknown result) or
    /// one `field_mismatches_against` passes over (a local written again, an
    /// operator, a field no doc types).
    /// Tables inside are walked. (where, the field's path from `path`, the
    /// type wanted, whether the value's type is settled).
    pub(crate) fn unchecked_against(
        &self,
        table: &SyntaxNode,
        outer: &T,
        path: &str,
        out: &mut Vec<(TextRange, String, String, bool)>,
    ) {
        let inf = &self.inf;
        if inf.exhausted.get() || has_unknown(outer) || mentions_any(outer) {
            return;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let (key, value, at, shown) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    (
                        Key::Index(T::Int(pos)),
                        v.clone(),
                        v.text_range(),
                        format!("{}[{pos}]", path.trim_end_matches('.')),
                    )
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (
                        field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME),
                        field.first_child(),
                    ) else {
                        continue;
                    };
                    (Key::Name(k.text().to_string()), v, k.text_range(), format!("{path}{}", k.text()))
                }
                _ => continue,
            };
            let Some(want) = inf.member_of_type(outer, &key).map(non_nil) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) || inf.cast_after(&value).is_some() {
                continue;
            }
            let kept = &value;
            if kept.kind() == TABLE_EXPR {
                self.unchecked_against(kept, &want, &format!("{shown}."), out);
                continue;
            }
            if matches!(kept.kind(), LITERAL_EXPR | FUNCTION_EXPR) {
                continue;
            }
            let judged = self.weighed(&value) != Weighed::Not;
            let settled = self.settled(&value);
            if !judged || !settled {
                out.push((at, shown, crate::luacats::view(&want), settled));
            }
        }
    }

    /// Whether a value's type is known here: not unknown, not `any`.
    pub(crate) fn settled(&self, e: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(e));
        !self.inf.exhausted.get() && !has_unknown(&t) && !mentions_any(&t)
    }

    /// Whether a type says what it wants: not unknown, not `any`.
    pub(crate) fn concrete(t: &T) -> bool {
        !has_unknown(t) && !mentions_any(t)
    }
}
