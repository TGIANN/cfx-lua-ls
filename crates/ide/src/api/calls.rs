//! Calls: the references a call makes, and the exports and events it
//! registers or sends.

use super::*;

impl Builder<'_> {
    pub(super) fn call(&mut self, call: &SyntaxNode) {
        let Some(callee) = call.first_child() else { return };
        let a = args(call);
        let first_string = a.first().and_then(|x| literal_string(self.text, x));
        let first_offset = a.first().map(|x| u32::from(x.text_range().start())).unwrap_or(0);
        let doc = || {
            call.parent()
                .filter(|p| p.kind() == CALL_STAT)
                .map(|p| leading_doc(self.text, p.text_range()))
                .unwrap_or_default()
        };
        let global =
            callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| is_global(self.names, t.text_range()));
        let callee_text = &self.text[callee.text_range()];
        // `local exports = assert(exports)`: still the global.
        let global = global || (callee_text == "exports" && is_exports(self.text, self.names, &callee));
        if global {
            match callee_text {
                "exports" => {
                    let value = match a.get(1) {
                        Some(rowan::NodeOrToken::Node(v)) => self.reference(v, 0),
                        _ => Ref::Unknown,
                    };
                    if let Some(name) = first_string {
                        let doc = doc();
                        self.api.exports.push(ExportDef { name, value, offset: first_offset, doc });
                        return;
                    }
                    // `exports(name, fn)` inside a function taking both: a wrapper.
                    let arg_name = |i: usize| match a.get(i) {
                        Some(rowan::NodeOrToken::Node(n)) if n.kind() == NAME_EXPR => {
                            Some(self.text[n.text_range()].to_string())
                        }
                        _ => None,
                    };
                    let (k, v) = (arg_name(0), arg_name(1));
                    if let (Some(k), Some(v)) = (&k, &v)
                        && let Some(body) = Self::enclosing_body(call)
                    {
                        let key_param = Self::param_index(&body, k) == Some(0);
                        // `exports(upperName, fn)` with `fn` the second parameter.
                        let derived = !key_param && Self::param_index(&body, v) == Some(1);
                        if key_param || derived {
                            self.wrappers.push((body.text_range().start(), Wrapper { resource: None, derived }));
                            return;
                        }
                    }
                    // `for k, v in pairs(T) do exports(k, v) end`.
                    if let Some(k) = k
                        && let Some(table) = pairs_table(call, &k)
                    {
                        let r = self.reference(&table, 0);
                        self.api.exports_from.push(r);
                    }
                    self.api.dynamic_exports = true;
                }
                // `SendNUIMessage({ k = p })` with parameters of the function it
                // is in: a function other code sends the page through.
                "SendNUIMessage" => {
                    if let Some(rowan::NodeOrToken::Node(t)) = a.first()
                        && let Some(body) = Self::enclosing_body(call)
                    {
                        let fields: Vec<(String, u8)> = crate::util::named_fields(t)
                            .into_iter()
                            .filter(|(_, v)| v.kind() == NAME_EXPR)
                            .filter_map(|(k, v)| {
                                Some((k, u8::try_from(Self::param_index(&body, &self.text[v.text_range()])?).ok()?))
                            })
                            .collect();
                        if !fields.is_empty() {
                            self.nui_senders.push((body.text_range().start(), fields));
                        }
                    }
                }
                "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent" => {
                    if let Some(name) = first_string.clone() {
                        if let Some(rowan::NodeOrToken::Node(v)) = a.get(1) {
                            let handler = self.reference(v, 0);
                            self.api.event_handlers.push((name.clone(), handler, false));
                        }
                        self.api.events_handled.push((name, first_offset));
                    }
                }
                "TriggerEvent"
                | "TriggerServerEvent"
                | "TriggerClientEvent"
                | "TriggerLatentClientEvent"
                | "TriggerLatentServerEvent" => {
                    if let Some(name) = first_string.clone() {
                        let list = match callee_text {
                            "TriggerEvent" => Some(&mut self.api.fired_locally),
                            "TriggerServerEvent" | "TriggerLatentServerEvent" => Some(&mut self.api.server_bound),
                            _ => None,
                        };
                        if let Some(list) = list
                            && !list.contains(&name)
                        {
                            list.push(name.clone());
                        }
                        let skip = match callee_text {
                            "TriggerEvent" | "TriggerServerEvent" => 1,
                            "TriggerClientEvent" | "TriggerLatentServerEvent" => 2,
                            _ => 3,
                        };
                        let sent = a.get(skip..).unwrap_or_default();
                        let spread =
                            matches!(sent.last(), Some(rowan::NodeOrToken::Node(n)) if crate::util::multi_value(n));
                        let args = sent
                            .iter()
                            .map(|v| match v {
                                rowan::NodeOrToken::Node(t) if t.kind() == TABLE_EXPR => table_keys(t),
                                _ => None,
                            })
                            .collect();
                        let to = match callee_text {
                            "TriggerServerEvent" | "TriggerLatentServerEvent" => {
                                Some(crate::manifest::FileSide::Server)
                            }
                            "TriggerClientEvent" | "TriggerLatentClientEvent" => {
                                Some(crate::manifest::FileSide::Client)
                            }
                            _ => None,
                        };
                        self.api.event_sends.push(EventSend { name: name.clone(), args, spread, to });
                        self.api.events_triggered.push((name, first_offset));
                    }
                }
                _ => {}
            }
        }
        // A callback's handler (`lib.callback.register(name, fn)`): kept with
        // the event handlers under the net event the callback travels as.
        if self.callback(call, &callee, true).or_else(|| self.callback(call, &callee, false)).is_some() {
            self.callback_names.push(first_offset);
        }
        if let Some(event) = self.callback(call, &callee, true)
            && let Some(rowan::NodeOrToken::Node(v)) = a.get(1)
        {
            // A handler handing its result to a function (`cb(result)`).
            if let Some(c) = crate::plugin::callback_call(callee_text).filter(|c| !c.returns && c.shift.0 > 0)
                && let Some(d) = self.param_decl(v, c.shift.0 - 1)
            {
                self.cb_params.insert(d, event.clone());
            }
            let r = self.reference(v, 0);
            self.api.event_handlers.push((event, r, false));
        }
        // `cb(result)` in such a handler: the callback's result.
        if callee.kind() == NAME_EXPR
            && let Some(event) = callee.first_token().and_then(|t| match name_target(self.names, t.text_range()) {
                Some(Target::Decl(d)) => self.cb_params.get(&(d as u32)).cloned(),
                _ => None,
            })
            && let Some(rowan::NodeOrToken::Node(v)) = a.first()
            && v.kind() != LITERAL_EXPR
        {
            // A table, else `Unknown`: the result is not known.
            let r = self.reference(v, 0);
            let r = if matches!(r, Ref::Table(_)) { r } else { Ref::Unknown };
            self.api.callback_sent.push((event, r));
        }
        // What a callback's waiting call sends (after the name, the delay or
        // the result's function), as for `Trigger*Event`.
        if let Some(event) = self.callback(call, &callee, false)
            && let Some(c) = crate::plugin::callback_call(callee_text)
        {
            let mut skip = Some(c.skip);
            if c.optional_cb {
                skip = match a.get(c.skip - 1) {
                    Some(rowan::NodeOrToken::Node(n)) if n.kind() == FUNCTION_EXPR => skip,
                    Some(rowan::NodeOrToken::Node(n)) if matches!(n.kind(), LITERAL_EXPR | TABLE_EXPR) => {
                        Some(c.skip - 1)
                    }
                    None => Some(c.skip - 1),
                    // A name there may be the function: what is sent is not known.
                    _ => None,
                };
            }
            let sent = skip.map(|s| a.get(s..).unwrap_or_default()).unwrap_or_default();
            let spread = skip.is_none()
                || matches!(sent.last(), Some(rowan::NodeOrToken::Node(n)) if crate::util::multi_value(n));
            let args = sent
                .iter()
                .map(|v| match v {
                    rowan::NodeOrToken::Node(t) if t.kind() == TABLE_EXPR => table_keys(t),
                    _ => None,
                })
                .collect();
            // The result's function: its first parameter is the result.
            if let Some(i) = c.result_arg
                && let Some(rowan::NodeOrToken::Node(f)) = a.get(i)
                && let Some(d) = self.param_decl(f, 0)
            {
                self.inner.insert(d, Ref::Callback(event.clone()));
            }
            self.api.event_sends.push(EventSend { name: event, args, spread, to: None });
        }
        // A system's event functions (`aiLib.onClientEvent`); a callback
        // travels as the net event `<callback prefix><name>`.
        if callee.kind() == INDEX_EXPR
            && let Some(root) = callee.first_child().filter(|r| r.kind() == NAME_EXPR)
            && root.first_token().is_some_and(|t| is_global(self.names, t.text_range()))
            && let Some(call) = crate::plugin::event_call(callee_text)
            && let Some(name) = first_string.clone()
        {
            let event = if call.callback { format!("{}{name}", crate::plugin::callback_prefix()) } else { name };
            if call.handler {
                if !call.callback
                    && let Some(rowan::NodeOrToken::Node(v)) = a.get(1)
                {
                    let r = self.reference(v, 0);
                    self.api.event_handlers.push((event.clone(), r, call.sender_first));
                }
                self.api.events_handled.push((event, first_offset));
            } else {
                if call.server_bound && !self.api.server_bound.contains(&event) {
                    self.api.server_bound.push(event.clone());
                }
                self.api.events_triggered.push((event, first_offset));
            }
        }
        // `wrapper('Name', value)`: a function whose name says export.
        let last = callee_text.rsplit(['.', ':']).next().unwrap_or("");
        // A name computed at run time; not a table (`server_exports { ... }` in a manifest).
        let computed = matches!(a.first(), Some(rowan::NodeOrToken::Node(n)) if matches!(n.kind(), NAME_EXPR | INDEX_EXPR | CALL_EXPR | METHOD_CALL_EXPR | BINARY_EXPR | PAREN_EXPR));
        if last != "exports" && last.to_ascii_lowercase().contains("export") && first_string.is_none() && computed {
            let callee_ref = self.reference(&callee, 0);
            if !self.api.dynamic_export_calls.contains(&callee_ref) {
                self.api.dynamic_export_calls.push(callee_ref);
            }
        }
        if last != "exports"
            && last.to_ascii_lowercase().contains("export")
            && let Some(name) = first_string
        {
            let value = match a.get(1) {
                Some(rowan::NodeOrToken::Node(v)) => self.reference(v, 0),
                _ => Ref::Unknown,
            };
            let callee_ref = self.reference(&callee, 0);
            let doc = doc();
            self.api.export_calls.push(ExportCall { callee: callee_ref, name, value, offset: first_offset, doc });
        }
    }

    /// `'__cfx_export_res_%s'` inside a function: a wrapper for `res`.
    pub(super) fn export_event(&mut self, t: &SyntaxToken) {
        let Some(s) = string_value(self.text, t) else { return };
        let Some(rest) = s.strip_prefix("__cfx_export_") else { return };
        self.api.export_events.push(s.clone());
        if let Some(res) = rest.strip_suffix("_%s")
            && let Some(parent) = t.parent()
            && let Some(body) = Self::enclosing_body(&parent)
        {
            self.wrappers
                .push((body.text_range().start(), Wrapper { resource: Some(res.to_string()), derived: false }));
        }
    }
}
