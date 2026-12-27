// `--shot --demo` data: fake feeds, sessions and boards for screenshots. Never used in a normal run.
use super::*;

/// `--shot --demo` only (never set in a normal run): the real feed for `id` plus a fake chat with pending
/// requests and fake subagents, so the restyled cards can be screenshotted. Answering is impossible in shot mode
/// (no input), and the passive shot backend owns no chats, so `chat_answer` on these ids would only toast an error.
pub(super) fn demo_feed(real: &FeedView, id: &str, which: &str) -> FeedView {
    let mut f = if real.session_id == id { real.clone() } else { FeedView { session_id: id.to_string(), ..Default::default() } };
    let perm = Pending { request_id: "demo-perm".into(), tool: "Bash".into(), summary: "Bash: cargo build --release".into(),
        input: json!({ "command": "cd C:/code/space-shooter && cargo build --release 2>&1 | tail -n 40", "description": "Build the release binary" }),
        description: Some("Build the release binary".into()), suggestions: None };
    let ask = Pending { request_id: "demo-ask".into(), tool: "AskUserQuestion".into(), summary: String::new(), description: None, suggestions: None,
        input: json!({ "questions": [
            { "header": "Layout", "question": "Where should the subagents panel go?", "multiSelect": false, "options": [
                { "label": "Above the feed", "description": "Always visible, pushes the conversation down a little" },
                { "label": "In a side drawer", "description": "Hidden until you open it" },
                { "label": "Inline in the feed", "description": "Shown where each agent was started" } ] },
            { "header": "Extras", "question": "Which extras do you want?", "multiSelect": true, "options": [
                { "label": "Sound on finish", "description": "Short beep when a session is done" },
                { "label": "Tray badge" },
                { "label": "Desktop toast", "description": "A Windows notification with the session name and what it needs from you" } ] } ] }) };
    f.chat = Some(ChatView { alive: true, busy: false, draft: String::new(), tool_secs: HashMap::new(), turn_tokens: None, context: 0, window: None, error: None, permission_mode: "manual".into(), queued: 0, model: None, credit: false,
        pending: match which { "perm" => vec![perm], "ask" => vec![ask], _ => vec![perm, ask] } });
    if which == "code" { // `--demo code`: the Code tab with made-up edits; run times on the finished steps
        let c = f.chat.as_mut().unwrap();
        c.busy = true; c.pending.clear(); c.turn_tokens = Some((1840, 48_300));
        c.tool_secs = f.feed.iter().filter(|m| m.done).filter_map(|m| m.tool_id.clone()).enumerate().map(|(i, t)| (t, 0.3 + (i % 7) as f64 * 1.7)).collect();
    }
    if which == "aside" { // `--demo aside`: a busy chat with a message sent mid-turn and its quick side reply, placed by the real `with_asides`
        use crate::transcript::{FeedItem, FeedKind};
        let t0 = now_ms() - 95_000.0;
        let item = |kind: FeedKind, text: &str, s: f64, tool: Option<&str>, done: bool| FeedItem { kind, text: text.into(), ts: t0 + s * 1000.0, tool_id: tool.map(Into::into), done };
        f.feed = vec![
            item(FeedKind::User, "Add a pause menu to the shooter and run the tests when you're done.", 0.0, None, false),
            item(FeedKind::Claude, "I'll read how input and the game loop work first, then add the menu as its own state.", 4.0, None, false),
            item(FeedKind::Tool, "Read: src/game.rs", 6.0, Some("demo-a1"), true),
            item(FeedKind::Tool, "Edit: src/game.rs", 30.0, Some("demo-a2"), true),
            item(FeedKind::Tool, "Bash: cargo test", 70.0, Some("demo-a3"), false),
        ];
        let asides = [crate::chat::Aside { id: 1, uuid: "demo-m1".into(), text: "how's it going?".into(), ts: t0 + 68_000.0, state: crate::chat::AsideState::Done,
            reply: Some(("Going well! The pause menu is in; I'm running the tests now.".into(), t0 + 71_000.0)) },
            // Two screenshots pasted into the turn, the second time with words.
            crate::chat::Aside { id: 2, uuid: "demo-m2".into(), text: "[image attached]".into(), ts: t0 + 80_000.0, state: crate::chat::AsideState::Done, reply: None },
            crate::chat::Aside { id: 3, uuid: "demo-m3".into(), text: "[2 images attached]\n\nThe menu sits too low, see here.".into(), ts: t0 + 85_000.0, state: crate::chat::AsideState::Done, reply: None }];
        crate::backend::Backend::with_asides(&mut f.feed, &asides);
        let pic = |uid: u64, w: usize, h: usize| crate::attach::Thumb { uid: u64::MAX - uid, img: Arc::new(egui::ColorImage::new([w, h], (0..w * h).map(|i| { let (x, y) = (i % w, i / w);
            if (w / 3..w * 2 / 3).contains(&x) && (h / 2..h * 5 / 6).contains(&y) { Color32::from_rgb(0xd9, 0x77, 0x57) } else { Color32::from_rgb(20, 30 + (y * 60 / h) as u8, 60 + (x * 90 / w) as u8) } }).collect())) };
        let sent = |a: &crate::chat::Aside, thumbs| crate::attach::Sent { key: a.id, id: Some(a.uuid.clone()), thumbs };
        f.pics = crate::backend::Backend::pics_in(&f.feed, &[sent(&asides[1], vec![pic(1, 96, 54)]), sent(&asides[2], vec![pic(1, 96, 54), pic(2, 60, 96)])]);
        let c = f.chat.as_mut().unwrap();
        c.busy = true; c.pending.clear(); c.turn_tokens = Some((2210, 51_400));
        c.tool_secs = [("demo-a1", 0.2), ("demo-a2", 0.6)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
    }
    if which == "long" { // `--demo long`: an idle chat whose last turn read 286k of context: the quiet "new chat or Compact" line
        let c = f.chat.as_mut().unwrap();
        c.pending.clear(); c.context = 286_400;
    }
    let now = now_ms();
    let ag = |id: &str, d: &str, t: Option<&str>, st: &'static str, ago_s: f64, m: Option<&str>, act: Option<&str>| crate::transcript::Subagent {
        id: id.into(), description: d.into(), agent_type: t.map(Into::into), background: false, state: st, mtime: now - ago_s * 1000.0,
        model: m.map(Into::into), last_activity: act.map(Into::into) };
    if which != "aside" && which != "long" { f.subagents = vec![
        ag("a1", "Review ui.rs for layout bugs", Some("Explore"), "running", 5.0, Some("claude-opus-4-5"), Some("Reading src/ui.rs lines 900-1060")),
        ag("a2", "Screenshot the restyled states", Some("general-purpose"), "running", 12.0, Some("claude-sonnet-4-5"), Some("Bash: cargo build --release")),
        ag("a3", "Find every caller of chat_answer", Some("Explore"), "done", 420.0, Some("claude-haiku-4-5"), Some("Found 3 callers in ui.rs")),
        ag("a4", "Check the tray icon refresh", None, "quiet", 900.0, None, None),
    ]; }
    f.version = u64::MAX;
    f
}

