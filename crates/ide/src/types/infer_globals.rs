//! Globals across the file: the value that flows to a read, the writes and
//! tests in other branches and functions, and sibling picks.

use super::*;

impl<'a> Infer<'a> {
    /// The type of the value the last write of the global `g` before `e` in
    /// its flow gives it, when that write has no `---@type`, `---@class` or
    /// cast of its own (`G = {}`, `G = require 'x'`): a statement before `e`
    /// in its block or a block around it, inside a `do` / `repeat` / `for`
    /// body, or in the branches of an `if` that go on to `e` (a branch that
    /// returns or raises does not; a branch that leaves it, or no `else`, adds
    /// what came before the `if`). Inside a function the flow goes on where
    /// the function is written (a handler sees `G = {}` above it). A write in
    /// an earlier `while` loop is passed over, and `G = nil` gives back the
    /// declared type, as LuaLS does. The statements are found from the writes,
    /// so a read costs what the writes before it do, not the file's length.
    pub(super) fn flow_value(&self, e: &SyntaxNode, g: &str) -> Option<T> {
        let writes = self.global_writes.get_or_init(|| {
            let mut m: HashMap<String, Vec<TextRange>> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| r.target == Target::Global && r.access == Access::Write) {
                m.entry(self.text[r.range].to_string()).or_default().push(r.range);
            }
            m
        });
        let writes = writes.get(g)?;
        if writes.first().is_none_or(|w| w.start() >= e.text_range().start()) {
            return None;
        }
        let mut inner = e.clone();
        let mut pending: Vec<T> = Vec::new();
        for n in e.ancestors().skip(1) {
            let flow = match n.kind() {
                BLOCK => self.stats_flow(self.writing_stats(&n, inner.text_range().start(), writes), g, writes),
                // `repeat G = {} until G.x`: the body runs before its condition.
                REPEAT_STAT if inner.kind() != BLOCK => match n.children().find(|c| c.kind() == BLOCK) {
                    Some(b) => self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes),
                    None => Flow::None,
                },
                _ => Flow::None,
            };
            match flow {
                Flow::None => {}
                Flow::Typed => return None,
                Flow::Partial(t) => pending.push(t),
                Flow::Value(t) => {
                    pending.push(t);
                    return Some(union(pending));
                }
            }
            inner = n;
        }
        None
    }

    /// The statements of `block` before `end` that hold a write of `g`, the
    /// last first: found from the writes, so a read near many earlier writes
    /// stops at the last one instead of walking them all.
    pub(super) fn writing_stats<'s>(
        &'s self,
        block: &'s SyntaxNode,
        end: TextSize,
        writes: &'s [TextRange],
    ) -> impl Iterator<Item = SyntaxNode> + 's {
        let lo = writes.partition_point(|w| w.start() < block.text_range().start());
        let hi = writes.partition_point(|w| w.start() < end);
        let mut last: Option<SyntaxNode> = None;
        writes[lo..hi].iter().rev().filter_map(move |w| {
            let s = crate::util::token_at(&self.root, w.start())
                .and_then(|t| t.parent_ancestors().find(|a| a.parent().as_ref() == Some(block)))?;
            if last.as_ref() == Some(&s) {
                return None;
            }
            last = Some(s.clone());
            Some(s)
        })
    }

    /// The last write of `g` in `stats`, given the last first (see `flow_value`).
    pub(super) fn stats_flow(&self, stats: impl Iterator<Item = SyntaxNode>, g: &str, writes: &[TextRange]) -> Flow {
        let mut pending: Vec<T> = Vec::new();
        for stat in stats {
            let stat = &stat;
            let r = stat.text_range();
            // Most statements hold no write of `g`.
            let i = writes.partition_point(|w| w.start() < r.start());
            if writes.get(i).is_none_or(|w| w.start() >= r.end()) {
                continue;
            }
            let flow = match stat.kind() {
                ASSIGN_STAT | GLOBAL_STAT => self.write_flow(stat, &writes[i..]),
                FUNCTION_STAT => match stat.children().find(|c| c.kind() != FUNC_BODY) {
                    Some(n) if n.text() == g => Flow::Typed,
                    _ => Flow::None,
                },
                // A `for` body counts as run (LuaLS); a `while` one does not.
                DO_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT => {
                    match stat.children().find(|c| c.kind() == BLOCK) {
                        Some(b) => self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes),
                        None => Flow::None,
                    }
                }
                IF_STAT => self.if_flow(stat, g, writes),
                _ => Flow::None,
            };
            match flow {
                Flow::None => {}
                Flow::Typed => return Flow::Typed,
                Flow::Partial(t) => pending.push(t),
                Flow::Value(t) => {
                    pending.push(t);
                    return Flow::Value(union(pending));
                }
            }
        }
        if pending.is_empty() { Flow::None } else { Flow::Partial(union(pending)) }
    }

    /// The values the branches of an `if` that go on give `g`: all of it when
    /// each of them sets it, else a part (what came before adds to it).
    pub(super) fn if_flow(&self, stat: &SyntaxNode, g: &str, writes: &[TextRange]) -> Flow {
        // No `else`: an empty branch that goes on.
        let mut partial = !stat.children().any(|c| c.kind() == ELSE_CLAUSE);
        let blocks = std::iter::once(stat.clone())
            .chain(stat.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)))
            .filter_map(|c| c.children().find(|b| b.kind() == BLOCK));
        let mut values = Vec::new();
        for b in blocks {
            if crate::lint::block_exits(&b) {
                continue;
            }
            match self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes) {
                Flow::None => partial = true,
                Flow::Typed => return Flow::Typed,
                Flow::Partial(t) => {
                    partial = true;
                    values.push(t);
                }
                Flow::Value(t) => values.push(t),
            }
        }
        match (values.is_empty(), partial) {
            (true, _) => Flow::None,
            (false, true) => Flow::Partial(union(values)),
            (false, false) => Flow::Value(union(values)),
        }
    }

    /// The value an assignment gives `g`, the first of its targets named `g`.
    pub(super) fn write_flow(&self, stat: &SyntaxNode, writes: &[TextRange]) -> Flow {
        let Some(target) = writes
            .iter()
            .take_while(|w| w.start() < stat.text_range().end())
            .filter_map(|w| crate::util::token_at(&self.root, w.start()).and_then(|t| t.parent()))
            .find(|t| t.parent().and_then(|l| l.parent()).as_ref() == Some(stat) || t.parent().as_ref() == Some(stat))
        else {
            return Flow::None;
        };
        let i = target.parent().map_or(0, |l| l.children().position(|c| c == target).unwrap_or(0));
        if i == 0 && stat_tags(self.text, stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return Flow::Typed;
        }
        let values: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        if values.get(i).is_some_and(|v| cast_after(v).is_some()) {
            return Flow::Typed;
        }
        // `G = nil`: the declared type again.
        let t = self.value_at(&values, i);
        if is(&t, "nil") { Flow::Typed } else { Flow::Value(t) }
    }

    /// A global read inside `if X then` / `if type(X) == 'number' then`
    /// (`~=` too): its type narrowed by the conditions around it, when the
    /// block does not set it before the read.
    pub(super) fn global_read(&self, e: &SyntaxNode, g: &str) -> T {
        let mut t = self.global_type(g);
        // Set earlier in the flow to a value with no type of its own (`G =
        // {}`): that value's type too (LuaLS: a `table` takes any field).
        if let Some(v) = self.flow_value(e, g) {
            t = union(vec![t, v]);
        }
        // The runtime sets `source` to a net event's sender (a number) while a
        // handler runs; the library leaves it unknown.
        if g == "source" && has_unknown(&t) && self.in_event_handler(e) {
            t = name("integer");
        }
        // The last `---@cast X ...` above the read, in its block or around it,
        // with no write to it after.
        let cast_names = self.cast_names.get_or_init(|| {
            self.text
                .match_indices("@cast")
                .filter_map(|(i, m)| {
                    let after = &self.text[i + m.len()..];
                    let rest = after.trim_start_matches([' ', '\t']);
                    let end = rest
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()))
                        .unwrap_or(rest.len());
                    (rest.len() < after.len() && end > 0).then(|| rest[..end].to_string())
                })
                .collect()
        });
        if cast_names.contains(g) {
            'up: for n in e.ancestors() {
                let Some(b) = n.parent().filter(|b| b.kind() == BLOCK) else { continue };
                let _ = b;
                let mut cur = Some(n.clone());
                while let Some(st) = cur {
                    if let Some(ops) =
                        stat_tags(self.text, &st).into_iter().chain(self.detached_tags(&st)).find_map(|t| match t {
                            Tag::Cast { name: c, ops } if c == g => Some(ops),
                            _ => None,
                        })
                    {
                        for (op, c) in ops {
                            t = match op {
                                '+' => union(vec![t, c]),
                                '-' => union(members_of(&t).into_iter().filter(|m| *m != c).collect()),
                                '?' => T::Optional(Box::new(t)),
                                _ => c,
                            };
                        }
                        break 'up;
                    }
                    if st != n
                        && st.kind() == ASSIGN_STAT
                        && st.children().find(|c| c.kind() == VAR_LIST).is_some_and(|l| {
                            l.children().any(|v| v.kind() == NAME_EXPR && &self.text[v.text_range()] == g)
                        })
                    {
                        break 'up;
                    }
                    cur = st.prev_sibling();
                }
            }
        }
        let is_g = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR
                && &self.text[n.text_range()] == g
                && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        };
        let changes = self.global_changes(g, None);
        let t = self.global_branches(e, t, &is_g, &|r| changed_in(&changes, r));
        self.global_guarded(e, g, t, &is_g, false)
    }

    /// `t`, the type of a global (or a global's field) read at `e`, in the
    /// `if` branches and right sides of `and` around it whose condition
    /// reads it (`is_g`): what the condition holding leaves. Not past a write
    /// between the condition and the read, nor out of a loop that writes it
    /// (`written`, over a range), nor out of the function the read is in (it
    /// may run later).
    pub(super) fn global_branches(
        &self,
        e: &SyntaxNode,
        mut t: T,
        is_g: &dyn Fn(&SyntaxNode) -> bool,
        written: &dyn Fn(TextRange) -> bool,
    ) -> T {
        for n in e.ancestors() {
            if n.kind() == FUNC_BODY {
                break;
            }
            if matches!(n.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT)
                && written(n.text_range())
            {
                break;
            }
            let Some(p) = n.parent() else { break };
            let (test, from) =
                if p.kind() == BINARY_EXPR && p.children().nth(1).as_ref() == Some(&n) && bin_op(&p) == Some(AND_KW) {
                    (p.first_child(), p.text_range().start())
                } else if n.kind() == BLOCK && matches!(p.kind(), IF_STAT | ELSEIF_CLAUSE) {
                    (p.first_child(), n.text_range().start())
                } else {
                    continue;
                };
            let Some(cond) = test else { continue };
            // Only a condition that names it costs the scan for writes.
            if !cond.descendants().any(|n| is_g(&n)) {
                continue;
            }
            if written(TextRange::new(from, e.text_range().start())) {
                break;
            }
            let mut tests = Vec::new();
            conjuncts(&cond, &mut tests);
            for test in &tests {
                t = self.global_test(t, test, is_g, true);
            }
        }
        t
    }

    /// `t`, the type of `G.field` read at `e` (`G` the global `object`),
    /// narrowed by the conditions around it and the guards and writes before
    /// it as a global is. A field the runtime sets (`runtime`, a system's)
    /// may change wherever the script yields.
    pub(super) fn global_field_guarded(
        &self,
        e: &SyntaxNode,
        object: &SyntaxNode,
        field: &str,
        t: T,
        runtime: bool,
    ) -> T {
        let g = &self.text[object.text_range()];
        let is_f = |n: &SyntaxNode| {
            n.kind() == INDEX_EXPR
                && crate::lint::field_name(n).is_some_and(|f| f.text() == field)
                && n.first_child().is_some_and(|o| {
                    o.kind() == NAME_EXPR
                        && &self.text[o.text_range()] == g
                        && o.first_token()
                            .and_then(|tk| self.ref_at(tk.text_range()))
                            .is_some_and(|r| r.target == Target::Global)
                })
        };
        let key = format!("{g}.{field}");
        let changes = self.global_changes(&key, runtime.then_some(e));
        let t = self.global_branches(e, t, &is_f, &|r| changed_in(&changes, r));
        self.global_guarded(e, &key, t, &is_f, runtime)
    }

    /// Per global, in order: where the file writes it (`G = v`, `G ..= v`)
    /// and where an `if` condition reads it, the statements that may narrow
    /// a later read (`global_guarded`); per field of a global (`G.f`) the
    /// same for the field (`G.f = v`, `if not G.f`); under `YIELDS` the
    /// calls that let the runtime run (`Wait`, `Citizen.Wait`,
    /// `Citizen.Await`).
    pub(super) fn global_marks(&self) -> &HashMap<String, GlobalMarks> {
        self.global_marks.get_or_init(|| {
            let mut m: HashMap<String, GlobalMarks> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| r.target == Target::Global) {
                let at = r.range.start();
                let name = &self.text[r.range];
                // `G.f`: the field the reference is the object of.
                let field = |tk: &Option<SyntaxToken>| {
                    let n = tk.as_ref()?.parent()?;
                    let p = n.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&n))?;
                    crate::lint::field_name(&p).map(|f| format!("{name}.{}", f.text()))
                };
                match r.access {
                    Access::Write | Access::ReadWrite => m.entry(name.to_string()).or_default().0.push(at),
                    Access::FieldSet => {
                        if let Some(k) = field(&crate::util::token_at(&self.root, at)) {
                            m.entry(k).or_default().0.push(at);
                        }
                    }
                    Access::Read => {
                        let tk = crate::util::token_at(&self.root, at);
                        if name == "Wait"
                            || (name == "Citizen"
                                && matches!(field(&tk).as_deref(), Some("Citizen.Wait" | "Citizen.Await")))
                        {
                            m.entry(YIELDS.to_string()).or_default().0.push(at);
                        }
                        if tk.as_ref().is_some_and(|tk| {
                            tk.parent_ancestors().any(|a| {
                                a.kind() == IF_STAT && a.first_child().is_some_and(|c| c.text_range().contains(at))
                            })
                        }) {
                            m.entry(name.to_string()).or_default().1.push(at);
                            if let Some(k) = field(&tk) {
                                m.entry(k).or_default().1.push(at);
                            }
                        }
                    }
                }
            }
            m
        })
    }

    /// Where `g` may change, in order: its writes, the writes of the global
    /// a field `g` is on, and for a field the runtime sets read at `runtime`
    /// the yields in the read's own function (a function made there runs
    /// later, in its own thread).
    pub(super) fn global_changes(&self, g: &str, runtime: Option<&SyntaxNode>) -> std::borrow::Cow<'_, [TextSize]> {
        use std::borrow::Cow;
        let marks = self.global_marks();
        let mut parts: Vec<Cow<[TextSize]>> = [Some(g), g.split_once('.').map(|(h, _)| h)]
            .into_iter()
            .flatten()
            .filter_map(|k| marks.get(k))
            .map(|o| Cow::Borrowed(o.0.as_slice()))
            .collect();
        if let Some(e) = runtime {
            let yields = self.yields.get_or_init(|| {
                let mut m: HashMap<Option<TextSize>, Vec<TextSize>> = HashMap::default();
                for p in marks.get(YIELDS).map_or(&[][..], |o| &o.0) {
                    let home =
                        crate::util::token_at(&self.root, *p).and_then(|tk| tk.parent()).and_then(|n| home_of(&n));
                    m.entry(home).or_default().push(*p);
                }
                m
            });
            if let Some(own) = yields.get(&home_of(e)) {
                parts.push(Cow::Borrowed(own));
            }
        }
        match parts.len() {
            0 => Cow::Borrowed(&[]),
            1 => parts.pop().unwrap_or(Cow::Borrowed(&[])),
            _ => {
                let mut w: Vec<TextSize> = parts.iter().flat_map(|p| p.iter().copied()).collect();
                w.sort_unstable();
                Cow::Owned(w)
            }
        }
    }

    /// `t`, the type of the global `g` read at `e`, narrowed by the statements
    /// before the read in its function, as TypeScript narrows a module
    /// variable (a call between does not undo it): an `if` whose branch leaves
    /// (`if not G then return end`) where its condition fails, or the last
    /// write of a value the declared type holds (`G = 1`). Not across a
    /// function made after them, nor in a loop that writes the global. `g`
    /// may be a field of a global (`cache.vehicle`), with `is_g` its reads;
    /// one the runtime sets (`runtime`) also changes where the script yields.
    pub(super) fn global_guarded(
        &self,
        e: &SyntaxNode,
        g: &str,
        mut t: T,
        is_g: &dyn Fn(&SyntaxNode) -> bool,
        runtime: bool,
    ) -> T {
        let writes = self.global_changes(g, runtime.then_some(e));
        let tests: &[TextSize] = self.global_marks().get(g).map_or(&[], |o| &o.1);
        if writes.is_empty() && tests.is_empty() {
            return t;
        }
        let writes_in = |n: &SyntaxNode| changed_in(&writes, n.text_range());
        for n in e.ancestors() {
            match n.kind() {
                FUNC_BODY => break,
                WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT if writes_in(&n) => break,
                _ => {}
            }
            let Some(block) = n.parent().filter(|b| b.kind() == BLOCK) else { continue };
            // The statements before `n` that write `g` or test it, the last
            // first: found from the marks, not by walking every statement.
            let (from, to) = (block.text_range().start(), n.text_range().start());
            let span = |v: &[TextSize]| v[v.partition_point(|p| *p < from)..v.partition_point(|p| *p < to)].to_vec();
            let mut at = span(&writes);
            at.extend(span(tests));
            at.sort_unstable_by(|a, b| b.cmp(a));
            let mut last: Option<SyntaxNode> = None;
            for p in at {
                let Some(st) = crate::util::token_at(&self.root, p)
                    .and_then(|tk| tk.parent_ancestors().find(|a| a.parent().as_ref() == Some(&block)))
                else {
                    continue;
                };
                if last.as_ref() == Some(&st) {
                    continue;
                }
                last = Some(st.clone());
                if st.kind() == IF_STAT
                    && !st.children().any(|c| c.kind() == ELSEIF_CLAUSE)
                    && let Some(exit) = st.children().find(|c| c.kind() == BLOCK).filter(crate::lint::block_exits)
                    && let Some(cond) = st.first_child()
                {
                    // What the branch that leaves does (a write, a `Wait`) never
                    // reaches the read.
                    let (r, x) = (st.text_range(), exit.text_range());
                    if writes[writes.partition_point(|w| *w < r.start())..writes.partition_point(|w| *w < r.end())]
                        .iter()
                        .any(|w| !x.contains(*w))
                    {
                        return t;
                    }
                    t = self.global_test(t, &cond, is_g, false);
                    continue;
                }
                if writes_in(&st) {
                    return if st.kind() == ASSIGN_STAT { self.global_written(&st, g, t) } else { t };
                }
            }
        }
        t
    }

    /// `t`, the declared type of `g`, after `stat` writes it: the members a
    /// value of a known type may be (`G = 1` in `integer?` leaves `integer`);
    /// `t` for `nil`, a value of no known type, or a write with a doc of its own.
    pub(super) fn global_written(&self, stat: &SyntaxNode, g: &str, t: T) -> T {
        if !stat_tags(self.text, stat).is_empty() {
            return t;
        }
        let vars: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let Some(i) = vars.iter().rposition(|v| v.kind() == NAME_EXPR && &self.text[v.text_range()] == g) else {
            return t;
        };
        let values: Vec<SyntaxNode> =
            stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let Some(v) = values
            .get(i)
            .filter(|v| i + 1 < values.len() || !matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR))
        else {
            return t;
        };
        let vt = self.expr_type(v);
        if has_unknown(&vt) || mentions_any(&vt) || is(&vt, "nil") {
            return t;
        }
        let vals = members_of(&vt);
        let kept: Vec<T> = self
            .open_aliases(members_of(&t))
            .into_iter()
            .filter(|m| vals.iter().any(|v| self.cast(v, m, 0) != Some(false)))
            .collect();
        if kept.is_empty() { t } else { union(kept) }
    }

    /// `t`, the type of a global, where `test` holds (`holds`) or fails: `X`
    /// and `X ~= nil` leave out `nil` (and `false` for `X`), `type(X) ==
    /// 'number'` keeps the members of that type (`~=` the others); `not`,
    /// `and` and `or` join them.
    pub(super) fn global_test(&self, t: T, test: &SyntaxNode, is_g: &dyn Fn(&SyntaxNode) -> bool, holds: bool) -> T {
        if is_g(test) {
            return if holds { truthy(t) } else { t };
        }
        match test.kind() {
            PAREN_EXPR => {
                return test.first_child().map_or(t.clone(), |inner| self.global_test(t, &inner, is_g, holds));
            }
            UNARY_EXPR if test.first_token().is_some_and(|k| k.kind() == NOT_KW) => {
                return test.first_child().map_or(t.clone(), |inner| self.global_test(t, &inner, is_g, !holds));
            }
            // Every side holds (`and`) or fails (`or`).
            BINARY_EXPR if bin_op(test) == Some(if holds { AND_KW } else { OR_KW }) => {
                let mut sides = Vec::new();
                let mut stack = vec![test.clone()];
                while let Some(c) = stack.pop() {
                    match c.kind() {
                        BINARY_EXPR if bin_op(&c) == bin_op(test) => stack.extend(c.children()),
                        _ => sides.push(c),
                    }
                }
                return sides.iter().fold(t, |t, side| self.global_test(t, side, is_g, holds));
            }
            BINARY_EXPR => {}
            _ => return t,
        }
        let op = bin_op(test);
        let (Some(l), Some(r)) = (test.first_child(), test.children().nth(1)) else { return t };
        // `X ~= nil` holds, or `X == nil` fails.
        if matches!(op, Some(EQ2 | NEQ))
            && (op == Some(NEQ)) == holds
            && ((is_g(&l) && self.text[r.text_range()].trim() == "nil")
                || (is_g(&r) && self.text[l.text_range()].trim() == "nil"))
        {
            return non_nil(t);
        }
        let (call, lit) = if l.kind() == CALL_EXPR { (l, r) } else { (r, l) };
        if !matches!(op, Some(EQ2 | NEQ))
            || call.kind() != CALL_EXPR
            || call.first_child().is_none_or(|c| self.builtin(&c) != "type")
        {
            return t;
        }
        if call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()).is_none_or(|a| !is_g(&a)) {
            return t;
        }
        let Some(want) = crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string) else { return t };
        let fits = |m: &T| {
            is(m, &want)
                || (want == "number" && numeric(m).is_some())
                || (want == "boolean" && matches!(m, T::Bool(_)))
                || (want == "string" && matches!(m, T::Str(..)))
                || (want == "table" && matches!(m, T::Table(_) | T::Array(_) | T::Tuple(_)))
                || (want == "function" && matches!(m, T::Fun(_)))
        };
        let kept: Vec<T> = members_of(&t).into_iter().filter(|m| fits(m) == ((op == Some(EQ2)) == holds)).collect();
        if kept.is_empty() { t } else { union(kept) }
    }

    /// `self` in a doc comment (`---@field x self`, `---@return self`): the
    /// class the comment declares, else the object of the `function obj:m()`
    /// it documents.
    pub(super) fn doc_self_type(&self, tok: &SyntaxToken, offset: TextSize) -> Option<T> {
        let at = usize::from(offset);
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let b = self.text.as_bytes();
        let start = (0..at).rev().take_while(|i| word(b[*i])).last().unwrap_or(at);
        let end = (at..b.len()).take_while(|i| word(b[*i])).last().map_or(at, |i| i + 1);
        if &self.text[start..end] != "self" {
            return None;
        }
        // The doc lines above, up to the first that is not one.
        let line_start = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
        for line in self.text[..line_start].lines().rev().take_while(|l| l.trim_start().starts_with("---")) {
            if let Some(rest) = line.trim_start().trim_start_matches('-').trim_start().strip_prefix("@class") {
                let n: String =
                    rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
                if !n.is_empty() {
                    return Some(name(&n));
                }
            }
        }
        // The comment leads the statement it documents.
        let stat = tok.parent_ancestors().find(|n| n.kind() == FUNCTION_STAT)?;
        let colon = stat
            .children()
            .find(|c| c.kind() == FUNC_NAME)?
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == COLON)?;
        Some(self.self_type(&colon))
    }

    /// The builtin a callee stands for: its own text, or what
    /// `runtime.special` maps it to (`xx.assert` -> `assert`).
    /// Whether `e` is read in the body of a function given to
    /// `RegisterNetEvent` / `AddEventHandler` / `RegisterServerEvent` (not in
    /// a function nested in it).
    pub(super) fn in_event_handler(&self, e: &SyntaxNode) -> bool {
        let Some(func) = e.ancestors().find(|a| a.kind() == FUNCTION_EXPR) else { return false };
        let Some(call) =
            func.parent().filter(|p| p.kind() == ARG_LIST).and_then(|a| a.parent()).filter(|c| c.kind() == CALL_EXPR)
        else {
            return false;
        };
        let Some(callee) = call.first_child().filter(|c| c.kind() == NAME_EXPR) else { return false };
        matches!(&self.text[callee.text_range()], "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent")
            && callee
                .first_token()
                .and_then(|t| self.ref_at(t.text_range()))
                .is_some_and(|r| r.target == Target::Global)
    }

    pub(super) fn builtin(&self, callee: &SyntaxNode) -> std::borrow::Cow<'a, str> {
        let raw = &self.text[callee.text_range()];
        let special = self.special.borrow();
        if special.is_empty() {
            return std::borrow::Cow::Borrowed(raw);
        }
        let text: String = raw.split_whitespace().collect();
        std::borrow::Cow::Owned(special.iter().find(|(k, _)| *k == text).map_or(text, |(_, v)| v.clone()))
    }

    /// The value a local is declared with (`local m = <value>`).
    /// `local ok = x ~= nil` read as a condition (`if not ok then return end`):
    /// the test it holds, when it is about local `d`, `ok` is never written
    /// again and `d` is not written between the two.
    /// `local v, err = f()` and a test of `err` (or `ok` of `local ok, v`):
    /// what `f`'s own `return` statements say of `v` when the test holds as
    /// `truth`: nil in every return that fits, or set in every one.
    pub(super) fn sibling_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        self.sibling_pick(cond, d, false, |(sib, _, _)| sib.is_none_or(|t| t == truth))
    }

    /// As `sibling_effect` for `err ~= nil` (`set`) / `err == nil`: a return
    /// giving `false` there leaves the pairing unknown.
    pub(super) fn sibling_effect_nil(&self, cond: &SyntaxNode, d: usize, set: bool) -> Option<Effect> {
        self.sibling_pick(cond, d, true, |(sib, _, _)| sib.is_none_or(|t| t == set))
    }

    pub(super) fn sibling_pick(
        &self,
        cond: &SyntaxNode,
        d: usize,
        nil_test: bool,
        fits: impl Fn(&Pair) -> bool,
    ) -> Option<Effect> {
        let Target::Decl(s) = self.ref_at(cond.first_token()?.text_range())?.target else { return None };
        if s == d {
            return None;
        }
        let stat = self.decl_stat(d)?;
        if stat.kind() != LOCAL_STAT || self.decl_stat(s).as_ref() != Some(&stat) {
            return None;
        }
        let names: Vec<TextRange> =
            stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        let pos = |x: usize| names.iter().position(|r| r.contains_range(self.names.decls[x].range));
        let (i, j) = (pos(d)?, pos(s)?);
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
        let [call] = values.as_slice() else { return None };
        // Neither name written between the declaration and the test.
        let (from, to) = (stat.text_range().end(), cond.text_range().start());
        let written = self.names.refs.iter().any(|r| {
            r.range.start() >= from
                && r.range.end() <= to
                && matches!(r.target, Target::Decl(x) if x == d || x == s)
                && matches!(r.access, crate::names::Access::Write | crate::names::Access::ReadWrite)
        });
        if written {
            return None;
        }
        // `local ok, res = pcall(f)` (`cfx.strict`): `ok` true leaves what `f`
        // returns, false the error, which may be any value `error()` was given.
        if (i, j) == (1, 0)
            && !nil_test
            && let Some(rs) = self.pcall_rets(call)
        {
            let r = rs.first().cloned().unwrap_or_else(|| name("nil"));
            let stringy = members_of(&r)
                .iter()
                .any(|m| is(m, "string") || matches!(m, T::Str(..)) || has_unknown(m) || mentions_any(m));
            return match (fits(&(Some(true), None, false)), fits(&(Some(false), None, false))) {
                (true, false) if !stringy && self.ts_strict.get() => Some(Effect::Exclude(name("string"))),
                (false, true) => Some(Effect::Also(vec![unknown()])),
                _ => None,
            };
        }
        // `local from, to = s:find(p)`: every value is set when it matched,
        // nil when not (and every later write is such a call too).
        let together = self.matched_together(call);
        let rows = if together
            && self
                .names
                .refs
                .iter()
                .filter(|r| {
                    r.range.start() >= from
                        && matches!(r.target, Target::Decl(x) if x == d || x == s)
                        && r.access != crate::names::Access::Read
                })
                .all(|r| {
                    self.root
                        .covering_element(r.range)
                        .ancestors()
                        .find(|a| a.kind() == ASSIGN_STAT)
                        .and_then(|a| a.children().filter(|c| c.kind() == EXPR_LIST).last())
                        .is_some_and(
                            |l| matches!(l.children().collect::<Vec<_>>().as_slice(), [c] if self.matched_together(c)),
                        )
                }) {
            vec![(Some(true), Some(true), false), (Some(false), Some(false), false)]
        } else {
            self.call_pairs(call, i, j)?
        };
        // `err ~= nil` holds for a `false` too: no pairing then.
        if nil_test && rows.iter().any(|r| r.2) {
            return None;
        }
        let picked: Vec<Option<bool>> = rows.iter().filter(|r| fits(r)).map(|r| r.1).collect();
        if picked.is_empty() {
            return None;
        }
        if picked.iter().all(|v| *v == Some(false)) {
            return Some(Effect::Nil);
        }
        let set = picked.iter().all(|v| *v == Some(true)).then_some(Effect::NonNil);
        // `return nil, 'ERR'` / `return owned, info`: what the fitting returns give.
        let within =
            if together { None } else { self.call_body(call).and_then(|b| self.fitting_returns(&b, i, &rows, &fits)) };
        match (set, within) {
            (Some(s), Some(w)) => Some(Effect::Then(vec![s, Effect::Within(w)])),
            (s, w) => s.or(w.map(Effect::Within)),
        }
    }
}
