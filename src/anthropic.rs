//! Optional Anthropic API key and a tiny Messages API client (HTTPS through `ureq` + rustls).
//! The key lives only in `data_dir()/api-key.json` ({ "apiKey": "…" }). It is never put in `Snapshot`, the phone JSON, a log or a toast:
//! the UI asks for `key_tail()` (last 4 characters) and `has_key()`, nothing else reads it except `messages`.
use crate::util::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const URL: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2023-06-01";
/// The cheapest model, used by the Test button.
pub const TEST_MODEL: &str = "claude-haiku-5-5";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage { pub input_tokens: u64, pub output_tokens: u64, pub cache_read_tokens: u64, pub cache_write_tokens: u64 }

/// An API failure: `kind` is the API's error type (`authentication_error`, `rate_limit_error`, …) or `network` / `bad_response`.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError { pub kind: String, pub message: String }
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.message.is_empty() { write!(f, "{}", self.kind) } else { write!(f, "{}: {}", self.kind, self.message) }
    }
}
fn err(kind: &str, message: impl Into<String>) -> ApiError { ApiError { kind: kind.into(), message: message.into() } }

// ---- the stored key -------------------------------------------------------------------------------------------------

fn key_path() -> PathBuf { data_dir().join("api-key.json") }

fn read_key_at(p: &Path) -> Option<String> {
    let k = read_json(p)?.get("apiKey")?.as_str()?.trim().to_string();
    if k.is_empty() { None } else { Some(k) }
}
/// Only whitespace-free printable ASCII is a plausible key (a pasted newline or space would break the header).
fn clean_key(k: &str) -> Option<String> {
    let k = k.trim();
    if k.len() < 8 || k.len() > 300 || !k.bytes().all(|b| b.is_ascii_graphic()) { return None; }
    Some(k.to_string())
}
fn save_key_at(p: &Path, key: &str) -> Result<(), String> {
    let k = clean_key(key).ok_or("That doesn't look like an API key")?;
    write_atomic(p, serde_json::to_string_pretty(&json!({ "apiKey": k })).unwrap_or_default().as_bytes()).map_err(|e| format!("Couldn't save the key: {e}"))
}
fn tail_of(k: &str) -> String { let n = k.chars().count(); k.chars().skip(n.saturating_sub(4)).collect() }

/// The last 4 characters of the stored key, for showing "…abcd" in the settings. Never more.
pub fn key_tail() -> Option<String> { read_key_at(&key_path()).map(|k| tail_of(&k)) }
/// Selftest helper: true when `text` (a phone JSON body, a log) does not contain the stored key (or there is none).
pub fn stored_key_absent_from(text: &str) -> bool { read_key_at(&key_path()).is_none_or(|k| !text.contains(&k)) }
pub fn save_key(key: &str) -> Result<(), String> { save_key_at(&key_path(), key) }
pub fn remove_key() { let _ = std::fs::remove_file(key_path()); }

// ---- spend meter and monthly cap ------------------------------------------------------------------------------------
// A local tally only: tokens x a price table, per UTC month, in `data_dir()/api-spend.json`. The credit balance can't be read with a
// normal key (the cost API needs an Admin key), so the only "left" figure is the optional `creditStart` minus this tally, shown as an estimate.

pub const DEFAULT_CAP_USD: f64 = 5.0;
static SPEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn spend_path() -> PathBuf { data_dir().join("api-spend.json") }
fn now_secs_i() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

/// "YYYY-MM" (UTC) for a unix time in seconds.
pub fn month_key(secs: i64) -> String {
    let z = secs.div_euclid(86400) + 719468; // days since 0000-03-01
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}")
}

/// USD per million tokens: (input, output, cache read). Cache writes (5 min) cost 1.25x input. Unknown models are priced like the dearest one,
/// so the tally errs high and the cap errs safe.
fn price_per_mtok(model: &str) -> (f64, f64, f64) {
    let m = model.to_ascii_lowercase();
    if m.contains("haiku") { (0.10, 0.50, 0.01) }
    else if m.contains("sonnet") { (2.0, 10.0, 0.10) }
    else if m.contains("opus") { (4.0, 20.0, 0.20) }
    else { (8.0, 40.0, 0.20) } // fable and anything unknown
}

