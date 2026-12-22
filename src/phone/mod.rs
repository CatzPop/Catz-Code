// Phone view: a small web page on the home Wi-Fi to run the dashboard from a phone: see every project and chat live,
// start new chats, type to existing ones, answer permission prompts and questions, and stop a turn.
// It runs inside the dashboard process, so it stops when the dashboard quits (the X button only hides to the tray).
// Safety: only LAN/loopback/Tailscale peers, a random token on every request (POSTs must send it in an X-Token header with a
// JSON body, which a cross-site page can't do without a CORS preflight we never answer), only ids in the current
// snapshot, folders only from the dashboard's project list, modes/models only from the UI's lists, small bodies.
// Release builds use panic = "abort", so nothing here may panic on request data: no unwrap/indexing on input.
use crate::backend::{Backend, Level, PhoneChat};
use crate::ui::{EFFORTS, MODES};
use crate::transcript::FeedKind;
use crate::util::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

mod post;
mod read;
mod selftest;
mod upload;
use post::*;
use read::*;
pub use selftest::selftest;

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

/// Tailscale's private-network ranges: 100.64.0.0/10 (IPv4) and fd7a:115c:a1e0::/48 (IPv6). Only your own signed-in devices get these.
fn tailscale_v4(v: Ipv4Addr) -> bool { let o = v.octets(); o[0] == 100 && (o[1] & 0xC0) == 64 }
fn tailscale_v6(v: std::net::Ipv6Addr) -> bool { let s = v.segments(); s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0 }

/// This PC's Tailscale address, if Tailscale is up (routes to its 100.100.100.100 service address go out the Tailscale interface).
pub fn tailscale_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("100.100.100.100:53").ok()?;
    match s.local_addr().ok()?.ip() { IpAddr::V4(ip) if tailscale_v4(ip) => Some(ip), _ => None }
}

pub fn phone_url(port: u16, token: &str) -> Option<String> { lan_ip().map(|ip| format!("http://{ip}:{port}/?t={token}")) }
pub fn tailscale_url(port: u16, token: &str) -> Option<String> { tailscale_ip().map(|ip| format!("http://{ip}:{port}/?t={token}")) }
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
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local() || tailscale_v4(v),
        IpAddr::V6(v) => v.is_loopback() || tailscale_v6(v) || v.to_ipv4_mapped().is_some_and(|m| m.is_loopback() || m.is_private() || m.is_link_local() || tailscale_v4(m)),
    }
}

