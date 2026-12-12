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
        // The settings the editor reads for these files: the nearest
        // `.luarc.json` above the first path.
        let config = o.paths.first().map(|p| crate::config::load_for(&abs(p))).unwrap_or_default();
        crate::config::use_plugins(&mut ws, &config);
        Checker { ws, config }
    }

    /// The errors that stop the build of a `.tlua` file under the strict
    /// profile (none with it off), and how many errors its `---@diagnostic`
    /// lines silence.
    /// Puts a file's text into the index (by absolute path, as the roots'
    /// files are held).
    fn update(&mut self, path: &Path, text: &str) -> PathBuf {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.ws.update(&abs, text);
        abs
    }

    fn errors(&mut self, path: &Path, text: &str) -> (Vec<Lint>, usize) {
        let abs = self.update(path, text);
        let path = abs.as_path();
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
        let silenced = if open == text {
            0
        } else {
            let same = |a: &Lint, b: &Lint| a.code == b.code && a.range == b.range && a.message == b.message;
            errors(&open).map_or(0, |all| all.iter().filter(|e| !shown.iter().any(|s| same(s, e))).count())
        };
        (shown, silenced)
    }

    fn version(&self, o: &Options) -> LuaVersion {
        o.version.unwrap_or(self.config.lint.lua_version)
    }
}

fn collect_tlua(path: &Path, out: &mut Vec<PathBuf>) {
    collect(path, &["tlua"], out);
}

fn collect(path: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let wanted = |p: &Path| p.extension().is_some_and(|e| exts.iter().any(|x| e == *x));
    if path.is_file() {
        if wanted(path) {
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
                collect(&p, exts, out);
            }
        } else if ft.is_file() && wanted(&p) {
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
    let mut w = Watch::default();
    let n = w.poll(&o, version, &mut checker).len();
    println!("watching {n} .tlua files (Ctrl+C to stop)");
    loop {
        std::thread::sleep(Duration::from_millis(300));
        for (path, outcome) in w.poll(&o, version, &mut checker) {
            if outcome == Outcome::Built {
                println!("built {}", path.with_extension("lua").display());
            }
        }
    }
}

/// The modification times `watch` last saw, of the `.tlua` files under its
/// paths and of the `.lua` files that are no build of one.
#[derive(Default)]
struct Watch {
    seen: HashMap<PathBuf, SystemTime>,
}

impl Watch {
    /// Puts every changed file into the index, then builds every `.tlua`
    /// again when anything changed: one file's types can break or mend
    /// another's. Nothing changed, nothing is built (an empty list).
    fn poll(&mut self, o: &Options, version: LuaVersion, checker: &mut Checker) -> Vec<(PathBuf, Outcome)> {
        let mut found = Vec::new();
        for p in &o.paths {
            collect(p, &["tlua", "lua"], &mut found);
        }
        found.retain(|f| f.extension().is_some_and(|e| e == "tlua") || !f.with_extension("tlua").is_file());
        let mut current = HashMap::new();
        let mut changed = false;
        for f in found {
            let Ok(modified) = std::fs::metadata(&f).and_then(|m| m.modified()) else { continue };
            if self.seen.get(&f) != Some(&modified) {
                changed = true;
                if f.extension().is_some_and(|e| e == "lua")
                    && let Ok(text) = std::fs::read_to_string(&f)
                {
                    checker.update(&f, &text);
                }
            }
            current.insert(f, modified);
        }
        changed |= current.len() != self.seen.len();
        self.seen = current;
        if !changed {
            return Vec::new();
        }
        files(o).into_iter().map(|f| {
            let outcome = build_file(&f, version, checker);
            (f, outcome)
        }).collect()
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

    #[test]
    fn watch_rebuilds_what_another_file_breaks_and_mends() {
        let root = std::env::temp_dir().join(format!("cfx-build-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nclient_script 'a.lua'\nclient_script 'b.lua'\n");
        let app = root.join("app");
        let good = "function Get(): integer return 1 end\n";
        write(&app, "a.tlua", good);
        write(&app, "b.tlua", "local n: integer = Get()\nprint(n)\n");
        write(&app, "c.lua", "---@return integer\nfunction Other() return 1 end\n");
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let mut checker = Checker::new(&o);
        let mut w = Watch::default();
        let outcome = |r: &[(PathBuf, Outcome)], name: &str| r.iter().find(|(p, _)| p.ends_with(name)).map(|(_, o)| o == &Outcome::Failed);
        let first = w.poll(&o, LuaVersion::Lua54, &mut checker);
        assert_eq!((outcome(&first, "a.tlua"), outcome(&first, "b.tlua")), (Some(false), Some(false)));
        assert!(w.poll(&o, LuaVersion::Lua54, &mut checker).is_empty(), "nothing changed");
        let touch = |name: &str, text: &str, secs: u64| {
            write(&app, name, text);
            let f = std::fs::File::options().write(true).open(app.join(name)).unwrap();
            f.set_modified(SystemTime::now() + Duration::from_secs(secs)).unwrap();
        };
        // `a` changes `Get`'s type: `b` no longer builds.
        touch("a.tlua", "function Get(): string return 'x' end\n", 10);
        let broken = w.poll(&o, LuaVersion::Lua54, &mut checker);
        assert_eq!(outcome(&broken, "b.tlua"), Some(true));
        // Mended in `a`, `b` builds again without being touched.
        touch("a.tlua", good, 20);
        let mended = w.poll(&o, LuaVersion::Lua54, &mut checker);
        assert_eq!(outcome(&mended, "b.tlua"), Some(false));
        // A plain `.lua` file is read again too.
        touch("b.tlua", "local s: string = Other()\nprint(s)\n", 30);
        assert_eq!(outcome(&w.poll(&o, LuaVersion::Lua54, &mut checker), "b.tlua"), Some(true));
        touch("c.lua", "---@return string\nfunction Other() return '' end\n", 40);
        assert_eq!(outcome(&w.poll(&o, LuaVersion::Lua54, &mut checker), "b.tlua"), Some(false));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
