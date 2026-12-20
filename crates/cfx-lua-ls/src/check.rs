//! `cfx-lua-ls check <folder-or-file>...`: every diagnostic the server would show,
//! for the terminal (`text`), for tools and AI agents (`json`) or for code
//! scanning (`sarif`). Exit code 1 when a diagnostic reaches `--fail-on`, or the
//! type coverage is under `--min-coverage`.

use cfx_lua_ide::lint::{Lint, RULES, Severity};
use cfx_lua_ide::workspace::{Workspace, lint_file};
use cfx_lua_ide::{TextRange, TextSize};
use line_index::LineIndex;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// `[line, column, end line, end column]`, 1-based, columns in characters.
pub(crate) type Span = [u32; 4];

/// A fix's title and edits.
pub(crate) type FoundFix = (String, Vec<(Span, String)>);

/// One diagnostic with 1-based lines and columns (columns count characters).
#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub(crate) file: PathBuf,
    pub(crate) range: Span,
    pub(crate) severity: Severity,
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) fix: Option<FoundFix>,
}

pub(crate) fn position(index: &LineIndex, text: &str, offset: TextSize) -> (u32, u32) {
    let lc = index.line_col(offset.min(index.len()));
    let line_start = index.line(lc.line).map_or(0, |r| usize::from(r.start()));
    let col = text[line_start..line_start + lc.col as usize].chars().count() as u32;
    (lc.line + 1, col + 1)
}

pub(crate) fn span(index: &LineIndex, text: &str, r: TextRange) -> Span {
    let (a, b) = position(index, text, r.start());
    let (c, d) = position(index, text, r.end());
    [a, b, c, d]
}

/// Syntax errors and lint results for one file's text.
pub(crate) fn diagnose(ws: &Workspace, path: &Path, text: &str, config: &crate::config::Diagnostics) -> Vec<Found> {
    if cfx_lua_ide::is_escrow(text) || cfx_lua_ide::workspace::built_from_tlua(path) {
        return Vec::new();
    }
    let parse = cfx_lua_ide::parse_file(path, text);
    let index = LineIndex::new(text);
    let mut out: Vec<Found> = cfx_lua_ide::syntax_diagnostics(&parse, config.lint.lua_version)
        .into_iter()
        .map(|d| Found {
            file: path.to_path_buf(),
            range: span(&index, text, d.range),
            severity: Severity::Error,
            code: d.code,
            message: d.message,
            fix: None,
        })
        .collect();
    if config.enable {
        let names = cfx_lua_ide::names(&parse, text);
        let mut lints = lint_file(ws, path, &parse, text, &names, &config.lint);
        if config.lint.severity.get("codestyle-check").is_some_and(Option::is_some) {
            let style = crate::lsp::format::file_style(path, &config.format_default, &config.folders);
            lints.extend(cfx_lua_ide::lint::codestyle(&parse, text, &style, &config.lint));
        }
        out.extend(lints.iter().map(|l| found(path, &index, text, l)));
    }
    out
}

pub(crate) fn found(path: &Path, index: &LineIndex, text: &str, l: &Lint) -> Found {
    Found {
        file: path.to_path_buf(),
        range: span(index, text, l.range),
        severity: l.severity,
        code: l.code.to_string(),
        message: l.message.clone(),
        fix: l.fix.as_ref().map(|f| {
            (f.title.clone(), f.edits.iter().map(|(r, t)| (span(index, text, *r), t.clone())).collect())
        }),
    }
}

pub(crate) fn severity_name(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information => "information",
        Severity::Hint => "hint",
    }
}

pub(crate) fn to_json(f: &Found, base: &Path) -> Value {
    let [line, column, end_line, end_column] = f.range;
    let mut v = json!({
        "file": relative(&f.file, base),
        "line": line, "column": column, "endLine": end_line, "endColumn": end_column,
        "severity": severity_name(f.severity),
        "code": f.code,
        "message": f.message,
    });
    if let Some((title, edits)) = &f.fix {
        let edits: Vec<Value> = edits
            .iter()
            .map(|([a, b, c, d], t)| json!({ "line": a, "column": b, "endLine": c, "endColumn": d, "newText": t }))
            .collect();
        v["fix"] = json!({ "title": title, "edits": edits });
    }
    v
}

