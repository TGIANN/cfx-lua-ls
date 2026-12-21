//! Building a file's API from its statements: owners, places, functions,
//! references, definitions, callbacks and declarations.

use super::*;

impl Builder<'_> {
    pub(super) fn owner_of(&self, name: &SyntaxToken) -> Option<Owner> {
        match name_target(self.names, name.text_range())? {
            Target::Global => Some(Owner::Global(name.text().to_string())),
            Target::Decl(d) => Some(Owner::Local(d as u32)),
        }
    }

    /// `a`, `a.b.c`, `a['b']`: the owner and the field path.
    pub(super) fn place(&self, e: &SyntaxNode) -> Option<(Owner, Vec<String>, u32)> {
        let mut path = Vec::new();
        let mut e = e.clone();
        let mut offset = None;
        while e.kind() == INDEX_EXPR {
            if path.len() == MAX_DEPTH {
                return None;
            }
            let (name, at) = match crate::lint::field_name(&e) {
                Some(f) => (f.text().to_string(), f.text_range().start()),
                None => {
                    let key = e.children().nth(1)?;
                    // A computed key (`t[id]`) is any element: `[]`.
                    let s = (key.kind() == LITERAL_EXPR)
                        .then(|| string_value(self.text, &key.first_token()?))
                        .flatten()
                        .unwrap_or_else(|| "[]".to_string());
                    (s, key.text_range().start())
                }
            };
            offset.get_or_insert(u32::from(at));
            path.push(name);
            e = e.first_child()?;
        }
        if e.kind() != NAME_EXPR {
            return None;
        }
        let t = e.first_token()?;
        path.reverse();
        let (owner, path) = env_global(self.owner_of(&t)?, path);
        Some((owner, path, offset.unwrap_or(u32::from(t.text_range().start()))))
    }

    pub(super) fn func(&mut self, body: &SyntaxNode, method: bool, offset: TextSize) -> u32 {
        if let Some(&i) = self.funcs.get(&body.text_range().start()) {
            return i;
        }
        let params: Vec<String> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token().map(|t| t.text().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let i = self.api.funcs.len() as u32;
        let guard = guard_of(body, &params);
        self.api.funcs.push(FuncDef {
            guard,
            params,
            method,
            ret: None,
            wrapper: None,
            offset: u32::from(offset),
            param_types: Vec::new(),
            returns: Vec::new(),
            inferred_ret: inferred_return(body),
            nil_ok: Vec::new(),
            overloads: Vec::new(),
            nui: Vec::new(),
        });
        self.funcs.insert(body.text_range().start(), i);
        i
    }

    /// A defined value: the type a cast gives it (`G = {...} as T`, as a
    /// `---@type` above it), else what it is.
    pub(super) fn cast_value(&mut self, e: &SyntaxNode) -> Ref {
        match cast_type(e) {
            Some(t) => Ref::Doc(t),
            None => self.reference(e, 0),
        }
    }

    pub(super) fn reference(&mut self, e: &SyntaxNode, depth: usize) -> Ref {
        if depth > MAX_DEPTH {
            return Ref::Unknown;
        }
        match e.kind() {
            NAME_EXPR => {
                let Some(t) = e.first_token() else { return Ref::Unknown };
                match name_target(self.names, t.text_range()) {
                    Some(Target::Global) => Ref::Global(t.text().to_string()),
                    Some(Target::Decl(d)) => self.local_ref(d as u32),
                    None => Ref::Unknown,
                }
            }
            PAREN_EXPR => e.first_child().map(|c| self.reference(&c, depth + 1)).unwrap_or(Ref::Unknown),
            // `next(Core) and Core or nil`, `ok and value`: the value the
            // expression gives when it gives one.
            BINARY_EXPR => {
                let op = e
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))
                    .map(|t| t.kind());
                let mut kids = e.children();
                let (Some(l), Some(r)) = (kids.next(), kids.next()) else { return Ref::Unknown };
                match op {
                    Some(AND_KW) => self.reference(&r, depth + 1),
                    Some(OR_KW)
                        if r.kind() == LITERAL_EXPR
                            && r.first_token().is_some_and(|t| matches!(t.kind(), NIL_KW | FALSE_KW)) =>
                    {
                        self.reference(&l, depth + 1)
                    }
                    _ => Ref::Unknown,
                }
            }
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return Ref::Unknown };
                let field = match crate::lint::field_name(e) {
                    Some(f) => f.text().to_string(),
                    None => match e
                        .children()
                        .nth(1)
                        .filter(|k| k.kind() == LITERAL_EXPR)
                        .and_then(|k| string_value(self.text, &k.first_token()?))
                    {
                        Some(s) => s,
                        None => "[]".to_string(),
                    },
                };
                Ref::Field(Box::new(self.reference(&object, depth + 1)), field)
            }
            FUNCTION_EXPR => match e.children().find(|c| c.kind() == FUNC_BODY) {
                Some(body) => Ref::Func(self.func(&body, false, e.text_range().start())),
                None => Ref::Unknown,
            },
            TABLE_EXPR => {
                let start = e.text_range().start();
                if let Some(&i) = self.tables.get(&start) {
                    return Ref::Table(i);
                }
                let i = self.api.tables;
                self.api.tables += 1;
                self.tables.insert(start, i);
                // A data table (vehicle lists, item lists) keeps its keys, not the
                // tables under them.
                let data = e
                    .children()
                    .filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_INDEXED))
                    .nth(MAX_RECORD_FIELDS)
                    .is_some();
                for field in e.children() {
                    let (name, at, value) = match field.kind() {
                        FIELD_NAMED => {
                            let Some(n) =
                                field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)
                            else {
                                continue;
                            };
                            (n.text().to_string(), n.text_range().start(), field.children().last())
                        }
                        FIELD_INDEXED => {
                            let mut c = field.children();
                            let Some(key) = c.next().filter(|k| k.kind() == LITERAL_EXPR) else { continue };
                            let Some(s) = key.first_token().and_then(|t| string_value(self.text, &t)) else { continue };
                            (s, key.text_range().start(), c.next())
                        }
                        _ => continue,
                    };
                    let cast = value.as_ref().and_then(cast_type);
                    let value = match (value, cast.clone()) {
                        (_, Some(t)) => Ref::Doc(t),
                        (Some(v), None) if !(data && v.kind() == TABLE_EXPR) => self.reference(&v, depth + 1),
                        _ => Ref::Unknown,
                    };
                    let cast = cast.is_some();
                    let mut doc = leading_doc(self.text, field.text_range());
                    // `a = {}, ---@type T`: the type after it on its line.
                    if let Some(t) = crate::util::trailing_type_comment(&field) {
                        if !doc.is_empty() {
                            doc.push('\n');
                        }
                        doc.push_str(self.text[t.text_range()].trim_start_matches('-').trim());
                    }
                    self.api.defs.push(Def {
                        owner: Owner::Table(i),
                        path: vec![name],
                        value,
                        offset: u32::from(at),
                        doc,
                        cast,
                    });
                }
                Ref::Table(i)
            }
            CALL_EXPR => {
                let Some(callee) = e.first_child() else { return Ref::Unknown };
                // A database row (`MySQL.single.await('SELECT ...')`).
                if callee.kind() == INDEX_EXPR {
                    let path: String = self.text[callee.text_range()].split_whitespace().collect();
                    if let Some(c) = crate::plugins::ALL.iter().find_map(|p| p.row_class(&path, e, self.text)) {
                        return Ref::Doc(crate::luacats::DocType::Name(c));
                    }
                    // The first column of the first row (a plugin's query call).
                    match crate::plugins::ALL.iter().find_map(|p| p.scalar(&path, e, self.text)) {
                        Some(crate::plugin::Scalar::Column(t, c)) => {
                            return Ref::Field(
                                Box::new(Ref::Doc(crate::luacats::DocType::Name(crate::sql_schema::column_row(
                                    &t, &c,
                                )))),
                                c,
                            );
                        }
                        Some(crate::plugin::Scalar::Type(t)) => return Ref::Doc(t),
                        None => {}
                    }
                }
                if let Some(event) = self.callback(e, &callee, false).filter(|_| {
                    crate::plugin::callback_call(self.text[callee.text_range()].trim())
                        .is_some_and(|c| c.returns && c.result_arg.is_none())
                }) {
                    return Ref::Callback(event);
                }
                if callee.kind() == NAME_EXPR
                    && callee.first_token().is_some_and(|t| is_global(self.names, t.text_range()))
                {
                    let a = args(e);
                    match &self.text[callee.text_range()] {
                        "require" => {
                            if let Some(s) = a.first().and_then(|x| literal_string(self.text, x)) {
                                return Ref::Require(s);
                            }
                            return Ref::Unknown;
                        }
                        "setmetatable" => {
                            return match a.first() {
                                Some(rowan::NodeOrToken::Node(n)) => self.reference(n, depth + 1),
                                _ => Ref::Unknown,
                            };
                        }
                        _ => {}
                    }
                }
                Ref::Call(Box::new(self.reference(&callee, depth + 1)))
            }
            // `Config.distance = 15.0`: what another file reads there.
            LITERAL_EXPR => {
                let name = match e.first_token().map(|t| (t.kind(), t)) {
                    Some((NUMBER, t))
                        if t.text().parse::<i64>().is_ok()
                            || t.text().starts_with("0x")
                            || t.text().starts_with("0X") =>
                    {
                        "integer"
                    }
                    Some((NUMBER, _)) => "number",
                    Some((STRING | LONG_STRING, _)) => "string",
                    Some((TRUE_KW | FALSE_KW, _)) => "boolean",
                    _ => return Ref::Unknown,
                };
                Ref::Doc(crate::luacats::DocType::Name(name.into()))
            }
            METHOD_CALL_EXPR => {
                let (Some(object), Some(m)) = (e.first_child(), method_name(e)) else { return Ref::Unknown };
                match exports_key(self.text, self.names, &object) {
                    Some(ExportsKey::Named(res)) => return Ref::Call(Box::new(Ref::Export(res, m.text().to_string()))),
                    Some(ExportsKey::Own) => {
                        return Ref::Call(Box::new(Ref::Export(String::new(), m.text().to_string())));
                    }
                    None => {}
                }
                Ref::Method(Box::new(self.reference(&object, depth + 1)), m.text().to_string())
            }
            _ => Ref::Unknown,
        }
    }

    pub(super) fn def(
        &mut self,
        owner: Owner,
        path: Vec<String>,
        value: Ref,
        offset: u32,
        stat: &SyntaxNode,
        cast: bool,
    ) {
        if let Owner::Local(d) = owner
            && ((!self.top.contains(&d) && !self.bound.contains_key(&d)) || (path.is_empty() && mentions(&value, d)))
        {
            // Not kept, or defined through itself (`x = x[k]`, `s = s:gsub(...)`):
            // nothing to follow there but a cycle.
            return;
        }
        let doc = leading_doc(self.text, stat.text_range());
        self.api.defs.push(Def { owner, path, value, offset, doc, cast });
    }

    pub(super) fn stat(&mut self, n: &SyntaxNode) {
        match n.kind() {
            LOCAL_STAT => {
                let locals: Vec<SyntaxToken> =
                    n.children().filter(|c| c.kind() == LOCAL_NAME).filter_map(|c| c.first_token()).collect();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags = self.stat_tags(n);
                if let Some(d0) = locals.first().and_then(|t| self.decls.get(&t.text_range().start()).copied()) {
                    self.declare(d0, &tags);
                }
                for (t, v) in locals.iter().zip(values.iter()) {
                    let Some(&d) = self.decls.get(&t.text_range().start()) else { continue };
                    let mut value = self.reference(v, 0);
                    // `local C = Class('C') --@as C`: the local is declared a
                    // `C` (a cast table keeps its fields, a `require` its module).
                    if !self.typed.contains_key(&d)
                        && !matches!(value, Ref::Require(_))
                        && v.kind() != TABLE_EXPR
                        && let Some(t) = cast_type(v)
                    {
                        self.typed.insert(d, t);
                    }
                    if let (Some(c), Ref::Table(i)) = (self.bound.get(&d), &value) {
                        self.api.class_binds.push((Owner::Table(*i), c.clone()));
                    }
                    if let Some(f) = self.func_of(v) {
                        self.func_tags(f, &tags);
                    }
                    if let Some(ty) = self.typed.get(&d) {
                        value = Ref::Doc(ty.clone());
                    }
                    if !self.top.contains(&d) && value != Ref::Unknown && ref_depth(&value) <= MAX_DEPTH {
                        self.inner.entry(d).or_insert_with(|| value.clone());
                    }
                    if value != Ref::Unknown {
                        self.def(Owner::Local(d), Vec::new(), value, u32::from(t.text_range().start()), n, false);
                    }
                }
                // `---@type A` over `local t` with no value: the type is its value.
                for t in locals.iter().skip(values.len()) {
                    let Some(&d) = self.decls.get(&t.text_range().start()) else { continue };
                    if let Some(ty) = self.typed.get(&d).cloned() {
                        self.def(
                            Owner::Local(d),
                            Vec::new(),
                            Ref::Doc(ty),
                            u32::from(t.text_range().start()),
                            n,
                            false,
                        );
                    }
                }
            }
            // `for _, v in ipairs(t)` / `pairs(t)`: `v` is an element of `t`.
            GENERIC_FOR_STAT => {
                let vars: Vec<SyntaxToken> = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .take_while(|t| t.kind() != IN_KW)
                    .filter(|t| t.kind() == NAME)
                    .collect();
                let Some(&d) = vars.get(1).and_then(|t| self.decls.get(&t.text_range().start())) else { return };
                let Some(iter) = n
                    .children()
                    .find(|c| c.kind() == EXPR_LIST)
                    .and_then(|l| l.first_child())
                    .filter(|c| c.kind() == CALL_EXPR)
                else {
                    return;
                };
                let Some(callee) =
                    iter.first_child().filter(|c| matches!(&self.text[c.text_range()], "ipairs" | "pairs"))
                else {
                    return;
                };
                if !callee.first_token().is_some_and(|t| is_global(self.names, t.text_range())) {
                    return;
                }
                let Some(table) = iter.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else {
                    return;
                };
                let value = Ref::Field(Box::new(self.reference(&table, 0)), "[]".into());
                if matches!(value, Ref::Field(ref o, _) if **o == Ref::Unknown) || ref_depth(&value) > MAX_DEPTH {
                    return;
                }
                self.inner.entry(d).or_insert_with(|| value.clone());
                self.def(Owner::Local(d), Vec::new(), value, u32::from(vars[1].text_range().start()), n, false);
            }
            LOCAL_FUNCTION_STAT => {
                let Some(t) = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME) else {
                    return;
                };
                let (Some(&d), Some(body)) =
                    (self.decls.get(&t.text_range().start()), n.children().find(|c| c.kind() == FUNC_BODY))
                else {
                    return;
                };
                let f = self.func(&body, false, t.text_range().start());
                let tags = self.stat_tags(n);
                self.func_tags(f, &tags);
                if !self.top.contains(&d) {
                    self.inner.entry(d).or_insert(Ref::Func(f));
                }
                self.def(Owner::Local(d), Vec::new(), Ref::Func(f), u32::from(t.text_range().start()), n, false);
            }
            FUNCTION_STAT => {
                let (Some(name), Some(body)) =
                    (n.children().find(|c| c.kind() == FUNC_NAME), n.children().find(|c| c.kind() == FUNC_BODY))
                else {
                    return;
                };
                let parts: Vec<SyntaxToken> =
                    name.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let method = name.children_with_tokens().any(|e| e.kind() == COLON);
                let (Some(first), Some(last)) = (parts.first(), parts.last()) else { return };
                if parts.len() > MAX_DEPTH {
                    return;
                }
                let Some(owner) = self
                    .owner_of(first)
                    .or_else(|| self.decls.get(&first.text_range().start()).map(|&d| Owner::Local(d)))
                else {
                    return;
                };
                let f = self.func(&body, method, last.text_range().start());
                let tags = self.stat_tags(n);
                self.func_tags(f, &tags);
                let (owner, path) = env_global(owner, parts[1..].iter().map(|t| t.text().to_string()).collect());
                self.def(owner, path, Ref::Func(f), u32::from(last.text_range().start()), n, false);
            }
            GLOBAL_STAT => {
                // Lua 5.5 `global x, y = a, b`: a global assignment; `---@type`
                // or `---@class` above it types the first name.
                let names: Vec<SyntaxToken> = n
                    .children()
                    .filter(|c| c.kind() == GLOBAL_NAME)
                    .filter_map(|c| c.first_token())
                    .filter(|t| t.kind() == NAME)
                    .collect();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags = self.stat_tags(n);
                for (i, t) in names.iter().enumerate() {
                    let Some(owner) = self.owner_of(t) else { continue };
                    let mut value = values.get(i).map(|v| self.cast_value(v)).unwrap_or(Ref::Unknown);
                    if i == 0 {
                        if let Some(f) = values.first().and_then(|v| self.func_of(v)) {
                            self.func_tags(f, &tags);
                        }
                        if let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(&tags) {
                            self.api.class_binds.push((owner.clone(), name.to_string()));
                            if let Ref::Table(id) = value {
                                self.api.class_binds.push((Owner::Table(id), name.to_string()));
                            }
                        }
                        for tag in &tags {
                            match tag {
                                Tag::Type { tys } if tys.first().is_some_and(strong_type) => {
                                    value = Ref::Doc(tys[0].clone())
                                }
                                _ => {}
                            }
                        }
                    }
                    if value != Ref::Unknown {
                        let cast = values.get(i).is_some_and(|v| cast_type(v).is_some() || self.declared_local(v));
                        self.def(owner, Vec::new(), value, u32::from(t.text_range().start()), n, cast);
                    }
                }
            }
            ASSIGN_STAT => {
                let targets: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags =
                    if n.first_token().is_some_and(|t| t.kind() == COMMENT) { self.stat_tags(n) } else { Vec::new() };
                for (i, t) in targets.iter().enumerate() {
                    let Some((owner, path, offset)) = self.place(t) else { continue };
                    let mut value = values.get(i).map(|v| self.cast_value(v)).unwrap_or(Ref::Unknown);
                    if values.get(i).is_some_and(|v| v.kind() == LITERAL_EXPR) {
                        self.api.literal_defs.push(offset);
                    }
                    if i == 0 {
                        if let Some(f) = values.first().and_then(|v| self.func_of(v)) {
                            self.func_tags(f, &tags);
                        }
                        if path.is_empty()
                            && let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(&tags)
                        {
                            self.api.class_binds.push((owner.clone(), name.to_string()));
                            if let Ref::Table(id) = value {
                                self.api.class_binds.push((Owner::Table(id), name.to_string()));
                            }
                        }
                        for tag in &tags {
                            match tag {
                                Tag::Type { tys } if tys.first().is_some_and(strong_type) => {
                                    value = Ref::Doc(tys[0].clone())
                                }
                                _ => {}
                            }
                        }
                    }
                    // `self[k] = v` in `function cache:set(k, v)`: cache gets
                    // fields by a computed key.
                    if path.last().is_some_and(|f| f == "[]")
                        && let Owner::Local(d) = &owner
                        && let Some(object) = self.self_object(*d)
                    {
                        let r = path[..path.len() - 1].iter().fold(object, |r, f| Ref::Field(Box::new(r), f.clone()));
                        self.api.passed.push(r);
                    }
                    // `self.x = v` in a method: a field of the method's object.
                    let owner = match &owner {
                        Owner::Local(d) if !path.is_empty() => self.self_owner(*d).unwrap_or(owner),
                        _ => owner,
                    };
                    let cast = values.get(i).is_some_and(|v| cast_type(v).is_some() || self.declared_local(v));
                    self.def(owner, path, value, offset, n, cast);
                }
            }
            RETURN_STAT => {
                let Some(e) = n.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else {
                    return;
                };
                // The function the `return` belongs to, or the chunk.
                let mut up = n.parent();
                for _ in 0..MAX_UP {
                    let Some(p) = up else { return };
                    match p.kind() {
                        FUNC_BODY => {
                            let r = self.reference(&e, 0);
                            self.returns.push((p.text_range().start(), r));
                            return;
                        }
                        SOURCE_FILE => {
                            if self.api.ret.is_none() {
                                self.api.ret = Some(self.reference(&e, 0));
                            }
                            return;
                        }
                        _ => up = p.parent(),
                    }
                }
            }
            // `---@param` above `RegisterNetEvent('e', function(a) ... end)`:
            // the doc block is the call's one function argument's (LuaLS).
            CALL_STAT if n.first_token().is_some_and(|t| t.kind() == COMMENT) => {
                let funcs: Vec<SyntaxNode> = n
                    .first_child()
                    .and_then(|c| c.children().find(|a| a.kind() == ARG_LIST))
                    .map(|a| a.children().filter(|v| v.kind() == FUNCTION_EXPR).collect())
                    .unwrap_or_default();
                if let [v] = funcs.as_slice()
                    && let Some(body) = v.children().find(|c| c.kind() == FUNC_BODY)
                {
                    let f = self.func(&body, false, v.text_range().start());
                    let tags = self.stat_tags(n);
                    self.func_tags(f, &tags);
                }
            }
            CALL_EXPR => {
                self.passed(n);
                self.call(n);
            }
            METHOD_CALL_EXPR => self.passed(n),
            _ => {}
        }
    }

    /// The net event of a callback call with a literal name that registers a
    /// handler (`register`) or waits for its result.
    pub(super) fn callback(&self, call: &SyntaxNode, callee: &SyntaxNode, register: bool) -> Option<String> {
        if callee.kind() != INDEX_EXPR {
            return None;
        }
        // `local ESX = exports.es_extended:getSharedObject()` too.
        callee.first_token().filter(|t| t.kind() == NAME)?;
        let c = crate::plugin::callback_call(self.text[callee.text_range()].trim())?;
        if c.register != register {
            return None;
        }
        let name = args(call).first().and_then(|x| literal_string(self.text, x))?;
        Some(format!("{}{name}", c.prefix))
    }

    /// `FileApi::passed`: the names and fields a call gets as arguments,
    /// unless the callee is a library function other than `setmetatable` and
    /// `rawset` (of `setmetatable(obj, M)` only `obj`: `M` is read).
    pub(super) fn passed(&mut self, call: &SyntaxNode) {
        let Some(callee) = call.first_child() else { return };
        let mut only_first = false;
        if call.kind() == CALL_EXPR && matches!(callee.kind(), NAME_EXPR | INDEX_EXPR) {
            let name = &self.text[callee.text_range()];
            let root = callee.first_token().filter(|t| t.kind() == NAME);
            let global = root.is_some_and(|t| is_global(self.names, t.text_range()));
            if global
                && !matches!(name, "setmetatable" | "rawset")
                && crate::library::library().get(name).iter().next().is_some()
            {
                return;
            }
            only_first = global && name == "setmetatable";
        }
        for a in args(call).into_iter().take(if only_first { 1 } else { usize::MAX }) {
            let rowan::NodeOrToken::Node(a) = a else { continue };
            if !matches!(a.kind(), NAME_EXPR | INDEX_EXPR) {
                continue;
            }
            let mut r = self.reference(&a, 0);
            // `rawset(self, k, v)` in a method: the method's object.
            if let Ref::Local(d) = r
                && let Some(object) = self.self_object(d)
            {
                r = object;
            }
            if matches!(r, Ref::Global(_) | Ref::Local(_) | Ref::Field(..)) {
                self.api.passed.push(r);
            }
        }
    }

    /// The `---@` tags of the comments a statement starts with.
    pub(super) fn stat_tags(&self, n: &SyntaxNode) -> Vec<Tag> {
        let mut lines = Vec::new();
        for e in n.children_with_tokens() {
            match e {
                rowan::NodeOrToken::Token(t) if t.kind() == COMMENT => {
                    if let Some(rest) = self.text[t.text_range()].strip_prefix("--") {
                        lines.push((t.text_range().start() + TextSize::from(2), rest));
                    }
                }
                rowan::NodeOrToken::Token(t) if t.kind() == WHITESPACE => {}
                _ => break,
            }
        }
        if lines.is_empty() {
            Vec::new()
        } else {
            crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect()
        }
    }

    /// A local's `---@class` or `---@type`.
    pub(super) fn declare(&mut self, d: u32, tags: &[Tag]) {
        if let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(tags) {
            self.bound.insert(d, name.to_string());
            self.api.class_binds.push((Owner::Local(d), name.to_string()));
            return;
        }
        for tag in tags {
            match tag {
                Tag::Type { tys } if tys.first().is_some_and(strong_type) => {
                    self.typed.insert(d, tys[0].clone());
                }
                _ => {}
            }
        }
    }
}
