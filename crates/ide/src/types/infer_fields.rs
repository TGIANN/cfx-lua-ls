//! Fields: tests on a field, the flow of a field's value, the writes on a
//! path and the class a path belongs to.

use super::*;

impl<'a> Infer<'a> {
    /// `if type(t.v) == 'string' then ... t.v ... end`, `type(t.v) == 'string'
    /// and t.v`: what the test says of the field read `e` (`local.field`), when
    /// neither the local nor the field is written between the test and the read.
    pub(super) fn field_guard(&self, e: &SyntaxNode) -> Option<Effect> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let target = self.ref_at(object.first_token()?.text_range())?.target;
        let Target::Decl(d) = target else { return None };
        // A condition can only test the field if its text names it.
        let may_test = |c: &SyntaxNode| self.text[c.text_range()].contains(field.text());
        let same = |x: &SyntaxNode| {
            x.kind() == INDEX_EXPR
                && crate::lint::field_name(x).is_some_and(|f| f.text() == field.text())
                && x.first_child()
                    .filter(|o| o.kind() == NAME_EXPR)
                    .and_then(|o| o.first_token())
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == target)
        };
        let mut node = e.clone();
        let mut found = None;
        while let Some(parent) = node.parent() {
            match parent.kind() {
                FUNC_BODY => break,
                // `t.v and t.v.x`, `not t.v or #t.v`.
                BINARY_EXPR if parent.first_child().as_ref() != Some(&node) => {
                    let op = parent
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .find(|t| matches!(t.kind(), AND_KW | OR_KW))
                        .map(|t| t.kind());
                    if let Some(op) = op
                        && let Some(f) = parent
                            .first_child()
                            .filter(may_test)
                            .and_then(|l| self.field_type_effect(&l, &same, op == AND_KW))
                    {
                        found = Some((f, parent.first_child()?));
                        break;
                    }
                }
                BLOCK if let Some(owner) = parent.parent().filter(|o| matches!(o.kind(), IF_STAT | ELSEIF_CLAUSE)) => {
                    if let Some(cond) = owner.first_child().filter(may_test)
                        && let Some(f) = self.field_type_effect(&cond, &same, true)
                    {
                        found = Some((f, cond));
                        break;
                    }
                }
                _ => {}
            }
            node = parent;
        }
        let (f, cond) = found?;
        let between = TextRange::new(cond.text_range().end(), e.text_range().start());
        let local_written = self
            .names
            .refs
            .iter()
            .any(|r| r.target == Target::Decl(d) && r.access == Access::Write && between.contains_range(r.range));
        let field_written = self
            .root
            .covering_element(between)
            .as_node()
            .into_iter()
            .flat_map(|n| n.descendants())
            .filter(|n| n.kind() == VAR_LIST)
            .flat_map(|l| l.children().collect::<Vec<_>>())
            .any(|v| between.contains_range(v.text_range()) && same(&v));
        (!local_written && !field_written).then_some(f)
    }

    /// What the statements before the field read `e` (`local.field`) in its
    /// block and the blocks around it, up to its function or a loop, do to
    /// the field its type declares (`declared`, a `---@field` or a shape's):
    /// a write gives its value, when it may be one; an `if` whose test or
    /// branches touch it gives, for each branch that falls through, what the
    /// tests passed leave and what the branch writes. None when nothing
    /// before says anything, or when the walk meets what it cannot follow
    /// (the local written again, the field written in a loop or a `do`
    /// block). A field no doc declares keeps its type (LuaLS's: the
    /// constructor's, the `---@type` write's).
    pub(super) fn field_flow(&self, e: &SyntaxNode, declared: &T) -> Option<Effect> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let Target::Decl(d) = self.ref_at(object.first_token()?.text_range())?.target else { return None };
        if !self.declares_field(&non_nil(self.expr_type(&object)), field.text()) {
            return None;
        }
        // Only a field the function writes on the local before the read.
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY);
        let written = self.name_field_writes().get(field.text())?.iter().any(|(o, w)| {
            o.end() <= e.text_range().start()
                && self.ref_at(*o).is_some_and(|r| r.target == Target::Decl(d))
                && w.ancestors().find(|a| a.kind() == FUNC_BODY) == home
        });
        if !written {
            return None;
        }
        let same = |x: &SyntaxNode| {
            x.kind() == INDEX_EXPR
                && crate::lint::field_name(x).is_some_and(|f| f.text() == field.text())
                && x.first_child()
                    .filter(|o| o.kind() == NAME_EXPR)
                    .and_then(|o| o.first_token())
                    .and_then(|t| self.ref_at(t.text_range()))
                    .is_some_and(|r| r.target == Target::Decl(d))
        };
        let flow = FieldFlow {
            inf: self,
            d,
            field: field.text(),
            same: &same,
            reachable: self.reachable_table(d, field.text()),
            declared,
        };
        // The latest first.
        let mut steps: Vec<Effect> = Vec::new();
        let mut node = e.clone();
        'walk: while let Some(parent) = node.parent() {
            match parent.kind() {
                FUNC_BODY => break,
                BLOCK => {
                    let before: Vec<SyntaxNode> = parent.children().take_while(|s| *s != node).collect();
                    for s in before.iter().rev() {
                        match flow.stat(s)? {
                            Some(Effect::Set(t)) => {
                                steps.push(Effect::Set(t));
                                break 'walk;
                            }
                            Some(f) => steps.push(f),
                            None => {}
                        }
                    }
                    let owner = parent.parent()?;
                    match owner.kind() {
                        WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT | FUNC_BODY => break,
                        ELSEIF_CLAUSE | ELSE_CLAUSE => node = owner.parent()?,
                        _ => node = owner,
                    }
                }
                // A loop's condition runs again after its body and after
                // whatever else ran meanwhile (a polling loop waits for
                // another thread or a callback to set the field): the writes
                // before the loop do not settle it.
                WHILE_STAT | REPEAT_STAT => return None,
                _ => node = parent,
            }
        }
        steps.reverse();
        (!steps.is_empty()).then_some(Effect::Then(steps))
    }

    /// Whether code a call runs may reach local `d` to set its `field`: it is
    /// stored somewhere else (`G = t`, `x.t = t`, `{ t }`, `return t`), or a
    /// function that captures it writes the field (`t.field = v`, `t[k] =
    /// v`), stores it or hands it on. One pass over the file's names, kept.
    pub(super) fn reachable_table(&self, d: usize, field: &str) -> bool {
        let reach = self.reach.get_or_init(|| {
            let at = |r: TextRange| crate::util::token_at(&self.root, r.start()).and_then(|t| t.parent());
            let fun = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY);
            let mut out: HashMap<usize, Reach> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| matches!(r.access, Access::Read | Access::FieldSet)) {
                let Target::Decl(d) = r.target else { continue };
                let Some(e) = at(r.range).filter(|e| e.kind() == NAME_EXPR) else { continue };
                let Some(p) = e.parent() else { continue };
                if matches!(p.kind(), EXPR_LIST | FIELD_NAMED | FIELD_POS | FIELD_INDEXED) {
                    out.entry(d).or_default().anywhere = true;
                    continue;
                }
                let home = at(self.names.decls[d].range).and_then(|n| fun(&n));
                if fun(&e) == home {
                    continue;
                }
                let handed =
                    p.kind() == ARG_LIST || (p.kind() == METHOD_CALL_EXPR && p.first_child().as_ref() == Some(&e));
                if handed {
                    out.entry(d).or_default().anywhere = true;
                } else if p.kind() == INDEX_EXPR
                    && p.first_child().as_ref() == Some(&e)
                    && p.parent().is_some_and(|l| l.kind() == VAR_LIST)
                {
                    let f = crate::lint::field_name(&p).map(|f| f.text().to_string());
                    out.entry(d).or_default().fields.push(f);
                }
            }
            out
        });
        reach.get(&d).is_some_and(|r| r.anywhere || r.fields.iter().any(|f| f.as_deref().is_none_or(|f| f == field)))
    }

    /// Whether a doc gives type `t` a field `field`: a `---@field` of its
    /// class or a parent, a key of its `{ a: T }` shape.
    pub(super) fn declares_field(&self, t: &T, field: &str) -> bool {
        match self.expand_aliases(t, 0) {
            T::Name(c) | T::Generic(c, _) => {
                let mut stack = vec![c];
                let mut seen = crate::fx::HashSet::default();
                while let Some(c) = stack.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = self.class_def(&c) else { continue };
                    if def.fields.iter().any(|f| f.name == field) {
                        return true;
                    }
                    stack.extend(def.parents.iter().cloned());
                }
                false
            }
            T::Table(fields) => fields.iter().any(|f| matches!(&f.key, Key::Name(n) if n == field)),
            _ => false,
        }
    }

    /// [`Self::type_effect`] for a field: `type(t.v) == 'string'` where `same(t.v)`.
    pub(super) fn field_type_effect(
        &self,
        cond: &SyntaxNode,
        same: &dyn Fn(&SyntaxNode) -> bool,
        truth: bool,
    ) -> Option<Effect> {
        // `if t.v then`: set and not false.
        if same(cond) {
            return truth.then_some(Effect::Truthy);
        }
        match cond.kind() {
            PAREN_EXPR => self.field_type_effect(&cond.first_child()?, same, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => {
                self.field_type_effect(&cond.first_child()?, same, !truth)
            }
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?
                    .kind();
                match op {
                    AND_KW if truth => {
                        self.field_type_effect(&l, same, true).or_else(|| self.field_type_effect(&r, same, true))
                    }
                    OR_KW if !truth => {
                        self.field_type_effect(&l, same, false).or_else(|| self.field_type_effect(&r, same, false))
                    }
                    // `t.v == nil`, `t.v ~= nil`.
                    EQ2 | NEQ if (same(&l) && is_nil_literal(&r)) || (same(&r) && is_nil_literal(&l)) => {
                        Some(if (op == EQ2) == truth { Effect::Nil } else { Effect::NonNil })
                    }
                    EQ2 | NEQ => {
                        let test = |call: &SyntaxNode, lit: &SyntaxNode| -> Option<String> {
                            if call.kind() != CALL_EXPR
                                || self.builtin(&call.first_child()?) != "type"
                                || lit.kind() != LITERAL_EXPR
                            {
                                return None;
                            }
                            let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
                            same(&arg)
                                .then(|| crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string))?
                        };
                        let lit = test(&l, &r).or_else(|| test(&r, &l))?;
                        if lit == "nil" {
                            return None;
                        }
                        Some(if (op == EQ2) == truth {
                            Effect::Narrow(name(&lit))
                        } else {
                            Effect::Exclude(name(&lit))
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The `---@class` on an `a.b = v` of the file.
    pub(super) fn path_class(&self, path: &str) -> Option<String> {
        self.path_writes_map().get(path)?.iter().find_map(|w| {
            match crate::luacats::own(&stat_tags(self.text, &w.parent()?.parent()?))? {
                crate::luacats::Own::Class(c) => Some(c.to_string()),
                crate::luacats::Own::Type(_) => None,
            }
        })
    }

    pub(super) fn name_field_writes(&self) -> &HashMap<String, Vec<(TextRange, SyntaxNode)>> {
        self.name_field_writes.get_or_init(|| {
            let mut out: HashMap<String, Vec<(TextRange, SyntaxNode)>> = HashMap::default();
            for list in self.root.descendants().filter(|n| n.kind() == VAR_LIST) {
                for v in list.children().filter(|v| v.kind() == INDEX_EXPR) {
                    let Some(object) = v.first_child().filter(|o| o.kind() == NAME_EXPR).and_then(|o| o.first_token())
                    else {
                        continue;
                    };
                    let field = crate::lint::field_name(&v).map(|f| f.text().to_string()).unwrap_or_default();
                    out.entry(field).or_default().push((object.text_range(), v));
                }
            }
            // `function M.f()` / `function M:f()`; `function M.a.b()` writes
            // on `M.a`, not `a` on `M`.
            for f in self.root.descendants().filter(|n| n.kind() == FUNC_NAME) {
                let names: Vec<SyntaxToken> =
                    f.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if let [object, field] = names.as_slice() {
                    out.entry(field.text().to_string()).or_default().push((object.text_range(), f));
                }
            }
            out
        })
    }

    pub(super) fn path_writes_map(&self) -> &HashMap<String, Vec<SyntaxNode>> {
        self.path_writes.get_or_init(|| {
            let mut out: HashMap<String, Vec<SyntaxNode>> = HashMap::default();
            for list in self.root.descendants().filter(|n| n.kind() == VAR_LIST) {
                for v in list.children().filter(|v| v.kind() == INDEX_EXPR) {
                    if let Some(p) = name_path(self.text, &v) {
                        out.entry(p).or_default().push(v);
                    }
                }
            }
            // `function a.b.c() end`.
            for f in self.root.descendants().filter(|n| n.kind() == FUNC_NAME) {
                if f.children_with_tokens().any(|e| e.kind() == COLON) {
                    continue;
                }
                let parts: Vec<String> = f
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string())
                    .collect();
                if parts.len() > 1 {
                    out.entry(parts.join(".")).or_default().push(f);
                }
            }
            out
        })
    }

    /// `a.b` read where nothing else types it: what every `a.b = v` of the
    /// file writes (a `---@class` on one names it), `nil` writes left out;
    /// none when a write's value is not known.
    pub(super) fn path_write(&self, e: &SyntaxNode) -> Option<T> {
        let path = name_path(self.text, e)?;
        let writes = match self.path_writes_map().get(&path) {
            Some(w) => w,
            // `class.has.nested.fn` with `class: myClass`: written as `myClass.has.nested.fn`.
            None => {
                let mut root = e.clone();
                while let Some(o) = root.first_child().filter(|_| root.kind() == INDEX_EXPR) {
                    root = o;
                }
                let T::Name(c) = non_nil(self.expr_type(&root)) else { return None };
                let var = self.class_var(&c)?;
                let rest = path.strip_prefix(&self.text[root.text_range()])?;
                self.path_writes_map().get(&format!("{var}{rest}"))?
            }
        };
        // The last write that always runs before the read (a statement of a
        // block holding the read, in the same function) and the writes
        // between it and the read: what the field holds there (G8).
        let start = e.text_range().start();
        let dominates = |w: &SyntaxNode| {
            let Some(stat) = w.ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK)) else {
                return false;
            };
            let Some(block) = stat.parent() else { return false };
            stat.text_range().end() <= start
                && block.text_range().contains_range(e.text_range())
                && !e.ancestors().take_while(|a| *a != block).any(|a| a.kind() == FUNC_BODY)
        };
        let flow = writes.iter().any(dominates);
        let reaching: Vec<SyntaxNode> =
            match writes.iter().filter(|w| dominates(w)).max_by_key(|w| w.text_range().start()) {
                Some(last) => {
                    let from = last.text_range().start();
                    writes
                        .iter()
                        .filter(|w| {
                            let at = w.text_range().start();
                            at >= from
                                && at < start
                                && w.ancestors()
                                    .find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK))
                                    .is_some_and(|s| s.text_range().end() <= start)
                        })
                        .cloned()
                        .collect()
                }
                None => writes.clone(),
            };
        // Nothing known from those: every write of the file, as LuaLS reads a
        // field (`integer|unknown`).
        let t = match self.writes_type(&reaching) {
            Some(t) if !has_unknown(&t) => Some(t),
            _ => self.writes_type(writes),
        };
        // No write of the file reaches the read: what other files write or
        // declare there too (`---@type L1` on the field in one file, `A1`
        // written in this one: `A1|L1`, as LuaLS).
        if !flow
            && let Some(t) = &t
            && let Some(f) = global_field_path(self.text, self.names, e).and_then(|p| self.ext_globals.get(&p))
        {
            return Some(union(vec![t.clone(), f.clone()]));
        }
        t
    }

    /// The union of the values `path_write`'s writes give, `nil` left out.
    pub(super) fn writes_type(&self, writes: &[SyntaxNode]) -> Option<T> {
        let mut parts = Vec::new();
        for w in writes {
            let stat = w.parent()?.parent()?;
            if let Some(crate::luacats::Own::Class(c)) = crate::luacats::own(&stat_tags(self.text, &stat)) {
                return Some(name(c));
            }
            let v = if w.kind() == FUNC_NAME { name("function") } else { self.assigned_value(w)? };
            if !is(&v, "nil") {
                parts.push(widen(&v));
            }
        }
        (!parts.is_empty()).then(|| union(parts))
    }

    /// The variable a class sits on (`---@class myClass` / `local myClass = {}`).
    pub(super) fn class_var(&self, c: &str) -> Option<String> {
        self.class_vars
            .get_or_init(|| {
                let mut out = HashMap::default();
                for st in self.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                    let Some(class) = class_tag(self.text, &st) else { continue };
                    let Some(first) = st.children().find(|k| matches!(k.kind(), LOCAL_NAME | VAR_LIST)) else {
                        continue;
                    };
                    let Some(n) = (if first.kind() == VAR_LIST { first.first_child() } else { Some(first) }) else {
                        continue;
                    };
                    out.entry(class).or_insert_with(|| self.text[n.text_range()].trim().to_string());
                }
                out
            })
            .get(c)
            .cloned()
    }

    /// The class (or one of its parents) declaring `---@operator op`.
    pub(super) fn class_def(&self, c: &str) -> Option<&crate::api::ClassDef> {
        self.declared_class(c).or_else(|| crate::library::classes().get(c).and_then(|v| v.first()))
    }

    /// A `---@class` of this file, else one of the resource's other files or
    /// the resources it names (`ext_classes`).
    pub(super) fn declared_class(&self, c: &str) -> Option<&crate::api::ClassDef> {
        self.classes.get(c).or_else(|| self.ext_classes.get(c))
    }
}
