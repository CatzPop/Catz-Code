// The labs. Each mirrors a rule of the app; the function it copies is named above it. Change them together.
const WIDGETS = {}; window.WIDGETS = WIDGETS;
const COL = { violet: '#7b61ff', cyan: '#22d3ee', amber: '#f59e0b', rose: '#f43f5e', green: '#34d399', grey: '#5b6a91' };

// A row of choices. items = [[value, label]]; calls on(value) when one is picked.
function picks(host, label, items, value, on) {
  const p = document.createElement('div'); p.className = 'ctl'; p.innerHTML = `<span style="min-width:210px">${label}</span>`;
  const row = document.createElement('div'); row.className = 'pick'; row.style.margin = 0; p.appendChild(row);
  items.forEach(([v, text]) => {
    const b = document.createElement('button'); b.textContent = text; if (v === value) b.className = 'on';
    b.onclick = () => { row.querySelectorAll('button').forEach(x => x.className = ''); b.className = 'on'; on(v); };
    row.appendChild(b);
  });
  host.appendChild(p);
}

// Backend::build_state (src/backend/state.rs), in order.
WIDGETS.pass = host => {
  const S = [
    ['Collect', 'who is there', COL.cyan, 'Live session files, background agents, the app\'s own chats and recently closed ones become one list. Each session is in it once, even if three sources know it.'],
    ['Limits', 'how much is left', COL.cyan, 'The newest reading for each window is taken, logged if it is new, and the forecast is worked out from the log.'],
    ['Summaries', 'end of each transcript', COL.cyan, 'Only files that changed are read. A closed chat is looked at every 20 seconds, and one that was deleted from the list isn\'t read at all.'],
    ['States', 'who needs you', COL.violet, 'The rules of "What a chat is doing" run for each chat. Small AI questions that are still open don\'t hold up the pass: their answer is used in a later one.'],
    ['Notices', 'what is new', COL.violet, 'The states are compared with those of the last pass. A chat that just finished or just started needing you makes a sound.'],
    ['Boards', 'steps and their chats', COL.amber, 'Changed BOARD.md files are read again, and each step is matched with the newest chat that was started for it.'],
    ['Decide', 'what to start', COL.amber, 'auto_step gets the facts and answers with a list: start these, check that, tell this one to go on. The job worker carries it out afterwards.'],
    ['Swap', 'the new picture', COL.green, 'The finished snapshot takes the place of the old one in a single step, and the window is asked to draw. Whoever still reads the old one can finish.'],
  ];
  host.className = 'lab'; let at = 0, timer = null;
  host.innerHTML = '<div class="ctl"><button></button></div><div class="pipe"></div><div class="pipe-d"></div>';
  const play = host.querySelector('.ctl button'), pipe = host.querySelector('.pipe'), d = host.querySelector('.pipe-d');
  const show = i => { at = i; [...pipe.children].forEach((b, k) => b.classList.toggle('on', k === i)); d.innerHTML = `<b>${i + 1}. ${S[i][0]}</b><br>${S[i][3]}`; };
  const stop = () => { clearInterval(timer); timer = null; play.textContent = '▶ Run'; };
  S.forEach((s, i) => { const b = document.createElement('button'); b.style.setProperty('--c', s[2]); b.innerHTML = `<b>${s[0]}</b>${s[1]}`; b.onclick = () => { stop(); show(i); }; pipe.appendChild(b); });
  play.onclick = () => { if (timer) return stop(); play.textContent = '❚❚ Stop'; timer = setInterval(() => { if (!host.isConnected) return stop(); show((at + 1) % S.length); }, 2200); };
  stop(); show(0);
};

