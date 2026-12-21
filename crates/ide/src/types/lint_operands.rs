//! Operands and literals: what is sent, `bad-operand`, `string.format`
//! arguments, vectors, closed tables, `no-overlap` and literal cases.

use super::*;

impl<'a> FileTypes<'a> {
    /// A value that surely does not fit a declared type: (its type, the
    /// declared one).
    pub(crate) fn value_mismatch(&self, e: &SyntaxNode, want: &T) -> Option<(String, String)> {
        self.value_mismatch_in(e, want, false)
    }

    /// What a value a doc types may be, as `type()` names it (`string`,
    /// `number`, `boolean`, `table`, `function`; nil left out), with its type
    /// shown; None when a member is of another kind or not known.
    pub(crate) fn sent_kinds(&self, e: &SyntaxNode) -> Option<(Vec<&'static str>, String)> {
        let inf = &self.inf;
        if !self.doc_typed_value(e) {
            return None;
        }
        let t = non_nil(inf.expr_type(e));
        if inf.exhausted.get() || has_unknown(&t) || mentions_any(&t) {
            return None;
        }
        let mut kinds = Vec::new();
        for m in inf.open_aliases(members_of(&t)) {
            let k = match &m {
                T::Str(..) => "string",
                T::Int(_) => "number",
                T::Bool(_) => "boolean",
                T::Fun(_) => "function",
                T::Table(_) | T::Array(_) | T::Tuple(_) => "table",
                T::Generic(g, _) if g == "table" => "table",
                T::Name(n) => match n.as_str() {
                    "string" => "string",
                    "number" | "integer" => "number",
                    "boolean" => "boolean",
                    "function" => "function",
                    "table" => "table",
                    "nil" => continue,
                    _ => return None,
                },
                _ => return None,
            };
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        }
        (!kinds.is_empty()).then(|| (kinds, crate::luacats::view(&t)))
    }

