Rules for `apps/desktop/src-tauri/src/tracking/`, the tracker, the clock, the timeline and the play a phone reads. They add to `apps/desktop/src-tauri/AGENTS.md` and the root `AGENTS.md`.

## Phone play

- A phone game the player picks takes in the games other devices recorded
  for its package only when it is created (`usage/games.rs`), so a game the
  player unlinked stays apart.
