use super::*;

/// 1-10 systems at small, normal and large windows: every star inside the scene, clear of the hole's disk,
/// the comms box and the roster, and not on top of another system.
#[test]
fn layout_fits() {
    for (w, h) in [(1280.0, 720.0), (1600.0, 900.0), (2560.0, 1440.0), (1100.0, 700.0)] {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        for n in 1..=MAX_SYSTEMS {
            for chats in [0, 7, MAX_CHATS] {
                let l = layout(n, chats, rect);
                assert_eq!(l.systems.len(), n);
                for (i, s) in l.systems.iter().enumerate() {
                    assert!(rect.shrink(40.0).contains(*s), "{w}x{h} n={n}: system {i} at {s:?} is off screen");
                    assert!(s.y + 60.0 * l.sc < l.roster.top() || chats == 0, "{w}x{h} n={n}: system {i} runs into the roster");
                    assert!(!l.comms.expand(20.0).contains(*s), "{w}x{h} n={n}: system {i} under the comms box");
                    let (dx, dy) = ((s.x - l.hole.x) / (l.rh * 4.6), (s.y - l.hole.y) / (l.rh * 1.6));
                    assert!(dx * dx + dy * dy > 1.0, "{w}x{h} n={n}: system {i} sits on the disk");
                    for (j, o) in l.systems.iter().enumerate().skip(i + 1) {
                        assert!(s.distance(*o) > 110.0 * l.sc, "{w}x{h} n={n}: systems {i} and {j} overlap ({:.0}px)", s.distance(*o));
                    }
                }
            }
        }
    }
}

/// Frame cost of the animated scene with events firing (prints ms/frame; run `cargo test --release game_frame -- --nocapture`).
#[test]
fn game_frame_cost() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    let mut gv = GameView::new().without_save();
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
    let mut total = std::time::Duration::ZERO;
    let frames = 240;
    let mut kinds = [false; 7];
    for f in 0..frames {
        if f % 20 == 10 {
            for c in &mut snap.chats { c.tokens_today = Some(f as u64 * 30_000); }
            if f == 130 { snap.projects[0].board = Some(demo::board(10, 4)); snap.chats[4].level = Level::Busy; snap.chats[0].level = Level::You; }
        }
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let t0 = std::time::Instant::now();
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, Some("sid-1")); });
        let _ = ctx.tessellate(std::mem::take(&mut out.shapes), 1.0);
        out.textures_delta.clear();
        if f >= 20 { total += t0.elapsed(); }
        for x in &gv.fx { kinds[match x.kind { FxKind::Packet { .. } => 0, FxKind::Ring { .. } => 1, FxKind::Burst { .. } => 2, FxKind::Gain { .. } => 3, FxKind::Done { .. } => 4, FxKind::Pulse { .. } => 5, FxKind::Meteors { .. } => 6 }] = true; }
    }
    let per = total.as_secs_f64() * 1000.0 / (frames - 20) as f64;
    println!("game frame: {per:.2} ms (x60 fps = {:.0}% of one core)", per * 6.0);
    assert!(gv.fx.len() <= 80);
    assert_eq!(kinds[..4], [true; 4], "packets, rings, bursts and gains should all have fired");
    assert!(gv.lifetime() >= 3, "a done board step scores");
}

/// An empty world (no projects, no chats) must draw without panicking: the game runs inside the app with panic = abort.
#[test]
fn empty_world_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = World::default();
    let mut gv = GameView::new().without_save();
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0));
    for f in 0..5 {
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
    }
}

/// With the side panel open the scene can be much narrower than the window: layout must not panic.
#[test]
fn layout_narrow_no_panic() {
    for w in (300..=1100).step_by(40) {
        for h in [440.0, 480.0, 600.0, 900.0] {
            for n in 0..=MAX_SYSTEMS { for chats in [0, 5, MAX_CHATS] { assert_eq!(layout(n, chats, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h))).systems.len(), n); } }
        }
    }
}

#[test]
fn roster_cards_fit() {
    for w in [1100.0, 1280.0, 1600.0, 2560.0] {
        let (cols, cw) = roster_grid(w);
        assert!(cw >= CARD_MIN_W - 0.01 && cw <= CARD_MAX_W);
        assert!(cols as f32 * (cw + CARD_GAP) - CARD_GAP <= w - 40.0 + 0.01);
    }
}

