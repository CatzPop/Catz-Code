# Plan
- [x] 1. `save.rs`: `Save` struct (matter, lifetime score, per-system upgrade levels by project path), load/save to the game folder with tmp+rename, corrupt file moved aside, unit tests (use a temp dir, path injectable).
- [x] 2. Wire Save into GameView: load on first draw, `score` becomes lifetime matter earned; throttled save (every ~10 s when dirty).
- [x] 3. `economy.rs`: pure fn income from events (packet tokens, chat done, step done) with tests; Matter counter in the title.
- [x] 4. Upgrade catalogue (`upgrades.rs`): data table, cost curve, effect lookup, tests.
- [x] 5. Click a star: small panel listing its upgrades with cost, buy button (Matter), hit-testing tested via layout fn.
- [x] 6. Visual effect of Beacon/Observatory/Shipyard levels on the star (rings, brighter bursts, extra ships).
- [x] 7. Attention combo: multiplier rises when a "needs you" chat is answered fast, shown in the HUD.
- [x] 8. Wonders: fully lit constellation grants a permanent bonus and a halo; saved.
- [x] 9. Hole flare + "burn bright" toggle tied to 5h/week %.
- [x] 10. Balance sim test (fake work day) so upgrades pace sensibly; tune costs.
- [x] 11. Narrow-size layout pass (shots at 1000x600, 800x500, 2200x1200), fix overlaps.
- [x] 12. Beacon (token Matter), Observatory (step Matter) and Shipyard (chat Matter) now really boost income per system (`balance::system_extra`); panel blurbs should state the real effect.
- [x] 13. Panel: show the exact effect (e.g. "+30% Matter from tokens here") and next-level preview in each upgrade row.
- [x] 14. Add the new perks to the balance sim (per-system bonuses) and retune costs so a year still maxes 3 systems.
- [x] 15. Matter "+N" floating text above the hole/star when income lands.
- [x] 16. Fourth system upgrade "Relay": raises the attention combo window for that system's chats.
- [x] 17. Milestone toasts at lifetime Matter thresholds (100, 1k, 10k) shown in the HUD.
- [x] 18. Split lib.rs: events() moved to events.rs (lib.rs 754 -> 685 lines).
- [x] 19. Split lib.rs further: effects(), system(), systems() moved to scene.rs (lib.rs 685 -> 495).
- [x] 20. Relay star visual: diamond nodes on a faint ring (`perks::relay`), shown in `--perks` demo.
- [x] 21. Stats panel (toggle in HUD): lifetime Matter, chats finished, steps done, best combo, saved in `Save`.
- [x] 22. Wonder gallery: small row of earned Wonders (project names) under the HUD.
- [x] 23. Daily streak: consecutive days with Matter earned, shown in HUD, saved.
- [x] 24. Global upgrade "Telescope": reveals dim far constellations on stars (cosmetic + small step bonus).
- [x] 25. Hover tooltip on a star: system name, upgrade levels (Matter/hour estimate dropped: no honest source).
- [x] 26. Ambient shooting stars that scale with lifetime Matter tier (nebula drift not done).
- [x] 27. Re-run balance sim with Relay/Telescope and retune (Telescope added to sim, no retune needed; Relay has no Matter effect so stays unbought).
- [x] 28. Context pressure: planets of chats with context >= 80% wear a dashed amber ring (`pressure.rs`, tested).
- [x] 29. Context-pressure line in the planet hover/tooltip and a small "N chats near full" HUD note.
- [x] 30. Relay panel text shows the real fast-reply window in seconds (effect already real in events.rs), tested.
- [x] 31. Nebula drift: slow coloured clouds in the backdrop that grow with lifetime Matter tier.
- [x] 32. Hole "mass" ring count grows with lifetime Matter tier (cosmetic prestige feel).
- [x] 33. Achievements list (first wonder, 7-day streak, 10 steps in a day) in the stats panel, saved.
- [x] 34. Shots at 1000x600 and 800x500 with all new visuals; fix overlaps.
- [x] 35. Chat-finished sparks: ring of gold sparks on the planet when a chat goes Busy->Ready (`FxKind::Done`).
- [x] 36. Daily steps goal: small progress bar under the HUD (target 5 steps/day from `steps_day_n`), saved achievement-style.
- [x] 37. Eclipse corona: when week_pct >= 90 the hole gets a thin white corona ring (pure fn, tested).
- [x] 38. Wonder halo pulse when a new Wonder is earned (one-off expanding ring over the star).
- [x] 39. Stats panel: show days played (distinct days with income) and best streak.
- [x] 40. Roster card shows a tiny gold dot for chats that finished in the last minute.
- [x] 41. Re-run shots at 800x500/1000x600/2200x1200 and fix overlaps from tasks 36-40 (only a constellation label grazes the goal bar at 800x500; left).
- [x] 42. Run the full check/test (green: 68 tests) and add new tasks below.
- [x] 43. Achievement toast: a blue pill in the HUD when an achievement is newly earned (`achievements::fresh`, tested).
- [x] 44. More achievements: add "First chat finished", "100 chats finished", "1M Matter", "30 days played".
- [x] 45. Ship trails: faint fading trail behind ships on lanes (done as a trail behind busy/needs-you chat ships; `paint::trail`).
- [x] 46. Sector events: occasional meteor shower over a random system giving a small one-off Matter bonus (pure fn, tested, only fires while on screen).
- [x] 47. Panel keyboard hints: Esc closes panel/stats card (egui key read, not synthetic).
- [x] 50. Cleanup session: no dead code or warnings, all files < 500 lines; added tests (hidden/unready scene scores nothing, full stats rows).
- [x] 48. Stats panel: show lifetime tokens fed and Wonders count.
- [x] 49. Shots at 800x500/1000x600/2200x1200 reviewed (constellation label still grazes the goal bar at 800x500; left, cosmetic).
- [x] 51. HUD subtitle shows Matter income "+N/min" over the last 5 minutes (`rate.rs`, tested).
- [x] 52. Fix constellation label grazing the daily goal bar at 800x500.
- [x] 53. Stats card: show best Matter/min seen (saved).
- [x] 54. Hover on the HUD Matter counter shows the rate and the next milestone.
- [x] 55. Idle hint: when no chats exist, a faint "start a chat to feed the hole" note near the hole.
- [x] 56. Wonder bonus preview in a system's upgrade panel (what finishing the board gives).
- [x] 57. Shots at 800x500/1000x600/2200x1200 and fix overlaps.
- [x] 58. Cleanup session S60: audit clean, added events token-delta/fx-cap test.
- [x] 59. Draw the 5H/WEEK labels after systems/effects so lanes and ships never cover them (`paint::hole_labels`).
- [x] 60. Weekly goal: a second goal bar (steps this week) beside the daily one, saved, with an achievement.
- [x] 61. Matter spent counter in the stats card (lifetime spent on upgrades), saved.
- [x] 62. "Prestige" hint: when all upgrades on a system are maxed, show a gold crown on its star.
- [x] 63. Hover on a Wonder in the gallery shows project name and bonus.
- [x] 64. Comms log entries colour-coded by level, errors/needs-you first.
- [x] 65. Shots at 800x500/1000x600/2200x1200, fix overlaps.
- [x] 66. Stats card: best steps in a day / week rows.
- [x] 67. Hover on the STATS pill hints "click for lifetime numbers".
- [x] 68. Achievement "7-day streak" and "30-day streak".
- [x] 69. Hole tooltip: hover the black hole shows 5h and week percent plus reset hint.
- [x] 70. Upgrade panel: show Matter cost of the next level greyed when unaffordable with how much is missing.
- [x] 71. Shots at 800x500/1000x600/2200x1200, fix overlaps (stats card went two-column when short; drawn over goal bars).
- [x] 72. Achievement "Big spender" (1k Matter spent on upgrades).
- [x] 73. Achievement "Maxed system" (first system with every upgrade maxed / crown).
- [x] 74. Achievement "Night owl": finish a chat between 00:00 and 05:00 (needs a saved flag).
- [x] 75. Comms: collapse repeated identical lines ("x3") so the log is less noisy.
- [x] 76. Planet labels ("Chat number 9") avoid overlapping ships/other labels near a crowded star. (N/A: planets have no always-on label, names only show in the hover tooltip and roster.)
- [x] 77. Stats card: show achievements earned count "n/12" in the header. (Already done: "ACHIEVEMENTS n/total" in stats.rs.)
- [x] 78. Shots at 800x500/1000x600/2200x1200, fix overlaps. (Only WEEK label grazes Website "3/10 stars lit" at 800x500; left.)
- [x] 79. At small sizes nudge hole_labels (5H/WEEK) off system captions when they intersect.
- [x] 80. Also let hole_labels dodge the "next step" title text (WEEK label now grazes Blog's "4. Step 4" at 800x500).
- [x] 81. Dark backing pill behind the next-step title so lanes/ships never make it hard to read.
- [x] 82. Next-step title: if it still collides with another system's caption, flip it below its star.
- [x] 83. Roster cards: tiny dot showing the chat's project colour at the left edge (readable when the project name is cut). (N/A: every card already has a 4px project-colour bar on its left edge, paint.rs roster.)
- [x] 84. Comms log: hover a line shows the full text (long tool names are cut).
- [x] 85. Achievement "Full house": all systems have at least one live chat at once.
- [x] 86. Stats card: lifetime chats finished row (saved). (N/A: "Chats finished" row already in stats.rs, backed by saved chats_done.)
- [x] 87. Shots at 800x500/1000x600/2200x1200, fix overlaps.
- [x] 88. Achievement "100 steps done" (lifetime board steps, from saved steps_done).
- [x] 89. Achievement "Five-system empire": 5+ projects seen at once (needs a saved flag).
- [x] 90. Achievement "Rich" (hold 10k Matter unspent at once).
- [x] 91. Comms: "needs you" rows get a soft pulse so they stand out.
- [x] 92. Stats card: show lifetime tokens fed as K/M/B short form if not already.
- [x] 93. Shots at 800x500/1000x600/2200x1200, fix overlaps (Chat number labels near Roblox obby star overlap ship).
- [x] 94. Achievement "100M Matter" (lifetime).
- [x] 95. Achievement "Combo of 10" (best_combo).
- [x] 96. Achievement "1000 chats finished".
- [x] 97. Achievement "500 steps done".
- [x] 98. Stats card: achievements wrap into two columns when the list passes 20 entries at tall sizes.
- [x] 99. Shots at 800x500/1000x600/2200x1200, fix overlaps (Step 4 label vs Blog lane at 1600x900).
- [x] 100. Achievement "1B Matter" (lifetime).
- [x] 101. Achievement "100-day streak" (best_streak).
- [x] 102. Achievement "100 days played".
- [x] 103. Achievement "Big spender II (100k spent)".
- [x] 104. Achievement "50 steps in a day".
- [x] 105. Shots at 800x500/1000x600/2200x1200, fix overlaps.
- [x] 106. Achievement "1000 steps done" (steps_done).
- [x] 107. Achievement "250 chats finished".
- [x] 108. Hole tooltip: show how many Matter per hour the current rate would earn.
- [x] 109. Comms: a "Wonder lit" line in the log when a constellation completes (if missing).
- [x] 110. Stats card: best rate row shows when it was set (day count).
- [x] 111. Achievement "10 wonders" (wonders.len()).
- [x] 112. Shots at 800x500/1000x600/2200x1200, fix overlaps. (Only the "+8" float touches the Space shooter caption at 1000x600; transient, left.)
- [x] 113. Achievement "2000 steps done" (steps_done).
- [x] 114. Achievement "500 chats finished".
- [x] 115. Achievement "100 wonders-free" placeholder removed; instead: Stats card shows Wonders needed for next achievement.
- [x] 116. Float "+N" text nudges clear of the system caption.
- [x] 117. Shots at 800x500/1000x600/2200x1200, fix overlaps. (Seen: "+8" float touches Space shooter caption at 800x500; WEEK pill touches a step label; left.)
- [x] 118. Achievement "5000 steps done" (steps_done).
- [x] 119. Achievement "1000 chats finished" (chats_done). (Already existed.)
- [x] 120. Milestone marks: add 100B lifetime Matter mark + label test.
- [x] 121. Achievement "25 wonders" (wonders.len()).
- [x] 122. Stats card: show lifetime Matter next-milestone row.
- [x] 123. Achievement "5000 chats"-free: "10000 steps done" (steps_done).
- [x] 124. Shots at 800x500/1000x600/2200x1200, review overlaps. (Seen: "+8" gain float still near Space shooter caption at 800x500; "4. Step 4" label sits on the Blog trail at 2200x1200; both minor.)
- [x] 125. Nudge step label away from the comet trail when it overlaps (Blog at 2200x1200).
- [x] 126. Achievement "50 wonders" (wonders.len()).
- [x] 127. Achievement "20000 steps done" (steps_done).
- [x] 128. Achievement "100 steps in a day" (best_steps_day).
- [x] 129. Achievement "200 days played" (days_played).
- [x] 130. Achievement "10B Matter" (lifetime).
- [x] 131. Achievement "Big spender III (1M spent)" (spent).
- [x] 132. Achievement "Combo of 20" (best_combo).
- [x] 133. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 134. WEEK/5H pills dodge the next-step node circles (node rect added to captions).
- [x] 135. Float "+N" text avoids captions at small sizes (use dodge_y with captions).
- [x] 136. Achievement "300 days played" (days_played).
- [x] 137. Achievement "Combo of 30" (best_combo).
- [x] 138. Achievement "5000 chats finished".
- [x] 139. Shots at 800x500/1000x600/2200x1200, review overlaps. (No new overlaps seen.)
- [x] 140. Achievement "100B Matter" (lifetime).
- [x] 141. Achievement "Big spender IV (100M spent)" (spent).
- [x] 142. Achievement "100 wonders" (wonders.len()).
- [x] 143. Achievement "50000 steps done" (steps_done).
- [x] 144. Achievement "500 days played" (days_played).
- [x] 145. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 146. Achievement "1T Matter" (lifetime).
- [x] 147. Achievement "Big spender V (1B spent)" (spent).
- [x] 148. Achievement "Combo of 40" (best_combo).
- [x] 149. Achievement "10000 chats finished".
- [x] 150. Achievement "1000 days played" (days_played).
- [x] 151. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 152. Achievement "10T Matter" (lifetime).
- [x] 153. Achievement "Big spender VI (10B spent)" (spent).
- [x] 154. Achievement "Combo of 50" (best_combo).
- [x] 155. Achievement "100000 steps done" (steps_done).
- [x] 156. Achievement "2000 days played" (days_played).
- [x] 157. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 158. Fix: system caption gap below escort ships at small sizes (14 -> 18 px).
- [x] 159. Dropped "Planet census" (needs a new save field, 100 live chats unrealistic); did "Big spender VII (100B spent)" instead (was 163).
- [x] 160. Stats panel: show best combo and days played rows if missing.
- [x] 161. Toast when a Wonder is completed shows the project name.
- [x] 162. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 163. Done in 159.
- [x] 164. Fix: system caption gap 18 -> 22 px (escort ship touched caption at 800x500).
- [x] 165. Shots at 800x500/1000x600/2200x1200, confirm no caption/ship overlap and no new overlaps.
- [x] 166. Audit tests: add a layout test that captions never overlap each other at 5 sizes.
- [x] 167. Audit: confirm save.rs handles unparsable save (move aside) with a test.
- [x] 168. Cleanup audit (files <500 lines, no runtime unwrap, no warnings).
- [x] 169. Review GAME.md vs. implemented features; update the doc.
- [x] 170. Achievement "Combo of 60" (best_combo).
- [x] 171. Achievement "20T Matter" (lifetime).
- [x] 172. Achievement "Big spender VIII (1T spent)" (spent).
- [x] 173. Achievement "3000 days played" (days_played).
- [x] 174. Achievement "200000 steps done" (steps_done).
- [x] 175. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 176. Achievement "50T Matter" (lifetime).
- [x] 177. Achievement "Combo of 70" (best_combo).
- [x] 178. Achievement "Big spender IX (10T spent)" (spent).
- [x] 179. Achievement "20000 chats finished" (chats_done).
- [x] 180. Achievement "4000 days played" (days_played).
- [x] 181. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 182. Achievement "100T Matter" (lifetime).
- [x] 183. Achievement "Combo of 80" (best_combo).
- [x] 184. Achievement "Big spender X (100T spent)" (spent).
- [x] 185. Achievement "300000 steps done" (steps_done).
- [x] 186. Achievement "5000 days played" (days_played).
- [x] 187. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 188. Achievement "200T Matter" (lifetime). (1000x600 '+N' float vs caption already fixed by dodge_y, verified.)
- [x] 189. Achievement "Combo of 90" (best_combo).
- [x] 190. Achievement "Big spender XI (200T spent)" (spent).
- [x] 191. Achievement "25000 chats finished" (chats_done).
- [x] 192. Achievement "6000 days played" (days_played).
- [x] 193. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 194. Achievement "Combo of 100" (best_combo).
- [x] 195. Achievement "400000 steps done" (steps_done).
- [x] 196. Achievement "500T Matter" (lifetime).
- [x] 197. Achievement "Big spender XII (500T spent)" (spent).
- [x] 198. Achievement "50000 chats finished" (chats_done).
- [x] 199. Achievement "7000 days played" (days_played).
- [x] 200. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 201. Stats card lists only the last 3 earned + next 8 unearned achievements (header keeps n/total); list was 90+ rows.
- [x] 202. Stop adding threshold achievements; show "next goal" progress ("n to go") for the first unearned number achievement in the stats card.
- [x] 203. Demo flag to open the stats card in `--shot` so the card can be reviewed.
- [x] 204. Review stats card shot at 800x500 and 1600x900, fix overlaps.
- [x] 205. Hover a system star: tooltip with its upgrade levels and board progress. (Already in lib.rs Hit::Star.)
- [x] 206. Roster: tooltip with full chat name on hover for truncated names. (Already in lib.rs Hit::Chat: bold full name first line.)
- [x] 207. Roster note leads with "N need you" (pressure::hud_line).
- [x] 208. Colour the "need you" part of the roster note in the attention colour, context part dim.
- [x] 209. Click the roster note to jump the selection to the first "needs you" chat.
- [x] 210. Hole tooltip: add "N chats waiting on you".
- [x] 211. Comms log: pin "needs you" lines at the top regardless of age. (Already done: `paint::comms_order`, test `comms_failed_and_you_first`.)
- [x] 212. Shots at 800x500/1000x600/2200x1200, review overlaps (note vs roster). (Only nit: at 800x500 the roster note end touches the "Roblox obby" system label.)
- [x] 213. Roster note lifts above a system caption it would touch (800x500 Roblox obby), upward only.
- [x] 214. Test: pure fn `lift_above(rect, avoid) -> f32` moved out of lib.rs into paint.rs with unit tests (up only, 12 steps).
- [x] 215. Hover on a roster "need you" note shows which chats (names) wait.
- [x] 216. Needs-you planets get a slow pulsing halo so they stand out from far away.
- [x] 217. Hole tooltip: show lifetime Matter tier name.
- [x] 218. Comms log: click a line opens that chat (GameAction::Chat), if rows carry session ids.
- [x] 219. Shots at 800x500/1000x600/2200x1200, review overlaps. (Nits: at 800x500 comms panel is close to the BURN BRIGHT/STATS buttons and "Catz Code" step label sits tight under the steps bars; at 2200x1200 the orbiting-chat name label "Chat number 4" overlaps its ship.)
- [x] 220. Orbit chat name labels: offset away from the ship so text never overlaps it.
- [x] 221. Hover the roster "+N more" card: tooltip lists the hidden chat names (`paint::more_card`, tested).
- [x] 222. Click the "+N more" card to select/open the first hidden needs-you chat (or the first hidden chat).
- [x] 223. Comms panel vs BURN BRIGHT/STATS buttons: widen the gap at widths < 900.
- [x] 224. Next-step label "Catz Code" tight under the step bars at 800x500: nudge down.
- [x] 225. Hole tooltip: add "next tier at N Matter" line.
- [x] 226. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 227. Comms header shows "COMMS · N need you" when chats wait (paint::comms_title, tested).
- [x] 228. Hole tooltip: add tokens fed today.
- [x] 229. System caption tooltip: list owned upgrades and levels.
- [x] 230. Roster card: tooltip with project and last activity when the name is cut.
- [x] 231. Toast when a Wonder completes shows project name.
- [x] 232. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 233. Lane glow should not cross system name captions (Space shooter at 1000x600): draw captions on a dark pill or after lanes.
- [x] 234. At 800x500 the "N need you" strip overlaps Roblox obby caption area: shift strip or hide near-context part when cramped.
- [x] 235. Stray constellation node hides under the comms panel at small sizes: clamp constellation positions out of the panel rect.
- [x] 236. Lifetime Matter line shows "lifetime 8" with no unit; add "Matter".
- [x] 237. Test: layout keeps system captions clear of comms panel at 800x500.
- [x] 238. Caption flips above the star when the supply lane leaves through it (Space shooter at 1000x600).
- [x] 239. Test: captions never intersect their own lane at several sizes.
- [x] 240. Constellation title "4. Step 4" of Catz Code grazes the weekly goal text at 1000x600: dodge goal bars.
- [x] 241. Hole tooltip: show chats currently busy count.
- [x] 242. Roster "+9 more" card tooltip lists hidden chats' names.
- [x] 243. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 244. Roster card: chat name gets priority over the project tag when truncating ("Chat numb…" while the tag is full).
- [x] 245. Hover on a goal bar (today/week) shows steps left and the streak effect.
- [x] 246. Roster card hover shows full chat name, project and last activity. (Already done: lib.rs Hit::Chat tooltip.)
- [x] 247. Hole tooltip: time since last Matter income ("idle 12m").
- [x] 248. Test: roster title/tag widths never overlap at several card widths (pure fn split out).
- [x] 249. Daily goal bar turns gold with a brief flash when reached.
- [x] 250. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 251. Stats card: add "Current day streak" row (streak::shown).
- [x] 252. Stats card: "Chats finished today" and "Steps done today" rows (needs per-day counters in Save, tested round-trip).
- [x] 253. Toast when the day streak grows (new day with Matter), shows the number.
- [x] 254. Roster: needs-you chats sort first, then busy, then idle (check current order, test the pure sort).
- [x] 255. Hole tooltip: show peak Matter/hour today vs now.
- [x] 256. Stats card: tooltip on each row explaining it in one line.
- [x] 257. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 258. Stats card: "Matter per day" row (lifetime / days played) with tooltip, tested.
- [x] 259. Stats card: "Upgrades bought" row (count across systems), tested.
- [x] 260. Hole tooltip: show time until the 5h limit resets in the same line as the percent (check current text first). Blocked: World has no reset time field; app chat must add `five_hour_reset_secs` in game_bridge.rs. Skipped, no code.
- [x] 261. Roster: small "needs you" count badge in the roster header when more than one chat waits.
- [x] 262. Toast when best Matter rate is beaten (once per session at most).
- [x] 263. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 264. Split lib.rs under 500 lines: HUD toast block moved to `toasts.rs` (lib.rs 503 -> 473).
- [x] 265. Split the roster/needs-note HUD block of `draw` into its own module (draw is still ~290 lines).
- [x] 266. Stats card: "Wonders per project" tooltip listing earned wonders.
- [x] 267. Comms: hover a "needs you" row shows how long it has waited.
- [x] 268. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 269. Stats card: "Matter per chat" row (lifetime / chats finished) with tooltip.
- [x] 270. Stats card: "Matter per step" row with tooltip.
- [x] 271. Hole tooltip: show today's chats finished count.
- [x] 272. Roster: tooltip on a card shows the chat's project and level in words.
- [x] 273. Toast when daily step goal (5) is reached, once per day.
- [x] 274. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 275. Star tooltip: "N Matter invested here" line (upgrades::invested, tested).
- [x] 276. Stats card: "Matter invested" row (sum over systems) with tooltip, tested.
- [x] 277. Hole tooltip: show how many systems have a lit Wonder.
- [x] 278. Toast when the first upgrade of a new system is bought (once per system).
- [x] 279. Roster: tooltip adds how long the chat has been running (started_at).
- [x] 280. Stats card: "Busiest system" row (most chats) with tooltip.
- [x] 281. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 282. Star tooltip adds "N busy · N need you · N idle" (comms_tip::level_counts, tested).
- [x] 283. Hole tooltip: show "N busy · N need you · N idle" across all chats (reuse level_counts).
- [x] 284. Roster header note: busy count next to "need you".
- [x] 285. Stats card: "Chats running now" row with tooltip.
- [x] 286. Planet tooltip: show context percent as a short bar of blocks.
- [x] 287. Comms title shows busy count when nothing needs you.
- [x] 288. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] S310 cleanup: comms code split out of paint.rs into comms.rs.
- [x] 289. Hole tooltip: "Top chat today: name (tokens)" from per-chat tokens_today (hole_tip::top_chat_line, tested).
- [x] 290. Star tooltip: top chat of that system by tokens today.
- [x] 291. Stats card: "Top chat today" row with tooltip.
- [x] 292. Roster card tooltip: this chat's share of today's tokens (percent).
- [x] 293. Planet tooltip: how long since last activity ("quiet 4m") for live chats. (N/A: tooltip already shows "active <ago>" from last_ts.)
- [x] 294. Comms title tooltip: hover shows counts by level.
- [x] 295. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 296. Stats card: "Closest Wonder" row (unfinished board with fewest steps left, earned Wonders skipped; closest_wonder, tested).
- [x] 297. Star tooltip: show "N steps to Wonder" for that system's board.
- [x] 298. Hole tooltip: show the closest Wonder line (reuse stats::closest_wonder).
- [x] 299. Toast when the closest Wonder is one step away.
- [x] 300. Shots at 800x500/1000x600/2200x1200, review overlaps (clean, nothing to fix).
- [x] 301. Comms: hover the "N need you" header shows the oldest waiting chat's name and wait time.
- [x] 302. Roster "+N more" card tooltip lists the hidden chats' names. (N/A: already built in commit 60a6cb1, lib.rs hover branch.)
- [x] 303. Stats card: "Longest wait for you" row (max seconds a needs-you chat waited, saved).
- [x] 304. Achievement "Quick draw": answer a needs-you chat within 10 s.
- [x] 305. Shots at 800x500/1000x600/2200x1200, review overlaps (clean at all three, nothing to fix).
- [x] 306. Stats card: "Quick draws" count row (save.quick_draw total, not just a flag).
- [x] 307. Comms feed: a needs-you line older than 10 min shows a darker "stale" tint.
- [x] 308. Roster: needs-you cards sort by longest wait first.
- [x] 309. Achievement "Patient": clear 5 needs-you chats in one session.
- [x] 310. Shots at 800x500/1000x600/2200x1200, review overlaps (clean, nothing to fix).
- [x] 311. Stats card: show best answers-in-one-run (saved max of answered_run).
- [x] 312. Comms feed: header shows the count of stale (10m+) needs-you lines.
- [x] 313. Roster: stale needs-you cards get a slow pulse on their border.
- [x] 314. Achievement "Clean sweep": zero needs-you chats after at least 3 were waiting.
- [x] 315. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 316. Stats card: "Needs you now" row (shown only when chats are waiting; waiting_now, tested).
- [x] 317. Hole tooltip: add the oldest waiting chat's wait time when any chat needs you.
- [x] 318. Roster: hover the "N need you" header text shows the stale count.
- [x] 319. Toast when a stale (10m+) needs-you chat is finally answered ("Back from the void").
- [x] 320. Stats card: "Stale waits cleared" saved count row.
- [x] 321. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 322. Stats card: "Matter per upgrade" row (invested / levels bought).
- [x] 323. Stats card: "Matter per wonder" row (lifetime / wonders, 0 without wonders).
- [x] 324. Hole tooltip: add today's chats-finished-per-hour pace when 2+ finished today.
- [x] 325. Roster: busiest-project name gets a small dot in its card tag (stats::busiest).
- [x] 326. Stats card: "Best Matter day" saved max of Matter earned in one day.
- [x] 327. Shots at 800x500/1000x600/2200x1200, review overlaps (only Space shooter "4. Step 4" title grazes its caption at 1000x600; left).
- [x] 328. Space shooter-style next-step title: at 1000x600 nudge it off the system caption when they touch.
- [x] 329. Stats card: "Chats per day" row (chats finished / days played).
- [x] 330. Stats card: "Steps per day" row.
- [x] 331. Stats card: "Upgrades per day" row (upgrades bought / days played).
- [x] 332. Hole tooltip: show today's steps-done count next to the chat pace.
- [x] 333. Roster "+N more" tooltip: say how many hidden chats are busy vs need you.
- [x] 334. Shots at 800x500/1000x600/2200x1200, review overlaps (none found).
- [x] 335. Split lib.rs (508 lines) under 500: move hidden_summary and its test into its own module.
- [x] 336. Stats card: "Wonders per day" row.
- [x] 337. Shots at 800x500/1000x600/2200x1200, review overlaps (none found).
- [x] 338. Stats card: "Matter per day" row (lifetime Matter / days played). (already existed)
- [x] 339. Stats card: "Tokens per chat" row (lifetime tokens fed / chats finished).
- [x] 340. Roster card: tooltip on the energy bar saying context used in percent.
- [x] 341. Comms panel: tooltip on a row giving full untruncated message at narrow sizes.
- [x] 342. Shots at 800x500/1000x600/2200x1200 again, review overlaps.
- [x] 343. Save: test that a minimal old save loads with every other field defaulted.
- [x] 344. Save: test that a save with a duplicated key keeps the last value and does not panic.
- [x] 345. Toasts: test that a burst of 20 toasts in one frame is capped and ordered.
- [x] 346. Meteor events: test that no event fires when the world has zero projects.
- [x] 347. Layout: test the roster with 0 chats at 800x500 draws nothing outside the rect.
- [x] 348. Shots at 800x500/1000x600/2200x1200, view all three, review overlaps.
- [x] 349. Streak: test that a clock set back restarts the streak at 1 and the old streak still shows.
- [x] 350. Rate: test that an empty or single-sample window reports 0 Matter/min.
- [x] 351. Milestones: test that crossing two thresholds in one frame toasts only the highest, once (design: one toast per frame).
- [x] 352. Combo: test that the combo never exceeds its cap under rapid answers.
- [x] 353. Pressure: test that a chat at exactly 80% context wears the ring and 79% does not (smooth ramp: ring starts just past 80).
- [x] 354. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 355. Hidden summary: test that a single need-you chat reads "1 need you".
- [x] 356. Stats card: "Chats per day" row (chats finished / days played).
- [x] 357. Toasts: test that an empty text toast does not panic when drawn.
- [x] 358. Save: test that negative or NaN float fields load as defaults.
- [x] 359. Wonders: test that a project with zero steps never lights a Wonder.
- [x] 360. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 361. Test: a chat whose project index is out of range draws without panic.
- [x] 362. Test: 3x the max systems and chats in one world draws without panic.
- [x] 363. Test: a chat's tokens_today going down (day rollover) feeds no Matter and never underflows.
- [x] 364. Test: projects with empty name/path and same path twice draw without panic.
- [x] 365. Test: NaN/negative context_pct and last_ts draw without panic.
- [x] 366. Shots at 800x500/1000x600/2200x1200, view all three, review overlaps.
- [x] 367. Test: NaN/inf/negative five_hour_pct and week_pct draw without panic.
- [x] 368. Test: Board with step count 0 and stage empty string draws without panic.
- [x] 369. Test: 500-char project and chat names draw and truncate without panic.
- [x] 370. Test: save with huge Matter (u64 near max) draws and formats without overflow.
- [x] 371. Test: chat with session id empty string draws and clicks map to GameAction::Chat("").
- [x] 372. Shots at 800x500/1000x600/2200x1200, review overlaps.
- [x] 373. HUD subtitle shows lifetime Matter compact (fmt_tokens) instead of a raw integer.
- [x] 374. Comms rows: hovering a row highlights that chat's planet in the scene.
- [x] 375. Roster card hover shows the same planet highlight.
- [x] 376. Test: compact lifetime text fits the subtitle width at 1000x600 with huge Matter.
- [x] 377. Stats card: show lifetime Matter compact too (check for raw integers).
- [x] 378. Shots at 1000x600/1600x900 review after the highlight work.
- [x] 379. Test: a hovered comms row with no chat id falls back to the roster card under the pointer.
- [x] 380. Comms rows: right-align the age column so "just now" lines up with "4m".
- [x] 381. Remove the unused-mut warning in toasts.rs.
- [x] 382. Test: hover_ring draws nothing when the hovered chat has no planet position.
- [x] 383. Roster: show a tiny "!" badge on cards that need you and are stale.
- [x] 384. Shots at 800x500/1600x900/2200x1200, review overlaps.
- [x] 385. Comms rows: push the text 2px right of the colour bar so "just now" is not tight to it.
- [x] 386. Roster: when more cards than fit, show a "+N more" chip instead of clipping.
- [x] 387. Hole tooltip: show how many chats are busy right now. (Already done: hole_tip::text_today "N chats working" and levels_line.)
- [x] 388. Test: comms rows never draw wider than the panel at 800x500.
- [x] 389. Stats card: add "best day" Matter line. (Already existed as "Best Matter day".)
- [x] 390. Shots at three sizes, review. (1600x900 fine. 700x500: top system label hides behind the New chat button; the "2 need you" status line overlaps the Roblox planet label.)
- [x] 391. Small sizes: keep planet labels clear of the New chat / Classic buttons (nudge planets or labels down).
- [x] 392. Small sizes: roster status line moves or hides when a planet label sits on it.
- [x] 393. Test: no system label rect overlaps the top-left buttons at 700x500 and 900x560.
- [x] 394. Shots at three sizes, review. (1600x900 fine. 700x500: Space shooter "Step 4" tag hides behind the New chat button; rest clear.)
- [x] 395. Small sizes: constellation "Step N" tag must stay clear of the HUD buttons (move tag or hide it). (Hidden when it would touch a button.)
- [x] 396. Test: no constellation tag rect overlaps the HUD buttons at 700x500 and 900x560.
- [x] 397. Shots at 1600x900, 1000x600, 2200x1200 reviewed. Clean except: at 1000x600 the Catz Code "Step 4" tag sits on its own constellation dots; at 2200x1200 the comms panel is mostly empty when few chats.
- [x] 398. Step tag: when it overlaps its own constellation stars (small sizes), shift it to the other side of the ring marker.
- [x] 399. Test: step tags never overlap constellation star dots at 1000x600 and 1600x900.
- [x] 400. Comms panel shrinks to its rows (min height) when fewer rows than space, at large sizes.
- [x] 401. Test: comms panel height equals rows needed for 3 chats at 2200x1200.
- [x] 402. Roster "+N more" chip: hover lists the hidden chat names. (Already built in lib.rs, commit 60a6cb1; verified.)
- [x] 403. Shots at three sizes, review. (1600x900, 900x600, 2200x1200: clean. Nits: at 900x600 the Space shooter step ring sits right next to the BURN BRIGHT/STATS buttons; at 1600x900 the Blog "Step 4" tag touches its own lane line.)
- [x] 404. Small sizes: step ring marker must keep 8px from the BURN BRIGHT and STATS buttons (hide ring+tag together if not).
- [x] 405. Test: step ring markers clear of all HUD buttons at 900x600 and 700x500.
- [x] 406. Step tag: avoid sitting on its own planet's lane line (try the other side of the ring).
- [x] 407. Test: step tag rects never cross the lane polyline at 1600x900.
- [x] 408. Shots at three sizes, review. (1600x900, 900x600 clean; no nits.)
- [x] 409. Test: HUD subtitle never overflows its room across widths 300..2400.
- [x] 410. Test: empty world (0 projects, 0 chats) draws at 700x500 and clicks do not panic.
- [x] 411. Test: roster with 60 chats at 1000x600 keeps cards inside the screen and shows the "+N more" chip.
- [x] 412. Comms panel: when more rows than fit, last line says "+N more" (check if it exists first).
- [x] 413. Hole tooltip: show Matter earned in the last hour next to the per-hour rate (check first). (N/A: only a 5-minute rate window exists, no hourly history; the tooltip already shows the projected per-hour pace.)
- [x] 414. Shots at three sizes, review. (800x500, 1600x900, empty 1000x600: clean, no nits.)

