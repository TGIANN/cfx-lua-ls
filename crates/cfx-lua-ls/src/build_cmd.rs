//! `cfx-lua-ls build` / `cfx-lua-ls watch`: each `x.tlua` under the given paths
//! becomes `x.lua` next to it, its types deleted and its lines kept
//! (`docs/TLUA.md`). A file with a syntax error, or under the strict profile a
//! type error, is not written. The last line of the output names its source; a
//! `x.lua` without that line was not built from `x.tlua` and is never
//! overwritten.

use cfx_lua_ide::TextRange;
use cfx_lua_ide::lint::{Lint, Severity};
use cfx_lua_ide::workspace::{Workspace, lint_file};
use cfx_lua_syntax::LuaVersion;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Text replacements in a file, or problems with it: (range, text).
type Edits = Vec<(TextRange, String)>;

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
        // A project's `src` folder is read with its resource.
        for p in &o.paths {
            let p = abs(p);
            let p = p.ancestors().find(|a| a.file_name().is_some_and(|n| n == cfx_lua_ide::PROJECT_SRC) && a.join("fxmanifest.tlua").is_file()).and_then(Path::parent).map_or(p.clone(), Path::to_path_buf);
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

    /// Puts a file's text into the index (by absolute path, as the roots'
    /// files are held).
    fn update(&mut self, path: &Path, text: &str) -> PathBuf {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.ws.update(&abs, text);
        abs
    }

    /// What the build checks against.
    fn ctx(&self) -> Ctx<'_> {
        Ctx { ws: &self.ws, config: &self.config }
    }

    fn version(&self, o: &Options) -> LuaVersion {
        o.version.unwrap_or(self.config.lint.lua_version)
    }
}

/// What a build checks a file against: the index and the settings (the
/// build's own, or the editor's when the language server builds on save).
pub(crate) struct Ctx<'a> {
    pub(crate) ws: &'a Workspace,
    pub(crate) config: &'a crate::config::Diagnostics,
}

