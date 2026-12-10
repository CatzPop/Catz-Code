// Phone view: a small web page on the home Wi-Fi to run the dashboard from a phone: see every project and chat live,
// start new chats, type to existing ones, answer permission prompts and questions, and stop a turn.
// It runs inside the dashboard process, so it stops when the dashboard quits (the X button only hides to the tray).
// Safety: only LAN/loopback peers, a random token on every request (POSTs must send it in an X-Token header with a
// JSON body, which a cross-site page can't do without a CORS preflight we never answer), only ids in the current
// snapshot, folders only from the dashboard's project list, modes/models only from the UI's lists, small bodies.
// Release builds use panic = "abort", so nothing here may panic on request data: no unwrap/indexing on input.
use crate::backend::{Backend, Level, PhoneChat};
use crate::ui::{EFFORTS, MODELS, MODES};
use crate::transcript::FeedKind;
use crate::util::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 4788;
const MAX_BODY: usize = 64 * 1024;
const PAGE: &str = include_str!("phone.html");
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// Open connections per peer address (capped at `PER_PEER`).
static PEERS: LazyLock<Mutex<HashMap<IpAddr, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const PER_PEER: usize = 8;
/// Whole request (headers + body) must arrive within this, however slowly it trickles.
const READ_DEADLINE: Duration = Duration::from_secs(10);
/// Bumped on every start/stop; the accept loop quits (closing the port) once it no longer matches its own number.
static GEN: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Why the last start failed (shown in the Phone menu), cleared on success.
static LAST_ERR: Mutex<Option<String>> = Mutex::new(None);

fn token_file() -> std::path::PathBuf { data_dir().join("phone.json") }

/// The secret in the phone link, made once and kept so a home-screen bookmark keeps working.
pub fn token() -> String {
    if let Some(t) = read_json(&token_file()).and_then(|v| vstr(&v, "token").map(str::to_string)) {
        if t.len() >= 16 && t.chars().all(|c| c.is_ascii_alphanumeric()) { return t; }
    }
    let t = format!("{}{}", new_uuid(), new_uuid()).replace('-', "").chars().take(32).collect::<String>();
    set_file_key("token", json!(t));
    t
}

fn set_file_key(k: &str, v: Value) {
    let mut f = read_json(&token_file()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    f[k] = v;
    write_json(&token_file(), &f);
}

/// Whether the phone server should run (saved, so it stays off across restarts if you turned it off). Default on.
pub fn enabled_pref() -> bool { read_json(&token_file()).and_then(|v| v.get("enabled").and_then(Value::as_bool)).unwrap_or(true) }

/// Is the phone server listening right now?
pub fn running() -> bool { RUNNING.load(Ordering::SeqCst) }
pub fn last_error() -> Option<String> { LAST_ERR.lock().unwrap().clone() }

/// Stop listening: the port closes within ~100 ms and phones get "can't connect". Requests already in flight finish.
pub fn stop() {
    GEN.fetch_add(1, Ordering::SeqCst);
    RUNNING.store(false, Ordering::SeqCst);
}

/// Turn the real (Wi-Fi) phone server on or off and remember the choice.
pub fn set_enabled(b: &Arc<Backend>, on: bool) -> Result<(), String> {
    set_file_key("enabled", json!(on));
    if on { start(b.clone(), Ipv4Addr::UNSPECIFIED, PORT) } else { stop(); Ok(()) }
}

/// This PC's address on the local network (the UDP "connect" sends nothing; it just picks the outgoing interface).
pub fn lan_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.0.1:80").or_else(|_| s.connect("8.8.8.8:80")).ok()?;
    match s.local_addr().ok()?.ip() { IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip), _ => None }
}

pub fn phone_url(port: u16, token: &str) -> Option<String> { lan_ip().map(|ip| format!("http://{ip}:{port}/?t={token}")) }
pub fn pair_url(port: u16, token: &str) -> String { format!("http://127.0.0.1:{port}/pair?t={token}") }

/// Open the QR-code page in the PC's browser.
pub fn open_pair_page(port: u16) {
    // ShellExecuteW hands the URL to the default browser. (explorer.exe <url> drops URLs with a query string on some Windows builds.)
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, url) = (w("open"), w(&pair_url(port, &token())));
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    if (r as isize) <= 32 { eprintln!("Phone view: ShellExecuteW failed ({})", r as isize); }
}

fn lan_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.to_ipv4_mapped().is_some_and(|m| m.is_loopback() || m.is_private() || m.is_link_local()),
    }
}

