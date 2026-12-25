# The rebuild: what the app does now, and what the new one should do

**Not a plan for this app** (user, 2026-12-24, later the same day): Catz Code stays Claude only and is improved, not rebuilt.
Codex and other agents go in a separate app; this list is kept as a starting point for that one.

Draft of 2026-12-24, for the user to correct. Made from the systems guide (`docs/systems`), the README, the UI
rules and the text on the app's buttons and settings. Not a line-by-line read of the code, so small things can be missing.

**You decided**
- A complete rebuild that can run other AI agents, not only Claude.
- One language, Rust, with egui for the desktop.
- The phone keeps a small web page, the one exception to that.

**My plan unless you say otherwise**
- A new app beside this one, which stays in use until the new one can replace it.
- Claude and Codex are both built from the start, so the design can't become Claude-shaped.
- An engine without a window does the work and keeps running when the window closes; the window and phone only draw.
- One database in place of many files.
- **The board, Git pane, terminals, editor and phone come after the first version**, so for a while you use both apps.

**How to read it**
- **Keep**: same behaviour, new code. **Change**: keep the purpose, do it differently. **Drop**: not in the new app.
- **When**: **1** = in the first version you could use every day. **2** = after that.
- To correct a line, name its number: "D9 keep", "C7 drop", "F3 in 1".

## Look at these first
The suggestions most likely to be wrong, because they take something away or depend on how you use the app.

| No. | Suggestion | Why |
|---|---|---|
| D9 | Drop the board's map view | You said the map was one of the parts that confused you; the columns replaced it |
| B7 | Drop "group by status" in the sidebar | "Your turn" on top and the filters already answer that question |
| I6 | Drop the Water tab | A joke feature that needs its own numbers for each AI company's models |
| C15 | Linked chats: later, not first | A lot of rules for one feature; I don't know how often you use it |
| H1 | Reviewer and helpers: any agent or key, not only an Anthropic key | Fits the new idea, but on a plan they would use up plan limits |
| B10 | Areas two levels deep, not five | Five is more than a sidebar shows well, but you may use them |
| E7 | Fold the Activity and Plan views into Chat | You asked for the plan per area on 2026-12-05; it has no tab of its own any more |
| A4 | Sessions from normal terminals: later, not first | Seeing those was the first reason for this app; say so if it still matters to you |
| G3 | The Fable weekly meter: later, not first | You asked for it on 2026-11-18; today it needs a request of its own |
| J1 | The phone works while the engine runs, also with the window closed | On 2026-11-23 you wanted it to stop when the app quits. "Quit" in the tray would still stop it |
| E8 | A chat with a visible terminal: later | Off by default today, and each agent needs its own way to do it |

## A. Agents and the engine
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| A1 | Runs chats with Claude Code only | Change | 1 | One plug-in per agent: Claude and Codex first, others later |
| A2 | Chats run in small host programs and survive restarts, updates and crashes of the app | Keep | 1 | The most important promise of the app |
| A3 | Nothing said is lost or sent twice when the app was away | Keep | 1 | |
| A4 | Shows sessions started in a normal terminal or in the background | Change | 2 | Each agent needs its own way to find them; Claude first |
| A5 | "Continue here": take over a terminal or background session | Keep | 2 | Where the agent can resume a session |
| A6 | Reads Claude's transcript files for everything it shows | Change | 1 | The engine keeps its own history; agent files are only imported |
| A7 | About 20 JSON files for settings and state | Change | 1 | One database |
| A8 | Model list asked from Claude Code, plus your own model names | Change | 1 | Asked from each agent |
| A9 | One memory cap and lower priority for all chats together | Keep | 1 | |
| A10 | Choose MCP servers per project: Auto, On, Off | Change | 2 | Agents set these up differently |
| A11 | Warns when one of its own threads hangs | Keep | 2 | |
| A12 | New: the screens hide what an agent can't do | New | 1 | For example no limit meter for an agent that has no plan limits |
| A13 | New: bring over projects, chats, areas and token history from this app | New | 2 | Needed before switching over |

