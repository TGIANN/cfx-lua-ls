//! Script errors of the running game, read from the logs FiveM writes: the server
//! console (txAdmin's `fxserver.log`) and this machine's client
//! (`CitizenFX_log_*.log`). Each error is tied to its resource, file and line. A
//! resource that starts again, or a file saved after its error, drops the errors
//! it had. Used by the language server (Problems), the MCP tool `runtime_errors`
//! and `rcon.rs`.

use crate::rcon::{Server, plain};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The part of a log read when it is first opened, from its end.
const MAX_FIRST: u64 = 8 << 20;
/// Different errors kept per log: a message that is new every time (an address,
/// a random name) must not grow the list for ever.
const MAX_ERRORS: usize = 500;
const MAX_DETAIL: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Side {
    Client,
    Server,
}

impl Side {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Side::Client => "client",
            Side::Server => "server",
        }
    }
}

/// `@resource/path:line` as FiveM writes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Site {
    pub resource: String,
    pub path: String,
    pub line: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct RuntimeError {
    pub side: Side,
    /// The first line without its place, and the lines below it that are not calls.
    pub message: String,
    /// The place the message names.
    pub site: Option<Site>,
    /// The calls that led there, innermost first: the text and its place.
    pub calls: Vec<(String, Option<Site>)>,
    pub count: u32,
    /// When it last happened; for the server at the latest (its log has no times).
    pub at: SystemTime,
    /// Rises with every occurrence, over all logs of a `Watcher`.
    pub seen: u64,
    /// The server's console channel (`script:my-resou`, cut short by FXServer).
    channel: String,
    /// The file in the server's folder the error is shown in, with its line.
    pub file: Option<(PathBuf, u32)>,
}

impl RuntimeError {
    pub(crate) fn of_resource(&self, name: &str) -> bool {
        let named = |s: &Option<Site>| s.as_ref().is_some_and(|s| s.resource.eq_ignore_ascii_case(name));
        // FXServer cuts a channel at 20 characters: a full one may go on.
        let cut = self.channel.split_once("script:").map_or("", |(_, r)| r);
        let runs = if self.channel.chars().count() >= 20 { name.starts_with(cut) } else { name == cut };
        named(&self.site) || self.calls.iter().any(|(_, s)| named(s)) || (!cut.is_empty() && runs)
    }

    fn same(&self, other: &RuntimeError) -> bool {
        // A number in the message (an id, a coordinate) does not make a new error.
        let words = |m: &str| m.split(|c: char| c.is_ascii_digit()).filter(|s| !s.is_empty()).collect::<String>();
        self.site == other.site && self.calls == other.calls && words(&self.message) == words(&other.message)
    }
}

/// The first `@resource/path:line` in a text.
fn site(text: &str) -> Option<Site> {
    text.match_indices('@').find_map(|(i, _)| {
        let rest = &text[i + 1..];
        let rest = &rest
            [..rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '`')).unwrap_or(rest.len())];
        let (resource, tail) = rest.split_once('/')?;
        // The first `:<digits>`: `citizen:/scripting/v8/main.js:416` holds a colon of its own.
        let (path, line) = tail.match_indices(':').find_map(|(c, _)| {
            let digits = &tail[c + 1..];
            let digits = &digits[..digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len())];
            Some((&tail[..c], digits.parse().ok()?))
        })?;
        Some(Site { resource: resource.to_string(), path: path.to_string(), line })
    })
}

/// The start of an error block: its message and place.
fn error_head(body: &str) -> Option<(String, Option<Site>)> {
    if body.starts_with("SCRIPT ERROR") {
        let text = body.split_once(": ").map_or("", |(_, t)| t).trim();
        let at = site(text);
        // `@res/file.lua:12: message`: the place is shown on its own.
        let message = match &at {
            Some(s) => text.strip_prefix(&format!("@{}/{}:{}:", s.resource, s.path, s.line)).unwrap_or(text),
            None => text,
        };
        return Some((message.trim().to_string(), at));
    }
    // `Error parsing script a.lua in resource app: @app/a.lua:3: '=' expected near 'x'`
    let rest = body.strip_prefix("Error parsing script ").or_else(|| body.strip_prefix("Error loading script "))?;
    let (script, rest) = rest.split_once(" in resource ")?;
    let (resource, message) = rest.split_once(": ").unwrap_or((rest, ""));
    let at = site(message).unwrap_or_else(|| {
        let named = script.strip_prefix('@').and_then(|s| s.split_once('/'));
        let (resource, path) = named.unwrap_or((resource.trim(), script));
        Site { resource: resource.to_string(), path: path.to_string(), line: 1 }
    });
    Some((body.trim().to_string(), Some(at)))
}

