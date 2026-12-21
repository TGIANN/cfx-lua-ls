//! `need-check-nil` and the nil tests that silence it.

use super::*;

impl<'a> FileTypes<'a> {
    pub(crate) fn need_check_nil(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != NAME_EXPR || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        // `x?.f`, `x?:m()`, `x?.()`: checked by the operator.
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        let used = match parent.kind() {
            // `x.f = v` is not checked by LuaLS; `cfx.strict` checks it (TypeScript does).
            INDEX_EXPR
                if parent.first_child().as_ref() == Some(e)
                    && parent.parent().is_some_and(|p| p.kind() == VAR_LIST) =>
            {
                !safe && inf.ts_strict.get()
            }
            INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR if parent.first_child().as_ref() == Some(e) => !safe,
            INDEX_EXPR => parent.parent().is_some_and(|p| p.kind() == VAR_LIST),
            // `cfx.strict`: an operand nil makes fail (`n + 1`, `'x' .. s`, `n < 3`, `#t`).
            BINARY_EXPR | UNARY_EXPR => inf.ts_strict.get() && nil_fails_operand(&parent),
            _ => false,
        };
        if !used {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else {
            return false;
        };
        // An upvalue: the code between its writes and this function's calls is not followed.
        let decl = &inf.names.decls[d];
        let inner = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        if inner.is_some_and(|b| !b.contains_range(decl.range)) {
            return false;
        }
        let declared = match decl.kind {
            DeclKind::Local => inf
                .decl_stat(d)
                .is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. }))),
            DeclKind::Param => true,
            _ => false,
        };
        // `local f = io.open(p)`: a call whose `---@return` (or, with
        // `cfx.strict`, whose body) says it may give nil, and some value too (a
        // function that returns nothing is another matter).
        let from_call = !declared
            && decl.kind == DeclKind::Local
            && call_of(inf, d).is_some_and(|v| inf.strict_nil.get() || inf.documented_call(&v));
        // `cfx.noUncheckedIndexedAccess`: `local v = map[k]` (see `decl_type`).
        let from_index = !declared
            && decl.kind == DeclKind::Local
            && (first_value_of(inf, d).is_some_and(|v| inf.index_may_miss(&v))
                || inf.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write).any(
                    |r| {
                        crate::util::token_at(&inf.root, r.range.start())
                            .and_then(|t| t.parent())
                            .and_then(|n| inf.write_value(&n))
                            .is_some_and(|v| inf.index_may_miss(&v))
                    },
                ));
        if !(declared || from_call || from_index) || !maybe_nil(&inf.decl_type(d)) {
            return false;
        }
        let t = inf.expr_type(e);
        if from_call && members_of(&inf.decl_type(d)).iter().all(|m| is(m, "nil")) {
            return false;
        }
        // `local v, err = f(); if not err then ... end`: a value tested by its
        // sibling, which the flow does not tie to it (left to `cfx.strict`).
        if from_call && !inf.strict_nil.get() && self.sibling_tested(d, e) && !inf.paired(d) {
            return false;
        }
        !inf.exhausted.get() && maybe_nil(&t) && !has_unknown(&t) && !mentions_any(&t)
    }

    /// `cfx.strict`: a call whose `---@return` (or library signature) may give
    /// nil, used straight away where nil fails (`find().x`, `f():m()`,
    /// `tonumber(s) + 1`).
    pub(crate) fn call_result_nil(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if !matches!(e.kind(), CALL_EXPR | METHOD_CALL_EXPR) || !inf.ts_strict.get() || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        let used = match parent.kind() {
            INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR if parent.first_child().as_ref() == Some(e) => !safe,
            BINARY_EXPR | UNARY_EXPR => nil_fails_operand(&parent),
            _ => false,
        };
        if !used || !inf.documented_call(e) {
            return false;
        }
        let t = inf.expr_type(e);
        !inf.exhausted.get()
            && maybe_nil(&t)
            && !has_unknown(&t)
            && !mentions_any(&t)
            && !members_of(&t).iter().all(|m| is(m, "nil"))
    }

    /// `cfx.noUncheckedIndexedAccess`: `map[k].x`, `map[k]:m()`, `map[k]()` on
    /// a map read (see `map_read`) whose same text no earlier condition of the
    /// function tests (`if map[k] then`, `map[k] and map[k].x`, `assert(map[k])`,
    /// `if not map[k] then return end`), with no write to it in between.
    pub(crate) fn unchecked_index_use(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != INDEX_EXPR || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        if safe
            || !matches!(parent.kind(), INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR)
            || parent.first_child().as_ref() != Some(e)
        {
            return false;
        }
        // Also as the target of a write (`map[k].x = v` creates nothing, but
        // a missing `map[k]` fails there too).
        inf.index_may_miss(e)
    }

    /// Whether another name of `d`'s `local a, b = f()` is read in a condition
    /// (`if`, `elseif`, `while`, `assert`, an `and` / `or` operand) between it
    /// and `at`. Only names the same call gives values to: in `local a, b =
    /// f(), g()` each has its own.
    pub(super) fn sibling_tested(&self, d: usize, at: &SyntaxNode) -> bool {
        let inf = &self.inf;
        let Some(stat) = inf.decl_stat(d) else { return false };
        let own = inf.names.decls[d].range;
        let last =
            stat.children().find(|c| c.kind() == EXPR_LIST).map_or(0, |l| l.children().count()).saturating_sub(1);
        let names: Vec<TextRange> =
            stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        if names.iter().position(|r| r.contains_range(own)).is_none_or(|i| i < last) {
            return false;
        }
        let siblings: Vec<TextRange> =
            names.iter().enumerate().filter(|&(i, r)| i >= last && !r.contains_range(own)).map(|(_, r)| *r).collect();
        if siblings.is_empty() {
            return false;
        }
        let ids: Vec<usize> = inf
            .names
            .decls
            .iter()
            .enumerate()
            .filter(|(_, x)| siblings.iter().any(|r| r.contains_range(x.range)))
            .map(|(i, _)| i)
            .collect();
        let (from, to) = (stat.text_range().end(), at.text_range().start());
        inf.names
            .refs
            .iter()
            .filter(|r| {
                r.range.start() >= from
                    && r.range.end() <= to
                    && matches!(r.target, Target::Decl(i) if ids.contains(&i))
            })
            .any(|r| {
                let Some(tok) = crate::util::token_at(&inf.root, r.range.start()) else { return false };
                tok.parent_ancestors().take_while(|a| !matches!(a.kind(), BLOCK | FUNC_BODY)).any(|a| {
                    let parent = a.parent();
                    let cond = parent.as_ref().is_some_and(|p| {
                        matches!(p.kind(), IF_STAT | ELSEIF_CLAUSE | WHILE_STAT) && p.first_child().as_ref() == Some(&a)
                    });
                    let assert = a.kind() == CALL_EXPR && a.first_child().is_some_and(|c| inf.builtin(&c) == "assert");
                    // `hit ~= nil and normal.x`, `local rel = z and z - feet`.
                    let joined = parent.as_ref().is_some_and(|p| {
                        p.kind() == BINARY_EXPR
                            && p.children_with_tokens()
                                .filter_map(|x| x.into_token())
                                .any(|t| matches!(t.kind(), AND_KW | OR_KW))
                    });
                    cond || assert || joined
                })
            })
    }
}
