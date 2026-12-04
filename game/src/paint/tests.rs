use super::*;

#[test]
fn dodge_moves_off_caption() {
    let r = Rect::from_center_size(Pos2::new(100.0, 100.0), Vec2::new(40.0, 16.0));
    assert_eq!(dodge_y(r, &[]), 0.0);
    let a = Rect::from_min_max(Pos2::new(90.0, 95.0), Pos2::new(130.0, 125.0));
    let dy = dodge_y(r, &[a]);
    assert!(dy != 0.0 && !r.translate(Vec2::new(0.0, dy)).intersects(a));
}

#[test]
fn lift_goes_up_only() {
    let r = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(40.0, 14.0));
    assert_eq!(lift_above(r, &[]), 0.0);
    let a = Rect::from_min_max(Pos2::new(90.0, 95.0), Pos2::new(130.0, 125.0));
    let dy = lift_above(r, &[a]);
    assert!(dy < 0.0 && !r.translate(Vec2::new(0.0, dy)).intersects(a));
    let wall = Rect::from_min_max(Pos2::new(0.0, -500.0), Pos2::new(500.0, 500.0));
    assert_eq!(lift_above(r, &[wall]), 0.0);
}

#[test]
fn lift_is_stepped_bounded_and_keeps_a_gap() {
    let r = Rect::from_min_size(Pos2::new(100.0, 300.0), Vec2::new(40.0, 14.0));
    // caption ends 1 px above the note: inside the 2 px margin, so it still lifts
    let near = Rect::from_min_max(Pos2::new(90.0, 280.0), Pos2::new(150.0, 299.0));
    let dy = lift_above(r, &[near]);
    assert!((-72.0..0.0).contains(&dy) &&(dy / 6.0).fract() == 0.0, "{dy}");
    assert!(!r.translate(Vec2::new(0.0, dy)).intersects(near.expand(2.0)));
    // caption beside the note never moves it
    let beside = Rect::from_min_max(Pos2::new(200.0, 280.0), Pos2::new(260.0, 330.0));
    assert_eq!(lift_above(r, &[beside]), 0.0);
}

#[test]
fn hashes_stay_in_unit_range_and_are_stable() {
    for s in ["", "a", "session-1", "ü"] { let h = hash01(s); assert!((0.0..1.0).contains(&h), "{s}: {h}"); assert_eq!(h, hash01(s)); }
    for k in 0..500 { for salt in 0..5 { let v = hu(k, salt); assert!((0.0..=1.0).contains(&v)); } }
}

#[test]
fn bezier_hits_its_ends() {
    let (s, c, e) = (Pos2::new(0.0, 0.0), Pos2::new(50.0, 80.0), Pos2::new(100.0, 10.0));
    assert!(bez(s, c, e, 0.0).distance(s) < 1e-4);
    assert!(bez(s, c, e, 1.0).distance(e) < 1e-4);
}

#[test]
fn tool_colours() {
    assert_eq!(tool_col(None), BUSY);
    assert_eq!(tool_col(Some("Thinking")), BUSY);
    assert_eq!(tool_col(Some("Running Edit: a.rs")), WARM);
    assert_eq!(tool_col(Some("Running Bash")), PURPLE);
    assert_eq!(tool_col(Some("Running Task: x")), ASK);
}

#[test]
fn fit_and_dashes_survive_odd_input() {
    let ctx = egui::Context::default();
    look::fonts(&ctx);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
    let mut raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);
    let mut out = ctx.run_ui(raw, |ui| {
        let p = ui.painter().clone();
        assert_eq!(fit(&p, "short", FontId::monospace(11.0), 500.0), "short");
        let cut = fit(&p, "a very long chat name that cannot fit in here", FontId::monospace(11.0), 60.0);
        assert!(cut.ends_with('…') && text_w(&p, &cut, FontId::monospace(11.0)) <= 60.5, "{cut}");
        assert_eq!(fit(&p, "", FontId::monospace(11.0), 0.0), "");
        let st = Stroke::new(1.0, Color32::WHITE);
        flow_dashes(&p, &[], st, 3.0, 9.0, 5.0);
        flow_dashes(&p, &[Pos2::ZERO], st, 3.0, 9.0, 5.0);
        flow_dashes(&p, &[Pos2::ZERO, Pos2::ZERO], st, 3.0, 9.0, -5.0);
        flow_dashes(&p, &[Pos2::ZERO, Pos2::new(100.0, 0.0)], st, 3.0, 9.0, 1e6);
    });
    out.textures_delta.clear();
}

#[test]
fn more_card_only_when_chats_overflow() {
    for (w, h) in [(800.0, 500.0), (1600.0, 900.0)] {
        let lay = crate::layout(3, 40, Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)));
        let cap = lay.roster_rows * lay.roster_cols;
        assert!(more_card(&lay, cap).is_none());
        if cap > 0 {
            let Some((r, first)) = more_card(&lay, cap + 5) else { panic!("no overflow card") };
            assert_eq!(first, cap - 1);
            assert!(lay.roster.expand(1.0).contains_rect(r));
        }
    }
}

#[test]
fn roster_title_and_tag_never_overlap() {
    for card_w in [90.0f32, 120.0, 160.0, 200.0, 260.0, 400.0] {
        for name_w in [0.0f32, 30.0, 80.0, 150.0, 500.0] {
            for tag_w in [0.0f32, 20.0, 60.0, 140.0, 400.0] {
                let pw = tag_width(card_w, name_w, tag_w);
                assert!(pw <= tag_w + 1e-3 && pw >= 0.0);
                let name_right = 12.0 + (card_w - 26.0 - pw).max(0.0);
                let tag_left = card_w - 8.0 - pw;
                assert!(name_right <= tag_left, "overlap card {card_w} name {name_w} tag {tag_w}");
            }
        }
    }
}

#[test]
fn busiest_system_most_chats_first_on_tie() {
    let info = crate::world::Chat::default();
    let mk = |sys| Chat { s: &info, sys };
    assert_eq!(busiest_system(&[]), None);
    assert_eq!(busiest_system(&[mk(None)]), None);
    assert_eq!(busiest_system(&[mk(Some(2)), mk(Some(1)), mk(Some(2)), mk(Some(1))]), Some(1));
    assert_eq!(busiest_system(&[mk(Some(0)), mk(Some(3)), mk(Some(3))]), Some(3));
}
