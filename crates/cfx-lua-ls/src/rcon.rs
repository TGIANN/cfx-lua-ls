//! Console commands to the local FXServer over RCON, and its console log: the MCP
//! tools `server_command` and `server_log`, and `cfx-lua-ls rcon` (which the VS
//! Code commands run). The server is the one whose `server.cfg` is in the given
//! path's folder or above it. Its cfg files give the password, which is never
//! shown, and the port; packets only go to 127.0.0.1.

use crate::runtime::{self, Side, Watcher};
use serde_json::Value;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::net::{Ipv4Addr, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const HEADER: &[u8] = b"\xff\xff\xff\xff";
/// The answer comes once the command has run on the server's main thread, and
/// starting a large resource holds that thread for seconds.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// How long an answer may take before the server is asked whether it dropped the command.
const PROBE_EVERY: Duration = Duration::from_millis(500);
const MAX_WAIT: f64 = 30.0;
/// txAdmin writes the console log every 5 s (measured).
const LOG_FLUSH: Duration = Duration::from_millis(5500);
/// The part of a log that is read, from its end.
const MAX_LOG: u64 = 4 << 20;
/// Log lines shown after a command.
const MAX_LINES: usize = 200;

/// The server a path belongs to.
pub(crate) struct Server {
    /// The folder of `server.cfg`.
    pub(crate) root: PathBuf,
    settings: Settings,
}

#[derive(Default)]
struct Settings {
    password: Option<String>,
    /// `rcon_password` without `set`: FXServer ignores it.
    bare_password: bool,
    port: Option<u16>,
}

impl Server {
    pub(crate) fn find(path: &Path) -> Result<Server, String> {
        let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let root = path
            .ancestors()
            .find(|d| d.join("server.cfg").is_file())
            .ok_or_else(|| format!("no server.cfg in {} or a folder above it", path.display()))?;
        let mut settings = Settings::default();
        read_cfg(root, Path::new("server.cfg"), &mut settings, 0);
        Ok(Server { root: root.to_path_buf(), settings })
    }

    fn port(&self) -> u16 {
        self.settings.port.unwrap_or(30120)
    }

    /// The console log txAdmin writes: `<profile>/logs/fxserver.log` of the
    /// profile whose `config.json` names this server's folder.
    pub(crate) fn log(&self) -> Option<PathBuf> {
        let same = |p: &str| std::fs::canonicalize(p).ok() == std::fs::canonicalize(&self.root).ok();
        // The server's folder is in `txData`, is `txData`, or is next to it.
        self.root
            .ancestors()
            .take(3)
            .flat_map(|d| [d.to_path_buf(), d.join("txData")])
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|profile| {
                let config = std::fs::read(profile.join("config.json")).unwrap_or_default();
                let config: Value = serde_json::from_slice(&config).unwrap_or_default();
                // `fxRunner.serverDataPath` in older txAdmin configs.
                let data = config["server"]["dataPath"].as_str().or(config["fxRunner"]["serverDataPath"].as_str());
                data.is_some_and(same)
            })
            .map(|profile| profile.join("logs").join("fxserver.log"))
            .filter(|log| log.is_file())
    }

    /// Runs a console command; the answer is what the command printed, `None` when
    /// that was too long for FXServer to send.
    fn send(&self, command: &str) -> Result<Option<String>, String> {
        let password = match &self.settings.password {
            Some(p) if p.contains(char::is_whitespace) => {
                return Err("rcon_password has a space in it: FXServer cannot read such a password over RCON".into());
            }
            Some(p) if !p.is_empty() => p,
            _ if self.settings.bare_password => {
                return Err(format!(
                    "RCON is off: {} has `rcon_password` without `set`, which FXServer ignores. Write `set rcon_password \"...\"` and restart the server.",
                    self.root.display()
                ));
            }
            _ => {
                return Err(format!(
                    "RCON is off: add `set rcon_password \"<a password>\"` to {} and restart the server.",
                    self.root.join("server.cfg").display()
                ));
            }
        };
        let port = self.port();
        let Some(reply) = exchange(port, password, command)? else { return Ok(None) };
        let text = reply.strip_prefix(HEADER).and_then(|b| b.strip_prefix(b"print ")).unwrap_or(&reply);
        let text = plain(&String::from_utf8_lossy(text));
        match text.trim() {
            "Invalid password." => Err(format!(
                "the server on port {port} refused the password in {}: another server runs on that port, or the password changed since it started",
                self.root.display()
            )),
            t if t.starts_with("The server must set rcon_password") => Err(format!(
                "the server on port {port} runs without rcon_password: restart it so it reads the cfg, or another server runs on that port"
            )),
            t => Ok(Some(t.to_string())),
        }
    }
}