// job_wait, told_end and the ladder around them (src/backend/chats.rs, src/backend/state.rs).
WIDGETS.ending = host => {
  host.className = 'lab';
  const s = { told: 'done', job: false, ask: false, key: true, old: false };
  const out = document.createElement('div'); out.className = 'pipe-d';
  const calc = () => {
    const done = ['Done', COL.green], you = ['Your turn', COL.amber], wait = ['Waiting', COL.violet];
    if (s.told === 'reply' || s.told === 'decision') return [...you, 'The chat\'s own word counts, whatever else still runs. The text after the colon is what you see in the row.'];
    if (s.job && !s.old && (s.told === 'waiting' || (s.told === 'none' && !s.ask))) return [...wait, 'The row says "1 background task". The chat goes on by itself when that ends.'];
    if (s.told === 'none') return s.ask ? [...you, 'No hidden line, as in a normal terminal session. Haiku reads the end of the reply once and finds the question.']
      : [...done, 'No hidden line. Haiku reads the end of the reply once and finds nothing that is asked of you.'];
    if (s.ask && s.key) return [...you, 'The chat says it doesn\'t need you, but the reply sounds as if it did. Sonnet gets a second look and agrees with the reply.'];
    if (s.told === 'waiting') return s.old ? [...wait, 'Still waiting, but for more than two hours. The row adds "2h+ ago, check it".'] : [...wait, 'The chat says what it waits for. You have nothing to do.'];
    return [...done, s.ask ? 'The reply does sound like a question, but without an API key nobody takes a second look. The chat\'s word counts.' : s.job ? 'The chat says it is done, so what it left running, such as a server, doesn\'t matter.' : 'The chat says it is done, and nothing speaks against it.'];
  };
  const draw = () => { const [name, c, why] = calc(); out.style.borderLeft = `4px solid ${c}`; out.innerHTML = `<b style="color:${c};font-size:18px">${name}</b><br>${why}`; };
  const yn = [[true, 'yes'], [false, 'no']];
  picks(host, 'The hidden line says', [['done', 'done'], ['reply', 'reply'], ['decision', 'decision'], ['waiting', 'waiting'], ['none', 'nothing']], s.told, v => { s.told = v; draw(); });
  picks(host, 'A command still runs', yn, s.job, v => { s.job = v; draw(); });
  picks(host, 'The reply sounds like a question', yn, s.ask, v => { s.ask = v; draw(); });
  picks(host, 'API key saved', yn, s.key, v => { s.key = v; draw(); });
  picks(host, 'More than two hours ago', yn, s.old, v => { s.old = v; draw(); });
  host.appendChild(out); draw();
};

