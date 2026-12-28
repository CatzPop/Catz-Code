use super::*;
use crate::chat::{OnUnsent, Unsent};

/// What the toasts of a closed and a reopened chat say.
pub fn closed_text(name: &str) -> String { if name.trim().is_empty() { "Closed a chat with no name yet".into() } else { format!("Closed \"{}\"", clip(name, 60)) } }
fn reopened_text(name: &str, cut: bool) -> String {
    let what = if name.trim().is_empty() { "Reopened the chat".to_string() } else { format!("Reopened \"{}\"", clip(name, 60)) };
    if cut { format!("{what}. Closing it stopped what it was doing: tell it to carry on") } else { what }
}

pub(super) fn is_mid_turn(c: &ChatRef) -> bool { let g = c.lock().unwrap(); g.busy || !g.pending.is_empty() || !g.queue.is_empty() }

/// Unsent messages (contents as `attach::content` makes them) as one draft: the texts, oldest first, the images, and how many images can't be read.
fn unsent_draft(u: &Unsent) -> (String, Vec<crate::attach::Image>, usize) {
    use base64::Engine;
    let (mut texts, mut images, mut lost) = (vec![], vec![], 0);
    for m in u.sending.iter().chain(&u.queue) {
        if let Some(t) = m.as_str() { texts.push(t); }
        for b in m.as_array().into_iter().flatten().filter(|b| my_edits::note_of(b).is_none() && !working::is_note(b)) {
            match vstr(b, "type") {
                Some("text") => texts.push(vstr(b, "text").unwrap_or("")),
                Some("image") => match vstr(&b["source"], "data").and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok()).and_then(|d| crate::attach::from_bytes(&d, "image").ok()) { Some(i) => images.push(i), None => lost += 1 },
                _ => {}
            }
        }
    }
    (texts.join("\n\n"), images, lost)
}

/// The toast for `unsent_draft`.
fn unsent_note(name: &str, u: &Unsent, lost: usize) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    let mut s = format!("{name}: ");
    if !u.queue.is_empty() { s.push_str(&n(u.queue.len(), "queued message was not sent. ", "queued messages were not sent. ")); }
    if !u.sending.is_empty() { s.push_str(&n(u.sending.len(), "message may or may not have reached Claude: look in the chat before you send it again. ", "messages may or may not have reached Claude: look in the chat before you send them again. ")); }
    s.push_str("The text is back in the chat's message box.");
    if lost > 0 { s.push_str(&format!(" {} could not be put back.", n(lost, "image", "images"))); }
    s
}
/// Quitting: keep messages that were not sent for the next start, which puts them back in their message boxes (`dead_queues`, `hand_back`).
/// Saved like the queue of a host that is gone, under an id of its own: one per box, for the files are read in no order.
pub(super) fn keep_unsent(dir: &std::path::Path, left: &[Outgoing]) {
    let _ = fs::create_dir_all(dir);
    let mut boxes: Vec<(&str, Vec<Value>)> = vec![];
    for (key, text, images) in left {
        let m = crate::attach::content(text, images);
        match boxes.iter_mut().find(|b| b.0 == key) { Some(b) => b.1.push(m), None => boxes.push((key, vec![m])) }
    }
    for (key, queue) in boxes { crate::chat::write_queue(dir, &new_uuid(), &Unsent { session_id: key.into(), queue, sending: vec![] }); }
}
// ---------- AI titles ----------
pub(super) const TITLE_STEPS: [usize; 4] = [1, 3, 8, 20];
pub(super) fn title_step(n: usize) -> usize { TITLE_STEPS.iter().rev().find(|&&x| n >= x).copied().unwrap_or(0) }

#[derive(Default)]
pub(super) struct Titles { pub(super) mine: Value, pub(super) queue: Vec<(String, usize, String)>, pub(super) busy: bool }

impl Titles {
    pub(super) fn entry(&mut self, id: &str) -> Value { self.mine.get(id).cloned().unwrap_or(Value::Null) }
}

// ---------- what a finished turn waits on ----------
pub(super) fn turn_states_file() -> PathBuf { data_dir().join("turn-states.json") }

/// What each chat's last reply left open, as Haiku read it: id -> (hash of that reply, state). Asked once per reply, saved in `turn-states.json`.
#[derive(Default)]
pub(super) struct TurnStates { pub(super) known: HashMap<String, (u64, Wait)>, pub(super) failed: HashMap<String, u64>, pub(super) queue: Vec<(String, u64, String)>, pub(super) busy: bool }

impl TurnStates {
    pub(super) fn from_json(v: &Value) -> Self {
        let known = v.as_object().into_iter().flatten().filter_map(|(id, e)| {
            let w = vstr(e, "w").unwrap_or("").to_string();
            let wait = match vstr(e, "s")? { "done" => Wait::None, "reply" => Wait::Reply(w), "decision" => Wait::Decision(w), "waiting" => Wait::On(w), _ => return None };
            Some((id.clone(), (vstr(e, "k")?.parse().ok()?, wait)))
        }).collect();
        TurnStates { known, ..Default::default() }
    }
    pub(super) fn to_json(&self) -> Value {
        Value::Object(self.known.iter().map(|(id, (k, w))| {
            let (s, what) = match w { Wait::Reply(t) => ("reply", t.as_str()), Wait::Decision(t) => ("decision", t.as_str()), Wait::On(t) => ("waiting", t.as_str()), Wait::None | Wait::Ok => ("done", "") };
            (id.clone(), json!({ "k": k.to_string(), "s": s, "w": what }))
        }).collect())
    }
}

pub(super) fn reply_key(reply: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    reply.hash(&mut h);
    h.finish()
}

const TURN_STATE_PROMPT: &str = "You label how a coding assistant's turn ended. You get the user's last message and the end of the assistant's final reply. Answer with ONE line and nothing else, in one of these four forms:
done
reply: <what it needs from the user, at most 8 words>
decision: <the choice the user has to make, at most 8 words>
waiting: <the thing it waits on, at most 6 words>
Once what the user asked for is finished or answered, a sentence that starts from what the user might want (\"if you want ...\", \"if you'd rather ...\") is an offer, also when it goes on with \"tell me what\" or \"tell me which\": it makes no reply and no decision. While what they asked for is still open, the same words can be a real question.
Check them in this order and take the first that fits:
1. decision = it asks the user to pick between options, or to approve a plan or proposal it has not carried out. A choice it leaves to a later step or another chat is not one; go on with the next rules.
2. reply = part of the task is still open and only the user can unblock it: it asks for a go-ahead or an OK (to push, merge, deploy, show a window), asks the user to look at, click, run or test something themselves and report back, or asks for information. Not this when it opened or started something for the user and all that is left is closing or stopping it once they are done with it: that is done. But when the user must do something there first (sign in, fill in, test) before the task can go on, it is reply. Use reply even when it also waits on other things.
3. waiting = part of the task is still open and it waits on something that is not the user: another chat or session, a pull request, review or CI run by other people, a build, test or background command still running, a timer, a usage limit. Name that thing; never write none.
4. done = everything else: the work is finished or the question answered. Notes about what was not tested or verified, things it left alone, what a later board step or another chat will do (also a release build or a restart) and suggestions all still count as done. So does an offer of something extra or different after what was asked is finished, however it is worded (\"say so if you want X\", \"if you'd rather have Y, tell me\"): the user can ignore it. So does something it opened or started for the user (a game, a page, a server) when only closing or stopping it is left (\"tell me when you're done and I'll stop the server\"). A status report or an explanation is done.";

pub(super) fn turn_state_question(sum: &Summary, reply: &str) -> String {
    format!("User's last message:\n{}\n\nEnd of the assistant's final reply:\n{reply}\n\nLabel:", sum.last_user_prompt.as_deref().unwrap_or("(not known)"))
}

/// One Haiku call (blocks, up to 45 s): how the turn ended. None = no usable answer.
pub(super) fn ask_turn_state(question: &str) -> Option<Wait> {
    crate::anthropic::route(
        || crate::anthropic::messages(crate::anthropic::TEST_MODEL, TURN_STATE_PROMPT, question, 40).map(|r| r.0),
        parse_turn_state,
        || {
            let mut c = claude_cmd();
            c.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
                "--disable-slash-commands", "--no-session-persistence", "--effort", "low", "--system-prompt", TURN_STATE_PROMPT])
                .current_dir(std::env::temp_dir());
            let (ok, stdout, _) = run_timeout(c, Some(question.to_string()), 45)?;
            if !ok { return None; }
            parse_turn_state(&String::from_utf8_lossy(&stdout))
        })
}

/// A wait the chat named goes stale after this: nobody reports when the other chat or the PR is through.
const WAIT_STALE_MS: f64 = 2.0 * 3600e3;

/// How a finished turn shows, from the chat's own closing line (`told`), the second look at it (`second_look`) and the reply's age.
/// The second look only ever turns a "done" or a "waiting" into "needs you": a guessed wait was wrong too often.
pub(super) fn told_end(told: Wait, second: Option<Wait>, age_ms: f64) -> (Level, Wait) {
    match (told, second) {
        (w @ (Wait::Reply(_) | Wait::Decision(_)), _) => (Level::You, w),
        (_, Some(w @ (Wait::Reply(_) | Wait::Decision(_)))) => (Level::You, w),
        (Wait::On(w), _) if age_ms > WAIT_STALE_MS => (Level::Ready, Wait::On(format!("{} (2h+ ago, check it)", if w.is_empty() { "something" } else { &w }))),
        (w, _) => (Level::Ready, w),
    }
}

/// The second look's call: Sonnet on the API key only.
fn ask_ending_text(question: &str) -> Option<String> { ask_small(crate::anthropic::JUDGE_MODEL, TURN_STATE_PROMPT, question, 40).filter(|t| parse_turn_state(t).is_some()) }
#[cfg(test)]
/// For the live tests: one ending asked on the key only (no `claude -p` behind it), and what the call cost in USD.
/// `TURN_STATE_PROMPT_FILE` = a file with another wording to try, without a build.
pub(super) fn ask_ending(model: &str, question: &str) -> (Option<Wait>, f64) {
    let other = std::env::var("TURN_STATE_PROMPT_FILE").ok().map(|p| std::fs::read_to_string(p).unwrap());
    match crate::anthropic::messages(model, other.as_deref().unwrap_or(TURN_STATE_PROMPT), question, 40) { Ok((t, u)) => (parse_turn_state(&t), crate::anthropic::price_usd(model, &u)), Err(e) => { println!("{e}"); (None, 0.0) } }
}

/// The end of a reply reads like it wants something from the user (cheap words only: it picks what `second_look` asks about, nothing more).
pub(super) fn sounds_like_ask(reply: &str) -> bool {
    let n = reply.chars().count();
    let tail = reply.chars().skip(n.saturating_sub(500)).collect::<String>().to_lowercase().replace('’', "'");
    tail.lines().any(|l| l.trim_end_matches(|c: char| c.is_whitespace() || "*_`\"')".contains(c)).ends_with('?'))
        || ["tell me", "let me know", "want me to", "should i ", "say which", "say the word", "your call", "up to you", "your ok", "your go-ahead", "your word", "your decision", "your answer",
            "until you", "once you", "needs you", "need you to", "you pick", "you choose", "you decide", "please "].iter().any(|k| tail.contains(k))
}

// ---- the board's reviewer: is a step whose chat finished really done? ----
// One call on the API key with no tools. Its answer only ever ticks the step off or pauses it for the user (`gate::Verdict`): it plans nothing
// and never edits the board's text. Off (`judge_on` false) = boards work as they do without it.

const JUDGE_PROMPT: &str = "You review whether a coding assistant finished ONE step of a project task board. You get the step's text, the assistant's last message, and facts the dashboard measured itself (the check's result, the files changed, the commits, the board). You cannot ask for more. Answer with ONE line and nothing else, in one of these three forms:
done
done, unverified: <what was not verified, at most 15 words>
review: <why a person should look, at most 15 words>
Rules:
1. done = the last message plainly reports that the whole step was carried out, and nothing in the message or the facts contradicts it. Optional suggestions, things it left alone on purpose, and work that belongs to other steps all still count as plain done. Answer \"done, unverified:\" and name it when the work is all there and the message says one of these was not made: (a) a try of the very behaviour this step changed (it was never run, clicked, played or looked at), also when only a person can try it and also when the build and the tests pass; (b) a verification the step's text itself asks for (a test, a measurement, a look at a screenshot, a try on a device). When the message says it did try the changed behaviour, a further case it did not try (another device, a rare situation) is plain done. Work that is missing, or a check that was made and failed, is never \"done, unverified\" but a review.
2. Also done = it could not finish everything, says so, and what is left was handed over: the facts list a follow-up step on the board that needs this one (done or not). The step is then closed with a Done/Left note on purpose.
3. review = any of: part of the step was skipped, stubbed, failed, blocked or left for later with no follow-up step in the facts (a verification that was merely not made falls under rule 1); it reports failing tests, checks or errors it did not fix; it asks the user something, waits on something, or wants a go-ahead; the step calls for changes and neither the facts nor the message show any change; the message is about something other than this step; the message only says it is done without saying what was done.
4. Trust the measured facts over the message, with one limit: the list of files its chat changed is incomplete (shell commands and scripts are seen only in part, subagents and MCP tools not at all), so a file the message says it changed or committed that is missing from that list does not contradict it. The facts may also list the commits made since the step's chat started: a commit that fits what the message reports shows that change, also when the edited-files list lacks it. Other chats commit in the same repo, so a commit the message doesn't mention is no reason for a review, whatever files it touches, and neither is a commit the message names that isn't listed. Files the facts call Roblox Studio code are in no list and no commit: go by the message for them.
5. Files changed outside the step's own: fine when no open step owns them. When the facts say a changed file belongs to another step that isn't done, answer review and name that step and file, unless the message explains the edit: a small necessary touch (an import, a registration line, a shared type or constant, a line or section in a shared doc or changelog), or a temporary edit it undid.
6. When you cannot tell, answer review.
7. When the last message only answers something sent to the chat after its report (a question the user typed in, a note or heads-up from another chat) and does not take back that report, judge the step by the earlier report.
8. Waiting on the dashboard's own check or on this review is not waiting on anything: the facts say how the check went.
9. A small departure from the step's text that the message names and explains (an extra parameter, a different type for a reason) still counts as done.";

/// The reviewer is in use: a key is saved and the small jobs are set to use it (the API key menu's switch). Never in a read-only copy.
pub(super) fn judge_on() -> bool { !PASSIVE.load(Ordering::Relaxed) && cached(&JUDGE_ON, crate::anthropic::use_api) }
/// For a test in a process with a home of its own (`home`, checked): the reviewer counts as in use, with a made-up key and a cap of $0 set before it, so every call is refused before it is sent.
#[cfg(test)]
pub(super) fn reviewer_on_that_sends_nothing(home: &std::path::Path) {
    assert!(crate::util::home() == home && home.starts_with(std::env::temp_dir()) && !crate::anthropic::has_key());
    crate::anthropic::set_cap(0.0).unwrap();
    crate::anthropic::save_key("made-up-for-a-test").unwrap();
    assert!(crate::anthropic::cap_reached());
}
/// The switches are small files read on every state pass: one read every few seconds is enough.
static JUDGE_ON: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
static NEAR_CAP: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
fn cached(slot: &Mutex<Option<(Instant, bool)>>, read: impl FnOnce() -> bool) -> bool {
    let mut g = slot.lock().unwrap();
    match *g { Some((at, v)) if at.elapsed() < Duration::from_secs(3) => v, _ => { let v = read(); *g = Some((Instant::now(), v)); v } }
}

