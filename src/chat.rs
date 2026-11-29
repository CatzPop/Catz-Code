// Dashboard chats: `claude -p --input-format stream-json` processes we keep stdin open to.
// Permission prompts arrive as `control_request` lines and are answered from the UI.
use crate::usage::save_stream_limits;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Pending {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    pub input: Value,
    pub description: Option<String>,
    pub suggestions: Option<Value>,
}

pub struct Chat {
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    pub alive: bool,
    pub busy: bool,
    pub draft: String,
    pub pending: Vec<Pending>,
    pub queue: VecDeque<Value>,
    pub started_at: f64,
    pub permission_mode: String,
    pub model: Option<String>,
    /// Extra folders Claude can use besides `cwd` (`--add-dir`, fixed for the life of the process).
    pub add_dirs: Vec<String>,
    pub error: Option<String>,
    /// Request ids of our `set_model` calls still waiting for an answer.
    model_reqs: Vec<String>,
    stderr: String,
    stopping: bool,
    stdin: Option<ChildStdin>,
    child: Option<Child>,
}

pub type ChatRef = Arc<Mutex<Chat>>;

#[derive(Default, Clone)]
pub struct Chats { pub map: Arc<Mutex<HashMap<String, ChatRef>>> }

/// Called as `(old_id, new_id)` when Claude's init message reports a different session id than we started with.
pub type OnRemap = Arc<dyn Fn(&str, &str) + Send + Sync>;

pub struct StartOpts {
    pub session_id: String, pub resume: bool, pub cwd: String, pub name: Option<String>, pub permission_mode: String, pub model: Option<String>,
    pub add_dirs: Vec<String>,
    pub on_remap: Option<OnRemap>,
}

impl Chat {
    fn write(&mut self, v: &Value) -> bool {
        let Some(si) = self.stdin.as_mut() else { return false };
        let mut line = v.to_string();
        line.push('\n');
        si.write_all(line.as_bytes()).and_then(|_| si.flush()).is_ok()
    }

    /// Send (or queue, if Claude is mid-turn) a user message.
    /// `content` is a plain string or a list of content blocks (text + images).
    pub fn send(&mut self, content: Value) -> Result<(), String> {
        if self.busy { self.queue.push_back(content); return Ok(()); }
        self.busy = true;
        self.error = None;
        if !self.write(&json!({ "type": "user", "message": { "role": "user", "content": content } })) {
            self.busy = false;
            return Err("Claude for this chat has stopped. Send again to restart it.".into());
        }
        Ok(())
    }

    pub fn answer(&mut self, request_id: &str, allow: bool, always: bool, message: Option<&str>) -> Result<(), String> {
        let Some(idx) = self.pending.iter().position(|p| p.request_id == request_id) else { return Err("That request is no longer waiting".into()) };
        let p = self.pending[idx].clone();
        let response = if allow {
            let mut r = json!({ "behavior": "allow", "updatedInput": p.input });
            if always { if let Some(s) = &p.suggestions { r["updatedPermissions"] = s.clone(); } }
            r
        } else {
            let msg = match message.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) => format!("The user replied instead of approving: {m}"),
                None => "The user denied this action.".into(),
            };
            json!({ "behavior": "deny", "message": msg })
        };
        if !self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": response } })) {
            return Err("Claude for this chat has stopped".into());
        }
        self.pending.remove(idx);
        Ok(())
    }

    pub fn interrupt(&mut self) {
        self.queue.clear();
        self.write(&json!({ "type": "control_request", "request_id": new_uuid(), "request": { "subtype": "interrupt" } }));
    }

    /// Switch the model of the running process; it applies from the next turn. `None` = Claude Code's default.
    pub fn set_model(&mut self, model: Option<&str>) -> Result<(), String> {
        let rid = new_uuid();
        let mut req = json!({ "subtype": "set_model" });
        if let Some(m) = model { req["model"] = json!(m); }
        if !self.write(&json!({ "type": "control_request", "request_id": rid, "request": req })) { return Err("Claude for this chat has stopped".into()); }
        self.model_reqs.push(rid);
        Ok(())
    }

    pub fn kill(&mut self) {
        self.stopping = true;
        if let Some(c) = self.child.as_mut() { let _ = c.kill(); }
    }

    fn on_message(&mut self, m: &Value) -> Option<String> {
        let mut new_id = None;
        match vstr(m, "type").unwrap_or("") {
            "system" => {
                if vstr(m, "subtype") == Some("init") {
                    if let Some(md) = vstr(m, "model") { self.model = Some(md.into()); }
                    if let Some(sid) = vstr(m, "session_id") { if sid != self.session_id { new_id = Some(sid.to_string()); } }
                }
            }
            "stream_event" => {
                if !m["parent_tool_use_id"].is_null() { return None; } // subagent streams
                let e = &m["event"];
                match vstr(e, "type") {
                    // Claude also starts turns on its own (background agents/tasks reporting back), not only when you send.
                    Some("message_start") => { self.busy = true; self.draft.clear(); if let Some(md) = vstr(&e["message"], "model") { self.model = Some(md.into()); } }
                    Some("content_block_delta") if vstr(&e["delta"], "type") == Some("text_delta") => { self.draft.push_str(vstr(&e["delta"], "text").unwrap_or("")); }
                    _ => {}
                }
            }
            "assistant" => { self.busy = true; self.draft.clear(); }
            "control_request" => {
                let r = &m["request"];
                if vstr(r, "subtype") == Some("can_use_tool") {
                    let tool = vstr(r, "tool_name").unwrap_or("?").to_string();
                    self.pending.push(Pending {
                        request_id: vstr(m, "request_id").unwrap_or("").into(),
                        summary: describe_tool(&tool, &r["input"]),
                        tool, input: r["input"].clone(),
                        description: vstr(r, "description").map(Into::into),
                        suggestions: r.get("permission_suggestions").filter(|v| !v.is_null()).cloned(),
                    });
                }
            }
            "control_response" => {
                let r = &m["response"];
                let rid = vstr(r, "request_id").unwrap_or("");
                if let Some(i) = self.model_reqs.iter().position(|x| x == rid) {
                    self.model_reqs.remove(i);
                    if vstr(r, "subtype") == Some("success") { if let Some(md) = vstr(&r["response"], "model") { self.model = Some(md.into()); } }
                    else { self.error = Some(format!("Couldn't switch model: {}", vstr(r, "error").unwrap_or("unknown error"))); }
                }
            }
            "control_cancel_request" => { let id = vstr(m, "request_id").unwrap_or(""); self.pending.retain(|p| p.request_id != id); }
            "rate_limit_event" => { let w = &m["rate_limit_info"]["unifiedWindows"]; if !w.is_null() { save_stream_limits(w); } }
            "result" => {
                self.busy = false;
                self.draft.clear();
                if m["is_error"].as_bool() == Some(true) { if let Some(r) = vstr(m, "result") { self.error = Some(clip(r, 400)); } }
                if let Some(next) = self.queue.pop_front() { if let Err(e) = self.send(next) { self.error = Some(e); } }
            }
            _ => {}
        }
        new_id
    }
}

