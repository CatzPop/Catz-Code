// Catz Code systems guide: builds the pages and their sections from the chapters in <template id="src">
// plus the deep-dive articles in <template id="deep">. Single file, runs from disk (hash routing).
window.onerror = (m, s, l) => { document.body.dataset.err = (document.body.dataset.err || '') + ' | ' + m + ' @' + l; };

const CATS = [
  { id: 'start', name: 'Start here', color: '#22d3ee', desc: 'What the app is, how to build it, and how to follow one message through it.' },
  { id: 'foundations', name: 'Foundations', color: '#7b61ff', desc: 'The processes, the state pass, what the states mean, and how data is kept.' },
  { id: 'chats', name: 'Chats', color: '#22d3ee', desc: 'The process behind a chat, sending and answering, and what is read from transcripts.' },
  { id: 'limits', name: 'Limits and money', color: '#a78bfa', desc: 'Plan limits, the forecast, token history, the API key and its cap.' },
  { id: 'board', name: 'The Dev board', color: '#f59e0b', desc: 'BOARD.md, starting steps, checks, the reviewer and worktrees.' },
  { id: 'surfaces', name: 'Around the chats', color: '#34d399', desc: 'Git, terminals, the window and the phone.' },
  { id: 'running', name: 'Keeping it running', color: '#8791a6', desc: 'Updates, crashes, tests and the rules of the code.' },
  { id: 'open', name: 'Not finished', color: '#f43f5e', desc: 'Known gaps and work that is still open.' },
];
const TOPICS = [
  { n: '--', id: 'start', cat: 'start', icon: '', tags: [], title: 'Getting started', summary: 'What Catz Code is, how to build and check it, and one message followed from the keyboard to the answer.' },
  { n: '01', id: 'big-picture', cat: 'foundations', icon: '', tags: ['processes', 'data flow'] },
  { n: '02', id: 'state-pass', cat: 'foundations', icon: '', tags: ['threads', 'snapshot'] },
  { n: '03', id: 'states', cat: 'foundations', icon: '', tags: ['your turn', 'working', 'done'] },
  { n: '04', id: 'data', cat: 'foundations', icon: '', tags: ['files', 'saving', 'passive'] },
  { n: '05', id: 'hosts', cat: 'chats', icon: '', tags: ['chat host', 'reattach'] },
  { n: '06', id: 'chat', cat: 'chats', icon: '', tags: ['sending', 'permissions', 'side replies'] },
  { n: '07', id: 'transcripts', cat: 'chats', icon: '', tags: ['feed', 'code', 'console'] },
  { n: '08', id: 'organising', cat: 'chats', icon: '', tags: ['areas', 'links', 'search', 'MCP'] },
  { n: '09', id: 'usage', cat: 'limits', icon: '', tags: ['limits', 'forecast', 'history'] },
  { n: '10', id: 'money', cat: 'limits', icon: '', tags: ['API key', 'cap', 'helpers'] },
  { n: '11', id: 'board-file', cat: 'board', icon: '', tags: ['BOARD.md', 'stages', 'needs'] },
  { n: '12', id: 'board-engine', cat: 'board', icon: '', tags: ['auto-advance', 'limits', 'memory'] },
  { n: '13', id: 'checks', cat: 'board', icon: '', tags: ['check', 'fix', 'retry'] },
  { n: '14', id: 'reviewer', cat: 'board', icon: '', tags: ['reviewer', 'triage'] },
  { n: '15', id: 'worktrees', cat: 'board', icon: '', tags: ['worktree', 'merge'] },
  { n: '16', id: 'git', cat: 'surfaces', icon: '', tags: ['git', 'trust'] },
  { n: '17', id: 'terminals', cat: 'surfaces', icon: '', tags: ['ConPTY', 'MCP'] },
  { n: '18', id: 'window', cat: 'surfaces', icon: '', tags: ['home', 'sidebar', 'dock'] },
  { n: '19', id: 'phone', cat: 'surfaces', icon: '', tags: ['phone', 'alerts'] },
  { n: '20', id: 'updates', cat: 'running', icon: '', tags: ['update', 'crash', 'autostart'] },
  { n: '21', id: 'testing', cat: 'running', icon: '', tags: ['tests', 'selftests', 'shot'] },
  { n: '22', id: 'principles', cat: 'running', icon: '', tags: ['rules', 'glossary'] },
  { n: '23', id: 'open', cat: 'open', icon: '', tags: ['gaps'] },
];
const KIND = {
  how: ['⚙️', 'Systems Guide'], why: ['💡', 'Design Notes'], deep: ['🔬', 'Deep Dive'],
  lab: ['🧪', 'The Lab'], gaps: ['🚧', 'Known Gaps'], files: ['🗂️', 'Source Map'],
};
const $ = (s, r = document) => r.querySelector(s);
const el = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };
const esc = s => s.replace(/[&<>]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' }[c]));

// ---- build threads from the chapter pages -------------------------------------------------
function flatten(node, out) {
  for (const c of [...node.children]) {
    if (c.classList.contains('folio')) continue;
    if (c.classList.contains('cols')) { for (const col of [...c.children]) flatten(col, out); continue; }
    out.push(c);
  }
}
function buildTopics() {
  const src = $('#src').content, deep = $('#deep').content;
  for (const t of TOPICS) {
    const nodes = [];
    src.querySelectorAll('section.page').forEach(pg => { if (pg.dataset.ch.startsWith(t.n + ' ')) flatten(pg, nodes); });
    t.posts = []; const gaps = [], files = [];
    let cur = { kind: 'how', title: 'Overview', nodes: [] }; const whys = [];
    const close = () => { if (cur.nodes.length) t.posts.push(cur); t.posts.push(...whys.splice(0)); };
    for (const n of nodes) {
      if (n.tagName === 'H1') { const num = n.querySelector('.num'); if (num) num.remove(); t.title = n.textContent.trim(); continue; }
      if (n.classList.contains('lede')) { t.summary = n.textContent.trim(); const p = el('p'); p.innerHTML = n.innerHTML; cur.nodes.push(p); continue; }
      if (n.tagName === 'H2') { close(); cur = { kind: 'how', title: n.textContent.trim(), nodes: [] }; continue; }
      if (n.classList.contains('why')) { const tag = n.querySelector('.tag'); const title = tag ? tag.textContent.trim() : 'Why'; if (tag) tag.remove();
        const d = el('div'); d.innerHTML = n.innerHTML; whys.push({ kind: 'why', title: title.replace(/^why/i, 'Why'), nodes: [d] }); continue; }
      if (n.classList.contains('gap')) { const tag = n.querySelector('.tag'); if (tag) tag.remove(); const d = el('p'); d.innerHTML = n.innerHTML; gaps.push(d); continue; }
      if (n.classList.contains('files')) { const d = el('p'); d.innerHTML = n.innerHTML; files.push(d); continue; }
      cur.nodes.push(n);
    }
    close();
    const art = deep.querySelector(`article[data-topic="${t.id}"]`);
    if (art) for (const s of [...art.children]) t.posts.push({ kind: s.dataset.kind || 'deep', title: s.dataset.title, nodes: [...s.children] });
    if (gaps.length) t.posts.push({ kind: 'gaps', title: 'What is unfinished', nodes: gaps });
    if (files.length) t.posts.push({ kind: 'files', title: 'Where it lives in the code', nodes: files });
    t.posts.forEach(p => { const d = el('div'); p.nodes.forEach(n => d.appendChild(n)); p.el = d; p.text = d.textContent.replace(/\s+/g, ' '); });
    t.figs = t.posts.reduce((a, p) => a + p.el.querySelectorAll('figure').length, 0);
    t.labs = t.posts.filter(p => p.kind === 'lab').length;
    t.whys = t.posts.filter(p => p.kind === 'why').length;
  }
}

// ---- read state -----------------------------------------------------------------------------
let read = new Set();
try { read = new Set(JSON.parse(localStorage.getItem('catz-systems-read') || '[]')); } catch (e) {}
function setRead(id, on) { on ? read.add(id) : read.delete(id); try { localStorage.setItem('catz-systems-read', JSON.stringify([...read])); } catch (e) {} progress(); const m = document.querySelector(`#side .sm[data-t="${id}"]`); if (m) m.classList.toggle('done', on); }
function progress() { $('#prog span').textContent = `explored ${read.size} / ${TOPICS.length}`; $('#prog i').style.width = (100 * read.size / TOPICS.length) + '%'; }

// ---- views ----------------------------------------------------------------------------------
const cat = id => CATS.find(c => c.id === id), topic = id => TOPICS.find(t => t.id === id);
function row(t) {
  const c = cat(t.cat);
  const r = el('div', 'trow'); r.style.setProperty('--c', c.color);
  r.innerHTML = `<div class="ic">${t.icon}</div><div><div class="tt">${esc(t.title)}</div><div class="ts">${esc(t.summary || '')}</div>
    <div>${t.tags.map(x => `<span class="tag">${x}</span>`).join('')}${t.labs ? '<span class="tag tlab">🧪 interactive</span>' : ''}</div></div>
    <div class="meta"><b>${t.posts.length}</b> posts · <b>${t.whys}</b> design notes<br><b>${t.figs}</b> diagrams${t.labs ? ` · <b>${t.labs}</b> lab` + (t.labs > 1 ? 's' : '') : ''}</div>
    <div class="st ${read.has(t.id) ? 'done' : ''}">${read.has(t.id) ? '✓ explored' : 'new'}</div>`;
  r.onclick = () => { location.hash = '#/t/' + t.id; };
  return r;
}
function board(c, open = true) {
  const b = el('section', 'board'); b.style.setProperty('--c', c.color);
  const ts = TOPICS.filter(t => t.cat === c.id);
  const h = el('header', '', `<h2>${c.name}</h2><p>${c.desc}</p><span class="cnt">${ts.length} thread${ts.length === 1 ? "" : "s"}</span>`);
  h.onclick = () => { location.hash = '#/c/' + c.id; };
  b.appendChild(h); if (open) ts.forEach(t => b.appendChild(row(t)));
  return b;
}
function home(app) {
  app.appendChild(el('div', 'hero', `<h1>How Catz Code works</h1><p>Every system of the app: what it does, how the pieces talk to each other, and why it was built that way. New here? Begin with <a href="#/t/start">Getting started</a>, then read the Foundations pages in order. The rest can be read in any order.</p>`));
  CATS.forEach(c => app.appendChild(board(c)));
}
function catView(app, id) {
  const c = cat(id); if (!c) return home(app);
  app.appendChild(el('div', 'crumbs', `<a href="#/">All systems</a> › <b>${c.name}</b>`));
  app.appendChild(board(c));
}
function topicView(app, id, postNo) {
  const t = topic(id); if (!t) return home(app);
  const c = cat(t.cat);
  app.appendChild(el('div', 'crumbs', `<a href="#/">All systems</a> › <a href="#/c/${c.id}">${c.name}</a> › <b>${esc(t.title)}</b>`));
  app.appendChild(el('div', 'thead', `<h1>${esc(t.title)}</h1><p class="sum">${esc(t.summary || '')}</p>${t.tags.map(x => `<span class="tag">${x}</span>`).join('')}`));
  const main = el('div', 'tmain');
  t.posts.forEach((p, i) => {
    const [ic, who] = KIND[p.kind];
    const a = el('article', `post k-${p.kind}`); a.id = 'p' + (i + 1);
    a.appendChild(el('aside', '', `<div class="av">${ic}</div><b>${who}</b><span class="no">#${i + 1}</span>`));
    const body = el('div', 'body'); body.appendChild(el('h2', 'pt', esc(p.title))); body.appendChild(p.el);
    a.appendChild(body); main.appendChild(a);
  });
  const btn = el('button', 'btn' + (read.has(t.id) ? ' on' : ''), read.has(t.id) ? '✓ Explored' : 'Mark as explored');
  btn.onclick = () => { const on = !read.has(t.id); setRead(t.id, on); btn.className = 'btn' + (on ? ' on' : ''); btn.textContent = on ? '✓ Explored' : 'Mark as explored'; };
  const i = TOPICS.indexOf(t), prev = TOPICS[i - 1], next = TOPICS[i + 1];
  main.appendChild(el('div', 'nav2', (prev ? `<a href="#/t/${prev.id}"><small>Previous</small>${esc(prev.title)}</a>` : '<span></span>') + (next ? `<a href="#/t/${next.id}"><small>Next</small>${esc(next.title)}</a>` : '<span></span>')));
  main.appendChild(btn); app.appendChild(main);
  main.querySelectorAll('[data-widget]').forEach(w => { if (!w.dataset.on && window.WIDGETS && WIDGETS[w.dataset.widget]) { w.dataset.on = 1; WIDGETS[w.dataset.widget](w); } });
  // reaching the end of a thread marks it explored
  const end = main.lastElementChild;
  new IntersectionObserver((es, ob) => { if (es[0].isIntersecting) { setRead(t.id, true); btn.className = 'btn on'; btn.textContent = '✓ Explored'; ob.disconnect(); } }).observe(end);
  if (postNo) { const a = $('#p' + postNo); if (a) setTimeout(() => jump(a), 30); }
}
// ---- left sidebar: every page, the open page's sections, scroll highlight ----------------------
function buildSide() {
  const side = $('#side'); side.innerHTML = '';
  const h = el('a', 'sh', 'All systems'); h.href = '#/'; side.appendChild(h);
  CATS.forEach(c => {
    side.appendChild(el('div', 'sc', c.name)).style.setProperty('--c', c.color);
    TOPICS.filter(t => t.cat === c.id).forEach(t => {
      const m = el('a', 'sm', `<i>${t.icon}</i><span>${esc(t.title)}</span><b class="chev">›</b>`); m.dataset.t = t.id; m.style.setProperty('--c', c.color);
      const subs = el('div', 'subs'); subs.dataset.t = t.id; subs.style.setProperty('--c', c.color);
      m.onclick = () => { if (curTopic === t.id) { subs.classList.toggle('open'); m.classList.toggle('open', subs.classList.contains('open')); } else location.hash = '#/t/' + t.id; };
      t.posts.forEach((p, i) => {
        const a = el('a', 'ss sk-' + p.kind, esc(p.title)); a.dataset.p = i + 1;
        a.onclick = () => { if (curTopic === t.id) { const post = $('#p' + (i + 1)); if (post) jump(post); } else location.hash = `#/t/${t.id}/${i + 1}`; };
        subs.appendChild(a);
      });
      side.appendChild(m); side.appendChild(subs);
    });
  });
}
let curTopic = null;
function keepVisible(side, e) { const r = e.getBoundingClientRect(), s = side.getBoundingClientRect(); if (r.top < s.top + 8) side.scrollTop += r.top - s.top - 40; else if (r.bottom > s.bottom - 8) side.scrollTop += r.bottom - s.bottom + 40; }
function syncSide(id) {
  curTopic = id; const side = $('#side');
  side.querySelectorAll('.sm').forEach(m => { const on = m.dataset.t === id; m.classList.toggle('on', on); m.classList.toggle('open', on); m.classList.toggle('done', read.has(m.dataset.t)); });
  side.querySelectorAll('.subs').forEach(s => s.classList.toggle('open', s.dataset.t === id));
  side.querySelector('.sh').classList.toggle('on', !id);
  const m = side.querySelector('.sm.on'); if (m) keepVisible(side, m);
  spy();
}
function spy() {
  if (!curTopic) return;
  const side = $('#side'), posts = [...document.querySelectorAll('#app .post')]; if (!posts.length) return;
  let n = 1; posts.forEach((p, i) => { if (p.getBoundingClientRect().top <= 130) n = i + 1; });
  if (window.innerHeight + window.scrollY >= Math.max(document.documentElement.scrollHeight, document.body.scrollHeight) - 40) n = posts.length;
  side.querySelectorAll(`.subs[data-t="${curTopic}"] .ss`).forEach(a => { const on = +a.dataset.p === n; if (on && !a.classList.contains('on')) keepVisible(side, a); a.classList.toggle('on', on); });
}
let spyQ = false;
window.addEventListener('scroll', () => { if (spyQ) return; spyQ = true; setTimeout(() => { spyQ = false; spy(); }, 60); }, { passive: true });
function jump(a) { a.scrollIntoView({ block: 'start' }); a.classList.remove('flash'); void a.offsetWidth; a.classList.add('flash'); }
function searchView(app, q) {
  app.appendChild(el('div', 'crumbs', `<a href="#/">All systems</a> › <b>Search</b>`));
  const words = q.toLowerCase().split(/\s+/).filter(Boolean), hits = [];
  if (words.length) for (const t of TOPICS) t.posts.forEach((p, i) => {
    const hay = (t.title + ' ' + t.tags.join(' ') + ' ' + p.title + ' ' + p.text).toLowerCase();
    if (!words.every(w => hay.includes(w))) return;
    const at = Math.max(0, p.text.toLowerCase().indexOf(words[0]) - 70);
    const any = new RegExp('(' + words.map(w => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).sort((x, y) => y.length - x.length).join('|') + ')', 'gi');
    const snip = p.text.slice(at, at + 240).split(any).map((x, k) => k % 2 ? `<mark>${esc(x)}</mark>` : esc(x)).join('');
    hits.push({ t, i, p, snip, score: (p.title.toLowerCase().includes(words[0]) ? 2 : 0) + (t.title.toLowerCase().includes(words[0]) ? 1 : 0) });
  });
  hits.sort((a, b) => b.score - a.score);
  app.appendChild(el('div', 'thead', `<h1>Search: “${esc(q)}”</h1><p class="sum">${hits.length} post${hits.length === 1 ? '' : 's'} found</p>`));
  hits.slice(0, 60).forEach(h => {
    const d = el('div', 'hit', `<b>${esc(h.p.title)}</b> <small>${esc(h.t.title)}</small><p>…${h.snip}…</p>`);
    d.onclick = () => { location.hash = `#/t/${h.t.id}/${h.i + 1}`; }; app.appendChild(d);
  });
}
function route() {
  const app = $('#app'); app.innerHTML = '';
  const m = location.hash.replace(/^#\/?/, '').split('/');
  if (m[0] === 't') topicView(app, m[1], m[2]);
  else if (m[0] === 'c') catView(app, m[1]);
  else if (m[0] === 'search') searchView(app, decodeURIComponent(m.slice(1).join('/')));
  else home(app);
  if (m[0] !== 't' || !m[2]) window.scrollTo(0, 0);
  syncSide(m[0] === 't' && topic(m[1]) ? m[1] : null);
}
window.addEventListener('DOMContentLoaded', () => {
  buildTopics(); buildSide(); progress(); route();
  window.addEventListener('hashchange', route);
  const q = $('#q'); let timer;
  q.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(() => { location.hash = q.value.trim() ? '#/search/' + encodeURIComponent(q.value.trim()) : '#/'; }, 220); });
  document.addEventListener('keydown', e => { if (e.key === '/' && document.activeElement !== q) { e.preventDefault(); q.focus(); } if (e.key === 'Escape') q.blur(); });
  $('#logo').onclick = () => { q.value = ''; location.hash = '#/'; };
});
