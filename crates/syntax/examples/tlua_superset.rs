//! `.tlua` is a superset of CfxLua (`docs/TLUA.md`): every `.lua` of the folders,
//! read as `.tlua`, gives the same tree and errors as read as `.lua`, and builds to
//! itself. `cargo run --release -p cfx-lua-syntax --example tlua_superset -- <folder>...`

use std::path::{Path, PathBuf};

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
    let (mut read, mut differ) = (0usize, 0usize);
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
        } else {
            continue;
        };
        differ += 1;
        println!("{why}: {}", path.display());
    }
    println!("{read} files, {differ} read differently as .tlua");
}
