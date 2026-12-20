//! `cfx-lua-ls migrate [--dry-run] [--tlua] <file-or-folder>...`: each `.lua`
//! file's `---@` comments written as inline types in a `.tlua` next to it, and
//! the `.lua` rewritten as that file's build (docs/TLUA.md, "Migration").
//! With `--tlua`, only `.tlua` files, their remaining tags written inline in
//! place and their `---@class` tables written as interfaces.

use crate::build_cmd::{collect, marker};
use cfx_lua_ide::tlua_migrate::{ClassSource, Skip, migrate, migrate_classes, migrate_tlua};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn usage() -> ! {
    eprintln!("usage: cfx-lua-ls migrate [--dry-run] [--tlua] <file-or-folder>...");
    std::process::exit(2);
}

/// Not a file to migrate: a manifest, an escrow file, a file a `.tlua` is
/// built to, one that already has its `.tlua`.
/// A file `migrate` leaves alone: a manifest or an escrowed file (never
/// parsed), and for a `.lua` one a `.tlua` source sits next to or that
/// cfx-lua-ls built.
fn skipped(path: &Path, text: &str, tlua: bool) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name == "fxmanifest.lua"
        || name == "__resource.lua"
        || text.starts_with("FXAP")
        || (!tlua
            && (path.with_extension("tlua").exists()
                || text.trim_end().lines().last().is_some_and(|l| l.starts_with("-- built from ") && l.ends_with(" by cfx-lua-ls"))))
}

