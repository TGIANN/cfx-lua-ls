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
//! with its `---@field`s becomes an `interface`; `migrate_classes` then
//! writes each class on a table as an interface the table is cast to.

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
        out.push_str(&member_of(text, t, indent, nl)?);
    }
    out.push_str(&format!("{indent}}}{nl}"));
    Some((range, out))
}

/// A `---@field` tag as an interface member line (with its description as a
/// `---` line above), the type as the tag writes it.
fn member_of(text: &str, t: &DocTag, indent: &str, nl: &str) -> Option<String> {
    let Tag::Field { visibility, key, optional, ty, desc } = &t.tag else { return None };
    let mut out = String::new();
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
    Some(out)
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

/// One file of a resource for `migrate_classes`.
pub struct ClassSource<'a> {
    /// Its module key (`client/shop` for `client/shop.tlua`,
    /// `tlua_modules::key_of`).
    pub key: &'a str,
    pub text: &'a str,
    /// A `.tlua` file (a `.lua` one is read for its writes only).
    pub tlua: bool,
}

/// What `migrate_classes` did to one `.tlua` file.
pub struct ClassMigration {
    pub text: String,
    /// The tags of the classes written as interfaces.
    pub converted: usize,
    /// Each class left a `---@class`, with why.
    pub kept: Vec<(String, &'static str)>,
}

#[derive(Clone, PartialEq, Eq)]
enum ClassOwner {
    Global(String),
    /// A local of the class's file, by declaration.
    Local(usize),
}

/// A `---@class C` block right above `[export] local T = {}` / `T = {}` (or a
/// plugin's `Class('C')`) at the top of a `.tlua` file.
struct ClassTable {
    file: usize,
    name: String,
    /// `extends` as written, and the parents' names.
    parents: Vec<String>,
    parent_names: Vec<String>,
    owner: ClassOwner,
    /// From the `---@class` line to the end of the statement.
    range: TextRange,
    stat: TextRange,
    value_end: TextSize,
    /// The member lines of its `---@field`s, by name, and whether each is a
    /// required function.
    fields: Vec<(String, String, bool)>,
    tags: usize,
    indent: String,
    nl: &'static str,
}

/// What a class table is given in one file: the values written on it
/// (`T.x = v`), the functions (`function T.f()`, `function T:m()`), the fields
/// of a member written into (`T.a.b = v`), and what keeps the class.
#[derive(Default)]
struct Writes {
    values: Vec<(String, Result<String, &'static str>)>,
    functions: Vec<(String, Result<String, &'static str>)>,
    nested: Vec<String>,
    keep: Option<&'static str>,
}

struct Unit<'a> {
    src: &'a ClassSource<'a>,
    parse: crate::Parse,
    names: crate::Names,
}

/// `---@class` tables of `.tlua` files written as `interface`s they are cast
/// to (`local T = {} as T`), as TypeScript writes a class's shape: the values
/// written on the table, its `---@field`s, then the functions written on it in
/// every file of the resource (`files`, `.lua` ones included: a write from one
/// keeps the class, it cannot be checked against the interface). A parent's
/// member is not declared again. A class whose writes it cannot all type
/// stays, with why. Index-aligned with `files`: `None` for a file it leaves
/// as it is.
pub fn migrate_classes(files: &[ClassSource]) -> Vec<Result<Option<ClassMigration>, Skip>> {
    let units: Vec<Option<Unit>> = files
        .iter()
        .map(|src| {
            let parse = if src.tlua { cfx_lua_syntax::parse_tlua(src.text) } else { cfx_lua_syntax::parse(src.text) };
            if !parse.errors().is_empty() {
                return None;
            }
            let names = crate::names(&parse, src.text);
            Some(Unit { src, parse, names })
        })
        .collect();
    let mut tables: Vec<ClassTable> = Vec::new();
    let mut kept: Vec<Vec<(String, &'static str)>> = vec![Vec::new(); files.len()];
    for (i, u) in units.iter().enumerate() {
        let Some(u) = u.as_ref().filter(|u| u.src.tlua) else { continue };
        for g in luacats::doc_groups(u.src.text) {
            match class_table(u, i, &g) {
                Some(Ok(t)) => tables.push(t),
                Some(Err((name, why))) => kept[i].push((name, why)),
                None => {}
            }
        }
    }
    // What each table is given, over the files in key order.
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|a, b| files[*a].key.cmp(files[*b].key));
    let writes: Vec<Writes> = tables.iter().map(|t| table_writes(&units, &order, t)).collect();
    // The member names of every class the files declare: the tables', the
    // interfaces'.
    let mut members: std::collections::HashMap<String, (Vec<String>, Vec<String>)> = std::collections::HashMap::new();
    for u in units.iter().flatten().filter(|u| u.src.tlua) {
        for c in crate::tlua::interfaces(&u.parse.syntax()) {
            let parents = c.parents.clone();
            members.entry(c.name).or_insert((c.fields.into_iter().map(|f| f.name).collect(), parents));
        }
    }
    for (t, w) in tables.iter().zip(&writes) {
        let mut names: Vec<String> = t.fields.iter().map(|(n, ..)| n.clone()).collect();
        names.extend(w.values.iter().chain(&w.functions).map(|(n, _)| n.clone()));
        members.insert(t.name.clone(), (names, t.parent_names.clone()));
    }
    let inherited = |t: &ClassTable| -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        let mut stack = t.parent_names.clone();
        let mut seen = std::collections::HashSet::new();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some((names, parents)) = members.get(&c) {
                out.extend(names.iter().cloned());
                stack.extend(parents.iter().cloned());
            }
        }
        out
    };
    let mut edits: Vec<Vec<(TextRange, String)>> = vec![Vec::new(); files.len()];
    let mut converted = vec![0; files.len()];
    // A file it cannot read may write on any table.
    let unread = units.iter().any(Option::is_none);
    for (t, w) in tables.iter().zip(&writes) {
        let text = if unread { Err("a file of the resource it cannot read") } else { interface_text(t, w, &inherited(t), &units) };
        match text {
            Ok(s) => {
                edits[t.file].push((t.range, s));
                converted[t.file] += t.tags;
            }
            Err(why) => kept[t.file].push((t.name.clone(), why)),
        }
    }
    files
        .iter()
        .enumerate()
        .map(|(i, src)| {
            if edits[i].is_empty() && kept[i].is_empty() {
                return Ok(None);
            }
            let mut out = src.text.to_string();
            let mut e = std::mem::take(&mut edits[i]);
            e.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
            for (r, s) in e {
                out.replace_range(usize::from(r.start())..usize::from(r.end()), &s);
            }
            if converted[i] > 0 {
                let original = units[i].as_ref().map(|u| cfx_lua_syntax::erase(&u.parse)).unwrap_or_default();
                check(&original, &out)?;
            }
            Ok(Some(ClassMigration { text: out, converted: converted[i], kept: std::mem::take(&mut kept[i]) }))
        })
        .collect()
}