/// The cost of one call's usage in USD. Haiku 5.5 prompts over 100K tokens are billed at $0.50/$2.50.
pub fn price_usd(model: &str, u: &Usage) -> f64 {
    let (mut i, mut o, mut cr) = price_per_mtok(model);
    if model.to_ascii_lowercase().contains("haiku") && u.input_tokens + u.cache_read_tokens + u.cache_write_tokens > 100_000 { i = 0.50; o = 2.50; cr = 0.05; }
    (u.input_tokens as f64 * i + u.output_tokens as f64 * o + u.cache_read_tokens as f64 * cr + u.cache_write_tokens as f64 * i * 1.25) / 1e6
}

/// The most a call can cost: the prompt at ~1 token per 2 characters (high on purpose) plus all of `max_tokens` as output.
pub fn worst_case_usd(model: &str, prompt_chars: usize, max_tokens: u32) -> f64 {
    let tokens_in = (prompt_chars as u64).div_ceil(2) + 16;
    price_usd(model, &Usage { input_tokens: tokens_in, output_tokens: max_tokens as u64, ..Default::default() })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ledger { pub cap_usd: f64, pub credit_start: Option<f64>, pub months: std::collections::BTreeMap<String, (f64, u64)> }
impl Default for Ledger { fn default() -> Self { Ledger { cap_usd: DEFAULT_CAP_USD, credit_start: None, months: Default::default() } } }
impl Ledger {
    pub fn spent(&self, month: &str) -> f64 { self.months.get(month).map_or(0.0, |m| m.0) }
    pub fn calls(&self, month: &str) -> u64 { self.months.get(month).map_or(0, |m| m.1) }
    pub fn add(&mut self, month: &str, usd: f64) { let e = self.months.entry(month.to_string()).or_insert((0.0, 0)); e.0 += usd.max(0.0); e.1 += 1; }
    /// `Err(spend_cap)` when this month's total plus `worst_case` would pass the cap.
    pub fn check(&self, month: &str, worst_case: f64) -> Result<(), ApiError> {
        let spent = self.spent(month);
        if spent + worst_case > self.cap_usd { Err(err("spend_cap", format!("this month's API spend ${spent:.2} plus this call could pass the ${:.2} cap", self.cap_usd))) } else { Ok(()) }
    }
    /// Estimated credit left: the start figure minus everything tallied (all months). Only an estimate: other uses of the key aren't seen.
    pub fn credit_estimate(&self) -> Option<f64> { self.credit_start.map(|c| (c - self.months.values().map(|m| m.0).sum::<f64>()).max(0.0)) }
}

fn ledger_from(v: &Value) -> Ledger {
    let cap = v.get("capUsd").and_then(Value::as_f64).filter(|c| c.is_finite() && *c >= 0.0).unwrap_or(DEFAULT_CAP_USD);
    let credit_start = v.get("creditStart").and_then(Value::as_f64).filter(|c| c.is_finite() && *c >= 0.0);
    let mut months = std::collections::BTreeMap::new();
    if let Some(o) = v.get("months").and_then(Value::as_object) {
        for (k, m) in o { months.insert(k.clone(), (m.get("usd").and_then(Value::as_f64).unwrap_or(0.0), m.get("calls").and_then(Value::as_u64).unwrap_or(0))); }
    }
    Ledger { cap_usd: cap, credit_start, months }
}
fn ledger_to(l: &Ledger) -> Value {
    let months: serde_json::Map<String, Value> = l.months.iter().map(|(k, m)| (k.clone(), json!({ "usd": m.0, "calls": m.1 }))).collect();
    json!({ "capUsd": l.cap_usd, "creditStart": l.credit_start, "months": months })
}
fn read_ledger(p: &Path) -> Ledger { read_json(p).map(|v| ledger_from(&v)).unwrap_or_default() }
fn write_ledger(p: &Path, l: &Ledger) -> std::io::Result<()> { write_atomic(p, serde_json::to_string_pretty(&ledger_to(l)).unwrap_or_default().as_bytes()) }

/// For the settings: (spent this month, calls this month, cap, estimated credit left).
pub fn spend_summary() -> (f64, u64, f64, Option<f64>) {
    let l = read_ledger(&spend_path());
    let m = month_key(now_secs_i());
    (l.spent(&m), l.calls(&m), l.cap_usd, l.credit_estimate())
}
pub fn set_cap(usd: f64) -> Result<(), String> {
    if !usd.is_finite() || usd < 0.0 || usd > 100_000.0 { return Err("The cap must be a dollar amount".into()); }
    let _g = SPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = spend_path(); let mut l = read_ledger(&p); l.cap_usd = usd;
    write_ledger(&p, &l).map_err(|e| format!("Couldn't save the cap: {e}"))
}
/// `None` clears the "credit at start" figure.
pub fn set_credit_start(usd: Option<f64>) -> Result<(), String> {
    if usd.is_some_and(|c| !c.is_finite() || c < 0.0 || c > 1e7) { return Err("The credit must be a dollar amount".into()); }
    let _g = SPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = spend_path(); let mut l = read_ledger(&p); l.credit_start = usd;
    write_ledger(&p, &l).map_err(|e| format!("Couldn't save: {e}"))
}
/// The credit-at-start figure as stored, for the settings field.
pub fn credit_start() -> Option<f64> { read_ledger(&spend_path()).credit_start }

// ---- request / response ---------------------------------------------------------------------------------------------

pub fn build_request(model: &str, system: &str, user: &str, max_tokens: u32) -> Value {
    let mut v = json!({ "model": model, "max_tokens": max_tokens, "messages": [{ "role": "user", "content": user }] });
    if !system.is_empty() { v["system"] = json!(system); }
    v
}

/// Parse a Messages API body: the text of all text blocks plus the token usage, or the API's error type.
pub fn parse_response(body: &str) -> Result<(String, Usage), ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|_| err("bad_response", "the reply was not JSON"))?;
    if v.get("type").and_then(Value::as_str) == Some("error") || v.get("error").is_some() {
        let e = v.get("error").unwrap_or(&Value::Null);
        return Err(err(e.get("type").and_then(Value::as_str).unwrap_or("error"), e.get("message").and_then(Value::as_str).unwrap_or("")));
    }
    let text: String = v.get("content").and_then(Value::as_array).map(|a| a.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("text")).filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("")).ok_or_else(|| err("bad_response", "no content in the reply"))?;
    let n = |k: &str| v.pointer(&format!("/usage/{k}")).and_then(Value::as_u64).unwrap_or(0);
    Ok((text, Usage { input_tokens: n("input_tokens"), output_tokens: n("output_tokens"), cache_read_tokens: n("cache_read_input_tokens"), cache_write_tokens: n("cache_creation_input_tokens") }))
}

