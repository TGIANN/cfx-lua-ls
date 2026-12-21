//! LuaLS's rules about control flow and dead code: `unreachable-code`,
//! `redundant-return`, `unused-function`, and `ambiguity-1`.

use super::{Fix, Linter, Tag};
use crate::TextRange;
use crate::names::{Access, Attrib, DeclKind, Target};
use crate::util::trimmed;
use cfx_lua_syntax::SyntaxKind::{self, *};
use cfx_lua_syntax::SyntaxNode;
use crate::fx::HashMap;

/// `.tlua` local lists (`docs/TLUA.md`, Grammar notes): a type after an
/// untyped local is not read (`---@type` lists the locals in order), and in
/// `local f: fun(): A, B = g` the `fun` returns one value, so `B` is a second
/// local.
fn local_list(l: &mut Linter, n: &SyntaxNode) {
    let mut untyped: Option<String> = None;
    let mut previous: Option<crate::luacats::DocType> = None;
    for local in n.children().filter(|c| c.kind() == LOCAL_NAME) {
        let Some(name) = local.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
        let annotation = crate::tlua::annotation(&local).map(|(t, _)| t);
        match (&annotation, &untyped) {
            (Some(_), Some(first)) => {
                let range = local.children().find(|c| c.kind() == TYPE_ANNOT).map_or(local.text_range(), |a| a.text_range());
                l.push(
                    "typed-after-untyped",
                    range,
                    format!("`{}` is typed after `{first}`, which is not: a local list is typed only up to its first local without a type. Type `{first}` too, or declare `{}` in its own `local`.", name.text(), name.text()),
                );
            }
            (Some(_), None) => {}
            (None, _) => {
                let looks_like_type = name.text().starts_with(|c: char| c.is_ascii_uppercase()) || matches!(name.text(), "any" | "boolean" | "number" | "integer" | "string" | "table" | "function" | "thread" | "userdata");
                if looks_like_type && matches!(&previous, Some(crate::luacats::DocType::Fun(f)) if !f.rets.is_empty()) {
                    l.push("fun-return-local", name.text_range(), format!("`{}` is a second local here: a `fun` type in a local list returns one value. For more, write the type in parentheses: `(fun(): A, {})`.", name.text(), name.text()));
                }
                untyped.get_or_insert_with(|| name.text().to_string());
            }
        }
        previous = annotation;
    }
}

/// Where the line holding `stat` starts, and its indentation.
fn line_start(text: &str, stat: &SyntaxNode) -> (crate::TextSize, String) {
    let start = usize::from(stat.text_range().start());
    let line = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let indent: String = text[line..start].chars().take_while(|c| c.is_whitespace()).collect();
    ((line as u32).into(), indent)
}