#[cfg(test)]
mod peer_tests {
    use super::*;
    #[test]
    fn lan_and_tailscale_peers_only() {
        for ok in ["127.0.0.1", "192.168.1.5", "10.0.0.2", "100.64.0.1", "100.101.102.103", "100.127.255.255", "fd7a:115c:a1e0::1", "::ffff:100.80.1.2"] { assert!(lan_peer(ok.parse().unwrap()), "{ok}"); }
        for bad in ["8.8.8.8", "100.63.255.255", "100.128.0.1", "2001:db8::1", "fd7a:115c:a1e1::1"] { assert!(!lan_peer(bad.parse().unwrap()), "{bad}"); }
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
    let mut deadline = Instant::now() + READ_DEADLINE;
    // One read, never past the overall deadline (each read waits at most 5 s); None = closed, error or out of time.
    let read_some = |s: &mut TcpStream, chunk: &mut [u8], deadline: Instant| -> Option<usize> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { return None; }
        let _ = s.set_read_timeout(Some(left.min(Duration::from_secs(5)).max(Duration::from_millis(1))));
        match s.read(chunk) { Ok(0) | Err(_) => None, Ok(n) => Some(n) }
    };
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() > 8192 { return; }
        let Some(n) = read_some(&mut s, &mut chunk, deadline) else { return };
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
        // Only uploads may be big (and slow); every other POST keeps the 64 KB cap and the 10 s deadline.
        let is_upload = path == "/api/upload";
        if len > if is_upload { upload::MAX_UPLOAD_BODY } else { MAX_BODY } {
            return respond(&mut s, "413 Payload Too Large", "application/json", if is_upload { br#"{"error":"That file is too big (18 MB at most)"}"# } else { br#"{"error":"Message is too long"}"# });
        }
        if is_upload { deadline = Instant::now() + upload::UPLOAD_DEADLINE; }
        let mut body = buf.get(split + 4..).unwrap_or(&[]).to_vec();
        body.reserve(len.saturating_sub(body.len()));
        let mut big = vec![0u8; if is_upload { 64 * 1024 } else { 0 }];
        while body.len() < len {
            let c: &mut [u8] = if is_upload { &mut big } else { &mut chunk };
            let Some(n) = read_some(&mut s, c, deadline) else { return };
            body.extend_from_slice(c.get(..n).unwrap_or(&[]));
        }
        body.truncate(len);
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        b.phone_seen.store(now_ms() as u64, Ordering::Relaxed);
        let r = match path { "/api/send" => post_send(b, &v), "/api/answer" => post_answer(b, &v), "/api/stop" => post_stop(b, &v),
            "/api/mode" => post_mode(b, &v), "/api/model" => post_model(b, &v), "/api/close" => post_close(b, &v), "/api/board" => post_board(b, &v), "/api/restart" => post_restart(),
            "/api/delete" => post_delete(b, &v), "/api/cleardone" => post_cleardone(b, &v), "/api/effort" => post_effort(b, &v), "/api/stopall" => post_stopall(b), "/api/area" => post_area(b, &v),
            "/api/topic" => post_topic(b, &v), "/api/link" => post_link(b, &v), "/api/plan" => post_plan(b, &v), "/api/alerts" => post_alerts(&v), "/api/upload" => upload::post_upload(&v), _ => Err((404, "not found".into())) };
        return match r {
            Ok(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            Err((code, e)) => respond(&mut s, if code == 404 { "404 Not Found" } else { "400 Bad Request" }, "application/json", json!({ "error": e }).to_string().as_bytes()),
        };
    }
    if method != "GET" { return respond(&mut s, "405 Method Not Allowed", "text/plain", b"GET or POST only"); }
    let q = |k: &str| query_get(query, k);
    // The app icon (public, no key needed): browser tab and Add to Home Screen.
    if path == "/favicon.ico" || path == "/icon.png" { return respond(&mut s, "200 OK", "image/png", include_bytes!("../../assets/cat.png")); }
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
        "/api/code" => { let file = query_text(query, "file"); match q("id").and_then(|id| code_json(b, id, file.as_deref())) {
            Some(v) => respond(&mut s, "200 OK", "application/json", v.to_string().as_bytes()),
            None => respond(&mut s, "404 Not Found", "application/json", br#"{"error":"not found"}"#),
        } }
        "/pair" if peer.ip().is_loopback() => respond(&mut s, "200 OK", "text/html; charset=utf-8", pair_page(token).as_bytes()),
        _ => respond(&mut s, "404 Not Found", "text/plain", b"not found"),
    }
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
    let away = match tailscale_url(PORT, token) {
        Some(url) => format!(r#"<h2>From anywhere (Tailscale)</h2><div class="qr">{}</div><p>Works on any network while <b>Tailscale</b> is on, on this PC and on your phone (same account).</p><p class="url">{url}</p>"#, qr_svg(&url)),
        None => String::new(),
    };
    let body = format!("{body}{away}");
    format!(r#"<!doctype html><html><head><meta charset="utf-8"><title>Catz Code · Phone view</title><meta name="referrer" content="no-referrer">
<style>body{{background:#0d0f14;color:#e6e8ee;font:16px/1.5 "Segoe UI",system-ui,sans-serif;display:flex;justify-content:center;padding:40px}}main{{max-width:520px;text-align:center}}
h1{{font-weight:600;font-size:24px}}.qr{{background:#fff;display:inline-block;padding:12px;border-radius:16px;margin:12px 0}}.url{{font-family:Consolas,monospace;font-size:13px;color:#9aa3b5;word-break:break-all}}.small{{font-size:13px;color:#9aa3b5}}b{{color:#fff}}</style></head>
<body><main><h1>Run your chats from your phone</h1>{body}</main></body></html>"#)
}