/// Diagnostics for an AI agent, in few tokens: by file, errors first, each
/// with its source line and the fix's text when it has one. `limit` caps the
/// list; the rest are counted by code.
pub(crate) fn agent_text(found: &[Found], base: &Path, limit: usize) -> String {
    use std::fmt::Write;
    let mut sorted: Vec<&Found> = found.iter().collect();
    sorted.sort_by(|a, b| (&a.file, a.severity, a.range).cmp(&(&b.file, b.severity, b.range)));
    let mut out = String::new();
    let mut file: Option<&Path> = None;
    let mut lines: Vec<String> = Vec::new();
    for f in sorted.iter().take(limit) {
        if file != Some(f.file.as_path()) {
            file = Some(&f.file);
            let text = std::fs::read(&f.file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            lines = text.lines().map(str::to_string).collect();
            let _ = writeln!(out, "{}", relative(&f.file, base));
        }
        let [l, c, ..] = f.range;
        let _ = writeln!(out, "  {l}:{c} {} [{}] {}", severity_name(f.severity), f.code, f.message);
        if let Some(src) = lines.get(l as usize - 1).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let src: String = src.chars().take(120).collect();
            let _ = writeln!(out, "    > {src}");
        }
        if let Some((title, edits)) = &f.fix {
            match edits.as_slice() {
                [([a, b, c, d], t)] if t.len() <= 120 && !t.contains('\n') => {
                    let _ = writeln!(out, "    fix: {title}: {a}:{b}-{c}:{d} -> `{t}`");
                }
                _ => {
                    let _ = writeln!(out, "    fix: {title}");
                }
            }
        }
    }
    if sorted.len() > limit {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for f in &sorted[limit..] {
            match counts.iter_mut().find(|(c, _)| *c == f.code) {
                Some((_, n)) => *n += 1,
                None => counts.push((&f.code, 1)),
            }
        }
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let list: Vec<String> = counts.iter().map(|(c, n)| format!("{c} {n}")).collect();
        let _ = writeln!(out, "... {} more: {}", sorted.len() - limit, list.join(", "));
    }
    out
}

fn relative(path: &Path, base: &Path) -> String {
    // `./a.lua` (a scan of `.`) is `a.lua`: code scanning resolves it against the repository.
    let p: PathBuf = path.strip_prefix(base).unwrap_or(path).components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
    p.to_string_lossy().replace('\\', "/")
}

/// The files a set of paths covers, with the workspace that gives them context.
pub(crate) fn load(paths: &[PathBuf]) -> (Workspace, Vec<PathBuf>) {
    load_from(paths, true)
}

/// [`load`]; `imports: false` reads only the paths (`stream` audits what it is given).
fn load_from(paths: &[PathBuf], imports: bool) -> (Workspace, Vec<PathBuf>) {
    let folders: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
    let mut ws = Workspace::scan(&folders);
    let mut files = ws.lua_files();
    if imports {
        add_server_library(&mut ws, &folders);
    }
    for p in paths.iter().filter(|p| p.is_file()) {
        ws.ensure(p);
        if let Ok(text) = std::fs::read_to_string(p) {
            ws.update(p, &text);
        }
        files.push(p.clone());
    }
    files.sort();
    files.dedup();
    (ws, files)
}

/// Reads, as library, the resources the checked ones import or depend on but
/// the paths do not hold (`@ox_lib/init.lua` when one resource is checked), and
/// what those import in turn, from the server folder around them (the nearest
/// folder named `resources`): as the editor reads them with the server folder
/// open, so their types reach the checked files. Their files are not checked.
fn add_server_library(ws: &mut Workspace, folders: &[PathBuf]) {
    let mut roots: Vec<PathBuf> = folders
        .iter()
        .filter_map(|f| {
            let f = std::path::absolute(f).ok()?;
            f.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("resources"))).map(Path::to_path_buf)
        })
        .collect();
    roots.sort();
    roots.dedup();
    if roots.is_empty() {
        return;
    }
    let mut asked: Vec<String> = Vec::new();
    loop {
        let wanted: Vec<String> = ws.missing_imports().into_iter().filter(|n| !asked.contains(n)).collect();
        if wanted.is_empty() {
            return;
        }
        asked.extend(wanted.iter().cloned());
        let mut found = Vec::new();
        for root in &roots {
            find_resources(root, &wanted, &mut found);
        }
        if found.is_empty() {
            return;
        }
        ws.add_library(&found.into_iter().map(|(_, p)| p).collect::<Vec<_>>());
    }
}