impl Ctx<'_> {
    /// The errors that stop the build of a `.tlua` file under the strict
    /// profile (none with it off), and how many errors its `---@diagnostic`
    /// lines silence. Against the index as loaded: the build reads the file from the disk
    /// the index was read from (`watch` puts a changed file in first). An
    /// update would drop the resource's cached module types and load order
    /// for the next file, which made a build of many files quadratic.
    fn errors(&self, path: &Path, text: &str) -> (Vec<Lint>, usize) {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let path = abs.as_path();
        let errors = |text: &str| -> Option<Vec<Lint>> {
            let parse = cfx_lua_ide::parse_file(path, text);
            if !self.config.lint.for_file(&parse, text).tlua_profile {
                return None;
            }
            let names = cfx_lua_ide::names(&parse, text);
            Some(
                lint_file(self.ws, path, &parse, text, &names, &self.config.lint)
                    .into_iter()
                    .filter(|l| l.severity == Severity::Error && !matches!(l.code, "import-not-found" | "readonly-import" | "misplaced-export" | "import-order" | "too-many-locals"))
                    .collect(),
            )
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

    /// The edits a module's build makes (`docs/TLUA.md`, "T4 decisions"),
    /// or the problems that stop it: the editor's `import-not-found`,
    /// `readonly-import`, `misplaced-export`, `import-order` and
    /// `too-many-locals`, which no `---@diagnostic` silences here: the
    /// output would not run.
    fn modules(&self, path: &Path, text: &str, parse: &cfx_lua_ide::Parse, names: &cfx_lua_ide::Names) -> Result<Edits, Edits> {
        use cfx_lua_ide::tlua_modules as tm;
        let imports = tm::imports(parse, names);
        let exports = tm::exports(parse, names);
        if imports.is_empty() && exports.is_empty() && tm::main_chunk_locals(parse, names) <= 200 {
            return Ok(Vec::new());
        }
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let (key, modules) = self.ws.tlua_imports(&abs, &imports);
        let mut errs: Vec<(TextRange, String)> = tm::problems(parse, names, &imports, &modules).into_iter().map(|(r, _, m)| (r, m)).collect();
        errs.extend(self.ws.tlua_order_problems(&abs, text, &imports, &modules, names));
        let locals = tm::main_chunk_locals(parse, names);
        if locals > 200 {
            errs.push((TextRange::empty(0.into()), format!("the main chunk declares {locals} locals, over Lua's 200: import whole modules with `import * as m`")));
        }
        let Some(key) = key.filter(|_| errs.is_empty()) else {
            if errs.is_empty() {
                errs.push((TextRange::empty(0.into()), "modules need a resource: no fxmanifest.lua above this file".to_string()));
            }
            return Err(errs);
        };
        Ok(tm::build_edits(parse, names, &key, &imports, &modules))
    }
}

fn collect_tlua(path: &Path, out: &mut Vec<PathBuf>) {
    collect(path, &["tlua"], out);
}

pub(crate) fn collect(path: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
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
            // The folders the workspace scan skips: no `.claude/worktrees` copy
            // is built or migrated.
            if !cfx_lua_ide::workspace::skipped_dir(&entry.file_name().to_string_lossy()) {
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

#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Outcome {
    Built,
    Unchanged,
    Failed,
}

/// The line a build ends with.
pub(crate) fn marker(source: &Path) -> String {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("-- built from {name} by cfx-lua-ls")
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn build_file(path: &Path, version: LuaVersion, checker: &Checker) -> Outcome {
    let mut log = Log::default();
    let r = build_into(path, version, &checker.ctx(), &mut log, true);
    log.flush();
    r
}

/// What one file's build prints, kept to print at once: files are built in
/// parallel and their lines must not mix.
#[derive(Default)]
pub(crate) struct Log {
    pub(crate) out: String,
    pub(crate) err: String,
}

impl Log {
    fn flush(&self) {
        print!("{}", self.out);
        eprint!("{}", self.err);
    }
}

/// One file's build. `strict`: its strict errors stop it (off for a file
/// built again only because a module it imports changed: its own code did not).
pub(crate) fn build_into(path: &Path, version: LuaVersion, ctx: &Ctx, log: &mut Log, strict: bool) -> Outcome {
    let text = match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(t)) => t,
        Ok(Err(_)) => {
            let _ = writeln!(log.err, "{}: not UTF-8", path.display());
            return Outcome::Failed;
        }
        Err(e) => {
            let _ = writeln!(log.err, "{}: {e}", path.display());
            return Outcome::Failed;
        }
    };
    let parse = cfx_lua_syntax::parse_tlua(&text);
    let errors = parse.errors_in(version);
    if !errors.is_empty() {
        for e in errors {
            let (line, col) = line_col(&text, usize::from(e.range.start()));
            let _ = writeln!(log.err, "{}:{line}:{col}: error [{}] {}", path.display(), e.code, e.message);
        }
        return Outcome::Failed;
    }
    let (errors, silenced) = if strict { ctx.errors(path, &text) } else { (Vec::new(), 0) };
    if silenced > 0 {
        let _ = writeln!(log.out, "{}: {silenced} strict error{} silenced by ---@diagnostic", path.display(), if silenced == 1 { "" } else { "s" });
    }
    if !errors.is_empty() {
        for e in &errors {
            let (line, col) = line_col(&text, usize::from(e.range.start()));
            let _ = writeln!(log.err, "{}:{line}:{col}: error [{}] {}", path.display(), e.code, e.message);
        }
        return Outcome::Failed;
    }
    let names = cfx_lua_ide::names(&parse, &text);
    let edits = match ctx.modules(path, &text, &parse, &names) {
        Ok(edits) => edits,
        Err(problems) => {
            for (r, msg) in problems {
                let (line, col) = line_col(&text, usize::from(r.start()));
                let _ = writeln!(log.err, "{}:{line}:{col}: error [module] {msg}", path.display());
            }
            return Outcome::Failed;
        }
    };
    let mut out = cfx_lua_syntax::erase_with(&parse, &edits);
    // A project's manifest: its script lists without globs, modules first.
    if path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("fxmanifest.tlua"))
        && let Some(root) = path.parent().filter(|d| d.file_name().is_some_and(|n| n == cfx_lua_ide::PROJECT_SRC)).and_then(Path::parent)
    {
        out = crate::manifest_order::order(&out, root);
    }
    // The build must be CfxLua: a fault of `erase` never reaches FiveM.
    if let Some(e) = cfx_lua_syntax::parse(&out).errors_in(version).first() {
        let (line, col) = line_col(&out, usize::from(e.range.start()));
        let _ = writeln!(log.err, "{}:{line}:{col}: the build is not valid CfxLua ([{}] {}); please report this file", path.display(), e.code, e.message);
        return Outcome::Failed;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if !(out.is_empty() || out.ends_with(['\n', '\r'])) {
        out.push_str(nl);
    }
    let mark = marker(path);
    out.push_str(&mark);
    out.push_str(nl);
    // Next to it, or in a project at its place outside `src`.
    let target = cfx_lua_ide::tlua_output(path);
    if let Ok(old) = std::fs::read(&target) {
        let old = String::from_utf8_lossy(&old);
        if old.trim_end().lines().last() != Some(mark.as_str()) {
            let _ = writeln!(log.err, 
                "{}: not built from {} (its last line is not `{mark}`); move it away to build",
                target.display(),
                path.display()
            );
            return Outcome::Failed;
        }
        if old == out {
            // A type-only edit gives the same Lua: the built file is stamped
            // anyway, so a `.lua` older than its `.tlua` always means "not built".
            let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            if modified(path) > modified(&target) {
                let _ = std::fs::File::options().write(true).open(&target).and_then(|f| f.set_modified(std::time::SystemTime::now()));
            }
            return Outcome::Unchanged;
        }
    }
    match target.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&target, out)) {
        Ok(()) => Outcome::Built,
        Err(e) => {
            let _ = writeln!(log.err, "{}: {e}", target.display());
            Outcome::Failed
        }
    }
}