## Round 42 (S445)
- [x] 415. Test: one project owning all chats (plus chats in no project) draws without panic.
- [x] 416. Test: chats whose `started_at` is after `last_ts` (or both 0) draw and rank without panic.
- [x] 417. Test: board with duplicate step ids and a stage index past the end draws.
- [x] 418. Test: world flips ready=false then true mid-run does not score the backlog.
- [x] 419. Shots at three sizes, review. (1600x900, 900x600 reviewed clean; no nits.)

## Round 43 (S451)
- [x] 421. Test: per-chat and world `tokens_today` jumping to u64::MAX then back never overflows or panics, and Matter stays sane.
- [x] 422. Test: 200 chats all flipping Busy->Ready in one frame draws and toasts stay capped.
- [x] 423. Test: a project whose board shrinks from 10 steps to 0 between frames draws without panic.
- [x] 424. Test: window resized every frame across 10 sizes (300x200..2400x1400) keeps layout inside the rect.
- [x] 425. Shots at three sizes, review, note nits. (1600x900, 1000x600, 800x500 clean; no nits.)

## Round 44 (S456)
- [x] 426. Test: five_hour_pct / week_pct set to NaN, negative, infinity and 1e9 draw without panic.
- [x] 427. Test: project and chat names that are empty, very long (5000 chars) or contain newlines/emoji draw.
- [x] 428. Test: selected id that matches no chat draws; selecting every chat in turn draws.
- [x] 429. Test: clicking the centre of every layout system and the hole never panics (no input beyond pointer events).
- [x] 430. Shots at three sizes, review, note nits. (1600x900, 800x500 reviewed clean; no nits.)

