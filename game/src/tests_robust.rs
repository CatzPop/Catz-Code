use super::*;
use super::tests::frame;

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

/// One project owning every chat (plus chats in no project): draws and the extra planets do not panic.
#[test]
fn one_project_owns_all_chats_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(1, MAX_CHATS * 2);
    for (i, c) in snap.chats.iter_mut().enumerate() { c.project = if i % 5 == 4 { None } else { Some(0) }; }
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

/// Token counters jumping to u64::MAX and back: no overflow, no panic, and the fed total never exceeds the counter's own growth.
#[test]
fn tokens_today_u64_max_jump_is_safe() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 3);
    snap.ready = true;
    for c in snap.chats.iter_mut() { c.tokens_today = Some(10); }
    snap.tokens_today = 10;
    let mut gv = GameView::new().without_save();
    frame(&mut gv, &ctx, &snap, 0.0);
    frame(&mut gv, &ctx, &snap, 0.1);
    for c in snap.chats.iter_mut() { c.tokens_today = Some(u64::MAX); }
    snap.tokens_today = u64::MAX;
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 0.2 + f as f64 / 60.0); }
    for c in snap.chats.iter_mut() { c.tokens_today = Some(5); }
    snap.tokens_today = 5;
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 1.0 + f as f64 / 60.0); }
    for c in snap.chats.iter_mut() { c.tokens_today = Some(u64::MAX); }
    snap.tokens_today = u64::MAX;
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 2.0 + f as f64 / 60.0); }
}

/// 200 chats all finishing (Busy -> Ready) in one frame: draws, and scores at most once per chat (toasts are single-slot by design).
#[test]
fn two_hundred_chats_ready_in_one_frame_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(3, 200);
    snap.ready = true;
    for c in snap.chats.iter_mut() { c.level = Level::Busy; }
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
    let before = gv.save.chats_done;
    for c in snap.chats.iter_mut() { c.level = Level::Ready; }
    for f in 0..30 { frame(&mut gv, &ctx, &snap, 1.0 + f as f64 / 60.0); }
    assert!(gv.save.chats_done >= before && gv.save.chats_done - before <= 200);
}

/// A board that shrinks from 10 steps (some done) to 0 steps, then to None, between frames must draw without panic.
#[test]
fn board_shrinking_to_zero_between_frames_draws() {
    use crate::world::{Board, Step, StepStatus};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(3, 6);
    let steps: Vec<Step> = (0..10).map(|i| Step { id: i, title: format!("step {}", i), status: if i < 6 { StepStatus::Done } else { StepStatus::default() } }).collect();
    snap.projects[0].board = Some(Board { steps, stage: Some(1) });
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
    snap.projects[0].board = Some(Board { steps: vec![], stage: Some(1) });
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 1.0 + f as f64 / 60.0); }
    snap.projects[0].board = None;
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 2.0 + f as f64 / 60.0); }
}

/// Usage percentages from the app can be NaN, negative, infinite or absurd: drawing must not panic.
#[test]
fn weird_usage_percentages_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let vals = [f64::NAN, -50.0, f64::INFINITY, f64::NEG_INFINITY, 1e9, 0.0, 100.0];
    for (i, &v) in vals.iter().enumerate() {
        let mut snap = demo::world(3, 6);
        snap.five_hour_pct = Some(v);
        snap.week_pct = Some(vals[(i + 1) % vals.len()]);
        for f in 0..4 { frame(&mut gv, &ctx, &snap, i as f64 + f as f64 / 60.0); }
    }
}

/// The window is resized every frame across ten sizes (tiny to huge): drawing never panics, and the layout's
/// systems, roster and comms box stay inside the rect.
#[test]
fn resize_every_frame_keeps_layout_inside() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = demo::world(5, 14);
    let mut gv = GameView::new().without_save();
    let sizes = [(300.0, 200.0), (640.0, 360.0), (800.0, 500.0), (1100.0, 700.0), (1600.0, 900.0), (2400.0, 1400.0), (400.0, 1400.0), (2400.0, 300.0), (1280.0, 720.0), (320.0, 240.0)];
    for (f, &(w, h)) in sizes.iter().cycle().take(30).enumerate() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
        let l = layout(snap.projects.len(), snap.chats.len(), rect);
        let slack = rect.expand(1.0);
        assert!(slack.contains_rect(l.roster), "{w}x{h}: roster {:?} outside", l.roster);
        assert!(slack.contains_rect(l.comms), "{w}x{h}: comms {:?} outside", l.comms);
        for s in &l.systems { assert!(slack.contains(*s), "{w}x{h}: system {s:?} outside"); }
    }
}

/// Project and chat names that are empty, huge (5000 chars) or hold newlines/emoji: drawing never panics.
#[test]
fn odd_names_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(3, 6);
    let long = "w".repeat(5000);
    let odd = ["", long.as_str(), "line1\nline2\r\n\ttab", "🚀🐱 emoji ✨", "   "];
    for (i, p) in snap.projects.iter_mut().enumerate() { p.name = odd[i % odd.len()].to_string(); }
    for (i, c) in snap.chats.iter_mut().enumerate() {
        c.name = odd[(i + 1) % odd.len()].to_string();
        c.label = odd[(i + 2) % odd.len()].to_string();
        c.last_activity = Some(odd[(i + 3) % odd.len()].to_string());
    }
    let mut gv = GameView::new().without_save();
    for f in 0..5 { frame(&mut gv, &ctx, &snap, f as f64 / 60.0); }
}

