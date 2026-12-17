Rules for `apps/desktop/src-tauri/src/playtime/`, the play slices and spans and what a page reads. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

How the copies of a phone's play count is in
`apps/desktop/src-tauri/src/tracking/AGENTS.md`.

## Slices and spans

- Stats come from play slices (quarter hours worked out from the events)
  and play spans (each session's stretches between checkpoints, the source
  of the slices and of clock time counted once). Both are a cache: rebuild
  them when counting rules change, by a new `PLAY_SLICES_VERSION`, never
  edit history to match a rule, and keep enough metadata to recalculate. A
  start rebuilds them where their version differs before anything reads
  them (`slices::ensure_version`).
- Once a write asked for a look (`Database::ask_look`),
  `slices::ensure_current` builds every slice again, tried until it
  succeeds, while the pages keep the slices they have.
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

## What a page reads

- A page reads the stored result of every session no tracker here runs
  plus the running ones placed at the read, in one transaction with the
  rows it shows and what it weighs them against (the test
  `each_page_takes_database_once`). The play before each line comes from
  one rule for the journal, the list of every session and a game's page
  (`journal::before_lines`). The list of every session checks the chains it
  found unchecked after its read (`sessions::check_listed`), and the stats,
  a month and Home's recent play those of the settled sessions that may be
  their longest, as a game's page counts it (`summaries::LongestRead`).
- A game's marks are worked out at each read in the same transaction
  (`playtime::milestones`), never stored, from play in the order the line
  words read it (`journal::play_order`). An hour mark falls on the day the
  clock showed when the session's counted time passed it, taken in the
  order it was played (`totals::record_spans` for a stray). A record waits
  until its session's length is settled and its check is known, and a
  session whose check is not known yet is not among the earlier sessions
  one needs. So the list notes records after `sessions::check_listed`, the
  journal after checking the sessions that may weigh against them
  (`sessions::check_read`), both after the read, and the journal takes the
  other checks as the list remembered them. A Suspicious session neither
  sets one, nor is weighed against one, nor counts among the earlier
  sessions one needs. One left running (`games::left_running`, the rule of
  the journal's line too) sets none and none is weighed against it, and it
  is the longest session nowhere (`games::may_be_longest`, the pages'
  `leftRunning`). A return counts from the latest end of the game's
  play before it (`extent::play_ends`), where the moment its launcher last
  saw play counts as play for the sessions after it, unless a tracked
  session of the game began at most `MILESTONE_LAUNCH_LEAD_MS` after it or
  ran across it, as a launcher notes the launches Vaultime tracks too. A
  finished mark counts the time up to its status as the journal's status
  entries do. The marks of a day keep the order they happened in
  (`sort_marks`). The pages pick and word marks and never find one from
  counted sums.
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
