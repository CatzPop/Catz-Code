//! What a working chat does, in one word for its sidebar row ("writing", "reading", "testing", "building 41%", "2nd in line").
//! The builds come from this PC's Rust build queue (`~/.cargo/buildq`, or `BUILDQ_DIR`; a stand-in `cargo` that lets builds run one after the
//! other): one ticket per build, `jobs/<pid>.txt`, lines `key=value`, `chat` = the session id. A ticket counts only with its last line `end=1`
//! and its process alive. No queue on this PC = no tickets, and the words come from the chat's running command alone.
//! IO only in `tick` (the console thread); the state thread hands in the rest (`set_acts`), the sidebar reads both with `now`.
use crate::home_layout::Status;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// One chat's build in the queue. Times in ms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Build {
    /// Its place among the builds that wait (1 = next); 0 = it runs.
    pub place: usize,
    /// A test run whose tests are running by now (before that it compiles).
    pub testing: bool,
    /// `cargo run` past its build: the program itself runs.
    pub app: bool,
    /// When it was asked for, when it started, and how long the same command took last time (0 = not known).
    pub at: f64, pub run: f64, pub last: f64,
    /// The cargo arguments, and why it waits, in the queue's words.
    pub args: String, pub why: String,
}

impl Build {
    pub fn word(&self, now: f64) -> String {
        if self.place > 0 { return if self.why.contains("paused") { "builds paused".into() } else { format!("{} in line", nth(self.place)) }; }
        if self.app { return "running".into(); }
        if self.testing { return "testing".into(); }
        // longer than last time: nobody knows how much is left (a build after a small change says nothing about a full one)
        let done = (now - self.run).max(0.0) / self.last * 100.0;
        if self.last > 0.0 && done < 100.0 { format!("building {}%", done as u32) } else { "building".into() }
    }
    /// The row's hover: the command and how long it has to go, or why it waits.
    pub fn tip(&self, now: f64) -> String {
        let dur = |ms: f64| crate::ui::chat_view::fmt_dur((ms / 1000.0).max(0.0));
        if self.place > 0 { return format!("cargo {}: waits for its turn to build since {}{}", self.args, dur(now - self.at), if self.why.is_empty() { String::new() } else { format!(" ({})", self.why) }); }
        let left = self.last - (now - self.run);
        format!("cargo {}: {} so far{}", self.args, dur(now - self.run), if self.last <= 0.0 || self.app { String::new() } else if left > 0.0 { format!(", about {} left", dur(left)) } else { ", longer than last time".into() })
    }
    /// It builds or tests right now: neither waits nor is a program that `cargo run` started.
    pub fn builds(&self) -> bool { self.place == 0 && !self.app }
}

fn nth(n: usize) -> String {
    let end = match (n % 10, n % 100) { (_, 11..=13) => "th", (1, _) => "st", (2, _) => "nd", (3, _) => "rd", _ => "th" };
    format!("{n}{end}")
}

fn dir() -> PathBuf { std::env::var_os("BUILDQ_DIR").map(PathBuf::from).unwrap_or_else(|| crate::util::home().join(".cargo").join("buildq")) }

/// A ticket's fields; None = half written (no `end=1`).
fn ticket(text: &str) -> Option<HashMap<&str, &str>> {
    let m: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).collect();
    (m.get("end") == Some(&"1")).then_some(m)
}

/// The builds in the queue's folder `dir`, by the chat that started them. `alive(pid, its start time)`. A missing or unreadable folder: none.
fn read(dir: &Path, now: f64, alive: &dyn Fn(u32, u64) -> bool) -> HashMap<String, Build> {
    let mut run = HashMap::new();
    let mut wait: Vec<(u32, f64, u32, String, Build)> = vec![];
    for f in std::fs::read_dir(dir.join("jobs")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")) {
        // the queue swaps a ticket for a newer one twice a second: one that can't be read just then is there again at once
        let Some(text) = (0..3).find_map(|i| { if i > 0 { std::thread::sleep(std::time::Duration::from_millis(5)); } std::fs::read_to_string(&f).ok() }) else { continue };
        let Some(t) = ticket(&text) else { continue };
        let s = |k: &str| t.get(k).copied().unwrap_or("");
        let n = |k: &str| s(k).parse::<f64>().unwrap_or(0.0);
        let pid = s("pid").parse().unwrap_or(0);
        if !alive(pid, s("start").parse().unwrap_or(0)) { continue; }
        let waits = s("state") == "wait";
        let b = Build { place: 0, testing: matches!(s("cmd"), "test" | "t" | "bench" | "nextest") && s("phase") == "running", app: s("state") == "app", at: n("at"), run: n("run"), last: n("last"), args: s("args").into(), why: s("why").into() };
        let chat = s("chat").to_string();
        // the queue's own order: a chat that waited ten minutes counts like a check
        if waits { let p = s("prio").parse().unwrap_or(2); wait.push((if p == 2 && now - b.at > 600_000.0 { 1 } else { p }, b.at, pid, chat, b)); }
        // two at once: the one that started last, a build before a program that only runs
        else if !chat.is_empty() { let old = run.get(&chat); if old.is_none_or(|o: &Build| (!b.app, b.run) > (!o.app, o.run)) { run.insert(chat, b); } }
    }
    wait.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (i, (.., chat, mut b)) in wait.into_iter().enumerate() {
        b.place = i + 1;
        if !chat.is_empty() && run.get(&chat).is_none_or(|o: &Build| o.app) { run.insert(chat, b); }
    }
    run
}

