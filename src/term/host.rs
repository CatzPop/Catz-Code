//! Detached terminal host (board step 79): `catz-code.exe --term-host <id> ...` owns one `Pty`, keeps a capped byte log of its output
//! and serves it over loopback, so a terminal survives dashboard restarts. The dashboard is only a client (`attach` -> a `Session`).
//! Patterns follow `chathost.rs` (detached spawn from a per-build copy, `<id>.json` = ready + token, own protocol number) but the
//! wire format is separate: binary frames, raw VT bytes, no line JSON.
//!
//! Wire: the client's first line is the raw token from `<id>.json`, then frames `[type u8][len u32 le][payload]`.
//!   client -> host  ATTACH (empty) | INPUT (bytes for the shell) | RESIZE (cols u16, rows u16) | KILL | PING
//!   host -> client  HELLO (protocol u32, shell pid u32, cols u16, rows u16), DATA* (the log, then live output), REPLAYED (the log
//!                   ended, live output follows), EXIT (has-code u8, code u32; also right after REPLAYED for a shell that already ended), PONG
//! Protocol 2 (board step 86) lets more than one client in. ATTACH is the exclusive one: a new ATTACH drops the old exclusive client (its
//! connection is closed), and it answers the terminal's queries (cursor position, device attributes). ATTACH_SHARED (6) adds a client without
//! dropping anyone, and no ATTACH drops it: the dashboard uses it for a chat's terminal while the chat's MCP server (`termmcp.rs`) holds the
//! exclusive attach. Every client gets all output, may send INPUT, RESIZE and KILL; KILL needs no ATTACH. Two more host -> client frames:
//!   RESIZED (cols u16, rows u16): another client resized the terminal, apply it to your emulator without sending it back (it comes in order
//!                   with DATA, so the output after it is for the new size);
//!   ANSWER (u8): sent to shared clients after each change of who is attached: 1 = no exclusive client is attached and you are the oldest
//!                   shared one, so answer the queries yourself, 0 = another client does (a shared client starts quiet until told).
//! A client of protocol 1 (an older build) can't tell a protocol 2 host's frames apart, so the HELLO refuses it; this build still talks to
//! protocol 1 hosts (plain ATTACH only), so terminals left running by the previous build keep working.
//! Files under the terms folder: `<id>.json` (`TermInfo`, written when ready, removed after the exit grace), `<id>.out` (the log),
//! `<id>.exit` (`TermExit`, kept: a client that was away still learns the code and the last screen), `<id>.err` (why it couldn't start).
//! The log is capped (`LOG_CAP`): when the next output would pass it, the log is replaced by a snapshot of the host's own emulator
//! (screen, cursor, input modes, title), so a trimmed log still replays to the right screen and modes. History older than that is gone.
use super::{Link, Pty, PtyOpts, Session};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Wire protocol version (own, not `chathost::PROTOCOL`). Changes only when the wire format does.
pub const PROTOCOL: u32 = 2;
/// Oldest host protocol this build still attaches to (with plain ATTACH).
pub const MIN_PROTOCOL: u32 = 1;
/// How long the host lingers after the shell ends so an attached client can read the tail and the exit.
pub const EXIT_GRACE: Duration = Duration::from_secs(3);
/// Largest the output log gets (see the module doc).
pub const LOG_CAP: u64 = 8 << 20;
/// A host nobody has been attached to for this long ends its shell and exits (the terminal is abandoned).
pub const IDLE_LIMIT: Duration = Duration::from_secs(24 * 3600);

const C_ATTACH: u8 = 1;
const C_INPUT: u8 = 2;
const C_RESIZE: u8 = 3;
const C_KILL: u8 = 4;
const C_PING: u8 = 5;
const C_ATTACH_SHARED: u8 = 6;
const H_HELLO: u8 = 1;
const H_DATA: u8 = 2;
const H_REPLAYED: u8 = 3;
const H_EXIT: u8 = 4;
const H_PONG: u8 = 5;
const H_RESIZED: u8 = 6;
const H_ANSWER: u8 = 7;
const MAX_FRAME: usize = 1 << 20;
const DATA_CHUNK: usize = 64 * 1024;

fn frame(t: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + payload.len());
    v.push(t);
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(payload);
    v
}

fn read_frame(r: &mut impl Read, max: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 5];
    r.read_exact(&mut h)?;
    let len = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if len > max { return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large")); }
    let mut p = vec![0u8; len];
    r.read_exact(&mut p)?;
    Ok((h[0], p))
}

fn exit_payload(code: Option<u32>) -> Vec<u8> { let mut v = vec![code.is_some() as u8]; v.extend_from_slice(&code.unwrap_or(0).to_le_bytes()); v }
fn parse_exit(p: &[u8]) -> Option<u32> { (p.len() >= 5 && p[0] == 1).then(|| u32::from_le_bytes([p[1], p[2], p[3], p[4]])) }
fn size_payload(cols: u16, rows: u16) -> [u8; 4] { let (c, r) = (cols.to_le_bytes(), rows.to_le_bytes()); [c[0], c[1], r[0], r[1]] }

// ---- files ----

/// What `<id>.json` holds.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TermInfo { pub port: u16, pub token: String, pub pid: u32, pub shell_pid: u32, pub version: String, #[serde(default)] pub protocol: u32,
    /// The host process's start time (FILETIME ticks), so a reused pid is never taken for the host.
    #[serde(default)] pub started: u64 }

/// What `<id>.exit` holds: how the shell ended and the size of its screen (so the log can be replayed without a host).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct TermExit { pub code: Option<u32>, pub cols: u16, pub rows: u16 }

pub fn terms_dir() -> PathBuf { let d = crate::util::data_dir().join("terms"); let _ = std::fs::create_dir_all(&d); d }
pub fn info_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.json")) }
pub fn log_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.out")) }
pub fn err_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.err")) }
pub fn exit_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.exit")) }
pub fn read_info(dir: &Path, id: &str) -> Option<TermInfo> { serde_json::from_slice(&std::fs::read(info_path(dir, id)).ok()?).ok() }
pub fn read_exit(dir: &Path, id: &str) -> Option<TermExit> { serde_json::from_slice(&std::fs::read(exit_path(dir, id)).ok()?).ok() }
/// Delete every file of terminal `id` (after its host is gone and the terminal is closed for good).
pub fn remove_files(dir: &Path, id: &str) { for p in [info_path(dir, id), log_path(dir, id), err_path(dir, id), exit_path(dir, id)] { let _ = std::fs::remove_file(p); } }

/// `<id>.meta`: whose terminal this is. Written before the host starts (by the dashboard for a terminal it opens, by `--term-mcp` for a chat's)
/// and removed when the terminal is closed; a terminal without one is not ours and is left alone.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct TermMeta {
    pub project: String,
    pub cwd: String,
    pub title: String,
    /// The chat that runs its commands here (`--term-mcp --chat <id>`); None = opened from the Terminal tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// The shell's command line, so whoever attaches later knows which shell it talks to (`exec::Shell::from_cmdline`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shell: String,
}
pub fn meta_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.meta")) }
pub fn read_meta(dir: &Path, id: &str) -> Option<TermMeta> { serde_json::from_slice(&std::fs::read(meta_path(dir, id)).ok()?).ok() }
pub fn write_meta(dir: &Path, id: &str, m: &TermMeta) { let _ = crate::util::write_atomic(&meta_path(dir, id), &serde_json::to_vec(m).unwrap_or_default()); }

