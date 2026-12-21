//! Questions about loaded files: active plugins, a file's info, visible
//! aliases and classes, NUI callbacks, declarations, imports, globals and
//! SQL columns.

use super::*;

impl Workspace {
    /// The plugins in force.
    pub fn plugins(&self) -> &crate::plugin::Plugins {
        &self.plugins
    }

    /// Puts the built-in plugins and the user's JSON plugins (a label, the text)
    /// in force; returns what was wrong with the latter.
    pub fn set_plugins(&mut self, user: &[(String, String)]) -> Vec<String> {
        let (plugins, errors) = crate::plugin::Plugins::with_user(user);
        let lists = plugins.data.item_lists != self.plugins.data.item_lists;
        let pages = plugins.data.nui_pages != self.plugins.data.nui_pages;
        self.plugins = std::sync::Arc::new(plugins);
        self.load_order = Default::default();
        if lists {
            self.reread_user_lists();
        }
        if pages {
            self.reread_nui_pages();
        }
        errors
    }

    /// Whether a file of the workspace handles an event (`AddEventHandler`,
    /// `RegisterNetEvent` with a handler...).
    pub(crate) fn handles_event(&self, event: &str) -> bool {
        self.files.values().any(|e| e.api.events_handled.iter().any(|(e, _)| e == event))
    }

    /// The built-in plugins active for a file.
    pub fn active_plugins(&self, path: &Path) -> crate::plugin::Active {
        self.active_plugins_for(path, &self.info(path))
    }

    pub(crate) fn active_plugins_for(&self, path: &Path, info: &FileInfo) -> crate::plugin::Active {
        crate::plugins::ALL
            .iter()
            .enumerate()
            .filter(|(_, p)| p.active(self, path, info))
            .fold(crate::plugin::Active::default(), |a, (i, _)| a.with(i))
    }

    /// Whether the file's manifest loads an `@res/file` import for the file's side.
    pub(crate) fn loads_import(&self, path: &Path, entry: &str) -> bool {
        let Some(e) = self.files.get(&key(path)) else { return false };
        let Some(id) = e.resource else { return false };
        let r = &self.resources[id];
        r.manifest.loads_import(entry, r.manifest.side(&e.rel))
    }

    pub fn info(&self, path: &Path) -> FileInfo {
        let entry = self.files.get(&key(path));
        let Some((r, rel)) = entry.and_then(|e| Some((&self.resources[e.resource?], e.rel.as_str()))) else {
            return FileInfo {
                side: FileSide::Unknown,
                game: Game::Gta5,
                gta_builds: None,
                both_games: false,
                bridge: crate::manifest::NativeBridge::Old,
                resource: None,
                globals_unknown: false,
                manifest: is_manifest(path),
                loaded: true,
            };
        };
        let side = r.manifest.side(rel);
        let imports_unknown = self.imports(r, side).iter().any(|i| i.is_none());
        FileInfo {
            side,
            game: r.manifest.game(),
            gta_builds: r.manifest.gta_builds(),
            both_games: r.manifest.both_games(),
            bridge: self.bridge(r, rel),
            resource: Some(r.name.clone()),
            globals_unknown: r.escrow || r.manifest.dynamic || imports_unknown,
            manifest: is_manifest(path),
            loaded: is_manifest(path) || r.loader || r.manifest.loads(rel) || self.imported(&r.name, rel),
        }
    }

    /// Whether a type the file names may be declared where the index cannot
    /// read it: its own resource has escrow files, a dynamic manifest or an
    /// import outside the workspace, or a resource it depends on or imports from
    /// has escrow files (tgiann-core's classes live in its escrow files on some
    /// servers).
    pub(crate) fn doc_types_hidden(&self, path: &Path) -> bool {
        if self.info(path).globals_unknown {
            return true;
        }
        let Some(r) = self.files.get(&key(path)).and_then(|e| e.resource) else { return false };
        self.related(r).into_iter().any(|i| self.resources[i].escrow)
    }

    /// The `---@alias` / `---@enum` types the other files of a file's resource
    /// declare, then those of the resources its manifest names; the first of a
    /// name wins.
    pub(crate) fn visible_aliases(&self, path: &Path) -> Vec<(String, crate::luacats::DocType)> {
        let k = key(path);
        let Some(r) = self.files.get(&k).and_then(|e| e.resource) else { return Vec::new() };
        let mut out: Vec<(String, crate::luacats::DocType)> = Vec::new();
        for res in std::iter::once(r).chain(self.related(r)) {
            for f in self.resources[res].files.iter().filter(|f| **f != k) {
                let aliases = self.files.get(f).map(|e| e.api.aliases.clone()).unwrap_or_default();
                for (n, t) in aliases {
                    if !out.iter().any(|(o, _)| *o == n) {
                        out.push((n, t));
                    }
                }
            }
        }
        out
    }

