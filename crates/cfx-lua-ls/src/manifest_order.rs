//! The script lists of a project's built `fxmanifest.lua`: globs written out
//! as files and modules listed before the files importing them, so an import
//! builds to a local instead of a read through the module's table
//! (`docs/TLUA.md`, "Project layout").

use cfx_lua_ide::tlua_modules as tm;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, TextRange};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const LISTS: [&str; 3] = ["shared_scripts", "client_scripts", "server_scripts"];

/// One entry of a list: the file (or a path FiveM resolves elsewhere, an
/// `@resource/...` or a non-Lua file) and the comments that go with it.
struct Entry {
    path: String,
    /// Comment lines above it, as written.
    above: Vec<String>,
    /// A comment after it on its line.
    after: String,
    /// The glob it came from (its comments go to the glob's first file in
    /// the order built).
    glob: Option<usize>,
}

/// The manifest built from `src/fxmanifest.tlua` (`text`, already erased) with
/// its script lists ordered; `root` is the resource folder. Unchanged when no
/// list has a glob or a module listed after a file importing it.
pub(crate) fn order(text: &str, root: &Path) -> String {
    let parse = cfx_lua_syntax::parse(text);
    let src = root.join(cfx_lua_ide::PROJECT_SRC);
    let candidates = candidates(root);
    let mut graph = Graph::new(&src);
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    for call in parse.syntax().descendants().filter(|n| n.kind() == CALL_EXPR) {
        let Some(name) = call.first_child().filter(|c| c.kind() == NAME_EXPR).and_then(|c| c.first_token()) else { continue };
        if !LISTS.contains(&name.text()) {
            continue;
        }
        let Some(table) = call.descendants().find(|n| n.kind() == TABLE_EXPR) else { continue };
        let Some(entries) = entries(&table, text) else { continue };
        let mut listed: HashSet<String> = entries.iter().filter(|e| !is_glob(&e.path)).map(|e| e.path.to_ascii_lowercase()).collect();
        let mut expanded: Vec<Entry> = Vec::new();
        let mut globs: Vec<(Vec<String>, String)> = Vec::new();
        let mut globbed = false;
        for e in entries {
            if !is_glob(&e.path) {
                expanded.push(e);
                continue;
            }
            globbed = true;
            let id = globs.len();
            globs.push((e.above, e.after));
            for f in candidates.iter().filter(|f| cfx_lua_ide::manifest::glob(&e.path, f)) {
                if listed.insert(f.to_ascii_lowercase()) {
                    expanded.push(Entry { path: f.clone(), above: Vec::new(), after: String::new(), glob: Some(id) });
                }
            }
        }
        let ordered = graph.order(&expanded);
        for &k in &ordered {
            if let Some(id) = expanded[k].glob
                && let Some((above, after)) = globs.get_mut(id)
            {
                expanded[k].above = std::mem::take(above);
                expanded[k].after = std::mem::take(after);
            }
        }
        if !globbed && ordered.iter().enumerate().all(|(i, &k)| i == k) {
            continue;
        }
        let indent = indent_of(&table, text);
        let close = text[..usize::from(table.text_range().end())].rfind('\n').map_or("", |i| {
            let line = &text[i + 1..usize::from(table.text_range().end()) - 1];
            &line[..line.len() - line.trim_start().len()]
        });
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut out = format!("{{{nl}");
        for &k in &ordered {
            let e = &expanded[k];
            for c in &e.above {
                out.push_str(&format!("{indent}{c}{nl}"));
            }
            let after = if e.after.is_empty() { String::new() } else { format!(" {}", e.after) };
            out.push_str(&format!("{indent}{},{after}{nl}", quote(&e.path)));
        }
        out.push_str(close);
        out.push('}');
        edits.push((table.text_range(), out));
    }
    let mut out = text.to_string();
    for (range, with) in edits.into_iter().rev() {
        out.replace_range(std::ops::Range::<usize>::from(range), &with);
    }
    out
}

fn is_glob(path: &str) -> bool {
    !path.starts_with('@') && path.contains('*')
}

fn quote(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The entries of a list, or None when it holds anything but strings.
fn entries(table: &SyntaxNode, text: &str) -> Option<Vec<Entry>> {
    if table.children().any(|f| f.kind() != FIELD_POS || f.first_child().is_none_or(|v| v.kind() != LITERAL_EXPR)) {
        return None;
    }
    let mut out: Vec<Entry> = Vec::new();
    let mut above = Vec::new();
    for t in table.descendants_with_tokens().filter_map(|e| e.into_token()) {
        match t.kind() {
            COMMENT => {
                // A comment on the line of the entry before it is that entry's.
                let start = usize::from(t.text_range().start());
                let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
                let own_line = text[line_start..start].trim().is_empty();
                match out.last_mut() {
                    Some(e) if !own_line => e.after = t.text().trim_end().to_string(),
                    _ => above.push(t.text().trim_end().to_string()),
                }
            }
            STRING => out.push(Entry { path: unquote(t.text())?, above: std::mem::take(&mut above), after: String::new(), glob: None }),
            _ => {}
        }
    }
    Some(out)
}

/// A short string's text: `"a"` or `'a'`, with `\\` and quotes escaped.
fn unquote(s: &str) -> Option<String> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = s.strip_prefix(q)?.strip_suffix(q)?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                c @ ('\\' | '"' | '\'') => out.push(c),
                _ => return None,
            }
        } else {
            out.push(c);
        }
    }
    Some(out.replace('\\', "/"))
}

/// The indentation of the list's first entry, else four spaces.
fn indent_of(table: &SyntaxNode, text: &str) -> String {
    let Some(first) = table.children().next() else { return "    ".to_string() };
    let start = usize::from(first.text_range().start());
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let lead = &text[line_start..start];
    if lead.trim().is_empty() { lead.to_string() } else { "    ".to_string() }
}

