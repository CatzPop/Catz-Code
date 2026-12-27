# Catz Code

<img src="assets/cat-512.png" width="96" align="right" alt="Catz Code icon">

An unofficial Windows desktop dashboard for [Claude Code](https://docs.claude.com/en/docs/claude-code).
See every Claude Code session grouped by project, keep an eye on your plan limits, run chats, and
answer Claude from your phone.

> **Unofficial.** Catz Code is a community project. It is not made by, affiliated with, or endorsed
> by Anthropic. "Claude" and "Claude Code" are trademarks of Anthropic.

![Catz Code home view (demo data)](docs/screenshot.png)

## Features
- **Home view:** every Claude Code session as a tree, project -> area -> chat. Each row shows its state (needs
  you, working, waiting on something, done, stopped early), model, tokens or cost and running agents. Projects show
  a git pill (changed, to push, to pull), unseen finished chats get a green dot, and projects with no chats fold
  into a row of chips. Search, status filters, J/K keys, group-by and text size in the ••• menu.
- **Your turn:** a line on top of the sidebar for every chat that waits on you, with Allow / Answer / Reply / Open
  right there. Chats end each turn with a hidden state line, so "needs you" vs "waiting on a PR" vs "done" is
  what the chat says, not a guess.
- **Chats:** start and continue chats from the app. It runs your own `claude` CLI (`claude -p`, stream-json),
  with model (plus your own model names), effort, permission mode and extra folders per chat. Each chat runs in
  its own small host process, so restarting or updating Catz Code never stops a running chat. A chat that said
  it is done and has been idle for an hour is closed to free its memory (Settings > General > Chats turns that off);
  it stays in the list and your next message picks it up where it was. Attach files,
  folders and images by dropping them on the window. A message sent to a working chat goes into the turn at once
  and gets a quick side reply. Past 250k context a Compact button shows up.
- **Chat tabs:** **Chat**, **Code** (every file the chat wrote or edited, with a diff; the code streams in live
  while Claude types) and **Console** (its shell commands and their output, drawn as a terminal).
- **Dock:** split, tab and resize panes by dragging, or pop a pane out into its own window.
- **Terminals:** real terminals (ConPTY) that survive restarts. Tick "Run commands in a visible terminal" when you
  start a chat (off by default) and it gets a `terminal` MCP server: its commands run in a terminal you can watch
  and type into.
- **Git pane:** changes and history, commit a subset of files (message drafted from the diff if you set an API
  key), push and pull, switch or create branches, and merge in a side worktree with a preview of conflicts.
- **Linked chats:** let two chats talk to each other, with a message budget so they can't loop forever.
- **Dev board:** a per-project task board kept in `<project>/BOARD.md`, shown as folding columns (Done / Working /
  Next up / Future) or drawn as a metro map. It follows the chat you have open. Plans are `# Feature` headings with stages and steps (refs like `7.2`); each step can list the steps it
  `Needs`, the `Files` it edits, its `Effort`, and a `Not-before:` date. With "Runs by itself" on, the board starts
  every step whose needs are done and whose files are free, each in its own chat, side by side. A step can name a
  `Check:` command: when its chat finishes the board runs it, sends failures back to the same chat as a fix
  prompt, retries one effort level up (then on Opus), then pauses for you. `Checks: shared` runs one slow check at
  a time for every step waiting on it. `Worktree: yes` runs a step in its own git worktree, merged when the check
  passes. Step chats past the board's context cap are told to wrap up and hand the rest to a new step.
- **Optional API key helpers** (Settings > API key, off without a key): a reviewer that decides whether a finished
  step is done, triage of failed checks, a short note on each finished turn, filing chats into areas, stage
  wrap-ups and commit message drafts. A local spend meter with a monthly cap stops them before you overspend. Chats
  can also run on API credit instead of your plan, per chat or by default.
- **MCP servers per project:** pick which of your user MCP servers dashboard chats start (Auto = only those the
  project's chats actually used lately), instead of every chat starting all of them.
- **Saved prompts and search:** prompt chips per project, and full-text search across every chat.
- **Plan limits and usage:** slim 5-hour, weekly and per-model meters in the top bar, a heads-up when you're on
  pace to hit one, and a Usage view with token history (hourly chart, totals up to the last 12 months) that
  outlives Claude Code's transcript cleanup. Each chat can show its cost at API prices or its token count.
- **Phone remote:** projects, chats (Chat / Code / Console), answers and approvals, new chats with attachments,
  boards, areas, links, saved prompts, search and usage from your phone on the same Wi-Fi or over
  [Tailscale](https://tailscale.com). Optional alerts through [ntfy](https://ntfy.sh) (off by default; messages are
  generic unless you turn on names).
- **Extras:** colour themes (Catz, Midnight, Forest, Grape, Rose, Teal & gold, Graphite), Start with Windows, and
  Water Mode, a tongue-in-cheek per-chat tab with a sourced estimate of the water your tokens used.
- **Single small exe**, Rust + egui, no Electron, no background service. All chat hosts share one Windows job with
  a memory cap and below-normal priority, so a runaway chat can't take the PC down.

![Dev board drawn as a metro map (demo data)](docs/board.png)

## Requirements
- Windows 10 or 11.
- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and logged in with **your own** account.
  Catz Code never sees or stores your credentials; it only runs the `claude` command you already have.
- [Rust](https://rustup.rs) (stable) to build, and Node.js for the usage meters.

## Build and run
```
git clone https://github.com/CatzPop/Catz-Code.git
cd Catz-Code
cargo build --release
target\release\catz-code.exe
```
Optional: copy the exe to `bin\Catz Code.exe` inside the repo. That copy updates itself whenever you build a newer
release (tray menu: "Restart to update"), and rolls back if a new build crashes on start. Running chats keep
going through the restart.

### Usage meters
The limit meters read data that Claude Code hands to its status line. Add this to `~/.claude/settings.json`
(use the full path to your clone):
```json
"statusLine": { "type": "command", "command": "node \"C:/path/to/Catz-Code/scripts/statusline.js\"" }
```
The script also prints a short status line in your terminal, so you keep one.

## Phone remote: security
The phone page is plain HTTP on your local network (port 4788), protected by a random key in the link.
**Anyone on the same network who has the link can read your chats, start chats and approve tool use on your PC.**
Use it only on a network you trust, don't share the link or QR code, and turn the phone server off from the tray
when you don't need it. Windows Firewall asks once whether to allow it on private networks. If you use Tailscale,
peers on your tailnet are accepted too, and the pair page shows a second QR code for that address.

## Your data
App state lives in `~/.claude/dashboard/native/`, and the status-line data in `~/.claude/dashboard/status/`.
Your chats go through your own `claude` CLI. Catz Code has no server, account or telemetry of its own. What it sends
itself:
- **Git:** a `git fetch` about every 5 minutes for each project whose branch has a remote, with your own git sign-in.
  It pushes and pulls only when you ask for it.
- **Phone alerts**, if you turn them on: a short message to the ntfy address you typed in.
- **The API key helpers**, if you add a key: they call the Anthropic API with it directly. The key is stored only in
  `~/.claude/dashboard/native/api-key.json` and never shown in full, logged or sent to the phone.
- **The phone page**, while the phone server is on: to the devices that open it with your link (see above).

## Development
- `cargo check`, `cargo test`
- Screenshot without touching a running copy: `catz-code.exe --shot out.png --view home --demo home`
- Self-checks that spend no tokens: `catz-code.exe --phone-selftest`, `--board-selftest`, `--update-selftest`,
  `--host-selftest`, `--term-selftest`, `--termmcp-selftest`
- Code is hand-formatted; please don't run `cargo fmt` on it.
- The app icon is `assets/cat.svg`; `python scripts/make_icon.py` renders the PNG and ICO files from it.

## License
MIT, see [LICENSE](LICENSE).
