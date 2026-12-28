// What the phone page draws, worked out by the rules the PC's own views use, as JSON: the board's columns, the Home page, the usage lists,
// and the folded steps and "files changed" lines of a chat. The page only draws them (`src/phone/read.rs` serves them).
use super::*;
use super::board_kanban::{card_col, card_say, chat_needs, chat_say, columns, pending};
use super::board_nav::{end_of, end_of_all, feature_tabs, plan_name, End};
use super::board_view::{held_words, parts_of, row_words, section};
use crate::board::{Board, TaskState};
use crate::history::Part;
use crate::home_inspector::{ActRow, HomePage, LiveRow, PageAct};
use crate::transcript::FeedItem;

/// The page's word for one of the UI's colours.
fn tone(c: Color32) -> &'static str { if c == YOU { "you" } else if c == BUSY { "busy" } else if c == BAD { "bad" } else if c == OK { "ok" } else if c == *TEXT { "text" } else { "dim" } }

fn end_json(e: End) -> Value { match e { End::None => Value::Null, End::Left(n) => json!({ "k": "left", "n": n }), End::AllDone => json!({ "k": "done" }), End::You(n) => json!({ "k": "you", "n": n }), End::Busy(n) => json!({ "k": "busy", "n": n }) } }

/// The boards the user closed on the PC (read only).
pub fn closed_boards() -> HashSet<String> { read_json(&Prefs::file()).map(|v| Prefs::from_json(&v).closed_boards).unwrap_or_default() }

/// A board as the PC's columns show it: `cols` = the step ids of Done / Working / Next up / Future in their order, `cards` = per step its list,
/// the card's edge and its two lines, `chats` = the cards in Working that are no steps (the ones that need the user first), `plans` = the plans to pick from, `end` = what the list of boards says at the end of its row.
pub fn board(snap: &Snapshot, p: &Project, b: &Board) -> Value {
    let tasks = snap.board_tasks.get(&p.path);
    let checks = snap.board_auto.checks.get(&p.path);
    let state = |id: u32| tasks.and_then(|t| t.get(&id)).map(|t| crate::board::shown_state(t, checks.and_then(|c| c.get(&id)))).unwrap_or_else(|| crate::board::task_state(b.step(id).map_or(crate::board::Status::Todo, |s| s.status), b.stage_of(id).is_some_and(|i| b.stage_locked(i)), None));
    let held: &[u32] = snap.board_auto.held.get(&p.path).map_or(&[], |v| v.as_slice());
    let (today, writable, auto_on) = (crate::board::local_today(), b.errors.is_empty(), snap.board_auto.on.contains(&p.path));
    let parts = parts_of(b, &state, today);
    let sect = |id: u32| section(state(id), pending(snap, p, state(id), id), writable && (!auto_on || held.contains(&id)), b.needs_ok(id, today), parts.part_of(id));
    let cols = columns(b, &|_| true, &sect);
    let mut cards = serde_json::Map::new();
    for (c, col) in cols.iter().enumerate() {
        for &(which, ix) in col {
            let id = b.steps[ix].id;
            let ts: TaskState = state(id);
            let chat = tasks.and_then(|t| t.get(&id)).and_then(|t| t.session.as_ref());
            let (say, say_col) = card_say(snap, p, id, which, ts, chat);
            cards.insert(id.to_string(), json!({ "sect": format!("{which:?}").to_lowercase(), "say": say, "tone": tone(say_col), "edge": tone(card_col(ts, c, pending(snap, p, ts, id))),
                "words": row_words(b, id, ts, false, held_words(&snap.board_auto, &p.path, id), &parts, today) }));
        }
    }
    let chats: Vec<Value> = loose(snap, &p.path).into_iter().map(|s| { let (say, col, edge) = chat_say(snap, s);
        json!({ "id": s.session_id, "name": s.name, "say": say, "tone": tone(col), "edge": tone(edge), "you": chat_needs(s), "start": (crate::home_layout::status_of(s) == crate::home_layout::Status::Work && s.started_at > 0.0).then_some(s.started_at) }) }).collect();
    let plans: Vec<Value> = feature_tabs(b, None).iter().map(|f| json!({ "num": f.num, "name": plan_name(f), "end": end_json(end_of(snap, &p.path, b, &|id| b.feature_of(id).is_some_and(|x| x.num == f.num))) })).collect();
    json!({ "cols": cols.iter().map(|c| c.iter().map(|x| b.steps[x.1].id).collect::<Vec<_>>()).collect::<Vec<_>>(), "cards": cards, "chats": chats, "plans": plans, "end": end_json(end_of_all(snap, &p.path, Some(b))) })
}