impl Chats {
    pub fn get(&self, id: &str) -> Option<ChatRef> { self.map.lock().unwrap().get(id).cloned() }

    pub fn start(&self, o: StartOpts, on_change: Arc<dyn Fn() + Send + Sync>) -> Result<ChatRef, String> {
        let mut cmd = claude_cmd();
        cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
            "--include-partial-messages", "--permission-prompt-tool", "stdio", "--permission-mode", &o.permission_mode]);
        if o.resume { cmd.args(["--resume", &o.session_id]); } else { cmd.args(["--session-id", &o.session_id]); }
        if let Some(n) = &o.name { cmd.args(["-n", n]); }
        if let Some(m) = &o.model { cmd.args(["--model", m]); }
        for d in &o.add_dirs { cmd.arg(format!("--add-dir={d}")); }
        // How the project task board works, so "do step 3" means something in any chat (a file: claude.cmd would mangle newlines).
        if let Some(f) = crate::board::note_file() { cmd.arg("--append-system-prompt-file").arg(f); }
        cmd.current_dir(&o.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start Claude: {e}"))?;
        #[cfg(windows)]
        adopt_child(&child);
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let stdin = child.stdin.take();
        let chat = Arc::new(Mutex::new(Chat {
            session_id: o.session_id.clone(), cwd: o.cwd, name: o.name, alive: true, busy: false, draft: String::new(),
            pending: vec![], queue: VecDeque::new(), started_at: now_ms(), permission_mode: o.permission_mode, model: o.model, add_dirs: o.add_dirs,
            error: None, model_reqs: vec![], stderr: String::new(), stopping: false, stdin, child: Some(child),
        }));
        self.map.lock().unwrap().insert(o.session_id, chat.clone());

        // stderr: keep the last few KB for error messages.
        { let chat = chat.clone();
          std::thread::spawn(move || {
            let mut r = BufReader::new(stderr);
            let mut buf = [0u8; 4096];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 { break; }
                let mut c = chat.lock().unwrap();
                c.stderr.push_str(&String::from_utf8_lossy(&buf[..n]));
                if c.stderr.len() > 4000 { let cut = c.stderr.len() - 4000; let cut = (cut..c.stderr.len()).find(|i| c.stderr.is_char_boundary(*i)).unwrap_or(0); c.stderr.drain(..cut); }
            }
          }); }

        // stdout: one JSON message per line.
        { let chat = chat.clone(); let map = self.map.clone(); let on_remap = o.on_remap;
          std::thread::spawn(move || {
            let r = BufReader::new(stdout);
            for line in r.lines() {
                let Ok(line) = line else { break };
                let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
                let new_id = chat.lock().unwrap().on_message(&m);
                if let Some(nid) = new_id {
                    // Never hold a chat lock while taking the map lock (stop_all locks map -> chat).
                    let old = { let mut c = chat.lock().unwrap(); std::mem::replace(&mut c.session_id, nid.clone()) };
                    { let mut mp = map.lock().unwrap(); mp.remove(&old); mp.insert(nid.clone(), chat.clone()); }
                    if let Some(f) = &on_remap { f(&old, &nid); }
                }
                on_change();
            }
            // Process ended. Take the child (and close stdin) under the lock, but wait without holding it.
            let (child, stdin) = { let mut c = chat.lock().unwrap(); (c.child.take(), c.stdin.take()) };
            drop(stdin);
            let code = child.and_then(|mut ch| ch.wait().ok()).and_then(|s| s.code());
            let mut c = chat.lock().unwrap();
            let unsent = c.queue.len();
            c.alive = false; c.busy = false; c.pending.clear(); c.draft.clear(); c.queue.clear();
            if !c.stopping {
                if code.is_some_and(|x| x != 0) { c.error = Some(clip(if c.stderr.trim().is_empty() { "Claude exited unexpectedly" } else { &c.stderr }, 400)); }
                if unsent > 0 { let e = format!("{unsent} queued message{} not sent.", if unsent > 1 { "s were" } else { " was" }); c.error = Some(match &c.error { Some(x) => format!("{x}\n{e}"), None => e }); }
            }
            drop(c);
            on_change();
          }); }
        Ok(chat)
    }

    pub fn all(&self) -> Vec<ChatRef> { self.map.lock().unwrap().values().cloned().collect() }

    pub fn stop_all(&self) {
        for c in self.all() { c.lock().unwrap().kill(); }
    }
}
