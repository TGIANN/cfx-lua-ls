//! A class's method and field by name, memoized.

use super::*;

impl Workspace {
    /// The signatures of method `m` of class `class` that other files write
    /// (`function C:m()` or `function C.m()` on the table `---@class C`
    /// names), shaped for a `:` call (`method_call`) or a `.` call from the
    /// file at `path`: for a value of the class the file holds in a way
    /// `ext_calls` cannot key (a local inside a function, a parameter).
    pub(super) fn class_method(
        &self,
        path: &Path,
        side: Option<FileSide>,
        class: &str,
        m: &str,
        method_call: bool,
        strict: bool,
    ) -> Option<Vec<FunType>> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, None);
        q.budget.set(BUDGET);
        let r = Ref::Field(Box::new(Ref::Doc(DocType::Name(class.to_string()))), m.to_string());
        let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
        q.funcs_of_ref(&r, &cx, &mut found, &mut HashSet::default());
        let mut defs: Vec<&(&FuncDef, Cx)> = Vec::new();
        for d in &found {
            if !defs.iter().any(|e| e.1.file == d.1.file && e.0.offset == d.0.offset) {
                defs.push(d);
            }
        }
        let mut funs = self.signatures(&q, &k, &cx, &r, &defs, strict)?;
        shift_self(&mut funs, defs.first()?.0.method, method_call);
        Some(funs)
    }

    /// The type other files write to field `f` of the tables `---@class class`
    /// names (`M.SELECT = SELECT_POST`), read from the file at `path`, as
    /// `ext_global_fields` reads a global's field: None when a write gives a
    /// value without a type of its own (a parameter, a call) or the file
    /// writes the field itself.
    pub(super) fn class_field(&self, path: &Path, side: Option<FileSide>, class: &str, f: &str) -> Option<DocType> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, None);
        q.budget.set(BUDGET);
        let r = Ref::Field(Box::new(Ref::Doc(DocType::Name(class.to_string()))), f.to_string());
        let mut vals = Vec::new();
        q.resolve(&r, &cx, &mut vals);
        let mut types: Vec<DocType> = Vec::new();
        for v in &vals {
            let Val::Anchor(a) = v else { return None };
            for (d, dcx) in q.defs(a, false) {
                if dcx.file == k {
                    return None;
                }
                let t = declared_type(d)
                    .or_else(|| cast_type(d))
                    .or_else(|| written_type_in(&q, d, &dcx.file, dcx.side))?;
                if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&dcx.file).and_then(|e| e.resource))
                    && home != theirs
                    && self.names_unclear(home, theirs, std::slice::from_ref(&t))
                {
                    return None;
                }
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
        if types.iter().any(|t| matches!(t, DocType::Name(n) if n == "number")) {
            types.retain(|t| !matches!(t, DocType::Name(n) if n == "integer"));
        }
        match types.len() {
            0 => None,
            1 => types.pop(),
            _ => Some(DocType::Union(types)),
        }
    }

    /// `class_field`, each (class, field) asked once per file.
    pub(crate) fn class_field_cached(
        &self,
        memo: &std::cell::RefCell<FieldMemo>,
        path: &Path,
        side: Option<FileSide>,
        class: &str,
        f: &str,
    ) -> Option<DocType> {
        let k = (class.to_string(), f.to_string());
        if let Some(v) = memo.borrow().get(&k) {
            return v.clone();
        }
        let v = self.class_field(path, side, class, f);
        memo.borrow_mut().insert(k, v.clone());
        v
    }

    /// `class_method`, each (class, method) asked once per file.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn class_method_cached(
        &self,
        memo: &std::cell::RefCell<MethodMemo>,
        path: &Path,
        side: Option<FileSide>,
        class: &str,
        m: &str,
        method_call: bool,
        strict: bool,
    ) -> Option<Vec<FunType>> {
        let k = (class.to_string(), m.to_string(), method_call);
        if let Some(v) = memo.borrow().get(&k) {
            return v.clone();
        }
        let v = self.class_method(path, side, class, m, method_call, strict);
        memo.borrow_mut().insert(k, v.clone());
        v
    }
}