/// `A, fun(a: B, c: D): E, F` -> `A`, `fun(a: B, c: D): E`, `F`: commas outside brackets.
fn split_top(list: &str) -> Vec<String> {
    let (mut out, mut depth, mut cur) = (Vec::new(), 0i32, String::new());
    for c in list.chars() {
        match c {
            '(' | '<' | '{' | '[' => depth += 1,
            ')' | '>' | '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur.trim().to_string());
    out
}

/// table-shape: a `.tlua` local made from a table constructor with no type
/// has the constructor's shape, as a TypeScript object literal: a field it
/// does not list, or an element / computed key when it lists none, is not
/// added later. A function put in a field (`function t.f()`, `t.f = f`)
/// declares it and stays allowed: a module table's functions. The fix types
/// the local from what is written: `E[]`, `table<K, V>` or `{ a: A }`.
fn table_shape(l: &mut Linter, stat: &SyntaxNode) {
    enum Write {
        Field(String, SyntaxNode),
        /// `t[#t + 1] = v`, `table.insert(t, v)`.
        Append(SyntaxNode),
        Keyed(SyntaxNode, SyntaxNode),
    }
    let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|e| e.children().collect()).unwrap_or_default();
    // A local list is typed only up to its first local without a type.
    let mut typable = true;
    for (i, local) in stat.children().filter(|c| c.kind() == LOCAL_NAME).enumerate() {
        let first_untyped = typable;
        typable = typable && local.children().any(|c| c.kind() == TYPE_ANNOT);
        let Some(table) = values.get(i).filter(|v| v.kind() == TABLE_EXPR) else { continue };
        if local.children().any(|c| c.kind() == TYPE_ANNOT) {
            continue;
        }
        let Some(name) = local.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
        let Some(d) = l.names.decls.iter().position(|x| x.range == name.text_range()) else { continue };
        // `.lua`: `---@type T` / `---@class T` above the statement types it.
        if !l.tlua && l.types().local_doc_typed(d) {
            continue;
        }
        // `local list = {}` only appended to: `E[]`, as TypeScript's evolving array.
        if l.types().evolving_array(d) {
            continue;
        }
        let fields: Vec<SyntaxNode> = table.children().filter(|c| matches!(c.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS)).collect();
        let keys: Vec<String> = fields.iter().filter_map(|f| crate::fields::table_key(f).map(|k| k.0)).collect();
        // Elements or computed keys in the constructor: an array or a map, open to more.
        let open = fields.iter().any(|f| f.kind() == FIELD_POS || (f.kind() == FIELD_INDEXED && crate::fields::table_key(f).is_none()));
        let is_function = |v: &SyntaxNode| {
            v.kind() == FUNCTION_EXPR
                || (v.kind() == NAME_EXPR
                    && l.names.refs.iter().any(|r| r.range == v.text_range() && matches!(r.target, Target::Decl(x) if l.names.decls[x].kind == DeclKind::LocalFunction)))
                || l.types().function_value(v)
        };
        let mut found: Vec<(TextRange, String)> = Vec::new();
        let mut writes: Vec<Write> = Vec::new();
        // Functions put in it: a type written by the fix would have to list them.
        let mut functions = false;
        for r in l.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let parent = l.root.covering_element(r.range).into_token().and_then(|t| t.parent());
            if parent.as_ref().is_some_and(|p| p.kind() == FUNC_NAME) {
                functions = true;
                continue;
            }
            let Some(var) = parent.filter(|v| v.kind() == NAME_EXPR) else { continue };
            let Some(up) = var.parent() else { continue };
            // `table.insert(t, v)`
            if up.kind() == ARG_LIST
                && up.children().next().is_some_and(|a| a == var)
                && up.parent().and_then(|c| c.first_child()).is_some_and(|f| l.src(trimmed(&f).unwrap_or(f.text_range())) == "table.insert")
            {
                if !open {
                    found.push((up.parent().map_or(var.text_range(), |c| c.text_range()), "an element".to_string()));
                    if let Some(v) = up.children().last().filter(|v| *v != var) {
                        writes.push(Write::Append(v));
                    }
                }
                continue;
            }
            let Some(list) = up.parent().filter(|p| p.kind() == VAR_LIST) else { continue };
            if up.kind() != INDEX_EXPR || up.first_child().as_ref() != Some(&var) {
                continue;
            }
            let pos = list.children().position(|v| v == up).unwrap_or(0);
            let value = list.parent().and_then(|st| st.children().find(|c| c.kind() == EXPR_LIST)).and_then(|e| e.children().nth(pos));
            if value.as_ref().is_some_and(is_function) {
                functions = true;
                continue;
            }
            match crate::fields::key(&up) {
                Some((key, range, _)) if !keys.contains(&key) => {
                    found.push((range, format!("field `{key}`")));
                    if let Some(v) = value {
                        writes.push(Write::Field(key, v));
                    }
                }
                Some(_) => {}
                None if !open => {
                    let key = up.children().nth(1);
                    let append = key.as_ref().is_some_and(|k| {
                        k.kind() == BINARY_EXPR && l.src(k.text_range()).replace(' ', "") == format!("#{}+1", name.text())
                    });
                    found.push((up.text_range(), if append { "an element" } else { "a computed key" }.to_string()));
                    match (value, key) {
                        (Some(v), _) if append => writes.push(Write::Append(v)),
                        (Some(v), Some(k)) => writes.push(Write::Keyed(k, v)),
                        _ => {}
                    }
                }
                None => {}
            }
        }
        if found.is_empty() {
            continue;
        }
        let ty = if functions || !first_untyped { None } else { shape_text(l, &fields, &writes, found.len()) };
        let made = if fields.is_empty() { "`{}`".to_string() } else { "a constructor that does not list it".to_string() };
        // `.lua`: the type goes on a `---@type` line above a one-local statement.
        let lua_line = (!l.tlua && i == 0 && stat.children().filter(|c| c.kind() == LOCAL_NAME).count() == 1).then(|| line_start(l.text, stat));
        let mut fix = ty.as_ref().and_then(|t| {
            let edit = if l.tlua {
                (TextRange::empty(name.text_range().end()), format!(": {t}"))
            } else {
                let (at, indent) = lua_line.clone()?;
                (TextRange::empty(at), format!("{indent}---@type {t}\n"))
            };
            Some(Fix { title: format!("Type `{}` as `{t}`", name.text()), edits: vec![edit] })
        });
        for (range, what) in found {
            let example = ty.as_ref().map(|t| if l.tlua { format!(" (`local {}: {t} = ...`)", name.text()) } else { format!(" (`---@type {t}` above it)") });
            let msg = format!(
                "`{}` is made from {made}: a table gets its type where it is made, so {what} is not added later. List it in the constructor or give `{}` a type{}.",
                name.text(),
                name.text(),
                example.unwrap_or_default()
            );
            match fix.take() {
                Some(f) => l.push_fix("table-shape", range, msg, f),
                None => l.push("table-shape", range, msg),
            }
        }
    }

    /// The type the writes give the table with its constructor: every
    /// write's value known, one kind of write only.
    fn shape_text(l: &Linter, fields: &[SyntaxNode], writes: &[Write], found: usize) -> Option<String> {
        if writes.len() != found {
            return None;
        }
        let t = l.types();
        let item = |s: String| if s.contains('|') || s.ends_with('?') { format!("({s})[]") } else { format!("{s}[]") };
        match writes {
            [Write::Append(_), ..] => {
                let vs: Vec<SyntaxNode> = writes.iter().map(|w| if let Write::Append(v) = w { Some(v.clone()) } else { None }).collect::<Option<_>>()?;
                (fields.is_empty()).then_some(())?;
                Some(item(t.values_text(&vs)?))
            }
            [Write::Keyed(..), ..] => {
                let (ks, vs): (Vec<SyntaxNode>, Vec<SyntaxNode>) =
                    writes.iter().map(|w| if let Write::Keyed(k, v) = w { Some((k.clone(), v.clone())) } else { None }).collect::<Option<Vec<_>>>()?.into_iter().unzip();
                (fields.is_empty()).then_some(())?;
                let k = t.values_text(&ks)?;
                (!k.ends_with('?') && !k.contains("nil")).then_some(())?;
                Some(format!("table<{k}, {}>", t.values_text(&vs)?))
            }
            [Write::Field(..), ..] => {
                // (name, values, made with the table): a field written only
                // later is optional, as the constructor does not give it.
                let mut names: Vec<(String, Vec<SyntaxNode>, bool)> = Vec::new();
                for f in fields {
                    let (Some((k, ..)), Some(v)) = (crate::fields::table_key(f), f.children().last()) else { return None };
                    names.push((k, vec![v], true));
                }
                for w in writes {
                    let Write::Field(k, v) = w else { return None };
                    match names.iter_mut().find(|(n, ..)| n == k) {
                        Some((_, vs, _)) => vs.push(v.clone()),
                        None => names.push((k.clone(), vec![v.clone()], false)),
                    }
                }
                let parts: Vec<String> = names
                    .iter()
                    .map(|(k, vs, made)| {
                        let v = t.values_text(vs)?;
                        Some(match (v.strip_suffix('?'), made) {
                            (Some(inner), _) => format!("{k}?: {inner}"),
                            (None, false) => format!("{k}?: {v}"),
                            (None, true) => format!("{k}: {v}"),
                        })
                    })
                    .collect::<Option<_>>()?;
                Some(format!("{{ {} }}", parts.join(", ")))
            }
            [] => None,
        }
    }
}

