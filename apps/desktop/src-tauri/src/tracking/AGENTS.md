Rules for `apps/desktop/src-tauri/src/tracking/`, the tracker, the clock, the timeline and the play a phone reads. They add to `apps/desktop/src-tauri/AGENTS.md` and the root `AGENTS.md`.

## Phone play

- Sessions read from the usage history after the fact keep the `Local`
  label with a note on where they came from. A read ends a session at each
  set the clock log notes and at each restart, so no session reaches over a
  clock it did not run in. Each pins where it began on the phone's own
  timeline (`import::TIMELINE_FIELD`), null where the read cannot tell.
- A phone game the player picks takes in the games other devices recorded
  for its package only when it is created (`usage/games.rs`), so a game the
  player unlinked stays apart.

## Copies of a phone's play

How the copies count in the slices and on pages is in
`apps/desktop/src-tauri/src/playtime/AGENTS.md`.

- Each moment of a phone's play counts in one of its copies, the one that
  ranks highest of those that hold it (`copies::Rank`, `copies::cut`), so
  the choice follows from the copies a device holds, in any order they
  came. A copy that fails its check never cuts or ends a sound one. What a
  copy yields stays in its record, counts nowhere and shows as time counted
  once with a copy, in stretches of its own (`yielded_*`) apart from the
  time set aside.
- Copies are read sessions of one phone and app that overlap on its
  timeline by more than `USAGE_TIMELINE_SLACK_MS`, or half the shorter one
  where that is less (`copies::PlayCopy`), so the parts of one play are
  none. A copy spans what was read, so a correction changes nothing of it
  as a copy (`copies::read_end_column`). A merge takes every copy byte for
  byte, so devices that hold the same copies and trust alike count alike.
- A write that brings, grows, corrects or vouches for a copy, or deletes a
  game, builds the copies beside it again (`copies::cuts_for`). Any other
  change of the choice reaches the slices through the upkeep: a write that
  may move `copies::trust_fingerprint` calls `Database::ask_look`.
- A read session its phone never adds to again (`copies::left_open_on`)
  is never changed, so it never parts from a longer version elsewhere. Its
  phone corrects it by a new copy of its play with the correction
  (`corrections::write_copy`), which ranks above it, and every later
  correction of either goes on that copy, or is refused while that copy
  fails its check there (`corrections::copy_correcting`), as a second copy
  would rank first and could bring time back. The copy's start names the
  session (`import::CORRECTS_FIELD`), so a read covers found play with it
  only up to its end, as with the session (`import::covered`). Play added
  by hand may take the time a copy yields, as it counts nowhere
  (`corrections::keeps_time_between`).