// forecast (src/usage.rs) for the 5-hour window, in minutes. RECENT_SHARE 0.5, RANGE_WIDTH 1.28, UNEVEN_GUESS 0.7, TOO_OPEN 1,
// TOO_WIDE_PCT 60, TOO_WIDE_TIMES 4, CLOSE_ENOUGH 0.1; recent = 45 min, pieces of 30 min.
function forecast(elapsed, pct, lately) {
  const W = 300, SPAN = 45, PIECE = 30, left = W - elapsed, room = 100 - pct;
  const span = Math.min(SPAN, elapsed), pts = [[0, 0]];
  const run = (t0, p0, t1, p1) => { const n = Math.ceil((t1 - t0) / 5); for (let i = 1; i <= n; i++) pts.push([t0 + (t1 - t0) * i / n, p0 + (p1 - p0) * i / n]); }; // a reading every 5 minutes
  if (elapsed > SPAN) { run(0, 0, elapsed - SPAN, pct - lately); run(elapsed - SPAN, pct - lately, elapsed, pct); } else run(0, 0, elapsed, pct);
  const at = t => { for (let i = 1; i < pts.length; i++) if (t <= pts[i][0]) { const [a, b] = [pts[i - 1], pts[i]]; return a[1] + (b[1] - a[1]) * (t - a[0]) / (b[0] - a[0]); } return pct; };
  const average = pct / elapsed, recent = (pct - at(elapsed - span)) / span, speed = .5 * recent + .5 * average;
  const rounding = .5 / span + .5 * .5 / elapsed;
  let n = 1, sum = (.7 * Math.max(speed, average)) ** 2;
  for (let b = elapsed; b - PIECE >= 0; b -= PIECE) {
    const a = b - PIECE;
    if (!pts.some((p, i) => i && pts[i - 1][0] <= a && p[0] >= b && p[1] - pts[i - 1][1] > 1)) { n++; sum += ((at(b) - at(a)) / PIECE - average) ** 2; }
  }
  const uneven = 1.28 * Math.sqrt(sum / n), ahead = Math.min(left, room / speed), open = rounding + uneven * Math.sqrt(PIECE / elapsed);
  const used = (t, side) => speed * t + side * (rounding * t + uneven * Math.sqrt(PIECE * t + PIECE * t * t / elapsed));
  const reset = side => pct + Math.min(room, Math.max(0, used(left, side)));
  const full = side => { let a = 0, b = left; for (let i = 0; i < 40; i++) { const t = (a + b) / 2; if (used(t, side) >= room) b = t; else a = t; } return b; };
  const slow = used(left, -1) >= room, fast = used(left, 1) >= room, r = { speed, low: reset(-1), high: reset(1), used };
  if (fast && ahead > elapsed && (open > Math.max(speed, average) || r.high - r.low > 60)) return { ...r, kind: 'early' };
  if (speed * left < room) return { ...r, kind: 'reset' };
  const early = full(1);
  if (slow) { const late = full(-1); if (late <= 4 * early || late - early <= .1 * W) return { ...r, kind: 'full', a: early, b: late }; }
  return { ...r, kind: 'may', a: early };
}
WIDGETS.forecast = host => {
  host.className = 'lab';
  host.innerHTML = `<div class="ctl"><label>Time since the window opened <input type="range" min="10" max="290" step="5" value="150" data-k="e"><b></b></label></div>
    <div class="ctl"><label>Used so far <input type="range" min="2" max="98" value="55" data-k="p"><b></b></label></div>
    <div class="ctl"><label>Of that, in the last 45 minutes <input type="range" min="0" max="98" value="20" data-k="l"><b></b></label></div>
    <svg viewBox="0 0 700 220" style="display:block;width:100%"></svg><div class="pipe-d" style="min-height:0"></div>`;
  const inp = k => host.querySelector(`[data-k=${k}]`), svg = host.querySelector('svg'), d = host.querySelector('.pipe-d');
  const time = m => m < 60 ? `${Math.round(m)} min` : `${Math.floor(m / 60)} h ${Math.round(m % 60)} min`;
  const X = m => 40 + m * 640 / 300, Y = p => 195 - p * 1.75;
  const draw = () => {
    const e = +inp('e').value, p = +inp('p').value, l = e <= 45 ? p : Math.min(+inp('l').value, p);
    inp('e').nextElementSibling.textContent = time(e); inp('p').nextElementSibling.textContent = p + '%';
    inp('l').disabled = e <= 45; inp('l').nextElementSibling.textContent = l + '%' + (e <= 45 ? ' (all of it)' : l < +inp('l').value ? ' (can\'t be more than all)' : '');
    const f = forecast(e, p, l), left = 300 - e, line = side => { let s = ''; for (let i = 0; i <= 40; i++) { const t = left * i / 40; s += `${i ? 'L' : 'M'}${X(e + t).toFixed(1)} ${Y(Math.min(100, Math.max(p, p + f.used(t, side)))).toFixed(1)}`; } return s; };
    const back = line(-1).slice(1).split('L').reverse().join('L'), c = f.kind === 'full' ? COL.rose : f.kind === 'may' ? COL.amber : f.kind === 'early' ? COL.grey : COL.green;
    const past = e > 45 ? `M${X(0)} ${Y(0)}L${X(e - 45)} ${Y(p - l)}L${X(e)} ${Y(p)}` : `M${X(0)} ${Y(0)}L${X(e)} ${Y(p)}`;
    svg.innerHTML = `<line x1="40" x2="680" y1="${Y(100)}" y2="${Y(100)}" stroke="#f43f5e" stroke-dasharray="4 4"/><line x1="40" x2="680" y1="${Y(0)}" y2="${Y(0)}" stroke="#33406a"/>
      <g fill="#8791a6" font-size="12"><text x="6" y="${Y(100) + 4}">100%</text><text x="14" y="${Y(0) + 4}">0%</text><text x="40" y="215">opened</text><text x="652" y="215">reset</text><text x="${X(e)}" y="215" text-anchor="middle">${e > 45 && e < 262 ? 'now' : ''}</text></g>
      <path d="${line(1)}L${back}Z" fill="${c}" opacity=".22"/><path d="${line(0)}" fill="none" stroke="${c}" stroke-width="2" stroke-dasharray="5 4"/><path d="${past}" fill="none" stroke="#22d3ee" stroke-width="2.5"/><circle cx="${X(e)}" cy="${Y(p)}" r="4.5" fill="#fff"/>`;
    const say = { full: () => [`Full in ${time(f.a)} to ${time(f.b)}`, 'Even at the slow end it fills up before the reset.'], may: () => [`May fill in ${time(f.a)} or later`, 'At this speed it fills up, but with slower use it lasts.'],
      reset: () => [`${Math.round(f.low)} to ${Math.round(f.high)}% when it resets`, 'At this speed it lasts.'], early: () => ['Too early to tell', 'The range is so wide that any number would mislead.'] }[f.kind]();
    d.innerHTML = `<b style="color:${c === COL.grey ? '#d7def0' : c};font-size:18px">${say[0]}</b><br>${say[1]} The dashed line is the expected use, the coloured area the range.`;
  };
  host.querySelectorAll('input').forEach(i => i.oninput = draw); draw();
};