/// Draws one frame of `snap` at time `t` seconds.
fn frame(gv: &mut GameView, ctx: &egui::Context, snap: &World, t: f64) {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0));
    let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
    let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, snap, rect, None); });
    out.textures_delta.clear();
}

/// A chat going Busy -> Ready scores a finished chat and Matter and fires the gold sparks; the first snapshot only records.
#[test]
fn chat_finish_scores() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    for c in &mut snap.chats { c.level = Level::Ready; }
    snap.chats[0].level = Level::Busy;
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    assert_eq!(gv.save.chats_done, 0, "no finish yet");
    assert!(!gv.fx.iter().any(|x| matches!(x.kind, FxKind::Done { .. })));
    snap.chats[0].level = Level::Ready;
    frame(&mut gv, &ctx, &snap, 0.2);
    assert_eq!(gv.save.chats_done, 1);
    assert!(gv.fx.iter().any(|x| matches!(x.kind, FxKind::Done { .. })), "sparks fired");
    assert!(gv.lifetime() > 0, "a finished chat earns Matter");
    assert_eq!(gv.finished.len(), 1, "roster dot remembered");
}

/// The last step of a board turning Done earns a Wonder and fires the gold pulse over its star.
#[test]
fn wonder_fires_pulse() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(1, 1);
    snap.projects[0].board = Some(demo::board(4, 3));
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    assert!(!gv.fx.iter().any(|x| matches!(x.kind, FxKind::Pulse { .. })));
    snap.projects[0].board = Some(demo::board(4, 4));
    frame(&mut gv, &ctx, &snap, 0.2);
    assert!(gv.save.wonders.contains("D:/p0"));
    assert!(gv.fx.iter().any(|x| matches!(x.kind, FxKind::Pulse { .. })), "pulse fired");
    assert!(gv.notes.iter().any(|(_, s)| s.starts_with("Wonder lit: ")), "comms note added");
    assert!(gv.wonder_toast.is_some(), "wonder toast set");
}

/// Ship trail dots sit behind the heading and fade outward.
#[test]
fn ship_trail_is_behind() {
    let tr = paint::trail(10.0, 0.0);
    assert_eq!(tr.len(), 5);
    assert!(tr.iter().all(|&(x, y, _)| x < 0.0 && y.abs() < 1e-4));
    assert!(tr.windows(2).all(|w| w[1].0 < w[0].0 && w[1].2 > w[0].2));
}

/// A due meteor shower fires over a system and pays a one-off bonus; none before it is due.
#[test]
fn meteor_shower_pays_once() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    assert!(!gv.fx.iter().any(|x| matches!(x.kind, FxKind::Meteors { .. })), "not before it is due");
    gv.meteor_next = 0.15;
    frame(&mut gv, &ctx, &snap, 0.2);
    assert!(gv.fx.iter().any(|x| matches!(x.kind, FxKind::Meteors { .. })), "shower fired");
    assert_eq!(gv.lifetime(), meteor::reward(0));
    frame(&mut gv, &ctx, &snap, 0.3);
    assert_eq!(gv.lifetime(), meteor::reward(0), "paid once");
}

/// A due meteor shower with zero projects fires nothing and pays nothing, and the timer still moves on.
#[test]
fn meteor_none_without_projects() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(0, 0);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    gv.meteor_next = 0.15;
    frame(&mut gv, &ctx, &snap, 0.2);
    assert!(!gv.fx.iter().any(|x| matches!(x.kind, FxKind::Meteors { .. })), "no shower without a system");
    assert_eq!(gv.lifetime(), 0);
    assert!(gv.meteor_next > 0.2, "timer rescheduled");
}

/// After the scene was hidden (a gap over a second) or while the app has no data yet, changes only re-record: nothing scores.
#[test]
fn hidden_or_unready_scene_does_not_score() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    for c in &mut snap.chats { c.level = Level::Ready; }
    snap.chats[0].level = Level::Busy;
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    snap.chats[0].level = Level::Ready;
    frame(&mut gv, &ctx, &snap, 5.0);
    assert_eq!(gv.save.chats_done, 0, "a finish during a hidden gap is not scored");
    snap.chats[1].level = Level::Busy;
    frame(&mut gv, &ctx, &snap, 5.1);
    snap.ready = false;
    snap.chats[1].level = Level::Ready;
    frame(&mut gv, &ctx, &snap, 5.2);
    assert_eq!(gv.save.chats_done, 0, "no scoring while the snapshot is not ready");
}