    /// type/bad-operand: an operand Lua raises an error on (`'x' .. ok` with
    /// `ok: boolean`, `#n` with `n: number`, `true + 1`, `n < '3'`). Only a
    /// value whose type is sure (a literal, a doc-typed local or field, a
    /// documented call; with `cfx.strict` any): by default every member but
    /// nil must fail, with `cfx.strict` one is enough, and a string in
    /// arithmetic counts too (Lua converts it at run time). (Range, message.)
    pub(crate) fn bad_operands(&self, e: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let Some(op) =
            e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))
        else {
            return out;
        };
        let operands: Vec<SyntaxNode> = e.children().collect();
        let unary = e.kind() == UNARY_EXPR;
        let strict = inf.ts_strict.get();
        let kinds = |x: &SyntaxNode| self.sure_kinds(x);
        let fails = |ks: &[K], bad: &dyn Fn(K) -> bool| {
            if strict { ks.iter().any(|k| bad(*k)) } else { ks.iter().all(|k| bad(*k)) }
        };
        let sym = op.text().to_string();
        match (unary, op.kind()) {
            (true, HASH) => {
                if let Some(x) = operands.first()
                    && let Some((ks, ty)) = kinds(x)
                    && fails(&ks, &|k| matches!(k, K::Num | K::Bool | K::Fun))
                {
                    out.push((
                        x.text_range(),
                        format!("Cannot take the length of `{ty}`: `#` works on strings and tables."),
                    ));
                }
            }
            (true, MINUS)
            | (false, PLUS | MINUS | STAR | SLASH | SLASH2 | PERCENT | CARET | AMP | TILDE | PIPE | SHL | SHR) => {
                for x in &operands {
                    let Some((ks, ty)) = kinds(x) else { continue };
                    if fails(&ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                        out.push((
                            x.text_range(),
                            format!("Cannot use `{ty}` in arithmetic (`{sym}`): Lua raises an error."),
                        ));
                    } else if strict && ks.contains(&K::Str) {
                        out.push((
                            x.text_range(),
                            format!("`{ty}` in arithmetic (`{sym}`) is converted at run time: use `tonumber()`."),
                        ));
                    }
                }
            }
            (false, DOT2) => {
                for x in &operands {
                    let Some((ks, ty)) = kinds(x) else { continue };
                    if fails(&ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                        out.push((
                            x.text_range(),
                            format!("Cannot concatenate `{ty}`: Lua raises an error, use `tostring()`."),
                        ));
                    }
                }
            }
            (false, LT | LTEQ | GT | GTEQ) => {
                let both: Vec<Option<(Vec<K>, String)>> = operands.iter().map(kinds).collect();
                for (x, k) in operands.iter().zip(&both) {
                    if let Some((ks, ty)) = k
                        && fails(ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab))
                    {
                        out.push((x.text_range(), format!("Cannot compare `{ty}` with `{sym}`: Lua raises an error.")));
                    }
                }
                // `n < '3'`: a number and a string are never ordered.
                if out.is_empty()
                    && let [Some((a, at)), Some((b, bt))] = both.as_slice()
                {
                    let num = |ks: &[K]| ks.iter().all(|k| *k == K::Num);
                    let st = |ks: &[K]| ks.iter().all(|k| *k == K::Str);
                    if (num(a) && st(b)) || (st(a) && num(b)) {
                        out.push((e.text_range(), format!("Cannot compare `{at}` with `{bt}`: Lua raises an error, convert one with `tonumber()` or `tostring()`.")));
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The value kinds of `x` (nil left out) when a contract gives its type,
    /// with the type shown; none when a member is not a plain Lua kind (a
    /// class, a vector: it may have metamethods).
    pub(super) fn sure_kinds(&self, x: &SyntaxNode) -> Option<(Vec<K>, String)> {
        let inf = &self.inf;
        if !self.contract_typed(x) {
            return None;
        }
        let t = inf.expr_type(x);
        if has_unknown(&t) || mentions_any(&t) || inf.exhausted.get() {
            return None;
        }
        let parts = inf.open_aliases(members_of(&non_nil(t.clone())));
        let ks: Vec<K> = parts.iter().map(value_kind).collect();
        (!ks.is_empty() && !ks.contains(&K::Other)).then(|| (ks, crate::luacats::view(&non_nil(t))))
    }

    /// `string.format('%d %s', a)` and `('%d'):format(a)` with a literal
    /// format: a value missing for a conversion, more values than it uses,
    /// a conversion Lua does not know, and a value a conversion raises an
    /// error on (`%d` given a boolean or `1.5`, `%q` a table). (Range, message.)
    pub(crate) fn format_mismatches(&self, call: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let Some(list) = call.children().find(|c| c.kind() == ARG_LIST) else { return out };
        let mut args: Vec<SyntaxNode> = list.children().collect();
        let fmt = match call.kind() {
            CALL_EXPR => {
                if call.first_child().and_then(|c| self.library_function(&c)).as_deref() != Some("string.format")
                    || args.is_empty()
                {
                    return out;
                }
                args.remove(0)
            }
            METHOD_CALL_EXPR if crate::api::method_name(call).is_some_and(|m| m.text() == "format") => {
                let Some(mut o) = call.first_child() else { return out };
                while o.kind() == PAREN_EXPR {
                    let Some(i) = o.first_child() else { return out };
                    o = i;
                }
                o
            }
            _ => return out,
        };
        let lit = &inf.text[fmt.text_range()];
        if fmt.kind() != LITERAL_EXPR || !(lit.starts_with('"') || lit.starts_with('\'')) {
            return out;
        }
        let text = crate::util::lua_string(lit);
        // The conversions, in order: `d`, `s`, ...
        let mut convs = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                continue;
            }
            if chars.peek() == Some(&'%') {
                chars.next();
                continue;
            }
            while chars.peek().is_some_and(|c| "-+ #0".contains(*c) || c.is_ascii_digit() || *c == '.') {
                chars.next();
            }
            let Some(conv) = chars.next() else {
                out.push((
                    fmt.text_range(),
                    "The format ends with a lone `%`: Lua raises an error, write `%%` for a percent sign.".to_string(),
                ));
                return out;
            };
            if !"cdiouxXaAfFeEgGqsp".contains(conv) {
                out.push((fmt.text_range(), format!("`%{conv}` is not a conversion Lua knows: it raises an error.")));
                return out;
            }
            convs.push(conv);
        }
        let open = args.last().is_some_and(crate::util::multi_value);
        if args.len() < convs.len() && !open {
            let n = convs.len();
            out.push((
                call.text_range(),
                format!(
                    "The format takes {n} value{}, {} given: Lua raises an error.",
                    if n == 1 { "" } else { "s" },
                    args.len()
                ),
            ));
        } else if args.len() > convs.len() && !(open && args.len() == convs.len() + 1) {
            for a in &args[convs.len()..] {
                out.push((a.text_range(), "The format has no conversion for this value: it is left out.".to_string()));
            }
        }
        let strict = inf.ts_strict.get();
        for (conv, a) in convs.iter().zip(&args) {
            let integer = "cdiouxX".contains(*conv);
            if integer
                && a.kind() == LITERAL_EXPR
                && let Ok(v) = inf.text[a.text_range()].parse::<f64>()
                && v.fract() != 0.0
            {
                out.push((
                    a.text_range(),
                    format!("`%{conv}` takes an integer: Lua raises an error on a number with a fraction."),
                ));
                continue;
            }
            let Some((ks, ty)) = self.sure_kinds(a) else { continue };
            let fails =
                |bad: &dyn Fn(K) -> bool| if strict { ks.iter().any(|k| bad(*k)) } else { ks.iter().all(|k| bad(*k)) };
            if "cdiouxXaAfFeEgG".contains(*conv) {
                if fails(&|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                    out.push((a.text_range(), format!("`%{conv}` takes a number, `{ty}` given: Lua raises an error.")));
                } else if strict && ks.contains(&K::Str) {
                    out.push((
                        a.text_range(),
                        format!("`%{conv}` takes a number, `{ty}` is converted at run time: use `tonumber()`."),
                    ));
                }
            } else if *conv == 'q' && fails(&|k| matches!(k, K::Fun | K::Tab)) {
                out.push((
                    a.text_range(),
                    format!("`%q` takes a string, number, boolean or nil, `{ty}` given: Lua raises an error."),
                ));
            }
        }
        out
    }

    /// `p.w` on a `vector3`, `v.z` on a `vector2`: a swizzle (`xyzw` or
    /// `rgba` letters, up to four) naming a component the vector lacks (each
    /// member of a union), not as a test (`coords.w or 0.0`). The message,
    /// for `undefined-field`.
    pub(crate) fn vector_field(&self, e: &SyntaxNode) -> Option<String> {
        let inf = &self.inf;
        if e.parent().is_some_and(|p| p.kind() == VAR_LIST) {
            return None;
        }
        let field = crate::lint::field_name(e)?;
        let f = field.text();
        let set = if f.chars().all(|c| "xyzw".contains(c)) {
            "xyzw"
        } else if f.chars().all(|c| "rgba".contains(c)) {
            "rgba"
        } else {
            return None;
        };
        if f.len() > 4 || !f.chars().any(|c| "zwba".contains(c)) || inf.exhausted.get() {
            return None;
        }
        let object = e.first_child()?;
        if !self.contract_typed(&object) {
            return None;
        }
        let t = non_nil(inf.expr_type(&object));
        let dims: Vec<usize> = members_of(&t)
            .iter()
            .map(|m| match m {
                T::Name(n) if n == "vector2" => Some(2),
                T::Name(n) if n == "vector3" => Some(3),
                T::Name(n) if n == "vector4" || n == "quat" => Some(4),
                _ => None,
            })
            .collect::<Option<Vec<usize>>>()?;
        // `coords.w or 0.0`, `if p.w then`: a test whether it is there (a
        // `vector3` gives nil).
        let tested = e.parent().is_some_and(|p| match p.kind() {
            BINARY_EXPR => {
                p.first_child().as_ref() == Some(e)
                    && p.children_with_tokens().any(|t| matches!(t.kind(), AND_KW | OR_KW))
            }
            UNARY_EXPR => p.first_token().is_some_and(|t| t.kind() == NOT_KW),
            IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => p.first_child().as_ref() == Some(e),
            _ => false,
        });
        if tested {
            return None;
        }
        // `vector3|vector4`: only a component none has.
        let dim = *dims.iter().max()?;
        let has: Vec<char> = set.chars().take(dim).collect();
        let missing = f.chars().find(|c| !has.contains(c))?;
        let list = has.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ");
        Some(format!("Undefined field `{missing}`: a `{}` has {list}.", crate::luacats::view(&t)))
    }

    /// `cfx.strict`: `Cfg.shopz` with `local Cfg = { shops = ..., jobs = ... }`,
    /// a key the constructor does not give and the file never writes (LuaLS
    /// leaves a table it infers open). The range of the key and the message,
    /// for `undefined-field`.
    pub(crate) fn closed_table_field(&self, e: &SyntaxNode) -> Option<(TextRange, String)> {
        let inf = &self.inf;
        if !inf.ts_strict.get() || e.parent().is_some_and(|p| p.kind() == VAR_LIST) {
            return None;
        }
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR && inf.nui_handler_param(o) != Some(0))?;
        let (key, range) = match crate::lint::field_name(e) {
            Some(f) => (f.text().to_string(), f.text_range()),
            None => {
                let k = e.children().nth(1).filter(|k| k.kind() == LITERAL_EXPR)?;
                (crate::util::unquote(&inf.text[k.text_range()])?.to_string(), k.text_range())
            }
        };
        let Target::Decl(d) = inf.ref_at(object.first_token()?.text_range())?.target else { return None };
        let keys = self.closed_keys(d)?;
        if keys.contains(&key) {
            return None;
        }
        let name = &inf.text[object.text_range()];
        let near = keys
            .iter()
            .filter(|k| crate::workspace::query::distance(k, &key) <= 2)
            .min_by_key(|k| crate::workspace::query::distance(k, &key));
        let list = keys.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ");
        Some((
            range,
            match near {
                Some(n) => format!(
                    "Undefined field `{key}`: did you mean `{n}`? `{name}` is built with {list} and no other key is set."
                ),
                None => format!("Undefined field `{key}`: `{name}` is built with {list} and no other key is set."),
            },
        ))
    }

    /// Whether `closed_keys` knows every key of local `d`.
    pub(crate) fn closes(&self, d: usize) -> bool {
        self.closed_keys(d).is_some()
    }

    /// The keys of a local set to a table constructor of named fields only
    /// (or `{}`, a table built in steps), never assigned again, whose every use is a field read or write by
    /// name (`Cfg.x`, `Cfg['x']`, `function Cfg.f()`, `Cfg:m()`) or a read
    /// that adds nothing (`pairs(Cfg)`, `#Cfg`): the constructor's names and
    /// the names written. None when it escapes (passed on, returned, stored).
    pub(super) fn closed_keys(&self, d: usize) -> Option<Vec<String>> {
        if let Some(k) = self.closed.borrow().get(&d) {
            return k.clone();
        }
        let k = self.closed_keys_inner(d);
        self.closed.borrow_mut().insert(d, k.clone());
        k
    }

    pub(super) fn closed_keys_inner(&self, d: usize) -> Option<Vec<String>> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let stat = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
        if !stat_tags(inf.text, &stat).is_empty() {
            return None;
        }
        let i = stat
            .children()
            .filter(|c| c.kind() == LOCAL_NAME)
            .position(|n| n.text_range().contains_range(decl.range))?;
        let ctor =
            stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)?;
        let mut keys = Vec::new();
        for f in ctor.children() {
            if f.kind() != FIELD_NAMED {
                return None;
            }
            keys.push(
                f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?.text().to_string(),
            );
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            if !matches!(r.access, Access::Read | Access::FieldSet) {
                return None;
            }
            let tok = crate::util::token_at(&inf.root, r.range.start())?;
            let user = tok.parent()?;
            // `function Cfg.f()` / `function Cfg:m()`, and what `m` writes on `self`.
            if user.kind() == FUNC_NAME {
                keys.push(
                    user.children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .filter(|t| t.kind() == NAME)
                        .nth(1)?
                        .text()
                        .to_string(),
                );
                keys.extend(inf.self_keys(&user)?);
                continue;
            }
            let at = user.parent()?;
            match at.kind() {
                INDEX_EXPR if at.first_child().as_ref() == Some(&user) => {
                    let name = match crate::lint::field_name(&at) {
                        Some(f) => Some(f.text().to_string()),
                        None => at
                            .children()
                            .nth(1)
                            .filter(|k| k.kind() == LITERAL_EXPR)
                            .and_then(|k| crate::util::unquote(&inf.text[k.text_range()]).map(str::to_string)),
                    };
                    let written = at.parent().is_some_and(|p| p.kind() == VAR_LIST);
                    match (name, written) {
                        (Some(n), true) => keys.push(n),
                        // `Cfg[k] = v` may set any key.
                        (None, true) => return None,
                        _ => {}
                    }
                }
                METHOD_CALL_EXPR if at.first_child().as_ref() == Some(&user) => {}
                UNARY_EXPR if at.first_token().is_some_and(|t| t.kind() == HASH) => {}
                ARG_LIST if inf.arg_keeps_keys(&user, &at) => {}
                _ => return None,
            }
        }
        // `local M = {}` with no key written by name: nothing to compare with.
        if keys.is_empty() {
            return None;
        }
        let mut seen = crate::fx::HashSet::default();
        keys.retain(|k| seen.insert(k.clone()));
        Some(keys)
    }

    /// A value whose type a contract gives, not a guess the flow walk may
    /// get wrong: a literal, a doc-typed local or class field (not written
    /// earlier in the function), a documented call, or a local set once from
    /// a literal or a documented call.
    pub(super) fn contract_typed(&self, x: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match x.kind() {
            PAREN_EXPR => x.first_child().is_some_and(|i| self.contract_typed(&i)),
            LITERAL_EXPR | FUNCTION_EXPR | TABLE_EXPR => true,
            CALL_EXPR | METHOD_CALL_EXPR => inf.documented_call(x),
            // `if type(f.s) ~= 'table' then f.s = { f.s } end`: the write is not followed.
            INDEX_EXPR => {
                self.doc_typed_value(x)
                    && !name_path(inf.text, x).and_then(|p| inf.path_writes_map().get(&p)).is_some_and(|ws| {
                        let home = x.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                        ws.iter().any(|w| {
                            w.text_range().end() <= x.text_range().start()
                                && home.is_none_or(|h| h.contains_range(w.text_range()))
                        })
                    })
            }
            NAME_EXPR => {
                self.doc_typed_value(x)
                    || (self.narrowed_by_tests(x)
                        && x.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| match r.target {
                            Target::Decl(d) => {
                                call_of(inf, d).is_some_and(|c| inf.documented_call(&c))
                                    || inf.decl_stat(d).is_some_and(|st| {
                                        st.children()
                                            .find(|c| c.kind() == EXPR_LIST)
                                            .and_then(|l| l.first_child())
                                            .is_some_and(|v| v.kind() == LITERAL_EXPR)
                                    })
                            }
                            _ => false,
                        }))
            }
            _ => false,
        }
    }

    /// type/no-overlap: `x == 'c'` (or `~=`) where `x` can never hold the
    /// literal: neither its declared type nor its type at the test takes it
    /// (`---@param kind 'car'|'boat'`, `kind == 'bike'`). Only a value a doc
    /// types; silent on `nil`, and when a member is not
    /// known (unknown, `any`, a generic). (The literal, the type, whether the
    /// test is `==`.)
    pub(crate) fn no_overlap(&self, e: &SyntaxNode) -> Option<(String, String, bool, bool)> {
        let inf = &self.inf;
        if e.kind() != BINARY_EXPR || inf.exhausted.get() {
            return None;
        }
        let op = e
            .children_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
            .kind();
        if !matches!(op, EQ2 | NEQ) {
            return None;
        }
        let mut kids = e.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let lit_of = |n: &SyntaxNode| {
            literal_type(n).or_else(|| {
                (n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| t.kind() == NUMBER))
                    .then(|| name("number"))
            })
        };
        let (value, lit) = match (lit_of(&l), lit_of(&r)) {
            (None, Some(t)) => (l, t),
            (Some(t), None) => (r, t),
            _ => return None,
        };
        // `type(x) == 'tabel'`: a name `type` never gives, one or two edits
        // from one it does (CfxLua adds `vector3`, `quat` and more, left alone).
        if value.kind() == CALL_EXPR
            && value.first_child().is_some_and(|c| inf.builtin(&c) == "type")
            && let T::Str(want, _) = &lit
        {
            const NAMES: [&str; 8] = ["nil", "number", "string", "boolean", "table", "function", "thread", "userdata"];
            let typo = !NAMES.contains(&want.as_str())
                && NAMES.iter().any(|n| crate::workspace::query::distance(n, want) <= 2);
            return typo.then(|| (crate::luacats::view(&lit), "type()".to_string(), op == EQ2, false));
        }
        // Only a type a doc gives: an inferred one misses writes elsewhere
        // (`local busy = false`, set to a string in a callback).
        if !self.doc_typed_value(&value) {
            return None;
        }
        let declared = match value.kind() {
            NAME_EXPR => match value.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) {
                Some(Target::Decl(d)) => self.declared_local(d).unwrap_or_else(|| inf.decl_type(d)),
                _ => inf.expr_type(&value),
            },
            _ => inf.expr_type(&value),
        };
        let at = inf.expr_type(&value);
        // Every member known (`Some(true)`: none takes the literal).
        let fits = |t: &T| {
            let parts = inf.open_aliases(members_of(&non_nil(t.clone())));
            let known = |m: &T| match m {
                T::Str(..) | T::Int(_) | T::Bool(_) | T::Table(_) | T::Array(_) | T::Tuple(_) | T::Fun(_) => true,
                T::Name(n) => BASIC.contains(&n.as_str()) || inf.class_def(n).is_some(),
                _ => false,
            };
            (!parts.is_empty() && !has_unknown(t) && !mentions_any(t) && parts.iter().all(known))
                .then(|| parts.iter().all(|m| inf.cast(&lit, m, 0) == Some(false)))
        };
        if inf.exhausted.get() || fits(&at) != Some(true) {
            return None;
        }
        match fits(&declared) {
            Some(true) => {
                Some((crate::luacats::view(&lit), crate::luacats::view(&non_nil(declared)), op == EQ2, false))
            }
            // `if kind == 'car' then ... elseif kind == 'car'`: the type takes
            // it, an earlier test of the same local in this function left it
            // out (a local never written, so only tests narrowed it).
            Some(false) if self.narrowed_by_tests(&value) => {
                Some((crate::luacats::view(&lit), crate::luacats::view(&non_nil(at)), op == EQ2, true))
            }
            _ => None,
        }
    }

    /// `x == 'a'`, `'a' == x`, `x == 'a' or x == 'b'` (parentheses too): the
    /// local or parameter tested, never written after its declaration, and the
    /// literals it is compared with, shown as LuaCATS writes them.
    pub(crate) fn literal_cases(&self, cond: &SyntaxNode) -> Option<(usize, Vec<String>)> {
        let inf = &self.inf;
        match cond.kind() {
            PAREN_EXPR => self.literal_cases(&cond.first_child()?),
            BINARY_EXPR if has_op(cond, &[OR_KW]) => {
                let mut kids = cond.children();
                let (l, r) = (self.literal_cases(&kids.next()?)?, self.literal_cases(&kids.next()?)?);
                (l.0 == r.0).then(|| (l.0, l.1.into_iter().chain(r.1).collect()))
            }
            BINARY_EXPR if has_op(cond, &[EQ2]) => {
                let mut kids = cond.children();
                let (a, b) = (kids.next()?, kids.next()?);
                let (value, lit) = match (literal_type(&a), literal_type(&b)) {
                    (None, Some(t)) => (a, t),
                    (Some(t), None) => (b, t),
                    _ => return None,
                };
                if !self.narrowed_by_tests(&value) {
                    return None;
                }
                let Some(Target::Decl(d)) =
                    value.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                else {
                    return None;
                };
                Some((d, vec![crate::luacats::view(&lit)]))
            }
            _ => None,
        }
    }

    /// The members of `d`'s declared type when every one is a literal (or nil,
    /// or `boolean` as `true` and `false`): the cases an `if` chain may cover.
    pub(crate) fn literal_members(&self, d: usize) -> Option<Vec<String>> {
        let inf = &self.inf;
        let t = self.declared_local(d)?;
        let mut out = Vec::new();
        // `k?: 'a'|'b'` is `Optional(Union)`: nil and each member.
        fn flatten(t: &T, out: &mut Vec<T>) {
            match t {
                T::Optional(inner) => {
                    out.push(name("nil"));
                    flatten(inner, out);
                }
                T::Union(ms) => ms.iter().for_each(|m| flatten(m, out)),
                m => out.push(m.clone()),
            }
        }
        let mut parts = Vec::new();
        flatten(&t, &mut parts);
        for m in inf.open_aliases(parts) {
            match &m {
                T::Str(..) | T::Int(_) | T::Bool(_) => out.push(crate::luacats::view(&m)),
                T::Name(n) if n == "nil" => out.push("nil".to_string()),
                T::Name(n) if n == "boolean" => out.extend(["true".to_string(), "false".to_string()]),
                _ => return None,
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// A local or parameter read in the function that declares it, never
    /// written after its declaration.
    pub(super) fn narrowed_by_tests(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else {
            return false;
        };
        let decl = &inf.names.decls[d];
        if !matches!(decl.kind, DeclKind::Local | DeclKind::Param) {
            return false;
        }
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        let decl_home = crate::util::token_at(&inf.root, decl.range.start())
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
            .map(|b| b.text_range());
        // A parameter's name sits in its own function's parameter list.
        if home != decl_home {
            return false;
        }
        !inf.names
            .refs
            .iter()
            .any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
    }
}
