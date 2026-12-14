// Chat host: a small detached process that owns one `claude` child, appends its stdout lines to a log file
// and serves a dashboard over loopback TCP. The dashboard is only a client; it can go away and come back.
//
// Wire protocol: line-JSON over 127.0.0.1. The client's first line is the raw token from `<id>.json`.
//   client -> host  {"t":"attach","from_offset":N} | {"t":"stdin","line":"..."} | {"t":"kill"} | {"t":"ping"}
//   host -> client  {"t":"hello","protocol":N,"version":"..","claude_pid":N,"log_len":N}   (answer to attach)
//                   {"t":"line","off":N,"line":"..."}   (one stdout line; `off` = byte offset of the line in `<id>.out`,
//                                                         the next line starts at off + bytes + 1; replay, then live)
//                   {"t":"err","text":".."}  {"t":"exit","code":N|null}  {"t":"pong"}
// Delivery acks (added without a protocol bump; every new field is optional and unknown types/fields are ignored both ways):
//   the client names itself in attach ("client":"<uuid>") and numbers its stdin lines ("seq":N, from 1). A host that says
//   "acks":true in its hello hands each numbered line to `claude` once per client (a resent seq <= the last one is skipped)
//   and answers {"t":"ack","seq":N}. The client keeps a line until it is acked and resends it after a reattach.
//   Old clients send no seq (never acked, as before); with an old host (no "acks") the client works as before.
// One attached client at a time: a new attach drops the old client (its writes end; what it already sent is still read).
// The host outlives the client.
// `protocol` (here and in `<id>.json`) changes only when the wire format does; `version` is the build.
// The dashboard side is `run_client` (used by chat.rs).
#![allow(dead_code)] // ping/pong and some fields are for later steps (reattach, cleanup)
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Wire protocol version, separate from the build `VERSION`.
pub const PROTOCOL: u32 = 1;
/// How long the host lingers after `claude` exits so an attached client can read the tail and the exit.
pub const EXIT_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Attach { #[serde(default)] from_offset: u64, #[serde(default, skip_serializing_if = "String::is_empty")] client: String },
    /// `seq` 0 = not numbered (never acked). `run_client` numbers the lines it sends.
    Stdin { line: String, #[serde(default, skip_serializing_if = "is_zero")] seq: u64 },
    Kill,
    Ping,
}
fn is_zero(n: &u64) -> bool { *n == 0 }
impl ClientMsg {
    pub fn stdin(line: impl Into<String>) -> ClientMsg { ClientMsg::Stdin { line: line.into(), seq: 0 } }
    fn seq(&self) -> u64 { if let ClientMsg::Stdin { seq, .. } = self { *seq } else { 0 } }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum HostMsg {
    Hello { #[serde(default)] protocol: u32, version: String, claude_pid: u32, log_len: u64, #[serde(default)] acks: bool },
    Line { off: u64, line: String },
    Err { text: String },
    Exit { code: Option<i32> },
    Pong,
    /// Stdin line `seq` (of the attached client) has been handed to `claude`.
    Ack { seq: u64 },
}

pub fn parse_client(line: &str) -> Result<ClientMsg, String> { serde_json::from_str(line.trim()).map_err(|e| e.to_string()) }
pub fn parse_host(line: &str) -> Result<HostMsg, String> { serde_json::from_str(line.trim()).map_err(|e| e.to_string()) }

/// What `<id>.json` holds.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HostInfo { pub port: u16, pub token: String, pub pid: u32, pub version: String, #[serde(default)] pub protocol: u32,
    /// The host process's start time (FILETIME ticks), so a reused pid is never taken for the host. 0 = an older host that didn't write it.
    #[serde(default)] pub started: u64 }

pub fn hosts_dir() -> PathBuf { let d = crate::util::data_dir().join("hosts"); let _ = std::fs::create_dir_all(&d); d }
pub fn info_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.json")) }
pub fn log_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.out")) }
pub fn err_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.err")) }
/// `claude`'s exit code (JSON `N` or `null`), written before the host removes `<id>.json`, so a client that was away then still learns it.
pub fn exit_path(dir: &Path, id: &str) -> PathBuf { dir.join(format!("{id}.exit")) }
pub fn read_info(dir: &Path, id: &str) -> Option<HostInfo> { serde_json::from_slice(&std::fs::read(info_path(dir, id)).ok()?).ok() }
pub fn read_exit(dir: &Path, id: &str) -> Option<Option<i32>> { serde_json::from_slice(&std::fs::read(exit_path(dir, id)).ok()?).ok() }

/// Start time of a live process (FILETIME ticks). None = gone or not ours to query.
pub fn process_started(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 { return None; }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return None; }
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (z, z, z, z);
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0;
        CloseHandle(h);
        ok.then(|| ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
    }
}

/// File name of a live process's exe (lowercase). None = gone or not ours to query.
fn process_image(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 { return None; }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return None; }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        if !ok { return None; }
        let p = String::from_utf16_lossy(&buf[..len as usize]);
        Some(p.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase())
    }
}

/// Exe names a host has run under (the per-build copy, or the dashboard exe itself in older builds).
pub fn is_host_image(name: &str) -> bool { name.starts_with("catz-host-") || name.starts_with("catz-code") || name.starts_with("claude dashboard") || name.starts_with("claude-dashboard") }

/// Is the process `info.pid` really the host that wrote `info` (not a stranger that got its pid after it died)?
/// Same start time when the info has one, else (older host) its exe must be a host / dashboard exe.
pub fn is_our_host(info: &HostInfo) -> bool {
    if info.started != 0 { process_started(info.pid) == Some(info.started) } else { process_image(info.pid).is_some_and(|n| is_host_image(&n)) }
}
/// The host of `info` is running (and is that host, see `is_our_host`).
pub fn host_alive(info: &HostInfo) -> bool { crate::util::pid_alive(info.pid) && is_our_host(info) }

/// Start a host for `exe` fully detached (no console, own process group, not in the dashboard's job).
/// It also breaks away from any job the dashboard runs in (a terminal or IDE), so it never dies with that job;
/// a job that forbids breakaway makes that spawn fail, so then it starts without the flag.
/// `credit`: the chat runs on the API credit; the host then puts the saved key in `claude`'s environment (read from the key file by the
/// host itself, never passed on a command line). An older host build ignores the flag and starts the chat on the plan.
pub fn spawn_detached(exe: &Path, id: &str, cwd: &str, claude_args: &[String], credit: bool) -> std::io::Result<u32> {
    use std::os::windows::process::CommandExt;
    // Run from a per-build copy, so a running host never locks the installed exe (the self-update has to replace it).
    let copy = host_exe_copy(&hosts_dir().join("bin"), exe);
    let exe = copy.as_deref().unwrap_or(exe);
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let build = |flags: u32| {
        let mut c = Command::new(exe);
        c.args(["--chat-host", id, "--cwd", cwd]).args(credit.then_some("--api-credit")).arg("--").args(claude_args)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .creation_flags(flags | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | crate::util::CREATE_NO_WINDOW);
        c
    };
    match build(CREATE_BREAKAWAY_FROM_JOB).spawn() {
        Ok(ch) => Ok(ch.id()),
        Err(_) => Ok(build(0).spawn()?.id()),
    }
}

/// Copy `exe` to `<bin>/catz-host-<buildhash>.exe` (once per build: tmp + rename, then reused) and delete the copies of
/// other builds. A copy a live host runs can't be deleted on Windows, so it stays until that host is gone.
/// None = the copy failed; the caller then runs `exe` itself.
pub fn host_exe_copy(bin: &Path, exe: &Path) -> Option<PathBuf> {
    let md = std::fs::metadata(exe).ok()?;
    let mt = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = format!("catz-host-{:x}-{:x}.exe", md.len(), mt);
    let dest = bin.join(&name);
    std::fs::create_dir_all(bin).ok()?;
    if std::fs::metadata(&dest).map(|m| m.len() == md.len()).unwrap_or(false) { prune_host_copies(bin, &name); return Some(dest); }
    let tmp = bin.join(format!("{name}.tmp{}", std::process::id()));
    let ok = std::fs::copy(exe, &tmp).is_ok() && std::fs::rename(&tmp, &dest).is_ok();
    if !ok { let _ = std::fs::remove_file(&tmp); if !dest.is_file() { return None; } }
    prune_host_copies(bin, &name);
    Some(dest)
}

fn prune_host_copies(bin: &Path, keep: &str) {
    for e in std::fs::read_dir(bin).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("catz-host-") && n != keep { let _ = std::fs::remove_file(e.path()); }
    }
}