/// Token growth on a chat is counted as tokens fed and fires packets; a falling counter scores nothing; the effect list stays capped.
#[test]
fn token_delta_feeds_and_fx_capped() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    for c in &mut snap.chats { c.tokens_today = Some(1_000); }
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    assert_eq!(gv.save.tokens_fed, 0);
    snap.chats[0].tokens_today = Some(41_000);
    frame(&mut gv, &ctx, &snap, 0.2);
    assert_eq!(gv.save.tokens_fed, 40_000);
    assert!(gv.fx.iter().any(|x| matches!(x.kind, FxKind::Packet { .. })), "packets fired");
    snap.chats[0].tokens_today = Some(500);
    frame(&mut gv, &ctx, &snap, 0.3);
    assert_eq!(gv.save.tokens_fed, 40_000, "a lower counter is not income");
    for k in 0..100 { gv.fx.push(Fx { t0: 0.3, kind: FxKind::Gain { n: k } }); }
    frame(&mut gv, &ctx, &snap, 0.4);
    assert!(gv.fx.len() <= 80, "fx capped, got {}", gv.fx.len());
}

/// Comms log: failed first, then needs-you, then the rest; newest first inside each group; silent chats left out.
#[test]
fn comms_failed_and_you_first() {
    let mk = |name: &str, level: Level, ts: f64| ChatInfo { name: name.into(), level, last_ts: ts, ..Default::default() };
    let infos = [mk("old-busy", Level::Busy, 5.0), mk("new-busy", Level::Busy, 9.0), mk("you", Level::You, 1.0), mk("bad", Level::Failed, 2.0), mk("silent", Level::Busy, 0.0)];
    let chats: Vec<Chat> = infos.iter().map(|s| Chat { s, sys: None }).collect();
    let names: Vec<&str> = comms::comms_order(&chats).iter().map(|c| c.s.name.as_str()).collect();
    assert_eq!(names, ["bad", "you", "new-busy", "old-busy"]);
}

/// Identical comms lines merge into one "x<n>" line at the newest time; different ones stay.
#[test]
fn comms_line_is_stale_after_ten_minutes() {
    assert!(!crate::comms::is_stale(1_000.0, 600_999.0));
    assert!(crate::comms::is_stale(1_000.0, 601_001.0));
    assert!(!crate::comms::is_stale(0.0, 9e12), "unknown time is never stale");
}

#[test]
fn stale_pulse_stays_in_range_and_moves() {
    let v: Vec<f32> = (0..60).map(|i| crate::comms::stale_pulse(i as f32 * 0.1)).collect();
    assert!(v.iter().all(|x| (0.34..=1.01).contains(x)));
    assert!(v.iter().cloned().fold(0.0, f32::max) - v.iter().cloned().fold(2.0, f32::min) > 0.5);
}

#[test]
fn comms_title_counts_needs_you() {
    assert_eq!(crate::comms::comms_title(0, 0, 0), "COMMS");
    assert_eq!(crate::comms::comms_title(0, 2, 0), "COMMS · 2 busy");
    assert_eq!(crate::comms::comms_title(3, 2, 0), "COMMS · 3 need you");
    assert_eq!(crate::comms::comms_title(3, 2, 2), "COMMS · 3 need you (2 stale)");
}

#[test]
fn comms_repeats_collapse() {
    let c = Color32::WHITE;
    let o = vec![(9.0, "a: x".to_string(), c, c), (8.0, "b: y".to_string(), c, c), (7.0, "a: x".to_string(), c, c), (6.0, "a: x".to_string(), c, c)];
    let r = comms::collapse_repeats(o);
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].0, r[0].1.as_str()), (9.0, "a: x x3"));
    assert_eq!(r[1].1, "b: y");
    assert!(comms::collapse_repeats(Vec::new()).is_empty());
    let single = comms::collapse_repeats(vec![(1.0, "z: q".to_string(), c, c)]);
    assert_eq!(single[0].1, "z: q");
}

