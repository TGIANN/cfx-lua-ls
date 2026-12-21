//! Each resource's exports: the provider of a name, the raw export list
//! and the values exports hold.

use super::*;

impl<'a> Q<'a> {
    pub(super) fn provider(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.ws.by_name.get(&lower).copied().or_else(|| {
            self.ws.resources.iter().position(|r| r.manifest.provides.iter().any(|p| p.eq_ignore_ascii_case(name)))
        })
    }

    /// Every export of the resource answering for `name`: (name, values, doc,
    /// location, side registered on).
    /// A fresh query budget (each lint's lookups are bounded).
    pub(crate) fn reset_budget(&self) {
        self.budget.set(BUDGET);
    }

    pub(crate) fn exports_raw(&self, name: &str) -> Option<Rc<RawExports>> {
        let key = name.to_lowercase();
        if let Some(v) = self.exports.borrow().get(&key) {
            return v.clone();
        }
        // A resource whose export registration reads its own exports
        // (`local core = exports['ai-core']` in one of its files) asks again while
        // the list is being built: that inner ask sees none, instead of building
        // the list again at every level until the budget runs out.
        self.exports.borrow_mut().insert(key.clone(), None);
        let v = self.exports_uncached(name).map(Rc::new);
        self.exports.borrow_mut().insert(key, v.clone());
        v
    }

