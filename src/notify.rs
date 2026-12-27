//! Phone alerts through ntfy (https://ntfy.sh or a self-hosted server). Off by default.
//! Settings live under the "notify" key of `phone.json`: { enabled, url, showNames, boards }.
//! The default message is generic ("A chat needs you"); project/title leave the LAN only with `showNames`.
//! Posts go through `curl.exe` (ships with Windows 10+, handles https) on a worker thread, at most one per `MIN_GAP`;
//! alerts that come sooner wait and go out joined into one when the gap is over.
use crate::backend::Level;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MIN_GAP: Duration = Duration::from_secs(10);
const SETTINGS_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings { pub enabled: bool, pub url: String, pub show_names: bool, pub boards: bool }

impl Settings {
    fn from_value(v: &Value) -> Settings {
        let n = v.get("notify").cloned().unwrap_or(Value::Null);
        Settings {
            enabled: n.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            url: n.get("url").and_then(Value::as_str).unwrap_or("").trim().to_string(),
            show_names: n.get("showNames").and_then(Value::as_bool).unwrap_or(false),
            boards: n.get("boards").and_then(Value::as_bool).unwrap_or(false),
        }
    }
    /// Only http(s) URLs are ever posted to.
    fn usable(&self) -> bool { self.enabled && (self.url.starts_with("https://") || self.url.starts_with("http://")) && self.url.len() > 8 }
}

fn file() -> std::path::PathBuf { data_dir().join("phone.json") }

pub fn load() -> Settings { Settings::from_value(&read_json(&file()).unwrap_or(Value::Null)) }

/// Save the settings, keeping every other key of phone.json (a file we can't parse is left alone).
pub fn save(s: &Settings) {
    let p = file();
    let mut f = match read_json(&p) { Some(v) if v.is_object() => v, None if !p.exists() => json!({}), _ => return };
    f["notify"] = json!({ "enabled": s.enabled, "url": s.url, "showNames": s.show_names, "boards": s.boards });
    write_json(&p, &f);
    // Only the settings: the levels and the waiting alerts stay.
    if let Some(st) = STATE.lock().unwrap().as_mut() { st.settings = Settings::from_value(&f); st.loaded = Instant::now(); }
}

/// One thing worth a push.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert { /** The chat id; for a board its project's path. */ pub id: String, pub project: String, /** the chat's name; for a board the error in its file that stopped it ("" = it paused) */ pub title: String, pub board: bool }

/// Pure rule: an alert for every chat whose level just became `You` (it was something else before).
/// A chat seen for the first time never alerts (so a restart or enabling doesn't flood). Ids that vanished are forgotten.
pub fn chat_alerts(prev: &mut HashMap<String, Level>, now: &[(String, String, String, Level)]) -> Vec<Alert> {
    let mut out = vec![];
    for (id, project, title, level) in now {
        if *level == Level::You && prev.get(id).is_some_and(|p| *p != Level::You) {
            out.push(Alert { id: id.clone(), project: project.clone(), title: title.clone(), board: false });
        }
        prev.insert(id.clone(), *level);
    }
    prev.retain(|id, _| now.iter().any(|(i, ..)| i == id));
    out
}

/// Pure rule: an alert when a board goes from running to paused. `now` = (project path, project name, paused);
/// the path is the key, because two projects can share a name.
pub fn board_alerts(prev: &mut HashMap<String, bool>, now: &[(String, String, bool)]) -> Vec<Alert> {
    let mut out = vec![];
    for (path, project, paused) in now {
        if *paused && prev.get(path) == Some(&false) { out.push(Alert { id: path.clone(), project: project.clone(), title: String::new(), board: true }); }
        prev.insert(path.clone(), *paused);
    }
    prev.retain(|p, _| now.iter().any(|(q, ..)| q == p));
    out
}

