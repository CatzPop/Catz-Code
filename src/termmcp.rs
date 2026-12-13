//! `--term-mcp`: a stdio MCP server (server name `terminal`) that Claude Code starts per chat. Tools `run` and `interrupt`
//! type commands into a visible terminal. Newline-delimited JSON-RPC by hand (serde_json); stdout carries protocol only, logs go
//! to stderr. The runner behind the tools is a trait: a fake one (`--term-mcp --fake-runner`, the selftest) and `HostRunner`, the real
//! one (board step 86): it runs the commands in the chat's own terminal host (`term/host.rs`), see below.
//! `--term-mcp --chat <id> --cwd <dir> --title <name>` (written into the chat's MCP config by `chat.rs`). The runner starts the chat's terminal
//! host on the first `run`, not before (a chat that never runs a command opens no terminal): terminal id `host::chat_term_id(chat)`, a shell
//! from `exec::pick_shell()` in `cwd`, files in `~/.claude/dashboard/native/terms/` (`<id>.meta` names the chat and the shell). It works with
//! the dashboard closed. A later `--term-mcp` for the same chat (the chat was resumed, the process restarted) finds the host alive and attaches
//! to it: shell state and screen are still there. If the shell has exited, the next `run` starts a new host. The MCP process is the host's
//! exclusive client (it answers the terminal's queries); the dashboard looks in as a shared client (`host::attach_shared`, host protocol 2),
//! sees the same screen, may type, and takes over the queries while no MCP process is attached. Nothing here ends a host: the user closes
//! the terminal in the dashboard, or "Quit and stop all chats"; with no dashboard attached it ends after `host::IDLE_LIMIT` (a terminal the
//! dashboard is attached to is never idle, also when its chat is long gone).
//! Test hooks: `--terms-dir <dir>` and `--bin-dir <dir>` move the host files and the host's exe copy (`--termmcp-selftest`).
//! Protocol (checked against modelcontextprotocol.io, 2026-12-12): legacy `initialize` handshake (2024-11-05 .. 2025-11-25: the
//! client's version is echoed when known, else the newest legacy one) and the handshake-less 2026-07-28 (`server/discover`, every
//! request has `_meta["io.modelcontextprotocol/protocolVersion"]`, every result a `resultType`).
use crate::term::exec::{self, Exec, ExecError, Outcome, Shell};
use crate::term::host::{self, HostArgs, TermMeta};
use crate::term::{PtyOpts, Session};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN: &str = "2026-07-28";
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
/// Longest text a tool result carries; more keeps the END (the end of a command's output matters most).
const OUTPUT_CAP: usize = 30_000;

/// What running one command came to.
#[derive(Debug, PartialEq)]
pub enum RunOutcome {
    /// The end marker arrived: the output and the exit code.
    Done { output: String, exit: i32 },
    /// No end marker within the timeout: what came so far; the command keeps running.
    TimedOut { output: String },
    /// An earlier command is still running.
    Busy,
    /// Could not run it at all (no terminal, ...).
    Err(String),
}

/// The terminal behind the tools. Called from the server loop, one call at a time.
pub trait Runner {
    fn run(&mut self, command: &str, timeout_ms: u64) -> RunOutcome;
    /// Send Ctrl+C. Ok = what to tell the model.
    fn interrupt(&mut self) -> Result<String, String>;
}

/// For a `--term-mcp` that was started without what it needs (`--chat`): every call says why.
pub struct NoRunner(pub String);
impl Runner for NoRunner {
    fn run(&mut self, _: &str, _: u64) -> RunOutcome { RunOutcome::Err(self.0.clone()) }
    fn interrupt(&mut self) -> Result<String, String> { Err(self.0.clone()) }
}

/// Where a chat's terminal lives. `dir` / `bin` are the terms folder and the folder of the host's exe copies (moved only by the selftest).
#[derive(Clone, Debug)]
pub struct TermCfg { pub chat: String, pub cwd: String, pub title: String, pub dir: PathBuf, pub bin: PathBuf }

impl TermCfg {
    /// None = no `--chat`.
    pub fn from_args(args: &[String]) -> Option<TermCfg> {
        let val = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
        let chat = val("--chat").filter(|c| !c.trim().is_empty())?;
        let dir = val("--terms-dir").map(PathBuf::from).unwrap_or_else(host::terms_dir);
        let bin = val("--bin-dir").map(PathBuf::from).unwrap_or_else(|| crate::chathost::hosts_dir().join("bin"));
        Some(TermCfg { chat, cwd: val("--cwd").unwrap_or_default(), title: val("--title").unwrap_or_default(), dir, bin })
    }
}

/// Runs commands in the chat's own terminal host (see the module doc). One command at a time, called from the server loop.
pub struct HostRunner { cfg: TermCfg, term: Option<(Exec, Session)> }

const NO_TERMINAL: &str = "There is no terminal open for this chat yet.";

fn quiet() -> std::sync::Arc<dyn Fn() + Send + Sync> { std::sync::Arc::new(|| {}) }

impl HostRunner {
    pub fn new(cfg: TermCfg) -> HostRunner { HostRunner { cfg, term: None } }

    fn id(&self) -> String { host::chat_term_id(&self.cfg.chat) }

    /// The shell a host runs, as its meta says (a host started by an older or other build may use another one than `pick_shell` would now).
    fn shell_of(&self) -> Shell { host::read_meta(&self.cfg.dir, &self.id()).and_then(|m| Shell::from_cmdline(&m.shell)).unwrap_or_else(|| exec::pick_shell().shell) }