    pub(super) fn exports_uncached(&self, name: &str) -> Option<RawExports> {
        let id = self.provider(name)?;
        let r = &self.ws.resources[id];
        // Through `provide`, only exports registered under the provided name
        // answer: `exports(...)` registers under the resource's own name.
        let own = r.name.eq_ignore_ascii_case(name);
        let mut members: Vec<Member> = Vec::new();
        let mut sides: Vec<FileSide> = Vec::new();
        // TypeScript sources are scanned, not parsed: a computed name there is
        // not seen, so their list is never taken as complete.
        let mut complete = !r.escrow
            && !r.manifest.dynamic
            && !r.foreign
            && r.ts.exports.is_empty()
            && !self.ws.duplicate_names.contains(&r.name.to_lowercase());
        let add = |members: &mut Vec<Member>, sides: &mut Vec<FileSide>, m: Member, side: FileSide| match members
            .iter()
            .position(|x| x.name == m.name)
        {
            Some(i) => {
                if sides[i] != side {
                    sides[i] = if sides[i] == FileSide::Unknown || side == FileSide::Unknown {
                        FileSide::Unknown
                    } else {
                        FileSide::Shared
                    };
                }
                if members[i].doc.is_empty() {
                    members[i].doc = m.doc;
                }
                members[i].values.extend(m.values);
            }
            None => {
                members.push(m);
                sides.push(side);
            }
        };
        for f in &r.files {
            let (Some(e), Some(api)) = (self.entry(f), self.api(f)) else { continue };
            let side = e.side;
            if api.dynamic_exports && api.exports_from.is_empty() {
                complete = false;
            }
            let cx0 = Cx { file: f.clone(), res: Some(id), side };
            for callee in &api.dynamic_export_calls {
                let mut funcs = Vec::new();
                self.funcs_of_ref(callee, &cx0, &mut funcs, &mut HashSet::default());
                // A wrapper (or one that cannot be read) registering unknown names.
                if funcs.is_empty() || funcs.iter().any(|(f, _)| f.wrapper.is_some()) {
                    complete = false;
                }
            }
            let cx = Cx { file: f.clone(), res: Some(id), side };
            for x in api.exports.iter().filter(|_| own) {
                let m = Member {
                    name: x.name.clone(),
                    values: vec![(x.value.clone(), cx.clone())],
                    doc: x.doc.clone(),
                    location: Some((f.clone(), x.offset)),
                };
                add(&mut members, &mut sides, m, side);
            }
            for c in &api.export_calls {
                let mut funcs = Vec::new();
                self.funcs_of_ref(&c.callee, &cx, &mut funcs, &mut HashSet::default());
                let wrapper = funcs.iter().find_map(|(f, _)| f.wrapper.as_ref());
                let derived = wrapper.is_some_and(|w| w.derived);
                let ours = match (funcs.is_empty(), wrapper) {
                    // A wrapper that cannot be read: trust its name.
                    (true, _) => own,
                    (false, Some(w)) => match &w.resource {
                        Some(res) => res.eq_ignore_ascii_case(name),
                        None => own,
                    },
                    (false, None) => false,
                };
                if ours {
                    let mut names = vec![c.name.clone()];
                    if derived {
                        // Both casings of the first letter.
                        let mut chars = c.name.chars();
                        if let Some(first) = chars.next() {
                            let rest: String = chars.collect();
                            for v in
                                [format!("{}{rest}", first.to_uppercase()), format!("{}{rest}", first.to_lowercase())]
                            {
                                if !names.contains(&v) {
                                    names.push(v);
                                }
                            }
                        }
                    }
                    for n in names {
                        let m = Member {
                            name: n,
                            values: vec![(c.value.clone(), cx.clone())],
                            doc: c.doc.clone(),
                            location: Some((f.clone(), c.offset)),
                        };
                        add(&mut members, &mut sides, m, side);
                    }
                }
            }
            for t in api.exports_from.iter().filter(|_| own) {
                let mut vals = Vec::new();
                self.resolve(t, &cx, &mut vals);
                let mut found = Vec::new();
                for v in vals {
                    if let Val::Anchor(a) = v {
                        self.members(&a, &mut found, &mut HashSet::default());
                    }
                }
                if found.is_empty() {
                    complete = false;
                }
                for m in found {
                    add(&mut members, &mut sides, m, side);
                }
            }
        }
        // `export 'Name'` / `server_export 'Name'`: global functions.
        let none = Vec::new();
        let (client, server) =
            if own { (&r.manifest.client_exports, &r.manifest.server_exports) } else { (&none, &none) };
        for (list, side) in [(client, FileSide::Client), (server, FileSide::Server)] {
            for n in list {
                let cx = Cx { file: String::new(), res: Some(id), side };
                let anchor = Anchor { base: Base::Global { res: Some(id), side, name: n.clone() }, path: Vec::new() };
                let def = self.defs(&anchor, false).into_iter().next();
                let m = Member {
                    name: n.clone(),
                    values: vec![(Ref::Global(n.clone()), cx)],
                    doc: def.as_ref().map(|(d, _)| d.doc.clone()).unwrap_or_default(),
                    location: def.as_ref().map(|(d, cx)| (cx.file.clone(), d.offset)),
                };
                add(&mut members, &mut sides, m, side);
            }
        }
        // Exports of the TypeScript sources: parameters and doc as written.
        for e in &r.ts.exports {
            let ours = match &e.provided {
                None => own,
                Some(p) => p.eq_ignore_ascii_case(name),
            };
            if !ours {
                continue;
            }
            let cx = Cx { file: String::new(), res: Some(id), side: e.side };
            let values = e
                .params
                .as_ref()
                .map(|ps| vec![(Ref::Doc(ts_fun(ps, &e.param_types, e.ret.as_ref())), cx)])
                .unwrap_or_default();
            let mut doc = String::new();
            if let Some(ps) = &e.params {
                let list: Vec<String> = ps
                    .iter()
                    .map(|(n, t, o)| {
                        format!(
                            "{n}{}{}",
                            if *o && !n.starts_with("...") { "?" } else { "" },
                            t.as_ref().map(|t| format!(": {t}")).unwrap_or_default()
                        )
                    })
                    .collect();
                doc = format!("```ts\n{}({})\n```\n", e.name, list.join(", "));
            }
            doc.push_str(&e.doc);
            let m = Member {
                name: e.name.clone(),
                values,
                doc,
                location: Some((e.file.to_string_lossy().into_owned(), e.offset)),
            };
            add(&mut members, &mut sides, m, e.side);
        }
        // Exports of the JavaScript scripts (no parameters known).
        for (n, side) in r.js_exports.iter().filter(|_| own) {
            let m = Member { name: n.clone(), values: Vec::new(), doc: String::new(), location: None };
            add(&mut members, &mut sides, m, *side);
        }
        // Exports registered by hand through the export event.
        let prefixes = [format!("__cfx_export_{name}_"), format!("__cfx_export_{}_", r.name)];
        if self
            .ws
            .export_events
            .keys()
            .any(|s| !s.ends_with("%s") && prefixes.iter().any(|p| s.starts_with(p.as_str())))
        {
            complete = false;
        }
        Some((id, members, sides, complete))
    }

    pub(super) fn export_values(&self, res: &str, name: &str, side: FileSide) -> Vec<(Ref, Cx)> {
        let Some(raw) = self.exports_raw(res) else { return Vec::new() };
        let (_, members, sides, _) = &*raw;
        // Per value: an export registered on both sides has a value for each.
        members
            .iter()
            .zip(sides)
            .filter(|(m, s)| m.name == name && side_sees(side, **s))
            .flat_map(|(m, _)| m.values.iter().cloned())
            .filter(|(_, cx)| side_sees(side, cx.side))
            // A shared file's value, called from one side, lives in that side's
            // state: `ESX` returned by a shared export has only that side's fields.
            .map(|(r, mut cx)| {
                if matches!(cx.side, FileSide::Shared | FileSide::Unknown)
                    && matches!(side, FileSide::Client | FileSide::Server)
                {
                    cx.side = side;
                }
                (r, cx)
            })
            .collect()
    }
}