/// The optional helpers on the key (summaries, triage, drafts, filing, wrap-ups) are in use: as the reviewer, and the month's spend is
/// still under `anthropic::EXTRAS_CAP_SHARE` of the cap (and the saved answers are read, else they would be asked
/// for again). Off = each of them does what the app did without a key.
pub(super) fn extras_on() -> bool { !is_unread(&notes_file()) && judge_on() && !cached(&NEAR_CAP, crate::anthropic::near_cap) }

/// One small call on the key for an optional helper. None = no usable answer (also when the call was refused or failed): the caller falls back.
fn ask_small(model: &str, system: &str, user: &str, max_tokens: u32) -> Option<String> {
    crate::anthropic::messages(model, system, user, max_tokens).ok().map(|r| r.0.trim().to_string()).filter(|t| !t.is_empty())
}

/// The side call's added system prompt (one line: it goes on the command line). The fork resumes the chat, so the tool call under way
/// looks interrupted to it (resume adds a synthetic result): it must not say so.
const ASIDE_PROMPT: &str = "Right now another copy of you is still working on this conversation's current task; the user just sent the last message while that work goes on, and the working copy reads it too. The last tool call above may look interrupted or cancelled: it is not, it is still running in the working copy, so never say it was interrupted, stopped or cancelled. You have no tools. Answer in 1-3 short sentences from what you already know: a question about progress gets a short status; a new request or a change gets a short note that it is noted and will be done after the current work. Never claim you did something new.";

/// What the side call is asked: the message(s) sent into the running turn, as the user wrote them.
/// The fork's copy of the conversation ends in a synthetic "interrupted" tool result, and a system prompt alone doesn't stop a small
/// model from repeating it (live run 2026-12-18), so the message says it too.
pub(super) fn aside_question(texts: &[String]) -> String {
    format!("[Sent while you are still working. The \"interrupted\" tool result above is only an artifact of this side view: that tool call is still running and its result is not in yet, and you are not going to run anything now. Don't mention interruption; just answer briefly. The working copy may have newer messages, results and file changes than you see here: never say that something was not sent, did not change or did not happen, say that you will look at it.]\n\n{}", texts.join("\n\n"))
}

/// The side call's stdin: one user message with the pictures sent and the note on the user's own changes (the same blocks the working copy got), then
/// the question.
pub(super) fn aside_input(ask: &crate::chat::AsideAsk) -> String {
    let mut blocks = ask.blocks.clone();
    blocks.push(json!({ "type": "text", "text": aside_question(&ask.texts) }));
    format!("{}\n", json!({ "type": "user", "message": { "role": "user", "content": blocks } }))
}

/// The side call's `result` line: (reply, its cost in USD). None = an error or nothing said.
pub(super) fn parse_aside(out: &str) -> Option<(String, f64)> {
    let v = out.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).find(|v| vstr(v, "type") == Some("result"))?;
    if v["is_error"].as_bool() == Some(true) { return None; }
    let r = crate::transcript::hide_state(vstr(&v, "result")?).trim();
    (!r.is_empty()).then(|| (clip(r, 600), v["total_cost_usd"].as_f64().filter(|c| c.is_finite() && *c >= 0.0).unwrap_or(0.0)))
}