    fn start_host(&self) -> Result<(), String> {
        let id = self.id();
        let spec = exec::pick_shell();
        let cwd = if Path::new(&self.cfg.cwd).is_dir() { self.cfg.cwd.clone() } else { crate::util::home().to_string_lossy().into_owned() };
        let title = if self.cfg.title.trim().is_empty() { "Chat terminal".to_string() } else { self.cfg.title.trim().to_string() };
        let _ = std::fs::create_dir_all(&self.cfg.dir);
        // The meta first: a dashboard that finds the host already knows whose it is and what to call it.
        host::write_meta(&self.cfg.dir, &id, &TermMeta { project: cwd.clone(), cwd: cwd.clone(), title, chat: Some(self.cfg.chat.clone()), shell: spec.cmdline.clone() });
        let exe = std::env::current_exe().map_err(|e| format!("Couldn't start the terminal: {e}"))?;
        let opts = PtyOpts { cmdline: spec.cmdline, cwd: Some(PathBuf::from(cwd)), cols: 120, rows: 30, env: spec.env };
        host::start(&exe, &self.cfg.bin, &HostArgs::new(&id, &self.cfg.dir, opts), Duration::from_secs(20)).map(|_| ())
    }

    /// Make sure `self.term` is a live connection to this chat's terminal: the one we hold, else attach to the host that runs, else (`start`) a
    /// new host. A host that is only ending (its shell exited a moment ago) is waited for. Err = the text for the model.
    fn ensure(&mut self, start: bool) -> Result<(), String> {
        if self.term.as_ref().is_some_and(|(_, s)| s.alive()) { return Ok(()); }
        self.term = None;
        let id = self.id();
        let mut last = String::from("Couldn't reach the terminal");
        for _ in 0..4 {
            if let Some(info) = host::read_info(&self.cfg.dir, &id).filter(host::host_alive) {
                if !host::protocol_compatible(&info) { return Err("This chat's terminal runs on a host of another version: close it in the dashboard (Terminal tab), then run again.".into()); }
                match host::attach(&self.cfg.dir, &id, quiet()) {
                    Ok(session) if session.alive() => { let exec = Exec::new(session.clone(), self.shell_of()); self.term = Some((exec, session)); return Ok(()); }
                    Ok(_) => { // its shell has exited and the host lingers a moment: wait for it to go, then start anew
                        let t = std::time::Instant::now();
                        while t.elapsed() < Duration::from_secs(8) && host::read_info(&self.cfg.dir, &id).is_some_and(|i| host::host_alive(&i)) { std::thread::sleep(Duration::from_millis(100)); }
                        last = "The terminal's shell had exited".into();
                    }
                    Err(e) => { last = format!("Couldn't attach to the terminal: {e}"); std::thread::sleep(Duration::from_millis(200)); }
                }
            } else if start {
                // Another process may have started the host between our look and our start (its exit code 3): the next round attaches to it.
                if let Err(e) = self.start_host() { last = e; std::thread::sleep(Duration::from_millis(200)); }
            } else {
                return Err(NO_TERMINAL.into());
            }
        }
        Err(last)
    }
}

/// `output` with a note in front when `exec` had to drop the start of it.
fn with_cut(output: String, cut: bool) -> String { if cut { format!("[the start of the output was cut]\n{output}") } else { output } }

impl Runner for HostRunner {
    fn run(&mut self, command: &str, timeout_ms: u64) -> RunOutcome {
        for attempt in 0..2 {
            if let Err(e) = self.ensure(true) { return RunOutcome::Err(e); }
            let Some((exec, _)) = &self.term else { return RunOutcome::Err("Couldn't reach the terminal".into()) };
            return match exec.run(command, Duration::from_millis(timeout_ms)) {
                Ok(Outcome::Finished { output, exit: Some(code), cut }) => RunOutcome::Done { output: with_cut(output, cut), exit: code },
                Ok(Outcome::Finished { output, exit: None, cut }) => RunOutcome::Err(format!("{}\nThe command ended without an exit code (a syntax error in the command line, or it was interrupted).", with_cut(output, cut)).trim_start().to_string()),
                Ok(Outcome::Running { output, cut }) => RunOutcome::TimedOut { output: with_cut(output, cut) },
                Ok(Outcome::SessionEnded { output, cut }) => { self.term = None; RunOutcome::Err(format!("{}\nThe terminal's shell exited while the command ran. Run again to start a new terminal.", with_cut(output, cut)).trim_start().to_string()) }
                Err(ExecError::Busy) => RunOutcome::Busy,
                Err(ExecError::Dead) if attempt == 0 => { self.term = None; continue; } // the shell was gone: a new host, once
                Err(e) => { if matches!(e, ExecError::Dead | ExecError::NotReady) { self.term = None; } RunOutcome::Err(e.to_string()) }
            };
        }
        RunOutcome::Err("Couldn't reach the terminal".into())
    }