/// (title, body) for a batch of alerts; names only when `show_names`.
pub fn message(alerts: &[Alert], show_names: bool) -> (String, String) {
    let chats: Vec<&Alert> = alerts.iter().filter(|a| !a.board).collect();
    let boards: Vec<&Alert> = alerts.iter().filter(|a| a.board).collect();
    let mut parts: Vec<String> = vec![];
    if !chats.is_empty() {
        parts.push(if show_names {
            chats.iter().map(|a| if a.title.is_empty() { format!("{} needs you", a.project) } else { format!("{}: {} needs you", a.project, a.title) }).collect::<Vec<_>>().join("\n")
        } else if chats.len() == 1 { "A chat needs you".into() } else { format!("{} chats need you", chats.len()) });
    }
    let (boards, broken): (Vec<&Alert>, Vec<&Alert>) = boards.into_iter().partition(|a| a.title.is_empty());
    if !broken.is_empty() {
        parts.push(if show_names {
            broken.iter().map(|a| format!("Board stopped: {}: {}", a.project, a.title)).collect::<Vec<_>>().join("\n")
        } else if broken.len() == 1 { "A board is stopped by an error in its file".into() } else { format!("{} boards are stopped by an error in their file", broken.len()) });
    }
    if !boards.is_empty() {
        parts.push(if show_names {
            boards.iter().map(|a| format!("Board paused: {}", a.project)).collect::<Vec<_>>().join("\n")
        } else if boards.len() == 1 { "A board is paused".into() } else { format!("{} boards are paused", boards.len()) });
    }
    ("Catz Code".into(), parts.join("\n"))
}

/// Whether a post may go out now (at most one per `MIN_GAP`).
fn gap_ok(last: Option<Instant>, now: Instant) -> bool { last.is_none_or(|l| now.duration_since(l) >= MIN_GAP) }

struct State { chats: HashMap<String, Level>, boards: HashMap<String, bool>, /** Boards that an error in their file stops (project paths). */ broken: HashSet<String>, last_post: Option<Instant>, /** Alerts not sent yet. */ waiting: Vec<Alert>, settings: Settings, loaded: Instant }
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap();
    let stale = g.as_ref().is_none_or(|s| s.loaded.elapsed() > SETTINGS_TTL);
    if stale {
        let settings = load();
        match g.as_mut() { Some(s) => { s.settings = settings; s.loaded = Instant::now(); } None => *g = Some(State::new(settings)) }
    }
    f(g.as_mut().unwrap())
}

impl State {
    fn new(settings: Settings) -> State { State { chats: HashMap::new(), boards: HashMap::new(), broken: HashSet::new(), last_post: None, waiting: vec![], settings, loaded: Instant::now() } }

    /// Pure rule: what to post now. Inside the gap the new alerts wait; one whose chat no longer needs the user
    /// (or whose board runs again, or that got switched off in the settings) is dropped.
    fn due(&mut self, new: Vec<Alert>, now: Instant) -> Vec<Alert> {
        // A newer error of a board takes the place of the one that waits.
        for a in new.iter().filter(|a| a.board && !a.title.is_empty()) { self.waiting.retain(|w| !(w.board && w.id == a.id && !w.title.is_empty())); }
        for a in new { if !self.waiting.iter().any(|w| w.board == a.board && w.id == a.id && w.title.is_empty() == a.title.is_empty()) { self.waiting.push(a); } }
        let State { chats, boards, broken, waiting, settings, .. } = self;
        let on = settings.usable();
        waiting.retain(|a| on && if a.board { settings.boards && if a.title.is_empty() { boards.get(&a.id) == Some(&true) } else { broken.contains(&a.id) } } else { chats.get(&a.id) == Some(&Level::You) });
        if self.waiting.is_empty() || !gap_ok(self.last_post, now) { return vec![]; }
        self.last_post = Some(now);
        std::mem::take(&mut self.waiting)
    }

    fn chats_at(&mut self, chats: &[(String, String, String, Level)], now: Instant) -> Vec<Alert> {
        let new = chat_alerts(&mut self.chats, chats);
        self.due(new, now)
    }