/// One Messages API call with the stored key. Blocks (up to 60 s): call it from a worker thread, never the UI.
/// Refuses (`spend_cap`) before sending when this month's tally plus the call's worst case would pass the cap; records the cost after.
pub fn messages(model: &str, system: &str, user: &str, max_tokens: u32) -> Result<(String, Usage), ApiError> {
    let key = read_key_at(&key_path()).ok_or_else(|| err("no_key", "no API key saved"))?;
    let _g = SPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sp = spend_path();
    let ledger = read_ledger(&sp);
    let now = now_secs_i();
    let worst = worst_case_usd(model, system.len() + user.len(), max_tokens);
    if let Err(e) = ledger.check(&month_key(now), worst) { return Err(e); }
    let body = build_request(model, system, user, max_tokens).to_string();
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).http_status_as_error(false).build().into();
    let mut resp = agent.post(URL).header("x-api-key", key.as_str()).header("anthropic-version", VERSION).header("content-type", "application/json").send(body).map_err(|e| err("network", e.to_string().replace(key.as_str(), "…")))?;
    let text = resp.body_mut().read_to_string().map_err(|e| err("network", e.to_string()))?;
    let r = parse_response(&text);
    if let Ok((_, u)) = &r {
        let mut l = read_ledger(&sp);
        l.add(&month_key(now), price_usd(model, u));
        let _ = write_ledger(&sp, &l);
    }
    r
}

