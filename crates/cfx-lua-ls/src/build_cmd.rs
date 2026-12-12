//! `cfx-lua-ls build` / `cfx-lua-ls watch`: each `x.tlua` under the given paths
//! becomes `x.lua` next to it, its types deleted and its lines kept
//! (`docs/TLUA.md`). A file with a syntax error, or under the strict profile a
//! type error, is not written. The last line of the output names its source; a
//! `x.lua` without that line was not built from `x.tlua` and is never
//! overwritten.

use cfx_lua_ide::lint::{Lint, Severity};
use cfx_lua_ide::workspace::{Workspace, lint_file};
use cfx_lua_syntax::LuaVersion;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const SKIP_DIRS: &[&str] = &["node_modules", ".git", "stream"];

struct Options {
    paths: Vec<PathBuf>,
    /// `--lua`; else the settings' `runtime.version`.
    version: Option<LuaVersion>,
    /// `--root`: the folders whose code the types are checked against.
    roots: Vec<PathBuf>,
}

fn options(args: &[String]) -> Options {
    let mut paths = Vec::new();
    let mut version = None;
    let mut roots = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--lua" => match it.next().map(String::as_str) {
                Some("5.4") => version = Some(LuaVersion::Lua54),
                Some("5.5") => version = Some(LuaVersion::Lua55),
                _ => usage(),
            },
            "--root" => match it.next() {
                Some(r) if Path::new(r).is_dir() => roots.push(PathBuf::from(r)),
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
    Options { paths, version, roots }
}

fn usage() -> ! {
    eprintln!("usage: cfx-lua-ls build|watch [--lua 5.4|5.5] [--root <folder>]... <file-or-folder>...");
    std::process::exit(2);
}

/// The server a path is in: the `resources` folder next to the nearest
/// `server.cfg` above it (or that folder itself), so a resource's types are
/// checked against its dependencies as in the editor.
fn server_root(path: &Path) -> Option<PathBuf> {
    let abs = std::path::absolute(path).ok()?;
    let start = if abs.is_dir() { abs.as_path() } else { abs.parent()? };
    let server = start.ancestors().find(|a| a.join("server.cfg").is_file())?;
    let resources = server.join("resources");
    Some(if resources.is_dir() { resources } else { server.to_path_buf() })
}

/// What a build checks types with: the workspace (`--root`, else each path's
/// server, else the paths) and its settings, as `check` reads them.
struct Checker {
    ws: Workspace,
    config: crate::config::Diagnostics,
}

impl Checker {
    fn new(o: &Options) -> Checker {
        let abs = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone());
        let mut roots: Vec<PathBuf> = o.roots.iter().map(abs).collect();
        if roots.is_empty() {
            roots.extend(o.paths.iter().filter_map(|p| server_root(p)));
        }
        // A path outside every root is a root of its own: its manifest is read.
        for p in &o.paths {
            let p = abs(p);
            if !roots.iter().any(|r| p.starts_with(r)) {
                roots.push(p);
            }
        }
        roots.sort();
        roots.dedup();
        let (mut ws, _) = crate::check::load(&roots);
        let folders: Vec<PathBuf> = roots.iter().filter(|p| p.is_dir()).cloned().collect();
        let config = crate::config::load(&folders, None);
        crate::config::use_plugins(&mut ws, &config);
        Checker { ws, config }
    }

    /// The errors that stop the build of a `.tlua` file under the strict
    /// profile (none with it off), and how many errors its `---@diagnostic`
    /// lines silence.
    fn errors(&mut self, path: &Path, text: &str) -> (Vec<Lint>, usize) {
        // The index holds the roots' files by absolute path.
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let path = abs.as_path();
        self.ws.update(path, text);
        let errors = |text: &str| -> Option<Vec<Lint>> {
            let parse = cfx_lua_ide::parse_file(path, text);
            if !self.config.lint.for_file(&parse, text).tlua_profile {
                return None;
            }
            let names = cfx_lua_ide::names(&parse, text);
            Some(lint_file(&self.ws, path, &parse, text, &names, &self.config.lint).into_iter().filter(|l| l.severity == Severity::Error).collect())
        };
        let Some(shown) = errors(text) else { return (Vec::new(), 0) };
        // The same text with its directives off (same length: no range moves).
        let open = text.replace("---@diagnostic", "---@diagnostiX");
        let silenced = if open == text { 0 } else { errors(&open).map_or(0, |all| all.len().saturating_sub(shown.len())) };
        (shown, silenced)
    }

    fn version(&self, o: &Options) -> LuaVersion {
        o.version.unwrap_or(self.config.lint.lua_version)
    }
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

fn build_file(path: &Path, version: LuaVersion, checker: &mut Checker) -> Outcome {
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
    let (errors, silenced) = checker.errors(path, &text);
    if silenced > 0 {
        println!("{}: {silenced} strict error{} silenced by ---@diagnostic", path.display(), if silenced == 1 { "" } else { "s" });
    }
    if !errors.is_empty() {
        for e in &errors {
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
    let mut checker = Checker::new(&o);
    let version = checker.version(&o);
    let (mut built, mut unchanged, mut failed) = (0, 0, 0);
    for path in files(&o) {
        match build_file(&path, version, &mut checker) {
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
/// changes, against the index loaded once (each built file updates it). Runs
/// until stopped (Ctrl+C).
pub(crate) fn watch_cmd(args: &[String]) {
    let o = options(args);
    let mut checker = Checker::new(&o);
    let version = checker.version(&o);
    let mut seen: HashMap<PathBuf, SystemTime> = HashMap::new();
    let mut first = true;
    loop {
        let mut current = HashMap::new();
        for path in files(&o) {
            let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else { continue };
            if seen.get(&path) != Some(&modified) {
                match build_file(&path, version, &mut checker) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn strict_errors_stop_the_build() {
        let root = std::env::temp_dir().join(format!("cfx-build-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "server.cfg", "");
        write(&root, "resources/dep/fxmanifest.lua", "shared_script 'shared.lua'\n");
        write(&root, "resources/dep/shared.lua", "---@param n integer\n---@return integer\nfunction DepDouble(n) return n * 2 end\n");
        write(&root, "resources/[x]/app/fxmanifest.lua", "shared_script '@dep/shared.lua'\nclient_script 'a.lua'\n");
        let app = root.join("resources/[x]/app");
        let bad = "local s: string = DepDouble(2)\nprint(s)\n";
        write(&app, "a.tlua", bad);
        // The server is found from the path, so `@dep/shared.lua` is read.
        assert_eq!(server_root(&app).as_deref(), Some(root.join("resources").as_path()));
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let mut checker = Checker::new(&o);
        let a = app.join("a.tlua");
        let (errors, silenced) = checker.errors(&a, bad);
        assert_eq!(errors.iter().map(|e| e.code).collect::<Vec<_>>(), ["assign-type-mismatch"]);
        assert_eq!(silenced, 0);
        assert!(build_file(&a, LuaVersion::Lua54, &mut checker) == Outcome::Failed);
        assert!(!app.join("a.lua").exists());
        // Silenced, it builds and the silenced error is counted.
        let quiet = format!("---@diagnostic disable-next-line: assign-type-mismatch\n{bad}");
        let (errors, silenced) = checker.errors(&a, &quiet);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(silenced, 1);
        // Off for the file: types are not checked at build.
        let off = format!("---@tlua nostrict\n{bad}");
        write(&app, "a.tlua", &off);
        assert!(build_file(&a, LuaVersion::Lua54, &mut checker) == Outcome::Built);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