/// The terminal id of chat `chat`'s own terminal (one per chat; only the characters a host id may have).
pub fn chat_term_id(chat: &str) -> String {
    let s: String = chat.chars().take(80).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("chat-{s}")
}

fn write_json_atomic(path: &Path, v: &impl Serialize) {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, serde_json::to_vec(v).unwrap_or_default()).is_ok() && std::fs::rename(&tmp, path).is_err() { let _ = std::fs::remove_file(&tmp); }
}

/// Is the process `info.pid` really the host that wrote `info` (same start time, not a stranger that got its pid)?
pub fn host_alive(info: &TermInfo) -> bool { info.started != 0 && crate::util::pid_alive(info.pid) && crate::chathost::process_started(info.pid) == Some(info.started) }
/// Can this build attach to the host that wrote `info` (plain ATTACH)?
pub fn protocol_compatible(info: &TermInfo) -> bool { (MIN_PROTOCOL..=PROTOCOL).contains(&info.protocol) }
/// Does that host take a second, shared client (`attach_shared`)?
pub fn supports_shared(info: &TermInfo) -> bool { info.protocol >= 2 }

// ---- starting a host ----

/// Everything a host needs, as `--term-host` arguments.
#[derive(Clone, Debug)]
pub struct HostArgs { pub id: String, pub dir: PathBuf, pub opts: PtyOpts, pub grace: Duration, pub log_cap: u64 }

impl HostArgs {
    pub fn new(id: &str, dir: &Path, opts: PtyOpts) -> HostArgs { HostArgs { id: id.into(), dir: dir.into(), opts, grace: EXIT_GRACE, log_cap: LOG_CAP } }

    fn to_args(&self) -> Vec<String> {
        let mut v: Vec<String> = ["--term-host", &self.id, "--dir", &self.dir.to_string_lossy(), "--cols", &self.opts.cols.max(1).to_string(), "--rows", &self.opts.rows.max(1).to_string(),
            "--grace", &self.grace.as_millis().to_string(), "--log-cap", &self.log_cap.to_string()].iter().map(|s| s.to_string()).collect();
        if let Some(c) = &self.opts.cwd { v.push("--cwd".into()); v.push(c.to_string_lossy().into_owned()); }
        for (k, val) in &self.opts.env { v.push("--env".into()); v.push(format!("{k}={val}")); }
        v.push("--cmd".into());
        v.push(self.opts.cmdline.clone());
        v
    }

    /// Parse the arguments of `--term-host` (options are read in order, each value is the next argument, so a value may look like a flag).
    pub fn parse(args: &[String]) -> Result<HostArgs, String> {
        let mut a = HostArgs { id: String::new(), dir: PathBuf::new(), opts: PtyOpts { cols: 80, rows: 24, ..Default::default() }, grace: EXIT_GRACE, log_cap: LOG_CAP };
        let mut have_dir = false;
        let mut i = 1; // [0] is the exe
        while i < args.len() {
            let flag = args[i].as_str();
            if !matches!(flag, "--term-host" | "--dir" | "--cols" | "--rows" | "--grace" | "--log-cap" | "--cwd" | "--env" | "--cmd") { i += 1; continue; }
            let v = args.get(i + 1).ok_or_else(|| format!("{flag} needs a value"))?;
            match flag {
                "--term-host" => a.id = v.clone(),
                "--dir" => { a.dir = PathBuf::from(v); have_dir = true; }
                "--cols" => a.opts.cols = v.parse().map_err(|_| "bad --cols")?,
                "--rows" => a.opts.rows = v.parse().map_err(|_| "bad --rows")?,
                "--grace" => a.grace = Duration::from_millis(v.parse().map_err(|_| "bad --grace")?),
                "--log-cap" => a.log_cap = v.parse().map_err(|_| "bad --log-cap")?,
                "--cwd" => a.opts.cwd = Some(PathBuf::from(v)),
                "--env" => { let (k, val) = v.split_once('=').ok_or("bad --env")?; a.opts.env.push((k.into(), val.into())); }
                _ => a.opts.cmdline = v.clone(),
            }
            i += 2;
        }
        if a.id.is_empty() || !a.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') { return Err("missing or bad terminal id".into()); }
        if a.opts.cmdline.trim().is_empty() { return Err("missing --cmd".into()); }
        if !have_dir { a.dir = terms_dir(); }
        a.opts.cols = a.opts.cols.max(1);
        a.opts.rows = a.opts.rows.max(1);
        if a.log_cap == 0 { a.log_cap = LOG_CAP; }
        Ok(a)
    }
}

/// Start a host for `a` fully detached (no console, own process group, not in the dashboard's job; it also breaks away from any job
/// the dashboard runs in, and starts without that flag when a job forbids it). It runs from a per-build copy of `exe` in `bin`
/// (production: `chathost::hosts_dir().join("bin")`), so a running host never locks the installed exe. Returns the host's pid.
pub fn spawn_detached(exe: &Path, bin: &Path, a: &HostArgs) -> io::Result<u32> {
    use std::os::windows::process::CommandExt;
    let copy = crate::chathost::host_exe_copy(bin, exe);
    let exe = copy.as_deref().unwrap_or(exe);
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let args = a.to_args();
    let build = |flags: u32| {
        let mut c = Command::new(exe);
        c.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .creation_flags(flags | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | crate::util::CREATE_NO_WINDOW);
        c
    };
    match build(CREATE_BREAKAWAY_FROM_JOB).spawn() {
        Ok(ch) => Ok(ch.id()),
        Err(_) => Ok(build(0).spawn()?.id()),
    }
}

/// After `spawn_detached`: wait until the host has written `<id>.json`. Err = the host died first (with its `<id>.err` text) or never got
/// ready (then it is ended, so nothing runs that no one can talk to).
pub fn wait_ready(dir: &Path, id: &str, host_pid: u32, timeout: Duration) -> Result<TermInfo, String> {
    let t = Instant::now();
    loop {
        if let Some(i) = read_info(dir, id).filter(|i| i.pid == host_pid) { return Ok(i); }
        if !crate::util::pid_alive(host_pid) {
            let e = std::fs::read_to_string(err_path(dir, id)).unwrap_or_default();
            return Err(if e.trim().is_empty() { "Couldn't start the terminal (the terminal host stopped)".into() } else { crate::util::clip(e.trim(), 400) });
        }
        if t.elapsed() > timeout { crate::chathost::kill_pid(host_pid); return Err("Couldn't start the terminal (the terminal host didn't answer)".into()); }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// `spawn_detached` + `wait_ready`.
pub fn start(exe: &Path, bin: &Path, a: &HostArgs, timeout: Duration) -> Result<TermInfo, String> {
    let pid = spawn_detached(exe, bin, a).map_err(|e| format!("Couldn't start the terminal host: {e}"))?;
    wait_ready(&a.dir, &a.id, pid, timeout)
}

fn connect(info: &TermInfo, timeout: Duration) -> io::Result<TcpStream> {
    let mut s = TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], info.port)), timeout)?;
    let _ = s.set_nodelay(true);
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    s.write_all(format!("{}\n", info.token).as_bytes())?;
    Ok(s)
}

