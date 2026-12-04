# Catz Code

<img src="assets/cat-512.png" width="96" align="right" alt="Catz Code icon">

An unofficial Windows desktop dashboard for [Claude Code](https://docs.claude.com/en/docs/claude-code).
See every Claude Code session grouped by project, keep an eye on your plan limits, run chats, and
answer Claude from your phone.

> **Unofficial.** Catz Code is a community project. It is not made by, affiliated with, or endorsed
> by Anthropic. "Claude" and "Claude Code" are trademarks of Anthropic.

![Catz Code overview (demo data)](docs/screenshot.png)

## Features
- **All sessions in one place:** a tray app and window that group every Claude Code session by project,
  show who needs you (permission prompts, questions) and who is still working.
- **Plan limits:** live 5-hour, weekly and per-model weekly meters, with a heads-up when you're on pace to hit one.
- **Chats:** start and continue chats from the app. It runs your own `claude` CLI (`claude -p`, stream-json),
  with model, permission mode and extra folders per chat.
- **Phone remote:** read chats, reply, start chats and approve tool use from your phone on the same Wi-Fi.
- **Task boards:** a simple per-project board kept in `<project>/BOARD.md` for work that spans sessions.
- **Game mode:** an optional space view of the same data: your plan limits as a black hole, projects as stars,
  chats as orbiting planets, board steps as constellations. Click a planet to open the chat beside the scene.
  It is also a small idle empire fed by real work (finished chats, edits, board steps, quick answers): pick tech, answer
  events, claim stars, build, lead fleets and pass the weekly vote. It never pops up, makes sound or takes focus.

  ![Catz Code game mode (demo data)](docs/screenshot-game.jpg)
- **Single small exe**, Rust + egui, no Electron, no background service.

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
release (tray menu: "Restart to update"), and rolls back if a new build crashes on start.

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
- Screenshot without touching a running copy: `catz-code.exe --shot out.png --view overview --demo many`
- Self-checks that spend no tokens: `catz-code.exe --phone-selftest`, `catz-code.exe --update-selftest`
- The app icon is `assets/cat.svg`; `python scripts/make_icon.py` renders the PNG and ICO files from it.

## License
MIT, see [LICENSE](LICENSE).