/// One log, read as it grows.
struct Log {
    side: Side,
    file: PathBuf,
    offset: u64,
    /// The bytes of a last line that is not complete yet.
    partial: Vec<u8>,
    errors: Vec<RuntimeError>,
    /// The error whose block is being read, and the channel or thread it is on.
    open: Option<(RuntimeError, String)>,
    /// The resources the client was asked for last, and those of the server it joined.
    asked: Vec<String>,
    joined: Option<Vec<String>>,
    /// The client is on another server than the watched one.
    elsewhere: bool,
}

impl Log {
    fn new(side: Side, file: PathBuf) -> Log {
        let len = file.metadata().map_or(0, |m| m.len());
        Log {
            side,
            file,
            offset: len.saturating_sub(MAX_FIRST),
            partial: Vec::new(),
            errors: Vec::new(),
            open: None,
            asked: Vec::new(),
            joined: None,
            elsewhere: false,
        }
    }

    /// Reads what was added; `true` when there was something.
    fn poll(&mut self, seen: &mut u64) -> bool {
        let Ok(meta) = self.file.metadata() else { return false };
        if meta.len() < self.offset {
            // txAdmin started a new file under the same name.
            self.offset = 0;
            self.partial.clear();
        }
        if meta.len() == self.offset {
            // A block that ended with the log is whole.
            let last = self.open.is_some();
            self.close();
            return last;
        }
        let mut bytes = std::mem::take(&mut self.partial);
        let read = std::fs::File::open(&self.file).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.offset))?;
            f.take(meta.len() - self.offset).read_to_end(&mut bytes)
        });
        let Ok(n) = read else { return false };
        self.offset += n as u64;
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        self.partial = bytes.split_off(end);
        let written = meta.modified().unwrap_or_else(|_| SystemTime::now());
        let text = String::from_utf8_lossy(&bytes);
        // The client's lines carry milliseconds since it started: the last one is `written`.
        let last = text.lines().rev().find_map(client_ms).filter(|_| self.side == Side::Client);
        for raw in text.lines() {
            let ago = last.zip(client_ms(raw)).map_or(0, |(last, ms)| last.saturating_sub(ms));
            self.line(&plain(raw), written.checked_sub(Duration::from_millis(ago)).unwrap_or(written), seen);
        }
        true
    }

    fn line(&mut self, line: &str, at: SystemTime, seen: &mut u64) {
        let (channel, body) = match self.side {
            Side::Client => client_line(line),
            Side::Server => server_line(line),
        };
        if let Some((message, site)) = error_head(body) {
            self.close();
            *seen += 1;
            let error = RuntimeError {
                side: self.side,
                message,
                site,
                calls: Vec::new(),
                count: 1,
                at,
                seen: *seen,
                channel: if self.side == Side::Server { channel.to_string() } else { String::new() },
                file: None,
            };
            self.open = Some((error, channel.to_string()));
            return;
        }
        // An error's block goes on with indented lines and `> function (place)` ones.
        if let Some((error, of)) = &mut self.open {
            if of == channel && (body.starts_with([' ', '>', '\t']) || body.is_empty()) {
                let text = body.trim();
                if let Some(call) = text.strip_prefix("> ") {
                    if error.calls.len() < MAX_DETAIL {
                        error.calls.push((call.to_string(), site(call)));
                    }
                } else if !text.is_empty() && text != "---" && error.message.lines().count() < MAX_DETAIL {
                    if !error.message.is_empty() {
                        error.message.push('\n');
                    }
                    error.message.push_str(text);
                }
                return;
            }
            // Another thread or channel wrote in between: the block may go on after it.
            if of != channel {
                return self.restarted(line, body);
            }
            self.close();
        }
        self.restarted(line, body);
    }

    /// A start of the server or of a resource: what it had logged before is over.
    fn restarted(&mut self, line: &str, body: &str) {
        if self.side == Side::Server && line.contains(" FXServer Starting - ") {
            self.open = None;
            self.errors.clear();
        } else if let Some(name) = body.strip_prefix("Creating script environments for ") {
            self.close();
            self.errors.retain(|e| !e.of_resource(name.trim()));
        } else if self.side == Side::Client {
            // The whole list comes before joining, single ones at restarts after it.
            if let Some(names) = body.strip_prefix("Required resources: ") {
                self.asked = names.split_whitespace().map(str::to_lowercase).collect();
            } else if body.starts_with("Network connected, triggering initial game load") {
                self.open = None;
                self.errors.clear();
                self.joined = Some(std::mem::take(&mut self.asked));
            }
        }
    }

    /// Ends the block being read.
    fn close(&mut self) {
        let Some((mut error, _)) = self.open.take() else { return };
        if let Some(i) = self.errors.iter().position(|e| e.same(&error)) {
            error.count += self.errors.remove(i).count;
        }
        if self.errors.len() >= MAX_ERRORS {
            self.errors.remove(0);
        }
        self.errors.push(error);
    }
}