/// The Home page's lists. `retry` = the board step a stopped chat was on: carrying on with it goes through the board.
pub fn home(snap: &Snapshot, h: &HomePage) -> Value {
    let live = |v: &[LiveRow]| v.iter().map(|r| json!({ "id": r.chat, "text": cut(&r.text, 160) })).collect::<Vec<_>>();
    let act = |v: &[ActRow]| v.iter().map(|r| {
        let mut o = json!({ "title": r.title, "sub": cut(&r.sub, 200), "tone": r.dot.map(tone) });
        match &r.button {
            PageAct::Open(id) => { o["id"] = json!(id); }
            PageAct::Continue(id) => { o["id"] = json!(id); o["go"] = json!(true); o["retry"] = crate::home::step_to_retry(&snap.board_tasks, id).map_or(Value::Null, |(p, s)| json!({ "project": p, "step": s })); }
            PageAct::Start(p, s) => { o["project"] = json!(p); o["step"] = json!(s); }
            PageAct::Push(p) | PageAct::OpenGit(p) => { o["project"] = json!(p); }
        }
        o
    }).collect::<Vec<_>>();
    json!({ "work": live(&h.work), "wait": live(&h.wait), "pick": act(&h.pick), "ready": act(&h.ready), "git": act(&h.git) })
}

/// Per range of the Usage page its tokens by project and by model, once by what Claude wrote and once by all tokens; the words under each
/// plan limit; since when tokens are counted.
pub fn usage(snap: &Snapshot) -> Value {
    let h = &snap.history;
    let rows = |v: Vec<Part>, all: bool| v.iter().map(|p| json!({ "n": p.name, "v": crate::history::amount(&p.w, all) })).collect::<Vec<_>>();
    let split = |s: &crate::history::Split| { let of = |all: bool| json!({ "project": rows(s.by_project(&snap.projects, all), all), "model": rows(s.by_model(all), all) }); json!({ "out": of(false), "all": of(true) }) };
    let left: Vec<Value> = plan_limits(snap).into_iter().map(|(_, l)| l.map_or(Value::Null, |(_, x)| { let (t, col) = x.line(); json!({ "t": t, "tone": tone(col) }) })).collect();
    json!({ "by": { "hour": split(&snap.usage.last_hour_by), "h24": split(&h.hours24_by), "d7": split(&h.days7_by), "d30": split(&h.days30_by), "m12": split(&h.months12_by) }, "left": left,
        "note": if !h.loaded { "Reading your transcripts for the first time…".to_string() } else { h.since.map_or("No usage counted yet".into(), |t| format!("Counted since {}", crate::history::fmt_day(t, crate::history::local_offset_ms()))) } })
}

/// Everything of a chat's feed that can change without a new line in its transcript: whether a turn is under way, and what is known of its
/// edits and failed steps. Part of the feed's key.
pub fn feed_sig(snap: &Snapshot, id: &str, under_way: bool) -> String {
    let edits = snap.code.get(id).map_or(&[][..], |e| &e[..]);
    format!("{under_way}.{}.{}.{}.{}", edits.len(), crate::code::sig(edits), edits.iter().filter(|e| e.state == crate::code::State::Done).count(), failed_steps(snap, id).len())
}