/// Names the last command that ran (`exchange`).
const MARK: &str = "cfx_lua_ls_rcon";

/// Sends a command and returns the packet that answers it, `None` when it ran but
/// its answer was lost. FXServer answers a command with one packet, an empty one
/// included, but now and then drops a command unread (about one in eight, measured
/// on a live server), and an answer of some KB never arrives. So the command sets a
/// convar to a number of its own first; commands run in the order they arrive, and
/// the convar asked for later tells whether this one ran. Only one that did not is
/// sent again.
fn exchange(port: u16, password: &str, command: &str) -> Result<Option<Vec<u8>>, String> {
    let id = format!("{}-{:?}", std::process::id(), std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos());
    let marked = format!("set {MARK} {id}\n{command}");
    let failed = |e: std::io::Error| format!("RCON on port {port}: {e}");
    let open = || -> std::io::Result<UdpSocket> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.connect((Ipv4Addr::LOCALHOST, port))?;
        socket.set_read_timeout(Some(PROBE_EVERY))?;
        Ok(socket)
    };
    let send = |socket: &UdpSocket, command: &str| {
        socket.send(&[HEADER, format!("rcon {password} {command}").as_bytes()].concat())
    };
    // `None`: no answer yet.
    let receive = |socket: &UdpSocket| -> std::io::Result<Option<Vec<u8>>> {
        let mut buf = vec![0; 1 << 16];
        match socket.recv(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                Ok(Some(buf))
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(e),
        }
    };
    // The system reports a closed local port at once.
    let closed = |e: &std::io::Error| matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused);
    // The convar is one for the server: another process (the editor, a second agent)
    // sends its command after this one is settled. Unlocked when closed.
    let lock = std::env::temp_dir().join(format!("cfx-lua-ls-rcon-{port}.lock"));
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(lock).map_err(failed)?;
    lock.lock().map_err(failed)?;
    let start = Instant::now();
    loop {
        let (main, probe) = (open().map_err(failed)?, open().map_err(failed)?);
        send(&main, &marked).map_err(failed)?;
        loop {
            match receive(&main) {
                Ok(Some(reply)) => return Ok(Some(reply)),
                Ok(None) => {}
                Err(e) if closed(&e) => {
                    return Err(format!("the server is not running: nothing listens on UDP port {port}"));
                }
                Err(e) => return Err(failed(e)),
            }
            if start.elapsed() > REPLY_TIMEOUT {
                return Err(format!(
                    "no answer from port {port} in {} s: the server is busy. The command may have run; read the log before sending it again.",
                    REPLY_TIMEOUT.as_secs()
                ));
            }
            match send(&probe, MARK).and_then(|_| receive(&probe)) {
                Ok(None) => {}
                // The answer may have come between the two reads.
                Ok(Some(mark)) => match receive(&main) {
                    Ok(Some(reply)) => return Ok(Some(reply)),
                    _ if String::from_utf8_lossy(&mark).contains(&id) => return Ok(None),
                    _ => break,
                },
                Err(e) if closed(&e) => return Err("the server stopped before it answered".into()),
                Err(e) => return Err(failed(e)),
            }
        }
    }
}

/// Reads a cfg file and the ones it `exec`s, in order. Only plain relative paths
/// inside the server's folder are followed.
fn read_cfg(root: &Path, rel: &Path, out: &mut Settings, depth: usize) {
    if depth > 8 || !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return;
    }
    let text = std::fs::read(root.join(rel)).unwrap_or_default();
    for line in String::from_utf8_lossy(&text).trim_start_matches('\u{feff}').lines() {
        for words in commands(line) {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            match words[..] {
                ["set" | "setr" | "sets", name, value, ..] if name.eq_ignore_ascii_case("rcon_password") => {
                    out.password = Some(value.to_string());
                }
                [name, _, ..] if name.eq_ignore_ascii_case("rcon_password") => out.bare_password = true,
                ["endpoint_add_udp", address, ..] if out.port.is_none() => {
                    out.port = address.rsplit(':').next().and_then(|p| p.parse().ok());
                }
                ["exec", file, ..] => read_cfg(root, Path::new(file), out, depth + 1),
                _ => {}
            }
        }
    }
}