## Round 45 (S462)
- [x] 431. Test: clicking every chat planet position and random grid of points at 3 sizes never panics.
- [x] 432. Test: all chat levels (You/Ready/Busy/Done/Failed) cycling every frame for every chat draws without panic.
- [x] 433. Test: Board with 500 steps, all statuses mixed, draws and the panel opens on that system.
- [x] 434. Test: zero-size and negative-size rect passed to draw does not panic.
- [x] 435. Test: scale factor 0.5 and 3.0 (pixels_per_point) draws at 1000x600.
- [x] 436. Shots at three sizes, review, note nits.

## Round 46 (S467)
- [x] 437. Test: NaN, infinite and out-of-range five_hour_pct/week_pct draw without panic.
- [x] 438. Test: tokens_today jumping to u64::MAX and back to 0 draws without panic or overflow.
- [x] 439. Test: chat token fields at u64::MAX draw without panic.
- [x] 440. Test: duplicate project paths and duplicate chat ids draw without panic.
- [x] 441. Shots at three sizes, review, note nits. (Nit: at ~600x450 the SINGULARITY title overlaps the "8 MATTER" readout, the HUD subtitle and "need you" status line collide with Classic/New buttons and lit-star labels.)
- [x] 442. Small-size HUD: below ~700px wide, hide the title subtitle and shrink/shift title so it never overlaps the MATTER readout; add a layout test.
- [x] 443. Small-size: hide the "N need you · busy" strip text and star-count labels when they would collide with planet labels.