/// The class table a doc block sits on, or why it stays (`None`: not a
/// class on a statement).
fn class_table(u: &Unit, file: usize, g: &luacats::DocGroup) -> Option<Result<ClassTable, (String, &'static str)>> {
    let text = u.src.text;
    let at = g.tags.iter().position(|t| matches!(t.tag, Tag::Class { .. }))?;
    let Tag::Class { name, generics, parents, partial, .. } = &g.tags[at].tag else { return None };
    // The statement right under the block.
    let rest = &text[usize::from(g.end)..];
    let skip = rest.len() - rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')).unwrap_or(rest).len();
    let line = &rest[skip..];
    let start = g.end + TextSize::from((skip + line.len() - line.trim_start_matches([' ', '\t']).len()) as u32);
    let root = u.parse.syntax();
    // The statement the block is attached to (its leading comments are in
    // it), its code starting on the next line.
    let stat = root.token_at_offset(g.tags[at].range.start()).right_biased()?.parent().filter(|p| !matches!(p.kind(), BLOCK | SOURCE_FILE))?;
    let code = stat.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !t.kind().is_trivia())?;
    if code.text_range().start() != start {
        return None;
    }
    let keep = |why: &'static str| Some(Err((name.clone(), why)));
    if !matches!(stat.kind(), LOCAL_STAT | ASSIGN_STAT) {
        return keep("a class on another statement");
    }
    if stat.parent().and_then(|b| b.parent()).is_none_or(|f| f.kind() != SOURCE_FILE) {
        return keep("a class inside a block");
    }
    if *partial || !generics.is_empty() || g.tags.iter().filter(|t| matches!(t.tag, Tag::Class { .. })).count() > 1 {
        return keep("a partial or generic class");
    }
    let fields = &g.tags[at + 1..];
    if g.tags[..at].iter().chain(fields).any(|t| !matches!(t.tag, Tag::Field { .. })) {
        return keep("other tags in its block");
    }
    let first = line_of(text, g.tags[at].range);
    let last = fields.last().map_or(first, |t| line_of(text, t.range));
    if text[TextRange::new(first.start(), last.end())].lines().count() != fields.len() + 1 || fields.iter().any(|t| text[t.range].contains('\n')) {
        return keep("text lines in its block");
    }
    let whole = &text[first];
    let indent = whole[..whole.len() - whole.trim_start_matches([' ', '\t']).len()].to_string();
    let nl = if whole.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines = Vec::new();
    for t in fields {
        let Tag::Field { key: luacats::Key::Name(n), optional, ty, .. } = &t.tag else { return keep("an index field") };
        let Some(l) = member_of(text, t, &indent, nl) else { return keep("a field with no member form") };
        lines.push((n.clone(), l, !optional && matches!(ty, DocType::Fun(_))));
    }
    let ext: Option<Vec<String>> = parents.iter().map(|p| type_text("", p)).collect();
    let Some(ext) = ext else { return keep("a parent with no member form") };
    let parent_names = parents.iter().filter_map(|p| if let DocType::Name(n) = p { Some(n.clone()) } else { None }).collect();
    // One name, one value: `{}` or a plugin's class constructor.
    let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
    let [value] = values.as_slice() else { return keep("a statement it cannot read") };
    let empty = value.kind() == TABLE_EXPR && value.children().next().is_none();
    if value.kind() == TABLE_EXPR && !empty {
        return keep("a table built with fields");
    }
    if !empty && !(value.kind() == CALL_EXPR && crate::api::class_table_value(value)) {
        return keep("a value that is not a table");
    }
    let owner = if stat.kind() == LOCAL_STAT {
        let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
        let [n] = names.as_slice() else { return keep("a statement it cannot read") };
        let tok = n.first_token()?;
        if n.children().any(|c| c.kind() == TYPE_ANNOT) {
            return keep("a typed local");
        }
        ClassOwner::Local(u.names.decls.iter().position(|d| d.range == tok.text_range())?)
    } else {
        let targets: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let [t] = targets.as_slice() else { return keep("a statement it cannot read") };
        let tok = t.first_token().filter(|_| t.kind() == NAME_EXPR)?;
        if crate::api::name_target(&u.names, tok.text_range()) != Some(crate::Target::Global) {
            return keep("a statement it cannot read");
        }
        ClassOwner::Global(tok.text().to_string())
    };
    Some(Ok(ClassTable {
        file,
        name: name.clone(),
        parents: ext,
        parent_names,
        owner,
        range: TextRange::new(first.start(), stat.text_range().end()),
        stat: TextRange::new(start, stat.text_range().end()),
        value_end: value.text_range().end(),
        fields: lines,
        tags: fields.len() + 1,
        indent,
        nl,
    }))
}