## B. Sidebar and home
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| B1 | Tree: project, area, chat | Keep | 1 | |
| B2 | "Your turn" lines on top, with Allow, Answer, Reply and Open | Keep | 1 | The reason the app exists |
| B3 | States: your turn, working, waiting, done, stopped, closed | Keep | 1 | |
| B4 | Each chat ends its turn with a hidden line saying what it needs | Change | 1 | Same idea, told to each agent in its own way |
| B5 | A small AI call reads the end of a turn when that line is missing | Change | 2 | Same, with a model you pick |
| B6 | Green dot on finished chats you haven't looked at | Keep | 1 | |
| B7 | Group by status instead of by project | Drop | | See the top list |
| B8 | Filters: all, needs me, working; hide closed; one project only | Keep | 1 | |
| B9 | Name search, and full-text search in every chat | Keep | 1 | Text search gets simpler with one database |
| B10 | Areas, up to five levels deep | Change | 1 | I'd allow two levels. See the top list |
| B11 | Chats filed into areas by matching words, or by a small AI call | Keep | 2 | Filing by hand is in 1 |
| B12 | Projects without chats folded at the bottom, last used first | Keep | 1 | |
| B13 | Order projects by dragging; rename; remove from the list | Keep | 1 | |
| B14 | Text size and width of the sidebar | Keep | 1 | Text size for the whole app, not only the sidebar |
| B15 | Condense: fold each area's chats into one line | Keep | 2 | |
| B16 | Home page: working now, pick up, ready to start, not on GitHub | Keep | 2 | |
| B17 | Add a project; can also write starting files for it | Change | 1 | Adding is in 1. Starting files later, for each agent (`CLAUDE.md`, `AGENTS.md`) |
| B18 | Pause all chats | Keep | 1 | |
| B19 | One number beside each chat: cost or tokens | Keep | 1 | Needs price lists for each company |
| B21 | A working chat's line says "writing", "testing", "building 41%", "2nd in line" | Keep | 2 | Build progress comes from this PC's own build queue |
| B20 | New: a small mark showing which agent runs the chat | New | 1 | |

## C. Chats
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| C1 | Start, continue, stop, close, reopen and delete chats | Keep | 1 | |
| C2 | New chat opens empty: project, area, model, permissions, effort | Change | 1 | Plus the agent |
| C3 | Text appears while it is written | Keep | 1 | |
| C4 | Permission cards: allow, always, deny with a reason; question cards | Keep | 1 | Buttons follow what the agent offers |
| C5 | Permission modes: auto, edits ok, ask first, plan only | Change | 1 | The same four words, matched to each agent's own settings |
| C6 | Change model, effort, permissions or folders in a running chat | Keep | 1 | |
| C7 | Message to a working chat goes in at once, plus a quick side reply | Change | 2 | In 1 the message goes in or waits. Side replies only where the agent can do it |
| C8 | Queue a message for after the turn; the queue survives a restart | Keep | 1 | |
| C9 | Attach images, files and folders by drop, paste or picker | Keep | 1 | |
| C10 | Extra folders for a chat | Keep | 1 | |
| C11 | Tool steps folded into one line; a "files changed" line | Keep | 1 | |
| C12 | Chat names made by a small AI call; a name you type wins | Keep | 1 | With a model you pick |
| C13 | Compact button for long chats | Keep | 2 | Where the agent has it |
| C14 | Saved prompts, for all projects or one | Keep | 2 | |
| C15 | Linked chats that message each other, with a budget | Keep | 2 | See the top list. Could link a Claude and a Codex chat |
| C16 | Slash command suggestions | Change | 2 | From each agent's own list |
| C17 | Subagents shown as running or finished | Keep | 2 | Where the agent has them |
| C18 | Push and merge entries that ask the chat to do the git work | Keep | 2 | |
| C19 | A recap of one or two sentences on a finished turn | Keep | 2 | Part of the helpers, H1 |
| C20 | Open a chat in a terminal or on claude.ai | Change | 2 | Terminal for each agent; claude.ai for Claude only |
| C21 | New: hand a chat over to another agent with a summary | New | 2 | An agent can't resume another agent's session, so it starts fresh from the summary |