/// Source files stay under ~500 lines (split into modules instead of growing).
#[test]
fn source_files_stay_small() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map_or(true, |x| x != "rs") { continue; }
        let n = std::fs::read_to_string(&p).map(|s| s.lines().count()).unwrap_or(0);
        assert!(n <= 520, "{} has {} lines", p.display(), n);
    }
}

/// Roster order: needs-you first, then failed, then live busy, then ready, then the rest.
#[test]
fn roster_rank_orders_by_urgency() {
    let mk = |level: Level, live: bool| ChatInfo { level, live, ..Default::default() };
    let you = rank(&mk(Level::You, true));
    let failed = rank(&mk(Level::Failed, true));
    let busy = rank(&mk(Level::Busy, true));
    let ready = rank(&mk(Level::Ready, true));
    let idle = rank(&mk(Level::Busy, false));
    assert!(you < failed && failed < busy && busy < ready && ready < idle);
}

/// Needs-you chats list longest wait (oldest activity) first; other groups stay newest first.
#[test]
fn roster_needs_you_longest_wait_first() {
    let mk = |name: &str, level: Level, ts: f64| ChatInfo { name: name.into(), level, live: true, last_ts: ts, ..Default::default() };
    let all = [mk("new_you", Level::You, 9000.0), mk("old_you", Level::You, 1000.0), mk("old_busy", Level::Busy, 2000.0), mk("new_busy", Level::Busy, 8000.0), mk("mid_you", Level::You, 5000.0)];
    let mut v: Vec<&ChatInfo> = all.iter().collect();
    v.sort_by(|a, b| roster_order(a, b));
    let names: Vec<&str> = v.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["old_you", "mid_you", "new_you", "new_busy", "old_busy"]);
}

/// The app fills `Chat::project` from its own lists: an index past the end of `World::projects` must not panic the host.
#[test]
fn chat_with_out_of_range_project_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 4);
    snap.chats[0].project = Some(99);
    snap.chats[1].project = Some(usize::MAX);
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// Far more projects and chats than the scene shows: the extras are dropped, nothing panics.
#[test]
fn triple_the_max_systems_and_chats_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = demo::world(MAX_SYSTEMS * 3, MAX_CHATS * 3);
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// Day rollover: the counter drops to zero, then grows again. The drop feeds nothing and never underflows; only the new growth counts.
#[test]
fn tokens_today_rollover_feeds_nothing() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(1, 1);
    snap.ready = true;
    snap.chats[0].tokens_today = Some(5_000);
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    snap.chats[0].tokens_today = Some(0);
    frame(&mut gv, &ctx, &snap, 0.2);
    assert_eq!(gv.save.tokens_fed, 0, "a drop to zero is not income");
    snap.chats[0].tokens_today = None;
    frame(&mut gv, &ctx, &snap, 0.3);
    snap.chats[0].tokens_today = Some(700);
    frame(&mut gv, &ctx, &snap, 0.4);
    assert!(gv.save.tokens_fed <= 700, "only new growth counts, got {}", gv.save.tokens_fed);
}

/// Projects with empty name and path, and the same path twice: the save key collides, nothing panics.
#[test]
fn empty_and_duplicate_projects_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(3, 4);
    snap.projects[0].name = String::new();
    snap.projects[0].path = String::new();
    snap.projects[1].path = snap.projects[2].path.clone();
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// NaN, infinite and negative context_pct / last_ts from a corrupt transcript: the ring and roster must not panic.
#[test]
fn nan_and_negative_context_and_last_ts_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 5);
    let ctxs = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -50.0, 1e9];
    let tss = [f64::NAN, -1.0, f64::INFINITY, 0.0, f64::MAX];
    for (i, c) in snap.chats.iter_mut().enumerate() {
        c.context_pct = Some(ctxs[i % 5]);
        c.last_ts = tss[i % 5];
    }
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// NaN, infinite and negative 5h/week usage percentages: the hole, corona and tooltip must not panic.
#[test]
fn nan_and_negative_usage_pct_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let vals = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -50.0, 1e9];
    for v in vals {
        let mut snap = demo::world(2, 3);
        snap.five_hour_pct = Some(v);
        snap.week_pct = Some(v);
        let mut gv = GameView::new().without_save();
        for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
    }
}

