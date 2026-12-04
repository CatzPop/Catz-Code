use super::*;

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

/// After `flush_tags`, no shown tag overlaps a system caption (`captions` minus the tags themselves).
#[test]
fn step_tags_clear_of_system_captions() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut seen = 0;
    for (w, h) in [(1000.0, 700.0), (1600.0, 900.0)] {
        let snap = demo::world(10, 8);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let mut gv = GameView::new().without_save();
        for f in 0..3 {
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
            out.textures_delta.clear();
        }
        seen += gv.tags_shown.len();
        for t in &gv.tags_shown {
            for c in gv.captions.iter().filter(|c| !gv.tags_shown.contains(c)) {
                assert!(!c.intersects(*t), "{w}x{h}: tag {t:?} overlaps caption {c:?}");
            }
        }
    }
    assert!(seen > 0, "no tag was ever drawn, the test checks nothing");
}

/// Next-step ring markers (radius up to 7) keep 8px from every HUD button, also at the smallest sizes.
#[test]
fn step_rings_clear_of_hud_buttons() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    for (w, h) in [(900.0, 600.0), (700.0, 500.0)] {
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
            // A ring node pushes a 14x14 caption rect centred on the ring.
            for c in gv.captions.iter().filter(|r| (r.width() - 14.0).abs() < 0.01 && (r.height() - 14.0).abs() < 0.01) {
                for b in &buttons { assert!(!b.expand(15.0).contains(c.center()), "{w}x{h} projects={projects}: ring at {:?} within 15px of button {b:?}", c.center()); }
            }
        }
    }
}

/// A next-step tag never sits on the supply lane of its own system (the nearest star), at 1600x900.
#[test]
fn step_tags_clear_of_own_lane() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let (w, h) = (1600.0, 900.0);
    let mut seen = 0;
    for projects in 1..=6 {
        let snap = demo::world(projects, 8);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let mut gv = GameView::new().without_save();
        for f in 0..3 {
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
            out.textures_delta.clear();
        }
        for (t, lane) in gv.tags_shown.iter().zip(&gv.tag_lanes) {
            seen += 1;
            for pt in lane { assert!(!t.contains(*pt), "projects={projects}: tag {t:?} sits on its lane at {pt:?}"); }
        }
    }
    assert!(seen > 0, "no tag was ever drawn, the test checks nothing");
}

/// Empty world at 700x500: draws, and a grid of clicks never panics (any action is fine).
#[test]
fn empty_world_small_clicks_no_panic() {
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = World::default();
    let mut gv = GameView::new().without_save();
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 500.0));
    let mut t = 0.0;
    let mut run = |gv: &mut GameView, events: Vec<Event>| {
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        raw.events = events;
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
        t += 0.02;
    };
    run(&mut gv, vec![]);
    for yi in 0..10 { for xi in 0..14 {
        let pos = Pos2::new(25.0 + xi as f32 * 50.0, 25.0 + yi as f32 * 50.0);
        run(&mut gv, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        run(&mut gv, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
    } }
}

/// The app builds `World` with `..Default::default()`: the boundary types must stay `Default` and an empty world must be empty.
#[test]
fn world_boundary_types_default() {
    let w = World::default();
    assert!(w.projects.is_empty() && w.chats.is_empty());
    let _ = (Project::default(), Board::default(), Step::default());
    assert_eq!(Level::default(), Level::Done);
    assert_eq!(StepStatus::default(), StepStatus::Todo);
}

/// A board with duplicate step ids and a stage index past the end of its steps draws without panic.
#[test]
fn duplicate_step_ids_and_stage_past_end_draw() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 4);
    for p in snap.projects.iter_mut() {
        let st = |s| Step { id: 1, title: "dup".into(), status: s };
        p.board = Some(Board { steps: vec![st(StepStatus::Done), st(StepStatus::Working), st(StepStatus::Todo), st(StepStatus::Done)], stage: Some(99) });
    }
    let mut gv = GameView::new().without_save();
    for f in 0..5 {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
    }
}

/// Chats that started after their last activity (or with both stamps zero): they draw and rank without panic.
#[test]
fn started_after_last_ts_draws() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 6);
    for (i, c) in snap.chats.iter_mut().enumerate() {
        if i % 2 == 0 { c.started_at = 9.0e9; c.last_ts = 1.0; } else { c.started_at = 0.0; c.last_ts = 0.0; }
    }
    let mut gv = GameView::new().without_save();
    for f in 0..5 {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(f as f64 / 60.0), ..Default::default() };
        raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
        let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, &snap, rect, None); });
        out.textures_delta.clear();
    }
}

/// World flips ready=false then true mid-run while chats finished meanwhile: the backlog is not scored.
#[test]
fn ready_flip_does_not_score_backlog() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = demo::world(2, 6);
    for c in snap.chats.iter_mut() { c.level = Level::Busy; }
    let mut gv = GameView::new().without_save();
    let mut frame = 0u32;
    let mut run = |gv: &mut GameView, snap: &World, n: u32| {
        for _ in 0..n {
            let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(frame as f64 / 60.0), ..Default::default() };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
            let mut out = ctx.run_ui(raw, |ui| { gv.draw(ui, snap, rect, None); });
            out.textures_delta.clear();
            frame += 1;
        }
    };
    run(&mut gv, &snap, 5);
    let before = gv.save.chats_done;
    snap.ready = false;
    run(&mut gv, &snap, 3);
    for c in snap.chats.iter_mut() { c.level = Level::Ready; }
    snap.ready = true;
    run(&mut gv, &snap, 3);
    assert_eq!(gv.save.chats_done, before, "backlog finished while not ready must not score");
}
