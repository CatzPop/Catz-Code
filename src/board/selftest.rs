use super::*;

/// `--board-selftest`: the decisions above on made-up boards. No chats, no files, no tokens.
pub fn selftest() -> bool {
    use {AutoAct as A, ChatState as C, TaskState as T};
    let mut ok = true;
    let mut check = |name: &str, pass: bool| { println!("{} {name}", if pass { "ok  " } else { "FAIL" }); ok &= pass; };
    let board = |marks: [char; 5]| parse(&format!("# Board: t\n# Stage 1: A\n## [{}] 1. a\n## [{}] 2. b\n# Stage 2: B\n## [{}] 3. c\n## [{}] 4. d\n# Stage 3: C\n## [{}] 5. e\n", marks[0], marks[1], marks[2], marks[3], marks[4]));
    let chats = |list: &'static [(u32, ChatState)]| move |id: u32| list.iter().find(|x| x.0 == id).map(|x| (format!("s{id}"), x.1));
    let ids = |acts: &[A]| -> Vec<u32> { acts.iter().flat_map(|a| match a { A::Start(h) => h.iter().map(|h| h.id).collect(), A::Continue(_) => vec![] }).collect() };
    let (h, now) = (3600e3, 1e12);
    let s = ADVANCE_SETTLE_MS;
    let hot = Some(Pause { pct: 93.0, weekly: false, until: Some(now + h) });

    // The pause itself.
    check("under 90% is no pause", pause(Some((89.9, Some(now + h))), Some((50.0, None))).is_none() && pause(None, None).is_none());
    check("5-hour at 90% pauses until its reset", pause(Some((90.0, Some(now + h))), Some((40.0, Some(now + 50.0 * h)))) == Some(Pause { pct: 90.0, weekly: false, until: Some(now + h) }));
    check("both high: the later reset counts", pause(Some((95.0, Some(now + h))), Some((91.0, Some(now + 50.0 * h)))) == Some(Pause { pct: 91.0, weekly: true, until: Some(now + 50.0 * h) }));
    check("unknown reset still pauses", pause(Some((99.0, None)), None) == Some(Pause { pct: 99.0, weekly: false, until: None }));

    // Auto-advance.
    let open = board(['x', '~', ' ', ' ', ' ']);
    let open_t = open.tasks(chats(&[(2, C::Busy)]));
    let done = board(['x', 'x', ' ', ' ', ' ']);
    let done_t = done.tasks(|_| None);
    let mut m = AutoMem::default();
    check("first look after a (re)start starts nothing", auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty());
    check("a stage still running starts nothing", auto_step(&mut AutoMem::default(), &open, &open_t, true, None, false, now).is_empty() && { let mut m = AutoMem::default(); auto_step(&mut m, &open, &open_t, true, None, false, now); auto_step(&mut m, &open, &open_t, true, None, false, now).is_empty() });
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("stage done -> waits for the board to settle first", auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty() && auto_step(&mut m, &done, &done_t, true, None, false, now + s - 1.0).is_empty());
    let a = auto_step(&mut m, &done, &done_t, true, None, false, now + s);
    check("stage done -> the next stage starts, every task of it", ids(&a) == [3, 4] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...and only once, though the tasks still read as ready", auto_step(&mut m, &done, &done_t, true, None, false, now + s).is_empty());
    // A chat that can't finish splits: the rest becomes a new stage right after its own, and its step is [x] in the same write.
    let split = parse("# Board: t
# Stage 1: A
## [x] 1. a
## [x] 2. b
Done: x. Left: y.
# Stage 2: Rest of 2
## [ ] 6. b rest
# Stage 3: B
## [ ] 3. c
## [ ] 4. d
");
    let split_t = split.tasks(|_| None);
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    auto_step(&mut m, &split, &split_t, true, None, false, now);
    let a = auto_step(&mut m, &split, &split_t, true, None, false, now + s);
    check("a split into a new stage auto-starts the rest, not the stage after it", split.errors.is_empty() && ids(&a) == [6] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...and only once", auto_step(&mut m, &split, &split_t, true, None, false, now + s).is_empty());
    // The same split written in two edits: [x] first (the board reads as stage B next), the rest stage a few seconds later.
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    let early = auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3);
    let mid = auto_step(&mut m, &split, &split_t, true, None, false, now + 8e3);
    let a = auto_step(&mut m, &split, &split_t, true, None, false, now + 8e3 + s);
    check("a split written in two edits still starts only the rest", early.is_empty() && mid.is_empty() && ids(&a) == [6]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, false, None, false, now);
    check("toggle off: nothing starts", auto_step(&mut m, &done, &done_t, false, None, false, now).is_empty() && auto_step(&mut m, &done, &done_t, true, None, false, now).is_empty());
    // Step 2 failed: stage 1 isn't done, so the board doesn't move.
    let failed_t = open.tasks(chats(&[(2, C::Failed)]));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("a failed task holds its stage", failed_t[&2].state == T::Failed && auto_step(&mut m, &open, &failed_t, true, None, false, now).is_empty());
    let check_t = open.tasks(chats(&[(2, C::Finished)]));
    check("a to-check task holds its stage", check_t[&2].state == T::Check && auto_step(&mut m, &open, &check_t, true, None, false, now).is_empty());
    // The next stage already has a problem task in it: leave it alone.
    let mixed = board(['x', 'x', '~', ' ', ' ']);
    let mixed_t = mixed.tasks(chats(&[(3, C::Failed)]));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    check("no advance into a stage with a failed task", auto_step(&mut m, &mixed, &mixed_t, true, None, false, now).is_empty());
    let bad = parse("# Stage 1: A\n## [x] 1. a\n# Stage 2: B\n## [ ] 2. b\n## [ ] 2. c\n");
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, None, false, now);
    m.hold(Held { id: 2, auto: false, mode: None, model: None, at: None });
    check("a board file with errors starts nothing", !bad.errors.is_empty() && auto_step(&mut m, &bad, &bad.tasks(|_| None), true, None, false, now).is_empty());

    // Needs: a step starts when what it needs is done, not when its whole stage before is.
    let nb = |marks: [char; 3]| parse(&format!("# Stage 1: A
## [{}] 1. a
## [{}] 2. b
# Stage 2: B
## [ ] 3. c
Needs: 1
## [ ] 4. d
## [{}] 5. e
Needs: none
", marks[0], marks[1], marks[2]));
    let (n0, n1) = (nb([' ', '~', ' ']), nb(['x', '~', ' ']));
    let (n0_t, n1_t) = (n0.tasks(chats(&[(2, C::Busy)])), n1.tasks(chats(&[(2, C::Busy)])));
    check("needs: only what has its needs done is ready", [1, 3, 4, 5].map(|i| n0_t[&i].state) == [T::Ready, T::Waiting, T::Waiting, T::Ready]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &n0, &n0_t, true, None, false, now);
    // User, 2026-12-21: having to press Resume / Run board "for no reason". Steps already ready when the board is first seen start too.
    check("needs: the steps ready from the start wait for the board to settle", auto_step(&mut m, &n0, &n0_t, true, None, false, now + s).is_empty());
    check("...then start, though nothing finished", ids(&auto_step(&mut m, &n0, &n0_t, true, None, false, now + 2.0 * s)) == [1, 5]);
    check("...once, though they still read as ready", auto_step(&mut m, &n0, &n0_t, true, None, false, now + 4.0 * s).is_empty());
    check("needs: step 1 done -> its dependant waits for the board to settle", auto_step(&mut m, &n1, &n1_t, true, None, false, now + 4.0 * s).is_empty());
    let a = auto_step(&mut m, &n1, &n1_t, true, None, false, now + 5.0 * s);
    check("...then starts alone while step 2 still runs, and not the step needing the whole stage", n1_t[&4].state == T::Waiting && ids(&a) == [3] && matches!(&a[0], A::Start(h) if h.iter().all(|h| h.auto)));
    check("...once", auto_step(&mut m, &n1, &n1_t, true, None, false, now + 6.0 * s).is_empty());
    {
        // A ready step whose start didn't take is tried once; switching the toggle off and on tries it again.
        let mut m = AutoMem::default();
        for k in 0..3 { auto_step(&mut m, &n0, &n0_t, true, None, false, now + k as f64 * s); }
        check("needs: a start that didn't take isn't repeated", (3..6).all(|k| auto_step(&mut m, &n0, &n0_t, true, None, false, now + k as f64 * s).is_empty()));
        auto_step(&mut m, &n0, &n0_t, false, None, false, now + 6.0 * s);
        auto_step(&mut m, &n0, &n0_t, true, None, false, now + 7.0 * s);
        check("...until the toggle goes off and on", ids(&auto_step(&mut m, &n0, &n0_t, true, None, false, now + 8.0 * s)) == [1, 5]);
        // A [ ] step whose chat stopped reads as ready, but its chat is the user's to look at: never a second chat by itself.
        let stopped_t = n0.tasks(chats(&[(1, C::Failed), (5, C::Finished)]));
        let mut m = AutoMem::default();
        check("needs: a ready step with a stopped chat isn't started again", stopped_t[&1].state == T::Ready && (0..4).all(|k| auto_step(&mut m, &n0, &stopped_t, true, None, false, now + k as f64 * s).is_empty()));
        // Ready steps behind a failed step of their stage start once it is sorted out (no edge needed).
        let hold = parse("# Stage 1: A\n## [~] 1. a\nFiles: a.rs\n## [ ] 2. b\nFiles: b.rs\n");
        let (bad_t, fixed_t) = (hold.tasks(chats(&[(1, C::Failed)])), hold.tasks(chats(&[(1, C::Busy)])));
        let mut m = AutoMem::default();
        check("needs: a ready step beside a failed one waits", (0..4).all(|k| auto_step(&mut m, &hold, &bad_t, true, None, false, now + k as f64 * s).is_empty()));
        auto_step(&mut m, &hold, &fixed_t, true, None, false, now + 4.0 * s);
        check("...and starts once the failed one is running again", ids(&auto_step(&mut m, &hold, &fixed_t, true, None, false, now + 5.0 * s)) == [2]);
    }
    let cyc = parse("# Stage 1: A
## [x] 1. a
## [ ] 2. b
Needs: 3
## [ ] 3. c
Needs: 2
");
    let mut m = AutoMem::default();
    m.hold(Held { id: 2, auto: false, mode: None, model: None, at: None });
    check("needs: a cycle starts nothing and is an error", !cyc.errors.is_empty() && auto_step(&mut m, &cyc, &cyc.tasks(|_| None), true, None, false, now).is_empty());

    // Not-before: a dated step waits for its day, then auto-advance starts it like any step whose needs just got done.
    {
        let raw = "# Stage 1: A\n## [x] 1. a\nFiles: none\n# Stage 2: Later\n## [ ] 2. b\nNeeds: 1\nNot-before: 2026-12-28\nFiles: none\n# Stage 3: C\n## [ ] 3. c\nFiles: src/c.rs\n";
        let b = parse(raw);
        let (eve, day) = (b.tasks_on(|_| None, 20261227), b.tasks_on(|_| None, 20261228));
        check("not-before: the dated step waits until its day, a later step that doesn't need it doesn't", b.errors.is_empty() && eve[&2].state == T::Waiting && eve[&3].state == T::Ready && day[&2].state == T::Ready);
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &eve, true, None, false, now);
        check("not-before: nothing starts the day before", auto_step(&mut m, &b, &eve, true, None, false, now + 2.0 * s).is_empty() && m.held.is_empty());
        check("not-before: on the day it waits for the board to settle", auto_step(&mut m, &b, &day, true, None, false, now + 3.0 * s).is_empty());
        check("...then starts by itself (with the undated step 3, ready all along)", ids(&auto_step(&mut m, &b, &day, true, None, false, now + 4.0 * s)) == [2, 3]);
        check("not-before: a date that can't be read is a board error and starts nothing", { let bad = parse("## [ ] 1. a\nNot-before: 2026-02-30\n"); !bad.errors.is_empty() && auto_step(&mut AutoMem::default(), &bad, &bad.tasks(|_| None), true, None, false, now).is_empty() });
    }

    // Files: a step with a list waits only on its Needs and on unfinished steps that share its files, not on the stages before it.
    let fb = |marks: [char; 3]| parse(&format!("# Stage 1: A
## [{}] 1. a
Files: src/ui.rs
## [ ] 2. b
Files: src/UI.rs, src/look.rs
## [{}] 3. c
Files: src/phone.rs
# Stage 2: B
## [{}] 4. d
Files: src/phone.*
## [ ] 5. e
Files: assets/
## [ ] 6. f
Files: `ui.rs` if needed
", marks[0], marks[1], marks[2]));
    let f0 = fb(['~', ' ', ' ']);
    let f0_t = f0.tasks(chats(&[(1, C::Busy)]));
    check("files: a started step holds its files, the earlier of two ready ones goes first, others start at once",
        f0.errors.is_empty() && [1, 2, 3, 4, 5, 6].map(|i| f0_t[&i].state) == [T::Running, T::Waiting, T::Ready, T::Waiting, T::Ready, T::Waiting]);
    check("files: a held step says what holds it", f0.waits_on(2, |y| y == 1) == "1: src/ui.rs" && f0.waits_on(4, |_| false) == "3: src/phone.rs" && f0.waits_on(6, |_| false) == "1, 2, 3, 4: src/phone.*, 5: assets");
    let f1 = fb(['x', ' ', ' ']);
    let f1_t = f1.tasks(|_| None);
    let mut m = AutoMem::default();
    auto_step(&mut m, &f0, &f0_t, true, None, false, now);
    auto_step(&mut m, &f0, &f0_t, true, None, false, now + s);
    check("files: the steps no one holds start", ids(&auto_step(&mut m, &f0, &f0_t, true, None, false, now + 2.0 * s)) == [3, 5]);
    auto_step(&mut m, &f1, &f1_t, true, None, false, now + 2.0 * s);
    let a = auto_step(&mut m, &f1, &f1_t, true, None, false, now + 3.0 * s);
    check("files: the holder done -> the held step starts by itself, alone", ids(&a) == [2]);
    let f2 = fb(['x', '~', ' ']);
    let f2_t = f2.tasks(chats(&[(3, C::Failed)]));
    check("files: a failed step still holds its files", f2_t[&3].state == T::Failed && f2_t[&4].state == T::Waiting);
    let f3 = fb(['x', 'x', ' ']);
    check("files: ...until it is done", f3.tasks(|_| None)[&4].state == T::Ready);

    // Auto-pause.
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    check("paused: the advance waits", auto_step(&mut m, &done, &done_t, true, hot, false, now + s).is_empty() && m.held.len() == 2);
    check("...and goes when the limit has reset", ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + h)) == [3, 4] && m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + s);
    check("\"Start now anyway\" releases it", ids(&auto_step(&mut m, &done, &done_t, true, hot, true, now + s)) == [3, 4]);
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: Some("auto".into()), model: None, at: None });
    m.hold(Held { id: 3, auto: false, mode: None, model: None, at: None });
    m.hold(Held { id: 5, auto: false, mode: None, model: None, at: None });
    check("a start clicked while paused waits", auto_step(&mut m, &done, &done_t, false, hot, false, now).is_empty() && m.held.len() == 2);
    let a = auto_step(&mut m, &done, &done_t, false, None, false, now + h);
    check("...then starts with the mode it was clicked with", ids(&a) == [3, 5] && matches!(&a[0], A::Start(h) if h[0].mode.as_deref() == Some("auto")));
    let mut m = AutoMem::default();
    auto_step(&mut m, &open, &open_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + s);
    check("(auto steps were held)", m.held.len() == 2);
    m.hold(Held { id: 5, auto: false, mode: None, model: None, at: None });
    auto_step(&mut m, &done, &done_t, false, hot, false, now);
    check("toggle switched off while waiting: only the clicked start is kept", m.held.iter().map(|h| h.id).collect::<Vec<_>>() == [5]);
    let started_t = done.tasks(chats(&[(3, C::Busy)]));
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: None, model: None, at: None });
    check("a waiting start is dropped once the task runs anyway", auto_step(&mut m, &done, &started_t, false, hot, false, now).is_empty() && m.held.is_empty());

    // Auto-continue.
    let lim = board(['x', 'x', '~', '~', ' ']);
    let lim_t = lim.tasks(chats(&[(3, C::LimitHit), (4, C::Failed)]));
    let mut m = AutoMem::default();
    check("limit stop: nothing while the limit is still full", lim_t[&3].state == T::Paused && auto_step(&mut m, &lim, &lim_t, false, hot, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...nor with \"Start now anyway\"", auto_step(&mut m, &lim, &lim_t, false, hot, true, now + 60e3).is_empty());
    check("...nor with it while no pause shows", auto_step(&mut m, &lim, &lim_t, false, None, true, now + 120e3).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...nor right at the reset", auto_step(&mut m, &lim, &lim_t, false, None, false, now + h + 1e3).is_empty());
    check("...nor while the weekly limit holds", auto_step(&mut m, &lim, &lim_t, false, Some(Pause { pct: 95.0, weekly: true, until: Some(now + 9.0 * h) }), false, now + 2.0 * h).is_empty());
    check("after the reset it continues, the failed one doesn't", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    check("...once", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 3.0 * h).is_empty() && m.resume_at().is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    check("a limit stop with no reset time showing waits for you", m.resume_at().is_empty() && auto_step(&mut m, &lim, &lim_t, false, None, false, now + 9.0 * h).is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now + 30e3);
    check("the reset time may show up a moment after the stop", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, None, false, now);
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now + 2.0 * h);
    check("...but not hours later", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 5.0 * h).is_empty());

    // The limits hold no starts (the backend's `pause` is always None): the reset comes from `stop_reset` alone.
    let (r5, r7) = (Some(now + h), Some(now + 50.0 * h));
    check("limit stop: the limit that is used up says when, not the other one at 90%+", stop_reset(Some((100.0, r5)), Some((93.0, r7))) == r5 && stop_reset(Some((91.0, r5)), Some((100.0, r7))) == r7);
    check("...both used up: the later one", stop_reset(Some((100.0, r5)), Some((101.0, r7))) == r7);
    check("...a 5-hour reading that lags a little still counts, a week that is only nearly full doesn't", stop_reset(Some((95.0, r5)), Some((97.0, r7))) == r5 && stop_reset(Some((3.0, r5)), Some((97.0, r7))).is_none());
    check("...nothing near full, no reading or no reset time: nothing to go by", stop_reset(Some((40.0, r5)), Some((50.0, r7))).is_none() && stop_reset(None, None).is_none() && stop_reset(Some((100.0, None)), None).is_none());
    let mut m = AutoMem::default();
    m.stop_reset = stop_reset(Some((100.0, r5)), Some((93.0, r7)));
    check("limit stop with no pause: waits for the reset", auto_step(&mut m, &lim, &lim_t, false, None, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    m.stop_reset = stop_reset(None, Some((93.0, r7))); // the 5-hour window has reset, the week still reads 93%
    check("...then continues, though the week is at 93%", auto_step(&mut m, &lim, &lim_t, false, None, false, now + h + 1e3).is_empty() && auto_step(&mut m, &lim, &lim_t, false, None, false, now + h + RESUME_GRACE_MS) == [A::Continue(3)]);
    check("...once", auto_step(&mut m, &lim, &lim_t, false, None, false, now + 3.0 * h).is_empty());
    let mut m = AutoMem::default();
    m.stop_reset = r5;
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    check("a used-up limit with no pause holds no start back", auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3).is_empty() && ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3 + s)) == [3, 4]);

    // Dashboard restart. Chats run in hosts that outlive it and are reattached before the first look,
    // so only a chat whose host is really gone reads as finished.
    let dead_t = lim.tasks(chats(&[(3, C::Finished), (4, C::Finished)]));
    check("restart: a task whose host is gone shows as to check", dead_t[&3].state == T::Check && dead_t[&4].state == T::Check);
    let mut m = AutoMem::default();
    check("restart: nothing is started or continued", auto_step(&mut m, &lim, &dead_t, true, None, false, now).is_empty() && auto_step(&mut m, &lim, &dead_t, true, None, false, now + 9.0 * h).is_empty());
    let kept_t = lim.tasks(chats(&[(3, C::Busy), (4, C::NeedsYou)]));
    let mut m = AutoMem::default();
    check("restart: a reattached chat keeps its task running / needing you", kept_t[&3].state == T::Running && kept_t[&4].state == T::NeedsYou);
    check("...and nothing starts beside it", auto_step(&mut m, &lim, &kept_t, true, None, false, now).is_empty() && auto_step(&mut m, &lim, &kept_t, true, None, false, now + h).is_empty());
    let mut m = AutoMem::default();
    check("restart: a reattached limit-stopped chat waits for the reset showing now", auto_step(&mut m, &lim, &lim_t, true, hot, false, now).is_empty() && m.resume_at().get(&3) == Some(&(now + h)));
    check("...then continues in its live host", auto_step(&mut m, &lim, &lim_t, true, None, false, now + 2.0 * h) == [A::Continue(3)]);

    // The limit queue: a 5-hour pause queues what is ready for the reset, and the queue survives a restart.
    let at = now + h;
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    check("limit queue: a pause that is already on at the first look queues nothing", { let mut f = AutoMem::default(); auto_step(&mut f, &done, &done_t, true, hot, false, now); auto_step(&mut f, &done, &done_t, true, hot, false, now + 1e3); f.held.is_empty() });
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    check("limit queue: a 5-hour pause queues the ready steps for the reset", m.held.iter().map(|x| (x.id, x.at, x.auto)).collect::<Vec<_>>() == [(3, Some(at), true), (4, Some(at), true)]);
    check("...they wait for the reset, though no pause shows (a restart, stale meters)", auto_step(&mut m, &done, &done_t, true, None, false, now + h - 1.0).is_empty() && m.held.len() == 2);
    let (sh, sr) = m.saved_queue();
    let mut m2 = AutoMem::default();
    m2.restore_queue(sh, sr);
    check("...a restart keeps the queue: nothing early, both on time", auto_step(&mut m2, &done, &done_t, true, None, false, now + h - 1.0).is_empty() && ids(&auto_step(&mut m2, &done, &done_t, true, None, false, now + h)) == [3, 4]);
    check("...then they start", ids(&auto_step(&mut m, &done, &done_t, true, None, false, at)) == [3, 4] && m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    check("limit queue: \"Start now anyway\" releases it", ids(&auto_step(&mut m, &done, &done_t, true, hot, true, now + 2e3)) == [3, 4]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, hot, false, now + 1e3);
    let skip = override_until(None, &m.held, now + 2e3);
    check("limit queue: \"Start now anyway\" with no pause showing (a restart, stale meters) skips the reset the starts wait for", skip == Some(at) && ids(&auto_step(&mut m, &done, &done_t, true, None, skip.is_some_and(|t| now + 2e3 < t), now + 2e3)) == [3, 4]);
    check("...a pause that shows is skipped until its reset, or for 5 hours when that isn't known", override_until(hot, &m.held, now) == Some(now + h) && override_until(Some(Pause { pct: 99.0, weekly: false, until: None }), &[], now) == Some(now + 5.0 * h));
    let free = [Held { id: 3, auto: true, mode: None, model: None, at: None }, Held { id: 4, auto: true, mode: None, model: None, at: Some(now - 1.0) }];
    check("...and with nothing waiting on a limit there is nothing to skip", override_until(None, &free, now).is_none() && override_until(None, &[], now).is_none());
    let wk = Some(Pause { pct: 95.0, weekly: true, until: Some(now + 50.0 * h) });
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, true, None, false, now);
    auto_step(&mut m, &done, &done_t, true, wk, false, now + 1e3);
    check("limit queue: the weekly limit queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &done, &done_t, false, None, false, now);
    auto_step(&mut m, &done, &done_t, false, hot, false, now + 1e3);
    check("limit queue: auto-advance off queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    auto_step(&mut m, &mixed, &mixed_t, true, None, false, now);
    auto_step(&mut m, &mixed, &mixed_t, true, hot, false, now + 1e3);
    check("limit queue: a stage with a failed task queues nothing", m.held.is_empty());
    let mut m = AutoMem::default();
    m.hold(Held { id: 3, auto: false, mode: Some("auto".into()), model: None, at: queue_time(hot) });
    check("limit queue: a start clicked during the pause waits for the reset too", auto_step(&mut m, &done, &done_t, false, None, false, now + h - 1.0).is_empty() && ids(&auto_step(&mut m, &done, &done_t, false, None, false, now + h)) == [3]);
    let mut m = AutoMem::default();
    auto_step(&mut m, &lim, &lim_t, false, hot, false, now);
    let (sh, sr) = m.saved_queue();
    let mut m2 = AutoMem::default();
    m2.restore_queue(sh, sr);
    check("limit queue: a restart keeps the continue time of a limit-stopped chat", m2.resume_at().get(&3) == Some(&(now + h)) && auto_step(&mut m2, &lim, &lim_t, false, None, false, now + 2.0 * h) == [A::Continue(3)]);
    check("...but not one that was already sent", { let mut m = AutoMem::default(); auto_step(&mut m, &lim, &lim_t, false, hot, false, now); auto_step(&mut m, &lim, &lim_t, false, None, false, now + 2.0 * h); m.saved_queue().1.is_empty() });

    // The gate: a step's check when its chat finishes.
    {
        use crate::gate::{Action as G, CheckResult, End, Outcome};
        let gb = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\n\n## [ ] 2. b\nFiles: src/b.rs\n\n# Stage 2: B\n## [ ] 3. c\nNeeds: 1\nFiles: src/c.rs\n");
        let gb_done = parse(&gb.raw.replace("[~] 1.", "[x] 1."));
        let gb_none = parse(&gb.raw.replace("Check: cargo test", "Check: none"));
        let one = |c: ChatState| std::collections::HashMap::from([(1u32, c)]);
        let (g, files) = (GATE_SETTLE_MS, vec!["src/a.rs".to_string()]);
        let ctx = || GateCtx { effort: Some("medium"), model: Some("sonnet"), files: Some(&files), command: "cargo test" };
        let bad = |f: &[&str]| CheckResult { outcome: Outcome::Exited(101), tail: "boom".into(), files: f.iter().map(|s| s.to_string()).collect() };
        let ok_r = CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] };
        let ok_r2 = || CheckResult { outcome: Outcome::Exited(0), tail: String::new(), files: vec![] };
        let run = || vec![GateAct::Check { id: 1, command: "cargo test".into() }];
        check("gate: the board's Check: line is the step's check", gb.check_for(1) == Some("cargo test") && gb_none.check_for(1).is_none());

        let mut m = AutoMem::default();
        check("gate: a chat already finished at a restart isn't checked", gate_look(&mut m, &gb, &one(C::Finished), true, now).is_empty() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 9.0 * h).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        check("gate: a finished chat has to look finished a moment", gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3).is_empty() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3 + g - 1.0).is_empty());
        check("...then its check runs, once", gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3 + g) == run() && gate_look(&mut m, &gb, &one(C::Finished), true, now + 2e3 + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::Finished), true, now + 1e3);
        gate_look(&mut m, &gb, &one(C::Busy), true, now + 2e3);
        check("gate: a chat that went on working starts the wait again", gate_look(&mut m, &gb, &one(C::Finished), true, now + 3e3 + g - 1.0).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_none, &one(C::Finished), true, now);
        check("gate: `Check: none` runs nothing", gate_look(&mut m, &gb_none, &one(C::Finished), true, now + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_done, &one(C::Finished), true, now);
        check("gate: a step its chat marked [x] is checked too", gate_look(&mut m, &gb_done, &one(C::Finished), true, now + g) == run());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::LimitHit), true, now + g);
        check("gate: a limit stop isn't a finish (the chat is continued later)", gate_look(&mut m, &gb, &one(C::LimitHit), true, now + 2.0 * g).is_empty() && { gate_look(&mut m, &gb, &one(C::Busy), true, now + 3.0 * g); gate_look(&mut m, &gb, &one(C::Finished), true, now + 4.0 * g); gate_look(&mut m, &gb, &one(C::Finished), true, now + 5.0 * g) == run() });

        // pass -> done
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        check("gate: a pass marks the step done", m.gates[&1].phase == CheckPhase::Running && m.gate_decide(1, End::Finished, Some(ok_r.clone()), &ctx(), now) == G::Done && m.gates[&1].phase == CheckPhase::Passed);
        m.gate_begin(1, &ctx(), now + h);
        check("...and a later run of the same step starts over", m.gates[&1].phase == CheckPhase::Running && m.gates[&1].attempt.fixes == 0 && m.gates[&1].result.is_none());

        // fail -> fix twice, then one rung up, ... then pause
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        let fix = |m: &mut AutoMem| matches!(m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now), G::Fix { .. });
        check("gate: a failing check sends the output to the same chat, twice", fix(&mut m) && m.gates[&1].phase == CheckPhase::Fixing && m.gates[&1].attempt.fixes == 1 && fix(&mut m) && m.gates[&1].attempt.fixes == 2);
        let a = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now);
        check("...then the step is retried one effort up", a == G::Retry { effort: "high".into(), model: Some("sonnet".into()) } && m.gates[&1].phase == CheckPhase::Retrying && m.gates[&1].retries == 1 && m.gates[&1].attempt.fixes == 0 && m.gates[&1].attempt.effort.as_deref() == Some("high"));
        check("...and the tail of the failure is kept", m.gates[&1].result.as_ref().is_some_and(|r| r.tail == "boom" && r.code() == Some(101)));
        let (mut seen, mut last) = (vec![], G::Done);
        for _ in 0..12 { last = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now); if let G::Retry { effort, model } = &last { seen.push((effort.clone(), model.clone())); } if matches!(last, G::Pause { .. }) { break; } }
        check("...up to xhigh, then Opus, then it pauses for you", seen == [("xhigh".to_string(), Some("sonnet".to_string())), ("xhigh".to_string(), Some("opus".to_string()))] && matches!(&last, G::Pause { .. }) && matches!(m.gates[&1].phase, CheckPhase::Paused(_)));
        let mut m2 = AutoMem::default();
        m2.gates = m.gates.clone();
        gate_look(&mut m2, &gb, &one(C::Busy), true, now);
        check("gate: working on a paused step again gives it fix rounds again", m2.gates[&1].phase == CheckPhase::Fixing && m2.gates[&1].attempt.fixes == 0);

        // a sibling chat may have broken the check
        let mut m = AutoMem::default();
        m.siblings_busy = true;
        m.gate_begin(1, &ctx(), now);
        check("gate: a failure in files that aren't the step's waits for the other chats", m.gate_decide(1, End::Finished, Some(bad(&["src/other.rs"])), &ctx(), now) == G::WaitForSiblings && m.gates[&1].phase == CheckPhase::Waiting && m.gates[&1].attempt.fixes == 0);
        check("...nothing runs while they work, and the board doesn't advance", gate_look(&mut m, &gb, &Default::default(), true, now + 9.0 * h).is_empty());
        m.siblings_busy = false;
        check("...the check runs again when they are done", gate_look(&mut m, &gb, &Default::default(), true, now + 9.0 * h) == run());
        m.gate_begin(1, &ctx(), now + 9.0 * h);
        check("...and then it is the step's", matches!(m.gate_decide(1, End::Finished, Some(bad(&["src/other.rs"])), &ctx(), now), G::Fix { .. }));

        // stopped early
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), true, now);
        gate_look(&mut m, &gb, &one(C::Failed), true, now);
        check("gate: a chat that stopped early is retried one level up", gate_look(&mut m, &gb, &one(C::Failed), true, now + g) == [GateAct::Stopped(1)]
            && m.gate_decide(1, End::StoppedEarly, None, &ctx(), now) == G::Retry { effort: "high".into(), model: Some("sonnet".into()) });
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb, &one(C::Busy), false, now);
        gate_look(&mut m, &gb, &one(C::Failed), false, now);
        check("...only with auto-advance on", gate_look(&mut m, &gb, &one(C::Failed), false, now + g).is_empty());
        let mut m = AutoMem::default();
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now);
        gate_look(&mut m, &gb_done, &one(C::Failed), true, now);
        check("...and not once the step is marked done", gate_look(&mut m, &gb_done, &one(C::Failed), true, now + g).is_empty());
        let top = GateCtx { effort: Some("xhigh"), model: Some("opus"), files: None, command: "cargo test" };
        check("...at the top it pauses the step", matches!(AutoMem::default().gate_decide(1, End::StoppedEarly, None, &top, now), G::Pause { .. }));
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        check("gate: a check that can't start pauses the step", matches!(m.gate_decide(1, End::Finished, Some(CheckResult { outcome: Outcome::NotStarted("no shell".into()), tail: String::new(), files: vec![] }), &ctx(), now), G::Pause { .. }));
        check("gate: a step that left the board loses its gate", { let mut m = AutoMem::default(); m.gate_begin(9, &ctx(), now); gate_look(&mut m, &gb, &Default::default(), true, now); m.gates.is_empty() });

        // the board waits for a check that is still running
        let mut m = AutoMem::default();
        auto_step(&mut m, &open, &open_t, true, None, false, now);
        m.gate_begin(2, &ctx(), now);
        auto_step(&mut m, &done, &done_t, true, None, false, now + s);
        check("gate: the next stage doesn't start while a check runs", auto_step(&mut m, &done, &done_t, true, None, false, now + 3.0 * s).is_empty());
        m.gate_decide(2, End::Finished, Some(ok_r), &ctx(), now + 3.0 * s);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 3.0 * s);
        check("...it starts once the check passed", ids(&auto_step(&mut m, &done, &done_t, true, None, false, now + 4.0 * s)) == [3, 4]);
        // a step its chat marked [x] whose check then fails: the stage after it must not start in between
        let mut m = AutoMem::default();
        auto_step(&mut m, &open, &open_t, true, None, false, now);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 1e3);
        m.gate_begin(2, &ctx(), now + 2e3);
        auto_step(&mut m, &done, &done_t, true, None, false, now + 3e3);
        m.gate_decide(2, End::Finished, Some(bad(&["src/a.rs"])), &ctx(), now + s + 5e3);
        check("gate: a failed check of a self-marked step doesn't let the next stage start", auto_step(&mut m, &done, &done_t, true, None, false, now + s + 6e3).is_empty());
        // a passed step whose chat is asked something later isn't checked again
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        m.gate_decide(1, End::Finished, Some(ok_r2()), &ctx(), now);
        gate_look(&mut m, &gb_done, &one(C::Busy), true, now + h);
        gate_look(&mut m, &gb_done, &one(C::Finished), true, now + h);
        check("gate: a passed, done step isn't checked again after a follow-up", gate_look(&mut m, &gb_done, &one(C::Finished), true, now + h + g).is_empty());
        check("gate: a fresh start drops the gate", { m.gate_reset(1); m.gates.is_empty() });
        // a worktree step with no check still goes through the gate (it passes at once; the merge follows)
        let wb = parse("# Board: t\n\n# Stage 1: A\n## [~] 1. a\nWorktree: yes\nFiles: src/a.rs\n\n## [~] 2. b\nFiles: src/b.rs\n");
        let two = |c: ChatState| std::collections::HashMap::from([(1u32, c), (2u32, c)]);
        let mut m = AutoMem::default();
        gate_look(&mut m, &wb, &two(C::Busy), true, now);
        gate_look(&mut m, &wb, &two(C::Finished), true, now + 1e3);
        check("gate: a worktree step with no check is gated with an empty command, a plain one isn't", wb.steps[0].worktree && gate_look(&mut m, &wb, &two(C::Finished), true, now + 1e3 + g) == vec![GateAct::Check { id: 1, command: String::new() }]);

        // The reviewer: with it on, every finished step is gated, and its word decides after the check.
        use crate::gate::{Verdict as V, REVIEW_SAYS};
        let mut m = AutoMem::default();
        gate_look_j(&mut m, &wb, &two(C::Busy), true, true, now);
        gate_look_j(&mut m, &wb, &two(C::Finished), true, true, now + 1e3);
        check("reviewer: a plain step with no check is gated too (empty command)", gate_look_j(&mut m, &wb, &two(C::Finished), true, true, now + 1e3 + g) == vec![GateAct::Check { id: 1, command: String::new() }, GateAct::Check { id: 2, command: String::new() }]);
        let nctx = || GateCtx { effort: Some("medium"), model: None, files: Some(&files), command: "" };
        // A follow-up in the chat of a step that was already [x] (no gate left: finished before a restart, or ticked off by hand).
        let wb_done = parse(&wb.raw.replace("[~] 2.", "[x] 2."));
        let mut m = AutoMem::default();
        gate_look_j(&mut m, &wb_done, &two(C::Busy), true, true, now);
        gate_look_j(&mut m, &wb_done, &two(C::Finished), true, true, now + 1e3);
        check("reviewer: a follow-up in a finished step's chat isn't reviewed", gate_look_j(&mut m, &wb_done, &two(C::Finished), true, true, now + 1e3 + g) == vec![GateAct::Check { id: 1, command: String::new() }] && m.follow_up(2) && !m.follow_up(1));
        let mut m = AutoMem::default();
        gate_look_j(&mut m, &wb, &two(C::Busy), true, true, now);
        gate_look_j(&mut m, &wb_done, &two(C::Busy), true, true, now + 1e3);
        gate_look_j(&mut m, &wb_done, &two(C::Finished), true, true, now + 2e3);
        check("...but a step its chat ticked off during the turn is", !m.follow_up(2) && gate_look_j(&mut m, &wb_done, &two(C::Finished), true, true, now + 2e3 + g).contains(&GateAct::Check { id: 2, command: String::new() }));
        let mut m = AutoMem::default();
        gate_look_j(&mut m, &gb_done, &one(C::Busy), true, true, now);
        gate_look_j(&mut m, &gb_done, &one(C::Finished), true, true, now);
        check("...and a done step's own check still runs after a follow-up, marked as one", gate_look_j(&mut m, &gb_done, &one(C::Finished), true, true, now + g) == run() && m.follow_up(1));
        let mut m = AutoMem::default();
        m.gate_begin(2, &nctx(), now);
        check("reviewer: only a running gate moves on to the review", m.gate_reviewing(2, now) && m.gates[&2].phase == CheckPhase::Reviewing && !m.gate_reviewing(2, now) && !m.gate_reviewing(7, now));
        gate_look_j(&mut m, &wb, &two(C::Busy), true, true, now);
        gate_look_j(&mut m, &wb, &two(C::Finished), true, true, now + 1e3);
        check("...and a step being reviewed isn't gated a second time", gate_look_j(&mut m, &wb, &two(C::Finished), true, true, now + 1e3 + g) == vec![GateAct::Check { id: 1, command: String::new() }]);
        check("reviewer: \"review\" pauses the step with its reason", m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&V::Review("the tests were skipped".into())), None, &nctx(), now) == G::Pause { reason: format!("{REVIEW_SAYS}the tests were skipped") }
            && m.gates[&2].phase == CheckPhase::Paused(format!("{REVIEW_SAYS}the tests were skipped")) && m.gates[&2].attempt.fixes == 0 && m.gates[&2].retries == 0);
        m.gate_begin(2, &nctx(), now + h);
        let doubt = V::Doubt("never says what was done".into());
        check("reviewer: a doubt goes to the step's chat first, using no fix round", matches!(m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&doubt), None, &nctx(), now + h), G::Ask { .. })
            && m.gates[&2].phase == CheckPhase::Fixing && (m.gates[&2].attempt.asks, m.gates[&2].attempt.fixes, m.gates[&2].retries) == (1, 0, 0));
        m.gate_begin(2, &nctx(), now + h);
        check("...and only one that is still there after the chat's answer waits for the user", m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&doubt), None, &nctx(), now + h) == G::Pause { reason: format!("{REVIEW_SAYS}never says what was done") }
            && matches!(m.gates[&2].phase, CheckPhase::Paused(_)));
        m.gate_begin(2, &nctx(), now + h);
        check("reviewer: \"done\" marks the step done", m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&V::Done), None, &nctx(), now + h) == G::Done && m.gates[&2].phase == CheckPhase::Passed);
        m.gate_begin(2, &nctx(), now + 2.0 * h);
        check("reviewer: one that can't be asked never marks a step done", matches!(m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&V::Unavailable("this month's API spend cap is reached".into())), None, &nctx(), now + 2.0 * h), G::Pause { .. }));
        m.gate_begin(1, &ctx(), now);
        check("reviewer: a failing check goes back to the chat first, whatever the reviewer would say", matches!(m.gate_decide_v(1, End::Finished, Some(bad(&["src/a.rs"])), Some(&V::Done), None, &ctx(), now), G::Fix { .. }));
        // A stage that just finished is reported once (for its wrap-up), not on the first look and not while a review is under way.
        let sb = |a: &str, b2: &str| parse(&format!("# Board: t\n\n# Stage 1: A\n## [{a}] 1. a\nFiles: src/a.rs\n\n## [{b2}] 2. b\nFiles: src/b.rs\n\n# Stage 2: B\n## [ ] 3. c\nFiles: src/c.rs\n"));
        let mut m = AutoMem::default();
        check("wrap-up: the first look only records the board", m.newly_done(&sb("x", "x")).is_empty() && m.newly_done(&sb("x", "x")).is_empty() && stage_key(&sb("x", "x"), 0) == "1-2");
        let mut m = AutoMem::default();
        m.newly_done(&sb("x", "~"));
        m.gate_begin(2, &nctx(), now);
        m.gate_reviewing(2, now);
        check("wrap-up: a stage isn't finished while one of its steps is being reviewed", m.newly_done(&sb("x", "x")).is_empty());
        m.gate_decide_v(2, End::Finished, Some(ok_r2()), Some(&V::Done), None, &nctx(), now);
        check("...then it is reported, once", m.newly_done(&sb("x", "x")) == [0] && m.newly_done(&sb("x", "x")).is_empty());
        check("...and again when a step was reopened and finished again", m.newly_done(&sb("x", "~")).is_empty() && m.newly_done(&sb("x", "x")) == [0]);

        let ob = |a: &str| parse(&format!("# Board: t\n\n# Stage 1: A\n## [{a}] 1. a\nFiles: src/a.rs\n\n# Stage 2: B\n## [ ] 2. b\nFiles: src/b.rs\n"));
        let mut m = AutoMem::default();
        m.newly_done(&ob("~"));
        check("wrap-up: a stage of one step gets none", m.newly_done(&ob("x")).is_empty());

        // Triage of a failed check: a flaky failure runs again once, then waits for the user; the re-run uses no fix round.
        use crate::gate::Triage as Tr;
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        let fl = Tr::Flaky("the registry timed out".into());
        check("triage: a flaky failure runs the check again without a fix round", m.gate_decide_v(1, End::Finished, Some(bad(&["src/a.rs"])), None, Some(&fl), &ctx(), now) == G::Recheck && m.gates[&1].phase == CheckPhase::Running && (m.gates[&1].attempt.fixes, m.gates[&1].attempt.reruns) == (0, 1));
        check("...once: then the step waits for the user", matches!(m.gate_decide_v(1, End::Finished, Some(bad(&["src/a.rs"])), None, Some(&fl), &ctx(), now), G::Pause { .. }) && matches!(m.gates[&1].phase, CheckPhase::Paused(_)));
        let mut m = AutoMem::default();
        m.gate_begin(1, &ctx(), now);
        check("triage: \"other chat's breakage\" with nobody else working goes to the step's chat (no endless wait)", matches!(m.gate_decide_v(1, End::Finished, Some(bad(&["src/zz.rs"])), None, Some(&Tr::Other("zz.rs is step 2's".into())), &ctx(), now), G::Fix { .. }));
        m.siblings_busy = true;
        check("...and waits while another chat works, even when the output names the step's own file", m.gate_decide_v(1, End::Finished, Some(bad(&["src/a.rs"])), None, Some(&Tr::Other("zz.rs is step 2's".into())), &ctx(), now) == G::WaitForSiblings);
        check("triage: \"the step's own\" isn't held back by the file-name rule", matches!(m.gate_decide_v(1, End::Finished, Some(bad(&["src/zz.rs"])), None, Some(&Tr::Mine), &ctx(), now), G::Fix { .. }));
        // While the reviewer reads a step its chat already ticked off, the stage after it doesn't start.
        let rb = parse("# Board: t\n\n# Stage 1: A\n## [x] 1. a\nFiles: src/a.rs\n\n# Stage 2: B\n## [ ] 2. b\nFiles: src/b.rs\n");
        let rt = |s1: T, s2: T| std::collections::HashMap::from([(1u32, Task { state: s1, session: Some("s1".into()) }), (2u32, Task { state: s2, session: None })]);
        let mut m = AutoMem::default();
        auto_step(&mut m, &parse(&rb.raw.replace("[x] 1.", "[~] 1.")), &rt(T::Running, T::Waiting), true, None, false, now);
        m.gate_begin(1, &nctx(), now);
        m.gate_reviewing(1, now);
        check("reviewer: nothing after a step starts while it is being reviewed", auto_step(&mut m, &rb, &rt(T::Done, T::Ready), true, None, false, now + 1e3).is_empty() && auto_step(&mut m, &rb, &rt(T::Done, T::Ready), true, None, false, now + 1e3 + 2.0 * ADVANCE_SETTLE_MS).is_empty());
        m.gate_decide_v(1, End::Finished, Some(ok_r2()), Some(&V::Done), None, &nctx(), now + 2e3 + 2.0 * ADVANCE_SETTLE_MS);
        let t0 = now + 3e3 + 2.0 * ADVANCE_SETTLE_MS;
        check("...and it starts once the reviewer said done (after the settle time)", auto_step(&mut m, &rb, &rt(T::Done, T::Ready), true, None, false, t0).is_empty() && matches!(auto_step(&mut m, &rb, &rt(T::Done, T::Ready), true, None, false, t0 + ADVANCE_SETTLE_MS).as_slice(), [A::Start(v)] if v.len() == 1 && v[0].id == 2));

        // `Checks: shared`: the checks of finished steps take turns, and one run stands for every step waiting with the same command.
        // Driven the way the backend's tick does it (`board_auto_tick`): look, queue what the look returns, then the next run.
        use crate::gate::Covered;
        use CheckPhase as P;
        type Chats = std::collections::HashMap<u32, ChatState>;
        fn sctx(b: &Board, id: u32) -> GateCtx<'_> { GateCtx { effort: None, model: None, files: b.step(id).and_then(|s| s.files.as_deref()), command: b.check_for(id).unwrap_or("") } }
        // One tick: the run that starts now (shared board), and the steps whose own check starts now (any other board).
        fn tick(m: &mut AutoMem, b: &Board, chats: &Chats, now: f64) -> (Option<Run>, Vec<u32>) {
            m.siblings_busy = chats.values().any(|c| matches!(c, ChatState::Busy));
            let mut begun = vec![];
            let mut looks = m.restarted_again(b, chats, false, now);
            looks.extend(gate_look_j(m, b, chats, true, false, now));
            for act in looks {
                let GateAct::Check { id, command } = act else { continue };
                let ctx = sctx(b, id);
                if b.shared_checks && !command.trim().is_empty() { m.shared_ask(id, &ctx, chats, now); }
                else if m.solo_ask(id, &ctx, now) { begun.push(id); }
            }
            m.drop_reset(b);
            if !b.shared_checks { begun.extend(m.next_solo(b, chats, now).map(|x| x.0)); return (None, begun); }
            m.requeue_restarted(|id| b.check_for(id).is_some() && b.step(id).is_some_and(|s| s.status != Status::Todo), chats, now);
            let limit = crate::gate::limit(b.check_timeout, crate::gate::usual(&m.pass_secs)).as_secs() as u32;
            (m.next_run_when_clear(b, chats, limit, now), begun)
        }
        // The chats of steps 1 and 2 work, then finish together: what the tick after the settle time starts.
        fn both_finish(mut m: AutoMem, b: &Board, now: f64) -> (AutoMem, Option<Run>, Vec<u32>) {
            let two = |c: ChatState| Chats::from([(1u32, c), (2u32, c)]);
            auto_step(&mut m, b, &b.tasks(|_| None), true, None, false, now);
            tick(&mut m, b, &two(ChatState::Busy), now);
            tick(&mut m, b, &two(ChatState::Finished), now + 1e3);
            let (run, begun) = tick(&mut m, b, &two(ChatState::Finished), now + 1e3 + GATE_SETTLE_MS);
            (m, run, begun)
        }
        fn got(r: Option<Run>) -> Run { r.unwrap_or(Run { seq: 0, steps: vec![], command: String::new(), started: 0.0, limit_secs: 0, cancel: Default::default(), over: false, warned: false, late: Default::default() }) }
        let st = |l: &[(u32, ChatState)]| l.iter().copied().collect::<Chats>();
        let ph = |m: &AutoMem, id: u32| m.gates.get(&id).map(|g| g.phase.clone());
        let run_ids = |r: &Run| r.steps.iter().map(|x| x.0).collect::<Vec<u32>>();
        let sh = parse("# Board: t\nChecks: shared\nCheck-timeout: 25m\nCheck: cargo test\n\n# Stage 1: A\n## [~] 1. a\nFiles: src/a.rs\n\n## [~] 2. b\nFiles: src/b.rs\n\n## [~] 3. c\nFiles: src/c.rs\n\n# Stage 2: B\n## [ ] 4. d\nNeeds: 2\nFiles: src/d.rs\n");
        let sh_ticked = parse(&sh.raw.replace("[~] 1.", "[x] 1.").replace("[~] 2.", "[x] 2."));
        let sh_free = parse(&sh.raw.replace("Check-timeout: 25m\n", ""));
        let plain = parse(&sh.raw.replace("Checks: shared\n", ""));
        let cov = |r: &Run| r.steps.iter().map(|(id, at)| Covered { id: *id, files: sh.step(*id).and_then(|s| s.files.as_deref()), touched: &[], at: *at }).collect::<Vec<_>>();
        let pass = |m: &mut AutoMem, b: &Board, id: u32, at: f64| m.gate_decide_v(id, End::Finished, Some(ok_r2()), Some(&V::Done), None, &sctx(b, id), at);

        // 1. the board's lines
        check("shared: `Checks: shared` and `Check-timeout: 25m` in the board's notes are read", sh.errors.is_empty() && sh.shared_checks && sh.check_timeout == Some(25 * 60) && sh.check_for(2) == Some("cargo test"));
        let in_step = parse("# Board: t\nCheck: cargo test\n\n# Stage 1: A\n## [ ] 1. a\nChecks: shared\nCheck-timeout: 5m\n");
        check("...and are ignored inside a step", in_step.steps.len() == 1 && !in_step.shared_checks && in_step.check_timeout.is_none());
        let capped = |l: &str| parse(&format!("# Board: t\n{l}\n\n# Stage 1: A\n## [ ] 1. a\nFiles: src/a.rs\n")).context_cap;
        check("context: `Context-cap: 200k` / `off` in the notes are read, no line = the default (None), in a step it is ignored",
            capped("Context-cap: 200k") == Some(200_000) && capped("Context-cap: off") == Some(0) && capped("") == None && in_step.context_cap.is_none() && parse("# Board: t\n\n## [ ] 1. a\nContext-cap: 80k\n").context_cap.is_none());
        check("...a board without the lines has neither, and each line stands by itself",!gb.shared_checks && gb.check_timeout.is_none() && !plain.shared_checks && plain.check_timeout == Some(25 * 60) && sh_free.shared_checks && sh_free.check_timeout.is_none());

        // 2. three chats finish: one run at a time
        let all = |a: ChatState, b: ChatState, c: ChatState| st(&[(1, a), (2, b), (3, c)]);
        let mut m = AutoMem::default();
        let quiet = tick(&mut m, &sh, &all(C::Busy, C::Busy, C::Busy), now).0.is_none() && tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Busy), now + 1e3).0.is_none() && m.gates.is_empty();
        check("shared: nothing is queued or run before the chats have looked finished a moment", quiet);
        let r1 = got(tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Busy), now + 1e3 + g).0);
        check("shared: two steps that finished with the same command get one run that stands for both", run_ids(&r1) == [1, 2] && r1.command == "cargo test" && [1, 2].iter().all(|id| ph(&m, *id) == Some(P::Running)) && m.run.as_ref().is_some_and(|r| r.seq == r1.seq));
        check("...which may run as long as the board's Check-timeout: line says", r1.limit_secs == 25 * 60 && r1.started == now + 1e3 + g);
        check("...and a second look while it is under way starts no other run", tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), now + 2e3 + g).0.is_none() && m.run.as_ref().is_some_and(|r| r.seq == r1.seq));
        let late3 = tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), now + 2e3 + 2.0 * g).0;
        check("shared: a step that finishes meanwhile waits in the queue for the next run", late3.is_none() && ph(&m, 3) == Some(P::Queued) && [1, 2].iter().all(|id| ph(&m, *id) == Some(P::Running)) && m.run.as_ref().is_some_and(|r| run_ids(r) == [1, 2]));

        // 3. the run passes
        m.run_end(r1.seq + 7, None);
        check("shared: only the run that holds the slot can free it", m.run.is_some());
        m.run_end(r1.seq, Some(480));
        check("shared: the end of a run frees the slot and keeps how long a passing run took", m.run.is_none() && m.pass_secs == [480]);
        let t3 = now + 500e3;
        check("shared: a passing run marks every step it stood for done, each through the gate", m.gate_decide(1, End::Finished, Some(ok_r2()), &sctx(&sh, 1), t3) == G::Done && pass(&mut m, &sh, 2, t3) == G::Done && ph(&m, 1) == Some(P::Passed) && ph(&m, 2) == Some(P::Passed) && ph(&m, 3) == Some(P::Queued));
        let r2 = got(tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), t3 + 1e3).0);
        check("...then the next run starts, for the step that waited", run_ids(&r2) == [3] && r2.seq != r1.seq && ph(&m, 3) == Some(P::Running) && ph(&m, 1) == Some(P::Passed));
        m.run_end(r2.seq, Some(500));
        check("...and with nothing left in the queue no run starts", pass(&mut m, &sh, 3, t3 + 2e3) == G::Done && m.pass_secs == [480, 500] && tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), t3 + 3e3).0.is_none() && m.run.is_none());
        check("shared: only the last passing run times are kept", { let mut k = AutoMem::default(); for i in 1..=8 { k.run_end(0, Some(i * 60)); } k.pass_secs.len() == PASS_KEPT && k.pass_secs.last() == Some(&480) && k.pass_secs.first() == Some(&240) });

        // 4. the run fails in a file one step owns
        let (mut m, r, _) = both_finish(AutoMem::default(), &sh, now);
        let r = got(r);
        let tf = now + 60e3;
        m.run_end(r.seq, None);
        let who = crate::gate::blame(&bad(&["src/a.rs"]), &cov(&r));
        check("shared: a failed run that names one step's file is that step's", run_ids(&r) == [1, 2] && who == [1] && crate::gate::blame(&bad(&["src/a.rs", "src/b.rs"]), &cov(&r)) == [1, 2]);
        let fix1 = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &sctx(&sh, 1), tf);
        m.gate_wait(2, bad(&["src/a.rs"]), tf);
        check("...it gets the fix prompt; a failed run's time isn't kept", matches!(fix1, G::Fix { .. }) && ph(&m, 1) == Some(P::Fixing) && m.gates[&1].attempt.fixes == 1 && m.run.is_none() && m.pass_secs.is_empty());
        check("...and the other step waits, with the result kept and no fix round used", ph(&m, 2) == Some(P::Waiting) && m.gates[&2].result.as_ref().is_some_and(|x| x.tail == "boom" && x.code() == Some(101)) && m.gates[&2].attempt.fixes == 0);
        check("shared: only a step of a run that is still running can be made to wait", { let mut k = m.clone(); k.gate_wait(1, ok_r2(), tf); k.gate_wait(9, ok_r2(), tf); ph(&k, 1) == Some(P::Fixing) && !k.gates.contains_key(&9) });
        let ticked_t = sh_ticked.tasks(|_| None);
        check("...nothing after the waiting step starts meanwhile", ticked_t[&4].state == T::Ready && auto_step(&mut m, &sh_ticked, &ticked_t, true, None, false, tf + 500.0).is_empty() && auto_step(&mut m, &sh_ticked, &ticked_t, true, None, false, tf + 500.0 + 2.0 * s).is_empty());
        let idle = st(&[(1, C::Finished), (2, C::Finished)]);
        check("shared: the waiting step isn't asked again before the fix has had time to start", tick(&mut m, &sh, &idle, tf + 1e3).0.is_none() && ph(&m, 2) == Some(P::Waiting));
        check("...nor while the chat with the fix works", tick(&mut m, &sh, &st(&[(1, C::Busy), (2, C::Finished)]), tf + 2e3).0.is_none() && tick(&mut m, &sh, &st(&[(1, C::Busy), (2, C::Finished)]), tf + 9.0 * g).0.is_none() && ph(&m, 2) == Some(P::Waiting) && ph(&m, 1) == Some(P::Fixing));
        // The fix is in (chat 1 finished); another chat of the project works until chat 1 has looked finished a moment.
        let tq = tf + 300e3;
        check("...nor while another chat of the project works", tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Busy), tq).0.is_none() && ph(&m, 2) == Some(P::Waiting));
        let r = got(tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), tq + g).0);
        check("shared: once the fix is in, one run stands for the fixed step and the one that waited (which keeps the failed run's time, so the fixed step counts as finished last)", run_ids(&r) == [2, 1] && r.steps[0].1 < r.steps[1].1 && r.steps[1].1 == tq + g && ph(&m, 1) == Some(P::Running) && ph(&m, 2) == Some(P::Running));
        m.run_end(r.seq, Some(480));
        check("...and when it passes both are done, the fix round of the one that had the failure still counted", pass(&mut m, &sh, 1, tq + 2.0 * g) == G::Done && pass(&mut m, &sh, 2, tq + 2.0 * g) == G::Done && (m.gates[&1].attempt.fixes, m.gates[&2].attempt.fixes) == (1, 0) && m.pass_secs == [480]);
        let ta = tq + 3.0 * g;
        check("...then what comes after them starts (after the settle time)", auto_step(&mut m, &sh_ticked, &ticked_t, true, None, false, ta).is_empty() && ids(&auto_step(&mut m, &sh_ticked, &ticked_t, true, None, false, ta + s)) == [4]);

        // 5. a failure that names nobody's file: steps 2 and 1 finish, in that order, while step 3's run is under way
        let mut m = AutoMem::default();
        tick(&mut m, &sh, &all(C::Busy, C::Busy, C::Busy), now);
        tick(&mut m, &sh, &all(C::Busy, C::Busy, C::Finished), now + 1e3);
        let r3 = got(tick(&mut m, &sh, &all(C::Busy, C::Busy, C::Finished), now + 1e3 + g).0);
        tick(&mut m, &sh, &all(C::Busy, C::Finished, C::Finished), now + 2e3 + g);
        tick(&mut m, &sh, &all(C::Busy, C::Finished, C::Finished), now + 2e3 + 2.0 * g);
        tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), now + 3e3 + 2.0 * g);
        let held = tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), now + 3e3 + 3.0 * g).0.is_none();
        check("shared: steps that finish one after the other while a run is under way all wait for the next one", run_ids(&r3) == [3] && held && ph(&m, 1) == Some(P::Queued) && ph(&m, 2) == Some(P::Queued));
        m.run_end(r3.seq, Some(300));
        pass(&mut m, &sh, 3, now + 300e3);
        let r = got(tick(&mut m, &sh, &all(C::Finished, C::Finished, C::Finished), now + 301e3).0);
        check("...which stands for both, the one that waited longest first", run_ids(&r) == [2, 1] && r.steps[0].1 < r.steps[1].1);
        m.run_end(r.seq, None);
        check("shared: a failure that names nobody's file, or no file, goes to the step that finished last, alone", crate::gate::blame(&bad(&["src/zz.rs"]), &cov(&r)) == [1] && crate::gate::blame(&bad(&[]), &cov(&r)) == [1]);
        let fix1 = m.gate_decide(1, End::Finished, Some(bad(&["src/zz.rs"])), &sctx(&sh, 1), now + 400e3);
        m.gate_wait(2, bad(&["src/zz.rs"]), now + 400e3);
        check("...it gets the fix prompt with nobody else working, the other waits", !m.siblings_busy && matches!(fix1, G::Fix { .. }) && ph(&m, 1) == Some(P::Fixing) && ph(&m, 2) == Some(P::Waiting) && m.gates[&2].attempt.fixes == 0);
        check("shared: a run that stood for one step is that step's, whatever it names", crate::gate::blame(&bad(&["src/zz.rs"]), &cov(&r3)) == [3]);

        // 6. a run stopped at its time limit: once more, then the user; never a fix prompt
        let (mut m, r, _) = both_finish(AutoMem::default(), &sh_free, now);
        let r = got(r);
        check("shared: with no Check-timeout: line and no passing run yet a run gets 10 minutes", run_ids(&r) == [1, 2] && r.limit_secs == 600);
        let late = || CheckResult { outcome: Outcome::TimedOut, tail: "boom".into(), files: vec!["src/a.rs".into()] };
        let fl = Tr::Flaky(format!("timed out after {} minutes", r.limit_secs / 60));
        let timed_out = |m: &mut AutoMem, seq: u64, at: f64| -> Vec<G> { m.run_end(seq, None); [1, 2].iter().map(|id| { let act = m.gate_decide_v(*id, End::Finished, Some(late()), None, Some(&fl), &sctx(&sh_free, *id), at); if act == G::Recheck { m.gate_requeue(*id, at); } act }).collect() };
        let acts = timed_out(&mut m, r.seq, now + 700e3);
        check("shared: a run stopped at its time limit runs once more for every step it stood for, with no fix round", acts == [G::Recheck, G::Recheck] && [1, 2].iter().all(|id| ph(&m, *id) == Some(P::Queued) && (m.gates[id].attempt.fixes, m.gates[id].attempt.reruns) == (0, 1)) && m.pass_secs.is_empty());
        let r = got(tick(&mut m, &sh_free, &idle, now + 701e3).0);
        check("...as one run again", run_ids(&r) == [1, 2] && r.limit_secs == 600 && ph(&m, 1) == Some(P::Running));
        let acts = timed_out(&mut m, r.seq, now + 1400e3);
        check("...the second time the steps wait for the user, with the time limit as the reason", acts.len() == 2 && acts.iter().all(|a| matches!(a, G::Pause { reason } if reason.contains("timed out after 10 minutes")) && crate::gate::reopens(a, None, Some(&fl), true)) && [1, 2].iter().all(|id| matches!(ph(&m, *id), Some(P::Paused(_)))));
        check("...never a fix prompt, and nothing runs by itself after that", [1, 2].iter().all(|id| m.gates[id].attempt.fixes == 0 && m.gates[id].retries == 0) && tick(&mut m, &sh_free, &idle, now + 1401e3).0.is_none() && m.run.is_none());
        {
            use crate::gate::{limit, overdue, usual, CHECK_TIMEOUT};
            let secs = std::time::Duration::from_secs;
            check("limit: the usual time of a check is the median of its last passing runs", usual(&[]).is_none() && usual(&[480]) == Some(480) && usual(&[600, 420, 480]) == Some(480) && usual(&[400, 500, 480, 2000]) == Some(480));
            check("limit: the board's Check-timeout: line wins", limit(Some(1500), Some(480)) == secs(1500) && limit(Some(60), None) == secs(60));
            check("limit: else three times the usual run, between 10 minutes and an hour", limit(None, Some(480)) == secs(1440) && limit(None, Some(60)) == CHECK_TIMEOUT && limit(None, Some(3000)) == secs(3600));
            check("limit: else 10 minutes", limit(None, None) == CHECK_TIMEOUT && CHECK_TIMEOUT == secs(600));
            check("limit: a run is overdue past twice its usual time and at least 3 minutes over; never with no usual time", !overdue(960, Some(480)) && overdue(961, Some(480)) && !overdue(240, Some(60)) && overdue(241, Some(60)) && !overdue(9999, None));
        }
        let mut learned = AutoMem::default();
        learned.pass_secs = vec![470, 2000, 480];
        check("limit: the next run of a board with no line gets three times what its passing runs usually took", got(both_finish(learned.clone(), &sh_free, now).1).limit_secs == 1440 && got(both_finish(learned, &sh, now).1).limit_secs == 1500);

        // 7. a restart: gates saved as running or queued come back paused with RESTARTED
        let saved = |why: &str| StepCheck { phase: P::Paused(why.into()), attempt: crate::gate::Attempt::new(Some("medium"), None), retries: 0, command: "cargo test".into(), result: None, at: now - h };
        let review = format!("{REVIEW_SAYS}the tests were skipped");
        let gates = || std::collections::HashMap::from([(1u32, saved(RESTARTED)), (2, saved(RESTARTED)), (3, saved(&review)), (4, saved(STOPPED))]);
        let mut m = AutoMem::with_gates(gates());
        let r = got(tick(&mut m, &sh, &Chats::new(), now).0);
        check("restart: checks it cut short go back in the queue and run, as one run", run_ids(&r) == [1, 2] && r.command == "cargo test" && ph(&m, 1) == Some(P::Running) && ph(&m, 2) == Some(P::Running));
        check("...but not a step the reviewer paused, nor one whose check the user stopped", ph(&m, 3) == Some(P::Paused(review.clone())) && ph(&m, 4) == Some(P::Paused(STOPPED.into())));
        let mut m = AutoMem::with_gates(gates());
        check("restart: only a step that still has a check to run is queued again", m.requeue_restarted(|id| id != 1, &Chats::new(), now) && ph(&m, 1) == Some(P::Paused(RESTARTED.into())) && ph(&m, 2) == Some(P::Queued) && !m.requeue_restarted(|id| id != 1, &Chats::new(), now));

        // 8. a board without the line: the same events, each step's own check as before
        let (mut m, r, begun) = both_finish(AutoMem::default(), &plain, now);
        check("no `Checks: shared` line: each finished step's own check starts at once, nothing is queued and no run is made", r.is_none() && begun == [1, 2] && m.run.is_none() && [1, 2].iter().all(|id| ph(&m, *id) == Some(P::Running)));
        let fix1 = m.gate_decide(1, End::Finished, Some(bad(&["src/a.rs"])), &sctx(&plain, 1), tf);
        check("...a failure is the step's own and a pass is done, with no step made to wait for another", matches!(fix1, G::Fix { .. }) && ph(&m, 1) == Some(P::Fixing) && m.gate_decide(2, End::Finished, Some(ok_r2()), &sctx(&plain, 2), tf) == G::Done && ph(&m, 2) == Some(P::Passed));
        tick(&mut m, &plain, &st(&[(1, C::Busy), (2, C::Finished)]), tf + 2e3);
        tick(&mut m, &plain, &idle, tf + 300e3);
        let (r, begun) = tick(&mut m, &plain, &idle, tf + 300e3 + g);
        check("...and after the fix only that step's check runs again", r.is_none() && begun == [1] && ph(&m, 1) == Some(P::Running) && ph(&m, 2) == Some(P::Passed) && m.run.is_none() && m.pass_secs.is_empty());
        let mut m = AutoMem::with_gates(gates());
        let (r, begun) = tick(&mut m, &plain, &st(&[(1, C::Finished), (2, C::Busy), (3, C::Finished), (4, C::Finished)]), now);
        check("...after a restart a cut-short check runs again by itself once its chat has finished, and nothing else does", r.is_none() && begun == [1] && ph(&m, 1) == Some(P::Running) && ph(&m, 2) == Some(P::Fixing) && ph(&m, 3) == Some(P::Paused(review.clone())) && ph(&m, 4) == Some(P::Paused(STOPPED.into())));

        // ...and while memory is low: every check waits, then one after the other
        for (what, b) in [("each step its own check", &plain), ("`Checks: shared`", &sh)] {
            let (mut m, r, begun) = { let mut m = AutoMem::default(); m.low_mem = true; both_finish(m, b, now) };
            check(&format!("low memory, {what}: finished steps wait their turn"), r.is_none() && begun.is_empty() && m.solo_waits(1) && [1, 2].iter().all(|id| ph(&m, *id) == Some(P::Queued)));
            m.low_mem = false;
            let both = st(&[(1, C::Finished), (2, C::Finished)]);
            let (r, begun) = tick(&mut m, b, &both, tf);
            let one = tick(&mut m, b, &both, tf + 1e3).1.is_empty();
            let ok = if b.shared_checks { run_ids(&got(r)) == [1, 2] } else { r.is_none() && begun == [1] && ph(&m, 2) == Some(P::Queued) && { m.gate_decide(1, End::Finished, Some(ok_r2()), &sctx(b, 1), tf); tick(&mut m, b, &both, tf + 2e3).1 == [2] } };
            check(&format!("...{what}: with memory back they run, one at a time"), one && ok);
        }
    }
    // 9. `# Feature N:` headings: steps and stages number from 1 again inside each feature, old boards read as before.
    {
        let old = parse("# Board: t\n# Stage 1: A\n## [x] 1. a\n## [ ] 2. b\nNeeds: 1\n# Stage 2: B\n## [ ] 3. c\n");
        check("features: a board without feature headings keeps its plain numbers", old.errors.is_empty() && old.features.is_empty() && old.steps.iter().map(|s| s.id).collect::<Vec<_>>() == [1, 2, 3] && old.step_ref(3) == "3" && old.needs(2) == [1]);
        let raw = "# Board: t\n## [x] 1. old\n# Feature 1: Plan A\n# Stage 1: A\n## [x] 1. a\n## [ ] 2. b\n# Feature 2: Plan B\n# Stage 1: B\n## [ ] 1. c\nNeeds: 1.2\n## [ ] 2. d\nNeeds: 1, 0.1\n";
        let b = parse(raw);
        check("features: both formats in one file, steps 1.. again under each feature", b.errors.is_empty() && b.steps.iter().map(|s| s.id).collect::<Vec<_>>() == [1, 1001, 1002, 2001, 2002] && b.step_ref(2002) == "2.2" && b.step_ref(1) == "1");
        check("features: Needs: 1.2 names another feature, 1 the same feature, 0.1 a step above the features", b.needs(2001) == [1002] && b.needs(2002) == [2001, 1]);
        check("features: the label reads as the plan and its k/n, and the ref maps back", b.step_label(1002) == "Plan A 2/2" && b.step_label(2001) == "Plan B 1/2" && b.id_for_ref("2.1", None) == Some(2001) && b.id_for_ref("2", Some(1)) == Some(1002) && b.id_for_ref("1", None) == Some(1));
        check("features: a number may repeat across features, never inside one", parse("# Feature 1: A\n## [ ] 1. a\n# Feature 2: B\n## [ ] 1. b\n").errors.is_empty() && parse("# Feature 1: A\n## [ ] 1. a\n## [ ] 1. b\n").errors.iter().any(|e| e.contains("1.1 appears twice")) && !parse("# Feature 1: A\n# Feature 1: B\n").errors.is_empty());
        check("features: Needs: on a step of a missing feature is an error with its written ref", parse("# Feature 1: A\n## [ ] 1. a\nNeeds: 3.1\n").errors.iter().any(|e| e.contains("Step 1.1 needs step 3.1")));
        let marked = with_status(raw, 2001, Status::Working).unwrap_or_default();
        check("features: a status edit finds the heading by feature and number", marked == raw.replace("## [ ] 1. c", "## [~] 1. c") && with_status(raw, 2003, Status::Done).is_err());
        // Auto-advance across features: stages still go in file order.
        let t = b.tasks(|_| None);
        check("features: stages run in file order across features", t[&1002].state == T::Ready && t[&2001].state == T::Waiting && t[&2002].state == T::Waiting);
        let done = parse(&with_status(raw, 1002, Status::Done).unwrap_or_default());
        let done_t = done.tasks(|_| None);
        let mut m = AutoMem::default();
        auto_step(&mut m, &b, &t, true, None, false, now);
        auto_step(&mut m, &done, &done_t, true, None, false, now);
        let a = auto_step(&mut m, &done, &done_t, true, None, false, now + s);
        check("features: the next feature's first stage starts when the one before is done", ids(&a) == [2001]);
    }
    println!("{}", if ok { "board selftest passed" } else { "board selftest FAILED" });
    ok
}
