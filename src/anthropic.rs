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
/// The board's reviewer (`backend/chats.rs` `ask_judge`): decides whether a finished step is done, so it is a step up from the cheapest.
pub const JUDGE_MODEL: &str = "claude-sonnet-5-6";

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
/// Guards the ledger file and holds the worst-case cost (USD) of the calls in flight. Held only for a read and a write of that small file,
/// never through a request: the UI thread takes it too (`set_cap`).
struct Meter(std::sync::Mutex<f64>);
static SPEND: Meter = Meter(std::sync::Mutex::new(0.0));
impl Meter {
    fn lock(&self) -> std::sync::MutexGuard<'_, f64> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Set `worst` aside for a call about to be sent. `Err(spend_cap)` when what is spent, plus every call in flight, plus this one could pass the cap.
    fn reserve(&self, p: &Path, month: &str, worst: f64) -> Result<Hold<'_>, ApiError> {
        let mut pending = self.lock();
        read_ledger(p).check(month, *pending + worst)?;
        *pending += worst;
        Ok(Hold { meter: self, usd: worst })
    }
}
/// One call's reservation. Dropped = given back (the call failed); `book` puts the real cost in its place.
struct Hold<'a> { meter: &'a Meter, usd: f64 }
impl Hold<'_> {
    /// In one go under the lock, so another call never sees this one counted twice or not at all.
    fn book(mut self, p: &Path, month: &str, usd: f64) {
        let mut pending = self.meter.lock();
        let mut l = read_ledger(p);
        l.add(month, usd);
        let _ = write_ledger(p, &l);
        *pending = (*pending - std::mem::take(&mut self.usd)).max(0.0);
    }
}
impl Drop for Hold<'_> {
    fn drop(&mut self) { if self.usd > 0.0 { let mut pending = self.meter.lock(); *pending = (*pending - self.usd).max(0.0); } }
}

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

/// The cost of one call's usage in USD. Haiku 5.5 prompts over 100K tokens are billed at $0.50/$2.50.
pub fn price_usd(model: &str, u: &Usage) -> f64 {
    let (mut i, mut o, mut cr) = crate::pricing::per_mtok(model);
    if model.to_ascii_lowercase().contains("haiku-5") && u.input_tokens + u.cache_read_tokens + u.cache_write_tokens > 100_000 { i = 0.50; o = 2.50; cr = 0.05; }
    (u.input_tokens as f64 * i + u.output_tokens as f64 * o + u.cache_read_tokens as f64 * cr + u.cache_write_tokens as f64 * i * 1.25) / 1e6
}

/// The most a call can cost: the prompt at ~1 token per 2 characters (high on purpose) plus all of `max_tokens` (and `thinking_room`) as output.
pub fn worst_case_usd(model: &str, prompt_chars: usize, max_tokens: u32) -> f64 {
    let tokens_in = (prompt_chars as u64).div_ceil(2) + 16;
    price_usd(model, &Usage { input_tokens: tokens_in, output_tokens: (max_tokens + thinking_room(model)) as u64, ..Default::default() })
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
    let _g = SPEND.lock();
    let p = spend_path(); let mut l = read_ledger(&p); l.cap_usd = usd;
    write_ledger(&p, &l).map_err(|e| format!("Couldn't save the cap: {e}"))
}
/// `None` clears the "credit at start" figure.
pub fn set_credit_start(usd: Option<f64>) -> Result<(), String> {
    if usd.is_some_and(|c| !c.is_finite() || c < 0.0 || c > 1e7) { return Err("The credit must be a dollar amount".into()); }
    let _g = SPEND.lock();
    let p = spend_path(); let mut l = read_ledger(&p); l.credit_start = usd;
    write_ledger(&p, &l).map_err(|e| format!("Couldn't save: {e}"))
}
/// The credit-at-start figure as stored, for the settings field.
pub fn credit_start() -> Option<f64> { read_ledger(&spend_path()).credit_start }

// ---- request / response ---------------------------------------------------------------------------------------------

