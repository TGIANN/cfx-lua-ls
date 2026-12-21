//! A reference to its definitions: the defs at a place, what a name
//! resolves to, the results a callback gets, and doc types bound by
//! `typeof`.

use super::*;

impl<'a> Q<'a> {
    /// The defs of the anchor itself or of its direct fields.
    pub(super) fn defs(&self, a: &Anchor, fields: bool) -> Vec<(&'a Def, Cx)> {
        self.defs_at(a, &a.path, fields)
    }

    /// The defs of `a.base` + `path` (a prefix of the anchor's path).
    pub(super) fn defs_at(&self, a: &Anchor, path: &[String], fields: bool) -> Vec<(&'a Def, Cx)> {
        let mut out = Vec::new();
        if let Base::Class { name, side: class_side, .. } = &a.base {
            let ok = |d: &Def| {
                if fields { d.path.len() == path.len() + 1 && d.path.starts_with(path) } else { d.path == path }
            };
            // A write of another file runs in that file's state: a read on one
            // side sees that side's files and the shared ones, a shared read
            // only the shared ones.
            let sees = |f: &str| match (class_side, self.entry(f).map(|e| e.side)) {
                (_, None | Some(FileSide::Shared | FileSide::Unknown)) => true,
                (FileSide::Client | FileSide::Server, Some(s)) => s == *class_side,
                _ => false,
            };
            for (file, cx) in self.anchor_files(a) {
                let Some(api) = self.api(file) else { continue };
                for (owner, _) in api.class_binds.iter().filter(|(_, c)| c == name) {
                    out.extend(api.defs_of(owner).iter().filter(|d| ok(d)).map(|d| (d, cx.clone())));
                    // The fields other files write on the table the class binds:
                    // the global's other files. Not the table itself: another
                    // file's `G = ...` is that file's value.
                    if path.is_empty() && !fields {
                        continue;
                    }
                    match owner {
                        Owner::Global(g) => {
                            // On the side the class is read on (a shared file's global is both sides'),
                            // in the files that write the global.
                            let side = if matches!(class_side, FileSide::Client | FileSide::Server) {
                                *class_side
                            } else {
                                cx.side
                            };
                            let owners = self.ws.global_owners.get(g.as_str());
                            let edited = self.overlay.map(|o| o.0);
                            for f in self.state_files(cx.res, side).iter().filter(|f| {
                                **f != file
                                    && (owners.is_some_and(|o| o.contains(**f)) || edited == Some(**f))
                                    && sees(f)
                            }) {
                                let Some(fapi) = self.api(f) else { continue };
                                let fcx = Cx { file: f.to_string(), res: cx.res, side };
                                out.extend(fapi.defs_of(owner).iter().filter(|d| ok(d)).map(|d| (d, fcx.clone())));
                            }
                        }
                        Owner::Local(_) | Owner::Table(_) => {}
                    }
                }
            }
            // A table two files bind the class to: its writes once.
            let mut seen = HashSet::default();
            out.retain(|(d, c)| seen.insert((c.file.clone(), d.offset)));
            return out;
        }
        let owner = match &a.base {
            Base::Class { .. } => unreachable!(),
            Base::Global { name, .. } => Owner::Global(name.clone()),
            Base::Local { decl, .. } => Owner::Local(*decl),
            Base::Table { id, .. } => Owner::Table(*id),
        };
        // A global read on one side: a shared file's write to it runs in that
        // side's state (`Core = CoreExports:getCore()` in a shared file).
        let side = match &a.base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        };
        for (file, mut cx) in self.anchor_files(a) {
            if let Some(s) = side
                && matches!(cx.side, FileSide::Shared | FileSide::Unknown)
            {
                cx.side = s;
            }
            let Some(api) = self.api(file) else { continue };
            for d in api.defs_of(&owner) {
                let ok =
                    if fields { d.path.len() == path.len() + 1 && d.path.starts_with(path) } else { d.path == path };
                if ok {
                    out.push((d, cx.clone()));
                }
            }
        }
        out
    }

    pub(super) fn resolve(&self, r: &Ref, cx: &Cx, out: &mut Vec<Val>) {
        let depth = self.nesting.get();
        if depth >= MAX_NESTING || !self.step() {
            return;
        }
        self.nesting.set(depth + 1);
        self.resolve_inner(r, cx, out);
        self.nesting.set(depth);
    }

    pub(super) fn resolve_inner(&self, r: &Ref, cx: &Cx, out: &mut Vec<Val>) {
        match r {
            Ref::Unknown => {}
            Ref::Global(n) => out.push(Val::Anchor(Anchor {
                base: Base::Global { res: cx.res, side: cx.side, name: n.clone() },
                path: Vec::new(),
            })),
            Ref::Local(d) => out.push(Val::Anchor(Anchor { base: self.local_base(cx, *d), path: Vec::new() })),
            Ref::Table(t) => {
                out.push(Val::Anchor(Anchor { base: Base::Table { file: cx.file.clone(), id: *t }, path: Vec::new() }))
            }
            Ref::Func(f) => out.push(Val::Func { file: cx.file.clone(), id: *f, cx: cx.clone() }),
            Ref::Field(object, name) => {
                let mut inner = Vec::new();
                self.resolve(object, cx, &mut inner);
                for v in inner {
                    if let Val::Anchor(mut a) = v
                        && a.path.len() < 16
                    {
                        a.path.push(name.clone());
                        out.push(Val::Anchor(a));
                    }
                }
            }
            Ref::Call(callee) => {
                let mut funcs = Vec::new();
                self.funcs_of_ref(callee, cx, &mut funcs, &mut HashSet::default());
                let found = !funcs.is_empty();
                for (f, mut fcx) in funcs {
                    // A function of a shared file runs in the caller's state.
                    if matches!(fcx.side, FileSide::Shared | FileSide::Unknown)
                        && matches!(cx.side, FileSide::Client | FileSide::Server)
                    {
                        fcx.side = cx.side;
                    }
                    if let Some(ret) = &f.ret {
                        self.resolve(ret, &fcx, out);
                    }
                }
                let docs = self.doc_funs(callee, cx);
                for (f, fcx) in &docs {
                    if let Some(r) = f.rets.first() {
                        self.resolve_doc(&r.ty, fcx, out);
                    }
                }
                // A library function (`GetEntityCoords`): its `---@return`.
                if !found
                    && docs.is_empty()
                    && let Ref::Global(name) = &**callee
                    && crate::library::function_for(name, self.ws.game_of(&cx.file), cx.side).is_some()
                    && let Some(ty) = crate::library::returns_for(name, self.ws.game_of(&cx.file), cx.side, || {
                        self.ws.bridge_of(&cx.file)
                    })
                    .into_iter()
                    .next()
                {
                    self.resolve_doc(&ty, cx, out);
                }
            }
            Ref::Method(object, m) => {
                self.resolve_inner(&Ref::Call(Box::new(Ref::Field(object.clone(), m.clone()))), cx, out);
                if self.returns_object(object, m, cx) {
                    self.resolve(object, cx, out);
                }
            }
            Ref::Doc(t) => self.resolve_doc(t, cx, out),
            Ref::Require(module) => {
                if let Some(file) = self.module(module, cx)
                    && let Some(ret) = self.api(file).and_then(|a| a.ret.as_ref())
                {
                    let mcx = Cx { file: file.to_string(), res: cx.res, side: cx.side };
                    self.resolve(ret, &mcx, out);
                }
            }
            Ref::Export(res, name) => {
                // An empty resource: the one the file runs in.
                let res = match (res.is_empty(), cx.res) {
                    (false, _) => res.as_str(),
                    (true, Some(id)) => self.ws.resources[id].name.as_str(),
                    (true, None) => return,
                };
                for (value, vcx) in self.export_values(res, name, cx.side) {
                    self.resolve(&value, &vcx, out);
                }
            }
            Ref::Callback(event) => self.callback_results(event, cx, out),
        }
    }

    /// What a callback waited for returns, for the type inference: the
    /// `---@return` types its handlers on the other side agree on, when every
    /// handler is a documented function of the caller's resource (not escrow).
    pub(crate) fn callback_returns(&self, cx: &Cx, event: &str) -> Option<Vec<DocType>> {
        let other = match cx.side {
            FileSide::Client => FileSide::Server,
            FileSide::Server => FileSide::Client,
            _ => return None,
        };
        let res = cx.res?;
        if self.ws.resources[res].escrow || self.ws.resources[res].manifest.dynamic {
            return None;
        }
        let mut rets: Option<Vec<DocType>> = None;
        for file in self.ws.event_handler_files.get(event)? {
            let hcx = self.cx_of(file, FileSide::Unknown);
            if !matches!(hcx.side, FileSide::Shared) && hcx.side != other {
                continue;
            }
            if hcx.res != Some(res) {
                return None;
            }
            let fapi = self.api(file)?;
            for (_, handler, _) in fapi.event_handlers.iter().filter(|(n, ..)| n == event) {
                let Ref::Func(id) = handler else { return None };
                let f = fapi.funcs.get(*id as usize)?;
                if f.returns.is_empty() || rets.as_ref().is_some_and(|r| *r != f.returns) {
                    return None;
                }
                rets = Some(f.returns.clone());
            }
        }
        rets
    }

    /// What the handlers of a callback on the other side return (a call from
    /// a client file gets the server's). Nothing while a resource named like
    /// the callback (`shop:buy`: `shop`) cannot be read: its own handler may
    /// be there.
    pub(super) fn callback_results(&self, event: &str, cx: &Cx, out: &mut Vec<Val>) {
        let other = match cx.side {
            FileSide::Client => FileSide::Server,
            FileSide::Server => FileSide::Client,
            _ => return,
        };
        let ws = self.ws;
        let owner = event.split(':').next().unwrap_or("");
        let unread = |id: usize| ws.resources[id].escrow || ws.resources[id].manifest.dynamic;
        if ws.resources.iter().enumerate().any(|(id, r)| unread(id) && r.name.eq_ignore_ascii_case(owner)) {
            return;
        }
        let files = ws.event_handler_files.get(event).into_iter().flatten();
        // A handler handing on something other than a table: not known.
        if files
            .clone()
            .filter_map(|f| self.api(f))
            .any(|a| a.callback_sent.iter().any(|(n, r)| n == event && *r == Ref::Unknown))
        {
            return;
        }
        for file in files {
            let hcx = self.cx_of(file, FileSide::Unknown);
            if !matches!(hcx.side, FileSide::Shared) && hcx.side != other {
                continue;
            }
            let Some(fapi) = self.api(file) else { continue };
            let hcx = Cx { side: other, ..hcx.clone() };
            for (_, handler, _) in fapi.event_handlers.iter().filter(|(n, ..)| n == event) {
                self.resolve(&Ref::Call(Box::new(handler.clone())), &hcx, out);
            }
            for (_, sent) in fapi.callback_sent.iter().filter(|(n, _)| n == event) {
                self.resolve(sent, &hcx, out);
            }
        }
    }

    /// The values a doc type stands for: class instances and function types.
    pub(super) fn resolve_doc(&self, t: &DocType, cx: &Cx, out: &mut Vec<Val>) {
        if !self.step() {
            return;
        }
        match t {
            DocType::Optional(inner) => self.resolve_doc(inner, cx, out),
            DocType::Union(parts) => {
                for p in parts {
                    self.resolve_doc(p, cx, out);
                }
            }
            DocType::Name(n) | DocType::Generic(n, _) => {
                if !builtin_type(n) && self.class_exists(n, cx.res) {
                    let base = Base::Class { name: n.clone(), res: cx.res, side: cx.side };
                    out.push(Val::Anchor(Anchor { base, path: Vec::new() }));
                } else if let Some(base) = self.typeof_bound(n, cx) {
                    out.push(Val::Anchor(Anchor { base, path: Vec::new() }));
                }
            }
            DocType::Fun(f) => out.push(Val::Fun(Rc::new((**f).clone()), cx.clone())),
            _ => {}
        }
    }

    /// The value `type name = typeof v` names, `v` of the file declaring
    /// it: the first of the resource's files, then of the resources it names.
    pub(super) fn typeof_bound(&self, name: &str, cx: &Cx) -> Option<Base> {
        let files = self.ws.alias_files.get(name)?;
        let homes: Vec<Option<usize>> = match cx.res {
            Some(r) => std::iter::once(r).chain(self.ws.related(r)).map(Some).collect(),
            None => vec![None],
        };
        for home in homes {
            for f in files {
                let Some(res) = self.ws.files.get(f).map(|e| e.resource) else { continue };
                if home.is_some() && res != home {
                    continue;
                }
                let Some((owner, _)) = self.api(f).and_then(|a| a.typeof_binds.iter().find(|(_, n)| n == name)) else {
                    continue;
                };
                return match owner {
                    Owner::Local(d) => Some(Base::Local { file: f.clone(), decl: *d, side: cx.side }),
                    Owner::Global(g) => Some(Base::Global { res, side: cx.side, name: g.clone() }),
                    _ => None,
                };
            }
        }
        None
    }
}
