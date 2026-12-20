//! `.tlua` (`docs/TLUA.md`): inline types lowered to the LuaCATS tags the engine
//! reads from doc comments, so a type reaches the same rules either way. A `.lua`
//! tree has no type nodes: every function here gives nothing for it.

use crate::luacats::{DocType, FunParam, FunRet, FunType, Key, Quote, TableField, Tag, Visibility, open_generic_names};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, SyntaxToken};

/// The node's own tokens, trivia left out.
fn tokens(n: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> + use<> {
    n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| !t.kind().is_trivia())
}

/// Whether the tree writes any type inline: a `.tlua` file that uses them.
pub(crate) fn has_types(root: &SyntaxNode) -> bool {
    root.descendants().any(|n| matches!(n.kind(), TYPE_ANNOT | INTERFACE_STAT | TYPE_ALIAS_STAT | CAST_EXPR | SATISFIES_EXPR))
}

/// The type a type node writes.
pub(crate) fn doc_type(n: &SyntaxNode) -> Option<DocType> {
    let first = |n: &SyntaxNode| n.children().find_map(|c| doc_type(&c));
    Some(match n.kind() {
        TYPE_NAME => {
            let name: String = tokens(n).map(|t| t.text().to_string()).collect();
            match n.children().find(|c| c.kind() == TYPE_ARGS) {
                Some(args) => DocType::Generic(name, args.children().filter_map(|a| doc_type(&a)).collect()),
                None => DocType::Name(name),
            }
        }
        TYPE_LITERAL => literal(n)?,
        TYPE_UNION => DocType::Union(n.children().filter_map(|c| doc_type(&c)).collect()),
        TYPE_OPTIONAL => DocType::Optional(Box::new(first(n)?)),
        TYPE_ARRAY => DocType::Array(Box::new(first(n)?)),
        TYPE_PAREN => first(n)?,
        TYPE_TUPLE => DocType::Tuple(n.children().filter_map(|c| doc_type(&c)).collect()),
        TYPE_TABLE => DocType::Table(
            n.children()
                .filter_map(|f| field(&f))
                .map(|(_, key, optional, ty)| TableField { key, ty, optional })
                .collect(),
        ),
        TYPE_FUN => fun(n),
        TYPE_INTERSECTION => DocType::Generic(crate::luacats::OP_AND.to_string(), n.children().filter_map(|c| doc_type(&c)).collect()),
        TYPE_KEYOF => DocType::Generic(crate::luacats::OP_KEYOF.to_string(), vec![first(n)?]),
        TYPE_TYPEOF => DocType::Generic(crate::luacats::OP_TYPEOF.to_string(), vec![DocType::Name(tokens(n).skip(1).map(|t| t.text().to_string()).collect())]),
        // `v is T`: `v`'s index among the function's parameters.
        TYPE_PREDICATE => {
            let toks: Vec<SyntaxToken> = tokens(n).collect();
            let asserts = toks.len() > 2 && toks[1].kind() == NAME && toks[2].text() == "is";
            let v = toks.get(usize::from(asserts)).filter(|t| t.kind() == NAME)?;
            let op = if asserts { crate::luacats::OP_ASSERTS } else { crate::luacats::OP_IS };
            let params = n.ancestors().find(|a| a.kind() == FUNC_BODY)?.children().find(|c| c.kind() == PARAM_LIST)?;
            let names: Vec<String> = params.children().filter(|p| p.kind() == PARAM).filter_map(|p| p.first_token().map(|t| t.text().to_string())).collect();
            match names.iter().position(|p| *p == v.text()) {
                Some(i) => DocType::Generic(op.to_string(), vec![DocType::Int(i as i64), first(n)?]),
                None => DocType::Name(if asserts { "nil" } else { "boolean" }.to_string()),
            }
        }
        TYPE_INDEX => {
            let mut parts = n.children().filter_map(|c| doc_type(&c));
            DocType::Generic(crate::luacats::OP_INDEX.to_string(), vec![parts.next()?, parts.next()?])
        }
        _ => return None,
    })
}

