//! The `.tlua` engine gate (`docs/TLUA.md`, T2): every error-free `.lua` under a
//! folder (not a manifest) gets a `.tlua` next to it with `: any` after each
//! local and parameter name and `: ...` (any number of values) after each
//! parameter list; the `.lua` stays, as a build would leave it. Run
//! `check` on a copy of a corpus before and after: the diagnostics must match
//! but for what `any` silences. It writes into the folder: give it a copy.
//! `cargo run --release -p cfx-lua-syntax --example tlua_typed_copy -- <copy>`
use cfx_lua_syntax::SyntaxKind::{LOCAL_NAME, PARAM, PARAM_LIST};
use std::path::Path;
fn go(dir: &Path, n: &mut usize) {
    let Ok(es) = std::fs::read_dir(dir) else { return };
    for e in es.flatten() {
        let p = e.path();
        if p.is_dir() { go(&p, n); continue; }
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !name.ends_with(".lua") || name == "fxmanifest.lua" || name == "__resource.lua" { continue; }
        // Built from a `.tlua` already: that one stays.
        if p.with_extension("tlua").exists() { continue; }
        let Ok(b) = std::fs::read(&p) else { continue };
        if b.starts_with(b"FXAP") { continue; }
        let Ok(text) = String::from_utf8(b) else { continue };
        let lua = cfx_lua_syntax::parse(&text);
        if !lua.errors().is_empty() { continue; }
        let mut at: Vec<(usize, &str)> = lua.syntax().descendants().filter(|n| matches!(n.kind(), LOCAL_NAME | PARAM | PARAM_LIST)).map(|n| (usize::from(n.text_range().end()), if n.kind() == PARAM_LIST { ": ..." } else { ": any" })).collect();
        at.sort_unstable();
        let mut out = String::new(); let mut from = 0;
        for (a, ty) in at { out.push_str(&text[from..a]); out.push_str(ty); if text[a..].starts_with(|c: char| c.is_alphanumeric() || c == '_') { out.push(' '); } from = a; }
        out.push_str(&text[from..]);
        std::fs::write(p.with_extension("tlua"), out).unwrap();
        *n += 1;
    }
}
fn main() { let mut n = 0; go(Path::new(&std::env::args().nth(1).unwrap()), &mut n); println!("{n} files typed"); }
