//! Members of a value: a module's return, the exports proxy, the functions
//! a reference holds, completion of tables, values and anchors.

use super::*;

impl<'a> Q<'a> {
    /// ox_lib's `require`: `a.b` in the resource, `@res.a.b` in another.
    pub(super) fn module(&self, module: &str, cx: &Cx) -> Option<&'a str> {
        let (res, path) = match module.strip_prefix('@') {
            Some(rest) => {
                let (r, p) = rest.split_once('.')?;
                (*self.ws.by_name.get(&r.to_lowercase())?, p)
            }
            None => (cx.res?, module),
        };
        let rel = path.replace('.', "/").to_lowercase();
        let candidates = [format!("{rel}.lua"), format!("{rel}/init.lua")];
        self.ws.resources[res]
            .files
            .iter()
            .find(|f| self.entry(f).is_some_and(|e| candidates.iter().any(|c| e.rel.eq_ignore_ascii_case(c))))
            .map(String::as_str)
    }

    /// Whether `r` is `exports['res']`, directly or through a name holding it
    /// (`CoreExports = exports['core']`).
    pub(super) fn is_exports_proxy(&self, r: &Ref, cx: &Cx) -> bool {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let proxy = |a: &Anchor| matches!(&a.base, Base::Global { name, .. } if name == "exports") && a.path.len() == 1;
        vals.iter().any(|v| matches!(v, Val::Anchor(a) if proxy(a) || self.aliases(a, true).iter().any(proxy)))
    }

    pub(super) fn funcs_of_ref(&self, r: &Ref, cx: &Cx, out: &mut Vec<(&'a FuncDef, Cx)>, seen: &mut HashSet<Anchor>) {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        for v in vals {
            self.funcs_of_val(&v, out, seen);
        }
    }

    /// Whether every value `r` may hold is a function of the workspace:
    /// false when one is not followed (`tgiCore.getPlayer = Framework.GetPlayer`
    /// next to a local function), so what the found ones return is not all it
    /// may return.
    pub(super) fn funcs_complete(&self, r: &Ref, cx: &Cx, seen: &mut HashSet<Anchor>) -> bool {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        !vals.is_empty() && vals.iter().all(|v| self.val_complete(v, seen))
    }

    /// Every value `r` may hold is a table constructor the workspace has
    /// (`Config = {}`, `Config.Items = { ... }`): none is a call's result, a
    /// parameter or a doc type.
    pub(super) fn tables_complete(&self, r: &Ref, cx: &Cx, seen: &mut HashSet<Anchor>) -> bool {
        if matches!(r, Ref::Table(_)) {
            return true;
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        !vals.is_empty() && vals.iter().all(|v| matches!(v, Val::Anchor(a) if self.table_complete(a, true, seen)))
    }

    /// `value` false: another name of a value already known (`Config = {}` for
    /// `Config.Language`), complete with nothing set through it.
    pub(super) fn table_complete(&self, a: &Anchor, value: bool, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) {
            return true;
        }
        if !self.step() {
            return false;
        }
        match &a.base {
            Base::Table { .. } if a.path.is_empty() => return true,
            Base::Class { .. } => return false,
            _ => {}
        }
        let defs = self.defs(a, false);
        let aliases = self.aliases(a, false);
        (!value || !defs.is_empty() || !aliases.is_empty())
            && defs.iter().all(|(d, dcx)| self.tables_complete(&d.value, dcx, seen))
            && aliases.iter().all(|al| self.table_complete(al, false, seen))
    }

    pub(super) fn val_complete(&self, v: &Val, seen: &mut HashSet<Anchor>) -> bool {
        match v {
            Val::Func { file, id, .. } => self.api(file).is_some_and(|a| a.funcs.get(*id as usize).is_some()),
            Val::Anchor(a) => self.anchor_complete(a, true, seen),
            Val::Fun(..) => false,
        }
    }

    /// `value` false: another name of a slot already known (`Meter = {}`'s
    /// `level` for `function Meter.level()`), complete with nothing set
    /// through it.
    pub(super) fn anchor_complete(&self, a: &Anchor, value: bool, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) {
            return true;
        }
        if !self.step() {
            return false;
        }
        if let Base::Global { name, side, .. } = &a.base
            && name == "exports"
            && let [res, export] = a.path.as_slice()
        {
            let vs = self.export_values(res, export, *side);
            return !vs.is_empty() && vs.iter().all(|(value, vcx)| self.funcs_complete(value, vcx, seen));
        }
        let defs = self.defs(a, false);
        let aliases = self.aliases(a, false);
        (!value || !defs.is_empty() || !aliases.is_empty())
            && defs.iter().all(|(d, dcx)| self.funcs_complete(&d.value, dcx, seen))
            && aliases.iter().all(|al| self.anchor_complete(al, false, seen))
    }

    pub(super) fn funcs_of_val(&self, v: &Val, out: &mut Vec<(&'a FuncDef, Cx)>, seen: &mut HashSet<Anchor>) {
        match v {
            Val::Func { file, id, cx } => {
                if let Some(f) = self.api(file).and_then(|a| a.funcs.get(*id as usize)) {
                    out.push((f, cx.clone()));
                }
            }
            Val::Anchor(a) => {
                if !seen.insert(a.clone()) || !self.step() {
                    return;
                }
                // `CoreExports = exports['core']` then `CoreExports:getCore()`: the export.
                if let Base::Global { name, side, .. } = &a.base
                    && name == "exports"
                    && let [res, export] = a.path.as_slice()
                {
                    for (value, vcx) in self.export_values(res, export, *side) {
                        self.funcs_of_ref(&value, &vcx, out, seen);
                    }
                    return;
                }
                for (d, cx) in self.defs(a, false) {
                    self.funcs_of_ref(&d.value, &cx, out, seen);
                }
                for alias in self.aliases(a, false) {
                    self.funcs_of_val(&Val::Anchor(alias), out, seen);
                }
            }
            Val::Fun(..) => {}
        }
    }

    /// A computed write (`t[k] = v`) on the table or another name of it.
    pub(super) fn computed_write(&self, a: &Anchor, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) || !self.step() {
            return false;
        }
        self.defs(a, true).iter().any(|(d, _)| d.path.last().is_some_and(|n| n == "[]"))
            || self.aliases(a, false).iter().any(|al| self.computed_write(al, seen))
    }

    pub(super) fn members(&self, a: &Anchor, out: &mut Vec<Member>, seen: &mut HashSet<Anchor>) {
        self.members_on(a, None, out, seen);
    }

    /// `members`, for the side the walk started on: a class reached through a
    /// table (`---@class` above `t = {}` in a shared file) takes that side.
    pub(super) fn members_on(
        &self,
        a: &Anchor,
        asking: Option<FileSide>,
        out: &mut Vec<Member>,
        seen: &mut HashSet<Anchor>,
    ) {
        let asking = asking.or(match &a.base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. }
            | Base::Class { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        });
        let a = &match (&a.base, asking) {
            (Base::Class { name, res, side: FileSide::Shared | FileSide::Unknown }, Some(s)) => {
                Anchor { base: Base::Class { name: name.clone(), res: *res, side: s }, path: a.path.clone() }
            }
            _ => a.clone(),
        };
        if !seen.insert(a.clone()) || !self.step() || out.len() >= MAX_MEMBERS {
            return;
        }
        for (d, cx) in self.defs(a, true) {
            let Some(name) = d.path.last().filter(|n| *n != "[]") else { continue };
            let value = (d.value.clone(), cx.clone());
            match out.iter_mut().find(|m| m.name == *name) {
                Some(m) => {
                    m.values.push(value);
                    if m.doc.is_empty() {
                        m.doc = d.doc.clone();
                    }
                }
                None => out.push(Member {
                    name: name.clone(),
                    values: vec![value],
                    doc: d.doc.clone(),
                    location: Some((cx.file.clone(), d.offset)),
                }),
            }
        }
        // A database row: its columns.
        if let Base::Class { name, res, .. } = &a.base
            && a.path.is_empty()
            && let Some(fs) = self.row_fields(name, *res)
        {
            let cx = Cx { file: String::new(), res: *res, side: FileSide::Server };
            for (n, ty, desc) in fs {
                if !out.iter().any(|m| m.name == n) {
                    out.push(Member { name: n, values: vec![(Ref::Doc(ty), cx.clone())], doc: desc, location: None });
                }
            }
            return;
        }
        // A class: its `---@field`s, then its parents'.
        if let Base::Class { name, res, side } = &a.base
            && a.path.is_empty()
        {
            let defs = self.class_defs(name, *res);
            let cxs: Vec<Cx> = defs
                .iter()
                .map(|(_, file)| match file {
                    Some(f) => self.cx_of(f, *side),
                    None => Cx { file: String::new(), res: *res, side: *side },
                })
                .collect();
            // A class whose fields server files and client files declare apart
            // (a library's functions per side): only the asking side's.
            let other = split_side(
                *side,
                defs.iter().zip(&cxs).filter(|((d, _), _)| !d.fields.is_empty()).map(|(_, c)| c.side),
            );
            for ((def, file), cx) in defs.iter().zip(&cxs) {
                let file = *file;
                if other == Some(cx.side) {
                    continue;
                }
                for f in &def.fields {
                    let value = (Ref::Doc(f.ty.clone()), cx.clone());
                    match out.iter_mut().find(|m| m.name == f.name) {
                        Some(m) => {
                            m.values.push(value);
                            if m.doc.is_empty() {
                                m.doc = f.desc.clone();
                            }
                        }
                        None => out.push(Member {
                            name: f.name.clone(),
                            values: vec![value],
                            doc: f.desc.clone(),
                            location: file.map(|k| (k.to_string(), f.offset)),
                        }),
                    }
                }
                for p in &def.parents {
                    let parent =
                        Anchor { base: Base::Class { name: p.clone(), res: *res, side: *side }, path: Vec::new() };
                    self.members_on(&parent, asking, out, seen);
                }
            }
        }
        // Fields a system loads on first use (`lib.<module>`).
        if let Base::Global { name, side, .. } = &a.base
            && a.path.is_empty()
            && crate::plugin::hooked(name).next().is_some()
        {
            let files: Vec<&str> = self.anchor_files_in(a, true).into_iter().map(|(f, _)| f).collect();
            for p in crate::plugin::hooked(name) {
                for (module, file) in p.lazy_fields(self, *side, &files) {
                    if !out.iter().any(|m| m.name == module) {
                        let mut m = Member {
                            name: module.to_string(),
                            values: Vec::new(),
                            doc: String::new(),
                            location: Some((file.to_string(), 0)),
                        };
                        // `function lib.name()` in the module file gives the doc and value.
                        let sub = Anchor { base: a.base.clone(), path: vec![module.to_string()] };
                        if let Some((d, cx)) = self.defs(&sub, false).into_iter().next() {
                            m.values.push((d.value.clone(), cx.clone()));
                            m.doc = d.doc.clone();
                            m.location = Some((cx.file.clone(), d.offset));
                        }
                        out.push(m);
                    }
                }
            }
        }
        for alias in self.aliases(a, true) {
            self.members_on(&alias, asking, out, seen);
        }
        // What a system takes from its global's members.
        if let Base::Global { name, res, side } = &a.base
            && a.path.is_empty()
        {
            for p in crate::plugin::hooked(name) {
                p.filter_members(self, *res, *side, out);
            }
        }
    }
}