    fn boards_at(&mut self, boards: &[(String, String, bool)], now: Instant) -> Vec<Alert> { self.boards_with(boards, &[], HashSet::new(), now) }
    /// `stopped` = the boards to tell now, `broken` = all that an error stops.
    fn boards_with(&mut self, boards: &[(String, String, bool)], stopped: &[(String, String, String)], broken: HashSet<String>, now: Instant) -> Vec<Alert> {
        self.broken = broken;
        let mut new = board_alerts(&mut self.boards, boards);
        new.extend(stopped.iter().map(|(path, project, error)| Alert { id: path.clone(), project: project.clone(), title: error.clone(), board: true }));
        self.due(new, now)
    }
}

/// Call on every snapshot: (chat id, project, title, level). Remembers levels; posts once when a chat turns "needs you", and what waited for the gap.
pub fn tick(chats: &[(String, String, String, Level)]) {
    let (alerts, s) = with_state(|st| (st.chats_at(chats, Instant::now()), st.settings.clone()));
    send(alerts, &s);
}

/// Call on every snapshot: (project path, project name, board paused). Posts once when a board pauses (only if "boards" is on), and for each of
/// `stopped` = (project path, project name, error in its file), told once by the caller. `broken` = every board that an error stops now.
pub fn tick_boards(boards: &[(String, String, bool)], stopped: &[(String, String, String)], broken: HashSet<String>) {
    let (alerts, s) = with_state(|st| (st.boards_with(boards, stopped, broken, Instant::now()), st.settings.clone()));
    send(alerts, &s);
}

fn send(alerts: Vec<Alert>, s: &Settings) {
    if alerts.is_empty() { return; }
    let (title, body) = message(&alerts, s.show_names);
    let url = s.url.clone();
    std::thread::spawn(move || { let _ = post(&url, &title, &body); });
}