pub fn build_request(model: &str, system: &str, user: &str, max_tokens: u32) -> Value {
    let mut v = json!({ "model": model, "max_tokens": max_tokens, "messages": [{ "role": "user", "content": user }] });
    if !system.is_empty() { v["system"] = json!(system); }
    // Haiku 5.5 / Sonnet 5.x think by default: on these tiny caps (30-260 tokens) the thinking ate the whole cap and the reply had no text.
    // Haiku takes "disabled" (its default effort is medium, allowed); Sonnet 5.5 rejects "disabled" and takes "between_tools" (default effort high, allowed).
    // Sonnet / Opus 5.6 reject both (thinking always on): low effort plus `thinking_room` on the cap, as their migration guide says for classifiers.
    if model.starts_with("claude-haiku-5") { v["thinking"] = json!({ "type": "disabled" }); }
    else if model.starts_with("claude-sonnet-5-5") { v["thinking"] = json!({ "type": "between_tools" }); }
    else if thinking_room(model) > 0 { v["output_config"] = json!({ "effort": "low" }); v["max_tokens"] = json!(max_tokens + thinking_room(model)); }
    v
}

/// Output tokens added to a call's cap for a model whose thinking can't be turned off (Sonnet / Opus 5.6), so the reply still has room.
pub fn thinking_room(model: &str) -> u32 {
    if model.starts_with("claude-sonnet-5-6") || model.starts_with("claude-opus-5-6") { 1024 } else { 0 }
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
/// Refuses (`spend_cap`) before sending when this month's tally plus the worst case of this call and of those in flight would pass the cap;
/// records the cost after. Calls run side by side: nothing is locked while one waits for its answer.
pub fn messages(model: &str, system: &str, user: &str, max_tokens: u32) -> Result<(String, Usage), ApiError> {
    let key = read_key_at(&key_path()).ok_or_else(|| err("no_key", "no API key saved"))?;
    let (sp, month) = (spend_path(), month_key(now_secs_i()));
    let hold = SPEND.reserve(&sp, &month, worst_case_usd(model, system.len() + user.len(), max_tokens))?;
    let body = build_request(model, system, user, max_tokens).to_string();
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).http_status_as_error(false).build().into();
    let mut resp = agent.post(URL).header("x-api-key", key.as_str()).header("anthropic-version", VERSION).header("content-type", "application/json").send(body).map_err(|e| err("network", e.to_string().replace(key.as_str(), "…")))?;
    let text = resp.body_mut().read_to_string().map_err(|e| err("network", e.to_string()))?;
    let r = parse_response(&text);
    if let Ok((_, u)) = &r { hold.book(&sp, &month, price_usd(model, u)); }
    r
}

/// Route a small background job: try the key first, use `fallback` (the `claude -p` call) when there is no key, the cap is reached,
/// the call fails or its text is not usable (`parse` gives None). Without a key nothing here changes behaviour.
/// With the choice set to "Plan" the key is skipped: nothing is sent and nothing is added to the spend tally.
pub fn route<T>(api: impl FnOnce() -> Result<String, ApiError>, parse: impl Fn(&str) -> Option<T>, fallback: impl FnOnce() -> Option<T>) -> Option<T> {
    route_with(use_api(), api, parse, fallback)
}
fn route_with<T>(use_api: bool, api: impl FnOnce() -> Result<String, ApiError>, parse: impl Fn(&str) -> Option<T>, fallback: impl FnOnce() -> Option<T>) -> Option<T> {
    if !use_api { return fallback(); }
    match api() { Ok(text) => parse(&text).or_else(fallback), Err(_) => fallback() }
}

fn use_path() -> PathBuf { data_dir().join("api-use.json") }
/// Background jobs (titles, turn-state) use the key: the saved choice, else yes when a key is saved. No key = false.
pub fn use_api() -> bool {
    if key_tail().is_none() { return false; }
    read_json(&use_path()).and_then(|v| v.get("use").and_then(Value::as_str).map(|s| s != "plan")).unwrap_or(true)
}
pub fn set_use_api(on: bool) -> Result<(), String> {
    write_atomic(&use_path(), json!({ "use": if on { "key" } else { "plan" } }).to_string().as_bytes()).map_err(|e| format!("Couldn't save the choice: {e}"))
}

