//! What Claude usage would cost on the API (first-party list prices). Pure math, no key: the transcript scanner prices every chat with it,
//! and `anthropic.rs` prices its own calls and the API-credit chats' turns.
use serde_json::Value;

/// USD per million tokens: (input, output, cache read), first-party list prices (platform.claude.com pricing page, 2026-12-21: Opus 5.6 and
/// Sonnet 5.6 cost what their 5.5 did). Cache writes cost 1.25x input (5 min) or 2x (1 hour). Unknown models are priced like the dearest one,
/// so the tally errs high and the cap errs safe.
pub fn per_mtok(model: &str) -> (f64, f64, f64) {
    let m = model.to_ascii_lowercase();
    let has = |s: &str| m.contains(s);
    if has("haiku") { if has("haiku-4") || has("haiku-3") { (1.0, 5.0, 0.10) } else { (0.10, 0.50, 0.01) } }
    else if has("sonnet") { if has("sonnet-5-5") || has("sonnet-5-6") { (2.0, 10.0, 0.10) } else if has("sonnet-5") { (2.0, 10.0, 0.20) } else { (3.0, 15.0, 0.30) } }
    else if has("opus") { if has("opus-5-5") || has("opus-5-6") { (4.0, 20.0, 0.20) } else if has("opus-4-1") || m.starts_with("claude-opus-4-2025") { (15.0, 75.0, 1.50) } else { (5.0, 25.0, 0.50) } }
    else if has("fable-5-1") || has("mythos-5-1") || ((has("fable-5") || has("mythos-5")) && !has("-5-")) { (10.0, 50.0, 1.0) }
    else { (8.0, 40.0, 0.20) } // fable / mythos 5.2 and anything unknown
}

/// What one transcript line's `usage` would cost on the API, in USD: per model, 5-minute and 1-hour cache writes apart, fast mode at 2x,
/// web searches at $10 per 1,000, plus the advisor's calls (`iterations` of type `advisor_message`, with their own model; the line's own
/// counts leave them out). A line without the 5m/1h split prices all its writes as 5-minute ones.
pub fn price_line(model: &str, u: &Value) -> f64 {
    let advisor: f64 = u.get("iterations").and_then(Value::as_array).into_iter().flatten()
        .filter(|it| it.get("type").and_then(Value::as_str) == Some("advisor_message"))
        .map(|it| price_usage(it.get("model").and_then(Value::as_str).unwrap_or(""), it)).sum();
    price_usage(model, u) + advisor
}

/// The new tokens one transcript line stands for: input, output and cache writes, plus the advisor's calls (as `price_line` counts them).
/// Cache reads are left out: every call re-reads the whole context, so summing them counted a fresh 90k-context chat's 12 calls as 1.1M.
pub fn line_tokens(u: &Value) -> u64 {
    let n = |u: &Value| ["input_tokens", "output_tokens", "cache_creation_input_tokens"].iter().map(|k| u.get(*k).and_then(Value::as_u64).unwrap_or(0)).sum::<u64>();
    n(u) + u.get("iterations").and_then(Value::as_array).into_iter().flatten().filter(|it| it.get("type").and_then(Value::as_str) == Some("advisor_message")).map(n).sum::<u64>()
}

