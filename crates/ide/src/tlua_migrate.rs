//! `cfx-lua-ls migrate` (docs/TLUA.md, "Migration"): a `.lua` file's `---@`
//! comments written as the inline types of a `.tlua` file, where a form
//! exists. A tag with a description, or with no inline form (`---@class`,
//! `---@field`, an alias with `---|` members), stays a comment. The result
//! starts with `---@tlua nostrict`, so it is checked as the `.lua` file was;
//! it is given only when it parses as `.tlua` and builds to the original's
//! tokens, comments aside.
//!
//! On a `.tlua` file (`migrate_tlua`) it finishes the move: a tag with a
//! description is written inline too, its description going to the doc text
//! (`` ---`x`: the amount ``, `---Returns ...`), a tag the code already types
//! inline is dropped (the inline type wins), and a free-standing `---@class`
//! with its `---@field`s becomes an `interface`.

use crate::luacats::{self, DocTag, DocType, Tag};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, TextRange, TextSize};

pub struct Migration {
    pub text: String,
    /// Tags written as inline types.
    pub converted: usize,
    /// `---@param`, `---@return`, `---@type`, `---@generic` and `---@alias`
    /// tags left as comments (a description, a name not in the code, a type
    /// the inline grammar does not read back the same).
    pub kept: usize,
}

/// Why a file is not migrated.
#[derive(Debug, PartialEq, Eq)]
pub enum Skip {
    SyntaxErrors,
    /// Written but not valid `.tlua`, or built to other tokens: a fault of
    /// `migrate`, the file is left alone.
    Unsafe(&'static str),
}

/// The function a doc block above a statement documents: its body and where a
/// generic list goes (after the name, or after `function` in an expression).
fn function_of(stat: &SyntaxNode) -> Option<(SyntaxNode, TextSize)> {
    let tok_end = |n: &SyntaxNode, k| n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == k).map(|t| t.text_range().end());
    match stat.kind() {
        FUNCTION_STAT => Some((stat.children().find(|c| c.kind() == FUNC_BODY)?, stat.children().find(|c| c.kind() == FUNC_NAME)?.text_range().end())),
        LOCAL_FUNCTION_STAT => Some((stat.children().find(|c| c.kind() == FUNC_BODY)?, tok_end(stat, NAME)?)),
        // `local f = function(...)`, `M.f = function(...)`: one name, one value.
        LOCAL_STAT | ASSIGN_STAT => {
            let names = stat.children().filter(|c| matches!(c.kind(), LOCAL_NAME | VAR_LIST)).count();
            let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
            let single = match stat.kind() {
                LOCAL_STAT => names == 1,
                _ => stat.children().find(|c| c.kind() == VAR_LIST).is_some_and(|v| v.children().count() == 1),
            };
            let [f] = values.as_slice() else { return None };
            if !single || f.kind() != FUNCTION_EXPR {
                return None;
            }
            Some((f.children().find(|c| c.kind() == FUNC_BODY)?, tok_end(f, FUNCTION_KW)?))
        }
        // `exports('x', function(...) end)`: the call's one function argument
        // takes the block (`api.rs`, as LuaLS binds it).
        CALL_STAT => {
            let args = stat.first_child()?.children().find(|a| a.kind() == ARG_LIST)?;
            let funcs: Vec<SyntaxNode> = args.children().filter(|v| v.kind() == FUNCTION_EXPR).collect();
            let [f] = funcs.as_slice() else { return None };
            Some((f.children().find(|c| c.kind() == FUNC_BODY)?, tok_end(f, FUNCTION_KW)?))
        }
        _ => None,
    }
}

/// The value of `a.b = v` / `G = v`, one target and one value.
fn assigned_value(stat: &SyntaxNode) -> Option<SyntaxNode> {
    if stat.kind() != ASSIGN_STAT {
        return None;
    }
    let targets = stat.children().find(|c| c.kind() == VAR_LIST)?.children().count();
    let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
    match values.as_slice() {
        [v] if targets == 1 => Some(v.clone()),
        _ => None,
    }
}

/// A cast checks what the tag does: the tag also asks a table constructor
/// for every required field of its type, so one keeps the tag unless the
/// type is a map or a list (which has none) and no entry is a table (whose
/// fields it would ask for).
fn cast_keeps_checks(value: &SyntaxNode, ty: &DocType) -> bool {
    if value.kind() != TABLE_EXPR {
        return true;
    }
    let map_or_list = matches!(ty, DocType::Array(_)) || matches!(ty, DocType::Generic(n, _) if n == "table");
    map_or_list && !value.children().filter_map(|f| f.children().last()).any(|v| v.kind() == TABLE_EXPR)
}

/// The `k = v` field of a table constructor that starts right after a doc
/// group ending at `end`.
fn field_after(root: &SyntaxNode, end: TextSize) -> Option<SyntaxNode> {
    let mut tok = root.token_at_offset(end).right_biased()?;
    while tok.kind().is_trivia() {
        tok = tok.next_token()?;
    }
    // Its first token (leading comments may sit inside the field's node).
    let field = tok.parent_ancestors().find(|a| a.kind() == FIELD_NAMED)?;
    let first = field.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !t.kind().is_trivia())?;
    (first == tok).then_some(field)
}

/// The type text to write for `ty`: the comment's own text when the inline
/// grammar reads it back as the same type (more words after it are a
/// description: `None`); with no text, the type as shown, if it reads back.
fn type_text(raw: &str, ty: &DocType) -> Option<String> {
    let raw = raw.trim();
    let t = if raw.is_empty() { luacats::view(ty) } else { raw.to_string() };
    if reads_as(&t, ty) {
        return Some(t);
    }
    // `fun(): A, B` reads back only in parentheses (its `,` would end it),
    // on its own or inside another type.
    let p = format!("({t})");
    if reads_as(&p, ty) {
        return Some(p);
    }
    // Only for a text that is the whole type: words after it are a
    // description, which this would drop.
    let n = nested_view(ty, false);
    let bare = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')')).collect::<String>();
    (raw.is_empty() || bare(raw) == bare(&n)).then_some(()).and_then(|()| reads_as(&n, ty).then_some(n))
}

