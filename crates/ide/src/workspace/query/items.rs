//! Items for hover and completion: aliases, the classes a value is bound
//! to, a global's item, a call's arity and a member's item.

use super::*;

impl<'a> Q<'a> {
    /// Other names for the anchor: where `base.path[..k]` is assigned a value,
    /// that value's anchors with the rest of the path (`local C = Core` makes
    /// `C.Functions` also `Core.Functions`). `exact`: `k` may be the whole path.
    pub(super) fn aliases(&self, a: &Anchor, exact: bool) -> Vec<Anchor> {
        let mut out = Vec::new();
        // `xPlayer.job.` through `---@field job ESXJob`.
        if let Base::Class { name, res, side } = &a.base
            && !a.path.is_empty()
            && (exact || a.path.len() > 1)
        {
            let cx = Cx { file: String::new(), res: *res, side: *side };
            for (ty, fcx) in self.class_field_types(name, *res, &a.path[0], &cx) {
                let mut vals = Vec::new();
                self.resolve_doc(&ty, &fcx, &mut vals);
                for v in vals {
                    if let Val::Anchor(mut inner) = v
                        && inner.path.len() + a.path.len() <= 16
                    {
                        inner.path.extend(a.path[1..].iter().cloned());
                        out.push(inner);
                    }
                }
            }
        }
        // `---@class C` on the assignment (`C = {}`, `local M = setmetatable({}, mt)`):
        // C's `---@field`s.
        if exact || !a.path.is_empty() {
            for base in self.bound_classes(&a.base).iter() {
                out.push(Anchor { base: base.clone(), path: a.path.clone() });
            }
        }
        let top = if exact { a.path.len() } else { a.path.len().saturating_sub(1) };
        for k in 0..=top {
            if !exact && k == a.path.len() {
                break;
            }
            for (d, cx) in self.defs_at(a, &a.path[..k], false) {
                let mut vals = Vec::new();
                self.resolve(&d.value, &cx, &mut vals);
                for v in vals {
                    if let Val::Anchor(mut inner) = v
                        && inner.path.len() + a.path.len() - k <= 16
                    {
                        inner.path.extend(a.path[k..].iter().cloned());
                        out.push(inner);
                    }
                }
            }
        }
        out
    }

