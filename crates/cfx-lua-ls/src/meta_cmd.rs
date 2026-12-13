//! `cfx-lua-ls meta <folder>...`: for each resource with `.tlua` files, the
//! `types/*.d.lua` meta files that keep its types in a copy without the
//! sources, such as an escrow upload (docs/TLUA.md, "Meta files").

use cfx_lua_ide::tlua_meta::{MARKER, meta_files, tlua_files};
use cfx_lua_ide::workspace::Workspace;
use std::path::{Path, PathBuf};

fn usage() -> ! {
    eprintln!("usage: cfx-lua-ls meta <folder>...");
    std::process::exit(2);
}

/// The meta files under `types/` an earlier run wrote.
fn written(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            written(&p, out);
        } else if p.to_string_lossy().to_ascii_lowercase().ends_with(".d.lua")
            && std::fs::read_to_string(&p).is_ok_and(|t| t.lines().nth(1).is_some_and(|l| l.trim_end() == MARKER))
        {
            out.push(p);
        }
    }
}

pub(crate) fn meta_cmd(args: &[String]) {
    if args.is_empty() || args.iter().any(|a| a.starts_with("--")) {
        usage();
    }
    let folders: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    let ws = Workspace::scan(&folders);
    let (mut wrote, mut removed, mut failed) = (0, 0, 0);
    let roots: Vec<(String, PathBuf)> = ws.resource_roots().map(|(n, r)| (n.to_string(), r.to_path_buf())).collect();
    for (name, root) in roots {
        if tlua_files(&root).is_empty() {
            continue;
        }
        let Some((_, _, manifest)) = tlua_files(&root).first().and_then(|f| ws.resource(f)) else { continue };
        let files = meta_files(&ws, &root);
        // FiveM would run a meta file the manifest loads.
        if let Some(f) = files.iter().find(|f| manifest.dynamic || manifest.side(&f.name) != cfx_lua_ide::manifest::FileSide::Unknown) {
            eprintln!("{name}: the manifest loads `{}`: meta files are not written there (narrow the manifest's pattern)", f.name);
            failed += 1;
            continue;
        }
        // Asset Escrow encrypts every Lua file `escrow_ignore` does not name.
        if let Some(f) = files.iter().find(|f| !manifest.escrow_ignore.iter().any(|p| cfx_lua_ide::manifest::glob(p, &f.name))) {
            eprintln!("{name}: `escrow_ignore` does not name `{}`: an escrow upload would encrypt it (add `escrow_ignore {{ 'types/**' }}`)", f.name);
        }
        let mut old = Vec::new();
        written(&root.join("types"), &mut old);
        for f in &files {
            let path = root.join(&f.name);
            old.retain(|o| o != &path);
            if std::fs::read_to_string(&path).is_ok_and(|t| t == f.text) {
                continue;
            }
            let done = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, &f.text));
            match done {
                Ok(()) => wrote += 1,
                Err(e) => {
                    eprintln!("{}: {e}", path.display());
                    failed += 1;
                }
            }
        }
        // A `.tlua` file gone, or one that no longer declares anything.
        for o in old {
            if std::fs::remove_file(&o).is_ok() {
                removed += 1;
            }
        }
    }
    println!("wrote {wrote} meta files, removed {removed}");
    if failed > 0 {
        std::process::exit(1);
    }
}