    /// The `---@alias` types that the types `named` mention (what other
    /// resources' functions and values give the file: an export's
    /// `---@return Key|nil`) and `have` lacks, each from the one resource that
    /// declares it, with the aliases those name in turn. LuaLS sees every
    /// alias of the workspace; a name two resources declare is left out.
    pub(crate) fn far_aliases(
        &self,
        have: &[(String, crate::luacats::DocType)],
        calls: &[(String, Vec<crate::luacats::FunType>)],
        named: &[(String, crate::luacats::DocType)],
        classes: &[crate::api::ClassDef],
    ) -> Vec<(String, crate::luacats::DocType)> {
        let mut todo: Vec<String> = Vec::new();
        for f in calls.iter().flat_map(|(_, fs)| fs) {
            type_names(&crate::luacats::DocType::Fun(Box::new(f.clone())), &mut todo);
        }
        for (_, t) in named {
            type_names(t, &mut todo);
        }
        for c in classes {
            for f in &c.fields {
                type_names(&f.ty, &mut todo);
            }
        }
        let mut out: Vec<(String, crate::luacats::DocType)> = Vec::new();
        while let Some(name) = todo.pop() {
            if have.iter().chain(out.iter()).any(|(n, _)| *n == name) {
                continue;
            }
            let Some(files) = self.alias_files.get(&name) else { continue };
            let mut homes = files.iter().filter_map(|f| self.files.get(f).and_then(|e| e.resource));
            let Some(first) = homes.next() else { continue };
            if !homes.all(|r| r == first) {
                continue;
            }
            let Some(t) = files
                .iter()
                .find_map(|f| self.files.get(f)?.api.aliases.iter().find(|(n, _)| *n == name).map(|(_, t)| t.clone()))
            else {
                continue;
            };
            type_names(&t, &mut todo);
            out.push((name, t));
        }
        out
    }