/// `ty` as type text with each `fun` that returns more than one value in
/// parentheses where it sits inside another type (a generic's argument, a
/// union member, an array's element).
fn nested_view(ty: &DocType, inside: bool) -> String {
    match ty {
        DocType::Fun(f) if f.rets.len() > 1 || !inside => {
            let params: Vec<String> = f
                .params
                .iter()
                .map(|p| match &p.ty {
                    Some(t) => format!("{}{}: {}", p.name, if p.optional { "?" } else { "" }, nested_view(t, true)),
                    None => p.name.clone(),
                })
                .collect();
            let rets: Vec<String> = f.rets.iter().map(|r| nested_view(&r.ty, true)).collect();
            let rets = if rets.is_empty() { String::new() } else { format!(": {}", rets.join(", ")) };
            let fun = format!("{}fun({}){rets}", if f.is_async { "async " } else { "" }, params.join(", "));
            if inside { format!("({fun})") } else { fun }
        }
        DocType::Generic(n, args) if n.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) => {
            format!("{n}<{}>", args.iter().map(|a| nested_view(a, true)).collect::<Vec<_>>().join(", "))
        }
        DocType::Union(parts) => parts.iter().map(|p| nested_view(p, true)).collect::<Vec<_>>().join(" | "),
        DocType::Array(inner) if matches!(**inner, DocType::Name(_) | DocType::Generic(..)) => format!("{}[]", nested_view(inner, true)),
        _ => luacats::view(ty),
    }
}

/// `t` parses as `.tlua` type syntax and lowers to `ty`.
fn reads_as(t: &str, ty: &DocType) -> bool {
    let src = format!("local x: {t}");
    let p = cfx_lua_syntax::parse_tlua(&src);
    if !p.errors().is_empty() {
        return false;
    }
    let root = p.syntax();
    let Some(name) = root.descendants().find(|n| n.kind() == LOCAL_NAME) else { return false };
    // The whole text is the type (a `,` would have started a second local).
    name.text_range().end() == root.text_range().end() && crate::tlua::annotation(&name).is_some_and(|(t, _)| t == *ty)
}

/// A type as a `---@` line writes it (`string|nil`), as inline type text:
/// `None` when the inline grammar reads it as another type.
pub(crate) fn inline_type(t: &str) -> Option<String> {
    let ty = luacats::parse_type(t)?;
    type_text("", &ty).or_else(|| reads_as(t, &ty).then(|| t.to_string())).map(guarded)
}

/// A type in a list a `fun(): R` could swallow (parameters, returns):
/// parenthesised.
fn guarded(t: String) -> String {
    if t.contains("):") && !(t.starts_with("(fun") && t.ends_with(')')) { format!("({t})") } else { t }
}

/// A tag on one line with no description: written inline it loses nothing.
fn plain(text: &str, tag: &DocTag) -> bool {
    tag.desc.is_none() && !text[tag.range].contains('\n')
}

/// The text after the tag's name (`---@param x? T` gives `T`), to the end of
/// the line.
fn after_name<'a>(text: &'a str, tag: &DocTag) -> &'a str {
    let line = &text[tag.range];
    let from = tag.name.map_or(0, |n| usize::from(n.end() - tag.range.start()));
    line[from..].trim_start_matches('?')
}

/// The text after `---@<word>` on the tag's line.
fn after_word<'a>(text: &'a str, tag: &DocTag, word: &str) -> Option<&'a str> {
    let line = &text[tag.range];
    let at = line.find(word)?;
    Some(&line[at + word.len()..])
}

/// The whole line a tag starts on, its line break included.
fn line_of(text: &str, r: TextRange) -> TextRange {
    let start = text[..usize::from(r.start())].rfind('\n').map_or(0, |i| i + 1);
    let mut end = text[usize::from(r.start())..].find(['\r', '\n']).map_or(text.len(), |i| usize::from(r.start()) + i);
    if text[end..].starts_with("\r\n") {
        end += 2;
    } else if text[end..].starts_with('\n') {
        end += 1;
    }
    TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
}

pub fn migrate(text: &str) -> Result<Migration, Skip> {
    migrate_with(text, true, false)
}

/// A `.tlua` file's remaining `---@` tags written inline (see the module doc).
pub fn migrate_tlua(text: &str) -> Result<Migration, Skip> {
    migrate_with(text, true, true)
}

/// A doc text line at the indent of the tag's line: `---{s}`, as doc text is
/// written next to the tags.
fn text_line(text: &str, r: TextRange, s: &str) -> String {
    let line = &text[line_of(text, r)];
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let nl = &line[line.trim_end_matches(['\r', '\n']).len()..];
    let s = s.trim();
    let end = if s.ends_with(['.', '!', '?', ':']) { "" } else { "." };
    format!("{indent}---{s}{end}{nl}")
}

/// `---@type T text`: the type's text (the shortest prefix, ending at a
/// space, that reads as `ty`) and the text after it.
fn split_type<'a>(raw: &'a str, ty: &DocType) -> Option<(&'a str, &'a str)> {
    let raw = raw.trim();
    let ends = raw.char_indices().filter(|(_, c)| c.is_whitespace()).map(|(i, _)| i).chain([raw.len()]);
    ends.map(|i| (&raw[..i], &raw[i..])).find(|(t, _)| luacats::parse_type(t).as_ref() == Some(ty))
}

/// A tag's description as written (`#` and spaces trimmed).
fn desc_text(desc: &str) -> &str {
    desc.trim().trim_start_matches('#').trim()
}