    fn interrupt(&mut self) -> Result<String, String> {
        match self.ensure(false) { Ok(()) => {} Err(e) if e == NO_TERMINAL => return Ok("There is no terminal open for this chat yet, so nothing is running.".into()), Err(e) => return Err(e) }
        let Some((exec, _)) = &self.term else { return Err("Couldn't reach the terminal".into()) };
        match exec.interrupt(Duration::from_secs(5)) {
            None => Ok("Sent Ctrl+C. No command started by `run` was running.".into()),
            Some(Outcome::Finished { output, exit, .. }) => Ok(format!("Sent Ctrl+C. The command ended{}.{}", exit.map(|c| format!(" with exit code {c}")).unwrap_or_default(), if output.trim().is_empty() { String::new() } else { format!("\nOutput so far:\n{}", cap(&output)) })),
            Some(Outcome::Running { .. }) => Err("Sent Ctrl+C, but the command is still running. Interrupt again, or look at the terminal.".into()),
            Some(Outcome::SessionEnded { .. }) => { self.term = None; Ok("The terminal's shell has exited.".into()) }
        }
    }
}

/// Test runner, no shell. `echo X` -> X; `fail [N]` -> exit N (default 3) with output; `sleep MS` waits (up to the timeout, then
/// times out and stays busy until `interrupt`); `error` -> RunOutcome::Err; anything else -> Done, exit 0, empty output.
#[derive(Default)]
pub struct FakeRunner { busy: bool }
impl Runner for FakeRunner {
    fn run(&mut self, command: &str, timeout_ms: u64) -> RunOutcome {
        if self.busy { return RunOutcome::Busy; }
        let (word, rest) = command.trim().split_once(' ').unwrap_or((command.trim(), ""));
        match word {
            "echo" => RunOutcome::Done { output: rest.to_string(), exit: 0 },
            "fail" => RunOutcome::Done { output: "something went wrong".into(), exit: rest.trim().parse().unwrap_or(3) },
            "error" => RunOutcome::Err("fake terminal is gone".into()),
            "sleep" => {
                let ms: u64 = rest.trim().parse().unwrap_or(0);
                std::thread::sleep(std::time::Duration::from_millis(ms.min(timeout_ms)));
                if ms > timeout_ms { self.busy = true; RunOutcome::TimedOut { output: "partial output".into() } } else { RunOutcome::Done { output: "slept".into(), exit: 0 } }
            }
            _ => RunOutcome::Done { output: String::new(), exit: 0 },
        }
    }
    fn interrupt(&mut self) -> Result<String, String> { self.busy = false; Ok("Sent Ctrl+C.".into()) }
}

/// Keep the last `OUTPUT_CAP` chars.
fn cap(s: &str) -> String {
    let n = s.chars().count();
    if n <= OUTPUT_CAP { return s.to_string(); }
    let tail: String = s.chars().skip(n - OUTPUT_CAP).collect();
    format!("[output cut: the first {} characters are left out]\n{}", n - OUTPUT_CAP, tail)
}

fn text_result(text: String, is_error: bool) -> Value { json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }) }

fn tools_list() -> Value {
    json!({ "tools": [
        { "name": "run",
          "description": "Run a shell command in the visible terminal of this chat and return its output. The user watches the terminal live and can step in. One command at a time; state (cwd, variables) persists between calls. A non-zero exit code is returned as an error with the output.",
          "inputSchema": { "type": "object", "properties": {
              "command": { "type": "string", "description": "The command line to type into the terminal." },
              "description": { "type": "string", "description": "A short note of what the command does (shown to the user)." },
              "timeout_ms": { "type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_MS, "description": "How long to wait for the command to finish (default 120000). On timeout the output so far is returned and the command keeps running; use `interrupt` to stop it." }
          }, "required": ["command"] } },
        { "name": "interrupt",
          "description": "Press Ctrl+C in the terminal, e.g. to stop a command that `run` reported as still running.",
          "inputSchema": { "type": "object", "properties": {} } }
    ] })
}

fn call_tool(runner: &mut dyn Runner, name: &str, args: &Value) -> Option<Value> {
    match name {
        "run" => {
            let Some(command) = args.get("command").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty()) else {
                return Some(text_result("`command` is required: a non-empty string.".into(), true));
            };
            let timeout = match args.get("timeout_ms") {
                None | Some(Value::Null) => DEFAULT_TIMEOUT_MS,
                Some(v) => match v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 1.0).map(|f| f as u64)) {
                    Some(t) if t >= 1 => t.min(MAX_TIMEOUT_MS),
                    _ => return Some(text_result("`timeout_ms` must be a positive integer.".into(), true)),
                },
            };
            Some(match runner.run(command, timeout) {
                RunOutcome::Done { output, exit: 0 } => text_result(if output.trim().is_empty() { "(no output)".into() } else { cap(&output) }, false),
                RunOutcome::Done { output, exit } => text_result(format!("{}\nExit code {}", cap(&output), exit).trim_start().to_string(), true),
                RunOutcome::TimedOut { output } => text_result(format!("{}\n[Still running after {} ms. The output above is what came so far. Wait and check again by running a harmless command, or use `interrupt` to stop it.]", cap(&output), timeout).trim_start().to_string(), false),
                RunOutcome::Busy => text_result("A command is still running in the terminal. Use `interrupt` to stop it first.".into(), true),
                RunOutcome::Err(e) => text_result(e, true),
            })
        }
        "interrupt" => Some(match runner.interrupt() { Ok(m) => text_result(m, false), Err(e) => text_result(e, true) }),
        _ => None,
    }
}

fn error_msg(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({ "code": code, "message": message });
    if let Some(d) = data { e["data"] = d; }
    json!({ "jsonrpc": "2.0", "id": id, "error": e })
}

fn server_info() -> Value { json!({ "name": "terminal", "title": "Catz Code terminal", "version": env!("CARGO_PKG_VERSION") }) }