/// The first folder found for each wanted name (a backup copy elsewhere in the
/// tree is not read too), walking folders in name order so every platform
/// finds the same one (`read_dir` order is the file system's).
fn find_resources(dir: &Path, wanted: &[String], found: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if wanted.contains(&name) && (path.join("fxmanifest.lua").is_file() || path.join("__resource.lua").is_file()) {
            if !found.iter().any(|(n, _)| *n == name) {
                found.push((name, path));
            }
        } else if !cfx_lua_ide::workspace::skipped_dir(&name) {
            find_resources(&path, wanted, found);
        }
    }
}

/// The text with the quick fixes of the lints at `min` or above applied (those
/// that do not overlap); `None` when nothing changes. Files with syntax errors and
/// escrow files are never touched.
pub(crate) fn fix_text(
    ws: &Workspace,
    path: &Path,
    text: &str,
    config: &crate::config::Diagnostics,
    min: Severity,
) -> Option<(String, usize)> {
    if !config.enable || cfx_lua_ide::is_escrow(text) || cfx_lua_ide::workspace::built_from_tlua(path) {
        return None;
    }
    let parse = cfx_lua_ide::parse_file(path, text);
    if !parse.errors_in(config.lint.lua_version).is_empty() {
        return None;
    }
    let names = cfx_lua_ide::names(&parse, text);
    let lints: Vec<Lint> =
        lint_file(ws, path, &parse, text, &names, &config.lint).into_iter().filter(|l| l.severity <= min).collect();
    let (out, n) = cfx_lua_ide::lint::apply_fixes(text, &lints);
    // A fix never lands in a `.tlua` type (those rules skip type syntax), but
    // for the rules that write one: a result that no longer parses, or whose
    // types changed otherwise, is not written.
    if parse.is_tlua() {
        let typing: Vec<Lint> = lints.iter().filter(|l| cfx_lua_ide::lint::TYPE_FIX_CODES.contains(&l.code)).cloned().collect();
        let (typed, _) = cfx_lua_ide::lint::apply_fixes(text, &typing);
        if !cfx_lua_ide::parse_file(path, &out).errors_in(config.lint.lua_version).is_empty() || cfx_lua_fmt::tlua_types(&typed) != cfx_lua_fmt::tlua_types(&out) {
            return None;
        }
    }
    (n > 0).then_some((out, n))
}

fn level(s: &str) -> Option<Severity> {
    Severity::parse(s)
}

