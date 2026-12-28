// `--phone-selftest`: route checks against a server on 127.0.0.1.
use super::*;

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
    let t = SERVING.lock().unwrap().clone().unwrap_or_default();
    let mut ok = true;
    let mut check = |name: &str, cond: bool, info: String| { println!("{} {name} {info}", if cond { "ok  " } else { "FAIL" }); ok &= cond; };
    let (st, body) = get(&format!("/?t={t}"));
    check("page", st.contains("200") && body.contains("<html"), st);
    let (st, _) = get("/?t=wrongtoken0000000");
    check("bad token refused", st.contains("403"), st);
    let (st, _) = get("/api/state");
    check("no token refused", st.contains("403"), st);
    // The first snapshot can take longer than the 5 s above (many projects, cold caches): poll until it is ready, up to a minute.
    let until = Instant::now() + Duration::from_secs(60);
    let (st, body) = loop {
        let (st, body) = get(&format!("/api/state?t={t}"));
        let ready = serde_json::from_str::<Value>(&body).is_ok_and(|v| v["ready"] == true);
        if ready || !st.contains("200") || Instant::now() >= until { break (st, body); }
        std::thread::sleep(Duration::from_millis(500));
    };
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let n = v["sessions"].as_array().map_or(0, |a| a.len());
    check("state", st.contains("200") && v["ready"] == true, format!("{st} · {n} sessions"));
    check("state never carries the API key", crate::anthropic::stored_key_absent_from(&body), String::new());
    check("state has each chat's status and wait, and each project's git slot", v["sessions"].as_array().is_none_or(|a| a.iter().all(|s| s["status"].is_string() && s.get("wait").is_some() && s["credit"].is_boolean())) && v["projects"].as_array().is_none_or(|a| a.iter().all(|p| p.get("git").is_some() && p["git"].get("files").is_none())), String::new());
    check("state has links/topics/plans/console", v["links"].is_array() && v["topics"].is_object() && v["plans"].is_object() && v["console"].is_object(), String::new());
    let (st, _) = get(&format!("/api/feed?t={t}&id=..%2F..%2Fsecret"));
    check("bad id refused", st.contains("404"), st);
    if let Some(id) = v["sessions"].as_array().and_then(|a| a.iter().find(|s| s["live"] == true).or(a.first())).and_then(|s| s["id"].as_str()) {
        let (st, body) = get(&format!("/api/feed?t={t}&id={id}"));
        let f: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let items = f["items"].as_array().map_or(0, |a| a.len());
        check("feed", st.contains("200") && f["key"].is_string(), format!("{st} · {items} items · {}", f["head"]["name"]));
        check("feed head has the Activity facts, status and subagents", f["head"]["facts"].as_array().is_some_and(|a| a.iter().any(|x| x[0] == "Status")) && f["head"]["status"].is_string() && f["head"]["subagents"].is_array(), String::new());
        let (st, body) = get(&format!("/api/code?t={t}&id={id}"));
        let c: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        check("code tab lists files and the picked file's edits", st.contains("200") && c["files"].is_array() && c["edits"].is_array() && c["key"].is_string(), format!("{st} · {} files", c["files"].as_array().map_or(0, |a| a.len())));
        if let Some(p) = c["files"].as_array().and_then(|a| a.last()).and_then(|f| f["path"].as_str()) {
            let enc: String = p.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            let (_, body) = get(&format!("/api/code?t={t}&id={id}&file={enc}"));
            let c2: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            check("code tab answers with the file asked for", c2["file"].as_str() == Some(p), format!("{p} -> {}", c2["file"]));
        }
        let (st, _) = get(&format!("/api/code?t={t}&id=..%2Fnope"));
        check("code for unknown chat refused", st.contains("404"), st);
        let (st, _) = get(&format!("/api/code?t=wrongtoken0000000&id={id}"));
        check("code without token refused", st.contains("403"), st);
        check("feed never carries the API key",crate::anthropic::stored_key_absent_from(&body), String::new());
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
    // Uploads: own bigger cap, key needed, nothing saved in a no-tokens run, and a send can only name files in the uploads folder.
    let (st, _) = post("/api/upload", None, j, r#"{"name":"a.txt","data":"aGk="}"#, None);
    check("upload without key refused", st.contains("403"), st);
    let (st, _) = post("/api/upload", Some(&t), j, "{}", Some(40 * 1024 * 1024));
    check("oversized upload refused", st.contains("413"), st);
    let (st, e) = post("/api/upload", Some(&t), j, r#"{"name":"a.txt","data":"aGk="}"#, None);
    check("upload refused in a no-tokens run", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
    for f in [r#""../phone.json""#, r#""..\\phone.json""#, r#""nope-file.png""#, "5"] {
        let (st, e) = post("/api/send", Some(&t), j, &format!(r#"{{"text":"hi","files":[{f}],"project":"C:\\Windows"}}"#), None);
        check(&format!("send with file {f} refused"), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("gone")), format!("{st} · {}", e["error"]));
    }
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
    for route in ["/api/delete", "/api/cleardone", "/api/effort", "/api/stopall", "/api/area", "/api/topic", "/api/link", "/api/plan", "/api/alerts"] {
        let (st, _) = post(route, None, j, "{}", None);
        check(&format!("{route} without key refused"), st.contains("403"), st);
    }
    for (route, body) in [("/api/delete", r#"{"id":"nope"}"#), ("/api/cleardone", r#"{"ids":["nope"]}"#), ("/api/effort", r#"{"id":"nope","effort":"high"}"#), ("/api/stopall", "{}")] {
        let (st, e) = post(route, Some(&t), j, body, None);
        check(&format!("{route} refused in a no-tokens run"), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("no-tokens")), format!("{st} · {}", e["error"]));
    }
    for (route, body) in [("/api/area", r#"{"id":"nope","project":"C:\\Windows","area":""}"#), ("/api/link", r#"{"a":"nope","b":"nope2","on":true}"#)] {
        let (st, _) = post(route, Some(&t), j, body, None);
        check(&format!("{route} for unknown chat refused"), st.contains("404"), st);
    }
    for (route, body) in [("/api/topic", r#"{"project":"C:\\Windows","op":"add","path":"X"}"#), ("/api/plan", r#"{"project":"C:\\Windows","area":"","op":"add","title":"x"}"#),
        ("/api/board", r#"{"project":"C:\\Windows","op":"run"}"#), ("/api/board", r#"{"project":"C:\\Windows","op":"plan","goal":"x"}"#), ("/api/board", r#"{"project":"C:\\Windows","op":"stopcheck"}"#)] {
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
            ("/api/board", json!({ "project": p["path"], "op": "plan", "goal": "selftest" })), ("/api/board", json!({ "project": p["path"], "op": "stopcheck" }))] {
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
    check("history splits by project and model", ["hour", "h24", "d7", "d30", "m12"].iter().all(|r| ["out", "all"].iter().all(|k| hv["split"]["by"][*r][*k]["project"].is_array() && hv["split"]["by"][*r][*k]["model"].is_array())), String::new());
    check("state has efforts and per-chat project path", v["efforts"].is_array() && v["sessions"].as_array().is_none_or(|a| a.iter().all(|s| s.get("ppath").is_some() && s.get("ask").is_some())), String::new());
    let (st, _) = get("/manifest.json");
    check("manifest is public", st.contains("200"), st);
    check("state has usage and boards", v["usage"].is_object() && v["boards"].is_array(), String::new());
    // Steps carry the ref as written in BOARD.md ("7.2") and a "Feature k/n" label; posts take that ref and map it back to the step.
    let steps = |bd: &Value| bd["stages"].as_array().map(|a| a.iter().flat_map(|st| st["steps"].as_array().cloned().unwrap_or_default()).collect::<Vec<_>>()).unwrap_or_default();
    let all: Vec<(Value, Value)> = v["boards"].as_array().map(|a| a.iter().flat_map(|bd| steps(bd).into_iter().map(|s| (bd.clone(), s)).collect::<Vec<_>>()).collect()).unwrap_or_default();
    check("board steps have ref and label", all.iter().all(|(_, s)| s["ref"].is_string() && s["label"].is_string() && s["needRefs"].is_array()), format!("{} steps", all.len()));
    // Every step stands in exactly one of the PC's four columns and has a card.
    let placed = |bd: &Value, s: &Value| bd["view"]["cols"].as_array().is_some_and(|c| c.len() == 4 && c.iter().flat_map(|c| c.as_array().cloned().unwrap_or_default()).filter(|x| *x == s["id"]).count() == 1);
    check("board steps are in one of the four columns", all.iter().all(|(bd, s)| !bd["bad"].is_null() || (placed(bd, s) && bd["view"]["cards"][s["id"].to_string()]["sect"].is_string())), format!("{} steps", all.len()));
    check("boards list the chats at work without a step", v["boards"].as_array().is_some_and(|a| a.iter().all(|bd| bd["view"]["chats"].is_array())), String::new());
    check("state has the Home lists", ["work", "wait", "pick", "ready", "git"].iter().all(|k| v["home"][*k].is_array()), String::new());
    if let Some((bd, s)) = all.iter().find(|(bd, s)| bd["bad"].is_null() && s["ref"].as_str().is_some_and(|r| r.contains('.'))).or(all.iter().find(|(bd, _)| bd["bad"].is_null())) {
        // A bogus status stops the request right after the step lookup: "Unknown status" proves the ref found the step, and nothing changes.
        let (st, e) = post("/api/board", Some(&t), j, &json!({ "project": bd["path"], "op": "set", "step": s["ref"], "status": "bogus" }).to_string(), None);
        check(&format!("board post takes the written ref {}", s["ref"]), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("Unknown status")), format!("{st} · {}", e["error"]));
        let (st, e) = post("/api/board", Some(&t), j, &json!({ "project": bd["path"], "op": "set", "step": "999.999", "status": "bogus" }).to_string(), None);
        check("board post with an unknown ref refused", st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("isn't on the board")), format!("{st} · {}", e["error"]));
    }
    // A step held for the user's word is read and started on the PC (a no-tokens run would refuse the start anyway, with other words).
    if let Some((bd, s)) = all.iter().find(|(bd, s)| bd["bad"].is_null() && s["needsOk"] == true) {
        let (st, e) = post("/api/board", Some(&t), j, &json!({ "project": bd["path"], "op": "start", "step": s["ref"] }).to_string(), None);
        check(&format!("starting held step {} refused", s["ref"]), st.contains("400") && e["error"].as_str().is_some_and(|m| m.contains("needs your OK")), format!("{st} · {}", e["error"]));
    }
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
        let r = b2.phone_send(None, "Use the Write tool to create a file named phone-test.txt in the current folder containing the word hi. Then reply with just the word done.", vec![],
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
    println!("tailscale link would be: {}", tailscale_url(PORT, "<key>").unwrap_or_else(|| "(tailscale off)".into()));
    // PHONE_HOLD=<secs>: keep serving on 127.0.0.1 afterwards so the page can be looked at in a browser.
    if let Some(secs) = std::env::var("PHONE_HOLD").ok().and_then(|v| v.parse::<u64>().ok()) {
        // CATZ_DEMO_STUCK=1|git: with the note that the boards stand still.
        if let Ok(v) = std::env::var("CATZ_DEMO_STUCK") { b2.demo_stuck(v == "git"); }
        // CATZ_DEMO_BOARD=<name>: made-up projects, the first with that demo board (`board-merge`, ...).
        if let Ok(v) = std::env::var("CATZ_DEMO_BOARD") { let _ = DEMO_BOARD.set(v); }
        println!("serving http://127.0.0.1:{port}/?t={t} for {secs}s");
        std::thread::sleep(Duration::from_secs(secs.min(600)));
    }
    ok
}