/// Answer one message line. None = nothing to send (a notification, a response, or an empty line).
pub fn handle_line(runner: &mut dyn Runner, line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() { return None; }
    let msg: Value = match serde_json::from_str(line) { Ok(v) => v, Err(_) => return Some(error_msg(&Value::Null, -32700, "Parse error", None)) };
    if !msg.is_object() { return Some(error_msg(&Value::Null, -32600, "Invalid Request: expected one JSON object per line", None)); }
    let Some(method) = msg.get("method").and_then(|m| m.as_str()) else { return None }; // a response from the client: we send no requests
    let Some(id) = msg.get("id").filter(|i| !i.is_null()) else { return None }; // a notification: never answered
    let id = id.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let requested = params.get("_meta").and_then(|m| m.get(META_VERSION)).and_then(|v| v.as_str()).map(|s| s.to_string());
    // 2026-07-28 request: the version rides along in `_meta`; others are refused with the versions we speak.
    let modern = requested.as_deref() == Some(MODERN);
    if let Some(r) = &requested { if r != MODERN { return Some(error_msg(&id, -32022, "Unsupported protocol version", Some(json!({ "supported": [MODERN], "requested": r })))); } }
    let mut result = match method {
        "initialize" => {
            let want = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let version = LEGACY.iter().find(|v| **v == want).unwrap_or(&LEGACY[0]);
            json!({ "protocolVersion": version, "capabilities": { "tools": { "listChanged": false } }, "serverInfo": server_info(),
                    "instructions": "Commands run in a terminal the user can watch. Use `run` for each command, `interrupt` to stop one that is still running." })
        }
        "server/discover" => json!({ "supportedVersions": [MODERN, LEGACY[0], LEGACY[1], LEGACY[2], LEGACY[3]], "capabilities": { "tools": { "listChanged": false } },
                                     "_meta": { META_SERVER: server_info() }, "ttlMs": 3_600_000, "cacheScope": "public" }),
        "ping" => json!({}),
        "tools/list" => tools_list(),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(runner, name, &args) { Some(r) => r, None => return Some(error_msg(&id, -32602, &format!("Unknown tool: {name}"), None)) }
        }
        _ => return Some(error_msg(&id, -32601, &format!("Method not found: {method}"), None)),
    };
    if modern { result["resultType"] = json!("complete"); }
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// The server loop: one message per line in, one per line out, until stdin closes.
pub fn serve<R: BufRead, W: Write>(mut input: R, mut output: W, runner: &mut dyn Runner) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match input.read_until(b'\n', &mut buf) { Ok(0) | Err(_) => return, Ok(_) => {} }
        let line = String::from_utf8_lossy(&buf);
        if let Some(reply) = handle_line(runner, &line) {
            // serde_json::to_string never emits a raw newline, so one reply is one line.
            if writeln!(output, "{reply}").and_then(|_| output.flush()).is_err() { return; }
        }
    }
}

#[cfg(windows)]
fn no_inherit_std_handles() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for n in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe { let h = GetStdHandle(n); if !h.is_null() && h != INVALID_HANDLE_VALUE { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0); } }
    }
}

/// `--term-mcp [--fake-runner]` and `--termmcp-selftest`: no window, tray or mutex.
pub fn run_from_args(args: &[String]) -> Option<i32> {
    if args.iter().any(|a| a == "--term-mcp") {
        // The host this server starts must not inherit our stdio pipes (Claude would never see them close): they are not inheritable.
        #[cfg(windows)] no_inherit_std_handles();
        let mut runner: Box<dyn Runner> = if args.iter().any(|a| a == "--fake-runner") { Box::new(FakeRunner::default()) } else {
            match TermCfg::from_args(args) { Some(c) => Box::new(HostRunner::new(c)), None => Box::new(NoRunner("`--term-mcp` was started without `--chat <id>`".into())) }
        };
        serve(std::io::stdin().lock(), std::io::stdout().lock(), runner.as_mut());
        return Some(0);
    }
    if args.iter().any(|a| a == "--termmcp-selftest") {
        #[cfg(windows)] unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
        return Some(if selftest() { 0 } else { 1 });
    }
    None
}

/// `--termmcp-selftest`: the protocol against the fake runner, then the real runner against a real terminal host. No tokens.
fn selftest() -> bool {
    let a = selftest_fake();
    let b = selftest_host();
    let ok = a && b;
    println!("{}", if ok { "termmcp selftest: PASS" } else { "termmcp selftest: FAIL" });
    ok
}