// Board::needs and holders_with (src/board/mod.rs): open needs, then files held by a started step or by an earlier step that could start itself.
WIDGETS.board = host => {
  const S = [
    { n: 1, t: 'Save gardens', needs: [], files: ['store.js'] }, { n: 2, t: 'Login page', needs: [], files: ['login/'] },
    { n: 3, t: 'New colours', needs: [], files: ['app.css'] }, { n: 4, t: 'Own gardens', needs: [1, 2], files: ['store.js', 'login/'] },
    { n: 5, t: 'Export', needs: [], files: ['store.js'] }, { n: 6, t: 'Print view', needs: [5], files: ['print.js', 'app.css'] },
  ];
  const st = {}; host.className = 'lab';
  host.innerHTML = '<div class="pipe" style="grid-template-columns:repeat(3,1fr)"></div><div class="ctl"><button data-a="all">Start all that are ready</button><button data-a="new">Start over</button></div><p class="hint"></p>';
  const pipe = host.querySelector('.pipe'), hint = host.querySelector('.hint');
  const openNeeds = s => s.needs.filter(n => st[n] !== 'done'), free = s => !st[s.n] && !openNeeds(s).length;
  const holder = s => { for (const [i, y] of S.entries()) { if (y === s || st[y.n] === 'done') continue; const f = y.files.find(f => s.files.includes(f)); if (f && (st[y.n] === 'run' || (i < S.indexOf(s) && free(y)))) return [y.n, f]; } return null; };
  const ready = s => free(s) && !holder(s);
  const draw = () => {
    pipe.innerHTML = '';
    S.forEach(s => {
      const h = holder(s), o = openNeeds(s), r = ready(s);
      const [c, w] = st[s.n] === 'done' ? [COL.green, 'done'] : st[s.n] === 'run' ? [COL.cyan, 'running: click to finish'] : r ? [COL.amber, 'ready: click to start'] : [COL.grey, o.length ? 'needs ' + o.join(' and ') : `waits for ${h[0]}: ${h[1]}`];
      const b = document.createElement('button'); b.style.setProperty('--c', c); if (st[s.n] === 'run') b.className = 'on';
      b.innerHTML = `<b>${s.n}. ${s.t}</b><span style="color:#8791a6">${s.files.join(', ')}</span><br>${w}`;
      b.onclick = () => { if (st[s.n] === 'run') st[s.n] = 'done'; else if (r) st[s.n] = 'run'; draw(); };
      pipe.appendChild(b);
    });
    const run = S.filter(s => st[s.n] === 'run').length, done = S.filter(s => st[s.n] === 'done').length;
    hint.textContent = done === S.length ? 'All done. No two steps ever had the same file at the same time.' : `${run} running, ${done} done. Step 5 needs nobody, but shares store.js with step 1, so it has to wait for it.`;
  };
  host.querySelector('[data-a=all]').onclick = () => { S.filter(ready).forEach(s => { st[s.n] = 'run'; }); draw(); };
  host.querySelector('[data-a=new]').onclick = () => { S.forEach(s => delete st[s.n]); draw(); };
  draw();
};