/// Boards with no steps but a stage index, empty step titles and a stage far past the end must draw without panic.
#[test]
fn degenerate_boards_draw() {
    use crate::world::{Board, Step, StepStatus};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(3, 3);
    let st = |t: &str, s| Step { id: 0, title: t.to_string(), status: s };
    snap.projects[0].board = Some(Board { steps: vec![], stage: Some(0) });
    snap.projects[1].board = Some(Board { steps: vec![st("", StepStatus::Done), st("", StepStatus::default())], stage: Some(usize::MAX) });
    snap.projects[2].board = Some(Board { steps: vec![], stage: None });
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// 500-character project and chat names (and a long path and board step title) must truncate, not panic or overflow the layout.
#[test]
fn very_long_names_draw() {
    use crate::world::{Board, Step, StepStatus};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let long = "W".repeat(500);
    let mut snap = demo::world(3, 5);
    for p in snap.projects.iter_mut() { p.name = long.clone(); }
    for c in snap.chats.iter_mut() { c.name = long.clone(); }
    snap.projects[0].board = Some(Board { steps: vec![Step { id: 1, title: long.clone(), status: StepStatus::default() }], stage: Some(0) });
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// Matter and lifetime near u64::MAX (panel and stats open) must draw, format and take new income without overflow.
#[test]
fn huge_matter_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = demo::world(3, 5);
    let mut gv = GameView::new().without_save();
    gv.demo_stats();
    gv.demo_lifetime(u64::MAX - 1);
    gv.demo_panel(&snap.projects[0].path, u64::MAX - 1);
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
    let mut busy = snap.clone();
    busy.ready = true;
    for c in busy.chats.iter_mut() { c.level = Level::Busy; }
    let mut ready = busy.clone();
    for c in ready.chats.iter_mut() { c.level = Level::Ready; }
    frame(&mut gv, &ctx, &busy, 1.0);
    frame(&mut gv, &ctx, &ready, 1.1);
    for f in 0..5 { frame(&mut gv, &ctx, &ready, 1.2 + f as f64 / 60.0); }
}

/// Chats with an empty session id draw, and any click on the scene only ever yields `GameAction::Chat` with that empty id.
#[test]
fn empty_session_id_draws_and_clicks() {
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    for c in snap.chats.iter_mut() { c.id = String::new(); c.level = Level::Busy; }
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0));
    let mut found = false;
    let mut t = 1.0;
    let run = |gv: &mut GameView, events: Vec<Event>, t: f64| {
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        raw.events = events;
        let mut act = None;
        let mut out = ctx.run_ui(raw, |ui| { act = gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
        act
    };
    for yi in 0..14 { for xi in 0..24 {
        let pos = Pos2::new(25.0 + xi as f32 * 50.0, 25.0 + yi as f32 * 50.0);
        run(&mut gv, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() }], t);
        t += 0.02;
        let act = run(&mut gv, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Default::default() }], t);
        t += 0.02;
        if let Some(crate::GameAction::Chat(id)) = act { assert_eq!(id, ""); found = true; }
    } }
    assert!(found, "no click reached a chat");
}

/// Next-step tags never sit under a HUD button, at small and normal sizes (a tag behind a button is unreadable).
#[test]
fn step_tags_clear_of_hud_buttons() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut seen = 0;
    for (w, h) in [(700.0, 500.0), (900.0, 560.0), (1600.0, 900.0)] {
        for projects in 1..=6 {
            let snap = demo::world(projects, 8);
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
            let buttons = layout(0, 0, rect).buttons;
            let mut gv = GameView::new().without_save();
            for f in 0..3 {
                let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
                raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
                out.textures_delta.clear();
            }
            seen += gv.tags_shown.len();
            for t in &gv.tags_shown { for d in &gv.tag_dots { assert!(!t.contains(*d), "{w}x{h} projects={projects}: tag {t:?} covers star {d:?}"); } }
            for t in &gv.tags_shown { for b in &buttons { assert!(!t.intersects(*b), "{w}x{h} projects={projects}: tag {t:?} under button {b:?}"); } }
        }
    }
    assert!(seen > 0, "no tag was ever drawn, the test checks nothing");
}