fn literal(n: &SyntaxNode) -> Option<DocType> {
    let toks: Vec<SyntaxToken> = tokens(n).collect();
    let t = toks.last()?;
    let int = |s: &str| match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => i64::from_str_radix(hex, 16).ok(),
        None => s.parse::<i64>().ok(),
    };
    Some(match t.kind() {
        STRING => {
            let s = t.text();
            DocType::Str(crate::util::unquote(s)?.to_string(), Quote(s.starts_with('"')))
        }
        NUMBER => match int(t.text()) {
            Some(v) if toks.len() > 1 => DocType::Int(-v),
            Some(v) => DocType::Int(v),
            None => DocType::Name("number".into()),
        },
        HASH_STRING => DocType::Code(t.text().trim_matches('`').to_string()),
        TRUE_KW => DocType::Bool(true),
        FALSE_KW => DocType::Bool(false),
        DOT3 => DocType::Dots,
        _ => return None,
    })
}

/// A `TYPE_FIELD`: its visibility (interfaces), key, `?` and type (a
/// `readonly` field's under `@readonly`).
fn field(n: &SyntaxNode) -> Option<(Option<Visibility>, Key, bool, DocType)> {
    if n.kind() != TYPE_FIELD {
        return None;
    }
    let types: Vec<SyntaxNode> = n.children().filter(|c| doc_type(c).is_some()).collect();
    let toks: Vec<SyntaxToken> = tokens(n).collect();
    let optional = toks.iter().any(|t| t.kind() == QUESTION);
    let bracket = toks.iter().any(|t| t.kind() == L_BRACK);
    // The tokens before the key's `?` / `:` (or `[`): `[visibility] [readonly] key`.
    let head: Vec<&SyntaxToken> = toks.iter().take_while(|t| !matches!(t.kind(), QUESTION | COLON | L_BRACK)).collect();
    let modifiers = &head[..head.len().saturating_sub(usize::from(!bracket))];
    let visibility = modifiers.iter().find_map(|t| match t.text() {
        "private" => Some(Visibility::Private),
        "protected" => Some(Visibility::Protected),
        "package" => Some(Visibility::Package),
        _ => None,
    });
    let readonly = modifiers.iter().any(|t| t.text() == "readonly");
    let wrap = |ty: DocType| if readonly { DocType::Generic(crate::luacats::OP_READONLY.to_string(), vec![ty]) } else { ty };
    let (key, ty) = if bracket {
        (Key::Index(doc_type(types.first()?)?), wrap(doc_type(types.get(1)?)?))
    } else {
        let k = head.last()?;
        let key = match k.kind() {
            STRING => Key::Index(DocType::Str(crate::util::unquote(k.text())?.to_string(), Quote(k.text().starts_with('"')))),
            NUMBER => Key::Index(DocType::Int(k.text().parse().ok()?)),
            _ => Key::Name(k.text().to_string()),
        };
        (key, wrap(doc_type(types.first()?)?))
    };
    Some((visibility, key, optional, ty))
}

/// The names (and bounds) of a `GENERIC_PARAMS`.
fn generics(n: &SyntaxNode) -> Vec<(String, Option<DocType>)> {
    n.children()
        .filter(|g| g.kind() == GENERIC_PARAM)
        .filter_map(|g| {
            let name = tokens(&g).find(|t| t.kind() == NAME)?.text().to_string();
            Some((name, g.children().find_map(|c| doc_type(&c))))
        })
        .collect()
}