/// Drives a real `--term-mcp --fake-runner` child over pipes.
fn selftest_fake() -> bool {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;
    #[cfg(windows)] use std::os::windows::process::CommandExt;
    let exe = match std::env::current_exe() { Ok(e) => e, Err(e) => { println!("FAIL current_exe: {e}"); return false } };
    let mut cmd = Command::new(exe);
    cmd.args(["--term-mcp", "--fake-runner"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)] cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = match cmd.spawn() { Ok(c) => c, Err(e) => { println!("FAIL spawn: {e}"); return false } };
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || { for l in std::io::BufReader::new(stdout).lines().map_while(Result::ok) { if tx.send(l).is_err() { break; } } });
    let mut ok = true;
    let mut check = |name: &str, pass: bool, detail: String| { println!("{} {name}{}", if pass { "ok  " } else { "FAIL" }, if pass { String::new() } else { format!(": {detail}") }); ok &= pass; };
    // One line out, (unless it is a notification) one JSON line back; a non-JSON line on stdout would fail the parse.
    fn talk(stdin: &mut std::process::ChildStdin, rx: &mpsc::Receiver<String>, line: &str, reply: bool) -> Option<Value> {
        writeln!(stdin, "{line}").ok()?; stdin.flush().ok()?;
        if !reply { return None; }
        serde_json::from_str(&rx.recv_timeout(Duration::from_secs(5)).ok()?).ok()
    }
    macro_rules! ask { ($req:expr, $wait:expr) => { { let _: u64 = $wait; talk(&mut stdin, &rx, &$req.to_string(), true) } } }
    let call = |id: u32, name: &str, args: Value| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": args } });
    let text = |r: &Value| r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
    let is_err = |r: &Value| r["result"]["isError"].as_bool();

    let r = ask!(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "selftest", "version": "0" } } }), 5000);
    check("initialize echoes a known version", r.as_ref().map(|r| r["result"]["protocolVersion"] == "2025-06-18" && r["result"]["serverInfo"]["name"] == "terminal" && r["result"]["capabilities"]["tools"].is_object()).unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "1999-01-01" } }), 5000);
    check("initialize with an unknown version answers our newest legacy one", r.as_ref().map(|r| r["result"]["protocolVersion"] == LEGACY[0]).unwrap_or(false), format!("{r:?}"));
    // A notification gets no reply: the next answer must be the ping's, with its id.
    talk(&mut stdin, &rx, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(), false);
    let r = ask!(json!({ "jsonrpc": "2.0", "id": "p1", "method": "ping" }), 5000);
    check("notification unanswered, ping answered with its id", r.as_ref().map(|r| r["id"] == "p1" && r["result"] == json!({})).unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }), 5000);
    let names: Vec<String> = r.as_ref().and_then(|r| r["result"]["tools"].as_array().cloned()).unwrap_or_default().iter().filter_map(|t| t["name"].as_str().map(|s| s.to_string())).collect();
    let schemas = r.as_ref().and_then(|r| r["result"]["tools"].as_array().cloned()).unwrap_or_default().iter().all(|t| t["inputSchema"]["type"] == "object");
    check("tools/list: run + interrupt with object schemas", names == ["run", "interrupt"] && schemas, format!("{names:?} {r:?}"));
    let r = ask!(call(4, "run", json!({ "command": "echo hello" })), 5000);
    check("run: output returned", r.as_ref().map(|r| text(r) == "hello" && is_err(r) == Some(false)).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(5, "run", json!({ "command": "fail 7" })), 5000);
    check("run: non-zero exit is an error result with 'Exit code 7'", r.as_ref().map(|r| is_err(r) == Some(true) && text(r).ends_with("Exit code 7") && text(r).contains("something went wrong")).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(6, "run", json!({ "command": "error" })), 5000);
    check("run: runner error is an error result", r.as_ref().map(|r| is_err(r) == Some(true) && text(r).contains("gone")).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(7, "run", json!({ "command": "sleep 5000", "timeout_ms": 150 })), 5000);
    check("run: timeout returns partial output, says still running, not an error", r.as_ref().map(|r| is_err(r) == Some(false) && text(r).contains("partial output") && text(r).contains("Still running")).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(8, "run", json!({ "command": "echo again" })), 5000);
    check("run while busy: error naming interrupt", r.as_ref().map(|r| is_err(r) == Some(true) && text(r).contains("interrupt")).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(9, "interrupt", json!({})), 5000);
    check("interrupt", r.as_ref().map(|r| is_err(r) == Some(false) && text(r).contains("Ctrl+C")).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(10, "run", json!({ "command": "echo free" })), 5000);
    check("run works again after interrupt", r.as_ref().map(|r| text(r) == "free").unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(11, "run", json!({})), 5000);
    check("run without command: error result", r.as_ref().map(|r| is_err(r) == Some(true)).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(12, "nope", json!({})), 5000);
    check("unknown tool: -32602", r.as_ref().map(|r| r["error"]["code"] == -32602 && r["id"] == 12).unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 13, "method": "resources/list" }), 5000);
    check("unknown method: -32601 with the request id", r.as_ref().map(|r| r["error"]["code"] == -32601 && r["id"] == 13).unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 14, "method": "server/discover", "params": { "_meta": { META_VERSION: MODERN, "io.modelcontextprotocol/clientCapabilities": {} } } }), 5000);
    check("server/discover (2026-07-28)", r.as_ref().map(|r| r["result"]["resultType"] == "complete" && r["result"]["supportedVersions"][0] == MODERN && r["result"]["_meta"][META_SERVER]["name"] == "terminal").unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 15, "method": "tools/list", "params": { "_meta": { META_VERSION: MODERN, "io.modelcontextprotocol/clientCapabilities": {} } } }), 5000);
    check("2026-07-28 tools/list carries resultType", r.as_ref().map(|r| r["result"]["resultType"] == "complete" && r["result"]["tools"].as_array().map(|t| t.len()) == Some(2)).unwrap_or(false), format!("{r:?}"));
    let r = ask!(json!({ "jsonrpc": "2.0", "id": 16, "method": "tools/list", "params": { "_meta": { META_VERSION: "2030-01-01" } } }), 5000);
    check("unsupported _meta version: -32022 with supported list", r.as_ref().map(|r| r["error"]["code"] == -32022 && r["error"]["data"]["requested"] == "2030-01-01").unwrap_or(false), format!("{r:?}"));
    // Garbage line: parse error with null id, and the server keeps serving.
    let r = talk(&mut stdin, &rx, "{not json", true);
    check("garbage line: -32700, id null", r.as_ref().map(|r| r["error"]["code"] == -32700 && r["id"].is_null()).unwrap_or(false), format!("{r:?}"));
    let r = ask!(call(17, "run", json!({ "command": "echo alive" })), 5000);
    check("still serving after garbage", r.as_ref().map(|r| text(r) == "alive").unwrap_or(false), format!("{r:?}"));
    drop(stdin); // EOF: the server must exit by itself
    let t0 = std::time::Instant::now();
    let exited = loop {
        match child.try_wait() { Ok(Some(s)) => break Some(s.success()), Ok(None) if t0.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(50)), _ => break None }
    };
    if exited.is_none() { let _ = child.kill(); let _ = child.wait(); }
    check("exits on stdin EOF with code 0", exited == Some(true), format!("{exited:?}"));
    ok
}