/// Can this dashboard keep talking to a host that wrote `info`? (Same wire protocol. Otherwise it's an "old host":
/// let it finish, never kill it.)
pub fn protocol_compatible(info: &HostInfo) -> bool { info.protocol == PROTOCOL }

/// After `spawn_detached`: wait until the host has written `<id>.json`. Err = the host died first (with its
/// `<id>.err` text) or never got ready (then it is stopped, so nothing runs that no one can talk to).
pub fn wait_ready(dir: &Path, id: &str, host_pid: u32, timeout: Duration) -> Result<HostInfo, String> {
    let t = Instant::now();
    loop {
        if let Some(i) = read_info(dir, id).filter(|i| i.pid == host_pid) { return Ok(i); }
        if !crate::util::pid_alive(host_pid) {
            let e = std::fs::read_to_string(err_path(dir, id)).unwrap_or_default();
            return Err(if e.trim().is_empty() { "Couldn't start Claude (the chat host stopped)".into() } else { crate::util::clip(e.trim(), 400) });
        }
        if t.elapsed() > timeout { kill_pid(host_pid); return Err("Couldn't start Claude (the chat host didn't answer)".into()); }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Last resort when a host can't be reached: end the host (its job then ends `claude`).
pub fn kill_pid(pid: u32) {
    if pid != 0 { let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags_no_window().stdout(Stdio::null()).stderr(Stdio::null()).status(); }
}

fn connect(info: &HostInfo, timeout: Duration) -> Option<TcpStream> {
    let s = TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], info.port)), timeout).ok()?;
    let _ = s.set_nodelay(true);
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let mut w = &s;
    w.write_all(format!("{}\n", info.token).as_bytes()).ok()?;
    Some(s)
}
fn send_msg(mut w: &TcpStream, m: &ClientMsg) -> bool { let mut b = serde_json::to_vec(m).unwrap(); b.push(b'\n'); w.write_all(&b).is_ok() }

/// Send `{kill}` on a short connection of its own (no attach). For quitting, where a queued kill may never be sent.
pub fn kill_direct(dir: &Path, id: &str, host_pid: u32) -> bool {
    let Some(info) = read_info(dir, id).filter(|i| i.pid == host_pid && host_alive(i)) else { return false };
    connect(&info, Duration::from_millis(500)).is_some_and(|s| send_msg(&s, &ClientMsg::Kill))
}

/// Stop host `id` for good: `{kill}` on a direct connection, else (unreachable, or an older host) end it by pid,
/// but only while `<id>.json` still names a live process that really is that host (never a stranger with a reused pid).
/// `direct` = false: skip the `{kill}` and end it by pid straight away (a host that may not understand or read it).
pub fn stop_host(dir: &Path, id: &str, host_pid: u32, direct: bool) {
    if direct && kill_direct(dir, id, host_pid) { return; }
    if read_info(dir, id).is_some_and(|i| i.pid == host_pid && host_alive(&i)) { kill_pid(host_pid); }
}

// ---- dashboard side ----

#[derive(Debug, PartialEq)]
pub enum ClientEnd { Exit(Option<i32>), HostGone }

/// Keep one host attached until `claude` exits or the host is gone. `out` holds what to send (stdin lines, kill);
/// it is kept in order across reconnects. `on_line` gets each stdout line once, in order: a dropped connection
/// (host still alive) is reattached from the offset of the last line seen, with backoff, and replayed lines are skipped.
/// `stopping` = the chat was asked to stop: if the host then can't be reached for 2 s, it is ended by pid.
/// `on_line` gets the line's log offset too. `on_sent` gets each message once the host has it: on its ack, or (an older
/// host without acks, or a message that isn't a stdin line) once it is written.
/// A host that ended while we were away left its exit code in `<id>.exit`: that is returned as the `Exit`.
pub fn run_client(dir: &Path, id: &str, host_pid: u32, out: &std::sync::mpsc::Receiver<ClientMsg>, stopping: &dyn Fn() -> bool,
    on_line: &mut (dyn FnMut(u64, &str) + Send), on_err: &mut (dyn FnMut(&str) + Send), on_sent: &mut (dyn FnMut(&ClientMsg) + Send)) -> ClientEnd {
    let mut q = Queue { held: Default::default(), unacked: Default::default(), next_seq: 1, client: crate::util::new_uuid() };
    let mut last: Option<u64> = None;
    let mut backoff = Duration::from_millis(50);
    let mut unreachable: Option<Instant> = None;
    let gone = || match read_exit(dir, id) { Some(code) => ClientEnd::Exit(code), None => ClientEnd::HostGone };
    loop {
        // No `<id>.json` (the host removes it on its way out) or a dead pid = the host is gone.
        let Some(info) = read_info(dir, id).filter(|i| i.pid == host_pid) else { return gone() };
        if !host_alive(&info) { return gone(); }
        let Some(s) = connect(&info, Duration::from_secs(2)) else {
            let since = *unreachable.get_or_insert_with(Instant::now);
            if stopping() && since.elapsed() > Duration::from_secs(2) { if host_alive(&info) { kill_pid(host_pid); } return gone(); }
            while let Ok(m) = out.try_recv() { q.push(m); }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(2));
            continue;
        };
        unreachable = None;
        let (end, got_any) = client_session(s, &mut last, &mut q, out, stopping, on_line, on_err, on_sent);
        if let Some(code) = end { return ClientEnd::Exit(code); }
        if got_any { backoff = Duration::from_millis(50); } else { std::thread::sleep(backoff); backoff = (backoff * 2).min(Duration::from_secs(2)); }
    }
}

/// One connection: attach, then send queued messages and read until `exit` (Some) or the socket drops (None).
/// Reads block on their own thread (no read timeouts: a timed-out Winsock receive leaves the socket in an unknown state);
/// this thread writes, and shuts the socket down on a failed write so the reader ends too.
/// What the client still has to get to the host: `held` = not written yet, `unacked` = written to an acking host but not acked
/// (sent again, first, on the next connection). Stdin lines are numbered as they enter.
struct Queue { held: std::collections::VecDeque<ClientMsg>, unacked: std::collections::VecDeque<ClientMsg>, next_seq: u64, client: String }
impl Queue {
    fn push(&mut self, mut m: ClientMsg) {
        if let ClientMsg::Stdin { seq, .. } = &mut m { *seq = self.next_seq; self.next_seq += 1; }
        self.held.push_back(m);
    }
}

#[allow(clippy::too_many_arguments)]
fn client_session(s: TcpStream, last: &mut Option<u64>, q: &mut Queue, out: &std::sync::mpsc::Receiver<ClientMsg>, stopping: &dyn Fn() -> bool,
    on_line: &mut (dyn FnMut(u64, &str) + Send), on_err: &mut (dyn FnMut(&str) + Send), on_sent: &mut (dyn FnMut(&ClientMsg) + Send)) -> (Option<Option<i32>>, bool) {
    if !send_msg(&s, &ClientMsg::Attach { from_offset: last.unwrap_or(0), client: q.client.clone() }) { return (None, false); }
    // Unacked lines go again, before anything newer (an acking host skips the ones it already has). A stop asked for
    // earlier is asked again: its `{kill}` may have been lost with the old connection (a second one is harmless).
    while let Some(m) = q.unacked.pop_back() { q.held.push_front(m); }
    if stopping() && !q.held.contains(&ClientMsg::Kill) { q.held.push_back(ClientMsg::Kill); }
    let s = &s;
    // 0 = no hello yet, 1 = host without acks, 2 = acking host. Nothing is written before the hello says which.
    let mode = std::sync::atomic::AtomicU8::new(0);
    let unacked = Mutex::new(std::mem::take(&mut q.unacked));
    let on_sent = Mutex::new(on_sent);
    let (mode, unacked, on_sent) = (&mode, &unacked, &on_sent);
    let held = &mut q.held;
    let ended = std::thread::scope(|sc| {
        let reader = sc.spawn(move || {
            let mut r = BufReader::new(s);
            let (mut buf, mut got_any) = (Vec::new(), false);
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => return (None, got_any), Ok(_) => {} }
                if buf.last() != Some(&b'\n') { return (None, got_any); } // the stream ended mid-line
                got_any = true;
                match parse_host(&String::from_utf8_lossy(&buf)) {
                    Ok(HostMsg::Line { off, line }) => { if last.is_some_and(|l| off <= l) { continue; } *last = Some(off); on_line(off, &line); }
                    Ok(HostMsg::Err { text }) => on_err(&text),
                    Ok(HostMsg::Exit { code }) => return (Some(code), true),
                    Ok(HostMsg::Hello { acks, .. }) => mode.store(if acks { 2 } else { 1 }, Ordering::SeqCst),
                    Ok(HostMsg::Ack { seq }) => {
                        let mut u = unacked.lock().unwrap();
                        while u.front().is_some_and(|m| m.seq() <= seq) { let m = u.pop_front().unwrap(); (on_sent.lock().unwrap())(&m); }
                    }
                    Ok(HostMsg::Pong) | Err(_) => {}
                }
            }
        });
        while !reader.is_finished() {
            let acks = match mode.load(Ordering::SeqCst) { 0 => None, m => Some(m == 2) };
            // A message leaves `held` once written; one that fails is sent again on the next connection. To an acking host a
            // stdin line is tracked as unacked before it is written (an ack can't overtake it), and stays so if the write fails.
            while let (Some(acks), Some(m)) = (acks, held.front()) {
                let track = acks && m.seq() > 0;
                if track { unacked.lock().unwrap().push_back(m.clone()); }
                let ok = send_msg(s, m);
                if ok && !track { (on_sent.lock().unwrap())(m); }
                if ok || track { held.pop_front(); }
                if !ok { let _ = s.shutdown(std::net::Shutdown::Both); break; }
            }
            match out.recv_timeout(Duration::from_millis(50)) {
                Ok(mut m) => { if let ClientMsg::Stdin { seq, .. } = &mut m { *seq = q.next_seq; q.next_seq += 1; } held.push_back(m) }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        reader.join().unwrap_or((None, false))
    });
    // Still unacked: with an acking host, sent again next time; with an older host nothing is ever unacked.
    q.unacked = unacked.lock().unwrap().drain(..).collect();
    ended
}