/// Start listening. `bind` is 0.0.0.0 for the real app (reachable over Wi-Fi), 127.0.0.1 for self-tests.
/// Does nothing if it's already running.
pub fn start(b: Arc<Backend>, bind: Ipv4Addr, port: u16) -> Result<(), String> {
    if running() { return Ok(()); }
    // Right after a stop the old loop may still hold the port for up to ~100 ms, so retry briefly.
    let mut tries = 0;
    let listener = loop {
        match TcpListener::bind(SocketAddr::new(IpAddr::V4(bind), port)) {
            Ok(l) => break l,
            Err(e) if tries < 15 => { let _ = e; tries += 1; std::thread::sleep(Duration::from_millis(100)); }
            Err(e) => {
                let msg = format!("Phone view couldn't start on port {port}: {e}");
                *LAST_ERR.lock().unwrap() = Some(msg.clone());
                return Err(msg);
            }
        }
    };
    // Non-blocking accept so the loop can notice a stop and drop the listener (which closes the port).
    listener.set_nonblocking(true).map_err(|e| format!("Phone view: {e}"))?;
    let my_gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    RUNNING.store(true, Ordering::SeqCst);
    *LAST_ERR.lock().unwrap() = None;
    let token = Arc::new(token());
    std::thread::spawn(move || {
        while GEN.load(Ordering::SeqCst) == my_gen {
            let (stream, ip) = match listener.accept() {
                Ok((s, a)) => (s, a.ip()),
                Err(_) => { std::thread::sleep(Duration::from_millis(100)); continue; } // WouldBlock (nothing waiting) or a dropped connection
            };
            let _ = stream.set_nonblocking(false); // accepted sockets inherit non-blocking on Windows; handle() wants timeouts instead
            if ACTIVE.load(Ordering::SeqCst) >= 16 { continue; } // dropped: the page just retries
            // One device can hold at most half the slots, so a stuck or hostile one can't lock the real phone out.
            { let mut peers = PEERS.lock().unwrap(); let n = peers.entry(ip).or_insert(0); if *n >= PER_PEER { continue; } *n += 1; }
            ACTIVE.fetch_add(1, Ordering::SeqCst);
            let (b, token) = (b.clone(), token.clone());
            std::thread::spawn(move || {
                handle(stream, &b, &token);
                { let mut peers = PEERS.lock().unwrap(); if let Some(n) = peers.get_mut(&ip) { *n = n.saturating_sub(1); if *n == 0 { peers.remove(&ip); } } }
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(())
}

/// Query values are taken as-is (never percent-decoded), so only these plain characters are accepted.
fn query_ok(v: &str) -> bool { v.len() <= 200 && v.chars().all(|c| c.is_ascii_alphanumeric() || "-_.|".contains(c)) }
fn query_get<'a>(query: &'a str, k: &str) -> Option<&'a str> { query.split('&').filter_map(|kv| kv.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| v).filter(|v| query_ok(v)) }

/// A free-text query value, percent-decoded (UTF-8), at most 100 chars; None when absent or malformed.
fn query_text(query: &str, k: &str) -> Option<String> {
    let raw = query.split('&').filter_map(|kv| kv.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| v)?;
    if raw.len() > 1200 { return None; }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => { out.push(b' '); i += 1; }
            b'%' => { let h = raw.get(i + 1..i + 3)?; out.push(u8::from_str_radix(h, 16).ok()?); i += 3; }
            c => { out.push(c); i += 1; }
        }
    }
    let s = String::from_utf8(out).ok()?;
    Some(s.chars().take(100).collect())
}

/// The phone's own search handle; the index thread starts on the first search (read-only on the transcripts).
fn searcher() -> &'static crate::search::Search { static S: std::sync::OnceLock<crate::search::Search> = std::sync::OnceLock::new(); S.get_or_init(crate::search::Search::start) }

/// Full-text hits for `text`, asked of the index thread and polled briefly for the answer.
fn search_json(text: &str) -> Value {
    let text = text.trim().to_string();
    if text.chars().count() < 2 { return json!({ "query": text, "ready": true, "hits": [] }); }
    let s = searcher();
    s.query(&text);
    let until = Instant::now() + Duration::from_millis(1500);
    let mut r = s.results();
    while r.query != text && Instant::now() < until { std::thread::sleep(Duration::from_millis(40)); r = s.results(); }
    let hits: Vec<Value> = if r.query == text { r.hits.iter().take(60).map(|h| json!({ "id": h.chat_id, "project": h.project, "snippet": h.snippet, "time": h.time })).collect() } else { vec![] };
    json!({ "query": text, "ready": r.ready && r.query == text, "hits": hits })
}

/// Saved prompts for a chat's project (`id`) or a dashboard project folder (`project`); None when neither is known.
fn prompts_json(b: &Backend, id: Option<&str>, project: Option<&str>) -> Option<Value> {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(crate::prompts::init);
    let snap = b.snapshot.read().unwrap().clone();
    let key = if let Some(id) = id {
        let id = resolve(b, id)?;
        let s = snap.sessions.iter().find(|s| s.session_id == id)?;
        crate::backend::project_key(&snap.projects, &s.cwd)
    } else {
        let p = project?;
        Some(snap.projects.iter().find(|x| norm_path(&x.path) == norm_path(p))?.path.clone())
    };
    let list: Vec<Value> = crate::prompts::get(key.as_deref().unwrap_or("")).iter().take(40).map(|p| json!({ "label": p.label, "text": p.text })).collect();
    Some(json!({ "prompts": list }))
}

/// Token check whose time doesn't depend on where the first wrong character is.
fn ct_eq(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0 }

/// The feed's "unchanged" key: a hex digest (FNV-1a) of everything the page shows, so it only uses characters `q()` accepts
/// (pending ids, model names like `[1m]` and errors can hold anything).
fn feed_key(parts: &str) -> String {
    let h = parts.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    format!("{h:016x}.{}", parts.len())
}

fn respond(s: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
    let _ = s.flush();
}

fn handle(mut s: TcpStream, b: &Backend, token: &str) {
    let Ok(peer) = s.peer_addr() else { return };
    if !lan_peer(peer.ip()) { return; }
    let _ = s.set_write_timeout(Some(Duration::from_secs(15)));
    let deadline = Instant::now() + READ_DEADLINE;
    // One read, never past the overall deadline (each read waits at most 5 s); None = closed, error or out of time.
    let read_some = |s: &mut TcpStream, chunk: &mut [u8]| -> Option<usize> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { return None; }
        let _ = s.set_read_timeout(Some(left.min(Duration::from_secs(5)).max(Duration::from_millis(1))));
        match s.read(chunk) { Ok(0) | Err(_) => None, Ok(n) => Some(n) }
    };
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() > 8192 { return; }
        let Some(n) = read_some(&mut s, &mut chunk) else { return };
        buf.extend_from_slice(chunk.get(..n).unwrap_or(&[]));
    }
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(buf.len());
    let head = String::from_utf8_lossy(buf.get(..split).unwrap_or(&[])).to_string();
    let mut parts = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let header = |name: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string());
    if method == "POST" {
        if !header("x-token").is_some_and(|h| ct_eq(&h, token)) { return respond(&mut s, "403 Forbidden", "application/json", br#"{"error":"bad key"}"#); }
        if !header("content-type").is_some_and(|c| c.to_ascii_lowercase().starts_with("application/json")) { return respond(&mut s, "415 Unsupported Media Type", "application/json", br#"{"error":"json only"}"#); }
        let Some(len) = header("content-length").and_then(|v| v.parse::<usize>().ok()) else { return respond(&mut s, "411 Length Required", "application/json", br#"{"error":"length"}"#) };
        if len > MAX_BODY { return respond(&mut s, "413 Payload Too Large", "application/json", br#"{"error":"Message is too long"}"#); }
        let mut body = buf.get(split + 4..).unwrap_or(&[]).to_vec();
        while body.len() < len {
            let Some(n) = read_some(&mut s, &mut chunk) else { return };
            body.extend_from_slice(chunk.get(..n).unwrap_or(&[]));
        }
        body.truncate(len);
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        b.phone_seen.store(now_ms() as u64, Ordering::Relaxed);
        let r = match path { "/api/send" => post_send(b, &v), "/api/answer" => post_answer(b, &v), "/api/stop" => post_stop(b, &v),
            "/api/mode" => post_mode(b, &v), "/api/model" => post_model(b, &v), "/api/close" => post_close(b, &v), "/api/board" => post_board(b, &v), "/api/restart" => post_restart(),
            "/api/delete" => post_delete(b, &v), "/api/effort" => post_effort(b, &v), "/api/stopall" => post_stopall(b), "/api/area" => post_area(b, &v),
            "/api/topic" => post_topic(b, &v), "/api/link" => post_link(b, &v), "/api/plan" => post_plan(b, &v), "/api/alerts" => post_alerts(&v), _ => Err((404, "not found".into())) };
        return match r {
            Ok(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            Err((code, e)) => respond(&mut s, if code == 404 { "404 Not Found" } else { "400 Bad Request" }, "application/json", json!({ "error": e }).to_string().as_bytes()),
        };
    }
    if method != "GET" { return respond(&mut s, "405 Method Not Allowed", "text/plain", b"GET or POST only"); }
    let q = |k: &str| query_get(query, k);
    // The app icon (public, no key needed): browser tab and Add to Home Screen.
    if path == "/favicon.ico" || path == "/icon.png" { return respond(&mut s, "200 OK", "image/png", include_bytes!("../assets/cat.png")); }
    // Install-as-app manifest (public, holds nothing private; no start_url, so the browser installs the keyed link you opened).
    if path == "/manifest.json" { return respond(&mut s, "200 OK", "application/manifest+json", br##"{"name":"Catz Code","short_name":"Catz Code","display":"standalone","background_color":"#0d0f14","theme_color":"#0d0f14","icons":[{"src":"/icon.png","sizes":"512x512","type":"image/png"}]}"##); }
    if !q("t").is_some_and(|t| ct_eq(t, token)) { return respond(&mut s, "403 Forbidden", "text/plain; charset=utf-8", "This link is missing its key. Open \u{201c}Phone view\u{201d} from the dashboard's tray menu to get the right one.".as_bytes()); }
    match path {
        "/" => respond(&mut s, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()),
        "/api/state" => { b.phone_seen.store(now_ms() as u64, Ordering::Relaxed); respond(&mut s, "200 OK", "application/json", state_json(b).to_string().as_bytes()) }
        "/api/feed" => match q("id").and_then(|id| feed_json(b, id, q("since").unwrap_or(""))) {
            Some(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            None => respond(&mut s, "404 Not Found", "application/json", br#"{"error":"not found"}"#),
        },
        // Heavier, rarely needed data stays out of /api/state (the page polls that every few seconds).
        "/api/search" => respond(&mut s, "200 OK", "application/json", search_json(&query_text(query, "q").unwrap_or_default()).to_string().as_bytes()),
        "/api/prompts" => {
            let project = query_text(query, "project");
            match prompts_json(b, q("id"), project.as_deref()) {
                Some(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
                None => respond(&mut s, "404 Not Found", "application/json", br#"{"error":"not found"}"#),
            }
        }
        "/api/alerts" => respond(&mut s, "200 OK", "application/json", alerts_json().to_string().as_bytes()),
        "/api/history" => respond(&mut s, "200 OK", "application/json", history_json(b).to_string().as_bytes()),
        "/api/console" => match q("id").and_then(|id| console_full_json(b, id)) {
            Some(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            None => respond(&mut s, "404 Not Found", "application/json", br#"{"error":"not found"}"#),
        },
        "/pair" if peer.ip().is_loopback() => respond(&mut s, "200 OK", "text/html; charset=utf-8", pair_page(token).as_bytes()),
        _ => respond(&mut s, "404 Not Found", "text/plain", b"not found"),
    }
}

fn level_str(l: Level) -> &'static str { match l { Level::You => "you", Level::Busy => "busy", Level::Ready => "done", Level::Done => "closed", Level::Failed => "failed" } }

fn state_json(b: &Backend) -> Value {
    let snap = b.snapshot.read().unwrap().clone();
    let project = |cwd: &str| snap.projects.iter().find(|p| norm_path(&p.path) == norm_path(cwd)).map(|p| p.name.clone()).unwrap_or_else(|| basename(cwd));
    let sessions: Vec<Value> = snap.sessions.iter().map(|s| json!({
        "id": s.session_id, "name": s.name, "project": project(&s.cwd), "level": level_str(s.level), "label": s.label,
        "activity": s.last_activity, "ts": s.last_ts.max(s.started_at), "live": s.live, "kind": s.kind,
        "model": s.model.as_deref().map(pretty_model), "agents": s.agents_running,
        "canSend": can_send(s), "remote": if can_send(s) { None } else { s.remote_url.clone() },
        "ctx": s.context_pct, "branch": s.branch, "boardStep": s.board_step.filter(|_| !s.board_gone),
        "topic": snap.chat_topics.get(&s.session_id), "lastAction": snap.last_action.get(&s.session_id),
        "ppath": crate::backend::project_key(&snap.projects, &s.cwd), "ours": s.is_our_chat, "stopped": snap.stopped_early.contains(&s.session_id),
        "ask": if s.level == Level::You { ask_json(b, &s.session_id) } else { Value::Null },
    })).collect();
    let lim = |l: &Option<crate::usage::Limit>| l.as_ref().map(|l| json!({ "pct": l.pct, "resets": l.resets_at, "stale": l.stale }));
    let win = |w: &crate::usage::Window| json!({ "in": w.input, "out": w.output, "cache": w.cache_read + w.cache_write, "req": w.requests });
    let usage = json!({ "five": lim(&snap.limits.five_hour), "week": lim(&snap.limits.seven_day), "fable": lim(&snap.limits.fable),
        "h5": win(&snap.usage.last5h), "today": win(&snap.usage.today), "d7": win(&snap.usage.last7d),
        "models": snap.usage.by_model_5h.iter().take(6).map(|(m, n)| json!({ "m": pretty_model(m), "n": n })).collect::<Vec<_>>(), "hourly": snap.usage.hourly });
    // Boards: only projects the dashboard lists. `state` is the same word the PC board shows.
    let mut boards: Vec<Value> = Vec::new();
    for p in &snap.projects {
        let Some((key, bd)) = snap.boards.iter().find(|(k, _)| norm_path(k) == norm_path(&p.path)) else { continue };
        let tasks = snap.board_tasks.get(key);
        let checks = snap.board_auto.checks.get(key);
        let step_tokens = snap.tokens.by_step.get(key);
        let stages: Vec<Value> = bd.stages.iter().enumerate().map(|(i, st)| json!({ "title": st.title, "locked": bd.stage_locked(i), "done": bd.stage_done(i),
            "steps": st.steps.iter().filter_map(|id| bd.step(*id)).map(|s| { let t = tasks.and_then(|t| t.get(&s.id));
                json!({ "check": checks.and_then(|c| c.get(&s.id)).map(check_json), "hasCheck": bd.check_for(s.id).is_some(), "worktree": s.worktree.then(|| { let (m, f) = crate::ui::worktree_merge(s, checks.and_then(|c| c.get(&s.id))); json!({ "branch": crate::worktree::branch_name(s.id), "merge": m, "files": f }) }), "tokens": step_tokens.and_then(|m| m.get(&s.id)).map(tokens_json), "id": s.id, "title": s.title, "body": cut(&s.body, 1200), "status": match s.status { crate::board::Status::Todo => "todo", crate::board::Status::Working => "working", crate::board::Status::Done => "done" },
                    "state": format!("{:?}", t.map(|t| t.state).unwrap_or(crate::board::TaskState::Ready)).to_lowercase(), "session": t.and_then(|t| t.session.clone()), "area": s.area, "agent": s.agent, "needs": bd.open_needs(s.id), "waits": bd.waits_on(s.id, |y| bd.is_working(y)) }) }).collect::<Vec<_>>() })).collect();
        boards.push(json!({ "project": p.name, "path": p.path, "intro": cut(&bd.intro, 400), "done": bd.done(), "total": bd.steps.len(), "stages": stages, "bad": bd.errors.first(),
            "auto": snap.board_auto.on.contains(key), "current": bd.current_stage(), "serial": bd.serial_open().is_some(),
            "held": snap.board_auto.held.get(key).cloned().unwrap_or_default(), "queueAt": crate::board::queue_time(snap.board_auto.pause),
            "areaTokens": snap.tokens.by_area.get(key).map(|m| m.iter().map(|(a, w)| (a.clone(), tokens_json(w))).collect::<serde_json::Map<String, Value>>()).unwrap_or_default() }));
    }
    let pause = snap.board_auto.pause.map(|p| json!({ "pct": p.pct, "weekly": p.weekly, "until": p.until }));
    let projects: Vec<Value> = snap.projects.iter().map(|p| json!({ "name": p.name, "path": p.path })).collect();
    let modes: Vec<Value> = MODES.iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    let models: Vec<Value> = MODELS.iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    let efforts: Vec<Value> = EFFORTS.iter().map(|(v, l)| json!({ "v": v, "l": l })).collect();
    // Links, topic tree, plan parts and shell commands (read only): the same data the PC's new home view shows.
    let links: Vec<Value> = snap.links.iter().map(|l| json!({ "a": l.a, "b": l.b, "budget": l.budget, "max": l.max_budget, "queued": l.queued })).collect();
    let topics = serde_json::to_value(&snap.topics.projects).unwrap_or(Value::Null);
    let plans = serde_json::to_value(&snap.plans.projects).unwrap_or(Value::Null);
    let console: serde_json::Map<String, Value> = snap.console.iter().map(|(id, v)| (id.clone(), Value::Array(v.iter().rev().take(1).map(|e| console_json(e, 160, 160)).collect()))).collect();
    json!({ "ready": snap.ready, "sessions": sessions, "projects": projects, "modes": modes, "models": models, "usage": usage, "boards": boards, "pause": pause, "now": now_ms(),
        "links": links, "topics": topics, "plans": plans, "console": console, "efforts": efforts })
}

fn tokens_json(w: &crate::history::Tokens) -> Value { json!({ "in": w.input, "out": w.output, "cache": w.cache_read + w.cache_write, "req": w.requests }) }

/// A step's check for the board card: phase word, attempt, and the last result (its output tail, cut short).
fn check_json(c: &crate::board::StepCheck) -> Value {
    use crate::board::CheckPhase as P;
    let (phase, why) = match &c.phase { P::Running => ("running", None), P::Fixing => ("fixing", None), P::Retrying => ("retrying", None), P::Waiting => ("waiting", None), P::Passed => ("passed", None), P::Paused(w) => ("paused", Some(w.clone())) };
    let result = c.result.as_ref().map(|r| {
        let t = r.tail.trim_end(); let n = t.chars().count();
        let tail: String = if n > 3000 { t.chars().skip(n - 3000).collect() } else { t.to_string() };
        let outcome = match &r.outcome { crate::gate::Outcome::Exited(_) => "exited", crate::gate::Outcome::TimedOut => "timeout", crate::gate::Outcome::NotStarted(_) => "notstarted" };
        json!({ "outcome": outcome, "code": r.code(), "passed": r.passed(), "tail": tail, "files": r.files.iter().take(12).collect::<Vec<_>>() })
    });
    json!({ "phase": phase, "why": why, "effort": c.attempt.effort, "model": c.attempt.model, "fixes": c.attempt.fixes, "retries": c.retries, "command": cut(&c.command, 300), "result": result })
}

/// Settings of the ntfy phone alerts (`notify.rs`) for the phone's own settings sheet.
fn alerts_json() -> Value { let s = crate::notify::load(); json!({ "enabled": s.enabled, "url": s.url, "showNames": s.show_names, "boards": s.boards }) }

/// {enabled?, url?, showNames?, boards?}: change the alert settings. Only http(s) URLs are kept.
fn post_alerts(v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Changing alerts")); }
    let mut s = crate::notify::load();
    if let Some(x) = v["enabled"].as_bool() { s.enabled = x; }
    if let Some(x) = v["showNames"].as_bool() { s.show_names = x; }
    if let Some(x) = v["boards"].as_bool() { s.boards = x; }
    if let Some(u) = v.get("url") {
        let u = u.as_str().ok_or_else(|| bad("The URL must be text"))?.trim();
        if u.len() > 300 { return Err(bad("That URL is too long")); }
        if !u.is_empty() && !(u.starts_with("https://") || u.starts_with("http://")) { return Err(bad("The URL must start with http:// or https://")); }
        s.url = u.to_string();
    }
    if s.enabled && s.url.is_empty() { return Err(bad("Enter the ntfy topic URL first")); }
    crate::notify::save(&s);
    Ok(json!({ "ok": true, "alerts": alerts_json() }))
}

/// What a chat is waiting for, for the answer buttons on its row: its first pending request (None = it isn't one of our chats, or nothing pending).
fn ask_json(b: &Backend, id: &str) -> Value {
    let Some(c) = b.chats.get(id) else { return Value::Null };
    let g = c.lock().unwrap();
    let Some(p) = g.pending.first() else { return Value::Null };
    json!({ "request": p.request_id, "tool": p.tool, "question": p.tool == "AskUserQuestion", "summary": cut(&p.summary, 300), "description": p.description, "more": g.pending.len().saturating_sub(1) })
}

/// Saved token history for the Usage tab (24 hourly, 7 + 30 daily, 12 monthly bars).
fn history_json(b: &Backend) -> Value {
    let snap = b.snapshot.read().unwrap().clone();
    let h = &snap.history;
    let bars = |v: &[crate::history::Bar]| v.iter().map(|x| json!({ "l": x.label, "t": x.tip, "out": x.w.output, "in": x.w.input, "cache": x.w.cache_read + x.w.cache_write, "req": x.w.requests })).collect::<Vec<_>>();
    let hour: Vec<Value> = snap.usage.last_hour.iter().map(|w| json!({ "out": w.output, "in": w.input, "cache": w.cache_read + w.cache_write, "req": w.requests })).collect();
    json!({ "loaded": h.loaded, "since": h.since, "hour": hour, "h24": bars(&h.hours24), "d7": bars(&h.days7), "d30": bars(&h.days30), "m12": bars(&h.months12) })
}

/// A chat's shell commands with their output tails (the Console tab), newest last.
fn console_full_json(b: &Backend, id: &str) -> Option<Value> {
    let id = resolve(b, id)?;
    let snap = b.snapshot.read().unwrap().clone();
    let list: Vec<Value> = snap.console.get(&id).map(|v| v.iter().rev().take(30).rev().map(|e| console_json(e, 1500, 4000)).collect()).unwrap_or_default();
    Some(json!({ "id": id, "entries": list }))
}

fn console_json(e: &crate::console::Entry, cmd: usize, tail: usize) -> Value {
    use crate::console::State;
    let (state, code) = match e.state { State::Running => ("running", None), State::Exited(c) => ("exited", Some(c)), State::Failed(c) => ("failed", c), State::Killed => ("killed", None) };
    let t = e.output_tail.trim_end();
    // The END of the output is what matters (the error, the last line), so cut from the front.
    let tail_cut: String = { let n = t.chars().count(); if n > tail { t.chars().skip(n - tail).collect() } else { t.to_string() } };
    json!({ "command": cut(&e.command, cmd), "description": cut(&e.description, 200), "state": state, "code": code, "background": e.background, "live": e.live, "tail": tail_cut })
}

/// Live sessions that aren't our chats are open in a terminal or running in the background: reply there.
fn can_send(s: &crate::backend::SessionView) -> bool { s.is_our_chat || !s.live }

/// A session id the phone may use: in the current snapshot (or one of our chats), following a remap if the chat changed id.
fn resolve(b: &Backend, id: &str) -> Option<String> {
    let snap = b.snapshot.read().unwrap().clone();
    let mut id = id.to_string();
    for _ in 0..4 {
        if snap.sessions.iter().any(|s| s.session_id == id) || b.chats.get(&id).is_some() { return Some(id); }
        let next = b.phone_remap.lock().unwrap().get(&id).cloned()?;
        id = next;
    }
    None
}

fn pending_json(p: &crate::chat::Pending) -> Value {
    let detail = vstr(&p.input, "command").map(String::from)
        .or(vstr(&p.input, "content").map(|c| cut(c, 1500)))
        .or(vstr(&p.input, "new_string").map(|c| cut(c, 1500)))
        .unwrap_or_else(|| cut(&serde_json::to_string_pretty(&p.input).unwrap_or_default(), 1500));
    let questions = if p.tool == "AskUserQuestion" { p.input["questions"].clone() } else { Value::Null };
    json!({ "id": p.request_id, "tool": p.tool, "summary": cut(&p.summary, 1500), "detail": detail, "description": p.description,
        "canAlways": p.suggestions.is_some(), "questions": questions })
}

fn chat_name(b: &Backend, id: &str) -> Option<String> { b.chats.get(id).and_then(|c| c.lock().unwrap().name.clone()) }

fn feed_json(b: &Backend, id: &str, since: &str) -> Option<Value> {
    let id = resolve(b, id)?;
    let snap = b.snapshot.read().unwrap().clone();
    let sv = snap.sessions.iter().find(|s| s.session_id == id);
    let (sum, chat): (_, Option<PhoneChat>) = b.phone_feed(&id);
    let level = match (&chat, sv) {
        (Some(c), _) if !c.pending.is_empty() => Level::You,
        (Some(c), _) if c.busy => Level::Busy,
        (_, Some(sv)) => sv.level,
        _ => Level::Busy, // a brand-new chat that isn't in the snapshot yet
    };
    let name = sv.map(|s| s.name.clone()).or_else(|| chat_name(b, &id)).unwrap_or_else(|| "New chat".into());
    let send_ok = sv.is_none_or(can_send);
    let head = json!({ "id": id, "name": name, "level": level_str(level), "label": sv.map(|s| s.label.clone()).unwrap_or_default(),
        "live": sv.is_some_and(|s| s.live) || chat.as_ref().is_some_and(|c| c.alive),
        "model": sv.and_then(|s| s.model.as_deref()).map(pretty_model), "agents": sv.map_or(0, |s| s.agents_running),
        "project": sv.map(|s| basename(&s.cwd)), "canSend": send_ok, "remote": if send_ok { None } else { sv.and_then(|s| s.remote_url.clone()) },
        "busy": chat.as_ref().is_some_and(|c| c.busy), "queued": chat.as_ref().map_or(0, |c| c.queued),
        "ctx": sv.and_then(|s| s.context_pct), "branch": sv.and_then(|s| s.branch.clone()), "ours": chat.is_some() || sv.is_some_and(|s| s.is_our_chat),
        "savedModel": sv.and_then(|s| s.saved_model.clone()), "effort": sv.and_then(|s| s.saved_effort.clone()),
        "ppath": sv.and_then(|s| crate::backend::project_key(&snap.projects, &s.cwd)), "topic": snap.chat_topics.get(&id), "tokens": sv.and_then(|s| s.tokens_total),
        "stopped": snap.stopped_early.contains(&id), "boardStep": sv.and_then(|s| s.board_step.filter(|_| !s.board_gone)),
        "changes": snap.changes.get(&id).map(|c| json!({ "touched": c.touched.iter().take(60).collect::<Vec<_>>(), "more": c.touched.len().saturating_sub(60), "outOfScope": c.out_of_scope.iter().take(60).collect::<Vec<_>>() })),
        "mode": chat.as_ref().map(|c| c.mode.clone()), "error": chat.as_ref().and_then(|c| c.error.clone()) });
    let pend: Vec<Value> = chat.as_ref().map(|c| c.pending.iter().map(pending_json).collect()).unwrap_or_default();
    let pend_ids = chat.as_ref().map(|c| c.pending.iter().map(|p| p.request_id.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let (mtime, n) = sum.as_ref().map_or((0, 0), |s| (s.mtime as u64, s.feed.len()));
    // Everything the page shows is in the key, so a replaced prompt or a level change is never skipped as "same".
    let key = feed_key(&(format!("{mtime}.{n}.{level:?}.{}.{}.{}.{pend_ids}.{}.{}.{}", head["queued"], head["busy"], head["error"].as_str().map_or(0, |e| e.len()), head["mode"].as_str().unwrap_or("-"), head["savedModel"].as_str().unwrap_or("-"), head["ctx"].as_f64().map_or(0, |c| c as u64))
        + &format!(".{}.{}.{}.{}", head["effort"].as_str().unwrap_or("-"), head["topic"].as_str().unwrap_or("-"), head["changes"]["touched"].as_array().map_or(0, |a| a.len()), head["changes"]["outOfScope"].as_array().map_or(0, |a| a.len()))));
    if !since.is_empty() && since == key { return Some(json!({ "head": head, "key": key, "same": true })); }
    let items: Vec<Value> = sum.iter().flat_map(|s| s.feed.iter()).map(|f| json!({
        "k": match f.kind { FeedKind::User => "user", FeedKind::Claude => "claude", FeedKind::Tool => "tool" },
        "t": f.text, "ts": f.ts, "done": f.done,
    })).collect();
    Some(json!({ "head": head, "key": key, "items": items, "pend": pend }))
}

type PostResult = Result<Value, (u16, String)>;
fn bad(e: impl Into<String>) -> (u16, String) { (400, e.into()) }
fn gone() -> (u16, String) { (404, "That chat isn't on the dashboard any more".into()) }

/// {id?, text, project?, mode?, model?}: reply to a chat (id), or start a new one in one of the dashboard's projects.
fn post_send(b: &Backend, v: &Value) -> PostResult {
    let text = vstr(v, "text").unwrap_or("").trim();
    if text.is_empty() { return Err(bad("Type a message first")); }
    if text.len() > 32 * 1024 { return Err(bad("Message is too long")); }
    if let Some(id) = vstr(v, "id").filter(|s| !s.is_empty()) {
        let id = resolve(b, id).ok_or_else(gone)?;
        let snap = b.snapshot.read().unwrap().clone();
        if snap.sessions.iter().find(|s| s.session_id == id).is_some_and(|sv| !can_send(sv)) {
            return Err(bad("This one is open in a terminal on the PC. Reply there, or use the Claude app link."));
        }
        let id = b.phone_send(Some(&id), text, None, None, None).map_err(bad)?;
        return Ok(json!({ "id": id }));
    }
    let want = vstr(v, "project").unwrap_or("");
    let snap = b.snapshot.read().unwrap().clone();
    let proj = snap.projects.iter().find(|p| !want.is_empty() && norm_path(&p.path) == norm_path(want)).ok_or_else(|| bad("Pick one of your projects"))?;
    let mode = vstr(v, "mode").filter(|m| !m.is_empty()).unwrap_or("auto");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    let model = vstr(v, "model").unwrap_or("");
    if !MODELS.iter().any(|(m, _)| *m == model) { return Err(bad("Unknown model")); }
    let model = Some(model.to_string()).filter(|m| !m.is_empty());
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if !area.is_empty() && !snap.topics.exists(&proj.path, &area) { return Err(bad("That area doesn't exist")); }
    let id = b.phone_send(None, text, Some(&proj.path), Some(mode.to_string()), model).map_err(bad)?;
    if !area.is_empty() { b.chat_set_topic(&id, &proj.path, &area); }
    Ok(json!({ "id": id }))
}

/// {id, request, allow?, always?, message?}: answer a permission prompt, or a question (allow=false + message, like the PC).
fn post_answer(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let req = vstr(v, "request").filter(|r| !r.is_empty() && r.len() < 200).ok_or_else(|| bad("Missing request"))?;
    let msg = vstr(v, "message").map(str::trim).filter(|m| !m.is_empty());
    if msg.is_some_and(|m| m.len() > 16 * 1024) { return Err(bad("Answer is too long")); }
    let allow = v["allow"].as_bool() == Some(true) && msg.is_none();
    b.phone_answer(&id, req, allow, allow && v["always"].as_bool() == Some(true), msg).map_err(bad)?;
    Ok(json!({ "ok": true }))
}

/// {id}: stop the current turn.
fn post_stop(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    if b.phone_interrupt(&id) { Ok(json!({ "ok": true })) } else { Err(bad("That chat isn't running")) }
}

/// A chat the phone may change settings of: in the snapshot or running, and one of ours (not a terminal session).
fn our_chat(b: &Backend, v: &Value) -> Result<String, (u16, String)> {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    let ours = b.chats.get(&id).is_some() || snap.sessions.iter().any(|s| s.session_id == id && s.is_our_chat);
    if ours { Ok(id) } else { Err(bad("That chat isn't one the dashboard runs")) }
}

/// {id, mode}: save a chat's permission mode (applies when it next starts, like the PC).
fn post_mode(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    let mode = vstr(v, "mode").unwrap_or("");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Changing settings is off in a no-tokens run")); }
    b.set_chat_mode(&id, mode);
    Ok(json!({ "ok": true }))
}

/// {id, model}: switch a chat's model from its next turn.
fn post_model(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    let model = vstr(v, "model").unwrap_or("");
    if !MODELS.iter().any(|(m, _)| *m == model) { return Err(bad("Unknown model")); }
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Changing settings is off in a no-tokens run")); }
    b.set_chat_model(&id, model);
    Ok(json!({ "ok": true }))
}

/// {id}: close a dashboard chat (it can be picked up again by typing to it).
/// Same path as the header's Restart button: chat hosts keep running, the new copy reattaches them.
fn post_restart() -> PostResult {
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Restart is off in a no-tokens run")); }
    crate::RESTART_CLICKED.store(true, Ordering::SeqCst);
    Ok(json!({ "ok": true }))
}

fn post_close(b: &Backend, v: &Value) -> PostResult {
    let id = our_chat(b, v)?;
    if crate::backend::PASSIVE.load(Ordering::Relaxed) { return Err(bad("Closing is off in a no-tokens run")); }
    b.chat_close(&id);
    Ok(json!({ "ok": true }))
}

fn passive() -> bool { crate::backend::PASSIVE.load(Ordering::Relaxed) }
fn no_tokens(what: &str) -> (u16, String) { bad(format!("{what} is off in a no-tokens run")) }
fn ok() -> PostResult { Ok(json!({ "ok": true })) }

/// The dashboard project named by `project` (its saved path).
fn project_of(snap: &crate::backend::Snapshot, v: &Value) -> Result<String, (u16, String)> {
    let want = vstr(v, "project").unwrap_or("");
    snap.projects.iter().find(|p| !want.is_empty() && norm_path(&p.path) == norm_path(want)).map(|p| p.path.clone()).ok_or_else(|| bad("Pick one of your projects"))
}

/// A short piece of typed text (a name, a title, a goal): trimmed, not empty, at most `max` bytes.
fn text_of<'a>(v: &'a Value, key: &str, max: usize, what: &str) -> Result<&'a str, (u16, String)> {
    let t = vstr(v, key).unwrap_or("").trim();
    if t.is_empty() { return Err(bad(format!("{what} is empty"))); }
    if t.len() > max { return Err(bad(format!("{what} is too long"))); }
    Ok(t)
}

/// {project, op?, step?, mode?, model?, on?, goal?, status?}: the Dev board's buttons. `op`:
/// start (default: one to-do step of an unlocked stage) · stage (every to-do step of the current stage) · run (auto-advance on + stage) ·
/// auto (`on`) · retry (a step whose chat stopped) · resolve (a new chat finishes a stuck step) · set (`status` todo|done) ·
/// plan (`goal` -> a chat that writes steps) · regroup · anyway (ignore the limit pause; no project needed).
fn post_board(b: &Backend, v: &Value) -> PostResult {
    use crate::board::{Status, TaskState};
    let op = vstr(v, "op").filter(|o| !o.is_empty()).unwrap_or("start");
    if !["start", "stage", "run", "auto", "retry", "resolve", "set", "plan", "regroup", "anyway", "fix", "recheck"].contains(&op) { return Err(bad("Unknown board action")); }
    if op == "anyway" { if passive() { return Err(no_tokens("Starting steps")); } b.board_start_anyway(); return ok(); }
    let snap = b.snapshot.read().unwrap().clone();
    let path = project_of(&snap, v)?;
    let mode = vstr(v, "mode").filter(|m| !m.is_empty()).unwrap_or("auto");
    if !MODES.iter().any(|(m, _)| *m == mode) { return Err(bad("Unknown permission mode")); }
    let model = vstr(v, "model").unwrap_or("");
    if !MODELS.iter().any(|(m, _)| *m == model) { return Err(bad("Unknown model")); }
    let (mode, model) = (Some(mode.to_string()), Some(model.to_string()).filter(|m| !m.is_empty()));
    if op == "plan" {
        let goal = text_of(v, "goal", 8 * 1024, "The goal")?;
        if passive() { return Err(no_tokens("Planning")); }
        b.board_plan_sel(&path, goal, mode, model, false);
        return ok();
    }
    let (key, bd) = snap.boards.iter().find(|(k, _)| norm_path(k) == norm_path(&path)).map(|(k, bd)| (k.clone(), bd.clone())).ok_or_else(|| bad("That project has no board"))?;
    let broken = || bd.errors.first().map(|e| bad(format!("Board file needs fixing first: {e}")));
    if op == "auto" {
        let Some(on) = v["on"].as_bool() else { return Err(bad("Missing on")) };
        if on { if let Some(e) = broken() { return Err(e); } }
        if passive() { return Err(no_tokens("Changing the board")); }
        b.board_auto_set(&path, on, mode, model);
        return ok();
    }
    if op == "regroup" {
        if let Some(e) = broken() { return Err(e); }
        if passive() { return Err(no_tokens("Regrouping")); }
        b.board_regroup_sel(&path, mode, model, false);
        return ok();
    }
    if op == "stage" || op == "run" {
        if let Some(e) = broken() { return Err(e); }
        let ids: Vec<u32> = bd.current_stage().and_then(|i| bd.stages.get(i)).map(|st| st.steps.iter().copied().filter(|id| bd.step(*id).is_some_and(|s| s.status == Status::Todo)).collect()).unwrap_or_default();
        if ids.is_empty() && op == "stage" { return Err(bad("Nothing in the current stage is waiting to start")); }
        if passive() { return Err(no_tokens("Starting steps")); }
        if op == "run" { b.board_auto_set(&path, true, mode.clone(), model.clone()); }
        let n = ids.len();
        if n > 0 { b.board_start_many(&path, ids, mode, model); }
        return Ok(json!({ "ok": true, "started": n }));
    }
    let id = v["step"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad("Missing step"))?;
    let step = bd.step(id).ok_or_else(|| bad("That step isn't on the board"))?;
    let state = snap.board_tasks.get(&key).and_then(|t| t.get(&id)).map(|t| t.state);
    match op {
        "start" => {
            if step.status != Status::Todo { return Err(bad("That step is already started or done")); }
            { let w = bd.open_needs(id); if !w.is_empty() { return Err(bad(format!("Waits on step {}", w.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")))); } }
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_start_many(&path, vec![id], mode, model); // not `board_start`: that one opens the chat on the PC
        }
        "retry" => {
            if !matches!(state, Some(TaskState::Failed | TaskState::Check | TaskState::Paused)) { return Err(bad("That step has nothing to carry on with")); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_retry(&path, id, mode, model);
        }
        "recheck" => {
            if step.status == Status::Done { return Err(bad("That step is already done")); }
            if bd.check_for(id).is_none() { return Err(bad("That step has no check")); }
            if passive() { return Err(no_tokens("Running a check")); }
            b.board_check_rerun(&path, id);
        }
        "fix" => {
            let failed = snap.board_auto.checks.get(&key).and_then(|c| c.get(&id)).and_then(|c| c.result.as_ref()).is_some_and(|r| !r.passed());
            if !failed { return Err(bad("That step has no failed check to fix")); }
            if passive() { return Err(no_tokens("Fixing")); }
            b.board_check_fix(&path, id);
        }
        "resolve" => {
            if step.status == Status::Done { return Err(bad("That step is already done")); }
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Starting steps")); }
            b.board_resolve_sel(&path, id, mode, model, false);
        }
        _ => { // set
            let status = match vstr(v, "status") { Some("todo") => Status::Todo, Some("done") => Status::Done, _ => return Err(bad("Unknown status")) };
            if let Some(e) = broken() { return Err(e); }
            if passive() { return Err(no_tokens("Changing the board")); }
            b.board_set(&path, id, status);
        }
    }
    ok()
}

/// {id}: take a chat off the dashboard (stops it if it is ours; its transcript stays on disk). Same as the PC's ✕ on a chat row.
fn post_delete(b: &Backend, v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Deleting")); } // first: `chat_delete` has no guard of its own
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    if snap.sessions.iter().any(|s| s.session_id == id && s.live && !s.is_our_chat) { return Err(bad("That one is open in a terminal on the PC. Close it there.")); }
    b.chat_delete(&id);
    ok()
}

/// {id, effort}: a chat's effort level (an idle running chat restarts with it, like on the PC).
fn post_effort(b: &Backend, v: &Value) -> PostResult {
    if passive() { return Err(no_tokens("Changing settings")); } // first: `set_chat_effort` has no guard of its own
    let id = our_chat(b, v)?;
    let effort = vstr(v, "effort").unwrap_or("");
    if !EFFORTS.iter().any(|(e, _)| *e == effort) { return Err(bad("Unknown effort level")); }
    b.set_chat_effort(&id, effort);
    ok()
}

/// Stop every chat that is mid-turn ("Pause all").
fn post_stopall(b: &Backend) -> PostResult {
    if passive() { return Err(no_tokens("Stopping chats")); }
    let n = b.busy_chat_count();
    b.chat_interrupt_all();
    Ok(json!({ "ok": true, "stopped": n }))
}

/// {id, project, area}: file a chat under an area of its project ("" = no area).
fn post_area(b: &Backend, v: &Value) -> PostResult {
    let id = vstr(v, "id").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let snap = b.snapshot.read().unwrap().clone();
    let path = project_of(&snap, v)?;
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if !area.is_empty() && !snap.topics.exists(&path, &area) { return Err(bad("That area doesn't exist")); }
    if passive() { return Err(no_tokens("Moving chats")); }
    b.chat_set_topic(&id, &path, &area);
    ok()
}

/// {project, op: add|rename|delete, path, name?}: edit a project's areas. Deleting an area keeps its chats (they move up).
fn post_topic(b: &Backend, v: &Value) -> PostResult {
    let snap = b.snapshot.read().unwrap().clone();
    let project = project_of(&snap, v)?;
    let path = crate::topics::normalize(text_of(v, "path", 200, "The area name")?);
    if path.is_empty() { return Err(bad("The area name is empty")); }
    match vstr(v, "op").unwrap_or("") {
        "add" => {
            if snap.topics.exists(&project, &path) { return Err(bad("That area already exists")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_add(&project, &path);
        }
        "rename" => {
            let name = text_of(v, "name", 80, "The new name")?;
            if name.contains('/') { return Err(bad("A name can't contain /")); }
            if !snap.topics.exists(&project, &path) { return Err(bad("That area doesn't exist")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_rename(&project, &path, name);
        }
        "delete" => {
            if !snap.topics.exists(&project, &path) { return Err(bad("That area doesn't exist")); }
            if passive() { return Err(no_tokens("Changing areas")); }
            b.topic_delete(&project, &path);
        }
        _ => return Err(bad("Unknown area action")),
    }
    ok()
}

/// {a, b, on}: link two chats so they can message each other, or unlink them.
fn post_link(b: &Backend, v: &Value) -> PostResult {
    let x = vstr(v, "a").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    let y = vstr(v, "b").and_then(|id| resolve(b, id)).ok_or_else(gone)?;
    if x == y { return Err(bad("Pick two different chats")); }
    let Some(on) = v["on"].as_bool() else { return Err(bad("Missing on")) };
    if passive() { return Err(no_tokens("Linking chats")); }
    if on { b.link_add(&x, &y); } else { b.link_remove(&x, &y); }
    ok()
}

/// {project, area, op: add|state|remove|next, title?, id?, state?}: an area's plan parts ("" = the whole project).
/// `next` asks the area's newest chat to plan the first part still to do.
fn post_plan(b: &Backend, v: &Value) -> PostResult {
    let snap = b.snapshot.read().unwrap().clone();
    let project = project_of(&snap, v)?;
    let area = crate::topics::normalize(vstr(v, "area").unwrap_or(""));
    if area.len() > 200 || (!area.is_empty() && !snap.topics.exists(&project, &area)) { return Err(bad("That area doesn't exist")); }
    let part = || v["id"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|id| snap.plans.parts(&project, &area).iter().any(|p| p.id == *id)).ok_or_else(|| bad("That part isn't in the plan"));
    match vstr(v, "op").unwrap_or("") {
        "add" => {
            let title = text_of(v, "title", 200, "The part's title")?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_add_part(&project, &area, title);
        }
        "state" => {
            let id = part()?;
            let state = vstr(v, "state").and_then(crate::plan::PartState::parse).ok_or_else(|| bad("Unknown state"))?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_update_part(&project, &area, id, crate::plan::PartUpdate { state: Some(state), ..Default::default() });
        }
        "remove" => {
            let id = part()?;
            if passive() { return Err(no_tokens("Changing the plan")); }
            b.plan_remove_part(&project, &area, id);
        }
        "next" => {
            if snap.plans.next_todo(&project, &area).is_none() { return Err(bad("No part left to plan in this area")); }
            if crate::backend::area_chat(&snap, &project, &area).is_none() { return Err(bad("This area has no chat yet: start one in it first")); }
            if passive() { return Err(no_tokens("Planning")); }
            b.plan_next_part(&project, &area);
        }
        _ => return Err(bad("Unknown plan action")),
    }
    ok()
}

fn qr_svg(text: &str) -> String {
    use qrcodegen::{QrCode, QrCodeEcc};
    let Ok(qr) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return String::new() };
    let n = qr.size();
    let mut path = String::new();
    for y in 0..n { for x in 0..n { if qr.get_module(x, y) { path.push_str(&format!("M{},{}h1v1h-1z", x + 4, y + 4)); } } }
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {s} {s}" width="300" height="300" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##, s = n + 8)
}

fn pair_page(token: &str) -> String {
    let body = match phone_url(PORT, token) {
        Some(url) => format!(r#"<div class="qr">{}</div><p>Scan this with your phone's camera.<br>Your phone has to be on the <b>same Wi-Fi</b> as this PC.</p><p class="url">{url}</p>
<p class="small">Tip: once it opens, use your browser's <b>Add to Home Screen</b> so it opens like an app.<br>If it won't load: when Windows asks, allow <b>Catz Code</b> on <b>private networks</b>, and make sure this Wi-Fi is set to <b>Private</b> in Windows settings.<br>The page stops working when you Quit the dashboard from the tray.</p>"#, qr_svg(&url)),
        None => "<p>This PC doesn't seem to be on a network right now, so there's no link for your phone.</p>".to_string(),
    };
    format!(r#"<!doctype html><html><head><meta charset="utf-8"><title>Catz Code · Phone view</title><meta name="referrer" content="no-referrer">
<style>body{{background:#0d0f14;color:#e6e8ee;font:16px/1.5 "Segoe UI",system-ui,sans-serif;display:flex;justify-content:center;padding:40px}}main{{max-width:520px;text-align:center}}
h1{{font-weight:600;font-size:24px}}.qr{{background:#fff;display:inline-block;padding:12px;border-radius:16px;margin:12px 0}}.url{{font-family:Consolas,monospace;font-size:13px;color:#9aa3b5;word-break:break-all}}.small{{font-size:13px;color:#9aa3b5}}b{{color:#fff}}</style></head>
<body><main><h1>Run your chats from your phone</h1>{body}</main></body></html>"#)
}

/// `--phone-selftest`: run the server on 127.0.0.1 (no firewall prompt), then check the routes like a phone would.
pub fn selftest(b: Arc<Backend>) -> bool {
    let port = PORT + 1;
    let b2 = b.clone();
    if std::env::args().any(|a| a == "live") { crate::backend::PHONE_LIVE.store(true, std::sync::atomic::Ordering::SeqCst); }
    if let Err(e) = start(b, Ipv4Addr::LOCALHOST, port) { println!("FAIL start: {e}"); return false; }
    std::thread::sleep(Duration::from_secs(5)); // let the backend build its first snapshot
    let get = |path: &str| -> (String, String) {
        let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else { return ("connect failed".into(), String::new()) };
        let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n");
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        let (h, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
        (h.lines().next().unwrap_or("").to_string(), body.to_string())
    };
    // POST like the phone page does: (status line, parsed body).
    let post = |path: &str, tok: Option<&str>, ctype: &str, body: &str, claim_len: Option<usize>| -> (String, Value) {
        let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else { return ("connect failed".into(), Value::Null) };
        let _ = c.set_read_timeout(Some(Duration::from_secs(100)));
        let tok = tok.map(|t| format!("X-Token: {t}\r\n")).unwrap_or_default();
        let _ = write!(c, "POST {path} HTTP/1.1\r\nHost: x\r\n{tok}Content-Type: {ctype}\r\nContent-Length: {}\r\n\r\n{body}", claim_len.unwrap_or(body.len()));
        let mut out = String::new();
        let _ = c.read_to_string(&mut out);
        let (h, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
        (h.lines().next().unwrap_or("").to_string(), serde_json::from_str(body).unwrap_or(Value::Null))
    };
    let t = token();
    let mut ok = true;
    let mut check = |name: &str, cond: bool, info: String| { println!("{} {name} {info}", if cond { "ok  " } else { "FAIL" }); ok &= cond; };
    let (st, body) = get(&format!("/?t={t}"));
    check("page", st.contains("200") && body.contains("<html"), st);
    let (st, _) = get("/?t=wrongtoken0000000");
    check("bad token refused", st.contains("403"), st);
    let (st, _) = get("/api/state");
    check("no token refused", st.contains("403"), st);
    let (st, body) = get(&format!("/api/state?t={t}"));
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let n = v["sessions"].as_array().map_or(0, |a| a.len());
    check("state", st.contains("200") && v["ready"] == true, format!("{st} · {n} sessions"));
    check("state has links/topics/plans/console", v["links"].is_array() && v["topics"].is_object() && v["plans"].is_object() && v["console"].is_object(), String::new());
    let (st, _) = get(&format!("/api/feed?t={t}&id=..%2F..%2Fsecret"));
    check("bad id refused", st.contains("404"), st);
    if let Some(id) = v["sessions"].as_array().and_then(|a| a.iter().find(|s| s["live"] == true).or(a.first())).and_then(|s| s["id"].as_str()) {
        let (st, body) = get(&format!("/api/feed?t={t}&id={id}"));
        let f: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let items = f["items"].as_array().map_or(0, |a| a.len());
        check("feed", st.contains("200") && f["key"].is_string(), format!("{st} · {items} items · {}", f["head"]["name"]));
        let key = f["key"].as_str().unwrap_or("");
        let (_, body) = get(&format!("/api/feed?t={t}&id={id}&since={key}"));
        let f2: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        check("unchanged feed is skipped", f2["same"] == true || f2["key"] != f["key"], String::new());
    } else { println!("skip feed: no sessions"); }
    // A key built from 2 pending ids and a model like `[1m]` must survive the query filter, so `since` can match.
    let k = feed_key("1700000000.12.You.0.false.0.req_01AbC,req_02xYz.auto.opus[1m].42");
    check("feed key with 2 pending ids is query-safe", query_ok(&k) && query_get(&format!("id=x&since={k}"), "since") == Some(k.as_str()), k.clone());
    check("feed key changes with the pending ids", feed_key("a.req_1,req_2") != feed_key("a.req_1"), String::new());
    check("token compare", ct_eq(&t, &t) && !ct_eq(&t, "wrongtoken0000000") && !ct_eq(&t, &format!("{t}x")), String::new());
    // Per-device cap: 8 idle connections from one address fill its share; the next is dropped, and it frees up once they close.
    let idle: Vec<TcpStream> = (0..PER_PEER).filter_map(|_| TcpStream::connect(("127.0.0.1", port)).ok()).collect();
    std::thread::sleep(Duration::from_millis(400));
    let (st, _) = get(&format!("/?t={t}"));
    check("per-device connection cap", !st.contains("200"), format!("{} idle · {st:?}", idle.len()));
    drop(idle);
    std::thread::sleep(Duration::from_millis(400));
    let (st, _) = get(&format!("/?t={t}"));
    check("slots free again after idle connections close", st.contains("200"), st);
    let j = "application/json";
    let (st, _) = post("/api/send", None, j, r#"{"text":"hi","project":"C:\\"}"#, None);
    check("POST without key refused", st.contains("403"), st);
    let (st, _) = post("/api/send", Some("wrongtoken0000000"), j, r#"{"text":"hi"}"#, None);
    check("POST with wrong key refused", st.contains("403"), st);
    let (st, _) = post("/api/send", Some(&t), "text/plain", r#"{"text":"hi"}"#, None);
    check("form-style POST refused", st.contains("415"), st);
    let (st, _) = post("/api/send", Some(&t), j, "{}", Some(10 * 1024 * 1024));
    check("oversized body refused", st.contains("413"), st);
    let (st, e) = post("/api/send", Some(&t), j, r#"{"text":"hi","project":"C:\\Windows"}"#, None);
    check("folder that isn't a project refused", st.contains("400"), format!("{st} · {}", e["error"]));
    let (st, e) = post("/api/send", Some(&t), j, r#"{"text":"   ","project":"C:\\Windows"}"#, None);
    check("empty message refused", st.contains("400"), format!("{st} · {}", e["error"]));
    let (st, _) = post("/api/send", Some(&t), j, r#"{"text":"hi","id":"00000000-0000-0000-0000-000000000000"}"#, None);
    check("unknown chat refused", st.contains("404"), st);
    let (st, _) = post("/api/answer", Some(&t), j, r#"{"id":"..\\x","request":"r1","allow":true}"#, None);
    check("answer for unknown chat refused", st.contains("404"), st);
    let (st, _) = post("/api/stop", Some(&t), j, r#"{"id":"nope"}"#, None);
    check("stop for unknown chat refused", st.contains("404"), st);
    let (st, _) = post("/api/restart", None, j, "{}", None);
    check("restart without key refused", st.contains("403"), st);
    for (route, body) in [("/api/mode", r#"{"id":"nope","mode":"auto"}"#), ("/api/model", r#"{"id":"nope","model":"opus"}"#), ("/api/close", r#"{"id":"nope"}"#)] {
        let (st, _) = post(route, Some(&t), j, body, None);
        check(&format!("{route} for unknown chat refused"), st.contains("404"), st);
    }
    let (st, _) = post("/api/mode", None, j, r#"{"id":"nope","mode":"auto"}"#, None);
    check("/api/mode without key refused", st.contains("403"), st);
    let (st, e) = post("/api/board", Some(&t), j, r#"{"project":"C:\\Windows","step":1}"#, None);
    check("board start for a non-project refused", st.contains("400"), format!("{st} · {}", e["error"]));
    // Routes added with the phone redesign: every one needs the key, refuses what isn't on the dashboard, and changes nothing in a no-tokens run.
    for route in ["/api/delete", "/api/effort", "/api/stopall", "/api/area", "/api/topic", "/api/link", "/api/plan", "/api/alerts"] {
        let (st, _) = post(route, None, j, "{}", None);
        check(&format!("{route} without key refused"), st.contains("403"), st);
    }
    for (route, body) in [("/api/delete", r#"{"id":"nope"}"#), ("/api/effort", r#"{"id":"nope","effort":"high"}"#), ("/api/stopall", "{}")] {
        let (st, e) = post(route, Some(&t), j, body, None);
        check(&format!("{route} refused in a no-tokens run"), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
    }
    for (route, body) in [("/api/area", r#"{"id":"nope","project":"C:\\Windows","area":""}"#), ("/api/link", r#"{"a":"nope","b":"nope2","on":true}"#)] {
        let (st, _) = post(route, Some(&t), j, body, None);
        check(&format!("{route} for unknown chat refused"), st.contains("404"), st);
    }
    for (route, body) in [("/api/topic", r#"{"project":"C:\\Windows","op":"add","path":"X"}"#), ("/api/plan", r#"{"project":"C:\\Windows","area":"","op":"add","title":"x"}"#),
        ("/api/board", r#"{"project":"C:\\Windows","op":"run"}"#), ("/api/board", r#"{"project":"C:\\Windows","op":"plan","goal":"x"}"#)] {
        let (st, e) = post(route, Some(&t), j, body, None);
        check(&format!("{route} for a non-project refused"), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("projects")), format!("{st} · {}", e["error"]));
    }
    let (st, e) = post("/api/board", Some(&t), j, r#"{"project":"C:\\Windows","op":"wipe"}"#, None);
    check("unknown board action refused", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("Unknown")), format!("{st} · {}", e["error"]));
    let (st, e) = post("/api/board", Some(&t), j, r#"{"op":"anyway"}"#, None);
    check("board 'start anyway' refused in a no-tokens run", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
    if let Some(p) = v["projects"].as_array().and_then(|a| a.first()) {
        // Valid project, bad contents: refused by the checks, before anything is changed.
        for (route, body, want) in [
            ("/api/topic", json!({ "project": p["path"], "op": "add", "path": "  " }), "empty"),
            ("/api/topic", json!({ "project": p["path"], "op": "delete", "path": "no such area 9f3" }), "exist"),
            ("/api/topic", json!({ "project": p["path"], "op": "zap", "path": "x" }), "Unknown"),
            ("/api/plan", json!({ "project": p["path"], "area": "no such area 9f3", "op": "add", "title": "x" }), "exist"),
            ("/api/plan", json!({ "project": p["path"], "area": "", "op": "state", "id": 4000000000u32, "state": "done" }), "part"),
            ("/api/plan", json!({ "project": p["path"], "area": "", "op": "add", "title": "x".repeat(300) }), "long"),
            ("/api/send", json!({ "text": "hi", "project": p["path"], "mode": "auto", "model": "", "area": "no such area 9f3" }), "area"),
            ("/api/board", json!({ "project": p["path"], "op": "plan", "goal": "" }), "empty"),
            ("/api/board", json!({ "project": p["path"], "op": "plan", "goal": "x", "model": "gpt" }), "model"),
        ] {
            let (st, e) = post(route, Some(&t), j, &body.to_string(), None);
            check(&format!("{route} {} refused ({want})", body["op"].as_str().unwrap_or("send")), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains(want)), format!("{st} · {}", e["error"]));
        }
        // Valid requests whose backend calls also guard themselves: stopped by the no-tokens check.
        for (route, body) in [("/api/topic", json!({ "project": p["path"], "op": "add", "path": "Selftest area 9f3" })), ("/api/plan", json!({ "project": p["path"], "area": "", "op": "add", "title": "selftest part" })),
            ("/api/board", json!({ "project": p["path"], "op": "plan", "goal": "selftest" }))] {
            let (st, e) = post(route, Some(&t), j, &body.to_string(), None);
            check(&format!("valid {route} refused in a no-tokens run"), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
        }
    }
    if let Some(id) = v["sessions"].as_array().and_then(|a| a.first()).and_then(|s| s["id"].as_str()) {
        let (st, e) = post("/api/link", Some(&t), j, &json!({ "a": id, "b": id, "on": true }).to_string(), None);
        check("link a chat to itself refused", st.contains("400"), format!("{st} · {}", e["error"]));
        let (st, body) = get(&format!("/api/console?t={t}&id={id}"));
        check("console", st.contains("200") && serde_json::from_str::<Value>(&body).is_ok_and(|c| c["entries"].is_array()), st);
    }
    let (st, _) = get(&format!("/api/console?t={t}&id=nope"));
    check("console for unknown chat refused", st.contains("404"), st);
    let (st, _) = get("/api/history");
    check("history without key refused", st.contains("403"), st);
    let (st, _) = get("/api/search?q=hello");
    check("search without key refused", st.contains("403"), st);
    let (st, _) = get("/api/alerts");
    check("alerts without key refused", st.contains("403"), st);
    let (st, body) = get(&format!("/api/alerts?t={t}"));
    let av: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    check("alerts settings readable", st.contains("200") && av["enabled"].is_boolean() && av["url"].is_string() && av["showNames"].is_boolean(), st);
    let (st, e) = post("/api/alerts", Some(&t), j, r#"{"enabled":true,"url":"https://ntfy.sh/selftest"}"#, None);
    check("alerts change refused in a no-tokens run", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
    for op in ["fix", "recheck"] {
        let (st, e) = post("/api/board", Some(&t), j, &json!({ "project": "C:\\Windows", "op": op, "step": 1 }).to_string(), None);
        check(&format!("board {op} for a non-project refused"), st.contains("400"), format!("{st} · {}", e["error"]));
    }
    let (st, _) = get("/api/prompts");
    check("prompts without key refused", st.contains("403"), st);
    let (st, body) = get(&format!("/api/search?t={t}&q=a"));
    check("search too short gives no hits", st.contains("200") && serde_json::from_str::<Value>(&body).is_ok_and(|v| v["hits"].as_array().is_some_and(|a| a.is_empty())), st);
    let (st, body) = get(&format!("/api/search?t={t}&q=the%20quick+brown"));
    check("search answers with hits array", st.contains("200") && serde_json::from_str::<Value>(&body).is_ok_and(|v| v["hits"].is_array() && v["query"] == "the quick brown"), st);
    let (st, _) = get(&format!("/api/prompts?t={t}&id=nope"));
    check("prompts for unknown chat refused", st.contains("404"), st);
    let (st, _) = get(&format!("/api/prompts?t={t}&project=C%3A%5CWindows"));
    check("prompts for non-project folder refused", st.contains("404"), st);
    if let Some(p) = v["projects"].as_array().and_then(|a| a.first()) {
        let enc: String = p["path"].as_str().unwrap_or("").bytes().map(|c| if c.is_ascii_alphanumeric() { (c as char).to_string() } else { format!("%{c:02X}") }).collect();
        let (st, body) = get(&format!("/api/prompts?t={t}&project={enc}"));
        check("prompts for a project", st.contains("200") && serde_json::from_str::<Value>(&body).is_ok_and(|v| v["prompts"].as_array().is_some_and(|a| !a.is_empty())), st);
    }
    let (st, body) = get(&format!("/api/history?t={t}"));
    let hv: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    check("history", st.contains("200") && hv["h24"].is_array() && hv["m12"].is_array() && hv["hour"].as_array().is_some_and(|a| a.len() == 12), st);
    check("state has efforts and per-chat project path", v["efforts"].is_array() && v["sessions"].as_array().is_none_or(|a| a.iter().all(|s| s.get("ppath").is_some() && s.get("ask").is_some())), String::new());
    let (st, _) = get("/manifest.json");
    check("manifest is public", st.contains("200"), st);
    check("state has usage and boards", v["usage"].is_object() && v["boards"].is_array(), String::new());
    let (st, _) = post("/api/send", Some(&t), j, "not json", None);
    check("bad json refused", st.contains("400"), st);
    let (st, _) = get(&format!("/api/send?t={t}"));
    check("GET on a POST route refused", st.contains("404"), st);
    if let Some(p) = v["projects"].as_array().and_then(|a| a.first()) {
        let body = json!({ "text": "hi", "project": p["path"], "mode": "bypassPermissions" }).to_string();
        let (st, e) = post("/api/send", Some(&t), j, &body, None);
        check("mode not in the list refused", st.contains("400"), format!("{st} · {}", e["error"]));
        let body = json!({ "text": "hi", "project": p["path"], "model": "gpt" }).to_string();
        let (st, e) = post("/api/send", Some(&t), j, &body, None);
        check("model not in the list refused", st.contains("400"), format!("{st} · {}", e["error"]));
        if !std::env::args().any(|a| a == "live") {
            // A fully valid send to a real project must still be stopped by the no-tokens guard.
            let body = json!({ "text": "hi", "project": p["path"], "mode": "auto", "model": "" }).to_string();
            let (st, e) = post("/api/send", Some(&t), j, &body, None);
            check("valid send refused in a no-tokens run", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
        }
    }
    check("state lists projects", v["projects"].is_array() && v["modes"].is_array(), format!("{} projects", v["projects"].as_array().map_or(0, |a| a.len())));

    // `--phone-selftest live`: a real Haiku chat driven only through the phone routes (spends a few tokens).
    if std::env::args().any(|a| a == "live") {
        let dir = std::env::temp_dir().join("claude-dash-selftest");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("phone-test.txt"));
        // Starting the chat goes through Backend::phone_send (the temp folder isn't a saved project, so not via POST).
        let r = b2.phone_send(None, "Use the Write tool to create a file named phone-test.txt in the current folder containing the word hi. Then reply with just the word done.",
            Some(&dir.to_string_lossy()), Some("default".into()), Some("haiku".into()));
        check("live: new chat started", r.is_ok(), format!("{r:?}"));
        let mut id = r.unwrap_or_default();
        let feed = |id: &str| { let (_, body) = get(&format!("/api/feed?t={t}&id={id}")); serde_json::from_str::<Value>(&body).unwrap_or(Value::Null) };
        let wait = |id: &str, what: &dyn Fn(&Value) -> bool| -> Value {
            for _ in 0..120 { let f = feed(id); if what(&f) { return f; } std::thread::sleep(Duration::from_millis(750)); }
            Value::Null
        };
        let f = wait(&id, &|f| f["pend"].as_array().is_some_and(|a| !a.is_empty()));
        let req = f["pend"][0]["id"].as_str().unwrap_or("").to_string();
        check("live: permission prompt reaches the phone", !req.is_empty(), format!("{} · {}", f["pend"][0]["tool"], f["head"]["level"]));
        if let Some(new) = f["head"]["id"].as_str() { id = new.to_string(); }
        let (st, _) = post("/api/answer", Some(&t), j, &json!({ "id": id, "request": req, "allow": true }).to_string(), None);
        check("live: allow from the phone", st.contains("200"), st);
        let f = wait(&id, &|f| f["head"]["busy"] == false && f["items"].as_array().is_some_and(|a| a.iter().any(|i| i["k"] == "claude" && i["t"].as_str().is_some_and(|t| t.to_lowercase().contains("done")))));
        check("live: file written after phone approval", dir.join("phone-test.txt").exists(), format!("busy={}", f["head"]["busy"]));
        let (st, r) = post("/api/send", Some(&t), j, &json!({ "id": id, "text": "Reply with just the word pong." }).to_string(), None);
        check("live: reply to the chat from the phone", st.contains("200"), format!("{st} · {r}"));
        if let Some(new) = r["id"].as_str() { id = new.to_string(); }
        let f = wait(&id, &|f| f["items"].as_array().is_some_and(|a| a.iter().any(|i| i["k"] == "claude" && i["t"].as_str().is_some_and(|t| t.to_lowercase().contains("pong")))));
        check("live: Claude's answer shows on the phone", !f.is_null(), String::new());
        b2.chat_close(&id);
    }

    let (st, body) = get(&format!("/pair?t={t}"));
    check("pair page", st.contains("200") && body.contains("Run your chats"), format!("{st} · qr={}", body.contains("<svg")));
    // On/off switch: stopping closes the port, starting again serves the page.
    check("toggle: running before stop", running(), String::new());
    stop();
    std::thread::sleep(Duration::from_millis(400));
    let refused = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).is_err();
    check("toggle: stop closes the port", !running() && refused, format!("refused={refused}"));
    let r = start(b2.clone(), Ipv4Addr::LOCALHOST, port);
    let (st, body) = get(&format!("/?t={t}"));
    check("toggle: start again serves the page", r.is_ok() && running() && st.contains("200") && body.contains("<html"), format!("{r:?} · {st}"));
    println!("phone link would be: {}", phone_url(PORT, "<key>").unwrap_or_else(|| "(no network)".into()));
    // PHONE_HOLD=<secs>: keep serving on 127.0.0.1 afterwards so the page can be looked at in a browser.
    if let Some(secs) = std::env::var("PHONE_HOLD").ok().and_then(|v| v.parse::<u64>().ok()) {
        println!("serving http://127.0.0.1:{port}/?t={t} for {secs}s");
        std::thread::sleep(Duration::from_secs(secs.min(600)));
    }
    ok
}