/// The commands of a cfg line, as words: `;` separates commands, `#` and `//` at
/// the start of a word begin a comment, quotes hold a word together.
fn commands(line: &str) -> Vec<Vec<String>> {
    let mut all = vec![Vec::new()];
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            ';' => {
                chars.next();
                all.push(Vec::new());
            }
            c if c.is_whitespace() => {
                chars.next();
            }
            '#' => break,
            '"' => {
                chars.next();
                all.last_mut().unwrap().push(chars.by_ref().take_while(|c| *c != '"').collect());
            }
            _ => {
                let mut word = String::new();
                while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !matches!(c, ';' | '"')) {
                    word.push(c);
                }
                if word.starts_with("//") {
                    break;
                }
                all.last_mut().unwrap().push(word);
            }
        }
    }
    all
}

/// Text without terminal colours (`ESC [ ... letter`), FiveM's own (`^3`) and
/// carriage returns.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                chars.by_ref().skip(1).find(char::is_ascii_alphabetic);
            }
            '^' if chars.next_if(char::is_ascii_digit).is_some() => {}
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// The log from `from` on, its last `MAX_LOG` bytes at most; the whole file when
/// a new one was started since.
fn read_log(log: &Path, from: u64) -> Result<String, String> {
    let read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(log)?;
        let len = file.metadata()?.len();
        let from = if from > len { 0 } else { from };
        file.seek(SeekFrom::Start(from.max(len.saturating_sub(MAX_LOG))))?;
        let mut bytes = Vec::new();
        file.take(MAX_LOG).read_to_end(&mut bytes)?;
        Ok(plain(&String::from_utf8_lossy(&bytes)))
    };
    read().map_err(|e| format!("{}: {e}", log.display()))
}

fn last_lines(lines: &[&str], max: usize) -> String {
    let skipped = lines.len().saturating_sub(max);
    let note = if skipped > 0 { format!("({skipped} earlier lines left out)\n") } else { String::new() };
    note + &lines[skipped..].join("\n")
}

/// Runs `command` on the server `path` belongs to: what it printed, then what the
/// console logged until `wait` seconds after it (0: the answer alone).
pub(crate) fn command(path: &Path, command: &str, wait: f64) -> Result<String, String> {
    if command.trim().is_empty() {
        return Err("the command is empty".into());
    }
    if !(0.0..=MAX_WAIT).contains(&wait) {
        return Err(format!("wait is 0 to {MAX_WAIT} seconds"));
    }
    let server = Server::find(path)?;
    let log = server.log();
    let mut errors = Watcher::new(path)?;
    errors.read();
    let known = errors.seen();
    let from = log.as_ref().and_then(|l| l.metadata().ok()).map_or(0, |m| m.len());
    let reply = server.send(command.trim())?;
    let answered = reply.is_some();
    let mut out = match reply {
        Some(r) if r.is_empty() => "(the command printed nothing)".to_string(),
        Some(r) => r,
        None => "(the command ran; its answer was too long for FXServer to send)".to_string(),
    };
    if wait == 0.0 && answered {
        return Ok(out);
    }
    let Some(log) = log else {
        std::thread::sleep(Duration::from_secs_f64(wait));
        out += "\n--- no txAdmin console log found for this server: its later errors are not shown ---";
        return Ok(out + &client_errors(&mut errors, known));
    };
    std::thread::sleep(Duration::from_secs_f64(wait));
    // What was logged so far is in the file after txAdmin's next write.
    let size = || log.metadata().map(|m| m.len()).ok();
    let (before, asked) = (size(), Instant::now());
    while size() == before && asked.elapsed() < LOG_FLUSH {
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = read_log(&log, from)?;
    // The `rcon` channel holds the command, `rcon/cmd` the convar `exchange` asks
    // for, the other `rcon/...` ones the answer: shown
    // above, or lost and only here.
    let repeated = |l: &str| {
        let channel = l.strip_prefix('[').and_then(|l| l.split_once(']')).map_or("", |(c, _)| c.trim());
        channel == "rcon" || channel == "rcon/cmd" || (answered && channel.starts_with("rcon/"))
    };
    let after: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty() && !repeated(l)).collect();
    if after.is_empty() {
        out += &format!("\n--- nothing else in the console log within {wait} s ---");
    } else {
        out += &format!("\n--- console log, until {wait} s after ---\n{}", last_lines(&after, MAX_LINES));
    }
    Ok(out + &client_errors(&mut errors, known))
}