/// What the files give a class table: its own file and the files importing
/// it (a local) or every file (a global).
fn table_writes(units: &[Option<Unit>], order: &[usize], t: &ClassTable) -> Writes {
    let mut w = Writes::default();
    let Some(own) = units[t.file].as_ref() else { return w };
    for &i in order {
        let Some(u) = units[i].as_ref() else { continue };
        // The declarations (or the global) standing for the table here.
        let mut decls: Vec<usize> = Vec::new();
        let mut spaces: Vec<usize> = Vec::new();
        match &t.owner {
            ClassOwner::Global(_) => {}
            ClassOwner::Local(d) if i == t.file => decls.push(*d),
            ClassOwner::Local(d) => {
                if !u.src.tlua {
                    continue;
                }
                let var = &own.names.decls[*d].name;
                for imp in crate::tlua_modules::imports(&u.parse, &u.names) {
                    if crate::tlua_modules::resolve(u.src.key, &imp.path).as_deref() != Some(own.src.key) {
                        continue;
                    }
                    if imp.all {
                        spaces.extend(imp.items.iter().filter_map(|it| it.decl));
                    }
                    decls.extend(imp.items.iter().filter(|it| it.name == *var).filter_map(|it| it.decl));
                }
                if decls.is_empty() && spaces.is_empty() {
                    continue;
                }
            }
        }
        let is_table = |tok: &cfx_lua_syntax::SyntaxToken| match (&t.owner, crate::api::name_target(&u.names, tok.text_range())) {
            (ClassOwner::Global(g), Some(crate::Target::Global)) => tok.text() == g,
            (_, Some(crate::Target::Decl(d))) => decls.contains(&d),
            _ => false,
        };
        let var = match &t.owner {
            ClassOwner::Global(g) => g.clone(),
            ClassOwner::Local(d) => own.names.decls[*d].name.clone(),
        };
        let root = u.parse.syntax();
        for tok in root.descendants_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME) {
            let Some(parent) = tok.parent() else { continue };
            // `import * as m`: `function m.T.f()` / `m.T.x = v`.
            if let Some(crate::Target::Decl(d)) = crate::api::name_target(&u.names, tok.text_range())
                && spaces.contains(&d)
            {
                let path: String = parent.ancestors().take_while(|a| matches!(a.kind(), NAME_EXPR | INDEX_EXPR | FUNC_NAME)).last().map(|a| a.text().to_string()).unwrap_or_default();
                let path: String = path.split_whitespace().collect();
                let written = parent.ancestors().any(|a| a.kind() == FUNC_NAME || a.parent().is_some_and(|p| p.kind() == VAR_LIST));
                if written && (path.starts_with(&format!("{}.{var}.", tok.text())) || path.starts_with(&format!("{}.{var}:", tok.text())) || path.starts_with(&format!("{}.{var}[", tok.text()))) {
                    w.keep.get_or_insert("a write through import * as");
                }
                continue;
            }
            if !is_table(&tok) {
                continue;
            }
            let kind = if parent.kind() == FUNC_NAME {
                let parts: Vec<_> = parent.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if parts.first() != Some(&tok) {
                    continue;
                }
                if parts.len() != 2 {
                    w.keep.get_or_insert("a write into a member it lacks");
                    continue;
                }
                let colon = parent.children_with_tokens().find(|e| e.kind() == COLON);
                let Some(body) = parent.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_BODY)) else { continue };
                let self_class = colon.is_some().then_some(t.name.as_str());
                // `self.x = v` in a method: a value of the instance.
                if let Some(colon) = &colon
                    && u.src.tlua
                    && let Some(me) = u.names.decls.iter().position(|d| d.kind == crate::DeclKind::SelfParam && d.range.start() == colon.text_range().start())
                {
                    for target in body.descendants().filter(|n| n.kind() == INDEX_EXPR && n.parent().is_some_and(|p| p.kind() == VAR_LIST)) {
                        let Some(object) = target.first_child().filter(|o| o.kind() == NAME_EXPR) else { continue };
                        if object.first_token().is_none_or(|s| crate::api::name_target(&u.names, s.text_range()) != Some(crate::Target::Decl(me))) {
                            continue;
                        }
                        let Some(key) = crate::lint::field_name(&target) else { continue };
                        let list = target.parent().expect("a target's list");
                        let at = list.children().position(|c| c == target);
                        let value = list.parent().and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| at.and_then(|i| l.children().nth(i)));
                        w.values.push((key.text().to_string(), value.map_or(Err("a value it cannot type"), |v| value_type(u, &v))));
                    }
                }
                Some((parts[1].text().to_string(), true, fun_text(&body, self_class)))
            } else if parent.kind() == NAME_EXPR {
                let Some(index) = parent.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&parent)) else { continue };
                // The outermost index of the path, when it is written to.
                let top = index.ancestors().take_while(|a| a.kind() == INDEX_EXPR).last().unwrap_or_else(|| index.clone());
                let Some(list) = top.parent().filter(|p| p.kind() == VAR_LIST) else { continue };
                let Some(key) = crate::lint::field_name(&index) else {
                    w.keep.get_or_insert("a write by index");
                    continue;
                };
                if top != index {
                    w.nested.push(key.text().to_string());
                    continue;
                }
                let at = list.children().position(|c| c == top);
                let value = list.parent().and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| at.and_then(|i| l.children().nth(i)));
                let ty = match value {
                    Some(v) => value_type(u, &v),
                    None => Err("a value it cannot type"),
                };
                Some((key.text().to_string(), false, ty))
            } else {
                None
            };
            let Some((name, function, ty)) = kind else { continue };
            if !u.src.tlua {
                w.keep.get_or_insert("a write from a .lua file");
                continue;
            }
            if function {
                w.functions.push((name, ty));
            } else {
                w.values.push((name, ty));
            }
        }
    }
    w
}