pub(super) fn node(l: &mut Linter, n: &SyntaxNode) {
    match n.kind() {
        BLOCK if n.parent().is_some_and(|p| matches!(p.kind(), FUNC_BODY | SOURCE_FILE)) => unreachable(l, n),
        RETURN_STAT => redundant_return(l, n),
        PARAM if l.ctx.config.tlua_profile && l.enabled("implicit-any") && l.types().implicit_any(n) => {
            let name = n.first_token().map(|t| t.text().to_string()).unwrap_or_default();
            let msg = if l.tlua {
                format!("Parameter `{name}` has no type: write one (`{name}: any` to take anything).")
            } else {
                format!("Parameter `{name}` has no type: write `---@param {name} T` above the function (`any` to take anything).")
            };
            l.push("implicit-any", n.text_range(), msg);
        }
        FUNC_BODY if l.ctx.config.tlua_profile && l.enabled("missing-return-type") && l.types().missing_return_type(n) => {
            let holder = n.parent();
            let name = holder.as_ref().and_then(|h| h.children().find(|c| c.kind() == FUNC_NAME).map(|f| (f.text_range(), f.text().to_string())).or_else(|| {
                h.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).map(|t| (t.text_range(), t.text().to_string()))
            }));
            // `local f = function`, `{ f = function }`: reported at `function`,
            // named by where it is put.
            let name = name.or_else(|| {
                let h = holder.as_ref()?;
                let kw = h.children_with_tokens().find(|e| e.kind() == FUNCTION_KW)?.text_range();
                let place = h.parent()?;
                let text = match place.kind() {
                    FIELD_NAMED => place.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?.text().to_string(),
                    EXPR_LIST => {
                        let i = place.children().position(|c| c == *h)?;
                        let stat = place.parent()?;
                        match stat.kind() {
                            LOCAL_STAT => stat.children().filter(|c| c.kind() == LOCAL_NAME).nth(i)?.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?.text().to_string(),
                            ASSIGN_STAT => stat.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i)?.text().to_string(),
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                Some((kw, text.trim().to_string()))
            });
            let how = if l.tlua { "write `): T` after its parameters (`): any` to return anything)" } else { "write `---@return T` above it (`any` to return anything)" };
            let (range, msg) = match name {
                Some((range, name)) => (range, format!("Function `{name}` returns a value but has no return type: {how}.")),
                None => {
                    let kw = holder.as_ref().and_then(|h| h.children_with_tokens().find(|e| e.kind() == FUNCTION_KW)).map_or(n.text_range(), |e| e.text_range());
                    (kw, format!("This function returns a value but has no return type: {how}, or pass it where a `fun(...)` type is expected."))
                }
            };
            let edit = if l.tlua {
                n.children().find(|c| c.kind() == PARAM_LIST).map(|p| (p.text_range().end(), None))
            } else {
                // The statement the function is written in: `---@return` lines go above it.
                holder.as_ref().and_then(|h| match h.kind() {
                    FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h.clone()),
                    _ => h.parent().filter(|p| p.kind() == EXPR_LIST).and_then(|p| p.parent()).filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)),
                }).map(|stat| { let (at, indent) = line_start(l.text, &stat); (at, Some(indent)) })
            };
            match (edit, l.types().inferred_return_text(n)) {
                (Some((at, indent)), Some(t)) => {
                    let text = match indent {
                        None => format!(": {t}"),
                        Some(indent) => split_top(&t).iter().map(|r| format!("{indent}---@return {r}\n")).collect(),
                    };
                    let fix = super::Fix { title: format!("Add the inferred return type `{t}`"), edits: vec![(TextRange::empty(at), text)] };
                    l.push_fix("missing-return-type", range, msg, fix);
                }
                _ => l.push("missing-return-type", range, msg),
            }
        }
        UNARY_EXPR => {
            for (range, msg) in l.types().bad_operands(n) {
                l.push("type/bad-operand", range, msg);
            }
        }
        BINARY_EXPR => {
            ambiguity(l, n);
            and_falsy_or(l, n);
            for (range, msg) in l.types().bad_operands(n) {
                l.push("type/bad-operand", range, msg);
            }
            if let Some((lit, ty, eq, handled)) = l.types().no_overlap(n) {
                let always = if eq { "false" } else { "true" };
                let msg = if handled {
                    format!("This test is always {always}: an earlier test already ruled out {lit}, it is a `{ty}` here.")
                } else if ty == "type()" {
                    format!("This test is always {always}: `type()` never returns {lit}.")
                } else {
                    format!("This test is always {always}: a `{ty}` is never {lit}.")
                };
                l.push("type/no-overlap", n.text_range(), msg);
            }
        }
        TABLE_EXPR => {
            newfield_call(l, n);
            for (range, got, want) in l.types().field_mismatches(n) {
                l.push("assign-type-mismatch", range, format!("Cannot assign `{got}` to `{want}`."));
            }
            if let Some((class, missing)) = l.types().missing_fields(n) {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                l.push("missing-fields", n.text_range(), format!("Missing required fields in type `{class}`: {list}"));
            }
        }
        ASSIGN_STAT => {
            for (range, code, msg) in l.types().assign_mismatches(n) {
                l.push(code, range, msg);
            }
            for (range, field) in l.types().readonly_writes(n) {
                l.push("type/readonly-write", range, format!("Cannot assign to `{field}`: it is a read-only field."));
            }
        }
        FUNCTION_STAT | FUNCTION_EXPR => {
            if n.kind() == FUNCTION_STAT
                && let Some((range, code, msg)) = l.types().function_stat_mismatch(n)
            {
                l.push(code, range, msg);
            }
            if let Some((range, got, want)) = l.types().signature_mismatch(n) {
                // A callback written in the call: a wrong argument, as a named one is.
                if n.parent().is_some_and(|p| p.kind() == ARG_LIST) {
                    l.push("param-type-mismatch", range, format!("Cannot assign `{got}` to parameter `{want}`."));
                } else {
                    l.push("assign-type-mismatch", range, format!("Cannot assign `{got}` to `{want}`."));
                }
            }
        }
        ARG_LIST => {
            if let Some(call) = n.parent().filter(|c| c.kind() == METHOD_CALL_EXPR)
                && let Some((range, got, want)) = l.types().self_mismatch(&call)
            {
                l.push("param-type-mismatch", range, format!("Cannot assign `{got}` to parameter `{want}`."));
            }
            for arg in n.children() {
                if let Some((got, want)) = l.types().param_mismatch(&arg) {
                    l.push("param-type-mismatch", arg.text_range(), format!("Cannot assign `{got}` to parameter `{want}`."));
                }
            }
        }
        LOCAL_STAT => {
            if l.tlua {
                local_list(l, n);
            }
            if l.ctx.config.tlua_profile && l.enabled("table-shape") {
                table_shape(l, n);
            }
            close_non_object(l, n);
            for (range, got, want) in l.types().local_mismatches(n) {
                l.push("assign-type-mismatch", range, format!("Cannot assign `{got}` to `{want}`."));
            }
            for (range, code, msg) in l.types().module_shape_mismatches(n) {
                l.push(code, range, msg);
            }
        }
        CAST_EXPR => {
            for (range, got, want) in l.types().cast_mismatches(n) {
                l.push("cast-type-mismatch", range, format!("Cannot cast `{got}` to `{want}`: neither fits the other."));
            }
        }
        SATISFIES_EXPR => {
            if let Some((got, want)) = l.types().satisfies_mismatch(n) {
                l.push("assign-type-mismatch", n.text_range(), format!("Cannot assign `{got}` to `{want}`."));
            }
        }
        NAME_EXPR => {
            if l.types().need_check_nil(n) {
                l.push("need-check-nil", n.text_range(), "Need check nil.".to_string());
            }
            if let Some((range, got, want)) = l.types().named_function_mismatch(n) {
                l.push("assign-type-mismatch", range, format!("Cannot assign `{got}` to `{want}`."));
            }
        }
        CALL_EXPR | METHOD_CALL_EXPR => {
            if n.kind() == CALL_EXPR && l.ctx.config.tlua_profile && !l.ctx.declared.events.is_empty() && l.enabled("undeclared-event") {
                undeclared_event(l, n);
            }
            for (range, msg) in l.types().format_mismatches(n) {
                l.push("type/format-argument", range, msg);
            }
            if l.types().call_result_nil(n) {
                l.push("need-check-nil", n.text_range(), "Need check nil.".to_string());
            }
        }
        INDEX_EXPR => {
            if let Some(msg) = l.types().vector_field(n)
                && let Some(f) = crate::lint::field_name(n)
            {
                l.push("undefined-field", f.text_range(), msg);
            }
            if let Some((range, msg)) = l.types().closed_table_field(n) {
                l.push("undefined-field", range, msg);
            }
            if l.types().unchecked_index_use(n) {
                l.push("need-check-nil", n.text_range(), "Need check nil.".to_string());
            }
        }
        DECLARE_STAT if !l.ctx.declared.conflicts.is_empty() => {
            if let Some((key, range)) = crate::tlua::declare_key(n).filter(|(k, _)| l.ctx.declared.conflicts.contains(k)) {
                l.push("declaration-conflict", range, format!("`{key}` is declared again elsewhere with another type: neither declaration is used."));
            }
        }
        _ => {}
    }
}

