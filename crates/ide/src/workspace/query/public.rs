//! The queries the language server and MCP tools ask: type views, API
//! items and members, exports, symbols and events.

use super::*;

impl Workspace {
    /// The name of the resource answering for `name`.
    pub(crate) fn provider_name(&self, name: &str) -> Option<String> {
        let q = Q::new(self, None);
        q.provider(name).map(|id| self.resources[id].name.clone())
    }

    /// The declared types a value has (`xPlayer`, `vector3`,
    /// `fun(id: number):xPlayer?`), as the editor shows them; empty when none
    /// is known.
    /// The database row type `r` holds in `file` (see `Q::row_type`); `r` a
    /// `Ref::Doc` of a row class name the file's own types give.
    pub(crate) fn row_type(&self, file: &Path, overlay: Option<&api::FileApi>, r: &Ref) -> Option<DocType> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        q.row_type(r, &cx)
    }

    pub fn type_views(&self, file: &Path, overlay: Option<&api::FileApi>, r: &Ref) -> Vec<String> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        let mut out = Vec::new();
        q.type_views(r, &cx, 0, &mut out);
        out
    }

    /// Runs `f` with a query over the workspace and the file's key and state.
    pub(crate) fn with_query<R>(&self, file: &Path, f: impl FnOnce(&Q<'_>, &str, &Cx) -> R) -> R {
        let (k, cx) = self.query_cx(file);
        f(&Q::new(self, None), &k, &cx)
    }

    /// `crate::assist::chain` of a callee, with `exports[GetCurrentResourceName()]`
    /// (`api::ExportsKey::Own`) read as the file's own resource.
    pub(super) fn callee_chain(
        &self,
        cx: &Cx,
        text: &str,
        names: &crate::Names,
        callee: &cfx_lua_syntax::SyntaxNode,
    ) -> Option<(Ref, Vec<String>)> {
        crate::assist::chain(text, names, callee).or_else(|| match api::exports_key(text, names, callee)? {
            api::ExportsKey::Own => {
                Some((Ref::Global("exports".to_string()), vec![self.resources[cx.res?].name.clone()]))
            }
            api::ExportsKey::Named(_) => None,
        })
    }

    pub(super) fn query_cx(&self, file: &Path) -> (String, Cx) {
        self.query_cx_as(file, None)
    }

    /// `query_cx`, read as a file of `side` when given (a branch of a shared
    /// file that runs on one side, `crate::branch`).
    pub(super) fn query_cx_as(&self, file: &Path, side: Option<FileSide>) -> (String, Cx) {
        let k = key(file);
        let q = Q::new(self, None);
        let mut cx = q.cx_of(&k, FileSide::Unknown);
        if let Some(s) = side {
            cx.side = s;
        }
        (k, cx)
    }

    /// The fields of `root.fields...` seen from a file. `root` is a `Ref` of the
    /// file (`Ref::Global`, `Ref::Local` by declaration index); `overlay` is the
    /// file's current summary when the stored one may be older.
    pub fn api_members(
        &self,
        file: &Path,
        overlay: Option<&api::FileApi>,
        root: &Ref,
        fields: &[String],
    ) -> Vec<ApiItem> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        let mut vals = Vec::new();
        let r = fields.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        q.resolve(&r, &cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                q.members(&a, &mut members, &mut seen);
            }
        }
        members.sort_by(|a, b| a.name.cmp(&b.name));
        members.iter().map(|m| q.item(m)).collect()
    }

    /// One field (`fields` not empty) or global, seen from a file.
    pub fn api_item(
        &self,
        file: &Path,
        overlay: Option<&api::FileApi>,
        root: &Ref,
        fields: &[String],
    ) -> Option<ApiItem> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        q.member_item(&cx, root, fields)
    }

    /// The exports of the resource answering for `resource`, seen from a file
    /// (its side picks which exports it can call). `None`: no such resource in
    /// the workspace.
    pub fn exports_of(&self, file: &Path, resource: &str) -> Option<Exports> {
        let (_, cx) = self.query_cx(file);
        self.exports_on(resource, cx.side)
    }

    /// One export, seen from a file (either side; `side` tells which).
    pub fn export_item(&self, file: &Path, resource: &str, name: &str) -> Option<ApiItem> {
        let q = Q::new(self, None);
        let raw = q.exports_raw(resource)?;
        let (_, members, sides, _) = &*raw;
        let (_, cx) = self.query_cx(file);
        let mut found: Vec<(&Member, FileSide)> =
            members.iter().zip(sides.iter().copied()).filter(|(m, _)| m.name == name).collect();
        found.sort_by_key(|(_, s)| !side_sees(cx.side, *s));
        let (m, s) = found.first()?;
        let mut item = q.item(m);
        item.side = *s;
        Some(item)
    }

    pub fn exports_on(&self, resource: &str, side: FileSide) -> Option<Exports> {
        let q = Q::new(self, None);
        let raw = q.exports_raw(resource)?;
        let (id, members, sides, complete) = &*raw;
        let mut out = Exports { resource: self.resources[*id].name.clone(), complete: *complete, ..Exports::default() };
        for (m, s) in members.iter().zip(sides) {
            let mut item = q.item(m);
            item.side = *s;
            if side_sees(side, *s) { out.items.push(item) } else { out.other_side.push(item) }
        }
        out.items.sort_by(|a, b| a.name.cmp(&b.name));
        out.other_side.sort_by(|a, b| a.name.cmp(&b.name));
        Some(out)
    }

    /// Resource names with exports (and the names they `provide`), for
    /// `exports.` completion.
    /// Every class, alias and enum name of the workspace.
    pub fn doc_type_names(&self) -> Vec<String> {
        self.classes.keys().chain(self.doc_names.keys()).cloned().collect()
    }

    /// Whether a file of the workspace declares the class.
    pub fn has_class(&self, name: &str) -> bool {
        self.classes.contains_key(name)
    }

    pub fn export_resources(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &self.resources {
            let has = r.files.iter().any(|f| {
                self.files.get(f).is_some_and(|e| {
                    !e.api.exports.is_empty() || !e.api.export_calls.is_empty() || !e.api.exports_from.is_empty()
                })
            }) || !r.manifest.client_exports.is_empty()
                || !r.manifest.server_exports.is_empty();
            if has {
                out.push(r.name.clone());
                out.extend(r.manifest.provides.iter().cloned());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Whether some file marks a definition with this name `---@deprecated`.
    pub fn has_deprecated(&self, name: &str) -> bool {
        self.deprecated.contains_key(name)
    }

    /// The members of a Lua expression evaluated at the end of a file
    /// (`QBCore.Functions`, `lib.callback`, `exports.qbx_core:GetCoreObject()`).
    /// `None`: the expression does not parse or resolves to nothing known.
    pub fn members_of_expression(&self, file: &Path, file_text: &str, expression: &str) -> Option<Vec<ApiItem>> {
        const NAME: &str = "__cfx_lua_ls_query";
        // An escrow file is never parsed: only the workspace answers.
        let file_text = if crate::is_escrow(file_text) { "" } else { file_text };
        let expression = expression.trim().trim_end_matches(['.', ':']);
        if expression.is_empty() || expression.contains('\n') {
            return None;
        }
        let text = format!("{file_text}\nlocal {NAME} = {expression}\n");
        let p = crate::parse(&text);
        if !p.errors().is_empty() && crate::parse(file_text).errors().len() != p.errors().len() {
            return None;
        }
        let n = crate::names(&p, &text);
        let decl = n.decls.iter().rposition(|d| d.name == NAME)?;
        let overlay = api::file_api(&p, &text, &n);
        let items = self.api_members(file, Some(&overlay), &Ref::Local(decl as u32), &[]);
        (!items.is_empty()).then_some(items)
    }

    /// For each of `globals` (names the file can read): the value as an item
    /// (its parameters or type) and its members, read in one parse of the file.
    pub fn globals_overview(
        &self,
        file: &Path,
        file_text: &str,
        globals: &[String],
    ) -> Vec<(Option<ApiItem>, Vec<ApiItem>)> {
        const NAME: &str = "__cfx_lua_ls_q";
        let file_text = if crate::is_escrow(file_text) { "" } else { file_text };
        // `local all = { G = G, ... }`: its members are the globals as items.
        let fields: Vec<String> = globals.iter().map(|g| format!("{g} = {g}")).collect();
        let mut text = format!("{file_text}\nlocal {NAME} = {{ {} }}\n", fields.join(", "));
        for (i, g) in globals.iter().enumerate() {
            text.push_str(&format!("local {NAME}{i} = {g}\n"));
        }
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let overlay = api::file_api(&p, &text, &n);
        let local = |name: &str| n.decls.iter().rposition(|d| d.name == name).map(|d| Ref::Local(d as u32));
        let mut items = local(NAME).map(|r| self.api_members(file, Some(&overlay), &r, &[])).unwrap_or_default();
        globals
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let item = items.iter().position(|it| it.name == *g).map(|at| items.swap_remove(at));
                let members = local(&format!("{NAME}{i}"))
                    .map(|r| self.api_members(file, Some(&overlay), &r, &[]))
                    .unwrap_or_default();
                (item, members)
            })
            .collect()
    }

    /// Globals, their fields, file-level local functions, exports and event
    /// handlers whose name matches `query` (fuzzy), best matches first.
    pub fn symbols(&self, query: &str, limit: usize) -> Vec<WsSymbol> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in self.files.values() {
            let api = &e.api;
            let res = e.resource.map(|id| self.resources[id].name.as_str()).unwrap_or("");
            for d in &api.defs {
                let (name, container) = match (&d.owner, d.path.split_last()) {
                    (Owner::Global(g), None) => (g.as_str(), String::new()),
                    (Owner::Global(g), Some((last, parent))) if parent.len() < 3 => (
                        last.as_str(),
                        std::iter::once(g.as_str())
                            .chain(parent.iter().map(String::as_str))
                            .collect::<Vec<_>>()
                            .join("."),
                    ),
                    _ => continue,
                };
                if !fuzzy(name, query) {
                    continue;
                }
                let kind = match (&d.value, d.path.is_empty()) {
                    (Ref::Func(_), _) => WsSymbolKind::Function,
                    (_, true) => WsSymbolKind::Variable,
                    (_, false) => WsSymbolKind::Field,
                };
                out.push(WsSymbol { name: name.to_string(), container, kind, path: e.path.clone(), offset: d.offset });
            }
            let exports = api
                .exports
                .iter()
                .map(|x| (&x.name, x.offset))
                .chain(api.export_calls.iter().map(|x| (&x.name, x.offset)));
            for (n, o) in exports {
                if fuzzy(n, query) {
                    out.push(WsSymbol {
                        name: n.clone(),
                        container: format!("exports.{res}"),
                        kind: WsSymbolKind::Export,
                        path: e.path.clone(),
                        offset: o + 1,
                    });
                }
            }
            for (n, o) in &api.events_handled {
                if fuzzy(n, query) {
                    out.push(WsSymbol {
                        name: n.clone(),
                        container: "event".into(),
                        kind: WsSymbolKind::Event,
                        path: e.path.clone(),
                        offset: o + 1,
                    });
                }
            }
        }
        let q = query.to_lowercase();
        out.sort_by_cached_key(|s| {
            let n = s.name.to_lowercase();
            (n != q, !n.starts_with(&q), !n.contains(&q), s.name.len(), s.name.clone(), s.path.clone(), s.offset)
        });
        out.truncate(limit);
        out
    }

    /// Every event name with the number of handlers and of triggers.
    pub fn event_names(&self) -> Vec<(String, usize, usize)> {
        let mut out: HashMap<&str, (usize, usize)> = HashMap::default();
        for e in self.files.values() {
            for (n, _) in &e.api.events_handled {
                out.entry(n).or_default().0 += 1;
            }
            for (n, _) in &e.api.events_triggered {
                out.entry(n).or_default().1 += 1;
            }
        }
        for e in self.resources.iter().flat_map(|r| &r.ts.events) {
            let c = out.entry(&e.name).or_default();
            if e.handler { c.0 += 1 } else { c.1 += 1 }
        }
        let mut v: Vec<(String, usize, usize)> = out.into_iter().map(|(n, (h, t))| (n.to_string(), h, t)).collect();
        v.sort();
        v
    }

    /// The `---@event` of a name: its file, where the name starts, and the
    /// declaration as written (`---@event x fun(a: T)`). None when
    /// no file or two files with different types declare it.
    pub fn event_declaration(&self, name: &str) -> Option<(PathBuf, u32, String)> {
        let mut found: Option<(PathBuf, u32, crate::luacats::FunType)> = None;
        for e in self.declaring.iter().filter_map(|f| self.files.get(f)) {
            for (_, f, at) in e.api.declared.events.iter().filter(|(n, ..)| n == name) {
                match &found {
                    Some((.., g)) if g != f => return None,
                    Some(_) => {}
                    None => found = Some((e.path.clone(), *at, f.clone())),
                }
            }
        }
        let (path, at, f) = found?;
        let sig = crate::luacats::view(&crate::luacats::DocType::Fun(Box::new(f)));
        Some((path, at, format!("---@event {name} {sig}")))
    }

    /// Where an event is registered (`true`) or triggered.
    pub fn event_sites(&self, name: &str) -> Vec<(PathBuf, u32, bool)> {
        let mut out = Vec::new();
        for e in self.files.values() {
            out.extend(e.api.events_handled.iter().filter(|(n, _)| n == name).map(|(_, o)| (e.path.clone(), *o, true)));
            out.extend(
                e.api.events_triggered.iter().filter(|(n, _)| n == name).map(|(_, o)| (e.path.clone(), *o, false)),
            );
        }
        out.extend(
            self.resources
                .iter()
                .flat_map(|r| &r.ts.events)
                .filter(|e| e.name == name)
                .map(|e| (e.file.clone(), e.offset, e.handler)),
        );
        out.sort();
        out
    }

    /// Event names the workspace registers or triggers, with where.
    pub fn events(&self) -> HashMap<String, Vec<(PathBuf, u32, bool)>> {
        let mut out: HashMap<String, Vec<(PathBuf, u32, bool)>> = HashMap::default();
        for e in self.files.values() {
            for (n, o) in &e.api.events_handled {
                out.entry(n.clone()).or_default().push((e.path.clone(), *o, true));
            }
            for (n, o) in &e.api.events_triggered {
                out.entry(n.clone()).or_default().push((e.path.clone(), *o, false));
            }
        }
        for e in self.resources.iter().flat_map(|r| &r.ts.events) {
            out.entry(e.name.clone()).or_default().push((e.file.clone(), e.offset, e.handler));
        }
        out
    }
}