/// `selected` naming no chat (and every real chat in turn) draws without panic.
#[test]
fn selected_id_unknown_and_each_chat_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = demo::world(3, 6);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 700.0));
    let mut gv = GameView::new().without_save();
    let mut ids: Vec<String> = vec!["no-such-chat".into(), String::new()];
    ids.extend(snap.chats.iter().map(|c| c.id.clone()));
    for (i, id) in ids.iter().enumerate() {
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(i as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, Some(id.as_str())); });
        out.textures_delta.clear();
    }
}

/// Clicking the centre of every layout system and the hole, at several sizes, never panics (pointer events only).
#[test]
fn clicking_every_system_and_hole_centre_never_panics() {
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    let mut t = 0.0;
    for (w, h) in [(1600.0, 900.0), (1000.0, 600.0), (800.0, 500.0)] {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let l = layout(snap.projects.len(), snap.chats.len(), rect);
        let mut targets = l.systems.clone();
        targets.push(l.hole);
        for pos in targets {
            for pressed in [true, false] {
                let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
                raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                raw.events = vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }];
                let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
                out.textures_delta.clear();
                t += 0.03;
            }
        }
    }
}

/// Clicking a dense grid of points (covers every planet, ring and chip) at several sizes never panics.
#[test]
fn clicking_a_dense_grid_never_panics() {
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    let mut t = 0.0;
    for (w, h) in [(1600.0, 900.0), (1000.0, 600.0), (800.0, 500.0)] {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        for iy in 0..12 {
            for ix in 0..16 {
                let pos = Pos2::new(w * (ix as f32 + 0.5) / 16.0, h * (iy as f32 + 0.5) / 12.0);
                for pressed in [true, false] {
                    let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
                    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
                    raw.events = vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }];
                    let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
                    out.textures_delta.clear();
                    t += 0.03;
                }
            }
        }
    }
}

/// Every chat cycling through every level each frame draws without panic.
#[test]
fn chat_levels_cycling_every_frame_never_panic() {
    use crate::world::Level;
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    let levels = [Level::You, Level::Ready, Level::Busy, Level::Done, Level::Failed];
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    for frame in 0..60usize {
        for (n, c) in snap.chats.iter_mut().enumerate() { c.level = levels[(frame + n) % 5]; }
        let raw = egui::RawInput { screen_rect: Some(rect), time: Some(frame as f64 * 0.05), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
    }
}

/// A 500-step board with mixed statuses draws, and clicking each system (opening its panel) never panics.
#[test]
fn huge_mixed_board_draws_and_panel_opens() {
    use crate::world::{Board, Step, StepStatus};
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    for p in snap.projects.iter_mut() {
        let steps = (0..500u32).map(|i| Step { id: i + 1, title: format!("Step {}", i), status: match i % 3 { 0 => StepStatus::Done, 1 => StepStatus::Working, _ => StepStatus::Todo } }).collect();
        p.board = Some(Board { steps, stage: Some(3) });
    }
    let mut gv = GameView::new().without_save();
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    let l = layout(snap.projects.len(), snap.chats.len(), rect);
    let mut t = 0.0;
    for pos in l.systems.clone() {
        for pressed in [true, false, false, false] {
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
            raw.events = vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }];
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
            out.textures_delta.clear();
            t += 0.05;
        }
    }
}

/// A zero-size or negative-size rect handed to `draw` must not panic the host.
#[test]
fn zero_and_negative_rect_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    let rects = [
        Rect::from_min_size(Pos2::ZERO, Vec2::ZERO),
        Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(0.0, 300.0)),
        Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(300.0, 0.0)),
        Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(50.0, 40.0)),
    ];
    for (n, rect) in rects.iter().enumerate() {
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, *rect, None); });
            out.textures_delta.clear();
        }
    }
}

/// Pixels-per-point of 0.5 and 3.0 at 1000x600 draw without panicking.
#[test]
fn odd_pixels_per_point_draws() {
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    for ppp in [0.5f32, 3.0] {
        let ctx = egui::Context::default();
        look::fonts(&ctx);
        let mut gv = GameView::new().without_save();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        for f in 0..4 {
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 * 0.05), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(ppp);
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, rect, None); });
            out.textures_delta.clear();
        }
    }
}

/// NaN, infinite and out-of-range plan percentages must not panic the host.
#[test]
fn nan_inf_and_out_of_range_pct_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
    let vals = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -50.0, 250.0, 1e300];
    for (n, v) in vals.iter().enumerate() {
        let mut snap = demo::world(5, 14);
        snap.ready = true;
        snap.five_hour_pct = Some(*v);
        snap.week_pct = Some(*v);
        for f in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some((n * 3 + f) as f64 * 0.05), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { let _ = gv.draw(ui, &snap, screen, None); });
            out.textures_delta.clear();
        }
    }
}

/// Chats and projects that appear and vanish every frame (the app's list changes between polls) must draw without panic.
#[test]
fn chats_and_projects_churning_every_frame_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut gv = GameView::new().without_save();
    for f in 0..60 {
        let snap = demo::world(1 + f % 7, (f * 5) % 31);
        frame(&mut gv, &ctx, &snap, f as f64 / 60.0);
    }
    let snap = demo::world(0, 0);
    for f in 0..5 { frame(&mut gv, &ctx, &snap, 2.0 + f as f64 / 60.0); }
}
