# Catz Code

<img src="assets/cat-512.png" width="96" align="right" alt="Catz Code icon">

An unofficial Windows desktop dashboard for [Claude Code](https://docs.claude.com/en/docs/claude-code).
See every Claude Code session grouped by project, keep an eye on your plan limits, run chats, and
answer Claude from your phone.

> **Unofficial.** Catz Code is a community project. It is not made by, affiliated with, or endorsed
> by Anthropic. "Claude" and "Claude Code" are trademarks of Anthropic.

![Catz Code home view (demo data)](docs/screenshot.png)

## Features
- **Home view:** every Claude Code session as a tree, project -> area -> chat, with lines showing which chats
  need you (permission prompts, questions), which are working and which are done. Search, status filters and
  J/K keys to move through it. Finished chats are filed into areas by title and first message.
- **Inspector:** pick a chat to answer its question or approval right there, reply, or open it. Tabs for
  **Activity** (last action, model, tokens, context, branch), **Console** (the shell commands it ran, with what
  is running now pinned on top) and **Plan** (a plan per area, with a "plan next part" prompt).
- **Chats:** start and continue chats from the app. It runs your own `claude` CLI (`claude -p`, stream-json),
  with model, effort, permission mode and extra folders per chat. Each chat runs in its own small host
  process, so restarting or updating Catz Code never stops a running chat.
- **Linked chats:** let two chats talk to each other, with a message budget so they can't loop forever.
- **Dev board:** a per-project task board kept in `<project>/BOARD.md`, drawn as a metro map. Steps are grouped
  in stages; each step can list the steps it `Needs`, the `Files` it edits and its `Effort`. With
  "Runs by itself" on, the board starts every step whose needs are done and whose files are free, each in its
  own chat, side by side, and pauses when your 5-hour limit runs low. A step can name a `Check:` command: when its
  chat finishes the board runs it, sends failures back to the same chat as a fix prompt, retries one effort level
  up, then pauses for you. `Worktree: yes` runs a step in its own git worktree: its branch is merged when the check
  passes, and the worktree and branch are removed once you delete the finished step's chat. Steps and areas show
  their token totals.
- **Changed files:** each chat lists the files it touched (flagging those outside its step's `Files`) with a diff.
- **Saved prompts and search:** prompt chips per project, and full-text search across every chat.
- **Plan limits and usage:** slim 5-hour, weekly and per-model meters in the top bar (click for the full ring
  tiles), a heads-up when you're on pace to hit one, and a Usage view with token history (hourly chart,
  totals up to the last 12 months) that outlives Claude Code's transcript cleanup.
- **Phone remote:** projects, chats, answers and approvals, new chats, boards (run, retry, plan, check results),
  areas, links, console, changed files, saved prompts, search and usage history from your phone on the same Wi-Fi.
  Optional alerts through [ntfy](https://ntfy.sh) (off by default; messages are generic unless you turn on names).
- **Single small exe**, Rust + egui, no Electron, no background service.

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
when you don't need it. Windows Firewall asks once whether to allow it on private networks.

## Your data
App state lives in `~/.claude/dashboard/native/`, and the status-line data in `~/.claude/dashboard/status/`.
Catz Code sends nothing anywhere itself; everything goes through your own `claude` CLI.

## Development
- `cargo check`, `cargo test`
- Screenshot without touching a running copy: `catz-code.exe --shot out.png --view home --demo home`
- Self-checks that spend no tokens: `catz-code.exe --phone-selftest`, `--board-selftest`, `--update-selftest`,
  `--host-selftest`
- The app icon is `assets/cat.svg`; `python scripts/make_icon.py` renders the PNG and ICO files from it.

## License
MIT, see [LICENSE](LICENSE).