/// The errors this machine's game client logged since `known`.
fn client_errors(watcher: &mut Watcher, known: u64) -> String {
    watcher.read();
    let new: Vec<_> = watcher.errors().filter(|e| e.side == Side::Client && e.seen > known).collect();
    if new.is_empty() {
        return String::new();
    }
    format!("\n--- client errors since the command ---\n{}", runtime::report(watcher, &new, 20))
}

/// The end of the console log; with `query`, the lines that contain it.
pub(crate) fn log_tail(path: &Path, lines: usize, query: Option<&str>) -> Result<String, String> {
    let server = Server::find(path)?;
    let log = server.log().ok_or_else(|| {
        format!("no txAdmin profile (config.json, logs/fxserver.log) found for the server in {}", server.root.display())
    })?;
    let text = read_log(&log, 0)?;
    let query = query.map(str::to_lowercase);
    let found: Vec<&str> =
        text.lines().filter(|l| query.as_ref().is_none_or(|q| l.to_lowercase().contains(q.as_str()))).collect();
    Ok(if found.is_empty() { "(no such lines in the console log)".into() } else { last_lines(&found, lines) })
}

/// `cfx-lua-ls rcon <path> [--wait <seconds>] <command>...`
pub(crate) fn rcon_cmd(args: &[String]) {
    let usage = || -> ! {
        eprintln!("usage: cfx-lua-ls rcon <file-or-folder-of-the-server> [--wait <seconds>] <command>...");
        std::process::exit(2);
    };
    let [path, rest @ ..] = args else { usage() };
    let (wait, words) = match rest {
        [flag, seconds, rest @ ..] if flag == "--wait" => (seconds.parse().unwrap_or_else(|_| usage()), rest),
        _ => (DEFAULT_WAIT, rest),
    };
    if words.is_empty() {
        usage();
    }
    match command(Path::new(path), &words.join(" "), wait) {
        Ok(text) => println!("{text}"),
        Err(e) => {
            eprintln!("cfx-lua-ls rcon: {e}");
            std::process::exit(1);
        }
    }
}