/// A free-standing `---@class` (nothing on the line after its group) with only
/// `---@field` lines under it: the `interface` it writes, for the lines from
/// the class to its last field. `None` when a line has no member form.
fn interface_of(text: &str, g: &luacats::DocGroup) -> Option<(TextRange, String)> {
    let at = g.tags.iter().position(|t| matches!(t.tag, Tag::Class { .. }))?;
    let Tag::Class { name, generics, parents, partial, .. } = &g.tags[at].tag else { return None };
    if *partial || !crate::is_name(name) || g.tags.iter().filter(|t| matches!(t.tag, Tag::Class { .. })).count() > 1 {
        return None;
    }
    let fields = &g.tags[at + 1..];
    if fields.iter().any(|t| !matches!(t.tag, Tag::Field { .. })) {
        return None;
    }
    // Nothing but a blank line or the end after the group.
    let rest = &text[usize::from(g.end)..];
    let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')).unwrap_or(rest);
    if !rest.lines().next().is_none_or(|l| l.trim().is_empty()) {
        return None;
    }
    let first = line_of(text, g.tags[at].range);
    let last = fields.last().map_or(first, |t| line_of(text, t.range));
    let range = TextRange::new(first.start(), last.end());
    // Every line in between is one of the tags (no text line to lose).
    if text[range].lines().count() != fields.len() + 1 || fields.iter().any(|t| text[t.range].contains('\n')) {
        return None;
    }
    let whole = &text[range];
    let indent = &whole[..whole.len() - whole.trim_start_matches([' ', '\t']).len()];
    let nl = if whole.contains("\r\n") { "\r\n" } else { "\n" };
    let gens = if generics.is_empty() { String::new() } else { format!("<{}>", generics.join(", ")) };
    let ext: Vec<String> = parents.iter().map(|p| type_text("", p)).collect::<Option<_>>()?;
    let ext = if ext.is_empty() { String::new() } else { format!(" extends {}", ext.join(", ")) };
    let mut out = format!("{indent}interface {name}{gens}{ext} {{{nl}");
    for t in fields {
        let Tag::Field { visibility, key, optional, ty, desc } = &t.tag else { return None };
        let vis = match visibility {
            None | Some(luacats::Visibility::Public) => "",
            Some(luacats::Visibility::Private) => "private ",
            Some(luacats::Visibility::Protected) => "protected ",
            Some(luacats::Visibility::Package) => return None,
        };
        let key = match key {
            // A keyword names a member right before its `:` (`until?: number`).
            luacats::Key::Name(n) if n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => n.clone(),
            luacats::Key::Index(k) => format!("[{}]", type_text("", k)?),
            luacats::Key::Name(_) => return None,
        };
        // The type as the tag writes it (after the key and its `?`), else as
        // shown.
        let line = &text[t.range];
        let after = line.find("@field").map(|i| &line[i + "@field".len()..]).and_then(|s| {
            let i = match &key {
                k if k.starts_with('[') => s.find(']')? + 1,
                k => s.find(k.as_str())? + k.len(),
            };
            Some(s[i..].trim_start_matches('?'))
        });
        let ty = after.and_then(|a| split_type(a, ty)).and_then(|(t, _)| type_text(t, ty)).or_else(|| type_text("", ty))?;
        let d = desc_text(desc);
        if !d.is_empty() {
            out.push_str(&format!("{indent}    ---{d}{nl}"));
        }
        let q = if *optional { "?" } else { "" };
        out.push_str(&format!("{indent}    {vis}{key}{q}: {ty}{nl}"));
    }
    out.push_str(&format!("{indent}}}{nl}"));
    Some((range, out))
}

