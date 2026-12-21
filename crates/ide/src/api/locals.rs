//! Locals, `self`, a function's doc tags, nil tests and parameters.

use super::*;

impl Builder<'_> {
    /// A local as a value: its declared type, its class, or (inside a
    /// function) its first value.
    /// A local of its own `---@type` (not a parameter a `---@param` types):
    /// the type stays whatever it is given later.
    pub(super) fn declared_local(&self, v: &SyntaxNode) -> bool {
        v.kind() == NAME_EXPR
            && v.first_token().and_then(|t| name_target(self.names, t.text_range())).is_some_and(|target| {
                matches!(target, Target::Decl(d) if self.names.decls.get(d).is_some_and(|x| x.kind == DeclKind::Local) && self.typed.contains_key(&(d as u32)))
            })
    }

    pub(super) fn local_ref(&self, d: u32) -> Ref {
        if let Some(c) = self.bound.get(&d) {
            return Ref::Doc(DocType::Name(c.clone()));
        }
        if let Some(t) = self.typed.get(&d) {
            return Ref::Doc(t.clone());
        }
        if !self.top.contains(&d)
            && let Some(r) = self.inner.get(&d)
        {
            return r.clone();
        }
        Ref::Local(d)
    }

    /// The owner `self.x = v` in `function obj:m()` writes on: `obj` (LuaLS
    /// gives the class of `obj` the field).
    pub(super) fn self_owner(&self, d: u32) -> Option<Owner> {
        let decl = self.names.decls.get(d as usize).filter(|x| x.kind == DeclKind::SelfParam)?;
        match decl.self_of? {
            Target::Decl(o) => Some(Owner::Local(o as u32)),
            Target::Global => {
                let r = self.names.refs.iter().rev().find(|r| r.range.end() <= decl.range.start())?;
                Some(Owner::Global(self.text[r.range].to_string()))
            }
        }
    }

    /// The object of `function obj:m()` that local `d`, its `self`, stands for.
    pub(super) fn self_object(&self, d: u32) -> Option<Ref> {
        let decl = self.names.decls.get(d as usize).filter(|x| x.kind == DeclKind::SelfParam)?;
        match decl.self_of? {
            Target::Decl(o) => Some(self.local_ref(o as u32)),
            // The object's name: the last reference before the `:`.
            Target::Global => {
                let r = self.names.refs.iter().rev().find(|r| r.range.end() <= decl.range.start())?;
                Some(Ref::Global(self.text[r.range].to_string()))
            }
        }
    }

    /// The function a `function () end` expression is.
    pub(super) fn func_of(&self, v: &SyntaxNode) -> Option<u32> {
        if v.kind() != FUNCTION_EXPR {
            return None;
        }
        let body = v.children().find(|c| c.kind() == FUNC_BODY)?;
        self.funcs.get(&body.text_range().start()).copied()
    }

    /// `---@param` / `---@return` on a function.
    pub(super) fn func_tags(&mut self, f: u32, tags: &[Tag]) {
        if tags.is_empty() {
            return;
        }
        let Some(&body_start) = self.funcs.iter().find(|(_, i)| **i == f).map(|(s, _)| s) else { return };
        let params: Vec<(String, Option<u32>)> = self.param_decls(body_start);
        let mut types = vec![None; params.len()];
        let mut returns = Vec::new();
        // `---@generic T`: the signature other files read names it `<T>`, which
        // no class can be, so a caller binds it from its arguments.
        let gens: Vec<String> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.iter().map(|(g, _)| g.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        let open = |t: &DocType| {
            let mut t = t.clone();
            crate::luacats::open_generic_names(&mut t, &gens);
            t
        };
        for tag in tags {
            match tag {
                Tag::Param { name, ty: Some(ty), optional, .. } => {
                    let Some(i) = params.iter().position(|(p, _)| p == name) else { continue };
                    if strong_type(ty)
                        && let Some(d) = params[i].1
                    {
                        self.typed.insert(d, ty.clone());
                        // The editor's full summary keeps every local: the
                        // parameter's type is its value there.
                        if self.top.contains(&d) {
                            let offset = u32::from(self.names.decls[d as usize].range.start());
                            self.api.defs.push(Def {
                                owner: Owner::Local(d),
                                path: Vec::new(),
                                value: Ref::Doc(ty.clone()),
                                offset,
                                doc: String::new(),
                                cast: false,
                            });
                        }
                    }
                    types[i] = Some(if *optional { DocType::Optional(Box::new(open(ty))) } else { open(ty) });
                }
                Tag::Return { rets, .. } => returns.extend(rets.iter().map(|r| open(&r.ty))),
                Tag::Overload(o @ DocType::Fun(_)) => {
                    if let DocType::Fun(o) = open(o) {
                        self.api.funcs[f as usize].overloads.push(*o);
                    }
                }
                _ => {}
            }
        }
        let body = crate::util::token_at(&self.root, body_start)
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY && a.text_range().start() == body_start))
            .map(|b| b.text_range());
        let nil_ok: Vec<bool> = match body {
            Some(body) if types.iter().any(Option::is_some) => {
                params.iter().map(|(_, d)| d.is_some_and(|d| self.nil_tested(d, body))).collect()
            }
            _ => Vec::new(),
        };
        let fd = &mut self.api.funcs[f as usize];
        if types.iter().any(Option::is_some) {
            fd.param_types = types;
            fd.nil_ok = nil_ok;
        }
        if let Some(first) = returns.first()
            && strong_type(first)
            && fd.ret.is_none()
        {
            fd.ret = Some(Ref::Doc(first.clone()));
        }
        fd.returns = returns;
    }

    /// A local the code tests for nil: `not x`, `x == nil` / `x ~= nil`, `x or
    /// d`, `x and ...`, `if x then`, `type(x)`.
    pub(super) fn nil_tested(&self, d: u32, body: TextRange) -> bool {
        let refs = &self.names.refs;
        let from = refs.partition_point(|r| r.range.start() < body.start());
        refs[from..]
            .iter()
            .take_while(|r| r.range.start() < body.end())
            .filter(|r| r.target == Target::Decl(d as usize))
            .any(|r| {
                let Some(n) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else {
                    return false;
                };
                if n.kind() != NAME_EXPR {
                    return false;
                }
                let Some(p) = n.parent() else { return false };
                let op = || {
                    p.children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .find(|t| !t.kind().is_trivia())
                        .map(|t| t.kind())
                };
                match p.kind() {
                    UNARY_EXPR => op() == Some(NOT_KW),
                    BINARY_EXPR => match op() {
                        Some(OR_KW | AND_KW) => p.first_child().as_ref() == Some(&n),
                        Some(EQ2 | NEQ) => p.children().any(|c| {
                            c != n && c.kind() == LITERAL_EXPR && c.first_token().is_some_and(|t| t.kind() == NIL_KW)
                        }),
                        _ => false,
                    },
                    IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => true,
                    ARG_LIST => p.parent().and_then(|c| c.first_child()).is_some_and(|c| c.text() == "type"),
                    _ => false,
                }
            })
    }

    /// The parameters of the function whose body starts there, with their
    /// declaration index.
    pub(super) fn param_decls(&self, body_start: TextSize) -> Vec<(String, Option<u32>)> {
        let Some(tok) = crate::util::token_at(&self.root, body_start) else { return Vec::new() };
        let Some(body) = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY && a.text_range().start() == body_start)
        else {
            return Vec::new();
        };
        body.children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .map(|t| (t.text().to_string(), self.decls.get(&t.text_range().start()).copied()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The declaration of parameter `i` of a function expression.
    pub(super) fn param_decl(&self, f: &SyntaxNode, i: usize) -> Option<u32> {
        if f.kind() != FUNCTION_EXPR {
            return None;
        }
        let t = f
            .children()
            .find(|c| c.kind() == FUNC_BODY)?
            .children()
            .find(|c| c.kind() == PARAM_LIST)?
            .children()
            .filter(|p| p.kind() == PARAM)
            .nth(i)?
            .first_token()?;
        self.decls.get(&t.text_range().start()).copied()
    }

    pub(super) fn enclosing_body(n: &SyntaxNode) -> Option<SyntaxNode> {
        let mut up = n.parent();
        for _ in 0..MAX_UP {
            let p = up?;
            if p.kind() == FUNC_BODY {
                return Some(p);
            }
            up = p.parent();
        }
        None
    }

    pub(super) fn param_index(body: &SyntaxNode, name: &str) -> Option<usize> {
        body.children()
            .find(|c| c.kind() == PARAM_LIST)?
            .children()
            .filter(|p| p.kind() == PARAM)
            .position(|p| p.first_token().is_some_and(|t| t.text() == name))
    }
}