/// undeclared-event (`.tlua`, strict profile): an event sent or handled whose
/// name starts `ns:` where the workspace declares events of `ns` but not this
/// one. A namespace with no declaration, and a name without `:`
/// (`playerDropped`), are never checked: other resources and FiveM own those.
fn undeclared_event(l: &mut Linter, call: &SyntaxNode) {
    let Some(callee) = call.first_child().filter(|c| c.kind() == NAME_EXPR) else { return };
    if !matches!(
        l.src(callee.text_range()),
        "TriggerServerEvent" | "TriggerClientEvent" | "TriggerEvent" | "TriggerLatentServerEvent" | "TriggerLatentClientEvent" | "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent"
    ) || !callee.first_token().is_some_and(|t| crate::api::is_global(l.names, t.text_range()))
    {
        return;
    }
    let Some(arg) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else { return };
    let Some(name) = crate::consts::fixed_string(&l.root, l.names, l.text, &arg) else { return };
    let Some((ns, _)) = name.split_once(':') else { return };
    let prefix = format!("{ns}:");
    let declared: Vec<&str> = l.ctx.declared.events.iter().map(|(n, ..)| n.as_str()).filter(|n| n.starts_with(&prefix)).collect();
    // A name declared twice is reported there (`declaration-conflict`).
    if declared.is_empty() || declared.contains(&name.as_str()) || l.ctx.declared.conflicts.contains(&format!("event {name}")) {
        return;
    }
    let hint = crate::assets::closest(&name, declared.iter().copied()).map(|c| format!(" Did you mean `{c}`?")).unwrap_or_default();
    l.push("undeclared-event", arg.text_range(), format!("No `declare event` for `{name}`, but `{ns}` events are declared.{hint}"));
}

