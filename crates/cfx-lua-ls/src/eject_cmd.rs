//! `cfx-lua-ls eject <resource>...`: the one-way move of a resource from
//! `.tlua` back to `.lua` (`cfx_lua_ide::tlua_eject`). Every `.tlua` is
//! converted first; nothing is written unless all of them convert. Each
//! result replaces the `.lua` built from it; a project's `src` folder goes.
//! The built `fxmanifest.lua` stays (its order already loads each module
//! before the files reading it), without its build marker.

use std::path::{Path, PathBuf};

fn without_marker(text: &str) -> String {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    match trimmed.rfind('\n') {
        Some(i) if trimmed[i + 1..].starts_with("-- built from ") && trimmed[i + 1..].contains("by cfx-lua-ls") => format!("{}\n", trimmed[..i].trim_end_matches('\r')),
        _ => text.to_string(),
    }
}

fn remove_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

pub(crate) fn eject_cmd(args: &[String]) {
    if args.is_empty() {
        eprintln!("usage: cfx-lua-ls eject <resource>...");
        std::process::exit(2);
    }
    let mut failed = false;
    for root in args.iter().map(PathBuf::from) {
        let files = cfx_lua_ide::tlua_meta::tlua_files(&root);
        let mut out: Vec<(PathBuf, PathBuf, String)> = Vec::new();
        let mut owners: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            let target = cfx_lua_ide::tlua_output(f);
            if target.file_name().is_some_and(|n| n == "fxmanifest.lua") {
                let built = std::fs::read_to_string(&target).unwrap_or_default();
                out.push((f.clone(), target, without_marker(&built)));
                continue;
            }
            match cfx_lua_ide::tlua_eject::eject(&text) {
                Ok(e) => {
                    let rel = f.strip_prefix(&root).unwrap_or(f).display().to_string();
                    for n in e.exported {
                        owners.entry(n).or_default().push(rel.clone());
                    }
                    for n in e.notes {
                        println!("{rel}: {n}");
                    }
                    out.push((f.clone(), target, e.text));
                }
                Err(e) => {
                    eprintln!("{}: {e}", f.display());
                    failed = true;
                }
            }
        }
        // Client and server are separate Lua states: the same name on both is two globals.
        let side = |f: &String| {
            let parts: Vec<&str> = f.split(['/', '\\']).collect();
            if parts.contains(&"client") { 'c' } else if parts.contains(&"server") { 's' } else { '*' }
        };
        let clash = |files: &Vec<String>| {
            files.iter().enumerate().any(|(i, a)| files[i + 1..].iter().any(|b| side(a) == side(b) || side(a) == '*' || side(b) == '*'))
        };
        for (name, files) in owners.iter().filter(|(_, f)| clash(f)) {
            println!("{}: `{name}` is exported by {}: one global now", root.display(), files.join(", "));
        }
        if failed {
            continue;
        }
        for (src, target, text) in &out {
            if let Err(e) = std::fs::write(target, text) {
                eprintln!("{}: {e}", target.display());
                std::process::exit(1);
            }
            if src != target {
                let _ = std::fs::remove_file(src);
            }
        }
        remove_empty_dirs(&root.join("src"));
        println!("{}: {} files moved to .lua", root.display(), out.len());
    }
    if failed {
        eprintln!("nothing written for a resource with a file that did not convert");
        std::process::exit(1);
    }
}