/// `--api-credit` before the `--` that starts claude's own arguments.
pub fn host_credit_flag(args: &[String]) -> bool { args.iter().take_while(|a| *a != "--").any(|a| a == "--api-credit") }

/// `--chat-host <id> --cwd <dir> [--api-credit] -- <claude args>`. None = the flag isn't there; Some(code) = run as a host, then exit with code.
pub fn run_from_args(args: &[String]) -> Option<i32> {
    let i = args.iter().position(|a| a == "--chat-host")?;
    let id = args.get(i + 1)?.clone();
    let cwd = args.iter().position(|a| a == "--cwd").and_then(|j| args.get(j + 1)).cloned().unwrap_or_default();
    let key = if host_credit_flag(args) { crate::anthropic::chat_key() } else { None };
    // Never a silent plan chat under a credit label: the key was removed since the dashboard chose it, so this host doesn't start.
    if host_credit_flag(args) && key.is_none() { let _ = std::fs::write(err_path(&hosts_dir(), &id), "No API key is saved, so this chat can't run on the API credit. Choose Plan, or save a key again."); return Some(1); }
    let cmd = host_claude_cmd(args, &cwd, key.as_deref());
    Some(run_host(HostOpts { dir: hosts_dir(), id, cmd, grace: EXIT_GRACE }))
}

/// The `claude` command a host runs: `key` (only given to a host started with `--api-credit`) goes in its environment, nowhere else.
fn host_claude_cmd(args: &[String], cwd: &str, key: Option<&str>) -> Command {
    let mut cmd = crate::util::claude_cmd_with_key(key);
    cmd.args(args.iter().skip_while(|a| *a != "--").skip(1));
    if !cwd.is_empty() { cmd.current_dir(cwd); }
    cmd
}

pub struct HostOpts { pub dir: PathBuf, pub id: String, pub cmd: Command, pub grace: Duration }

// ---- shared host state ----

enum Out { Hello(HostMsg), Replay { from: u64, to: u64 }, Msg(HostMsg), Close }

#[derive(Default)]
struct Shared {
    log_len: u64,
    attach_gen: u64,
    slot: Option<(u64, Sender<Out>)>, // the attached client's writer queue
    exit: Option<Option<i32>>,
    /// Per client (attach `client`): the last stdin `seq` handed to `claude`, so a resent line isn't run twice.
    seqs: std::collections::HashMap<String, u64>,
}

struct Ctx {
    dir: PathBuf,
    id: String,
    token: String,
    claude_pid: u32,
    shared: Mutex<Shared>,
    /// To the stdin writer thread: a write to `claude` can block (it isn't reading), and must never hold up a `{kill}`.
    stdin: Mutex<Option<Sender<Vec<u8>>>>,
    job: usize,
    stop: AtomicBool,
    last_client: Mutex<Instant>, // last time a dashboard was attached (or dropped); the idle limit counts from here
}

/// A host nobody has attached to for this long ends `claude` and exits (the chat is abandoned).
pub const IDLE_LIMIT: Duration = Duration::from_secs(24 * 3600);
pub fn idle_expired(detached_for: Duration, attached: bool) -> bool { !attached && detached_for >= IDLE_LIMIT }

/// Run one host to completion. Returns the process exit code (0 = `claude` ran and ended, 1 = couldn't start it).
pub fn run_host(opts: HostOpts) -> i32 {
    let HostOpts { dir, id, mut cmd, grace } = opts;
    let _ = std::fs::create_dir_all(&dir);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let listener = match TcpListener::bind("127.0.0.1:0") { Ok(l) => l, Err(e) => { let _ = std::fs::write(err_path(&dir, &id), format!("host: no port: {e}")); return 1; } };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    // Our own kill-on-close job: if this host dies, `claude` (and what it started) dies with it.
    let job = job_new();
    // Created suspended and put in the job before its first instruction, so nothing it starts can escape the job.
    { use std::os::windows::process::CommandExt; cmd.creation_flags(crate::util::CREATE_NO_WINDOW | 0x0000_0004); }
    let mut child = match cmd.spawn() { Ok(c) => c, Err(e) => { let _ = std::fs::write(err_path(&dir, &id), format!("Couldn't start Claude: {e}")); job_close(job); return 1; } };
    job_assign(job, &child);
    resume_process(&child);
    let claude_pid = child.id();
    let log = match std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(log_path(&dir, &id)) { Ok(f) => f, Err(e) => { let _ = std::fs::write(err_path(&dir, &id), format!("host: no log: {e}")); job_close(job); return 1; } };
    // stdin writer: lines in order; ends when `claude`'s stdin breaks (it exited or was killed)
    let (stdin_tx, stdin_rx) = channel::<Vec<u8>>();
    if let Some(mut si) = child.stdin.take() {
        std::thread::spawn(move || { while let Ok(b) = stdin_rx.recv() { if si.write_all(&b).and_then(|_| si.flush()).is_err() { break; } } });
    }
    let ctx = Arc::new(Ctx { dir: dir.clone(), id: id.clone(), token: format!("{}{}", crate::util::new_uuid(), crate::util::new_uuid()).replace('-', ""), claude_pid,
        shared: Mutex::new(Shared::default()), stdin: Mutex::new(Some(stdin_tx)), job, stop: AtomicBool::new(false), last_client: Mutex::new(Instant::now()) });

    // stdout -> log + client
    let out_done = Arc::new(AtomicBool::new(false));
    { let (ctx, done, stdout) = (ctx.clone(), out_done.clone(), child.stdout.take().unwrap());
      std::thread::spawn(move || { pump_stdout(&ctx, stdout, log); done.store(true, Ordering::SeqCst); }); }
    // stderr -> `<id>.err` + client
    { let (ctx, stderr) = (ctx.clone(), child.stderr.take().unwrap());
      std::thread::spawn(move || pump_stderr(&ctx, stderr)); }
    // connections
    { let ctx = ctx.clone();
      listener.set_nonblocking(true).ok();
      std::thread::spawn(move || {
        while !ctx.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((s, _)) => { let ctx = ctx.clone(); std::thread::spawn(move || serve_conn(ctx, s)); }
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
      }); }
    // idle watcher: no dashboard for IDLE_LIMIT -> end `claude`; the wait below then returns and the host exits normally
    { let ctx = ctx.clone();
      std::thread::spawn(move || {
        while !ctx.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(30));
            let attached = ctx.shared.lock().unwrap().slot.is_some();
            let mut last = ctx.last_client.lock().unwrap();
            if attached { *last = Instant::now(); }
            if idle_expired(last.elapsed(), attached) { drop(last); job_terminate(ctx.job, ctx.claude_pid); return; }
        }
      }); }
    write_info(&ctx, port);

    let code = child.wait().ok().and_then(|s| s.code());
    // Everything `claude` printed must be in the log (and queued for the client) before we announce the exit.
    let t = Instant::now();
    while !out_done.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(10)); }
    // Kept after `<id>.json` goes: a client reconnecting past the grace still gets the real exit, not "host gone".
    { let tmp = dir.join(format!("{id}.exit.{}.tmp", std::process::id()));
      if std::fs::write(&tmp, serde_json::to_vec(&code).unwrap_or_default()).is_ok() { let _ = std::fs::rename(&tmp, exit_path(&dir, &id)); } }
    { let mut s = ctx.shared.lock().unwrap();
      s.exit = Some(code);
      if let Some((_, tx)) = &s.slot { let _ = tx.send(Out::Msg(HostMsg::Exit { code })); } }
    std::thread::sleep(grace);
    ctx.stop.store(true, Ordering::SeqCst);
    let _ = std::fs::remove_file(info_path(&dir, &id));
    job_close(job); // kills anything `claude` left behind
    0
}

