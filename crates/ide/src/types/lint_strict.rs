//! The strict profile's signature checks: `implicit-any` and
//! `missing-return-type` with its inferred return list.

use super::*;

impl<'a> FileTypes<'a> {
    /// A local used as an object (`x.f`, `x:m()`, `x()`) or written key
    /// (`t[x] = v`) that may still be nil there, after the checks around it.
    /// Only a local whose doc comment says it may be nil: `---@type T?` (or
    /// `T|nil`), `---@param x? T`.
    /// Strict profile (`implicit-any`): a parameter nothing types,
    /// neither a doc tag, an override nor the `fun(...)`
    /// its function is passed as; `_` and `...` too, as in TypeScript (7006,
    /// 7019). Lua 5.5's `...args` is a table.
    pub(crate) fn implicit_any(&self, param: &SyntaxNode) -> bool {
        let Some(tok) = param.first_token().filter(|t| t.kind() == NAME || t.kind() == DOT3) else { return false };
        if tok.kind() == DOT3 && param.children_with_tokens().any(|e| e.kind() == NAME) {
            return false;
        }
        self.inf.given_param_type(&tok).is_none()
    }

    /// Strict profile (`missing-return-type`): a function that returns a
    /// value and whose returns nothing declares: no `---@return`, no `---@type fun(...)` or `---@overload` on it, and no
    /// `fun(...)` type where it is passed or put.
    pub(crate) fn missing_return_type(&self, body: &SyntaxNode) -> bool {
        let inf = &self.inf;
        // `return f()` of a function that returns nothing (or only nil) is an
        // early exit.
        let returns_value = body
            .descendants()
            .filter(|r| r.kind() == RETURN_STAT && r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body))
            .any(|r| {
                let values: Vec<SyntaxNode> =
                    r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                match values.as_slice() {
                    [] => false,
                    [v] if matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR) => {
                        !inf.call_returns(v).iter().all(|t| is(t, "nil"))
                    }
                    _ => true,
                }
            });
        if !returns_value {
            return false;
        }
        if crate::docbind::function_tags(&inf.root, inf.text, body).iter().any(|t| matches!(t, Tag::Return { .. })) {
            return false;
        }
        if inf.doc_stat_of(body).is_some_and(|s| {
            stat_tags(inf.text, &s)
                .iter()
                .any(|t| matches!(t, Tag::Return { .. } | Tag::Overload(..) | Tag::Type { .. }))
        }) {
            return false;
        }
        let Some(holder) = body.parent() else { return false };
        match holder.kind() {
            FUNCTION_EXPR | LOCAL_FUNCTION_STAT => inf.context_funs(&holder).is_empty(),
            FUNCTION_STAT => !inf.inherited_return(&holder, body),
            _ => true,
        }
    }

    /// The `---@return` list (`number, string?`) of what a function's
    /// `return`s give, literals widened, `integer` inside `number`, nil
    /// written `?`; None when one of them is unknown, `any` or a bare
    /// `table` (a constructor's fields would be lost: an interface types
    /// it), or does not read back as an inline type.
    pub(crate) fn inferred_return_text(&self, body: &SyntaxNode) -> Option<String> {
        let rets = self.inf.body_returns(body);
        if rets.is_empty() || self.inf.exhausted.get() {
            return None;
        }
        let own_returns = || {
            body.descendants().filter(|r| {
                r.kind() == RETURN_STAT && r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)
            })
        };
        // `return ...` passes on any number of values: `): ...` by hand.
        if own_returns().any(|r| {
            r.children()
                .find(|c| c.kind() == EXPR_LIST)
                .and_then(|l| l.last_child())
                .is_some_and(|v| v.kind() == VARARG_EXPR)
        }) {
            return None;
        }
        // The end of the body returns nothing: every value may be nil.
        let falls = body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| !crate::util::end_unreachable(&b));
        let mut out = Vec::new();
        for t in &rets {
            let t = widen_deep(t);
            if has_unknown(&t) || mentions_any(&t) {
                return None;
            }
            let mut parts: Vec<T> = match t {
                T::Union(ps) => ps,
                T::Optional(i) => vec![*i, name("nil")],
                t => vec![t],
            };
            if parts.iter().any(|p| is(p, "table")) {
                return None;
            }
            let nil = falls || parts.iter().any(|p| is(p, "nil"));
            if parts.iter().any(|p| is(p, "number")) {
                parts.retain(|p| !is(p, "integer"));
            }
            parts.retain(|p| !is(p, "nil"));
            let text = match (parts.as_slice(), nil) {
                ([], _) => "nil".to_string(),
                ([one], true) => format!("{}?", crate::luacats::view(one)),
                (_, true) => format!("{}|nil", crate::luacats::view(&T::Union(parts.clone()))),
                (_, false) => crate::luacats::view(&T::Union(parts.clone())),
            };
            out.push(text);
        }
        Some(out.join(", "))
    }

    /// The type text of what the expressions give together, by the
    /// rules of `inferred_return_text` (literals widened, `integer` inside
    /// `number`, nil as `?`); None when one is unknown, `any` or a bare
    /// `table`. For `table-shape`'s fix.
    /// A value that is a function (`t.f = other.f`): `table-shape` takes it
    /// as a module table's function, as it does `t.f = function() end`.
    pub(crate) fn function_value(&self, v: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(v));
        !self.inf.exhausted.get() && (matches!(t, T::Fun(_)) || is(&t, "function"))
    }

    /// See `Infer::appended_values`: `table-shape` leaves such a local alone.
    pub(crate) fn evolving_array(&self, d: usize) -> bool {
        self.inf.appended_values(d).is_some()
    }

    pub(crate) fn values_text(&self, values: &[SyntaxNode]) -> Option<String> {
        let mut parts: Vec<T> = Vec::new();
        for v in values {
            let t = widen_deep(&self.inf.expr_type(v));
            if self.inf.exhausted.get() || has_unknown(&t) || mentions_any(&t) {
                return None;
            }
            for p in match t {
                T::Union(ps) => ps,
                T::Optional(i) => vec![*i, name("nil")],
                t => vec![t],
            } {
                if !parts.contains(&p) {
                    parts.push(p);
                }
            }
        }
        if parts.is_empty() || parts.iter().any(|p| is(p, "table")) {
            return None;
        }
        let nil = parts.iter().any(|p| is(p, "nil"));
        if parts.iter().any(|p| is(p, "number")) {
            parts.retain(|p| !is(p, "integer"));
        }
        parts.retain(|p| !is(p, "nil"));
        match (parts.as_slice(), nil) {
            ([], _) => None,
            ([one], true) => Some(format!("{}?", crate::luacats::view(one))),
            ([one], false) => Some(crate::luacats::view(one)),
            (_, true) => Some(format!("{}|nil", crate::luacats::view(&T::Union(parts.clone())))),
            (_, false) => Some(crate::luacats::view(&T::Union(parts.clone()))),
        }
    }
}
