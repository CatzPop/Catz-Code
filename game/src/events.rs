//! Snapshot diffing: turns changes between two `World`s into effects, Matter income and toasts.
use super::*;

impl GameView {
    /// Diffs this snapshot against the last one and queues effects. The first snapshot (and the first after the scene was hidden) only records.
    pub(crate) fn events(&mut self, snap: &World, systems: &[System], chats: &[Chat], t: f32) {
        let mut now = Seen { level: HashMap::new(), tokens: HashMap::new(), done: HashMap::new() };
        for s in &snap.chats {
            now.level.insert(s.id.clone(), (s.level, s.live));
            if let Some(n) = s.tokens_today { now.tokens.insert(s.id.clone(), n); }
        }
        for p in &snap.projects { if let Some(b) = &p.board { now.done.insert(p.path.clone(), b.steps.iter().filter(|s| s.status == Status::Done).map(|s| s.id).collect()); } }
        let stale = t - self.last_t > 1.0;
        if stale { self.fx.clear(); self.born.clear(); }
        let mut earned = economy::Events::default();
        let mut wonder_reward = 0u64;
        let mut extra = 0u64;
        let mut weights: Vec<(String, u64)> = Vec::new();
        if !stale && snap.ready && self.seen.is_some() {
            let n = snap.chats.iter().filter(|c| c.level == Level::You).count() as u32;
            if n == 0 { if self.peak_waiting >= achievements::SWEEP_AT && !self.save.clean_sweep { self.save.clean_sweep = true; self.dirty = true; } self.peak_waiting = 0; } else { self.peak_waiting = self.peak_waiting.max(n); }
        }
        if let (Some(old), false, true) = (&self.seen, stale, snap.ready) {
            for ch in chats {
                let s = ch.s;
                let sid = &s.id;
                let path = ch.sys.map(|i| systems[i].path.clone()).unwrap_or_default();
                match old.level.get(sid) {
                    None => { self.born.insert(sid.clone(), t); }
                    Some(&(was, _)) => {
                        if was != Level::You && s.level == Level::You { self.waiting.insert(sid.clone(), t); }
                        if was == Level::You && s.level != Level::You { if let Some(t0) = self.waiting.remove(sid) { if self.loaded && crate::toasts::is_stale_wait(t - t0) { self.void_toast = Some(t); self.save.stale_cleared += 1; self.dirty = true; } stats::note_wait(&mut self.save, t - t0, &mut self.dirty); if achievements::is_quick_draw(t - t0) { self.save.quick_draw = true; self.save.quick_draws += 1; self.dirty = true; } self.answered_run += 1; if self.answered_run as u64 > self.save.best_answered_run { self.save.best_answered_run = self.answered_run as u64; self.dirty = true; } if self.answered_run >= achievements::PATIENT_AT && !self.save.patient { self.save.patient = true; self.dirty = true; } self.combo.answered_wide(t - t0, t, upgrades::find("relay").map_or(0, |u| u.effect_pct(self.save.level(&path, "relay")))); } }
                        if was != Level::You && s.level == Level::You { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: Color32::from_rgb(0xff, 0x4d, 0x6d) } }); }
                        if was == Level::You && s.level == Level::Busy { self.fx.push(Fx { t0: t, kind: FxKind::Ring { sid: sid.clone(), col: OK } }); }
                        if was == Level::Busy && s.level == Level::Ready {
                            earned.chats_done += 1;
                            weights.push((path.clone(), attrib::weight_events(1, economy::CHAT_DONE)));
                            self.finished.insert(sid.clone(), t);
                            self.fx.push(Fx { t0: t, kind: FxKind::Done { sid: sid.clone() } });
                            extra += balance::system_extra(economy::CHAT_DONE, "shipyard", self.save.level(&path, "shipyard"), &mut self.perk_rem[2]);
                        }
                    }
                }
                if let (Some(&was), Some(&is)) = (old.tokens.get(sid), now.tokens.get(sid)) {
                    if is > was {
                        self.save.tokens_fed = self.save.tokens_fed.saturating_add(is - was); self.dirty = true;
                        earned.tokens = earned.tokens.saturating_add(is - was).saturating_add(balance::system_extra(is - was, "beacon", self.save.level(&path, "beacon"), &mut self.perk_rem[0]));
                        weights.push((path.clone(), is - was));
                        let n = (1 + (is - was) / 20_000).min(4) as usize;
                        for k in 0..n { self.fx.push(Fx { t0: t + k as f32 * 0.18, kind: FxKind::Packet { path: path.clone(), col: tool_col(s.last_activity.as_deref()) } }); }
                    }
                }
            }
            for (path, ids) in &now.done {
                let Some(was) = old.done.get(path) else { continue };
                let Some(b) = snap.projects.iter().find(|p| &p.path == path).and_then(|p| p.board.as_ref()) else { continue };
                for st in b.steps.iter().filter(|st| ids.contains(&st.id) && !was.contains(&st.id)) {
                    self.fx.push(Fx { t0: t, kind: FxKind::Burst { path: path.clone(), step: st.id, title: format!("{}. {}", st.id, st.title) } });
                    earned.steps_done += 1;
                    weights.push((path.clone(), attrib::weight_events(1, economy::STEP_DONE)));
                    extra += balance::system_extra(economy::STEP_DONE, "observatory", self.save.level(path, "observatory"), &mut self.perk_rem[1]);
                    extra += balance::system_extra(economy::STEP_DONE, "telescope", self.save.level(panel::GLOBAL_KEY, "telescope"), &mut self.perk_rem[3]);
                }
                if self.loaded && !self.save.wonders.contains(path) && crate::toasts::one_step_left(was.len(), ids.len(), b.steps.len()) { self.one_step_toast = Some((wonders::short_name(path, 22), t)); }
                if wonders::complete(b) && ids.len() > was.len() && self.save.wonders.insert(path.clone()) {
                    wonder_reward += wonders::REWARD;
                    self.save.wonder_days.insert(path.clone(), streak::today());
                    self.notes.push((look::now_ms(), format!("Wonder lit: {}", wonders::short_name(path, 22))));
                    self.wonder_toast = Some((wonders::short_name(path, 22), t));
                    if self.notes.len() > 3 { self.notes.remove(0); }
                    self.fx.push(Fx { t0: t, kind: FxKind::Pulse { path: path.clone() } });
                }
            }
        }
        if stale || !self.meteor_next.is_finite() { self.meteor_next = t + meteor::gap(self.meteor_seq); }
        else if snap.ready && meteor::due(self.meteor_next, t) {
            if let Some(i) = meteor::pick(systems.len(), self.meteor_seq) {
                self.fx.push(Fx { t0: t, kind: FxKind::Meteors { path: systems[i].path.clone() } });
                extra += meteor::reward(self.save.lifetime);
            }
            self.meteor_seq = self.meteor_seq.wrapping_add(1);
            self.meteor_next = t + meteor::gap(self.meteor_seq);
        }
        self.waiting.retain(|id, _| now.level.get(id).is_some_and(|&(l, _)| l == Level::You));
        let gain = economy::income(earned, &mut self.carry).saturating_add(extra);
        let gain = balance::decompressor_gain(gain, self.save.level(panel::GLOBAL_KEY, "decompressor"), &mut self.deco_rem);
        self.save.chats_done += earned.chats_done as u64; self.save.steps_done += earned.steps_done as u64;
        let today = streak::today();
        achievements::note_chats(&mut self.save, earned.chats_done, today);
        achievements::note_steps(&mut self.save, earned.steps_done, today);
        if earned.chats_done > 0 && !self.save.night_owl && achievements::is_night(achievements::now_secs()) { self.save.night_owl = true; }
        if snap.ready && !self.save.full_house && achievements::is_full_house(snap) { self.save.full_house = true; self.dirty = true; }
        if snap.ready && !self.save.five_systems && snap.projects.len() >= 5 { self.save.five_systems = true; self.dirty = true; }
        self.save.best_combo = self.save.best_combo.max(self.combo.streak(t));
        if earned.chats_done > 0 || earned.steps_done > 0 { self.dirty = true; }
        let gain = self.combo.apply(gain, t);
        let gain = wonders::apply(gain, self.save.wonders.len(), &mut self.wonder_rem).saturating_add(wonder_reward);
        let gain = self.burn.apply(gain, snap.five_hour_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0)));
        if gain > 0 {
            let before = self.save.lifetime;
            if self.save.last_day != today || self.save.days_played == 0 { self.save.days_played = self.save.days_played.saturating_add(1); }
            let streak_before = self.save.streak;
            (self.save.last_day, self.save.streak) = streak::earned(self.save.last_day, self.save.streak, today);
            if self.loaded { if let Some(n) = streak::grew(streak_before, self.save.streak) { self.streak_toast = Some((n, t)); } }
            self.save.best_streak = self.save.best_streak.max(self.save.streak);
            self.save.matter = self.save.matter.saturating_add(gain); self.save.lifetime = self.save.lifetime.saturating_add(gain); self.dirty = true; self.pop = self.pop.saturating_add(gain);
            for (p, n) in attrib::split(gain, &weights) { if !p.is_empty() { let e = self.save.earned_by.entry(p).or_insert(0); *e = e.saturating_add(n); } }
            achievements::note_matter(&mut self.save, gain, today);
            if self.save.matter >= achievements::RICH_AT { self.save.rich = true; }
            if self.loaded { if let Some(m) = milestones::crossed(before, self.save.lifetime) { self.toast = Some((m, t)); } }
        }
        if self.loaded {
            let list = achievements::list(&self.save);
            if let Some(prev) = self.ach_n { if let Some(name) = achievements::fresh(prev, &list) { self.ach_toast = Some((name, t)); } }
            self.ach_n = Some(list.iter().filter(|a| a.1).count());
        }
        if self.pop > 0 && t - self.pop_t >= 0.8 { self.fx.push(Fx { t0: t, kind: FxKind::Gain { n: self.pop } }); self.pop = 0; self.pop_t = t; }
        if self.fx.len() > 80 { let n = self.fx.len() - 80; self.fx.drain(..n); }
        self.seen = if snap.ready { Some(now) } else { None };
        self.last_t = t;
    }
}