fn write_info(ctx: &Ctx, port: u16) {
    let info = HostInfo { port, token: ctx.token.clone(), pid: std::process::id(), version: VERSION.into(), protocol: PROTOCOL, started: process_started(std::process::id()).unwrap_or(0) };
    let tmp = ctx.dir.join(format!("{}.json.{}.tmp", ctx.id, std::process::id()));
    if std::fs::write(&tmp, serde_json::to_vec(&info).unwrap()).is_ok() { let _ = std::fs::rename(&tmp, info_path(&ctx.dir, &ctx.id)); }
}

fn pump_stdout(ctx: &Ctx, stdout: std::process::ChildStdout, mut log: std::fs::File) {
    let mut r = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} }
        while matches!(buf.last(), Some(b'\n' | b'\r')) { buf.pop(); }
        buf.push(b'\n');
        // Append and publish under one lock: a client attaching sees either the replay or the live line, never both or neither.
        let mut s = ctx.shared.lock().unwrap();
        // `log_len` stays the file's real length (a failed or partial write advances it only by what landed); the line still goes out live.
        let off = s.log_len;
        let n = write_counted(&mut log, &buf);
        s.log_len += n;
        if n > 0 && n < buf.len() as u64 { s.log_len += write_counted(&mut log, b"\n"); } // end the cut line, so the next one replays on its own
        if let Some((_, tx)) = &s.slot { let _ = tx.send(Out::Msg(HostMsg::Line { off, line: String::from_utf8_lossy(&buf[..buf.len() - 1]).into_owned() })); }
    }
}

/// Write all of `b` if possible; returns how many bytes were written (fewer on an error).
fn write_counted(w: &mut impl Write, b: &[u8]) -> u64 {
    let mut n = 0;
    while n < b.len() {
        match w.write(&b[n..]) { Ok(0) => break, Ok(k) => n += k, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}, Err(_) => break }
    }
    n as u64
}

fn pump_stderr(ctx: &Ctx, mut stderr: std::process::ChildStderr) {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(err_path(&ctx.dir, &ctx.id)).ok();
    let mut buf = [0u8; 4096];
    while let Ok(n) = stderr.read(&mut buf) {
        if n == 0 { break; }
        if let Some(f) = &mut f { let _ = f.write_all(&buf[..n]); }
        let s = ctx.shared.lock().unwrap();
        if let Some((_, tx)) = &s.slot { let _ = tx.send(Out::Msg(HostMsg::Err { text: String::from_utf8_lossy(&buf[..n]).into_owned() })); }
    }
}

fn serve_conn(ctx: Arc<Ctx>, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_nonblocking(false);
    let Ok(wstream) = stream.try_clone() else { return };
    let mut rd = BufReader::new(stream);
    // First line = the token. Anything else (or silence) and the connection is dropped.
    if read_token_line(&mut rd, 256, Duration::from_secs(5)).is_none_or(|t| t.trim() != ctx.token) { let _ = wstream.shutdown(std::net::Shutdown::Both); return; }
    let _ = rd.get_ref().set_read_timeout(None);
    let (tx, rx) = channel::<Out>();
    { let ctx = ctx.clone(); std::thread::spawn(move || write_loop(&ctx, wstream, rx)); }
    let mut my_gen = None;
    let mut my_client = String::new();
    let mut line = String::new();
    // Read until the client closes, also after a newer attach replaced it (its writer is closed then): lines it sent before
    // it noticed still reach `claude`, and numbered ones are skipped when it resends them on its new connection.
    loop {
        line.clear();
        match rd.read_line(&mut line) { Ok(0) | Err(_) => break, Ok(_) => {} }
        let Ok(msg) = parse_client(&line) else { continue };
        match msg {
            ClientMsg::Ping => { let _ = tx.send(Out::Msg(HostMsg::Pong)); }
            ClientMsg::Stdin { line, seq } => {
                // Queued, never written here: this loop must stay free to read a `{kill}` behind it.
                let mut s = ctx.shared.lock().unwrap();
                let fresh = seq == 0 || s.seqs.get(&my_client).is_none_or(|l| seq > *l);
                if fresh { if let Some(si) = ctx.stdin.lock().unwrap().as_ref() { let mut b = line.into_bytes(); b.push(b'\n'); let _ = si.send(b); } }
                if seq > 0 { if fresh { s.seqs.insert(my_client.clone(), seq); } let _ = tx.send(Out::Msg(HostMsg::Ack { seq })); }
            }
            ClientMsg::Kill => { job_terminate(ctx.job, ctx.claude_pid); }
            ClientMsg::Attach { from_offset, client } => {
                my_client = client;
                let mut s = ctx.shared.lock().unwrap();
                if let Some((_, old)) = s.slot.take() { let _ = old.send(Out::Close); } // a new attach drops the old client
                s.attach_gen += 1;
                my_gen = Some(s.attach_gen);
                let snap = s.log_len;
                let _ = tx.send(Out::Hello(HostMsg::Hello { protocol: PROTOCOL, version: VERSION.into(), claude_pid: ctx.claude_pid, log_len: snap, acks: true }));
                let _ = tx.send(Out::Replay { from: from_offset.min(snap), to: snap });
                if let Some(code) = s.exit { let _ = tx.send(Out::Msg(HostMsg::Exit { code })); }
                s.slot = Some((s.attach_gen, tx.clone()));
                *ctx.last_client.lock().unwrap() = Instant::now();
            }
        }
    }
    // Gone: free the slot only if it's still ours (a newer attach may have replaced it).
    let mut s = ctx.shared.lock().unwrap();
    if let (Some(g), Some((sg, _))) = (my_gen, &s.slot) { if g == *sg { s.slot = None; *ctx.last_client.lock().unwrap() = Instant::now(); } }
    let _ = tx.send(Out::Close);
}

/// The first line of a connection, at most `limit` bytes, all of it within `total`. None = too long, too slow, or closed.
/// Only what the line used is consumed (a message right behind it stays in `rd`).
fn read_token_line(rd: &mut BufReader<TcpStream>, limit: usize, total: Duration) -> Option<String> {
    let t = Instant::now();
    let mut line = Vec::new();
    loop {
        let left = total.checked_sub(t.elapsed()).filter(|d| !d.is_zero())?;
        rd.get_ref().set_read_timeout(Some(left)).ok()?;
        let buf = rd.fill_buf().ok()?;
        if buf.is_empty() { return None; }
        let (n, end) = match buf.iter().position(|b| *b == b'\n') { Some(i) => (i + 1, true), None => (buf.len(), false) };
        line.extend_from_slice(&buf[..n]);
        rd.consume(n);
        if line.len() > limit + 2 { return None; }
        if end { return String::from_utf8(line).ok(); }
    }
}

fn write_loop(ctx: &Ctx, mut w: TcpStream, rx: std::sync::mpsc::Receiver<Out>) {
    fn send(w: &mut TcpStream, m: &HostMsg) -> bool { let mut b = serde_json::to_vec(m).unwrap(); b.push(b'\n'); w.write_all(&b).is_ok() }
    while let Ok(o) = rx.recv() {
        let ok = match o {
            Out::Hello(m) | Out::Msg(m) => send(&mut w, &m),
            Out::Replay { from, to } => replay(ctx, &mut w, from, to),
            Out::Close => false,
        };
        if !ok { break; }
    }
    // Write side only: the read loop keeps taking what the client already sent until it closes (see `serve_conn`).
    let _ = w.shutdown(std::net::Shutdown::Write);
}