/// End terminal `id` for good (shell and host): a KILL on a short connection of its own, else (unreachable) the host is ended by pid,
/// but only while `<id>.json` still names a live process that really is that host. Returns whether something was sent or ended.
pub fn stop_host(dir: &Path, id: &str, host_pid: u32) -> bool {
    let Some(info) = read_info(dir, id).filter(|i| i.pid == host_pid && host_alive(i)) else { return false };
    if connect(&info, Duration::from_millis(500)).and_then(|mut s| s.write_all(&frame(C_KILL, &[]))).is_ok() { return true; }
    crate::chathost::kill_pid(host_pid);
    true
}

// ---- dashboard side: a Session fed by a host ----

struct HostLink { tx: mpsc::Sender<Vec<u8>>, sock: TcpStream, pid: u32 }

impl Link for HostLink {
    fn write(&self, bytes: &[u8]) { for c in bytes.chunks(DATA_CHUNK) { let _ = self.tx.send(frame(C_INPUT, c)); } }
    fn resize(&self, cols: u16, rows: u16) { let _ = self.tx.send(frame(C_RESIZE, &size_payload(cols, rows))); }
    fn kill(&self) { let _ = self.tx.send(frame(C_KILL, &[])); }
    fn pid(&self) -> u32 { self.pid }
}

impl Drop for HostLink {
    // The reader thread holds its own handle to the socket: without this it would never see the end of the connection.
    fn drop(&mut self) { let _ = self.sock.shutdown(Shutdown::Both); }
}

/// Connect to terminal `id` and return a `Session` showing its screen: the host's log is replayed before this returns (so it can take a
/// moment for a big log: call it from a backend thread, never the UI thread), then live output follows. Dropping the `Session` only
/// disconnects: the shell and the host keep running. A connection that ends without the shell ending finishes the session with no exit
/// code (a newer attach, from another window or copy, does that to the older one): attach again if `host_alive`.
/// A host that already ended (its `<id>.out` / `<id>.exit` are still there) gives a finished session showing its last screen.
/// Err = no such terminal, or a host of another protocol (leave it running, never kill it).
pub fn attach(dir: &Path, id: &str, repaint: Arc<dyn Fn() + Send + Sync>) -> io::Result<Session> { attach_as(dir, id, repaint, false) }

/// Like `attach`, but as one more client (host protocol 2 and up; see the module doc): it drops nobody and nobody drops it, it gets the same
/// output, input and resizes work, and it answers terminal queries only while no exclusive client is attached. A resize by another client is
/// applied to the session by itself. Err = the host is older than that: use `attach`.
pub fn attach_shared(dir: &Path, id: &str, repaint: Arc<dyn Fn() + Send + Sync>) -> io::Result<Session> { attach_as(dir, id, repaint, true) }

fn attach_as(dir: &Path, id: &str, repaint: Arc<dyn Fn() + Send + Sync>, shared: bool) -> io::Result<Session> {
    if let Some(info) = read_info(dir, id).filter(host_alive) {
        if !protocol_compatible(&info) || (shared && !supports_shared(&info)) { return Err(io::Error::new(io::ErrorKind::Unsupported, "this terminal runs on a host of another version")); }
        match attach_live(dir, id, &info, repaint.clone(), shared) {
            Ok(s) => return Ok(s),
            Err(e) if host_alive(&info) => return Err(e),
            Err(_) => {} // it ended while we connected: show its last screen
        }
    }
    dead_session(dir, id, repaint)
}

fn dead_session(dir: &Path, id: &str, repaint: Arc<dyn Fn() + Send + Sync>) -> io::Result<Session> {
    let log = std::fs::read(log_path(dir, id));
    let ex = read_exit(dir, id);
    if log.is_err() && ex.is_none() { return Err(io::Error::new(io::ErrorKind::NotFound, "no such terminal")); }
    let (cols, rows) = ex.as_ref().map_or((120, 30), |e| (e.cols, e.rows));
    let s = Session::with_link_later(cols, rows, repaint);
    s.replay(&log.unwrap_or_default());
    s.finish(ex.and_then(|e| e.code));
    Ok(s)
}

/// Live output for a client that must not answer terminal queries (another client does): parsed, tapped and repainted like `Session::feed`.
fn feed_quiet(s: &Session, bytes: &[u8]) {
    *s.inner.last_feed.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    let _ = s.parse(bytes, true); // the replies it collects are dropped
    (s.inner.repaint)();
}

/// Another client resized the terminal: resize the emulator only (the host and the others know already).
fn resize_local(s: &Session, cols: u16, rows: u16) {
    let (cols, rows) = (cols.max(1), rows.max(1));
    if s.size() == (cols, rows) { return; }
    s.inner.parser.lock().unwrap_or_else(|e| e.into_inner()).set_size(nz(rows), nz(cols));
    s.inner.generation.fetch_add(1, Ordering::Relaxed);
    (s.inner.repaint)();
}

fn attach_live(dir: &Path, id: &str, info: &TermInfo, repaint: Arc<dyn Fn() + Send + Sync>, shared: bool) -> io::Result<Session> {
    let mut s = connect(info, Duration::from_secs(1))?;
    s.write_all(&frame(if shared { C_ATTACH_SHARED } else { C_ATTACH }, &[]))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let (t, p) = read_frame(&mut s, MAX_FRAME)?;
    if t != H_HELLO || p.len() < 12 { return Err(io::Error::new(io::ErrorKind::InvalidData, "bad hello from the terminal host")); }
    let hello_protocol = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
    if !(MIN_PROTOCOL..=PROTOCOL).contains(&hello_protocol) || (shared && hello_protocol < 2) { return Err(io::Error::new(io::ErrorKind::Unsupported, "this terminal runs on a host of another version")); }
    let shell_pid = u32::from_le_bytes([p[4], p[5], p[6], p[7]]);
    let (cols, rows) = (u16::from_le_bytes([p[8], p[9]]), u16::from_le_bytes([p[10], p[11]]));

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut w = s.try_clone()?;
    std::thread::Builder::new().name("term-host-write".into()).spawn(move || { for f in rx { if w.write_all(&f).is_err() { break; } } })?;
    let session = Session::with_link_later(cols, rows, repaint);
    session.set_link(Arc::new(HostLink { tx, sock: s.try_clone()?, pid: shell_pid }));
    // The log: parsed without answering queries (they were answered long ago), until REPLAYED.
    let mut ended: Option<Option<u32>> = None;
    loop {
        match read_frame(&mut s, MAX_FRAME)? {
            (H_DATA, d) => session.replay(&d),
            (H_REPLAYED, _) => break,
            (H_EXIT, d) => ended = Some(parse_exit(&d)),
            _ => {}
        }
    }
    s.set_read_timeout(None)?;
    if let Some(code) = ended { session.finish(code); }
    let weak = Arc::downgrade(&session.inner);
    let (dir, id) = (dir.to_path_buf(), id.to_string());
    let answers = AtomicBool::new(!shared); // a shared client is quiet until the host says no exclusive client is there
    std::thread::Builder::new().name("term-host-read".into()).spawn(move || {
        let mut exited = ended.is_some();
        loop {
            match read_frame(&mut s, MAX_FRAME) {
                Ok((H_DATA, d)) => match weak.upgrade() {
                    Some(i) => { let me = Session { inner: i }; if answers.load(Ordering::Relaxed) { me.feed(&d) } else { feed_quiet(&me, &d) } }
                    None => break,
                },
                Ok((H_RESIZED, d)) if d.len() >= 4 => { if let Some(i) = weak.upgrade() { resize_local(&Session { inner: i }, u16::from_le_bytes([d[0], d[1]]), u16::from_le_bytes([d[2], d[3]])); } }
                Ok((H_ANSWER, d)) => answers.store(d.first() == Some(&1), Ordering::Relaxed),
                Ok((H_EXIT, d)) => { exited = true; if let Some(i) = weak.upgrade() { Session { inner: i }.finish(parse_exit(&d)); } }
                Ok(_) => {}
                Err(_) => {
                    if !exited { if let Some(i) = weak.upgrade() { Session { inner: i }.finish(read_exit(&dir, &id).and_then(|e| e.code)); } }
                    break;
                }
            }
        }
    })?;
    Ok(session)
}