/// Builds every `.tlua` under the paths: a project's `fxmanifest.tlua` first,
/// and when one is written the workspace is read again, so the other files
/// are checked inside their resource (its first build makes the resource).
fn build_all(o: &Options, version: LuaVersion, checker: &mut Checker, skip: &[PathBuf]) -> Vec<(PathBuf, Outcome)> {
    let (manifests, rest): (Vec<PathBuf>, Vec<PathBuf>) = files(o).into_iter().filter(|p| !skip.contains(p)).partition(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("fxmanifest.tlua")));
    let mut out: Vec<(PathBuf, Outcome)> = manifests.into_iter().map(|p| {
        let r = build_file(&p, version, checker);
        (p, r)
    }).collect();
    if out.iter().any(|(_, r)| *r == Outcome::Built) {
        *checker = Checker::new(o);
    }
    out.extend(build_many(rest, version, checker));
    out
}

/// Builds files in parallel against one index; each file's lines kept in its
/// log. `strict` as `build_into`.
pub(crate) fn build_files(files: Vec<PathBuf>, version: LuaVersion, ctx: &Ctx, strict: bool) -> Vec<(PathBuf, Outcome, Log)> {
    files
        .into_par_iter()
        .map(|p| {
            let mut log = Log::default();
            let r = build_into(&p, version, ctx, &mut log, strict);
            (p, r, log)
        })
        .collect()
}

