//! `cfx-lua-ls build` / `cfx-lua-ls watch`: each `x.tlua` under the given paths
//! becomes `x.lua` next to it, its types deleted and its lines kept
//! (`docs/TLUA.md`). A file with a syntax error is not written. The last line of
//! the output names its source; a `x.lua` without that line was not built from
//! `x.tlua` and is never overwritten.

use cfx_lua_syntax::LuaVersion;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const SKIP_DIRS: &[&str] = &["node_modules", ".git", "stream"];

struct Options {
    paths: Vec<PathBuf>,
    version: LuaVersion,
}

fn options(args: &[String]) -> Options {
    let mut paths = Vec::new();
    let mut version = LuaVersion::Lua54;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--lua" => match it.next().map(String::as_str) {
                Some("5.4") => version = LuaVersion::Lua54,
                Some("5.5") => version = LuaVersion::Lua55,
                _ => usage(),
            },
            _ if a.starts_with("--") => usage(),
            _ => {
                if !Path::new(a).exists() {
                    eprintln!("path not found: {a}");
                    std::process::exit(2);
                }
                paths.push(PathBuf::from(a));
            }
        }
    }
    if paths.is_empty() {
        usage();
    }
    Options { paths, version }
}

fn usage() -> ! {
    eprintln!("usage: cfx-lua-ls build|watch [--lua 5.4|5.5] <file-or-folder>...");
    std::process::exit(2);
}

fn collect_tlua(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        if path.extension().is_some_and(|e| e == "tlua") {
            out.push(path.to_path_buf());
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if !SKIP_DIRS.iter().any(|s| entry.file_name() == *s) {
                collect_tlua(&p, out);
            }
        } else if ft.is_file() && p.extension().is_some_and(|e| e == "tlua") {
            out.push(p);
        }
    }
}

fn files(o: &Options) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in &o.paths {
        collect_tlua(p, &mut out);
    }
    out.sort();
    out
}

#[derive(PartialEq)]
enum Outcome {
    Built,
    Unchanged,
    Failed,
}

/// The line a build ends with.
fn marker(source: &Path) -> String {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("-- built from {name} by cfx-lua-ls")
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn build_file(path: &Path, version: LuaVersion) -> Outcome {
    let text = match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(t)) => t,
        Ok(Err(_)) => {
            eprintln!("{}: not UTF-8", path.display());
            return Outcome::Failed;
        }
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return Outcome::Failed;
        }
    };
    let parse = cfx_lua_syntax::parse_tlua(&text);
    let errors = parse.errors_in(version);
    if !errors.is_empty() {
        for e in errors {
            let (line, col) = line_col(&text, usize::from(e.range.start()));
            eprintln!("{}:{line}:{col}: error [{}] {}", path.display(), e.code, e.message);
        }
        return Outcome::Failed;
    }
    let mut out = cfx_lua_syntax::erase(&parse);
    // The build must be CfxLua: a fault of `erase` never reaches FiveM.
    if let Some(e) = cfx_lua_syntax::parse(&out).errors_in(version).first() {
        let (line, col) = line_col(&out, usize::from(e.range.start()));
        eprintln!("{}:{line}:{col}: the build is not valid CfxLua ([{}] {}); please report this file", path.display(), e.code, e.message);
        return Outcome::Failed;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if !(out.is_empty() || out.ends_with(['\n', '\r'])) {
        out.push_str(nl);
    }
    let mark = marker(path);
    out.push_str(&mark);
    out.push_str(nl);
    let target = path.with_extension("lua");
    if let Ok(old) = std::fs::read(&target) {
        let old = String::from_utf8_lossy(&old);
        if old.trim_end().lines().last() != Some(mark.as_str()) {
            eprintln!(
                "{}: not built from {} (its last line is not `{mark}`); move it away to build",
                target.display(),
                path.display()
            );
            return Outcome::Failed;
        }
        if old == out {
            return Outcome::Unchanged;
        }
    }
    match std::fs::write(&target, out) {
        Ok(()) => Outcome::Built,
        Err(e) => {
            eprintln!("{}: {e}", target.display());
            Outcome::Failed
        }
    }
}

pub(crate) fn build_cmd(args: &[String]) {
    let o = options(args);
    let (mut built, mut unchanged, mut failed) = (0, 0, 0);
    for path in files(&o) {
        match build_file(&path, o.version) {
            Outcome::Built => built += 1,
            Outcome::Unchanged => unchanged += 1,
            Outcome::Failed => failed += 1,
        }
    }
    println!("{built} built, {unchanged} unchanged, {failed} failed");
    if failed > 0 {
        std::process::exit(1);
    }
}

/// Builds everything, then each `.tlua` again when its modification time
/// changes. Runs until stopped (Ctrl+C).
pub(crate) fn watch_cmd(args: &[String]) {
    let o = options(args);
    let mut seen: HashMap<PathBuf, SystemTime> = HashMap::new();
    let mut first = true;
    loop {
        let mut current = HashMap::new();
        for path in files(&o) {
            let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else { continue };
            if seen.get(&path) != Some(&modified) {
                match build_file(&path, o.version) {
                    Outcome::Built => println!("built {}", path.with_extension("lua").display()),
                    Outcome::Unchanged if !first => println!("unchanged {}", path.with_extension("lua").display()),
                    _ => {}
                }
            }
            current.insert(path, modified);
        }
        if first {
            println!("watching {} .tlua files (Ctrl+C to stop)", current.len());
            first = false;
        }
        seen = current;
        std::thread::sleep(Duration::from_millis(300));
    }
}