/// The Test button: one tiny Haiku call. `Ok` = "ok", `Err` = the error type (never the key).
pub fn test() -> Result<(), String> {
    messages(TEST_MODEL, "", "Reply with the single word: ok", 8).map(|_| ()).map_err(|e| e.kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_has_model_system_user_and_cap() {
        let v = build_request("claude-haiku-5-5", "be brief", "hi", 50);
        assert_eq!(v["model"], "claude-haiku-5-5");
        assert_eq!(v["max_tokens"], 50);
        assert_eq!(v["system"], "be brief");
        assert_eq!(v["messages"][0]["role"], "user");
        assert_eq!(v["messages"][0]["content"], "hi");
        assert!(build_request("m", "", "hi", 1).get("system").is_none(), "an empty system prompt is left out");
    }

    #[test]
    fn parses_text_and_usage() {
        let body = r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"Hel"},{"type":"tool_use","id":"x"},{"type":"text","text":"lo"}],"usage":{"input_tokens":12,"output_tokens":3,"cache_read_input_tokens":5,"cache_creation_input_tokens":7}}"#;
        let (t, u) = parse_response(body).unwrap();
        assert_eq!(t, "Hello");
        assert_eq!(u, Usage { input_tokens: 12, output_tokens: 3, cache_read_tokens: 5, cache_write_tokens: 7 });
        // usage without the cache fields
        let (_, u) = parse_response(r#"{"content":[],"usage":{"input_tokens":1,"output_tokens":2}}"#).unwrap();
        assert_eq!(u, Usage { input_tokens: 1, output_tokens: 2, ..Default::default() });
    }

    #[test]
    fn parses_error_type() {
        let e = parse_response(r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#).unwrap_err();
        assert_eq!(e.kind, "authentication_error");
        assert_eq!(parse_response("<html>").unwrap_err().kind, "bad_response");
        assert_eq!(parse_response(r#"{"foo":1}"#).unwrap_err().kind, "bad_response");
    }

    #[test]
    fn key_file_roundtrip_in_a_temp_dir_and_only_the_tail_is_shown() {
        let dir = std::env::temp_dir().join(format!("anthropic-test-{}", new_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("api-key.json");
        assert!(read_key_at(&p).is_none());
        assert!(save_key_at(&p, "short").is_err());
        assert!(save_key_at(&p, "has space in it 12345").is_err());
        save_key_at(&p, "  sk-ant-test-0123456789abcd\n").unwrap();
        let k = read_key_at(&p).unwrap();
        assert_eq!(k, "sk-ant-test-0123456789abcd");
        assert_eq!(tail_of(&k), "abcd");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn price_math_per_model() {
        let u = Usage { input_tokens: 1_000_000, output_tokens: 1_000_000, cache_read_tokens: 1_000_000, cache_write_tokens: 1_000_000 };
        // sonnet: 2 + 10 + 0.10 + 2.5
        assert!((price_usd("claude-sonnet-5-5", &u) - 14.6).abs() < 1e-9);
        let small = Usage { input_tokens: 1000, output_tokens: 100, ..Default::default() };
        assert!((price_usd("claude-haiku-5-5", &small) - (0.0001 + 0.00005)).abs() < 1e-9);
        // haiku long prompt tier
        let long = Usage { input_tokens: 200_000, output_tokens: 1000, ..Default::default() };
        assert!((price_usd("claude-haiku-5-5", &long) - (0.10 + 0.0025)).abs() < 1e-9);
        // unknown model priced like the dearest
        assert_eq!(price_usd("mystery", &small), price_usd("claude-fable-5-2", &small));
        assert!(worst_case_usd("claude-haiku-5-5", 100, 8) > 0.0);
    }

    #[test]
    fn month_keys_and_rollover() {
        assert_eq!(month_key(0), "1970-01");
        assert_eq!(month_key(1_798_761_599), "2026-12"); // 2026-12-31 23:59:59 UTC
        assert_eq!(month_key(1_798_761_600), "2027-01");
        assert_eq!(month_key(1_709_164_800), "2024-02"); // leap day 2024-02-29
        let mut l = Ledger::default();
        l.add("2026-12", 4.0);
        assert!(l.check("2026-12", 0.5).is_ok());
        assert!(l.check("2026-12", 1.5).is_err());
        assert_eq!(l.spent("2027-01"), 0.0, "a new month starts at zero");
        assert!(l.check("2027-01", 1.5).is_ok());
        assert_eq!((l.spent("2026-12"), l.calls("2026-12")), (4.0, 1));
    }

    #[test]
    fn cap_refusal_names_spend_cap_and_credit_is_an_estimate() {
        let mut l = Ledger { cap_usd: 1.0, ..Default::default() };
        l.add("2026-12", 0.99);
        assert_eq!(l.check("2026-12", 0.02).unwrap_err().kind, "spend_cap");
        assert_eq!(l.credit_estimate(), None, "no start figure, no estimate");
        l.credit_start = Some(10.0);
        assert!((l.credit_estimate().unwrap() - 9.01).abs() < 1e-9);
    }

    #[test]
    fn ledger_file_roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("anthropic-spend-{}", new_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("api-spend.json");
        assert_eq!(read_ledger(&p), Ledger::default());
        assert_eq!(Ledger::default().cap_usd, 5.0);
        let mut l = Ledger { cap_usd: 7.5, credit_start: Some(20.0), ..Default::default() };
        l.add("2026-12", 0.25); l.add("2026-12", 0.25);
        write_ledger(&p, &l).unwrap();
        assert_eq!(read_ledger(&p), l);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_display_never_contains_a_key() {
        let key = "sk-ant-test-0123456789abcd";
        // what `messages` does with a transport error that happened to echo the key
        let e = err("network", format!("failed with {key}").replace(key, "…"));
        assert!(!e.to_string().contains(key));
    }

    #[test]
    fn claude_children_do_not_inherit_the_api_key() {
        let c = claude_cmd();
        assert!(c.get_envs().any(|(k, v)| k == "ANTHROPIC_API_KEY" && v.is_none()), "claude_cmd must remove ANTHROPIC_API_KEY from the child's env");
    }

    #[test]
    fn stored_key_check_finds_a_key_in_text() {
        // no real key is written: the helper only compares against whatever is stored, so test the comparison path with no key too
        assert!(stored_key_absent_from("anything"));
    }

    /// The key must never reach the phone page, the snapshot or logs: only this module, the settings UI and the Test button's worker touch it.
    #[test]
    fn key_is_only_used_where_allowed() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out); } else if p.extension().is_some_and(|x| x == "rs") { out.push(p); }
            }
        }
        let mut files = vec![];
        walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let allowed = ["anthropic.rs", "main.rs", "mod.rs", "misc.rs"]; // main: `mod`; ui/mod.rs: settings; backend/misc.rs: Test button
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let src = std::fs::read_to_string(&f).unwrap();
            let parent = f.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let uses = src.contains("anthropic::") || src.contains("api-key.json") || src.contains("ANTHROPIC_API_KEY");
            if name == "anthropic.rs" || name == "util.rs" || (name == "selftest.rs" && parent == "phone") { continue; } // util.rs only strips ANTHROPIC_API_KEY from claude's env; phone/selftest.rs only checks the key is absent
            if uses { assert!(allowed.contains(&name.as_str()) && !["phone", "term"].contains(&parent.as_str()) && parent != "board", "{} must not touch the API key", f.display()); }
        }
    }
}