/// `--demo board`: sample boards for `--shot --view board` (never touches real files). The first project gets a staged
/// board with every problem state; `board-plain` = one without stages (folds), `board-bad` = a file that doesn't parse,
/// `board-none` = no boards at all, `board-memory` = the first one while Windows is low on memory instead of the limit pause, `board-trust` = its checks wait until the folder is trusted, `board-trust-zip` = the same in a folder without git,
/// `board-merge` = steps 1.2 (its chat ended; the map opens on it) and 2.1 (no chat) passed in their worktrees, and their merge waits for git,
/// `board-link` = its BOARD.md is a link to another PC and was never read, `board-link-old` = the same with the steps from before,
/// `board-stuck` / `board-stuck-git` = the first one with the note that nothing moves (`Backend::demo_stuck`).
pub(super) fn demo_board(snap: &mut Snapshot, which: &str) {
    use crate::board::{parse, Task, TaskState as T};
    snap.boards.clear();
    snap.board_tasks.clear();
    snap.board_unverified.clear();
    snap.board_why.clear();
    if which == "board-none" { return; }
    let Some(p) = snap.projects.first().map(|p| p.path.clone()) else { return };
    if which.starts_with("board-link") { snap.board_why.insert(p.clone(), r"a link leads to \\files\share\BOARD.md, on another PC. To use the board here, put the file itself in the project folder.".into()); }
    if which == "board-link" { return; }
    let (full, memory) = (matches!(which, "board" | "board-memory" | "board-trust" | "board-trust-zip" | "board-merge" | "board-stuck" | "board-stuck-git"), which == "board-memory");
    let raw = match which {
        "board-plain" => "# Board: Website relaunch\nMove the site to the new design.\n\n## [x] 1. Audit the old pages\nList every page and what links to it.\n\n## [x] 2. New layout and navigation\nHeader, footer, mobile menu.\n\n## [x] 3. Port the blog\nMarkdown posts with the old URLs kept.\n\n## [~] 4. Contact form that sends mail and survives a spam wave\nServer-side checks and a rate limit.\n\n## [ ] 5. Image pipeline\nResize on build, lazy-load.\n\n## [ ] 6. Redirects from the old URLs\nEvery old link keeps working.\n\n## [ ] 7. Launch checklist\nDNS, analytics, a rollback plan.\n",
        "board-bad" => "# Board: Space shooter\n\n## [x] 1. Project setup\nCreate the crate, a window and a game loop.\n\n## [ ] 2. Player ship\nWASD movement, screen bounds.\n\n## [ ] 2. Shooting\nSpace fires bullets.\n\n## [?] 3. Enemies\nWaves.\n",
        // Steps 1-2 sit above every feature heading (an older plan); the rest is `# Feature 1`, numbered from 1 again (ids 1001..).
        _ => "# Board: Space shooter\nA small top-down shooter in Rust + macroquad.\nChecks: shared\nCheck-timeout: 25m\n\n# Stage 1: Setup\n## [x] 1. Project setup\nCreate the crate, a window and a game loop.\n\n## [x] 2. Player ship with WASD movement inside the screen bounds\nWASD movement, screen bounds.\n\n# Feature 1: Gameplay\nShooting, enemies and the screens around a run.\n\n# Stage 1: Core\n## [x] 1. Shooting\nNeeds: 0.1\nSpace fires bullets; bullets despawn off screen.\n\n## [~] 2. Enemies in waves that speed up as the score climbs\nNeeds: 1\nSpawn enemies in waves that speed up. Done when wave 5 is clearly faster than wave 1.\n\n## [~] 3. Collisions between bullets, enemies and the player, with hit boxes that match the sprites\nNeeds: 1\nCircle hit boxes sized from the sprites.\n\n## [~] 4. Sound effects\nNeeds: 1\nShoot, hit and explode sounds.\n\n## [~] 5. Particle explosions\nNeeds: 1\nA burst of fading squares when an enemy dies.\n\n## [~] 6. Power-ups\nNeeds: 0.1\nRapid fire and a shield, dropped by every tenth enemy.\n\n## [ ] 7. Boss fight\nAgent: game-designer\nNeeds: 2, 3, 5\nA boss every five waves.\n\n## [~] 10. High-score table\nNeeds: 1\nKeep the ten best scores in a file.\n\n## [~] 11. Pause menu\nNeeds: 1\nEsc pauses; resume and quit.\n\n# Stage 2: Finish\n## [ ] 8. Score and game over\nAgent: investigator\nNeeds: 0.2\nScore top-left, game-over screen with restart.\n\n## [ ] 9. Title screen\nNeeds: 7\nStart screen with the controls.\n\n## [ ] 12. Balance pass after a week of play\nNot-before: 2099-06-01\nFiles: none\nTune enemy speed from the play logs.\n\n# Feature 2: Online scores\nA shared score table on a small server.\n\n# Stage 1: Server\n## [~] 1. Score server that takes a run and answers its rank\nFiles: server/\nOne endpoint, one table.\n\n## [ ] 2. Send the score after a run\nNeeds: 1\nFiles: src/net.rs\nRetry once, then give up quietly.\n\n## [ ] 3. Pay for a server\nHeld: needs the user's word (it costs money).\nNot-before: 2099-01-01\nFiles: none\nPick a host and a plan.\n",
    };
    // `board-long`: the real-life case of a long board planned one step per stage.
    let long: String = std::iter::once("# Board: Space trader\nA long board, planned one step per stage.\n".to_string()).chain((1..=30).map(|i| format!("\n# Stage {i}: Part {i}\n## [{}] {i}. Step number {i} of the plan\nWhat a fresh chat needs for step {i}.\n", if i <= 22 { 'x' } else if i == 23 { '~' } else { ' ' }))).collect();
    let raw = if which == "board-long" { long.as_str() } else { raw };
    let merge = which == "board-merge";
    let own_trees = raw.replace("Spawn enemies in", "Worktree: yes\nSpawn enemies in").replace("Files: server/\n", "Files: server/\nWorktree: yes\n");
    let b = parse(if merge { &own_trees } else { raw });
    let mut tasks = b.tasks(|_| None);
    if which == "board-long" { tasks.insert(23, Task { state: T::Running, session: Some("demo-23".into()) }); }
    // The demo sessions keep their old names (demo-4 = step 1.2): `--demo many` fills in sessions demo-0..20.
    if full { for (sess, id, state) in [(4, 1002, T::Running), (5, 1003, T::Paused), (6, 1004, T::NeedsYou), (7, 1005, T::Failed), (8, 1006, T::Check), (12, 1010, T::Check), (13, 1011, T::Check)] { tasks.insert(id, Task { state, session: Some(format!("demo-{sess}")) }); } }
    snap.board_tasks.insert(p.clone(), tasks);
    snap.board_auto = Default::default();
    if full {
        let until = now_ms() + 47.0 * 60e3;
        snap.board_auto.on.insert(p.clone());
        if which == "board-trust-zip" { snap.board_auto.trust_waits.insert(p.clone(), [(1011, Some(crate::git::Far::say(crate::trust::ASK_HERE)))].into()); }
        if which == "board-trust" {
            let got = format!("{p}\\.worktrees\\board-1011\\got");
            let far = crate::git::Far { file: format!("{got}\\.git\\config"), to: r"\\files\share\git.inc".into(), why: format!(r"Git is off here: {got}\.git\config leads to another PC or a device (\\files\share\git.inc), and git would sign in there with your Windows account. If you don't know that file, delete the folder it came with"), repo: got, ..Default::default() };
            snap.board_auto.trust_waits.insert(p.clone(), [(1010, None), (1011, Some(far))].into()); }
        if memory { snap.board_auto.low_mem = Some(crate::board::LowMem { free: 5 << 29, limit: 64 << 30 }); }
        else { snap.board_auto.pause = Some(crate::board::Pause { pct: 92.0, weekly: false, until: Some(until) }); }
        snap.board_auto.held.insert(p.clone(), vec![1007]);
        snap.board_auto.resume_at.insert(p.clone(), [(1003, until)].into());
        // Step 1.1 is ticked off with a part nobody verified.
        snap.board_unverified.insert(p.clone(), HashMap::from([(1001, "bullets despawning off screen in a real run".to_string())]));
        // The helpers' notes: step 1.6's chat and the stage it is in.
        if let Some(s) = snap.sessions.iter_mut().find(|s| s.session_id == "demo-8") { s.recap = Some("Added rapid fire and the shield as drops; every tenth enemy leaves one.\ncargo test passes (14 tests).\nThe wave timer in the drop code is still a stub.".into()); }
        if let Some(i) = b.stage_of(1006) { snap.board_auto.wraps.insert(p.clone(), HashMap::from([(crate::board::stage_key(&b, i), "Shooting, collisions and power-ups are in; score counts up.\nNot tried by hand: power-up pickup while the shield is up.\nThe next stage needs the wave timer finished before the boss fight.".to_string())])); }
    }
    snap.board_auto.checks.clear();
    if full {
        use crate::{board::{CheckPhase as P, StepCheck}, gate::{Attempt, CheckResult, Outcome}};
        let mk = |phase, effort: &str, fixes, retries, result: Option<CheckResult>| StepCheck { phase, attempt: Attempt { restarts: 0, effort: Some(effort.into()), model: None, fixes, reruns: 0, asks: 0, resumes: 0 }, retries, command: "cargo test".into(), result, at: now_ms() };
        let fail = CheckResult { outcome: Outcome::Exited(101), tail: "running 12 tests\ntest enemy::wave_speed ... FAILED\n\nfailures:\n    enemy::wave_speed\n\nthread 'enemy::wave_speed' panicked at src/enemy.rs:48:9:\nassertion `left == right` failed\n  left: 1.0\n right: 1.6".into(), files: vec!["src/enemy.rs".into()] };
        let ok = CheckResult { outcome: Outcome::Exited(0), tail: "test result: ok. 12 passed".into(), files: vec![] };
        snap.board_auto.checks.insert(p.clone(), HashMap::from([(1002, mk(P::Running, "high", 0, 0, None)), (1005, mk(P::Fixing, "medium", 1, 0, Some(fail.clone()))), (1006, mk(P::Paused(format!("{}its last message says the wave timer is still a stub", crate::gate::REVIEW_SAYS)), "xhigh", 0, 0, None)), (1001, mk(P::Passed, "medium", 0, 0, Some(ok))),
            // Step 2.1: [~] with no chat on it, the board gave up on it.
            (2001, mk(P::Paused("the retry could not be started".into()), "high", 0, 1, None)),
            // `Checks: shared`: one run under way that stands for steps 1.2 and 1.10; step 1.11's check (another command) waits its turn.
            (1010, mk(P::Running, "medium", 0, 0, None)), (1011, StepCheck { command: "cargo clippy".into(), ..mk(P::Queued, "low", 0, 0, None) })]));
        if merge {
            snap.board_tasks.get_mut(&p).unwrap().insert(1002, Task { state: T::Check, session: Some("demo-4".into()) });
            for id in [1002, 2001] { snap.board_auto.checks.get_mut(&p).unwrap().insert(id, mk(P::Paused(crate::board::MERGE_WAITS.into()), "medium", 0, 0, None)); }
            snap.board_auto.trust_waits.insert(p.clone(), [(1002, None), (2001, None)].into());
        }
        snap.board_auto.runs.insert(p.clone(), CheckRun { steps: if merge { vec![1010] } else { vec![1002, 1010] }, started: now_ms() - 6.3 * 60e3, usual: Some(8 * 60), limit: 25 * 60, overdue: false });
    }
    snap.agents.insert(p.clone(), vec!["code-reviewer".into(), "game-designer".into()]);
    let mut b = b; if let Some(w) = snap.board_why.get(&p) { b.errors.push(w.clone()); } // (as `board::Cache` does)
    // `board-bad` runs by itself and has stood still for a while: the project list and the phone say so.
    if let Some(e) = b.errors.first().filter(|_| which == "board-bad") { snap.board_auto.on.insert(p.clone()); snap.board_auto.broken.insert(p.clone(), e.clone()); }
    snap.boards.insert(p, Arc::new(b));
    if let Some(p2) = snap.projects.get(1).map(|p| p.path.clone()) {
        let b = parse("# Board: Bot v2\n\n## [x] 1. Slash commands\nRegister /ping and /help.\n\n## [ ] 2. Moderation tools\nWarn, mute and a log channel.\n");
        snap.board_tasks.insert(p2.clone(), b.tasks(|_| None));
        snap.boards.insert(p2, Arc::new(b));
    }
}

