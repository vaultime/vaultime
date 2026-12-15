---
paths:
  - "apps/desktop/src-tauri/src/playtime/**"
  - "apps/desktop/src-tauri/src/tracking/usage/**"
  - "apps/desktop/src-tauri/src/tracking/timeline.rs"
  - "apps/desktop/src-tauri/src/db/repo/sessions.rs"
  - "apps/desktop/src-tauri/src/db/repo/corrections.rs"
  - "apps/desktop/src-tauri/src/integrity/mod.rs"
---

# Play time

How the core counts play from the session events. The docs of `playtime/`
and `tracking/usage/copies.rs` hold how each step works.

## Slices and spans

- Stats come from play slices (quarter hours worked out from the events)
  and play spans (each session's stretches between checkpoints, the source
  of the slices and of clock time counted once). Both are a cache: rebuild
  them when counting rules change, by a new `PLAY_SLICES_VERSION`, never
  edit history to match a rule, and keep enough metadata to recalculate. A
  start rebuilds them where their version differs before anything reads
  them (`slices::ensure_version`).
- Every session keeps stored slices, an open one up to its last event, but
  those the tracker here runs (`sessions::running_here`), which a read
  places up to the latest tick and whose stored rows no read takes
  (`slices::place_session`).
- Time counts on the day it happened, by the clock that showed. A
  `clock_step` is a point where the counters stand, and a moment the clock
  showed twice counts as the last time it did, so a session's play may lie
  past its start and end. What depends on where play lies reads the play
  spans and finds sessions by their slices, and the tracker's running
  sessions through `running_here`, never by start and end. The stretch a
  session's play covers comes from one helper (`extent::play_extent`).
- Placement stays on the clock, and what compares the play of two sessions
  of one PC goes by real time: each span keeps where it lay on its PC's
  timeline (`timeline_boot`, `timeline_machine`, `timeline_start`,
  `timeline_end`), bound to its PC (`timeline::start_of`,
  `timeline::machine_of`). Two spans of one machine never ran together
  where they lie in two starts of it, or apart on the timeline of one, also
  where the clock showed their time twice. A piece whose clock disagrees
  with one of its start that it met counts as of another start
  (`slices::same_start`, on every platform). Other PCs, other machines and
  spans without a place compare on the clock.
- Copies of one shown game count once and games side by side both count,
  by real time where it is known (`totals::Layered`, `totals::real_once`,
  `totals::counted_once`). A quarter hour holds no more than it lasts or
  than the game with the most in it.
- A launcher steps aside for a game beside it on its PC (`Aside::for_pair`):
  that time stays in its record and counts nowhere. Time added by hand
  takes the place where its PC showed each moment last
  (`slices::place_by_hand`, `slices::latest_showing`) and is set aside
  where another device recorded active play of the same shown game, or any
  device read it from a phone's usage history
  (`slices::recorded_elsewhere`). Launchers are placed after the games
  beside them, and both are built again when what they step aside for
  changes (`slices::rebuild_around`).
- A trim cuts at the time the clock showed its new end in the record as
  earlier corrections left it (`slices::counters_at`), so past a step back
  it may end later than before, which the chain check accepts.

## What a page reads

- A page reads the stored result of every session no tracker here runs
  plus the running ones placed at the read, in one transaction with the
  rows it shows and what it weighs them against (the test
  `each_page_takes_database_once`). The play before each line comes from
  one rule for the journal, the list of every session and a game's page
  (`journal::before_lines`). The list of every session checks the chains it
  found unchecked after its read (`sessions::check_listed`).
- `totals::show_counted_in` splits a session's record into parts that add
  up to it: the time set aside (`set_aside_*`), the time counted with
  another copy of its game (`copy_overlap_*`, `copy_overlap_device`) and
  the time counted (`counted_*`), with whether it is play
  (`counts_as_play`). The record reaches the pages as `record_*`.
- A game's share of the time played is its part of it
  (`totals::split_by_game`), so the parts add up to the time played
  exactly. The game played most is `TopGame`, hidden games included. A
  launcher's part spreads each game's part over the launchers of the copies
  that recorded it (`totals::launchers_of`), so those add up too.

## Copies of a phone's play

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
  may move `copies::trust_fingerprint` calls `Database::ask_look`, and
  `slices::ensure_current` builds every slice again, tried until it
  succeeds, while the pages keep the slices they have.
- The journal's strip draws only where stored stretches count time. A copy
  that counts nothing folds into the line of the copy that holds the most
  of its time (`journal::fold_copies`, `journal::fold_listed`), or, where
  no copy that counts holds it, as after a correction took out all its
  time, into the line of a copy a correction pairs it with
  (`copies::CopiesRead::paired`). A correction of that line reaches this
  device's own copy folded into it (`copies::CopiesRead::own_copies`).
  The fold names each copy a correction wrote among a line and those
  folded into it, with the session it corrects
  (`copies::CopiesRead::corrections_in`), so the line says it was
  corrected, and says read again after a restore only of another copy its
  device read. The folds take all of this from the one read of each app's
  copies (`copies::CopiesRead`).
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

## Android sessions

- Sessions read from the usage history after the fact keep the `Local`
  label with a note on where they came from. A read ends a session at each
  set the clock log notes and at each restart, so no session reaches over a
  clock it did not run in. Each pins where it began on the phone's own
  timeline (`import::TIMELINE_FIELD`), null where the read cannot tell.