/// `[ 123] [process] thread/ text`: the milliseconds.
fn client_ms(line: &str) -> Option<u64> {
    line.strip_prefix('[')?.split_once(']')?.0.trim().parse().ok()
}

/// The process and thread of a client line, and its text.
fn client_line(line: &str) -> (&str, &str) {
    let rest = line.split_once("] ").map_or(line, |(_, r)| r);
    rest.split_once("/ ").map_or(("", rest), |(thread, text)| (thread, text))
}

/// The channel of a console line, and its text.
fn server_line(line: &str) -> (&str, &str) {
    line.strip_prefix('[')
        .and_then(|l| l.split_once(']'))
        .map_or(("", line), |(channel, text)| (channel.trim(), text.strip_prefix(' ').unwrap_or(text)))
}

/// The log of the client that ran last.
fn client_log(folder: &Path) -> Option<PathBuf> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("CitizenFX_log_") && name.ends_with(".log")
        })
        // The name holds the start time (`2026-12-28T004234`).
        .max_by_key(std::fs::DirEntry::file_name)
        .map(|e| e.path())
}

fn client_folder() -> Option<PathBuf> {
    Some(Path::new(&std::env::var_os("LOCALAPPDATA")?).join("FiveM").join("FiveM.app").join("logs"))
}

/// The resources FXServer finds in a folder: it looks into `[category]` folders only.
fn resource_dirs(folder: &Path, depth: usize, out: &mut HashMap<String, PathBuf>) {
    for dir in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if name.starts_with('[') && name.ends_with(']') {
            if depth < 16 {
                resource_dirs(&dir, depth + 1, out);
            }
        } else if dir.join("fxmanifest.lua").is_file() || dir.join("__resource.lua").is_file() {
            out.entry(name).or_insert(dir);
        }
    }
}

/// The logs of one server and of this machine's client.
pub(crate) struct Watcher {
    server: Server,
    server_log: Option<PathBuf>,
    client_folder: Option<PathBuf>,
    logs: Vec<Log>,
    resources: HashMap<String, PathBuf>,
    /// Names in the logs that are no resource of this server, forgotten now and then.
    missing: HashSet<String>,
    /// When a missing resource or log was looked for again.
    looked: Instant,
    seen: u64,
}

const LOOK_AGAIN: Duration = Duration::from_secs(30);

impl Watcher {
    /// For the server `path` belongs to.
    pub(crate) fn new(path: &Path) -> Result<Watcher, String> {
        Ok(Watcher::with_client(Server::find(path)?, client_folder()))
    }

    fn with_client(server: Server, client_folder: Option<PathBuf>) -> Watcher {
        Watcher {
            server_log: server.log(),
            server,
            client_folder,
            logs: Vec::new(),
            resources: HashMap::new(),
            missing: HashSet::new(),
            looked: Instant::now(),
            seen: 0,
        }
    }

    /// The folder of the server's `server.cfg`.
    pub(crate) fn root(&self) -> &Path {
        &self.server.root
    }

    /// The number of the last occurrence read: later ones have a higher `seen`.
    pub(crate) fn seen(&self) -> u64 {
        self.seen
    }

    pub(crate) fn has(&self, side: Side) -> bool {
        self.logs.iter().any(|l| l.side == side)
    }