pub(crate) fn migrate_cmd(args: &[String]) {
    let dry = args.iter().any(|a| a == "--dry-run");
    let finish = args.iter().any(|a| a == "--tlua");
    let paths: Vec<&String> = args.iter().filter(|a| *a != "--dry-run" && *a != "--tlua").collect();
    if paths.is_empty() || paths.iter().any(|p| p.starts_with("--")) {
        usage();
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for p in paths {
        collect(Path::new(p), if finish { &["tlua"] } else { &["lua"] }, &mut files);
    }
    let (mut migrated, mut converted, mut kept, mut untyped, mut syntax, mut unsafe_) = (0, 0, 0, 0, 0, 0);
    if finish {
        let c = finish_tlua(&files, dry);
        (migrated, converted, kept, syntax, unsafe_) = (c.0, c.1, c.2, c.3, c.4);
    }
    for path in files.into_iter().filter(|_| !finish) {
        let Ok(Ok(text)) = std::fs::read(&path).map(String::from_utf8) else { continue };
        let tlua = path.extension().is_some_and(|e| e == "tlua");
        if skipped(&path, &text, tlua) {
            continue;
        }
        match migrate(&text) {
            Ok(m) if m.converted == 0 => {
                untyped += 1;
                kept += m.kept;
            }
            Ok(m) => {
                migrated += 1;
                converted += m.converted;
                kept += m.kept;
                if !dry {
                    let tlua = path.with_extension("tlua");
                    let nl = if m.text.contains("\r\n") { "\r\n" } else { "\n" };
                    let mut built = cfx_lua_syntax::erase(&cfx_lua_syntax::parse_tlua(&m.text));
                    if !(built.is_empty() || built.ends_with(['\n', '\r'])) {
                        built.push_str(nl);
                    }
                    built.push_str(&marker(&tlua));
                    built.push_str(nl);
                    if let Err(e) = std::fs::write(&tlua, &m.text).and_then(|_| std::fs::write(&path, built)) {
                        eprintln!("{}: {e}", path.display());
                    }
                }
            }
            Err(Skip::SyntaxErrors) => syntax += 1,
            Err(Skip::Unsafe(why)) => {
                unsafe_ += 1;
                eprintln!("{}: not migrated ({why}); please report this file", path.display());
            }
        }
    }
    let verb = if dry { "would migrate" } else { "migrated" };
    println!(
        "{verb} {migrated} files ({converted} tags written inline, {kept} kept as comments); {untyped} with no tag to move; skipped {syntax} with syntax errors, {unsafe_} unsafe"
    );
    if unsafe_ > 0 {
        std::process::exit(1);
    }
}

/// The folder of the resource a file is in (the nearest one with a
/// manifest), else the file's own folder.
fn resource_root(path: &Path) -> PathBuf {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.join("fxmanifest.lua").is_file() || d.join("__resource.lua").is_file() {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// `migrate --tlua`: each file's tags written inline, then the `---@class`
/// tables of each resource written as interfaces (`migrate_classes`, which
/// reads every `.tlua` and hand-written `.lua` file of the resource for what
/// is written on them). (migrated, converted, kept, syntax errors, unsafe).
fn finish_tlua(files: &[PathBuf], dry: bool) -> (usize, usize, usize, usize, usize) {
    let (mut migrated, mut converted, mut kept, mut syntax, mut unsafe_) = (0, 0, 0, 0, 0);
    // The files asked for: (original, text after the tags, tags kept).
    let mut asked: BTreeMap<PathBuf, (String, String, usize)> = BTreeMap::new();
    for path in files {
        let Ok(Ok(text)) = std::fs::read(path).map(String::from_utf8) else { continue };
        if skipped(path, &text, true) {
            continue;
        }
        match migrate_tlua(&text) {
            Ok(m) => {
                converted += m.converted;
                kept += m.kept;
                asked.insert(path.clone(), (text, m.text, m.kept));
            }
            Err(Skip::SyntaxErrors) => syntax += 1,
            Err(Skip::Unsafe(why)) => {
                unsafe_ += 1;
                eprintln!("{}: not migrated ({why}); please report this file", path.display());
            }
        }
    }
    let mut roots: BTreeMap<PathBuf, ()> = BTreeMap::new();
    for p in asked.keys() {
        roots.insert(resource_root(p), ());
    }
    for root in roots.keys() {
        // Every `.tlua` file of the resource and its hand-written `.lua` ones.
        let mut paths = Vec::new();
        collect(root, &["tlua", "lua"], &mut paths);
        paths.sort();
        let mut texts: Vec<(PathBuf, String, String, bool)> = Vec::new();
        for p in paths {
            let tlua = p.extension().is_some_and(|e| e == "tlua");
            let text = match asked.get(&p) {
                Some((_, t, _)) => t.clone(),
                None => {
                    let Ok(Ok(t)) = std::fs::read(&p).map(String::from_utf8) else { continue };
                    if skipped(&p, &t, tlua) {
                        continue;
                    }
                    t
                }
            };
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            texts.push((p, cfx_lua_ide::tlua_modules::key_of(&rel), text, tlua));
        }
        let sources: Vec<ClassSource> = texts.iter().map(|(_, key, text, tlua)| ClassSource { key, text, tlua: *tlua }).collect();
        for ((path, ..), r) in texts.iter().zip(migrate_classes(&sources)) {
            let Some(entry) = asked.get_mut(path) else { continue };
            match r {
                Ok(Some(m)) => {
                    converted += m.converted;
                    kept -= m.converted.min(kept);
                    entry.2 -= m.converted.min(entry.2);
                    for (class, why) in &m.kept {
                        println!("{}: class {class} kept ({why})", path.display());
                    }
                    entry.1 = m.text;
                }
                Ok(None) => {}
                Err(Skip::SyntaxErrors) => {}
                Err(Skip::Unsafe(why)) => {
                    unsafe_ += 1;
                    eprintln!("{}: classes not migrated ({why}); please report this file", path.display());
                }
            }
        }
    }
    for (path, (original, text, left)) in &asked {
        if text == original {
            continue;
        }
        if *left > 0 {
            println!("{}: {left} kept", path.display());
        }
        migrated += 1;
        if !dry && let Err(e) = std::fs::write(path, text) {
            eprintln!("{}: {e}", path.display());
        }
    }
    if !dry {
        let typed = type_tables(&roots.keys().cloned().collect::<Vec<_>>(), &asked.keys().cloned().collect::<Vec<_>>());
        if typed > 0 {
            println!("typed {typed} table locals where they are made (table-shape)");
        }
    }
    (migrated, converted, kept, syntax, unsafe_)
}

/// A `.tlua` table local gets its type where it is made (`table-shape`):
/// with the files written, each one's `table-shape` fixes are applied, the
/// types read from the whole resource. The count of locals typed.
fn type_tables(roots: &[PathBuf], files: &[PathBuf]) -> usize {
    let (mut ws, _) = crate::check::load(roots);
    let config = crate::config::load(roots, None);
    crate::config::use_plugins(&mut ws, &config);
    let mut typed = 0;
    for path in files {
        let Ok(Ok(text)) = std::fs::read(path).map(String::from_utf8) else { continue };
        let parse = cfx_lua_ide::parse_file(path, &text);
        if !parse.errors_in(config.lint.lua_version).is_empty() {
            continue;
        }
        let names = cfx_lua_ide::names(&parse, &text);
        let lints: Vec<cfx_lua_ide::lint::Lint> =
            cfx_lua_ide::workspace::lint_file(&ws, path, &parse, &text, &names, &config.lint).into_iter().filter(|l| l.code == "table-shape").collect();
        let (out, n) = cfx_lua_ide::lint::apply_fixes(&text, &lints);
        if n == 0 || !cfx_lua_ide::parse_file(path, &out).errors_in(config.lint.lua_version).is_empty() {
            continue;
        }
        match std::fs::write(path, &out) {
            Ok(()) => typed += n,
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }
    typed
}

#[cfg(test)]
mod tests {
    use super::skipped;
    use std::path::Path;

    #[test]
    fn an_escrowed_file_is_skipped_in_both_modes() {
        assert!(skipped(Path::new("a.lua"), "FXAP\u{1}", false));
        assert!(skipped(Path::new("a.tlua"), "FXAP\u{1}", true));
        assert!(!skipped(Path::new("a.tlua"), "local x = 1\n", true));
        // A `.tlua` is its own source: only a `.lua` built from one is left.
        assert!(!skipped(Path::new("a.tlua"), "local x = 1\n-- built from a.tlua by cfx-lua-ls\n", true));
    }
}