## D. Dev board
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| D1 | The board is `BOARD.md` in the project folder | Keep | 2 | Readable by you and any agent; today's boards keep working |
| D2 | Features, stages, steps, `Needs`, `Files`, `Effort`, `Not-before`, `Area` | Keep | 2 | |
| D3 | `Agent:` line on a step | Change | 2 | Means a Claude Code agent file today. A new line is needed for Claude or Codex, plus the model |
| D4 | Four folding columns: Done, Working, Next up, Future | Keep | 2 | |
| D5 | Runs by itself: starts every step that can start | Keep | 2 | |
| D6 | Runs each step's check, sends failures back, tries harder, then pauses | Change | 2 | "Harder" is a ladder per agent, and can end at another agent |
| D7 | Shared checks, clean copy, whose fault a failure is | Keep | 2 | |
| D8 | Reviewer that decides whether a step is done | Change | 2 | Can be another agent than the one that did the work |
| D9 | Map view of the board | Drop | | See the top list |
| D10 | Steps in their own git worktree, merged after the check | Keep | 2 | |
| D11 | Continues chats after a plan limit resets | Change | 2 | Or moves the step to an agent that has room, if you allow it |
| D12 | Holds back when Windows is low on memory | Keep | 2 | |
| D13 | Context cap that tells long step chats to wrap up | Keep | 2 | Size per model |
| D14 | Steps that wait for your word, "Needs your OK" | Change | 2 | The step says what the question is, with buttons to answer |
| D15 | Plan box that writes steps; Regroup; clear finished steps | Keep | 2 | |
| D16 | Drag cards between columns | Keep | 2 | |
| D17 | The board follows the chat you open | Keep | 2 | |
| D18 | A summary when a stage is finished | Keep | 2 | Part of the helpers, H1 |

## E. Code, console and terminals
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| E1 | Code tab: the files the chat edited, with what changed | Keep | 1 | |
| E9 | Code editor in that tab: whole file, colours, find, undo, save | Keep | 2 | Built on 2026-12-24 at your request, on egui, so its code may be worth reusing |
| E10 | The project's file tree beside the edited files | Keep | 2 | Goes with E9 |
| E11 | A file that both you and the chat changed: neither is overwritten | Keep | 2 | Goes with E9 |
| E2 | Code streams in while it is written; Follow goes from file to file with the agent | Keep | 2 | Only as live as the agent's own output |
| E3 | Console tab: the chat's commands and their output | Keep | 1 | |
| E4 | Knows which chat changed which file | Keep | 2 | The Git pane and the board depend on it |
| E5 | Real terminals that survive restarts | Keep | 2 | |
| E6 | Copy, scrollback, mouse and full-screen programs in terminals | Keep | 2 | |
| E7 | Activity and Plan views of a chat | Change | 2 | No longer in the tab row today. See the top list |
| E8 | A chat whose commands run in a terminal you can watch and type in | Keep | 2 | See the top list |

## F. Git
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| F1 | A line per project: changed, to push, to pull | Keep | 1 | |
| F2 | Quiet fetch every 5 minutes | Keep | 2 | |
| F3 | Git pane: files grouped by chat, tick, commit, diff | Keep | 2 | |
| F4 | Push, pull, merge with a preview, switch and create branches, undo the last commit | Keep | 2 | Never forced |
| F5 | History | Keep | 2 | |
| F6 | Commit message drafted from the diff | Keep | 2 | Part of the helpers, H1 |
| F7 | Asks once before running git in a folder | Keep | 1 | Safety: a repository can name programs that git runs |

## G. Limits and usage
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| G1 | Meters for the 5-hour, weekly and per-model limits | Change | 1 | Per agent. I'd show only agents you use, the fullest first |
| G2 | Limits read through a status-line script | Change | 1 | From the chats themselves where possible, so there is nothing to set up |
| G3 | A tiny Fable request now and then to read its limit | Change | 2 | Today there is no other way to read it. See the top list |
| G4 | Forecast: "full in 1 to 1.5 h" | Keep | 2 | |
| G5 | Usage page: hour to 12 months, by project and model | Change | 2 | Also by agent |
| G6 | Token history kept after Claude deletes its transcripts | Keep | 1 | Comes with the engine's own history |