fn migrate_with(text: &str, checked: bool, tlua: bool) -> Result<Migration, Skip> {
    let parse = if tlua { cfx_lua_syntax::parse_tlua(text) } else { cfx_lua_syntax::parse(text) };
    if !parse.errors().is_empty() {
        return Err(Skip::SyntaxErrors);
    }
    let root = parse.syntax();
    // (where, text) to insert; lines to drop; lines to replace.
    let mut inserts: Vec<(TextSize, String)> = Vec::new();
    let mut drop: Vec<TextRange> = Vec::new();
    let mut replace: Vec<(TextRange, String)> = Vec::new();
    let (mut converted, mut kept) = (0, 0);
    for g in luacats::doc_groups(text) {
        let Some(first) = g.tags.first() else { continue };
        let holder = root.token_at_offset(first.range.start()).right_biased().and_then(|t| t.parent());
        let stat = holder.clone().filter(|p| !matches!(p.kind(), BLOCK | SOURCE_FILE));
        // Between statements (a block's, or attached to a statement), not
        // inside an expression, where no statement can stand.
        let statement_level = holder.is_some_and(|h| matches!(h.kind(), BLOCK | SOURCE_FILE) || h.parent().is_some_and(|b| matches!(b.kind(), BLOCK | SOURCE_FILE)));
        if tlua && g.tags.iter().any(|t| matches!(t.tag, Tag::Class { .. })) {
            match interface_of(text, &g) {
                Some((range, s)) => {
                    replace.push((range, s));
                    converted += g.tags.len();
                }
                None => kept += g.tags.len(),
            }
            continue;
        }
        // `---@alias X T` on one line: `type X = T`, wherever it stands.
        for (i, tag) in g.tags.iter().enumerate() {
            let Tag::Alias { name, generics, ty } = &tag.tag else { continue };
            let enum_members = g.tags.get(i + 1).is_some_and(|n| matches!(n.tag, Tag::AliasValue { .. }));
            let raw = after_name(text, tag);
            let raw = if generics.is_empty() { raw } else { raw.split_once('>').map_or("", |(_, r)| r) };
            // `.tlua`: a description after the type goes to a text line above.
            let one_line = plain(text, tag) || (tlua && !text[tag.range].contains('\n'));
            let written = ty.as_ref().filter(|_| !enum_members && statement_level && one_line && crate::is_name(name)).and_then(|t| {
                let (r, d) = if tlua { split_type(raw, t)? } else { (raw, "") };
                Some((type_text(r, t)?, d.trim()))
            });
            match written {
                Some((t, d)) => {
                    let gens = if generics.is_empty() { String::new() } else { format!("<{}>", generics.join(", ")) };
                    let line = &text[usize::from(line_of(text, tag.range).start())..];
                    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
                    let whole = &text[line_of(text, tag.range)];
                    let nl = &whole[whole.trim_end_matches(['\r', '\n']).len()..];
                    let doc = if d.is_empty() { String::new() } else { text_line(text, tag.range, desc_text(d)) };
                    replace.push((line_of(text, tag.range), format!("{doc}{indent}type {name}{gens} = {t}{nl}")));
                    converted += 1;
                }
                None => kept += 1,
            }
        }
        let typed = |t: &Tag| matches!(t, Tag::Param { .. } | Tag::Return { .. } | Tag::Type { .. } | Tag::Generic { .. });
        let Some(stat) = stat else {
            kept += g.tags.iter().filter(|t| typed(&t.tag)).count();
            continue;
        };
        if let Some((body, name_end)) = function_of(&stat) {
            let Some(params) = body.children().find(|c| c.kind() == PARAM_LIST) else { continue };
            let list: Vec<SyntaxNode> = params.children().filter(|c| c.kind() == PARAM).collect();
            let param_tags = |name: &str| g.tags.iter().filter(|t| matches!(&t.tag, Tag::Param { name: n, .. } if n == name)).count();
            for tag in &g.tags {
                let Tag::Param { name, optional, ty, desc } = &tag.tag else { continue };
                // A name with two `---@param` lines keeps both as comments.
                if tlua {
                    let Some(p) = list.iter().find(|p| crate::util::param_name(p) == *name).filter(|_| param_tags(name) == 1 && !text[tag.range].contains('\n')) else {
                        kept += 1;
                        continue;
                    };
                    // Typed inline already: the inline type wins. Else the
                    // tag's type, when it reads back.
                    if crate::tlua::annotation(p).is_none() {
                        // The type as the tag writes it, else as shown.
                        let Some(t) = ty.as_ref().and_then(|ty| split_type(after_name(text, tag), ty).and_then(|(t, _)| type_text(t, ty)).or_else(|| type_text("", ty))) else {
                            kept += 1;
                            continue;
                        };
                        let q = if *optional { "?" } else { "" };
                        inserts.push((p.text_range().end(), format!("{q}: {}", guarded(t))));
                    }
                    let d = desc_text(desc);
                    if d.is_empty() {
                        drop.push(line_of(text, tag.range));
                    } else {
                        replace.push((line_of(text, tag.range), text_line(text, tag.range, &format!("`{name}`: {d}"))));
                    }
                    converted += 1;
                    continue;
                }
                let p = list.iter().find(|p| p.text().to_string().trim() == name.as_str()).filter(|_| param_tags(name) == 1);
                match (p, ty) {
                    (Some(p), Some(ty)) if desc.trim().is_empty() && plain(text, tag) => match type_text(after_name(text, tag), ty) {
                        Some(t) => {
                            let q = if *optional { "?" } else { "" };
                            inserts.push((p.text_range().end(), format!("{q}: {}", guarded(t))));
                            drop.push(line_of(text, tag.range));
                            converted += 1;
                        }
                        None => kept += 1,
                    },
                    _ => kept += 1,
                }
            }
            // Returns: all of them or none, as their order is their meaning.
            let rets: Vec<&DocTag> = g.tags.iter().filter(|t| matches!(t.tag, Tag::Return { .. })).collect();
            if tlua && !rets.is_empty() {
                let typed = body.children().any(|c| c.kind() == TYPE_ANNOT);
                let one_line = rets.iter().all(|t| !text[t.range].contains('\n'));
                // Each return's name and its tag's description, in order.
                let mut pieces: Vec<String> = Vec::new();
                let mut types: Option<Vec<String>> = Some(Vec::new());
                for tag in &rets {
                    let Tag::Return { rets: list, desc } = &tag.tag else { continue };
                    if list.is_empty() {
                        types = None;
                    }
                    let written = after_word(text, tag, "@return").and_then(|raw| split_type(raw, &list.first()?.ty)).map(|(t, _)| t).filter(|_| list.len() == 1).unwrap_or("");
                    for (i, r) in list.iter().enumerate() {
                        let t = type_text(written, &r.ty).or_else(|| type_text("", &r.ty)).map(|t| if r.optional && !t.ends_with('?') { format!("{t}?") } else { t });
                        match (types.as_mut(), t) {
                            (Some(ts), Some(t)) => ts.push(t),
                            _ => types = None,
                        }
                        let d = if i + 1 == list.len() { desc_text(desc) } else { "" };
                        match (&r.name, d.is_empty()) {
                            (Some(n), true) => pieces.push(format!("`{n}`")),
                            (Some(n), false) => pieces.push(format!("`{n}` ({d})")),
                            (None, false) => pieces.push(d.to_string()),
                            (None, true) => {}
                        }
                    }
                }
                match types.filter(|_| one_line) {
                    Some(ts) => {
                        if !typed {
                            let ts: Vec<String> = ts.into_iter().map(guarded).collect();
                            inserts.push((params.text_range().end(), format!(": {}", ts.join(", "))));
                        }
                        for (i, t) in rets.iter().enumerate() {
                            if i == 0 && !pieces.is_empty() {
                                replace.push((line_of(text, t.range), text_line(text, t.range, &format!("Returns {}", pieces.join(", ")))));
                            } else {
                                drop.push(line_of(text, t.range));
                            }
                        }
                        converted += rets.len();
                    }
                    None => kept += rets.len(),
                }
            }
            let rets: Vec<&DocTag> = if tlua { Vec::new() } else { rets };
            let mut written: Vec<String> = Vec::new();
            for tag in &rets {
                let Tag::Return { rets: list, desc } = &tag.tag else { continue };
                if !desc.trim().is_empty() || !plain(text, tag) || list.iter().any(|r| r.name.is_some()) {
                    break;
                }
                let raw = after_word(text, tag, "@return").unwrap_or("");
                let one = |r: &crate::luacats::FunRet, raw: &str| type_text(raw, &r.ty).map(|t| if r.optional && !t.ends_with('?') { format!("{t}?") } else { t });
                let texts: Option<Vec<String>> = match list.as_slice() {
                    [r] => one(r, raw).map(|t| vec![t]),
                    _ => list.iter().map(|r| one(r, "")).collect(),
                };
                match texts {
                    Some(ts) => written.extend(ts),
                    None => break,
                }
            }
            if !rets.is_empty() {
                let all = rets.iter().all(|t| matches!(&t.tag, Tag::Return { rets, .. } if !rets.is_empty()));
                if all && written.len() == rets.iter().map(|t| if let Tag::Return { rets, .. } = &t.tag { rets.len() } else { 0 }).sum::<usize>() {
                    let ts: Vec<String> = written.into_iter().map(guarded).collect();
                    inserts.push((params.text_range().end(), format!(": {}", ts.join(", "))));
                    drop.extend(rets.iter().map(|t| line_of(text, t.range)));
                    converted += rets.len();
                } else {
                    kept += rets.len();
                }
            }
            // Every `---@generic` line in one list: all of them or none, and
            // none while a line that stays a comment names one of them.
            let gens: Vec<&DocTag> = g.tags.iter().filter(|t| matches!(t.tag, Tag::Generic { .. })).collect();
            let gen_names: Vec<String> = gens.iter().flat_map(|t| if let Tag::Generic { names } = &t.tag { names.iter().map(|(n, _)| n.clone()).collect() } else { Vec::new() }).collect();
            let named_by_comment = g.tags.iter().any(|t| {
                !matches!(t.tag, Tag::Generic { .. })
                    && !drop.contains(&line_of(text, t.range))
                    && text[t.range].split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| gen_names.iter().any(|n| n == w))
            });
            let parts: Option<Vec<String>> = gens
                .iter()
                .filter(|t| plain(text, t))
                .flat_map(|t| if let Tag::Generic { names } = &t.tag { names.clone() } else { Vec::new() })
                .map(|(n, bound)| match bound {
                    None => Some(n),
                    Some(b) => type_text("", &b).map(|t| format!("{n}: {t}")),
                })
                .collect();
            match parts {
                Some(ps) if !ps.is_empty() && !named_by_comment && gens.iter().all(|t| plain(text, t)) => {
                    inserts.push((name_end, format!("<{}>", ps.join(", "))));
                    drop.extend(gens.iter().map(|t| line_of(text, t.range)));
                    converted += gens.len();
                }
                _ => kept += gens.len(),
            }
            kept += g.tags.iter().filter(|t| matches!(t.tag, Tag::Type { .. })).count();
            continue;
        }
        // `.tlua`: `---@type T` above a table constructor's `k = v` or an
        // assignment `a.b = v` / `G = v`: `v as T` (typed alone, as the tag
        // types it).
        if tlua
            && let [tag] = g.tags.as_slice()
            && let Tag::Type { tys } = &tag.tag
            && let [ty] = tys.as_slice()
            && !text[tag.range].contains('\n')
            && let Some(value) = field_after(&root, g.end).and_then(|f| f.children().last()).or_else(|| assigned_value(&stat))
            && value.kind() != CAST_EXPR
            && cast_keeps_checks(&value, ty)
        {
            let split = split_type(after_word(text, tag, "@type").unwrap_or(""), ty);
            match split.and_then(|(t, d)| Some((type_text(t, ty)?, desc_text(d).to_string()))) {
                Some((t, d)) => {
                    inserts.push((value.text_range().end(), format!(" as {t}")));
                    if d.is_empty() {
                        drop.push(line_of(text, tag.range));
                    } else {
                        replace.push((line_of(text, tag.range), text_line(text, tag.range, &d)));
                    }
                    converted += 1;
                }
                None => kept += 1,
            }
            continue;
        }
        // `---@type T` above `local x = ...`: `local x: T = ...`.
        let names: Vec<SyntaxNode> = if stat.kind() == LOCAL_STAT { stat.children().filter(|c| c.kind() == LOCAL_NAME).collect() } else { Vec::new() };
        for tag in &g.tags {
            match &tag.tag {
                Tag::Type { tys } if tlua && tys.len() == 1 && names.len() == 1 && !text[tag.range].contains('\n') => {
                    let split = split_type(after_word(text, tag, "@type").unwrap_or(""), &tys[0]);
                    let d = split.map(|(_, d)| desc_text(d).to_string()).unwrap_or_default();
                    let typed = crate::tlua::annotation(&names[0]).is_some();
                    let found = if typed { Some(String::new()) } else { split.and_then(|(t, _)| type_text(t, &tys[0])).or_else(|| type_text("", &tys[0])) };
                    match found.filter(|_| split.is_some() || typed) {
                        Some(t) => {
                            if !typed {
                                inserts.push((names[0].text_range().end(), format!(": {t}")));
                            }
                            if d.is_empty() {
                                drop.push(line_of(text, tag.range));
                            } else {
                                replace.push((line_of(text, tag.range), text_line(text, tag.range, &d)));
                            }
                            converted += 1;
                        }
                        None => kept += 1,
                    }
                }
                Tag::Type { tys } if tys.len() == 1 && names.len() == 1 && plain(text, tag) => match type_text(after_word(text, tag, "@type").unwrap_or(""), &tys[0]) {
                    Some(t) => {
                        inserts.push((names[0].text_range().end(), format!(": {t}")));
                        drop.push(line_of(text, tag.range));
                        converted += 1;
                    }
                    None => kept += 1,
                },
                t if typed(t) => kept += 1,
                _ => {}
            }
        }
    }
    // `.tlua`: `---@type T` after a table field or a one-name `local` on its
    // line (`k = v, ---@type T`): `v as T` / `local x: T`, as the tag above
    // it gives; its description stays a comment on the line.
    if tlua {
        let one_local = |n: &SyntaxNode| n.kind() == LOCAL_STAT && n.children().filter(|c| c.kind() == LOCAL_NAME).count() == 1;
        for node in root.descendants().filter(|n| n.kind() == FIELD_NAMED || one_local(n)) {
            let Some(comment) = crate::util::trailing_type_comment(&node) else { continue };
            let (tags, errors) = luacats::parse_block(comment.text(), comment.text_range().start());
            let typed = match tags.as_slice() {
                [tag] if errors.is_empty() => match &tag.tag {
                    Tag::Type { tys } if tys.len() == 1 => split_type(after_word(text, tag, "@type").unwrap_or(""), &tys[0])
                        .and_then(|(t, d)| Some((type_text(t, &tys[0])?, desc_text(d).to_string(), &tys[0]))),
                    _ => None,
                },
                _ => None,
            };
            let insert = typed.as_ref().and_then(|(t, _, ty)| {
                if node.kind() == FIELD_NAMED {
                    let value = node.children().last().filter(|v| v.kind() != CAST_EXPR && cast_keeps_checks(v, ty))?;
                    Some((value.text_range().end(), format!(" as {t}")))
                } else {
                    let name = node.children().find(|c| c.kind() == LOCAL_NAME).filter(|n| crate::tlua::annotation(n).is_none())?;
                    Some((name.text_range().end(), format!(": {t}")))
                }
            });
            let (Some((_, d, _)), Some(insert)) = (typed, insert) else {
                kept += 1;
                continue;
            };
            if inserts.iter().any(|(at, _)| *at == insert.0) {
                kept += 1;
                continue;
            }
            inserts.push(insert);
            // The comment with the blanks before it.
            let mut start = comment.text_range().start();
            let mut prev = cfx_lua_syntax::prev_token(&comment);
            while let Some(blank) = prev.filter(|p| p.kind() == WHITESPACE) {
                start = blank.text_range().start();
                prev = cfx_lua_syntax::prev_token(&blank);
            }
            replace.push((TextRange::new(start, comment.text_range().end()), if d.is_empty() { String::new() } else { format!(" -- {d}") }));
            converted += 1;
        }
    }
    // `e --[[@as T]]`: `e as T`. The comment casts the outermost expression
    // that ends right before it, as `as` (looser than any operator) does; an
    // operand of a larger expression would need parentheses, which change the
    // built tokens, so it keeps its comment.
    for tok in root.descendants_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == BLOCK_COMMENT) {
        let Some(inner) = tok.text().strip_prefix("--[[").and_then(|s| s.strip_suffix("]]")).map(str::trim).and_then(|s| s.strip_prefix("@as")) else { continue };
        let inner = inner.trim();
        let mut prev = cfx_lua_syntax::prev_token(&tok);
        while let Some(p) = prev.as_ref().filter(|p| p.kind() == WHITESPACE && !p.text().contains('\n')) {
            prev = cfx_lua_syntax::prev_token(p);
        }
        let expr = |k: cfx_lua_syntax::SyntaxKind| {
            matches!(
                k,
                NAME_EXPR | LITERAL_EXPR | VARARG_EXPR | PAREN_EXPR | FUNCTION_EXPR | TABLE_EXPR | INDEX_EXPR | CALL_EXPR | METHOD_CALL_EXPR | BINARY_EXPR | UNARY_EXPR | CAST_EXPR | NON_NULL_EXPR | SATISFIES_EXPR
            )
        };
        let target = prev.as_ref().and_then(|p| p.parent_ancestors().take_while(|a| a.last_token().as_ref() == Some(p)).filter(|a| expr(a.kind())).last());
        let ty = if inner == "const" { Some("const".to_string()) } else { inline_type(inner) };
        match (target, ty) {
            (Some(target), Some(ty)) if !target.parent().is_some_and(|p| expr(p.kind()) && p.kind() != PAREN_EXPR) => {
                replace.push((TextRange::new(target.text_range().end(), tok.text_range().end()), format!(" as {ty}")));
                converted += 1;
            }
            _ => kept += 1,
        }
    }
    // Apply: inserts at points, drops and replacements of whole lines.
    let mut edits: Vec<(TextRange, String)> = inserts.into_iter().map(|(at, s)| (TextRange::empty(at), s)).collect();
    edits.extend(drop.into_iter().map(|r| (r, String::new())));
    edits.extend(replace);
    edits.sort_by_key(|(r, _)| (r.start(), r.end()));
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let (bom, _) = if text.starts_with('\u{feff}') { ("\u{feff}", ()) } else { ("", ()) };
    let mut out = if tlua { bom.to_string() } else { format!("{bom}---@tlua nostrict{nl}") };
    let mut from = bom.len();
    for (r, s) in edits {
        let (a, b) = (usize::from(r.start()), usize::from(r.end()));
        if a < from {
            return Err(Skip::Unsafe("overlapping edits"));
        }
        out.push_str(&text[from..a]);
        out.push_str(&s);
        from = b;
    }
    out.push_str(&text[from..]);
    if !checked {
        return Ok(Migration { text: out, converted, kept });
    }
    // A `.tlua` file builds to the same tokens as before.
    let original = if tlua { cfx_lua_syntax::erase(&parse) } else { text.to_string() };
    check(&original, &out)?;
    Ok(Migration { text: out, converted, kept })
}