/// The phone page's boards on made-up projects (`phone::read::DEMO_BOARD`).
pub fn demo_phone_board(snap: &mut Snapshot, which: &str) { demo_sessions(snap); demo_board(snap, which); }

/// `--shot --demo many` only: replaces the session list with ~20 fake sessions across the projects, in mixed
/// states, to check how the list and overview hold up with lots of tasks running. Drawn only, never acted on.
pub(super) fn demo_sessions(snap: &mut Snapshot) {
    let now = now_ms();
    // Fake projects and boards too, so a screenshot shows none of the user's real project names.
    snap.projects = [("Space Shooter", r"C:\code\space-shooter"), ("Discord Bot", r"C:\code\discord-bot"), ("Website", r"C:\code\website"), ("Video Tools", r"C:\code\video-tools"), ("Smart Home", r"C:\code\smart-home")]
        .iter().map(|(n, p)| crate::backend::Project { name: (*n).into(), path: (*p).into() }).collect();
    demo_board(snap, "board");
    let paths: Vec<String> = snap.projects.iter().map(|p| p.path.clone()).collect();
    let items: [(&str, Level, bool, &str, f64); 21] = [
        ("Fix the drone pathing bug", Level::You, true, "Needs permission: Bash cargo test --release", 30.0),
        ("Owner-only view toggle", Level::Busy, true, "Editing src/ServerScriptService/Admin.lua", 4.0),
        ("Shop UI polish", Level::Busy, true, "Running Bash: npm run build", 12.0),
        ("Weekly VOD highlights", Level::Busy, true, "Reading clips/2026-11-17/index.json", 20.0),
        ("Pick a save format", Level::You, true, "Asked you a question: JSON or binary saves?", 95.0),
        ("Leaderboard datastore", Level::Busy, true, "ToolSearch: select:mcp__game_studio__run_script", 7.0),
        ("Refactor the bot commands", Level::Busy, true, "Writing src/commands/music.ts", 3.0),
        ("Boss fight balancing", Level::Failed, true, "You've hit your session limit · resets 6:50am (America/New_York)", 240.0),
        ("Drone upgrade tree design", Level::Ready, true, "Done: the upgrade tree has 4 tiers and a prestige reset", 300.0),
        ("Bot slash commands", Level::Ready, true, "Done: registered 6 commands and tested them", 900.0),
        ("Map lighting pass", Level::Busy, true, "Generating material: wet asphalt", 15.0),
        ("Audit the remote events", Level::Busy, true, "Grep: FireServer across 41 scripts", 9.0),
        ("Thumbnail generator", Level::Ready, true, "Done: 12 thumbnails written to out/", 1800.0),
        ("Nightly stats digest", Level::Busy, true, "Bash: node digest.js --since yesterday", 25.0),
        ("Pet follow AI", Level::Done, false, "Finished 3h ago", 10800.0),
        ("Old matchmaking spike", Level::Done, false, "Finished yesterday", 90000.0),
        ("Trading system review", Level::Busy, true, "Reading TradeService.lua lines 200-420", 6.0),
        ("Discord welcome card", Level::Ready, true, "Done: welcome card renders at 2x", 600.0),
        ("Animation retargeting", Level::Busy, true, "generate_animation: idle → walk blend", 18.0),
        ("Lobby music loop", Level::Done, false, "Finished 5h ago", 18000.0),
        ("Clip auto-tagger", Level::Busy, true, "Running Bash: python tag.py --batch 40", 11.0),
    ];
    let models = ["claude-opus-5-6", "claude-fable-5-2", "claude-sonnet-5-6", "claude-haiku-5-5"];
    snap.sessions = items.iter().enumerate().map(|(i, (name, level, live, act, ago_s))| SessionView {
        session_id: format!("demo-{i}"), bg_id: None, remote_url: None,
        kind: (if i % 5 == 3 { "interactive" } else if i % 7 == 2 { "background" } else { "dashboard" }).into(),
        name: (*name).into(), cwd: paths[i % paths.len()].clone(), live: *live, level: *level,
        label: match level { Level::You => "Needs you", Level::Busy => "Working", Level::Ready => "Done", Level::Done => "Closed", Level::Failed => "Limit hit · resets 6:50am" }.into(),
        wait: if *level == Level::You { crate::backend::Wait::Reply(String::new()) } else { crate::backend::Wait::None },
        last_activity: Some((*act).into()), last_ts: now - ago_s * 1000.0, started_at: now - (ago_s + 600.0) * 1000.0,
        tokens_today: Some(((i as u64 * 7919) % 90 * 1000 + 600, 50_000)), cost_usd: Some(((i as u64 * 7919) % 90) as f64 * 0.37 + 0.12), tokens_total: Some((i as u64 * 7919) % 90 * 180_000 + 60_000), model: Some(models[i % models.len()].into()),
        agents_running: if i % 6 == 1 { 2 } else { 0 }, context_pct: Some(((i * 13) % 80 + 5) as f64), is_our_chat: true,
        saved_model: None, saved_effort: None, credit: i % 4 == 1, saved_billing: if i % 4 == 1 { Some("credit".into()) } else { None }, add_dirs: if i == 0 { vec![r"C:\code\shared-lib".into()] } else { vec![] },
        branch: Some(if i == 0 { "feature/dash".into() } else { "main".into() }),
        board_step: None,
        board_gone: false, recap: None,
    }).collect();
}

