use super::*;
use egui::{Event, PointerButton};

/// One frame with the pointer at `pos` and the primary button pressed or released; returns the action, if any.
fn click_frame(gv: &mut GameView, ctx: &egui::Context, snap: &World, rect: Rect, pos: Pos2, pressed: bool, t: f64) -> Option<GameAction> {
    let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() };
    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
    raw.events = vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }];
    let mut act = None;
    let mut out = ctx.run_ui(raw, |ui| { act = gv.draw(ui, snap, rect, None); });
    out.textures_delta.clear();
    act
}

fn ready_world() -> World {
    let mut snap = demo::world(5, 14);
    snap.ready = true;
    snap
}

/// Clicking the centre of every layout system and the hole, at several sizes, never panics (pointer events only).
#[test]
fn clicking_every_system_and_hole_centre_never_panics() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = ready_world();
    let mut gv = GameView::new().without_save();
    let mut t = 0.0;
    for (w, h) in [(1600.0, 900.0), (1000.0, 600.0), (800.0, 500.0)] {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        let l = layout(snap.projects.len(), snap.chats.len(), rect);
        let mut targets = l.systems.clone();
        targets.push(l.hole);
        for pos in targets {
            for pressed in [true, false] {
                click_frame(&mut gv, &ctx, &snap, rect, pos, pressed, t);
                t += 0.03;
            }
        }
    }
}

/// Clicking a dense grid of points (covers every planet, ring and chip) at several sizes never panics.
#[test]
fn clicking_a_dense_grid_never_panics() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let snap = ready_world();
    let mut gv = GameView::new().without_save();
    let mut t = 0.0;
    for (w, h) in [(1600.0, 900.0), (1000.0, 600.0), (800.0, 500.0)] {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h));
        for iy in 0..12 {
            for ix in 0..16 {
                let pos = Pos2::new(w * (ix as f32 + 0.5) / 16.0, h * (iy as f32 + 0.5) / 12.0);
                for pressed in [true, false] {
                    click_frame(&mut gv, &ctx, &snap, rect, pos, pressed, t);
                    t += 0.03;
                }
            }
        }
    }
}

/// A 500-step board with mixed statuses draws, and clicking each system (opening its panel) never panics.
#[test]
fn huge_mixed_board_draws_and_panel_opens() {
    use crate::world::{Board, Step, StepStatus};
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let mut snap = ready_world();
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
            click_frame(&mut gv, &ctx, &snap, rect, pos, pressed, t);
            t += 0.05;
        }
    }
}
