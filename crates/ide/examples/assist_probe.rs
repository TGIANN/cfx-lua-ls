//! Times hover, completion and signature help apart, without the workspace, at
//! every 997th character as the gate does, and prints the slowest positions:
//! `cargo run --release -p cfx-lua-ide --example assist_probe -- <folder>...`.
//! `ASSIST_AT=<file>:<offset>` times only that position, 20 times (field
//! references too).

use cfx_lua_ide::library::Game;
use cfx_lua_ide::manifest::FileSide;
use cfx_lua_ide::{FileCtx, TextSize, complete, field_references, hover, is_escrow, names, parse, signature_help};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(path) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if !matches!(entry.file_name().to_str(), Some("node_modules" | ".git" | "stream")) {
                collect(&p, out);
            }
        } else if p.extension().is_some_and(|e| e == "lua") {
            out.push(p);
        }
    }
}

fn main() {
    if let Some(at) = std::env::var_os("ASSIST_AT") {
        let at = at.to_string_lossy().to_string();
        let (file, off) = at.rsplit_once(':').unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        let (p, n) = (parse(&text), names(&parse(&text), &text));
        let at = TextSize::from(off.parse::<u32>().unwrap());
        for (name, f) in [("hover", 0), ("complete", 1), ("signature", 2), ("field references", 3)] {
            let t = Instant::now();
            for _ in 0..20 {
                match f {
                    0 => drop(hover(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))),
                    1 => drop(complete(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Client))),
                    2 => drop(signature_help(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))),
                    _ => drop(field_references(&p, &n, at)),
                }
            }
            println!("{name}: {:?} per call", t.elapsed() / 20);
        }
        // `ASSIST_WS=<folder>`: the NUI name or field there, over that workspace.
        if let Some(root) = std::env::var_os("ASSIST_WS") {
            let ws = cfx_lua_ide::workspace::Workspace::scan(&[std::path::PathBuf::from(root)]);
            let path = std::path::Path::new(file);
            let found = ws.nui_at(path, &p, &n, &text, at);
            let t = Instant::now();
            for _ in 0..20 {
                drop(ws.nui_at(path, &p, &n, &text, at));
            }
            println!(
                "nui_at: {:?} per call, {:?}",
                t.elapsed() / 20,
                found.map(|f| (f.target, f.name, f.items.len(), f.sites.len()))
            );
        }
        return;
    }
    // `ASSIST_DUMP=1`: every position's results, one line each, to compare builds.
    if std::env::var_os("ASSIST_DUMP").is_some() {
        let mut files = Vec::new();
        for a in std::env::args().skip(1) {
            collect(Path::new(&a), &mut files);
        }
        files.sort();
        for path in &files {
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            if is_escrow(&text) {
                continue;
            }
            let p = parse(&text);
            let n = names(&p, &text);
            for (at, _) in text.char_indices().step_by(997) {
                let at = TextSize::from(at as u32);
                let h = hover(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))
                    .map(|h| (h.range, h.markdown));
                let c = complete(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Client))
                    .map(|c| (format!("{:?}", c.items), c.incomplete));
                let s = signature_help(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))
                    .map(|s| (s.active_param, s.signatures.iter().map(|g| g.label.clone()).collect::<Vec<_>>()));
                println!("{}:{} {:?} {:?} {:?}", path.display(), u32::from(at), h, c, s);
            }
        }
        return;
    }
    let mut files = Vec::new();
    for a in std::env::args().skip(1) {
        collect(Path::new(&a), &mut files);
    }
    files.sort();
    let mut spent = [Duration::ZERO; 3];
    let mut slow: Vec<(Duration, usize, String)> = Vec::new();
    let mut calls = 0;
    for path in &files {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        if is_escrow(&text) {
            continue;
        }
        let p = parse(&text);
        let n = names(&p, &text);
        for (at, _) in text.char_indices().step_by(997) {
            let at = TextSize::from(at as u32);
            calls += 1;
            for (i, e) in [0, 1, 2]
                .map(|f| {
                    let t = Instant::now();
                    match f {
                        0 => drop(hover(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))),
                        1 => drop(complete(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Client))),
                        _ => drop(signature_help(&p, &n, &text, at, FileCtx::plain(Game::Gta5, FileSide::Unknown))),
                    }
                    t.elapsed()
                })
                .into_iter()
                .enumerate()
            {
                spent[i] += e;
                slow.push((e, i, format!("{}:{}", path.display(), u32::from(at))));
            }
        }
        slow.sort_by_key(|s| std::cmp::Reverse(s.0));
        slow.truncate(15);
    }
    println!("{calls} positions: hover {:?}, completion {:?}, signature {:?}", spent[0], spent[1], spent[2]);
    for (e, i, at) in &slow {
        println!("{e:?} {} {at}", ["hover", "completion", "signature"][*i]);
    }
}
