//! Calls: `unnecessary-assert`, library functions, async functions called
//! where nothing can yield, and the class a call works on.

use super::*;

impl<'a> FileTypes<'a> {
    /// unnecessary-assert (LuaLS's `script/core/diagnostics/unnecessary-assert.lua`):
    /// the callee of each `assert(x, ...)` whose first argument is always truthy.
    /// Narrower than LuaLS's: only a value the code itself fixes (a literal, a
    /// table or function expression, a library or native function such as
    /// `assert(string.lower)`). A local, field, index or call whose type says
    /// truthy is left alone: it is what LuaLS leaves the check unregistered over
    /// (`assert(arg[1])`), and on the test servers those asserts guard lookups
    /// (`CLASSES[invType]`), `---@param` values checked at run time and locals
    /// assigned in a loop. A library function comes with its name, for the
    /// caller's game, version and side checks.
    pub(crate) fn unnecessary_asserts(&self) -> Vec<(TextRange, Option<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let mut item = None;
        for call in inf.root.descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) = call.first_child() else { continue };
            if inf.builtin(&callee) != "assert" {
                continue;
            }
            let Some(arg) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else {
                continue;
            };
            if !inf.next_item(&mut out, &mut item, call.text_range()) {
                break;
            }
            match arg.kind() {
                LITERAL_EXPR if literal_type(&arg).is_some_and(|t| always_truthy(&t)) => {
                    out.push((callee.text_range(), None))
                }
                TABLE_EXPR | FUNCTION_EXPR => out.push((callee.text_range(), None)),
                NAME_EXPR | INDEX_EXPR => {
                    if let Some(path) = self.library_function(&arg) {
                        out.push((callee.text_range(), Some(path)));
                    }
                }
                _ => {}
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// A function of Lua's own library (`math.floor`, `string.format`,
    /// `table.insert`, `ipairs`, `tonumber`), not a native or a framework's.
    pub(super) fn lua_library_function(&self, e: &SyntaxNode) -> bool {
        self.library_function(e).is_some_and(|p| {
            crate::library::library().get(&p).iter().any(|i| i.function && i.origin == crate::library::Origin::Lua)
        })
    }

    /// `string.lower`, `GetHashKey`: a global (not shadowed by a local) or a field
    /// path on one that the library defines as a function.
    pub(super) fn library_function(&self, e: &SyntaxNode) -> Option<String> {
        let inf = &self.inf;
        let mut root = e.clone();
        while root.kind() == INDEX_EXPR {
            // Only `a.b` paths: `a[k]` is a lookup.
            if !root.children_with_tokens().any(|c| c.kind() == DOT) {
                return None;
            }
            root = root.first_child()?;
        }
        if root.kind() != NAME_EXPR
            || !root.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        {
            return None;
        }
        let path: String = inf.text[e.text_range()].split_whitespace().collect();
        crate::library::library().get(&path).iter().any(|i| i.function).then_some(path)
    }

    /// await-in-sync and not-yieldable, over `---@async` functions of the file
    /// and the library's (`coroutine.yield`): (range, code, message).
    pub(crate) fn async_calls(&self) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if !inf.text.contains("async") && !inf.text.contains("coroutine.yield") {
            return out;
        }
        for call in inf.root.descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) = call.first_child() else { continue };
            let args: Vec<SyntaxNode> =
                call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
            let body = self.callee_body(&callee);
            // The main chunk counts as async.
            let sync = call
                .ancestors()
                .find(|a| a.kind() == FUNC_BODY)
                .and_then(|b| b.parent())
                .is_some_and(|h| !self.function_async(&h));
            let linked = |i: usize| body.as_ref().is_some_and(|b| self.param_called(b, i));
            if sync
                && (self.value_async(&callee) || args.iter().enumerate().any(|(i, a)| self.value_async(a) && linked(i)))
            {
                out.push((
                    callee.text_range(),
                    "await-in-sync",
                    "Async function can only be called in async function.".to_string(),
                ));
            }
            for (i, a) in args.iter().enumerate() {
                if self.value_async(a) && !linked(i) && !self.yieldable(&callee, body.as_ref(), i) {
                    out.push((
                        a.text_range(),
                        "not-yieldable",
                        format!(
                            "The {}th parameter of this function was not marked as yieldable, but an async function was passed in. (Use `---@param name async fun()` to mark as yieldable)",
                            i + 1
                        ),
                    ));
                }
            }
        }
        out
    }

    /// The function body a callee names: a local function, a `local f =
    /// function`, `function f()` / `function M.f()` of the file.
    pub(super) fn callee_body(&self, callee: &SyntaxNode) -> Option<SyntaxNode> {
        let inf = &self.inf;
        inf.function_body(callee).or_else(|| {
            if callee.kind() != INDEX_EXPR {
                return None;
            }
            let key: String = inf.text[callee.text_range()].split_whitespace().collect();
            inf.file_functions().get(&key).cloned()
        })
    }

    /// `---@async` on a function: above its statement, or on its header's line
    /// (`function () ---@async`).
    pub(super) fn function_async(&self, holder: &SyntaxNode) -> bool {
        let inf = &self.inf;
        let stat = match holder.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(holder.clone()),
            FUNCTION_EXPR => holder.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == *holder)
            }),
            _ => None,
        };
        if stat.is_some_and(|s| stat_tags(inf.text, &s).iter().any(|t| matches!(t, Tag::Async))) {
            return true;
        }
        let Some(body) = holder.children().find(|c| c.kind() == FUNC_BODY) else { return false };
        let Some(close) = body.children().find(|c| c.kind() == PARAM_LIST).map(|p| p.text_range().end()) else {
            return false;
        };
        let rest = &inf.text[usize::from(close)..];
        rest[..rest.find('\n').unwrap_or(rest.len())].contains("---@async")
    }

    /// A value that is an async function: a function expression, a name of
    /// one, a local or parameter typed `async fun()`, a library function.
    pub(super) fn value_async(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match e.kind() {
            FUNCTION_EXPR => self.function_async(e),
            PAREN_EXPR => e.first_child().is_some_and(|c| self.value_async(&c)),
            NAME_EXPR | INDEX_EXPR => {
                if let Some(h) = self.callee_body(e).and_then(|b| b.parent()) {
                    return self.function_async(&h);
                }
                if e.kind() == NAME_EXPR
                    && let Some(Target::Decl(d)) =
                        e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                {
                    return matches!(non_nil(inf.decl_type(d)), T::Fun(f) if f.is_async);
                }
                let path: String = inf.text[e.text_range()].split_whitespace().collect();
                let lib = crate::library::library();
                lib.get(&path).iter().any(|item| lib.doc(item).contains("@async"))
            }
            _ => false,
        }
    }

    /// Whether the `i`th parameter of a function is called in it (or handed
    /// to `pcall` / `xpcall`).
    pub(super) fn param_called(&self, body: &SyntaxNode, i: usize) -> bool {
        let inf = &self.inf;
        let Some(param) = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .and_then(|l| l.children().filter(|p| p.kind() == PARAM).nth(i))
        else {
            return false;
        };
        let Some(tok) = param.first_token().filter(|t| t.kind() == NAME) else { return false };
        let Some(d) = inf.decl_at(tok.text_range()) else { return false };
        inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)).any(|r| {
            let Some(e) = crate::util::token_at(&inf.root, r.range.start())
                .and_then(|t| t.parent())
                .filter(|e| e.kind() == NAME_EXPR)
            else {
                return false;
            };
            if e.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                return false;
            }
            let Some(p) = e.parent() else { return false };
            match p.kind() {
                CALL_EXPR => p.first_child().as_ref() == Some(&e),
                ARG_LIST => {
                    p.first_child().as_ref() == Some(&e)
                        && p.parent()
                            .and_then(|c| c.first_child())
                            .is_some_and(|f| matches!(inf.builtin(&f).as_ref(), "pcall" | "xpcall"))
                }
                _ => false,
            }
        })
    }

    /// Whether the `i`th parameter of the called function takes an async
    /// function: typed `any` or `async fun()`, untyped, or `...`; a callee
    /// with no known definition takes anything.
    pub(super) fn yieldable(&self, callee: &SyntaxNode, body: Option<&SyntaxNode>, i: usize) -> bool {
        let inf = &self.inf;
        if let Some(body) = body {
            let params: Vec<SyntaxNode> = body
                .children()
                .find(|c| c.kind() == PARAM_LIST)
                .map(|l| l.children().filter(|p| p.kind() == PARAM).collect())
                .unwrap_or_default();
            let Some(param) =
                params.get(i).or_else(|| params.last().filter(|p| p.first_token().is_some_and(|t| t.kind() == DOT3)))
            else {
                return true;
            };
            let Some(tok) = param.first_token() else { return true };
            if tok.kind() == DOT3 {
                return true;
            }
            return match inf.param_type(&tok) {
                T::Fun(f) => f.is_async,
                t => is(&t, "any") || is(&t, "unknown"),
            };
        }
        let path: String = inf.text[callee.text_range()].split_whitespace().collect();
        let lib = crate::library::library();
        let Some(item) = lib.get(&path).first() else { return true };
        match lib.params(item).get(i) {
            None => true,
            Some((name, ty)) => name == "..." || ty.as_deref().is_none_or(|t| t == "any" || t.starts_with("async")),
        }
    }

    /// The class of the chain from `class` that declares `field`, with the
    /// field's visibility: a `---@field`, or a field its own table is given
    /// (`own_table`), which hides a parent's `---@field` as LuaLS's
    /// definitions do.
    pub(super) fn field_owner(
        &self,
        class: &str,
        field: &str,
        own_table: &dyn Fn(&str, &str) -> bool,
    ) -> Option<(String, Option<crate::luacats::Visibility>)> {
        let mut stack = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let def = self.inf.declared_class(&c)?;
            if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                return Some((c, f.visibility));
            }
            if own_table(&c, field) {
                return Some((c, None));
            }
            stack.extend(def.parents.iter().cloned());
        }
        None
    }

    /// The class whose variable stores the function around `n`
    /// (`function C:m()`, `function C.m()`, `C.m = function()`).
    pub(super) fn env_class(&self, n: &SyntaxNode, globals: &HashMap<String, String>) -> Option<String> {
        let body = n.ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        match holder.kind() {
            FUNCTION_STAT => {
                let fname = holder.children().find(|c| c.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> =
                    fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if parts.len() > 2 {
                    // `function lib.array:from()` with `---@class Array` on `lib.array = ...`.
                    let prefix: Vec<&str> = parts[..parts.len() - 1].iter().map(|t| t.text()).collect();
                    return self.inf.path_class(&prefix.join("."));
                }
                (parts.len() == 2).then(|| self.code_class(&parts[0], globals)).flatten()
            }
            FUNCTION_EXPR => {
                let list = holder.parent().filter(|p| p.kind() == EXPR_LIST)?;
                let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
                let i = list.children().position(|c| c == holder)?;
                let target = stat.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i)?;
                let object = target.first_child().filter(|o| target.kind() == INDEX_EXPR && o.kind() == NAME_EXPR)?;
                self.code_class(&object.first_token()?, globals)
            }
            _ => None,
        }
    }

    /// The class whose own code a name stands for, for `private` and
    /// `protected`: the class its variable holds (`token_class`), or a global
    /// another file of the resource makes one. `self` in a method takes its
    /// object's.
    pub(super) fn code_class(&self, tok: &SyntaxToken, globals: &HashMap<String, String>) -> Option<String> {
        if let Some(c) = self.token_class(tok, globals) {
            return Some(c);
        }
        let inf = &self.inf;
        match inf.ref_at(tok.text_range())?.target {
            Target::Decl(d) if inf.names.decls[d].kind == DeclKind::SelfParam => {
                let colon = crate::util::token_at(&inf.root, inf.names.decls[d].range.start())?;
                let fname = colon.parent().filter(|p| p.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> =
                    fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let [object, _] = parts.as_slice() else { return None };
                self.code_class(object, globals)
            }
            Target::Decl(_) => None,
            Target::Global => self.ext_class_tables.get(tok.text()).cloned(),
        }
    }

    /// A class of this file with its parents (all of this file) and their
    /// `---@field` names; None when the chain leaves the file, extends a basic
    /// type or has `[K]` index fields.
    pub(super) fn class_chain(&self, class: &str) -> Option<ClassChain> {
        let inf = &self.inf;
        let mut names = Vec::new();
        let mut fields = crate::fx::HashSet::default();
        let mut stack = vec![class.to_string()];
        while let Some(c) = stack.pop() {
            if names.contains(&c) {
                continue;
            }
            if names.len() > 16 || BASIC.contains(&c.as_str()) {
                return None;
            }
            let def = inf.declared_class(&c)?;
            if !def.indexes.is_empty() {
                return None;
            }
            fields.extend(def.fields.iter().map(|f| f.name.clone()));
            stack.extend(def.parents.iter().cloned());
            names.push(c);
        }
        Some((names, fields))
    }

    pub(super) fn text_of(&self, r: TextRange) -> &'a str {
        &self.inf.text[r]
    }
}
