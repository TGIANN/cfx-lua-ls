//! The cross-file checks on one file's references: undefined globals and
//! fields, argument types and counts, deprecated and private members.

use super::*;

impl Workspace {
    /// Diagnostics that need the index: exports a resource does not have or
    /// registers on the other side, and uses of `---@deprecated` definitions.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn api_lints(
        &self,
        path: &Path,
        parse: &crate::Parse,
        text: &str,
        names: &crate::Names,
        overlay: &api::FileApi,
        config: &crate::lint::LintConfig,
        calls: &[(String, Vec<FunType>)],
        globals: &[(String, DocType)],
        declared_fields: &[String],
        side: Option<FileSide>,
    ) -> Vec<crate::lint::Lint> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let (k, cx) = self.query_cx_as(path, side);
        // The file's own `---@deprecated` names (the index may hold an older copy).
        let own_deprecated: HashSet<&str> = overlay.deprecated_names().collect();
        // A resource still using what it deprecates for others (ox_lib's
        // `lib.vehicle` inside ox_lib): a hint, still struck through, not a
        // warning.
        let mut own_uses: Vec<crate::TextRange> = Vec::new();
        let own_resource = |item: &ApiItem| {
            cx.res.is_some()
                && item.location.as_ref().is_some_and(|(p, _)| self.resource_of(p).map(|(id, _)| id) == cx.res)
        };
        let q = Q::new(self, Some((k.as_str(), overlay)));
        // The name a misspelt doc type becomes (`strng` -> `string`).
        let mut type_fixes: Vec<(crate::TextRange, String)> = Vec::new();
        let mut push = |code: &'static str, range: crate::TextRange, message: String, tag: Option<crate::lint::Tag>| {
            if let Some(l) = crate::lint::make(code, range, message, tag, config) {
                out.push(l);
            }
        };
        let deprecated_msg = |name: &str, advice: &str| {
            if advice.is_empty() {
                format!("`{name}` is deprecated.")
            } else {
                format!("`{name}` is deprecated: {advice}")
            }
        };
        // GTA V's names: not for a RedM resource.
        if config.game_assets && self.info(path).game != crate::library::Game::Rdr3 {
            crate::assets::lints(self, parse, text, &mut |code, range, message| push(code, range, message, None));
        }
        let mut arities = ArityCx { known: HashMap::default(), written: HashSet::default() };
        // The file's types: built on first use.
        let sql_column = |t: &str, c: &str| self.sql_column(path, t, c);
        let methods = std::cell::RefCell::new(HashMap::default());
        let class_method =
            |c: &str, m: &str, call: bool| self.class_method_cached(&methods, path, side, c, m, call, config.strict);
        let fields = std::cell::RefCell::new(HashMap::default());
        let class_field = |c: &str, f: &str| self.class_field_cached(&fields, path, side, c, f);
        let event_types = SendTypes {
            plain: Default::default(),
            by_wants: Default::default(),
            base: Default::default(),
            declared: Default::default(),
            overlay,
            side,
            calls,
            globals,
            declared_fields,
            sql: &sql_column,
            methods: &class_method,
            fields: &class_field,
        };
        // Functions called here that send the NUI page a message, by callee text.
        let mut nui_senders: HashMap<String, Vec<(String, u8)>> = HashMap::default();
        let mut translations: Option<Option<usize>> = None;
        // Each plugin's own per-file state for `Plugin::translation`.
        let mut translation_state: Vec<Option<Box<dyn std::any::Any>>> =
            crate::plugins::ALL.iter().map(|_| None).collect();
        arities.written = names
            .refs
            .iter()
            .filter(|r| matches!(r.access, crate::names::Access::Write | crate::names::Access::ReadWrite))
            .filter_map(|r| match r.target {
                crate::names::Target::Decl(d) => Some(d),
                crate::names::Target::Global => None,
            })
            .collect();
        let mut handled_events: Option<HashMap<String, Vec<String>>> = None;
        for n in parse.syntax().descendants() {
            if n.kind() == CALL_STAT
                && let Some(call) = n.first_child()
                && self.no_discard(&q, &cx, text, parse, names, &call)
            {
                push(
                    "discard-returns",
                    call.text_range(),
                    "The return values of this function cannot be discarded.".to_string(),
                    None,
                );
            }
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR) {
                for (code, range, message) in self.arity_lints(&q, &cx, text, names, &n, &mut arities) {
                    push(code, range, message, None);
                }
            }
            // Item names given to inventory calls.
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR) {
                for at in crate::items::call_items(self, Path::new(&cx.file), text, names, &n, cx.side) {
                    if at.closed
                        && let Some(message) = crate::items::unknown_item(self, &at.name)
                    {
                        push("fivem/unknown-item", at.content, message, None);
                    }
                }
            }
            // A state bag key no file sets, a letter from one that is set.
            if n.kind() == INDEX_EXPR
                && let Some((key, range)) = api::state_key(text, &n)
                && let Some(family) = n.first_child().and_then(|o| api::state_family(text, &o))
                && let Some(near) = self.near_state_key(&key, family, overlay)
            {
                push(
                    "fivem/unknown-state-key",
                    range,
                    format!(
                        "No code of the workspace sets or watches the state bag key `{key}`, but `{near}` is set: a typo reads nil."
                    ),
                    None,
                );
            }
            // A misspelt column of a table a `.sql` file creates.
            if n.kind() == CALL_EXPR
                && let Some(callee) = n.first_child().filter(|c| c.kind() == INDEX_EXPR)
            {
                let path: String = text[callee.text_range()].split_whitespace().collect();
                if let Some((sql, lit)) = crate::plugins::ALL.iter().find_map(|p| p.sql_statement(&path, &n, text)) {
                    for (range, message) in self.unknown_columns(&sql, lit, text, cx.res) {
                        push("fivem/unknown-column", range, message, None);
                    }
                }
            }
            // A translation call (`_U('key')`, `Lang:t('key')`, `t('key')`): the
            // first plugin that knows the function checks the key
            // (`Plugin::translation`).
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)
                && let Some(callee) = n.first_child().filter(|c| c.kind() == NAME_EXPR)
                && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()))
                && let Some(first) = n.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().next())
                && first.kind() == LITERAL_EXPR
                && let Some(key) = crate::util::unquote(text[first.text_range()].trim()).filter(|k| !k.contains('\\'))
                && let Some(id) = translations.get_or_insert_with(|| self.locale_resource(&cx))
            {
                let method = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .skip_while(|t| t.kind() != COLON)
                    .find(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string());
                let call = crate::plugin::TranslationCall {
                    name: &text[callee.text_range()],
                    method: method.as_deref(),
                    method_call: n.kind() == METHOD_CALL_EXPR,
                    key,
                    res: *id,
                    side: cx.side,
                };
                for (i, p) in crate::plugins::ALL.iter().enumerate() {
                    if let Some(found) = p.translation(self, &call, &mut translation_state[i]) {
                        if let Some((code, message)) = found {
                            push(code, first.text_range(), message, None);
                        }
                        break;
                    }
                }
            }
            match n.kind() {
                CALL_EXPR => {
                    if let Some((range, message)) =
                        self.unknown_event_lint(text, names, &n, overlay, &mut handled_events)
                    {
                        push("fivem/unknown-event", range, message, None);
                    }
                    if let Some((code, range, message)) = self.event_arity_lint(
                        &q,
                        &cx,
                        &k,
                        text,
                        names,
                        &n,
                        overlay,
                        &event_types,
                        &event_types.declared,
                        config,
                        path,
                    ) {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in
                        self.nui_lint(&q, &cx, text, names, &n, &mut nui_senders, &event_types, config, path)
                    {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in
                        self.nui_callback_lints(&cx, text, names, &n, &event_types, config, path)
                    {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in self.event_field_lints(&cx, &k, text, names, &n, overlay) {
                        push(code, range, message, None);
                    }
                    let Some(callee) = n.first_child().filter(|c| c.kind() == NAME_EXPR) else { continue };
                    let callee_name = &text[callee.text_range()];
                    if matches!(callee_name, "RegisterNetEvent" | "RegisterServerEvent") && cx.side == FileSide::Server
                    {
                        if let Some(l) = self.net_event_local_only(&n, text, &cx, overlay) {
                            push("fivem/net-event-same-side", l.0, l.1, None);
                        }
                        continue;
                    }
                }
                METHOD_CALL_EXPR => {
                    let (Some(object), Some(m)) = (n.first_child(), api::method_name(&n)) else { continue };
                    if let Some(res) = api::exports_resource_in(
                        text,
                        names,
                        &object,
                        cx.res.map(|id| self.resources[id].name.as_str()),
                    ) {
                        q.budget.set(BUDGET);
                        let Some(raw) = q.exports_raw(&res) else { continue };
                        let (id, members, sides, complete) = &*raw;
                        let name = m.text();
                        let found: Vec<(&Member, FileSide)> =
                            members.iter().zip(sides.iter().copied()).filter(|(x, _)| x.name == name).collect();
                        if let Some((mem, _)) = found.iter().find(|(_, s)| side_sees(cx.side, *s)) {
                            if let Some(d) = q.item(mem).deprecated() {
                                push(
                                    "deprecated",
                                    m.text_range(),
                                    deprecated_msg(name, d),
                                    Some(crate::lint::Tag::Deprecated),
                                );
                            }
                            continue;
                        }
                        if !complete {
                            continue;
                        }
                        let provider = &self.resources[*id].name;
                        let via = if provider.eq_ignore_ascii_case(&res) {
                            String::new()
                        } else {
                            format!(" (`{res}` is provided by `{provider}`)")
                        };
                        if let Some((_, s)) = found.first() {
                            if matches!(cx.side, FileSide::Client | FileSide::Server)
                                && matches!(s, FileSide::Client | FileSide::Server)
                            {
                                push(
                                    "fivem/export-wrong-side",
                                    m.text_range(),
                                    format!(
                                        "`{name}` is a {} export of `{res}`{via}: a {} script cannot call it (each side has its own exports).",
                                        side_name(*s),
                                        side_name(cx.side)
                                    ),
                                    None,
                                );
                            }
                            continue;
                        }
                        let close = members
                            .iter()
                            .zip(sides.iter().copied())
                            .filter(|(_, s)| side_sees(cx.side, *s))
                            .map(|(x, _)| (distance(&x.name, name), &x.name))
                            .filter(|(d, _)| *d <= 2)
                            .min();
                        let hint = close.map(|(_, c)| format!(" Did you mean `{c}`?")).unwrap_or_default();
                        push(
                            "fivem/unknown-export",
                            m.text_range(),
                            format!("`{res}` has no export `{name}`{via}.{hint}"),
                            None,
                        );
                        continue;
                    }
                    if (self.deprecated.contains_key(m.text()) || own_deprecated.contains(m.text()))
                        && let Some((root, mut fields)) = crate::assist::chain(text, names, &object)
                    {
                        fields.push(m.text().to_string());
                        q.budget.set(BUDGET);
                        if let Some(item) = q.member_item(&cx, &root, &fields)
                            && let Some(d) = item.deprecated()
                        {
                            // As LuaLS marks it: `T:f`.
                            let range = crate::TextRange::new(object.text_range().start(), m.text_range().end());
                            if own_resource(&item) {
                                own_uses.push(range);
                            }
                            push("deprecated", range, deprecated_msg(m.text(), d), Some(crate::lint::Tag::Deprecated));
                        }
                    }
                }
                INDEX_EXPR => {
                    let Some(f) = crate::lint::field_name(&n) else { continue };
                    if !(self.deprecated.contains_key(f.text()) || own_deprecated.contains(f.text()))
                        || n.parent().is_some_and(|p| p.kind() == VAR_LIST)
                    {
                        continue;
                    }
                    let Some((root, fields)) = crate::assist::chain(text, names, &n) else { continue };
                    q.budget.set(BUDGET);
                    if let Some(item) = q.member_item(&cx, &root, &fields)
                        && let Some(d) = item.deprecated()
                    {
                        // As LuaLS marks it: `T.x`.
                        let range = crate::TextRange::new(n.text_range().start(), f.text_range().end());
                        if own_resource(&item) {
                            own_uses.push(range);
                        }
                        push("deprecated", range, deprecated_msg(f.text(), d), Some(crate::lint::Tag::Deprecated));
                    }
                }
                NAME_EXPR => {
                    let Some(t) = n.first_token() else { continue };
                    // `cfx.lualsCompat`: a library global of another Lua version
                    // (`unpack` is 5.1; CfxLua keeps it).
                    if config.luals_compat
                        && let Some(v) = crate::library::other_version(t.text())
                        && n.parent().is_none_or(|p| p.kind() != VAR_LIST)
                        && matches!(crate::assist::chain(text, names, &n), Some((Ref::Global(_), f)) if f.is_empty())
                    {
                        push(
                            "deprecated",
                            t.text_range(),
                            format!("Deprecated (defined in Lua {v})."),
                            Some(crate::lint::Tag::Deprecated),
                        );
                        continue;
                    }
                    if !(self.deprecated.contains_key(t.text()) || own_deprecated.contains(t.text()))
                        || n.parent().is_some_and(|p| p.kind() == VAR_LIST)
                    {
                        continue;
                    }
                    let Some((Ref::Global(name), fields)) = crate::assist::chain(text, names, &n) else { continue };
                    q.budget.set(BUDGET);
                    if fields.is_empty()
                        && let Some(item) = q.global_item(&cx, &name)
                        && let Some(d) = item.deprecated()
                    {
                        if own_resource(&item) {
                            own_uses.push(t.text_range());
                        }
                        push(
                            "deprecated",
                            t.text_range(),
                            deprecated_msg(&name, d),
                            Some(crate::lint::Tag::Deprecated),
                        );
                    }
                }
                _ => {}
            }
        }
        // An escrow file of the resource or of one it depends on, or an import
        // outside the workspace, may declare any class: then only a misspelt
        // builtin (`booleanab`) or another language's name (`int`) is reported,
        // which no file declares.
        if text.contains("---") {
            let hidden = self.doc_types_hidden(path);
            let undefined = self.undefined_doc_names(&parse.syntax(), text, overlay);
            // Every declared type name, for "did you mean" (`Playre`).
            let declared: Vec<&str> = if undefined.is_empty() || hidden {
                Vec::new()
            } else {
                let lib = crate::library::doc_names();
                let mut all: Vec<&str> = overlay
                    .classes
                    .iter()
                    .map(|c| c.name.as_str())
                    .chain(overlay.doc_names.iter().map(String::as_str))
                    .collect();
                all.extend(self.classes.keys().chain(self.doc_names.keys()).chain(lib.iter()).map(String::as_str));
                all.sort_unstable();
                all.dedup();
                all
            };
            for (range, name, parent) in undefined {
                // `Object` may be a class an unreadable file declares.
                let lua = lua_type_name(&name)
                    .or_else(|| (!hidden).then(|| lua_type_name(&name.to_ascii_lowercase())).flatten());
                let near = near_type(&name, &declared, hidden);
                if hidden && lua.is_none() && near.is_none() {
                    continue;
                }
                if let Some(s) = lua.map(str::to_string).or_else(|| near.clone()) {
                    type_fixes.push((range, s));
                }
                if parent {
                    let message = match &near {
                        Some(c) => format!("Undefined class `{name}`. Did you mean `{c}`?"),
                        None => format!("Undefined class `{name}`."),
                    };
                    push("undefined-doc-class", range, message, None);
                    continue;
                }
                let message = match (lua, near) {
                    (Some(l), _) => format!("Undefined type or alias `{name}` (Lua's is `{l}`)."),
                    (None, Some(b)) => format!("Undefined type or alias `{name}`. Did you mean `{b}`?"),
                    (None, None) => format!("Undefined type or alias `{name}`."),
                };
                push("undefined-doc-name", range, message, None);
            }
        }
        if text.contains("require") {
            for range in self.different_requires(&q, &cx, k.as_str(), parse, text, names) {
                push("different-requires", range, "The same file is required with different names.".to_string(), None);
            }
        }
        if text.contains("@class") {
            for range in self.circular_classes(&parse.syntax(), text, &q, cx.res) {
                push("circle-doc-class", range, "Circularly inherited classes.".to_string(), None);
            }
        }
        // undefined-field without docs: `Config.Itmes` where the table's fields
        // (what its constructors and assignments give it) have `Items`.
        let shape_ranges = self.misspelt_fields(
            &q,
            &cx,
            k.as_str(),
            parse,
            text,
            names,
            self.info(path).globals_unknown,
            config.strict,
        );
        for (range, near) in &shape_ranges {
            type_fixes.push((*range, near.clone()));
            push(
                "undefined-field",
                *range,
                format!("Undefined field `{}`. Did you mean `{near}`?", &text[*range]),
                None,
            );
        }
        // A file without docs may still hold a value of a class: what a
        // documented function of another file returns (`calls`), a global
        // another file declares (`globals`).
        let typed_calls = calls.iter().any(|(_, fs)| fs.iter().any(|f| !f.rets.is_empty()));
        // A declared event's handler takes its parameters' types (G3), and
        // the classes they name: in a file that names a declared event.
        let declared = event_types.declared.get_or_init(|| self.declared(path, overlay));
        let handles = declared.events.iter().any(|(n, ..)| text.contains(n.as_str()));
        if text.contains("---@") || typed_calls || !globals.is_empty() || handles {
            // undefined-field: a class only this file declares, or one only
            // other files of the resource or the resources it names declare
            // (their declarations merged); none of those while a file of the
            // resource cannot be read. inject-field: only the first kind.
            let file_types = || self.file_engine(&event_types, parse.syntax(), names, text, config, path, &[]);
            let types = file_types();
            let found = types.undefined_fields(&parse.syntax());
            let inject_types = file_types();
            let injected = inject_types.inject_fields();
            // Field names other files of the resource, or of the resources it
            // names, write (`AdminPanel.schema = x`).
            let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
            let elsewhere: HashSet<&str> = if found.is_empty() && injected.is_empty() {
                HashSet::default()
            } else {
                self.files
                    .iter()
                    .filter(|(f, e)| {
                        (e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r)))
                            && f.as_str() != k.as_str()
                    })
                    .filter_map(|(f, _)| q.api(f))
                    .flat_map(|a| a.defs.iter().filter_map(|d| d.path.last().map(String::as_str)))
                    .collect()
            };
            // Another file's class: not when a resource declaring it has
            // files that cannot be read (escrow, a dynamic manifest).
            let unread = |f: &&str| {
                q.entry(f)
                    .and_then(|e| e.resource)
                    .is_some_and(|r| self.resources[r].escrow || self.resources[r].manifest.dynamic)
            };
            let checked = |c: &String| {
                let files = q.class_files(c, cx.res);
                files.iter().all(|f| *f == k.as_str()) || (!files.contains(&k.as_str()) && !files.iter().any(unread))
            };
            // A member the class's own files write on its table (`function Api.f()`
            // under `---@class Api`): a class read through the export of a resource
            // this one does not name brings only its `---@field`s.
            let written = |chain: &[String], field: &str| {
                chain.iter().any(|c| {
                    q.class_files(c, cx.res).iter().filter_map(|f| q.api(f)).any(|a| {
                        a.defs.iter().any(|d| {
                            d.path.len() == 1
                                && d.path[0] == field
                                && a.class_binds.iter().any(|(o, n)| *o == d.owner && n == c)
                        })
                    })
                })
            };
            for (range, chain) in found {
                // Lacking only on a string, number or boolean member: no write anywhere gives it one.
                let basic = !chain.is_empty()
                    && chain.iter().all(|c| matches!(c.as_str(), "string" | "number" | "integer" | "boolean"));
                if (basic || !(elsewhere.contains(&text[range]) || written(&chain, &text[range])))
                    && chain.iter().all(checked)
                    && !shape_ranges.iter().any(|(r, _)| *r == range)
                {
                    push("undefined-field", range, format!("Undefined field `{}`.", &text[range]), None);
                }
            }
            // An `(exact)` class gets fields only from its declarations and
            // writes on its own table (a `---@class` value), as in LuaLS: a
            // write through another file's typed value is an injection too.
            let ours = |e: &FileEntry| e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r));
            // A global a `---@class` names (`Framework.Player = {}` under
            // `---@class Player`): a write on it in any file defines the field.
            let class_globals: Vec<(String, Vec<String>, String)> = if injected.is_empty() {
                Vec::new()
            } else {
                self.files
                    .iter()
                    .filter(|(_, e)| ours(e))
                    .filter_map(|(f, _)| q.api(f))
                    .flat_map(|a| {
                        let bound = a.class_binds.iter().filter_map(|(o, c)| match o {
                            Owner::Global(g) => Some((g.clone(), Vec::new(), c.clone())),
                            _ => None,
                        });
                        let placed =
                            a.defs.iter().filter(|d| !d.path.is_empty() && d.doc.contains("@class")).filter_map(|d| {
                                let Owner::Global(g) = &d.owner else { return None };
                                let block: String = d.doc.lines().map(|l| format!("---{}\n", l.trim())).collect();
                                let tags: Vec<crate::luacats::Tag> =
                                    crate::luacats::parse_block(&block, crate::TextSize::from(0))
                                        .0
                                        .into_iter()
                                        .map(|t| t.tag)
                                        .collect();
                                let Some(crate::luacats::Own::Class(class)) = crate::luacats::own(&tags) else {
                                    return None;
                                };
                                Some((g.clone(), d.path.clone(), class.to_string()))
                            });
                        bound.chain(placed).collect::<Vec<_>>()
                    })
                    .collect()
            };
            let written_on_class = |name: &str, chain: &[String]| {
                let on_global = |g: &str, path: &[String]| {
                    let owner = Owner::Global(g.to_string());
                    self.files.iter().filter(|(_, e)| ours(e)).filter_map(|(f, _)| q.api(f)).any(|a| {
                        a.defs_of(&owner).iter().any(|d| {
                            d.path.len() == path.len() + 1
                                && d.path[..path.len()] == *path
                                && d.path[path.len()] == name
                        })
                    })
                };
                class_globals.iter().any(|(g, path, c)| chain.contains(c) && on_global(g, path))
                    || self
                        .files
                        .iter()
                        .filter(|(f, e)| ours(e) && f.as_str() != k.as_str())
                        .filter_map(|(f, _)| q.api(f))
                        .any(|a| {
                            a.class_binds
                                .iter()
                                .filter(|(_, c)| chain.contains(c))
                                .any(|(o, _)| a.defs_of(o).iter().any(|d| d.path.len() == 1 && d.path[0] == name))
                        })
            };
            for (range, chain, message, excess) in injected {
                let own = |c: &String| q.class_files(c, cx.res).iter().all(|f| *f == k.as_str());
                let defined = written_on_class(&text[range], &chain)
                    || (!excess && elsewhere.contains(&text[range]) && chain.iter().all(own));
                if !defined && chain.iter().all(checked) {
                    push("inject-field", range, message, None);
                }
            }
            // The class tables other files of the resource (and the resources
            // it names) make as globals: a method written on one is its
            // class's code here too.
            let mut class_tables: Vec<(String, String)> = Vec::new();
            let mut table_fields: Vec<(String, String)> = Vec::new();
            for (f, _) in self.files.iter().filter(|(f, e)| ours(e) && cx.res.is_some() && f.as_str() != k.as_str()) {
                let Some(a) = q.api(f) else { continue };
                for (o, c) in &a.class_binds {
                    table_fields.extend(
                        a.defs_of(o).iter().filter(|d| d.path.len() == 1).map(|d| (c.clone(), d.path[0].clone())),
                    );
                    if let Owner::Global(g) = o {
                        class_tables.push((g.clone(), c.clone()));
                    }
                }
            }
            let invisible_types = file_types().with_class_tables(&class_tables, &table_fields);
            for (range, _, message) in invisible_types.invisible_fields(
                &config.private_names,
                &config.protected_names,
                config.lua_name_patterns,
            ) {
                push("invisible", range, message, None);
            }
            if let Some(at) = [&types, &inject_types, &invisible_types]
                .iter()
                .filter_map(|t| t.skipped_at())
                .min_by_key(|r| r.start())
            {
                push("flow-budget", at, crate::lint::FLOW_BUDGET_NOTE.to_string(), None);
            }
        }
        // invisible, `package`: a field of a class declared in another file that
        // only that file may use (`---@field package x`, a `---@package` above
        // `C.x = v`, or a name matching `doc.packageName`), as LuaLS's
        // `vm.isVisible` compares the files.
        if text.contains("---@") {
            let types = crate::types::FileTypes::from_root(parse.syntax(), names, text).with_config(config);
            for (range, class, field) in types.class_field_uses() {
                if let Some(file) = self.package_field(&q, cx.res, k.as_str(), &class, &field, config) {
                    push(
                        "invisible",
                        range,
                        format!("Field `{field}` can only be accessed in same file `{file}`."),
                        None,
                    );
                }
            }
        }
        // The plugins' own rules over the whole file.
        let fcx = FileCx { ws: self, q: &q, cx: &cx, parse, text, names, overlay };
        for p in crate::plugins::ALL {
            p.file_lints(&fcx, &mut |code, range, message| push(code, range, message, None));
        }
        for l in out.iter_mut().filter(|l| l.code == "deprecated" && own_uses.contains(&l.range)) {
            l.severity = crate::lint::Severity::Hint;
        }
        for l in out
            .iter_mut()
            .filter(|l| matches!(l.code, "undefined-doc-name" | "undefined-doc-class" | "undefined-field"))
        {
            if let Some((r, s)) = type_fixes.iter().find(|(r, _)| *r == l.range) {
                l.fix = Some(crate::lint::Fix { title: format!("Change to {s}"), edits: vec![(*r, s.clone())] });
            }
        }
        out
    }
}