// ---- the host process ----

/// `catz-code.exe --term-host <id> [--dir D] --cols N --rows N [--cwd D] [--env K=V]... [--grace MS] [--log-cap BYTES] --cmd <command line>`.
/// Returns the process exit code: 0 the shell ran and ended, 1 it couldn't start, 2 bad arguments, 3 that id already has a live host.
pub fn run(args: &[String]) -> i32 {
    match HostArgs::parse(args) {
        Ok(a) => run_host(a),
        Err(e) => { eprintln!("--term-host: {e}"); 2 }
    }
}

enum Out { Bytes(Vec<u8>), Close }

#[derive(Default)]
struct TitleCb { title: String }
impl vt100::Callbacks for TitleCb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) { self.title = String::from_utf8_lossy(title).chars().filter(|c| !c.is_control()).collect(); }
}

struct Log { file: std::fs::File, len: u64 }

impl Log {
    fn append(&mut self, b: &[u8]) { if self.file.write_all(b).is_ok() { self.len += b.len() as u64; } }
    fn reset_to(&mut self, b: &[u8]) { let _ = self.file.set_len(0); let _ = self.file.seek(SeekFrom::Start(0)); self.len = 0; self.append(b); }
    fn read_all(&mut self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.len as usize);
        if self.file.seek(SeekFrom::Start(0)).is_ok() { let _ = self.file.read_to_end(&mut v); }
        let _ = self.file.seek(SeekFrom::End(0));
        v
    }
}

/// One attached connection. `shared` = it came in with ATTACH_SHARED.
struct Client { gen_: u64, tx: mpsc::Sender<Out>, shared: bool }

struct Shared {
    log: Log,
    cap: u64,
    /// The host's own emulator, only used to snapshot the screen when the log is trimmed.
    parser: vt100::Parser<TitleCb>,
    size: (u16, u16),
    gen_: u64,
    clients: Vec<Client>,
    exit: Option<Option<u32>>,
}

fn nz(v: u16) -> std::num::NonZeroU16 { std::num::NonZeroU16::new(v.max(1)).unwrap_or(std::num::NonZeroU16::MIN) }

impl Shared {
    fn new(file: std::fs::File, cols: u16, rows: u16, cap: u64) -> Shared {
        Shared { log: Log { file, len: 0 }, cap, parser: vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 0, TitleCb::default()), size: (cols, rows), gen_: 0, clients: Vec::new(), exit: None }
    }

    /// Queue `f` (one whole frame) for every client but `except`.
    fn send_all(&self, f: &[u8], except: Option<u64>) {
        for c in self.clients.iter().filter(|c| Some(c.gen_) != except) { let _ = c.tx.send(Out::Bytes(f.to_vec())); }
    }

    /// Tell the shared clients whether they must answer terminal queries: only when no exclusive client is attached to do it, and then only
    /// the oldest shared client (two answers to one query would type garbage into the shell).
    fn tell_answerer(&self) {
        let answerer = if self.clients.iter().any(|c| !c.shared) { None } else { self.clients.iter().filter(|c| c.shared).map(|c| c.gen_).min() };
        for c in self.clients.iter().filter(|c| c.shared) { let _ = c.tx.send(Out::Bytes(frame(H_ANSWER, &[(Some(c.gen_) == answerer) as u8]))); }
    }

    /// Escape codes that rebuild the current screen, cursor, input modes and title in a fresh emulator.
    fn snapshot(&self) -> Vec<u8> {
        let mut v = self.parser.screen().state_formatted().into_bytes();
        let t = &self.parser.callbacks().title;
        if !t.is_empty() { v.extend_from_slice(format!("\x1b]0;{t}\x07").as_bytes()); }
        v
    }

    /// New shell output: into the emulator, the log (a snapshot instead when the log would pass its cap) and the attached client.
    fn output(&mut self, b: &[u8]) {
        self.parser.process(b);
        if self.log.len + b.len() as u64 > self.cap { let snap = self.snapshot(); self.log.reset_to(&snap); } else { self.log.append(b); }
        if !self.clients.is_empty() { self.send_all(&frame(H_DATA, b), None); }
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.parser.set_size(nz(rows), nz(cols));
        self.size = (cols.max(1), rows.max(1));
    }
}

struct Ctx {
    token: String,
    pty: Arc<Pty>,
    shared: Mutex<Shared>,
    stop: AtomicBool,
    /// Last time a client was attached (or dropped); the idle limit counts from here.
    last_client: Mutex<Instant>,
}

impl Ctx {
    /// Is `gen_` a client that is still attached (not dropped by a newer exclusive attach)?
    fn is_current(&self, gen_: Option<u64>) -> bool { gen_.is_some_and(|g| self.shared.lock().unwrap_or_else(|e| e.into_inner()).clients.iter().any(|c| c.gen_ == g)) }
}

/// Run one host to completion (the shell ends, then `grace` passes, then the host exits). See `run` for the exit codes.
pub fn run_host(a: HostArgs) -> i32 {
    let HostArgs { id, dir, opts, grace, log_cap } = a;
    let _ = std::fs::create_dir_all(&dir);
    if read_info(&dir, &id).is_some_and(|i| host_alive(&i)) { eprintln!("--term-host: terminal {id} already has a host"); return 3; }
    let _ = std::fs::remove_file(exit_path(&dir, &id));
    let _ = std::fs::remove_file(err_path(&dir, &id));
    let fail = |msg: String| { let _ = std::fs::write(err_path(&dir, &id), &msg); 1 };
    let listener = match TcpListener::bind("127.0.0.1:0") { Ok(l) => l, Err(e) => return fail(format!("terminal host: no port: {e}")) };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let file = match std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(true).open(log_path(&dir, &id)) { Ok(f) => f, Err(e) => return fail(format!("terminal host: no log: {e}")) };
    let pty = match Pty::new(&opts) { Ok(p) => Arc::new(p), Err(e) => return fail(format!("Couldn't start the terminal: {e}")) };
    let ctx = Arc::new(Ctx { token: format!("{}{}", crate::util::new_uuid(), crate::util::new_uuid()).replace('-', ""), pty: pty.clone(),
        shared: Mutex::new(Shared::new(file, opts.cols, opts.rows, log_cap)), stop: AtomicBool::new(false), last_client: Mutex::new(Instant::now()) });

    let (done_tx, done_rx) = mpsc::channel::<u32>();
    {
        let (c1, c2) = (ctx.clone(), ctx.clone());
        let (dir2, id2) = (dir.clone(), id.clone());
        pty.run(
            move |b| c1.shared.lock().unwrap_or_else(|e| e.into_inner()).output(b),
            move |code| {
                // Everything the shell printed is in the log already (the exit fires after the output was drained). The exit file goes first, so
                // a client that was away and arrives after the host is gone still learns the code.
                let (cols, rows) = c2.shared.lock().unwrap_or_else(|e| e.into_inner()).size;
                write_json_atomic(&exit_path(&dir2, &id2), &TermExit { code: Some(code), cols, rows });
                { let mut s = c2.shared.lock().unwrap_or_else(|e| e.into_inner());
                  s.exit = Some(Some(code));
                  s.send_all(&frame(H_EXIT, &exit_payload(Some(code))), None); }
                let _ = done_tx.send(code);
            },
        );
    }
    { // connections
        let ctx = ctx.clone();
        std::thread::spawn(move || { for s in listener.incoming().flatten() { let ctx = ctx.clone(); std::thread::spawn(move || serve_conn(ctx, s)); } });
    }
    { // idle watcher: nobody attached for IDLE_LIMIT -> end the shell; the wait below then returns and the host exits normally
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            while !ctx.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(30));
                let attached = !ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).clients.is_empty();
                let mut last = ctx.last_client.lock().unwrap_or_else(|e| e.into_inner());
                if attached { *last = Instant::now(); }
                if !attached && last.elapsed() >= IDLE_LIMIT { drop(last); ctx.pty.kill(); return; }
            }
        });
    }
    write_json_atomic(&info_path(&dir, &id), &TermInfo { port, token: ctx.token.clone(), pid: std::process::id(), shell_pid: pty.pid(), version: VERSION.into(), protocol: PROTOCOL,
        started: crate::chathost::process_started(std::process::id()).unwrap_or(0) });

    let _ = done_rx.recv(); // the shell ended (a killed one too)
    std::thread::sleep(grace);
    ctx.stop.store(true, Ordering::SeqCst);
    let _ = std::fs::remove_file(info_path(&dir, &id));
    0 // returning ends the process; the Pty's job takes anything the shell left behind
}