/// newfield-call: a call in a table constructor whose arguments start on a later
/// line than the function (`{ print\n'a' }` is `print('a')`, not two fields).
fn newfield_call(l: &mut Linter, table: &SyntaxNode) {
    for field in table.children().filter(|f| f.kind() == FIELD_POS) {
        let Some(call) = field.first_child().filter(|c| c.kind() == CALL_EXPR) else { continue };
        let (Some(func), Some(args)) = (call.first_child(), call.children().find(|c| c.kind() == ARG_LIST)) else { continue };
        let between = &l.text[TextRange::new(func.text_range().end(), args.text_range().start())];
        if between.contains('\n') {
            let msg = format!("Will be interpreted as `{}{}`. It may be necessary to add a `,` or `;`.", l.src(func.text_range()), l.src(args.text_range()));
            l.push("newfield-call", call.text_range(), msg);
        }
    }
}

/// close-non-object: `local x <close> = v` where `v` is a number, string or
/// boolean (or there is no value).
fn close_non_object(l: &mut Linter, stat: &SyntaxNode) {
    let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
    let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
    for (i, name) in names.iter().enumerate() {
        if !l.src(name.text_range()).contains("<close>") && !name.children_with_tokens().any(|e| e.kind() == ATTRIB && l.src(e.text_range()).contains("close")) {
            continue;
        }
        let Some(tok) = name.children_with_tokens().find(|e| e.kind() == NAME) else { continue };
        let Some(value) = values.get(i) else {
            l.push("close-non-object", tok.text_range(), "Cannot close a value of this type. (Unless set `__close` meta method)");
            continue;
        };
        let Some(d) = l.names.decls.iter().position(|d| d.range == tok.text_range()) else { continue };
        let ty = l.types().decl(d);
        if ty.as_deref().is_some_and(|t| matches!(t, "integer" | "number" | "string" | "boolean" | "true" | "false") || t.starts_with('\'') || t.starts_with('"')) {
            l.push("close-non-object", value.text_range(), "Cannot close a value of this type. (Unless set `__close` meta method)");
        }
    }
}

