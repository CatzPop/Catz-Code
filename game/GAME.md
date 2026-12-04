# Singularity (game mode of Catz Code)

## Pitch
Your real Claude work is the engine of a small space empire. Every project is a star system, every chat a planet,
every BOARD.md step a star in a constellation, and the black hole in the middle is your plan usage. The game is an
idle/incremental builder with no input of its own that you can't skip: you play by doing real work, and by spending
what the work earns on upgrades and by answering "needs you" chats fast.

## Core loop
1. Work earns **Matter**: tokens fed to the hole (packets), +chat finished, +board step done (bigger).
2. Matter is spent on **Upgrades** per system (click a star): e.g. Beacon (more lane flow), Observatory (steps burst
   brighter, bonus), Shipyard (planets spawn more ships), plus global ones on the hole (Decompressor).
3. **Attention bonus**: a chat in "needs you" costs a decaying multiplier; answering fast restores it. Leaving it
   waiting drains nothing permanent, it only stops the combo.
4. **Goals**: per-project constellations lit by finishing board steps; fully lit = a Wonder (permanent visual + bonus).
5. **Pressure**: 5h/week usage fills the hole's disk; near the limit the hole flares (a risk/reward toggle: "burn bright"
   multiplies Matter but the app stays honest, it never changes real usage).

## Look
Dark space, warm orange accretion disk, per-project colours from the app. Keep the current scene (hole, lanes, planets,
comms, roster) and layer progress on top: a Matter counter in the title, upgrade rings on stars, a small panel on click.

## World data -> game
- `tokens_today`, per-chat `tokens_today` deltas: Matter income (packets).
- `Level` transitions (Busy->Ready, ->You): chat finished score / attention combo.
- `Board.steps` Done transitions and `Board.stage`: step bursts, constellations, Wonders.
- `five_hour_pct`, `week_pct`: hole size / flare.
- `Project.color`, `name`, `path`: identity of a system; `path` is the save key for per-system progress.

## Persistence
`~/.claude/dashboard/native/game/save.json` (tmp + rename, unparsable file moved aside). Never panics.
Only deltas seen while the game is on screen count (no offline gain), keeps it honest and simple.

## Implemented since the first draft (reviewed S179)
- Upgrades per system: Beacon, Observatory, Shipyard, Relay; global: Decompressor, Telescope. Panel shows exact effect and cost gap.
- Progress layers: Wonders (gallery + halo), many achievement tiers (toast), daily/weekly step goals, daily streak,
  lifetime-Matter tiers (mass rings, nebula, shooting stars), meteor sector events, milestone toasts.
- HUD: Matter counter with +N/min rate, stats card, hole tooltip (5h/week, reset, Matter/hour), eclipse corona at week >= 90%.
- Chat visuals: context-pressure ring (>= 80%), done sparks, ship trails, roster dot for recent finish, colour-coded comms with "xN" collapse.