/// The first line of a connection: at most `limit` bytes, all of it within `total`. None = too long, too slow, or closed.
/// Reads one byte at a time so a frame right behind it stays in the socket.
fn read_token(s: &mut TcpStream, limit: usize, total: Duration) -> Option<String> {
    let t = Instant::now();
    let (mut line, mut b) = (Vec::new(), [0u8; 1]);
    loop {
        let left = total.checked_sub(t.elapsed()).filter(|d| !d.is_zero())?;
        s.set_read_timeout(Some(left)).ok()?;
        if !matches!(s.read(&mut b), Ok(1)) { return None; }
        if b[0] == b'\n' { return String::from_utf8(line).ok(); }
        if line.len() >= limit { return None; }
        line.push(b[0]);
    }
}

fn serve_conn(ctx: Arc<Ctx>, mut stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_nonblocking(false);
    let Ok(wstream) = stream.try_clone() else { return };
    if read_token(&mut stream, 128, Duration::from_secs(5)).is_none_or(|t| t != ctx.token) { let _ = stream.shutdown(Shutdown::Both); return; }
    let _ = stream.set_read_timeout(None);
    let _ = wstream.set_write_timeout(Some(Duration::from_secs(5)));
    let (tx, rx) = mpsc::channel::<Out>();
    std::thread::spawn(move || write_loop(wstream, rx));
    let mut my_gen: Option<u64> = None;
    while let Ok((t, p)) = read_frame(&mut stream, MAX_FRAME) {
        match t {
            C_PING => { let _ = tx.send(Out::Bytes(frame(H_PONG, &[]))); }
            C_KILL => ctx.pty.kill(),
            C_INPUT => { if ctx.is_current(my_gen) { ctx.pty.write(&p); } }
            C_RESIZE if p.len() >= 4 => {
                let (cols, rows) = (u16::from_le_bytes([p[0], p[1]]).max(1), u16::from_le_bytes([p[2], p[3]]).max(1));
                if ctx.is_current(my_gen) {
                    { let mut s = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                      s.resize(cols, rows);
                      s.send_all(&frame(H_RESIZED, &size_payload(cols, rows)), my_gen); } // the others' emulators follow, in order with the output
                    ctx.pty.resize(cols, rows);
                }
            }
            C_ATTACH | C_ATTACH_SHARED if my_gen.is_none() => {
                let shared_kind = t == C_ATTACH_SHARED;
                let mut s = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                // An exclusive attach drops the old exclusive client; a shared one drops nobody.
                if !shared_kind { s.clients.retain(|c| { if !c.shared { let _ = c.tx.send(Out::Close); } c.shared }); }
                s.gen_ += 1;
                my_gen = Some(s.gen_);
                // Hello, the log, "replayed", the exit if it already happened - all queued before the slot opens, so live output follows in order.
                let mut hello = Vec::with_capacity(12);
                hello.extend_from_slice(&PROTOCOL.to_le_bytes());
                hello.extend_from_slice(&ctx.pty.pid().to_le_bytes());
                hello.extend_from_slice(&size_payload(s.size.0, s.size.1));
                let _ = tx.send(Out::Bytes(frame(H_HELLO, &hello)));
                for c in s.log.read_all().chunks(DATA_CHUNK) { let _ = tx.send(Out::Bytes(frame(H_DATA, c))); }
                let _ = tx.send(Out::Bytes(frame(H_REPLAYED, &[])));
                if let Some(code) = s.exit { let _ = tx.send(Out::Bytes(frame(H_EXIT, &exit_payload(code)))); }
                let g = s.gen_;
                s.clients.push(Client { gen_: g, tx: tx.clone(), shared: shared_kind });
                s.tell_answerer(); // queued after the replay, before any live output (all under this lock)
                *ctx.last_client.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            }
            _ => {}
        }
    }
    // Gone: free our place if we still have one (a newer exclusive attach may have dropped it).
    let mut s = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(g) = my_gen {
        let n = s.clients.len();
        s.clients.retain(|c| c.gen_ != g);
        if s.clients.len() != n { s.tell_answerer(); *ctx.last_client.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now(); }
    }
    let _ = tx.send(Out::Close);
}

fn write_loop(mut w: TcpStream, rx: mpsc::Receiver<Out>) {
    while let Ok(o) = rx.recv() {
        match o { Out::Bytes(b) => { if w.write_all(&b).is_err() { break; } } Out::Close => break }
    }
    let _ = w.shutdown(Shutdown::Both); // also ends the read loop of a client that was replaced or stopped reading
}