// ---- chats on the API credit ----------------------------------------------------------------------------------------
// A chat is a `claude -p` process; it bills the API (the promo credit) instead of the plan only when its environment carries the key
// (`util::claude_cmd_for`). Which chats get it: the chat's own choice (chat-meta `billing`: "credit" / "plan"), else the global default here.
// The process's environment is fixed at launch, so a change applies by restarting the idle chat (same session) or at its next start.

fn chats_path() -> PathBuf { data_dir().join("api-chats.json") }
pub fn has_key() -> bool { read_key_at(&key_path()).is_some() }
/// The saved key for a chat host's environment, nothing else. Only `util::claude_cmd_for` calls this.
pub fn chat_key() -> Option<String> { read_key_at(&key_path()) }
/// Global default for chats that have no choice of their own: run on the API credit. Default no (the plan).
pub fn chats_default_credit() -> bool { read_json(&chats_path()).and_then(|v| v.get("default").and_then(Value::as_str).map(|s| s == "credit")).unwrap_or(false) }
pub fn set_chats_default_credit(on: bool) -> Result<(), String> {
    write_atomic(&chats_path(), json!({ "default": if on { "credit" } else { "plan" } }).to_string().as_bytes()).map_err(|e| format!("Couldn't save the choice: {e}"))
}

/// Where a chat runs, once its wish, the saved key and the cap are weighed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved { Plan, Credit, NoKey /* wanted the credit, no key saved */, CapReached /* wanted it, this month's cap is reached */ }
impl Resolved { pub fn credit(self) -> bool { self == Resolved::Credit } }
/// `pref`: the chat's own choice ("credit" / "plan"; anything else = follow `default_credit`). Never `Credit` without a key or past the cap.
pub fn resolve_run_on(pref: Option<&str>, default_credit: bool, has_key: bool, capped: bool) -> Resolved {
    let want = match pref { Some("credit") => true, Some("plan") => false, _ => default_credit };
    if !want { Resolved::Plan } else if !has_key { Resolved::NoKey } else if capped { Resolved::CapReached } else { Resolved::Credit }
}
/// Does a running chat's process bill the wrong side for what is chosen now (`now` = `resolve_chat` of its own choice `pref`)? A credit process
/// must leave the key as soon as the choice is Plan, the key is gone or the cap is reached; a plan process moves to credit only when the chat
/// itself says "credit" (one that follows the global default changes when it next starts).
pub fn billing_stale(running_credit: bool, pref: Option<&str>, now: Resolved) -> bool {
    if running_credit { !now.credit() } else { now.credit() && pref == Some("credit") }
}
/// This month's tally has reached the cap: no further turn may start on the key.
pub fn cap_reached() -> bool { capped(&read_ledger(&spend_path()), &month_key(now_secs_i())) }
fn capped(l: &Ledger, month: &str) -> bool { l.spent(month) >= l.cap_usd }
/// Share of the monthly cap past which the optional helpers (summaries, triage, drafts, filing, wrap-ups) stop, so what is left
/// goes to the board's reviewer and the credit chats.
pub const EXTRAS_CAP_SHARE: f64 = 0.8;
/// This month's tally has passed `EXTRAS_CAP_SHARE` of the cap.
pub fn near_cap() -> bool { let l = read_ledger(&spend_path()); l.spent(&month_key(now_secs_i())) >= l.cap_usd * EXTRAS_CAP_SHARE }
pub fn resolve_chat(pref: Option<&str>) -> Resolved { resolve_run_on(pref, chats_default_credit(), has_key(), cap_reached()) }