    /// What the resource's NUI page calls back, as the handler's signature:
    /// `RegisterNUICallback('x', function(data, cb))` takes the data the page's
    /// requests for `x` send (an object literal's keys, or the data type they
    /// name; several requests, any of them) and a `cb` taking the reply they
    /// wait for, when every request that uses it names the same type; the
    /// page's `interface NuiCallbacks` wins over its requests. What the page
    /// does not say is `any`. From the requests only when every request of the
    /// page was read.
    pub(crate) fn nui_callbacks(&self, path: &Path) -> Vec<(String, crate::luacats::FunType)> {
        use crate::luacats::{DocType, FunParam, FunRet, FunType, Key, TableField};
        let Some(index) =
            self.files.get(&key(path)).and_then(|e| e.resource).and_then(|r| self.resources[r].nui.as_ref())
        else {
            return Vec::new();
        };
        let handler = |data: DocType, reply: DocType| {
            let cb = FunType {
                params: vec![FunParam { name: "reply".into(), ty: Some(reply), optional: true }],
                rets: Vec::new(),
                is_async: false,
            };
            FunType {
                params: vec![
                    FunParam { name: "data".into(), ty: Some(data), optional: false },
                    FunParam { name: "cb".into(), ty: Some(DocType::Fun(Box::new(cb))), optional: false },
                ],
                rets: vec![FunRet { ty: DocType::Name("any".into()), name: None, optional: true }],
                is_async: false,
            }
        };
        // The page's `NuiCallbacks` first: it says what each request sends.
        let mut out: Vec<(String, FunType)> =
            index.contract_callbacks.iter().map(|(n, (d, r))| (n.clone(), handler(d.clone(), r.clone()))).collect();
        if !index.calls_known {
            out.sort_by(|a, b| a.0.cmp(&b.0));
            return out;
        }
        let reply_at = index.page.as_ref().and_then(|p| p.reply);
        let any = || DocType::Name("any".into());
        out.extend(index.requests.iter().filter(|(name, _)| !index.contract_callbacks.contains_key(*name)).map(
            |(name, requests)| {
                let mut sent: Vec<DocType> = Vec::new();
                for r in requests {
                    let t = match (&r.sent, &r.data) {
                        (Some(t), _) => t.clone(),
                        (None, nui::Payload::Fields(f)) => DocType::Table(
                            f.iter()
                                .map(|(k, t)| TableField {
                                    key: Key::Name(k.clone()),
                                    ty: t.map_or_else(any, |t| DocType::Name(t.into())),
                                    optional: false,
                                })
                                .collect(),
                        ),
                        // No data: the page sends an empty object.
                        (None, nui::Payload::None) => DocType::Table(Vec::new()),
                        (None, nui::Payload::Unknown) => any(),
                    };
                    if !sent.contains(&t) {
                        sent.push(t);
                    }
                }
                let data = if sent.iter().any(|t| *t == any()) || sent.is_empty() {
                    any()
                } else if sent.len() == 1 {
                    sent.remove(0)
                } else {
                    DocType::Union(sent)
                };
                let used: Vec<&nui::Request> = requests.iter().filter(|r| r.used).collect();
                let replies: Vec<&DocType> =
                    used.iter().filter_map(|r| r.generics.get(usize::from(reply_at?)).and(r.reply.as_ref())).collect();
                let reply =
                    if !replies.is_empty() && replies.len() == used.len() && replies.iter().all(|t| *t == replies[0]) {
                        replies[0].clone()
                    } else {
                        any()
                    };
                (name.clone(), handler(data, reply))
            },
        ));
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The `declare` statements of the workspace, the file's own (`overlay`,
    /// its text as edited) first. A name declared twice with different types
    /// is left out: which one holds is not known.
    pub(crate) fn declared(&self, path: &Path, overlay: &FileApi) -> crate::api::Declared {
        let k = key(path);
        let resource = self.resource_of(path).map(|(i, _)| i);
        let all =
            std::iter::once((true, &overlay.declared)).chain(self.declaring.iter().filter(|f| **f != k).filter_map(
                |f| self.files.get(f).map(|e| (resource.is_some() && e.resource == resource, &e.api.declared)),
            ));
        let mut out = crate::api::Declared::default();
        let (mut events_off, mut states_off, mut exports_off, mut globals_off) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (own_resource, d) in all {
            // A global lives in its resource's Lua state.
            for (n, t, at) in d.globals.iter().filter(|_| own_resource) {
                match out.globals.iter().find(|(o, ..)| o == n) {
                    Some((_, u, _)) if u != t => globals_off.push(n.clone()),
                    Some(_) => {}
                    None => out.globals.push((n.clone(), t.clone(), *at)),
                }
            }
            for (n, f, at) in &d.events {
                match out.events.iter().find(|(o, ..)| o == n) {
                    Some((_, g, _)) if g != f => events_off.push(n.clone()),
                    Some(_) => {}
                    None => out.events.push((n.clone(), f.clone(), *at)),
                }
            }
            for (b, n, t) in &d.states {
                match out.states.iter().find(|(ob, o, _)| ob == b && o == n) {
                    Some((.., u)) if u != t => states_off.push((b.clone(), n.clone())),
                    Some(_) => {}
                    None => out.states.push((b.clone(), n.clone(), t.clone())),
                }
            }
            for (r, n, f) in &d.exports {
                match out.exports.iter().find(|(or, o, _)| or == r && o == n) {
                    Some((.., g)) if g != f => exports_off.push((r.clone(), n.clone())),
                    Some(_) => {}
                    None => out.exports.push((r.clone(), n.clone(), f.clone())),
                }
            }
        }
        out.conflicts = events_off.iter().map(|n| format!("event {n}")).collect();
        out.conflicts.extend(states_off.iter().map(|(b, n)| format!("state {b}.{n}")));
        out.conflicts.extend(exports_off.iter().map(|(r, n)| format!("export {r}.{n}")));
        out.conflicts.extend(globals_off.iter().map(|n| format!("global {n}")));
        out.globals.retain(|(n, ..)| !globals_off.contains(n));
        out.events.retain(|(n, ..)| !events_off.contains(n));
        out.states.retain(|(b, n, _)| !states_off.iter().any(|(ob, o)| ob == b && o == n));
        out.exports.retain(|(r, n, _)| !exports_off.iter().any(|(or, o)| or == r && o == n));
        if self.info(path).side != FileSide::Server {
            out.nui_callbacks = self.nui_callbacks(path);
        }
        out
    }

    /// The `---@class`es a file may use from the resource's files, then from the
    /// resources its manifest names: those its doc comments, `aliases` and the
    /// signatures of `calls` name, with the classes their fields and parents name in turn. A name
    /// belongs to the first resource declaring it, and its declarations there
    /// are merged (as in one file). The file's own classes win over these.
    pub(crate) fn visible_classes(
        &self,
        path: &Path,
        side: Option<FileSide>,
        text: &str,
        aliases: &[(String, crate::luacats::DocType)],
        calls: &[(String, Vec<crate::luacats::FunType>)],
        globals: &[(String, crate::luacats::DocType)],
    ) -> Vec<crate::api::ClassDef> {
        let k = key(path);
        let Some(r) = self.files.get(&k).and_then(|e| e.resource) else { return Vec::new() };
        // A client file never sees what a server file declares, and the other way round.
        let side = side.unwrap_or_else(|| self.files.get(&k).map_or(FileSide::Unknown, |e| e.side));
        let resources: Vec<usize> = std::iter::once(r).chain(self.related(r)).collect();
        let mut todo: Vec<String> = Vec::new();
        for line in text.lines().map(str::trim_start).filter(|l| l.starts_with("---")) {
            doc_words(line, &mut todo);
        }
        for (_, t) in aliases {
            type_names(t, &mut todo);
        }
        // The types other files' functions return may be classes of a resource
        // this one does not name (an export's): `far` lets those be read there.
        let mut far: Vec<String> = Vec::new();
        for f in calls.iter().flat_map(|(_, fs)| fs) {
            type_names(&crate::luacats::DocType::Fun(Box::new(f.clone())), &mut far);
        }
        for (_, t) in globals {
            type_names(t, &mut far);
        }
        let mut todo: Vec<(String, bool)> =
            todo.into_iter().map(|n| (n, false)).chain(far.into_iter().map(|n| (n, true))).collect();
        if todo.is_empty() {
            return Vec::new();
        }
        // Most doc words are prose: look up only names some file declares.
        let declared: HashSet<&str> = resources
            .iter()
            .flat_map(|&res| self.resources[res].files.iter())
            .filter_map(|f| self.files.get(f))
            .flat_map(|e| e.api.classes.iter().map(|c| c.name.as_str()))
            .collect();
        let mut seen: HashSet<String> = HashSet::default();
        let mut out: Vec<crate::api::ClassDef> = Vec::new();
        while let Some((name, far)) = todo.pop() {
            if seen.contains(&name) {
                continue;
            }
            // A class none of those declares, but one other resource alone does:
            // the type an export of that resource returns, and the types its
            // fields name. Not a doc word of the file (`---@type Shop` where only
            // an unrelated resource declares `Shop`).
            let near = declared.contains(name.as_str());
            // The resource's own declaration wins; else the resources it names
            // may each declare a part of it (a library's class, fields another
            // library adds), merged.
            let homes: Vec<usize> = if near {
                match self.class_in(r, &name, side) {
                    Some(_) => vec![r],
                    None => resources[1..]
                        .iter()
                        .copied()
                        .filter(|&res| self.class_in(res, &name, side).is_some())
                        .collect(),
                }
            } else if far {
                self.class_unique_home(&name).into_iter().collect()
            } else {
                Vec::new()
            };
            let c = homes.iter().filter_map(|&res| self.class_in(res, &name, side)).reduce(|mut have, c| {
                merge_class(&mut have, &c);
                have
            });
            let Some(c) = c else { continue };
            seen.insert(name);
            let far = far && !near;
            todo.extend(c.parents.iter().map(|p| (p.clone(), far)));
            let mut names = Vec::new();
            for f in &c.fields {
                type_names(&f.ty, &mut names);
            }
            for (key, value) in &c.indexes {
                type_names(key, &mut names);
                type_names(value, &mut names);
            }
            // The functions its files write on it (`local api = { f = function(): T end }`,
            // `function Api.f()`): what they take and return, which a call reads.
            for &res in &homes {
                self.written_member_type_names(res, &c.name, &mut names);
            }
            todo.extend(names.into_iter().map(|n| (n, far)));
            out.push(c);
        }
        out
    }

    /// The type names in the signatures of the functions a resource's files
    /// write on the values `---@class class` binds (a constructor field, a
    /// `function api.f()`, a named local function given as a field).
    pub(super) fn written_member_type_names(&self, res: usize, class: &str, out: &mut Vec<String>) {
        use crate::api::{Owner, Ref};
        for e in self.resources[res].files.iter().filter_map(|f| self.files.get(f)) {
            let api = &e.api;
            let func_of = |v: &Ref| match v {
                Ref::Func(i) => api.funcs.get(*i as usize),
                Ref::Local(d) => api.defs.iter().find_map(|x| match (&x.owner, x.path.is_empty(), &x.value) {
                    (Owner::Local(o), true, Ref::Func(i)) if o == d => api.funcs.get(*i as usize),
                    _ => None,
                }),
                _ => None,
            };
            for (owner, _) in api.class_binds.iter().filter(|(_, c)| c == class) {
                for f in
                    api.defs.iter().filter(|x| x.owner == *owner && x.path.len() == 1).filter_map(|x| func_of(&x.value))
                {
                    for t in f.param_types.iter().flatten().chain(&f.returns).chain(&f.inferred_ret) {
                        type_names(t, out);
                    }
                }
            }
        }
    }

    /// A resource's `---@class name`, its declarations in every file merged.
    /// The resource whose `---@class name` a file of resource `r` sees: its
    /// own, else the first resource its manifest names that declares it.
    pub(crate) fn class_home(&self, r: usize, name: &str) -> Option<usize> {
        std::iter::once(r).chain(self.related(r)).find(|&res| {
            self.resources[res]
                .files
                .iter()
                .any(|f| self.files.get(f).is_some_and(|e| e.api.classes.iter().any(|c| c.name == name)))
        })
    }

    /// The one resource whose files declare `---@class name`; None when none
    /// or several do.
    pub(super) fn class_unique_home(&self, name: &str) -> Option<usize> {
        let mut homes = self.classes.get(name)?.iter().filter_map(|f| self.files.get(f).and_then(|e| e.resource));
        let first = homes.next()?;
        homes.all(|r| r == first).then_some(first)
    }

    /// A resource's declaration of a class, merged across its files. A file on
    /// one side takes the declarations of the files it runs with when they
    /// declare the class (the same class often types each side's functions: a
    /// client file does not take a server file's fields), else every file's (a
    /// type one side declares and the other receives).
    pub(super) fn class_in(&self, res: usize, name: &str, side: FileSide) -> Option<crate::api::ClassDef> {
        let dynamic = self.resources[res].manifest.dynamic;
        let visible = |other: FileSide| match side {
            FileSide::Client => other != FileSide::Server,
            FileSide::Server => other != FileSide::Client,
            FileSide::Shared | FileSide::Unknown => true,
        };
        self.class_in_files(res, name, |e| dynamic || visible(e.side))
            .or_else(|| self.class_in_files(res, name, |_| true))
    }

    pub(super) fn class_in_files(
        &self,
        res: usize,
        name: &str,
        keep: impl Fn(&FileEntry) -> bool,
    ) -> Option<crate::api::ClassDef> {
        // The files declaring the name (`classes`), in the resource's order:
        // its declarations merge in that order.
        let files = &self.resources[res].files;
        let mut homes: Vec<(usize, &FileEntry)> = self
            .classes
            .get(name)?
            .iter()
            .filter_map(|f| {
                self.files
                    .get(f)
                    .filter(|e| e.resource == Some(res))
                    .and_then(|e| Some((files.iter().position(|g| g == f)?, e)))
            })
            .collect();
        homes.sort_by_key(|(at, _)| *at);
        let mut found: Option<crate::api::ClassDef> = None;
        for e in homes.into_iter().map(|(_, e)| e).filter(|e| keep(e)) {
            for c in e.api.classes.iter().filter(|c| c.name == name) {
                match found.as_mut() {
                    Some(have) => merge_class(have, c),
                    None => found = Some(c.clone()),
                }
            }
        }
        found
    }

    /// The resources a resource's manifest names: `dependency` entries and the
    /// resources of its `@res/file.lua` imports, in the workspace.
    pub(crate) fn related(&self, res: usize) -> Vec<usize> {
        let m = &self.resources[res].manifest;
        let imported = [&m.shared, &m.client, &m.server]
            .into_iter()
            .flatten()
            .filter_map(|p| p.strip_prefix('@'))
            .filter_map(|p| p.split('/').next());
        let mut out: Vec<usize> = Vec::new();
        for i in m
            .dependencies
            .iter()
            .map(String::as_str)
            .chain(imported)
            .filter_map(|n| self.by_name.get(&n.to_lowercase()).copied())
        {
            if i != res && !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }

    /// Whether a manifest imports the file (`@resource/rel`).
    pub(super) fn imported(&self, resource: &str, rel: &str) -> bool {
        self.importers(resource, rel).next().is_some()
    }

    /// The resources whose scripts list `rel` of `resource` as `@resource/rel`.
    pub(super) fn importers<'s>(&'s self, resource: &str, rel: &'s str) -> impl Iterator<Item = &'s Resource> + 's {
        let prefix = format!("@{}/", resource.to_lowercase());
        self.resources.iter().filter(move |r| {
            let m = &r.manifest;
            [&m.shared, &m.client, &m.server].into_iter().flatten().any(|p| {
                p.get(..prefix.len()).is_some_and(|h| h.eq_ignore_ascii_case(&prefix))
                    && p.get(prefix.len()..).is_some_and(|rest| !rest.is_empty() && crate::manifest::glob(rest, rel))
            })
        })
    }

    /// The game whose natives the file at `path` (a path or its `key`) calls.
    pub(crate) fn game_of(&self, path: &str) -> Game {
        self.files
            .get(&key(Path::new(path)))
            .and_then(|e| e.resource)
            .map_or(Game::Gta5, |r| self.resources[r].manifest.game())
    }

    /// `bridge` of the file at `path` (a path or its `key`).
    pub(crate) fn bridge_of(&self, path: &str) -> crate::manifest::NativeBridge {
        match self.files.get(&key(Path::new(path))).and_then(|e| Some((&self.resources[e.resource?], e.rel.as_str()))) {
            Some((r, rel)) => self.bridge(r, rel),
            None => crate::manifest::NativeBridge::Old,
        }
    }

    /// How the natives a file calls reach Lua: by the manifests that load it,
    /// its own and those importing it (`@res/file`), each running it in its
    /// own Lua state. A file no script list of its own names (a `files {}`
    /// module, ox_lib's `imports/`) runs in whatever resource loads it: either
    /// bridge, unless importers name it.
    pub(super) fn bridge(&self, r: &Resource, rel: &str) -> crate::manifest::NativeBridge {
        use crate::manifest::NativeBridge;
        let mut modes: Vec<bool> = self.importers(&r.name, rel).map(|o| o.manifest.oal).collect();
        if r.manifest.dynamic || r.manifest.side(rel) != crate::manifest::FileSide::Unknown {
            modes.push(r.manifest.oal);
        }
        if modes.is_empty() {
            return NativeBridge::Both;
        }
        match (modes.iter().all(|m| *m), modes.iter().any(|m| *m)) {
            (true, _) => NativeBridge::Typed,
            (false, false) => NativeBridge::Old,
            (false, true) => NativeBridge::Both,
        }
    }

    /// The manifest's `@res/file` entries for a side: the globals each one
    /// defines, `None` when it is neither in the workspace nor a known file.
    pub(super) fn imports(&self, r: &Resource, side: FileSide) -> Vec<Option<HashSet<String>>> {
        let m = &r.manifest;
        let lists: Vec<&Vec<String>> = match side {
            FileSide::Client => vec![&m.shared, &m.client],
            FileSide::Server => vec![&m.shared, &m.server],
            _ => vec![&m.shared, &m.client, &m.server],
        };
        lists
            .into_iter()
            .flatten()
            .filter(|p| p.starts_with('@'))
            .map(|p| {
                let lower = p.to_lowercase();
                // What the plugins know a file defines, added to what the workspace's
                // copy shows (and used alone when the resource is not here).
                let known: Option<HashSet<String>> = self.plugins.data.imports.get(&lower).cloned();
                let found = match (known, self.import_globals(p)) {
                    (Some(mut k), Some(w)) => {
                        k.extend(w);
                        Some(k)
                    }
                    (k, w) => k.or(w),
                };
                let startup = self.startup_globals(p, side);
                match found {
                    Some(mut k) => {
                        k.extend(startup);
                        Some(k)
                    }
                    None if !startup.is_empty() => Some(startup),
                    None => None,
                }
            })
            .collect()
    }

    /// The globals the files an `@res/file` entry runs at start on `side`
    /// define (`Plugin::init_runs`: ox_lib's `Class`, the tgiann-lib admin
    /// lib's modules), for the workspace's copy of the resource.
    pub(super) fn startup_globals(&self, entry: &str, side: FileSide) -> HashSet<String> {
        let mut out = HashSet::default();
        let Some((res, file)) = entry[1..].split_once('/') else { return out };
        let Some(&id) = self.by_name.get(&res.to_lowercase()) else { return out };
        let rr = &self.resources[id];
        for path in crate::plugins::ALL.iter().flat_map(|p| p.init_runs(&rr.root, file, side)) {
            if let Some(e) = self.listed_file(&rr.root.join(path)).filter(|e| !e.escrow) {
                out.extend(e.globals.iter().cloned());
            }
        }
        out
    }

    /// `Plugin::init_defers`: the globals only the files an `@res/file` entry
    /// runs later define, with the global function whose call runs them.
    pub(crate) fn deferred_globals(&self, entry: &str, side: FileSide) -> Vec<(&'static str, HashSet<String>)> {
        let mut out = Vec::new();
        let Some((res, file)) = entry[1..].split_once('/') else { return out };
        let Some(&id) = self.by_name.get(&res.to_lowercase()) else { return out };
        let rr = &self.resources[id];
        let globals = |path: &str| {
            self.listed_file(&rr.root.join(path)).filter(|e| !e.escrow).map(|e| e.globals.clone()).unwrap_or_default()
        };
        for p in crate::plugins::ALL {
            let Some((call, later)) = p.init_defers(&rr.root, file, side) else { continue };
            let mut now = self.import_globals(entry).unwrap_or_default();
            for path in p.init_runs(&rr.root, file, side).iter().filter(|x| !later.contains(x)) {
                now.extend(globals(path));
            }
            let only: HashSet<String> = later.iter().flat_map(|x| globals(x)).filter(|g| !now.contains(g)).collect();
            if !only.is_empty() {
                out.push((call, only));
            }
        }
        out
    }

    /// The globals of the workspace's copy of an `@res/file` entry; `None` when it
    /// is missing or escrow (its globals cannot be read).
    pub(super) fn import_globals(&self, entry: &str) -> Option<HashSet<String>> {
        let (res, file) = entry[1..].split_once('/')?;
        let id = *self.by_name.get(&res.to_lowercase())?;
        let rr = &self.resources[id];
        if file.contains('*') {
            // A glob over another resource: every matching file.
            let mut all = HashSet::default();
            for f in &rr.files {
                if let Some(e) = self.files.get(f)
                    && crate::manifest::glob(file, &e.rel)
                {
                    if e.escrow {
                        return None;
                    }
                    all.extend(e.globals.iter().cloned());
                }
            }
            return Some(all);
        }
        self.listed_file(&rr.root.join(file)).filter(|e| !e.escrow).map(|e| e.globals.clone())
    }

    /// The file a manifest path names.
    pub(super) fn listed_file(&self, path: &Path) -> Option<&FileEntry> {
        self.files.get(&key(path))
    }

    /// Whether another file the file can see defines the global.
    pub fn defined_elsewhere(&self, path: &Path, name: &str) -> bool {
        self.in_other_files(path, |e| e.globals.contains(name)).unwrap_or(false) || self.import_defines(path, name)
    }

    /// Whether another file that shares the file's Lua state reads the global (a
    /// lowercase global used across files is meant to be global). Escrow files can
    /// read anything, so a resource with them counts as using every global.
    pub fn used_elsewhere(&self, path: &Path, name: &str) -> bool {
        let escrow = self.files.get(&key(path)).and_then(|e| e.resource).is_some_and(|id| self.resources[id].escrow);
        escrow || self.in_other_files(path, |e| e.uses.contains(name)).unwrap_or(false)
    }

    /// The columns the workspace's `.sql` files give a table: the resource's
    /// own file first, then by file, the same pick each time.
    pub(crate) fn sql_columns(&self, table: &str, res: Option<usize>) -> Option<&[crate::sql_schema::Column]> {
        let mut found = self
            .sql_tables
            .iter()
            .filter_map(|(k, (r, ts))| ts.iter().find(|(t, _)| *t == table).map(|(_, cs)| (Some(*r) != res, k, cs)))
            .collect::<Vec<_>>();
        found.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        found.first().map(|(_, _, cs)| cs.as_slice())
    }

    /// Every column name a `.sql` file of the workspace gives `table`: each
    /// `CREATE TABLE` of it and each `ALTER TABLE ... ADD`.
    pub(crate) fn sql_column_names(&self, table: &str) -> Vec<&str> {
        let altered = format!("{}{table}", crate::sql_schema::ALTERED);
        self.sql_tables
            .values()
            .flat_map(|(_, ts)| ts.iter())
            .filter(|(t, _)| *t == table || *t == altered)
            .flat_map(|(_, cs)| cs.iter().map(|c| c.name.as_str()))
            .collect()
    }

    /// The type a file's database driver gives a column (see `sql_columns`);
    /// none for a table or column no `.sql` file declares.
    pub(crate) fn sql_column(&self, path: &Path, table: &str, column: &str) -> Option<crate::luacats::DocType> {
        let res = self.files.get(&key(path)).and_then(|e| e.resource);
        self.sql_columns(table, res)?.iter().find(|c| c.name.eq_ignore_ascii_case(column)).map(|c| c.ty.clone())
    }

    /// The file defining a global, relative to the resource, when only files no
    /// script list loads define it for a file the manifest does load (a dynamic
    /// manifest, an import or a `---@meta` file that defines it gives `None`).
    pub fn unloaded_definer(&self, path: &Path, name: &str) -> Option<String> {
        let k = key(path);
        let entry = self.files.get(&k)?;
        let r = &self.resources[entry.resource?];
        if r.manifest.dynamic || entry.side == FileSide::Unknown || self.import_defines(path, name) {
            return None;
        }
        let mut unloaded = None;
        let mut runs_own = false;
        for f in &r.files {
            let Some(e) = self.files.get(f) else { continue };
            // the asking file may be the one that loads it
            if e.side != FileSide::Unknown
                && e.runs_from
                    .as_ref()
                    .is_some_and(|from| from.is_empty() || from.iter().any(|n| n.eq_ignore_ascii_case(&r.name)))
            {
                runs_own = true;
            }
            if *f == k || !e.globals.contains(name) {
                continue;
            }
            // A `---@meta` file declares what something else sets.
            if e.meta {
                return None;
            }
            match e.side {
                FileSide::Unknown => unloaded = unloaded.or_else(|| Some(e.rel.clone())),
                // a loaded file defines it on the asking file's side
                s if s == FileSide::Shared || entry.side == FileSide::Shared || s == entry.side => return None,
                _ => {}
            }
        }
        // A loaded file that runs the resource's own code at run time may load it.
        if runs_own { None } else { unloaded }
    }

    pub(super) fn import_defines(&self, path: &Path, name: &str) -> bool {
        let Some(entry) = self.files.get(&key(path)) else { return false };
        let Some(id) = entry.resource else { return false };
        let r = &self.resources[id];
        self.imports(r, entry.side).iter().flatten().any(|g| g.contains(name))
    }

    /// Whether a file sharing a Lua state with the file (same resource and side,
    /// shared files on both; loose files outside resources with each other)
    /// matches. `None` for an unknown file.
    pub(super) fn in_other_files(&self, path: &Path, pred: impl Fn(&FileEntry) -> bool) -> Option<bool> {
        let k = key(path);
        let entry = self.files.get(&k)?;
        let Some(id) = entry.resource else {
            return Some(self.files.iter().any(|(fk, e)| e.resource.is_none() && *fk != k && pred(e)));
        };
        let r = &self.resources[id];
        let side = entry.side;
        let visible = |other: FileSide| match side {
            FileSide::Client => matches!(other, FileSide::Client | FileSide::Shared | FileSide::Unknown),
            FileSide::Server => matches!(other, FileSide::Server | FileSide::Shared | FileSide::Unknown),
            FileSide::Shared | FileSide::Unknown => true,
        };
        Some(
            r.files.iter().any(|f| {
                *f != k && self.files.get(f).is_some_and(|e| pred(e) && (r.manifest.dynamic || visible(e.side)))
            }),
        )
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Every known Lua file that is not escrow, for `check`.
    pub fn lua_files(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.files.values().filter(|e| !e.escrow).map(|e| e.path.clone()).collect();
        out.sort();
        out
    }

    /// The resource folder and manifest of a file, for tools that describe it.
    pub fn resource(&self, path: &Path) -> Option<(&Path, &str, &Manifest)> {
        let r = &self.resources[self.files.get(&key(path))?.resource?];
        Some((&r.root, &r.name, &r.manifest))
    }

    /// Whether a file registers exports under names it computes, or through a
    /// function that does.
    pub fn computed_exports(&self, path: &Path) -> bool {
        self.files.get(&key(path)).is_some_and(|e| e.api.dynamic_exports || !e.api.dynamic_export_calls.is_empty())
    }

    /// The globals a file defines.
    pub fn globals_of(&self, path: &Path) -> Vec<String> {
        let mut g: Vec<String> =
            self.files.get(&key(path)).map(|e| e.globals.iter().cloned().collect()).unwrap_or_default();
        g.sort();
        g
    }

    /// The resources the workspace's manifests import (`@ox_lib/init.lua`) or
    /// depend on (`dependencies`) that it does not hold, lower case. Server
    /// constraints such as `/onesync` are not resources.
    pub fn missing_imports(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &self.resources {
            let m = &r.manifest;
            let imports = m
                .client
                .iter()
                .chain(&m.server)
                .chain(&m.shared)
                .filter_map(|s| s.strip_prefix('@')?.split('/').next());
            for name in imports.chain(m.dependencies.iter().map(String::as_str)) {
                let name = name.trim().to_lowercase();
                if name.is_empty() || name.starts_with('/') || self.by_name.contains_key(&name) || out.contains(&name) {
                    continue;
                }
                out.push(name);
            }
        }
        out
    }

    pub fn resource_count(&self) -> usize {
        self.resources.len()
    }
}