/// duplicate-set-field: one function field of one object defined twice in the
/// same branch of the file (`function M.f()` twice). Different `if` branches,
/// functions, and other files are left alone.
pub(super) fn duplicate_set_fields(l: &mut Linter) {
    if super::is_meta(l.text) {
        return;
    }
    // (object, field) -> [(name range, top block)]
    let mut sets: HashMap<(String, String), Vec<(TextRange, TextRange)>> = HashMap::default();
    let root = l.root.clone();
    for stat in root.descendants().filter(|s| matches!(s.kind(), FUNCTION_STAT | ASSIGN_STAT)) {
        let target = match stat.kind() {
            FUNCTION_STAT => {
                let Some(name) = stat.children().find(|c| c.kind() == FUNC_NAME) else { continue };
                let text = l.src(name.text_range());
                let parts: Vec<&str> = text.split(['.', ':']).map(str::trim).collect();
                if parts.len() != 2 {
                    continue;
                }
                let Some(first) = name.first_token() else { continue };
                (object_key(l, first.text_range()), parts[1].to_string(), name.text_range())
            }
            _ => {
                let vars: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == VAR_LIST).map(|v| v.children().collect()).unwrap_or_default();
                let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
                let (Some(var), Some(value), 1) = (vars.first(), values.first(), vars.len()) else { continue };
                if value.kind() != FUNCTION_EXPR || var.kind() != INDEX_EXPR {
                    continue;
                }
                let Some(obj) = var.first_child().filter(|o| o.kind() == NAME_EXPR) else { continue };
                let Some(field) = super::field_name(var) else { continue };
                let Some(first) = obj.first_token() else { continue };
                (object_key(l, first.text_range()), field.text().to_string(), var.text_range())
            }
        };
        let (Some(obj), field, range) = target else { continue };
        sets.entry((obj, field)).or_default().push((range, top_block(&stat)));
    }
    let mut found: Vec<(TextRange, String)> = Vec::new();
    for ((_, field), list) in &sets {
        for (r, top) in list {
            if list.iter().any(|(r2, top2)| r2 != r && top2 == top) {
                found.push((*r, field.clone()));
            }
        }
    }
    found.sort_by_key(|(r, _)| r.start());
    for (r, field) in found {
        l.push("duplicate-set-field", r, format!("Duplicate field `{field}`."));
    }
}

/// A name that identifies the object: the local it refers to, or the global.
fn object_key(l: &Linter, name: TextRange) -> Option<String> {
    let n = l.names;
    let i = n.refs.binary_search_by_key(&name.start(), |r| r.range.start()).ok()?;
    Some(match n.refs[i].target {
        Target::Decl(d) => format!("local {d}"),
        Target::Global => format!("global {}", l.src(name)),
    })
}

/// type/and-falsy-or: `c and nil or b` (or `and false`): the `and` side is
/// never truthy, so the whole is always `b`; the ternary idiom needs a
/// truthy middle value.
fn and_falsy_or(l: &mut Linter, n: &SyntaxNode) {
    let op = |e: &SyntaxNode| e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).map(|t| t.kind());
    if op(n) != Some(OR_KW) {
        return;
    }
    let Some(left) = n.first_child().filter(|c| c.kind() == BINARY_EXPR && op(c) == Some(AND_KW)) else { return };
    let Some(mid) = left.children().nth(1).filter(|m| m.kind() == LITERAL_EXPR && m.first_token().is_some_and(|t| matches!(t.kind(), NIL_KW | FALSE_KW))) else { return };
    let Some(right) = n.children().nth(1) else { return };
    let (m, r) = (l.src(mid.text_range()).to_string(), l.src(right.text_range()).to_string());
    l.push("type/and-falsy-or", n.text_range(), format!("`... and {m} or {r}` is always `{r}`: `and {m}` is never truthy, so `or` takes its right side. Use an `if` to get `{m}`."));
}

/// The innermost `if` branch, function or file around a statement (LuaLS's
/// `getTopFunctionOfIf`).
fn top_block(stat: &SyntaxNode) -> TextRange {
    stat.ancestors()
        .skip(1)
        .find(|a| match a.kind() {
            BLOCK => a.parent().is_some_and(|p| matches!(p.kind(), IF_STAT | ELSEIF_CLAUSE | ELSE_CLAUSE | FUNC_BODY | SOURCE_FILE)),
            _ => false,
        })
        .map_or(stat.text_range(), |b| b.text_range())
}

/// The statements of a block, without `;`.
fn stats(block: &SyntaxNode) -> Vec<SyntaxNode> {
    block.children().filter(|s| s.kind() != EMPTY_STAT).collect()
}

/// unreachable-code: the statements of a function (or the file) after an `if`
/// whose every branch returns, a `do` block that returns, a call of `error` or
/// `os.exit`, or a `while true` loop that never breaks. Unlike LuaLS, a `return` inside a `for` or `while`
/// loop does not count (the loop may not run).
fn unreachable(l: &mut Linter, block: &SyntaxNode) {
    let stats = stats(block);
    let Some(i) = stats.iter().position(exits) else { return };
    // a label after the exit is reached by `goto`: only the statements before it are dead
    let end = stats[i + 1..].iter().position(|s| s.kind() == LABEL_STAT).map_or(stats.len(), |k| i + 1 + k);
    if i + 1 >= end {
        return;
    }
    if let (Some(a), Some(b)) = (trimmed(&stats[i + 1]), trimmed(&stats[end - 1])) {
        l.push_full("unreachable-code", TextRange::new(a.start(), b.end()), "Unreachable code.".into(), Some(Tag::Unnecessary), None);
    }
}

