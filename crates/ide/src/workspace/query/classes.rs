//! Classes across files: where a class is declared and written, SQL row
//! types, a class's field types and functions, and the views of a type.

use super::*;

impl<'a> Q<'a> {
    pub(super) fn class_exists(&self, name: &str, res: Option<usize>) -> bool {
        self.row_fields(name, res).is_some()
            || crate::sql_schema::rows_element(name).is_some_and(|e| self.row_fields(&e, res).is_some())
            || !self.class_files(name, res).is_empty()
            || crate::library::classes().contains_key(name)
    }

    /// The files that declare a class or bind values to it: the resource's own
    /// when it has any, else those of the resources its manifest names
    /// (`dependency`, `@res/` imports), else every one in the workspace; the
    /// open file too.
    pub(super) fn class_files(&self, name: &str, res: Option<usize>) -> Vec<&'a str> {
        let mut out: Vec<&'a str> = Vec::new();
        if let Some(files) = self.ws.classes.get(name) {
            let of = |set: &[usize]| -> Vec<&'a str> {
                files
                    .iter()
                    .filter(|f| self.entry(f).and_then(|e| e.resource).is_some_and(|r| set.contains(&r)))
                    .map(String::as_str)
                    .collect()
            };
            // One file: every tier gives it.
            let res = res.filter(|_| files.len() > 1);
            let own = res.map(|r| of(&[r])).unwrap_or_default();
            let related =
                if own.is_empty() { res.map(|r| of(&self.ws.related(r))).unwrap_or_default() } else { Vec::new() };
            out = if !own.is_empty() {
                own
            } else if !related.is_empty() {
                related
            } else {
                files.iter().map(String::as_str).collect()
            };
        }
        if let Some((k, api)) = self.overlay
            && !out.contains(&k)
            && (api.classes.iter().any(|c| c.name == name) || api.class_binds.iter().any(|(_, c)| c == name))
        {
            out.push(k);
        }
        out
    }

    /// A class's `---@field`s and parents: workspace declarations, else the
    /// library's.
    pub(super) fn class_defs(&self, name: &str, res: Option<usize>) -> Vec<(&'a api::ClassDef, Option<&'a str>)> {
        let mut out = Vec::new();
        for f in self.class_files(name, res) {
            if let Some(api) = self.api(f) {
                out.extend(api.classes.iter().filter(|c| c.name == name).map(|c| (c, Some(f))));
            }
        }
        if out.is_empty()
            && let Some(lib) = crate::library::classes().get(name)
        {
            out.extend(lib.iter().map(|c| (c, None)));
        }
        out
    }

    /// The fields of a database row class (`crate::sql_schema::select_row`):
    /// name, type and the column they come from, typed by the table the
    /// workspace's `.sql` files create (the resource's own first); `any` for
    /// a column no file declares. `None`: not a row, or `SELECT *` of a table
    /// no file creates.
    pub(super) fn row_fields(&self, name: &str, res: Option<usize>) -> Option<Vec<(String, DocType, String)>> {
        let (table, fields) = crate::sql_schema::parse_row_class(name)?;
        let columns = self.ws.sql_columns(&table, res);
        let any = || DocType::Name("any".into());
        Some(match fields {
            None => {
                columns?.iter().map(|c| (c.name.clone(), c.ty.clone(), format!("`{table}`.`{}`", c.name))).collect()
            }
            Some(fs) => fs
                .into_iter()
                .map(|(n, c)| {
                    let ty = columns
                        .and_then(|cs| cs.iter().find(|x| !c.is_empty() && x.name.eq_ignore_ascii_case(&c)))
                        .map_or_else(any, |x| x.ty.clone());
                    let desc = if c.is_empty() { String::new() } else { format!("`{table}`.`{c}`") };
                    (n, ty, desc)
                })
                .collect(),
        })
    }

    /// A database row as the editor shows it: `{ name: string, price: string, ... }`.
    pub(super) fn row_view(&self, name: &str, res: Option<usize>) -> Option<String> {
        if let Some(e) = crate::sql_schema::rows_element(name) {
            return self.row_view(&e, res).map(|v| format!("{v}[]"));
        }
        let fs = self.row_fields(name, res)?;
        let mut parts: Vec<String> =
            fs.iter().take(8).map(|(n, t, _)| format!("{n}: {}", crate::luacats::view(t))).collect();
        if fs.len() > 8 {
            parts.push("...".into());
        }
        Some(format!("{{ {} }}", parts.join(", ")))
    }

    /// The database row (or list of rows) `r` holds, as a table type of its
    /// columns: what a hover lists under a local the file cannot type. The
    /// value is followed as completion follows it (`rows[1]`, a loop's row).
    pub(super) fn row_type(&self, r: &Ref, cx: &Cx) -> Option<DocType> {
        if let Ref::Doc(DocType::Name(n)) = r {
            return self.row_type_named(n, cx.res);
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                self.members(&a, &mut members, &mut seen);
            }
        }
        // The row classes the value reached; none for any other value.
        seen.iter()
            .filter(|a| a.path.is_empty())
            .filter_map(|a| if let Base::Class { name, res, .. } = &a.base { Some((name, *res)) } else { None })
            .filter(|(name, res)| self.row_fields(name, *res).is_some())
            .min()
            .and_then(|(name, res)| self.row_type_named(name, res))
    }

    pub(super) fn row_type_named(&self, name: &str, res: Option<usize>) -> Option<DocType> {
        if let Some(e) = crate::sql_schema::rows_element(name) {
            return self.row_type_named(&e, res).map(|t| DocType::Array(Box::new(t)));
        }
        let fields = self.row_fields(name, res)?;
        Some(DocType::Table(
            fields
                .into_iter()
                .map(|(n, ty, _)| crate::luacats::TableField { key: crate::luacats::Key::Name(n), ty, optional: false })
                .collect(),
        ))
    }

    /// The declared types of a class field, parents included.
    pub(super) fn class_field_types(&self, name: &str, res: Option<usize>, field: &str, cx: &Cx) -> Vec<(DocType, Cx)> {
        let mut out = Vec::new();
        // A list of rows: its elements.
        if let Some(e) = crate::sql_schema::rows_element(name) {
            if field == "[]" && self.row_fields(&e, res).is_some() {
                out.push((DocType::Name(e), cx.clone()));
            }
            return out;
        }
        if let Some(fs) = self.row_fields(name, res) {
            return fs.into_iter().filter(|(n, _, _)| n == field).map(|(_, t, _)| (t, cx.clone())).collect();
        }
        let mut todo = vec![name.to_string()];
        let mut seen = HashSet::default();
        let mut sides = Vec::new();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 32 {
                continue;
            }
            for (def, file) in self.class_defs(&c, res) {
                let fcx = file.map_or_else(|| cx.clone(), |f| self.cx_of(f, cx.side));
                if !def.fields.is_empty() {
                    sides.push(fcx.side);
                }
                out.extend(def.fields.iter().filter(|f| f.name == field).map(|f| (f.ty.clone(), fcx.clone())));
                todo.extend(def.parents.iter().cloned());
            }
        }
        if let Some(other) = split_side(cx.side, sides.into_iter()) {
            out.retain(|(_, c)| c.side != other);
        }
        out
    }

    /// `---@field name fun(...)` of the classes bound to the anchor's table.
    /// Through other names for the table too: a script's `Api = exports.lib:get()`
    /// reaches the library's own table and its class.
    /// `side`: where the call is, which picks a server or client declaration.
    pub(super) fn class_field_funs(&self, a: &Anchor, side: FileSide) -> Vec<Val> {
        let mut out = Vec::new();
        let mut todo = vec![a.clone()];
        let mut seen: Vec<Anchor> = Vec::new();
        while let Some(a) = todo.pop() {
            if seen.contains(&a) || seen.len() >= 8 {
                continue;
            }
            seen.push(a.clone());
            for alias in self.aliases(&a, true) {
                if let (Base::Class { name, res, .. }, [field]) = (&alias.base, alias.path.as_slice()) {
                    let cx = Cx { file: String::new(), res: *res, side };
                    for (ty, fcx) in self.class_field_types(name, *res, field, &cx) {
                        let mut inner = Vec::new();
                        self.resolve_doc(&ty, &fcx, &mut inner);
                        out.extend(inner.into_iter().filter(|v| matches!(v, Val::Fun(..))));
                    }
                } else if alias.path.len() == 1 {
                    todo.push(alias);
                }
            }
        }
        out
    }

    /// Function types a callee has from doc comments.
    /// `obj:m()` gives `obj` itself: `m`, a documented function on the
    /// object's table or on a class of it (parents included), returns the
    /// type its first parameter takes (`---@generic T`, `---@param class T`,
    /// `---@return T`: ox_lib's `Class:new()`).
    pub(super) fn returns_object(&self, object: &Ref, m: &str, cx: &Cx) -> bool {
        let same = |p: Option<&DocType>, r: Option<&DocType>| match (p, r) {
            (Some(p), Some(DocType::Name(r))) => match p {
                DocType::Name(n) => n == r,
                DocType::Union(us) => us.iter().any(|u| matches!(u, DocType::Name(n) if n == r)),
                _ => false,
            },
            _ => false,
        };
        let callee = Ref::Field(Box::new(object.clone()), m.to_string());
        if self
            .doc_funs(&callee, cx)
            .iter()
            .any(|(f, _)| same(f.params.first().and_then(|p| p.ty.as_ref()), f.rets.first().map(|r| &r.ty)))
        {
            return true;
        }
        let gives = |funcs: &[(&FuncDef, Cx)]| {
            funcs
                .iter()
                .any(|(f, _)| !f.method && same(f.param_types.first().and_then(|t| t.as_ref()), f.returns.first()))
        };
        let mut funcs = Vec::new();
        self.funcs_of_ref(&callee, cx, &mut funcs, &mut HashSet::default());
        if gives(&funcs) {
            return true;
        }
        let mut vals = Vec::new();
        self.resolve(object, cx, &mut vals);
        let mut todo: Vec<(String, Option<usize>, FileSide)> = Vec::new();
        for v in vals {
            let Val::Anchor(a) = v else { continue };
            if !a.path.is_empty() {
                continue;
            }
            if let Base::Class { name, res, side } = &a.base {
                todo.push((name.clone(), *res, *side));
            }
            for b in self.bound_classes(&a.base).iter() {
                if let Base::Class { name, res, side } = b {
                    todo.push((name.clone(), *res, *side));
                }
            }
        }
        let mut seen = HashSet::default();
        while let Some((c, res, side)) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let anchor = Anchor { base: Base::Class { name: c.clone(), res, side }, path: vec![m.to_string()] };
            let mut funcs = Vec::new();
            self.funcs_of_val(&Val::Anchor(anchor), &mut funcs, &mut HashSet::default());
            if gives(&funcs) {
                return true;
            }
            for (def, _) in self.class_defs(&c, res) {
                todo.extend(def.parents.iter().map(|p| (p.clone(), res, side)));
            }
        }
        false
    }

    pub(super) fn doc_funs(&self, r: &Ref, cx: &Cx) -> Vec<(Rc<FunType>, Cx)> {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let mut out = Vec::new();
        for v in vals {
            match v {
                Val::Fun(f, fcx) => out.push((f, fcx)),
                Val::Anchor(a) => {
                    if let (Base::Class { name, res, .. }, [field]) = (&a.base, a.path.as_slice()) {
                        for (ty, fcx) in self.class_field_types(name, *res, field, cx) {
                            let mut inner = Vec::new();
                            self.resolve_doc(&ty, &fcx, &mut inner);
                            out.extend(inner.into_iter().filter_map(|v| match v {
                                Val::Fun(f, c) => Some((f, c)),
                                _ => None,
                            }));
                        }
                    } else if a.path.len() == 1 {
                        // `b.copy` with `b` given a class value (`local b =
                        // make()`): that class's member.
                        out.extend(self.class_field_funs(&a, cx.side).into_iter().filter_map(|v| match v {
                            Val::Fun(f, c) => Some((f, c)),
                            _ => None,
                        }));
                    }
                }
                Val::Func { .. } => {}
            }
        }
        out
    }

    pub(super) fn type_views(&self, r: &Ref, cx: &Cx, depth: usize, out: &mut Vec<String>) {
        let mut push = |s: String| {
            if !out.contains(&s) && out.len() < 4 {
                out.push(s);
            }
        };
        if let Ref::Doc(t) = r {
            match t {
                // A database row: its fields, or nothing for a table no file creates.
                DocType::Name(n)
                    if crate::sql_schema::parse_row_class(n).is_some()
                        || crate::sql_schema::rows_element(n).is_some() =>
                {
                    if let Some(v) = self.row_view(n, cx.res) {
                        push(v);
                    }
                }
                _ => push(crate::luacats::view(t)),
            }
            return;
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        for v in vals {
            match v {
                Val::Fun(f, _) => push(crate::luacats::view(&DocType::Fun(Box::new((*f).clone())))),
                Val::Anchor(a) => match (&a.base, a.path.as_slice()) {
                    (Base::Class { name, res, .. }, []) => {
                        push(self.row_view(name, *res).unwrap_or_else(|| name.clone()))
                    }
                    (Base::Class { name, res, .. }, [field]) => {
                        for (t, _) in self.class_field_types(name, *res, field, cx) {
                            push(crate::luacats::view(&t));
                        }
                    }
                    _ if depth < 3 => {
                        for (d, dcx) in self.defs(&a, false) {
                            let mut inner = Vec::new();
                            self.type_views(&d.value, &dcx, depth + 1, &mut inner);
                            for s in inner {
                                push(s);
                            }
                        }
                    }
                    _ => {}
                },
                Val::Func { .. } => {}
            }
        }
    }
}
