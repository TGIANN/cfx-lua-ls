//! Loading and keeping the workspace up to date: scanning folders, adding,
//! updating and removing files and resources, stream files, refresh and
//! cancellation.

use super::*;

impl Workspace {
    /// Reads every resource and Lua file under the folders.
    pub fn scan(folders: &[PathBuf]) -> Workspace {
        Workspace::scan_with(folders, &[])
    }

    /// [`Workspace::scan`], then the resources under `library` (LuaLS's
    /// `Lua.workspace.library`, such as a copy of ox_lib or tgiann-core next to a
    /// single opened resource) that no workspace resource shares a name with: the
    /// workspace's own copy wins and the library one is not read, so it neither
    /// shadows it nor makes the name a duplicate. Lua files outside a library
    /// resource are left out.
    pub fn scan_with(folders: &[PathBuf], library: &[PathBuf]) -> Workspace {
        crate::plugins::forget_text(None);
        let mut ws = Workspace { folders: folders.to_vec(), ..Workspace::default() };
        let (mut manifests, mut lua, mut sql, mut pages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for f in folders {
            walk(f, &mut manifests, &mut lua, &mut sql, &mut pages);
        }
        ws.page_configs = pages.par_iter().filter_map(|p| nui::read_page_config(p)).collect();
        ws.add(manifests, lua, sql);
        ws.add_library(library);
        ws
    }

    /// Reads the resources under `library` as [`Workspace::scan_with`] does, into
    /// a workspace already scanned.
    pub fn add_library(&mut self, library: &[PathBuf]) {
        self.library.extend(library.iter().cloned());
        let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
        for f in library {
            walk(f, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
        }
        let mut roots: Vec<PathBuf> = manifests
            .iter()
            .filter_map(|m| m.parent())
            .filter(|r| r.file_name().is_some_and(|n| !self.by_name.contains_key(&n.to_string_lossy().to_lowercase())))
            .map(Path::to_path_buf)
            .collect();
        roots.dedup();
        manifests.retain(|m| m.parent().is_some_and(|r| roots.iter().any(|k| k == r)));
        lua.retain(|p| roots.iter().any(|r| p.starts_with(r)));
        sql.retain(|p| roots.iter().any(|r| p.starts_with(r)));
        self.add(manifests, lua, sql);
    }

    /// Resources of the workspace's own folders, library ones left out.
    pub fn own_resource_count(&self) -> usize {
        self.resources.iter().filter(|r| !self.library.iter().any(|l| r.root.starts_with(l))).count()
    }

    pub(super) fn add(&mut self, manifests: Vec<PathBuf>, lua: Vec<PathBuf>, sql: Vec<PathBuf>) {
        let first_new = self.resources.len();
        // Resources: when two manifests nest, the deepest folder owns a file.
        let pages = self.plugins.data.nui_pages.clone();
        let configs = self.page_configs.clone();
        let parsed: Vec<(PathBuf, Manifest, ts::TsIndex, Option<nui::NuiIndex>)> = manifests
            .par_iter()
            .filter_map(|m| {
                let text = std::fs::read_to_string(m).ok()?;
                let parse = crate::parse(&text);
                let root = m.parent()?.to_path_buf();
                let typescript = root.join("tsconfig.json").is_file() || root.join("package.json").is_file();
                let ts = if typescript { ts::index(&root) } else { ts::TsIndex::default() };
                let manifest = Manifest::parse_file(m, &parse, &text);
                let nui = nui_of(&root, &manifest, &pages, &configs);
                Some((root, manifest, ts, nui))
            })
            .collect();
        for (root, manifest, ts, nui) in parsed {
            let k = key(&root);
            if self.by_root.contains_key(&k) {
                // `fxmanifest.lua` wins over `__resource.lua`; keep the first.
                continue;
            }
            // `check .` from inside a resource: the folder's own name.
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .or_else(|| root.canonicalize().ok()?.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let id = self.resources.len();
            let Foreign { exports: js_exports, foreign, state_keys: js_state_keys, names: js_names } =
                foreign_scripts(&root, &manifest);
            self.ts_events.extend(ts.events.iter().map(|e| e.name.clone()));
            self.resources.push(Resource {
                root,
                name: name.clone(),
                manifest,
                escrow: false,
                loader: false,
                files: Vec::new(),
                js_exports,
                foreign,
                js_state_keys,
                js_names,
                ts,
                nui,
            });
            self.by_root.insert(k, id);
            if self.by_name.contains_key(&name.to_lowercase()) {
                self.duplicate_names.insert(name.to_lowercase());
            }
            self.by_name.entry(name.to_lowercase()).or_insert(id);
        }
        let summaries: Vec<(PathBuf, Summary)> = lua
            .par_iter()
            .filter_map(|p| {
                let bytes = std::fs::read(p).ok()?;
                Some((p.clone(), summarize(&String::from_utf8_lossy(&bytes))))
            })
            .collect();
        for (path, s) in summaries {
            self.insert(&path, s);
        }
        let ids: Vec<usize> = (first_new..self.resources.len()).filter(|&id| !self.nested(id)).collect();
        let streams: Vec<(usize, StreamHits)> = ids
            .par_iter()
            .copied()
            .map(|id| {
                let mut out = Vec::new();
                for d in STREAM_DIRS {
                    stream_walk(&self.resources[id].root.join(d), d, &mut out);
                }
                (id, out)
            })
            .collect();
        for (resource, files) in streams {
            for (stem, ty, rel) in files {
                self.stream.entry(stem).or_default().push(StreamFile { resource, ty, rel: rel.into() });
            }
        }
        self.read_item_files(&ids, &sql);
        self.read_sql_tables(&ids, &sql);
    }

    /// Reads every resource's stream folders again (the MCP server, which has
    /// no file watcher, before it answers about stream files).
    pub fn reindex_stream(&mut self) {
        let ids: Vec<usize> = (0..self.resources.len()).filter(|&id| !self.nested(id)).collect();
        let streams: Vec<(usize, StreamHits)> = ids
            .into_par_iter()
            .map(|id| {
                let mut out = Vec::new();
                for d in STREAM_DIRS {
                    stream_walk(&self.resources[id].root.join(d), d, &mut out);
                }
                (id, out)
            })
            .collect();
        self.stream.clear();
        for (resource, files) in streams {
            for (stem, ty, rel) in files {
                self.stream.entry(stem).or_default().push(StreamFile { resource, ty, rel: rel.into() });
            }
        }
    }

    /// A model or animation file created (`exists`) or deleted under a
    /// resource's stream folder; `true` when the index changed.
    pub fn update_stream(&mut self, path: &Path, exists: bool) -> bool {
        let Some(ty @ (AssetType::Ydr | AssetType::Yft | AssetType::Ycd)) = AssetType::from_path(path) else {
            return false;
        };
        let Some((resource, rel)) = self.resource_of(path) else { return false };
        if !STREAM_DIRS.iter().any(|d| rel.strip_prefix(d).is_some_and(|r| r.starts_with('/'))) || self.nested(resource)
        {
            return false;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s).to_ascii_lowercase();
        if ty == AssetType::Yft && stem.ends_with("_hi") {
            return false;
        }
        let files = self.stream.entry(stem.clone()).or_default();
        let at = files.iter().position(|f| f.resource == resource && *f.rel == *rel);
        let changed = match (at, exists) {
            (None, true) => {
                files.push(StreamFile { resource, ty, rel: rel.into() });
                true
            }
            (Some(i), false) => {
                files.swap_remove(i);
                true
            }
            _ => false,
        };
        if files.is_empty() {
            self.stream.remove(&stem);
        }
        changed
    }

    /// The stream files named `name` (no extension, any case): path, resource
    /// name and type.
    pub fn stream_files(&self, name: &str) -> Vec<(PathBuf, &str, AssetType)> {
        let Some(files) = self.stream.get(&name.to_ascii_lowercase()) else { return Vec::new() };
        stream_shown(files)
            .map(|f| {
                let r = &self.resources[f.resource];
                (r.root.join(&*f.rel), r.name.as_str(), f.ty)
            })
            .collect()
    }

    /// Names of streamed models (`.ydr` / `.yft`) or, with `dicts`, animation
    /// dictionaries (`.ycd`), with the number of files.
    pub fn stream_names(&self, dicts: bool) -> Vec<(&str, usize)> {
        self.stream
            .iter()
            .filter_map(|(n, files)| {
                let count = stream_shown(files).filter(|f| (f.ty == AssetType::Ycd) == dicts).count();
                (count > 0).then_some((n.as_str(), count))
            })
            .collect()
    }

    /// Name and folder of every resource FiveM can start: not one inside
    /// another resource's folder (the server does not look there, so its
    /// `stream/` is not streamed either).
    /// Each resource (nested ones aside) with its `data_file` entries.
    pub fn resource_data_files(&self) -> impl Iterator<Item = (&str, &Path, &[(String, String)])> {
        (0..self.resources.len()).filter(|&id| !self.nested(id)).map(|id| {
            let r = &self.resources[id];
            (r.name.as_str(), r.root.as_path(), r.manifest.data_files.as_slice())
        })
    }

    pub fn resource_roots(&self) -> impl Iterator<Item = (&str, &Path)> {
        (0..self.resources.len())
            .filter(|&id| !self.nested(id))
            .map(|id| (self.resources[id].name.as_str(), self.resources[id].root.as_path()))
    }

    pub(super) fn nested(&self, id: usize) -> bool {
        self.resources[id].root.ancestors().skip(1).any(|d| self.by_root.contains_key(&key(d)))
    }

    pub(super) fn resource_of(&self, path: &Path) -> Option<(usize, String)> {
        let mut dir = path.parent();
        while let Some(d) = dir {
            if let Some(&id) = self.by_root.get(&key(d)) {
                let rel = path.strip_prefix(&self.resources[id].root).ok()?.to_string_lossy().replace('\\', "/");
                return Some((id, rel));
            }
            dir = d.parent();
        }
        None
    }

    /// The summary of a file's text as the editor holds it
    /// (`api::file_api_full`), kept for the next request on the same text:
    /// completion, hover, signature help and definition at one position each
    /// read it.
    pub(crate) fn file_overlay(
        &self,
        file: &Path,
        parse: &Parse,
        text: &str,
        names: &Names,
    ) -> std::sync::Arc<FileApi> {
        if let Some((p, t, api)) = &*self.overlay.lock().unwrap()
            && p == file
            && **t == *text
        {
            return api.clone();
        }
        let api = std::sync::Arc::new(crate::api::file_api_full(parse, text, names));
        *self.overlay.lock().unwrap() = Some((file.to_path_buf(), std::sync::Arc::from(text), api.clone()));
        api
    }

    pub(super) fn insert(&mut self, path: &Path, s: Summary) {
        let Summary { globals, uses, escrow, loader, runs_from, api, facts, items, load, meta } = s;
        self.load_order = Default::default();
        let k = key(path);
        let old = self.files.remove(&k);
        if let Some(old) = &old {
            self.forget(&k, &old.api);
        } else {
            self.load_positions = Default::default();
        }
        // A file known already keeps its path as the disk gave it: an editor
        // may name it in another case on Windows (`UTILS.lua`), and the
        // name is what the manifest matches.
        let disk = old.as_ref().map(|o| o.path.clone());
        let path = disk.as_deref().unwrap_or(path);
        // Item lists are plugin item facts.
        if old.map_or(items != items::Facts::default() || facts.has_items(), |o| {
            o.items != items || !o.facts.same_items(&facts)
        }) {
            self.item_index = Default::default();
        }
        for n in api.classes.iter().map(|c| &c.name).chain(api.class_binds.iter().map(|(_, c)| c)) {
            let files = self.classes.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for (n, _) in &api.aliases {
            let files = self.alias_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in api.global_owners() {
            self.global_owners.entry(n.to_string()).or_default().insert(k.clone());
        }
        for (n, ..) in &api.event_handlers {
            let files = self.event_handler_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        if !api.declared.is_empty() && !self.declaring.contains(&k) {
            self.declaring.push(k.clone());
        }
        for n in &api.state_keys {
            let files = self.state_key_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in &api.sql_columns {
            let files = self.sql_column_files.entry(n.clone()).or_default();
            if !files.contains(&k) {
                files.push(k.clone());
            }
        }
        for n in api.deprecated_names() {
            *self.deprecated.entry(n.to_string()).or_insert(0) += 1;
        }
        for n in &api.name_strings {
            *self.name_strings.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.doc_names {
            *self.doc_names.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.export_events {
            *self.export_events.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.server_bound {
            *self.server_bound.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.fired_locally {
            *self.fired_locally.entry(n.clone()).or_insert(0) += 1;
        }
        for n in &api.event_strings {
            *self.event_strings.entry(n.clone()).or_insert(0) += 1;
        }
        let (resource, rel) = match self.resource_of(path) {
            Some((id, rel)) => (Some(id), rel),
            None => (None, String::new()),
        };
        let mut side = FileSide::Unknown;
        if let Some(id) = resource {
            let r = &mut self.resources[id];
            r.escrow |= escrow;
            r.loader |= loader;
            if !r.files.contains(&k) {
                r.files.push(k.clone());
            }
            side = r.manifest.side(&rel);
        }
        self.files.insert(
            k,
            FileEntry {
                path: path.to_path_buf(),
                resource,
                rel,
                side,
                globals,
                uses,
                escrow,
                api,
                facts,
                items,
                load,
                runs_from,
                meta,
            },
        );
    }

    /// A deleted file; `true` when other files' diagnostics may change. A deleted
    /// manifest rescans the workspace (resource ids would shift otherwise).
    pub fn remove(&mut self, path: &Path) -> bool {
        self.remove_entry(path)
    }

    pub(super) fn remove_entry(&mut self, path: &Path) -> bool {
        crate::plugins::forget_text(Some(path));
        if is_manifest(path) {
            self.rescan();
            return true;
        }
        if is_ts_or_page(&path.to_string_lossy()) {
            return self.update_ts(path);
        }
        let k = key(path);
        self.sql_tables.remove(&k);
        let list = self.item_files.remove(&k).is_some();
        if list {
            self.item_index = Default::default();
        }
        let Some(e) = self.files.remove(&k) else { return list };
        self.load_positions = Default::default();
        self.load_order = Default::default();
        self.forget(&k, &e.api);
        if e.items != items::Facts::default() || e.facts.has_items() {
            self.item_index = Default::default();
        }
        if let Some(id) = e.resource {
            self.resources[id].files.retain(|f| *f != k);
        }
        !e.globals.is_empty() || !e.uses.is_empty() || e.api != FileApi::default()
    }

    /// Drops a summary's names from the workspace-wide counts.
    pub(super) fn forget(&mut self, k: &str, api: &FileApi) {
        if !api.declared.is_empty() {
            self.declaring.retain(|f| f != k);
        }
        for n in api.global_owners() {
            if let Some(files) = self.global_owners.get_mut(n) {
                files.remove(k);
                if files.is_empty() {
                    self.global_owners.remove(n);
                }
            }
        }
        for n in api.classes.iter().map(|c| &c.name).chain(api.class_binds.iter().map(|(_, c)| c)) {
            if let Some(files) = self.classes.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.classes.remove(n);
                }
            }
        }
        for (n, _) in &api.aliases {
            if let Some(files) = self.alias_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.alias_files.remove(n);
                }
            }
        }
        for (n, ..) in &api.event_handlers {
            if let Some(files) = self.event_handler_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.event_handler_files.remove(n);
                }
            }
        }
        for n in &api.state_keys {
            if let Some(files) = self.state_key_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.state_key_files.remove(n);
                }
            }
        }
        for n in &api.sql_columns {
            if let Some(files) = self.sql_column_files.get_mut(n) {
                files.retain(|f| f != k);
                if files.is_empty() {
                    self.sql_column_files.remove(n);
                }
            }
        }
        fn dec(map: &mut HashMap<String, usize>, n: &str) {
            if let Some(c) = map.get_mut(n) {
                *c -= 1;
                if *c == 0 {
                    map.remove(n);
                }
            }
        }
        for n in api.deprecated_names() {
            dec(&mut self.deprecated, n);
        }
        for n in &api.name_strings {
            dec(&mut self.name_strings, n);
        }
        for n in &api.doc_names {
            dec(&mut self.doc_names, n);
        }
        for n in &api.export_events {
            dec(&mut self.export_events, n);
        }
        for n in &api.server_bound {
            dec(&mut self.server_bound, n);
        }
        for n in &api.fired_locally {
            dec(&mut self.fired_locally, n);
        }
        for n in &api.event_strings {
            dec(&mut self.event_strings, n);
        }
    }

    /// Brings a scanned workspace up to date with the disk: changed and new Lua
    /// files are read again, deleted ones dropped; a changed, new or deleted
    /// manifest rescans everything.
    pub fn refresh(&mut self, old: &Stamp, new: &Stamp) {
        let before: HashMap<&Path, (u64, Option<std::time::SystemTime>)> =
            old.iter().map(|(p, l, t)| (p.as_path(), (*l, *t))).collect();
        let after: HashMap<&Path, (u64, Option<std::time::SystemTime>)> =
            new.iter().map(|(p, l, t)| (p.as_path(), (*l, *t))).collect();
        let changed: Vec<&Path> = after.iter().filter(|(p, s)| before.get(*p) != Some(*s)).map(|(p, _)| *p).collect();
        let gone: Vec<&Path> = before.keys().filter(|p| !after.contains_key(*p)).copied().collect();
        if changed.iter().chain(&gone).any(|p| is_manifest(p)) {
            self.rescan();
            return;
        }
        for p in gone {
            self.remove(p);
        }
        for p in changed {
            if is_ts(&p.to_string_lossy()) {
                self.update_ts(p);
            } else if let Ok(bytes) = std::fs::read(p) {
                self.update(p, &String::from_utf8_lossy(&bytes));
            }
        }
    }

    /// A file outside the workspace folders: loads the resource around it once.
    pub fn ensure(&mut self, path: &Path) {
        if self.files.contains_key(&key(path)) {
            return;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if self.by_root.contains_key(&key(d)) {
                break;
            }
            if d.join("fxmanifest.lua").is_file() || d.join("__resource.lua").is_file() {
                let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
                walk(d, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
                self.add(manifests, lua, sql);
                break;
            }
            dir = d.parent();
        }
    }

    /// A TypeScript file changed, appeared or was deleted: its resource's
    /// TypeScript index is read again. `true` when the exports or events changed.
    pub fn update_ts(&mut self, path: &Path) -> bool {
        // A page kept outside its resource: the resource it builds into.
        let Some((id, rel)) = self.resource_of(path).or_else(|| {
            let id = self.resources.iter().position(|r| {
                r.nui.as_ref().is_some_and(|n| !n.root.starts_with(&r.root) && path.starts_with(&n.root))
            })?;
            Some((id, String::new()))
        }) else {
            return false;
        };
        // A source of the NUI page (a page whose `package.json` is the
        // resource's own holds the resource's other sources too).
        let mut page_changed = false;
        if let Some(page) = self.resources[id].nui.as_ref().map(|n| n.root.clone())
            && path.strip_prefix(&page).is_ok_and(nui::is_source)
        {
            let index = nui::index(&page, &self.plugins.data.nui_pages);
            let r = &mut self.resources[id];
            if r.nui.as_ref() != Some(&index) {
                r.nui = Some(index);
                page_changed = true;
            }
        }
        if !ts::is_source(&rel) {
            return page_changed;
        }
        let root = &self.resources[id].root;
        if !(root.join("tsconfig.json").is_file() || root.join("package.json").is_file()) {
            return page_changed;
        }
        let index = ts::index(root);
        let r = &mut self.resources[id];
        if r.ts.exports == index.exports && r.ts.events == index.events {
            return page_changed;
        }
        r.ts = index;
        self.ts_events = self.resources.iter().flat_map(|r| &r.ts.events).map(|e| e.name.clone()).collect();
        true
    }

    /// A file's new text (an open document): its globals, or the manifest.
    /// `true` when other files' diagnostics may change (new globals, a manifest).
    pub fn update(&mut self, path: &Path, text: &str) -> bool {
        crate::plugins::forget_text(Some(path));
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if (name == "fxmanifest.lua" || name == "__resource.lua")
            && let Some(dir) = path.parent()
        {
            let parse = crate::parse(text);
            let manifest = Manifest::parse_file(path, &parse, text);
            self.weapon_names = Default::default();
            self.load_order = Default::default();
            self.load_positions = Default::default();
            match self.by_root.get(&key(dir)) {
                Some(&id) => {
                    let r = &mut self.resources[id];
                    Foreign {
                        exports: r.js_exports,
                        foreign: r.foreign,
                        state_keys: r.js_state_keys,
                        names: r.js_names,
                    } = foreign_scripts(&r.root, &manifest);
                    r.manifest = manifest;
                    for f in &self.resources[id].files {
                        if let Some(e) = self.files.get_mut(f) {
                            e.side = self.resources[id].manifest.side(&e.rel);
                        }
                    }
                }
                None => {
                    // A new resource: rescan its folder.
                    let (mut manifests, mut lua, mut sql) = (Vec::new(), Vec::new(), Vec::new());
                    walk(dir, &mut manifests, &mut lua, &mut sql, &mut Vec::new());
                    self.add(manifests, lua, sql);
                }
            }
            self.insert(path, summarize(text));
            return true;
        }
        let s = summarize(text);
        let changed = self.files.get(&key(path)).is_none_or(|e| {
            e.globals != s.globals
                || e.uses != s.uses
                || e.escrow != s.escrow
                || !e.api.same_shape(&s.api)
                || e.facts != s.facts
                || e.items != s.items
                || !e.load.same_shape(&s.load)
        });
        self.insert(path, s);
        // A Lua item list a JSON plugin names, as the editor has it.
        let list = !self.plugins.data.item_lists.is_empty() && self.update_item_text(path, Some(text));
        changed || list
    }

    /// Scans the folders again, keeping the plugins in force.
    pub(super) fn rescan(&mut self) {
        let plugins = self.plugins.clone();
        let cancel = self.cancel.clone();
        *self = Workspace::scan_with(&self.folders, &self.library);
        self.cancel = cancel;
        let pages = plugins.data.nui_pages != self.plugins.data.nui_pages;
        self.plugins = plugins;
        if !self.plugins.data.item_lists.is_empty() {
            self.reread_user_lists();
        }
        if pages {
            self.reread_nui_pages();
        }
    }

    /// Every resource's NUI page, read again by the plugins in force.
    pub(super) fn reread_nui_pages(&mut self) {
        let pages = self.plugins.data.nui_pages.clone();
        for r in &mut self.resources {
            r.nui = nui_of(&r.root, &r.manifest, &pages, &self.page_configs);
        }
    }

    /// Sets what says a check run by `cancellable` should stop.
    pub fn set_cancel(&mut self, asked: impl Fn() -> bool + Send + Sync + 'static) {
        self.cancel.asked = Some(std::sync::Arc::new(std::panic::AssertUnwindSafe(Box::new(asked))));
    }

    /// Runs `f`; `None` when it was told to stop on the way (its result is
    /// partial and thrown away; nothing partial was cached).
    pub fn cancellable<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        use std::sync::atomic::Ordering;
        self.cancel.on.store(true, Ordering::Relaxed);
        let out = f();
        let stopped = self.cancelled();
        self.cancel.on.store(false, Ordering::Relaxed);
        (!stopped).then_some(out)
    }

    /// A check run by `cancellable` was told to stop.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.on.load(std::sync::atomic::Ordering::Relaxed) && self.cancel.asked.as_ref().is_some_and(|a| (a.0)())
    }
}