/// Whether a block statement never lets control reach the next statement.
fn exits(stat: &SyntaxNode) -> bool {
    match stat.kind() {
        IF_STAT => {
            let blocks: Vec<SyntaxNode> = std::iter::once(stat.clone())
                .chain(stat.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)))
                .filter_map(|c| c.children().find(|b| b.kind() == BLOCK))
                .collect();
            stat.children().any(|c| c.kind() == ELSE_CLAUSE) && blocks.iter().all(block_exits)
        }
        DO_STAT | REPEAT_STAT => stat.children().find(|b| b.kind() == BLOCK).is_some_and(|b| block_exits(&b)),
        // `error('x')`, `os.exit()`: the function never returns.
        CALL_STAT => stat.first_child().filter(|c| c.kind() == CALL_EXPR).and_then(|c| c.first_child()).is_some_and(|callee| {
            let t = callee.text().to_string();
            t == "error" || t == "os.exit"
        }),
        WHILE_STAT => {
            let cond = stat.children().find(|c| c.kind() != BLOCK);
            let body = stat.children().find(|c| c.kind() == BLOCK);
            cond.is_some_and(|c| always_true(&c)) && body.is_some_and(|b| !breaks(&b))
        }
        _ => false,
    }
}

/// A block that returns, calls `error` / `os.exit` at its own level, or holds a
/// statement that exits.
pub(crate) fn block_exits(block: &SyntaxNode) -> bool {
    stats(block).iter().any(|s| match s.kind() {
        RETURN_STAT => true,
        CALL_STAT => s.first_child().and_then(|c| c.first_child()).is_some_and(|callee| {
            let t = callee.text().to_string();
            t == "error" || t == "os.exit"
        }),
        _ => exits(s),
    })
}

/// `true`, a non-zero number or string, or `not false`, built only from literals.
fn always_true(cond: &SyntaxNode) -> bool {
    match cond.kind() {
        LITERAL_EXPR => cond.first_token().is_some_and(|t| !matches!(t.kind(), FALSE_KW | NIL_KW)),
        PAREN_EXPR => cond.children().next().is_some_and(|c| always_true(&c)),
        UNARY_EXPR => {
            let op = cond.children_with_tokens().find_map(|e| e.into_token().filter(|t| t.kind() == NOT_KW));
            op.is_some() && cond.children().next().is_some_and(|c| always_false(&c))
        }
        _ => false,
    }
}

fn always_false(cond: &SyntaxNode) -> bool {
    match cond.kind() {
        LITERAL_EXPR => cond.first_token().is_some_and(|t| matches!(t.kind(), FALSE_KW | NIL_KW)),
        PAREN_EXPR => cond.children().next().is_some_and(|c| always_false(&c)),
        _ => false,
    }
}

/// A `break` or `goto` leaving the loop whose body this is (not one of an inner
/// loop or function).
fn breaks(body: &SyntaxNode) -> bool {
    let mut stack = vec![body.clone()];
    while let Some(n) = stack.pop() {
        for c in n.children() {
            match c.kind() {
                BREAK_STAT | GOTO_STAT => return true,
                WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT => {
                    // A `goto` in an inner loop may still leave this one.
                    if c.descendants().any(|d| d.kind() == GOTO_STAT) {
                        return true;
                    }
                }
                FUNCTION_EXPR | FUNC_BODY | FUNCTION_STAT | LOCAL_FUNCTION_STAT => {}
                _ => stack.push(c),
            }
        }
    }
    false
}

/// redundant-return: a `return` without values that ends a function.
fn redundant_return(l: &mut Linter, ret: &SyntaxNode) {
    if ret.children().any(|c| c.kind() == EXPR_LIST) {
        return;
    }
    if !ret.parent().is_some_and(|b| b.kind() == BLOCK && b.parent().is_some_and(|f| f.kind() == FUNC_BODY)) {
        return;
    }
    if let Some(r) = trimmed(ret) {
        l.push_full("redundant-return", r, "Redundant return.".into(), Some(Tag::Unnecessary), None);
    }
}

fn binary_op(n: &SyntaxNode) -> Option<SyntaxKind> {
    if n.kind() != BINARY_EXPR {
        return None;
    }
    n.children_with_tokens().filter_map(|e| e.into_token()).map(|t| t.kind()).find(|k| !k.is_trivia())
}

fn arithmetic(op: SyntaxKind) -> bool {
    matches!(op, PLUS | MINUS | STAR | SLASH | SLASH2 | CARET | SHL | SHR | AMP | PIPE | TILDE | DOT2)
}

/// A number, string, boolean or table constructor.
fn literal(n: &SyntaxNode) -> bool {
    match n.kind() {
        TABLE_EXPR => true,
        LITERAL_EXPR => n.first_token().is_some_and(|t| t.kind() != NIL_KW),
        _ => false,
    }
}

