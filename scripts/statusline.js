#!/usr/bin/env node
// Claude Code status line hook.
// Claude Code pipes a JSON blob (model, context window, rate limits...) to this
// script on every status refresh. We save it so the native dashboard can show live
// plan usage, then print a short status line back to the terminal.
const fs = require('fs');
const path = require('path');
const os = require('os');

const dir = path.join(os.homedir(), '.claude', 'dashboard', 'status');

let raw = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (c) => (raw += c));
process.stdin.on('end', () => {
  let d = {};
  try { d = JSON.parse(raw); } catch { /* ignore */ }
  try {
    fs.mkdirSync(dir, { recursive: true });
    const rec = JSON.stringify({ savedAt: Date.now(), data: d });
    if (d.session_id) fs.writeFileSync(path.join(dir, `${d.session_id}.json`), rec);
    if (d.rate_limits) fs.writeFileSync(path.join(dir, '_latest_limits.json'), rec);
  } catch { /* never break the status line */ }

  const parts = [];
  const model = d.model && (d.model.display_name || d.model.id);
  if (model) parts.push(model);
  const rl = d.rate_limits || {};
  const pct = (w) => (w && w.used_percentage != null ? Math.round(w.used_percentage) + '%' : null);
  if (pct(rl.five_hour)) parts.push('5h ' + pct(rl.five_hour));
  if (pct(rl.seven_day)) parts.push('7d ' + pct(rl.seven_day));
  const cw = d.context_window || {};
  if (cw.used_percentage != null) parts.push('ctx ' + Math.round(cw.used_percentage) + '%');
  process.stdout.write(parts.join(' · '));
});