/// Send the log lines in `[from, to)` (`to` is a line boundary).
fn replay(ctx: &Ctx, w: &mut TcpStream, from: u64, to: u64) -> bool {
    let Ok(mut f) = std::fs::File::open(log_path(&ctx.dir, &ctx.id)) else { return true };
    if f.seek(SeekFrom::Start(from)).is_err() { return true; }
    let mut r = BufReader::new(f);
    let (mut pos, mut buf, mut out) = (from, Vec::new(), Vec::new());
    while pos < to {
        buf.clear();
        match r.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} }
        let m = HostMsg::Line { off: pos, line: String::from_utf8_lossy(&buf[..buf.len().saturating_sub(1)]).into_owned() };
        pos += buf.len() as u64;
        serde_json::to_writer(&mut out, &m).ok();
        out.push(b'\n');
        if out.len() > 1 << 20 { if w.write_all(&out).is_err() { return false; } out.clear(); }
    }
    out.is_empty() || w.write_all(&out).is_ok()
}

// ---- job object (Windows) ----

fn job_new() -> usize {
    use windows_sys::Win32::System::JobObjects::*;
    unsafe {
        let j = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if j.is_null() { return 0; }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        // BREAKAWAY_OK: a dashboard a chat starts (a restart from its shell) can leave the job (`leave_kill_job` in main.rs),
        // else deleting or closing that chat later killed the whole app. Other children stay in the job.
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        SetInformationJobObject(j, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
        j as usize
    }
}
fn job_assign(job: usize, child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    if job != 0 { unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job as _, child.as_raw_handle() as _); } }
}
/// Let a process created with CREATE_SUSPENDED run (all its threads).
fn resume_process(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" { fn NtResumeProcess(h: *mut std::ffi::c_void) -> i32; }
    unsafe { NtResumeProcess(child.as_raw_handle() as _); }
}
fn job_close(job: usize) { if job != 0 { unsafe { windows_sys::Win32::Foundation::CloseHandle(job as _); } } }
/// Kill `claude` and everything it started (claude.cmd shims and tool processes included).
fn job_terminate(job: usize, pid: u32) {
    if job != 0 && unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(job as _, 1) } != 0 { return; }
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags_no_window().status();
}
trait NoWindow { fn creation_flags_no_window(&mut self) -> &mut Self; }
impl NoWindow for Command { fn creation_flags_no_window(&mut self) -> &mut Self { use std::os::windows::process::CommandExt; self.creation_flags(crate::util::CREATE_NO_WINDOW) } }

#[cfg(test)]
mod tests {
    #[test]
    fn credit_flag_is_read_only_before_the_claude_arguments() {
        use super::host_credit_flag;
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(host_credit_flag(&v(&["--chat-host", "id", "--cwd", "C:\\p", "--api-credit", "--", "-p"])));
        assert!(!host_credit_flag(&v(&["--chat-host", "id", "--cwd", "C:\\p", "--", "-p"])));
        assert!(!host_credit_flag(&v(&["--chat-host", "id", "--", "--api-credit"])), "after `--` it is claude's own argument");
    }