pub(crate) fn check_cmd(args: &[String]) {
    let mut format = "text".to_string();
    let mut all_files = false;
    let mut fix = false;
    let mut strict = false;
    let mut coverage = false;
    let mut min_coverage: Option<f64> = None;
    let mut min = Severity::Warning;
    let mut fail_on: Option<Severity> = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| -> String {
            it.next().cloned().unwrap_or_else(|| {
                eprintln!("cfx-lua-ls: {name} needs a value");
                std::process::exit(2);
            })
        };
        match a.as_str() {
            "--format" => format = value("--format"),
            "--level" => min = level(&value("--level")).unwrap_or_else(|| usage()),
            "--fail-on" => fail_on = Some(level(&value("--fail-on")).unwrap_or_else(|| usage())),
            "--all-files" => all_files = true,
            "--fix" => fix = true,
            "--strict" => strict = true,
            "--coverage" => coverage = true,
            "--min-coverage" => {
                min_coverage = Some(value("--min-coverage").trim_end_matches('%').parse().unwrap_or_else(|_| usage()));
                coverage = true;
            }
            s if s.starts_with("--") => usage(),
            _ => paths.push(PathBuf::from(a)),
        }
    }
    if paths.is_empty() {
        usage();
    }
    let started = std::time::Instant::now();
    let (mut ws, mut files) = load(&paths);
    // Files no manifest loads (notes, examples, templates saved as .lua) are left
    // out unless asked for or named on the command line.
    let before = files.len();
    if !all_files {
        files.retain(|f| checked(&ws, f, &paths));
    }
    let skipped = before - files.len();
    let folders: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
    let mut config = crate::config::load(&folders, None);
    crate::config::use_plugins(&mut ws, &config);
    // `--strict`: `cfx.strict` (TypeScript's `strict`), and warnings fail.
    if strict {
        crate::config::apply(&mut config, &json!({ "cfx.strict": true }));
    }
    let fail_on = fail_on.unwrap_or(if strict { Severity::Warning } else { Severity::Error });
    // `--coverage`: `no-unknown` counts the locals of unknown type; shown only
    // when the settings turn it on.
    let show_unknown = config.lint.severity.get("no-unknown").is_some_and(Option::is_some) && !config.lint.disable.contains("no-unknown");
    if coverage && !show_unknown {
        config.lint.disable.remove("no-unknown");
        config.lint.severity.insert("no-unknown".to_string(), Some(Severity::Hint));
    }
    if fix {
        // Only UTF-8 files: a lossy read written back would change the bytes.
        let done: Vec<usize> = files
            .par_iter()
            .filter_map(|f| {
                let text = String::from_utf8(std::fs::read(f).ok()?).ok()?;
                let (out, n) = fix_text(&ws, f, &text, &config, min)?;
                std::fs::write(f, out).ok()?;
                Some(n)
            })
            .collect();
        eprintln!("{} fixes applied in {} files", done.iter().sum::<usize>(), done.len());
    }
    let per_file: Vec<(Vec<Found>, usize)> = files
        .par_iter()
        .map(|f| {
            let text = std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let locals = if coverage { typed_locals(f, &text) } else { 0 };
            (diagnose(&ws, f, &text, &config), locals)
        })
        .collect();
    let cover = coverage.then(|| Coverage::of(&ws, &files, &per_file));
    let mut found: Vec<Found> = per_file
        .into_iter()
        .flat_map(|(f, _)| f)
        .filter(|f| f.severity <= min && (show_unknown || f.code != "no-unknown"))
        .collect();
    found.sort_by(|a, b| (&a.file, a.range).cmp(&(&b.file, b.range)));
    let base = std::env::current_dir().unwrap_or_default();
    match format.as_str() {
        "json" => {
            let mut summary = json!({ "files": files.len(), "skipped": skipped });
            for s in [Severity::Error, Severity::Warning, Severity::Information, Severity::Hint] {
                summary[severity_name(s)] = json!(found.iter().filter(|f| f.severity == s).count());
            }
            if let Some(c) = &cover {
                summary["coverage"] = c.to_json();
            }
            let list: Vec<Value> = found.iter().map(|f| to_json(f, &base)).collect();
            println!("{}", json!({ "diagnostics": list, "summary": summary }));
        }
        "sarif" => println!("{}", sarif(&found, &base)),
        "agent" => print!("{}", agent_text(&found, &base, 50)),
        "text" => {
            for f in &found {
                let [l, c, ..] = f.range;
                println!("{}:{l}:{c}: {} [{}] {}", relative(&f.file, &base), severity_name(f.severity), f.code, f.message);
            }
            let mut counts: Vec<(&str, usize)> = Vec::new();
            for f in &found {
                match counts.iter_mut().find(|(c, _)| *c == f.code) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((&f.code, 1)),
                }
            }
            counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            eprintln!(
                "{} files, {} resources, {} diagnostics in {:.2?}",
                files.len(),
                ws.own_resource_count(),
                found.len(),
                started.elapsed()
            );
            if skipped > 0 {
                eprintln!("{skipped} files no manifest loads were skipped (--all-files checks them)");
            }
            for (code, n) in counts {
                eprintln!("  {n:>6}  {code}");
            }
            if let Some(c) = &cover {
                c.print();
            }
        }
        _ => usage(),
    }
    let low = cover.as_ref().zip(min_coverage).is_some_and(|(c, m)| c.percent() < m);
    if low {
        eprintln!("type coverage {:.1}% is under --min-coverage {}%", cover.as_ref().map_or(0.0, Coverage::percent), min_coverage.unwrap_or(0.0));
    }
    if low || found.iter().any(|f| f.severity <= fail_on) {
        std::process::exit(1);
    }
}

/// The locals `no-unknown` looks at (not `_`): what the coverage counts.
fn typed_locals(path: &Path, text: &str) -> usize {
    if cfx_lua_ide::is_escrow(text) {
        return 0;
    }
    let parse = cfx_lua_ide::parse_file(path, text);
    let names = cfx_lua_ide::names(&parse, text);
    names.decls.iter().filter(|d| matches!(d.kind, cfx_lua_ide::DeclKind::Local | cfx_lua_ide::DeclKind::ForVar) && d.name != "_").count()
}