/// One call's counts (a line's `usage`, or one of its `iterations`) at `model`'s prices.
fn price_usage(model: &str, u: &Value) -> f64 {
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (inp, out, cr, cw) = (n("input_tokens"), n("output_tokens"), n("cache_read_input_tokens"), n("cache_creation_input_tokens"));
    let w1h = u.pointer("/cache_creation/ephemeral_1h_input_tokens").and_then(Value::as_u64).unwrap_or(0).min(cw);
    let (mut i, mut o, mut r) = per_mtok(model);
    if model.to_ascii_lowercase().contains("haiku-5") && inp + cr + cw > 100_000 { i = 0.50; o = 2.50; r = 0.05; }
    let fast = if u.get("speed").and_then(Value::as_str) == Some("fast") { 2.0 } else { 1.0 };
    let tokens = (inp as f64 * i + out as f64 * o + cr as f64 * r + (cw - w1h) as f64 * i * 1.25 + w1h as f64 * i * 2.0) / 1e6;
    let searches = u.pointer("/server_tool_use/web_search_requests").and_then(Value::as_u64).unwrap_or(0);
    tokens * fast + searches as f64 * 0.01
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn price_of_a_transcript_line() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // Opus 5.5: 1M in $4, 1M out $20, 1M read $0.20, 1M 5-min write $5, 1M 1-hour write $8
        let u = json!({ "input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000, "cache_creation_input_tokens": 2_000_000,
            "cache_creation": { "ephemeral_5m_input_tokens": 1_000_000, "ephemeral_1h_input_tokens": 1_000_000 }, "speed": "standard" });
        assert!(close(price_line("claude-opus-5-5", &u), 4.0 + 20.0 + 0.20 + 5.0 + 8.0));
        let mut fast = u.clone(); fast["speed"] = json!("fast");
        assert!(close(price_line("claude-opus-5-5", &fast), 2.0 * 37.2));
        // no 5m/1h split: all writes priced as 5-minute ones; web searches $0.01 each
        let plain = json!({ "cache_creation_input_tokens": 1_000_000, "server_tool_use": { "web_search_requests": 3 } });
        assert!(close(price_line("claude-sonnet-5-5", &plain), 2.5 + 0.03));
        // older models keep their own prices
        let out = json!({ "output_tokens": 1_000_000 });
        for (m, want) in [("claude-opus-4-8", 25.0), ("claude-opus-4-1-20250805", 75.0), ("claude-haiku-4-5", 5.0), ("claude-fable-5-1", 50.0), ("claude-fable-5", 50.0), ("claude-fable-5-2", 40.0), ("claude-sonnet-4-6", 15.0), ("claude-sonnet-5", 10.0)] {
            assert!(close(price_line(m, &out), want), "{m}");
        }
        // Opus 5.6 / Sonnet 5.6 (2026-12-21): the 5.5 prices, cache reads included (Sonnet 5's are 0.20)
        let read = json!({ "cache_read_input_tokens": 1_000_000 });
        for (m, out_want, read_want) in [("claude-opus-5-6", 20.0, 0.20), ("claude-sonnet-5-6", 10.0, 0.10), ("claude-opus-5-6[1m]", 20.0, 0.20)] {
            assert!(close(price_line(m, &out), out_want) && close(price_line(m, &read), read_want), "{m}");
        }
        assert_eq!(price_line("<synthetic>", &json!({})), 0.0);
        // the advisor's calls ride in `iterations` at their own model's prices; the executor's own iterations are already in the line's counts
        let adv = json!({ "output_tokens": 1_000_000, "iterations": [ { "output_tokens": 1_000_000, "type": "message" },
            { "input_tokens": 1_000_000, "output_tokens": 1_000_000, "type": "advisor_message", "model": "claude-fable-5-2" } ] });
        assert!(close(price_line("claude-opus-5-5", &adv), 20.0 + 8.0 + 40.0));
        assert_eq!(line_tokens(&adv), 3_000_000, "the line's own counts plus the advisor's, not the executor's iterations again");
        assert_eq!(line_tokens(&json!({ "input_tokens": 1, "output_tokens": 2, "cache_read_input_tokens": 3, "cache_creation_input_tokens": 4 })), 7, "cache reads left out");
        // anthropic.rs's stream-json fixture: Claude Code's own total_cost_usd for these counts on Haiku 5.5
        let h = json!({ "input_tokens": 2, "output_tokens": 4, "cache_read_input_tokens": 51766, "cache_creation_input_tokens": 7254 });
        assert!((price_line("claude-haiku-5-5", &h) - 0.00142661).abs() < 1e-9, "{}", price_line("claude-haiku-5-5", &h));
    }
}