## Round 47 (S475)
- [x] 444. Test: chats and projects appearing/vanishing every frame draw without panic.
- [x] 445. Test: project colours that are black, white or fully transparent still draw readable labels.
- [x] 446. Test: board stage None with steps all Done lights a Wonder once, not every frame.
- [x] 447. Test: save file with unknown extra fields and with truncated JSON loads (moves aside) without panic.
- [x] 448. Test: selecting a chat whose project was just removed draws.
- [x] 449. Shots at three sizes (1600x900, 1000x700, 700x500), review, note nits.
- [x] 450. At 700x500 the "5H 42%" / "WEEK 18%" lane labels sit on top of the Catz Code planet and Website label: nudge them along the lane or hide when they collide with a system label.
- [x] 451. Split `GameView::draw`: hover tooltips moved to src/hover.rs (lib.rs 500 -> 439 lines).

## Round 48 (S483)
- [x] 452. Split the HUD block of `draw()` (title, matter, burn pill, subtitle) into src/hud.rs as a method.
- [x] 453. Test: `hover_tips` never panics with hit index at the last chat/system and empty comms rows.
- [x] 454. Move the click-target picking (`hit`) out of `draw()` into a pure, tested function in layout.rs or hover.rs.
- [x] 455. Shots at 1600x900, 1000x700, 700x500 with --chats 30 and --projects 10, note nits (see 457-460).
- [x] 456. Hole tooltip: build its string in hole_tip.rs (one function) instead of a 1-line chain in `draw()`.
- [x] 457. At 700x500 with 10 projects the "steps today / this week" bars (left) overlap the Catz Code / Space shooter labels: hide them or move them when they collide.
- [x] 458. At 700x500 the burn pill and STATS button collide with the Website label: hide STATS/pill below a width or dodge system labels.
- [x] 459. Chat names beside planets (e.g. "Chat number 19") get clipped at the left screen edge at 700x500: clamp the label rects inside the scene.
- [x] 460. At 700x500 the "N need you / busy" status line sits on top of the Synth system: drop it at small sizes or give it a fixed slot above the roster.