/// Is the process of a ticket still there (and not another one that got its number)?
fn alive(pid: u32, start: u64) -> bool { crate::util::pid_alive(pid) && (start == 0 || crate::chathost::process_started(pid).is_none_or(|s| s == start)) }

/// The word for what a chat does, from its last activity line (`Summary::last_activity`): the tool call that runs ("Running Bash: cargo test"),
/// the one before ("Last: Read: x.rs"), or its own words. Between two calls it keeps "reading" and "writing", or the word would jump all the time.
/// The line has its command on one line and cut short: the whole one is among the chat's commands (`ran`), once the console has read it.
pub fn act_word(line: &str, ran: &[crate::console::Entry]) -> &'static str {
    let (runs, what) = match (line.strip_prefix("Running "), line.strip_prefix("Last: ")) { (Some(x), _) => (true, x), (_, Some(x)) => (false, x), _ => return match line.split(' ').next() { Some("Editing" | "Writing") => "writing", Some("Reading") => "reading", _ => "thinking" } };
    let (tool, arg) = what.split_once(": ").unwrap_or((what, ""));
    let w = match tool {
        "Read" | "Grep" | "Glob" | "LS" | "WebFetch" | "WebSearch" | "ToolSearch" => "reading",
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "writing",
        "Bash" | "PowerShell" | "run" | "Monitor" => command_word(ran.iter().rev().find(|e| e.is_running() && crate::util::clip(&e.command, 140) == arg).map_or(arg, |e| &e.command)),
        _ if what.contains(' ') && arg.is_empty() => command_word(what),
        _ => "working",
    };
    if runs || matches!(w, "reading" | "writing") { w } else { "thinking" }
}

/// A script without the text it feeds to a command (`<<EOF` up to its `EOF`), its lines that go on after a `\` made one.
fn no_heredocs(cmd: &str) -> String {
    let cmd = cmd.replace("\r\n", "\n").replace("\\\n", " ");
    let lines: Vec<&str> = cmd.lines().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < lines.len() {
        let l = lines[i];
        i += 1;
        if let Some((_, r)) = l.split_once("<<").filter(|(_, r)| !r.starts_with('<')) {
            let r = r.trim_start_matches('-').trim_start().trim_start_matches(['"', '\'']);
            let end: String = r.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            // (no such line: it was a `<<` in quotes, a comment or a sum)
            if let Some(n) = lines[i..].iter().position(|x| !end.is_empty() && x.trim() == end) { i += n + 1; }
        }
        out.push_str(l); out.push('\n');
    }
    out
}

/// The commands of a shell script: cut at `&&`, `||`, `;`, `|` and line ends that are not inside quotes, without its comments.
fn pieces(cmd: &str) -> Vec<String> {
    let (mut v, mut quote, mut note) = (vec![String::new()], None, false);
    for c in no_heredocs(cmd).chars() {
        if note && c != '\n' { continue; }
        note = quote.is_none() && c == '#' && v.last().unwrap().trim().is_empty();
        if note { continue; }
        match quote { Some(q) if q == c => quote = None, None if matches!(c, '"' | '\'') => quote = Some(c), None if matches!(c, ';' | '|' | '&' | '\n') => { v.push(String::new()); continue; } _ => {} }
        v.last_mut().unwrap().push(c);
    }
    v
}