/// ambiguity-1: `a + b or 0` and `a or 0 + 1`, where the precedence is likely
/// not what was meant. Unlike LuaLS, `a or "text" .. b` is left alone: there the
/// grouping `a or ("text" .. b)` is nearly always the intent (fallback messages).
fn ambiguity(l: &mut Linter, n: &SyntaxNode) {
    if binary_op(n) != Some(OR_KW) {
        return;
    }
    let mut kids = n.children();
    let (Some(first), Some(second)) = (kids.next(), kids.next()) else { return };
    let has_op = |e: &SyntaxNode| matches!(e.kind(), BINARY_EXPR | UNARY_EXPR);
    let compute = if binary_op(&first).is_some_and(arithmetic) && !has_op(&second) && literal(&second) && !first.children().nth(1).is_some_and(|r| literal(&r)) {
        Some(first)
    } else if binary_op(&second).is_some_and(|op| arithmetic(op) && op != DOT2) && !has_op(&first) && second.children().next().is_some_and(|r| literal(&r)) {
        Some(second)
    } else {
        None
    };
    if let (Some(c), Some(r)) = (compute, trimmed(n)) {
        let msg = format!("Compute `{}` first. You may need to add brackets.", l.src(c.text_range()).trim());
        l.push("ambiguity-1", r, msg);
    }
}

/// unused-function: a function stored in a local that nothing calls, or that only
/// functions which are themselves unused call (LuaLS's colouring: a reference
/// from the file's top level or from any function not stored in a local keeps it).
pub(super) fn unused_functions(l: &mut Linter) {
    let n = l.names;
    let root = l.root.clone();
    // (reported range, body range, local)
    let mut funcs: Vec<(TextRange, TextRange, usize)> = Vec::new();
    for (d, decl) in n.decls.iter().enumerate() {
        if decl.attrib == Some(Attrib::Close) {
            continue;
        }
        let func = match decl.kind {
            DeclKind::LocalFunction => root
                .covering_element(decl.owner)
                .into_node()
                .and_then(|s| s.ancestors().find(|a| a.kind() == LOCAL_FUNCTION_STAT))
                .and_then(|s| {
                    let kw = s.children_with_tokens().find(|e| e.kind() == FUNCTION_KW)?;
                    let body = s.children().find(|c| c.kind() == FUNC_BODY)?;
                    Some((TextRange::new(kw.text_range().start(), body.text_range().end()), body.text_range()))
                }),
            DeclKind::Local => decl.function.and_then(|r| {
                let f = root.covering_element(r).into_node()?.ancestors().find(|a| a.kind() == FUNCTION_EXPR)?;
                let body = f.children().find(|c| c.kind() == FUNC_BODY)?;
                Some((f.text_range(), body.text_range()))
            }),
            _ => None,
        };
        if let Some((r, body)) = func {
            funcs.push((r, body, d));
        }
    }
    // `x = function () end` for a local `x`.
    for stat in root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
        let vars: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == VAR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        for (var, value) in vars.iter().zip(&values) {
            if var.kind() != NAME_EXPR || value.kind() != FUNCTION_EXPR {
                continue;
            }
            let Some(tok) = var.first_token() else { continue };
            let Ok(i) = n.refs.binary_search_by_key(&tok.text_range().start(), |r| r.range.start()) else { continue };
            if let Target::Decl(d) = n.refs[i].target
                && n.decls[d].kind == DeclKind::Local
                && n.decls[d].attrib != Some(Attrib::Close)
                && let Some(body) = value.children().find(|c| c.kind() == FUNC_BODY)
            {
                funcs.push((value.text_range(), body.text_range(), d));
            }
        }
    }
    if funcs.is_empty() {
        return;
    }
    let by_body: HashMap<TextRange, usize> = funcs.iter().enumerate().map(|(i, f)| (f.1, i)).collect();
    let mut by_decl: HashMap<usize, Vec<usize>> = HashMap::default();
    for (i, f) in funcs.iter().enumerate() {
        by_decl.entry(f.2).or_default().push(i);
    }
    // `.tlua` `export function f`: its importers call it.
    let mut roots: Vec<bool> = funcs.iter().map(|f| l.tlua && crate::names::exported(&root, &n.decls[f.2])).collect();
    // `typeof f` in a type reads it.
    if l.text.contains("typeof") {
        let heads = crate::types::typeof_heads(&root);
        for (i, f) in funcs.iter().enumerate() {
            roots[i] |= heads.contains(&n.decls[f.2].name);
        }
    }
    let mut links: Vec<Vec<usize>> = vec![Vec::new(); funcs.len()];
    for r in &n.refs {
        let Target::Decl(d) = r.target else { continue };
        if r.access == Access::Write {
            continue;
        }
        let Some(targets) = by_decl.get(&d) else { continue };
        // The innermost function around the reference.
        let around = crate::util::token_at(&root, r.range.start())
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
            .and_then(|b| by_body.get(&b.text_range()).copied());
        for &t in targets {
            match around {
                Some(f) => links[f].push(t),
                None => roots[t] = true,
            }
        }
    }
    let mut used = vec![false; funcs.len()];
    let mut stack: Vec<usize> = (0..funcs.len()).filter(|&i| roots[i]).collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut used[i], true) {
            continue;
        }
        stack.extend(links[i].iter().copied());
    }
    for (i, f) in funcs.iter().enumerate() {
        if !used[i] {
            l.push_full("unused-function", f.0, "Unused functions.".into(), Some(Tag::Unnecessary), None);
        }
    }
}