/// A real `--term-mcp` child (real runner, host files under `root`), driven over pipes.
struct Mcp { child: std::process::Child, stdin: Option<std::process::ChildStdin>, rx: std::sync::mpsc::Receiver<String>, next: u32 }

impl Mcp {
    fn start(root: &Path, extra: &[&str]) -> Result<Mcp, String> {
        use std::process::{Command, Stdio};
        #[cfg(windows)] use std::os::windows::process::CommandExt;
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg("--term-mcp").args(extra).arg("--terms-dir").arg(root.join("terms")).arg("--bin-dir").arg(root.join("bin")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)] cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || { for l in std::io::BufReader::new(stdout).lines().map_while(Result::ok) { if tx.send(l).is_err() { break; } } });
        Ok(Mcp { child, stdin, rx, next: 0 })
    }
    fn ask(&mut self, method: &str, params: Value, wait: Duration) -> Option<Value> {
        self.next += 1;
        let req = json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params });
        let si = self.stdin.as_mut()?;
        writeln!(si, "{req}").ok()?; si.flush().ok()?;
        serde_json::from_str(&self.rx.recv_timeout(wait).ok()?).ok()
    }
    fn call(&mut self, name: &str, args: Value, wait: Duration) -> Option<Value> { self.ask("tools/call", json!({ "name": name, "arguments": args }), wait) }
    /// Close stdin (the client went away) and wait for the process to end: Some(exit ok).
    fn close(&mut self) -> Option<bool> {
        self.stdin = None;
        let t = std::time::Instant::now();
        loop { match self.child.try_wait() { Ok(Some(s)) => return Some(s.success()), Ok(None) if t.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(50)), _ => return None } }
    }
    /// After the process has ended: does its stdout reach EOF (nothing else holds the pipe open)?
    fn stdout_closed(&self) -> bool { loop { match self.rx.recv_timeout(Duration::from_secs(3)) { Ok(_) => {} Err(e) => return e == std::sync::mpsc::RecvTimeoutError::Disconnected } } }
}