/// The folded runs of tool steps, the "files changed" lines and the failed steps of a feed, by index into `feed` (the list the page gets).
pub fn feed(snap: &Snapshot, id: &str, feed: &[FeedItem], stats: &crate::transcript::Stats, under_way: bool, secs: &HashMap<String, f64>) -> Value {
    let failed = failed_steps(snap, id);
    let cwd = snap.sessions.iter().find(|s| s.session_id == id).map_or("", |s| s.cwd.as_str());
    let folds: Vec<Value> = folds(feed, &failed, &HashSet::new(), under_way).iter().map(|f| {
        let steps: Vec<_> = f.done.iter().map(|&k| (feed[k].text.as_str(), feed[k].tool_id.as_ref().and_then(|t| secs.get(t)).copied())).collect();
        json!({ "id": f.run.clone().find_map(|k| feed[k].tool_id.clone()), "start": f.run.start, "end": f.run.end, "done": f.done, "text": fold_text(&steps) })
    }).collect();
    let turns = snap.code.get(id).map(|e| turn_files(feed, stats, e)).unwrap_or_default();
    let last = feed.len().saturating_sub(1);
    // The turn under way gets its line when it is over.
    let files: Vec<Value> = turns.iter().filter(|t| !(under_way && t.end == last)).map(|t| {
        let (a, r) = t.files.iter().fold((0, 0), |s, f| (s.0 + f.1, s.1 + f.2));
        json!({ "end": t.end, "n": t.files.len(), "more": t.more, "added": a, "removed": r, "names": t.files.iter().take(12).map(|f| crate::code::short_path(&f.0, cwd)).collect::<Vec<_>>().join(", ") })
    }).collect();
    let bad: Vec<usize> = feed.iter().enumerate().filter(|(_, m)| m.tool_id.as_deref().is_some_and(|t| failed.contains(t))).map(|(i, _)| i).collect();
    json!({ "folds": folds, "files": files, "bad": bad })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_board_has_the_columns_of_the_pc() {
        let b = crate::board::parse("# Feature 1: Ships\n# Stage 1: A\n## [x] 1. Hull\nFiles: none\nArea: X\n## [ ] 2. Legs\nFiles: none\nArea: X\n# Stage 2: B\n## [ ] 3. Cabin\nNeeds: 2\nFiles: none\nArea: X\n## [ ] 4. Fly\nNeeds: 3\nFiles: none\nArea: X\n## [ ] 5. Ask\nNot-before: 2099-01-01\nFiles: none\nArea: X\n");
        let p = Project { path: "F:/Game".into(), name: "Game".into() };
        let mut snap = Snapshot::default();
        snap.board_tasks.insert(p.path.clone(), b.tasks(|_| None));
        let v = board(&snap, &p, &b);
        assert_eq!(v["cols"], json!([[1001], [], [1002], [1003, 1004, 1005]]), "{v}");
        assert_eq!((v["cards"]["1002"]["sect"].as_str(), v["cards"]["1003"]["words"].as_str(), v["cards"]["1005"]["say"].as_str()), (Some("start"), Some("After: Legs"), Some("Needs your OK")));
        assert_eq!((&v["end"], &v["chats"]), (&json!({ "k": "left", "n": 4 }), &json!([])));
        // A chat at work that is no step's has a card of its own.
        let mut demo = Snapshot::default();
        demo_phone_board(&mut demo, "board");
        snap.projects = vec![p.clone()];
        snap.sessions = vec![SessionView { session_id: "c".into(), name: "Fix the hull".into(), cwd: p.path.clone(), live: true, level: Level::You, wait: Wait::Ok, ..demo.sessions[1].clone() }];
        let v = board(&snap, &p, &b);
        assert_eq!(v["chats"], json!([{ "id": "c", "name": "Fix the hull", "say": "Needs your OK", "tone": "you", "edge": "you", "you": true, "start": null }]));
        assert_eq!(v["end"], json!({ "k": "you", "n": 1 }));
    }

    #[test]
    fn a_feed_folds_its_steps_and_marks_the_turn_under_way() {
        let it = |kind: FeedKind, t: &str, id: &str| FeedItem { done: kind == FeedKind::Tool, kind, text: t.into(), ts: 1.0, tool_id: (!id.is_empty()).then(|| id.into()) };
        let f = [it(FeedKind::User, "go", ""), it(FeedKind::Tool, "Read: a.rs", "a"), it(FeedKind::Tool, "Bash: ls", "b"), it(FeedKind::Claude, "ok", "")];
        let v = feed(&Snapshot::default(), "c", &f, &Default::default(), false, &HashMap::new());
        assert_eq!(v["folds"], json!([{ "id": "a", "start": 1, "end": 3, "done": [1, 2], "text": "Read 1 file, ran 1 command" }]));
        assert_eq!((&v["files"], &v["bad"]), (&json!([]), &json!([])));
        // Steps of the turn under way stay as they come.
        assert_eq!(feed(&Snapshot::default(), "c", &f[..3], &Default::default(), true, &HashMap::new())["folds"], json!([]));
        assert_ne!(feed_sig(&Snapshot::default(), "c", true), feed_sig(&Snapshot::default(), "c", false));
    }
}