// ---- checks ----

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> std::fs::File {
        let p = std::env::temp_dir().join(format!("catz-term-host-test-{tag}-{}.out", std::process::id()));
        std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(true).open(p).unwrap()
    }

    #[test]
    fn frames_round_trip_and_reject_oversize() {
        let f = frame(C_INPUT, b"abc");
        assert_eq!(read_frame(&mut &f[..], 16).unwrap(), (C_INPUT, b"abc".to_vec()));
        assert!(read_frame(&mut &f[..], 2).is_err());
        assert!(read_frame(&mut &f[..4], 16).is_err()); // cut short
        assert_eq!(parse_exit(&exit_payload(Some(7))), Some(7));
        assert_eq!(parse_exit(&exit_payload(None)), None);
    }

    #[test]
    fn host_args_round_trip_even_with_flag_looking_values() {
        let mut o = PtyOpts { cmdline: "\"C:\\a b\\claude.exe\" --resume x --cmd".into(), cwd: Some(PathBuf::from("D:\\my proj")), cols: 101, rows: 33, env: vec![("A".into(), "b=c".into())] };
        o.env.push(("--dir".into(), "x".into()));
        let mut a = HostArgs::new("t-1", Path::new("D:\\terms"), o);
        a.grace = Duration::from_millis(250);
        a.log_cap = 4096;
        let mut argv = vec!["catz-host.exe".to_string()];
        argv.extend(a.to_args());
        let b = HostArgs::parse(&argv).unwrap();
        assert_eq!((b.id.as_str(), b.dir.clone(), b.grace, b.log_cap), ("t-1", PathBuf::from("D:\\terms"), Duration::from_millis(250), 4096));
        assert_eq!((b.opts.cols, b.opts.rows, b.opts.cwd.clone()), (101, 33, Some(PathBuf::from("D:\\my proj"))));
        assert_eq!(b.opts.cmdline, a.opts.cmdline);
        assert_eq!(b.opts.env, a.opts.env);
        assert!(HostArgs::parse(&["x".into(), "--term-host".into(), "../evil".into(), "--cmd".into(), "cmd".into()]).is_err());
        assert!(HostArgs::parse(&["x".into(), "--term-host".into(), "ok".into()]).is_err());
    }

    #[test]
    fn trimmed_log_still_replays_to_the_same_screen_and_modes() {
        let mut s = Shared::new(temp_file("trim"), 40, 6, 600);
        s.output(b"\x1b]0;my title\x07\x1b[?2004h\x1b[?1h"); // bracketed paste + app cursor, set once, long before the trim
        for i in 0..80 { s.output(format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8).as_bytes()); }
        assert!(s.log.len <= 600, "log is {} bytes", s.log.len);
        let log = s.log.read_all();
        assert_eq!(log.len() as u64, s.log.len);
        let mut fresh = vt100::Parser::new_with_callbacks(nz(6), nz(40), 0, TitleCb::default());
        fresh.process(&log);
        assert_eq!(fresh.screen().contents(), s.parser.screen().contents());
        assert!(fresh.screen().bracketed_paste() && fresh.screen().application_cursor());
        assert_eq!(fresh.callbacks().title, "my title");
        assert_eq!(fresh.screen().cursor_position(), s.parser.screen().cursor_position());
        // output after the trim appends to the snapshot, and a replay of that is still right
        s.output(b"after");
        let log = s.log.read_all();
        let mut fresh = vt100::Parser::new_with_callbacks(nz(6), nz(40), 0, TitleCb::default());
        fresh.process(&log);
        assert_eq!(fresh.screen().contents(), s.parser.screen().contents());
        assert!(fresh.screen().contents().contains("after"));
    }

    fn info_with(protocol: u32) -> TermInfo { TermInfo { port: 1, token: "t".into(), pid: 1, shell_pid: 2, version: "v".into(), protocol, started: 1 } }

    #[test]
    fn protocol_one_hosts_still_attach_but_never_shared() {
        assert!(protocol_compatible(&info_with(1)) && protocol_compatible(&info_with(2)));
        assert!(!protocol_compatible(&info_with(0)) && !protocol_compatible(&info_with(3)));
        assert!(!supports_shared(&info_with(1)) && supports_shared(&info_with(2)));
    }

    #[test]
    fn chat_terminal_ids_are_valid_host_ids() {
        assert_eq!(chat_term_id("5f1c0a52-e9c4-4b5a-9d51"), "chat-5f1c0a52-e9c4-4b5a-9d51");
        for chat in ["a b/../c:d", "..\\evil", "ünï", &"x".repeat(300)] {
            let id = chat_term_id(chat);
            assert!(id.starts_with("chat-") && id.len() <= 85 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "{id}");
            assert!(HostArgs::parse(&["x".into(), "--term-host".into(), id, "--cmd".into(), "cmd".into()]).is_ok());
        }
    }

    #[test]
    fn meta_files_of_older_builds_still_read() {
        let m: TermMeta = serde_json::from_str(r#"{"project":"D:\\p","cwd":"D:\\p","title":"Terminal 1"}"#).unwrap();
        assert!(m.chat.is_none() && m.shell.is_empty());
        let j = serde_json::to_string(&m).unwrap();
        assert!(!j.contains("chat") && !j.contains("shell"), "{j}"); // an older build reading a plain terminal's meta sees what it always saw
        let owned = TermMeta { chat: Some("c1".into()), shell: "bash".into(), ..m };
        assert_eq!(serde_json::from_str::<TermMeta>(&serde_json::to_string(&owned).unwrap()).unwrap(), owned);
    }

    #[test]
    fn output_resize_and_answerer_reach_the_right_clients() {
        let mut s = Shared::new(temp_file("clients"), 40, 6, 1 << 20);
        let (t1, r1) = mpsc::channel::<Out>();
        let (t2, r2) = mpsc::channel::<Out>();
        s.clients.push(Client { gen_: 1, tx: t1, shared: false });
        s.clients.push(Client { gen_: 2, tx: t2, shared: true });
        let got = |r: &mpsc::Receiver<Out>| -> Vec<Vec<u8>> { r.try_iter().filter_map(|o| match o { Out::Bytes(b) => Some(b), Out::Close => None }).collect() };
        s.output(b"hi");
        assert_eq!((got(&r1), got(&r2)), (vec![frame(H_DATA, b"hi")], vec![frame(H_DATA, b"hi")])); // both clients get all output
        s.send_all(&frame(H_RESIZED, &size_payload(90, 20)), Some(1)); // a resize by client 1 goes to the others only
        assert_eq!((got(&r1), got(&r2)), (vec![], vec![frame(H_RESIZED, &size_payload(90, 20))]));
        s.tell_answerer(); // an exclusive client is there: the shared one stays quiet; the exclusive one is told nothing
        assert_eq!((got(&r1), got(&r2)), (vec![], vec![frame(H_ANSWER, &[0])]));
        s.clients.remove(0);
        s.tell_answerer(); // it left: the shared client answers now
        assert_eq!(got(&r2), vec![frame(H_ANSWER, &[1])]);
        let (t3, r3) = mpsc::channel::<Out>();
        s.clients.push(Client { gen_: 3, tx: t3, shared: true });
        s.tell_answerer(); // two shared clients: only the older one answers
        assert_eq!((got(&r2), got(&r3)), (vec![frame(H_ANSWER, &[1])], vec![frame(H_ANSWER, &[0])]));
    }

    #[test]
    fn untrimmed_log_is_the_raw_bytes() {
        let mut s = Shared::new(temp_file("raw"), 40, 6, 1 << 20);
        s.output(b"abc\x1b[31m");
        s.output(b"def");
        assert_eq!(s.log.read_all(), b"abc\x1b[31mdef");
        s.output(b"!");
        assert_eq!(s.log.read_all(), b"abc\x1b[31mdef!"); // reading leaves the write position at the end
    }
}

/// Host checks run at the end of `--term-selftest` (real detached hosts, temp folder only, no tokens). Returns true when they pass.
pub fn selftest() -> bool {
    let root = std::env::temp_dir().join(format!("catz-term-host-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    if let Err(e) = std::fs::create_dir_all(&root) { println!("FAIL host: cannot create {}: {e}", root.display()); return false; }
    let mut hosts: Vec<(PathBuf, String, u32)> = vec![];
    let r = selftest_run(&root, &mut hosts);
    for (_, id, pid) in &hosts { if crate::util::pid_alive(*pid) { println!("note host {id}: still running at the end, ending it"); crate::chathost::kill_pid(*pid); } }
    for (_, _, pid) in &hosts { wait_until(10, || !crate::util::pid_alive(*pid)); }
    for _ in 0..20 { if std::fs::remove_dir_all(&root).is_ok() { break; } std::thread::sleep(Duration::from_millis(250)); } // a host copy stays locked until its host is gone
    match r { Ok(()) => { println!("term host selftest: all ok"); true } Err(e) => { println!("term host selftest: FAILED ({e})"); false } }
}

fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() { return true; }
        std::thread::sleep(Duration::from_millis(25));
    }
    f()
}

