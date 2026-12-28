//! The running game's script errors (`crate::runtime`) as diagnostics on their
//! lines. A thread of its own reads the logs once a second and sends the list when
//! it changes; the server only merges it into what it publishes.

use super::{Encoding, Error, Server, convert, format};
use crate::runtime::{Watcher, source};
use crossbeam_channel::Receiver;
use line_index::LineIndex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(1);

/// The diagnostics of each file, by `key`.
pub(super) type ByFile = HashMap<String, (PathBuf, Vec<lsp_types::Diagnostic>)>;

/// The logs being followed.
pub(super) struct Following {
    roots: Vec<PathBuf>,
    workspace: Vec<String>,
    pub(super) changes: Receiver<ByFile>,
    /// The thread ends once this is dropped.
    _alive: Arc<()>,
}

/// One spelling for a path the editor and the disk write differently (`c:/x`, `C:\X`).
fn key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// Whether the file or folder `path` is in one of the folders, all as `key`s.
fn within(path: &str, folders: &[String]) -> bool {
    folders
        .iter()
        .any(|f| path.strip_prefix(f.trim_end_matches('/')).is_some_and(|r| r.is_empty() || r.starts_with('/')))
}

impl Server<'_> {
    /// Follows the logs of the servers the workspace's resources are in, in
    /// place of the ones followed so far.
    pub(super) fn follow_logs(&mut self) -> Result<(), Error> {
        let workspace: Vec<String> = self.workspace.iter().map(|w| key(w)).collect();
        let mut watchers: Vec<Watcher> = Vec::new();
        if self.diagnostics.runtime_errors {
            // Resources share few parent folders, a server has one `server.cfg`.
            let resources = self.ws.resource_roots().filter_map(|(_, r)| r.parent());
            let inside = resources.filter(|r| within(&key(r), &workspace));
            let folders: std::collections::BTreeSet<&Path> =
                self.workspace.iter().map(PathBuf::as_path).chain(inside).collect();
            for folder in folders {
                if let Ok(w) = Watcher::new(folder)
                    && watchers.iter().all(|o| o.root() != w.root())
                {
                    watchers.push(w);
                }
            }
        }
        let roots: Vec<PathBuf> = watchers.iter().map(|w| w.root().to_path_buf()).collect();
        match &self.following {
            Some(f) if f.roots == roots && f.workspace == workspace => return Ok(()),
            None if roots.is_empty() => return Ok(()),
            _ => {}
        }
        self.following = None;
        if !watchers.is_empty() {
            let (send, changes) = crossbeam_channel::unbounded();
            let alive = Arc::new(());
            let run = Arc::downgrade(&alive);
            let (encoding, inside) = (self.encoding, workspace.clone());
            std::thread::spawn(move || {
                while run.strong_count() > 0 {
                    // Every watcher is read, not only up to the first with news.
                    if watchers.iter_mut().fold(false, |any, w| w.poll() | any)
                        && send.send(by_file(&watchers, &inside, encoding)).is_err()
                    {
                        break;
                    }
                    std::thread::sleep(EVERY);
                }
            });
            self.following = Some(Following { roots, workspace, changes, _alive: alive });
        }
        self.show_runtime(ByFile::new())
    }

    /// The runtime errors changed: sends the files it changes, with what the
    /// editor shows of their other diagnostics.
    pub(super) fn show_runtime(&mut self, now: ByFile) -> Result<(), Error> {
        let before = std::mem::replace(&mut self.runtime, now);
        let mut changed: HashMap<&String, &PathBuf> = HashMap::new();
        for (k, (path, list)) in before.iter().chain(&self.runtime) {
            let same = |m: &ByFile| m.get(k).is_some_and(|(_, l)| l == list);
            if !(same(&before) && same(&self.runtime)) {
                changed.insert(k, path);
            }
        }
        for (k, path) in changed {
            let open = self.docs.iter().find(|(u, _)| format::file_path(u).is_some_and(|p| key(&p) == **k));
            match open {
                // Its check is due and sends them.
                Some((uri, _)) if self.pending.contains(uri) => {}
                Some((uri, doc)) => {
                    let shown = doc.shown.borrow();
                    self.send_diagnostics(uri, Some(doc), shown.0.iter().chain(&shown.1).cloned().collect())?;
                }
                None => {
                    if let Some(uri) = format::file_uri(path) {
                        self.send_diagnostics(&uri, None, Vec::new())?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn runtime_of(&self, uri: &lsp_types::Uri) -> &[lsp_types::Diagnostic] {
        if self.runtime.is_empty() {
            return &[];
        }
        format::file_path(uri).and_then(|p| self.runtime.get(&key(&p))).map_or(&[], |(_, list)| list)
    }
}

fn by_file(watchers: &[Watcher], workspace: &[String], encoding: Encoding) -> ByFile {
    let mut out = ByFile::new();
    let mut texts: HashMap<PathBuf, Option<(String, LineIndex)>> = HashMap::new();
    // The code of a line, without its indent; `None` for an escrow file.
    let mut range = |file: &Path, line: u32| -> Option<lsp_types::Range> {
        let text = texts.entry(file.to_path_buf()).or_insert_with(|| {
            let text = source(file)?;
            let index = LineIndex::new(&text);
            Some((text, index))
        });
        let (text, index) = text.as_ref()?;
        let r = index.line(line.saturating_sub(1)).unwrap_or_default();
        let code = &text[r];
        let start = r.start() + cfx_lua_ide::TextSize::of(&code[..code.len() - code.trim_start().len()]);
        let end = start + cfx_lua_ide::TextSize::of(code.trim());
        Some(convert::range(index, cfx_lua_ide::TextRange::new(start, end.max(start)), encoding))
    };
    for w in watchers {
        for e in w.errors() {
            let Some((file, line)) = &e.file else { continue };
            let k = key(file);
            if !within(&k, workspace) {
                continue;
            }
            let Some(at) = range(file, *line) else { continue };
            let calls = e.calls.iter().filter_map(|(text, site)| {
                let (file, line) = w.file_of(site.as_ref()?)?;
                let location = lsp_types::Location { uri: format::file_uri(&file)?, range: range(&file, line)? };
                Some(lsp_types::DiagnosticRelatedInformation { location, message: text.clone() })
            });
            let related: Vec<_> = calls.collect();
            let times = if e.count > 1 { format!(", {} times", e.count) } else { String::new() };
            out.entry(k).or_insert_with(|| (file.clone(), Vec::new())).1.push(lsp_types::Diagnostic {
                range: at,
                severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                code: Some(lsp_types::NumberOrString::String("runtime-error".into())),
                source: Some(format!("FiveM {}", e.side.name())),
                message: format!("{}\n(while running on the {}{times})", e.message, e.side.name()),
                related_information: (!related.is_empty()).then_some(related),
                ..Default::default()
            });
        }
    }
    out
}