/// The resource's Lua files a glob may name, relative with `/`, sorted: the
/// built place of each `src` source and every `.lua` outside `src` (dot
/// folders and `node_modules` left out, as the workspace scan does).
fn candidates(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for e in read.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !(name.starts_with('.') || name == "node_modules") {
                    walk(&e.path(), &r, out);
                }
            } else {
                out.push(r);
            }
        }
    }
    let mut files = Vec::new();
    walk(root, "", &mut files);
    let mut out: Vec<String> = Vec::new();
    for rel in files {
        let lower = rel.to_ascii_lowercase();
        if let Some(inner) = lower.strip_prefix("src/") {
            if inner.ends_with(".tlua") && inner != "fxmanifest.tlua" {
                out.push(format!("{}.lua", &rel[4..rel.len() - 5]));
            }
        } else if lower.ends_with(".lua") && lower != "fxmanifest.lua" {
            out.push(rel);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Which modules a built file imports values from, read from its source.
struct Graph<'a> {
    src: &'a Path,
    /// Per module key: its value exports' names, or None when it has no source.
    exports: HashMap<String, Option<HashSet<String>>>,
    deps: HashMap<String, HashSet<String>>,
}

impl<'a> Graph<'a> {
    fn new(src: &'a Path) -> Self {
        Graph { src, exports: HashMap::new(), deps: HashMap::new() }
    }

    fn parse(&self, key: &str) -> Option<(cfx_lua_syntax::Parse, cfx_lua_ide::Names)> {
        let path = self.src.join(format!("{key}.tlua"));
        let text = std::fs::read_to_string(&path).ok()?;
        let parse = cfx_lua_ide::parse_file(&path, &text);
        let names = cfx_lua_ide::names(&parse, &text);
        Some((parse, names))
    }

    fn values(&mut self, key: &str) -> Option<&HashSet<String>> {
        if !self.exports.contains_key(key) {
            let values = self.parse(key).map(|(p, n)| tm::exports(&p, &n).into_iter().filter(|e| !e.is_type).map(|e| e.name).collect());
            self.exports.insert(key.to_string(), values);
        }
        self.exports.get(key)?.as_ref()
    }

    /// The module keys a file (by its key) reads values from.
    fn deps(&mut self, key: &str) -> HashSet<String> {
        if let Some(d) = self.deps.get(key) {
            return d.clone();
        }
        let mut out = HashSet::new();
        if let Some((parse, names)) = self.parse(key) {
            for imp in tm::imports(&parse, &names) {
                let Some(target) = tm::resolve(&format!("{key}.tlua"), &imp.path) else { continue };
                let Some(values) = self.values(&target) else { continue };
                if values.is_empty() {
                    continue;
                }
                if imp.all || imp.items.iter().any(|i| values.contains(&i.name)) {
                    out.insert(target);
                }
            }
        }
        self.deps.insert(key.to_string(), out.clone());
        out
    }

    /// Indexes of `entries` in load order: each file after the modules it
    /// imports values from, otherwise as written. In an import cycle the file
    /// written first goes first, which keeps every read made while loading
    /// where the order as written had it.
    fn order(&mut self, entries: &[Entry]) -> Vec<usize> {
        let keys: Vec<Option<String>> = entries.iter().map(|e| e.path.strip_suffix(".lua").filter(|_| !e.path.starts_with('@')).map(str::to_string)).collect();
        let at: HashMap<String, usize> = keys.iter().enumerate().filter_map(|(i, k)| Some((k.clone()?.to_ascii_lowercase(), i))).collect();
        let pred: Vec<HashSet<usize>> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| {
                k.as_ref().map_or_else(HashSet::new, |k| self.deps(k).iter().filter_map(|d| at.get(&d.to_ascii_lowercase()).copied()).filter(|&d| d != i).collect())
            })
            .collect();
        let mut done = vec![false; entries.len()];
        let mut out = Vec::with_capacity(entries.len());
        while out.len() < entries.len() {
            let next = (0..entries.len()).find(|&i| !done[i] && pred[i].iter().all(|&d| done[d])).or_else(|| (0..entries.len()).find(|&i| !done[i]));
            let Some(i) = next else { break };
            done[i] = true;
            out.push(i);
        }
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
    fn globs_are_written_out_and_modules_come_first() {
        let root = std::env::temp_dir().join(format!("cfx-manifest-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // `a` imports a value of `b`; `c` only a type of `d` (no order).
        write(&root, "src/client/a.tlua", "import { B } from './b'\nprint(B)\n");
        write(&root, "src/client/b.tlua", "export local B = 1\n");
        write(&root, "src/client/c.tlua", "import { T } from './d'\nlocal x: T = 1\nprint(x)\n");
        write(&root, "src/client/d.tlua", "export type T = integer\nexport local D = 2\n");
        write(&root, "client/plain.lua", "print(1)\n");
        let text = "fx_version 'cerulean'\nclient_scripts {\n    \"@lib/init.lua\",\n    -- the editable hooks\n    \"client/*.lua\", -- all of them\n}\nserver_script 'server.lua'\n";
        let out = order(text, &root);
        assert_eq!(
            out,
            "fx_version 'cerulean'\nclient_scripts {\n    \"@lib/init.lua\",\n    -- the editable hooks\n    \"client/b.lua\", -- all of them\n    \"client/a.lua\",\n    \"client/c.lua\",\n    \"client/d.lua\",\n    \"client/plain.lua\",\n}\nserver_script 'server.lua'\n"
        );
        // Already in order and without globs: untouched.
        assert_eq!(order(&out, &root), out);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