fn step(name: &str, cond: bool, detail: impl FnOnce() -> String) -> Result<(), String> {
    if cond { println!("ok   host: {name}"); Ok(()) } else { println!("FAIL host: {name}: {}", detail()); Err(name.to_string()) }
}

/// (hwnd, pid, class) of every visible top-level window.
fn visible_windows() -> Vec<(isize, u32, String)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let mut buf = [0u16; 128];
                let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                (*(lp as *mut Vec<(isize, u32, String)>)).push((hwnd as isize, pid, String::from_utf16_lossy(&buf[..n])));
            }
        }
        1
    }
    let mut v = Vec::new();
    unsafe { EnumWindows(Some(each), &mut v as *mut Vec<(isize, u32, String)> as LPARAM); }
    v
}

/// The text after `label` on its last line that has it ("Columns:        90").
fn last_num(text: &str, label: &str) -> Option<u32> {
    let i = text.rfind(label)?;
    text[i + label.len()..].split_whitespace().next()?.parse().ok()
}

fn has_line(s: &Session, line: &str) -> bool { s.text().lines().any(|l| l.trim() == line) }

fn selftest_run(root: &Path, hosts: &mut Vec<(PathBuf, String, u32)>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (bin, dir) = (root.join("bin"), root.join("terms"));
    let noop: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let before = visible_windows();
    let opts = |cmd: &str, cols: u16, rows: u16| PtyOpts { cmdline: cmd.into(), cwd: Some(root.to_path_buf()), cols, rows, env: vec![] };
    let quick = |hosts: &mut Vec<(PathBuf, String, u32)>, id: &str, cmd: &str, cap: u64| -> Result<TermInfo, String> {
        let mut a = HostArgs::new(id, &dir, opts(cmd, 90, 25));
        a.grace = Duration::from_millis(300);
        if cap != 0 { a.log_cap = cap; }
        let pid = spawn_detached(&exe, &bin, &a).map_err(|e| format!("spawn host {id}: {e}"))?;
        hosts.push((dir.clone(), id.to_string(), pid));
        wait_ready(&dir, id, pid, Duration::from_secs(15))
    };

    // 1. a detached host with an interactive shell
    let info = quick(hosts, "a", "cmd.exe /k", 0)?;
    step("host starts detached and is ready", host_alive(&info) && crate::util::pid_alive(info.shell_pid) && info.protocol == PROTOCOL, || format!("{info:?}"))?;
    step("log file exists", log_path(&dir, "a").is_file(), String::new)?;

    // 2. attach: size and shell pid from the host, input reaches the shell, the child sees the console size
    let a = attach(&dir, "a", noop.clone()).map_err(|e| format!("attach a: {e}"))?;
    step("attach: size and shell pid", a.size() == (90, 25) && a.pid() == info.shell_pid && a.alive(), || format!("{:?} pid {} alive {}", a.size(), a.pid(), a.alive()))?;
    step("attach: prompt appears", wait_until(10, || a.text().contains('>')), || format!("{:?}", a.text()))?;
    a.send(b"echo hello-host\r");
    step("echo reaches the shell and comes back", wait_until(10, || has_line(&a, "hello-host")), || format!("{:?}", a.text()))?;
    a.send(b"mode con\r");
    step("shell sees 90 columns", wait_until(10, || last_num(&a.text(), "Columns:") == Some(90)), || format!("{:?}", a.text()))?;
    let stray: Vec<_> = visible_windows().into_iter().filter(|w| !before.iter().any(|b| b.0 == w.0)).filter(|w| w.1 == info.pid || w.1 == info.shell_pid || matches!(w.2.as_str(), "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS")).collect();
    step("no console window while the host runs", stray.is_empty(), || format!("{stray:?}"))?;

    // 3. drop the client while the shell prints: nothing dies, the output is logged, a new attach restores the screen
    a.send(b"ping -n 3 127.0.0.1 >nul & echo late-line\r");
    step("command is on its way", wait_until(10, || a.text().contains("late-line")), || format!("{:?}", a.text()))?;
    drop(a);
    std::thread::sleep(Duration::from_millis(3500)); // the ping ends while nobody is attached
    step("host and shell survive a dropped client", host_alive(&info) && crate::util::pid_alive(info.shell_pid), String::new)?;
    let b = attach(&dir, "a", noop.clone()).map_err(|e| format!("reattach a: {e}"))?;
    step("reattach: screen is restored on return", has_line(&b, "hello-host") && has_line(&b, "late-line") && last_num(&b.text(), "Columns:") == Some(90), || format!("{:?}", b.text()))?;
    b.send(b"echo second-client\r");
    step("reattach: input and live output work", wait_until(10, || has_line(&b, "second-client")), || format!("{:?}", b.text()))?;

    // 4. resize reaches the shell; a newer attach replaces the older client and sees the new size
    b.resize(100, 30);
    b.send(b"mode con\r");
    step("resize: shell sees 100 columns", wait_until(10, || last_num(&b.text(), "Columns:") == Some(100)), || format!("{:?}", b.text()))?;
    let c = attach(&dir, "a", noop.clone()).map_err(|e| format!("third attach: {e}"))?;
    step("newer attach: host size and restored text", c.size() == (100, 30) && has_line(&c, "late-line") && has_line(&c, "second-client"), || format!("{:?} {:?}", c.size(), c.text()))?;
    step("newer attach: the older client is dropped", wait_until(5, || !b.alive()), || "still alive".into())?;
    drop(b);
    c.send(b"echo third-client\r");
    step("newer client works", wait_until(10, || has_line(&c, "third-client")), || format!("{:?}", c.text()))?;

    // 4b. shared clients (protocol 2): one more client, dropped by nobody; input and resizes work from either, and the exclusive client answers queries
    step("host speaks protocol 2", info.protocol == 2 && supports_shared(&info), || format!("{info:?}"))?;
    let sh = attach_shared(&dir, "a", noop.clone()).map_err(|e| format!("shared attach: {e}"))?;
    step("shared attach: the exclusive client stays, the screen and size are the same", c.alive() && sh.alive() && sh.size() == (100, 30) && has_line(&sh, "third-client"), || format!("{} {} {:?} {:?}", c.alive(), sh.alive(), sh.size(), sh.text()))?;
    sh.send(b"echo from-shared\r");
    step("shared: input reaches the shell, both clients see the output", wait_until(10, || has_line(&sh, "from-shared") && has_line(&c, "from-shared")), || format!("{:?} / {:?}", sh.text(), c.text()))?;
    c.send(b"echo from-exclusive\r");
    step("exclusive: both clients see its output", wait_until(10, || has_line(&sh, "from-exclusive") && has_line(&c, "from-exclusive")), || format!("{:?} / {:?}", sh.text(), c.text()))?;
    sh.resize(110, 28);
    step("a shared client's resize reaches the other client", wait_until(10, || c.size() == (110, 28)), || format!("{:?}", c.size()))?;
    sh.send(b"mode con\r");
    step("a shared client's resize reaches the shell", wait_until(10, || last_num(&sh.text(), "Columns:") == Some(110)), || format!("{:?}", sh.text()))?;
    c.resize(100, 30);
    step("the exclusive client's resize reaches the shared one", wait_until(10, || sh.size() == (100, 30)), || format!("{:?}", sh.size()))?;
    let c2 = attach(&dir, "a", noop.clone()).map_err(|e| format!("fourth attach: {e}"))?;
    step("a newer exclusive attach drops the old exclusive client, not the shared one", wait_until(5, || !c.alive()) && sh.alive() && c2.alive() && c2.size() == (100, 30), || format!("old {} shared {} new {} {:?}", c.alive(), sh.alive(), c2.alive(), c2.size()))?;
    drop(c);
    drop(sh);
    // who answers terminal queries: told to a raw shared connection (frames: HELLO, log, REPLAYED, ANSWER ...)
    let answer_now = |s: &mut TcpStream| -> Result<u8, String> {
        s.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
        loop { match read_frame(s, MAX_FRAME) { Ok((H_ANSWER, p)) => return Ok(p.first().copied().unwrap_or(9)), Ok(_) => {} Err(e) => return Err(format!("no ANSWER frame: {e}")) } }
    };
    let mut raw = connect(&info, Duration::from_secs(1)).map_err(|e| format!("raw connect: {e}"))?;
    raw.write_all(&frame(C_ATTACH_SHARED, &[])).map_err(|e| e.to_string())?;
    let first = answer_now(&mut raw)?;
    step("a shared client is told to stay quiet while an exclusive client is attached", first == 0, || format!("answer {first}"))?;
    drop(c2);
    let second = answer_now(&mut raw)?;
    step("... and to answer queries once the exclusive client has gone", second == 1, || format!("answer {second}"))?;
    let c = attach(&dir, "a", noop.clone()).map_err(|e| format!("fifth attach: {e}"))?;
    let third = answer_now(&mut raw)?;
    step("... and to stop again when an exclusive client returns", third == 0 && c.alive() && has_line(&c, "from-exclusive"), || format!("answer {third}"))?;
    drop(raw);

    // 5. a wrong token and an oversized frame are dropped, the host does not care
    let raw = |token: &str, bytes: &[u8]| -> bool {
        let Ok(mut s) = TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], info.port)), Duration::from_secs(1)) else { return false };
        let _ = s.write_all(format!("{token}\n").as_bytes());
        let _ = s.write_all(bytes);
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        match s.read(&mut [0u8; 64]) { Ok(n) => n == 0, Err(e) => !matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) } // closed on us, not data and not silence
    };
    step("wrong token is dropped", raw("not-the-token", &frame(C_ATTACH, &[])), String::new)?;
    let mut huge = vec![C_INPUT]; huge.extend_from_slice(&u32::MAX.to_le_bytes());
    step("oversized frame is dropped", raw(&info.token, &huge), String::new)?;
    step("host is fine after bad clients", host_alive(&info) && c.alive(), String::new)?;

    // 6. kill: the shell and the host end, the files tell what happened
    c.kill();
    step("kill: session ends with an exit code", wait_until(10, || !c.alive()) && c.exit_code().is_some(), || format!("alive {} code {:?}", c.alive(), c.exit_code()))?;
    step("kill: shell is gone", wait_until(10, || !crate::util::pid_alive(info.shell_pid)), || format!("pid {} alive", info.shell_pid))?;
    step("kill: host exits by itself", wait_until(10, || !crate::util::pid_alive(info.pid)), || format!("pid {} alive", info.pid))?;
    step("kill: info removed, exit and log kept", !info_path(&dir, "a").exists() && read_exit(&dir, "a").is_some_and(|e| e.code.is_some() && (e.cols, e.rows) == (100, 30)) && log_path(&dir, "a").is_file(), || format!("{:?}", read_exit(&dir, "a")))?;
    let d = attach(&dir, "a", noop.clone()).map_err(|e| format!("attach to an ended terminal: {e}"))?;
    step("ended terminal: attach shows its last screen, finished", !d.alive() && d.size() == (100, 30) && has_line(&d, "from-exclusive") && d.exit_code() == c.exit_code(), || format!("alive {} {:?} {:?} {:?}", d.alive(), d.size(), d.exit_code(), d.text()))?;
    drop(d);

    // 7. a shell that ends on its own takes the host with it
    let info = quick(hosts, "b", "cmd.exe /c exit 3", 0)?;
    step("dead shell: host exits by itself", wait_until(15, || !crate::util::pid_alive(info.pid)), || format!("host {} alive", info.pid))?;
    step("dead shell: exit code kept", read_exit(&dir, "b").is_some_and(|e| e.code == Some(3)) && !info_path(&dir, "b").exists(), || format!("{:?}", read_exit(&dir, "b")))?;
    let e = attach(&dir, "b", noop.clone()).map_err(|e| format!("attach b: {e}"))?;
    step("dead shell: attach gives a finished session", !e.alive() && e.exit_code() == Some(3), || format!("alive {} code {:?}", e.alive(), e.exit_code()))?;
    step("no such terminal is an error", attach(&dir, "nope", noop.clone()).is_err(), String::new)?;

    // 8. a program that does not exist: the host says why and goes
    let r = quick(hosts, "c", "definitely-not-a-program-xyz.exe", 0);
    step("bad command line is reported, no host left", r.as_ref().is_err_and(|m| !m.is_empty()) && wait_until(10, || hosts.last().is_some_and(|h| !crate::util::pid_alive(h.2))), || format!("{r:?}"))?;

    // 9. a small log cap: the log stays under it and a reattach still shows the end of the output
    let info = quick(hosts, "e", "cmd.exe /k", 6000)?;
    let f = attach(&dir, "e", noop.clone()).map_err(|e| format!("attach e: {e}"))?;
    step("capped log: prompt", wait_until(10, || f.text().contains('>')), || format!("{:?}", f.text()))?;
    f.send(b"for /l %i in (1,1,300) do @echo line-%i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r");
    step("capped log: output arrives", wait_until(15, || has_line(&f, "line-300-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")), || format!("{:?}", f.text()))?;
    step("capped log: prompt is back", wait_until(10, || f.text().lines().rev().find(|l| !l.trim().is_empty()).is_some_and(|l| l.trim_end().ends_with('>'))), || format!("{:?}", f.text()))?;
    let want = f.text();
    drop(f);
    let size = std::fs::metadata(log_path(&dir, "e")).map(|m| m.len()).unwrap_or(0);
    step("capped log: file stays under the cap", size > 0 && size <= 6000, || format!("{size} bytes"))?;
    let g = attach(&dir, "e", noop.clone()).map_err(|e| format!("reattach e: {e}"))?;
    step("capped log: reattach restores the same screen", g.text() == want, || format!("want {want:?}\ngot {:?}", g.text()))?;
    drop(g);
    step("stop_host ends shell and host", stop_host(&dir, "e", info.pid) && wait_until(10, || !crate::util::pid_alive(info.pid) && !crate::util::pid_alive(info.shell_pid)), || format!("host {} shell {}", info.pid, info.shell_pid))?;

    let stray: Vec<_> = visible_windows().into_iter().filter(|w| !before.iter().any(|b| b.0 == w.0)).filter(|w| hosts.iter().any(|h| h.2 == w.1) || matches!(w.2.as_str(), "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS")).collect();
    step("no console window at the end", stray.is_empty(), || format!("{stray:?}"))?;
    Ok(())
}