fn fun(n: &SyntaxNode) -> DocType {
    let is_async = tokens(n).next().is_some_and(|t| t.text() == "async");
    let params = n
        .children()
        .filter(|c| c.kind() == TYPE_FUN_PARAM)
        .filter_map(|p| {
            let name = tokens(&p).next()?.text().to_string();
            let optional = tokens(&p).any(|t| t.kind() == QUESTION);
            Some(FunParam { name, ty: p.children().find_map(|c| doc_type(&c)), optional })
        })
        .collect();
    let rets = n.children().find(|c| c.kind() == TYPE_RETURNS).map(|r| returns(&r)).unwrap_or_default();
    let mut f = FunType { params, rets, is_async };
    let gens: Vec<String> = n.children().find(|c| c.kind() == GENERIC_PARAMS).map(|g| generics(&g).into_iter().map(|(n, _)| n).collect()).unwrap_or_default();
    if !gens.is_empty() {
        for p in &mut f.params {
            if let Some(t) = &mut p.ty {
                open_generic_names(t, &gens);
            }
        }
        for r in &mut f.rets {
            open_generic_names(&mut r.ty, &gens);
        }
    }
    DocType::Fun(Box::new(f))
}

/// The types listed in a return annotation.
fn returns(n: &SyntaxNode) -> Vec<FunRet> {
    n.children()
        .filter_map(|c| doc_type(&c))
        .map(|ty| FunRet { optional: matches!(ty, DocType::Optional(_)), ty, name: None })
        .collect()
}

/// The type of a `LOCAL_NAME` or `PARAM` (`: T`), and whether it was `?:`.
pub(crate) fn annotation(n: &SyntaxNode) -> Option<(DocType, bool)> {
    let a = n.children().find(|c| c.kind() == TYPE_ANNOT)?;
    Some((a.children().find_map(|c| doc_type(&c))?, tokens(&a).any(|t| t.kind() == QUESTION)))
}

/// The tags a function's inline types stand for: `@generic`, `@param`,
/// `@return`.
pub(crate) fn function_tags(body: &SyntaxNode) -> Vec<Tag> {
    let mut out = Vec::new();
    if let Some(g) = body.children().find(|c| c.kind() == GENERIC_PARAMS) {
        out.push(Tag::Generic { names: generics(&g) });
    }
    for p in body.children().filter(|c| c.kind() == PARAM_LIST).flat_map(|l| l.children()).filter(|p| p.kind() == PARAM) {
        if let Some((ty, optional)) = annotation(&p) {
            out.push(Tag::Param { name: crate::util::param_name(&p), optional, ty: Some(ty), desc: String::new() });
        }
    }
    // The return annotation is the `TYPE_ANNOT` after the parameter list.
    if let Some(r) = body.children().find(|c| c.kind() == TYPE_ANNOT) {
        out.push(Tag::Return { rets: returns(&r), desc: String::new() });
    }
    out
}

/// The function a statement's doc comment would bind: its own (`function f`,
/// `local function f`) or its first value's (`local f = function`).
fn bound_function(stat: &SyntaxNode) -> Option<SyntaxNode> {
    match stat.kind() {
        FUNCTION_STAT | LOCAL_FUNCTION_STAT => stat.children().find(|c| c.kind() == FUNC_BODY),
        LOCAL_STAT | ASSIGN_STAT => {
            let value = stat.children().find(|c| c.kind() == EXPR_LIST)?.first_child()?;
            (value.kind() == FUNCTION_EXPR).then(|| value.children().find(|c| c.kind() == FUNC_BODY)).flatten()
        }
        _ => None,
    }
}

/// The tags a statement's inline types stand for, as if written above it.
pub(crate) fn stat_tags(stat: &SyntaxNode) -> Vec<Tag> {
    let mut out = Vec::new();
    if stat.kind() == LOCAL_STAT {
        // `---@type` lists the locals in order: the typed ones up to the first
        // one without a type.
        let tys: Vec<DocType> = stat.children().filter(|c| c.kind() == LOCAL_NAME).map_while(|l| annotation(&l).map(|(t, _)| t)).collect();
        if !tys.is_empty() {
            out.push(Tag::Type { tys });
        }
    }
    if let Some(body) = bound_function(stat) {
        out.extend(function_tags(&body));
    }
    out
}