/// `--demo max`: 10 projects (some with very long names) and 30 chats with long titles, for layout checks.
pub(super) fn demo_max(snap: &mut Snapshot) {
    demo_sessions(snap);
    let extra = [("An Extremely Long Project Name That Keeps On Going Forever", r"C:\code\long-one"), ("Inventory", r"C:\code\inventory"), ("Weather Station Firmware And Dashboard", r"C:\code\weather"), ("Docs", r"C:\code\docs"), ("Mobile App (React Native, iOS + Android)", r"C:\code\mobile")];
    snap.projects.extend(extra.iter().map(|(n, p)| crate::backend::Project { name: (*n).into(), path: (*p).into() }));
    let paths: Vec<String> = snap.projects.iter().map(|p| p.path.clone()).collect();
    let base = snap.sessions.clone();
    for i in 0..30 - base.len().min(30) {
        let mut s = base[i % base.len()].clone();
        s.session_id = format!("demo-x{i}");
        s.name = format!("A really long chat title number {i} that would never fit on any card or label");
        snap.sessions.push(s);
    }
    for (i, s) in snap.sessions.iter_mut().enumerate() { s.cwd = paths[i % paths.len()].clone(); }
}

/// The file a public demo chat works on: the one its activity line names, else `src/main.rs`.
fn public_target(act: &str) -> String { act.split_whitespace().last().filter(|w| w.contains('/') || w.contains('.')).unwrap_or("src/main.rs").to_string() }