    /// Reads what the logs gained; `true` when the errors may have changed.
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        if self.looked.elapsed() > LOOK_AGAIN {
            self.looked = Instant::now();
            self.missing.clear();
            // txAdmin may write its first log after the editor started.
            if self.server_log.is_none() {
                self.server_log = self.server.log();
            }
        }
        let client = self.client_folder.as_deref().and_then(client_log);
        for (side, file) in [(Side::Server, self.server_log.clone()), (Side::Client, client)] {
            let Some(file) = file else { continue };
            let known = self.logs.iter().position(|l| l.side == side);
            // Each start of the client writes a file of its own.
            let at = match known {
                Some(i) if self.logs[i].file == file => i,
                _ => {
                    changed |= known.is_some_and(|i| !self.logs[i].errors.is_empty());
                    self.logs.retain(|l| l.side != side);
                    self.logs.push(Log::new(side, file));
                    self.logs.len() - 1
                }
            };
            changed |= self.logs[at].poll(&mut self.seen);
        }
        if changed {
            self.place();
        }
        // A file saved after its error: the error is of the code before.
        for log in &mut self.logs {
            let before = log.errors.len();
            log.errors.retain(|e| {
                let saved = e.file.as_ref().and_then(|(f, _)| f.metadata().ok()?.modified().ok());
                saved.is_none_or(|t| t <= e.at)
            });
            changed |= log.errors.len() != before;
        }
        changed
    }

    /// Reads the logs to their end, the last error's block included.
    pub(crate) fn read(&mut self) {
        for _ in 0..10 {
            if !self.poll() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Finds the files of new errors: the place the message names, else the
    /// innermost call that is in a file of the server.
    fn place(&mut self) {
        let sites = |e: &RuntimeError| -> Vec<Site> {
            e.site.iter().cloned().chain(e.calls.iter().filter_map(|(_, s)| s.clone())).collect()
        };
        let unplaced = |e: &&mut RuntimeError| e.file.is_none();
        let new = self.logs.iter_mut().flat_map(|l| &mut l.errors).filter(unplaced);
        let mut names: Vec<String> = new.flat_map(|e| sites(e)).map(|s| s.resource.to_lowercase()).collect();
        names.extend(self.logs.iter().filter_map(|l| l.joined.as_ref()).flatten().cloned());
        names.retain(|n| !self.resources.contains_key(n) && !self.missing.contains(n));
        if !names.is_empty() {
            self.resources.clear();
            resource_dirs(&self.server.root.join("resources"), 0, &mut self.resources);
            names.retain(|n| !self.resources.contains_key(n));
            self.missing.extend(names);
        }
        let resources = &self.resources;
        for e in self.logs.iter_mut().flat_map(|l| &mut l.errors).filter(unplaced) {
            e.file = sites(e).iter().find_map(|s| file_of(resources, s));
        }
        // The client is on this server when the server has the resources it was
        // asked for (a few come with FXServer itself).
        for log in &mut self.logs {
            log.elsewhere = log.joined.as_ref().is_some_and(|names| {
                let unknown = names.iter().filter(|n| !resources.contains_key(*n)).count();
                unknown > 5.max(names.len() / 10)
            });
        }
    }

    pub(crate) fn errors(&self) -> impl Iterator<Item = &RuntimeError> {
        self.logs.iter().filter(|l| !l.elsewhere).flat_map(|l| &l.errors)
    }

    /// The game client of this machine is on another server.
    pub(crate) fn client_elsewhere(&self) -> bool {
        self.logs.iter().any(|l| l.elsewhere)
    }

    pub(crate) fn file_of(&self, site: &Site) -> Option<(PathBuf, u32)> {
        file_of(&self.resources, site)
    }
}

fn file_of(resources: &HashMap<String, PathBuf>, site: &Site) -> Option<(PathBuf, u32)> {
    // Plain relative paths only: a log line does not choose a file outside the resource.
    let rel = Path::new(&site.path);
    if site.path.contains(':') || !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    let file = resources.get(&site.resource.to_lowercase())?.join(rel);
    file.is_file().then_some((file, site.line))
}

/// The text of a source file; `None` for an escrow file.
pub(crate) fn source(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    (!bytes.starts_with(b"FXAP")).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Errors for an agent to read: the last one first, with the code around the line.
pub(crate) fn report(watcher: &Watcher, errors: &[&RuntimeError], limit: usize) -> String {
    let mut errors = errors.to_vec();
    errors.sort_by_key(|e| std::cmp::Reverse(e.seen));
    let shown = |file: &Path| {
        let rel = file.strip_prefix(watcher.root()).unwrap_or(file);
        rel.to_string_lossy().replace('\\', "/")
    };
    let mut out = String::new();
    for e in errors.iter().take(limit) {
        let place = match (&e.file, &e.site) {
            (Some((file, line)), _) => format!("{}:{line}", shown(file)),
            (None, Some(s)) => format!("@{}/{}:{}", s.resource, s.path, s.line),
            (None, None) => "(no file)".into(),
        };
        let ago = e.at.elapsed().unwrap_or_default().as_secs();
        let ago = if ago < 120 { format!("{ago} s") } else { format!("{} min", ago / 60) };
        out += &format!("[{}] {place} ({}x, last {ago} ago)\n", e.side.name(), e.count);
        for l in e.message.lines() {
            out += &format!("  {l}\n");
        }
        for (call, _) in &e.calls {
            out += &format!("  > {call}\n");
        }
        if let Some((file, line)) = &e.file
            && let Some(text) = source(file)
        {
            let at = *line as usize;
            for (n, l) in text.lines().enumerate().map(|(i, l)| (i + 1, l)).skip(at.saturating_sub(3)).take(5) {
                let l: String = l.chars().take(160).collect();
                out += &format!("  {} {n:>5} | {l}\n", if n == at { "→" } else { " " });
            }
        }
        out.push('\n');
    }
    if errors.len() > limit {
        out += &format!("({} more)\n", errors.len() - limit);
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(side: Side, text: &str) -> Vec<RuntimeError> {
        let mut log = Log::new(side, PathBuf::new());
        let mut seen = 0;
        for l in text.lines() {
            log.line(&plain(l), SystemTime::now(), &mut seen);
        }
        log.close();
        log.errors
    }

    fn at(resource: &str, path: &str, line: u32) -> Option<Site> {
        Some(Site { resource: resource.into(), path: path.into(), line })
    }

    #[test]
    fn a_client_block_with_its_calls() {
        let e = read(
            Side::Client,
            "[ 10] [b3889_GTAProce]             MainThrd/ ^1SCRIPT ERROR: @lib/client/target.lua:423: \n\
             [ 10] [b3889_GTAProce]             MainThrd/ ^5 An error occurred while calling export `removeZone` in resource `target`:\n\
             [ 10] [b3889_GTAProce]                30144/ ResourceCache::AddEntry: Saved cache:v1:1 to the index cache.\n\
             [ 10] [b3889_GTAProce]             MainThrd/   Execution failed: \n\
             [ 10] [b3889_GTAProce]             MainThrd/ ^5 ---^7\n\
             [ 10] [b3889_GTAProce]             MainThrd/ ^3> CreateBlip^7 (^5@app/client/shop.lua^7:19)\n\
             [ 11] [b3889_GTAProce]             MainThrd/ a print\n\
             [ 11] [b3889_GTAProce]             MainThrd/  indented print\n",
        );
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(e[0].site, at("lib", "client/target.lua", 423));
        assert_eq!(
            e[0].message,
            "An error occurred while calling export `removeZone` in resource `target`:\nExecution failed:"
        );
        assert_eq!(e[0].calls, [("CreateBlip (@app/client/shop.lua:19)".into(), at("app", "client/shop.lua", 19))]);
    }

    #[test]
    fn repeats_and_restarts() {
        let two = "[script:app-long-name] SCRIPT ERROR: @app-long-named/s.lua:2: no player 12\n\
                   [script:app-long-name] SCRIPT ERROR: @app-long-named/s.lua:2: no player 7\n\
                   [ script:other] SCRIPT ERROR: @app-long-named/s.lua:9: other\n";
        let e = read(Side::Server, two);
        assert_eq!(
            e.iter().map(|e| (e.count, e.message.as_str())).collect::<Vec<_>>(),
            [(2, "no player 7"), (1, "other")]
        );
        let restart = "[rcon/citizen-scripti] Creating script environments for app-long-named\n";
        assert!(read(Side::Server, &format!("{two}{restart}")).is_empty());
        // An error raised in another resource's file belongs to the one that runs it too.
        let lib = "[ script:app] SCRIPT ERROR: @lib/x.lua:1: a\n[ x] Creating script environments for app\n";
        assert!(read(Side::Server, lib).is_empty());
        let boot = "║ TXADMIN║ ======== [1] FXServer Starting - 28.12.2026 04:03:50\n";
        assert!(read(Side::Server, &format!("{two}{boot}")).is_empty());
        let chat = "[         script:chat] SCRIPT ERROR: x\n[ x] Creating script environments for chat-theme\n";
        assert_eq!(read(Side::Server, chat).len(), 1);
        assert_eq!(read(Side::Server, &format!("{two}[ x] Creating script environments for app\n")).len(), 2);
    }

    #[test]
    fn places() {
        let e = read(
            Side::Server,
            "[ c] Error parsing script a.lua in resource app: @app/a.lua:3: '=' expected near 'x'\n\
             [ c] Error loading script dist/s.js in resource app: TypeError: e is not a function\n\
             [ c] SCRIPT ERROR: [string \"print(x.y)\"]:1: attempt to index a nil value (global 'x')\n\
             [ c] SCRIPT ERROR: citizen:/scripting/lua/scheduler.lua:580: SCRIPT ERROR: @app/b.lua:7: query\n",
        );
        let places: Vec<_> = e.iter().map(|e| e.site.clone()).collect();
        assert_eq!(places, [at("app", "a.lua", 3), at("app", "dist/s.js", 1), None, at("app", "b.lua", 7)]);
        assert_eq!(site("> f (@ox/citizen:/scripting/v8/main.js:416)"), at("ox", "citizen:/scripting/v8/main.js", 416));
        assert_eq!(site("mail me@example.com/x now"), None);
    }

    #[test]
    fn follows_both_logs() {
        let root = std::env::temp_dir().join(format!("cfx-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("resources/[own]/app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(root.join("client")).unwrap();
        std::fs::write(root.join("server.cfg"), "").unwrap();
        std::fs::write(app.join("fxmanifest.lua"), "").unwrap();
        std::fs::write(app.join("c.lua"), "local t\nprint(t.x)\n").unwrap();
        let mut w = Watcher::with_client(Server::find(&app).unwrap(), Some(root.join("client")));
        w.server_log = Some(root.join("fxserver.log"));
        assert!(!w.poll());
        let log = |file: &str, text: &str| {
            use std::io::Write;
            let mut f = std::fs::File::options().create(true).append(true).open(root.join(file)).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        };
        std::thread::sleep(Duration::from_millis(30));
        // A line written in two parts.
        log("client/CitizenFX_log_2026-01-01T000000.log", "[ 5] [p] MainThrd/ ^1SCRIPT ERR");
        w.read();
        assert_eq!(w.errors().count(), 0);
        log("client/CitizenFX_log_2026-01-01T000000.log", "OR: @app/c.lua:2: nil value^7\n");
        log("fxserver.log", "[ script:app] SCRIPT ERROR: @app/../../server.cfg:1: outside\n");
        w.read();
        let mut errors: Vec<_> = w.errors().cloned().collect();
        errors.sort_by_key(|e| e.side.name());
        assert_eq!(errors[0].file, Some((app.join("c.lua"), 2)));
        assert_eq!(errors[1].file, None);
        let text = report(&w, &[&errors[0]], 5);
        assert!(text.starts_with("[client] resources/[own]/app/c.lua:2 (1x, last 0 s ago)\n  nil value\n"), "{text}");
        assert!(text.contains("→     2 | print(t.x)"), "{text}");
        assert!(!w.poll());
        // Saving the file drops its error; a new client session starts empty.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(app.join("c.lua"), "print(1)\n").unwrap();
        assert!(w.poll());
        assert_eq!(w.errors().count(), 1);
        log("client/CitizenFX_log_2026-01-02T000000.log", "[ 5] [p] MainThrd/ hello\n");
        w.read();
        assert!(w.errors().all(|e| e.side == Side::Server));
        // On another server a file of the same name is not ours.
        let join = "Network connected, triggering initial game load...";
        let error = "SCRIPT ERROR: @app/c.lua:1: x";
        let session = |resources: &str| {
            format!(
                "[ 6] [p] net/ Required resources: {resources} \n[ 7] [p] net/ {join}\n[ 8] [p] MainThrd/ {error}\n"
            )
        };
        std::thread::sleep(Duration::from_millis(30));
        log("client/CitizenFX_log_2026-01-02T000000.log", &session("app r1 r2 r3 r4 r5 r6 r7"));
        w.read();
        assert!(w.client_elsewhere() && w.errors().all(|e| e.side == Side::Server));
        log("client/CitizenFX_log_2026-01-02T000000.log", &session("app monitor"));
        w.read();
        assert!(!w.client_elsewhere() && w.errors().any(|e| e.side == Side::Client));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
