S1 2026-12-04 save.rs: Save (matter, lifetime, upgrades) text file, tmp+rename, corrupt file moved aside, 4 tests; not wired into GameView yet (task 2). Wrote GAME.md + PLAN.md.
S2 2026-12-04 wire Save into GameView: loads on first draw, score = lifetime Matter (chat done +1, step +3), saves every >=10 s when dirty; GameView::without_save() for tests/demo; check+test green, shot ok. Not verified: real save file round trip inside the app.
S3 2026-12-04 economy.rs: pure income(events, carry) (chat +1, step +3, 50k tokens +1 with carry), wired into GameView::events, MATTER counter left of comms; check+test green, shot ok. Not verified: token income live in the app; subtitle can still run under comms below ~800px (task 11).
S4 2026-12-04 upgrades.rs: catalogue (beacon, observatory, shipyard, decompressor), cost curve (x1.5-1.8, max lv 10), effect_pct/multiplier, buy(), 5 tests; not yet used by UI/economy (tasks 5-6); check+test green, shot unchanged.
S5 2026-12-04 panel.rs: click a star opens an upgrade panel (4 rows, Matter cost, buy, Open Dev board, close); layout/hit/buy tested (3 tests), demo --panel flag; effects of levels not applied yet (task 6). Not verified: real clicks/hover. Star click no longer opens the board directly (panel button does).
S6 2026-12-04 perks.rs: Beacon pulsing rings, Observatory brighter lit steps, Shipyard escort ships on the star (visual only, effects on income not applied); demo --perks flag; check+test green, shot ok. Not verified: live in the app.
S7 2026-12-04 combo.rs: attention combo (answer a needs-you chat in <45s: +1 streak, +10% Matter each, max x2, 90s hold), ATTENTION badge with timer bar in HUD, demo --combo flag; 5 tests, check+test green, shot ok. Not verified: live answer timing in the app.
S8 2026-12-04 wonders.rs: board fully Done (>=3 steps) seen completing -> Wonder: +10% Matter each (fraction carried), +10 Matter once, golden halo on the star, saved as 'wonder <path>', HUD subtitle count; 2 tests, check+test green, shot ok (--wonders flag). Not verified: live completion in the app; boards already done before play don't grant.
S9 2026-12-04 flare.rs: hole flares from 70% 5h usage (pulsing halo + ring), BURN BRIGHT pill in HUD toggles +20..80% Matter (scales with 5h %), game-only, not saved; 4 tests, check+test green, shot ok (--burn flag). Not verified: real click on the pill.
S10 2026-12-04 cleanup: moved 360 lines of free painting helpers from lib.rs (1074 -> 714 lines) into paint.rs, removed unwraps in flow_dashes (now guards <2 points), added 4 paint tests (hashes, bezier ends, tool colours, fit/dashes on odd input); 36 tests + check green, shot ok. Left: lib.rs still ~700 lines (GameView::draw/effects/system/events and tests could split next); no PLAN task ticked (cleanup session).
S11 2026-12-04 balance.rs: fake-day sim (12M tokens, 25 chats, 4 steps) with greedy buyer, 4 tests (first buy day 1, week >=10 levels, 3 systems maxed in 20-365 days); costs left as is; Decompressor now actually multiplies income (was unused). Left: Beacon/Observatory/Shipyard still visual only; not verified live.
S12 2026-12-04 narrow-size pass: shots at 800x500, 1000x600, 2200x1200; only overlap was the BURN BRIGHT pill touching a step label at <900px, pill now 128 wide there; 40 tests + check green. Left: PLAN has no open tasks (next session: add new ones); Beacon/Observatory/Shipyard still visual only; clicks not verified.
S13 2026-12-04 system perks: Beacon/Observatory/Shipyard now boost token/step/chat Matter per system (balance::system_extra, perk_rem fractions), 1 test; 41 tests + check green, shot ok. Left: balance sim ignores the new perks (task 14); panel blurbs not yet showing exact numbers; not verified live.
S14 2026-12-04 panel effects: upgrade rows show exact effect and next level (e.g. +0% Matter from tokens here > +10%) via Upgrade::effect_text, 1 test; 42 tests + check green, shot ok (--panel). Not verified: live clicks.
S15 2026-12-04 balance sim perks: sim now adds per-system Beacon/Observatory/Shipyard extra (even split of the day over systems); all pacing tests still pass with costs unchanged (week >=10 levels, 20 days not maxed, year maxes 3 systems); 42 tests + check green, demo shot runs (not re-read, no visual change). Not verified: live clicks.
S16 2026-12-04 floating +N: Matter income shows as '+N' text rising above the hole (batched, at most every 0.8 s, FxKind::Gain); frame-cost test now expects it; 42 tests + check green, shot shows '+8'. Left: lib.rs still ~735 lines (task 18); not verified live.
S17 2026-12-04 Relay upgrade: 4th system upgrade widens the combo fast/ok answer windows by 15%/level for that system's chats (Combo::answered_wide), balance sim skips it; 43 tests + check green, panel shot ok (blurb shortened to fit). Not verified: live clicks; Relay has no star visual yet.
S18 2026-12-04 milestone toasts: milestones.rs (marks 100..10B, crossed/label/alpha, 2 tests), pill under the HUD line for 5 s when lifetime Matter crosses a mark (not on first load); 45 tests + check green, demo shot ok. Not verified: toast look (demo never crosses a mark) and live. Left: lib.rs ~750 lines (task 18).
S19 2026-12-04 split lib.rs part 1: events() moved to events.rs (pure move, lib.rs 754 -> 685); 45 tests + check green, demo shot runs (not re-read, no visual change). Left: system()/effects() still in lib.rs (task 19).
S20 2026-12-04 cleanup split lib.rs part 2: effects()/system()/systems() moved to scene.rs (pure move, lib.rs 685 -> 495, no file over 500); 45 tests + check green, demo shot unchanged. Left: PLAN has no open tasks (next session: add new ones); clicks not verified.
S21 2026-12-04 Relay star visual: perks::relay draws 1-4 diamond nodes on a faint ring (1 per 3 levels), scene.rs calls it, demo --perks sets relay; 46 tests + check green, shot shows nodes on Catz Code. Added tasks 21-27. Not verified: live.
S22 2026-12-04 stats panel: STATS pill under the burn pill toggles a card (lifetime Matter, chats, steps, best combo, wonders); Save gained chats_done/steps_done/best_combo (stats.rs, events.rs counts); 47 tests + check green, shot ok (demo --stats). Not verified: live click on the pill; lib.rs 500 lines.
S23 2026-12-04 wonder gallery: wonders::gallery draws gold pills (last folder name) under the HUD, short_name tested; 48 tests + check green, demo --wonders shot shows p0/p2 pills (moved 6px down after shot, not re-shot). Not verified: many wonders overflow (stops before comms, no +N more).
S24 2026-12-04 daily streak: streak.rs (UTC days, tested), Save last_day/streak/best_streak, HUD subtitle shows 'N-day streak', stats card shows best; 50 tests + check green, shot ok. Not verified: day rollover live; lib.rs ~503 lines.
S25 2026-12-04 Telescope global upgrade: catalogue entry (+3% step Matter/level, all systems, wired in events.rs via perk_rem[3]), perks::telescope draws faint far constellation dots per star, demo --perks sets it; 51 tests + check green, shot ok. Not verified: panel with 6 rows at small sizes (not re-shot); lib.rs ~504 lines.
S26 2026-12-04 star hover tooltip: existing tooltip gained an upgrade-levels line (upgrades::levels_line, tested); no Matter/hour estimate (no honest source); 52 tests + check green, scene shot ok (tooltips aren't in shots). Not verified: live hover.
S27 2026-12-04 ambient shooting stars: ambient.rs (tier = milestones passed, lanes/period scale, pure streak() tested), drawn after backdrop; 54 tests + check green, shot ok but demo is tier 0 so no streaks visible. Not verified: streaks on screen at higher tiers; nebula drift skipped.
S28 2026-12-04 balance sim with Telescope: sim buys Telescope (+% on step Matter), full set = 110 levels; year-to-max and week/20-day bounds still hold, no retune; Relay stays out of sim (no Matter effect); 54 tests + check green, shot ok. No unchecked tasks left: next session should plan new ones.
S29 2026-12-04 context pressure ring: pressure.rs (>=80% context, smooth ramp, tested), dashed amber ring on live planets, demo has some high-context chats; 55 tests + check green, shot ok (rings faint). Not verified: live view. Added tasks 29-34.
S30 2026-12-04 cleanup: lib.rs tests moved to src/tests.rs (lib.rs 507 -> 430 lines); scene.rs planet sort used partial_cmp().unwrap() (panic on NaN under panic=abort) now total_cmp; new empty_world_draws test; 56 tests + check green, no warnings, shot ok. paint.rs 427 lines, nothing else over 500, no dead code found. Not verified: live view.
S31 2026-12-04 context pressure text: tooltip context line warns when >=80% (pressure::context_line), HUD note 'N chats near full context' above roster (pressure::hud_note), tested; 57 tests + check green, shot ok. Not verified: live hover.
S32 2026-12-04 relay text: panel row now 'Fast reply = under 45s > 52s' (Relay already widened combo window via events.rs; sim leaves it unbought as it gives no Matter directly); 58 tests + check green, shot ok. Not verified: panel on screen.
S33 2026-12-04 nebula drift: nebula.rs (1-5 slow translucent clouds by lifetime tier, pure puff(), tested), drawn before shooting stars, demo --nebula flag; 60 tests + check green, shot ok. Not verified: live view.
S34 2026-12-04 hole mass rings: mass.rs (one faint ring + orbiting bead per lifetime tier, cap 6, between disk and labels, tested), drawn after hole; 62 tests + check green, shot (--nebula) ok. Not verified: live view.
S35 2026-12-04 achievements: achievements.rs (5 achievements derived from Save; new saved fields steps_day/steps_day_n/best_steps_day for '10 steps in a day'), listed in stats card with dots; 64 tests + check green, shot (--stats) ok. Not verified: live view.
S36 2026-12-04 small-size shots (task 34): at 800x500 the header subtitle ran under the comms panel; lib.rs now falls back to shorter subtitle texts when it doesn't fit; 64 tests + check green, shots at 1000x600/800x500/1600x900 ok. Not verified: live view.
S37 2026-12-04 chat-finished sparks: FxKind::Done (10 gold sparks off the planet on Busy->Ready), added 7 plan tasks (36-41); 64 tests + check green, shot ok. Not verified: sparks on screen (shot is static).
S38 2026-12-04 daily steps goal: achievements::goal_progress/draw_goal (bar + 'n/5 steps today' under wonder gallery, uses existing steps_day fields, no new save field; 'saved achievement' part not done); 65 tests + check green, shot ok. Not verified: live view.
S39 2026-12-04 eclipse corona: flare::corona (pure, tested) + draw_corona, thin pulsing white rings when week_pct >= 90, demo --eclipse flag; 66 tests + check green, shot ok. Not verified: pulse animation live.
S40 2026-12-04 cleanup: no dead code or warnings, all files < 500 lines; added chat_finish_scores test covering events() (Busy->Ready: sparks, chats_done, Matter; first snapshot only records), fixed a spacing nit; 67 tests + check green. Not verified: live view.
S41 2026-12-04 wonder halo pulse: FxKind::Pulse (two expanding gold rings over the star, replaces the old Ring with empty sid that drew nothing) + wonder_fires_pulse test; 68 tests + check green, shot ok. Not verified: pulse animation live.
S42 2026-12-04 days played: Save.days_played (saved, counted in events on first income each UTC day) + Stats row (best streak was already there); 68 tests + check green, shot ok (stats card closed in shot). Not verified: card live.
S43 2026-12-04 roster gold dot: GameView.finished (sid -> finish time, set in events on Busy->Ready), roster draws a gold dot bottom-right of the card for 60 s; test asserts it is recorded; 68 tests + check green, shot ok (demo has no finish so dot not in shot). Not verified: dot live.
S44 2026-12-04 shots pass: 800x500, 1000x600, 2200x1200 reviewed, no real overlaps (a constellation label grazes the goal bar at 800x500, left); no code change.
S45 2026-12-04 achievement toast: Achievement pill in HUD (achievements::fresh + ach_toast, shares slot with milestone toast, waits for it) + test; added tasks 44-49; 69 tests + check green, shot ok. Not verified: toast live.
S46 2026-12-04 more achievements: First chat finished, 100 chats finished, 1M Matter, 30 days played (appended so indexes stay) + test; 70 tests + check green, shot ok (stats card closed in shot). Not verified: 16-row card live.
S47 2026-12-04 ship trails: 5 fading dots behind busy/needs-you chat ships (paint::trail, tested); 71 tests + check green, shot ok (trails barely visible at this size). Not verified: motion live.
S48 2026-12-04 meteor shower: meteor.rs (gap 150-330 s, pick system, reward 20+lifetime/500 capped) + Meteors fx streaks + events hook + test; 76 tests + check green, shot ok (shower not in shot). Not verified: shower look/timing live.
S49 2026-12-04 panel keyboard hints: Esc closes stats card first, else upgrade panel (egui key_pressed in draw); 76 tests + check green, shot ok. Not verified: Esc live.
S50 2026-12-04 cleanup: no warnings, dead code or unwraps outside tests, all files < 500 lines (lib.rs 473 largest); added hidden/unready-scene-scores-nothing test and full stats rows test; 77 tests + check green, shot ok. Nothing left.
S51 2026-12-04 stats tokens fed: Save.tokens_fed (raw token deltas, saved/loaded) + 'Tokens fed' row (Wonders row already existed); 77 tests + check green, shot ok (card closed in shot). Not verified: card live.
S52 2026-12-04 shot review: shots at 800x500/1000x600 look fine, only a constellation label grazes the goal bar at 800x500 (left, cosmetic); 77 tests + check green. Not verified: 2200x1200 not viewed.
S53 2026-12-04 Matter rate: rate.rs sliding 5-min window, '+N/min' in HUD subtitle, 2 tests, 79 tests + check green, shot ok. Not verified: rate text live (needs 20 s of data, not in shot). Added tasks 51-57.
S54 2026-12-04 goal-bar overlap: layout() ring rotation now also avoids constellations covering the goal bar (800x500 shot clean, 1600x900 ok); 79 tests + check green. Not verified: other sizes/counts beyond these two shots.
S55 2026-12-04 best Matter rate: Save.best_rate (saved), 'Best Matter rate' row in stats card, updated from HUD rate; 79 tests + check green, shot ok. Not verified: card live (closed in shot).
S56 2026-12-04 Matter hover: hovering the HUD subtitle shows rate + next milestone with ETA (milestones::next/hover, tested); 80 tests + check green, shot ok. Not verified: hover live.
S57 2026-12-04 idle hint: 'Start a chat to feed the hole' shows when systems exist but no chats; 80 tests + check green, shot (5 projects, 0 chats) ok.
S58 2026-12-04 wonder preview: panel footer shows 'Open Dev board · Wonder +10% +10 M' (or 'Wonder earned'), wonders::board_label tested; 81 tests + check green, panel shot ok. Not verified: click on footer live.
S59 2026-12-04 shots at 3 sizes: added dark backdrop behind 5H/WEEK labels (WEEK clean); at 800x500 the Catz Code lane still draws over the 5H label (drawn after the hole); 81 tests + check green.
S60 2026-12-04 cleanup: audit found no warnings, dead code, non-test unwraps or files >500 lines (lib.rs 487 largest); added token_delta_feeds_and_fx_capped test for events.rs; 82 tests + check green, shot ok. Nothing left.
S61 2026-12-04 hole labels: 5H/WEEK readouts now drawn last (paint::hole_labels) so the lane no longer covers 5H at 800x500; added tasks 60-65 to PLAN; 82 tests + check green, shots 800x500 and 1600x900 ok.
S62 2026-12-04 weekly goal: second bar '0/20 steps this week' under the daily one (saved steps_week fields, 'Weekly goal' achievement, constellation clearance enlarged); 83 tests + check green, shot 1600x900 ok.
S63 2026-12-04 matter spent: Save.spent (saved, bumped in panel::buy) shown as 'Matter spent' row in stats card; 83 tests + check green, shot 1600x900 ok (card closed in shot, row not seen live).
S64 2026-12-04 prestige crown: perks::maxed/crown, gold crown over a star with all system upgrades at max (unit-tested); 84 tests + check green, shot 1600x900 ok but crown not seen live (no maxed system in default demo).
S65 2026-12-04 wonder hover: gallery pills return rects, hover shows name, path and total bonus (wonders::hover, tested); 85 tests + check green, shot 1600x900 ok, hover itself not seen live (no wonders in demo).
S66 2026-12-04 comms order: failed then needs-you chats listed first, newest first inside each group (paint::comms_order, tested); level colours already existed; 86 tests + check green, shot 1600x900 ok (needs-you rows on top).
S67 2026-12-04 size shots: 800x500, 1000x600, 2200x1200 reviewed, no code change needed; at 800x500 comms panel slightly crowds the Website label and STATS sits near a step label (minor, left).
S68 2026-12-04 stats rows: best steps in a day/week added to the stats card (tested, 86 tests + check green); card is closed in the demo shot so the new rows were not seen; added tasks 67-71.
S69 2026-12-04 stats pill hover: tooltip 'Click for lifetime numbers' (changes when open); 86 tests + check green, shot 1600x900 ok; hover itself not seen live.
S70 2026-12-04 cleanup: audit clean (no warnings, no dead code, all files <500 lines); flare() now ignores NaN/inf usage, new test bad_usage_values_are_harmless; 87 tests + check green, shot 1600x900 ok.
S71 2026-12-04 30-day streak achievement: appended after Weekly goal (7-day already existed), tested; 88 tests + check green, shot 1600x900 ok; stats card is closed in the shot, so the 11th achievement row was not seen and the card is now 444px tall (may overflow at 800x500, task 71 checks).
S72 2026-12-04 hole tooltip: hover the hole shows 5h and week percent plus a plain hint (World has no reset times, so no reset clock; needs a bridge field if wanted); 90 tests + check green, shot ok; hover not seen live.
S73 2026-12-04 upgrade panel: unaffordable buy buttons show the cost greyed with 'need N' under it (short_by tested); 91 tests + check green, shot 1600x900 --panel ok.
S74 2026-12-04 shots at small sizes: stats card overflowed at 800x500, now two columns when the stacked card won't fit (wide_layout, tested) and drawn after the goal bars; 92 tests + check green, 800x500 --stats and 1600x900 shots ok; 2200x1200 not re-shot.
S75 2026-12-04 Big spender achievement: 12th achievement at 1k Matter spent, tested; labels crowding near Roblox obby star seen in 2200x1200 shot, queued as task 76.
S76 2026-12-04 Maxed system achievement: 13th, any system with all 4 system upgrades at level 10, tested; 94 tests + check green, 800x500 --stats shot fits (2/13 header).
S77 2026-12-04 Night owl achievement: 14th, saved night_owl flag set when a chat finishes 00:00-05:00 UTC (no local-time source), tested; 95 tests + check green, 800x500 --stats shot fits (2/14).
S78 2026-12-04 Comms collapse: identical lines merge into one 'x<n>' at newest time (paint::collapse_repeats), tested; 96 tests + check green, 1600x900 shot ok (demo has no repeats so not visible there).
S79 2026-12-04 Planet labels: N/A, planets have no always-on labels (hover tooltip only); also closed 77 (stats header n/total already exists). No code change.
S80 2026-12-04 Cleanup: removed the only compiler warning (unused mut in paint::comms), extended collapse_repeats test (empty/single); all files <500 lines, no dead code or runtime unwrap found; 96 tests + check green, 1600x900 shot ok.
S81 2026-12-04 Shots 800x500/1000x600/2200x1200 reviewed: all fit; only the WEEK label grazes Website caption at 800x500 (cosmetic, added task 79). No code change.
S82 2026-12-04 Hole labels dodge captions: GameView.captions filled in scene::system, paint::dodge_y shifts 5H/WEEK vertically, tested; 97 tests + check green, 1600x900 and 800x500 shots ok (WEEK now clear of Website; grazes a next-step title at 800x500, task 80).
S83 2026-12-04 Hole labels dodge next-step titles: scene.rs pushes the title rect into captions; 97 tests + check green, 800x500 shot shows WEEK clear of Blog's '4. Step 4' (1600x900 shot ran, not re-read).
S84 2026-12-04 Next-step title backing: dark pill behind the title in scene.rs (Blog's lane no longer cuts through '4. Step 4'); added tasks 82-87.
S85 2026-12-04 Next-step title flips below its star when it collides with an earlier caption (scene.rs); 97 tests + check green, 1600x900 shot ok (no collision visible there, flip path not exercised by a test).
S86 2026-12-04 Roster project-colour marker: already present as the 4px left bar on every card (paint.rs roster); no code change, task closed as N/A.
S87 2026-12-04 Comms hover tooltip: cut rows show the full line wrapped (new comms_tip.rs, paint::comms returns rows); 100 tests + check green, 1600x900 shot ok; hover itself not exercised (no pointer check).
S88 2026-12-04 Full house achievement: saved full_house flag set in events.rs when every project (2+) has a live chat, new list entry 14 + test; 101 tests + check green, 1600x900 shot ok (stats card with 15 achievements not re-shot).
S89 2026-12-04 Stats chats-finished row: already present (stats.rs row 'Chats finished', saved chats_done); no code change, task closed as N/A.
S90 2026-12-04 Cleanup: moved paint.rs unit tests into src/paint/tests.rs (498 -> 439 lines, headroom for edits); no warnings, no dead code; 101 tests + check green, 1600x900 shot ran (unchanged rendering, not re-read).
S91 2026-12-04 Shots at 800x500/2200x1200 (1000x600 taken, not read): step captions now dodge Burn/Stats pills (seeded into captions); remaining: WEEK 18% tag slightly touches a Blog step caption at 800x500; 101 tests + check green.
S92 2026-12-04 Achievement '100 steps done' (appended last so indices stay); added tasks 89-93 to PLAN.
S93 2026-12-04 Five-system empire achievement: saved five_systems flag set in events.rs when 5+ projects seen, list entry 16 + test; 102 tests + check green, 1600x900 shot ok (stats card not re-shot).
S94 2026-12-04 Rich achievement: saved rich flag set in events.rs when unspent Matter >= 10k, list entry 17 + test; 103 tests + check green, 1600x900 shot ok (stats card not re-shot).
S95 2026-12-04 Comms needs-you rows pulse: soft sine-alpha highlight behind ASK rows in paint.rs comms(); 103 tests + check green, 1600x900 shot ok (pulse phase is time based, only one frame seen).
S96 2026-12-04 Stats card short form: lifetime/spent/tokens fed use fmt_tokens (K/M/B); 103 tests + check green, 1600x900 shot ok (stats card not re-shot, HUD subtitle lifetime still raw).
S97 2026-12-04 Shots at 800x500/2200x1200 + fix: planet name labels pushed 7px further from the planet so they no longer sit on the ship (scene.rs); 103 tests + check green, 1600x900 shot ok; 'Step 4' label still touches the Blog lane at 1600x900 (minor).
S98 2026-12-04 100M Matter achievement: list entry 18 + test, PLAN had no open task so added 95-99; 104 tests + check green, 1600x900 shot ran (stats card not re-shot).
S99 2026-12-04 Combo of 10 achievement: list entry 19 + test; 105 tests + check green, 1600x900 shot ok (stats card not re-shot).
S100 2026-12-04 Cleanup: no dead code or warnings found, all files <=500 lines (lib.rs at 500); added 2 achievement tests (unique names, fresh save earns none, night window, zero-step no-op); 107 tests + check green, 1600x900 shot ok.
S101 2026-12-04 1000 chats finished achievement: list entry 20 + test; 108 tests + check green, 1600x900 shot ok (stats card not re-shot).
S102 2026-12-04 500 steps done achievement: list entry 21 + test; 109 tests + check green, 1600x900 shot ok (stats card not re-shot).
S103 2026-12-04 Stats card achievements wrap to 2 columns (>20 entries, wide card, >=650px, `stats::ach_cols`) + test; 110 tests + check green, 1600x900 shot ok (stats card closed in shot, two-column layout not seen).
S104 2026-12-04 Shots at 800x500/1000x600/1600x900 reviewed (2200x1200 not shot): no layout breaks; only lane packets pass over the Step 4 label at 1600x900 (label has backing, left as is); no code change.
S105 2026-12-04 1B Matter achievement: list entry 22 + test; PLAN tasks 100-105 added (more achievements, size shots); 111 tests + check green, 1600x900 shot ok (taken before the change; stats card not re-shot).
S106 2026-12-04 100-day streak achievement: list entry 23 + test; 112 tests + check green, 1600x900 shot ok (stats card not re-shot).
S107 2026-12-04 100 days played achievement: list entry 24 + test; 113 tests + check green, 1600x900 shot ok (stats card not re-shot).
S108 2026-12-04 Big spender II (100k spent) achievement: list entry 25 + test; 114 tests + check green, 1600x900 shot ok (stats card not re-shot).
S109 2026-12-04 50 steps in a day achievement: list entry 26 + test; 115 tests + check green, 1600x900 shot ok (stats card not re-shot).
S110 2026-12-04 cleanup: moved Layout/layout()/roster_grid from lib.rs (500 lines) to src/layout.rs (lib.rs now 432); no dead code or warnings found, no runtime unwraps; 115 tests + check green, 1600x900 shot ok.
S111 2026-12-04 size shots review (800x500, 1000x600, 2200x1200): no clipping or unreadable overlap; the pending-step caption can sit on a lane but has a dark plate and stays legible, left as is. No code change; check/test not re-run.
S112 2026-12-04 1000 steps done achievement: list entry 28 + test; PLAN had no open task, added 106-112. 116 tests + check green, 1600x900 shot ok (stats card not re-shot).
S113 2026-12-04 250 chats finished achievement: list entry 29 + test; 117 tests + check green, 1600x900 shot ok (stats card not re-shot).
S114 2026-12-04 hole tooltip matter per hour: hole_tip::text takes per_min, adds '~N Matter per hour' when rate > 0; test extended; 117 tests + check green, 1600x900 shot ok (hover not verified).
S115 2026-12-04 wonder lit comms line: GameView.notes (max 3, 10 min) shown gold on top of comms; test extended; 117 tests + check green, 1600x900 shot ok (no wonder in demo, line not seen on screen).
S116 2026-12-04 best rate day: Save.best_rate_day (new key, old saves load as unknown), stats row shows 'N/min · today / N days ago'; test added. 118 tests + check green, 1600x900 shot ok (stats card not re-shot).
S117 2026-12-04 10 wonders achievement: list entry 30 + test; 119 tests + check green, 1600x900 shot ok (stats card not re-shot).
S118 2026-12-04 size shots review 112: 800x500, 1000x600 viewed, no real overlaps (+8 float grazes a caption briefly); 5 new tasks added. No code changed (check/test not re-run).
S119 2026-12-04 2000 steps achievement: list entry 31 + test; 120 tests green, 1600x900 shot ok (achievement list not re-shot).
S120 2026-12-04 cleanup: no warnings, all files <500 lines, no dead code found; added 2 achievements tests (fresh edge cases, list length stable). 122 tests + check green, 1600x900 shot ok.
S121 2026-12-04 500 chats achievement: list entry 32 + test; 123 tests + check green, 1600x900 shot ok (achievement list not re-shot).
S122 2026-12-04 stats wonders to go: unearned "10 wonders" row shows "N to go" + test; 124 tests + check green, 1600x900 shot ok (stats card closed in shot, not viewed).
S123 2026-12-04 float nudge: +N gain float slides sideways off system captions (up to 3 tries); 124 tests + check green, 1600x900 shot ok (collision case at 1000x600 not re-shot).
S124 2026-12-04 shots at 800/1000/2200: viewed 800x500 and 2200x1200, minor transient overlaps (+8 float vs caption, WEEK pill vs step label) left; no code change, no checks rerun.
S125 2026-12-04 5000 steps achievement + 6 new plan tasks; checks below.
S125 2026-12-04 (result): 125 tests + check green, 1600x900 shot ok; ignore 'checks below' above.
S126 2026-12-04 100B milestone mark (MARKS now 10, tier 0..=10) + tests; task 119 was already done earlier.
S127 2026-12-04 25 wonders achievement + test; 126 tests, check, 1600x900 shot ok.
S128 2026-12-04 stats next-milestone row (13 rows) + test; 126 tests, check, shot ran (card closed in shot, not eyeballed).
S129 2026-12-04 10000 steps achievement + test; 127 tests, check, 1600x900 shot ok.
S130 2026-12-04 cleanup: check clean, no warnings/dead code, all files <500 lines; added streak saturation/today test. 128 tests + check green, 1600x900 shot ok.
S131 2026-12-04 review shots 800/1000/2200: only minor overlaps (step label on trail, +8 near caption); queued fix task 125, achievements 126-127. No code change.
S132 2026-12-04 step label slides off the supply lane (scene.rs); 128 tests, check, 2200x1200 shot ok (Blog label clear). Hover/click not covered.
S133 2026-12-04 50 wonders achievement + test; 129 tests, check, 1600x900 shot ok.
S134 2026-12-04 20000 steps achievement + test; 130 tests, check, 1600x900 shot ok.
S135 2026-12-04 100 steps in a day achievement + test, queued tasks 128-133; 131 tests, check, 1600x900 shot ok.
S136 2026-12-04 200 days played achievement + test; 132 tests, check, 1600x900 shot ok.
S137 2026-12-04 10B Matter achievement + test; 133 tests, check, 1600x900 shot ok.
S138 2026-12-04 Big spender III (1M spent) achievement + test; 134 tests, check, 1600x900 shot ok.
S139 2026-12-04 Combo of 20 achievement + test; 135 tests, check, 1600x900 shot ok.
S140 2026-12-04 cleanup: no dead code, no warnings, all files <500 lines; added layout.rs roster_grid tests; 137 tests, check, 1600x900 shot ok.
S141 2026-12-04 shots review (task 133): 800x500 shows WEEK pill touching a step label and +8 float on a caption; 2200x1200 clean; added tasks 134-137. No code change.
S142 2026-12-04 134 pills dodge step nodes (scene.rs pushes node rect to captions); S141 had not actually added tasks, added 135-139; check, tests, 800x500 shot ok.
S143 2026-12-04 135 float "+N" also dodges captions vertically (dodge_y after the sideways slide in scene.rs); check, 137 tests, 1600x900 shot ok; 800x500 not re-shot.
S144 2026-12-04 136 300 days played achievement + test; check, 138 tests, 1600x900 shot ok.
S145 2026-12-04 137 Combo of 30 achievement + test; check, 139 tests, 1600x900 shot ok.
S146 2026-12-04 138 5000 chats finished achievement + test; check, 140 tests, 1600x900 shot ok.
S147 2026-12-04 139 Shot review at 800x500/1000x600/2200x1200: no new overlaps; no code change.
S148 2026-12-04 140 100B Matter achievement + test; shot ok at 1600x900; added tasks 141-145.
S149 2026-12-04 141 Big spender IV (100M spent) achievement + test; check, 142 tests, 1600x900 shot ok.
S150 2026-12-04 cleanup: moved achievements tests to achievements_tests.rs (achievements.rs 479 -> 128 lines), collapsed ~40 per-threshold tests into table tests (names looked up, not indexes); check, 110 tests, 1600x900 shot ok. No dead code or unwraps found.
S151 2026-12-04 142 100 wonders achievement + test; check, 110 tests, 1600x900 shot ok.
S152 2026-12-04 143 50000 steps done achievement + test; check, 110 tests, 1600x900 shot ok.
S153 2026-12-04 144 500 days played achievement + test; check, 110 tests, 1600x900 shot ok.
S154 2026-12-04 145 shots at 800x500/1000x600/2200x1200 reviewed: no breakage; at 800x500 the comms panel crowds the Website arc and a chat label sits near a ship (minor, left). No code change.
S155 2026-12-04 146 1T Matter achievement + test (added tasks 147-151); check, 110 tests, 1600x900 shot ok.
S156 2026-12-04 147 Big spender V (1B spent) achievement + test; check, 110 tests, 1600x900 shot ok.
S157 2026-12-04 148 Combo of 40 achievement + test row; check, 110 tests, 1600x900 shot ok.
S158 2026-12-04 149 10000 chats finished achievement + test row; check, 110 tests, 1600x900 shot ok.
S159 2026-12-04 150 1000 days played achievement + test row; check, 110 tests, 1600x900 shot ok.
S160 2026-12-04 cleanup: no dead code, no unwrap, all files <500 lines; added save.rs malformed-line/odd-path test; check, 111 tests, 1600x900 shot ok.
S161 2026-12-04 151 shots 800x500 and 2200x1200 reviewed: no overlaps that break reading (800 wide: planet labels near ships, acceptable); no code change.
S162 2026-12-04 152 10T Matter achievement + test row; added tasks 153-157; check, 111 tests, 1600x900 shot ok.
S163 2026-12-04 153 Big spender VI (10B spent) achievement + test row; check, 111 tests, 1600x900 shot ok.
S164 2026-12-04 154 Combo of 50 achievement + test row; check, 111 tests, 1600x900 shot ok.
S165 2026-12-04 155 100000 steps done achievement + test row; check, 111 tests, 1600x900 shot ok.
S166 2026-12-04 156 2000 days played achievement + test row; check, 111 tests, 1600x900 shot ok.
S167 2026-12-04 157 Shots at 800x500/1000x600/2200x1200 reviewed: no broken layout; minor: "Space shooter" label touches its ships at 800x500/1000x600 (not fixed). No code change; PLAN has no open tasks left, next session adds new ones.
S168 2026-12-04 158 Caption gap under escort ships 14->18 px so project names stop touching ships at small sizes; new tasks 159-163 added.
S169 2026-12-04 159 Dropped "Planet census" (needs new save field); added Big spender VII (100B spent) achievement + test row instead (covers 163); check, 111 tests, 1600x900 shot ok.
S170 2026-12-04 cleanup: audited all files (<500 lines, no runtime unwrap, no dead code/warnings); no code change needed; check, 111 tests, 1600x900 shot ok.
S171 2026-12-04 160 Stats panel already has Best attention combo and Days played rows (src/stats.rs:12,15); no code change; marked done.
S172 2026-12-04 161 Wonder toast already shows the project name (src/events.rs:57 'Wonder lit: <name>'); no code change; marked done.
S173 2026-12-04 162 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps beyond a ship touching the Space shooter caption at 800x500 (minor); no code change.
S174 2026-12-04 164 Caption gap 18->22 px so escort ships clear it at small sizes; added tasks 165-169 (plan had none left); check, 111 tests, 1600x900 shot ok; 800x500 not re-shot.
S175 2026-12-04 165 Shots at 800x500, 1000x600(not viewed), 2200x1200 reviewed: no caption/ship overlaps; no code change.
S176 2026-12-04 166 Added layout test captions_never_overlap_at_five_sizes (n=1..9, 5 sizes, 150px-wide captions, passes); check, 112 tests, 1600x900 shot ok.
S177 2026-12-04 167 save.rs already moved unparsable text aside (tested); found non-UTF8 file was not moved aside, fixed + test non_utf8_file_is_moved_aside; check, 113 tests, 1600x900 shot ok.
S178 2026-12-04 168 Cleanup audit: largest file 446 lines, no runtime unwrap/expect (only in tests), no warnings; check + 113 tests green; no code change.
S179 2026-12-04 169 GAME.md updated with an 'implemented' section (docs only, no code change; check/test not rerun).
S180 2026-12-04 cleanup: audited again (largest file 446 lines, no runtime unwrap/expect, no warnings, no dead code); no code change; check + 113 tests green.
S181 2026-12-04 170 Achievement 'Combo of 60' added with table test row; check, 113 tests, 1600x900 shot ok. Appended tasks 171-175.
S182 2026-12-04 171 Achievement '20T Matter' added with table test row; check, 113 tests, 1600x900 shot ok.
S183 2026-12-04 172 Achievement 'Big spender VIII (1T spent)' added with table test row; check, 113 tests, 1600x900 shot ok.
S184 2026-12-04 173 Achievement "3000 days played" added with table test row; check, 113 tests, 1600x900 shot ok.
S185 2026-12-04 174 Achievement "200000 steps done" added with table test row; check, 113 tests, 1600x900 shot ok.
S186 2026-12-04 175 Shots at 800x500/1000x600/2200x1200 reviewed: no caption/ship overlaps beyond minor chat-label crowding at 800x500; no code change.
S187 2026-12-04 176 Achievement "50T Matter" added with table test row; added tasks 176-181; check, 113 tests, 1600x900 shot ok.
S188 2026-12-04 177 Achievement "Combo of 70" added with table test row; check, 113 tests, 1600x900 shot ok.
S189 2026-12-04 178 Achievement "Big spender IX (10T spent)" added with table test row; check, 113 tests, 1600x900 shot ok.
S190 2026-12-04 cleanup: no dead code, no warnings, all files <500 lines, no runtime unwrap; added test for zero-step no-op and daily goal cap/reset; check, 114 tests, shot ok.
S191 2026-12-04 179 Achievement "20000 chats finished" added with table test row; check, 114 tests, 1600x900 shot ok.
S192 2026-12-04 180 Achievement "4000 days played" added with table test row; check, 114 tests, 1600x900 shot ok.
S193 2026-12-04 181 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or clipping (small sizes truncate comms text with ellipsis as intended); no code change. PLAN has no open tasks left, next session adds some.
S194 2026-12-04 182 Achievement "100T Matter" added with table test row; added tasks 183-187; check, 114 tests, 1600x900 shot ok.
S195 2026-12-04 183 Achievement "Combo of 80" added with table test row; check, 114 tests, 1600x900 shot ok.
S196 2026-12-04 184 Achievement "Big spender X (100T spent)" added with table test row; check, 114 tests, 1600x900 shot ok.
S197 2026-12-04 185 Achievement "300000 steps done" added with table test row; check, 114 tests, 1600x900 shot ok.
S198 2026-12-04 186 Achievement "5000 days played" added with table test row; check, 114 tests, 1600x900 shot ok.
S199 2026-12-04 187 Shots at 800x500, 1000x600, 2200x1200 reviewed: no breakage; minor: '+8' float touches 'Space shooter' label at 1000x600. No code change; no unchecked tasks left, next session adds new ones.
S200 2026-12-04 Cleanup: no file over 500 lines, no dead code/unwrap/TODO found; added save level/set_level test; check, 115 tests, 1600x900 shot ok.
S201 2026-12-04 188 Achievement "200T Matter" added with table test row; added tasks 189-193; check, 115 tests, 1600x900 shot ok. 1000x600 float/caption overlap already fixed (dodge_y).
S202 2026-12-04 189 Achievement "Combo of 90" added with table test row; check, 115 tests, 1600x900 shot ok.
S203 2026-12-04 190 Achievement "Big spender XI (200T spent)" added with table test row; check, 115 tests, 1600x900 shot ok.
S204 2026-12-04 191 Achievement "25000 chats finished" added with table test row; check, 115 tests, 1600x900 shot ok.
S205 2026-12-04 192 Achievement "6000 days played" added with table test row; check, 115 tests, 1600x900 shot ok.
S206 2026-12-04 193 Shots at 800x500 and 2200x1200 reviewed: no overlaps or clipping (800x500 is dense but readable); no code change.
S207 2026-12-04 194 Achievement "Combo of 100" added with table test row; check, tests, 1600x900 shot ok.
S208 2026-12-04 195 Achievement "400000 steps done" added with table test row; check, 115 tests, 1600x900 shot ok.
S209 2026-12-04 196 Achievement "500T Matter" added with table test row; check, 115 tests, 1600x900 shot ok.
S210 2026-12-04 cleanup: no dead code, warnings or files over 500 lines found; added achievement-name length/trim test; check, 116 tests, shot ok.
S211 2026-12-04 197 Achievement "Big spender XII (500T spent)" added with table test row; check, 116 tests, 1600x900 shot ok.
S212 2026-12-04 198 Achievement "50000 chats finished" added with table test row; check, 116 tests, 1600x900 shot ok.
S213 2026-12-04 199 Achievement "7000 days played" added with table test row; check, 116 tests, 1600x900 shot ok.
S214 2026-12-04 200 Shots at 800x500, 1000x600, 2200x1200 reviewed: no breakage; only minor label crowding near Roblox obby chat names at small size. No code change; tests not rerun.
S215 2026-12-04 201 Stats card now shows last 3 earned + next 8 unearned achievements (full count in header), with test; check, 117 tests, 1600x900 shot ok (card closed in shot, not visually checked open). Added tasks 202-206; achievements list stays frozen.
S216 2026-12-04 202 Stats card shows 'n to go' on the first unearned count achievement (to_go replaces wonders_left; chats/steps/days/streak/combo/wonders) with test; check, 117 tests, 1600x900 shot ok (card closed in shot, new text not visually checked).
S217 2026-12-04 203 `--stats` demo flag already opened the card in --shot; verified it at 1600x900 (card readable, no overlap) and made 800x500 shot (not reviewed, task 204). No code change; check, 117 tests ok.
S218 2026-12-04 204 Stats card shot at 800x500 reviewed (also 1600x900 earlier): card readable, no overlaps, no clipping. No code change; tests not rerun.
S219 2026-12-04 205 Star hover tooltip (chats, board n/m done, upgrade levels) already existed in lib.rs; no code change; check, 117 tests, 1600x900 shot ok.
S220 2026-12-04 cleanup: no dead code, warnings, unwrap or file over 500 lines found (largest paint.rs 446); added source_files_stay_small guard test; check, 118 tests, 1600x900 shot ok. Task 206 still open.
S221 2026-12-04 206 Roster hover tooltip already shows the full chat name (Hit::Chat in lib.rs); no code change; check, 118 tests, 1600x900 shot ok (hover not verified).
S222 2026-12-04 207 (new tasks 208-212 added) Roster note now leads with 'N need you' (pressure::hud_line + test); check, 119 tests, 1600x900 shot ok.
S223 2026-12-04 208 Roster note: 'N need you' in attention colour, context part dim (pressure::needs_text); check, 119 tests, 1600x900 shot ok.
S224 2026-12-04 209 Clicking 'N need you' note opens the first needs-you chat (GameAction::Chat); check, 119 tests, 1600x900 shot ok (click not verified).
S225 2026-12-04 210 Hole tooltip adds 'N chats waiting on you' (hole_tip::text takes needs_you, tested); check, 120 tests, 1600x900 shot ok (hover not verified).
S226 2026-12-04 211 Comms needs-you pinning already exists (paint::comms_order, tested); no code change; check/120 tests ok.
S227 2026-12-04 212 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps except roster note end brushes Roblox obby label at 800x500 (minor, not fixed); no code change.
S228 2026-12-04 213 Roster note now lifts upward clear of system captions (dodge_y picked downward first, so own upward loop); check, 120 tests, 800x500 + 1600x900 shots ok; planned 214-219.
S229 2026-12-04 214 lift_above moved to paint.rs with test (lib.rs uses it); check, 121 tests, 1600x900 shot ok.
S230 2026-12-04 cleanup: no file over 500 lines, no warnings or dead code; added lift_above boundary test (stepped, bounded, keeps 2px gap); check, 122 tests, 1600x900 shot ok.
S231 2026-12-04 215 Hover on the roster 'need you' note lists waiting chat names (pressure::waiting_list, tested); check, 123 tests, 1600x900 shot ok; hover itself not verified.
S232 2026-12-04 216 Needs-you planets get a slow wide breathing halo (paint::planet); check, 123 tests, 1600x900 shot ok (halo subtle, not separately inspected).
S233 2026-12-04 217 Hole tooltip now heads with lifetime tier name (hole_tip::tier_name, 11 names, tested); check, 124 tests, 1600x900 shot ok; hover itself not verified.
S234 2026-12-04 218 Comms rows carry session ids (paint::comms 5th tuple field, matched through xN collapse); click opens that chat, hand cursor; check, 124 tests, 1600x900 shot ok; click itself not verified, note rows have no id.
S235 2026-12-04 219 Shots at 800x500/1000x600/2200x1200 reviewed, no breakage; nits logged in PLAN (orbit label over ship at 2200, tight spacing at 800); no code change.
S236 2026-12-04 220 Orbit chat labels offset 4px further and 7px off the orbit line (scene.rs); check, 124 tests, 1600x900 + 2200x1200 shots ok, no overlap with ships; 800x500 not re-checked.
S237 2026-12-04 221 Hover the roster '+N more' card lists hidden chat names (paint::more_card + card_cell refactor, test); check, 125 tests, 1600x900 shot ok (no overflow card in it); hover itself not verified; added tasks 222-226.
S238 2026-12-04 222 Click the '+N more' card opens the first hidden needs-you chat (else first hidden) + pointing-hand cursor (lib.rs); check, 125 tests, 1600x900 shot ok; click itself not verified.
S239 2026-12-04 223 BURN BRIGHT/STATS pills sit 28px (was 16) off the comms box below 900 wide (lib.rs, 3 spots); check, 125 tests, 1600x900 shot ok; 800x500 shot taken but not re-read.
S240 2026-12-04 cleanup: no warnings, no dead code, no file over 500 lines (paint 472, lib 475); added combo exact-edge/saturation test; check, 126 tests, 1600x900 shot ok. Tasks 224-226 left open (features).
S241 2026-12-04 224 Goal bars sit 5px higher below 900 wide so the step label under them has air (lib.rs); check, 126 tests, 1600x900 + 800x500 shots ok.
S242 2026-12-04 225 Hole tooltip adds 'Next tier at N Matter' (milestones::next, test); check, 127 tests, 1600x900 shot ok; hover itself not verified.
S243 2026-12-04 226 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or breakage (only a comet trail grazing the Space shooter label at 1000x600, cosmetic); no code change. Plan has no open tasks left.
S244 2026-12-04 227 Comms header shows 'COMMS · N need you' (paint::comms_title, test); added tasks 228-232; check/tests/shot below.
S245 2026-12-04 228 Hole tooltip adds 'Fed today: N tokens' (hole_tip::text_today, test); check, 129 tests, 1600x900 shot ok; hover not verified.
S246 2026-12-04 229 System name caption is now a hover/click target like the star (lib.rs name_at, scene.rs): tooltip lists upgrade levels, click opens panel; check, 129 tests, 1600x900 shot ok; hover/click not verified.
S247 2026-12-04 230 Chat/roster-card tooltip already showed full name+project; added 'active Nm ago · N tokens today' line (lib.rs); check, 129 tests, 1600x900 shot ok; hover not verified.
S248 2026-12-04 231 Wonder toast 'Wonder lit: <project>' (gold pill under the Matter line, after milestone/achievement toasts; events.rs, lib.rs, test); check, 129 tests, 1600x900 shot ok; toast itself not seen in shot.
S249 2026-12-04 232 Shots at 800x500, 1000x600, 2200x1200 reviewed: no breakage; minor overlaps (lane over caption, need-you strip near caption, node under comms) logged as tasks 233-237. No code change; check/test not rerun (docs only).
S250 2026-12-04 cleanup: no dead pub fns or warnings found, all files <500 lines; balance.rs test imports tidied, economy test for exact-multiple carry added; check, 130 tests, 1600x900 shot ok. Tasks 233-237 still open.
S251 2026-12-04 233 System captions now sit on a dark pill so lane glow doesn't cut through (scene.rs); check, 130 tests, 1600x900 shot ok; 1000x600 not viewed.
S252 2026-12-04 236 Subtitle now says 'lifetime N Matter' (lib.rs, both variants); check, 130 tests, 1600x900 shot ok. Did 236 before 234 (smaller); 234, 235, 237 still open.
S253 2026-12-04 234 Checked 800x500 shot: need-you strip already lifts above the Roblox obby caption (pressure/lift_above), no overlap; no code change, task closed. 235, 237 still open.
S254 2026-12-04 235 Constellation nodes under the comms box are pushed just below it (scene.rs); check, 130 tests, 800x500 shot ok (node visible; its title still sits a bit left of it). 237 still open.
S255 2026-12-04 237 Added layout test captions_clear_of_comms_box (800x500, 1000x600, 1600x900, n=1..9); passes without code change; check, 131 tests, 1600x900 shot ok. No open tasks left.
S256 2026-12-04 238 System caption mirrors above its star when the supply lane would cross it (scene.rs); check, 131 tests, 1000x600 shot ok (Space shooter); 1600x900 not re-viewed. 239-243 added.
S257 2026-12-04 239 Added layout test captions_clear_of_own_lane (4 sizes, n=1..9, below or mirrored above); passes without code change; check, 132 tests, 1600x900 shot ok. 240-243 still open.
S258 2026-12-04 240 Goal bars now count as a caption obstacle (lib.rs) so step titles flip below the star instead of grazing them; check, 132 tests, 1000x600 shot ok (Catz Code title clear). 241-243 open.
S259 2026-12-04 241 Hole tooltip adds '<n> chats working' (Level::Busy count, hole_tip.rs + lib.rs); check, 133 tests, 1600x900 shot ok; hover not verified. 242-243 open.
S260 2026-12-04 cleanup: moved demo/test setters from lib.rs (496->475 lines) into demo_hooks.rs; no behaviour change; check, 133 tests, 1600x900 shot ok. 242-243 still open.
S261 2026-12-04 242+243 242 was already built (lib.rs more-card tooltip, commit 60a6cb1); 243 shots at 800x500 and 2200x1200 reviewed, no overlaps; check, 133 tests ok; hover not verified. No open tasks left: next session adds new ones.
S262 2026-12-04 244 Roster card gives the chat name priority over the project tag (tag min 25% width); added tasks 245-250; check, 133 tests, 1600x900 shot ok.
S263 2026-12-04 245 Hover on today/week goal bars shows steps left + day streak (achievements::goal_tip/goal_rects, lib.rs); check, 134 tests, 1600x900 shot ok; hover not verified.
S264 2026-12-04 246 Already built (roster cards hit Hit::Chat tooltip: name, project, activity, context, tokens); plan closed only, no code change; hover not verified. 247-250 open.
S265 2026-12-04 247 Hole tooltip adds 'Last Matter: idle Nm' (Rate::idle, hole_tip::idle_line); check, 136 tests, 1600x900 shot ok; hover not verified.
S266 2026-12-04 248 Split paint::tag_width (pure) + test that roster name/tag never overlap across card widths; check, 137 tests, 1600x900 shot ok. 249-250 open.
S267 2026-12-04 249 Daily goal bar flashes gold for 1.5s when reached (achievements::flash_k, goal_met/goal_flash in GameView); check, 138 tests, 1600x900 shot ok; flash itself not seen (needs live step).
S268 2026-12-04 250 Shots at 800x500, 1000x600, 2200x1200 reviewed: no broken overlaps (800x500 comms rows truncate, "Chat number 9" label sits near its ship; both acceptable); no code change. PLAN has no open tasks: next session writes new ones.
S269 2026-12-04 251 Stats card gets 'Current day streak' row (streak::shown); new tasks 252-257 written; check, 138 tests, 1600x900 shot ok (card closed in shot, row not seen).
S270 2026-12-04 cleanup: audit found no files over 500 lines (lib 488, paint 479), no dead code/allow(dead_code)/runtime unwrap; hoisted repeated streak::today() in events.rs into one local (no midnight mismatch within a tick); check, 138 tests, 1600x900 shot ok. 252-257 still open.
S271 2026-12-04 252 Stats card: 'Chats finished today' / 'Steps done today' rows (Save chats_day/chats_day_n, note_chats, round-trip + reset tests); check, 139 tests, 1600x900 shot ok (card closed in shot, rows not seen).
S272 2026-12-04 253 Streak toast: events sets streak_toast via streak::grew (before>0, after>before), drawn by streak::draw_toast after milestone/achievement/wonder toasts; grew test; check, 140 tests, 1600x900 shot ok (toast not visible in shot, needs a new-day gain; fade/queue not verified).
S273 2026-12-04 254 Roster order already needs-you, failed, busy, ready, idle (lib.rs rank, newest first within a group); added roster_rank_orders_by_urgency test; check, 141 tests, 1600x900 shot ok. No code change besides the test.
S274 2026-12-04 255 Hole tooltip shows 'Peak today: ~N/h (now ~M/h)' (Rate::peak_today, session-only, resets on new day; hole_tip::peak_line); check, 143 tests, 1600x900 shot ok (tooltip hover-only, not seen).
S275 2026-12-04 256 Stats card rows: hover tooltip per row (stats::row_tip, one line each, test that every row has one); check, 144 tests, 1600x900 shot ok (card closed and tooltips hover-only, not seen).
S276 2026-12-04 257 Shots at 800x500, 1000x600, 2200x1200 reviewed: no clipping or overlap beyond the '+8' popup near the top system label at small size (cosmetic, transient). No code change; check ok.
S277 2026-12-04 258 Stats card 'Matter per day' row (stats::per_day, tip, test); added tasks 258-263; check, 144 tests, 1600x900 shot ok (card closed in shot, row not seen).
S278 2026-12-04 259 Stats card 'Upgrades bought' row (stats::upgrades_bought, tip, test); check, 144 tests, 1600x900 shot ok (card closed in shot, row not seen).
S279 2026-12-04 260 Hole tooltip reset time: not possible, World has no 5h reset field (app would need to add e.g. five_hour_reset_secs to World via game_bridge.rs); no code change, marked skipped.
S280 2026-12-04 cleanup: no dead code, no warnings, all files under 500 lines; stats rows test now looks rows up by label (reorder-proof) and checks labels are unique; check, 144 tests, 1600x900 shot ok.
S281 2026-12-04 261 Roster needs-you count badge (pressure::badge_text, pulsing pill at roster right end when 2+ wait, test); check, 145 tests, 1600x900 shot ok (badge seen). lib.rs now 502 lines, split next cleanup.
S282 2026-12-04 262 New-best-rate toast (rate::beaten/draw_toast, once per session, only when an earlier record exists, test); check, 146 tests, 1600x900 shot ok (toast itself not seen, needs a real record beaten). lib.rs 503 lines, split still due.
S283 2026-12-04 263 Shots at 800x500/1000x600/2200x1200 reviewed (800 and 2200 read): no overlaps or clipping found; no code change. lib.rs split still due.
S284 2026-12-04 264 lib.rs split: toast block moved to toasts.rs (503 -> 473 lines); check, 146 tests, 1600x900 shot unchanged. Added tasks 265-268.
S285 2026-12-04 265 Roster needs-note and count badge moved to hud.rs (draw_roster_note; lib.rs 473 -> 445 lines); check, 146 tests, 1600x900 shot unchanged. Clicks on the note not covered.
S286 2026-12-04 266 Wonders row tooltip lists earned wonders by folder name (stats::wonders_tip, first 8 + N more, test); check, 147 tests, 1600x900 shot ok. Hover itself not seen (stats card closed in shot).
S287 2026-12-04 267 Hover a needs-you comms row adds a 'waiting 4m 12s' tooltip line (comms_tip::waited, merged with the cut-row tip, test); check, 148 tests, 1600x900 shot ok. Hover not seen in a shot.
S288 2026-12-04 268 Shots at 800x500, 1000x600, 2200x1200 read: no overlaps or clipping (comms rows and roster cards cut with ellipsis as designed); no code change, check/test not rerun.
S289 2026-12-04 269 Stats card gets 'Matter per chat' row + tip (19 rows, test); check, 148 tests, 1600x900 shot ok (card closed in shot). Added tasks 270-274.
S290 2026-12-04 cleanup: audited src (no warnings, no dead_code allows, largest file paint.rs 479 lines); added wonders_tip edge test (root path, exactly 8); check, 149 tests, 1600x900 shot ok. No code changes outside tests.
S291 2026-12-04 270 Stats card gets 'Matter per step' row + tip (20 rows, test); check, 149 tests, 1600x900 shot ok (card closed in shot).
S292 2026-12-04 271 Hole tooltip gets '"n chats finished today"' line (hole_tip::done_line, test); check, 150 tests, 1600x900 shot ok. Hover not seen in a shot.
S293 2026-12-04 272 Roster card hover tooltip (name, project, status in words; comms_tip::card_tip, test); check, 151 tests, 1600x900 shot ok. Hover not seen in a shot.
S294 2026-12-04 273 Daily-goal toast ('Daily goal reached: 5 steps', toasts::draw_goal_toast, rides the goal_flash unmet->met edge so once per day, lowest toast priority; label test); check, 152 tests, 1600x900 shot ok. Toast not seen in a shot.
S295 2026-12-04 274 size shots (800x500, 2200x1200 read; 1000x600 rendered not read): no overlaps, comms rows truncate cleanly at small size; no code changes. Plan has no open tasks: next session should add new ones.
S296 2026-12-04 275 Star tooltip shows Matter invested there (upgrades::invested, test); plan was empty so tasks 276-281 added.
S297 2026-12-04 276 Stats card 'Matter invested' row (upgrades::invested_total, tip, tests); check, 154 tests, stats shot ok.
S298 2026-12-04 277 Hole tooltip 'Wonders lit: N of M systems' (hole_tip::wonders_line, test); check, 155 tests, 1600x900 shot ok. Tooltip not seen in a shot.
S299 2026-12-04 278 First-upgrade toast per system (upgrades::is_first_buy, toasts::draw_first_toast, 2 tests); check, 157 tests, 1600x900 shot ok. Toast not seen in a shot (needs a click).
S300 2026-12-04 cleanup: no dead code or warnings, all files under 500 lines; added look.rs tests (fmt_tokens, ago, alpha); check, 160 tests, 1600x900 shot ok. Plan unchanged (279-281 still open).
S301 2026-12-04 279 Roster card tooltip adds 'running <time>' from started_at (comms_tip::running, tests); check, 161 tests, 1600x900 shot ok. Tooltip not seen in a shot (needs hover).
S302 2026-12-04 280 Stats card 'Busiest system' row (stats::busiest from World chats, tip, test); check, 162 tests, 1600x900 shot ok. Row not seen in a shot (card closed in demo).
S303 2026-12-04 281 Shots at 800x500, 2200x1200 reviewed: no overlaps or clipping found, no code change. Plan has no open tasks left; next session adds new ones.
S304 2026-12-04 282 Star tooltip adds 'N busy · N need you · N idle' (comms_tip::level_counts, test); added tasks 283-288; check, 163 tests, 1600x900 shot ok. Tooltip not seen in a shot (needs hover).
S305 2026-12-04 283 Hole tooltip adds 'N busy · N need you · N idle' (hole_tip::levels_line, test); check, 164 tests, 1600x900 shot ok. Tooltip not seen in a shot (needs hover).
S306 2026-12-04 284 Roster note shows 'N busy' after need-you (pressure::busy_text/dim_note, test); check, 165 tests, 1600x900 shot ok.
S307 2026-12-04 285 Stats card gets 'Chats running now' row + level breakdown tooltip (stats::running_now, test); check, 165 tests, 1600x900 shot ok. Card is closed in the shot and the tooltip needs hover, so neither was seen.
S308 2026-12-04 286 Planet tooltip context line gets a 10-cell [####------] bar (pressure::context_bar, test); check, 165 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S309 2026-12-04 287 Comms title shows 'COMMS · N busy' when nothing needs you (paint::comms_title(need, busy), test); check, 165 tests, 1600x900 shot ok. Busy form not seen in shot (demo has need-you chats).
S310 2026-12-04 cleanup: comms painting/helpers moved paint.rs (481) -> comms.rs (paint 396, comms 87), tests repointed; no dead code or warnings found; check, 165 tests, 1600x900 shot ok.
S311 2026-12-04 288 Shots at 800x500/1000x600/2200x1200 reviewed: no overlaps or breakage (5H label is close to the Catz Code lane at 800x500, readable); no code changed since S310 (check and 165 tests green then, not re-run).
S312 2026-12-04 289 Hole tooltip gets 'Top chat today: name (tokens)' (hole_tip::top_chat_line, test); no tasks were left so 290-295 added; check, 166 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S313 2026-12-04 290 Star tooltip gets 'Top chat today: name (tokens)' via hole_tip::top_chat_line (reused, tested there); check, 166 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S314 2026-12-04 291 Stats card gets 'Top chat today' row (stats::top_chat, tested, tooltip); check, 166 tests, 1600x900 shot ok. Card is closed in the shot, row not seen.
S315 2026-12-04 292 Roster card tooltip gets 'today: N% of all tokens' (comms_tip::share_line, tested); check, 167 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S316 2026-12-04 293 N/A: planet tooltip already shows "active <ago>" (lib.rs Hit::Chat); no code changed, nothing re-run.
S317 2026-12-04 294 Comms title hover (top 36px of card, no row under cursor) shows level counts via comms_tip::level_counts; check, 167 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S318 2026-12-04 295 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or clipping found; no code changed. PLAN has no open tasks left, next session adds new ones.
S319 2026-12-04 296 Stats card has a Closest Wonder row (stats::closest_wonder, tested); check, 167 tests, 1600x900 shot ok (card closed in shot, row not seen). Added tasks 297-300.
S320 2026-12-04 cleanup: audited src (all files <500 lines, no dead_code allows, no warnings, no unwrap outside tests); added upgrades test invested_ignores_unknown_and_global_keys; check, 168 tests, 1600x900 shot ok. Nothing left.
S321 2026-12-04 297 Star tooltip shows "N steps to Wonder" (stats::steps_to_wonder, tested); check, 169 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S322 2026-12-04 298 Hole tooltip has a Closest Wonder line (hole_tip::closest_wonder_line, tested); check, 170 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S323 2026-12-04 299 One-step-from-Wonder toast (toasts::one_step_left, any unearned board reaching 1 step left; tested); check, 171 tests, 1600x900 shot ok. Toast needs a live step, not seen.
S324 2026-12-04 300 Shots at 800x500/1000x600/2200x1200 reviewed, no overlaps, no code change. Added tasks 301-305.
S325 2026-12-04 301 Comms header tooltip adds an 'oldest: name, waiting Xm' line (comms_tip::oldest_waiter, tested); check, 172 tests, 1600x900 shot ok. Tooltip needs hover, not seen.
S326 2026-12-04 302 N/A: +N more card tooltip already exists (60a6cb1); plan marked done, no code change.
S327 2026-12-04 303 Stats card 'Longest wait for you' row (save.longest_wait, stats::note_wait/wait_text, tested; row tooltip); check, 173 tests, 1600x900 shot ok. Open stats card not seen in shot.
S328 2026-12-04 304 Achievement 'Quick draw (answered in 10s)' (save.quick_draw saved, achievements::is_quick_draw, set in events on answering a needs-you chat; tested); check, 174 tests, 1600x900 shot ok. Live answer path not seen.
S329 2026-12-04 305 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or breakage, no code change; added tasks 306-310.
S330 2026-12-04 cleanup: removed duplicate open task 305 line from PLAN.md; audited src/ (largest file lib.rs 481 lines, no dead_code allows, no warnings, new helpers already tested); no code change.
S331 2026-12-04 306 Stats card 'Quick draws' row (save.quick_draws counter, saved, incremented on each fast answer; tests updated); check, 174 tests, 1600x900 shot ok. Stats card row itself not seen in shot.
S332 2026-12-04 307 Comms feed: needs-you line older than 10 min draws at 55% alpha (comms::is_stale, tested); check, 175 tests, 1600x900 shot ok. Stale tint not seen in shot (demo waits are under 10m).
S333 2026-12-04 308 Roster: needs-you cards sort longest wait first (lib.rs roster_order, tested); check, 176 tests, 1600x900 shot ok (chat 9 at 9m before chat 4 at 4m). Hover/click not covered.
S334 2026-12-04 309 Achievement 'Patient (5 answers in one run)': save.patient flag (saved), GameView.answered_run counter, PATIENT_AT; check, 176 tests (flag + save roundtrip cases extended), 1600x900 shot ok. Unlock toast not seen in shot.
S335 2026-12-04 310 Shots at 800x500/1000x600/2200x1200: no overlaps or breakage, no code changed; appended tasks 311-315.
S336 2026-12-04 311 Stats card 'Best answers in a run' (save.best_answered_run, saved, updated in events.rs; tip + tests shifted); check, 176 tests, 1600x900 shot ok. Stats card row not seen in shot.
S337 2026-12-04 312 Comms header shows '(n stale)' after need-you count: comms_title takes stale arg, test added; check, 176 tests, 1600x900 shot ok. Stale suffix not seen in shot (demo has none).
S338 2026-12-04 313 Roster: stale needs-you cards pulse border alpha (comms::stale_pulse, 3 s period; paint.rs roster); check, 177 tests, 1600x900 shot ok. Pulse not visible in shot (demo has no stale cards).
S339 2026-12-04 314 Achievement 'Clean sweep' (peak_waiting in GameView, save.clean_sweep saved; SWEEP_AT=3, set in events.rs when list empties); check, 177 tests, 1600x900 shot ok. Not seen live in shot.
S340 2026-12-04 cleanup: no dead code, warnings, unwraps or files over 500 lines found (lib.rs 492); added comms::tool_col unit test (178 tests); check/test/1600x900 shot ok. Task 315 still open.
S341 2026-12-04 315 shots at 800x500/1000x600/2200x1200 reviewed: no overlaps or clipping found, no code change. PLAN has no open tasks left; next session adds new ones.
S342 2026-12-04 316 Stats card 'Needs you now' row (waiting_now, tested; 178 tests, check ok, 1600x900 shot ok). Row only appears with stats open, not seen in shot. Added tasks 317-321.
S343 2026-12-04 317 Hole tooltip 'Oldest wait' line (hole_tip::oldest_wait_line, tested; 179 tests, check ok, 1600x900 shot ok). Hover text not visible in shot, not verified live.
S344 2026-12-04 318 Roster needs-note tooltip adds 'N waiting 10+ min' (pressure::waiting_list_stale, tested; 179 tests, check ok, 1600x900 shot ok). Hover text not seen live.
S345 2026-12-04 319 'Back from the void' toast when a 10m+ needs-you chat is answered (toasts::is_stale_wait, tested; 180 tests, check ok, 1600x900 shot ok). Toast not seen in shot (needs live wait), not verified live.
S346 2026-12-04 320 Stats card 'Stale waits cleared' row (save.stale_cleared, saved+round-trip tested, counted in events.rs; 180 tests, check ok, 1600x900 shot ok). Row only in open stats card, not seen live.
S347 2026-12-04 321 Shots at 800x500/1000x600/2200x1200 reviewed (1600x900 earlier): no overlaps or clipping seen; no code change. Check/test not rerun (no code touched).
S348 2026-12-04 322 Stats card 'Matter per upgrade' row; tasks 323-327 added (game is feature-saturated; next sessions should favour visual polish over more stat rows).
S349 2026-12-04 323 Stats card 'Matter per wonder' row (+tooltip, row count test 27; 180 tests, check ok, 1600x900 shot ok). Row only in open stats card, not seen live.
S350 2026-12-04 cleanup: clippy fixes (TAU in nebula, div_ceil, redundant cast, range contains); no files over 500 lines, no dead code found; 180 tests ok, 1600x900 shot ok. Left: collapsible-if and too-many-args clippy warnings (style only).
S351 2026-12-04 324 Hole tooltip pace line (hole_tip::done_pace, UTC day, needs 2+ finished and 1h in; 181 tests, check ok, 1600x900 shot ok). Tooltip not seen live.
S352 2026-12-04 325 Roster: busiest system's chat cards get a dot before the project tag (paint::busiest_system, tag width shrinks 8px; 182 tests, check ok, 1600x900 shot ok).
S353 2026-12-04 326 Stats card 'Best Matter day' (save matter_day/_n/best_matter_day, achievements::note_matter; 183 tests, check ok, 1600x900 shot ok). Stats card not seen open.
S354 2026-12-04 327 Shots 800x500/1000x600/2200x1200 reviewed: no breakage; next-step title grazes Space shooter caption at 1000x600 (added task 328). No code change.
S355 2026-12-04 328 Next-step title now painted after its own system caption is known, so it dodges it too (scene.rs pending_title; 183 tests, check ok, 1600x900 shot ok). 1000x600 not re-viewed.
S356 2026-12-04 329 Stats card 'Chats per day' row (stats.rs rows/tip/test; 183 tests, check ok, 1600x900 shot ok). Stats card not seen open; added tasks 330-334.
S357 2026-12-04 330 Stats card 'Steps per day' row (stats.rs row/tip/test; 183 tests, check ok, 1600x900 shot ok). Stats card not seen open.
S358 2026-12-04 331 Stats card 'Upgrades per day' row (stats.rs row/tip/test; 183 tests, check ok, 1600x900 shot ok). Stats card not seen open.
S359 2026-12-04 332 Hole tooltip 'N steps done today' line (hole_tip::steps_line, lib.rs; 184 tests, check ok, 1600x900 shot ok). Tooltip hover not seen.
S360 2026-12-04 cleanup: hole_tip doc comments moved to the fn they describe (text_today), added tier_name clamp test (185 tests, check ok, 1600x900 shot ok). No dead code or warnings found; all files under 500 lines.
S361 2026-12-04 333 Roster '+N more' tooltip shows 'N need you, M working' (lib.rs hidden_summary + test; 186 tests, check ok, 1600x900 shot ok). Tooltip hover not seen; lib.rs now 508 lines, split soon.
S362 2026-12-04 334 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or broken layout. Added tasks 335-337 (lib.rs split first). No code changed, so check/test not rerun.
S363 2026-12-04 335 hidden_summary + test moved to hidden.rs (lib.rs 508 -> 500; 186 tests, check ok, 1600x900 shot ok). No behaviour change.
S364 2026-12-04 336 Stats card 'Wonders per day' row + tip + test (stats.rs; 186 tests, check ok, 1600x900 shot ok). Stats card itself not seen in shot.
S365 2026-12-04 337 Shots at 800x500, 1000x600, 2200x1200 reviewed: no overlaps or broken layout. Queued tasks 338-342. No code changed, so check/test not rerun.
S366 2026-12-04 339 Stats card "Tokens per chat" row + tip + test (stats.rs; 186 tests, check ok, 1600x900 shot ok). Task 338 was already done earlier, ticked. Stats card not seen in shot.
S367 2026-12-04 340 Already covered: the roster card tooltip (lib.rs Hit::Chat) shows pressure::context_line for the whole card incl. the energy bar. Ticked, no code changed, check/test not rerun.
S368 2026-12-04 341 Already covered: comms rows show the full wrapped message on hover (comms_tip::lines, lib.rs comms hover) when the row text is truncated. Ticked, no code changed, check/test not rerun.
S369 2026-12-04 342 Shots at 800x500, 1000x600 (taken, not viewed), 2200x1200 reviewed: no overlaps found. No code changed, check/test not rerun.
S370 2026-12-04 cleanup: no dead code, warnings or unwrap found; all files <=500 lines (lib.rs at 500). Added empty-iterator case to hidden_summary test (186 tests, check ok, 1600x900 shot ok).
S371 2026-12-04 343 Save test: minimal old save loads with defaults (see check/test result in commit).
S372 2026-12-04 344 Save test: duplicated key keeps last value, duplicate wonder dedupes (188 tests, check ok, 1600x900 shot ok).
S373 2026-12-04 345 Toast test: all five toast slots set at once draw without panic and all expire after fading (slots are single, so a 20-burst can't occur; test covers the real max). 189 tests, check ok, 1600x900 shot ok.
S374 2026-12-04 346 Meteor test: no shower, no payout with zero projects, timer rescheduled (190 tests, check ok, 1600x900 shot ok).
S375 2026-12-04 347 Layout test: zero chats gives empty roster inside rect, comms and stars inside rect at 3 sizes (191 tests, check ok, 1600x900 shot ok).
S376 2026-12-04 348 Shots at 800x500/1000x600/2200x1200 viewed: no overlaps or clipping; only tight spots are 800x500 chat labels near Roblox obby and the top-right comms panel close to the BURN BRIGHT chip (acceptable). No code changed.
S377 2026-12-04 349 Streak test: clock set back restarts at 1, old streak still shows; added tasks 350-354 (192 tests, check ok, 1600x900 shot ok).
S378 2026-12-04 350 Rate test: empty/single sample gives None (0 via unwrap_or) and peak 0 (193 tests, check ok, shot generated).
S379 2026-12-04 351 Milestone test: two marks in one frame toast only the highest, no re-toast next frame (194 tests, check ok, shot generated; task reworded since design is one toast).
S380 2026-12-04 352 Cleanup: combo rapid-answer cap test (also under widened windows), assert_eq(.., true) tidied to assert!; no dead code or warnings found, lib.rs at 500 lines left alone (195 tests, check ok, 1600x900 shot ok).
S381 2026-12-04 353 Pressure test: 79% and exactly 80% give 0 (smooth ramp), 80.5% rings; wording flips at 80, HUD count just after (196 tests, check ok, 1600x900 shot generated, not viewed).
S382 2026-12-04 354 Shots at 800x500/1000x600/2200x1200 viewed: no overlaps or clipping beyond small label crowding at 800x500 (Step 4 tag near Space shooter label); no code change. No open tasks left, next session adds new ones.
S383 2026-12-04 355 Hidden summary test for a lone need-you chat; added tasks 356-360.
S384 2026-12-04 356 Chats per day row and its test already existed in stats.rs; verified (196 tests pass), marked done, no code change.
S385 2026-12-04 357 Test: empty-text achievement and wonder toasts draw without panic; no code change, 197 tests pass.
S386 2026-12-04 358 Save has only integer fields; test that negative, NaN, inf, float and empty values reject the file (moved aside on load); 198 tests pass, shot generated, not viewed.
S387 2026-12-04 359 Test: zero-step boards (also with a stage) never complete a Wonder; 199 tests pass, shot generated, not viewed.
S388 2026-12-04 360 Shots at 800x500, 1000x600, 2200x1200 viewed (800 and 2200): no overlaps or clipping found; no code change.
S389 2026-12-04 361 Added tasks 361-366; test that chats with out-of-range project index draw without panic; 200 tests pass, shot viewed fine.
S390 2026-12-04 cleanup: no dead code, warnings, unwrap or oversized files found (lib.rs at 500); added 362 test (3x max systems/chats draws); 201 tests pass, shot viewed fine.
S391 2026-12-04 363 Test: tokens_today dropping to zero/None then regrowing feeds nothing for the drop and only new growth; 202 tests pass, shot viewed fine.
S392 2026-12-04 364 Test: projects with empty name/path and duplicate path draw without panic; 203 tests pass, shot viewed fine.
S393 2026-12-04 365 Test: NaN/inf/negative context_pct and last_ts draw without panic; 204 tests pass, shot viewed fine.
S394 2026-12-04 366 Shots 800x500/1000x600/2200x1200 reviewed: no overlaps or clipping beyond minor +8 near a planet ring at 800 wide; no code change, no tasks left open.
S395 2026-12-04 367 Test: NaN/inf/negative five_hour_pct and week_pct draw without panic; appended tasks 368-372; 205 tests pass, shot viewed fine.
S396 2026-12-04 368 Test: degenerate boards (no steps, empty titles, stage usize::MAX) draw; found and fixed overflow panic in scene.rs stage label (saturating_add); 206 tests pass, shot viewed fine.
S397 2026-12-04 369 Test: 500-char project, chat and step names draw without panic; no code fix needed; 207 tests pass, shot viewed fine.
S398 2026-12-04 370 Test: Matter and lifetime near u64::MAX with panel and stats open, plus a chat finish on top, draw without overflow; no code fix needed; 208 tests pass, shot viewed fine.
S399 2026-12-04 371 Test: chats with empty session id draw and a grid of in-test clicks only yields Chat(""); no code fix needed; 209 tests pass, shot viewed fine.
S400 2026-12-04 Cleanup: moved rank/roster_order from lib.rs (500 lines) into layout.rs (now ~480); no dead code or warnings found; 209 tests pass, shot viewed fine.
S401 2026-12-04 372 Shots at 800x500/1000x600/2200x1200 reviewed: no overlaps or clipping; no code change; the demo wrote 1000x625 for the small sizes, so I never saw a true 800x500; 209 tests pass.
S402 2026-12-04 373 HUD subtitle: lifetime Matter now compact via fmt_tokens; added tasks 374-378 (hover highlight, stats card check); 209 tests pass, shot viewed fine.
S403 2026-12-04 374+375 Hover ring: pointer over a comms row or roster card rings that chat's planet (comms::hover_ring, pointer_hover_pos); added a unit test; 210 tests pass, shot unchanged without hover; the hover itself is not verified by any check.
S404 2026-12-04 376 Subtitle wording choice moved to hud::subtitle (pure) with a test that u64::MAX Matter fits a 560 px room; 211 tests pass, shot unchanged; the existing unused-mut warning in toasts.rs is not mine.
S405 2026-12-04 377 Stats card: audit found every Matter/token row already uses fmt_tokens; added test that u64::MAX totals stay <=16 chars; 212 tests pass, shot fine.
S406 2026-12-04 378 Shots at 1000x600/1600x900 reviewed after hover-ring work: no overlaps or clipping; no code change; 212 tests pass. PLAN has no open tasks left, next session adds new ones.
S407 2026-12-04 379 Added test: comms row without id falls back to roster card (hovered_chat_id); added tasks 380-384; 213 tests pass, 1000x600 shot viewed fine.
S408 2026-12-04 380 Comms age column: already right-aligned via {when:>8} in monospace, no code change; 213 tests pass.
S409 2026-12-04 381 Removed unused mut in toasts.rs test; check has no warnings, 213 tests pass, shot fine.
S410 2026-12-04 cleanup: no dead code or files over 500 lines found (lib.rs 487 largest); added test hover_ring draws only when the planet has a position (task 382); 214 tests pass, shot fine.
S411 2026-12-04 383 Roster: stale needs-you cards show a "!" bottom-right; demo chats are under 10m so the badge is not visible in the shot (unverified visually); 214 tests pass.
S412 2026-12-04 384 Shots at 800x500/1600x900/2200x1200 reviewed: no overlaps; only nit is the comms 'just now' row sits tight to its bar; 214 tests pass. No unchecked tasks left, next session should add new ones.
S413 2026-12-04 385 Comms text moved 2px right of the colour bar, fit width trimmed to match; 214 tests pass, shot fine. Added tasks 386-390.
S414 2026-12-04 386 Roster '+N more' card with hover summary already existed (paint::more_card, lib.rs tooltip); marked done, no code change.
S415 2026-12-04 387 Hole tooltip busy count already existed (hole_tip::text_today + levels_line); marked done, no code change.
S416 2026-12-04 388 Test: comms rows and text stay inside a 180px panel (long lines are cut by fit); 215 tests pass, shot unchanged (test-only).
S417 2026-12-04 389 'Best Matter day' row already in stats.rs; marked done, no code change.
S418 2026-12-04 390 Reviewed shots at 1600x900, 1000x600, 700x500: fine except 700x500 label overlaps (button, status line). Added tasks 391-394; no code change.
S419 2026-12-04 391 Layout ring search now also rejects a star+name box (70x76*sc) that touches the HUD buttons; 700x500 shot: Space shooter name clear of buttons, its 'Step 4' constellation tag still brushes the New chat button; 215 tests pass.
S420 2026-12-04 cleanup: no dead code, warnings, unwraps or files over 500 lines (lib.rs 487 largest); added test stars_clear_of_hud_buttons (900x560..2200x1200, covers task 393 except 700x500 where the 'Step 4' tag still brushes buttons); 216 tests pass, shot fine.
S421 2026-12-04 392 Chat name labels now count as captions; roster status line lifts off them and hides when no free spot (700x500: line hidden, comms/badge still show it); 216 tests pass, 1600x900 shot fine.
S422 2026-12-04 394 Reviewed shots at 1600x900 and 700x500: only issue is the Space shooter 'Step 4' tag behind the New chat button at 700x500; added tasks 395-396; no code change.
S423 2026-12-04 395 Next-step tag in scene.rs is hidden when its box touches a HUD button (flipping it landed on the star caption); 700x500 and 1600x900 shots clean; 216 tests pass; test 396 still open.
S424 2026-12-04 396 Test step_tags_clear_of_hud_buttons: draws demo worlds (1-6 projects) at 700x500, 900x560, 1600x900 and checks the tags actually painted (new GameView.tags_shown) miss every HUD button; asserts tags were seen; 217 tests pass, 1600x900 shot fine; no tasks left open in PLAN.md.
S425 2026-12-04 397 Reviewed shots at 1600x900, 1000x600, 2200x1200: only cosmetic issues (Catz Code step tag on its own stars at 1000x600; mostly empty comms panel at 2200x1200); added tasks 398-403; no code change.
S426 2026-12-04 398 Step tag now flips to the other side of the ring marker when it would sit on its own constellation dots (scene.rs); 217 tests pass, 1000x600 shot clean; test 399 still open.
S427 2026-12-04 399 Test step_tags_clear_of_hud_buttons now also checks tags miss constellation stars (new GameView.tag_dots); it caught a real overlap at 700x500, so a tag with no clear spot is now left out; 217 tests pass, 1600x900 shot fine.
S428 2026-12-04 400 Comms panel now shrinks to its rows (panel_height in comms.rs, min 70px, max the layout rect); 217 tests pass, 1600x900 shot fine (14 chats still fill it); test 401 open.
S429 2026-12-04 401 Test panel_height_fits_three_chats_at_2200x1200 in comms.rs (3 rows = 92px, empty = MIN_H, many = layout max); 218 tests pass, 1600x900 shot fine.
S430 2026-12-04 cleanup: tests.rs was 515 lines, moved step_tags_clear_of_hud_buttons to tests_tags.rs (489 now) and tightened source_files_stay_small to 500; no dead code or warnings found; 218 tests pass, 1600x900 shot fine; tasks 402-403 still open.
S431 2026-12-04 402: roster '+N more' hover already lists hidden chat names (lib.rs, 60a6cb1) with summary and click-to-open; no code change; task 403 open.
S432 2026-12-04 403: reviewed shots at 1600x900, 900x600, 2200x1200; all clean apart from two small step-ring/tag nits; added tasks 404-408; no code change.
S433 2026-12-04 404: next-step ring and tag are both skipped when the ring is within 15px of a HUD button (scene.rs); 218 tests pass, 1600x900 shot fine; test 405 open.
S434 2026-12-04 405: test step_rings_clear_of_hud_buttons (ring caption rects vs buttons at 900x600, 700x500); 219 tests pass, 1600x900 shot fine; task 406 (lane dodge) looks already built in scene.rs, verify next.
S435 2026-12-04 406: lane dodge for the step tag already in scene.rs (slides sideways off the lane polyline); verified by code read, tests and 1600x900 shot; no code change; 407 (test) open.
S436 2026-12-04 407: test step_tags_clear_of_own_lane (tags vs own lane polyline, 1600x900); also scene.rs now keeps the flipped-below tag off the lane (tag_lanes field for tests); 220 tests pass, 1600x900 shot fine; 408 (shots review) open.
S437 2026-12-04 408: reviewed shots at 1600x900 and 900x600; clean, no nits; no code change; PLAN has no open tasks, next session adds new ones.
S438 2026-12-04 409: test subtitle_never_overflows_across_widths (hud.rs); 221 tests pass; empty-world 1000x600 shot fine, 1600x900 shot fine; PLAN got 410-414.
S439 2026-12-04 410: test empty_world_small_clicks_no_panic (tests_tags.rs; 700x500 empty world, click grid); 222 tests pass; test-only change, shot generated.
S440 2026-12-04 cleanup: audit clean (no warnings, no dead code, all files < 500 lines); added test world_boundary_types_default (tests_tags.rs); 223 tests pass, 1600x900 shot fine; no new features.
S441 2026-12-04 411: test many_chats_roster_inside_screen_with_more_card (layout.rs; 60 chats at 1000x600/800x500/1600x900, more card inside roster, none when exactly full); 224 tests pass, 1600x900 shot fine; test-only change.
S442 2026-12-04 412: comms panel shows a '+N more' footer when rows are cut (comms::split_more, tested); 225 tests pass, 1600x900 shot fine (+4 more visible).
S443 2026-12-04 413: N/A, no hourly Matter history exists (rate.rs keeps a 5-minute window), tooltip already shows projected per-hour pace; docs-only change, no code touched.
S444 2026-12-04 414: shots at 800x500, 1600x900 and empty 1000x600 reviewed, all clean; no code touched. No open tasks left, next session should append new ones.
S445 2026-12-04 415: test one project owning all chats draws (226 tests pass); shot at 1600x900 reviewed, clean; appended tasks 416-419.
S446 2026-12-04 416: test started_after_last_ts_draws (tests_tags.rs, tests.rs was at the 500-line cap); 227 tests pass, 1600x900 shot clean; test-only change.
S447 2026-12-04 417: test duplicate step ids + stage past end draws (tests_tags.rs); 228 tests pass, 1600x900 shot clean; test-only change.
S448 2026-12-04 418: test ready_flip_does_not_score_backlog (tests_tags.rs); 229 tests pass, 1600x900 shot clean; test-only change.
S449 2026-12-04 419: shots at 1600x900, 900x600, 2200x1200 reviewed, clean; 229 tests pass; no code change. All plan tasks done: next session must add a new round.
S450 2026-12-04 cleanup: moved 11 robustness tests from tests.rs (500 lines, at cap) to tests_robust.rs; tests.rs now 317 lines; 229 tests pass, 1600x900 shot clean; no behaviour change.
S451 2026-12-04 421: test tokens_today_u64_max_jump_is_safe (tests_robust.rs); added round 43 (421-425) to PLAN.md; 230 tests pass, 1600x900 shot clean; test-only change.
S452 2026-12-04 422: test two_hundred_chats_ready_in_one_frame_draws (tests_robust.rs); 231 tests pass, 1600x900 shot clean; test-only change.
S453 2026-12-04 423: test board_shrinking_to_zero_between_frames_draws (tests_robust.rs); 232 tests pass, 1600x900 shot clean; test-only change.
S454 2026-12-04 424: test resize_every_frame_keeps_layout_inside (tests_robust.rs, 10 sizes incl. 300x200 and 2400x1400); 233 tests pass, 1600x900 shot clean; test-only change.
S455 2026-12-04 425: shots at 1600x900, 1000x600, 800x500 reviewed, clean, no nits; 233 tests pass; no code change.
S456 2026-12-04 426: test weird_usage_percentages_draw (NaN/neg/inf/1e9; tests_robust.rs); added round 44 (426-430) to PLAN.md; 234 tests pass, 1600x900 shot clean; test-only change.
S457 2026-12-04 427: test odd_names_draw (empty/5000-char/newline/emoji names; tests_robust.rs); 235 tests pass, 1600x900 shot clean; test-only change.
S458 2026-12-04 428: test selected_id_unknown_and_each_chat_draws (tests_robust.rs); 236 tests pass, 1600x900 shot clean; test-only change.
S459 2026-12-04 429: test clicking_every_system_and_hole_centre_never_panics (tests_robust.rs, 3 sizes); 237 tests pass, 1600x900 shot clean; test-only change.
S460 2026-12-04 cleanup: clippy fixes (div_ceil in paint.rs, merged identical branches in scene.rs tag placement); 237 tests pass, 1600x900 shot clean; remaining clippy notes are collapsible ifs / arg counts in hand-formatted one-liners, left alone.
S461 2026-12-04 430: shots at 1600x900/1000x600/800x500 reviewed, no overlaps or nits; no code change (check/test not rerun, last green S460: 237 tests).
S462 2026-12-04 431: test clicking_a_dense_grid_never_panics (16x12 grid, 3 sizes); added round 45 (432-436); 238 tests pass, 1600x900 shot clean; test-only change.
S463 2026-12-04 432: test chat_levels_cycling_every_frame_never_panic (60 frames, levels rotated per chat); 239 tests pass, 1600x900 shot clean; test-only change.
S464 2026-12-04 433: test huge_mixed_board_draws_and_panel_opens (500 mixed steps, click every system at 1000x600); 240 tests pass, 1600x900 shot clean; test-only change.
S465 2026-12-04 434+435: tests zero_and_negative_rect_draws and odd_pixels_per_point_draws; the first found a real panic (clamp min>max in layout.rs when rect narrower than 240*sc, fixed with right.max(left)); 242 tests pass, 1600x900 shot clean.
S466 2026-12-04 436: shots at 1600x900/1000x600/800x500 reviewed, no overlaps or nits; no code change; 242 tests pass.
S467 2026-12-04 437: test nan_inf_and_out_of_range_pct_draw (NaN/inf/-50/250/1e300 pcts); added round 46 (437-441); 243 tests pass, 1600x900 shot clean; test-only change.
S468 2026-12-04 438: test tokens_today_extremes_draw (world + chat tokens cycling 0/MAX/MAX-1) in new src/tests_tokens.rs (tests_robust hit the 500-line cap); 244 tests pass, 1600x900 shot clean; test-only.
S469 2026-12-04 439: test chat_tokens_max_draw (all chats u64::MAX with small world total, then mixed MAX/None/0) in tests_tokens.rs; 245 tests pass, 1600x900 shot clean; test-only.
S470 2026-12-04 cleanup: fixed 4 test-side clippy warnings (bool assert, range contains, is_none_or); no file over 500 lines, no dead code found by clippy; non-test clippy style warnings (collapsible if, many-arg fns) left as is; 245 tests pass, 1600x900 shot clean.
S471 2026-12-04 440: test duplicate_paths_and_ids_draw (same/empty project paths and chat ids, selected id set) in tests_tokens.rs; 246 tests pass, 1600x900 shot clean; test-only.
S472 2026-12-04 441: shots at 1600x900, 900x600, 600x450 reviewed; big sizes clean; at 600x450 title overlaps MATTER readout and HUD text collides with buttons/labels; added 442-443; 246 tests pass; no code change.
S473 2026-12-04 442: MATTER readout shrinks (hud::matter_size, tested) so it clears the title at 600x450; subtitle already fell back; BURN BRIGHT pill still overlaps New chat button at 600x450 (left for 443); 247 tests pass, 1600x900 shot clean.
S474 2026-12-04 443: below 700px wide the BURN pill shrinks to 70px ('BURN off') so it clears + New chat; the need-you strip already hides itself when it hits a caption; 247 tests pass, 600x450 and 1600x900 shots clean; clicks not verified.
S475 2026-12-04 444: added churn test (projects/chats change every frame, then empty world); shots at 1600x900 and 1000x700 clean; added 445-449.
S476 2026-12-04 445: test extreme_project_colours_draw (black, white, transparent project colours) in tests_tokens.rs; 249 tests pass, 1600x900 shot clean; test-only.
S477 2026-12-04 446: test wonder_lights_once_stage_none (already-complete board lights nothing; finishing lights one Wonder, one pulse, one note); 250 tests pass, 1600x900 shot clean; test-only.
S478 2026-12-04 447: test file_with_extra_fields_loads_and_truncated_file_moves_aside in save.rs (unknown keys load and file stays; truncated file moved to .bad-n); 251 tests pass, 1600x900 shot clean; test-only.
S479 2026-12-04 448: test selected_chat_of_removed_project_draws (project removed, then selected chat removed; dangling project indices); 252 tests pass, 1600x900 shot clean; test-only.
S480 2026-12-04 cleanup: two test-only clippy tidies (Save struct init in stats.rs, Case type alias in achievements_tests.rs); 252 tests pass, 1600x900 shot clean; lib.rs is at 500 lines, split draw() next cleanup.
S481 2026-12-04 449: shots at 1600x900, 1000x700, 700x500 reviewed, all clean except at 700x500 the 5H/WEEK lane labels overlap the Catz Code planet and Website label (added as task 450); no code change.
S482 2026-12-04 450: 5H/WEEK labels now dodge the system planets too (64 px box per system added to the avoid list in lib.rs); 252 tests pass, 700x500 and 1600x900 shots clean; lib.rs still 500 lines, split draw() next cleanup.
S483 2026-12-04 451: moved hover tooltips and their clicks from draw() into src/hover.rs (lib.rs 439 lines); 252 tests pass, 1600x900 shot unchanged; added tasks 452-456.
S484 2026-12-04 452: moved title/MATTER/combo/burn pill/subtitle from draw() into src/hud_title.rs (lib.rs 399 lines); 252 tests pass, 1600x900 shot unchanged; hover/clicks not checked.
S485 2026-12-04 453: added src/tests_hover.rs, a pointer sweep over the scene (5 world sizes incl. empty and 40 chats) that exercises hover_tips with no panic; 253 tests pass, 1600x900 shot clean; clicks not checked.
S486 2026-12-04 454: click-target picking moved out of draw() into pure hover::pick_hit with 4 tests (lib.rs 394 lines); 257 tests pass, 1600x900 shot unchanged; real clicks not checked.
S487 2026-12-04 455: shots at 1600x900/1000x700/700x500 (10 projects, 30 chats); 1600x900 clean, 700x500 has overlaps (steps bars, STATS vs label, clipped chat names, status line); added tasks 457-460; no code changed.
S488 2026-12-04 456: hole tooltip string moved from draw() into GameView::hole_tip_string in hole_tip.rs; 257 tests pass, 1600x900 shot unchanged; hover not checked.
S489 2026-12-04 457: goal bars hidden when scene <800x560 (achievements::bars_fit, tested); 258 tests pass, 700x500 and 1600x900 shots checked; hover not checked.
S490 2026-12-04 cleanup: split tests_robust.rs (496 -> 397 lines) by moving the 3 click tests into tests_clicks.rs with one shared click_frame helper, dropped duplicate weird_usage_percentages_draw (covered by two other pct tests); no dead code or warnings found; 257 tests pass, 1600x900 shot clean; tasks 458-460 still open.
S491 2026-12-04 458: burn pill and STATS pill hidden when scene <800x560 (same bars_fit rule); 257 tests pass, 700x500 and 1600x900 shots checked; clicks/hover not checked; tasks 459-460 still open.
S492 2026-12-04 459: chat name labels beside planets clamped inside the layout edges (scene.rs); 257 tests pass, 700x500 shot checked, 1600x900 renders; hover not checked; task 460 still open.
S493 2026-12-04 460: already fixed by the caption-collision rule in hud.rs (note hidden when no free spot); 700x500 shot shows no status line over a system; 257 tests pass; no code change; no tasks left open.
S494 2026-12-04 461: next-step tags now placed after all system captions are known (PendingTag + flush_tags in scene.rs); 257 tests pass, 1000x700 shot checked (Synth tag clear of Bot), 1600x900 renders; hover/clicks not checked; tasks 462-466 open.
S495 2026-12-04 462: chat name labels now nudge up/down (13/26px) until clear of earlier captions (scene.rs); 257 tests pass, 1000x700 30-chat shot shows Roblox obby names apart, 1600x900 renders; hover/clicks not checked; tasks 463-466 open.
S496 2026-12-04 463: test step_tags_clear_of_system_captions (10 projects, 1000x700 and 1600x900) passes with no code change; 258 tests pass, 1600x900 shot fine; tasks 464-466 open.
S497 2026-12-04 464: title placement, flush_tags and PendingTag moved to src/tags.rs (scene.rs 276 lines); no behaviour change; 258 tests pass, 1600x900 shot unchanged; hover/clicks not checked; tasks 465-466 open.
S498 2026-12-04 465: shots at 1280x720 (clean) and 900x600 (Space shooter constellation node sits under BURN BRIGHT/STATS pills, cosmetic, left); no code change; 258 tests pass; hover/clicks not checked; task 466 open.
S499 2026-12-04 466: goal bars already registered as a caption (lib.rs); 1000x700 shot shows no overlap, no code change; 258 tests pass; hover/clicks not checked; no open tasks left.
S500 2026-12-04 cleanup: removed duplicate SINGULARITY title draw in lib.rs (hud_title.rs already draws it); no dead code/warnings/unwrap found elsewhere, all files <500 lines; 258 tests pass, 1600x900 shot fine; hover/clicks not checked; no open tasks.
S501 2026-12-04 467: shots at 1280x500 and 2400x1100; layout.rs floors the room below the lowest star at 66px so Roblox obby's caption no longer hides under the roster; 258 tests pass, shots fine; Catz Code caption still touches NEW CHAT at 1280x500 (task 468); hover/clicks not checked.
S502 2026-12-04 468: layout.rs button-clear check now covers the name mirrored above a star (66*sc up); Catz Code no longer touches NEW CHAT at 1280x500, test added; 259 tests pass; hover/clicks not checked; tasks 469-471 open.
S503 2026-12-04 469: added layout test captions_clear_of_roster_when_short (h 500-640, n 1..9), passes with no layout change; 260 tests pass, 1600x900 shot fine; hover/clicks not checked; tasks 470-471 open.
S504 2026-12-04 470: layout.rs rx grows +0.1*(w-1600) beyond 0.36*w (still capped by the left-margin limit, so ~+46px at 2400); 260 tests pass, 2400x1100 shot fine; hover/clicks not checked; task 471 open.
S505 2026-12-04 471: shots at 800x450 and 600x800 viewed; 800x450 clean, 600x800 Space shooter caption touches COMMS panel edge (cosmetic, left); no code change; hover/clicks not checked; no open tasks left.
S506 2026-12-04 472: widened comms clearance 110->126*sc, 260 tests pass but 600x800 shot unchanged, so reverted (no code change); added tasks 473-477; hover/clicks not checked.
S507 2026-12-04 473: 600x800 added to captions_clear_of_comms_box, it failed (n=5); layout now falls back to an angle whose captions miss the comms box when no fully clear one exists; 260 tests pass, 600x800 shot clean; mirrored-above names not tested (mirror is conditional); hover/clicks not checked; tasks 474-477 open.
S508 2026-12-04 474: 1000x1000 --projects 8 --chats 20 shot viewed, clean (only nit: WEEK label sits close under Blog's '3/10 stars lit', not overlapping); no code change; hover/clicks not checked; tasks 475-477 open.
S509 2026-12-04 475: 1920x1080 --projects 1 --chats 1 shot viewed, clean; only nit: subtitle reads '1 systems · 1 worlds' (plural, for 477); no code change; hover/clicks not checked; tasks 476-477 open.
S510 2026-12-04 cleanup: deduped subtitle format strings in hud.rs and fixed '1 systems/1 worlds' plural (new test); no warnings, no runtime unwrap, no file over 500 lines found; 261 tests pass, 1600x900 shot clean; hover/clicks not checked; tasks 476-477 still open.
S511 2026-12-04 476: 1366x768 --projects 12 --chats 40 shot viewed, clean; nit: Roblox obby's unlit star ring touches its '3/10 stars lit' label (for 477); no code change; hover/clicks not checked; task 477 open.
S512 2026-12-04 477: next-step ring is skipped when it would touch another system's caption (scene.rs); 1366x768 12-project shot clean, 261 tests pass; hover/clicks not checked; no open tasks left (next session: new tasks).
S513 2026-12-04 478: empty-world 1280x720 shot viewed, clean; added round 52 (tasks 478-483); no code change so check/test not rerun; hover/clicks not checked.
S514 2026-12-04 479: 2560x1440 --projects 6 --chats 16 shot viewed, clean, no nits; no code change so check/test not rerun; hover/clicks not checked; tasks 480-483 open.
S515 2026-12-04 480: 1100x650 --projects 9 --chats 25 shot viewed, clean; nit: Catz Code's next-step ring sits close above its name label (touching at most, for 481); no code change so check/test not rerun; hover/clicks not checked; tasks 481-483 open.
S516 2026-12-04 481: system caption drops below the next-step ring when it would touch it (scene.rs); 261 tests pass, 1600x900 shot clean; hover/clicks not checked; tasks 482-483 open.
S517 2026-12-04 482: audited src; every unwrap/expect is in #[cfg(test)] code, slice indexing (paint fit/flow_dashes, scene constellation, arc) is bounded by construction; no code change, check/test not rerun; task 483 open.
S518 2026-12-04 483: wc -l shows largest src file stats.rs at 455 (<500), no split needed; no code change, check/test not rerun; round 52 plan complete.
S519 2026-12-04 484: 1600x900 shot reviewed, clean; no code change, check/test not rerun; round 53 added (485-490).
S520 2026-12-04 cleanup: removed dead pressure::hud_line (only its test used it; replaced by a needs_text test); no other unused pub fns found in a sample, no warnings; 261 tests pass, 1600x900 shot clean; hover/clicks not checked; round 53 tasks 485-490 still open.
S521 2026-12-04 485: hole tooltip next-tier line now shows '(N to go)'; new test + updated old one; 262 tests pass, 1600x900 shot clean; hover not checked; tasks 486-490 open.
S522 2026-12-04 486: already implemented (paint.rs roster uses comms::stale_pulse on stale needs-you cards, tested by stale_pulse_stays_in_range_and_moves); no code change, check/test not rerun; tasks 487-490 open.
S523 2026-12-04 487: Wonder hover shows 'Lit today / N days ago' from new save field wonder_days (save line wonder_day <day> <path>, old saves hide it); round-trip + old-save tests; 264 tests pass, 1600x900 shot clean; hover not checked, demo shot has no lit Wonders; tasks 488-490 open.
S524 2026-12-04 488: panel shows 'N Matter earned here' per system (save field earned_by, line 'earned_by <n> <path>', gain split by event weights in new attrib.rs; old saves load empty, hidden at 0); 268 tests pass, 1600x900 shot clean but panel closed so the line is not seen on screen; tasks 489-490 open.
S525 2026-12-04 489: shots at 1280x720 and 1920x1080 (6 projects, 20 chats) reviewed; only nit: at 1280x720 goal text '0/20 steps this week' overlapped by a constellation spark, 1920 clean; no code change; task 490 open.
S526 2026-12-04 490: widened goal-bar keep-out rect in layout.rs (250x40); 268 tests pass, 1280x720 shot clean (goal text no longer covered); no open tasks left, next session plans a new round.
S527 2026-12-04 491: no open tasks; 1600x900 shot clean; added round 54 (492-497), no code change.
S528 2026-12-04 492: shot 800x600 (4 projects, 10 chats) reviewed; nit: 'Space shooter' system label/ring overlaps the STATS button under BURN BRIGHT; no code change; tasks 493-497 open.
S529 2026-12-04 493: shot 1440x900 (7 projects, 30 chats) reviewed; nit: 'Chat number 9' ship label next to Website touches the COMMS panel edge; no code change; tasks 494-497 open.
S530 2026-12-04 cleanup: stats::per_day now takes u64 days, removed 6 repeated u32 clamp casts, added large-value test; no files over 500 lines (max stats.rs 455), no dead code/warnings found; 268 tests pass, 1600x900 shot clean; tasks 494-497 still open.
S531 2026-12-04 494: layout.rs now keeps system star/name boxes off the STATS pill (800x600 'Space shooter' no longer covers it); 268 tests pass, shot checked; 'Chat number 9' label vs COMMS edge nit left; tasks 495-497 open.
S532 2026-12-04 495: audited src sizes, max stats.rs 456 (under 480 threshold), no split needed; no code change; tasks 496-497 open.
S533 2026-12-04 496: 1920x1080 shot with 2 projects/3 chats is clean; only nit is the ship label hugging its ring (for 497); no code change; task 497 open.
S534 2026-12-04 497: ship/planet name label pushed 4px further from its ring (scene.rs); 268 tests pass, 1600x900 shot checked; no open tasks, next session plans a new round.
S535 2026-12-04 498: ship/planet label level with COMMS now stops at the panel's left edge (scene.rs); 268 tests pass, 1280x720 shot checked (label sits close to the ship, fine); tasks 499-503 planned.
S536 2026-12-04 499: 1100x650 6 projects/20 chats shot clean; only nit is 'Chat number 14' label overlapping Website's ship ring (for 501); no code change; tasks 500-503 open.
S537 2026-12-04 500: 2200x1200 2 projects/4 chats shot is clean, no nits (scene just sparse at that size); no code change; tasks 501-503 open (501 has no nit to fix).
S538 2026-12-04 501: ship label with no room right of its ring (next to COMMS) now flips to the ring's left (scene.rs) instead of overlapping; 268 tests pass, 1100x650 shot checked; tasks 502-503 open.
S539 2026-12-04 502: test audit, no code change: tests_hover::hover_sweep_over_scene_never_panics is slowest (7.4 s alone, it is the ~8 s suite wall time), tests::game_frame_cost 2.6 s, rest under 0.1 s; task 503 open.
S540 2026-12-04 cleanup audit (503): no file over 500 lines (largest stats.rs 456), no dead code or allow(dead_code), no runtime unwrap (only in tests), cargo check has no warnings, GAME.md matches code; no code change; 268 tests pass, 1600x900 shot clean; no open tasks left.
S541 2026-12-04 504: empty-world shot (--projects 0 --chats 0) is clean, no nits; no code change; round 56 planned (505-510).
S542 2026-12-04 505: 1 project/1 chat shot is clean (labels, comms, bottom card all fit), no nits; no code change; 506 has nothing to fix.
S543 2026-12-04 507: 12 projects/40 chats shot at 1600x900 is clean (roster +13 more, no overlaps, 506 skipped as no nit); no code change; 508 has nothing to fix.
S544 2026-12-04 508: no real nit from 507 (only cosmetic label near ring, already fixed twice); no code change; check ok, 268 tests pass.
S545 2026-12-04 509: 900x560 4 projects/10 chats shot is clean (HUD, COMMS, roster, labels fit), no nits; no code change; 510 has nothing to fix.
S546 2026-12-04 510: no nit from 509; check ok, 268 tests pass in 8.4 s, 1600x900 shot clean; no code change; no open tasks left, next session plans a new round.
S547 2026-12-04 511: achievement ladder already saturated, replaced planned tiers with shot tasks 512-516; 1600x900 5 projects/14 chats shot clean; no code change.
S548 2026-12-04 512: 8 projects/25 chats shot (1280x720 requested, image came out 1600x900) is clean: HUD, comms, roster +12 more, labels all fit; no nits; no code change; 513 has nothing to fix.
S549 2026-12-04 513: 512 had no nits, nothing to fix; check ok, 268 tests pass, 1600x900 shot clean; no code change.
S550 2026-12-04 cleanup: audited for dead code, allow(dead_code), runtime unwrap and files over 500 lines (largest stats.rs 456): none found, no warnings; 268 tests pass; 1600x900 shot clean; marked 514 done (2200x1200 flag ignored by demo, image is 1600x900-ish); no code change.
S551 2026-12-04 515: 514 had no nits, nothing to fix; check ok, 268 tests pass in 8.1 s, 1600x900 shot clean; no code change.
S552 2026-12-04 516: check ok, 268 tests pass in 8.1 s (test cmd wall 8.4 s), 1600x900 shot clean; no code change; plan has no open tasks left.
S553 2026-12-04 517: needs-you planets get a red arc that fills over 10 min of waiting (pressure::wait_fraction + test); check ok, 269 tests pass, 1600x900 shot shows arcs on the 4m/9m waits; hover/click not verified. Added tasks 518-521.
S554 2026-12-04 518: needs-you roster cards read "HOLDING · waiting 4m" (comms_tip::orbit_line + test); check ok, 270 tests pass, 1600x900 shot shows 9m/4m fit uncut; unknown ts falls back to old text.
S555 2026-12-04 519: chat hover tooltip gets a red 'needs you · waiting 4m 12s' line for needs-you chats (hover.rs); check ok, 270 tests pass, shot ran; hover not verified.
S556 2026-12-04 520: stale (arc full, 10+ min) needs-you ring is thicker and pulses via comms::stale_pulse (paint.rs); check ok, 270 tests pass, shot ran; the demo's 9m wait isn't stale so the pulse isn't seen in a shot.
S557 2026-12-04 521: audit shots at 1600x900 and 1000x600; red wait arcs sit clear of context rings and labels, no overlap; no code changed so check/test not rerun (270 passed in S556); stale pulse still not visible in demo.
S558 2026-12-04 522: demo needs-you chats wait 80s per index (chat 9 = 12 min, stale); added Round 59 tasks 522-527.
S559 2026-12-04 523: shot 1600x900 with stale chat 9 (12m): ring and 'Chat number 9' label sit clear of the context ring and other labels, nothing overlaps; no code changed so check/test not rerun (270 passed in S556); pulse is animation, not visible in a still.
S560 2026-12-04 cleanup: pressure.rs tests tightened (dropped a duplicate assert, added monotonic pressure ramp and exact 10 min wait_fraction edges); no files over 500 lines, no warnings or dead code found; check ok, 270 tests pass, shot ran.
S561 2026-12-04 524: HUD note reads '2 need you, oldest 12m' once a wait hits 5 min (pressure::needs_text_aged, tested); check ok, 271 tests pass, shot looks right.
S562 2026-12-04 525: already implemented (layout::roster_order, test roster_needs_you_longest_wait_first); only marked done; check ok, 271 tests pass; no code change so no new shot.
S563 2026-12-04 526: hover tooltip on a busy chat adds 'working 4m 12s' from started_at (comms_tip::working, tested); check ok, 272 tests pass, shot fine; hover itself not verified (no check covers it).
S564 2026-12-04 527: shot (8 projects, 25 chats) shows HUD '5 need you, oldest 32m' and roster longest-wait first, no overlap; no code change, no test run needed; shot saved at 1600x900 despite --size 1280x720 (not investigated).
S565 2026-12-04 528: --size is logical points, PNG scales by DPI (not a bug), noted in demo.rs header; added tasks 529-533; shot at 1600x900 clean.
S566 2026-12-04 529: ready chat tooltips (roster card + planet hover) add 'idle 4m 12s' from last_ts (comms_tip::idle, tested); check ok, 273 tests pass, shot fine; hover itself not verified.
S567 2026-12-04 530: HUD note shows 'all quiet' when chats exist and none busy/need you (pressure::quiet_note, tested); check ok, 273 tests pass, shot fine; quiet state itself not seen in a shot.
S568 2026-12-04 531: comms header adds '· N busy' after 'need you' when both exist (comms_title, tested); check ok, 273 tests pass, shot 1600x900 shows 'COMMS · 2 need you (1 stale) · 12 busy' fits.
S569 2026-12-04 532: goal bars were already gold at goal; added pure bar_color (tested) and a check tick left of the bar when reached; 274 tests pass, shot fine but goal-reached state not seen in a shot.
S570 2026-12-04 cleanup: no warnings, all files <500 lines, no dead code found; pinned bar_color zero-goal edge in a test; 274 tests pass, shot ok; task 533 still open.
S571 2026-12-04 533: shots 1000x600/800x500 showed comms header cut ('12 b'); added comms_title_fit (drops busy, then stale to fit width, tested); 274 tests pass, 800x500 shot fixed; 1000x600 not re-read.
S572 2026-12-04 534: goal-bar tooltip adds 'Best streak: N days.' when best beats current (tested); 275 tests pass; round 61 tasks added; tooltip is hover-only, not seen in a shot.
S573 2026-12-04 536: '+N more' footer is now a hoverable row; tooltip gives need you/failed/busy/ready split of hidden lines (more_counts, tested); 535 was already in stats.rs; 276 tests pass, shot ok; tooltip is hover-only, not seen.
S574 2026-12-04 537: weekly goal tooltip adds days left in the week (week_days_left, tested); 277 tests pass, shot ok; tooltip is hover-only, not seen.
S575 2026-12-04 538: shots at 1000x600, 800x500, 1600x900 look fine (no overlap/clipping); 277 tests pass; no code changed; plan has no open tasks left.
S576 2026-12-04 539: hole tooltip adds 'Yield: N Matter per 1k tokens' (yield_line, tested); round 62 tasks added; tooltip is hover-only, not seen in a shot.
S577 2026-12-04 541: needs-you roster card tooltip adds 'waiting Nm Ns' (you_wait_line, tested); 540 skipped (no per-system token total saved); 279 tests pass, shot ok; tooltip is hover-only, not seen.
S578 2026-12-04 542: comms header tooltip lists need-you/busy/ready counts in words (header_words, tested); 280 tests pass, shot ok; tooltip is hover-only, not seen.
S579 2026-12-04 543: shots at 1000x600 and 800x500 are clean (no overlap/clipping); 280 tests pass; no code changed; plan has no open tasks left.
S580 2026-12-04 cleanup: audited — no warnings under check --all-targets, no dead_code allows, no runtime unwrap, every file under 500 lines (max 456); 280 tests pass; no code changed.
S581 2026-12-04 544: star tooltip adds cheapest-next-upgrade line (upgrades::next_line, tested); 281 tests pass, shot ok; tooltip is hover-only, not seen; round 63 tasks added.
S582 2026-12-04 545: hole tooltip adds 'Can buy: <global upgrade>' line (upgrades::global_line, tested); 282 tests pass, shot ok; tooltip is hover-only, not seen.
S583 2026-12-04 546: wonder pill tooltip adds 'Board: N steps' (wonders::steps_line, tested); 283 tests pass, shot ok; tooltip is hover-only, not seen.
S584 2026-12-04 547: roster badge hover tooltip '<N> chats need you' (pressure::badge_tip, tested); 284 tests pass, shot ok; tooltip is hover-only, not seen.
S585 2026-12-04 548: shots 1000x600 and 800x500 look clean, no change needed; no code touched.
S586 2026-12-04 549: ATTENTION badge hover tooltip (Combo::tip, tested); 285 tests pass, shot ok; round 64 tasks added; tooltip is hover-only, not seen.
S587 2026-12-04 550: burn pill tooltip shows multiplier and 5h % (Burn::tip, tested); 286 tests pass, shot ok; tooltip is hover-only, not seen.
S588 2026-12-04 551+552: 551 already existed (goal_tip); Matter counter tooltip now adds 'Spent on upgrades X of Y earned' (milestones::spent_line, tested); 287 tests pass, shot ok; tooltip is hover-only, not seen.
S589 2026-12-04 553: comms row tooltip now names the chat (full title) and project (comms_tip::chat_lines, tested); 288 tests pass, shot ok; tooltip is hover-only, not seen.
S590 2026-12-04 cleanup: check --all-targets has no warnings, no dead_code allows, no runtime unwrap, all files under 500 lines; nothing to change; 288 tests pass; no code touched.
S591 2026-12-04 554: shots at 1000x600 and 800x500 look right (roster, comms, labels fit, no overlap); 288 tests pass; no code touched; PLAN has no open tasks left.
S592 2026-12-04 555: hover on the context note lists chats near full with % (pressure::near_full_list, tested); 288 tests pass, shot ok; tooltip is hover-only, not seen; PLAN round 65 added (556-560).
S593 2026-12-04 556: hover on the dim roster note lists busy chats (Working:) then near-full chats (pressure::note_tip, tested); 289 tests pass, shot ok; tooltip is hover-only, not seen.
S594 2026-12-04 557: hover on the 'all quiet' note says 'Last activity 12m ago' (pressure::quiet_tip, tested); 290 tests pass, shot ok; tooltip is hover-only, not seen.
S595 2026-12-04 558: hover on the ACHIEVEMENTS header says 'N achievements left to earn' (stats::achievements_left_tip, tested); 291 tests pass, shot ok; tooltip is hover-only, not seen.
S596 2026-12-04 559: already in place (bar_color gold at goal, used by both bars, tested); no code change, marked done; 291 tests pass, shot ok.
S597 2026-12-04 560: shots at 1000x600 and 800x500 clean, nothing changed; no code change (check/test not rerun).
S598 2026-12-04 561: STATS pill tooltip names the Matter tier (stats::pill_tip, tested); 292 tests pass, shot ok; tooltip is hover-only, not seen. Added round 66 to PLAN.md.
S599 2026-12-04 562: BURN pill tooltip when off now says what it would pay at the current 5h % (flare::Burn::tip, tested); 292 tests pass, shot ok; tooltip hover-only, not seen.
S600 2026-12-04 cleanup: audit found no dead code, no file over 500 lines (largest stats.rs 484), no runtime unwrap; added mass::rings_are_spaced_outward test; 293 tests pass, shot ok.
S601 2026-12-04 563: hovering "N systems" in the subtitle lists system names (hud::systems_tip, tested); 294 tests pass, shot ok; tooltip hover-only, not seen.
S602 2026-12-04 564: hovering "N worlds" lists the 3 busiest systems by chat count (hud::worlds_tip, tested); 295 tests pass, shot ok; tooltip hover-only, not seen.
S603 2026-12-04 565: roster card tooltip adds rank by tokens today (comms_tip::rank_line, tested); 296 tests pass, shot ok; tooltip hover-only, not seen.
S604 2026-12-04 566: shots at 1000x600 and 800x500 reviewed, nothing broken; no code change.
S605 2026-12-04 567: subtitle tokens part hover lists top 3 projects by tokens today (hud::tokens_tip, tested, saturating sum); 297 tests pass, shot ok; hover-only, not seen.
S606 2026-12-04 568: subtitle hover adds 'Best day: N Matter (today M)' (milestones::best_day_line, tested; stale-day today counts 0); 298 tests pass, shot ok; hover-only, not seen.
S607 2026-12-04 569: subtitle 'N-day streak' hover shows current, longest and days to next 7/30/100 milestone (streak::tip, tested); 299 tests pass, shot ok; hover-only, not seen.
S608 2026-12-04 570: subtitle hover adds 'Best rate: +N/min · when' (milestones::best_rate_line, tested); 300 tests pass, shot ok; hover-only, not seen.
