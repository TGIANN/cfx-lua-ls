//! `cfx-lua-ls migrate [--dry-run] [--tlua] <file-or-folder>...`: each `.lua`
//! file's `---@` comments written as inline types in a `.tlua` next to it, and
//! the `.lua` rewritten as that file's build (docs/TLUA.md, "Migration").
//! With `--tlua`, only `.tlua` files, their remaining tags written inline in
//! place.

use crate::build_cmd::{collect, marker};
use cfx_lua_ide::tlua_migrate::{Skip, migrate, migrate_tlua};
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
    for path in files {
        let Ok(Ok(text)) = std::fs::read(&path).map(String::from_utf8) else { continue };
        let tlua = path.extension().is_some_and(|e| e == "tlua");
        if skipped(&path, &text, tlua) {
            continue;
        }
        if tlua {
            match migrate_tlua(&text) {
                Ok(m) if m.converted == 0 => kept += m.kept,
                Ok(m) => {
                    migrated += 1;
                    converted += m.converted;
                    kept += m.kept;
                    if m.kept > 0 {
                        println!("{}: {} kept", path.display(), m.kept);
                    }
                    if !dry && let Err(e) = std::fs::write(&path, &m.text) {
                        eprintln!("{}: {e}", path.display());
                    }
                }
                Err(Skip::SyntaxErrors) => syntax += 1,
                Err(Skip::Unsafe(why)) => {
                    unsafe_ += 1;
                    eprintln!("{}: not migrated ({why}); please report this file", path.display());
                }
            }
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