pub(crate) const DEFAULT_WAIT: f64 = 1.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// `<tmp>/txData/{app.base,default}`: a server and its txAdmin profile.
    fn server(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("cfx-rcon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let base = root.join("app.base");
        std::fs::create_dir_all(base.join("resources/app")).unwrap();
        std::fs::create_dir_all(root.join("default/logs")).unwrap();
        let config = serde_json::json!({ "server": { "dataPath": base.to_string_lossy() } });
        std::fs::write(root.join("default/config.json"), config.to_string()).unwrap();
        std::fs::write(root.join("default/logs/fxserver.log"), "[ resources] old line\n").unwrap();
        for (file, text) in files {
            std::fs::write(base.join(file), text).unwrap();
        }
        root
    }

    /// Answers one packet like FXServer does and returns what it was sent.
    fn answer(reply: &'static str, log: Option<(PathBuf, &'static str)>) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let run = std::thread::spawn(move || {
            let mut buf = [0; 1024];
            let (n, from) = socket.recv_from(&mut buf).unwrap();
            socket.send_to(&[HEADER, b"print ", reply.as_bytes()].concat(), from).unwrap();
            // Written later, as txAdmin does.
            if let Some((file, text)) = log {
                std::thread::sleep(Duration::from_millis(400));
                std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + text).unwrap();
            }
            buf[..n].to_vec()
        });
        (port, run)
    }

    #[test]
    fn cfg_words() {
        assert_eq!(commands("set a \"b; # c\" # d"), [["set", "a", "b; # c"]]);
        assert_eq!(commands("set a http://x;ensure b // c"), [vec!["set", "a", "http://x"], vec!["ensure", "b"]]);
        assert_eq!(commands("# set a b"), [Vec::<String>::new()]);
    }

    #[test]
    fn runs_a_command_and_reads_the_log() {
        let root = server("run", &[]);
        let log = root.join("default/logs/fxserver.log");
        let printed = "[ rcon/resources] Started resource app\n[ script:app] \x1b[31mSCRIPT ERROR\x1b[0m: x\n";
        let (port, run) = answer("^2Started resource app^7 a^b\n", Some((log, printed)));
        let base = root.join("app.base");
        std::fs::write(base.join("server.cfg"), "exec env.cfg # secrets\n#set rcon_password old\n").unwrap();
        let env = format!("endpoint_add_udp \"0.0.0.0:{port}\"\nset rcon_password \"pw\"\n");
        std::fs::write(base.join("env.cfg"), env).unwrap();
        let out = command(&base.join("resources/app"), "ensure app", 0.1).unwrap();
        let sent = run.join().unwrap();
        assert!(sent.starts_with(b"\xff\xff\xff\xffrcon pw set cfx_lua_ls_rcon ") && sent.ends_with(b"\nensure app"));
        assert_eq!(
            out,
            "Started resource app a^b\n--- console log, until 0.1 s after ---\n[ script:app] SCRIPT ERROR: x"
        );
        assert_eq!(log_tail(&base, 1, None).unwrap(), "(2 earlier lines left out)\n[ script:app] SCRIPT ERROR: x");
        assert_eq!(log_tail(&base, 9, Some("OLD")).unwrap(), "[ resources] old line");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sends_a_dropped_command_again_and_a_slow_one_once() {
        for dropped in [true, false] {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = socket.local_addr().unwrap().port();
            let run = std::thread::spawn(move || {
                let mut buf = [0; 1024];
                let mut ran = 0;
                let (_, first) = socket.recv_from(&mut buf).unwrap();
                if !dropped {
                    // The main thread is held: probes pile up behind the command.
                    std::thread::sleep(Duration::from_millis(1300));
                    ran += 1;
                    socket.send_to(b"\xff\xff\xff\xffprint done", first).unwrap();
                    return ran;
                }
                loop {
                    let (n, from) = socket.recv_from(&mut buf).unwrap();
                    socket.send_to(b"\xff\xff\xff\xffprint done", from).unwrap();
                    if buf[..n].ends_with(b"ensure app") {
                        return ran + 1;
                    }
                }
            });
            assert_eq!(exchange(port, "pw", "ensure app").unwrap().unwrap(), b"\xff\xff\xff\xffprint done");
            assert_eq!(run.join().unwrap(), 1);
        }
    }

    #[test]
    fn a_command_whose_answer_is_lost_runs_once() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let run = std::thread::spawn(move || {
            let mut buf = [0; 1024];
            let (n, _) = socket.recv_from(&mut buf).unwrap();
            let sent = String::from_utf8_lossy(&buf[4..n]).into_owned();
            let id = sent.split_whitespace().nth(4).unwrap().to_string();
            let (n, from) = socket.recv_from(&mut buf).unwrap();
            assert!(buf[..n].ends_with(MARK.as_bytes()));
            socket.send_to(format!("print \"{MARK}\" is \"{id}\"").as_bytes(), from).unwrap();
        });
        assert_eq!(exchange(port, "pw", "ensure app").unwrap(), None);
        run.join().unwrap();
    }

    #[test]
    fn says_why_it_failed() {
        let fail = |root: &Path| command(&root.join("app.base"), "status", 0.0).unwrap_err();
        let root = server("off", &[("server.cfg", "rcon_password \"pw\"\n")]);
        assert!(fail(&root).contains("without `set`"));
        std::fs::write(root.join("app.base/server.cfg"), "exec ../env.cfg\n").unwrap();
        std::fs::write(root.join("env.cfg"), "set rcon_password outside\n").unwrap();
        assert!(fail(&root).contains("RCON is off: add"));
        let (port, run) = answer("Invalid password.\n", None);
        let cfg = format!("endpoint_add_udp \"0.0.0.0:{port}\"\nset rcon_password secret-pw\n");
        std::fs::write(root.join("app.base/server.cfg"), cfg).unwrap();
        let e = fail(&root);
        assert!(e.contains("refused the password") && !e.contains("secret-pw"), "{e}");
        run.join().unwrap();
        // The port is closed now.
        assert!(fail(&root).contains("not running"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(command(&root, "status", 0.0).unwrap_err().contains("no server.cfg"));
    }
}