// gate::decide, reviewed, escalate and next_rung (src/gate.rs). MAX_FIX_ROUNDS 2, MAX_RERUNS 1, MAX_RESUMES 3, MAX_ASKS 1.
WIDGETS.gate = host => {
  host.className = 'lab';
  host.innerHTML = '<div class="steps2"></div><p style="margin:14px 0 6px"></p><div class="pick"></div><ul class="log"></ul>';
  const top = host.querySelector('.steps2'), q = host.querySelector('p'), row = host.querySelector('.pick'), log = host.querySelector('.log');
  let a, phase;
  const fresh = (effort, opus) => ({ effort, opus, fixes: 0, reruns: 0, resumes: 0, asks: 0 });
  const rung = () => a.effort === 'low' ? ['medium', a.opus] : a.effort === 'medium' ? ['high', a.opus] : a.effort === 'high' ? ['xhigh', a.opus] : a.opus ? null : ['xhigh', true];
  const say = (b, t) => { const li = document.createElement('li'); li.innerHTML = `<b>${b}</b> ${t}`; log.prepend(li); };
  const pause = why => { phase = 'pause'; say('Paused.', why + ' The step waits for you.'); };
  const up = why => { const r = rung(); if (!r) return pause(why + ' It is already at the top.'); a = fresh(...r); phase = 'chat'; say('New chat.', `${why} It starts over with ${r[0]} effort${r[1] ? ' on Opus' : ''}.`); };
  const ASK = {
    chat: ['The step\'s chat is working. How does it end?', [
      ['It finishes', () => { a.resumes = 0; phase = 'check'; say('Check.', 'The chat was quiet for 10 seconds, so the board runs the command.'); }],
      ['It stops early', () => up('The chat stopped before it was finished.')],
      ['API error', () => { if (a.resumes < 3) { a.resumes++; say('Go on.', `The same chat is told to carry on (${a.resumes} of 3).`); } else pause('It keeps stopping on an API error.'); }],
      ['Not logged in', () => pause('Claude Code isn\'t logged in, so trying again wouldn\'t help.')]]],
    check: ['The check runs. What comes out?', [
      ['It passes', () => { phase = 'review'; say('Passed.', 'The reviewer reads how the step ended.'); }],
      ['It fails', () => { if (a.fixes < 2) { a.fixes++; a.reruns = 0; phase = 'chat'; say('Fix.', `The output goes back to the same chat (${a.fixes} of 2).`); } else up('The check still fails after two fixes.'); }],
      ['A hiccup', () => { if (a.reruns < 1) { a.reruns++; say('Once more.', 'It doesn\'t look like the code, so the check simply runs again.'); } else pause('The check keeps failing on something that isn\'t the code.'); }],
      ['It fails in another busy chat\'s files', () => say('Wait.', 'When the other chats are finished, the check runs again. No fix is used up.')],
      ['It can\'t start', () => pause('The command itself is wrong.')]]],
    review: ['The reviewer answers:', [
      ['Done', () => { phase = 'done'; say('Done.', 'The board writes [x], and the steps that waited for this one can start.'); }],
      ['I have a doubt', () => { if (a.asks < 1) { a.asks++; phase = 'chat'; say('Ask.', 'The chat gets the doubt and can finish, hand over or explain.'); } else pause('The doubt is still there after the chat\'s answer.'); }],
      ['It can\'t be reached', () => pause('The reviewer couldn\'t be asked, and "couldn\'t ask" never counts as done. (If the step had a check of its own that passed, the board would go by that.)')]]],
  };
  const draw = () => {
    const c = { chat: COL.cyan, check: COL.violet, review: COL.violet, done: COL.green, pause: COL.rose }[phase];
    const box = (k, v, col) => `<div style="--c:${col || COL.grey}"><b>${v}</b>${k}</div>`;
    top.innerHTML = box('now', { chat: 'Chat working', check: 'Check', review: 'Review', done: 'Done', pause: 'Paused' }[phase], c) + box('effort', a.effort + (a.opus ? ', Opus' : ', Sonnet')) + box('fixes used', a.fixes + ' of 2') + box('doubts sent back', a.asks + ' of 1');
    row.innerHTML = ''; const [text, acts] = ASK[phase] || [phase === 'done' ? 'The step is done.' : 'Nothing more happens until you look at it.', [['Start over', start]]];
    q.textContent = text;
    acts.forEach(([t, f]) => { const b = document.createElement('button'); b.textContent = t; b.onclick = () => { f(); draw(); }; row.appendChild(b); });
  };
  function start() { a = fresh('medium', false); phase = 'chat'; log.innerHTML = ''; say('Start.', 'A step with medium effort on Sonnet.'); }
  start(); draw();
};
