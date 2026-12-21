//! tgiann-lib's admin lib: `adminPanel/init.lua` loads its modules with
//! `load(LoadResourceFile(...))`, by the paths its `MODULES` table lists per
//! side (`shared`, `server`, `client`). Read from that table, so a module the
//! lib adds later comes with it.

use std::path::Path;

use crate::manifest::FileSide;
use crate::workspace::query::Q;

const ENTRY: &str = "adminPanel/init.lua";

/// Adds the modules of the admin lib a state on `side` runs, when the state
/// sees the lib's `init.lua`.
pub(super) fn state_files<'a>(q: &Q<'a>, side: FileSide, files: &mut Vec<&'a str>) {
    let Some(id) = files.iter().find_map(|f| {
        q.file_place(f)
            .filter(|(id, rel)| rel.eq_ignore_ascii_case(ENTRY) && is_lib(q.resource_root(*id)))
            .map(|(id, _)| id)
    }) else {
        return;
    };
    let paths = module_paths(q.resource_root(id), side);
    if paths.is_empty() {
        return;
    }
    let found: Vec<&'a str> = q
        .resource_files(id)
        .filter(|(f, rel)| !files.contains(f) && paths.iter().any(|p| rel.eq_ignore_ascii_case(p)))
        .map(|(f, _)| f)
        .collect();
    files.extend(found);
}

/// The modules an `@tgiann-lib/adminPanel/init.lua` import runs in a state on
/// `side`, so the importer sees the globals they define.
pub(super) fn init_runs(root: &Path, entry: &str, side: FileSide) -> Vec<String> {
    if entry.eq_ignore_ascii_case(ENTRY) && is_lib(root) { module_paths(root, side) } else { Vec::new() }
}

/// The modules of `side`'s own section: `init.lua` loads them when the
/// script calls `AdminPanel.Define` (they need its schema).
pub(super) fn init_defers(root: &Path, entry: &str, side: FileSide) -> Option<(&'static str, Vec<String>)> {
    let section = match side {
        FileSide::Server => "server",
        FileSide::Client => "client",
        _ => return None,
    };
    if !(entry.eq_ignore_ascii_case(ENTRY) && is_lib(root)) {
        return None;
    }
    let text = std::fs::read_to_string(root.join(ENTRY)).ok()?;
    let paths: Vec<String> =
        modules(&text).into_iter().filter(|(s, _)| *s == section).map(|(_, p)| format!("adminPanel/{p}")).collect();
    (!paths.is_empty()).then_some(("AdminPanel.Define", paths))
}

/// The paths, relative to the lib, of the modules a state on `side` runs.
fn module_paths(root: &Path, side: FileSide) -> Vec<String> {
    let Some(text) = crate::plugins::read_text(&root.join(ENTRY)) else { return Vec::new() };
    modules(&text).into_iter().filter(|(s, _)| sees(side, s)).map(|(_, p)| format!("adminPanel/{p}")).collect()
}

/// tgiann-lib, or tgiann-core before it was renamed.
fn is_lib(root: &Path) -> bool {
    root.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("tgiann-lib") || n.eq_ignore_ascii_case("tgiann-core"))
}

fn sees(side: FileSide, section: &str) -> bool {
    match section {
        "shared" => true,
        "server" => side != FileSide::Client,
        "client" => side != FileSide::Server,
        _ => false,
    }
}

/// `(section, path)` of each string in the `MODULES = { shared = { ... }, ... }`
/// table of `init.lua`.
fn modules(text: &str) -> Vec<(&str, &str)> {
    let Some(start) = text.find("MODULES = {") else { return Vec::new() };
    let mut out = Vec::new();
    let mut section = "";
    let mut depth = 0usize;
    for line in text[start..].lines() {
        let line = line.trim();
        if line.starts_with("--") {
            continue;
        }
        if let Some((key, _)) = line.split_once("= {")
            && depth == 1
        {
            section = key.trim();
        }
        let mut rest = line;
        while let Some(i) = rest.find(['"', '\'']) {
            let quote = &rest[i..=i];
            let Some(end) = rest[i + 1..].find(quote) else { break };
            let path = &rest[i + 1..i + 1 + end];
            if depth >= 1 && path.ends_with(".lua") {
                out.push((section, path));
            }
            rest = &rest[i + 2 + end..];
        }
        depth += line.matches('{').count();
        depth = depth.saturating_sub(line.matches('}').count());
        if depth == 0 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn modules_by_section() {
        let text = "local MODULES = {\n    shared = { \"shared/a.lua\", 'shared/b.lua' },\n    -- client = { \"old.lua\" },\n    server = {\n        \"server/c.lua\",\n    },\n}\nlocal x = { \"no.lua\" }\n";
        assert_eq!(
            super::modules(text),
            [("shared", "shared/a.lua"), ("shared", "shared/b.lua"), ("server", "server/c.lua")]
        );
    }
}