/// Type coverage (TypeScript's `type-coverage`): the share of locals whose
/// type the inference knows, overall and by resource.
struct Coverage {
    locals: usize,
    unknown: usize,
    /// (resource, locals, unknown), most unknown locals first.
    resources: Vec<(String, usize, usize)>,
}

impl Coverage {
    fn of(ws: &Workspace, files: &[PathBuf], per_file: &[(Vec<Found>, usize)]) -> Coverage {
        let mut by: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
        for (f, (found, locals)) in files.iter().zip(per_file) {
            let unknown = found.iter().filter(|x| x.code == "no-unknown").count();
            let res = ws.info(f).resource.clone().unwrap_or_else(|| "(no resource)".to_string());
            let e = by.entry(res).or_default();
            e.0 += locals;
            e.1 += unknown.min(*locals);
        }
        let mut resources: Vec<(String, usize, usize)> = by.into_iter().filter(|(_, (l, _))| *l > 0).map(|(r, (l, u))| (r, l, u)).collect();
        resources.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        Coverage { locals: resources.iter().map(|r| r.1).sum(), unknown: resources.iter().map(|r| r.2).sum(), resources }
    }

    fn percent(&self) -> f64 {
        if self.locals == 0 { 100.0 } else { 100.0 * (self.locals - self.unknown) as f64 / self.locals as f64 }
    }

    fn print(&self) {
        eprintln!("type coverage: {:.1}% ({} of {} locals typed)", self.percent(), self.locals - self.unknown, self.locals);
        for (r, l, u) in self.resources.iter().filter(|r| r.2 > 0).take(10) {
            eprintln!("  {:>5.1}%  {r} ({u} of {l} unknown)", 100.0 * (l - u) as f64 / *l as f64);
        }
    }

    fn to_json(&self) -> Value {
        let resources: Vec<Value> = self.resources.iter().map(|(r, l, u)| json!({ "resource": r, "locals": l, "unknown": u })).collect();
        json!({ "percent": (self.percent() * 10.0).round() / 10.0, "locals": self.locals, "unknown": self.unknown, "resources": resources })
    }
}

fn sarif(found: &[Found], base: &Path) -> Value {
    let level = |s: Severity| match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information | Severity::Hint => "note",
    };
    let rules: Vec<Value> = RULES
        .iter()
        .map(|(id, s)| {
            json!({
                "id": id,
                "shortDescription": { "text": cfx_lua_ide::lint::describe(id).unwrap_or_default() },
                "defaultConfiguration": { "level": s.map_or("none", level) }
            })
        })
        .collect();
    let results: Vec<Value> = found
        .iter()
        .map(|f| {
            let [a, b, c, d] = f.range;
            json!({
                "ruleId": f.code,
                "level": level(f.severity),
                "message": { "text": f.message },
                "locations": [{ "physicalLocation": {
                    "artifactLocation": { "uri": relative(&f.file, base), "uriBaseId": "%SRCROOT%" },
                    "region": { "startLine": a, "startColumn": b, "endLine": c, "endColumn": d }
                } }]
            })
        })
        .collect();
    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": { "driver": {
                "name": "cfx-lua-ls",
                "version": env!("CARGO_PKG_VERSION"),
                "informationUri": "https://github.com/TGIANN/cfx-lua-ls",
                "rules": rules
            } },
            "columnKind": "unicodeCodePoints",
            "results": results
        }]
    })
}

fn usage() -> ! {
    eprintln!(
        "usage: cfx-lua-ls check <folder-or-file>... [--format text|json|sarif|agent] [--level error|warning|information|hint] [--fail-on error|warning|information|hint] [--all-files] [--fix] [--strict] [--coverage] [--min-coverage <percent>]"
    );
    std::process::exit(2);
}