    pub(super) fn bound_classes(&self, base: &Base) -> Rc<Vec<Base>> {
        if let Some(v) = self.bound.borrow().get(base) {
            return v.clone();
        }
        let owner = match base {
            Base::Global { name, .. } => Owner::Global(name.clone()),
            Base::Local { decl, .. } => Owner::Local(*decl),
            Base::Table { id, .. } => Owner::Table(*id),
            Base::Class { .. } => return Rc::default(),
        };
        let a = Anchor { base: base.clone(), path: Vec::new() };
        // A global read on one side keeps that side (see `defs_at`).
        let asking = match base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        };
        let mut out = Vec::new();
        for (file, cx) in self.anchor_files(&a) {
            let Some(api) = self.api(file) else { continue };
            let side = match (asking, cx.side) {
                (Some(s), FileSide::Shared | FileSide::Unknown) => s,
                _ => cx.side,
            };
            for (_, c) in api.class_binds.iter().filter(|(o, _)| *o == owner) {
                out.push(Base::Class { name: c.clone(), res: cx.res, side });
            }
        }
        let v = Rc::new(out);
        self.bound.borrow_mut().insert(base.clone(), v.clone());
        v
    }

    pub(super) fn item(&self, m: &Member) -> ApiItem {
        let mut funcs = Vec::new();
        let mut seen = HashSet::default();
        for (r, cx) in &m.values {
            self.funcs_of_ref(r, cx, &mut funcs, &mut seen);
            if !funcs.is_empty() {
                break;
            }
        }
        let f = funcs.first().map(|(f, _)| *f);
        let declared = m.values.iter().find_map(|(r, _)| match r {
            Ref::Doc(t) => Some(t),
            _ => None,
        });
        let doc_fun = declared.and_then(|t| match t {
            DocType::Fun(f) => Some(&**f),
            DocType::Optional(inner) => match &**inner {
                DocType::Fun(f) => Some(&**f),
                _ => None,
            },
            _ => None,
        });
        // `exports('Name', fn)` documents nothing itself: the doc is where the
        // value is defined (`---@deprecated` above `local function fn`).
        let doc = if m.doc.is_empty() {
            m.values
                .iter()
                .find_map(|(r, cx)| {
                    let owner = match r {
                        Ref::Local(d) => Owner::Local(*d),
                        Ref::Global(n) => Owner::Global(n.clone()),
                        _ => return None,
                    };
                    let api = self.api(&cx.file)?;
                    api.defs_of(&owner).iter().find(|d| d.path.is_empty() && !d.doc.is_empty()).map(|d| d.doc.clone())
                })
                .unwrap_or_default()
        } else {
            m.doc.clone()
        };
        let params = f.map(|f| f.params.clone()).or_else(|| {
            doc_fun.map(|d| d.params.iter().filter(|p| p.name != "self").map(|p| p.name.clone()).collect())
        });
        let ty = declared.map(crate::luacats::view).or_else(|| {
            let f = f?;
            let parts: Vec<String> = f
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| match f.param_types.get(i).and_then(Option::as_ref) {
                    Some(t) => format!("{p}: {}", crate::luacats::view(t)),
                    None => p.clone(),
                })
                .collect();
            let rets: Vec<String> = f.returns.iter().map(crate::luacats::view).collect();
            (!f.param_types.is_empty() || !f.returns.is_empty()).then(|| {
                let mut s = format!("fun({})", parts.join(", "));
                if !rets.is_empty() {
                    s.push(':');
                    s.push_str(&rets.join(", "));
                }
                s
            })
        });
        ApiItem {
            name: m.name.clone(),
            params,
            ty,
            method: f.is_some_and(|f| f.method),
            doc,
            // A TypeScript source is no entry: its path as written.
            location: m.location.as_ref().and_then(|(file, o)| {
                let path = self
                    .entry(file)
                    .map(|e| e.path.clone())
                    .or_else(|| Some(PathBuf::from(file)).filter(|p| p.is_absolute() && p.is_file()))?;
                Some((path, *o))
            }),
            side: FileSide::Unknown,
        }
    }

    /// A global: its definitions in the state.
    pub(super) fn global_item(&self, cx: &Cx, name: &str) -> Option<ApiItem> {
        let a = Anchor { base: Base::Global { res: cx.res, side: cx.side, name: name.to_string() }, path: Vec::new() };
        let defs = self.defs(&a, false);
        let (d, dcx) = defs.iter().find(|(d, _)| !d.doc.is_empty()).or(defs.first())?;
        let m = Member {
            name: name.to_string(),
            values: defs.iter().map(|(d, c)| (d.value.clone(), c.clone())).collect(),
            doc: d.doc.clone(),
            location: Some((dcx.file.clone(), d.offset)),
        };
        Some(self.item(&m))
    }

    /// The arguments every definition of `root.fields...` takes: the most, and
    /// the fewest it requires (documented, not optional, not nil-able), `self`
    /// of a `:` method counted.
    pub(super) fn arity(&self, cx: &Cx, root: &Ref, fields: &[String]) -> Arity {
        let mut values: Vec<(Ref, Cx)> = Vec::new();
        let mut docs: Vec<String> = Vec::new();
        // The member's places: the class bound to each declares it too.
        let mut members: Vec<Anchor> = Vec::new();
        match fields.split_last() {
            None => {
                let base = match root {
                    Ref::Global(n) => Base::Global { res: cx.res, side: cx.side, name: n.clone() },
                    Ref::Local(d) => self.local_base(cx, *d),
                    _ => return Arity::Unknown,
                };
                for (d, dcx) in self.defs(&Anchor { base, path: Vec::new() }, false) {
                    values.push((d.value.clone(), dcx));
                    docs.push(d.doc.clone());
                }
            }
            Some((last, parent)) => {
                let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
                let mut vals = Vec::new();
                self.resolve(&r, cx, &mut vals);
                for v in vals {
                    match v {
                        // A class has `---@field`s besides what code sets.
                        Val::Anchor(Anchor { base: Base::Class { .. }, .. }) => return Arity::Unknown,
                        Val::Anchor(mut a) => {
                            a.path.push(last.clone());
                            for (d, dcx) in self.defs(&a, false) {
                                values.push((d.value.clone(), dcx));
                                docs.push(d.doc.clone());
                            }
                            members.push(a);
                        }
                        // A value known by its doc type only.
                        _ => return Arity::Unknown,
                    }
                }
            }
        }
        if values.is_empty() {
            return if self.budget.get() == 0 { Arity::Unknown } else { Arity::NotFound };
        }
        if docs.iter().any(|d| d.contains("@overload") || d.contains("@type") || d.contains("@vararg")) {
            return Arity::Unknown;
        }
        let (mut max, mut min) = (0, usize::MAX);
        // `---@field f fun(a, b?)` (an interface's member) of the class the
        // table is: one more definition, as LuaLS counts every one.
        for a in &members {
            for alias in self.aliases(a, true) {
                let (Base::Class { name, res, .. }, [field]) = (&alias.base, alias.path.as_slice()) else { continue };
                for (ty, _) in self.class_field_types(name, *res, field, cx) {
                    // `f?: fun(...)`: the function when it is set.
                    let ty = match ty {
                        DocType::Optional(t) => *t,
                        t => t,
                    };
                    let DocType::Fun(f) = ty else { continue };
                    if f.params.iter().any(|p| p.name == "...") {
                        return Arity::Unknown;
                    }
                    let required = f
                        .params
                        .iter()
                        .rposition(|p| !p.optional && p.ty.as_ref().is_some_and(required_type))
                        .map_or(0, |i| i + 1);
                    max = max.max(f.params.len());
                    min = min.min(required);
                }
            }
        }
        for (r, vcx) in &values {
            // Another resource's API (ox_lib, a core's `Functions`) is seen in part:
            // its other definitions may sit behind a side check or a lazy loader.
            if vcx.res != cx.res {
                return Arity::Unknown;
            }
            let Ref::Func(id) = r else { return Arity::Unknown };
            let Some(f) = self.api(&vcx.file).and_then(|a| a.funcs.get(*id as usize)) else { return Arity::Unknown };
            let Some((most, fewest)) = func_arity(f) else { return Arity::Unknown };
            max = max.max(most);
            min = min.min(fewest);
        }
        if self.budget.get() == 0 {
            return Arity::Unknown;
        }
        Arity::Known(max, min)
    }

    /// `root.fields...` (a global when `fields` is empty).
    pub(super) fn member_item(&self, cx: &Cx, root: &Ref, fields: &[String]) -> Option<ApiItem> {
        let Some((last, parent)) = fields.split_last() else {
            let Ref::Global(name) = root else { return None };
            return self.global_item(cx, name);
        };
        let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        let mut vals = Vec::new();
        self.resolve(&r, cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                self.members(&a, &mut members, &mut seen);
            }
        }
        members.iter().find(|m| m.name == *last).map(|m| self.item(m))
    }
}