impl Drop for Mcp { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

fn text_of(r: &Option<Value>) -> String { r.as_ref().and_then(|r| r["result"]["content"][0]["text"].as_str()).unwrap_or("").to_string() }
fn is_error(r: &Option<Value>) -> Option<bool> { r.as_ref().and_then(|r| r["result"]["isError"].as_bool()) }

/// The real runner against a real terminal host, everything in a temp folder (the running dashboard never sees it).
fn selftest_host() -> bool {
    let root = std::env::temp_dir().join(format!("catz-termmcp-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    if std::fs::create_dir_all(&root).is_err() { println!("FAIL host: cannot create {}", root.display()); return false; }
    let mut ok = true;
    let mut check = |name: &str, pass: bool, detail: String| { println!("{} host runner: {name}{}", if pass { "ok  " } else { "FAIL" }, if pass { String::new() } else { format!(": {detail}") }); ok &= pass; };
    let id = host::chat_term_id("selftest-chat");
    let dir = root.join("terms");
    host_cases(&root, &id, &dir, &mut check);
    // Whatever happened: end what is still running, then the folder (a host's exe copy stays locked a moment).
    let mut pids = vec![];
    if let Some(i) = host::read_info(&dir, &id).filter(host::host_alive) { pids.push(i.pid); host::stop_host(&dir, &id, i.pid); }
    for p in &pids { let t = std::time::Instant::now(); while crate::util::pid_alive(*p) && t.elapsed() < Duration::from_secs(10) { std::thread::sleep(Duration::from_millis(50)); } }
    for _ in 0..20 { if std::fs::remove_dir_all(&root).is_ok() { break; } std::thread::sleep(Duration::from_millis(250)); }
    ok
}

fn host_cases(root: &Path, id: &str, dir: &Path, check: &mut dyn FnMut(&str, bool, String)) {
    let wait_until = |secs: u64, mut f: &mut dyn FnMut() -> bool| { let t = std::time::Instant::now(); while t.elapsed() < Duration::from_secs(secs) { if f() { return true; } std::thread::sleep(Duration::from_millis(25)); } f() };
    let has_line = |s: &Session, line: &str| s.text().lines().any(|l| l.trim() == line);
    let (short, long) = (Duration::from_secs(10), Duration::from_secs(90));
    let shell = exec::pick_shell().shell;
    let (fail3, setv, getv, sleep) = match shell {
        Shell::Bash => ("(exit 3)", "CZV=kept", "echo $CZV", "sleep 30"),
        Shell::PowerShell => ("cmd /c \"exit 3\"", "$CZV='kept'", "Write-Output $CZV", "Start-Sleep 30"),
        Shell::Cmd => ("cmd /c exit 3", "set CZV=kept", "echo %CZV%", "ping -n 30 127.0.0.1 >nul"),
    };
    let chat_args = ["--chat", "selftest-chat", "--cwd", &root.to_string_lossy(), "--title", "Self test"];

    // Without --chat there is no terminal to name: every call says so.
    match Mcp::start(root, &[]) {
        Err(e) => { check("start without --chat", false, e); return; }
        Ok(mut m) => { let r = m.call("run", json!({ "command": "echo x" }), short); check("without --chat: an error result that says why", is_error(&r) == Some(true) && text_of(&r).contains("--chat"), format!("{r:?}")); }
    }

    let mut m = match Mcp::start(root, &chat_args) { Ok(m) => m, Err(e) => { check("start the server", false, e); return; } };
    let r = m.ask("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "selftest", "version": "0" } }), short);
    check("initialize answers without opening a terminal", r.as_ref().is_some_and(|r| r["result"]["serverInfo"]["name"] == "terminal") && host::read_info(dir, id).is_none() && !host::meta_path(dir, id).exists(), format!("{r:?}"));
    let r = m.call("interrupt", json!({}), short);
    check("interrupt with no terminal yet: nothing to stop, not an error", is_error(&r) == Some(false) && text_of(&r).contains("no terminal"), format!("{r:?}"));

    // The first run starts the chat's host (a login shell can take a while).
    let r = m.call("run", json!({ "command": "echo hello" }), long);
    check("run: first command starts the terminal and returns its output", text_of(&r) == "hello" && is_error(&r) == Some(false), format!("{r:?}"));
    let Some(info) = host::read_info(dir, id).filter(host::host_alive) else { check("the chat's terminal host is running", false, format!("{:?}", host::read_info(dir, id))); return };
    let meta = host::read_meta(dir, id);
    check("the host runs under the chat's terminal id, protocol 2", info.protocol == host::PROTOCOL && host::supports_shared(&info), format!("{info:?}"));
    check("meta names the chat, the title and the shell", meta.as_ref().is_some_and(|m| m.chat.as_deref() == Some("selftest-chat") && m.title == "Self test" && Shell::from_cmdline(&m.shell) == Some(shell) && m.cwd == root.to_string_lossy()), format!("{meta:?}"));
    let r = m.call("run", json!({ "command": fail3 }), long);
    check("run: exit code 3 is an error result", is_error(&r) == Some(true) && text_of(&r).ends_with("Exit code 3"), format!("{r:?}"));
    let r = m.call("run", json!({ "command": setv }), long);
    check("run: set a shell variable", is_error(&r) == Some(false), format!("{r:?}"));
    let r = m.call("run", json!({ "command": getv }), long);
    check("run: the variable is still there (one shell for the chat)", text_of(&r) == "kept", format!("{r:?}"));
    let r = m.call("run", json!({ "command": sleep, "timeout_ms": 1500 }), long);
    check("run: a slow command times out, still running, not an error", is_error(&r) == Some(false) && text_of(&r).contains("Still running"), format!("{r:?}"));
    let r = m.call("run", json!({ "command": "echo x" }), long);
    check("run while that one runs: error naming interrupt", is_error(&r) == Some(true) && text_of(&r).contains("interrupt"), format!("{r:?}"));
    let r = m.call("interrupt", json!({}), long);
    check("interrupt stops it", is_error(&r) == Some(false) && text_of(&r).contains("Ctrl+C"), format!("{r:?}"));
    let r = m.call("run", json!({ "command": "echo free" }), long);
    check("run works again after the interrupt", text_of(&r) == "free", format!("{r:?}"));

    // The dashboard looks in as a shared client: the same screen, the user can type, the chat's next command still works.
    let noop = quiet();
    match host::attach_shared(dir, id, noop) {
        Err(e) => check("dashboard attaches as a shared client", false, e.to_string()),
        Ok(sh) => {
            check("dashboard sees the chat's terminal", sh.alive() && wait_until(5, &mut || has_line(&sh, "free")), format!("{:?}", sh.text()));
            let r = m.call("run", json!({ "command": "echo seen-live" }), long);
            check("a command the chat runs shows up in the dashboard's view", text_of(&r) == "seen-live" && wait_until(10, &mut || has_line(&sh, "seen-live")), format!("{r:?} {:?}", sh.text()));
            sh.send(b"echo typed-by-user\r");
            check("the user types into the same terminal", wait_until(10, &mut || has_line(&sh, "typed-by-user")), format!("{:?}", sh.text()));
            let r = m.call("run", json!({ "command": "echo after-typing" }), long);
            check("the chat's next command still returns only its own output", text_of(&r) == "after-typing", format!("{r:?}"));
        }
    }

    // The chat's process goes away (the chat ended or was restarted): the terminal stays, and does not hold the server's pipes.
    check("the server exits when its stdin closes", m.close() == Some(true), String::new());
    check("... and its stdout closes with it (the host did not inherit the pipe)", m.stdout_closed(), String::new());
    check("... while the host and its shell live on", host::read_info(dir, id).is_some_and(|i| i.pid == info.pid && host::host_alive(&i)) && crate::util::pid_alive(info.shell_pid), String::new());
    drop(m);

    // Resumed chat: a new server process finds the host and its shell state.
    let mut m2 = match Mcp::start(root, &chat_args) { Ok(m) => m, Err(e) => { check("start the second server", false, e); return; } };
    let r = m2.call("run", json!({ "command": getv }), long);
    check("a second server attaches to the same host: the variable is still set", text_of(&r) == "kept" && host::read_info(dir, id).is_some_and(|i| i.pid == info.pid), format!("{r:?} {:?}", host::read_info(dir, id)));
    let r = m2.call("run", json!({ "command": "echo second" }), long);
    check("... and runs commands", text_of(&r) == "second", format!("{r:?}"));

    // The terminal is closed (the user closed it in the dashboard): the next command starts a new one.
    host::stop_host(dir, id, info.pid);
    check("the old host ends", wait_until(15, &mut || !crate::util::pid_alive(info.pid)), String::new());
    let r = m2.call("run", json!({ "command": "echo reborn" }), long);
    let new = host::read_info(dir, id);
    check("run after the terminal was closed: a new host answers", text_of(&r) == "reborn" && new.as_ref().is_some_and(|i| i.pid != info.pid && host::host_alive(i)), format!("{r:?} {new:?}"));
    let r = m2.call("run", json!({ "command": getv }), long);
    check("... in a fresh shell (the variable is gone)", is_error(&r) != Some(true) && text_of(&r) != "kept", format!("{r:?}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn one(r: &mut dyn Runner, line: &str) -> Value { handle_line(r, line).expect("a reply") }

    #[test]
    fn serve_over_cursor_keeps_stdout_to_protocol() {
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n\
                     {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\n\
                     {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"run\",\"arguments\":{\"command\":\"echo hi\"}}}\n";
        let mut out = Vec::new();
        serve(std::io::Cursor::new(input.as_bytes()), &mut out, &mut FakeRunner::default());
        let lines: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(lines[1]["result"]["content"][0]["text"], "hi");
    }

    #[test]
    fn exit_code_timeout_and_busy() {
        let mut r = FakeRunner::default();
        let call = |cmd: &str, t: u64| format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"run\",\"arguments\":{{\"command\":\"{cmd}\",\"timeout_ms\":{t}}}}}}}");
        let v = one(&mut r, &call("fail 2", 1000));
        assert_eq!(v["result"]["isError"], true);
        assert!(v["result"]["content"][0]["text"].as_str().unwrap().ends_with("Exit code 2"));
        let v = one(&mut r, &call("sleep 500", 20));
        assert_eq!(v["result"]["isError"], false);
        assert!(v["result"]["content"][0]["text"].as_str().unwrap().contains("Still running"));
        let v = one(&mut r, &call("echo x", 1000));
        assert_eq!(v["result"]["isError"], true);
        assert!(v["result"]["content"][0]["text"].as_str().unwrap().contains("interrupt"));
    }

    #[test]
    fn errors_and_notifications() {
        let mut r = FakeRunner::default();
        assert_eq!(one(&mut r, "{oops")["error"]["code"], -32700);
        assert_eq!(one(&mut r, "[1]")["error"]["code"], -32600);
        assert_eq!(one(&mut r, "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"prompts/list\"}")["error"]["code"], -32601);
        assert!(handle_line(&mut r, "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{}}").is_none());
        assert!(handle_line(&mut r, "{\"jsonrpc\":\"2.0\",\"id\":9,\"result\":{}}").is_none());
        assert!(handle_line(&mut r, "   ").is_none());
    }

    #[test]
    fn config_comes_from_the_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = TermCfg::from_args(&a(&["x", "--term-mcp", "--chat", "abc", "--cwd", r"D:\my proj", "--title", "My chat", "--terms-dir", "T", "--bin-dir", "B"])).unwrap();
        assert_eq!((c.chat.as_str(), c.cwd.as_str(), c.title.as_str()), ("abc", r"D:\my proj", "My chat"));
        assert_eq!((c.dir, c.bin), (PathBuf::from("T"), PathBuf::from("B")));
        let d = TermCfg::from_args(&a(&["x", "--term-mcp", "--chat", "abc"])).unwrap();
        assert!(d.cwd.is_empty() && d.title.is_empty() && d.dir.ends_with("terms") && d.bin.ends_with("bin"));
        assert!(TermCfg::from_args(&a(&["x", "--term-mcp"])).is_none());
        assert!(TermCfg::from_args(&a(&["x", "--term-mcp", "--chat", "  "])).is_none());
    }

    #[test]
    fn a_server_without_a_chat_says_why() {
        let mut r = NoRunner("no chat".into());
        let v = one(&mut r, "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"run\",\"arguments\":{\"command\":\"ls\"}}}");
        assert_eq!((v["result"]["isError"].clone(), v["result"]["content"][0]["text"].clone()), (json!(true), json!("no chat")));
    }

    #[test]
    fn a_cut_note_comes_first() {
        assert_eq!(with_cut("tail".into(), false), "tail");
        assert!(with_cut("tail".into(), true).ends_with("\ntail") && with_cut("tail".into(), true).starts_with("[the start"));
    }

    #[test]
    fn output_is_capped_keeping_the_end() {
        let big = "a".repeat(OUTPUT_CAP + 10) + "END";
        let c = cap(&big);
        assert!(c.ends_with("END") && c.starts_with("[output cut: the first 13 "));
    }
}