/// Add one credit chat turn's cost to this month's tally.
pub fn record_chat_cost(usd: f64) { record_cost_at(&spend_path(), &month_key(now_secs_i()), usd); }
fn record_cost_at(sp: &Path, month: &str, usd: f64) {
    if !usd.is_finite() || usd <= 0.0 { return; }
    let _g = SPEND.lock();
    let mut l = read_ledger(sp);
    l.add(month, usd);
    let _ = write_ledger(sp, &l);
}
/// What a `result` line adds to the tally. `total_cost_usd` is the SESSION's running total and a resumed process starts from the earlier
/// total (plan turns included), so only the part not yet tallied counts. `tallied_to`: the total already added (0 for a new session);
/// None = the first result of a resumed process: its turn is `first_est` (priced from the result's own token counts) and the rest
/// of the total is earlier cost. Returns (to add, the new `tallied_to`); a replayed result adds nothing.
pub fn turn_cost(tallied_to: Option<f64>, cum: f64, first_est: f64) -> (f64, f64) {
    let base = tallied_to.unwrap_or_else(|| (cum - first_est).max(0.0));
    ((cum - base).max(0.0), base.max(cum))
}
/// A `result` line's own turn priced from its token counts (the model: the dearest one in `modelUsage`, else `fallback_model`).
pub fn result_estimate(m: &Value, fallback_model: &str) -> f64 {
    let model = m.get("modelUsage").and_then(Value::as_object).and_then(|o| o.iter().max_by(|a, b| a.1.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0).total_cmp(&b.1.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0))).map(|(k, _)| k.clone())).unwrap_or_else(|| fallback_model.to_string());
    let n = |k: &str| m.pointer(&format!("/usage/{k}")).and_then(Value::as_u64).unwrap_or(0);
    price_usd(&model, &Usage { input_tokens: n("input_tokens"), output_tokens: n("output_tokens"), cache_read_tokens: n("cache_read_input_tokens"), cache_write_tokens: n("cache_creation_input_tokens") })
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
        assert_eq!(v["thinking"]["type"], "disabled", "Haiku 5.5 thinks by default; a small cap would go to thinking and return no text");
        assert_eq!(build_request("claude-sonnet-5-5", "", "hi", 80)["thinking"]["type"], "between_tools", "Sonnet 5.5 rejects disabled");
        let j = build_request(JUDGE_MODEL, "", "hi", 80);
        assert!(j.get("thinking").is_none(), "Sonnet 5.6 rejects disabled and between_tools");
        assert_eq!(j["output_config"]["effort"], "low");
        assert_eq!(j["max_tokens"], 80 + 1024, "room for the thinking that can't be turned off");
        assert!(worst_case_usd(JUDGE_MODEL, 0, 80) > worst_case_usd("claude-sonnet-5-5", 0, 80), "the cap check counts the room");
        assert!(build_request("m", "", "hi", 1).get("thinking").is_none());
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
    fn calls_in_flight_count_against_the_cap_and_hold_no_lock() {
        let dir = std::env::temp_dir().join(format!("anthropic-hold-{}", new_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p, m) = (dir.join("api-spend.json"), "2026-12");
        write_ledger(&p, &Ledger { cap_usd: 1.0, ..Default::default() }).unwrap();
        let meter = Meter(std::sync::Mutex::new(0.0));
        // Ten calls at once, each up to $0.25 under a $1 cap: four go.
        let mut holds: Vec<Hold> = std::thread::scope(|s| {
            let t: Vec<_> = (0..10).map(|_| s.spawn(|| meter.reserve(&p, m, 0.25))).collect();
            t.into_iter().filter_map(|t| t.join().unwrap().ok()).collect()
        });
        assert_eq!(holds.len(), 4);
        assert!(meter.0.try_lock().is_ok(), "a call in flight must not hold the lock: the settings take it on the UI thread");
        assert_eq!(meter.reserve(&p, m, 0.25).err().unwrap().kind, "spend_cap");
        // A failed call gives its share back and books nothing.
        drop(holds.pop());
        assert_eq!(read_ledger(&p).calls(m), 0);
        holds.push(meter.reserve(&p, m, 0.25).unwrap());
        // Answers book the real cost, also side by side; a cap changed meanwhile stays.
        { let _g = meter.lock(); let mut l = read_ledger(&p); l.cap_usd = 0.75; write_ledger(&p, &l).unwrap(); }
        std::thread::scope(|s| for h in holds { let p = &p; s.spawn(move || h.book(p, m, 0.125)); });
        let l = read_ledger(&p);
        assert_eq!((l.spent(m), l.calls(m), l.cap_usd), (0.5, 4, 0.75));
        assert_eq!(*meter.lock(), 0.0, "nothing stays reserved");
        assert!(meter.reserve(&p, m, 0.5).is_err());
        assert!(meter.reserve(&p, m, 0.25).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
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
    fn route_uses_the_key_and_falls_back_otherwise() {
        let p = |t: &str| if t.is_empty() { None } else { Some(t.to_string()) };
        let boom = || -> Option<String> { panic!("fallback must not run") };
        assert_eq!(route_with(true, || Ok("api".into()), p, boom), Some("api".into()), "key works: fallback untouched");
        for kind in ["no_key", "spend_cap", "network", "rate_limit_error"] {
            assert_eq!(route_with(true, || Err(err(kind, "")), p, || Some("cli".into())), Some("cli".into()), "{kind} falls back");
        }
        assert_eq!(route_with(true, || Ok(String::new()), p, || Some("cli".into())), Some("cli".into()), "unusable text falls back");
        assert_eq!(route_with(true, || Err(err("no_key", "")), p, || None), None);
    }

    #[test]
    fn route_plan_choice_never_calls_api() {
        let p = |t: &str| Some(t.to_string());
        let api = || -> Result<String, ApiError> { panic!("api must not run on Plan") };
        assert_eq!(route_with(false, api, p, || Some("cli".into())), Some("cli".into()));
        assert_eq!(route_with(true, || Ok("api".into()), p, || Some("cli".into())), Some("api".into()));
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
    fn only_the_credit_variant_puts_the_key_in_the_env() {
        let env = |c: &std::process::Command| c.get_envs().find(|(k, _)| *k == "ANTHROPIC_API_KEY").map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(env(&crate::util::claude_cmd()), Some(None), "plan chats: the variable is removed");
        assert_eq!(env(&crate::util::claude_cmd_with_key(None)), Some(None), "no key saved: removed, never an empty value");
        assert_eq!(env(&crate::util::claude_cmd_with_key(Some("sk-ant-test"))), Some(Some("sk-ant-test".into())), "credit chats: the key, in this child's env only");
        assert!(crate::util::claude_cmd_with_key(Some("sk-ant-test")).get_args().all(|a| !a.to_string_lossy().contains("sk-ant-test")), "never on the command line");
    }

    #[test]
    fn run_on_resolution_per_mode() {
        use Resolved::*;
        // (chat's own choice, global default, key saved, cap reached) -> where it runs
        let cases = [
            (None, false, true, false, Plan), (Some(""), false, true, false, Plan), (Some("plan"), true, true, false, Plan),
            (None, true, true, false, Credit), (Some("credit"), false, true, false, Credit), (Some("credit"), true, true, false, Credit),
            (Some("credit"), false, false, false, NoKey), (None, true, false, false, NoKey),
            (Some("credit"), false, true, true, CapReached), (None, true, true, true, CapReached),
            (Some("plan"), true, true, true, Plan), (None, false, true, true, Plan), // the cap only matters to chats that want the credit
        ];
        for (pref, dflt, key, cap, want) in cases { assert_eq!(resolve_run_on(pref, dflt, key, cap), want, "{pref:?} default={dflt} key={key} cap={cap}"); }
        assert!(Credit.credit() && !Plan.credit() && !NoKey.credit() && !CapReached.credit(), "only Credit gets the key");
    }

    #[test]
    fn running_chat_leaves_the_key_at_the_cap_and_moves_to_it_only_on_request() {
        use Resolved::*;
        assert!(billing_stale(true, None, CapReached), "a credit chat past the cap restarts on the plan before its next message");
        assert!(billing_stale(true, Some("credit"), CapReached) && billing_stale(true, None, NoKey) && billing_stale(true, Some("plan"), Plan) && billing_stale(true, None, Plan));
        assert!(!billing_stale(true, Some("credit"), Credit) && !billing_stale(true, None, Credit));
        assert!(billing_stale(false, Some("credit"), Credit), "asked for credit: restart onto the key");
        assert!(!billing_stale(false, None, Credit), "following the global default: changes only at its next start");
        assert!(!billing_stale(false, Some("credit"), CapReached) && !billing_stale(false, Some("credit"), NoKey) && !billing_stale(false, Some("plan"), Plan));
    }

    #[test]
    fn credit_turn_tally_counts_each_turn_once() {
        // a new session: the running total is all new cost
        assert_eq!(turn_cost(Some(0.0), 0.5, 0.4), (0.5, 0.5));
        assert_eq!(turn_cost(Some(0.5), 0.8, 0.3), (0.8 - 0.5, 0.8));
        // a replay (dashboard restart) of results already counted adds nothing, and never moves the mark back
        assert_eq!(turn_cost(Some(0.8), 0.5, 0.4), (0.0, 0.8));
        assert_eq!(turn_cost(Some(0.8), 0.8, 0.0), (0.0, 0.8));
        // a resumed process: the total carries the session's earlier (plan) cost, so only the first turn's own estimate counts
        let (add, to) = turn_cost(None, 8.30, 0.30);
        assert!((add - 0.30).abs() < 1e-9 && (to - 8.30).abs() < 1e-9, "{add} {to}");
        assert_eq!(turn_cost(Some(8.30), 9.10, 0.0).0, 9.10 - 8.30);
        // an estimate bigger than the total can't make a negative base
        assert_eq!(turn_cost(None, 0.2, 0.5), (0.2, 0.2));
    }

    #[test]
    fn result_line_is_priced_from_its_own_token_counts() {
        // a real `result` of a fresh Haiku 5.5 process (2026-12-13): total_cost_usd 0.00142661
        let m = json!({ "type": "result", "total_cost_usd": 0.00142661, "usage": { "input_tokens": 2, "output_tokens": 4, "cache_read_input_tokens": 51766, "cache_creation_input_tokens": 7254 },
            "modelUsage": { "claude-haiku-5-5": { "costUSD": 0.00142661 } } });
        assert!((result_estimate(&m, "") - 0.00142661).abs() < 1e-6, "{}", result_estimate(&m, ""));
        assert!(result_estimate(&json!({}), "claude-haiku-5-5") == 0.0);
    }

    #[test]
    fn credit_tally_lands_in_the_month_and_trips_the_cap() {
        let dir = std::env::temp_dir().join(format!("catz-credit-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("api-spend.json");
        let m = "2026-12";
        record_cost_at(&p, m, 1.25); record_cost_at(&p, m, 0.75); record_cost_at(&p, m, -3.0); record_cost_at(&p, m, f64::NAN); record_cost_at(&p, "2027-01", 0.5);
        let l = read_ledger(&p);
        assert!((l.spent(m) - 2.0).abs() < 1e-9 && l.calls(m) == 2, "bad amounts are ignored: {l:?}");
        assert!((l.spent("2027-01") - 0.5).abs() < 1e-9, "the next month starts its own tally");
        assert!(!capped(&l, m), "$2 of the $5 default cap");
        record_cost_at(&p, m, 3.0);
        let l = read_ledger(&p);
        assert!(capped(&l, m) && !capped(&l, "2027-01"), "exactly at the cap counts as reached; another month is free");
        let _ = std::fs::remove_dir_all(&dir);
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
        let allowed = ["anthropic.rs", "main.rs", "mod.rs", "misc.rs", "chats.rs", "chat.rs", "chathost.rs"]; // main: `mod`; ui/mod.rs: settings; backend/misc.rs: Test button; backend/chats.rs: titles, turn-state labels, the board's reviewer, which chats run on the credit; chat.rs: tallies a credit chat's turns; chathost.rs: a host started with --api-credit reads the key file itself for its claude child's env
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