/// The arguments of a side call on session `sid`: a fork that is never saved, with no tools, MCP servers, settings (hooks) or commands.
/// Stream-json in, because only that carries pictures; the CLI (2.1.354) takes it only with stream-json out, and that with `--print` only with `--verbose`.
pub(super) fn aside_args(sid: &str, model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["-p", "--resume", sid, "--fork-session", "--no-session-persistence", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
        "--disable-slash-commands", "--effort", "low", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--append-system-prompt", ASIDE_PROMPT].map(String::from).into();
    if let Some(m) = model.filter(|m| !m.is_empty()) { a.extend(["--model".into(), m.into()]); }
    a
}

/// Run one side call in the chat's folder (where its session lives). `input` (`aside_input`) goes on stdin, which is then closed (an open stdin
/// makes `claude -p` wait for it). Blocking: off the UI thread only.
fn ask_aside(sid: &str, cwd: &str, model: Option<&str>, key: Option<&str>, input: String) -> Option<(String, f64)> {
    let mut c = crate::util::claude_cmd_with_key(key);
    c.args(aside_args(sid, model)).current_dir(cwd);
    let (ok, stdout, _) = run_timeout(c, Some(input), 90)?;
    if !ok { return None; }
    parse_aside(&String::from_utf8_lossy(&stdout))
}

// ---- the optional helpers' store and queue ----
// Each helper asks once per thing (keyed by a hash of what it was shown), one call at a time on one worker, so the board's reviewer never
// waits behind a pile of them. Answers are kept in `chat-notes.json`; nothing is asked in a read-only copy or with the helpers off.

pub(super) fn notes_file() -> PathBuf { data_dir().join("chat-notes.json") }
/// A turn that ended longer ago than this gets no note (after a restart only the recent chats are asked about).
pub(super) const RECAP_FRESH_MS: f64 = 2.0 * 3600e3;
/// ...and one that ended less than this ago isn't asked about yet.
pub(super) const RECAP_SETTLE_MS: f64 = 10e3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ExtraKind { Recap, /** which of its project's areas a chat belongs in ("" = none fits) */ Area, /** a finished board stage's wrap-up (id = project path | stage key) */ Wrap, /** how a turn really ended (`second_look`) */ Ending }
impl ExtraKind { fn tag(self) -> &'static str { match self { ExtraKind::Recap => "recaps", ExtraKind::Area => "areas", ExtraKind::Wrap => "wraps", ExtraKind::Ending => "endings" } } }

/// id -> (hash of what was asked, the answer) per kind; `failed` = asked, no usable answer (not asked again for the same thing).
#[derive(Default)]
pub(super) struct Extras { pub(super) known: HashMap<(ExtraKind, String), (u64, String)>, pub(super) failed: HashMap<(ExtraKind, String), u64>, pub(super) queue: Vec<(ExtraKind, String, u64, String)>, pub(super) busy: bool }

impl Extras {
    pub(super) fn from_json(v: &Value) -> Self {
        let mut known = HashMap::new();
        for kind in [ExtraKind::Recap, ExtraKind::Area, ExtraKind::Wrap, ExtraKind::Ending] {
            for (id, e) in v.get(kind.tag()).and_then(Value::as_object).into_iter().flatten() {
                if let (Some(k), Some(t)) = (vstr(e, "k").and_then(|k| k.parse().ok()), vstr(e, "t")) { known.insert((kind, id.clone()), (k, t.to_string())); }
            }
        }
        Extras { known, ..Default::default() }
    }
    pub(super) fn to_json(&self) -> Value {
        let mut v = json!({});
        for ((kind, id), (k, t)) in &self.known { v[kind.tag()][id] = json!({ "k": k.to_string(), "t": t }); }
        v
    }
    /// The latest answer for `id`, whatever it was asked with.
    pub(super) fn peek(&self, kind: ExtraKind, id: &str) -> Option<&str> { self.known.get(&(kind, id.to_string())).map(|x| x.1.as_str()) }
    /// The answer for `id` if it was given for this very `key`; else queue `text` (once) and say None. `ask` false = only look.
    pub(super) fn get_or_queue(&mut self, kind: ExtraKind, id: &str, key: u64, ask: bool, text: impl FnOnce() -> String) -> Option<String> {
        let at = (kind, id.to_string());
        if let Some((k, t)) = self.known.get(&at) { if *k == key { return Some(t.clone()); } }
        if !ask || self.failed.get(&at) == Some(&key) || self.queue.iter().any(|q| q.0 == kind && q.1 == id && q.2 == key) { return None; }
        self.queue.retain(|q| !(q.0 == kind && q.1 == id)); // an older question about the same thing no longer matters
        self.queue.push((kind, id.to_string(), key, text()));
        None
    }
}

pub(super) const RECAP_PROMPT: &str = "You write a note on how a coding assistant's last turn went, for a person who will not open the chat. You get the user's request, the start and end of the assistant's closing message, and the files it changed. Write at most 3 short lines of plain text (no markdown, no bullets, no preamble), each under 110 characters:
line 1: what was done or answered.
line 2: what was verified and how. Leave the line out if the message doesn't say.
line 3: what is left open or needs the person. Leave the line out if nothing is.
Only say what the message or the file list shows. If the message says little, one line is enough.";

pub(super) fn recap_question(sum: &Summary, reply: &str, touched: Option<&[String]>) -> String {
    let files = match touched { Some(t) if !t.is_empty() => { let mut l = t.iter().take(20).cloned().collect::<Vec<_>>().join(", "); if t.len() > 20 { l += &format!(" and {} more", t.len() - 20); } l } Some(_) => "none".into(), None => "(not known)".into() };
    format!("User's request:\n{}\n\nThe assistant's closing message (start and end of it when long):\n{reply}\n\nFiles it changed: {files}\n\nNote:", clip(sum.last_user_prompt.as_deref().unwrap_or("(not known)"), 800))
}

/// The model's note -> up to three clean lines. None = nothing usable.
pub(super) fn parse_recap(out: &str) -> Option<String> {
    let lines: Vec<String> = out.lines().map(|l| l.trim().trim_start_matches(['-', '*', '•', ' ']).trim()).map(|l| l.strip_prefix("line 1:").or(l.strip_prefix("line 2:")).or(l.strip_prefix("line 3:")).unwrap_or(l).trim())
        .filter(|l| !l.is_empty()).take(3).map(|l| clip(l, 160)).collect();
    if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

pub(super) const AREA_PROMPT: &str = "You file a chat under one of a project's areas. You get the list of areas (one path per line; \"/\" separates an area from its sub-area) and the chat's title. Answer with ONE line and nothing else: one path from the list, copied exactly as written, or the word none when no area clearly fits. Never invent or change an area. Prefer the most specific area that fits.";

pub(super) fn area_question(title: &str, paths: &[String]) -> String {
    format!("Areas:\n{}\n\nChat title: {}\n\nArea:", paths.iter().take(80).cloned().collect::<Vec<_>>().join("\n"), clip(title, 200))
}

/// The model's pick -> the area path as it wrote it ("" = none fits). The caller checks that the area exists.
pub(super) fn parse_area(out: &str) -> Option<String> {
    let l = out.lines().map(|l| l.trim().trim_matches(|c: char| "*`\"'<>. ".contains(c))).find(|l| !l.is_empty())?;
    let l = l.strip_prefix("Area:").or(l.strip_prefix("area:")).unwrap_or(l).trim();
    Some(if l.eq_ignore_ascii_case("none") { String::new() } else { clip(l, 120) })
}

// ---- commit message draft (the Git pane's "Draft" button) ----
pub(super) const COMMIT_PROMPT: &str = "You write the subject line of a git commit from its diff. Answer with ONE line and nothing else: the subject, at most 100 characters, no quotes, no trailing period, no body. Follow the style of the repo's recent subjects when they are given (for example conventional commits: `fix(ui): ...`, `feat(board): ...`). Say what changed for the user or the code, not which files. When the diff holds several unrelated changes, name the main ones, separated by commas. Never mention AI, an assistant or a co-author.";
/// The most diff text a draft is written from (keeps one draft well under a tenth of a cent on Haiku).
pub(super) const DRAFT_MAX_CHARS: usize = 16_000;

pub(super) fn commit_question(diff: &str, subjects: &[String]) -> String {
    format!("Recent subjects in this repo:\n{}\n\nThe diff to commit:\n{diff}\n\nSubject:", if subjects.is_empty() { "(none)".to_string() } else { subjects.join("\n") })
}

/// The model's line -> a clean subject. None = nothing usable.
pub(super) fn parse_commit(out: &str) -> Option<String> {
    let l = out.lines().map(|l| l.trim().trim_matches(|c: char| "`\"' ".contains(c))).find(|l| !l.is_empty() && !l.starts_with("```"))?;
    let l = l.strip_prefix("Subject:").unwrap_or(l).trim().trim_end_matches('.');
    if l.is_empty() || l.to_lowercase().contains("co-authored-by") { None } else { Some(clip(l, 110)) }
}

/// One draft (blocks: its own thread only). Err = why there is none, for the toast (the API error, or what the model said instead).
pub(super) fn ask_commit(question: &str) -> Result<String, String> {
    let t = crate::anthropic::messages(crate::anthropic::TEST_MODEL, COMMIT_PROMPT, question, 60).map_err(|e| format!("No draft came back ({}); type the message yourself", clip(&e.to_string(), 160)))?.0;
    parse_commit(&t).ok_or_else(|| if t.trim().is_empty() { "No draft came back (the reply was empty); type the message yourself".to_string() } else { format!("No usable draft (the reply was: {}); type the message yourself", clip(t.trim(), 120)) })
}

// ---- wrap-up of a finished board stage (a note for the user; never written to the board) ----
pub(super) const WRAP_PROMPT: &str = "You write a short wrap-up of one finished stage of a project task board, for the project's owner. You get the stage's steps, each with a note on how its chat ended. Write at most 5 short lines of plain text (no markdown, no bullets, no preamble), each under 120 characters: first what the stage delivered; then anything left open, skipped, unverified or worth trying by hand; then what the next stage should know, if anything. Only say what the notes show. Do not suggest new steps or a plan.";

/// `steps` = (the step as written: "7.2", title, how its chat ended).
pub(super) fn wrap_question<D: std::fmt::Display>(board: &str, stage: &str, steps: &[(D, String, String)]) -> String {
    format!("Board: {board}\nFinished stage: {stage}\n\n{}\n\nWrap-up:", steps.iter().map(|(id, title, note)| format!("Step {id}: {title}\n{}", if note.trim().is_empty() { "(no note on how its chat ended)" } else { note.trim() })).collect::<Vec<_>>().join("\n\n"))
}

/// The model's wrap-up -> up to five clean lines. None = nothing usable.
pub(super) fn parse_wrap(out: &str) -> Option<String> {
    let lines: Vec<String> = out.lines().map(|l| l.trim().trim_start_matches(['-', '*', '•', '#', ' ']).trim()).filter(|l| !l.is_empty()).take(5).map(|l| clip(l, 170)).collect();
    if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

// ---- triage of a failed check ----
const TRIAGE_PROMPT: &str = "A coding assistant finished one step of a project task board and the step's check command then failed. Decide whose failure it is from the check's output and the facts. Answer with ONE line and nothing else, in one of these three forms:
mine
other: <why, at most 15 words>
flaky: <why, at most 15 words>
Rules:
1. flaky = the failure is not about the code at all: a download or network error, a file locked or in use by another process, no disk space or memory, a missing tool or toolchain, a timeout with no error in the output, a crash of the build tool itself. Running the same command again may well pass.
2. other = every error is in files the step's chat did not change and that are not the step's own files, AND nothing suggests the step's changes caused them (for example a signature it changed that other files call). Typical: another step's half-written file doesn't compile.
3. mine = everything else: errors in files the chat changed or the step owns, errors its changes caused elsewhere, failing tests of the code it worked on.
4. When you cannot tell, answer mine.";

/// What the triage call is shown. `id` = the step as written ("7.2 (Quick replies 2/3)"), `tail` = the end of the check's output.
pub(super) fn triage_question(id: impl std::fmt::Display, title: &str, command: &str, what: &str, tail: &str, facts: &[String]) -> String {
    let t = tail.trim_end(); let n = t.chars().count();
    let tail: String = if n > 4000 { t.chars().skip(n - 4000).collect() } else { t.to_string() };
    format!("Step {id}: {title}\nCheck command: `{command}`\nIt {what}.\n\nFacts:\n{}\n\nEnd of the check's output:\n```\n{}\n```\n\nWhose failure:",
        facts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n"), if tail.trim().is_empty() { "(no output)" } else { &tail })
}

/// The triage call's one-line answer. None = not an answer.
pub(super) fn parse_triage(out: &str) -> Option<crate::gate::Triage> {
    use crate::gate::Triage as T;
    out.lines().find_map(|l| {
        let l = l.trim().trim_start_matches(['*', '`', '"', '-', ' ']);
        let low = l.to_lowercase();
        let why = || { let w = clip(l.split_once(':').map_or("", |(_, w)| w).trim().trim_matches(|c: char| "*`\"'<> ".contains(c)), 160); if w.is_empty() { "no reason given".to_string() } else { w } };
        if low.starts_with("mine") { Some(T::Mine) } else if low.starts_with("other") { Some(T::Other(why())) } else if low.starts_with("flaky") { Some(T::Flaky(why())) } else { None }
    })
}

/// One triage call (blocks: the check's thread only). None = not asked or no answer: the gate's own rule decides.
pub(super) fn ask_triage(question: &str) -> Option<crate::gate::Triage> {
    ask_small(crate::anthropic::JUDGE_MODEL, TRIAGE_PROMPT, question, 60).and_then(|t| parse_triage(&t))
}

/// What the reviewer is shown about a step. `facts` = lines the dashboard measured (check, files, board).
/// `earlier` = (the message sent to the chat just before its last turn, the chat's closing message before that), when there was one.
pub(super) fn judge_question(id: impl std::fmt::Display, title: &str, body: &str, reply: Option<&str>, told: Option<&str>, earlier: Option<(&str, &str)>, facts: &[String]) -> String {
    let earlier = earlier.map(|(sent, rep)| format!("The assistant's closing message of the turn before (start and end of it when long):\n{}\n\nThen this was sent to it:\n{}\n\n", rep.trim(), sent.trim())).unwrap_or_default();
    format!("Step {id}: {title}\n{}\n\n{earlier}The assistant's last message (start and end of it when long):\n{}\n\nIt labelled its turn: {}\n\nMeasured facts:\n{}\n\nVerdict:",
        if body.trim().is_empty() { "(no details written)" } else { body.trim() }, reply.map(str::trim).filter(|r| !r.is_empty()).unwrap_or("(it ended without a closing message)"),
        told.unwrap_or("(nothing)"), if facts.is_empty() { "- (none)".to_string() } else { facts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n") })
}

/// The reviewer's one-line answer -> verdict. None = not an answer.
pub(super) fn parse_judge(out: &str) -> Option<crate::gate::Verdict> {
    out.lines().find_map(|l| {
        let l = l.trim().trim_start_matches(['*', '`', '"', '-', ' ']);
        let low = l.to_lowercase();
        if low.starts_with("review") {
            let why = clip(l.split_once(':').map_or("", |(_, w)| w).trim().trim_matches(|c: char| "*`\"'<> ".contains(c)), 160);
            Some(crate::gate::Verdict::Review(if why.is_empty() { "it gave no reason".into() } else { why }))
        } else if low.starts_with("done") { Some(unverified_part(l).map_or(crate::gate::Verdict::Done, crate::gate::Verdict::Unverified)) } else { None }
    })
}

/// "done, unverified: <what>", also "Done (unverified: <what>)" and "done; unverified <what>" -> what. None = plain done, also for
/// "unverified: none" and for a line that only mentions the word ("done. Nothing is unverified").
fn unverified_part(l: &str) -> Option<String> {
    const WORD: &str = "unverified";
    let low = l.to_ascii_lowercase(); // same byte positions as `l`
    let at = low.find(WORD)?;
    let between = low[..at].strip_prefix("done")?;
    if !["", "but"].contains(&between.trim_matches(|c: char| !c.is_alphanumeric())) { return None; }
    let junk = |c: char| "*`\"'<>. ".contains(c);
    let lead = |c: char| ":,;*`\"'<> ".contains(c);
    let what = l[at + WORD.len()..].trim_start_matches(lead);
    // A dash is a separator only with a space after it: `--shot` keeps its own.
    let what = ["- ", "– ", "— "].iter().find_map(|d| what.strip_prefix(d)).unwrap_or(what).trim_start_matches(lead).trim_end_matches(junk);
    let what = if between.contains('(') { what.strip_suffix(')').unwrap_or(what).trim_end_matches(junk) } else { what };
    match what.to_lowercase().as_str() { "none" | "nothing" | "n/a" => None, "" => Some("it didn't say what".into()), _ => Some(clip(what, 160)) }
}

/// One call to the reviewer (blocks, up to 60 s: never on the UI or the state thread). A call that fails is `Unavailable`, never "done".
pub(super) fn ask_judge(question: &str) -> crate::gate::Verdict {
    use crate::gate::Verdict as V;
    match crate::anthropic::messages(crate::anthropic::JUDGE_MODEL, JUDGE_PROMPT, question, 80) {
        Ok((text, _)) => parse_judge(&text).unwrap_or_else(|| V::Unavailable("its answer could not be read".into())),
        Err(e) => V::Unavailable(match e.kind.as_str() { "spend_cap" => "this month's API spend cap is reached".into(), "no_key" => "no API key is saved".into(), "network" => "the API could not be reached".into(), k => format!("the API answered {k}") }),
    }
}

const TITLE_PROMPT: &str ="You name chat conversations. Given a conversation, reply with ONLY a short title (2-6 words, no quotes, no trailing period) describing what it is currently about. Prefer the most recent topic if it changed.";

/// Haiku's answer -> a clean title. None = not a title.
pub(super) fn parse_title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).filter(|l| !l.is_empty()).last()?.to_string();
    let t = clip(&line, 60);
    let t = t.trim_matches(|c: char| "\"'#*. ".contains(c)).to_string();
    if t.is_empty() || t.to_lowercase().starts_with("error") || t.to_lowercase().starts_with("api error") { None } else { Some(t) }
}

/// Haiku's one-line answer -> state. None = not an answer.
pub(super) fn parse_turn_state(out: &str) -> Option<Wait> {
    out.lines().find_map(|l| {
        let l = l.trim().trim_start_matches(['*', '`', '"', '-', ' ']);
        let low = l.to_lowercase();
        let what = clip(l.split_once(':').map_or("", |(_, w)| w).trim().trim_matches(|c: char| "*`\"'<>. ".contains(c)), 60);
        // "waiting: none", "decision: not applicable": it found nothing to wait on.
        let nothing = { let w = what.to_lowercase(); ["none", "nothing", "n/a", "done"].contains(&w.as_str()) || w.starts_with("not applicable") };
        let kind = ["done", "reply", "decision", "waiting"].into_iter().find(|k| low.starts_with(k))?;
        Some(match kind { _ if nothing => Wait::None, "reply" => Wait::Reply(what), "decision" => Wait::Decision(what), "waiting" => Wait::On(what), _ => Wait::None })
    })
}

impl Backend {
    /// What the chat's finished turn waits on: (answer, still asking). The answer is None until Haiku has read this reply
    /// (and stays None when it can't be asked: no reply text, a no-tokens run, or the call failed).
    pub(super) fn turn_state(&self, id: &str, sum: &Summary) -> (Option<Wait>, bool) {
        let Some(reply) = sum.reply_end.as_deref() else { return (None, false) };
        let key = reply_key(reply);
        let mut t = self.turn_states.lock().unwrap();
        if let Some((k, w)) = t.known.get(id) { if *k == key { return (Some(w.clone()), false); } }
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) || t.failed.get(id) == Some(&key) { return (None, false); }
        if is_unread(&turn_states_file()) { return (None, true); } // the saved answers come first: asking again costs tokens
        if !t.queue.iter().any(|q| q.0 == id && q.1 == key) {
            t.queue.retain(|q| q.0 != id); // an older reply of the same chat no longer matters
            t.queue.push((id.to_string(), key, turn_state_question(sum, reply)));
        }
        drop(t);
        self.pump_turn_states();
        (None, true)
    }

    /// A second reading of a turn whose chat said "done" or "waiting" while its reply sounds like it needs the user: (answer, still asking).
    /// One Sonnet call per such reply, on the API key only (never the plan). `ask` false = only a saved answer counts.
    pub(super) fn second_look(&self, id: &str, sum: &Summary, told: &Wait, ask: bool) -> (Option<Wait>, bool) {
        let Some(reply) = sum.reply_end.as_deref().filter(|r| matches!(told, Wait::None | Wait::On(_)) && sounds_like_ask(r)) else { return (None, false) };
        let (key, ask) = (reply_key(reply), ask && !self.quitting.load(Ordering::Relaxed));
        let (got, asking) = {
            let mut x = self.extras.lock().unwrap();
            let got = x.get_or_queue(ExtraKind::Ending, id, key, ask, || turn_state_question(sum, reply));
            let asking = got.is_none() && x.queue.iter().any(|q| q.0 == ExtraKind::Ending && q.1 == id && q.2 == key);
            (got, asking)
        };
        if asking { self.pump_extras(); }
        (got.as_deref().and_then(parse_turn_state), asking)
    }

    /// A short note on the chat's finished turn (None until it is written, or when it can't be: no closing reply, helpers off).
    /// `on` = `extras_on()`, read once per state pass by the caller.
    pub(super) fn recap(&self, id: &str, sum: &Summary, touched: Option<&[String]>, on: bool) -> Option<String> {
        let reply = sum.reply_end.as_deref()?;
        let ask = on && !self.quitting.load(Ordering::Relaxed);
        let got = self.extras.lock().unwrap().get_or_queue(ExtraKind::Recap, id, reply_key(reply), ask, || recap_question(sum, reply, touched));
        if got.is_none() && ask { self.pump_extras(); }
        got
    }

    /// The helpers' one worker: the next queued question, one call at a time.
    pub(super) fn pump_extras(&self) {
        let mut x = self.extras.lock().unwrap();
        if x.busy || x.queue.is_empty() { return; }
        let (kind, id, key, text) = x.queue[0].clone();
        x.busy = true;
        drop(x);
        let me = self.arc();
        std::thread::spawn(move || {
            // The cap share may have been reached since it was queued.
            let res = if extras_on() { match kind {
                ExtraKind::Recap => ask_small(crate::anthropic::TEST_MODEL, RECAP_PROMPT, &text, 140).and_then(|t| parse_recap(&t)),
                ExtraKind::Area => ask_small(crate::anthropic::TEST_MODEL, AREA_PROMPT, &text, 30).and_then(|t| parse_area(&t)),
                ExtraKind::Wrap => ask_small(crate::anthropic::JUDGE_MODEL, WRAP_PROMPT, &text, 260).and_then(|t| parse_wrap(&t)),
                ExtraKind::Ending => ask_ending_text(&text),
            } } else { None };
            let shown: HashSet<String> = me.snapshot.read().unwrap().sessions.iter().map(|s| s.session_id.clone()).collect();
            let mut x = me.extras.lock().unwrap();
            let at = (kind, id.clone());
            match res {
                Some(t) => {
                    x.known.insert(at.clone(), (key, t));
                    x.failed.remove(&at);
                    if !shown.is_empty() { x.known.retain(|(k, i), _| *k == ExtraKind::Wrap || shown.contains(i)); } // chats no longer listed
                    write_json(&notes_file(), &x.to_json());
                }
                None => { x.failed.insert(at, key); }
            }
            x.queue.retain(|q| !(q.0 == kind && q.1 == id && q.2 == key));
            x.busy = false;
            drop(x);
            me.pump_extras();
            me.poke();
        });
    }

    fn pump_turn_states(&self) {
        let mut t = self.turn_states.lock().unwrap();
        if t.busy || t.queue.is_empty() { return; }
        let (id, key, text) = t.queue[0].clone();
        t.busy = true;
        drop(t);
        let me = self.arc();
        std::thread::spawn(move || {
            let res = ask_turn_state(&text);
            let live = me.live_ids.lock().unwrap().clone();
            let mut t = me.turn_states.lock().unwrap();
            match res {
                Some(w) => {
                    t.known.insert(id.clone(), (key, w));
                    t.failed.remove(&id);
                    if !live.is_empty() { t.known.retain(|k, _| live.contains(k)); } // closed chats don't show a wait
                    write_json(&turn_states_file(), &t.to_json());
                }
                None => { t.failed.insert(id.clone(), key); }
            }
            t.queue.retain(|q| !(q.0 == id && q.1 == key));
            t.busy = false;
            drop(t);
            me.pump_turn_states();
            me.poke();
        });
    }

    // ---------- quick side replies ----------
    /// A message went into `c`'s running turn (`Chat::inject`): start its side call unless one runs. Off the UI thread; the chat lock
    /// is held only to read and mark, never across the call. When it returns it starts the next one for messages sent meanwhile.
    pub(super) fn start_aside(&self, c: &ChatRef) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let (ask, sid, cwd, model, credit) = {
            let mut g = c.lock().unwrap();
            if g.credit && g.cap_hit { return; }
            let Some(ask) = g.take_aside() else { return };
            (ask, g.session_id.clone(), g.cwd.clone(), g.model.clone(), g.credit)
        };
        let (me, c) = (self.arc(), c.clone());
        std::thread::spawn(move || {
            // Billed like the chat: a credit chat's side call runs on the key (and counts toward the month), never past the cap.
            let key = if credit { crate::anthropic::chat_key() } else { None };
            let res = if credit && (key.is_none() || crate::anthropic::cap_reached()) { None } else { ask_aside(&sid, &cwd, model.as_deref(), key.as_deref(), aside_input(&ask)) };
            let reply = res.map(|(text, cost)| { if credit { crate::anthropic::record_chat_cost(cost); } text });
            c.lock().unwrap().aside_answered(&ask.ids, reply);
            me.feed_key.lock().unwrap().clear();
            me.poke();
            me.wake();
            me.start_aside(&c);
        });
    }

    // ---------- titles ----------
    pub(super) fn want_title(&self, id: &str, sum: &Summary) {
        if PASSIVE.load(Ordering::Relaxed) || is_unread(&titles_file()) { return; } // saved titles not read yet: asking again costs tokens
        // A long transcript's first read goes piece by piece, so the open chat's feed gets `transcripts` in between.
        let up = loop {
            let (up, more) = self.transcripts.lock().unwrap().prompts_step(&sum.file, crate::transcript::STATS_PIECE);
            if more { std::thread::sleep(Duration::from_millis(1)); continue; } // the lock isn't fair (see `phone_stats`)
            let Some(up) = up else { return }; // can't be read now: the next pass tries again
            break up;
        };
        let ai = sum.ai_title.clone().or(up.ai_title.clone());
        let custom = sum.custom_title.clone().or(up.custom_title.clone());
        let meta = if custom.is_some() { chat_meta(id) } else { Value::Null }; // a file read: before `titles` is taken
        let mut t = self.titles.lock().unwrap();
        if t.queue.iter().any(|q| q.0 == id) { return; }
        let entry = t.entry(id);
        if ai.is_some() && entry.is_null() { return; } // Claude Code already named it
        if let Some(c) = &custom {
            let hist: Vec<&str> = entry["history"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            if !hist.contains(&c.as_str()) && Some(c.as_str()) != vstr(&meta, "firstName") && Some(c.as_str()) != vstr(&meta, "name") { return; } // you named it
        }
        if up.count == 0 || !sum.feed.iter().any(|f| f.kind == FeedKind::Claude) { return; }
        let step = title_step(up.count);
        if step as u64 <= entry["step"].as_u64().unwrap_or(0) || entry["failedAt"].as_f64().unwrap_or(0.0) > now_ms() - 600e3 { return; }
        let mut asked: Vec<String> = vec![];
        for p in up.first.iter().chain(up.last.iter()) { if !asked.contains(p) { asked.push(p.clone()); } }
        let mut lines: Vec<String> = asked.into_iter().map(|p| format!("User: {p}")).collect();
        lines.extend(last_replies(sum, 3).into_iter().map(|r| format!("Claude: {r}")));
        t.queue.push((id.to_string(), step, lines.join("\n")));
        drop(t);
        self.pump_titles();
    }

    pub(super) fn pump_titles(&self) {
        let mut t = self.titles.lock().unwrap();
        if t.busy || t.queue.is_empty() { return; }
        let (id, step, convo) = t.queue[0].clone();
        t.busy = true;
        drop(t);
        let me = self.arc();
        std::thread::spawn(move || {
            let res = {
                let prompt = format!("Conversation:\n{convo}\n\nTitle:");
                crate::anthropic::route(
                    || crate::anthropic::messages(crate::anthropic::TEST_MODEL, TITLE_PROMPT, &prompt, 30).map(|r| r.0),
                    parse_title,
                    || {
                        let mut c = claude_cmd();
                        c.args(["-p", "--model", "haiku", "--tools", "", "--strict-mcp-config", "--setting-sources", "",
                            "--disable-slash-commands", "--no-session-persistence", "--effort", "low", "--system-prompt", TITLE_PROMPT])
                            .current_dir(std::env::temp_dir());
                        let (ok, stdout, _) = run_timeout(c, Some(prompt.clone()), 60)?;
                        if !ok { return None; }
                        parse_title(&String::from_utf8_lossy(&stdout))
                    })
            };
            // Every file is read and written with `titles` let go (the state pass takes it for each chat); `busy` stays set until the write is
            // done, so writes keep their order.
            let named = vstr(&chat_meta(&id), "name").map(String::from);
            let mut tl = me.titles.lock().unwrap();
            let prev = tl.mine.get(&id).cloned().unwrap_or(json!({}));
            if !tl.mine.is_object() { tl.mine = json!({}); }
            match &res {
                Some(title) => {
                    let mut hist: Vec<Value> = prev["history"].as_array().cloned().unwrap_or_default();
                    if let Some(n) = named { hist.push(json!(n)); }
                    hist.push(json!(title));
                    let n = hist.len(); let hist: Vec<Value> = hist.into_iter().skip(n.saturating_sub(12)).collect();
                    tl.mine[&id] = json!({ "title": title, "step": step, "at": now_ms(), "history": hist });
                }
                None => { let mut p = prev; if !p.is_object() { p = json!({}); } p["failedAt"] = json!(now_ms()); tl.mine[&id] = p; }
            }
            let mine = tl.mine.clone();
            drop(tl);
            if let Some(title) = res {
                if let Some(c) = me.chats.get(&id) { c.lock().unwrap().name = Some(title.clone()); }
                if chat_meta(&id).get("name").is_some() { chat_meta_set(&id, json!({ "name": title })); }
            }
            write_json(&titles_file(), &mine);
            let mut tl = me.titles.lock().unwrap();
            tl.queue.retain(|q| q.0 != id);
            tl.busy = false;
            drop(tl);
            me.pump_titles();
            me.poke();
        });
    }

    // ---------- actions (called from the UI thread; slow work goes to threads) ----------
    pub(super) fn is_live_elsewhere(&self, id: &str) -> bool {
        if self.chats.get(id).is_some_and(|c| c.lock().unwrap().alive) { return false; }
        fs::read_dir(sessions_dir()).into_iter().flatten().flatten().any(|e| {
            read_json(&e.path()).is_some_and(|s| vstr(&s, "sessionId") == Some(id) && super::state::session_runs(&s))
        })
    }

    /// May chat `id` be picked back up in `cwd`? Not in the place of its board step's worktree when something else is there, or nothing while the
    /// step's branch isn't merged (`worktree::own`).
    pub(super) fn may_resume_in(&self, id: &str, cwd: &str) -> Result<(), String> {
        let step = chat_meta(id)["boardStep"].as_u64().map(|x| x as u32).or_else(|| self.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id)?.board_step);
        let Some((project, step)) = step.and_then(|n| Some((crate::worktree::project_of(std::path::Path::new(cwd), n)?, n))) else { return Ok(()) };
        crate::worktree::own(project, step).map(|_| ())
    }

    /// `model` / `add_dirs` None = what this chat used last time (chat-meta), else Claude Code's default / none.
    pub(super) fn start_chat(&self, id: &str, resume: bool, cwd: &str, name: Option<String>, mode: Option<String>, model: Option<String>, add_dirs: Option<Vec<String>>) -> Result<ChatRef, String> {
        if resume { self.may_resume_in(id, cwd)?; }
        let known = chat_meta_known();
        let meta = chat_meta(id);
        let given = [("permissionMode", mode.is_some()), ("name", name.is_some() && !resume), ("model", model.is_some()), ("addDirs", add_dirs.is_some()), ("cwd", !resume)];
        let mode = mode.or(vstr(&meta, "permissionMode").map(Into::into)).unwrap_or_else(|| "auto".into());
        let name = name.or(vstr(&meta, "name").map(Into::into));
        let model = model.or(vstr(&meta, "model").map(Into::into)).filter(|m| !m.is_empty());
        let effort = vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from);
        let add_dirs: Vec<String> = add_dirs.unwrap_or_else(|| meta_dirs(&meta)).into_iter().filter(|d| is_dir(d) && !same_path(d, cwd)).collect();
        let mut save = json!({ "rested": false, "permissionMode": mode, "name": name, "cwd": cwd, "model": model.clone().unwrap_or_default(), "addDirs": add_dirs });
        // The chat's saved settings couldn't be read: the defaults used instead (a resumed chat's name is the one shown, its folder
        // the last one in its transcript) must not replace them.
        if let (false, Some(m)) = (known, save.as_object_mut()) { for (k, _) in given.iter().filter(|g| !g.1) { m.remove(*k); } }
        chat_meta_set(id, save);
        // Set once when a board step starts the chat (`chat_send_now`); every resume runs as the same agent.
        let agent = vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from);
        let terminal = meta_terminal(&meta); // set once at creation (`chat_send_now_t`), kept for every resume
        // Plan or API credit: the chat's own choice, else the global default; never the key without a saved key or past this month's cap.
        let run = crate::anthropic::resolve_chat(vstr(&meta, "billing"));
        match run {
            crate::anthropic::Resolved::NoKey => self.toast("No API key is saved, so this chat runs on your plan", true),
            crate::anthropic::Resolved::CapReached => self.toast("This month's API credit cap is reached, so this chat runs on your plan. Raise the cap in the API key menu to use credit again.", true),
            _ => {}
        }
        let (on_change, on_remap, on_unsent) = self.chat_hooks();
        self.chats.start(StartOpts { session_id: id.into(), resume, cwd: cwd.into(), name, permission_mode: mode, model, effort, add_dirs, agent, terminal, credit: run.credit(), deny_mcp: self.deny_mcp_for(cwd), pics: self.pics_of(id), on_remap: Some(on_remap), on_unsent: Some(on_unsent) }, on_change)
    }

    /// The messages with pictures sent to chat `id` since the app started (`Chat::note_pics`); every process of the chat adds to the same list.
    pub(super) fn pics_of(&self, id: &str) -> crate::attach::SentPics { self.pics.lock().unwrap().entry(id.to_string()).or_default().clone() }

    /// User-scope MCP servers a chat started in `cwd` must not load: the project's Off ones and the Auto ones it hasn't used lately (`mcp.rs`).
    pub(super) fn deny_mcp_for(&self, cwd: &str) -> Vec<String> {
        let all: Vec<String> = self.snapshot.read().unwrap().projects.iter().map(|p| p.path.clone()).collect();
        let project = project_key(&self.snapshot.read().unwrap().projects, cwd);
        let Some(p) = project.as_deref() else { return vec![] };
        let set = crate::mcp::set_for(&crate::mcp::load_choices(), p);
        let calls = crate::mcp::calls_for(crate::mcp::used().as_ref(), p, &all.iter().map(String::as_str).collect::<Vec<_>>());
        crate::mcp::denied(&crate::mcp::user_servers(), &set, calls.as_ref(), Some(p))
    }

    /// Set a project's MCP servers: server -> On (true) / Off (false); servers left out are Auto. Running chats keep theirs until they start again.
    pub fn set_project_mcp(&self, project: &str, set: HashMap<String, bool>) {
        if PASSIVE.load(Ordering::Relaxed) { return; }
        let project = project.to_string();
        self.job(move |b| {
            match crate::mcp::save_set(&project, &set) {
                Ok(()) => {
                    let cwds: Vec<String> = b.chats.all().iter().filter_map(|c| { let g = c.lock().unwrap(); g.alive.then(|| g.cwd.clone()) }).collect();
                    let projects = b.snapshot.read().unwrap().projects.clone();
                    let live = cwds.iter().filter(|cwd| project_key(&projects, cwd).is_some_and(|k| norm_path(&k) == norm_path(&project))).count();
                    b.toast(if live > 0 { format!("MCP servers saved. New chats here use them; {live} open chat{} keep{} the old set until closed and started again.", if live == 1 { "" } else { "s" }, if live == 1 { "s" } else { "" }) } else { "MCP servers saved: chats here start with them from now on".into() }, false);
                }
                Err(e) => b.toast(e, true),
            }
            b.poke();
            b.wake();
        });
    }

    /// Does this live chat's process bill the wrong side for what is chosen now? A credit chat leaves the key as soon as the choice is Plan,
    /// the key is gone or the month's cap is reached; a plan chat moves to credit only when the chat itself says "API credit"
    /// (one that follows the global default changes when it next starts).
    pub(super) fn billing_stale(&self, id: &str, c: &ChatRef) -> bool {
        let credit = c.lock().unwrap().credit;
        let pref = vstr(&chat_meta(id), "billing").map(String::from);
        crate::anthropic::billing_stale(credit, pref.as_deref(), crate::anthropic::resolve_chat(pref.as_deref()))
    }

    /// Restart a chat on the billing chosen now (same session, the conversation carries on). Messages queued behind a cap-held turn are
    /// handed to the new process in order. Not for a chat that is mid-turn.
    pub(super) fn switch_billing(&self, id: &str, c: &ChatRef) -> Result<ChatRef, String> {
        let (host, queued) = c.lock().unwrap().take_queue();
        let r = self.restart_chat(id, c);
        if queued.is_empty() { return r; }
        // The old host's saved queue still holds them, in case this app ends here. It goes before the first one is sent, so none is sent twice.
        let dir = crate::chathost::hosts_dir();
        let left = match &r { Ok(n) => { crate::chat::remove_queue(&dir, &host); n.lock().unwrap().send_all(queued) } Err(_) => queued };
        if !left.is_empty() {
            let u = Unsent { session_id: id.into(), queue: left, sending: vec![] };
            if self.hand_back(&u) { crate::chat::remove_queue(&dir, &host); } else { crate::chat::write_queue(&dir, &host, &u); }
        }
        r
    }

    /// Messages a chat never got to send go back into its message box, with a toast. false = quitting: the window won't pick them
    /// up any more, so their file has to stay for the next start. Not on the UI thread (decodes images, reads chat-meta).
    pub(super) fn hand_back(&self, u: &Unsent) -> bool {
        let (text, images, lost) = unsent_draft(u);
        let name = vstr(&chat_meta(&u.session_id), "name").map(|n| clip(n, 40)).unwrap_or_else(|| if u.session_id == "new" { "New chat" } else { "A chat" }.into());
        if self.quitting.load(Ordering::Relaxed) { return false; }
        self.untold(&u.session_id);
        self.give_back(&u.session_id, my_edits::given_back(u.sending.iter().chain(&u.queue)));
        self.failed_sends.lock().unwrap().push((u.session_id.clone(), text, images));
        self.toast(unsent_note(&name, u, lost), true);
        true
    }

    /// The chat can be restarted now: nothing running or waiting on you (a queue only waits when the cap is holding it).
    pub(super) fn idle_for_restart(c: &ChatRef) -> bool { let g = c.lock().unwrap(); !g.busy && g.pending.is_empty() && (g.queue.is_empty() || g.cap_hit) }

    /// Set where a chat runs: "credit", "plan", or "" to follow the global default. The key is only in a process's environment at launch,
    /// so an idle running chat is restarted (same session); a busy one changes at its next message after this turn.
    pub fn set_chat_billing(&self, id: &str, pref: &str) {
        if self.demo_chat(id) { return; }
        let (id, pref) = (id.to_string(), pref.to_string());
        self.job(move |b| {
            chat_meta_set(&id, json!({ "billing": pref }));
            let label = match pref.as_str() { "credit" => "API credit", "plan" => "plan", _ => "the default" };
            if pref == "credit" {
                match crate::anthropic::resolve_chat(Some("credit")) {
                    crate::anthropic::Resolved::NoKey => b.toast("No API key is saved, so this chat stays on your plan", true),
                    crate::anthropic::Resolved::CapReached => b.toast("This month's API credit cap is reached, so this chat stays on your plan. Raise the cap in the API key menu.", true),
                    _ => {}
                }
            }
            match b.running(&id) {
                None => {
                    if let Some(c) = b.resting(&id) { c.lock().unwrap().credit = crate::anthropic::resolve_chat(Some(&pref).filter(|p| !p.is_empty()).map(|p| p.as_str())).credit(); }
                    b.toast(format!("Run on {label} saved: used when this chat starts again"), false)
                }
                Some(c) if !b.billing_stale(&id, &c) => b.toast(format!("Run on {label} saved"), false),
                Some(c) if !Self::idle_for_restart(&c) => b.toast(format!("Run on {label} saved: Claude is mid-turn, so it applies with your next message after this turn"), false),
                Some(c) => match b.switch_billing(&id, &c) {
                    Ok(_) => b.toast(format!("Run on {label}: Claude restarted for this chat; the conversation carries on."), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            b.wake();
        });
    }

    /// What a chat calls when it changes / when its session id is remapped / with messages it could not send.
    pub(super) fn chat_hooks(&self) -> (Arc<dyn Fn() + Send + Sync>, OnRemap, OnUnsent) {
        let me = self.me.clone();
        // Every streamed line of every running chat lands here: the fast lane looks (at most ~30 times a second) and wakes the window
        // only when an open chat's feed, a running tool call (`live_code`, any chat's) or the busy count / pending requests moved.
        // Streamed reply text of a chat nobody has open repaints nothing.
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { if let Some(b) = me.upgrade() { b.skip_wake(); b.live_poke(); } });
        let me = self.me.clone();
        let on_remap: OnRemap = Arc::new(move |old: &str, new: &str| { if let Some(b) = me.upgrade() { b.on_remap(old, new); } });
        let me = self.me.clone();
        let on_unsent: OnUnsent = Arc::new(move |u: &Unsent| me.upgrade().is_some_and(|b| b.hand_back(u)));
        (on_change, on_remap, on_unsent)
    }

    /// Dashboard start: find the chat hosts still running (`hosts/*.json`), drop the files of dead ones, and reattach
    /// the rest as dashboard chats with their saved chat-meta (name, mode, model, folders; the board step is read from
    /// chat-meta by `build_state` as for any chat). Messages still queued in a host that is gone go back to their message box.
    /// Runs on its own thread beside the state thread's first pass, which waits for it before the first rebuild.
    pub(super) fn reattach_hosts(&self) {
        let dir = crate::chathost::hosts_dir();
        let hosts = crate::chat::scan_hosts(&dir, &pid_alive, &crate::chat::ping_host);
        for (host, u) in crate::chat::dead_queues(&dir) {
            if !self.chats.runs_host(&host) && (u.is_empty() || self.hand_back(&u)) { crate::chat::remove_queue(&dir, &host); }
        }
        for h in hosts {
            let Some(hc) = h.chat.clone() else { eprintln!("chat host {} runs a chat that can't be identified; left alone", h.host_id); continue };
            if self.chats.get(&hc.session_id).is_some() { continue; }
            let meta = chat_meta(&hc.session_id);
            if meta["rested"] == true {
                // Its Claude has ended, the host only lingers: a chat closed for being idle, below.
                if claude_ended(&dir, &h.host_id) { continue; }
                chat_meta_set(&hc.session_id, json!({ "rested": false })); // the kill never got there: it is a running chat again
            }
            let cwd = vstr(&meta, "cwd").filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| hc.cwd.clone());
            let mode = vstr(&meta, "permissionMode").map(String::from).or(hc.permission_mode.clone()).unwrap_or_else(|| "auto".into());
            let model = vstr(&meta, "model").map(String::from).or(hc.model.clone()).filter(|m| !m.is_empty());
            let add_dirs: Vec<String> = meta_dirs(&meta).into_iter().filter(|d| !same_path(d, &cwd)).collect();
            let (on_change, on_remap, on_unsent) = self.chat_hooks();
            let opts = StartOpts { session_id: hc.session_id.clone(), resume: true, cwd, name: vstr(&meta, "name").map(Into::into), permission_mode: mode, model, effort: vstr(&meta, "effort").filter(|e| !e.is_empty()).map(String::from), add_dirs, agent: vstr(&meta, "agent").filter(|a| !a.is_empty()).map(String::from), terminal: meta_terminal(&meta), credit: hc.credit, deny_mcp: vec![], pics: self.pics_of(&hc.session_id), on_remap: Some(on_remap), on_unsent: Some(on_unsent) };
            self.chats.reattach(&dir, &h, hc, opts, on_change);
        }
        // Chats closed for being idle are open for the user: they are back too, without a process.
        for (id, m) in chat_meta_all().as_object().into_iter().flatten().filter(|(_, m)| m["rested"] == true) {
            let Some(cwd) = vstr(m, "cwd").filter(|c| is_dir(c)) else { continue };
            if self.kept.lock().unwrap().deleted.contains_key(id) { continue; }
            let text = |k: &str| vstr(m, k).filter(|x| !x.is_empty()).map(String::from);
            let c = crate::chat::Chat::resting(id.clone(), cwd.into(), text("name"), text("permissionMode").unwrap_or_else(|| "auto".into()), text("model"), meta_dirs(m), m["startedAt"].as_f64().unwrap_or(0.0), crate::anthropic::resolve_chat(vstr(m, "billing")).credit());
            self.chats.map.lock().unwrap().entry(id.clone()).or_insert(c);
        }
    }

    /// Claude reported a different session id than the one we started the chat with: follow it.
    pub(super) fn on_remap(&self, old: &str, new: &str) {
        // Carry the chat's name/mode over to the new id (no locks held here). First of all: whoever knows the new id may save something for it, and then
        // the old settings would stay behind.
        let meta = chat_meta(old);
        if meta.as_object().is_some_and(|m| !m.is_empty()) && chat_meta(new).as_object().is_none_or(|m| m.is_empty()) { chat_meta_set(new, meta); }
        { let mut m = self.phone_remap.lock().unwrap(); if m.len() > 500 { m.clear(); } m.insert(old.to_string(), new.to_string()); }
        { let mut q = self.select_queue.lock().unwrap(); for x in q.iter_mut() { if x == old { *x = new.to_string(); } } }
        { let mut p = self.pics.lock().unwrap(); if let Some(v) = p.remove(old) { p.insert(new.to_string(), v); } }
        let was_selected = { let mut sel = self.selected.lock().unwrap(); let hit = sel.iter().any(|x| x == old); for x in sel.iter_mut() { if x == old { *x = new.to_string(); } } hit };
        if was_selected { self.select_queue.lock().unwrap().push(new.to_string()); }
        self.with_my_edits(|m| m.rename(old, new));
        self.links.lock().unwrap().rename_chat(old, new);
        { let mut t = self.link_told.lock().unwrap(); *t = t.drain().map(|(a, b)| (if a == old { new.to_string() } else { a }, if b == old { new.to_string() } else { b })).collect(); }
        { let mut p = self.plans.lock().unwrap(); if p.projects.values().flat_map(|m| m.values()).flatten().any(|x| x.chat.as_deref() == Some(old)) { Arc::make_mut(&mut p).rename_chat(old, new); } }
        self.save_links(); self.save_plans();
        self.feed_key.lock().unwrap().clear();
        self.poke();
        self.wake();
    }

    /// Send a message: to a running chat, by resuming a session here, or as a brand-new chat (session_id None).
    /// Returns at once; the work runs on the action worker. A new chat's id arrives via `take_select`,
    /// and a failure via `take_failed_sends` plus an error toast.
    /// `add_dirs`: extra folders for a brand-new chat (ignored for existing ones).
    pub fn chat_send(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, draft_key: &str) {
        self.chat_send_e(session_id, text, images, cwd, mode, model, add_dirs, None, draft_key)
    }

    /// Like `chat_send`, with the effort level picked for a new chat.
    pub fn chat_send_e(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, draft_key: &str) {
        self.chat_send_area(session_id, text, images, cwd, mode, model, add_dirs, effort, String::new(), draft_key)
    }

    /// `chat_send_e` that also files a brand-new chat under `area` (of project `cwd`) once it has started: the area goes with
    /// this very send, so no other chat started at the same moment can take it.
    pub fn chat_send_area(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, area: String, draft_key: &str) {
        self.chat_send_area_t(session_id, text, images, cwd, mode, model, add_dirs, effort, area, false, draft_key)
    }

    /// `chat_send_area` with the new-chat panel's "Run commands in a visible terminal" switch (`terminal`, only for a brand-new chat).
    #[allow(clippy::too_many_arguments)]
    pub fn chat_send_area_t(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, area: String, terminal: bool, draft_key: &str) {
        self.chat_send_job(session_id, text, images, cwd, mode, model, add_dirs, effort, area, terminal, draft_key, true)
    }

    /// Send to a chat, but if it is mid-turn the message waits in its queue until the turn ends (no side reply): Ctrl+Enter on a busy chat.
    pub fn chat_queue(&self, session_id: &str, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, draft_key: &str) {
        self.chat_send_job(Some(session_id), text, images, cwd, None, None, vec![], None, String::new(), false, draft_key, false)
    }

    /// `aside`: see `chat_send_now_x`.
    #[allow(clippy::too_many_arguments)]
    fn chat_send_job(&self, session_id: Option<&str>, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, effort: Option<String>, area: String, terminal: bool, draft_key: &str, aside: bool) {
        if session_id.is_some_and(|i| self.demo_chat(i)) || cwd.is_some_and(|c| c.starts_with(r"C:\demo\")) { return; }
        let (sid, cwd) = (session_id.map(String::from), cwd.map(String::from));
        let n = self.outbox.put((draft_key.to_string(), text.to_string(), images));
        self.job(move |b| {
          if let Some(id) = &sid { b.wait_my_edits(id); }
          let Some((key, orig, images)) = b.outbox.take(n) else { return }; // (kept for the next start: the app is quitting)
          // Quitting: no Claude is started any more (it can take longer than the app waits, and "stop chats" would end it at once).
          let ready = || sid.as_deref().and_then(|i| Some((i, b.chats.get(i)?))).is_some_and(|(i, c)| { let open = { let g = c.lock().unwrap(); g.alive && !g.rested }; open && !b.restart_first(i, &c) });
          let r = if b.quitting.load(Ordering::Relaxed) && !ready() { Err("Catz Code is quitting".to_string()) }
              else { b.chat_send_now_x(sid.as_deref(), &orig, &images, cwd.as_deref(), mode, model, add_dirs, None, effort, terminal, true, aside) };
          match r {
            Ok(id) => {
                if sid.is_none() && !area.is_empty() { if let Some(p) = cwd.as_deref() { b.chat_set_topic(&id, p, &area); } }
                b.user_spoke(&id); b.wake() // a new chat's id is already in select_queue
            }
            // The window won't pick up a failed send any more.
            Err(_) if b.quitting.load(Ordering::Relaxed) && !PASSIVE.load(Ordering::Relaxed) => keep_unsent(&crate::chathost::hosts_dir(), &[(key, orig, images)]),
            Err(e) => {
                b.failed_sends.lock().unwrap().push((key, orig, images));
                b.toast(e, true);
                b.wake();
            }
          }
        });
    }

    pub(super) fn chat_send_now(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, select: bool) -> Result<String, String> {
        self.chat_send_now_e(session_id, text, images, cwd, mode, model, add_dirs, agent, None, select)
    }

    /// `effort`: `--effort` level for a brand-new chat (None / empty = Claude Code's default); existing chats keep their saved one.
    pub(super) fn chat_send_now_e(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, effort: Option<String>, select: bool) -> Result<String, String> {
        self.chat_send_now_t(session_id, text, images, cwd, mode, model, add_dirs, agent, effort, false, select)
    }

    /// `terminal`: a brand-new chat runs its commands in a visible terminal (saved in chat-meta, so every resume and reattach keeps it).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chat_send_now_t(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, effort: Option<String>, terminal: bool, select: bool) -> Result<String, String> {
        self.chat_send_now_x(session_id, text, images, cwd, mode, model, add_dirs, agent, effort, terminal, select, false)
    }

    /// A running chat's Claude must be restarted before it gets its next message.
    fn restart_first(&self, id: &str, c: &ChatRef) -> bool {
        // Folders changed while Claude was mid-turn: they only apply at launch.
        let stale = { let g = c.lock().unwrap(); g.add_dirs != meta_dirs(&chat_meta(id)).into_iter().filter(|d| is_dir(d) && !same_path(d, &g.cwd)).collect::<Vec<_>>() };
        // Billing changed (or the cap was reached) since this process started: queued messages go along.
        (stale && !is_mid_turn(c)) || (self.billing_stale(id, c) && Self::idle_for_restart(c))
    }

    /// Wait until the process of a chat closed for being idle has ended. Err = its message can't go: the app quits (which waits only 2 s for this
    /// thread, and keeps the message then), the user closed the chat (`chat_stop`), or the process doesn't end.
    fn wait_rested(&self, c: &ChatRef) -> Result<(), String> {
        let t = Instant::now();
        loop {
            if self.quitting.load(Ordering::Relaxed) { return Err("Catz Code is quitting".into()); }
            let (alive, rested) = { let g = c.lock().unwrap(); (g.alive, g.rested) };
            if !rested { return Err(CLOSED_MEANWHILE.into()); }
            if !alive { return Ok(()); }
            if t.elapsed() > Duration::from_secs(10) { return Err("Claude for this chat is still closing. Send again in a moment.".into()); }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// `aside`: a message you typed. To a chat mid-turn it goes in at once with a quick side reply (`Chat::inject`, `start_aside`)
    /// instead of waiting in the queue. Board, link and gate sends pass false: they queue behind the turn as before.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chat_send_now_x(&self, session_id: Option<&str>, text: &str, images: &[crate::attach::Image], cwd: Option<&str>, mode: Option<String>, model: Option<String>, add_dirs: Vec<String>, agent: Option<String>, effort: Option<String>, terminal: bool, select: bool, aside: bool) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() && images.is_empty() { return Err("Type a message first".into()); }
        let existing = session_id.and_then(|id| self.chats.get(id));
        // Closed for being idle: a new process takes the message, once the old one has ended (never two on one session).
        let rested = existing.clone().filter(|c| !c.lock().unwrap().want());
        if let Some(c) = &rested { self.wait_rested(c)?; }
        let chat = match (session_id, existing) {
            (Some(id), Some(c)) if c.lock().unwrap().alive => {
                if self.restart_first(id, &c) { self.switch_billing(id, &c)? } else { c }
            }
            (Some(id), prev) => {
                if self.is_live_elsewhere(id) { return Err("That session is still open in another window. Reply there or use the claude.ai link.".into()); }
                let snap = self.snapshot.read().unwrap().clone();
                let known = snap.sessions.iter().find(|s| s.session_id == id);
                let cwd = cwd.map(String::from).or(known.map(|k| k.cwd.clone())).unwrap_or_default();
                self.may_resume_in(id, &cwd)?; // (first: it knows the way back to a worktree that is gone)
                if !is_dir(&cwd) { return Err("Folder not found for this session".into()); }
                let (prev_name, prev_mode) = match &prev { Some(p) => { let g = p.lock().unwrap(); (g.name.clone(), Some(g.permission_mode.clone())) } None => (None, None) };
                let name = prev_name.or(vstr(&chat_meta(id), "name").map(Into::into)).or(known.map(|k| k.name.clone()));
                let c = self.start_chat(id, true, &cwd, name, mode.or(prev_mode), None, None)?;
                // Closed by the user while it started: it stays closed.
                if rested.is_some_and(|r| !r.lock().unwrap().rested) {
                    // Gone before the next job: "Reopen" knows only the process before this one, and must not meet this one.
                    if let Some(n) = self.chat_close_quiet(id) { crate::chat::Chats::wait_ended(&n, Duration::from_secs(10)); }
                    return Err(CLOSED_MEANWHILE.into());
                }
                c
            }
            (None, _) => {
                let cwd = cwd.unwrap_or("");
                if !is_dir(cwd) { return Err("Pick a project folder".into()); }
                let id = new_uuid();
                // `start_chat` reads the agent from chat-meta, so resumes keep it too.
                if let Some(a) = agent.filter(|a| !a.is_empty()) { chat_meta_set(&id, json!({ "agent": a })); }
                if let Some(e) = effort.filter(|e| !e.is_empty()) { chat_meta_set(&id, json!({ "effort": e })); }
                if terminal { chat_meta_set(&id, json!({ "terminal": true })); }
                self.start_chat(&id, false, cwd, None, mode, model, Some(add_dirs))?
            }
        };
        // Linked chats learn once how to reach their peer: the note rides on the next prompt.
        let (note, told) = session_id.map(|id| self.link_note(id)).unwrap_or_default();
        let snap = self.snapshot.read().unwrap().clone();
        let (id, first_name, injected) = {
            let mut g = chat.lock().unwrap();
            // Like the Claude app: an unnamed chat takes its title from your first message.
            let first_name = if g.name.is_none() {
                let n = if text.is_empty() { if images.len() > 1 { format!("{} images", images.len()) } else { "Image".into() } } else { clip(text, 48) };
                g.name = Some(n.clone()); Some(n)
            } else { None };
            // What the user changed in this chat's files. (Not with a command, which has to stand alone: the next message takes it.)
            let mine = if my_edits::is_command(text) { vec![] } else { self.with_my_edits(|m| m.take(&[session_id.unwrap_or(""), &g.session_id])) };
            let content = my_edits::with_note(crate::attach::content(&format!("{note}{text}"), images), &mine);
            // Who else is at work in this project, when that is news to this chat.
            let others = if my_edits::is_command(text) { None } else { working::note_for(&snap, &g.cwd, &[session_id.unwrap_or(""), &g.session_id]) };
            let news = others.as_ref().filter(|o| { let told = self.working_told.lock().unwrap(); let old = told.get(&g.session_id); o.1.iter().any(|id| old.is_none_or(|t| !t.contains(id))) });
            // Nobody else: whoever starts next is news.
            if others.is_none() && !my_edits::is_command(text) { self.untold(&g.session_id); }
            let content = match news { Some((n, _)) => working::with_note(content, n), None => content };
            g.note_pics(&content, images.iter().map(crate::attach::Image::small).collect());
            let sent = if aside { g.inject(content, text) } else { g.send(content).map(|_| false) };
            let injected = match sent { Ok(i) => i, Err(e) => { self.give_back(&g.session_id, mine); return Err(e); } };
            if let Some((_, ids)) = others { self.working_told.lock().unwrap().insert(g.session_id.clone(), ids); }
            // Queue a new chat for selection under its lock: a remap swaps the id under this lock too,
            // so either we read the new id or on_remap rewrites our queued old one.
            if session_id.is_none() && select { self.select_queue.lock().unwrap().push(g.session_id.clone()); }
            (g.session_id.clone(), first_name, injected)
        };
        if injected { self.start_aside(&chat); }
        if !told.is_empty() { self.link_told.lock().unwrap().extend(told); }
        // File write only after the chat lock is released.
        // A resumed chat only looks unnamed while its saved entry can't be read: that name must stay.
        let unnamed = || session_id.is_none() || (chat_meta_known() && vstr(&chat_meta(&id), "name").is_none());
        if let Some(n) = first_name.filter(|_| unnamed()) { chat_meta_set(&id, json!({ "name": n, "firstName": n })); }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        Ok(id)
    }

    pub fn chat_answer(&self, id: &str, request_id: &str, allow: bool, always: bool, message: Option<&str>) {
        if self.demo_chat(id) { return; }
        let r = match self.chats.get(id) { Some(c) => c.lock().unwrap().answer(request_id, allow, always, message), None => Err("That request is no longer waiting".into()) };
        if let Err(e) = r { self.toast(e, true); }
        // The main loop rebuilds the feed first when poked, so the card clears without waiting on build_state.
        self.feed_key.lock().unwrap().clear();
        self.poke();
    }

    pub fn chat_interrupt(&self, id: &str) {
        if self.demo_chat(id) { return; }
        if let Some(c) = self.chats.get(id) { self.stop_turn(&c, false); self.toast("Stopping…", false); }
    }

    /// `/now`: stop the current turn and send this message next (the interrupted turn's result releases it).
    /// Not busy: same as a normal send.
    pub fn chat_send_now_interrupting(&self, id: &str, text: &str, images: Vec<crate::attach::Image>, cwd: Option<&str>, draft_key: &str) {
        if self.demo_chat(id) { return; }
        if let Some(c) = self.chats.get(id) { self.stop_turn(&c, true); }
        // Queued, not sent into the turn being stopped: the interrupted turn's result releases it, with no side reply.
        self.chat_queue(id, text, images, cwd, draft_key);
    }

    pub fn busy_chat_count(&self) -> usize { self.chats.all().iter().filter(|c| c.lock().unwrap().busy).count() }

    /// Interrupt every chat that is mid-turn (queued messages are dropped, like a single Stop).
    pub fn chat_interrupt_all(&self) {
        let mut n = 0;
        for c in self.chats.all() {
            if self.stop_turn(&c, true) { n += 1; }
        }
        self.toast(if n == 0 { "No chat is working".to_string() } else { format!("Pausing {n} chat{}…", if n == 1 { "" } else { "s" }) }, false);
        self.poke();
    }

    /// Remove a chat from the dashboard (home view ✕): stops it if it is ours, then hides it until it has new activity.
    /// The transcript stays on disk.
    pub fn chat_delete(&self, id: &str) {
        if let Some(name) = self.chats_delete_quiet(&[id.to_string()]).pop() { self.toast(format!("Deleted \"{}\" from the dashboard (its transcript stays on disk)", clip(&name, 40)), false); }
    }

    /// The sidebar's "Clear done": delete every one of these chats, one toast for all.
    pub fn chat_delete_many(&self, ids: &[String]) {
        let n = self.chats_delete_quiet(ids).len();
        if n > 0 { self.toast(format!("Deleted {n} finished chat{} from the dashboard (transcripts stay on disk)", if n == 1 { "" } else { "s" }), false); }
    }

    /// Deletes the chats without a toast, with one copy of the snapshot and one save for all; returns their names (demo chats are left out).
    fn chats_delete_quiet(&self, ids: &[String]) -> Vec<String> {
        let ids: HashSet<&str> = ids.iter().map(String::as_str).filter(|id| !self.demo_chat(id)).collect();
        if ids.is_empty() { return vec![]; }
        let (mut names, mut worktrees) = (vec![], vec![]);
        let snap = self.snapshot.read().unwrap().clone();
        for id in &ids {
            let s = snap.sessions.iter().find(|s| s.session_id == *id);
            names.push(s.map(|s| s.name.clone()).unwrap_or_default());
            // The board step's git worktree this chat ran in, if it did: read before the chat is dropped from the list.
            worktrees.extend(s.and_then(|s| { let p = project_key(&snap.projects, &s.cwd)?; chat_worktree(&p, &s.cwd, s.board_step).map(|n| (p, n)) }));
            self.chat_stop(id);
        }
        { let mut k = self.kept.lock().unwrap(); for id in &ids { k.kept.remove(*id); k.deleted.insert(id.to_string(), now_ms()); } }
        self.with_my_edits(|m| m.take(&ids.iter().copied().collect::<Vec<_>>()));
        let peers: Vec<(String, String)> = self.links.lock().unwrap().links.iter().filter(|l| ids.contains(l.a.as_str()) || ids.contains(l.b.as_str())).map(|l| (l.a.clone(), l.b.clone())).collect();
        // File IO (kept list, links) off the UI thread.
        self.job(move |b| { b.save_kept(); for (x, y) in peers { b.link_remove(&x, &y); } });
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone(); snap.sessions.retain(|s| !ids.contains(s.session_id.as_str())); *w = Arc::new(snap); }
        self.wake();
        self.poke();
        for (project, step) in worktrees { self.worktree_cleanup(project, step); }
        names
    }

    /// A chat of board step `step` was deleted from the dashboard: remove the step's git worktree and its merged branch when the board is
    /// done with them (`worktree_done_with`, then `worktree::remove_merged`: never forced, all or nothing, only a branch that is merged).
    /// A closed chat keeps its worktree: it can still be picked back up there.
    /// Own thread: git runs, and the deleted chat's process needs a moment to leave the folder, so it tries a few times.
    pub(super) fn worktree_cleanup(&self, project: String, step: u32) {
        if PASSIVE.load(Ordering::Relaxed) || self.quitting.load(Ordering::Relaxed) { return; }
        let me = self.me.clone();
        std::thread::spawn(move || {
            for attempt in 0..6 {
                std::thread::sleep(Duration::from_secs(if attempt == 0 { 1 } else { 3 }));
                let Some(b) = me.upgrade() else { return };
                if PASSIVE.load(Ordering::Relaxed) || b.quitting.load(Ordering::Relaxed) { return; }
                let snap = b.snapshot.read().unwrap().clone();
                let Some(key) = snap.boards.keys().find(|k| same_path(k, &project)).cloned() else { return };
                let dir = crate::worktree::dir(std::path::Path::new(&key), step).to_string_lossy().into_owned();
                let cwds: Vec<&str> = snap.sessions.iter().map(|s| s.cwd.as_str()).collect();
                if !worktree_done_with(snap.boards.get(&key).and_then(|bd| bd.step(step)), snap.board_auto.checks.get(&key).and_then(|c| c.get(&step)), &dir, &cwds) { return; }
                let name = snap.boards.get(&key).map_or_else(|| super::board_ops::sref(step), |bd| bd.step_ref(step));
                match crate::worktree::remove_merged(std::path::Path::new(&key), step) {
                    crate::worktree::Cleanup::Removed => { b.toast(format!("Step {}: its worktree and branch {} were removed (the work is in the main tree)", name, crate::worktree::branch_name(step)), false); b.poke(); return; }
                    crate::worktree::Cleanup::Nothing => return,
                    crate::worktree::Cleanup::InUse if attempt < 5 => {}
                    crate::worktree::Cleanup::InUse => { b.toast(format!("Step {}'s worktree was kept: something is still open in {dir}", name), false); return; }
                    crate::worktree::Cleanup::Kept(why) => { b.toast(format!("Step {}'s worktree was kept: {why}", name), false); return; }
                }
            }
        });
    }

    pub fn chat_close(&self, id: &str) {
        if self.demo_chat(id) { return; }
        let cut = self.chat_working(id);
        let name = self.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id).map(|s| s.name.clone());
        let was = self.chat_close_quiet(id);
        let name = name.filter(|n| !n.trim().is_empty()).or_else(|| was.as_ref().and_then(|c| c.lock().unwrap().name.clone())).unwrap_or_default();
        // Not one of ours (deleted meanwhile): nothing was stopped, so nothing to start again.
        let Some(was) = was else { self.toast("That chat isn't running here any more", false); return self.poke(); };
        let reopen = Some(Reopen { id: id.into(), name: name.clone(), was: Some(was), cut });
        self.toasts.lock().unwrap().push(Toast { text: closed_text(&name), error: false, at: Instant::now(), reopen });
        self.wake();
        self.poke();
    }

    /// The id a chat has now (its session id is remapped on init), when it still runs here.
    pub fn running_id(&self, id: &str) -> Option<String> {
        let mut id = id.to_string();
        for _ in 0..4 {
            if self.chats.get(&id).is_some() { return Some(id); }
            id = self.phone_remap.lock().unwrap().get(&id).cloned()?;
        }
        None
    }

    /// Closing this chat now would cut something off: a turn, a prompt that waits for an answer, queued messages or running subagents.
    pub fn chat_working(&self, id: &str) -> bool {
        self.chats.get(id).is_some_and(|c| is_mid_turn(&c))
            || self.snapshot.read().unwrap().sessions.iter().any(|s| s.session_id == id && s.live && (s.level == Level::Busy || s.agents_running > 0))
    }

    /// The closed toast's "Reopen": the chat's Claude starts again on the same session (no message is sent) and the chat opens.
    pub fn chat_reopen(&self, r: &Reopen) {
        if self.demo_chat(&r.id) { return; }
        let r = r.clone();
        self.job(move |b| {
            if b.quitting.load(Ordering::Relaxed) { return; }
            let running = || b.chats.get(&r.id).is_some_and(|c| c.lock().unwrap().alive);
            let Some(was) = &r.was else { return };
            // Never two claudes on one session: the closed one has to be gone first.
            if !running() && !crate::chat::Chats::wait_ended(was, Duration::from_secs(10)) { return b.toast(format!("\"{}\" is still closing. Type to it in a moment to pick it back up.", clip(&r.name, 40)), true); }
            // Typed to meanwhile: it runs already, only show it.
            if !running() {
                if b.is_live_elsewhere(&r.id) { return b.toast("That session is still open in another window", true); }
                let (cwd, name, mode) = { let g = was.lock().unwrap(); (g.cwd.clone(), g.name.clone(), g.permission_mode.clone()) };
                if !is_dir(&cwd) { return b.toast("Folder not found for this session", true); }
                // What was picked since it closed is in chat-meta and wins over what it ran with.
                let meta = chat_meta(&r.id);
                let name = vstr(&meta, "name").map(String::from).or(name);
                let mode = vstr(&meta, "permissionMode").map_or(mode, String::from);
                // Deleted after it was closed: wanted again, or it would run without a row.
                if b.kept.lock().unwrap().deleted.remove(&r.id).is_some() { b.save_kept(); }
                if b.quitting.load(Ordering::Relaxed) { return; } // the wait above can outlast a quit, which stops only the chats it knows
                if let Err(e) = b.start_chat(&r.id, true, &cwd, name, Some(mode), None, None) { return b.toast(e, true); }
                b.toast(reopened_text(&r.name, r.cut), false);
            }
            b.select_queue.lock().unwrap().push(r.id.clone());
            b.feed_key.lock().unwrap().clear();
            b.poke();
            b.wake();
        });
    }

    /// Ends the chat's process if it is ours (returned: it may take a moment to be gone) and lists it as closed; the snapshot still shows it as it was.
    fn chat_stop(&self, id: &str) -> Option<ChatRef> {
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped here, before we lock the chat
        let mut entry = None;
        if let Some(c) = &removed { let mut g = c.lock().unwrap(); entry = Some(json!({ "sessionId": id, "cwd": g.cwd, "name": g.name, "startedAt": g.started_at })); g.rested = false; g.kill(); }
        // Put it straight into the cached closed list instead of forcing a full transcript rescan per close:
        // closing many chats in a row used to rescan every project folder each time and the rows flickered.
        if let Some(e) = entry { self.closed.lock().unwrap().add(e); }
        if removed.is_some() { let id = id.to_string(); self.job(move |_| if chat_meta(&id)["rested"] == true { chat_meta_set(&id, json!({ "rested": false })) }); }
        removed
    }

    /// Once a minute, after a state pass: end the `claude` of chats that have been idle for an hour (`Chat::rest`), on a thread (it reads files and
    /// asks the hosts).
    pub(super) fn rest_tick(&self) {
        if PASSIVE.load(Ordering::Relaxed) || !self.ui_says.lock().unwrap().as_ref().is_some_and(|u| u.close_idle) { return; }
        { let mut at = self.rest_looked.lock().unwrap(); if at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) { return; } *at = Some(Instant::now()); }
        let me = self.me.clone();
        std::thread::spawn(move || if let Some(b) = me.upgrade() { b.rest_idle(); });
    }

    pub(super) fn rest_idle(&self) {
        use crate::chat::StayOpen;
        for c in self.chats.all() {
            let (id, host) = { let g = c.lock().unwrap(); if !g.alive || g.busy || g.signs.quiet_since.is_none_or(|q| now_ms() - q < crate::chat::REST_AFTER_MS) { continue; } (g.session_id.clone(), g.host_id().to_string()) };
            // The host is asked only when nothing else keeps the chat open.
            let around = self.around(&id);
            if crate::chat::stay_open(&c.lock().unwrap().idle_in(around, None)) != Some(StayOpen::Unknown("its programs")) { continue; }
            let Some(info) = crate::chathost::read_info(&crate::chathost::hosts_dir(), &host).filter(crate::chathost::host_alive) else { continue };
            let procs = crate::chathost::ask_procs(&info, Duration::from_secs(2));
            let around = self.around(&id); // (again: asking takes a moment)
            if self.quitting.load(Ordering::Relaxed) || !self.ui_says.lock().unwrap().as_ref().is_some_and(|u| u.close_idle) { return; }
            if c.lock().unwrap().rest(now_ms(), around, procs).is_some() { continue; }
            eprintln!("chat {id}: idle for an hour, its Claude is closed until the next message");
            // For the next start of the dashboard (`reattach_hosts`), unless the chat runs again or was closed by now.
            let same = || self.chats.get(&id).is_some_and(|n| Arc::ptr_eq(&n, &c));
            if same() { let at = c.lock().unwrap().started_at; chat_meta_set(&id, json!({ "rested": true, "startedAt": at })); if !same() { chat_meta_set(&id, json!({ "rested": false })); } }
            self.poke();
        }
    }
    fn around(&self, id: &str) -> crate::chat::Around {
        let (snap, ui) = (self.snapshot.read().unwrap().clone(), self.ui_says.lock().unwrap().clone());
        let asking = self.extras.lock().unwrap().queue.iter().any(|q| q.0 == ExtraKind::Ending && q.1 == id);
        around_of(&snap, id, ui.as_ref(), asking, super::state::jobs_running(&self.transcripts, id))
    }

    fn chat_close_quiet(&self, id: &str) -> Option<ChatRef> {
        let was = self.chat_stop(id);
        // Show it closed right away; the full state rebuild (slow) confirms it a moment later.
        { let mut w = self.snapshot.write().unwrap(); let mut snap = (**w).clone();
          if let Some(s) = snap.sessions.iter_mut().find(|s| s.session_id == id) { s.live = false; s.is_our_chat = false; s.level = Level::Done; s.label = "Closed".into(); s.agents_running = 0; }
          *w = Arc::new(snap); }
        self.wake();
        was
    }

    pub fn set_chat_mode(&self, id: &str, mode: &str) {
        if self.demo_chat(id) { return; }
        let (jid, jmode) = (id.to_string(), mode.to_string());
        self.job(move |_| chat_meta_set(&jid, json!({ "permissionMode": jmode })));
        if let Some(c) = self.chats.get(id) {
            let alive = { let mut g = c.lock().unwrap(); g.permission_mode = mode.into(); g.alive };
            let msg = if alive { "Permission mode saved; it applies the next time this chat starts" } else { "Permission mode saved" };
            self.toast(msg, false);
        }
    }

    /// Chat `id` if its process runs, and isn't being ended for being idle (`Chat::rest`): then a change counts from its next message, like
    /// for a closed chat. A restart for it would only start a Claude nobody talks to.
    fn running(&self, id: &str) -> Option<ChatRef> { self.chats.get(id).filter(|c| { let g = c.lock().unwrap(); g.alive && !g.rested }) }
    fn resting(&self, id: &str) -> Option<ChatRef> { self.chats.get(id).filter(|c| c.lock().unwrap().rested) }

    /// Switch a chat's model ("" = default). A running chat switches from its next turn, without restarting.
    pub fn set_chat_model(&self, id: &str, model: &str) {
        if self.demo_chat(id) { return; }
        let (id, model) = (id.to_string(), model.to_string());
        // On the job worker: the settings files are read for "Default", never on the UI thread or under the chat lock.
        self.job(move |b| {
            chat_meta_set(&id, json!({ "model": model }));
            let label = crate::models::label(&model);
            // "Default" on a live process: asking for no model may not reset it, so switch to what the settings name (if any).
            let alive = b.chats.get(&id).is_some_and(|c| {
                let cwd = c.lock().unwrap().cwd.clone();
                let want = if model.is_empty() { crate::util::default_model_setting(&cwd) } else { Some(model.clone()) };
                let mut g = c.lock().unwrap();
                if g.rested { g.model = want; return true; } // its next process starts with it
                g.alive && g.set_model(want.as_deref()).is_ok()
            });
            b.toast(if alive { format!("Switched to {label}: it answers from your next message") } else { format!("{label} saved: used when this chat starts again") }, false);
            b.feed_key.lock().unwrap().clear();
            b.poke();
        });
    }

    /// Set a chat's effort level ("" = default). `--effort` is a launch flag, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets it the next time it starts.
    pub fn set_chat_effort(&self, id: &str, effort: &str) {
        if self.demo_chat(id) { return; }
        let (id, effort) = (id.to_string(), effort.to_string());
        self.job(move |b| {
            chat_meta_set(&id, json!({ "effort": effort }));
            let label = if effort.is_empty() { "default".to_string() } else { effort.clone() };
            match b.running(&id) {
                None => b.toast(format!("Effort {label} saved: used when this chat starts again"), false),
                Some(c) if is_mid_turn(&c) => b.toast(format!("Effort {label} saved: Claude is mid-turn, so it applies the next time this chat starts"), false),
                Some(c) => match b.restart_chat(&id, &c) {
                    Ok(_) => b.toast(format!("Effort {label}: Claude restarted for this chat; the conversation carries on."), false),
                    Err(e) => b.toast(e, true),
                },
            }
            b.feed_key.lock().unwrap().clear();
            b.poke();
            b.wake();
        });
    }

    /// Set a chat's extra folders. Claude only takes these at launch, so an idle running chat is restarted
    /// (same session, the conversation carries on); a busy one gets them the next time it starts.
    pub fn set_chat_dirs(&self, id: &str, dirs: Vec<String>) {
        if self.demo_chat(id) { return; }
        let id = id.to_string();
        self.job(move |b| b.save_chat_dirs(&id, dirs));
    }
    /// More folders for the chat in `cwd`, besides those saved for it by the time this runs.
    pub fn add_chat_dirs(&self, id: &str, picked: Vec<String>, cwd: &str) {
        if self.demo_chat(id) { return; }
        let (id, cwd) = (id.to_string(), cwd.to_string());
        self.job(move |b| {
            let mut dirs = meta_dirs(&chat_meta(&id));
            let had = dirs.len();
            for d in picked { if !same_path(&d, &cwd) && !dirs.iter().any(|x| same_path(x, &d)) { dirs.push(d); } }
            if dirs.len() != had { b.save_chat_dirs(&id, dirs); }
        });
    }
    fn save_chat_dirs(&self, id: &str, dirs: Vec<String>) {
        chat_meta_set(id, json!({ "addDirs": dirs }));
        match self.running(id) {
            None => self.toast("Folders saved: used when this chat starts again", false),
            Some(c) if is_mid_turn(&c) => self.toast("Folders saved: Claude is mid-turn, so they apply with your next message after this turn", false),
            Some(c) => match self.restart_chat(id, &c) {
                Ok(_) => self.toast(format!("Folders updated ({} extra). Claude restarted for this chat; the conversation carries on.", dirs.len()), false),
                Err(e) => self.toast(e, true),
            },
        }
        self.feed_key.lock().unwrap().clear();
        self.poke();
        self.wake();
    }

    /// Restart a running, idle chat in place (same session, `--resume`) so it picks up its saved folders.
    pub(super) fn restart_chat(&self, id: &str, c: &ChatRef) -> Result<ChatRef, String> {
        let (cwd, name, mode) = { let g = c.lock().unwrap(); (g.cwd.clone(), g.name.clone(), g.permission_mode.clone()) };
        self.may_resume_in(id, &cwd)?; // (before the running one is ended)
        let removed = self.chats.map.lock().unwrap().remove(id); // map guard dropped before we lock the chat
        let old = removed.unwrap_or_else(|| c.clone());
        old.lock().unwrap().kill();
        // Never two claudes on one session: the new one starts only once the old one has really exited (lock not held while waiting).
        if !crate::chat::Chats::wait_ended(&old, Duration::from_secs(10)) { return Err("Claude for this chat didn't stop in time, so it wasn't restarted. Try again in a moment.".into()); }
        self.start_chat(id, true, &cwd, name, Some(mode), None, None)
    }

}

/// Has the `claude` of this host, which was to be ended, ended? Its host answers for its programs only while it runs; after that it can take some
/// seconds to say so in its exit file, waited for here.
fn claude_ended(dir: &std::path::Path, host: &str) -> bool {
    let t = Instant::now();
    loop {
        if crate::chathost::read_exit(dir, host).is_some() { return true; }
        let Some(info) = crate::chathost::read_info(dir, host).filter(crate::chathost::host_alive) else { return true };
        if t.elapsed() > Duration::from_secs(6) || crate::chathost::ask_procs(&info, Duration::from_secs(2)).is_some() { return false; }
        std::thread::sleep(Duration::from_millis(100));
    }
}

const CLOSED_MEANWHILE: &str = "The chat was closed, so your message wasn't sent. Send it again to open the chat.";

/// What the app knows of chat `id` that keeps its process open (`chat::stay_open`). `asking`: the second look at its "done" isn't through.
fn around_of(snap: &Snapshot, id: &str, ui: Option<&UiSays>, asking: bool, jobs: usize) -> crate::chat::Around {
    use crate::board::{CheckPhase, TaskState};
    let s = snap.sessions.iter().find(|s| s.session_id == id);
    // A step's check, review and merge are over when the step is done and nothing is left of them, or only that they passed.
    let step_waits = s.and_then(|s| {
        if s.board_step.is_none() || s.board_gone { return Some(false); }
        let board = project_key(&snap.projects, &s.cwd).filter(|p| snap.boards.get(p).is_some_and(|b| b.errors.iter().all(|e| snap.board_why.get(p) == Some(e))))?; // (a file that is only behind a link now: its old steps still tell)
        let Some((n, t)) = snap.board_tasks.get(&board)?.iter().find(|(_, t)| t.session.as_deref() == Some(id)) else { return Some(false) }; // (the step has a newer chat)
        let check = snap.board_auto.checks.get(&board).and_then(|c| c.get(n));
        Some(t.state != TaskState::Done || check.is_some_and(|c| !matches!(c.phase, CheckPhase::Passed)))
    });
    crate::chat::Around { doubt: s.map(|s| asking || s.level != Level::Ready || s.wait != Wait::None), jobs: Some(jobs), step_waits,
        unsent: ui.and_then(|u| u.unsent.as_ref()).map(|u| u.contains(id)), on_screen: ui.map(|u| u.on_screen.contains(id)) }
}

#[cfg(test)]
mod rest_tests {
    use super::*;

    /// Each reason from the app around an idle chat, and what isn't known.
    #[test]
    fn what_the_app_knows_keeps_a_chat_open() {
        use crate::board::{parse, CheckPhase as P, StepCheck, Task, TaskState as T};
        let ui = UiSays { close_idle: true, unsent: Some(HashSet::from(["typed".to_string()])), on_screen: HashSet::from(["shown".to_string()]) };
        let snap = |id: &str| Snapshot { sessions: vec![super::super::state::notice_tests::chat(id, Level::Ready)], ..Default::default() };
        let of = |s: &Snapshot, ui: Option<&UiSays>, asking: bool| { let a = around_of(s, &s.sessions[0].session_id, ui, asking, 0); (a.doubt, a.step_waits, a.unsent, a.on_screen) };
        let (no, yes) = (Some(false), Some(true));
        assert_eq!(of(&snap("a"), Some(&ui), false), (no, no, no, no));
        assert_eq!(of(&snap("a"), None, false), (no, no, None, None), "nothing from the window yet");
        assert_eq!(of(&snap("a"), Some(&UiSays { unsent: None, ..ui.clone() }), false).2, None, "a picture is still being read");
        assert_eq!(of(&snap("typed"), Some(&ui), false).2, yes);
        assert_eq!(of(&snap("shown"), Some(&ui), false).3, yes);
        assert_eq!(of(&snap("a"), Some(&ui), true).0, yes, "the second look");
        let gone = around_of(&snap("a"), "b", Some(&ui), false, 2);
        assert_eq!((gone.doubt, gone.step_waits, gone.jobs), (None, None, Some(2)), "not in the list");
        for (level, wait) in [(Level::You, Wait::Reply("x".into())), (Level::Ready, Wait::On("x".into())), (Level::Busy, Wait::None)] { let mut s = snap("a"); (s.sessions[0].level, s.sessions[0].wait) = (level, wait); assert_eq!(of(&s, Some(&ui), false).0, yes); }
        // A step's chat.
        let step = |state: T, session: &str, phase: Option<P>| {
            let mut s = snap("a");
            (s.sessions[0].board_step, s.sessions[0].cwd) = (Some(1), r"C:\made\up".into());
            s.projects = vec![Project { name: "up".into(), path: r"C:\made\up".into() }];
            s.boards = HashMap::from([(r"C:\made\up".to_string(), Arc::new(parse("# Board: t\n\n## [ ] 1. one\nFiles: a.rs\n")))]);
            s.board_tasks = HashMap::from([(r"C:\made\up".to_string(), HashMap::from([(1, Task { state, session: Some(session.into()) })]))]);
            if let Some(phase) = phase { s.board_auto.checks = HashMap::from([(r"C:\made\up".to_string(), HashMap::from([(1, StepCheck { phase, attempt: crate::gate::Attempt { restarts: 0, effort: None, model: None, fixes: 0, reruns: 0, asks: 0, resumes: 0 }, retries: 0, command: String::new(), result: None, at: 0.0 })]))]); }
            s
        };
        let waits = |s: Snapshot| of(&s, Some(&ui), false).1;
        assert_eq!((waits(step(T::Done, "a", None)), waits(step(T::Done, "a", Some(P::Passed)))), (no, no));
        for p in [P::Queued, P::Running, P::Reviewing, P::Fixing, P::Paused("stopped".into())] { assert_eq!(waits(step(T::Done, "a", Some(p))), yes); }
        assert_eq!(waits(step(T::Check, "a", None)), yes, "its check is about to start");
        assert_eq!(waits(step(T::Check, "newer", None)), no);
        let mut s = step(T::Done, "a", None); s.boards.clear();
        assert_eq!(waits(s), None, "the board can't be read");
        let bad = |errors: &[&str]| { let mut s = step(T::Done, "a", None); let k = r"C:\made\up".to_string(); let mut b = (*s.boards[&k]).clone(); b.errors = errors.iter().map(|e| e.to_string()).collect(); s.boards.insert(k.clone(), Arc::new(b)); s.board_why.insert(k, "a link".into()); waits(s) };
        assert_eq!((bad(&["a link"]), bad(&["a link", "Step 1 appears twice"])), (no, None), "behind a link the steps from before tell, a broken file doesn't");
    }

    #[test]
    fn an_idle_chat_is_closed_and_the_next_message_resumes_it() {
        use std::os::windows::process::CommandExt;
        let home = std::env::temp_dir().join(format!("catz-rest-{}", new_uuid()));
        fs::create_dir_all(home.join(".claude").join("projects")).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "backend::chats::rest_tests::rest_in_a_home_of_its_own", "--ignored", "--nocapture"])
            .env("USERPROFILE", &home).env("CATZ_SHELL_HOME", &home).env("CLAUDE_BIN", home.join("no-claude.exe")).creation_flags(crate::util::CREATE_NO_WINDOW).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    #[ignore = "started by an_idle_chat_is_closed_and_the_next_message_resumes_it, with a home of its own"]
    fn rest_in_a_home_of_its_own() {
        let Some(home) = std::env::var_os("CATZ_SHELL_HOME").map(PathBuf::from) else { return };
        assert_eq!(crate::util::home(), home);
        let cwd = home.join("game").to_string_lossy().into_owned();
        fs::create_dir_all(&cwd).unwrap();
        fs::write(projects_file(), projects_to_json(&[Project { name: "game".into(), path: cwd.clone() }]).to_string()).unwrap();
        let (b, id) = (Backend::new(Arc::new(|| {})), "11111111-2222-4333-8444-666666666666");
        let row = || { b.build_state(false); b.snapshot.read().unwrap().sessions.iter().find(|s| s.session_id == id).map(|s| (s.live, s.is_our_chat, s.level, s.label.clone())) };
        let open = Some((true, true, Level::Ready, "Done".to_string()));
        let c = b.start_chat(id, false, &cwd, Some("Walls".into()), None, None, Some(vec![])).unwrap();
        let t = Instant::now(); while !c.lock().unwrap().signs.done { assert!(t.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        let aside = crate::chat::Aside { id: 1, uuid: "u".into(), text: "how far?".into(), ts: 1.0, state: crate::chat::AsideState::Done, reply: Some(("Half.".into(), 2.0)) };
        c.lock().unwrap().asides.push(aside.clone());
        assert_eq!(row(), open);
        // Kept open: nothing heard from the window, the setting off, text in its box, on screen.
        let says = UiSays { close_idle: true, unsent: Some(HashSet::new()), on_screen: HashSet::new() };
        let (one, rested) = (HashSet::from([id.to_string()]), |c: &ChatRef| c.lock().unwrap().rested);
        for u in [None, Some(UiSays { close_idle: false, ..says.clone() }), Some(UiSays { unsent: Some(one.clone()), ..says.clone() }), Some(UiSays { on_screen: one, ..says.clone() })] {
            *b.ui_says.lock().unwrap() = u.clone(); b.rest_idle(); assert!(!rested(&c), "{u:?}");
        }
        // (Looked at again until it is closed, as the app does every minute: on a busy PC a host can answer too late, and then the chat stays open.)
        let rest = |c: &ChatRef| { let t = Instant::now(); while !rested(c) { b.rest_idle(); assert!(rested(c) || t.elapsed() < Duration::from_secs(20), "{:?}", crate::chat::stay_open(&c.lock().unwrap().idle_in(b.around(id), None))); } };
        *b.ui_says.lock().unwrap() = Some(says); rest(&c);
        // Sent while the process ends: a new one gets it, with the feed's side replies.
        assert_eq!(b.chat_send_now(Some(id), "and the roof", &[], None, None, None, vec![], None, false), Ok(id.to_string()));
        let n = b.chats.get(id).unwrap();
        assert!(!c.lock().unwrap().alive && !Arc::ptr_eq(&n, &c));
        { let g = n.lock().unwrap(); assert!(g.alive && !g.rested && g.asides == [aside.clone()] && g.name.as_deref() == Some("Walls")); }
        let log = crate::chathost::log_path(&crate::chathost::hosts_dir(), n.lock().unwrap().host_id());
        let t = Instant::now(); while !fs::read_to_string(&log).unwrap_or_default().contains("and the roof") { assert!(t.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        // Closed again (its last turn made to say "done" an hour ago): the row stays, also after a restart of the dashboard, until the user closes it.
        // (Its answer is read when it isn't busy and no longer "done": the line it starts with ends a turn too, and that one says "done".)
        let t = Instant::now(); while { let g = n.lock().unwrap(); g.busy || g.signs.done } { assert!(t.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        { let mut g = n.lock().unwrap(); g.settled_for_test(now_ms() - 61.0 * 60e3); }
        assert_eq!(row(), open);
        rest(&n);
        assert!(crate::chat::Chats::wait_ended(&n, Duration::from_secs(20)));
        assert_eq!(row(), open);
        let began = n.lock().unwrap().started_at;
        b.chats.map.lock().unwrap().clear();
        b.reattach_hosts();
        assert_eq!(row(), open);
        let c = b.chats.get(id).unwrap();
        { let g = c.lock().unwrap(); assert_eq!((g.name.as_deref(), g.credit), (Some("Walls"), false)); assert!((g.started_at - began).abs() < 1.0, "(JSON may move its last digit)"); }
        // An ended background job with its id, or a session file whose process id another program has now, doesn't take its row.
        b.bg_list.lock().unwrap().push(json!({ "sessionId": id, "id": "job", "kind": "background", "state": "stopped" }));
        fs::create_dir_all(sessions_dir()).unwrap();
        let (file, me) = (sessions_dir().join("1.json"), std::process::id());
        let began = crate::chathost::process_started(me).unwrap();
        fs::write(&file, json!({ "sessionId": id, "pid": me, "procStart": (began - 1).to_string() }).to_string()).unwrap();
        assert!(!b.is_live_elsewhere(id)); assert_eq!(row(), open);
        fs::write(&file, json!({ "sessionId": id, "pid": me, "procStart": began.to_string() }).to_string()).unwrap();
        assert!(b.is_live_elsewhere(id)); assert_eq!(row().map(|r| r.1), Some(false), "really taken up in a terminal");
        fs::remove_file(&file).unwrap();
        // What is picked now counts from the next message; no process starts for it.
        b.set_chat_effort(id, "high"); b.set_chat_model(id, "claude-made-up"); b.set_chat_dirs(id, vec![]); b.set_chat_billing(id, "plan");
        assert!(super::super::flush_jobs(&b.jobs, Duration::from_secs(20)));
        assert!(Arc::ptr_eq(&b.chats.get(id).unwrap(), &c) && rested(&c) && c.lock().unwrap().model.as_deref() == Some("claude-made-up"));
        // While its process ends: a linked chat's message waits, a change starts nothing, and a message typed goes back when the app quits or the user closes the chat.
        c.lock().unwrap().alive = true;
        assert_eq!(b.chat_busy(id), Some(true));
        b.set_chat_effort(id, "low"); assert!(super::super::flush_jobs(&b.jobs, Duration::from_secs(20)));
        assert!(Arc::ptr_eq(&b.chats.get(id).unwrap(), &c) && rested(&c));
        // (Held here and in the list; a send that waits holds it twice more.)
        let send = || { let b = b.clone(); let t = std::thread::spawn(move || b.chat_send_now(Some(id), "wait", &[], None, None, None, vec![], None, false)); let from = Instant::now(); while Arc::strong_count(&c) < 4 { assert!(from.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(5)); } std::thread::sleep(Duration::from_millis(200)); assert!(!t.is_finished()); t };
        let t = send(); b.quitting.store(true, Ordering::Relaxed);
        assert_eq!(t.join().unwrap(), Err("Catz Code is quitting".into())); b.quitting.store(false, Ordering::Relaxed);
        let t = send(); b.chat_close(id);
        assert_eq!(t.join().unwrap(), Err(CLOSED_MEANWHILE.into()));
        let t = Instant::now(); while chat_meta(id)["rested"] == true { assert!(t.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        assert!(b.chats.get(id).is_none());
        // Marked as closed for being idle, but the app ended before its process was told: it runs, so it is an open chat like any other.
        let id = "11111111-2222-4333-8444-777777777777";
        b.start_chat(id, false, &cwd, Some("Roof".into()), None, None, Some(vec![])).unwrap();
        chat_meta_set(id, json!({ "rested": true }));
        b.chats.map.lock().unwrap().clear();
        b.reattach_hosts();
        { let c = b.chats.get(id).unwrap(); let g = c.lock().unwrap(); assert!(g.alive && !g.rested); }
        assert_eq!(chat_meta(id)["rested"], false);
        // Told, and the host only lingers: closed for being idle, so still open for the user.
        let c = b.chats.get(id).unwrap();
        let (dir, host) = (crate::chathost::hosts_dir(), c.lock().unwrap().host_id().to_string());
        assert!(!claude_ended(&dir, &host));
        chat_meta_set(id, json!({ "rested": true }));
        c.lock().unwrap().kill();
        let t = Instant::now(); while !claude_ended(&dir, &host) { assert!(t.elapsed() < Duration::from_secs(20)); std::thread::sleep(Duration::from_millis(20)); }
        b.chats.map.lock().unwrap().clear();
        b.reattach_hosts();
        assert!(rested(&b.chats.get(id).unwrap()) && chat_meta(id)["rested"] == true);
    }
}

#[cfg(test)]
mod unsent_tests {
    use super::*;

    #[test]
    fn a_closed_chat_is_named_and_a_cut_turn_is_told() {
        assert_eq!(closed_text("Cave noise"), "Closed \"Cave noise\"");
        assert_eq!(closed_text(" "), "Closed a chat with no name yet");
        assert_eq!(reopened_text("Cave noise", false), "Reopened \"Cave noise\"");
        assert!(reopened_text("Cave noise", true).ends_with("tell it to carry on"));
    }

    /// A new chat's first message, sent while quitting, comes back whole at the next start, for the box it was typed in.
    #[test]
    fn a_message_kept_while_quitting_is_found_at_the_next_start() {
        let dir = std::env::temp_dir().join(format!("catz-keep-unsent-{}", new_uuid()));
        let png = crate::attach::from_bytes(&crate::attach::test_png([1, 2, 3]), "a.png").unwrap();
        let m = |key: &str, text: &str, images| (key.to_string(), text.to_string(), images);
        keep_unsent(&dir, &[m("s1", "do this", vec![]), m("new", "build me a game", vec![png]), m("s1", "no, do that instead", vec![])]);
        let mut dead = crate::chat::dead_queues(&dir);
        dead.sort_by(|a, b| a.1.session_id.cmp(&b.1.session_id));
        let got: Vec<_> = dead.iter().map(|(_, u)| { let (text, images, lost) = unsent_draft(u); (u.session_id.as_str(), text, images.len(), lost) }).collect();
        assert_eq!(got, [("new", "build me a game".to_string(), 1, 0), ("s1", "do this\n\nno, do that instead".to_string(), 0, 0)]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Handed-back messages become one draft in the order they were written, images included, and the toast says which may have gone out.
    #[test]
    fn unsent_messages_become_one_draft() {
        let png = crate::attach::from_bytes(&crate::attach::test_png([1, 2, 3]), "a.png").unwrap();
        let u = Unsent { session_id: "s".into(), queue: vec![crate::attach::content("look", &[png]), json!([{ "type": "image", "source": { "data": "!" } }])], sending: vec![json!("first")] };
        let (text, images, lost) = unsent_draft(&u);
        assert_eq!((text.as_str(), images.len(), lost), ("first\n\nlook", 1, 1));
        let note = unsent_note("Fix it", &u, lost);
        assert!(note.starts_with("Fix it: 2 queued messages were not sent. 1 message may or may not") && note.ends_with("1 image could not be put back."), "{note}");
        let note = unsent_note("Fix it", &Unsent { sending: vec![], queue: vec![json!("x")], ..u }, 0);
        assert_eq!(note, "Fix it: 1 queued message was not sent. The text is back in the chat's message box.");
    }
}

#[cfg(test)]
mod aside_live {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// Spends tokens (one Haiku turn around a 40 s `sleep`, plus two side calls, on the plan; ask first): `cargo test aside_live -- --ignored --nocapture`.
    /// Side calls on a chat whose tool call is still running, one of text only and one with a picture, answer fast, the turn goes on, and the forks
    /// leave no session behind. The picture's reply must name the eye colour: the test folder's name alone could give the cat away.
    /// Its own test session (in a temp folder's project dir) is removed at the end.
    #[test]
    #[ignore]
    fn aside_live() {
        let png = crate::attach::from_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/cat-512.png")).unwrap();
        let pic_blocks: Vec<Value> = crate::attach::content("", &[png]).as_array().unwrap().iter().filter(|b| vstr(b, "type") == Some("image")).cloned().collect();
        assert_eq!(pic_blocks.len(), 1);
        let dir = std::env::temp_dir().join(format!("catz-aside-live-{}", new_uuid()));
        fs::create_dir_all(&dir).unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let mut main = claude_cmd();
        main.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--model", "haiku", "--allowedTools", "Bash", "--strict-mcp-config", "--setting-sources", ""])
            .current_dir(&dir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let mut child = main.spawn().expect("claude starts");
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", json!({ "type": "user", "message": { "role": "user", "content": "Use the Bash tool to run exactly `sleep 40 && echo finished`, then reply with one short sentence saying it finished." } })).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || { for l in BufReader::new(out).lines().map_while(Result::ok) { if let Ok(v) = serde_json::from_str::<Value>(&l) { if tx.send(v).is_err() { break; } } } });
        let (mut sid, mut running, t) = (None, false, Instant::now());
        while !running && t.elapsed() < Duration::from_secs(90) {
            let Ok(v) = rx.recv_timeout(Duration::from_secs(90)) else { break };
            if vstr(&v, "type") == Some("system") && vstr(&v, "subtype") == Some("init") { sid = vstr(&v, "session_id").map(String::from); }
            if vstr(&v, "type") == Some("assistant") && v["message"]["content"].as_array().is_some_and(|c| c.iter().any(|b| vstr(b, "type") == Some("tool_use"))) { running = true; }
        }
        let sid = sid.expect("init line");
        assert!(running, "the Bash call started");
        std::thread::sleep(Duration::from_secs(3));
        let ask = |text: &str, images: Vec<Value>| {
            let t = Instant::now();
            let got = ask_aside(&sid, &cwd, Some("haiku"), None, aside_input(&crate::chat::AsideAsk { ids: vec![1], texts: vec![text.into()], blocks: images }));
            (got, t.elapsed().as_secs_f64())
        };
        // Both at once, so both fit in the 40 s.
        let (plain, pic) = std::thread::scope(|s| {
            let pic = s.spawn(|| ask("What is on this picture, and what colour are the eyes?", pic_blocks));
            (ask("how's it going?", vec![]), pic.join().unwrap())
        });
        println!("text only: {:.1}s {:?}\nwith a picture: {:.1}s {:?}", plain.1, plain.0, pic.1, pic.0);
        let ended = std::iter::from_fn(|| rx.try_recv().ok()).any(|v| vstr(&v, "type") == Some("result"));
        // The forks saved nothing: this folder's project dir holds only the main session; no live-session entry names another session here.
        let proj = fs::read_dir(projects_dir()).unwrap().flatten().map(|e| e.path()).find(|p| p.join(format!("{sid}.jsonl")).is_file());
        let saved: Vec<String> = proj.iter().flat_map(|p| fs::read_dir(p).unwrap().flatten()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".jsonl")).collect();
        let stray: Vec<String> = fs::read_dir(sessions_dir()).into_iter().flatten().flatten().filter_map(|e| read_json(&e.path()))
            .filter(|s| vstr(s, "cwd").is_some_and(|c| same_path(c, &cwd)) && vstr(s, "sessionId") != Some(sid.as_str())).map(|s| s.to_string()).collect();
        let _ = child.kill(); let _ = child.wait();
        if let Some(p) = &proj { if p.file_name().is_some_and(|n| n.to_string_lossy().contains("catz-aside-live")) { let _ = fs::remove_dir_all(p); } }
        let _ = fs::remove_dir_all(&dir);
        println!("saved sessions: {saved:?}; stray live sessions: {stray:?}");
        let check = |what: &str, (got, secs): (Option<(String, f64)>, f64)| {
            let (reply, cost) = got.unwrap_or_else(|| panic!("no side reply ({what})"));
            assert!(!reply.to_lowercase().contains("interrupt"), "says the running call was interrupted ({what}): {reply}");
            assert!(secs < 30.0, "slow ({what}): {secs:.1}s");
            println!("{what}: cost ${cost:.5}");
            reply.to_lowercase()
        };
        check("text only", plain);
        let seen = check("with a picture", pic);
        assert!(seen.contains("cat") && seen.contains("green"), "doesn't say what is on the picture: {seen}");
        assert!(!ended, "the main turn was still running");
        assert_eq!(saved, [format!("{sid}.jsonl")], "only the main session was saved");
        assert!(stray.is_empty(), "{stray:?}");
    }
}