## Round 49 (S494)
- [x] 461. Next-step tags are painted after every system caption is known (scene.rs `PendingTag` + `flush_tags`), so the Synth tag no longer sits on Bot's caption at 1000x700 with 10 projects.
- [x] 462. At 1000x700 with 30 chats the labels "Chat number 4" and "Chat number 14" beside Roblox obby overlap each other: stack/dodge need-you chat names of one system.
- [x] 463. Test: after `flush_tags`, no tag in `tags_shown` intersects any system caption (10 projects, sizes 1000x700 and 1600x900).
- [x] 464. Move the pending-title placement block of `system()` into its own function in a new src/tags.rs (scene.rs under 300 lines).
- [x] 465. Shots at 1280x720 with --projects 7 --chats 20 and 900x600 with --projects 3 --chats 6, note nits. (1280x720 clean. 900x600: Space shooter's constellation node sits right under the BURN BRIGHT / STATS pills; cosmetic, left.)
- [x] 466. Goal bars (left) sit right next to the Catz Code caption at 1000x700: treat the bars as a caption so the system caption and tags dodge them. (Already a caption since lib.rs `g0` push; 1000x700 shot shows no overlap, no code change.)

## Round 50 (S501)
- [x] 467. Shots at 1280x500 and 2400x1100: at 1280x500 the bottom system's caption was cut by the roster; layout.rs now keeps a 66px floor below the lowest star.
- [x] 468. At 1280x500 the Catz Code caption (top-left system) touches the NEW CHAT button: give the top row a floor too (layout.rs `top`/`clear`) and add a test.
- [x] 469. Test: at short heights (500-640) no system caption rect (star + 66px below) crosses the roster rect, n=1..9.
- [x] 470. At 2400x1100 the scene is sparse: let system spread (rx) grow a bit beyond 0.36*w at huge widths, check shot.
- [x] 471. Shots at 800x450 and 600x800 (portrait), note nits. (800x450 clean. 600x800: Space shooter caption touches the COMMS panel edge; cosmetic, left.)

## Round 51 (S506)
- [x] 472. Try to clear the 600x800 Space shooter name from the COMMS box edge by widening the comms clearance in layout.rs (126*sc: no visible change, reverted; the name label is the wider thing, not the star point).
- [x] 473. At 600x800 measure the star-name label rect (name width at font size) against `comms` and add a test; fix by shifting the ring start angle or clamping the label x.
- [x] 474. Shots at 1000x1000 (square) with --projects 8 --chats 20, note nits.
- [x] 475. Shots at 1920x1080 with --projects 1 --chats 1 (almost empty), note nits. (Nit: subtitle says "1 systems · 1 worlds"; fix in hud.rs subtitle under 477.)
- [x] 476. Shots at 1366x768 with --projects 12 --chats 40, note nits.
- [x] 477. Fix the worst nit found by 474-476.

## Round 52 (S513)
- [x] 478. Shot of an empty world (--projects 0 --chats 0) at 1280x720, note nits. (Clean; the 1.2M tokens figure is demo data.)
- [x] 479. Shot at 2560x1440 with --projects 6 --chats 16, note nits.
- [x] 480. Shot at 1100x650 with --projects 9 --chats 25, note nits.
- [x] 481. Fix the worst nit found by 478-480.
- [x] 482. Audit src (not tests) for runtime `unwrap`/`expect`/slice indexing that can panic; fix any found, add a test.
- [x] 483. Check no src file is over 500 lines; split stats.rs (455) if it grew. (Largest is stats.rs at 455; no split needed.)

## Round 53 (S519)
- [x] 484. Shot at 1600x900 with --projects 5 --chats 14, note nits. (Clean: HUD, comms, roster, constellations all readable, no overlaps.)
- [x] 485. Hole tooltip: add "next Matter tier in N" line using milestones data, with a test.
- [x] 486. Roster: a chat needing you for over 10 min gets a slow pulse on its card border (scene/roster draw), capped frame cost test. (Already in paint.rs roster via comms::stale_pulse, tested in tests.rs.)
- [x] 487. Wonder gallery: show the date a Wonder was lit (save field, default 0 hides it), with a save round-trip test.
- [x] 488. Panel: show per-system lifetime Matter earned (save field per path), test with old save without the field.
- [x] 489. Shots at 1280x720 and 1920x1080 busy world, note nits. Nit: at 1280x720 the "0/20 steps this week" goal text is overlapped by the Catz Code system's constellation spark; 1920x1080 is clean.
- [x] 490. Fix the worst nit found by 489 (keep constellations/stars out of the top-left goal bars rect). (Goal keep-out rect in layout.rs widened to 250x40.)

## Round 54 (S527)
- [x] 491. Shot at 1600x900 reviewed: clean. ("lifetime 8.Matter" dot is only the font's space glyph, not a bug.)
- [x] 492. Shot at 800x600 with --projects 4 --chats 10, note nits. (nit: system label "Space shooter" covers the STATS button at 800x600; fix in 494)
- [x] 493. Shot at 1440x900 with --projects 7 --chats 30 (many need-you), note nits. (nit: 'Chat number 9' ship label under Website touches the COMMS panel's left edge.)
- [x] 494. Fix the worst nit found by 492-493. (layout.rs keeps star+name boxes off the STATS pill.)
- [x] 495. Audit src for files over 450 lines (stats.rs 455) and split the largest cleanly if it is over 480.
- [x] 496. Shot with --projects 2 --chats 3 at 1920x1080, note nits. Nits: ship label "Chat number 1" sits tight against the ship ring; otherwise clean.
- [x] 497. Fix the worst nit found by 496, then plan a new round. (Ship label offset widened; new round not planned yet, next session plans it.)

## Round 55 (S535)
- [x] 498. Fix the ship label ("Chat number 4") running under the COMMS panel edge (scene.rs clamps it to the panel's left edge when level with it).
- [x] 499. Shot at 1100x650 with --projects 6 --chats 20, note nits. (Only nit: "Chat number 14" label sits on the Website ship ring; for 501.)
- [x] 500. Shot at 2200x1200 with --projects 2 --chats 4, note nits.
- [x] 501. Fix the worst nit found by 499-500.
- [x] 502. Audit tests for slow ones (cargo test takes ~8 s); report the slowest in LOG. (hover_sweep_over_scene_never_panics 7.4 s alone = nearly the whole suite; game_frame_cost 2.6 s.)
- [x] 503. Re-read GAME.md against the code and fix any stale lines. (S540 cleanup audit: nothing stale.)

## Round 56 (S541)
- [x] 504. Shot with --projects 0 --chats 0 (empty world), note nits. (Clean: black hole, "No projects or chats yet", COMMS "quiet out there"; no nits.)
- [x] 505. Shot with --projects 1 --chats 1 at 1280x720, note nits.
- [x] 506. Fix the worst nit found by 505 (if none, skip to 507). (No nit.)
- [x] 507. Shot with --projects 12 --chats 40 at 1600x900, check roster overflow and system crowding, note nits. (Clean: roster shows "+13 more", 11 systems fit, no overlaps; only "Chat number 9" label sits close to its ring, cosmetic.)
- [x] 508. Fix the worst nit found by 507. (Only a cosmetic label-near-ring nit, already fixed twice; nothing to change.)
- [x] 509. Shot at 900x560 with --projects 4 --chats 10, note nits.
- [x] 510. Fix the worst nit found by 509, then run the full test suite and note wall time. (No nit; 268 tests pass in 8.4 s.)

## Round 57 (S547)
The achievement ladder is already long (steps, wonders, chats, Matter, spent tiers all exist), so no more tiers.
- [x] 511. Shot at 1600x900 with --projects 5 --chats 14, note nits. (Clean: HUD, goals, COMMS, roster all fit.)
- [x] 512. Shot at 1280x720 with --projects 8 --chats 25, note nits.
- [x] 513. Fix the worst nit found by 512 (if none, skip). (None, skipped.)
- [x] 514. Shot at 2200x1200 with --projects 3 --chats 6, note nits.
- [x] 515. Fix the worst nit found by 514 (if none, skip). (None, skipped.)
- [x] 516. Full check/test, note wall time.

## Round 58 (S553)
Rounds of audit-only shots found nothing; back to small features that make waiting on a chat visible.
- [x] 517. Waiting-age arc: a needs-you planet gets a thin red arc filling clockwise over 10 min (`pressure::wait_fraction`, tested).
- [x] 518. Roster card of a needs-you chat shows the wait ("waiting 4m") instead of only the status text.
- [x] 519. Hover tooltip on a needs-you planet states how long it has waited.
- [x] 520. Stale (10+ min) needs-you planets: arc closes into a full ring that pulses (reuse `comms::stale_pulse`).
- [x] 521. Shot at 1600x900 and 1000x600, check the arc does not collide with the context ring or labels.

## Round 59 (S558)
Small waiting/attention polish; the demo should show every state.
- [x] 522. Demo: needs-you chats wait longer (chat 9 waits 12 min) so the stale pulse shows in the demo shot.
- [x] 523. Shot 1600x900 with the stale chat, check the pulsing ring against the context ring and labels.
- [x] 524. HUD "N need you" note adds "oldest 12m" when any chat waits 5+ min (pure fn in pressure.rs, tested).
- [x] 525. Roster sorts needs-you chats first, longest wait on top (pure sort fn, tested).
- [x] 526. Hover tooltip on a busy chat shows how long it has been working (reuse comms_tip::waited).
- [x] 527. Shot 1280x720 8 projects 25 chats, check HUD note and roster order.

## Round 60 (S565)
Audit shot at 1600x900 looks clean. Next: small readability and feedback polish.
- [x] 528. Check why `--size 1280x720` shot is bigger: `--size` is logical points and the shot is scaled by the display DPI (1600x900 -> 1920x1080 at 1.2), so nothing to fix; note it in the demo header comment.
- [x] 529. Roster card tooltip for a ready (idle) chat shows how long it has been idle (reuse comms_tip helpers, pure fn, tested).
- [x] 530. HUD note: "N busy" part drops to "all quiet" wording when no chat is busy and none need you (pure fn, tested).
- [x] 531. Comms header shows the count of busy chats next to "need you".
- [x] 532. Daily goal bar turns gold with a tick when the target is reached (pure fn for colour, tested).
- [x] 533. Shot 1000x600 and 800x500, check the new notes for overlap.

## Round 61 (S572)
Shot at 1600x900 is clean and 533 left nothing open. Small feedback polish on goals and streaks.
- [x] 534. Goal-bar tooltip also shows the best streak when it beats the current one (pure fn, tested).
- [x] 535. (already present) Stats card: "Current streak" row next to best streak.
- [x] 536. Comms hover on the "+N more" line shows how many are busy vs ready.
- [x] 537. Weekly goal tooltip names the day count left in the week (pure fn from days since epoch, tested).
- [x] 538. Shots 1000x600/800x500, check rows added in 534-537.

## Round 62 (S576)
Shot at 1600x900 is clean; the stats card is already long (33 rows), so new numbers go to tooltips, not rows.
- [x] 539. Hole tooltip shows lifetime Matter per 1k tokens ("Yield", pure fn, tested).
- [x] 540. (Skipped: no per-system token total is saved, only the global lifetime.)
- [x] 541. Roster card tooltip for a needs-you chat shows how long it has waited (reuse wait_text), if not already there.
- [x] 542. Comms: hovering the header shows the busy/ready/need-you counts in words.
- [x] 543. Shots 1000x600/800x500, check nothing changed.

## Round 63 (S581)
Shot at 1600x900 is clean. More hover feedback, no new rows.
- [x] 544. Star tooltip names the cheapest next upgrade and whether Matter covers it (`upgrades::next_line`, tested).
- [x] 545. Global upgrades (Decompressor/Telescope) get a "can buy" hint in the hole tooltip (pure fn, tested).
- [x] 546. Wonder gallery tooltip shows steps count of that board (pure fn, tested).
- [x] 547. Roster "+N" badge tooltip says how many need you (pure fn, tested).
- [x] 548. Shots 1000x600/800x500, check nothing changed.

## Round 64 (S586)
Shot at 1600x900 is clean. Keep filling hover gaps, no new rows.
- [x] 549. ATTENTION badge tooltip: multiplier, streak, seconds left (`Combo::tip`, tested).
- [x] 550. Burn pill tooltip shows the current multiplier and the 5h % driving it (pure fn, tested).
- [x] 551. Daily/weekly step goal bars get a tooltip with remaining steps (pure fn, tested).
- [x] 552. Matter counter tooltip shows Matter spent vs earned, if both are saved (else skip).
- [x] 553. Comms row tooltip: full chat title and project name (`comms_tip::chat_lines`, tested).
- [x] 554. Shots 1000x600/800x500, check nothing changed.

## Round 65 (S592)
Shot at 1600x900 is clean. Still hover-only polish, no new rows.
- [x] 555. Hover on the dim "N chats near full context" note lists those chats with their % (`pressure::near_full_list`, tested).
- [x] 556. Hover on the "N busy" part of the roster note names the busy chats (pure fn, tested).
- [x] 557. Roster "all quiet" note tooltip shows when the last chat finished.
- [x] 558. STATS card header tooltip: achievements left to earn (count only, pure fn, tested).
- [x] 559. Weekly goal bar colours shift gold once the goal is met (pure fn, tested).
- [x] 560. Shots 1000x600/800x500, check nothing changed.

## Round 66 (S598)
Shot at 1600x900 is clean. More hover polish plus one look task.
- [x] 561. STATS pill tooltip also names the current Matter tier (`stats::pill_tip`, tested).
- [x] 562. BURN pill tooltip when off: say what the best multiplier would be at the current 5h % (pure fn, tested).
- [x] 563. Hover on "N systems" in the subtitle: list system names (pure fn, tested).
- [x] 564. Hover on the "N worlds" part: busiest 3 systems by chat count (pure fn, tested).
- [x] 565. Roster card tooltip: add the chat's share of tokens as a rank ("2nd of 14 today") (pure fn, tested).
- [x] 566. Shots 1000x600/800x500, check nothing changed.

## Round 67 (S605)
Shots clean at all sizes. More hover polish.
- [x] 567. Hover on the "N tokens ... today" part of the subtitle: top 3 projects by tokens today (`hud::tokens_tip`, tested).
- [x] 568. Hover on "lifetime N Matter": best day so far (if saved) next to today's total (pure fn, tested).
- [ ] 569. Hover on the streak text: longest streak and days to the next streak milestone (pure fn, tested).
- [ ] 570. Hover on "+N/min": best rate and the day it was set (pure fn, tested).
- [ ] 571. Hover on "N wonders +X%": names of the wonders earned (pure fn, tested).
- [ ] 572. Shots 1000x600/800x500, check nothing changed.
