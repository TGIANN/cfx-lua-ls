//! `cfx-lua-ls migrate` (docs/TLUA.md, "Migration"): a `.lua` file's `---@`
//! comments written as the inline types of a `.tlua` file, where a form
//! exists. A tag with a description, or with no inline form (`---@class`,
//! `---@field`, an alias with `---|` members), stays a comment. The result
//! starts with `---@tlua nostrict`, so it is checked as the `.lua` file was;
//! it is given only when it parses as `.tlua` and builds to the original's
//! tokens, comments aside.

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
        _ => None,
    }
}

/// The type text to write for `ty`: the comment's own text when the inline
/// grammar reads it back as the same type (more words after it are a
/// description: `None`); with no text, the type as shown, if it reads back.
fn type_text(raw: &str, ty: &DocType) -> Option<String> {
    let raw = raw.trim();
    let t = if raw.is_empty() { luacats::view(ty) } else { raw.to_string() };
    reads_as(&t, ty).then_some(t)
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
    if t.contains("):") { format!("({t})") } else { t }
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
    migrate_with(text, true)
}

fn migrate_with(text: &str, checked: bool) -> Result<Migration, Skip> {
    let parse = cfx_lua_syntax::parse(text);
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
        // `---@alias X T` on one line: `type X = T`, wherever it stands.
        for (i, tag) in g.tags.iter().enumerate() {
            let Tag::Alias { name, generics, ty } = &tag.tag else { continue };
            let enum_members = g.tags.get(i + 1).is_some_and(|n| matches!(n.tag, Tag::AliasValue { .. }));
            let raw = after_name(text, tag);
            let raw = if generics.is_empty() { raw } else { raw.split_once('>').map_or("", |(_, r)| r) };
            match ty.as_ref().filter(|_| !enum_members && statement_level && plain(text, tag) && crate::is_name(name)).and_then(|t| type_text(raw, t)) {
                Some(t) => {
                    let gens = if generics.is_empty() { String::new() } else { format!("<{}>", generics.join(", ")) };
                    let line = &text[usize::from(line_of(text, tag.range).start())..];
                    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
                    let whole = &text[line_of(text, tag.range)];
                    let nl = &whole[whole.trim_end_matches(['\r', '\n']).len()..];
                    replace.push((line_of(text, tag.range), format!("{indent}type {name}{gens} = {t}{nl}")));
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
        // `---@type T` above `local x = ...`: `local x: T = ...`.
        let names: Vec<SyntaxNode> = if stat.kind() == LOCAL_STAT { stat.children().filter(|c| c.kind() == LOCAL_NAME).collect() } else { Vec::new() };
        for tag in &g.tags {
            match &tag.tag {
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
    // Apply: inserts at points, drops and replacements of whole lines.
    let mut edits: Vec<(TextRange, String)> = inserts.into_iter().map(|(at, s)| (TextRange::empty(at), s)).collect();
    edits.extend(drop.into_iter().map(|r| (r, String::new())));
    edits.extend(replace);
    edits.sort_by_key(|(r, _)| (r.start(), r.end()));
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let (bom, _) = if text.starts_with('\u{feff}') { ("\u{feff}", ()) } else { ("", ()) };
    let mut out = format!("{bom}---@tlua nostrict{nl}");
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
    check(text, &out)?;
    Ok(Migration { text: out, converted, kept })
}

/// `migrate` without the final check: for probing a rejected file.
pub fn migrate_unchecked(text: &str) -> String {
    migrate_with(text, false).map(|m| m.text).unwrap_or_default()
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

    #[test]
    fn crlf_and_syntax_errors() {
        let r = migrate("---@param a integer\r\nlocal function f(a) end\r\n").unwrap();
        assert_eq!(r.text, "---@tlua nostrict\r\nlocal function f(a: integer) end\r\n");
        assert_eq!(migrate("local = 1").err(), Some(Skip::SyntaxErrors));
    }
}