/// Public mode: the finished edit of every demo chat (step `demo-t5` of its `public_feed`, +24 -6) for `Snapshot.code`. The first
/// project's git status gets a `src/main.rs`, the file its chats without a named one edit, so theirs is there to commit.
pub(super) fn public_code(snap: &mut Snapshot) {
    use crate::code::{Edit, Hunk, State};
    const LINES: [&str; 33] = [" /// The entries to show, newest first.", "-pub fn visible(items: &[Item]) -> Vec<Item> {", "-    let mut out = items.to_vec();", "-    out.retain(|x| !x.hidden);", "-    out.sort_by_key(|x| x.when);", "-    out.reverse();", "-    out",
        "+pub fn visible(items: &[Item], limit: usize) -> Vec<Row> {", "+    let mut seen = HashSet::new();", "+    let mut out = Vec::with_capacity(items.len().min(limit));", "+    for it in items.iter().rev() {", "+        if it.hidden {", "+            continue;", "+        }", "+        // The same name twice: only the newest one shows.", "+        if !seen.insert(it.name.to_lowercase()) {", "+            continue;", "+        }", "+        out.push(Row::from(it));", "+        if out.len() == limit {", "+            break;", "+        }", "+    }", "+    out",
        " }", " ", "+impl From<&Item> for Row {", "+    fn from(it: &Item) -> Self {", "+        Row { id: it.id, label: it.name.clone() }", "+    }", "+}", "+", "+pub const PAGE: usize = 12;"];
    let start = now_ms() - 15.0 * 60e3; // where `public_feed` puts the step
    let hunks = vec![Hunk { old_start: 41, new_start: 41, lines: LINES.iter().map(|l| l.to_string()).collect() }];
    snap.code = Arc::new(snap.sessions.iter().map(|s| {
        let path = format!("{}\\{}", s.cwd.trim_end_matches('\\'), public_target(s.last_activity.as_deref().unwrap_or_default()).replace('/', "\\"));
        (s.session_id.clone(), Arc::new(vec![Edit { tool_id: "demo-t5".into(), tool: "Edit".into(), path, hunks: hunks.clone(), state: State::Done, ts_start: Some(start), ts_end: Some(start + 2800.0), ..Default::default() }]))
    }).collect());
    let Some(first) = snap.projects.first().map(|p| p.path.clone()) else { return };
    if let Some(f) = Arc::make_mut(&mut snap.git).get_mut(&first).and_then(|g| g.files.iter_mut().find(|f| *f == "src/audio/mixer.rs")) { *f = "src/main.rs".into(); }
}