/// `cfx-lua-ls stream <folder>...`: the stream folder audit
/// (`cfx_lua_ide::stream_audit`).
pub(crate) fn stream_cmd(args: &[String]) {
    let mut format = "text".to_string();
    let mut fail_on = Severity::Error;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--format" => format = it.next().cloned().unwrap_or_else(|| stream_usage()),
            "--fail-on" => fail_on = it.next().and_then(|s| level(s)).unwrap_or_else(|| stream_usage()),
            s if s.starts_with("--") => stream_usage(),
            _ => paths.push(PathBuf::from(a)),
        }
    }
    if paths.is_empty() {
        stream_usage();
    }
    let started = std::time::Instant::now();
    let (ws, _) = load_from(&paths, false);
    let report = cfx_lua_ide::stream_audit::audit(&ws);
    let base = std::env::current_dir().unwrap_or_default();
    let mib = |n: u64| n as f64 / f64::from(1 << 20);
    match format.as_str() {
        "json" => {
            let list: Vec<Value> = report
                .findings
                .iter()
                .map(|f| {
                    json!({ "file": relative(&f.path, &base), "resource": f.resource, "code": f.code,
                        "severity": severity_name(f.severity), "message": f.message })
                })
                .collect();
            println!(
                "{}",
                json!({ "findings": list, "summary": { "files": report.files, "encrypted": report.encrypted,
                    "virtualMiB": mib(report.virtual_bytes), "physicalMiB": mib(report.physical_bytes) } })
            );
        }
        "text" => {
            for f in &report.findings {
                println!("{}: {} [{}] {}", relative(&f.path, &base), severity_name(f.severity), f.code, f.message);
            }
            eprintln!(
                "{} stream files of {} resources ({} encrypted, not read), {:.0} MiB physical and {:.0} MiB virtual memory in the rest, {} findings in {:.2?}",
                report.files,
                ws.resource_count(),
                report.encrypted,
                mib(report.physical_bytes),
                mib(report.virtual_bytes),
                report.findings.len(),
                started.elapsed()
            );
            for (code, ..) in cfx_lua_ide::stream_audit::RULES {
                let n = report.findings.iter().filter(|f| f.code == code).count();
                if n > 0 {
                    eprintln!("  {n:>6}  {code}");
                }
            }
        }
        _ => stream_usage(),
    }
    if report.findings.iter().any(|f| f.severity <= fail_on) {
        std::process::exit(1);
    }
}

/// Whether `check` lints the file without `--all-files`: one a manifest loads,
/// one named on the command line, or a `.tlua` of a resource, whose types and
/// declarations are the resource's even when no manifest line loads its build
/// (`types/events.tlua`).
fn checked(ws: &Workspace, f: &Path, paths: &[PathBuf]) -> bool {
    let info = ws.info(f);
    paths.iter().any(|p| p == f) || info.loaded || (cfx_lua_ide::is_tlua(f) && info.resource.is_some())
}

