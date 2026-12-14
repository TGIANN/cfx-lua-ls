//! CfxLua formatter: a port of EmmyLuaCodeStyle (the formatter inside
//! lua-language-server), with its options and output.
//!
//! It builds EmmyLuaCodeStyle's own tree (`tree`) rather than reusing ours: its
//! analyzers depend on that tree's exact shape and comment placement.

pub mod editorconfig;
mod format;
pub mod style;
mod tlua;
mod tree;

pub use editorconfig::EditorConfig;
pub use format::StyleDiagnostic;
pub use style::Style;

/// The whole file formatted, or `None` when it must be left alone: an escrow file,
/// a file with syntax errors, or one their grammar does not cover.
pub fn format(text: &str, style: &Style) -> Option<String> {
    if text.starts_with("FXAP") {
        return None;
    }
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    };
    if !cfx_lua_syntax::parse(body).errors_in(cfx_lua_syntax::LuaVersion::Lua55).is_empty() {
        return None;
    }
    let tree = tree::Tree::new(body)?;
    let out = format::Fmt::new(&tree, style).run();
    Some(format!("{bom}{out}"))
}

/// Lines `start_line..=end_line` (0-based) formatted: the new text and the lines it
/// replaces, from the start of the first to the end of the last with its line
/// break. The range grows to whole tokens. `None` when the file must be left alone
/// (as for [`format`]), the lines touch a `---@format disable` region, or they hold
/// no token.
pub fn format_range(text: &str, style: &Style, start_line: usize, end_line: usize) -> Option<RangeEdit> {
    if text.starts_with("FXAP") {
        return None;
    }
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    };
    if !cfx_lua_syntax::parse(body).errors_in(cfx_lua_syntax::LuaVersion::Lua55).is_empty() {
        return None;
    }
    let tree = tree::Tree::new(body)?;
    // A token that ends in the range but starts above it (a long string) grows
    // the range up to its first line, yet the text then starts at that token:
    // the line's code before it would be lost (EmmyLuaCodeStyle does so). Run
    // again from the grown first line until it stays.
    let mut asked = start_line;
    let (mut text, start_line, end_line) = loop {
        let (text, s, e) = format::Fmt::new(&tree, style).run_range(asked, end_line)?;
        if s >= asked {
            break (text, s, e);
        }
        asked = s;
    };
    // The edit starts at column 0: keep a BOM on the first line.
    if start_line == 0 {
        text.insert_str(0, bom);
    }
    Some(RangeEdit { text, start_line, end_line })
}

/// `codestyle-check`: where the text differs from what [`format`] would write,
/// as EmmyLuaCodeStyle's `CodeStyleChecker` reports it (indentation, spaces,
/// quotes, semicolons, parentheses, the final line break). Empty when the file
/// must be left alone (as for [`format`]).
pub fn diagnose(text: &str, style: &Style) -> Vec<StyleDiagnostic> {
    if text.starts_with("FXAP") {
        return Vec::new();
    }
    let bom = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let body = &text[bom..];
    if !cfx_lua_syntax::parse(body).errors_in(cfx_lua_syntax::LuaVersion::Lua55).is_empty() {
        return Vec::new();
    }
    let Some(tree) = tree::Tree::new(body) else { return Vec::new() };
    let mut out = format::Fmt::new(&tree, style).diagnose();
    for d in &mut out {
        d.start += bom;
    }
    out
}

/// A `.tlua` file formatted (docs/TLUA.md, T6): its Lua as [`format`] writes
/// it, its type syntax as written. `None` as for [`format`], and when the
/// result would not build to the same Lua.
pub fn format_tlua(text: &str, style: &Style) -> Option<String> {
    if text.starts_with("FXAP") {
        return None;
    }
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    };
    let m = tlua::mask(body)?;
    let out = tlua::unmask(&format(&m.text, style)?, &m, None)?;
    tlua::same_build(body, &out).then(|| format!("{bom}{out}"))
}

/// [`format_range`] for a `.tlua` file: the placeholders of its type syntax
/// keep its line breaks, so the lines are the source's.
pub fn format_range_tlua(text: &str, style: &Style, start_line: usize, end_line: usize) -> Option<RangeEdit> {
    if text.starts_with("FXAP") {
        return None;
    }
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    };
    let m = tlua::mask(body)?;
    let edit = format_range(&m.text, style, start_line, end_line)?;
    let new = tlua::unmask(edit.text.strip_prefix('\u{feff}').unwrap_or(&edit.text), &m, Some(*line_starts(&m.text).get(edit.start_line)?))?;
    // The whole file with the edit, checked as `format_tlua` checks.
    let line_starts = line_starts(body);
    let a = *line_starts.get(edit.start_line)?;
    let b = line_starts.get(edit.end_line + 1).copied().unwrap_or(body.len());
    let whole = format!("{}{new}{}", &body[..a], &body[b..]);
    if !tlua::same_build(body, &whole) {
        return None;
    }
    let text = if edit.start_line == 0 { format!("{bom}{new}") } else { new };
    Some(RangeEdit { text, start_line: edit.start_line, end_line: edit.end_line })
}