/// The folder of a `.tlua`'s resource, the folder its imports are relative to
/// (a project's `src`, else the resource folder) and its path there.
fn module_place(path: &Path) -> Option<(PathBuf, PathBuf, String)> {
    if let Some((root, rel)) = cfx_lua_ide::project_split(path) {
        let src = root.join(cfx_lua_ide::PROJECT_SRC);
        return Some((root, src, rel.to_string_lossy().replace('\\', "/")));
    }
    let root = path.ancestors().skip(1).find(|d| d.join("fxmanifest.lua").is_file())?;
    Some((root.to_path_buf(), root.to_path_buf(), path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/")))
}

/// The `.tlua` files whose build reads a saved one: every file of its resource
/// for a project's manifest (the load order decides how imports read), the
/// files importing it for a module.
pub(crate) fn dependents(path: &Path) -> Vec<PathBuf> {
    use cfx_lua_ide::tlua_modules as tm;
    let Some((_, dir, rel)) = module_place(path) else { return Vec::new() };
    let manifest = |p: &Path| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("fxmanifest.tlua"));
    let mut files = Vec::new();
    collect_tlua(&dir, &mut files);
    files.retain(|f| f != path && !manifest(f));
    if manifest(path) {
        return files;
    }
    let key = tm::key_of(&rel);
    files
        .into_par_iter()
        .filter(|f| {
            let (Ok(text), Some(from)) = (std::fs::read_to_string(f), f.strip_prefix(&dir).ok().map(|r| r.to_string_lossy().replace('\\', "/"))) else { return false };
            if !text.contains("import") {
                return false;
            }
            let parse = cfx_lua_ide::parse_file(f, &text);
            let names = cfx_lua_ide::names(&parse, &text);
            tm::imports(&parse, &names).iter().any(|i| tm::resolve(&from, &i.path).is_some_and(|k| k.eq_ignore_ascii_case(&key)))
        })
        .collect()
}

/// Builds files in parallel against one index, printing each file's lines
/// together, in the files' order.
fn build_many(files: Vec<PathBuf>, version: LuaVersion, checker: &Checker) -> Vec<(PathBuf, Outcome)> {
    let done: Vec<(PathBuf, Outcome, Log)> = files
        .into_par_iter()
        .map(|p| {
            let mut log = Log::default();
            let r = build_into(&p, version, &checker.ctx(), &mut log, true);
            (p, r, log)
        })
        .collect();
    done.into_iter()
        .map(|(p, r, log)| {
            log.flush();
            (p, r)
        })
        .collect()
}

pub(crate) fn build_cmd(args: &[String]) {
    let o = options(args);
    let mut checker = Checker::new(&o);
    let version = checker.version(&o);
    let (mut built, mut unchanged, mut failed) = (0, 0, 0);
    for (_, outcome) in build_all(&o, version, &mut checker, &[]) {
        match outcome {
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
    w.announce = true;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        w.poll(&o, version, &mut checker);
    }
}

/// The modification times `watch` last saw, of the `.tlua` files under its
/// paths and of the `.lua` files that are no build of one.
#[derive(Default)]
struct Watch {
    seen: HashMap<PathBuf, SystemTime>,
    /// Print each built file as soon as it is written (the saved one first).
    announce: bool,
}

impl Watch {
    /// Puts every changed file into the index, a `.tlua` too (one built
    /// earlier in the order is checked against its new types), then builds
    /// every `.tlua` again when anything changed: one file's types can break
    /// or mend another's. Nothing changed, nothing is built (an empty list).
    fn poll(&mut self, o: &Options, version: LuaVersion, checker: &mut Checker) -> Vec<(PathBuf, Outcome)> {
        let mut found = Vec::new();
        for p in &o.paths {
            collect(p, &["tlua", "lua"], &mut found);
        }
        found.retain(|f| f.extension().is_some_and(|e| e == "tlua") || cfx_lua_ide::tlua_source(f).is_none());
        let mut current = HashMap::new();
        let mut changed = false;
        let mut edited = Vec::new();
        for f in found {
            let Ok(modified) = std::fs::metadata(&f).and_then(|m| m.modified()) else { continue };
            if self.seen.get(&f) != Some(&modified) {
                changed = true;
                if let Ok(text) = std::fs::read_to_string(&f) {
                    checker.update(&f, &text);
                }
                edited.push(f.clone());
            }
            current.insert(f, modified);
        }
        let first = !self.seen.is_empty();
        changed |= current.len() != self.seen.len();
        self.seen = current;
        if !changed {
            return Vec::new();
        }
        // A saved `.tlua` is written at once; then every file again (one
        // file's types can break or mend another's), in parallel.
        let mut out = Vec::new();
        let edited: Vec<PathBuf> = edited.into_iter().filter(|f| first && f.extension().is_some_and(|e| e == "tlua") && !f.file_name().is_some_and(|n| n.eq_ignore_ascii_case("fxmanifest.tlua"))).collect();
        let announce = |done: &[(PathBuf, Outcome)]| {
            for (path, _) in done.iter().filter(|(_, r)| *r == Outcome::Built && self.announce) {
                println!("built {}", cfx_lua_ide::tlua_output(path).display());
            }
        };
        if !edited.is_empty() {
            out.extend(build_many(edited.clone(), version, checker));
            announce(&out);
        }
        // A project's manifest first: a new one is read with the workspace again.
        let rest = build_all(o, version, checker, &edited);
        announce(&rest);
        out.extend(rest);
        out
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
        let checker = Checker::new(&o);
        let a = app.join("a.tlua");
        let (errors, silenced) = checker.ctx().errors(&a, bad);
        assert_eq!(errors.iter().map(|e| e.code).collect::<Vec<_>>(), ["assign-type-mismatch"]);
        assert_eq!(silenced, 0);
        assert!(build_file(&a, LuaVersion::Lua54, &checker) == Outcome::Failed);
        assert!(!app.join("a.lua").exists());
        // Silenced, it builds and the silenced error is counted.
        let quiet = format!("---@diagnostic disable-next-line: assign-type-mismatch\n{bad}");
        let (errors, silenced) = checker.ctx().errors(&a, &quiet);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(silenced, 1);
        // Off for the file: types are not checked at build.
        let off = format!("---@tlua nostrict\n{bad}");
        write(&app, "a.tlua", &off);
        assert!(build_file(&a, LuaVersion::Lua54, &checker) == Outcome::Built);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_type_only_edit_stamps_the_built_file() {
        let root = std::env::temp_dir().join(format!("cfx-build-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'a.lua'\n");
        let app = root.join("app");
        write(&app, "a.tlua", "local n: number = 1\nprint(n)\n");
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let mut checker = Checker::new(&o);
        let a = app.join("a.tlua");
        assert!(build_file(&a, LuaVersion::Lua54, &checker) == Outcome::Built);
        let lua = app.join("a.lua");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&lua).unwrap().set_modified(old).unwrap();
        // The type changes, the Lua does not.
        write(&app, "a.tlua", "local n: integer = 1\nprint(n)\n");
        checker.update(&a, "local n: integer = 1\nprint(n)\n");
        assert!(build_file(&a, LuaVersion::Lua54, &checker) == Outcome::Unchanged);
        let time = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert!(time(&lua) >= time(&a));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn modules_build_to_a_registry_table() {
        let root = std::env::temp_dir().join(format!("cfx-build-modules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n");
        let app = root.join("app");
        write(
            &app,
            "shared/utils.tlua",
            "export interface Item { name: string, price: number }\nexport function getPrice(item: Item): number return item.price end\nexport local TAX, RATE = 0.18, 2\nexport local count = 0\nexport function bump() count = count + 1 end\nexport local function half(n: number): number return n / 2 end\n",
        );
        write(
            &app,
            "client/shop.tlua",
            "import {\n    getPrice, TAX,\n    count, Item, half\n} from '../shared/utils'\nimport * as u from '../shared/utils'\nlocal it: Item = { name = 'a', price = 2 }\nprint(getPrice(it) * (1 + TAX), count, half(4), u.RATE)\n",
        );
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let checker = Checker::new(&o);
        for f in ["shared/utils.tlua", "client/shop.tlua"] {
            assert!(build_file(&app.join(f), LuaVersion::Lua54, &checker) == Outcome::Built, "{f}");
        }
        let utils = std::fs::read_to_string(app.join("shared/utils.lua")).unwrap();
        let shop = std::fs::read_to_string(app.join("client/shop.lua")).unwrap();
        let lines: Vec<&str> = utils.lines().collect();
        // The six lines and the build note.
        assert_eq!(lines.len(), 7, "{utils:?}");
        assert_eq!(lines[0].trim_end(), "__tlua = __tlua or {} local __tlua_m = __tlua['app/shared/utils'] or {} __tlua['app/shared/utils'] = __tlua_m;");
        assert!(lines[1].starts_with("local function getPrice(item)") && lines[1].ends_with(" __tlua_m.getPrice = getPrice;"), "{utils}");
        assert_eq!(lines[2], "local TAX, RATE = 0.18, 2 __tlua_m.TAX = TAX; __tlua_m.RATE = RATE;");
        assert_eq!(lines[3], "local count = 0 __tlua_m.count = count;");
        // `count` is assigned again: the table follows it.
        assert!(lines[4].contains("count = count + 1 __tlua_m.count = count;"), "{utils}");
        assert!(lines[5].starts_with("local function half(n)") && lines[5].ends_with(" __tlua_m.half = half;"), "{utils}");
        let lines: Vec<&str> = shop.lines().collect();
        // The import keeps its four lines.
        assert_eq!(lines.len(), 8, "{shop:?}");
        // `count` is read through the module's table, kept in a local.
        assert_eq!(lines[0], "local __utils = __tlua['app/shared/utils'] local getPrice, TAX, half = __tlua['app/shared/utils'].getPrice, __tlua['app/shared/utils'].TAX, __tlua['app/shared/utils'].half");
        assert_eq!(lines[4], "local u = __tlua['app/shared/utils']");
        assert_eq!(lines[6], "print(getPrice(it) * (1 + TAX), __utils.count, half(4), u.RATE)");
        // The output runs: the module's table holds the exports.
        let check = |path: &Path| {
            let text = std::fs::read_to_string(path).unwrap();
            let p = cfx_lua_syntax::parse(&text);
            assert!(p.errors().is_empty(), "{}: {:?}", path.display(), p.errors());
        };
        check(&app.join("shared/utils.lua"));
        check(&app.join("client/shop.lua"));

        let errors = |manifest: &str, shop: &str| -> Vec<String> {
            write(&root, "app/fxmanifest.lua", manifest);
            write(&app, "client/shop.tlua", shop);
            let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
            let checker = Checker::new(&o);
            let path = app.join("client/shop.tlua");
            let parse = cfx_lua_syntax::parse_tlua(shop);
            let names = cfx_lua_ide::names(&parse, shop);
            checker.ctx().modules(&path, shop, &parse, &names).err().unwrap_or_default().into_iter().map(|(_, m)| m).collect()
        };
        // An unknown name and a write to an import.
        let msgs = errors("shared_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n", "import { getPrice, nope } from '../shared/utils'\ngetPrice = nil\n");
        assert!(msgs.iter().any(|m| m.contains("exports no `nope`")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("cannot be assigned")), "{msgs:?}");
        // `+=` is a write too.
        let msgs = errors("shared_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n", "import { count } from '../shared/utils'\ncount += 1\n");
        assert!(msgs.iter().any(|m| m.contains("cannot be assigned")), "{msgs:?}");
        // The file name's case counts, on Windows as on Linux.
        let msgs = errors("shared_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n", "import { getPrice } from '../shared/Utils'\n");
        assert!(msgs.iter().any(|m| m.contains("No module `../shared/Utils`")), "{msgs:?}");
        // Shared scripts load first on each side: listed after, still before.
        let msgs = errors("client_script 'client/shop.lua'\nshared_script 'shared/utils.lua'\n", "import { getPrice } from '../shared/utils'\n");
        assert!(msgs.is_empty(), "{msgs:?}");
        // The module listed after the file on its side.
        let msgs = errors("client_script 'client/shop.lua'\nclient_script 'shared/utils.lua'\n", "import { getPrice } from '../shared/utils'\nprint(getPrice)\n");
        assert!(msgs.iter().any(|m| m.contains("loads after this file on the client side")), "{msgs:?}");
        // Read only inside a function: it runs after every file has loaded.
        let msgs = errors("client_script 'client/shop.lua'\nclient_script 'shared/utils.lua'\n", "import { getPrice } from '../shared/utils'\nlocal function f() return getPrice() end\nprint(f)\n");
        assert!(msgs.is_empty(), "{msgs:?}");
        // Not loaded on the file's side.
        let msgs = errors("server_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n", "import { getPrice } from '../shared/utils'\n");
        assert!(msgs.iter().any(|m| m.contains("not loaded on the client side")), "{msgs:?}");
        // Two modules importing each other: one of them loads second.
        write(&app, "shared/utils.tlua", "import { s } from '../client/shop'\nexport function getPrice(): number return 1 end\nprint(s)\n");
        let msgs = errors("shared_script 'shared/utils.lua'\nclient_script 'client/shop.lua'\n", "import { getPrice } from '../shared/utils'\nexport local s = 1\n");
        assert!(msgs.is_empty(), "{msgs:?}");
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let checker = Checker::new(&o);
        let path = app.join("shared/utils.tlua");
        let text = std::fs::read_to_string(&path).unwrap();
        let parse = cfx_lua_syntax::parse_tlua(&text);
        let names = cfx_lua_ide::names(&parse, &text);
        let msgs: Vec<String> = checker.ctx().modules(&path, &text, &parse, &names).unwrap_err().into_iter().map(|(_, m)| m).collect();
        assert!(msgs.iter().any(|m| m.contains("loads after this file on the client side")), "{msgs:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Lua reads `x` newline `(f)(y)` as one call: whatever the build leaves
    /// before a line starting with `(` must end the statement.
    #[test]
    fn built_modules_keep_statements_apart() {
        let root = std::env::temp_dir().join(format!("cfx-build-apart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "it's/fxmanifest.lua", "shared_script 'u.lua'\nshared_script 'm.lua'\nshared_script 'd.lua'\n");
        let app = root.join("it's");
        // A BOM and a `#!` line come first; `+=` makes `n` live.
        write(&app, "u.tlua", "\u{feff}#!/bin/lua\n(print)('start')\nexport local A = 1\nexport type T = number\nexport local n = 0\nexport function bump() n += 1 end\n");
        write(
            &app,
            "m.tlua",
            "import { A } from './u'\n(print)(A)\nlocal g = print\nimport { T } from './u'\n(print)('x')\ndeclare event 'shop:buy'(item: string)\n(print)('y')\nimport { n } from './u'\nprint(n)\n",
        );
        // A doc block above the first code stays with that code.
        write(&app, "d.tlua", "-- doubles\n---@deprecated\nexport function twice(x: integer): integer return x * 2 end\n");
        // A copy in a tool's dot folder is neither built nor migrated.
        write(&app, ".claude/worktrees/w/u.tlua", "export local A = 1\n");
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        assert_eq!(files(&o).len(), 3, "{:?}", files(&o));
        let checker = Checker::new(&o);
        for f in ["u.tlua", "m.tlua", "d.tlua"] {
            assert!(build_file(&app.join(f), LuaVersion::Lua54, &checker) == Outcome::Built, "{f}");
        }
        let u = std::fs::read_to_string(app.join("u.lua")).unwrap();
        let lines: Vec<&str> = u.lines().collect();
        assert_eq!(lines[0], "\u{feff}#!/bin/lua", "{u:?}");
        assert_eq!(lines[1], "__tlua = __tlua or {} local __tlua_m = __tlua['it\\'s/u'] or {} __tlua['it\\'s/u'] = __tlua_m; (print)('start')", "{u:?}");
        assert!(lines[5].contains("n += 1 __tlua_m.n = n;"), "{u:?}");
        let m = std::fs::read_to_string(app.join("m.lua")).unwrap();
        let lines: Vec<&str> = m.lines().collect();
        assert_eq!(lines[0], "local A = __tlua['it\\'s/u'].A;", "{m:?}");
        // A `;` only before a line starting with `(`.
        assert_eq!(lines[3], ";", "{m:?}");
        assert_eq!(lines[5], ";", "{m:?}");
        assert_eq!(lines[7], "local __u = __tlua['it\\'s/u']", "{m:?}");
        // `n` is read through the module's table: it follows `bump`.
        assert_eq!(lines[8], "print(__u.n)", "{m:?}");
        let d = std::fs::read_to_string(app.join("d.lua")).unwrap();
        let lines: Vec<&str> = d.lines().collect();
        assert_eq!(lines[0], "__tlua = __tlua or {} local __tlua_m = __tlua['it\\'s/d'] or {} __tlua['it\\'s/d'] = __tlua_m; -- doubles", "{d:?}");
        assert_eq!(lines[1], "---@deprecated", "{d:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A project: sources under `src`, built into the resource folder at the
    /// same paths, `src/fxmanifest.tlua` into `fxmanifest.lua`; modules keyed
    /// by where they are built, so imports resolve as in a flat resource.
    #[test]
    fn a_project_builds_from_src_into_the_resource() {
        let root = std::env::temp_dir().join(format!("cfx-build-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("app");
        write(&app, "src/fxmanifest.tlua", "fx_version 'cerulean'\ngame 'gta5'\nshared_script 'shared/utils.lua'\nclient_script 'client/main.lua'\n");
        write(&app, "src/shared/utils.tlua", "export function double(n: integer): integer return n * 2 end\n");
        write(&app, "src/client/main.tlua", "import { double } from '../shared/utils'\nlocal n: integer = double(2)\nprint(n)\n");
        let o = Options { paths: vec![app.clone()], version: None, roots: Vec::new() };
        let mut checker = Checker::new(&o);
        let version = checker.version(&o);
        let outcomes: Vec<(String, bool)> = build_all(&o, version, &mut checker, &[])
            .into_iter()
            .map(|(p, r)| (p.strip_prefix(&app).unwrap().to_string_lossy().replace('\\', "/"), r == Outcome::Built))
            .collect();
        assert!(outcomes.iter().all(|(_, b)| *b), "{outcomes:?}");
        let read = |rel: &str| std::fs::read_to_string(app.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert!(read("fxmanifest.lua").starts_with("fx_version 'cerulean'"));
        assert!(read("fxmanifest.lua").trim_end().ends_with("-- built from fxmanifest.tlua by cfx-lua-ls"));
        assert!(read("shared/utils.lua").contains("__tlua['app/shared/utils'] = __tlua_m"), "{}", read("shared/utils.lua"));
        assert!(read("client/main.lua").starts_with("local double = __tlua['app/shared/utils'].double\n"), "{}", read("client/main.lua"));
        // Read back as a workspace: nothing reported, the built files stand for nothing.
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let config = crate::config::Diagnostics::default();
        for rel in ["src/fxmanifest.tlua", "src/shared/utils.tlua", "src/client/main.tlua", "fxmanifest.lua", "client/main.lua"] {
            let path = app.join(rel);
            let found = crate::check::diagnose(&ws, &path, &read(rel), &config);
            assert!(found.is_empty(), "{rel}: {:?}", found.iter().map(|f| (&f.code, &f.message)).collect::<Vec<_>>());
        }
        // A hand-written manifest is never overwritten: it is moved to `src` first.
        write(&app, "fxmanifest.lua", "fx_version 'cerulean'\n");
        assert!(build_file(&app.join("src/fxmanifest.tlua"), version, &checker) == Outcome::Failed);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn watch_rebuilds_what_another_file_breaks_and_mends() {
        let root = std::env::temp_dir().join(format!("cfx-build-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nclient_script 'a.lua'\nclient_script 'z.lua'\nclient_script 'b.lua'\n");
        let app = root.join("app");
        let good = "export function Get(): integer return 1 end\n";
        write(&app, "a.tlua", good);
        write(&app, "b.tlua", "import { Get } from './a'\nlocal n: integer = Get()\nprint(n)\n");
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
        touch("a.tlua", "export function Get(): string return 'x' end\n", 10);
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
        // `z` loads before `b` but builds after it (by name) and changes a
        // type `b` reads: `b` fails in the same round, checked against the
        // new `z`.
        touch("z.tlua", "export function Late(): integer return 1 end\n", 50);
        touch("b.tlua", "import { Late } from './z'\nlocal n: integer = Late()\nprint(n)\n", 50);
        assert_eq!(outcome(&w.poll(&o, LuaVersion::Lua54, &mut checker), "b.tlua"), Some(false));
        touch("z.tlua", "export function Late(): string return '' end\n", 60);
        assert_eq!(outcome(&w.poll(&o, LuaVersion::Lua54, &mut checker), "b.tlua"), Some(true));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
