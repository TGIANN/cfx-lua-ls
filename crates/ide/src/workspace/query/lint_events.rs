//! Net events and NUI: argument counts and payload types of what is sent,
//! event fields, NUI messages and callbacks, events used only locally.

use super::*;

impl Workspace {
    /// `RegisterNetEvent('x', ...)` on the server for an event that only server
    /// code fires (`TriggerEvent`): no client in the workspace sends it, yet any
    /// client may. Silent when something else might send it: the name in another
    /// string (a wrapper's argument, a table of names), an escrow file in the
    /// resource or in one named like the event's prefix.
    /// fivem/event-argument-count and fivem/event-missing-arguments for one
    /// trigger (`TriggerServerEvent('e', a)`): its arguments against every
    /// handler of the event on the side it reaches. Silent unless the name is a
    /// literal no other string repeats, every handler is a function of the
    /// sender's resource without `...` and all of them agree, and no escrow
    /// resource is involved.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn event_arity_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        k: &str,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        overlay: &api::FileApi,
        types: &SendTypes<'t>,
        declared: &std::cell::OnceCell<api::Declared>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Option<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child()?;
        // A callback waited for (`lib.callback.await(name, delay, ...)`): its
        // handlers on the other side, the server's getting the sender first
        // (`ESX` may be a local).
        let callback = crate::plugin::callback_call(text[callee.text_range()].trim()).filter(|c| !c.register);
        if callback.is_none() && !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range())) {
            return None;
        }
        // Arguments before the handler's own: the name, the target, the rate.
        let (mut skip, side) = match &text[callee.text_range()] {
            _ if let Some(c) = callback => match cx.side {
                FileSide::Client => (c.skip, Some(FileSide::Server)),
                FileSide::Server => (c.skip, Some(FileSide::Client)),
                _ => return None,
            },
            "TriggerEvent" => (1, None),
            "TriggerServerEvent" => (1, Some(FileSide::Server)),
            "TriggerLatentServerEvent" => (2, Some(FileSide::Server)),
            "TriggerClientEvent" => (2, Some(FileSide::Client)),
            "TriggerLatentClientEvent" => (3, Some(FileSide::Client)),
            _ => return None,
        };
        let net = side.is_some();
        // `TriggerEvent` stays in the caller's state; from a shared file, both.
        let side = side.or(match cx.side {
            s @ (FileSide::Client | FileSide::Server) => Some(s),
            _ => None,
        });
        let args = call.children().find(|c| c.kind() == ARG_LIST)?;
        if !args.first_token().is_some_and(|t| t.kind() == L_PAREN) {
            return None;
        }
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        // `QBCore.Functions.TriggerCallback(name, 'a')`: no result function.
        if callback.is_some_and(|c| c.optional_cb) {
            match values.get(skip - 1).map(|v| v.kind()) {
                Some(FUNCTION_EXPR) => {}
                Some(LITERAL_EXPR | TABLE_EXPR) | None => skip -= 1,
                _ => return None,
            }
        }
        // `declare event 'x'(a: T)`: the declaration is what the handlers
        // take; its name may be in a local (`local addEvent = 'res:add'`).
        let first = values.first()?;
        let named = || crate::consts::fixed_string(&call.ancestors().last()?, names, text, first);
        let declared_name = callback
            .is_none()
            .then(named)
            .flatten()
            .filter(|n| declared.get_or_init(|| self.declared(path, overlay)).events.iter().any(|(d, ..)| d == n));
        let shown: &str = match &declared_name {
            Some(n) => n,
            None => crate::util::unquote(text[first.text_range()].trim()).filter(|_| first.kind() == LITERAL_EXPR)?,
        };
        let declared = declared_name
            .as_ref()
            .and_then(|n| declared.get()?.events.iter().find(|(d, ..)| d == n))
            .map(|(_, f, _)| f.clone());
        let mut found: Option<(usize, usize)> = None;
        // Each handler's `---@param` types from what is sent on (None: a handler
        // that is no documented function of the file).
        let mut typed: Vec<Option<Vec<Option<crate::luacats::DocType>>>> = Vec::new();
        if let Some(f) = declared {
            if values.len() < skip {
                return None;
            }
            let max = if f.params.iter().any(|p| p.name == "...") { usize::MAX } else { f.params.len() };
            // Required: up to the first parameter that may be nil.
            fn takes_nil(t: &crate::luacats::DocType) -> bool {
                use crate::luacats::DocType::*;
                match t {
                    Optional(_) => true,
                    Union(ms) => ms.iter().any(takes_nil),
                    Name(n) => matches!(n.as_str(), "nil" | "any" | "unknown"),
                    _ => false,
                }
            }
            let min =
                f.params.iter().take_while(|p| !p.optional && p.ty.as_ref().is_some_and(|t| !takes_nil(t))).count();
            found = Some((max, min));
            // The values sent are checked as the arguments of a call
            // (`param-type-mismatch`, `Infer::declared_event_arg`).
        } else {
            // A callback's name is in a string at its registration too.
            let repeated = callback.is_none()
                && (self.event_strings.contains_key(shown) || overlay.event_strings.iter().any(|n| n == shown));
            if values.len() < skip || repeated || self.ts_events.contains(shown) {
                return None;
            }
            let key = callback.map(|c| format!("{}{shown}", c.prefix));
            let name = key.as_deref().unwrap_or(shown);
            let escrow = |res: Option<usize>| {
                res.is_some_and(|id| {
                    self.resources[id].escrow || self.duplicate_names.contains(&self.resources[id].name.to_lowercase())
                })
            };
            let named = |res: &str| self.by_name.get(&res.to_lowercase()).is_some_and(|&id| escrow(Some(id)));
            if escrow(cx.res) || shown.split(':').next().is_some_and(named) {
                return None;
            }
            let mut files: Vec<&str> = self
                .event_handler_files
                .get(name)
                .into_iter()
                .flatten()
                .map(String::as_str)
                .filter(|f| *f != k)
                .collect();
            if overlay.event_handlers.iter().any(|(n, ..)| n == name) {
                files.push(k);
            }
            for file in files {
                let hcx = q.cx_of(file, FileSide::Unknown);
                let opposite = matches!(
                    (side, hcx.side),
                    (Some(FileSide::Client), FileSide::Server) | (Some(FileSide::Server), FileSide::Client)
                );
                if opposite {
                    continue;
                }
                // Another resource's event may have handlers this workspace does not
                // hold (cfx `chat`, a framework's `playerSpawned` listeners).
                if hcx.res != cx.res || escrow(hcx.res) {
                    return None;
                }
                let fapi = q.api(file)?;
                for (_, handler, sender_first) in fapi.event_handlers.iter().filter(|(n, ..)| n == name) {
                    q.budget.set(BUDGET);
                    // ai-lib passes the sender's id before what was sent, and a
                    // server callback's handler gets it too.
                    let shift = match (callback, hcx.side) {
                        (None, _) => usize::from(*sender_first),
                        (Some(c), FileSide::Server) => c.shift.0,
                        (Some(c), FileSide::Client) => c.shift.1?,
                        _ => return None,
                    };
                    // A function, or a local holding one function (`local function buy`).
                    let func = match handler {
                        Ref::Func(id) => fapi.funcs.get(*id as usize),
                        Ref::Local(d) => match q
                            .defs(
                                &Anchor {
                                    base: Base::Local { file: hcx.file.clone(), decl: *d, side: hcx.side },
                                    path: Vec::new(),
                                },
                                false,
                            )
                            .as_slice()
                        {
                            [(def, dcx)] => match &def.value {
                                Ref::Func(id) => q.api(&dcx.file).and_then(|a| a.funcs.get(*id as usize)),
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    typed.push(func.map(|f| f.param_types.iter().skip(shift).cloned().collect()));
                    let arity = match handler {
                        Ref::Func(id) => func_arity(fapi.funcs.get(*id as usize)?)?,
                        r => {
                            let mut fields = Vec::new();
                            let mut root = r;
                            while let Ref::Field(base, f) = root {
                                fields.push(f.clone());
                                root = base;
                            }
                            fields.reverse();
                            if !matches!(root, Ref::Global(_) | Ref::Local(_)) {
                                return None;
                            }
                            match q.arity(&hcx, root, &fields) {
                                Arity::Known(max, min) => (max, min),
                                _ => return None,
                            }
                        }
                    };
                    let arity = (arity.0.checked_sub(shift)?, arity.1.saturating_sub(shift));
                    if found.is_some_and(|f| f != arity) {
                        return None;
                    }
                    found = Some(arity);
                }
            }
        }
        let (max, min) = found?;
        let sent = &values[skip..];
        let open = sent.last().is_some_and(crate::util::multi_value);
        let fewest_sent = sent.len() - usize::from(open);
        // Trailing `nil` / `{}` placeholders carry nothing a handler could miss
        // (`TriggerClientEvent('x:refresh', src, {})` to a handler without
        // parameters).
        let carried = sent.len()
            - sent
                .iter()
                .rev()
                .take_while(|v| {
                    matches!(text[v.text_range()].split_whitespace().collect::<String>().as_str(), "nil" | "{}")
                })
                .count();
        // A `TriggerEvent` is often a hook other resources listen to, sent with
        // more than the resource's own handler reads (`ox_inventory:usedItem`).
        if fewest_sent > max && carried > max && net {
            let range = crate::TextRange::new(sent[max].text_range().start(), sent.last()?.text_range().end());
            return Some((
                "fivem/event-argument-count",
                range,
                format!("The handlers of `{shown}` take {max} argument(s), but {} are sent.", sent.len()),
            ));
        }
        if sent.len() < min && !open {
            return Some((
                "fivem/event-missing-arguments",
                call.text_range(),
                format!("The handlers of `{shown}` require {min} argument(s), but {} are sent.", sent.len()),
            ));
        }
        // fivem/event-argument-type: a literal or table sent where every
        // handler's `---@param` type surely takes no such value; a name a doc
        // types when none of its kinds fits.
        for (i, v) in sent.iter().enumerate() {
            let wants: Vec<&crate::luacats::DocType> =
                typed.iter().filter_map(|t| t.as_ref()?.get(i)?.as_ref()).collect();
            if wants.is_empty() || wants.len() != typed.len() {
                continue;
            }
            if let Some((range, tail)) = self.sent_against(v, &wants, call, text, names, types, config, path, None) {
                let want = crate::luacats::view(wants[0]);
                return Some((
                    "fivem/event-argument-type",
                    range,
                    format!("The handlers of `{shown}` take `{want}` here{tail}"),
                ));
            }
        }
        None
    }

    /// A type engine of the file: its types with what the workspace gives
    /// them (see `SendTypes`), and the classes `wants` name.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn file_engine<'t>(
        &self,
        t: &SendTypes<'t>,
        root: cfx_lua_syntax::SyntaxNode,
        names: &'t crate::Names,
        text: &'t str,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        wants: &[(String, DocType)],
    ) -> crate::types::FileTypes<'t> {
        let declared = t.declared.get_or_init(|| self.declared(path, t.overlay));
        let (aliases, ext) = t.base.get_or_init(|| {
            // A declared event's handler takes its parameters' types (G3), and
            // the classes they name: in a file that names a declared event.
            let mut named = t.globals.to_vec();
            if declared.events.iter().any(|(n, ..)| text.contains(n.as_str())) {
                named.extend(declared.events.iter().map(|(n, f, _)| (n.clone(), DocType::Fun(Box::new(f.clone())))));
            }
            let mut aliases = self.visible_aliases(path);
            let ext = if self.info(path).globals_unknown {
                Vec::new()
            } else {
                self.visible_classes(path, t.side, text, &aliases, t.calls, &named)
            };
            let far = self.far_aliases(&aliases, t.calls, &named, &ext);
            aliases.extend(far);
            (aliases, ext)
        });
        let mut types = crate::types::FileTypes::from_root(root, names, text)
            .with_config(config)
            .with_side(t.side.unwrap_or(FileSide::Unknown))
            .with_bridge(self.bridge_of(&path.to_string_lossy()))
            .with_game(self.game_of(&path.to_string_lossy()))
            .with_aliases(aliases)
            .with_classes(ext)
            .with_calls(t.calls)
            .with_globals(t.globals)
            .with_declared_fields(t.declared_fields)
            .with_declared(declared)
            .with_sql(t.sql)
            .with_methods(t.methods)
            .with_class_fields(t.fields);
        // The wanted classes, which the file need not name.
        if !wants.is_empty() {
            types = types.with_classes(&self.visible_classes(path, t.side, text, wants, &[], &[]));
        }
        types
    }

    /// A value sent where each of `wants` is the type taken: a table
    /// constructor against their table shape or class (fields it lacks in
    /// every one, a named field none has), a literal or a name a doc types
    /// against their kinds. The finding's range and the end of its message.
    /// `unchecked`: where the value is not weighed, with the end of a message
    /// saying so.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sent_against<'t>(
        &self,
        v: &cfx_lua_syntax::SyntaxNode,
        wants: &[&crate::luacats::DocType],
        call: &cfx_lua_syntax::SyntaxNode,
        text: &'t str,
        names: &'t crate::Names,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        mut unchecked: Option<&mut Vec<(crate::TextRange, String)>>,
    ) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let root = call.ancestors().last()?;
        if !wants.iter().all(|w| crate::types::FileTypes::concrete(w)) {
            unchecked = None;
        }
        let ctor = if v.kind() == TABLE_EXPR {
            Some(v.clone())
        } else {
            types
                .plain
                .get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[]))
                .sent_constructor(v)
        };
        if let Some(table) = ctor.filter(|_| wants.iter().all(|w| doc_accepts(w, "table") != Some(false))) {
            if self.info(path).globals_unknown {
                if let Some(out) = unchecked {
                    out.push((
                        v.text_range(),
                        ", but the data is not checked: the resource imports a file that cannot be read.".to_string(),
                    ));
                }
                return None;
            }
            // A local set to the constructor: found at the name sent.
            let named = table != *v;
            // The wanted classes, which the sending file need not name.
            let wanted: Vec<(String, crate::luacats::DocType)> =
                wants.iter().map(|w| (String::new(), (*w).clone())).collect();
            let types = self.file_engine(types, root.clone(), names, text, config, path, &wanted).weighing_inferred();
            let wants: Vec<crate::luacats::DocType> = wants.iter().map(|w| (*w).clone()).collect();
            if let Some(out) = unchecked
                && let [want] = wants.as_slice()
            {
                let mut fields = Vec::new();
                types.unchecked_against(&table, want, "", &mut fields);
                out.extend(fields.into_iter().map(|(r, p, w, settled)| {
                    let why = if settled {
                        "the value is not weighed (a local written again, an operator, a field no doc types)"
                    } else {
                        "the value's type is not settled"
                    };
                    (if named { v.text_range() } else { r }, format!(", but `{p}` (`{w}`) is not checked: {why}."))
                }));
            }
            return table_sent(&types, &table, &wants, v, named, text, "");
        }
        if let Some(out) = unchecked
            && sent_kind(v).is_none()
            && !types
                .plain
                .get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[]))
                .settled(v)
        {
            out.push((v.text_range(), ", but the data is not checked: its type is not settled.".to_string()));
        }
        let (kinds, what) = match sent_kind(v) {
            Some(kind) => (vec![kind], format!("a {kind}")),
            None => match types
                .plain
                .get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[]))
                .sent_kinds(v)
            {
                Some((kinds, shown)) if matches!(v.kind(), NAME_EXPR | INDEX_EXPR) => (kinds, format!("`{shown}`")),
                // Any other value (a call, an operator, a name the kinds do
                // not settle): what the type engine finds it surely is, as
                // a parameter takes it.
                _ => {
                    if self.info(path).globals_unknown {
                        return None;
                    }
                    // One engine a file for each set of wanted types.
                    let key: Vec<crate::luacats::DocType> = wants.iter().map(|w| (*w).clone()).collect();
                    if !types.by_wants.borrow().iter().any(|(k, _)| *k == key) {
                        let named: Vec<(String, crate::luacats::DocType)> =
                            key.iter().map(|w| (String::new(), w.clone())).collect();
                        let engine = self.file_engine(types, root, names, text, config, path, &named);
                        types.by_wants.borrow_mut().push((key.clone(), engine));
                    }
                    let engines = types.by_wants.borrow();
                    let engine = &engines.iter().find(|(k, _)| *k == key)?.1;
                    let found: Vec<(String, String)> =
                        wants.iter().map(|w| engine.doc_value_mismatch(v, w, false)).collect::<Option<_>>()?;
                    return Some((v.text_range(), format!(", but `{}` is sent.", found[0].0)));
                }
            },
        };
        if !kinds.iter().all(|kind| wants.iter().all(|w| doc_accepts(w, kind) == Some(false))) {
            return None;
        }
        Some((v.text_range(), format!(", but {what} is sent.")))
    }

    /// The NUI name or data field under the cursor, with what the resource's
    /// page has for it: an action sent (`SendNUIMessage({ action = '|' })`,
    /// `SendNui('|')`), a callback registered (`RegisterNUICallback('|')`), a
    /// field of the data sent with an action (`data = { | }`).
    pub fn nui_at(
        &self,
        path: &Path,
        parse: &crate::Parse,
        names: &crate::Names,
        text: &str,
        offset: crate::TextSize,
    ) -> Option<NuiAt> {
        use cfx_lua_syntax::SyntaxKind::*;
        let root = parse.syntax();
        let at = root.token_at_offset(offset);
        let string = [at.clone().left_biased(), at.clone().right_biased()]
            .into_iter()
            .flatten()
            .find(|t| t.kind() == STRING && t.text_range().start() < offset && offset <= t.text_range().end());
        // A place among a table constructor's entries: after `{` or `,`, or a
        // name being typed as an entry.
        let entry = || {
            let t = at.clone().left_biased()?;
            match t.parent()? {
                p if p.kind() == TABLE_EXPR => Some((p, None)),
                p if t.kind() == NAME && p.kind() == NAME_EXPR => {
                    let f = p.parent().filter(|f| f.kind() == FIELD_POS)?;
                    Some((f.parent().filter(|x| x.kind() == TABLE_EXPR)?, Some(t.text_range())))
                }
                _ => None,
            }
        };
        let table = if string.is_none() { Some(entry()?) } else { None };
        let (k, cx) = self.query_cx(path);
        if cx.side == FileSide::Server {
            return None;
        }
        let index = self.resources[cx.res?].nui.as_ref()?;
        let page = index.page.as_ref()?;
        let overlay = std::cell::OnceCell::new();
        let parts = |call: &cfx_lua_syntax::SyntaxNode| {
            let overlay = overlay.get_or_init(|| api::file_api_full(parse, text, names));
            let q = Q::new(self, Some((k.as_str(), overlay)));
            self.nui_parts(&q, &cx, text, names, page, call)
        };
        let call_of = |args: Option<cfx_lua_syntax::SyntaxNode>| {
            args.filter(|a| a.kind() == ARG_LIST)?.parent().filter(|c| c.kind() == CALL_EXPR)
        };
        let name_of = |n: &cfx_lua_syntax::SyntaxNode| {
            (n.kind() == LITERAL_EXPR)
                .then(|| crate::util::unquote(text[n.text_range()].trim()).map(str::to_string))
                .flatten()
        };
        if let Some(tok) = string {
            let lit = tok.parent().filter(|l| l.kind() == LITERAL_EXPR)?;
            let quoted = tok.text_range();
            let s = tok.text();
            let closed = s.len() >= 2 && s.ends_with(&s[..1]);
            let content = crate::TextRange::new(
                quoted.start() + crate::TextSize::from(1),
                if closed { quoted.end() - crate::TextSize::from(1) } else { quoted.end() },
            );
            if offset > content.end() {
                return None;
            }
            let written = text[content].to_string();
            let p = lit.parent()?;
            if p.kind() == ARG_LIST && p.first_child().as_ref() == Some(&lit) {
                let call = call_of(Some(p.clone()))?;
                let callee = call.first_child()?;
                let global = callee.kind() == NAME_EXPR
                    && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
                if global && matches!(text[callee.text_range()].trim(), "RegisterNUICallback" | "RegisterNuiCallback") {
                    let items = index
                        .requests
                        .iter()
                        .map(|(n, r)| (n.clone(), format!("{} call(s) in the NUI page", r.len())))
                        .collect();
                    let sites: Vec<(PathBuf, u32)> = index
                        .requests
                        .get(&written)
                        .map(|r| r.iter().map(|r| (r.file.clone(), r.offset)).collect())
                        .unwrap_or_default();
                    let hover = index.requests.get(&written).map(|r| {
                        let reply =
                            r.iter().filter_map(|r| page.reply.and_then(|i| r.generics.get(usize::from(i)))).next();
                        let reply = reply.map(|t| format!(", waiting for `{t}`")).unwrap_or_default();
                        format!(
                            "NUI callback: the page calls `{}('{written}')` {} time(s){reply}.",
                            page.request,
                            r.len()
                        )
                    });
                    return Some(NuiAt {
                        target: NuiTarget::Callback,
                        name: written,
                        range: content,
                        items,
                        sites,
                        hover,
                    });
                }
            }
            let call = if p.kind() == FIELD_NAMED {
                call_of(p.parent().filter(|t| t.kind() == TABLE_EXPR)?.parent())?
            } else {
                call_of(Some(p))?
            };
            let (action, _) = parts(&call)?;
            if action.as_ref() != Some(&lit) {
                return None;
            }
            let items = index
                .handlers
                .iter()
                .map(|(n, t)| (n.clone(), t.as_ref().map(|(shown, _)| shown.clone()).unwrap_or_default()))
                .collect();
            let sites = index.handler_sites.get(&written).cloned().unwrap_or_default();
            let hover = index.handlers.get(&written).map(|t| match t {
                Some((shown, ty)) => format!(
                    "NUI message: the page's `{}<{shown}>('{written}')` reads\n```lua\n{}\n```",
                    page.listen,
                    crate::luacats::view(ty)
                ),
                None => format!("NUI message: the page's `{}('{written}')` handles it.", page.listen),
            });
            return Some(NuiAt { target: NuiTarget::Action, name: written, range: content, items, sites, hover });
        }
        let (table, typed) = table?;
        let p = table.parent()?;
        let call = if p.kind() == FIELD_NAMED {
            call_of(p.parent().filter(|t| t.kind() == TABLE_EXPR)?.parent())?
        } else {
            call_of(Some(p))?
        };
        let (action, data) = parts(&call)?;
        if data.as_ref() != Some(&table) {
            return None;
        }
        let name = name_of(&action?)?;
        let Some(Some((_, ty))) = index.handlers.get(&name) else { return None };
        let ty = match ty {
            crate::luacats::DocType::Optional(t) => t.as_ref(),
            t => t,
        };
        let crate::luacats::DocType::Table(fields) = ty else { return None };
        let given: Vec<String> = crate::util::named_fields(&table).into_iter().map(|(k, _)| k).collect();
        let items = fields
            .iter()
            .filter_map(|f| match &f.key {
                crate::luacats::Key::Name(n) if !given.contains(n) => {
                    Some((n.clone(), format!("{}{}", crate::luacats::view(&f.ty), if f.optional { "?" } else { "" })))
                }
                _ => None,
            })
            .collect();
        Some(NuiAt {
            target: NuiTarget::Field,
            name,
            range: typed.unwrap_or(crate::TextRange::empty(offset)),
            items,
            sites: Vec::new(),
            hover: None,
        })
    }

    /// fivem/event-argument-field: a handler (`RegisterNetEvent('e',
    /// function(data) ... data.x ... end)`) reading a field of a parameter that
    /// no trigger of the event sends. Only when the name is a literal no other
    /// string repeats and no TypeScript source names, it starts with the
    /// handler's resource name (`res:...`; another resource's escrow files
    /// cannot be read), that resource is readable, and every trigger of the
    /// event is a `Trigger*Event` sending a table constructor there.
    pub(super) fn event_field_lints(
        &self,
        cx: &Cx,
        k: &str,
        text: &str,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        overlay: &api::FileApi,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        // The handler, and for a callback's (`lib.callback.register(name, fn)`)
        // the net event it travels as and the parameters before what is sent.
        let Some((name, func, callback)) = (|| {
            let callee = call.first_child()?;
            let callee_text = text[callee.text_range()].trim();
            let cb = crate::plugin::callback_call(callee_text).filter(|c| c.register && callee.kind() == INDEX_EXPR);
            if cb.is_none()
                && (callee.kind() != NAME_EXPR
                    || !matches!(callee_text, "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent"))
            {
                return None;
            }
            // A callback's object may be a local (`local ESX = exports.es_extended:getSharedObject()`).
            if cb.is_none() && !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range())) {
                return None;
            }
            let args: Vec<_> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
            let name =
                crate::util::unquote(text[args.first().filter(|a| a.kind() == LITERAL_EXPR)?.text_range()].trim())?
                    .to_string();
            let callback = match cb {
                Some(c) => Some((
                    format!("{}{name}", c.prefix),
                    match cx.side {
                        FileSide::Server => c.shift.0,
                        FileSide::Client => c.shift.1?,
                        _ => return None,
                    },
                )),
                None => None,
            };
            Some((name, args.get(1).filter(|f| f.kind() == FUNCTION_EXPR)?.clone(), callback))
        })() else {
            return out;
        };
        let res = match cx.res {
            Some(r)
                if !self.resources[r].escrow
                    && !self.resources[r].manifest.dynamic
                    && !self.duplicate_names.contains(&self.resources[r].name.to_lowercase()) =>
            {
                &self.resources[r]
            }
            _ => return out,
        };
        let own = name.split_once(':').is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(&res.name));
        // The name in another string: a function may wait for it or trigger
        // it (`registerAction('res:x', ...)`).
        let repeated = self.event_strings.contains_key(&name) || overlay.event_strings.contains(&name);
        if !own || repeated || self.ts_events.contains(&name) {
            return out;
        }
        let (event, shift) = callback.clone().unwrap_or_else(|| (name.clone(), 0));
        let (shown, name) = (name, event);
        let senders = if callback.is_some() { "waits" } else { "triggers" };
        // Every trigger, this file's as it is now (a callback's: every wait,
        // and no other function reaching it). A net trigger bound for the
        // other side (`TriggerClientEvent` of a name a server handler also
        // takes) never reaches this handler.
        let away = match cx.side {
            FileSide::Server => Some(FileSide::Client),
            FileSide::Client => Some(FileSide::Server),
            _ => None,
        };
        let mut sends: Vec<&api::EventSend> = Vec::new();
        for (path, e) in &self.files {
            let api = if path.as_str() == k { overlay } else { &e.api };
            let triggers = api.events_triggered.iter().filter(|(n, _)| *n == name).count();
            let before = sends.len();
            let mut skipped = 0;
            for s in api.event_sends.iter().filter(|s| s.name == name) {
                if away.is_some() && s.to == away {
                    skipped += 1;
                } else {
                    sends.push(s);
                }
            }
            if (callback.is_none() && sends.len() - before + skipped != triggers)
                || (callback.is_some() && triggers > 0)
            {
                return out;
            }
        }
        if sends.is_empty() {
            return out;
        }
        let params: Vec<cfx_lua_syntax::SyntaxToken> = func
            .descendants()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .filter(|t| t.kind() == NAME)
                    .collect()
            })
            .unwrap_or_default();
        let root = func.ancestors().last();
        for (i, param) in params.iter().enumerate().skip(shift) {
            let i = i - shift;
            // The fields sent here: every trigger sends a table constructor.
            let Some(mut sent) = sends
                .iter()
                .map(|s| match s.args.get(i) {
                    Some(fields) => fields.clone(),
                    None => None,
                })
                .collect::<Option<Vec<Vec<String>>>>()
                .map(|v| v.concat())
            else {
                continue;
            };
            let Some(d) = names.decls.iter().position(|d| d.range == param.text_range()) else { continue };
            let refs: Vec<&crate::NameRef> = names.refs.iter().filter(|r| r.target == crate::Target::Decl(d)).collect();
            if refs.iter().any(|r| r.access != crate::Access::Read) {
                continue;
            }
            let field_of = |r: &crate::TextRange| {
                let n = root
                    .as_ref()?
                    .covering_element(*r)
                    .into_token()?
                    .parent()?
                    .parent()
                    .filter(|e| e.kind() == INDEX_EXPR)?;
                let key = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
                let assigned = n.parent().is_some_and(|p| {
                    p.kind() == VAR_LIST || (p.kind() == COMPOUND_ASSIGN_STAT && p.first_child().as_ref() == Some(&n))
                });
                Some((key, assigned))
            };
            let fields: Vec<(cfx_lua_syntax::SyntaxToken, bool)> =
                refs.iter().filter_map(|r| field_of(&r.range)).collect();
            sent.extend(fields.iter().filter(|(_, a)| *a).map(|(k, _)| k.text().to_string()));
            sent.sort();
            sent.dedup();
            for (key, _) in fields.iter().filter(|(k, a)| !a && !sent.iter().any(|s| s == k.text())) {
                let near = near_field(key.text(), &sent).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                let what = sent.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ");
                let what = if what.is_empty() { "an empty table".to_string() } else { what };
                out.push((
                    "fivem/event-argument-field",
                    key.text_range(),
                    format!("The {senders} of `{shown}` send {what} here: no `{}`.{near}", key.text()),
                ));
            }
        }
        out
    }

    /// `RegisterNUICallback('x', function(data, cb) ... end)` against the
    /// page's requests for `x`: a field of `data` no request sends (each sends
    /// an object literal or names its data type), and `cb(v)` against the reply
    /// type the requests that use the reply wait for (all the same, written).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn nui_callback_lints<'t>(
        &self,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let Some((index, page, name, func)) = (|| {
            if cx.side == FileSide::Server || call.kind() != CALL_EXPR {
                return None;
            }
            let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
            if !matches!(text[callee.text_range()].trim(), "RegisterNUICallback" | "RegisterNuiCallback")
                || !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()))
            {
                return None;
            }
            let index = self.resources[cx.res?].nui.as_ref()?;
            let args: Vec<_> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
            let name =
                crate::util::unquote(text[args.first().filter(|a| a.kind() == LITERAL_EXPR)?.text_range()].trim())?
                    .to_string();
            let func = args.get(1).filter(|f| f.kind() == FUNCTION_EXPR)?.clone();
            Some((index, index.page.as_ref()?, name, func))
        })() else {
            return out;
        };
        // The handler's types as the engine reads them (`nui_callbacks`):
        // this rule reports their uses in the handler, the engine does not
        // (`Infer::nui_handler_param`).
        let Some((_, sig)) = self.nui_callbacks(path).into_iter().find(|(n, _)| *n == name) else { return out };
        let contract = index
            .contract_callbacks
            .contains_key(&name)
            .then(|| format!("{}['{name}']", page.callback_types.as_deref().unwrap_or_default()));
        let requests = index.requests.get(&name).map_or(&[][..], |r| r.as_slice());
        let params: Vec<cfx_lua_syntax::SyntaxToken> = func
            .descendants()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| l.descendants_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect())
            .unwrap_or_default();
        let decl_of = |i: usize| {
            let t = params.get(i)?;
            names.decls.iter().position(|d| d.range == t.text_range())
        };
        // The reads of a parameter, unless the handler assigns it.
        let reads = |d: usize| -> Option<Vec<crate::TextRange>> {
            let refs: Vec<&crate::NameRef> = names.refs.iter().filter(|r| r.target == crate::Target::Decl(d)).collect();
            if refs.iter().any(|r| r.access != crate::Access::Read) {
                return None;
            }
            Some(refs.iter().map(|r| r.range).collect())
        };
        let request = &page.request;
        let said = contract.clone().unwrap_or_else(|| format!("{request}('{name}')"));
        // The data's fields.
        fn field_names(t: &crate::luacats::DocType) -> Option<Vec<String>> {
            match t {
                crate::luacats::DocType::Table(fields) => fields
                    .iter()
                    .map(|f| match &f.key {
                        crate::luacats::Key::Name(n) => Some(n.clone()),
                        _ => None,
                    })
                    .collect(),
                crate::luacats::DocType::Union(ts) => {
                    ts.iter().map(field_names).collect::<Option<Vec<_>>>().map(|v| v.concat())
                }
                _ => None,
            }
        }
        let sent = sig.params.first().and_then(|p| p.ty.as_ref()).and_then(field_names);
        if let (Some(mut sent), Some(uses)) = (sent, decl_of(0).and_then(reads)) {
            let root = func.ancestors().last();
            let field_of = |r: &crate::TextRange| {
                let n = root
                    .as_ref()?
                    .covering_element(*r)
                    .into_token()?
                    .parent()?
                    .parent()
                    .filter(|e| e.kind() == INDEX_EXPR)?;
                // `data.x` as a value, not `data.x = v`.
                let key = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
                let assigned = n.parent().is_some_and(|p| {
                    p.kind() == VAR_LIST || (p.kind() == COMPOUND_ASSIGN_STAT && p.first_child().as_ref() == Some(&n))
                });
                Some((key, assigned))
            };
            let fields: Vec<(cfx_lua_syntax::SyntaxToken, bool)> = uses.iter().filter_map(field_of).collect();
            sent.extend(fields.iter().filter(|(_, a)| *a).map(|(k, _)| k.text().to_string()));
            sent.sort();
            sent.dedup();
            for (key, _) in fields.iter().filter(|(k, a)| !a && !sent.iter().any(|s| s == k.text())) {
                let near = near_field(key.text(), &sent).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                let what = if sent.is_empty() {
                    "no data".to_string()
                } else {
                    sent.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ")
                };
                out.push((
                    "fivem/nui-callback-field",
                    key.text_range(),
                    format!("The NUI page's `{said}` sends {what}: no `{}` here.{near}", key.text()),
                ));
            }
        }
        // The reply the engine gives `cb` (the requests' type, all the same).
        let want = match sig.params.get(1).and_then(|p| p.ty.as_ref()) {
            Some(crate::luacats::DocType::Fun(cb)) => cb.params.first().and_then(|p| p.ty.clone()),
            _ => None,
        };
        let Some(want) = want.filter(|t| !matches!(t, crate::luacats::DocType::Name(n) if n == "any")) else {
            return out;
        };
        // `cb`'s parameter is `reply?` (as the engine types it): a value that
        // may be nil is checked by the rest.
        let taken = crate::luacats::DocType::Optional(Box::new(want.clone()));
        let want = &want;
        let shown = requests
            .iter()
            .filter(|r| r.used)
            .find_map(|r| r.generics.get(usize::from(page.reply?)).cloned())
            .filter(|_| contract.is_none())
            .unwrap_or_else(|| crate::luacats::view(want));
        let head = contract.clone().unwrap_or_else(|| format!("{request}<{shown}>('{name}')"));
        let Some(uses) = decl_of(1).and_then(reads) else { return out };
        let root = func.ancestors().last();
        for r in uses {
            let Some(cb) = root
                .as_ref()
                .and_then(|n| n.covering_element(r).into_token())
                .and_then(|t| t.parent())
                .filter(|n| n.kind() == NAME_EXPR)
                .and_then(|n| n.parent())
                .filter(|c| c.kind() == CALL_EXPR)
            else {
                continue;
            };
            let Some(v) = cb.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().next()) else {
                continue;
            };
            if let Some((range, tail)) = self.sent_against(&v, &[&taken], &cb, text, names, types, config, path, None) {
                out.push((
                    "fivem/nui-callback-reply",
                    range,
                    format!("The NUI page's `{head}` waits for `{shown}` here{tail}"),
                ));
            }
        }
        out
    }

    /// The action and data a call sends the NUI page: `SendNUIMessage({ ... })`
    /// by the page library's keys, or a function sending its parameters as
    /// them.
    pub(super) fn nui_parts(
        &self,
        q: &Q,
        cx: &Cx,
        text: &str,
        names: &crate::Names,
        page: &crate::plugin::NuiPage,
        call: &cfx_lua_syntax::SyntaxNode,
    ) -> Option<(Option<cfx_lua_syntax::SyntaxNode>, Option<cfx_lua_syntax::SyntaxNode>)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child()?;
        let args = call
            .children()
            .find(|c| c.kind() == ARG_LIST)
            .filter(|a| a.first_token().is_some_and(|t| t.kind() == L_PAREN))?;
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let global =
            callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
        if global && text[callee.text_range()].trim() == "SendNUIMessage" {
            let fields = crate::util::named_fields(values.first()?);
            let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
            return Some((get(&page.action), get(&page.data)));
        }
        values
            .first()
            .filter(|f| f.kind() == LITERAL_EXPR && text[f.text_range()].trim_start().starts_with(['"', '\'']))?;
        let sent = self.nui_sender(q, cx, text, names, &callee);
        let arg = |k: &str| sent.iter().find(|(f, _)| f == k).and_then(|(_, i)| values.get(usize::from(*i)).cloned());
        Some((arg(&page.action), arg(&page.data)))
    }

    /// The NUI page's side of `SendNUIMessage({ action = 'x', data = v })`, of
    /// a call to a function sending it (`SendNui('x', v)`) and of
    /// `RegisterNUICallback('x', cb)`, by the page library a plugin describes
    /// (its listener, request and message keys): an action the page has no
    /// listener for, the data against the type that listener reads, a
    /// callback the page never requests. Only when every listener and request
    /// of the page was read.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn nui_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        senders: &mut HashMap<String, Vec<(String, u8)>>,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        let mut out = Vec::new();
        let found = self.nui_call_lint(q, cx, text, names, call, senders, types, config, path, &mut out);
        out.splice(0..0, found);
        out
    }

    /// `nui_lint` for one call: its finding; the payload's unchecked fields
    /// go to `unchecked`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn nui_call_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        senders: &mut HashMap<String, Vec<(String, u8)>>,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        unchecked: &mut Vec<(&'static str, crate::TextRange, String)>,
    ) -> Option<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        if cx.side == FileSide::Server || call.kind() != CALL_EXPR {
            return None;
        }
        let index = self.resources[cx.res?].nui.as_ref().filter(|p| !p.handlers.is_empty())?;
        let page = index.page.as_ref()?;
        let callee = call.first_child()?;
        let args = call
            .children()
            .find(|c| c.kind() == ARG_LIST)
            .filter(|a| a.first_token().is_some_and(|t| t.kind() == L_PAREN))?;
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let global =
            callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
        let callee_text = text[callee.text_range()].trim();
        if global && matches!(callee_text, "RegisterNUICallback" | "RegisterNuiCallback") {
            let first = values.first().filter(|f| f.kind() == LITERAL_EXPR)?;
            let name = crate::util::unquote(text[first.text_range()].trim())?;
            if !index.calls_known || index.requests.is_empty() || index.requests.contains_key(name) {
                return None;
            }
            let near = near_field(name, &index.requests.keys().cloned().collect::<Vec<_>>())
                .map(|n| format!(" Did you mean `{n}`?"))
                .unwrap_or_default();
            let request = &page.request;
            return Some((
                "fivem/nui-callback-uncalled",
                first.text_range(),
                format!("The NUI page never calls `{request}('{name}')`: nothing reaches this callback.{near}"),
            ));
        }
        if !index.handlers_known {
            return None;
        }
        let (action, data) = if global && callee_text == "SendNUIMessage" {
            let fields = crate::util::named_fields(values.first()?);
            let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
            (get(&page.action)?, get(&page.data))
        } else {
            // Only a call whose first argument is a string may name an action.
            values
                .first()
                .filter(|f| f.kind() == LITERAL_EXPR && text[f.text_range()].trim_start().starts_with(['"', '\'']))?;
            let sent =
                senders.entry(callee_text.to_string()).or_insert_with(|| self.nui_sender(q, cx, text, names, &callee));
            let arg =
                |k: &str| sent.iter().find(|(f, _)| f == k).and_then(|(_, i)| values.get(usize::from(*i)).cloned());
            (arg(&page.action)?, arg(&page.data))
        };
        if action.kind() != LITERAL_EXPR {
            return None;
        }
        let name = crate::util::unquote(text[action.text_range()].trim())?;
        let listen = &page.listen;
        match index.handlers.get(name) {
            None => {
                let near = near_field(name, &index.handlers.keys().cloned().collect::<Vec<_>>())
                    .map(|n| format!(" Did you mean `{n}`?"))
                    .unwrap_or_default();
                Some((
                    "fivem/nui-message-unhandled",
                    action.text_range(),
                    format!("The NUI page has no `{listen}('{name}')`: nothing handles this message.{near}"),
                ))
            }
            Some(Some((shown, want))) => {
                let code = "fivem/nui-payload-unchecked";
                let mut skipped = Vec::new();
                let on = config.rule_on(code);
                let found = self.sent_against(
                    &data?,
                    &[want],
                    call,
                    text,
                    names,
                    types,
                    config,
                    path,
                    on.then_some(&mut skipped),
                );
                let head = format!("The NUI page's `{listen}('{name}')` reads `{shown}` here");
                unchecked.extend(skipped.into_iter().map(|(range, tail)| (code, range, format!("{head}{tail}"))));
                let (range, tail) = found?;
                Some(("fivem/nui-message-type", range, format!("{head}{tail}")))
            }
            Some(None) => None,
        }
    }

    /// The fields a called function sends the NUI page from its parameters
    /// (`function SendNui(method, data) SendNUIMessage({ action = method, data
    /// = data }) end`): every function the name may hold sends the same ones.
    pub(super) fn nui_sender(
        &self,
        q: &Q,
        cx: &Cx,
        text: &str,
        names: &crate::Names,
        callee: &cfx_lua_syntax::SyntaxNode,
    ) -> Vec<(String, u8)> {
        let Some((root, fields)) = crate::assist::chain(text, names, callee) else { return Vec::new() };
        let r = fields.into_iter().fold(root, |r, f| Ref::Field(Box::new(r), f));
        q.budget.set(BUDGET);
        if !q.funcs_complete(&r, cx, &mut HashSet::default()) {
            return Vec::new();
        }
        let mut found = Vec::new();
        q.funcs_of_ref(&r, cx, &mut found, &mut HashSet::default());
        let Some((first, _)) = found.first() else { return Vec::new() };
        if found.iter().all(|(f, _)| f.nui == first.nui && !f.method) { first.nui.clone() } else { Vec::new() }
    }

    pub(super) fn net_event_local_only(
        &self,
        call: &cfx_lua_syntax::SyntaxNode,
        text: &str,
        cx: &Cx,
        overlay: &api::FileApi,
    ) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let first =
            call.children().find(|c| c.kind() == ARG_LIST)?.children().next().filter(|f| f.kind() == LITERAL_EXPR)?;
        let name = crate::util::unquote(text[first.text_range()].trim())?;
        // The stored summary of this file is replaced by the current one.
        let stored = self.files.get(cx.file.as_str()).map(|e| &e.api);
        let count = |map: &HashMap<String, usize>, own: &dyn Fn(&api::FileApi) -> bool| {
            let total = map.get(name).copied().unwrap_or(0);
            let before = usize::from(stored.is_some_and(own));
            total - before.min(total) + usize::from(own(overlay))
        };
        let server_bound = count(&self.server_bound, &|a| a.server_bound.iter().any(|n| n == name));
        let fired = count(&self.fired_locally, &|a| a.fired_locally.iter().any(|n| n == name));
        let strings = count(&self.event_strings, &|a| a.event_strings.iter().any(|n| n == name));
        if server_bound > 0 || fired == 0 || strings > 0 || self.ts_events.contains(name) {
            return None;
        }
        let escrow = |res: &str| self.by_name.get(&res.to_lowercase()).is_some_and(|&id| self.resources[id].escrow);
        if cx.res.is_some_and(|id| self.resources[id].escrow) || name.split(':').next().is_some_and(escrow) {
            return None;
        }
        Some((
            first.text_range(),
            format!(
                "Only server code fires `{name}` (`TriggerEvent`), but `RegisterNetEvent` lets every client send it too: use `AddEventHandler` unless clients should."
            ),
        ))
    }
}