/// The type syntax of a `.tlua` text, as written (spaces aside): what a change
/// to its Lua must leave as it is.
pub fn tlua_types(text: &str) -> Vec<String> {
    tlua::types(text)
}

/// Where each line starts, the line breaks counted as LSP counts them (and the
/// formatter): `\r\n`, `\n` and a lone `\r`.
pub fn line_starts(text: &str) -> Vec<usize> {
    let b = text.as_bytes();
    let mut out = vec![0];
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' || (c == b'\r' && b.get(i + 1) != Some(&b'\n')) {
            out.push(i + 1);
        }
    }
    out
}

/// [`diagnose`] for a `.tlua` file: the Lua's style, at the source's offsets.
pub fn diagnose_tlua(text: &str, style: &Style) -> Vec<StyleDiagnostic> {
    if text.starts_with("FXAP") {
        return Vec::new();
    }
    let bom = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let Some(m) = tlua::mask(&text[bom..]) else { return Vec::new() };
    let mut out = diagnose(&m.text, style);
    out.retain(|d| !m.moot(d.start, d.len));
    for d in &mut out {
        let start = m.source_offset(d.start);
        let end = m.source_offset(d.start + d.len).max(start);
        d.start = start + bom;
        d.len = end - start;
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEdit {
    pub text: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(text: &str) -> Option<String> {
        format(text, &Style::default())
    }

    #[test]
    fn line_ends_follow_the_file() {
        assert_eq!(fmt("local  a=1\r\nlocal b =2\r\n").unwrap(), "local a = 1\r\nlocal b = 2\r\n");
        assert_eq!(fmt("local  a=1\nlocal b =2\n").unwrap(), "local a = 1\nlocal b = 2\n");
        // Mixed or none: LF, as C++.
        assert_eq!(fmt("local a=1\r\nlocal b=2\n").unwrap(), "local a = 1\nlocal b = 2\n");
        assert_eq!(fmt("local a=1").unwrap(), "local a = 1\n");
    }

    #[test]
    fn final_newline() {
        assert_eq!(fmt("local a = 1\n\n\n").unwrap(), "local a = 1\n");
        let style = Style { insert_final_newline: false, ..Style::default() };
        assert_eq!(format("local a = 1\n\n", &style).unwrap(), "local a = 1");
    }

    #[test]
    fn lua55_statements() {
        let src = "global x,y=1,2\nglobal <const>   *\nglobal function   f(a) return a end\nlocal <const>   a,b=1,2\nlocal function g(...args) return args end\nlocal global = 1\nt.global=global*2\n";
        let out = "global x, y = 1, 2\nglobal <const> *\nglobal function f(a) return a end\nlocal <const> a, b = 1, 2\nlocal function g(...args) return args end\nlocal global = 1\nt.global = global * 2\n";
        assert_eq!(fmt(src).unwrap(), out);
        // A postfix attribute at a line end keeps the line as it is.
        assert_eq!(fmt("local x <close> = f()\ng()\n").unwrap(), "local x <close> = f()\ng()\n");
        assert_eq!(fmt("local x <const>\ny = 1\n").unwrap(), "local x <const>\ny = 1\n");
    }

    #[test]
    fn bom_is_kept() {
        assert_eq!(fmt("\u{feff}local  a=1\n").unwrap(), "\u{feff}local a = 1\n");
    }

    #[test]
    fn escrow_and_broken_files_are_left_alone() {
        assert_eq!(fmt("FXAP\u{1}\u{2}"), None);
        assert_eq!(fmt("local a = (\n"), None);
    }

    #[test]
    fn long_strings_keep_trailing_spaces() {
        assert_eq!(fmt("local s = [[a  \nb]]\n").unwrap(), "local s = [[a  \nb]]\n");
        // A comment has no value to keep: its trailing spaces go.
        assert_eq!(fmt("--[[a  \nb]]\nlocal x = 1\n").unwrap(), "--[[a\nb]]\nlocal x = 1\n");
    }

    #[test]
    fn tlua_keeps_its_types() {
        let f = |s: &str| format_tlua(s, &Style::default());
        assert_eq!(f("local  x:integer=1\nlocal function g( a :string , b?: T ):boolean return a==b end\n").unwrap(), "local x:integer = 1\nlocal function g(a:string, b?: T):boolean return a == b end\n");
        assert_eq!(f("local y=v as  string\nfunction id<T>(x: T): T return x end\n").unwrap(), "local y = v as  string\nfunction id<T>(x: T): T return x end\n");
        // Type statements and modules as written, the Lua around them formatted.
        let src = "import { a } from './m'\ninterface Shop {\n    id:  integer\n}\nexport  function  buy(s: Shop)  return a(s)  end\n";
        assert_eq!(f(src).unwrap(), "import { a } from './m'\ninterface Shop {\n    id:  integer\n}\nexport function buy(s: Shop) return a(s) end\n");
        // `x!` stays on its value.
        assert_eq!(f("local  n=find()!:upper( )..t.a!.b\n").unwrap(), "local n = find()!:upper() .. t.a!.b\n");
        // A type statement a `(` follows: left alone.
        assert_eq!(f("f()\ntype X = Y\n(g)()\n"), None);
        // Idempotent.
        let once = f(src).unwrap();
        assert_eq!(f(&once).unwrap(), once);
        // A range: the lines are the source's.
        let r = format_range_tlua("local a: T=1\nlocal  b: {\n  x: U\n}=2\nlocal  c=3\n", &Style::default(), 4, 4).unwrap();
        assert_eq!((r.text.as_str(), r.start_line, r.end_line), ("local c = 3\n", 4, 4));
        let r = format_range_tlua("export function a() end\nexport  function  b( x: T )  end\n", &Style::default(), 1, 1).unwrap();
        assert_eq!(r.text, "export function b(x: T) end\n");
        // Style diagnostics at the source's offsets.
        let src = "local x: integer=1\n";
        let d = diagnose_tlua(src, &Style::default());
        assert!(d.iter().all(|d| &src[d.start..d.start + d.len] != ": integer"), "{d:?}");
        assert!(!d.is_empty());
    }

    #[test]
    fn a_range_grown_up_keeps_the_line() {
        // Line 1 is asked; the long string ending there starts on line 0.
        let src = "local s = f([[a\nb]])\nlocal  x=1\n";
        let r = format_range(src, &Style::default(), 1, 1).unwrap();
        assert_eq!((r.start_line, r.text.as_str()), (0, "local s = f([[a\nb]])\n"));
    }

    #[test]
    fn tlua_edges() {
        let style = Style::default();
        let f = |s: &str| format_tlua(s, &style);
        // CRLF stays CRLF through a type that spans lines.
        let src = "interface Shop {\r\n    id: integer\r\n}\r\nlocal  a=1\r\n";
        assert_eq!(f(src).unwrap(), "interface Shop {\r\n    id: integer\r\n}\r\nlocal a = 1\r\n");
        // What it writes has no style diagnostic.
        for src in [
            "local  x:integer=1\nlocal function g( a :string , b?: T ):boolean return a==b end\n",
            "function id<T>(x: T): T return x end\nlocal y = id<number>\n",
            "local t = { a = 1 } as Shop\nlocal n = #(t as any)\n",
        ] {
            let Some(out) = f(src) else { continue };
            assert_eq!(diagnose_tlua(&out, &style), Vec::new(), "{out}");
        }
        // A cast that ends a statement, a `(` next: left alone.
        assert_eq!(f("local a = v as T\n(g)(x)\n"), None);
        // Aligned as with the types there.
        assert_eq!(f("local a: integer   = 1\nlocal bbbb: T      = 2\nlocal c            = 3\n").unwrap(), "local a: integer = 1\nlocal bbbb: T    = 2\nlocal c          = 3\n");
        assert_eq!(f("local a     = 1 -- one\nlocal b: T  = 2 -- two\n").unwrap(), "local a    = 1  -- one\nlocal b: T = 2  -- two\n");
        // A trailing comment after a typed statement keeps its place.
        assert_eq!(f("local a: integer = 1 -- one\nlocal b = 2\n").unwrap(), "local a: integer = 1 -- one\nlocal b = 2\n");
    }

    #[test]
    fn cfx_syntax_is_formatted() {
        assert_eq!(
            fmt("local a,b in t\nx={.a,.b=2}\nc+=1\nf?.g()\n").unwrap(),
            "local a, b in t\nx = { .a, .b = 2 }\nc += 1\nf?.g()\n"
        );
    }
}