/// Public mode: a made-up conversation for a demo chat (`home_demo` ids), built from its title and activity line. Drawn only.
pub(super) fn public_feed(snap: &Snapshot, id: &str) -> FeedView {
    use crate::transcript::{tool_cat, FeedItem, FeedKind, ToolCat};
    let Some(s) = snap.sessions.iter().find(|s| s.session_id == id) else { return FeedView { session_id: id.to_string(), version: u64::MAX, ..Default::default() } };
    let act = s.last_activity.clone().unwrap_or_default();
    let now = now_ms();
    let t0 = now - 20.0 * 60e3; // starts 20 min before "now"
    let target = public_target(&act);
    // The tool line for the activity ("Running cargo test" -> "Bash: cargo test").
    let live_tool = if let Some(c) = act.strip_prefix("Running ") { Some(format!("Bash: {c}")) } else if act.starts_with("Editing ") { Some(format!("Edit: {target}")) } else if act.starts_with("Writing ") { Some(format!("Write: {target}")) } else if act.starts_with("Reading ") { Some(format!("Read: {target}")) } else { None };
    let mut items: Vec<FeedItem> = vec![];
    let mut push = |kind: FeedKind, text: String, i: usize, done: bool| { let tool_id = matches!(kind, FeedKind::Tool).then(|| format!("demo-t{i}")); let done = done && tool_id.is_some(); /* `done` on a User or Claude line marks an aside */ items.push(FeedItem { kind, text, ts: t0 + i as f64 * 60e3, tool_id, done }); };
    push(FeedKind::User, format!("Let's work on \"{}\". Look at how it works today, keep the change small, and tell me what you decide.", s.name), 0, true);
    push(FeedKind::Claude, "On it. I'll read the code around it first so the change fits what is already there.".into(), 1, true);
    push(FeedKind::Tool, format!("Read: {target}"), 2, true);
    push(FeedKind::Tool, format!("Grep: {} in src/", s.name.split_whitespace().next().unwrap_or("todo").to_lowercase()), 3, true);
    push(FeedKind::Claude, "Found it. The logic lives in one place and two callers use it, so I can change it without touching the rest. Plan: add the new case, update both callers, then run the tests.".into(), 4, true);
    push(FeedKind::Tool, format!("Edit: {target}"), 5, true);
    match s.level {
        Level::Busy => { if let Some(t) = live_tool { push(FeedKind::Tool, t, 6, false); } }
        Level::You => push(FeedKind::Claude, if s.name == "ffmpeg queue" { "The queue is ready. To encode with the GPU I need to run ffmpeg once as a test, can I?".to_string() } else { "I have two ways to do this and they lead to different code. I'd like your call before I go on.".to_string() }, 6, true),
        Level::Ready | Level::Done => { push(FeedKind::Tool, "Bash: cargo test".into(), 6, true); push(FeedKind::Claude, format!("{}\n\nAll tests pass. I kept the change to the files above and left the rest alone.", act.trim_start_matches("Done: ").trim_start_matches("Finished ")), 7, true); }
        Level::Failed => push(FeedKind::Claude, "You've hit your session limit · resets 6:50am".into(), 6, true),
    }
    // `CATZ_DEMO_SAY=<markdown>`: one more reply with that text, to look at how a reply is drawn.
    if let Ok(t) = std::env::var("CATZ_DEMO_SAY") { push(FeedKind::Claude, t, 8, true); }
    let mut stats = crate::transcript::Stats::default();
    for f in &items { match f.kind { FeedKind::User => stats.prompts += 1, FeedKind::Claude => stats.replies += 1, FeedKind::Tool => match tool_cat(&f.text) { ToolCat::Command => stats.commands += 1, ToolCat::Read => { stats.reads += 1; stats.files_read += 1 } ToolCat::Edit => { stats.edits += 1; stats.files_changed += 1 } ToolCat::Search => stats.searches += 1, _ => stats.other += 1 } } }
    stats.first_ts = t0;
    let pending = match s.name.as_str() {
        "Cave noise" => vec![Pending { request_id: "req-cave".into(), tool: "AskUserQuestion".into(), summary: String::new(), description: None, suggestions: None,
            input: json!({ "questions": [{ "header": "Caves", "question": "Cellular automata or 3D noise for the caves?", "multiSelect": false, "options": [
                { "label": "Cellular automata", "description": "Organic tunnels, cheap to generate, easy to tune" },
                { "label": "3D noise", "description": "Real overhangs and vertical shafts, costs more per chunk" } ] }] }) }],
        "ffmpeg queue" => vec![Pending { request_id: "req-ffmpeg".into(), tool: "Bash".into(), summary: "Bash: ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv".into(), description: Some("Test the GPU encode".into()), suggestions: None,
            input: json!({ "command": "ffmpeg -hwaccel cuda -i in.mkv -c:v hevc_nvenc out.mkv", "description": "Test the GPU encode" }) }],
        _ => vec![],
    };
    let tool_secs: HashMap<String, f64> = [("demo-t2", 0.4), ("demo-t3", 1.2), ("demo-t5", 2.8), ("demo-t6", 12.3)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
    FeedView { session_id: id.to_string(), feed: items, pics: HashMap::new(), model: s.model.clone(), stats, version: u64::MAX,
        chat: Some(ChatView { alive: s.live, busy: s.level == Level::Busy, draft: String::new(), tool_secs, turn_tokens: (s.level == Level::Busy).then_some((1840, 48_300)), context: 48_300, window: None, error: None, permission_mode: "manual".into(), queued: 0, model: s.model.clone(), credit: s.credit, pending }),
        subagents: vec![] }
}

const DEMO_LIVE: &str = "    let mut out = Vec::with_capacity(items.len());\n    for it in items {\n        if it.hidden { continue; }\n        let key = (it.kind, it.name.to_lowercase());\n        if !seen.insert(key) { continue; }\n\n        out.push(Row { id: it.id, label: it.name.clone(), when: it.ts });\n    }\n    out.sort_by(|a, b| b.when.total_cmp(&a.when));\n    out.truncate(LIMIT);\n    out\n}\n";

/// `--demo code`: made-up edits of a chat in `cwd` for the Code tab (a new file, an edit with line numbers, a failed edit, one still running).
pub(super) fn demo_code(cwd: &str) -> Arc<Vec<crate::code::Edit>> {
    use crate::code::{Edit, Hunk, State};
    let now = now_ms();
    let f = |n: &str| format!("{}\\{n}", cwd.trim_end_matches('\\'));
    let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    Arc::new(vec![
        Edit { tool_id: "c1".into(), tool: "Write".into(), path: f("src\\recent.rs"), created: true, state: State::Done, ts_start: Some(now - 600e3), ts_end: Some(now - 598.6e3),
            hunks: vec![Hunk { old_start: 0, new_start: 1, lines: l(&["+//! Recently used items, newest first.", "+use std::collections::HashSet;", "+", "+pub const LIMIT: usize = 12;", "+", "+pub struct Row { pub id: u64, pub label: String, pub when: f64 }", "+", "+pub fn recent(items: Vec<Item>) -> Vec<Row> {", "+    let mut seen = HashSet::new();", "+    todo!()", "+}"]) }], ..Default::default() },
        Edit { tool_id: "c2".into(), tool: "Edit".into(), path: f("src\\ui\\sidebar.rs"), state: State::Done, ts_start: Some(now - 420e3), ts_end: Some(now - 419.2e3),
            hunks: vec![Hunk { old_start: 41, new_start: 41, lines: l(&["     fn draw(&mut self, ui: &mut Ui) {", "-        let rows = self.items.clone();", "+        let rows = crate::recent::recent(self.items.clone());", "         for r in rows {", "-            ui.label(&r.name);", "+            ui.label(&r.label);", "         }"]) }], ..Default::default() },
        Edit { tool_id: "c3".into(), tool: "Edit".into(), path: f("src\\ui\\sidebar.rs"), state: State::Failed, ts_start: Some(now - 300e3), ts_end: Some(now - 299.9e3), error: "String to replace not found in file.".into(),
            hunks: vec![Hunk { old_start: 0, new_start: 0, lines: l(&["-    fn header(&self)", "+    fn header(&self, ui: &mut Ui)"]) }], ..Default::default() },
        Edit { tool_id: "c4".into(), tool: "Write".into(), path: f("src\\recent.rs"), state: State::Done, ts_start: Some(now - 60e3), ts_end: Some(now - 59e3),
            hunks: vec![Hunk { old_start: 8, new_start: 8, lines: l(&[" pub fn recent(items: Vec<Item>) -> Vec<Row> {", "     let mut seen = HashSet::new();", "-    todo!()", "+    let mut out = Vec::with_capacity(items.len());"]) }], ..Default::default() },
    ])
}

/// `--demo code`: the tool call being typed right now, in the Code tab.
pub(super) fn demo_live(cwd: &str) -> crate::chat::LiveView {
    let mut l = crate::chat::LiveView { id: "c5".into(), name: "Edit".into(), path: Some(format!("{}\\src\\recent.rs", cwd.trim_end_matches('\\'))), first: 1, lines: 20, total: 0, old: None, full: None, started: now_ms() - 6e3, written: None,
        code: format!("//! Recently used items, newest first.\nuse std::collections::HashSet;\n\npub const LIMIT: usize = 12;\n\npub struct Row {{ pub id: u64, pub label: String, pub when: f64 }}\n\npub fn recent(items: Vec<Item>) -> Vec<Row> {{\n    let mut seen = HashSet::new();\n{}", DEMO_LIVE.trim_end_matches('\n').trim_end_matches('}').trim_end()) };
    // The Code tab puts it into its made-up file: half of a loop, written over a line of it.
    let new = "    for it in items {\n        // hidden ones don't count\n        if it.hidden || it.name.is_emp";
    l.full = Some(Arc::new(("    for it in items {\n        if it.hidden { continue; }\n".into(), new.into())));
    l.total = l.code.chars().count();
    l
}

/// `--shot --demo term`: canned terminals for one project (colours, bold / dim / inverse / underline, 256 + truecolor, box drawing,
/// a wide character, a cursor after the prompt) plus a second one whose shell has exited. Fed through `Session::fake`: no process.
pub(super) fn demo_terms(project: &str) -> Vec<terminal_view::TermItem> {
    let mut a = String::new();
    a.push_str("\x1b[1;36mPS\x1b[0m \x1b[32mC:\\demo\\beyond\x1b[0m> cargo test movement\r\n");
    a.push_str("\x1b[2m   Compiling\x1b[0m beyond v0.3.1\r\n\x1b[1;32m    Finished\x1b[0m test profile in 4.21s\r\n\r\nrunning 3 tests\r\n");
    a.push_str("test movement::wall_jump ... \x1b[32mok\x1b[0m\r\ntest movement::coyote ... \x1b[32mok\x1b[0m\r\ntest movement::slide ... \x1b[1;31mFAILED\x1b[0m\r\n\r\n");
    a.push_str("┌──────────────┬───────┐\r\n│ suite        │ time  │\r\n├──────────────┼───────┤\r\n│ movement     │ 0.4 s │\r\n└──────────────┴───────┘\r\n");
    a.push_str("\x1b[7m inverse \x1b[0m \x1b[4munderline\x1b[0m \x1b[38;2;255;170;60mtruecolor\x1b[0m \x1b[38;5;141m256\x1b[0m 你好 → ✓\r\n");
    for i in 0..16 { a.push_str(&format!("\x1b[48;5;{i}m  ")); }
    a.push_str("\x1b[0m\r\n");
    for i in (16..52).step_by(1) { a.push_str(&format!("\x1b[48;5;{}m ", i + 36 * (i % 6))); }
    a.push_str("\x1b[0m\r\n\x1b[1;36mPS\x1b[0m \x1b[32mC:\\demo\\beyond\x1b[0m> ");
    let b = "\x1b[1;36mPS\x1b[0m \x1b[32mC:\\demo\\beyond\x1b[0m> npm run dev\r\n\x1b[2m> beyond-web@0.1.0 dev\x1b[0m\r\n\r\n  \x1b[32m➜\x1b[0m  Local:   \x1b[36mhttp://localhost:5173/\x1b[0m\r\n";
    let one = crate::term::Session::fake(a.as_bytes(), 80, 24);
    let two = crate::term::Session::fake(b.as_bytes(), 80, 24);
    two.finish(Some(0));
    vec![
        terminal_view::TermItem { id: "demo-term-1".into(), project: project.into(), title: "pwsh".into(), session: one, chat: None },
        terminal_view::TermItem { id: "demo-term-2".into(), project: project.into(), title: "pwsh · dev server".into(), session: two, chat: None },
    ]
}

/// `--shot --demo chat-term` (with `HOME_SHOT_TAB=Commands HOME_SHOT_CHAT="Wall jump"`): `demo_terms` plus the terminal of the demo chat
/// "Wall jump" (`home-3`), a command still running under the cursor.
pub(super) fn demo_chat_terms(project: &str) -> Vec<terminal_view::TermItem> {
    let mut s = String::new();
    s.push_str("\x1b[1;36mPS\x1b[0m \x1b[32mC:\\demo\\beyond\x1b[0m> cargo test movement\r\n\x1b[2m   Compiling\x1b[0m beyond v0.3.1\r\n\x1b[1;32m    Finished\x1b[0m test profile in 4.21s\r\n\r\nrunning 3 tests\r\n");
    s.push_str("test movement::wall_jump ... \x1b[32mok\x1b[0m\r\ntest movement::coyote ... \x1b[32mok\x1b[0m\r\ntest movement::slide ... ");
    let mut v = demo_terms(project);
    v.push(terminal_view::TermItem { id: "demo-term-chat".into(), project: project.into(), title: "Wall jump".into(), session: crate::term::Session::fake(s.as_bytes(), 80, 24), chat: Some("home-3".into()) });
    v
}

/// `--demo git`: the home demo's data with one big repo (Beyond: 21 changed files from three chats and nobody, a commit to push),
/// for `--shot --view git`. Never touches git. `gone` (`--demo git-gone`): nothing changed, and the branch was deleted on the remote.
/// Both have a repo of somebody else in the project, with the button that says yes to it (`gone`: five of them).
/// `--demo git-ask`: the first project isn't trusted yet. `far` (`--demo git-far`): it is, but a file in it leads to another PC, in a repo behind a link.
pub(super) fn demo_git_ask(snap: &mut Snapshot, far: bool) {
    let Some(path) = snap.projects.first().map(|p| p.path.clone()) else { return };
    if let Some(g) = Arc::make_mut(&mut snap.git).get_mut(&path) { let at = |f: &str| format!("{path}\\{f}");
        let far = far.then(|| crate::git::Far { file: at("vendor\\tiles\\.git\\config"), to: r"\\nas\git\shared.inc".into(), repo: at("vendor\\tiles"), real: r"D:\Shared\tiles".into(), link: at("vendor"), ..Default::default() });
        *g = crate::git::Status { far, ask: true, branch: "main".into(), ..Default::default() }; }
}
pub(super) fn demo_git(snap: &mut Snapshot, gone: bool) {
    let Some((mut d, _)) = crate::home_demo::demo_by_name("home") else { return };
    d.limits = snap.limits.clone(); d.history = snap.history.clone(); d.usage = snap.usage.clone();
    let Some(path) = d.projects.first().map(|p| p.path.clone()) else { return };
    let files: Vec<String> = ["src/world/erosion.rs", "src/world/mod.rs", "assets/noise.png", "src/player/jump.rs", "src/player/mod.rs",
        "src/ui/inventory.rs", "src/ui/hud.rs", "src/ui/mod.rs", "src/data/recipes.rs", "cargo.lock", "cargo.toml", "readme.md", "tests/movement.rs", "docs/", "examples/erosion.rs"].iter().map(|s| s.to_string()).collect();
    if let Some(g) = Arc::make_mut(&mut d.git).get_mut(&path) { g.files = files; g.untracked = 2; g.added = 1; g.branch = "master".into(); g.ahead = 1; g.behind = 0; g.closed = vec!["tools/noise".into()]; g.strangers = vec![crate::git::Stranger { name: "tools/noise".into(), folder: format!("{path}\\tools\\noise"), config: format!("{path}\\tools\\noise\\.git\\config") }]; if gone { let one = g.strangers[0].clone(); for n in ["terrain", "ffi", "shaders", "tables"] { g.closed.push(format!("tools/{n}")); g.strangers.push(crate::git::Stranger { name: format!("tools/{n}"), ..one.clone() }); } g.files.clear(); g.untracked = 0; g.added = 0; g.conflicts = 0; g.ahead = 0; g.upstream = true; g.gone = true; } }
    let touch = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let id = |d: &Snapshot, t: &str| d.sessions.iter().find(|s| s.name == t).map(|s| s.session_id.clone());
    let mut set: Vec<(String, Vec<String>)> = vec![];
    for (title, t) in [("Erosion pass", touch(&["src/world/erosion.rs", "src/world/mod.rs", "assets/noise.png", "examples/erosion.rs"])), ("Wall jump", touch(&["src/player/jump.rs", "src/player/mod.rs", "tests/movement.rs"])), ("Inventory UI", touch(&["src/ui/inventory.rs", "src/ui/hud.rs", "src/ui/mod.rs"]))] {
        if let Some(id) = id(&d, title) { set.push((id, t)); }
    }
    let ch = Arc::make_mut(&mut d.changes);
    for (id, t) in set { ch.insert(id, crate::backend::ChatChanges { touched: t, out_of_scope: vec![] }); }
    *snap = d;
}

/// `--demo usage`: the home demo's projects with made-up token totals for every range.
pub(super) fn demo_usage(snap: &mut Snapshot) {
    let Some((mut d, _)) = crate::home_demo::demo_by_name("home") else { return };
    d.usage = snap.usage.clone(); d.history = Arc::new(crate::history::demo());
    d.usage.last_hour_by = Default::default();
    for (i, w) in d.usage.last_hour.iter_mut().enumerate() {
        let out = 9_000 + (i as u64 * 7_919) % 21_000;
        *w = crate::usage::Window { input: out / 9, output: out, cache_read: out * 60, cache_write: out * 3, requests: out / 900 + 1 };
        for (dir, model, p) in crate::history::demo_parts(w) { d.usage.last_hour_by.add(dir, model, &p); }
    }
    demo_limits(&mut d);
    *snap = d;
}

/// Plan limits with made-up readings, one per thing the prediction can say: a range, "may fill", "too early to tell".
pub(super) fn demo_limits(snap: &mut Snapshot) {
    use crate::{limit_log::{Reading, Which}, usage::{forecast, Limits, Window, FIVE_HOUR_MS, WEEK_MS}};
    let (now, h) = (now_ms(), 3600e3);
    // `gone` = hours since the window opened, `at` = percent at hours into it; the last one is now.
    let make = |which: Which, window: f64, gone: f64, at: &[(f64, f64)]| {
        let reset = now - gone * h + window;
        let r: Vec<Reading> = at.iter().filter_map(|&(t, pct)| Reading::new(now - (gone - t) * h, which, pct, Some(reset))).collect();
        let l = Limit { pct: at[at.len() - 1].1, resets_at: Some(reset), stale: false };
        let o = forecast(&l, which, &r, now);
        (Some(l), o)
    };
    let (five_hour, a) = make(Which::FiveHour, FIVE_HOUR_MS, 2.0, &[(0.5, 14.0), (1.0, 31.0), (1.5, 46.0), (2.0, 62.0)]);
    let (seven_day, b) = make(Which::Week, WEEK_MS, 96.0, &[(24.0, 13.0), (48.0, 34.0), (72.0, 44.0), (96.0, 61.0)]);
    let (fable, c) = make(Which::Fable, WEEK_MS, 9.0, &[(4.0, 3.0), (9.0, 9.0)]);
    snap.limits = Limits { saved_at: Some(now), five_hour, seven_day, fable, fable_seen_at: Some(now), outlook: [a, b, c] };
    snap.usage.five_hour_used = Some(Window { output: 2_100_000, ..Default::default() });
    snap.usage.seven_day_used = Some(Window { output: 14_600_000, ..Default::default() });
}

/// The demo repo's branches (branch menu, merge card).
pub(crate) fn demo_git_branches(now: f64) -> Vec<crate::git::Branch> {
    let b = |name: &str, remote: bool, h: f64, current: bool, upstream: bool| crate::git::Branch { name: name.into(), remote, at: (now - h * 3_600_000.0) as u64, current, upstream };
    vec![b("master", false, 0.2, true, true), b("release", false, 50.0, false, true), b("feature/erosion", false, 72.0, false, false), b("fix/wall-jump", false, 170.0, false, false), b("origin/ui-rework", true, 120.0, false, false)]
}
/// What the demo's merge card shows.
pub(crate) fn demo_git_preview() -> crate::git::MergePreview {
    crate::git::MergePreview { count: 4, subjects: ["feat(world): erosion stops after MAX_STEPS", "fix(player): wall jump keeps its height on slopes", "feat(ui): inventory grid with drag and drop", "chore: bump noise to 0.9"].iter().map(|s| s.to_string()).collect(), conflicts: Some(vec![]) }
}

/// Marks and line counts for the demo's changed files (what the backend reads from git for a real repo).
pub(crate) fn demo_git_info(files: &[String]) -> HashMap<String, crate::git::FileInfo> {
    files.iter().enumerate().map(|(i, f)| {
        let (mark, add, del) = match f.as_str() {
            "examples/erosion.rs" | "docs/" => ('?', 0, 0),
            "tests/movement.rs" => ('A', 64, 0),
            "readme.md" => ('D', 0, 31),
            _ => ('M', (i as u32 * 17) % 90 + 3, (i as u32 * 7) % 21),
        };
        (f.clone(), crate::git::FileInfo { mark, add, del, files: if f == "docs/" { 12 } else { 0 } })
    }).collect()
}

/// The diff the Git pane shows for the picked file in `--demo git`.
pub(crate) const DEMO_DIFF: &str = "diff --git a/src/world/erosion.rs b/src/world/erosion.rs\nindex 3f2a1c4..9b7d0e1 100644\n--- a/src/world/erosion.rs\n+++ b/src/world/erosion.rs\n@@ -41,9 +41,14 @@ pub fn erode(map: &mut HeightMap, drops: u32) {\n     for _ in 0..drops {\n         let mut drop = Drop::spawn(map);\n-        while drop.life > 0.0 {\n-            drop.step(map);\n-        }\n+        let mut steps = 0;\n+        while drop.life > 0.0 && steps < MAX_STEPS {\n+            drop.step(map);\n+            drop.life -= EVAPORATION;\n+            steps += 1;\n+        }\n+        map.deposit(drop.pos, drop.sediment);\n     }\n }\n \n@@ -88,6 +93,7 @@ impl Drop {\n         self.vel = self.vel * INERTIA + grad * (1.0 - INERTIA);\n         self.pos += self.vel.normalize_or_zero();\n+        self.sediment = self.sediment.min(self.capacity());\n     }\n }\n";

/// The History tab's commits in `--demo git` / `git-history`: the newest one not pushed yet (`demo_git` has ahead = 1).
pub(crate) fn demo_git_log(now: f64) -> Vec<crate::git::Commit> {
    let now = now as u64;
    [("feat(world): erosion stops after MAX_STEPS and drops its sediment", "Drops could run forever on flat ground; they now give up after MAX_STEPS and leave what they carry.", 12, false),
     ("fix(player): wall jump keeps its height on slopes", "", 95, true), ("feat(ui): inventory grid with drag and drop", "", 260, true), ("chore: bump noise to 0.9", "", 1500, true), ("docs: how world gen works", "", 3000, true)]
        .iter().enumerate().map(|(i, (s, b, min, pushed))| crate::git::Commit { sha: format!("demo{i}"), short: format!("{:07x}", 0x3f2a1c4 + i * 977), subject: s.to_string(), body: b.to_string(), author: "CatzPop".into(), at: now - min * 60_000, parents: 1, pushed: *pushed }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_code_matches_the_feed_and_git() {
        let (mut d, _) = crate::home_demo::demo_by_name("home").unwrap();
        let before = d.git[&d.projects[0].path].files.len();
        public_code(&mut d);
        for s in &d.sessions {
            let (feed, e) = (public_feed(&d, &s.session_id), &d.code[&s.session_id][0]);
            let step = feed.feed.iter().find(|m| m.tool_id.as_deref() == Some(e.tool_id.as_str())).unwrap();
            assert_eq!(step.text, format!("Edit: {}", crate::code::short_path(&e.path, &s.cwd)));
            assert_eq!(e.counts(), (24, 6));
        }
        let st = &d.git[&d.projects[0].path];
        assert_eq!(st.files.len(), before);
        assert_eq!(git_view::files_to_tick(st, &d.projects[0].path, &[d.code["home-2"][0].path.clone()]).len(), 1, "home-2's file can be committed");
    }
}