    #[test]
    fn only_a_credit_host_gets_the_key_and_never_on_the_command_line() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let env = |c: &std::process::Command| c.get_envs().find(|(k, _)| *k == "ANTHROPIC_API_KEY").map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        let plan = super::host_claude_cmd(&v(&["--chat-host", "id", "--cwd", "C:/p", "--", "-p", "--model", "haiku"]), "", None);
        assert_eq!(env(&plan), Some(None), "a plan host strips the variable");
        assert_eq!(plan.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["-p", "--model", "haiku"], "only claude's own arguments are passed on");
        let credit = super::host_claude_cmd(&v(&["--chat-host", "id", "--cwd", "C:/p", "--api-credit", "--", "-p"]), "", Some("sk-ant-test"));
        assert_eq!(env(&credit), Some(Some("sk-ant-test".into())));
        assert!(credit.get_args().all(|a| !a.to_string_lossy().contains("sk-ant")), "the key is never an argument");
    }

    #[test]
    fn idle_limit() {
        use super::*;
        assert!(!idle_expired(IDLE_LIMIT, true));
        assert!(!idle_expired(IDLE_LIMIT - Duration::from_secs(1), false));
        assert!(idle_expired(IDLE_LIMIT, false));
    }
    use super::*;

    #[test]
    fn parses_client_messages() {
        assert_eq!(parse_client(r#"{"t":"attach","from_offset":42}"#), Ok(ClientMsg::Attach { from_offset: 42, client: String::new() }));
        assert_eq!(parse_client(r#"{"t":"attach"}"#), Ok(ClientMsg::Attach { from_offset: 0, client: String::new() }));
        assert_eq!(parse_client("{\"t\":\"stdin\",\"line\":\"{\\\"a\\\":1}\"}\r\n"), Ok(ClientMsg::stdin("{\"a\":1}")));
        // the ack fields: optional both ways, and left out when unset (an old host sees the same lines as before)
        assert_eq!(parse_client(r#"{"t":"stdin","line":"x","seq":4}"#), Ok(ClientMsg::Stdin { line: "x".into(), seq: 4 }));
        assert_eq!(parse_client(r#"{"t":"attach","from_offset":1,"client":"c"}"#), Ok(ClientMsg::Attach { from_offset: 1, client: "c".into() }));
        assert_eq!(serde_json::to_string(&ClientMsg::stdin("x")).unwrap(), r#"{"t":"stdin","line":"x"}"#);
        assert_eq!(serde_json::to_string(&ClientMsg::Attach { from_offset: 2, client: String::new() }).unwrap(), r#"{"t":"attach","from_offset":2}"#);
        assert!(parse_host(r#"{"t":"ack","seq":3}"#).is_ok() && parse_host(r#"{"t":"future_thing","x":1}"#).is_err()); // unknown types: Err, which the client skips
        assert_eq!(parse_client(r#"{"t":"kill"}"#), Ok(ClientMsg::Kill));
        assert_eq!(parse_client(r#"{"t":"ping"}"#), Ok(ClientMsg::Ping));
        assert!(parse_client(r#"{"t":"nope"}"#).is_err());
        assert!(parse_client("not json").is_err());
        assert!(parse_client(r#"{"t":"stdin"}"#).is_err());
    }

    #[test]
    fn host_messages_round_trip() {
        // a hello without `protocol` (an older host) reads as protocol 0
        assert_eq!(parse_host(r#"{"t":"hello","version":"1","claude_pid":7,"log_len":9}"#), Ok(HostMsg::Hello { protocol: 0, version: "1".into(), claude_pid: 7, log_len: 9, acks: false }));
        for m in [HostMsg::Hello { protocol: PROTOCOL, version: "1".into(), claude_pid: 7, log_len: 9, acks: false }, HostMsg::Line { off: 3, line: "a \"b\"".into() }, HostMsg::Exit { code: Some(2) }, HostMsg::Exit { code: None }, HostMsg::Pong, HostMsg::Err { text: "x".into() }, HostMsg::Ack { seq: 5 }] {
            assert_eq!(parse_host(&serde_json::to_string(&m).unwrap()), Ok(m));
        }
    }

    struct Client { r: BufReader<TcpStream>, w: TcpStream }
    impl Client {
        fn connect(dir: &Path, id: &str, token: Option<&str>) -> Client {
            let t = Instant::now();
            let info = loop { if let Some(i) = read_info(dir, id) { break i; } assert!(t.elapsed() < Duration::from_secs(10), "no host info"); std::thread::sleep(Duration::from_millis(20)); };
            let s = TcpStream::connect(("127.0.0.1", info.port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
            let mut c = Client { r: BufReader::new(s.try_clone().unwrap()), w: s };
            c.send_raw(token.unwrap_or(&info.token));
            c
        }
        fn send_raw(&mut self, s: &str) { let _ = self.w.write_all(format!("{s}\n").as_bytes()); }
        fn send(&mut self, m: &ClientMsg) { self.send_raw(&serde_json::to_string(m).unwrap()); }
        fn next(&mut self) -> Option<HostMsg> { let mut l = String::new(); match self.r.read_line(&mut l) { Ok(0) | Err(_) => None, Ok(_) => Some(parse_host(&l).unwrap()) } }
        /// Read until a line message containing `needle` (returns it and everything before).
        fn until_line(&mut self, needle: &str) -> Vec<HostMsg> {
            let mut got = vec![];
            while let Some(m) = self.next() { let hit = matches!(&m, HostMsg::Line { line, .. } if line.contains(needle)); got.push(m); if hit { return got; } }
            panic!("closed before {needle:?}: {got:?}");
        }
    }

    fn temp(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("catz-host-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    fn lines(v: &[HostMsg]) -> Vec<(u64, String)> { v.iter().filter_map(|m| if let HostMsg::Line { off, line } = m { Some((*off, line.clone())) } else { None }).collect() }

    /// Fake claude: prints a banner, then echoes each stdin line (powershell is on every Windows box).
    fn echo_cmd() -> Command {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::Out.WriteLine('banner'); while (($l = [Console]::In.ReadLine()) -ne $null) { [Console]::Out.WriteLine('echo:' + $l) }"]);
        c
    }

    #[test]
    fn loopback_attach_replay_stdin_reattach_kill() {
        let dir = temp("loop");
        let d2 = dir.clone();
        let host = std::thread::spawn(move || run_host(HostOpts { dir: d2, id: "t1".into(), cmd: echo_cmd(), grace: Duration::from_millis(300) }));

        // wrong token: dropped, nothing served
        let mut bad = Client::connect(&dir, "t1", Some("nope"));
        bad.send(&ClientMsg::Ping);
        assert_eq!(bad.next(), None);

        let mut a = Client::connect(&dir, "t1", None);
        a.send(&ClientMsg::Ping);
        assert_eq!(a.next(), Some(HostMsg::Pong)); // ping works before attach
        a.send(&ClientMsg::Attach { from_offset: 0, client: String::new() });
        assert!(matches!(a.next(), Some(HostMsg::Hello { .. })));
        let got = a.until_line("banner");
        assert_eq!(lines(&got)[0], (0, "banner".to_string()));
        a.send(&ClientMsg::stdin("one"));
        a.send(&ClientMsg::stdin("two"));
        let got = a.until_line("echo:two");
        assert_eq!(lines(&got), vec![(7, "echo:one".into()), (16, "echo:two".into())]); // "banner\n" = 7 bytes, "echo:one\n" = 9

        // a second attach from an offset: replay of the tail, then live; the first client is dropped
        let mut b = Client::connect(&dir, "t1", None);
        b.send(&ClientMsg::Attach { from_offset: 7, client: String::new() });
        match b.next() { Some(HostMsg::Hello { log_len, claude_pid, .. }) => { assert_eq!(log_len, 25); assert!(claude_pid > 0); } m => panic!("{m:?}") }
        let got = b.until_line("echo:two");
        assert_eq!(lines(&got), vec![(7, "echo:one".into()), (16, "echo:two".into())]);
        b.send(&ClientMsg::stdin("three"));
        assert_eq!(lines(&b.until_line("echo:three")).last().unwrap(), &(25, "echo:three".to_string()));
        while a.next().is_some() {} // old client's socket was closed by the host
        assert!(a.next().is_none());

        // the host survives its client leaving
        drop(b);
        std::thread::sleep(Duration::from_millis(300));
        let mut c = Client::connect(&dir, "t1", None);
        c.send(&ClientMsg::Attach { from_offset: 25, client: String::new() });
        c.send(&ClientMsg::stdin("four"));
        assert_eq!(lines(&c.until_line("echo:four")), vec![(25, "echo:three".into()), (36, "echo:four".into())]);

        // kill: exit is announced, the host removes its info file and returns
        c.send(&ClientMsg::Kill);
        let mut exit = None;
        while let Some(m) = c.next() { if let HostMsg::Exit { code } = m { exit = Some(code); break; } }
        assert_eq!(exit, Some(Some(1)));
        assert_eq!(host.join().unwrap(), 0);
        assert!(read_info(&dir, "t1").is_none());
        assert_eq!(std::fs::read_to_string(log_path(&dir, "t1")).unwrap(), "banner\necho:one\necho:two\necho:three\necho:four\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn child_that_exits_is_announced_and_host_leaves() {
        let dir = temp("exit");
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "echo first& echo second& exit 3"]);
        let d2 = dir.clone();
        let host = std::thread::spawn(move || run_host(HostOpts { dir: d2, id: "t2".into(), cmd, grace: Duration::from_millis(1500) }));
        let mut a = Client::connect(&dir, "t2", None);
        std::thread::sleep(Duration::from_millis(600)); // let it exit first: attach after the fact still gets log + exit
        a.send(&ClientMsg::Attach { from_offset: 0, client: String::new() });
        let mut got = vec![];
        while let Some(m) = a.next() { let end = matches!(m, HostMsg::Exit { .. }); got.push(m); if end { break; } }
        assert_eq!(lines(&got), vec![(0, "first".into()), (6, "second".into())]);
        assert_eq!(got.last(), Some(&HostMsg::Exit { code: Some(3) }));
        assert_eq!(host.join().unwrap(), 0);
        assert!(read_info(&dir, "t2").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_reconnects_without_loss_and_kill_ends_it() {
        let dir = temp("client");
        let d2 = dir.clone();
        let host = std::thread::spawn(move || run_host(HostOpts { dir: d2, id: "t4".into(), cmd: echo_cmd(), grace: Duration::from_millis(300) }));
        let t = Instant::now();
        let info = loop { if let Some(i) = read_info(&dir, "t4") { break i; } assert!(t.elapsed() < Duration::from_secs(10), "no host info"); std::thread::sleep(Duration::from_millis(20)); };
        assert_eq!(info.protocol, PROTOCOL);
        let (tx, rx) = channel();
        let got = Arc::new(Mutex::new(Vec::<String>::new()));
        let (g2, d3, pid) = (got.clone(), dir.clone(), info.pid);
        let cl = std::thread::spawn(move || run_client(&d3, "t4", pid, &rx, &|| false, &mut |_, l| g2.lock().unwrap().push(l.into()), &mut |_| {}, &mut |_| {}));
        let wait_for = |needle: &str| { let t = Instant::now(); while !got.lock().unwrap().iter().any(|l| l == needle) { assert!(t.elapsed() < Duration::from_secs(15), "no {needle:?}: {:?}", got.lock().unwrap()); std::thread::sleep(Duration::from_millis(20)); } };
        tx.send(ClientMsg::stdin("one")).unwrap();
        wait_for("echo:one");

        // force a drop: another client attaches, so the host closes ours; ours reattaches (closing this one) and carries on
        let mut other = Client::connect(&dir, "t4", None);
        other.send(&ClientMsg::Attach { from_offset: 0, client: String::new() });
        other.until_line("echo:one");
        while other.next().is_some() {}
        tx.send(ClientMsg::stdin("two")).unwrap();
        wait_for("echo:two");
        assert!(!cl.is_finished(), "a dropped socket must not end the chat");
        assert_eq!(*got.lock().unwrap(), vec!["banner", "echo:one", "echo:two"]); // nothing lost or doubled

        tx.send(ClientMsg::Kill).unwrap();
        assert_eq!(cl.join().unwrap(), ClientEnd::Exit(Some(1)));
        assert_eq!(host.join().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `claude` isn't reading stdin and a big stdin line is stuck in the pipe: a `{kill}` behind it still ends it.
    #[test]
    fn kill_works_while_stdin_is_blocked() {
        let dir = temp("stuck");
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "echo banner& ping -n 60 127.0.0.1 >nul"]);
        let d2 = dir.clone();
        let host = std::thread::spawn(move || run_host(HostOpts { dir: d2, id: "t5".into(), cmd, grace: Duration::from_millis(100) }));
        let mut a = Client::connect(&dir, "t5", None);
        a.w.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
        a.send(&ClientMsg::Attach { from_offset: 0, client: String::new() });
        a.until_line("banner");
        let big = "x".repeat(1 << 20);
        a.send(&ClientMsg::stdin(big.clone()));
        a.send(&ClientMsg::stdin(big));
        let t = Instant::now();
        a.send(&ClientMsg::Kill);
        let mut exit = None;
        while let Some(m) = a.next() { if let HostMsg::Exit { code } = m { exit = Some(code); break; } }
        assert_eq!(exit, Some(Some(1)), "kill wasn't handled");
        assert!(t.elapsed() < Duration::from_secs(10));
        assert_eq!(host.join().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The host ended while no client was attached (past the grace, `<id>.json` gone): the client still gets the real exit.
    #[test]
    fn exit_is_kept_for_a_client_that_was_away() {
        let dir = temp("away");
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "exit 3"]);
        assert_eq!(run_host(HostOpts { dir: dir.clone(), id: "t6".into(), cmd, grace: Duration::from_millis(10) }), 0);
        assert!(read_info(&dir, "t6").is_none());
        assert_eq!(read_exit(&dir, "t6"), Some(Some(3)));
        let (_tx, rx) = channel();
        let end = run_client(&dir, "t6", std::process::id(), &rx, &|| false, &mut |_, _| {}, &mut |_| {}, &mut |_| {});
        assert_eq!(end, ClientEnd::Exit(Some(3)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reused_pid_is_not_our_host() {
        let me = std::process::id();
        let started = process_started(me).expect("own start time");
        let mut i = HostInfo { port: 1, token: "t".into(), pid: me, version: "0".into(), protocol: PROTOCOL, started };
        assert!(host_alive(&i));
        i.started += 1; // same pid, another process start = a stranger
        assert!(!host_alive(&i));
        i.started = 0; // older info: judged by the exe name (this test binary isn't a host exe)
        assert!(!is_our_host(&i));
        assert!(is_host_image("catz-host-1a-2b.exe") && is_host_image("catz-code.exe") && is_host_image("claude dashboard.exe") && !is_host_image("notepad.exe"));
        // an old info file without `started` still parses
        assert_eq!(serde_json::from_str::<HostInfo>(r#"{"port":1,"token":"t","pid":5,"version":"0"}"#).unwrap().started, 0);
    }

    #[test]
    fn token_line_is_capped() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (s, _) = l.accept().unwrap();
        c.write_all(&vec![b'a'; 1000]).unwrap();
        assert_eq!(read_token_line(&mut BufReader::new(s), 256, Duration::from_secs(2)), None);
        let mut c2 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (s2, _) = l.accept().unwrap();
        c2.write_all(b"tok\n{\"t\":\"ping\"}\n").unwrap();
        let mut r = BufReader::new(s2);
        assert_eq!(read_token_line(&mut r, 256, Duration::from_secs(2)).as_deref(), Some("tok\n"));
        let mut rest = String::new();
        r.read_line(&mut rest).unwrap();
        assert_eq!(rest.trim(), r#"{"t":"ping"}"#); // the message behind the token stays readable
        let t = Instant::now(); // silence: dropped once the total time is up
        let _c3 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (s3, _) = l.accept().unwrap();
        assert_eq!(read_token_line(&mut BufReader::new(s3), 256, Duration::from_millis(300)), None);
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(c);
    }

    /// Our client keeps being replaced by another attach while it sends: every line reaches `claude` exactly once, in order,
    /// and `on_sent` fires once per line (on its ack).
    #[test]
    fn lines_survive_replaced_clients_exactly_once() {
        let dir = temp("acks");
        let d2 = dir.clone();
        let host = std::thread::spawn(move || run_host(HostOpts { dir: d2, id: "t7".into(), cmd: echo_cmd(), grace: Duration::from_millis(200) }));
        let t = Instant::now();
        let info = loop { if let Some(i) = read_info(&dir, "t7") { break i; } assert!(t.elapsed() < Duration::from_secs(10), "no host info"); std::thread::sleep(Duration::from_millis(20)); };
        let (tx, rx) = channel();
        let sent = Arc::new(Mutex::new(Vec::<u64>::new()));
        let (s2, d3, pid) = (sent.clone(), dir.clone(), info.pid);
        let cl = std::thread::spawn(move || run_client(&d3, "t7", pid, &rx, &|| false, &mut |_, _| {}, &mut |_| {}, &mut |m| s2.lock().unwrap().push(m.seq())));
        const N: usize = 40;
        for i in 0..N {
            tx.send(ClientMsg::stdin(format!("m{i}"))).unwrap();
            if i % 8 == 3 { let mut o = Client::connect(&dir, "t7", None); o.send(&ClientMsg::Attach { from_offset: 0, client: String::new() }); std::thread::sleep(Duration::from_millis(15)); }
            std::thread::sleep(Duration::from_millis(5));
        }
        let want: Vec<String> = (0..N).map(|i| format!("echo:m{i}")).collect();
        let echoes = || std::fs::read_to_string(log_path(&dir, "t7")).unwrap_or_default().lines().filter(|l| l.starts_with("echo:")).map(String::from).collect::<Vec<_>>();
        let t = Instant::now();
        while echoes().len() < N || sent.lock().unwrap().len() < N { assert!(t.elapsed() < Duration::from_secs(20), "got {:?}, acked {}", echoes(), sent.lock().unwrap().len()); std::thread::sleep(Duration::from_millis(50)); }
        std::thread::sleep(Duration::from_millis(300)); // a duplicate would show up by now
        assert_eq!(echoes(), want, "each line once, in order");
        assert_eq!(*sent.lock().unwrap(), (1..=N as u64).collect::<Vec<_>>(), "on_sent once per line, in order");
        tx.send(ClientMsg::Kill).unwrap();
        assert!(matches!(cl.join().unwrap(), ClientEnd::Exit(_)));
        assert_eq!(host.join().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An older host (hello without `acks`, never acks): the client works as before; `on_sent` fires on the write,
    /// and a line written before the host dropped the connection is not sent again.
    #[test]
    fn old_host_without_acks_still_works() {
        let dir = temp("oldhost");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let me = std::process::id();
        let info = HostInfo { port: l.local_addr().unwrap().port(), token: "tok".into(), pid: me, version: "old".into(), protocol: PROTOCOL, started: process_started(me).unwrap() };
        std::fs::write(info_path(&dir, "t8"), serde_json::to_vec(&info).unwrap()).unwrap();
        let got = Arc::new(Mutex::new(Vec::<String>::new()));
        let g2 = got.clone();
        let fake = std::thread::spawn(move || {
            let mut conns = 0;
            for s in l.incoming() {
                let s = s.unwrap();
                conns += 1;
                let mut w = s.try_clone().unwrap();
                let mut r = BufReader::new(s);
                let mut line = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).unwrap_or(0) == 0 { break; }
                    let v: serde_json::Value = match serde_json::from_str(line.trim()) { Ok(v) => v, Err(_) => continue }; // the token
                    match v["t"].as_str() {
                        Some("attach") => { let _ = w.write_all(b"{\"t\":\"hello\",\"protocol\":1,\"version\":\"old\",\"claude_pid\":1,\"log_len\":0}\n"); }
                        Some("stdin") => {
                            let n = { let mut g = g2.lock().unwrap(); g.push(v["line"].as_str().unwrap().to_string()); g.len() };
                            let _ = w.write_all(format!("{}\n", serde_json::to_string(&HostMsg::Line { off: n as u64 * 10, line: format!("echo:{}", v["line"].as_str().unwrap()) }).unwrap()).as_bytes());
                            if conns == 1 { let _ = w.shutdown(std::net::Shutdown::Both); break; } // the first connection drops after one line
                        }
                        Some("kill") => { let _ = w.write_all(b"{\"t\":\"exit\",\"code\":0}\n"); return; }
                        _ => {}
                    }
                }
            }
        });
        let (tx, rx) = channel();
        let (lines, sent) = (Arc::new(Mutex::new(Vec::<String>::new())), Arc::new(Mutex::new(0usize)));
        let (l2, s2, d2) = (lines.clone(), sent.clone(), dir.clone());
        let cl = std::thread::spawn(move || run_client(&d2, "t8", me, &rx, &|| false, &mut |_, l| l2.lock().unwrap().push(l.into()), &mut |_| {}, &mut |_| *s2.lock().unwrap() += 1));
        tx.send(ClientMsg::stdin("a")).unwrap();
        let t = Instant::now();
        while lines.lock().unwrap().len() < 1 { assert!(t.elapsed() < Duration::from_secs(10)); std::thread::sleep(Duration::from_millis(20)); }
        tx.send(ClientMsg::stdin("b")).unwrap();
        while lines.lock().unwrap().len() < 2 { assert!(t.elapsed() < Duration::from_secs(10), "{:?}", lines.lock().unwrap()); std::thread::sleep(Duration::from_millis(20)); }
        tx.send(ClientMsg::Kill).unwrap();
        assert_eq!(cl.join().unwrap(), ClientEnd::Exit(Some(0)));
        fake.join().unwrap();
        assert_eq!(*got.lock().unwrap(), ["a", "b"], "nothing resent to an old host");
        assert_eq!(*lines.lock().unwrap(), ["echo:a", "echo:b"]);
        assert_eq!(*sent.lock().unwrap(), 3, "on_sent on each write (a, b, kill)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An acking host that took a line but dropped the connection before acking it: the client sends it again on the
    /// next connection (same seq), and `on_sent` waits for the ack.
    #[test]
    fn unacked_line_is_resent_after_reattach() {
        let dir = temp("resend");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let me = std::process::id();
        let info = HostInfo { port: l.local_addr().unwrap().port(), token: "tok".into(), pid: me, version: "new".into(), protocol: PROTOCOL, started: process_started(me).unwrap() };
        std::fs::write(info_path(&dir, "t9"), serde_json::to_vec(&info).unwrap()).unwrap();
        let got = Arc::new(Mutex::new(Vec::<(usize, String, u64)>::new())); // (connection, line, seq)
        let g2 = got.clone();
        let fake = std::thread::spawn(move || {
            for (conn, s) in l.incoming().enumerate() {
                let s = s.unwrap();
                let mut w = s.try_clone().unwrap();
                let mut r = BufReader::new(s);
                let mut line = String::new();
                loop {
                    line.clear();
                    if r.read_line(&mut line).unwrap_or(0) == 0 { break; }
                    let Ok(m) = parse_client(&line) else { continue }; // the token
                    match m {
                        ClientMsg::Attach { .. } => { let _ = w.write_all(format!("{}\n", serde_json::to_string(&HostMsg::Hello { protocol: PROTOCOL, version: "new".into(), claude_pid: 1, log_len: 0, acks: true }).unwrap()).as_bytes()); }
                        ClientMsg::Stdin { line, seq } => {
                            g2.lock().unwrap().push((conn, line, seq));
                            if conn == 0 { let _ = w.shutdown(std::net::Shutdown::Both); break; } // took it, never acked
                            let _ = w.write_all(format!("{}\n", serde_json::to_string(&HostMsg::Ack { seq }).unwrap()).as_bytes());
                        }
                        ClientMsg::Kill => { let _ = w.write_all(b"{\"t\":\"exit\",\"code\":0}\n"); return; }
                        ClientMsg::Ping => {}
                    }
                }
            }
        });
        let (tx, rx) = channel();
        let sent = Arc::new(Mutex::new(Vec::<u64>::new()));
        let (s2, d2) = (sent.clone(), dir.clone());
        let cl = std::thread::spawn(move || run_client(&d2, "t9", me, &rx, &|| false, &mut |_, _| {}, &mut |_| {}, &mut |m| s2.lock().unwrap().push(m.seq())));
        tx.send(ClientMsg::stdin("a")).unwrap();
        tx.send(ClientMsg::stdin("b")).unwrap();
        let t = Instant::now();
        while sent.lock().unwrap().len() < 2 { assert!(t.elapsed() < Duration::from_secs(10), "{:?}", got.lock().unwrap()); std::thread::sleep(Duration::from_millis(20)); }
        tx.send(ClientMsg::Kill).unwrap();
        assert_eq!(cl.join().unwrap(), ClientEnd::Exit(Some(0)));
        fake.join().unwrap();
        let g = got.lock().unwrap();
        assert_eq!(g[0], (0, "a".to_string(), 1));
        assert_eq!(g.iter().filter(|x| x.0 > 0).map(|x| (x.1.as_str(), x.2)).collect::<Vec<_>>(), [("a", 1), ("b", 2)], "a resent first, same seq");
        assert_eq!(sent.lock().unwrap()[..2], [1, 2]); // on the acks (the kill after them is reported on its write)
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_claude_is_reported_not_served() {
        let dir = temp("nobin");
        let code = run_host(HostOpts { dir: dir.clone(), id: "t3".into(), cmd: Command::new("definitely-not-a-program-xyz"), grace: Duration::from_millis(10) });
        assert_eq!(code, 1);
        assert!(read_info(&dir, "t3").is_none());
        assert!(std::fs::read_to_string(err_path(&dir, "t3")).unwrap().contains("Couldn't start Claude"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---- no-token selftest (`--host-selftest`): real host processes with a fake `claude`, in a temp folder ----

/// Fake claude: banner, a `late` line 2 s later (printed while no dashboard is attached), then echoes each stdin line.
fn selftest_cmd() -> Command {
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::Out.WriteLine('banner'); Start-Sleep -Milliseconds 2000; [Console]::Out.WriteLine('late'); while (($l = [Console]::In.ReadLine()) -ne $null) { [Console]::Out.WriteLine('echo:' + $l) }"]);
    c
}

/// `--host-selftest-host <dir> <id>`: the selftest's host process (this exe, hosting the fake claude). None = flag absent.
pub fn selftest_host_from_args(args: &[String]) -> Option<i32> {
    let i = args.iter().position(|a| a == "--host-selftest-host")?;
    let (dir, id) = (args.get(i + 1)?, args.get(i + 2)?);
    Some(run_host(HostOpts { dir: PathBuf::from(dir), id: id.clone(), cmd: selftest_cmd(), grace: Duration::from_millis(300) }))
}

fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) -> Result<(), String> {
    let t = Instant::now();
    while !f() { if t.elapsed() > Duration::from_secs(secs) { return Err(format!("timed out: {what}")); } std::thread::sleep(Duration::from_millis(20)); }
    Ok(())
}

fn start_selftest_host(dir: &Path, id: &str) -> Result<(std::process::Child, HostInfo), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = Command::new(exe).arg("--host-selftest-host").arg(dir).arg(id).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags_no_window().spawn().map_err(|e| format!("can't start host: {e}"))?;
    let info = wait_ready(dir, id, child.id(), Duration::from_secs(15))?;
    Ok((child, info))
}

/// Attach on a plain socket, read until the hello and the `banner` line, return the hello's claude pid. The socket is dropped on return.
fn first_attach(info: &HostInfo) -> Result<u32, String> {
    let s = connect(info, Duration::from_secs(2)).ok_or("can't connect")?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    if !send_msg(&s, &ClientMsg::Attach { from_offset: 0, client: String::new() }) { return Err("attach not sent".into()); }
    let mut r = BufReader::new(&s);
    let (mut pid, mut banner) = (0, false);
    while pid == 0 || !banner {
        let mut l = String::new();
        if r.read_line(&mut l).map_err(|e| e.to_string())? == 0 { return Err("host closed before banner".into()); }
        match parse_host(&l) { Ok(HostMsg::Hello { claude_pid, .. }) => pid = claude_pid, Ok(HostMsg::Line { line, .. }) if line == "banner" => banner = true, _ => {} }
    }
    Ok(pid)
}

pub fn selftest() -> bool {
    let dir = std::env::temp_dir().join(format!("catz-host-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let r = selftest_run(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    match r { Ok(()) => { println!("host selftest: PASS"); true } Err(e) => { println!("host selftest: FAIL: {e}"); false } }
}

fn selftest_run(dir: &Path) -> Result<(), String> {
    // 1. dashboard exits mid-chat, claude keeps printing, a new dashboard attaches: nothing lost, nothing doubled
    let (mut host, info) = start_selftest_host(dir, "s1")?;
    let claude = first_attach(&info)?; // attach, see `banner`, then the socket is dropped = the dashboard went away
    println!("  host {} up, claude {claude}; client dropped, waiting for output while detached", host.id());
    std::thread::sleep(Duration::from_millis(3000)); // `late` is printed with nobody attached
    if !crate::util::pid_alive(host.id()) || !crate::util::pid_alive(claude) { return Err("host or claude died when the client left".into()); }
    let (tx, rx) = channel();
    let got = Arc::new(Mutex::new(Vec::<String>::new()));
    let (g2, d2, hp) = (got.clone(), dir.to_path_buf(), host.id());
    let cl = std::thread::spawn(move || run_client(&d2, "s1", hp, &rx, &|| false, &mut |_, l| g2.lock().unwrap().push(l.into()), &mut |_| {}, &mut |_| {}));
    let has = |n: &str| got.lock().unwrap().iter().any(|l| l == n);
    wait_until("replay of banner+late", 15, || has("late"))?;
    tx.send(ClientMsg::stdin("x")).map_err(|e| e.to_string())?;
    wait_until("echo:x", 15, || has("echo:x"))?;
    if *got.lock().unwrap() != ["banner", "late", "echo:x"] { return Err(format!("lines lost or doubled: {:?}", got.lock().unwrap())); }
    println!("  reattached: banner, late, echo:x once each, in order");
    tx.send(ClientMsg::Kill).map_err(|e| e.to_string())?;
    let end = cl.join().map_err(|_| "client thread panicked")?;
    if !matches!(end, ClientEnd::Exit(_)) { return Err(format!("client ended with {end:?}, not exit")); }
    wait_until("host and claude gone after kill", 10, || !crate::util::pid_alive(host.id()) && !crate::util::pid_alive(claude))?;
    let _ = host.wait();
    if read_info(dir, "s1").is_some() { return Err("info file left behind after kill".into()); }
    println!("  {{kill}}: host, claude and info file gone");

    // 2. the host itself is killed (crash / end task): its job takes claude down with it
    let (mut host, info) = start_selftest_host(dir, "s2")?;
    let claude = first_attach(&info)?;
    host.kill().map_err(|e| e.to_string())?;
    let _ = host.wait();
    wait_until("claude to die with its host", 10, || !crate::util::pid_alive(claude))?;
    println!("  host killed: claude {claude} died with it");
    Ok(())
}