/// `migrate` without the final check: for probing a rejected file.
pub fn migrate_unchecked(text: &str) -> String {
    migrate_with(text, false, false).map(|m| m.text).unwrap_or_default()
}

/// The migrated file is `.tlua` without errors and builds to the original's
/// tokens, comments and whitespace aside.
fn check(original: &str, migrated: &str) -> Result<(), Skip> {
    let p = cfx_lua_syntax::parse_tlua(migrated);
    if !p.errors().is_empty() {
        return Err(Skip::Unsafe("not valid .tlua"));
    }
    let built = cfx_lua_syntax::erase(&p);
    let tokens = |s: &str| -> Vec<(cfx_lua_syntax::SyntaxKind, String)> {
        cfx_lua_syntax::parse(s)
            .syntax()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| !t.kind().is_trivia())
            .map(|t| (t.kind(), t.text().to_string()))
            .collect()
    };
    if tokens(original) != tokens(&built) {
        return Err(Skip::Unsafe("built to other tokens"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(src: &str) -> String {
        let r = migrate(src).unwrap_or_else(|e| panic!("{e:?}"));
        r.text.strip_prefix("---@tlua nostrict\n").unwrap().to_string()
    }

    #[test]
    fn functions_take_their_tags_inline() {
        assert_eq!(m("---@param a integer\n---@param b? string\n---@return boolean\nlocal function f(a, b) return true end\n"), "local function f(a: integer, b?: string): boolean return true end\n");
        assert_eq!(m("--- Adds.\n---@param a number\n---@return number, string?\nfunction M.add(a) end\n"), "--- Adds.\nfunction M.add(a: number): number, string? end\n");
        assert_eq!(m("---@generic T\n---@param x T\n---@return T\nfunction id(x) return x end\n"), "function id<T>(x: T): T return x end\n");
        assert_eq!(m("---@generic S: Base\n---@generic T: string\n---@param s S\nfunction c(s) end\n"), "function c<S: Base, T: string>(s: S) end\n");
        // A line left as a comment that names `T` keeps `---@generic T` with it.
        assert_eq!(m("---@generic T\n---@param x T the value\n---@return T\nfunction id(x) return x end\n"), "---@generic T\n---@param x T the value\nfunction id(x): T return x end\n");
        assert_eq!(m("---@param cb fun(): string\n---@param n integer\nlocal f = function(cb, n) end\n"), "local f = function(cb: (fun(): string), n: integer) end\n");
        assert_eq!(m("---@param ... string\nfunction g(...) end\n"), "function g(...: string) end\n");
        assert_eq!(m("---@param f fun(): string, boolean\nlocal function k(f) end\n"), "local function k(f: (fun(): string, boolean)) end\n");
        let twice = "---@param a number\n---@param a string\nfunction h(a) end\n";
        assert_eq!(m(twice), twice);
    }

    #[test]
    fn what_has_no_form_stays_a_comment() {
        // A description, a name the code lacks, a named return, a class.
        let src = "---@param a integer the amount\n---@param z string\n---@return boolean ok\nlocal function f(a) end\n---@class Shop\n---@field id integer\nlocal Shop = {}\n";
        let r = migrate(src).unwrap();
        assert_eq!(r.converted, 0);
        assert_eq!(r.kept, 3);
        assert_eq!(r.text, format!("---@tlua nostrict\n{src}"));
    }

    #[test]
    fn locals_and_aliases() {
        assert_eq!(m("---@type table<string, integer>\nlocal t = {}\n"), "local t: table<string, integer> = {}\n");
        assert_eq!(m("---@type integer\nlocal a, b = 1, 2\n"), "---@type integer\nlocal a, b = 1, 2\n");
        assert_eq!(m("---@alias Id integer|string\nlocal x = 1\n"), "type Id = integer|string\nlocal x = 1\n");
        assert_eq!(m("---@alias Mode\n---| 'a'\n---| 'b'\n"), "---@alias Mode\n---| 'a'\n---| 'b'\n");
        assert_eq!(m("  ---@alias Pair<T> { a: T, b: T }\n"), "  type Pair<T> = { a: T, b: T }\n");
        // A dotted name has no `type` form; a description stays with its tag.
        assert_eq!(m("---@alias Nui.Lang table<string, string>\n"), "---@alias Nui.Lang table<string, string>\n");
        // Inside an expression no statement can stand.
        let inner = "local t = {\n    ---@alias Grade { name: string }\n    a = 1,\n}\n";
        assert_eq!(m(inner), inner);
        let kept = "---@type table<number, boolean> every model made\n---so far (kept)\nlocal seen = {}\n";
        assert_eq!(m(kept), kept);
    }

    fn t(src: &str) -> String {
        migrate_tlua(src).unwrap_or_else(|e| panic!("{e:?}")).text
    }

    #[test]
    fn tlua_tags_with_descriptions_go_to_the_doc_text() {
        // A described parameter: typed inline, its description a text line.
        assert_eq!(
            t("--- Finds one.\n---@param ref string profile id or handle\n---@return boolean ok\n---@return string? err an error lang key\nlocal function find(ref) return true end\n"),
            "--- Finds one.\n---`ref`: profile id or handle.\n---Returns `ok`, `err` (an error lang key).\nlocal function find(ref: string): boolean, string? return true end\n"
        );
        // Typed inline already: the tag goes, the inline type stays.
        assert_eq!(t("---@param n number how many\n---@return integer\nfunction M.f(n: integer): integer return n end\n"), "---`n`: how many.\nfunction M.f(n: integer): integer return n end\n");
        assert_eq!(t("---@param x? string\nlocal function g(x) end\n"), "local function g(x?: string) end\n");
        // A local's type with a description.
        assert_eq!(t("    ---@type table<string, boolean> every id seen\n    local seen = {}\n"), "    ---every id seen.\n    local seen: table<string, boolean> = {}\n");
        // The one function argument of a call takes the block above it.
        assert_eq!(t("---@param on? boolean nil = toggle\n---@return boolean on now\nexports(\"T\", function(on) return true end)\n"), "---`on`: nil = toggle.\n---Returns `on` (now).\nexports(\"T\", function(on?: boolean): boolean return true end)\n");
        // A name the code lacks stays.
        let odd = "---@param z string the z\nlocal function h(a) end\n";
        assert_eq!(t(odd), odd);
    }

    #[test]
    fn tlua_free_standing_class_is_an_interface() {
        assert_eq!(
            t("--- A row.\n---@class Row: Base\n---@field id integer\n---@field name? string shown name\n---@field until? number\n---@field [string] any\n\nlocal x = 1\n"),
            "--- A row.\ninterface Row extends Base {\n    id: integer\n    ---shown name\n    name?: string\n    until?: number\n    [string]: any\n}\n\nlocal x = 1\n"
        );
        // A described alias: its text goes to a line above.
        assert_eq!(t("---@alias Mode \"a\"|\"b\" a = once, b = timed\n"), "---a = once, b = timed.\ntype Mode = \"a\"|\"b\"\n");
        // A member's type as the tag writes it.
        assert_eq!(t("---@class Hooks\n---@field on? fun(): boolean false hides it\n"), "interface Hooks {\n    ---false hides it\n    on?: fun(): boolean\n}\n");
        // A class on a table stays (its table is the class).
        let table = "---@class Shop\n---@field id integer\nlocal Shop = {}\n";
        assert_eq!(t(table), table);
        let crlf = migrate_tlua("---@class A\r\n---@field b string\r\n").unwrap().text;
        assert_eq!(crlf, "interface A {\r\n    b: string\r\n}\r\n");
    }

    #[test]
    fn tlua_fun_with_several_returns_inside_a_type_is_parenthesised() {
        assert_eq!(
            t("---@type table<string, fun(a: string): string, any[]>\nlocal m = {}\n"),
            "local m: table<string, (fun(a: string): string, any[])> = {}\n"
        );
        // Written in parentheses already: the text as written.
        assert_eq!(t("---@type (fun(): integer, string)|false\nlocal f = false\n"), "local f: (fun(): integer, string)|false = false\n");
        assert_eq!(t("---@type { a: fun(): integer, string }[]\nlocal l = {}\n"), "---@type { a: fun(): integer, string }[]\nlocal l = {}\n");
    }

    #[test]
    fn tlua_typed_constructor_field_takes_a_cast() {
        assert_eq!(
            t("local s = {\n    ---@type string? last clip\n    clip = nil,\n    ---@type number[]\n    parts = {},\n    n = 0,\n}\n"),
            "local s = {\n    ---last clip.\n    clip = nil as string?,\n    parts = {} as number[],\n    n = 0,\n}\n"
        );
        // Cast already: the tag stays.
        let cast = "local s = {\n    ---@type string?\n    clip = nil as string?,\n}\n";
        assert_eq!(t(cast), cast);
    }

    #[test]
    fn tlua_typed_assignment_takes_a_cast() {
        assert_eq!(
            t("---@type table<number, true> seen ids\nM.seen = {}\n---@type boolean\nReady = false\n"),
            "---seen ids.\nM.seen = {} as table<number, true>\nReady = false as boolean\n"
        );
        // A constructor with fields keeps the tag: it asks for every field, a cast does not.
        let full = "---@type Config\nConfig = { a = 1 }\nlocal s = {\n    ---@type Item\n    item = { name = 'x' },\n}\n";
        assert_eq!(t(full), full);
        // So does a map or list whose entries are tables.
        let nested = "---@type table<string, Meta>\nM.meta = { a = { size = 1 } }\n";
        assert_eq!(t(nested), nested);
        assert_eq!(t("---@type string[]\nM.list = { 'a' }\n"), "M.list = { 'a' } as string[]\n");
    }

    /// `---@type T` after a field or a `local` on its line goes inline as the
    /// tag above it does; its description stays a comment on the line.
    #[test]
    fn tlua_trailing_type_tag_goes_inline() {
        assert_eq!(
            t("local s = {\n    id = nil, ---@type integer|nil the record\n    list = {}, ---@type table<integer, string>\n    item = { name = 'x' }, ---@type Item\n    last = 0 ---@type number\n}\nlocal n = 0 ---@type integer count\nprint(s, n)\n"),
            "local s = {\n    id = nil as integer|nil, -- the record\n    list = {} as table<integer, string>,\n    item = { name = 'x' }, ---@type Item\n    last = 0 as number\n}\nlocal n: integer = 0 -- count\nprint(s, n)\n"
        );
    }

    /// A trailing `---@type` the pass cannot move stays on its line and is
    /// counted as kept: a value cast already, a table a cast would loosen
    /// (the tag asks for every required field, a cast does not), a `local`
    /// with its own annotation, a tag of two types.
    #[test]
    fn tlua_trailing_type_tag_kept_paths() {
        for src in [
            "local s = {\n    id = 1 as integer, ---@type integer\n}\nprint(s)\n",
            "local s = {\n    item = { name = 'x' }, ---@type Item\n}\nprint(s)\n",
            "local n: integer = 0 ---@type integer\nprint(n)\n",
            "local n = 0 ---@type integer, string\nprint(n)\n",
        ] {
            let r = migrate_tlua(src).unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!((r.text.as_str(), r.converted, r.kept), (src, 0, 1), "{src}");
        }
    }

    /// `e --[[@as T]]` casts the outermost expression ending at the comment,
    /// as `e as T` does: written inline where no parentheses are needed; an
    /// operand keeps its comment (parentheses would change the built tokens).
    #[test]
    fn tlua_inline_cast_comment_becomes_as() {
        assert_eq!(
            t("local h = type(m) == 'string' and joaat(m) or m --[[@as number]]\nf(tonumber(l) --[[@as number]], true)\nlocal k = { 'a' } --[[@as const]]\nreturn x --[[@as Foo?]]\n"),
            "local h = type(m) == 'string' and joaat(m) or m as number\nf(tonumber(l) as number, true)\nlocal k = { 'a' } as const\nreturn x as Foo?\n"
        );
        let operand = "local n = a --[[@as number]] + 1\n";
        assert_eq!(t(operand), operand);
        assert_eq!(t("local s = (b --[[@as string]]):upper()\n"), "local s = (b as string):upper()\n");
        let r = migrate("local n = tonumber(s) --[[@as number]]\n").unwrap();
        assert_eq!(r.text, "---@tlua nostrict\nlocal n = tonumber(s) as number\n");
    }

    #[test]
    fn crlf_and_syntax_errors() {
        let r = migrate("---@param a integer\r\nlocal function f(a) end\r\n").unwrap();
        assert_eq!(r.text, "---@tlua nostrict\r\nlocal function f(a: integer) end\r\n");
        assert_eq!(migrate("local = 1").err(), Some(Skip::SyntaxErrors));
    }
}
