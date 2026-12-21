//! Field checks: `undefined-field`, `inject-field`, enum fields, private and
//! protected fields seen from outside (`invisible`).

use super::*;

impl<'a> FileTypes<'a> {
    /// Fields read (`v.f`, `v:m()`) on a value of a `---@class` of this file
    /// that neither the class (parents included) declares nor any code of the
    /// file writes under that name: (the name's range, the class, its chain).
    /// Silent for a class with `[K]` index fields, a parent outside the file
    /// or a basic parent (`table`): the caller still checks that no other file
    /// declares one of the chain.
    pub(crate) fn undefined_fields(&self, root: &SyntaxNode) -> Vec<(TextRange, Vec<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let enums = if inf.text.contains("@enum") { self.enum_fields() } else { Vec::new() };
        if inf.classes.is_empty()
            && inf.ext_classes.is_empty()
            && enums.is_empty()
            && !inf.text.contains("@type")
            && !inf.text.contains("@param")
        {
            return out;
        }
        // A computed write somewhere: a field a class or shape lacks stays
        // unknown only when such a write may be on a value of that type
        // (`computed_on`).
        let mut computed = false;
        let mut computed_on: Vec<SyntaxNode> = Vec::new();
        // Every name the file writes as a field, anywhere, with what it is
        // written on: a write on a value of another class does not hide it.
        enum Writer {
            Unknown,
            Node(SyntaxNode),
            Token(SyntaxToken),
        }
        let mut written: HashMap<&str, Vec<Writer>> = HashMap::default();
        for n in root.descendants() {
            let name = match n.kind() {
                INDEX_EXPR if n.parent().is_some_and(|p| p.kind() == VAR_LIST) => {
                    crate::lint::field_name(&n).map(|f| (f, n.first_child().map_or(Writer::Unknown, Writer::Node)))
                }
                FIELD_NAMED => n
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .map(|f| (f, Writer::Unknown)),
                FUNC_NAME => {
                    let parts: Vec<SyntaxToken> =
                        n.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).collect();
                    let w = if parts.len() == 2 { Writer::Token(parts[0].clone()) } else { Writer::Unknown };
                    parts.last().cloned().map(|f| (f, w))
                }
                _ => None,
            };
            if let Some((t, w)) = name {
                written.entry(self.text_of(t.text_range())).or_default().push(w);
            }
            // A computed write (`t[k] = v`, `rawset`) may set any name.
            if n.kind() == INDEX_EXPR
                && n.parent().is_some_and(|p| p.kind() == VAR_LIST)
                && crate::lint::field_name(&n).is_none()
            {
                computed = true;
                computed_on.extend(n.first_child());
            }
        }
        // The types computed writes write on, asked once and only on a miss.
        let computed_types: std::cell::OnceCell<Vec<T>> = std::cell::OnceCell::new();
        let computed_types =
            || computed_types.get_or_init(|| computed_on.iter().map(|o| non_nil(inf.expr_type(o))).collect());
        // `rec[k] = v` with `rec` a `Rec` may set any field of `Rec`; a write on
        // another table (or on a value of no known type) does not (LuaLS).
        let computed_hides_class = |names: &[String]| {
            computed && computed_types().iter().any(|t| matches!(t, T::Name(c) if names.contains(c)))
        };
        let globals = self.global_classes();
        let mut chains: HashMap<String, Option<ClassChain>> = HashMap::default();
        // Whether a write of the name may be on a value of these classes.
        let hidden = |field: &str, names: &[String]| {
            written.get(field).is_some_and(|ws| {
                ws.iter().any(|w| {
                    let class = match w {
                        Writer::Unknown => None,
                        Writer::Node(o) => match non_nil(inf.expr_type(o)) {
                            T::Name(c) => Some(c),
                            _ => None,
                        },
                        Writer::Token(t) => self.token_class(t, &globals),
                    };
                    class.is_none_or(|c| names.contains(&c) || inf.declared_class(&c).is_none())
                })
            })
        };
        let mut item = None;
        for n in root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR if n.parent().is_none_or(|p| p.kind() != VAR_LIST) => {
                    match (n.first_child(), crate::lint::field_name(&n)) {
                        (Some(o), Some(f)) => (o, f),
                        _ => continue,
                    }
                }
                METHOD_CALL_EXPR => {
                    let Some(o) = n.first_child() else { continue };
                    let Some(f) = n.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)
                    else {
                        continue;
                    };
                    (o, f)
                }
                _ => continue,
            };
            // A NUI handler's `data`: `fivem/nui-callback-field`.
            if n.children_with_tokens().any(|c| c.kind() == QUESTION) || inf.nui_handler_param(&object) == Some(0) {
                continue;
            }
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                return out;
            }
            // `X.C` on an `---@enum X` without `C`.
            if !computed && let Some((name, keys)) = self.enum_of(&object, &enums) {
                if !keys.contains(field.text()) && !written.contains_key(field.text()) {
                    out.push((field.text_range(), vec![name]));
                }
                continue;
            }
            // Without `cfx.strict` a basic type is checked only on values a doc types.
            let doc_typed = (!inf.ts_strict.get()).then(|| self.doc_typed_value(&object));
            let ot = non_nil(inf.expr_type(&object));
            // `n:upper()` on a `number`, `s:nope()` on a `string`: a value a doc
            // types (any value with `cfx.strict`) that is only
            // numbers, booleans and strings, and a field strings lack too.
            let parts = inf.open_aliases(members_of(&ot));
            let basic = |m: &T| {
                matches!(m, T::Int(_) | T::Str(..) | T::Bool(_))
                    || ["number", "integer", "boolean", "string"].iter().any(|b| is(m, b))
            };
            if !parts.is_empty()
                && parts.iter().all(basic)
                && doc_typed != Some(false)
                && !written.contains_key(field.text())
                && !(parts.iter().any(|m| matches!(m, T::Str(..)) || is(m, "string"))
                    && !crate::library::library().get(&format!("string.{}", field.text())).is_empty())
            {
                out.push((field.text_range(), Vec::new()));
                continue;
            }
            // `---@type { name: string }`, `item.nmae`: a value a doc types as a
            // shape (an alias of one, or a union of them) without `[K]` fields,
            // none of which has the field, and no code writes the name.
            let shape =
                |m: &T| matches!(m, T::Table(fs) if !fs.is_empty() && fs.iter().all(|f| matches!(f.key, Key::Name(_))));
            let parts: Vec<T> = parts.into_iter().flat_map(|m| members_of(&inf.expand(&m))).collect();
            if !parts.is_empty() && parts.iter().all(shape) {
                let lacks = |m: &T| matches!(m, T::Table(fs) if !fs.iter().any(|f| matches!(&f.key, Key::Name(n) if n == field.text())));
                if parts.iter().all(lacks)
                    && !written.contains_key(field.text())
                    && doc_typed.unwrap_or_else(|| self.doc_typed_value(&object))
                    && !(computed && computed_types().iter().any(|t| parts.contains(t) || *t == ot))
                {
                    out.push((field.text_range(), Vec::new()));
                }
                continue;
            }
            // `---@param sh Circle|Square`, `sh.radius`: a field only some of
            // the classes have (`cfx.strict`; `sh.kind == 'circle'` narrows
            // first), or none of them (always, as LuaLS).
            // A basic member has no fields but a string's library functions
            // (`Box|string`, `res.v` after `pcall` without testing `ok`).
            if let T::Union(ms) = &ot
                && let Some(rows) = inf
                    .open_aliases(ms.clone())
                    .iter()
                    .map(|m| match m {
                        T::Name(c) if inf.declared_class(c).is_some() => {
                            self.class_chain(c).map(|(chain, fields)| (chain, fields.contains(field.text()), false))
                        }
                        m if basic(m) => {
                            let stringy = matches!(m, T::Str(..)) || is(m, "string");
                            let has = stringy
                                && !crate::library::library().get(&format!("string.{}", field.text())).is_empty();
                            Some((vec![crate::luacats::view(&widen(m))], has, true))
                        }
                        _ => None,
                    })
                    .collect::<Option<Vec<(Vec<String>, bool, bool)>>>()
            {
                // A write of the name may be on one of the classes; no write gives
                // a string or a number a field.
                let lacking: Vec<&(Vec<String>, bool, bool)> = rows.iter().filter(|(_, has, _)| !has).collect();
                let classes: Vec<String> =
                    lacking.iter().filter(|r| !r.2).flat_map(|(chain, _, _)| chain.iter().cloned()).collect();
                let open = !classes.is_empty() && (hidden(field.text(), &classes) || computed_hides_class(&classes));
                // None has it: a basic member alone (`string|Box`, no write gives a
                // string a field) does not make it known.
                let none = lacking.len() == rows.len() && !classes.is_empty() && !open;
                if none {
                    out.push((field.text_range(), classes));
                } else if inf.ts_strict.get()
                    && !lacking.is_empty()
                    && lacking.len() < rows.len()
                    && (!open || lacking.iter().any(|r| r.2))
                {
                    let names: Vec<String> = lacking
                        .iter()
                        .filter(|r| r.2 || !open)
                        .flat_map(|(chain, _, _)| chain.iter().cloned())
                        .collect();
                    out.push((field.text_range(), names));
                }
                continue;
            }
            let T::Name(class) = ot else { continue };
            // A library module's class (`---@type tablelib`): its functions.
            if inf.declared_class(&class).is_none()
                && let Some(members) = crate::library::module_members(&class)
            {
                if !members.contains(field.text()) && !hidden(field.text(), std::slice::from_ref(&class)) {
                    out.push((field.text_range(), Vec::new()));
                }
                continue;
            }
            // `---@generic T: A|B`: a field of neither.
            let classes = if inf.declared_class(&class).is_some() {
                vec![class]
            } else {
                self.generic_bound_classes(&object, &class)
            };
            if classes.is_empty() {
                continue;
            }
            let mut names = Vec::new();
            let mut known = false;
            for class in &classes {
                let Some(chain) = chains.entry(class.clone()).or_insert_with(|| self.class_chain(class)).clone() else {
                    known = true;
                    break;
                };
                if chain.1.contains(field.text()) {
                    known = true;
                    break;
                }
                names.extend(chain.0);
            }
            if !known && !hidden(field.text(), &names) && !computed_hides_class(&names) {
                out.push((field.text_range(), names));
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// The `---@enum`s of the file whose table has only named fields: (the
    /// variable's declaration or global name, the enum, its keys).
    pub(super) fn enum_fields(&self) -> Vec<(Result<usize, String>, String, crate::fx::HashSet<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        for st in inf.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(name) = stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
                Tag::Enum { name, .. } => Some(name),
                _ => None,
            }) else {
                continue;
            };
            let Some(table) = st
                .children()
                .find(|c| c.kind() == EXPR_LIST)
                .and_then(|l| l.first_child())
                .filter(|t| t.kind() == TABLE_EXPR)
            else {
                continue;
            };
            if table.children().any(|f| f.kind() != FIELD_NAMED) {
                continue;
            }
            let keys = table
                .children()
                .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
                .map(|t| t.text().to_string())
                .collect();
            let target = match st.kind() {
                LOCAL_STAT => {
                    let Some(n) = st.children().find(|c| c.kind() == LOCAL_NAME) else { continue };
                    let Some(d) = inf.decl_at(n.first_token().map_or(n.text_range(), |t| t.text_range())) else {
                        continue;
                    };
                    Ok(d)
                }
                _ => {
                    let Some(v) = st
                        .children()
                        .find(|c| c.kind() == VAR_LIST)
                        .and_then(|l| l.first_child())
                        .filter(|v| v.kind() == NAME_EXPR)
                    else {
                        continue;
                    };
                    Err(inf.text[v.text_range()].to_string())
                }
            };
            out.push((target, name, keys));
        }
        out
    }

    /// The enum a name reads, with its keys.
    pub(super) fn enum_of<'e>(
        &self,
        object: &SyntaxNode,
        enums: &'e [(Result<usize, String>, String, crate::fx::HashSet<String>)],
    ) -> Option<(String, &'e crate::fx::HashSet<String>)> {
        let inf = &self.inf;
        if object.kind() != NAME_EXPR || enums.is_empty() {
            return None;
        }
        let target = inf.ref_at(object.first_token()?.text_range())?.target;
        enums
            .iter()
            .find(|(t, _, _)| match (t, target) {
                (Ok(d), Target::Decl(x)) => *d == x,
                (Err(g), Target::Global) => *g == inf.text[object.text_range()],
                _ => false,
            })
            .map(|(_, n, k)| (n.clone(), k))
    }

    /// The classes a `---@generic T: A|B` of the function around `e` is bound to.
    pub(super) fn generic_bound_classes(&self, e: &SyntaxNode, g: &str) -> Vec<String> {
        let inf = &self.inf;
        let Some(st) = e.ancestors().find(|a| a.kind() == FUNC_BODY).and_then(|b| inf.doc_stat_of(&b)) else {
            return Vec::new();
        };
        let bound = stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
            Tag::Generic { names } => names.into_iter().find(|(n, _)| n == g).and_then(|(_, b)| b),
            _ => None,
        });
        let members = match bound {
            Some(T::Name(c)) => vec![c],
            Some(T::Union(ps)) => {
                ps.into_iter().filter_map(|p| if let T::Name(c) = p { Some(c) } else { None }).collect()
            }
            _ => return Vec::new(),
        };
        if members.iter().all(|c| inf.classes.contains_key(c)) { members } else { Vec::new() }
    }

    /// The class a name token's variable defines: `---@class C` above its
    /// `local` or global assignment, and `self` in `function v:m()` of such a
    /// variable.
    pub(super) fn token_class(&self, tok: &SyntaxToken, globals: &HashMap<String, String>) -> Option<String> {
        let inf = &self.inf;
        match inf.ref_at(tok.text_range())?.target {
            Target::Global => globals.get(tok.text()).cloned(),
            Target::Decl(d) => {
                let decl = &inf.names.decls[d];
                match decl.kind {
                    DeclKind::Local => {
                        let st = inf.decl_stat(d)?;
                        // Only the first name of the statement takes the tag.
                        let first = st.children().find(|c| c.kind() == LOCAL_NAME)?;
                        if first.text_range() != decl.range && !first.text_range().contains_range(decl.range) {
                            return None;
                        }
                        class_tag(inf.text, &st)
                    }
                    DeclKind::SelfParam => {
                        let colon = crate::util::token_at(&inf.root, decl.range.start())?;
                        let fname = colon.parent().filter(|p| p.kind() == FUNC_NAME)?;
                        let parts: Vec<SyntaxToken> = fname
                            .children_with_tokens()
                            .filter_map(|e| e.into_token())
                            .filter(|t| t.kind() == NAME)
                            .collect();
                        if parts.len() != 2 {
                            return None;
                        }
                        self.token_class(&parts[0], globals)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Field names of each class's own table in this file: the constructor
    /// under `---@class C` and the writes on a variable of the class.
    pub(super) fn class_table_fields(
        &self,
        globals: &HashMap<String, String>,
    ) -> HashMap<String, crate::fx::HashSet<String>> {
        let inf = &self.inf;
        let mut out: HashMap<String, crate::fx::HashSet<String>> = HashMap::default();
        for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(class) = class_tag(inf.text, &st) else { continue };
            let Some(table) = st
                .children()
                .find(|c| c.kind() == EXPR_LIST)
                .and_then(|l| l.first_child())
                .filter(|v| v.kind() == TABLE_EXPR)
            else {
                continue;
            };
            let names = table
                .children()
                .filter(|f| f.kind() == FIELD_NAMED)
                .filter_map(|f| crate::fields::table_key(&f).map(|(k, ..)| k));
            out.entry(class).or_default().extend(names);
        }
        for (o, f, _, _) in self.field_writes() {
            if let Some(class) = self.token_class(&o, globals) {
                out.entry(class).or_default().insert(f.text().to_string());
            }
        }
        out
    }

    /// Globals a `---@class` tag sits on (`---@class C` above `C = {}`).
    pub(super) fn global_classes(&self) -> HashMap<String, String> {
        self.globals.get_or_init(|| self.global_classes_inner()).clone()
    }

    pub(super) fn global_classes_inner(&self) -> HashMap<String, String> {
        let inf = &self.inf;
        let mut out = HashMap::default();
        for st in inf.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
            let Some(target) = st
                .children()
                .find(|c| c.kind() == VAR_LIST)
                .and_then(|v| v.first_child())
                .filter(|t| t.kind() == NAME_EXPR)
            else {
                continue;
            };
            let Some(tok) = target.first_token() else { continue };
            if inf.ref_at(tok.text_range()).is_some_and(|r| r.target == Target::Global)
                && let Some(c) = class_tag(inf.text, &st)
            {
                out.insert(tok.text().to_string(), c);
            }
        }
        out
    }

    /// The writes of the file as (object token, field token, a `:` method, the
    /// object expression of `o.f = v`): `o.f = v` and `function o.f()` /
    /// `function o:f()` on a plain name, and `a.b.f = v` on a path of names
    /// (the token its first name).
    pub(super) fn field_writes(&self) -> Vec<(SyntaxToken, SyntaxToken, bool, Option<SyntaxNode>)> {
        let mut out = Vec::new();
        for n in self.inf.root.descendants() {
            match n.kind() {
                INDEX_EXPR if n.parent().is_some_and(|p| p.kind() == VAR_LIST) => {
                    let (Some(o), Some(f)) =
                        (n.first_child().filter(|o| self.name_path(o).is_some()), crate::lint::field_name(&n))
                    else {
                        continue;
                    };
                    if let Some(t) = o.first_token() {
                        out.push((t, f, false, Some(o)));
                    }
                }
                FUNC_NAME => {
                    let parts: Vec<SyntaxToken> =
                        n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                    if parts.len() == 2 {
                        let colon = n.children_with_tokens().any(|e| e.kind() == COLON);
                        out.push((parts[0].clone(), parts[1].clone(), colon, None));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `a.b.c` written as names and dots only: the path, spaces left out.
    pub(super) fn name_path(&self, e: &SyntaxNode) -> Option<String> {
        let path: String = self.inf.text[e.text_range()].split_whitespace().collect();
        let ok = matches!(e.kind(), NAME_EXPR | INDEX_EXPR)
            && path.split('.').all(|p| {
                p.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        ok.then_some(path)
    }

    /// The classes `---@class C` gives a path of names (`---@class C` above
    /// `Fw.P = {}`): the path, the class.
    pub(super) fn path_classes(&self) -> HashMap<String, String> {
        let inf = &self.inf;
        let mut out = HashMap::default();
        for st in inf.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
            let Some(target) = st
                .children()
                .find(|c| c.kind() == VAR_LIST)
                .and_then(|v| v.first_child())
                .filter(|t| t.kind() == INDEX_EXPR)
            else {
                continue;
            };
            if let (Some(path), Some(c)) = (self.name_path(&target), class_tag(inf.text, &st)) {
                out.insert(path, c);
            }
        }
        out
    }

    /// The table constructor a class-defining statement assigns first.
    pub(super) fn class_constructor(st: &SyntaxNode) -> Option<SyntaxNode> {
        st.children().find(|c| c.kind() == EXPR_LIST)?.first_child().filter(|v| v.kind() == TABLE_EXPR)
    }

    /// inject-field: a field written on a value of a `---@class` of this file
    /// (or a `---@type { a: T }` local) that the type does not declare and no
    /// code of the file defines on the class's own variable; with `(exact)`
    /// also writes on that variable and its constructor's fields. (The
    /// field's range, the class chain, the message, whether it is an excess
    /// constructor field of `cfx.strict` or a write on an `(exact)` class or
    /// `interface`.) The caller checks no other file declares the chain; for
    /// those two kinds, that the files declaring it can be read, as for
    /// undefined-field.
    /// A new flow budget for the next check (see `Infer::fresh_flow`).
    pub(crate) fn fresh_flow(&self) {
        self.inf.fresh_flow();
    }

    /// A check at `at` is done: if its budget ran out, the place is noted.
    pub(crate) fn check_done(&self, at: TextRange) {
        if self.inf.exhausted.get() {
            self.inf.gave_up(at);
        }
    }

    /// The first place a check was skipped because its flow budget ran out.
    pub(crate) fn skipped_at(&self) -> Option<TextRange> {
        self.inf.skipped_at.get()
    }

    pub(crate) fn inject_fields(&self) -> Vec<(TextRange, Vec<String>, String, bool)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        // A shape a doc gives: this file's (`---@type {`, `---@return {`, an
        // inline type), or another file's function's return (G9).
        let shape_doc = inf.text.contains("---@") && inf.text.contains('{');
        let tables = shape_doc
            || inf
                .ext_calls
                .values()
                .flatten()
                .any(|f| f.rets.iter().any(|r| crate::luacats::view(&r.ty).contains('{')));
        // Excess constructor fields, and writes on an `(exact)` class or
        // `interface`: another file's classes too.
        if inf.classes.is_empty() && !tables && inf.ext_classes.is_empty() {
            return out;
        }
        let globals = self.global_classes();
        let writes = self.field_writes();
        let paths = self.path_classes();
        // `a.b.f = v`: the class `a.b`'s own variable is of, if any.
        let own_class = |o: &SyntaxToken, object: &Option<SyntaxNode>| match object {
            Some(e) if e.kind() == INDEX_EXPR => self.name_path(e).and_then(|p| paths.get(&p).cloned()),
            _ => self.token_class(o, &globals),
        };
        // Names defined on each class's own variable.
        let mut defined: HashMap<String, crate::fx::HashSet<String>> = HashMap::default();
        for (o, f, _, object) in &writes {
            if let Some(c) = own_class(o, object) {
                defined.entry(c).or_default().insert(f.text().to_string());
            }
        }
        let mut exact_tables = Vec::new();
        let mut own_tables = Vec::new();
        for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(c) = class_tag(inf.text, &st) else { continue };
            let Some(table) = Self::class_constructor(&st) else { continue };
            own_tables.push(table.clone());
            let names: Vec<SyntaxToken> = table
                .children()
                .filter(|f| f.kind() == FIELD_NAMED)
                .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
                .collect();
            if inf.classes.get(&c).is_some_and(|d| d.exact) {
                exact_tables.push((c.clone(), names.clone()));
            }
            defined.entry(c).or_default().extend(names.iter().map(|t| t.text().to_string()));
        }
        let message = |class: &str, field: &str, fix: String| {
            format!("Fields cannot be injected into the reference of `{class}` for `{field}`. {fix}")
                .trim_end()
                .to_string()
        };
        for (c, names) in exact_tables {
            let Some((chain, fields)) = self.class_chain(&c) else { continue };
            for t in names.iter().filter(|t| !fields.contains(t.text())) {
                out.push((t.text_range(), chain.clone(), message(&c, t.text(), String::new()), false));
            }
        }
        // `cfx.strict`: a constructor given where classes are expected
        // (`---@type C`, a parameter, a field), not a class's own table: a
        // named field none of them has (TypeScript's excess property check).
        let mut table_item = None;
        if inf.ts_strict.get() {
            for table in inf.root.descendants().filter(|n| n.kind() == TABLE_EXPR && !own_tables.contains(n)) {
                if !inf.next_item(&mut out, &mut table_item, table.text_range()) {
                    return out;
                }
                let classes: Vec<String> = match inf.expected_type(&table).map(non_nil) {
                    Some(T::Name(c)) => vec![c],
                    Some(T::Union(ps)) => {
                        let Some(cs) = ps
                            .into_iter()
                            .filter(|p| !is(p, "nil"))
                            .map(|p| if let T::Name(c) = p { Some(c) } else { None })
                            .collect::<Option<Vec<String>>>()
                        else {
                            continue;
                        };
                        cs
                    }
                    _ => continue,
                };
                let Some(chains) = classes.iter().map(|c| self.class_chain(c)).collect::<Option<Vec<ClassChain>>>()
                else {
                    continue;
                };
                let known = |f: &str| {
                    chains.iter().any(|(chain, fields)| {
                        fields.contains(f) || chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(f)))
                    })
                };
                let all: Vec<String> = chains.iter().flat_map(|(chain, _)| chain.iter().cloned()).collect();
                let view = classes.join("|");
                let named: Vec<SyntaxToken> = table
                    .children()
                    .filter(|f| f.kind() == FIELD_NAMED)
                    .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
                    .collect();
                // A constructor sharing no field with the classes: a doc that
                // does not describe it (ox_target's `OxTargetOption` declares
                // only `resource`).
                if !named.iter().any(|t| known(t.text())) && classes.iter().all(|c| !inf.classes.contains_key(c)) {
                    continue;
                }
                for t in named {
                    if !known(t.text()) {
                        out.push((t.text_range(), all.clone(), message(&view, t.text(), String::new()), true));
                    }
                }
            }
        }
        let mut item = None;
        inf.end_items(&mut out, table_item);
        for (o, f, method, object) in &writes {
            if !inf.next_item(&mut out, &mut item, f.text_range()) {
                return out;
            }
            let own = own_class(o, object);
            let nested = object.as_ref().is_some_and(|e| e.kind() == INDEX_EXPR);
            if let Some(c) = &own {
                let self_node = inf.ref_at(o.text_range()).is_some_and(
                    |r| matches!(r.target, Target::Decl(d) if inf.names.decls[d].kind == DeclKind::SelfParam),
                );
                if !inf.classes.get(c).is_some_and(|d| d.exact) || (*method && !self_node) {
                    continue;
                }
            }
            // The object's type where it is written (LuaLS's view there: `x = x or {}`
            // makes it `C|table`, which takes any field).
            let target = inf.ref_at(o.text_range()).map(|r| r.target);
            // A global no class or shape types (its cached type) has nothing to
            // check: its writes skip the read at the write.
            if target == Some(Target::Global)
                && !nested
                && !members_of(&inf.expand_aliases(&non_nil(inf.global_type(o.text())), 0))
                    .iter()
                    .any(|m| matches!(m, T::Table(_)) || matches!(m, T::Name(n) if self.class_chain(n).is_some()))
            {
                continue;
            }
            let t = match (object, target) {
                (Some(e), Some(Target::Decl(_) | Target::Global)) => inf.expr_type(e),
                (None, Some(Target::Decl(d))) => inf.decl_type(d),
                // `function G.f()` on a global `---@type C` (or a cast) gives.
                (None, Some(Target::Global)) => match o.parent() {
                    Some(n) => inf.global_read(&n, o.text()),
                    None => inf.global_type(o.text()),
                },
                _ => continue,
            };
            // `---@type Al` with `---@alias Al State`: the class.
            let t = match inf.expand_aliases(&non_nil(t), 0) {
                T::Union(parts) => {
                    let parts: Vec<T> = parts
                        .into_iter()
                        .filter(|p| !is(p, "nil") && !matches!(p, T::Bool(false)) && !is(p, "false"))
                        .collect();
                    if parts.len() != 1 {
                        if own.is_none()
                            && !nested
                            && let Some((chain, msg)) = self.union_injected(&parts, f.text(), &defined)
                        {
                            let var =
                                object.as_ref().and_then(|e| self.name_path(e)).unwrap_or_else(|| o.text().to_string());
                            out.push((
                                f.text_range(),
                                chain,
                                message(&msg, f.text(), format!("To do so, use `---@class` for `{var}`.")),
                                false,
                            ));
                        }
                        continue;
                    }
                    parts.into_iter().next().unwrap_or_else(unknown)
                }
                t => t,
            };
            match t {
                T::Name(class) => {
                    let Some((chain, fields)) = self.class_chain(&class) else { continue };
                    if fields.contains(f.text()) {
                        continue;
                    }
                    // A reference: what the class's own variable defines counts too.
                    if own.is_none() && chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(f.text()))) {
                        continue;
                    }
                    // An `interface` (or `(exact)` class) is a closed shape, of
                    // whatever file: checked against its declaration
                    // wherever that is, and under the strict profile told so.
                    let exact = chain.iter().any(|c| inf.declared_class(c).is_some_and(|d| d.exact));
                    let msg = if exact && inf.strict_profile.get() {
                        format!("`{class}` has no field `{}`: declare it in `{class}`.", f.text())
                    } else if own.is_none() {
                        let var =
                            object.as_ref().and_then(|e| self.name_path(e)).unwrap_or_else(|| o.text().to_string());
                        message(&class, f.text(), format!("To do so, use `---@class` for `{var}`."))
                    } else {
                        message(&class, f.text(), String::new())
                    };
                    out.push((f.text_range(), chain, msg, exact));
                }
                T::Table(shape) if own.is_none() && !nested => {
                    // A shape is a doc's (`---@type`, a `---@return` read through
                    // `pcall` and `ipairs`, G9): a constructor is a `table`, which
                    // takes any field.
                    let Some(Target::Decl(_)) = inf.ref_at(o.text_range()).map(|r| r.target) else { continue };
                    if shape.iter().any(|s| !matches!(s.key, Key::Name(_)))
                        || shape.iter().any(|s| matches!(&s.key, Key::Name(n) if n == f.text()))
                    {
                        continue;
                    }
                    let view = crate::luacats::view(&T::Table(shape));
                    out.push((
                        f.text_range(),
                        Vec::new(),
                        message(&view, f.text(), "To allow injection, add `[any]: any` to the definition.".to_string()),
                        false,
                    ));
                }
                _ => {}
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// A field written on a value of a union of classes (`A1|L1`, `A1|string`)
    /// that no member has, as LuaLS's inject-field: none if a member is
    /// `table`, `any`, `unknown` or a shape, or a member is no class or
    /// primitive. (Every member's chain, the union's view.)
    pub(super) fn union_injected(
        &self,
        parts: &[T],
        field: &str,
        defined: &HashMap<String, crate::fx::HashSet<String>>,
    ) -> Option<(Vec<String>, String)> {
        let mut chains = Vec::new();
        for p in parts {
            match p {
                T::Name(n)
                    if matches!(n.as_str(), "string" | "number" | "integer" | "boolean" | "function" | "true") =>
                {
                    // `s.len = v` on a string: a string library name.
                    if n == "string" && !crate::library::library().get(&format!("string.{field}")).is_empty() {
                        return None;
                    }
                }
                T::Name(n) => {
                    let (chain, fields) = self.class_chain(n)?;
                    if fields.contains(field) || chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(field)))
                    {
                        return None;
                    }
                    chains.extend(chain);
                }
                T::Str(..) | T::Int(_) | T::Bool(_) => {}
                _ => return None,
            }
        }
        (!chains.is_empty()).then(|| (chains, crate::luacats::view(&T::Union(parts.to_vec()))))
    }

    /// invisible: a `---@field private` / `protected` field of a class of
    /// this file read or written outside that class (its own variable, `self`
    /// or a function stored on it), or for `protected` outside its
    /// subclasses: (the field's range, the class declaring it, the message).
    /// `private` / `protected`: `doc.privateName` / `doc.protectedName` globs
    /// for the fields without a visibility of their own, `---@field`s or
    /// fields of the class's own table (its constructor, `C.f = v`,
    /// `function C:f()`, `self.f = v` in its methods).
    /// `lua`: the names are Lua patterns found anywhere in the field name
    /// (`Lua.doc.regengine` `lua`), else whole-name globs.
    pub(crate) fn invisible_fields(
        &self,
        private: &[String],
        protected: &[String],
        lua: bool,
    ) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let named = !private.is_empty() || !protected.is_empty();
        if !named
            && !inf.classes.values().chain(inf.ext_classes.values()).any(|c| {
                c.fields.iter().any(|f| {
                    matches!(
                        f.visibility,
                        Some(crate::luacats::Visibility::Private | crate::luacats::Visibility::Protected)
                    )
                })
            })
        {
            return out;
        }
        let globals = self.global_classes();
        let table_fields = self.class_table_fields(&globals);
        // A field the class's own table is given (constructor, `C.f = v`,
        // `self.f = v` in its methods, here or in another file).
        let own_table = |c: &str, f: &str| {
            table_fields.get(c).is_some_and(|s| s.contains(f))
                || self.ext_table_fields.contains(&(c.to_string(), f.to_string()))
        };
        let mut item = None;
        for n in inf.root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR => match (n.first_child(), crate::lint::field_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                METHOD_CALL_EXPR => match (n.first_child(), crate::api::method_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                _ => continue,
            };
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                return out;
            }
            let T::Name(class) = non_nil(inf.expr_type(&object)) else { continue };
            let Some((owner, vis)) = self.field_owner(&class, field.text(), &own_table) else { continue };
            use crate::luacats::Visibility as V;
            // `doc.privateName` before `doc.protectedName`, as LuaLS reads them.
            let by_name = |names: &[String]| {
                names.iter().any(|g| {
                    if lua {
                        crate::luapat::find(field.text(), g)
                    } else {
                        crate::manifest::glob_exact(g, field.text())
                    }
                })
            };
            let vis = vis.or_else(|| {
                if by_name(private) {
                    Some(V::Private)
                } else if by_name(protected) {
                    Some(V::Protected)
                } else {
                    None
                }
            });
            let Some(vis) = vis else { continue };
            if !matches!(vis, V::Private | V::Protected) {
                continue;
            }
            // Whose code this is: the object's own class, else the class of the
            // variable the enclosing function is stored on.
            let mine = match object.kind() {
                NAME_EXPR => object.first_token().and_then(|t| self.code_class(&t, &globals)),
                // `lib.ped.__name` with `---@class Ped` on `lib.ped = ...`.
                INDEX_EXPR => self.name_path(&object).and_then(|p| self.inf.path_class(&p)),
                _ => None,
            }
            .or_else(|| self.env_class(&n, &globals));
            let visible = match &mine {
                None => false,
                Some(m) if *m == owner => true,
                Some(m) => vis == V::Protected && self.class_chain(m).is_some_and(|(chain, _)| chain.contains(&owner)),
            };
            if !visible {
                let message = match vis {
                    V::Private => {
                        format!("Field `{}` is private, it can only be accessed in class `{owner}`.", field.text())
                    }
                    _ => format!(
                        "Field `{}` is protected, it can only be accessed in class `{owner}` and its subclasses.",
                        field.text()
                    ),
                };
                out.push((field.text_range(), owner, message));
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// Every `obj.x` / `obj:x()` of the file whose object is of a class:
    /// (the field's range, the class, the field).
    pub(crate) fn class_field_uses(&self) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let mut item = None;
        for n in inf.root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR => match (n.first_child(), crate::lint::field_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                METHOD_CALL_EXPR => match (n.first_child(), crate::api::method_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                _ => continue,
            };
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                break;
            }
            if let T::Name(class) = non_nil(inf.expr_type(&object)) {
                out.push((field.text_range(), class, field.text().to_string()));
            }
        }
        inf.end_items(&mut out, item);
        out
    }
}