fn stream_usage() -> ! {
    eprintln!("usage: cfx-lua-ls stream <folder>... [--format text|json] [--fail-on error|warning]");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_text_groups_by_file_with_source_and_fix() {
        let root = std::env::temp_dir().join(format!("cfx-agent-text-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("a.lua");
        std::fs::write(&file, "local x = 1\nprint(y)\n").unwrap();
        let at = |range: Span, severity, code: &str, fix: Option<FoundFix>| Found {
            file: file.clone(),
            range,
            severity,
            code: code.into(),
            message: format!("m {code}"),
            fix,
        };
        let found = vec![
            at([1, 7, 1, 8], Severity::Hint, "unused-local", None),
            at([2, 7, 2, 8], Severity::Warning, "undefined-global", Some(("Use `x`".into(), vec![([2, 7, 2, 8], "x".into())]))),
            at([2, 1, 2, 6], Severity::Error, "e3", None),
        ];
        let text = agent_text(&found, &root, 2);
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(
            text,
            "a.lua\n  2:1 error [e3] m e3\n    > print(y)\n  2:7 warning [undefined-global] m undefined-global\n    > print(y)\n    fix: Use `x`: 2:7-2:8 -> `x`\n... 1 more: unused-local 1\n"
        );
    }

    #[test]
    fn coverage_counts() {
        // Locals and loop variables, not `_`, parameters or local functions.
        assert_eq!(typed_locals(Path::new("a.lua"), "local a, _ = 1, 2\nfor i = 1, 2 do end\nlocal function f(p) local b = p end\n"), 3);
        let c = Coverage { locals: 8, unknown: 2, resources: Vec::new() };
        assert_eq!(c.percent(), 75.0);
        assert_eq!(Coverage { locals: 0, unknown: 0, resources: Vec::new() }.percent(), 100.0);
    }

    /// One resource checked alone: the library it imports, found in the server
    /// folder around it, types its callbacks; the library's files are not checked.
    #[test]
    fn single_resource_reads_its_imports() {
        let root = std::env::temp_dir().join(format!("cfx-check-imports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lib = root.join("resources/[libs]/lib1");
        let app = root.join("resources/[scripts]/app");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(lib.join("fxmanifest.lua"), "dependency 'lib2'\nserver_script 'init.lua'\n").unwrap();
        let lib2 = root.join("resources/[libs]/lib2");
        std::fs::create_dir_all(&lib2).unwrap();
        std::fs::write(lib2.join("fxmanifest.lua"), "server_script 'b.lua'\n").unwrap();
        std::fs::write(lib2.join("b.lua"), "Lib2 = {}\n").unwrap();
        let backup = root.join("resources/[zold]/lib1");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("fxmanifest.lua"), "server_script 'init.lua'\n").unwrap();
        std::fs::write(lib.join("init.lua"), "---@param cb fun(source: number)\nfunction Lib1Add(cb) end\n").unwrap();
        std::fs::write(app.join("fxmanifest.lua"), "server_scripts { '@lib1/init.lua', 's.lua' }\n").unwrap();
        let text = "Lib1Add(function(source) print(source + 1) end)\n";
        std::fs::write(app.join("s.tlua"), text).unwrap();
        let mut config = crate::config::Diagnostics::default();
        crate::config::apply(&mut config, &json!({ "cfx.strict": true }));
        let codes = |ws: &Workspace| diagnose(ws, &app.join("s.tlua"), text, &config).into_iter().map(|f| f.code).collect::<Vec<_>>();
        // Without the library the callback's parameter has no type.
        assert!(codes(&Workspace::scan(std::slice::from_ref(&app))).iter().any(|c| c == "implicit-any"));
        let (ws, files) = load(std::slice::from_ref(&app));
        // lib1, and lib2 that lib1 depends on; the backup copy of lib1 is not read.
        assert_eq!(ws.resource_count(), 3);
        assert_eq!(ws.own_resource_count(), 1);
        assert!(files.iter().all(|f| f.starts_with(&app)), "{files:?}");
        assert!(!codes(&ws).iter().any(|c| c == "implicit-any"), "{:?}", codes(&ws));
        // `stream` reads only what it is given.
        assert_eq!(load_from(std::slice::from_ref(&app), false).0.resource_count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `.tlua` of a resource no manifest line loads is checked (its types are
    /// the resource's); an unloaded `.lua` is still left out.
    #[test]
    fn unloaded_tlua_of_a_resource_is_checked() {
        let root = std::env::temp_dir().join(format!("cfx-check-unloaded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("app/types")).unwrap();
        std::fs::write(root.join("app/fxmanifest.lua"), "client_script 'c.lua'\n").unwrap();
        std::fs::write(root.join("app/c.lua"), "print(1)\n").unwrap();
        std::fs::write(root.join("app/types/t.tlua"), "interface A {\n    x: number\n}\n").unwrap();
        std::fs::write(root.join("app/notes.lua"), "print(2)\n").unwrap();
        let paths = vec![root.clone()];
        let (ws, files) = load(&paths);
        let mut kept: Vec<String> = files.iter().filter(|f| checked(&ws, f, &paths)).filter_map(|f| f.file_name()?.to_str().map(str::to_string)).collect();
        kept.sort();
        assert_eq!(kept, ["c.lua", "fxmanifest.lua", "t.tlua"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fixes_reach_tlua_files() {
        let root = std::env::temp_dir().join(format!("cfx-fix-tlua-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(root.join("app/fxmanifest.lua"), "client_script 'c.lua'\n").unwrap();
        let path = root.join("app/c.tlua");
        let text = "local function f(name: `T`): integer return 1 end\nCitizen.Wait(0)\nprint(f, `adder`)\n";
        std::fs::write(&path, text).unwrap();
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (out, _) = fix_text(&ws, &path, text, &crate::config::Diagnostics::default(), Severity::Hint).unwrap();
        // The type's backtick name stays; the code's hash and `Citizen.` are fixed.
        assert_eq!(out, "local function f(name: `T`): integer return 1 end\nWait(0)\nprint(f, joaat(\"adder\"))\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