## H. Helpers and money
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| H1 | Helpers on an Anthropic API key: reviewer, triage of failed checks, recap, second look at a "done", filing, summaries, drafts | Change | 2 | Any agent or key, picked per helper. See the top list |
| H2 | Monthly spending cap, reserved before each call | Keep | 2 | One cap over all keys |
| H3 | Chats on API credit instead of the plan | Change | 2 | For each agent that allows it |
| H4 | Keys never shown, logged or sent to the phone | Keep | 1 | I'd store them with Windows' own encryption instead of a plain file |

## I. Window and look
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| I1 | Panes: split, tabs, resize, drag, pop out into a window | Change | 1 | Split, tabs and resize in 1; pop-out in 2 |
| I2 | Plain black, amber only for "your turn", one main button colour | Keep | 1 | Your choice of 2026-12-21, unless you want a new look |
| I3 | Seven dark themes | Keep | 2 | Easy once every colour comes from the design kit |
| I4 | Settings window | Keep | 1 | Plus a page per agent |
| I5 | Keyboard: next and previous chat, new chat, search | Change | 1 | More of it, with one list of all shortcuts |
| I6 | Water tab | Drop | | See the top list |
| I7 | Public mode: made-up projects while you share your screen | Keep | 2 | |
| I8 | Soft chime when a chat needs you or finishes; no popups | Keep | 1 | Your choice of 2026-11-19 |
| I9 | New: a design kit and a gallery screen of every part | New | 1 | Built before the first real screen |

## J. Phone
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| J1 | Web page on the home network or Tailscale, paired by QR code | Keep | 2 | |
| J2 | Home, chats, board and usage; answer, approve, send, start chats | Keep | 2 | |
| J3 | Send photos and files | Keep | 2 | |
| J4 | Alerts through ntfy, without names unless you allow it | Keep | 2 | |
| J5 | Only home network and Tailscale, secret token, size limits, off switch | Keep | 2 | Every guard stays |
| J6 | Asks for news every 2.5 seconds | Change | 2 | The engine sends changes as they happen |

## K. Running and updating
| No. | Today | New app | When | Note |
|---|---|---|---|---|
| K1 | Tray icon, start with Windows, one copy at a time | Keep | 1 | |
| K2 | A new build is picked up on restart; a bad one is rolled back | Keep | 2 | |
| K3 | Starts again by itself after a crash | Keep | 2 | |
| K4 | Screenshots and self-tests without a window or tokens | Keep | 1 | How the look gets checked while building |
| K5 | Old "ClaudeDashboard" names inside Windows | Drop | | New names, so the old and new app can run side by side |
| K6 | Windows only | Keep | 1 | The engine should not make other systems impossible, but nothing is built for them |

## What the first version adds up to
Claude and Codex chats that survive restarts, the sidebar with "Your turn", approvals, the Code and Console tabs,
search, limits, and split panes. No board, Git pane, terminals, editor or phone yet, so for a while both apps are in use.
They must not run the same chat at once: a chat belongs to the app that started it until A13 brings it over.

## Rules to carry over
These were learned the hard way and hold for any design.
1. Never stop a chat, whatever happens to the app.
2. One picture of the state; the window and the phone only draw it.
3. The window never waits for a file, git or a lock.
4. "Couldn't read" is not "empty": never write over something that couldn't be read.
5. A wrong guess may cost you a look, never hide a question.
6. Never force: no forced push, no forced delete.
7. Skip work that didn't change instead of looking less often.
8. Nothing the app or its tests do comes in front of your window.

## Still to find out
- What Codex really sends for approvals, limits, resuming and messages during a turn. Every "where the agent can" above depends on it.
- Which other agents you want after these two.
- What bugs you most about the current app.