/// "testing", "building", "reading" or "running" for a shell command; of several commands in one line the first of these wins, "reading" only when all read.
fn command_word(cmd: &str) -> &'static str {
    let (mut build, mut run, mut read) = (false, false, false);
    for p in pieces(cmd) {
        let mut words = p.split_whitespace().skip_while(|w| matches!(*w, "nice" | "timeout" | "-n" | "time" | "env") || w.contains('=') || w.starts_with(|c: char| c.is_ascii_digit()));
        let Some(first) = words.next() else { continue };
        let name = first.trim_matches(['"', '\'']).rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
        let args: Vec<&str> = words.filter(|w| !w.starts_with(['-', '+'])).collect();
        let sub = args.first().copied().unwrap_or("");
        let any = |x: &str| args.iter().any(|a| a.rsplit(['/', '\\', ':']).next().is_some_and(|a| a.starts_with(x)));
        match name.trim_end_matches(".exe") {
            "cd" | "echo" | "sleep" | "export" | "set" | "true" | "mkdir" => {}
            "pytest" | "jest" | "vitest" | "ctest" => return "testing",
            "cargo" | "go" | "dotnet" => match sub { "test" | "t" | "nextest" | "bench" => return "testing", "build" | "b" | "check" | "c" | "clippy" | "doc" | "install" | "publish" => build = true, _ => run = true },
            "npm" | "npx" | "pnpm" | "yarn" | "bun" | "node" | "python" | "python3" | "py" | "make" | "gradle" | "gradlew" => { if any("test") || any("pytest") || any("vitest") || any("jest") { return "testing"; } if any("build") || any("tsc") || matches!(name.as_str(), "make" | "gradle" | "gradlew") { build = true; } else { run = true; } }
            "tsc" | "ninja" | "msbuild" | "cmake" | "rustc" => build = true,
            "cat" | "ls" | "head" | "tail" | "sed" | "awk" | "grep" | "rg" | "find" | "wc" | "sort" | "uniq" | "cut" | "less" | "diff" | "tree" | "get-content" | "get-childitem" | "select-string" | "select-object" => read = true,
            "git" if matches!(sub, "status" | "log" | "show" | "diff" | "blame" | "grep") => read = true,
            _ => run = true,
        }
    }
    if build { "building" } else if read && !run { "reading" } else { "running" }
}