/// The interface a class table's block becomes, with the statement cast to
/// it, or why it stays.
fn interface_text(t: &ClassTable, w: &Writes, inherited: &std::collections::HashSet<String>, units: &[Option<Unit>]) -> Result<String, &'static str> {
    if let Some(why) = w.keep {
        return Err(why);
    }
    let text = units[t.file].as_ref().map(|u| u.src.text).ok_or("a file it cannot read")?;
    let (indent, nl) = (&t.indent, t.nl);
    let field = |n: &str| t.fields.iter().any(|(f, ..)| f == n);
    let mut seen: Vec<&str> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    // Values: one member each, typed by every write of it (`integer` and
    // `number` give `number`, a `nil` makes it optional).
    for (n, _) in &w.values {
        if field(n) || inherited.contains(n) || seen.contains(&n.as_str()) {
            continue;
        }
        let mut types: Vec<&str> = Vec::new();
        for (_, ty) in w.values.iter().filter(|(m, _)| m == n) {
            let ty = ty.as_deref().map_err(|e| *e)?;
            if !types.contains(&ty) {
                types.push(ty);
            }
        }
        // `T?` with `T` or `nil` is one optional `T` (as parsed: not a `fun`
        // returning `T?`).
        let maybe = |t: &str| matches!(crate::luacats::parse_type(t), Some(DocType::Optional(_))).then(|| t.strip_suffix('?').unwrap_or(t).to_string());
        let optional = types.contains(&"nil") || types.iter().any(|t| maybe(t).is_some());
        types.retain(|t| *t != "nil");
        let bare: Vec<String> = types.iter().map(|t| maybe(t).unwrap_or_else(|| t.to_string())).collect();
        let mut types: Vec<&str> = Vec::new();
        for t in &bare {
            if !types.contains(&t.as_str()) {
                types.push(t);
            }
        }
        let ty = match types.as_slice() {
            [t] => *t,
            [a, b] if [*a, *b].contains(&"integer") && [*a, *b].contains(&"number") => "number",
            [] => return Err("a value it cannot type"),
            _ => return Err("values of different types"),
        };
        seen.push(n);
        let q = if optional { "?" } else { "" };
        lines.push(format!("{indent}    {n}{q}: {ty}{nl}"));
    }
    // A required function field nothing writes on the table is set on its
    // instances: the class table would lack it.
    let written = |n: &str| w.values.iter().chain(&w.functions).any(|(m, _)| m == n);
    if t.fields.iter().any(|(n, _, f)| *f && !written(n)) {
        return Err("a function field set on instances");
    }
    let mut out_fields: Vec<String> = t.fields.iter().map(|(_, l, _)| l.clone()).collect();
    let mut functions: Vec<String> = Vec::new();
    for (n, ty) in &w.functions {
        if seen.contains(&n.as_str()) {
            return Err("a function written twice");
        }
        seen.push(n);
        let ty = ty.clone()?;
        if field(n) || inherited.contains(n) {
            continue;
        }
        functions.push(format!("{indent}    {n}: {ty}{nl}"));
    }
    for n in &w.nested {
        if !(field(n) || inherited.contains(n) || seen.contains(&n.as_str())) {
            return Err("a write into a member it lacks");
        }
    }
    lines.append(&mut out_fields);
    lines.append(&mut functions);
    let ext = if t.parents.is_empty() { String::new() } else { format!(" extends {}", t.parents.join(", ")) };
    let head = format!("{indent}interface {}{ext} {{", t.name);
    let block = if lines.is_empty() { format!("{head}}}{nl}") } else { format!("{head}{nl}{}{indent}}}{nl}", lines.concat()) };
    let stat = format!("{}{} as {}{}", &text[TextRange::new(t.stat.start(), t.value_end)], "", t.name, &text[TextRange::new(t.value_end, t.stat.end())]);
    Ok(format!("{block}{stat}"))
}

