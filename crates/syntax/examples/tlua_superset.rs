//! `.tlua` is a superset of CfxLua (`docs/TLUA.md`): every `.lua` of the folders,
//! read as `.tlua`, gives the same tree and errors as read as `.lua`, and builds to
//! itself. Then the build at scale: `: any` written after every local and
//! parameter name and every parameter list of a file without errors must parse
//! as `.tlua` without errors and build back to the file.
//! `cargo run --release -p cfx-lua-syntax --example tlua_superset -- <folder>...`

use cfx_lua_syntax::SyntaxKind::{LOCAL_NAME, PARAM, PARAM_LIST};
use std::path::{Path, PathBuf};

/// The file with `: any` after each local name, parameter and parameter list, and
/// what its build must give: the file itself, plus the space written after a
/// `: any` that a name follows directly (minified `function()body`).
fn typed(text: &str, parse: &cfx_lua_syntax::Parse) -> (String, String) {
    let mut at: Vec<usize> = parse
        .syntax()
        .descendants()
        .filter(|n| matches!(n.kind(), LOCAL_NAME | PARAM | PARAM_LIST))
        .map(|n| usize::from(n.text_range().end()))
        .collect();
    at.sort_unstable();
    let mut out = String::with_capacity(text.len() + at.len() * 5);
    let mut expected = String::with_capacity(text.len());
    let mut from = 0;
    for a in at {
        out.push_str(&text[from..a]);
        expected.push_str(&text[from..a]);
        out.push_str(": any");
        if text[a..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            out.push(' ');
            expected.push(' ');
        }
        from = a;
    }
    out.push_str(&text[from..]);
    expected.push_str(&text[from..]);
    (out, expected)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !matches!(entry.file_name().to_str(), Some("node_modules" | ".git" | "stream")) {
                collect(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "lua") {
            out.push(path);
        }
    }
}

fn main() {
    let mut files = Vec::new();
    for dir in std::env::args().skip(1) {
        collect(Path::new(&dir), &mut files);
    }
    let (mut read, mut differ, mut typed_files, mut annotations) = (0usize, 0usize, 0usize, 0usize);
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else { continue };
        if bytes.starts_with(b"FXAP") {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        read += 1;
        let (lua, tlua) = (cfx_lua_syntax::parse(&text), cfx_lua_syntax::parse_tlua(&text));
        let why = if lua.green() != tlua.green() {
            "tree"
        } else if lua.errors() != tlua.errors() || lua.errors_in(cfx_lua_syntax::LuaVersion::Lua55) != tlua.errors_in(cfx_lua_syntax::LuaVersion::Lua55) {
            "errors"
        } else if cfx_lua_syntax::erase(&tlua) != *text {
            "build"
        } else if lua.errors().is_empty() && lua.errors_in(cfx_lua_syntax::LuaVersion::Lua55).is_empty() {
            let (t, expected) = typed(&text, &lua);
            let p = cfx_lua_syntax::parse_tlua(&t);
            typed_files += 1;
            annotations += t.matches(": any").count() - text.matches(": any").count();
            if !p.errors().is_empty() {
                "typed: errors"
            } else if cfx_lua_syntax::erase(&p) != expected {
                "typed: build"
            } else {
                continue;
            }
        } else {
            continue;
        };
        differ += 1;
        println!("{why}: {}", path.display());
    }
    println!("{read} files, {typed_files} typed with {annotations} annotations, {differ} differences");
}