/// What the chats do, as one frame of the sidebar sees it.
#[derive(Clone, Default)]
pub struct Said { builds: Arc<HashMap<String, Build>>, acts: Arc<HashMap<String, &'static str>> }
static SAID: LazyLock<Mutex<Said>> = LazyLock::new(Default::default);
/// The chat whose build output a click on its row asked for (`ask_output`, taken by the app after the frame).
static OUTPUT: Mutex<Option<String>> = Mutex::new(None);

pub fn now() -> Said { SAID.lock().unwrap().clone() }
pub fn ask_output(chat: &str) { *OUTPUT.lock().unwrap() = Some(chat.into()); }
pub fn take_output() -> Option<String> { OUTPUT.lock().unwrap().take() }
/// The words for each working chat's activity line (state thread, no IO).
pub fn set_acts(acts: HashMap<String, &'static str>) { SAID.lock().unwrap().acts = Arc::new(acts); }
/// Read the queue again while a chat works (`working`), else forget it. IO: backend thread only. True when a row's word changed.
pub fn tick(working: bool) -> bool {
    let t = crate::util::now_ms();
    let new = if working { read(&dir(), t, &alive) } else { HashMap::new() };
    static SHOWN: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
    let mut words: Vec<(String, String)> = new.iter().map(|(k, b)| (k.clone(), b.word(t))).collect();
    words.sort();
    SAID.lock().unwrap().builds = Arc::new(new);
    let mut shown = SHOWN.lock().unwrap();
    let moved = *shown != words;
    *shown = words;
    moved
}

impl Said {
    /// The chat's build (the made-up chats of the home demo have made-up ones).
    pub fn build(&self, chat: &str) -> Option<&Build> { self.builds.get(chat).or_else(|| if chat.starts_with("home-") { DEMO.builds.get(chat) } else { None }) }
    /// The word for a chat's row, None = the row shows what it always does. A chat that waits for its own build says so too: its turn ended, the build runs.
    /// `writes` = it is typing a file right now (known before its log has it).
    pub fn word(&self, chat: &str, status: Status, writes: bool) -> Option<String> {
        if !matches!(status, Status::Work | Status::Wait) { return None; }
        // (a program that `cargo run` started can run for hours: what the chat does meanwhile says more)
        if let Some(b) = self.build(chat).filter(|b| !b.app || status == Status::Wait) { return Some(b.word(crate::util::now_ms())); }
        if status != Status::Work { return None; }
        if writes { return Some("writing".into()); }
        self.acts.get(chat).or_else(|| if chat.starts_with("home-") { DEMO.acts.get(chat) } else { None }).map(|w| w.to_string())
    }
}

/// The home demo's chats: one that builds, one that waits for its turn, the rest by their activity line.
static DEMO: LazyLock<Said> = LazyLock::new(|| {
    let (s, t) = (crate::home_demo::demo_snapshot(), crate::util::now_ms());
    let id = |name: &str| s.sessions.iter().find(|x| x.name == name).map(|x| x.session_id.clone()).unwrap_or_default();
    let b = |place, ago: f64, last: f64, args: &str| Build { place, at: t - ago, run: t - ago, last, args: args.into(), ..Default::default() };
    let builds = [(id("Erosion pass"), b(0, 541_500.0, 1_320_000.0, "build --release")), (id("Patrol + chase"), b(2, 90_000.0, 60_000.0, "test ai::"))].into_iter().collect();
    Said { builds: Arc::new(builds), acts: Arc::new(s.sessions.iter().filter_map(|x| Some((x.session_id.clone(), act_word(x.last_activity.as_deref()?, &[])))).collect()) }
});

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000_000.0;
    /// A queue folder with these tickets (file name, text).
    fn queue(name: &str, tickets: &[(&str, String)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("catz-buildq-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("jobs")).unwrap();
        for (f, t) in tickets { std::fs::write(d.join("jobs").join(f), t).unwrap(); }
        d
    }
    fn t(pid: u32, chat: &str, state: &str, at: f64, more: &str) -> String { format!("pid={pid}\nstart=7\nat={at}\nstate={state}\ncmd=build\nargs=build --release\nchat={chat}\nprio=2\n{more}") }
    fn words(d: &Path, alive: &dyn Fn(u32, u64) -> bool) -> Vec<(String, String)> {
        let mut v: Vec<_> = read(d, NOW, alive).into_iter().map(|(k, b)| (k, b.word(NOW))).collect();
        v.sort(); v
    }
    fn is(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }

    #[test]
    fn tickets_become_words() {
        let run = |s: f64, last: f64| format!("run={}\nlast={last}\nend=1", NOW - s * 1000.0);
        let d = queue("words", &[
            ("1.txt", t(1, "a", "run", NOW, &run(41.0, 100_000.0))),
            ("2.txt", t(2, "b", "run", NOW, &run(41.0, 0.0))),
            ("3.txt", t(3, "c", "run", NOW, &run(500.0, 100_000.0))),
            ("4.txt", t(4, "d", "wait", NOW - 5000.0, "end=1")),
            ("5.txt", t(5, "e", "wait", NOW - 9000.0, "end=1")),
            ("6.txt", t(6, "", "wait", NOW - 1000.0, "prio=1\nend=1")), // a board check: no chat, but first in line
            ("7.txt", t(7, "f", "run", NOW, &format!("cmd=test\nphase=running\n{}", run(1.0, 100_000.0)))),
            ("8.txt", t(8, "g", "app", NOW, &run(1.0, 100_000.0))),
            ("9.txt.tmp", t(9, "h", "run", NOW, &run(1.0, 0.0))),
        ]);
        assert_eq!(words(&d, &|_, start| start == 7), is(&[("a", "building 41%"), ("b", "building"), ("c", "building"), ("d", "3rd in line"), ("e", "2nd in line"), ("f", "testing"), ("g", "running")]));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn half_dead_tickets_dont_count() {
        let d = queue("dead", &[
            ("1.txt", t(1, "gone", "run", NOW, "run=1\nend=1")), // its process ended without taking the ticket along
            ("2.txt", t(2, "half", "run", NOW, "run=1\nen")),    // cut off while written
            ("3.txt", String::new()),
            ("4.txt", t(4, "gone too", "wait", NOW - 9000.0, "end=1")),
            ("5.txt", t(5, "here", "wait", NOW, "end=1")),
            ("6.txt", "no ticket at all\nend=1".into()),
        ]);
        assert_eq!(words(&d, &|pid, _| pid == 5 || pid == 2), is(&[("here", "1st in line")]), "a dead one ahead holds no place");
        // the real check: this process under its own start time, not under another one's
        let me = std::process::id();
        let start = crate::chathost::process_started(me).unwrap();
        assert!(alive(me, start) && !alive(me, start - 1) && !alive(0, 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn no_queue_on_this_pc() {
        let d = std::env::temp_dir().join("catz-buildq-not-there");
        assert!(read(&d, NOW, &|_, _| true).is_empty());
        std::fs::create_dir_all(&d).unwrap(); // the folder without its `jobs`
        assert!(read(&d, NOW, &|_, _| true).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn activity_lines_become_words() {
        for (line, w) in [
            ("Running Read: src/main.rs", "reading"), ("Last: Grep: fn main", "reading"), ("Running Edit: src/a.rs", "writing"), ("Running TodoWrite", "working"),
            ("Running Bash: cd \"/d/x y\" && ~/.cargo/bin/cargo test --quiet 2>&1 | tail -5", "testing"), ("Running Bash: nice -n 19 cargo +nightly build --release", "building"),
            ("Running Bash: rg \"cargo test|a;b\" src | head -3", "reading"), ("Running Bash: cat a.txt; ./deploy.sh", "running"), ("Running PowerShell: Get-Content x", "reading"),
            ("Running Bash: npm run build", "building"), ("Running run: python -m pytest -q", "testing"), ("Running Bash: node tests/test.js", "testing"), ("Running Bash: RUST_LOG=1 cargo run", "running"),
            ("Last: Bash: cargo test", "thinking"), ("I found the cause.", "thinking"), ("You: go on", "thinking"), ("", "thinking"),
        ] { assert_eq!(act_word(line, &[]), w, "{line}"); }
    }

    #[test]
    fn a_script_of_several_lines_is_read_whole() {
        let word = |cmd: &str| {
            let l = serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":cmd}}]}});
            act_word(&format!("Running {}", crate::util::describe_tool("Bash", &serde_json::json!({"command":cmd}))), &crate::console::parse_entries(&[l], 5))
        };
        for (cmd, w) in [
            ("cd /d/app\nnpm test", "testing"), ("# don't skip any\npytest -q", "testing"), ("cd /d/app\r\ncargo build", "building"), ("cargo \\\n  test", "testing"),
            ("cat <<'EOF'\nnpm test\nEOF\nls", "reading"), ("cat <<EOF\nit's\nEOF\ncargo check", "building"), ("echo \"a # b\"; cargo test", "testing"), ("grep x <<< \"$a\"\ncargo test", "testing"),
            ("rg \"<<EOF\" src\ncargo test", "testing"), ("echo $((1<<N))\ncargo build", "building"),
        ] { assert_eq!(word(cmd), w, "{cmd}"); }
        assert_eq!(word(&format!("cd {}\ncargo test", "x/".repeat(100))), "testing", "past where the line is cut");
        assert_eq!(act_word("Running Bash: ls", &crate::console::parse_entries(&[serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"cargo test"}}]}})], 5)), "reading", "another command's text doesn't count");
    }

    #[test]
    fn only_a_chat_that_works_gets_a_word() {
        let mut s = Said::default();
        s.acts = Arc::new([("a".to_string(), "reading")].into());
        assert_eq!(s.word("a", Status::Work, false).as_deref(), Some("reading"));
        assert_eq!(s.word("a", Status::Work, true).as_deref(), Some("writing"));
        for st in [Status::Need, Status::Wait, Status::Done] { assert_eq!(s.word("a", st, false), None); }
        s.builds = Arc::new([("a".to_string(), Build { place: 12, ..Default::default() })].into());
        assert_eq!(s.word("a", Status::Wait, false).as_deref(), Some("12th in line"), "its turn is over, its build isn't");
        assert_eq!((s.word("a", Status::Need, false), s.word("b", Status::Work, false)), (None, None));
        s.builds = Arc::new([("a".to_string(), Build { place: 2, why: "builds are paused by the user".into(), ..Default::default() })].into());
        assert_eq!(s.word("a", Status::Work, false).as_deref(), Some("builds paused"));
        // a server that `cargo run` started hours ago
        s.builds = Arc::new([("a".to_string(), Build { app: true, ..Default::default() })].into());
        assert_eq!((s.word("a", Status::Work, false).as_deref(), s.word("a", Status::Work, true).as_deref(), s.word("a", Status::Wait, false).as_deref()), (Some("reading"), Some("writing"), Some("running")));
    }

    #[test]
    fn the_hover_says_how_long() {
        let mut b = Build { run: NOW - 60_000.0, last: 180_000.0, args: "build --release".into(), ..Default::default() };
        assert!(b.tip(NOW).starts_with("cargo build --release: ") && b.tip(NOW).ends_with(" left"), "{}", b.tip(NOW));
        assert!(b.tip(NOW + 300_000.0).ends_with("longer than last time"));
        (b.place, b.why) = (2, "1 ahead".into());
        assert!(b.tip(NOW).ends_with("(1 ahead)"));
    }
}