/// A function's signature as a member type (`fun<T>(a: A): R`, in
/// parentheses with several returns; `self: C` first for a method), when
/// every parameter is typed and a function returning a value says what.
fn fun_text(body: &SyntaxNode, self_class: Option<&str>) -> Result<String, &'static str> {
    let gens = body.children().find(|c| c.kind() == GENERIC_PARAMS).map(|g| g.text().to_string()).unwrap_or_default();
    let mut params: Vec<String> = self_class.map(|c| format!("self: {c}")).into_iter().collect();
    for p in body.children().find(|c| c.kind() == PARAM_LIST).into_iter().flat_map(|l| l.children().filter(|c| c.kind() == PARAM).collect::<Vec<_>>()) {
        if !p.children().any(|c| c.kind() == TYPE_ANNOT) {
            return Err("an untyped parameter");
        }
        params.push(p.text().to_string().trim().to_string());
    }
    let ret = body.children().find(|c| c.kind() == TYPE_ANNOT).map(|a| a.text().to_string().trim().trim_start_matches(':').trim().to_string());
    let returns = body
        .descendants()
        .filter(|r| r.kind() == RETURN_STAT && r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body))
        .any(|r| r.children().any(|c| c.kind() == EXPR_LIST && c.children().next().is_some()));
    if ret.is_none() && returns {
        return Err("a function without its return type");
    }
    let sig = format!("fun{gens}({}){}", params.join(", "), ret.as_ref().map(|r| format!(": {r}")).unwrap_or_default());
    if sig.contains('\n') {
        return Err("a signature over several lines");
    }
    let several = ret.is_some_and(|r| {
        let mut depth = 0;
        r.chars().any(|c| {
            match c {
                '(' | '{' | '[' | '<' => depth += 1,
                ')' | '}' | ']' | '>' => depth -= 1,
                ',' if depth == 0 => return true,
                _ => {}
            }
            false
        })
    });
    Ok(if several { format!("({sig})") } else { sig })
}