/// A statement's comment tags with its inline ones: an inline type wins over
/// the comment's for the same local, parameter or return list, and the
/// comment's description stays.
pub(crate) fn merge(tags: Vec<Tag>, stat: &SyntaxNode) -> Vec<Tag> {
    merge_in(tags, stat_tags(stat))
}

/// The tags read for a function with its own inline types: a function
/// expression anywhere (a callback in a call) is typed by them even when no
/// statement's doc block binds it.
pub(crate) fn with_body(tags: Vec<Tag>, body: &SyntaxNode) -> Vec<Tag> {
    merge_in(tags, function_tags(body))
}

fn merge_in(mut tags: Vec<Tag>, inline: Vec<Tag>) -> Vec<Tag> {
    for t in inline {
        let same = tags.iter_mut().find(|c| match (&**c, &t) {
            (Tag::Param { name: a, .. }, Tag::Param { name: b, .. }) => a == b,
            (Tag::Type { .. }, Tag::Type { .. }) | (Tag::Return { .. }, Tag::Return { .. }) | (Tag::Generic { .. }, Tag::Generic { .. }) => true,
            _ => false,
        });
        match (same, t) {
            (Some(Tag::Param { optional, ty, .. }), Tag::Param { optional: o, ty: t, .. }) => (*optional, *ty) = (o, t),
            (Some(Tag::Return { rets, .. }), Tag::Return { rets: r, .. }) => *rets = r,
            (Some(c), t) => *c = t,
            (None, t) => tags.push(t),
        }
    }
    tags
}

/// The `interface`s of a file as the classes `---@class (exact)` blocks
/// declare.
pub(crate) fn interfaces(root: &SyntaxNode) -> Vec<crate::api::ClassDef> {
    root.descendants()
        .filter(|n| n.kind() == INTERFACE_STAT)
        .filter_map(|n| {
            let name_tok = tokens(&n).find(|t| t.kind() == NAME)?;
            let generics = n.children().find(|c| c.kind() == GENERIC_PARAMS).map(|g| generics(&g).into_iter().map(|(n, _)| n).collect()).unwrap_or_default();
            let parent_types: Vec<DocType> =
                n.children().find(|c| c.kind() == INTERFACE_EXTENDS).map(|e| e.children().filter_map(|c| doc_type(&c)).collect()).unwrap_or_default();
            let parents = parent_types
                .iter()
                .filter_map(|p| match p {
                    DocType::Name(n) | DocType::Generic(n, _) => Some(n.clone()),
                    _ => None,
                })
                .collect();
            let mut class = crate::api::ClassDef {
                name: name_tok.text().to_string(),
                parents,
                parent_types,
                fields: Vec::new(),
                operators: Vec::new(),
                indexes: Vec::new(),
                generics,
                exact: true,
                partial: false,
                interface: true,
                offset: u32::from(name_tok.text_range().start()),
            };
            for f in n.children().filter(|c| c.kind() == TYPE_TABLE).flat_map(|b| b.children()) {
                let Some((visibility, key, optional, ty)) = field(&f) else { continue };
                let ty = if optional { DocType::Optional(Box::new(ty)) } else { ty };
                match key {
                    Key::Name(name) => {
                        let offset = tokens(&f).find(|t| t.text() == name).map_or(u32::from(f.text_range().start()), |t| u32::from(t.text_range().start()));
                        class.fields.push(crate::api::DocField { name, ty, desc: member_doc(&f), visibility, offset });
                    }
                    Key::Index(k) => class.indexes.push((k, ty)),
                }
            }
            Some(class)
        })
        .collect()
}