/// POST `body` to the ntfy topic URL. The body goes over stdin, so nothing needs quoting.
fn post(url: &str, title: &str, body: &str) -> Result<(), String> {
    let mut c = Command::new("curl.exe");
    c.args(["-sS", "--max-time", "15", "-X", "POST", "-H", &format!("Title: {title}"), "-H", "Priority: high", "-H", "Tags: bell", "--data-binary", "@-", url])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(CREATE_NO_WINDOW); }
    let mut ch = c.spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = ch.stdin.take() { let _ = i.write_all(body.as_bytes()); }
    let st = ch.wait().map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err(format!("curl exited {st}")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str, l: Level) -> (String, String, String, Level) { (id.into(), "proj".into(), "chat".into(), l) }
    fn board(path: &str, paused: bool) -> (String, String, bool) { (path.into(), path.rsplit('/').next().unwrap().into(), paused) }

    #[test] fn alerts_only_on_transition_to_you() {
        let mut p = HashMap::new();
        assert!(chat_alerts(&mut p, &[row("a", Level::You)]).is_empty(), "first sight never alerts");
        assert!(chat_alerts(&mut p, &[row("a", Level::Busy)]).is_empty());
        assert_eq!(chat_alerts(&mut p, &[row("a", Level::You)]).len(), 1);
        assert!(chat_alerts(&mut p, &[row("a", Level::You)]).is_empty(), "stays You: no repeat");
        assert_eq!(chat_alerts(&mut p, &[row("a", Level::Ready)]).len(), 0);
        assert_eq!(chat_alerts(&mut p, &[row("a", Level::You)]).len(), 1, "again after leaving You");
    }
    #[test] fn vanished_chats_are_forgotten() {
        let mut p = HashMap::new();
        chat_alerts(&mut p, &[row("a", Level::Busy)]);
        chat_alerts(&mut p, &[]);
        assert!(p.is_empty());
        assert!(chat_alerts(&mut p, &[row("a", Level::You)]).is_empty(), "back as a new chat: first sight");
    }
    #[test] fn board_pause_edge() {
        let mut p = HashMap::new();
        assert!(board_alerts(&mut p, &[board("x", true)]).is_empty());
        assert!(board_alerts(&mut p, &[board("x", false)]).is_empty());
        assert_eq!(board_alerts(&mut p, &[board("x", true)]).len(), 1);
        assert!(board_alerts(&mut p, &[board("x", true)]).is_empty());
    }
    #[test] fn boards_of_projects_with_the_same_name_are_told_apart() {
        let (mut st, t) = (state(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        let now = |a, b| [board("C:/a/app", a), board("C:/b/app", b)];
        for s in [0, 20, 40] { assert!(st.boards_at(&now(false, true), at(s)).is_empty(), "nothing changed at {s}"); }
        let got = st.boards_at(&now(true, true), at(60));
        assert_eq!(got.iter().map(|a| (a.id.as_str(), a.project.as_str())).collect::<Vec<_>>(), [("C:/a/app", "app")]);
        assert!(st.boards_at(&now(true, true), at(80)).is_empty(), "sent once");
        // Both pause in one pass: both are in the message.
        st.boards_at(&now(false, false), at(100));
        assert_eq!(ids(st.boards_at(&now(true, true), at(120))), ["C:/a/app", "C:/b/app"]);
    }
    #[test] fn message_is_generic_unless_names_on() {
        let a = vec![Alert { id: "a".into(), project: "Secret".into(), title: "Plan".into(), board: false }];
        let (_, b) = message(&a, false);
        assert_eq!(b, "A chat needs you"); assert!(!b.contains("Secret"));
        assert!(message(&a, true).1.contains("Secret: Plan"));
        let two = vec![a[0].clone(), a[0].clone()];
        assert_eq!(message(&two, false).1, "2 chats need you");
        let bd = vec![Alert { id: "P".into(), project: "P".into(), title: String::new(), board: true }];
        assert_eq!(message(&bd, false).1, "A board is paused");
    }
    #[test] fn rate_limit_gap() {
        let t = Instant::now();
        assert!(gap_ok(None, t));
        assert!(!gap_ok(Some(t), t + Duration::from_secs(3)));
        assert!(gap_ok(Some(t), t + MIN_GAP));
    }
    fn state() -> State { State::new(Settings { enabled: true, url: "https://ntfy.sh/abc".into(), show_names: false, boards: true }) }
    fn ids(a: Vec<Alert>) -> Vec<String> { a.into_iter().map(|a| a.id).collect() }

    #[test] fn alerts_inside_the_gap_go_out_joined_when_it_is_over() {
        use Level::*;
        let (mut st, t) = (state(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        st.chats_at(&[row("a", Busy), row("b", Busy), row("c", Busy)], t);
        assert_eq!(ids(st.chats_at(&[row("a", You), row("b", Busy), row("c", Busy)], t)), ["a"]);
        assert!(st.chats_at(&[row("a", You), row("b", You), row("c", Busy)], at(3)).is_empty());
        assert!(st.chats_at(&[row("a", You), row("b", You), row("c", You)], at(6)).is_empty());
        let all = [row("a", You), row("b", You), row("c", You)];
        assert_eq!(ids(st.chats_at(&all, at(10))), ["b", "c"], "nothing new, the gap is over");
        assert!(st.chats_at(&all, at(30)).is_empty(), "sent once");
    }
    #[test] fn a_waiting_alert_is_dropped_when_the_chat_no_longer_needs_you() {
        use Level::*;
        let (mut st, t) = (state(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        st.chats_at(&[row("a", Busy), row("b", Busy), row("c", Busy), row("d", Busy)], t);
        st.chats_at(&[row("a", You), row("b", Busy), row("c", Busy), row("d", Busy)], t);
        st.chats_at(&[row("a", You), row("b", You), row("c", You), row("d", You)], at(2));
        // b was answered, c is gone, d was answered and needs the user again.
        st.chats_at(&[row("a", You), row("b", Busy), row("d", Busy)], at(4));
        st.chats_at(&[row("a", You), row("b", Busy), row("d", You)], at(6));
        assert_eq!(ids(st.chats_at(&[row("a", You), row("b", Busy), row("d", You)], at(10))), ["d"]);
        // Only dropped alerts: nothing goes out and the next one doesn't wait.
        st.chats_at(&[row("a", You), row("b", You), row("d", You)], at(12));
        assert!(st.chats_at(&[row("a", Busy), row("b", Busy), row("d", You)], at(20)).is_empty());
        assert_eq!(ids(st.chats_at(&[row("a", You), row("b", Busy), row("d", You)], at(21))), ["a"]);
    }
    #[test] fn a_board_pausing_with_a_chat_is_sent_after_the_gap() {
        let x = |paused| [board("x", paused)];
        for end in ["sent", "resumed", "boards off", "alerts off"] {
            let (mut st, t) = (state(), Instant::now());
            let at = |s: u64| t + Duration::from_secs(s);
            st.chats_at(&[row("a", Level::Busy)], t); st.boards_at(&x(false), t);
            assert_eq!(ids(st.chats_at(&[row("a", Level::You)], t)), ["a"]);
            assert!(st.boards_at(&x(true), t).is_empty());
            assert!(st.chats_at(&[row("a", Level::You)], at(4)).is_empty());
            match end { "resumed" => { st.boards_at(&x(false), at(5)); } "boards off" => st.settings.boards = false, "alerts off" => st.settings.enabled = false, _ => {} }
            let mut got = st.chats_at(&[row("a", Level::You)], at(10)); got.extend(st.boards_at(&x(end != "resumed"), at(10)));
            assert_eq!(ids(got), if end == "sent" { vec!["x"] } else { vec![] }, "{end}");
            // Turned back on later: the old alert isn't sent.
            (st.settings.enabled, st.settings.boards) = (true, true);
            assert!(st.chats_at(&[row("a", Level::You)], at(40)).is_empty(), "{end}");
        }
    }
    #[test] fn a_board_stopped_by_an_error_is_sent_with_it() {
        let (mut st, t) = (state(), Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        let (bad, both) = ([("x".to_string(), "Shop".to_string(), "Step 2 appears twice".to_string())], HashSet::from(["x".to_string()]));
        // Also one that was paused already, and at the first sight after a start: the caller says when.
        let got = st.boards_with(&[board("x", true)], &bad, both.clone(), t);
        assert_eq!(message(&got, true).1, "Board stopped: Shop: Step 2 appears twice");
        assert_eq!(message(&got, false).1, "A board is stopped by an error in its file");
        assert!(st.boards_with(&[board("x", true)], &[], both.clone(), at(20)).is_empty(), "sent once");
        // Another error comes while the first still waits: the newer one goes out, once.
        st.last_post = Some(at(21));
        let newer = [("x".to_string(), "Shop".to_string(), "Feature 1 appears twice".to_string())];
        for b in [&bad, &newer] { assert!(st.boards_with(&[board("x", true)], b, both.clone(), at(22)).is_empty()); }
        assert_eq!(message(&st.boards_with(&[board("x", true)], &[], both.clone(), at(31)), true).1, "Board stopped: Shop: Feature 1 appears twice");
        // Inside the gap it waits; right again meanwhile: nothing goes out.
        for fixed in [false, true] {
            st.last_post = Some(at(32));
            assert!(st.boards_with(&[board("x", false)], &bad, both.clone(), at(33)).is_empty());
            assert!(st.chats_at(&[], at(35)).is_empty());
            assert_eq!(st.boards_with(&[board("x", false)], &[], if fixed { HashSet::new() } else { both.clone() }, at(42)).len(), !fixed as usize);
        }
    }
    #[test] fn settings_default_off_and_url_check() {
        let s = Settings::from_value(&json!({"token": "x"}));
        assert!(!s.enabled && !s.usable());
        let s = Settings::from_value(&json!({"notify": {"enabled": true, "url": " https://ntfy.sh/abc ", "showNames": true}}));
        assert!(s.usable() && s.show_names && !s.boards && s.url == "https://ntfy.sh/abc");
        assert!(!Settings { enabled: true, url: "ftp://x/y".into(), ..Default::default() }.usable());
    }
}