/// The type a value written on a class table gives its member, from what the
/// code writes: a cast, a function's signature (written there or a local
/// function named), a typed local, a literal (`integer`, `number`, `string`,
/// `boolean`).
fn value_type(u: &Unit, v: &SyntaxNode) -> Result<String, &'static str> {
    const NO: &str = "a value it cannot type";
    match v.kind() {
        CAST_EXPR => {
            let t = v.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.first_child()).map(|t| t.text().to_string()).ok_or(NO)?;
            if t.trim() == "const" { Err(NO) } else { Ok(t.trim().to_string()) }
        }
        FUNCTION_EXPR => fun_text(&v.children().find(|c| c.kind() == FUNC_BODY).ok_or(NO)?, None),
        LITERAL_EXPR => {
            let tok = v.first_token().ok_or(NO)?;
            Ok(match tok.kind() {
                STRING | LONG_STRING => "string",
                TRUE_KW | FALSE_KW => "boolean",
                // Only with a write of another type (an optional member).
                NIL_KW => "nil",
                NUMBER => {
                    let n = tok.text().to_ascii_lowercase();
                    let hex = n.starts_with("0x");
                    if n.contains('.') || (!hex && n.contains('e')) || (hex && n.contains('p')) { "number" } else { "integer" }
                }
                _ => return Err(NO),
            }
            .to_string())
        }
        NAME_EXPR => {
            let tok = v.first_token().ok_or(NO)?;
            let Some(crate::Target::Decl(d)) = crate::api::name_target(&u.names, tok.text_range()) else { return Err(NO) };
            let decl = &u.names.decls[d];
            let root = u.parse.syntax();
            // A parameter: its `: T` (`?: T` is `T?`).
            if decl.kind == crate::DeclKind::Param {
                let annot = crate::util::token_at(&root, decl.range.start())
                    .and_then(|t| t.parent())
                    .filter(|p| p.kind() == PARAM)
                    .and_then(|p| p.children().find(|c| c.kind() == TYPE_ANNOT))
                    .ok_or(NO)?;
                let text = annot.text().to_string();
                let optional = text.trim_start().starts_with('?');
                let ty = text.trim().trim_start_matches('?').trim().trim_start_matches(':').trim().to_string();
                return Ok(match (optional, crate::luacats::parse_type(&ty)) {
                    (false, _) => ty,
                    (true, Some(DocType::Union(_) | DocType::Fun(_))) => format!("({ty})?"),
                    (true, _) => format!("{ty}?"),
                });
            }
            let stat = root.covering_element(decl.owner).into_node().ok_or(NO)?;
            let stat = stat.ancestors().find(|a| a.text_range() == decl.owner).ok_or(NO)?;
            match stat.kind() {
                LOCAL_FUNCTION_STAT => fun_text(&stat.children().find(|c| c.kind() == FUNC_BODY).ok_or(NO)?, None),
                LOCAL_STAT => {
                    let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
                    let i = names.iter().position(|n| n.text_range().contains_range(decl.range)).ok_or(NO)?;
                    if let Some(a) = names[i].children().find(|c| c.kind() == TYPE_ANNOT) {
                        return Ok(a.text().to_string().trim().trim_start_matches(':').trim().to_string());
                    }
                    let init = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i)).ok_or(NO)?;
                    // Its value read as above, one step.
                    if init.kind() == NAME_EXPR { Err(NO) } else { value_type(u, &init) }
                }
                _ => Err(NO),
            }
        }
        _ => Err(NO),
    }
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

    /// A file's result: (text, tags converted, classes kept with why).
    type Classes = Option<(String, usize, Vec<(String, &'static str)>)>;

    fn classes(files: &[(&str, &str)]) -> Vec<Classes> {
        let sources: Vec<ClassSource> = files.iter().map(|(k, t)| ClassSource { key: k.trim_end_matches(".tlua").trim_end_matches(".lua"), text: t, tlua: k.ends_with(".tlua") }).collect();
        migrate_classes(&sources).into_iter().map(|r| r.unwrap_or_else(|e| panic!("{e:?}")).map(|m| (m.text, m.converted, m.kept))).collect()
    }

    /// A class on a table becomes an interface the table is cast to: the
    /// values written on the table (in order), its `---@field`s, then the
    /// functions written on it in every file of the resource.
    #[test]
    fn tlua_class_table_becomes_an_interface() {
        let shop = "---Shop of items.\n---@class Shop\n---@field id integer the shop id\nlocal Shop = {}\n\nShop.MAX = 20\nShop.list = {} as string[]\nShop.rate = 0.5\n\nfunction Shop.open(n: integer): boolean\n    return n > 0\nend\n\nfunction Shop:buy(name: string): boolean, string?\n    return true\nend\n";
        let got = classes(&[("shop.tlua", shop)]);
        assert_eq!(
            got[0].as_ref().map(|(t, c, k)| (t.as_str(), *c, k.len())),
            Some((
                "---Shop of items.\ninterface Shop {\n    MAX: integer\n    list: string[]\n    rate: number\n    ---the shop id\n    id: integer\n    open: fun(n: integer): boolean\n    buy: (fun(self: Shop, name: string): boolean, string?)\n}\nlocal Shop = {} as Shop\n\nShop.MAX = 20\nShop.list = {} as string[]\nShop.rate = 0.5\n\nfunction Shop.open(n: integer): boolean\n    return n > 0\nend\n\nfunction Shop:buy(name: string): boolean, string?\n    return true\nend\n",
                2,
                0
            ))
        );
    }

    /// A global class table and an exported one gather the functions other
    /// files write on them (by name for a global, through `import { T }` for
    /// an export); an ox_lib `Class('C', Parent)` child does not declare
    /// again what its parent has.
    #[test]
    fn tlua_class_table_written_in_other_files() {
        let base = "---@class Mgr : OxClass\nMgr = Class('Mgr')\nlocal function size(): integer return 1 end\nMgr.size = size\nfunction Mgr:constructor(n: integer) end\n---@class Kid : Mgr\nlocal Kid = Class('Kid', Mgr)\nfunction Kid:constructor(n: integer) end\nfunction Kid:extra(): string return 'x' end\n---@class Box\nexport local Box = {}\n";
        let more = "import { Box } from './base'\nfunction Mgr:track(key: string) end\nfunction Box.make(n: number): number return n end\n";
        let got = classes(&[("base.tlua", base), ("more.tlua", more)]);
        assert_eq!(
            got[0].as_ref().map(|(t, c, _)| (t.as_str(), *c)),
            Some((
                "interface Mgr extends OxClass {\n    size: fun(): integer\n    constructor: fun(self: Mgr, n: integer)\n    track: fun(self: Mgr, key: string)\n}\nMgr = Class('Mgr') as Mgr\nlocal function size(): integer return 1 end\nMgr.size = size\nfunction Mgr:constructor(n: integer) end\ninterface Kid extends Mgr {\n    extra: fun(self: Kid): string\n}\nlocal Kid = Class('Kid', Mgr) as Kid\nfunction Kid:constructor(n: integer) end\nfunction Kid:extra(): string return 'x' end\ninterface Box {\n    make: fun(n: number): number\n}\nexport local Box = {} as Box\n",
                3
            ))
        );
        assert!(got[1].is_none());
    }

    /// A class the conversion cannot finish stays a `---@class`, counted with
    /// why: a function with an untyped parameter or no return type, a value
    /// it cannot type, a write it cannot read (`T[k] =`, `T.a.b =` of a field
    /// it lacks), the same function twice, a write from a `.lua` file, a
    /// table built with fields.
    #[test]
    fn tlua_class_table_kept_paths() {
        for (src, why) in [
            ("---@class A\nlocal A = {}\nfunction A.f(x) end\n", "an untyped parameter"),
            ("---@class A\nlocal A = {}\nfunction A.f(): integer return 1 end\nfunction A.g() return 1 end\n", "a function without its return type"),
            ("---@class A\nlocal A = {}\nA.x = tostring(1)\n", "a value it cannot type"),
            ("---@class A\nlocal A = {}\nA[1] = true\n", "a write by index"),
            ("---@class A\nlocal A = {}\nA.a.b = 1\n", "a write into a member it lacks"),
            ("---@class A\nlocal A = {}\nfunction A.f() end\nfunction A.f() end\n", "a function written twice"),
            ("---@class A\nlocal A = { n = 1 }\n", "a table built with fields"),
        ] {
            let got = classes(&[("a.tlua", src)]);
            assert_eq!(got[0].as_ref().map(|(t, c, k)| (t.as_str(), *c, k.clone())), Some((src, 0, vec![("A".to_string(), why)])), "{src}");
        }
        // `self.x = v` in a method: a member of the instance, typed as a
        // value written on the table; one it cannot type keeps the class.
        let got = classes(&[("a.tlua", "---@class A\n---@field n integer\nlocal A = {}\nfunction A:init()\n    self.n = 1\n    self.count = 0\nend\n")]);
        assert_eq!(
            got[0].as_ref().map(|(t, c, _)| (t.as_str(), *c)),
            Some(("interface A {\n    count: integer\n    n: integer\n    init: fun(self: A)\n}\nlocal A = {} as A\nfunction A:init()\n    self.n = 1\n    self.count = 0\nend\n", 2))
        );
        let src = "---@class A\nlocal A = {}\nfunction A:init()\n    self.items = {}\nend\n";
        let got = classes(&[("a.tlua", src)]);
        assert_eq!(got[0].as_ref().map(|(_, c, k)| (*c, k.clone())), Some((0, vec![("A".to_string(), "a value it cannot type")])));
        // Every write of a value types it: `integer` and `number` give
        // `number`, a `nil` makes it optional, other types differing keep it.
        let got = classes(&[("a.tlua", "---@class A\nlocal A = {}\nA.rate = 0\nA.target = 1 as integer\nfunction A:set(p: number)\n    self.rate = 0.5\n    self.target = nil\nend\n")]);
        assert_eq!(
            got[0].as_ref().map(|(t, _, _)| t.lines().take(5).collect::<Vec<_>>().join("\n")),
            Some("interface A {\n    rate: number\n    target?: integer\n    set: fun(self: A, p: number)\n}".to_string())
        );
        // A parameter's type types it; `T?` and `nil` give one optional `T`.
        // A function returning `T?` is not an optional member.
        let got = classes(&[(
            "a.tlua",
            "---@class A\nlocal A = {}\nA.count = 0\nA.name = nil\nlocal function find(): string? return nil end\nA.find = find\nA.wait = nil\nA.late = nil\nfunction A:set(n: integer, s?: string, w: async fun(): string?, l?: fun(): integer)\n    self.count = n\n    self.name = s\n    self.wait = w\n    self.late = l\nend\n",
        )]);
        assert_eq!(
            got[0].as_ref().map(|(t, _, _)| t.lines().take(7).collect::<Vec<_>>().join("\n")),
            Some("interface A {\n    count: integer\n    name?: string\n    find: fun(): string?\n    wait?: async fun(): string?\n    late?: (fun(): integer)\n    set: fun(self: A, n: integer, s?: string, w: async fun(): string?, l?: fun(): integer)".to_string())
        );
        let src = "---@class A\nlocal A = {}\nA.x = 1\nA.x = 'one'\n";
        assert_eq!(classes(&[("a.tlua", src)])[0].as_ref().map(|(_, c, k)| (*c, k.clone())), Some((0, vec![("A".to_string(), "values of different types")])));
        // A `fun` field nothing writes on the table is set on instances: it
        // would be a missing member of the class table.
        let src = "---@class A\n---@field onDone fun()\nlocal A = {}\n";
        assert_eq!(classes(&[("a.tlua", src)])[0].as_ref().map(|(_, c, k)| (*c, k.clone())), Some((0, vec![("A".to_string(), "a function field set on instances")])));
        // A file of the resource it cannot read may write on the table.
        let got = classes(&[("a.tlua", "---@class G\nG = {}\n"), ("b.tlua", "function G:f( end\n")]);
        assert_eq!(got[0].as_ref().map(|(_, c, k)| (*c, k.clone())), Some((0, vec![("G".to_string(), "a file of the resource it cannot read")])));
        let got = classes(&[("a.tlua", "---@class G\nG = {}\n"), ("b.lua", "function G.f() end\n")]);
        assert_eq!(got[0].as_ref().map(|(_, c, k)| (*c, k.clone())), Some((0, vec![("G".to_string(), "a write from a .lua file")])));
    }
}