/// The `---` comment lines above an interface member, as its description.
fn member_doc(f: &SyntaxNode) -> String {
    f.children_with_tokens()
        .filter_map(|e| e.into_token())
        .take_while(|t| t.kind().is_trivia())
        .filter_map(|t| t.text().strip_prefix("---").map(|d| d.trim().to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every type name the inline types use, with its range, and whether it is an
/// interface's parent (`extends A`).
pub(crate) fn type_name_uses(root: &SyntaxNode) -> Vec<(cfx_lua_syntax::TextRange, String, bool)> {
    root.descendants()
        .filter(|n| n.kind() == TYPE_NAME)
        .filter_map(|n| {
            let toks: Vec<SyntaxToken> = tokens(&n).collect();
            let range = toks.first()?.text_range().cover(toks.last()?.text_range());
            let name: String = toks.iter().map(|t| t.text()).collect();
            // `Partial<T>` and the other utility types: built in.
            if crate::luacats::UTILITY_TYPES.contains(&name.as_str()) && n.children().any(|c| c.kind() == TYPE_ARGS) {
                return None;
            }
            Some((range, name, n.parent().is_some_and(|p| p.kind() == INTERFACE_EXTENDS)))
        })
        .collect()
}

/// Every type name the file writes, as (range, name, declaration): the uses
/// in inline types and the names `interface` and `type` declare. A name the
/// file declares as a generic is left out: a scope by file, not by
/// declaration as in TypeScript.
pub(crate) fn type_name_sites(root: &SyntaxNode) -> Vec<(cfx_lua_syntax::TextRange, String, bool)> {
    let generics = generic_names(root);
    let mut out: Vec<_> = type_name_uses(root).into_iter().map(|(r, n, _)| (r, n, false)).collect();
    for n in root.descendants().filter(|n| matches!(n.kind(), INTERFACE_STAT | TYPE_ALIAS_STAT)) {
        if let Some(t) = tokens(&n).find(|t| t.kind() == NAME) {
            out.push((t.text_range(), t.text().to_string(), true));
        }
    }
    out.retain(|(_, n, _)| !generics.contains(n));
    out.sort_by_key(|(r, ..)| r.start());
    out
}

/// The key of each interface member named `name`, with its interface's name.
pub(crate) fn interface_members(root: &SyntaxNode, name: &str) -> Vec<(SyntaxToken, String)> {
    root.descendants()
        .filter(|n| n.kind() == INTERFACE_STAT)
        .filter_map(|i| Some((tokens(&i).find(|t| t.kind() == NAME)?.text().to_string(), i)))
        .flat_map(|(owner, i)| {
            i.children()
                .filter(|c| c.kind() == TYPE_TABLE)
                .flat_map(|b| b.children())
                .filter(|f| matches!(field(f), Some((_, Key::Name(k), ..)) if k == name))
                .filter_map(|f| tokens(&f).take_while(|t| !matches!(t.kind(), QUESTION | COLON | L_BRACK)).last())
                .map(|k| (k, owner.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The generic names the file declares (`<T>` of a function, interface, type
/// or `fun`).
pub(crate) fn generic_names(root: &SyntaxNode) -> Vec<String> {
    root.descendants().filter(|n| n.kind() == GENERIC_PARAMS).flat_map(|g| generics(&g)).map(|(n, _)| n).collect()
}

/// The `type` aliases of a file: name, generics and type.
/// The file's `declare` statements; a malformed one (`declare state x.k`
/// without a type) is left out.
/// What a `declare` statement declares, as `Declared::conflicts` names it
/// (`event shop:buy`, `state player.job`, `export res.name`), and the range
/// of its name.
pub(crate) fn declare_key(n: &SyntaxNode) -> Option<(String, crate::TextRange)> {
    let toks: Vec<SyntaxToken> = tokens(n).collect();
    let string = |i: usize| toks.get(i).filter(|t| t.kind() == STRING).and_then(|t| crate::util::unquote(t.text()));
    let span = |a: usize, b: usize| Some(crate::TextRange::new(toks.get(a)?.text_range().start(), toks.get(b)?.text_range().end()));
    match toks.get(1).map(|t| t.kind())? {
        EVENT_KW => Some((format!("event {}", string(2)?), span(2, 2)?)),
        STATE_KW => Some((format!("state {}.{}", toks.get(2)?.text(), toks.get(4)?.text()), span(2, 4)?)),
        EXPORT_KW => Some((format!("export {}.{}", string(2)?, toks.get(4)?.text()), span(2, 4)?)),
        GLOBAL_KW => Some((format!("global {}", toks.get(2)?.text()), span(2, 2)?)),
        _ => None,
    }
}

pub(crate) fn declarations(root: &SyntaxNode) -> crate::api::Declared {
    let mut out = crate::api::Declared::default();
    for n in root.descendants().filter(|n| n.kind() == DECLARE_STAT) {
        let toks: Vec<SyntaxToken> = tokens(&n).collect();
        let text = |i: usize| toks.get(i).map(|t| t.text().to_string());
        let string = |i: usize| toks.get(i).filter(|t| t.kind() == STRING).and_then(|t| crate::util::unquote(t.text()).map(str::to_string));
        let sig = || match n.children().find(|c| c.kind() == TYPE_FUN).map(|f| fun(&f)) {
            Some(DocType::Fun(f)) => Some(*f),
            _ => None,
        };
        match toks.get(1).map(|t| t.kind()) {
            Some(EVENT_KW) => {
                if let (Some(name), Some(f)) = (string(2), sig()) {
                    out.events.push((name, f, u32::from(toks[2].text_range().start())));
                }
            }
            Some(EXPORT_KW) => {
                if let (Some(res), Some(name), Some(f)) = (string(2), text(4), sig()) {
                    out.exports.push((res, name, f));
                }
            }
            Some(STATE_KW) => {
                if let (Some(bag), Some(key), Some((ty, _))) = (text(2), text(4), annotation(&n)) {
                    out.states.push((bag, key, ty));
                }
            }
            Some(GLOBAL_KW) => {
                if let (Some(name), Some((ty, _))) = (toks.get(2).filter(|t| t.kind() == NAME), annotation(&n)) {
                    out.globals.push((name.text().to_string(), ty, u32::from(name.text_range().start())));
                }
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn type_aliases(root: &SyntaxNode) -> Vec<(String, Vec<String>, DocType)> {
    root.descendants()
        .filter(|n| n.kind() == TYPE_ALIAS_STAT)
        .filter_map(|n| {
            let name = tokens(&n).find(|t| t.kind() == NAME)?.text().to_string();
            let generics = n.children().find(|c| c.kind() == GENERIC_PARAMS).map(|g| generics(&g).into_iter().map(|(n, _)| n).collect()).unwrap_or_default();
            Some((name, generics, n.children().find_map(|c| doc_type(&c))?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::luacats::view;

    fn first(text: &str, kind: cfx_lua_syntax::SyntaxKind) -> SyntaxNode {
        let p = cfx_lua_syntax::parse_tlua(text);
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        p.syntax().descendants().find(|n| n.kind() == kind).unwrap()
    }

    /// The type of `local x: <ty>` lowered, then written back LuaLS style.
    fn lowered(ty: &str) -> String {
        let l = first(&format!("local x: {ty}\n"), LOCAL_NAME);
        view(&annotation(&l).unwrap().0)
    }

    /// The same type read from a `---@type` comment.
    fn from_comment(ty: &str) -> String {
        let tags = crate::luacats::parse_block(&format!("---@type {ty}\n"), 0.into()).0;
        match &tags[0].tag {
            Tag::Type { tys } => view(&tys[0]),
            t => panic!("{t:?}"),
        }
    }

    #[test]
    fn types_lower_as_luacats_reads_them() {
        for ty in [
            "string",
            "A.B",
            "string?",
            "integer[]",
            "(A | B)[]",
            "A | B | nil",
            "table<string, Item[]>",
            "fun(a: string, b?: integer, ...: any): boolean",
            "async fun(): string",
            "fun<T>(x: T): T",
            "{ name: string, count?: integer, [string]: number }",
            "[string, integer]",
            "'a' | \"b\" | 1 | -2 | true",
            "`T`",
        ] {
            assert_eq!(lowered(ty), from_comment(ty), "{ty}");
        }
        // `.tlua` writes what LuaCATS cannot: members without separators, a
        // `fun` in a list, a quoted key.
        assert_eq!(lowered("{\n  a: string\n  b?: fun(): A\n  ['c d']: B; end: C\n}"), from_comment("{ a: string, b?: (fun(): A), ['c d']: B, end: C }"));
        assert_eq!(lowered("(fun(): A, B)"), from_comment("fun(): A, B"));
    }

    #[test]
    fn statements_lower_to_tags() {
        let names = |tags: Vec<Tag>| tags.iter().map(|t| format!("{t:?}")).map(|s| s.split([' ', '(']).next().unwrap().to_string()).collect::<Vec<_>>();
        let f = first("local function f<T>(a: T, b?: string, c): T, number end\n", LOCAL_FUNCTION_STAT);
        let tags = stat_tags(&f);
        assert_eq!(names(tags.clone()), ["Generic", "Param", "Param", "Return"]);
        assert!(matches!(&tags[2], Tag::Param { name, optional: true, .. } if name == "b"));
        let l = first("local a: A, b, c: C = 1\n", LOCAL_STAT);
        assert!(matches!(&stat_tags(&l)[..], [Tag::Type { tys }] if tys.len() == 1));
        let v = first("local f = function(x: string): boolean end\n", LOCAL_STAT);
        assert_eq!(names(stat_tags(&v)), ["Param", "Return"]);
        // A plain `.lua` statement lowers to nothing.
        let p = cfx_lua_syntax::parse("local function g(a) end\n");
        assert!(stat_tags(&p.syntax().descendants().find(|n| n.kind() == LOCAL_FUNCTION_STAT).unwrap()).is_empty());
    }

    #[test]
    fn interfaces_and_aliases() {
        let p = cfx_lua_syntax::parse_tlua("interface Item<T> extends Base {\n    --- What it is called.\n    name: string\n    private count?: integer\n    [string]: T\n}\ntype Id = string | integer\n");
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        let c = &interfaces(&p.syntax())[0];
        assert_eq!((c.name.as_str(), c.generics.as_slice(), c.parents.as_slice(), c.exact), ("Item", &["T".to_string()][..], &["Base".to_string()][..], true));
        assert_eq!(c.fields.iter().map(|f| (f.name.as_str(), view(&f.ty), f.desc.as_str())).collect::<Vec<_>>(), [("name", "string".into(), "What it is called."), ("count", "integer?".into(), "")]);
        assert_eq!(c.fields[1].visibility, Some(Visibility::Private));
        assert_eq!(c.indexes.len(), 1);
        let a = type_aliases(&p.syntax());
        assert_eq!((a[0].0.as_str(), view(&a[0].2)), ("Id", "string|integer".into()));
    }

    #[test]
    fn inline_types_win_over_comments() {
        let f = first("---@param a integer the amount\n---@param z string\nlocal function f(a: number) end\n", LOCAL_FUNCTION_STAT);
        let comment = crate::luacats::parse_block("---@param a integer the amount\n---@param z string\n", 0.into()).0.into_iter().map(|t| t.tag).collect();
        let tags = merge(comment, &f);
        assert_eq!(tags.len(), 2);
        assert!(matches!(&tags[0], Tag::Param { name, ty: Some(DocType::Name(t)), desc, .. } if name == "a" && t == "number" && desc.contains("amount")));
    }
}
