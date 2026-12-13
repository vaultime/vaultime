---
paths:
  - "apps/desktop/src-tauri/src/playtime/**"
  - "apps/desktop/src-tauri/src/tracking/usage/**"
  - "apps/desktop/src-tauri/src/tracking/timeline.rs"
  - "apps/desktop/src-tauri/src/db/repo/sessions.rs"
  - "apps/desktop/src/lib/{shares,play-totals,session-lines,sessions,stats}.ts"
---

# Play time

## Sessions and stats

- Stats come from play slices (quarter hours worked out from the events) and
  play spans (each session's stretches between checkpoints, the source of the
  slices and of clock time counted once). Both are a cache: rebuild them when
  counting rules change, never edit history to match a rule, and keep enough
  metadata to recalculate. A start rebuilds them where their version differs
  before anything reads them (`slices::ensure_version`). Every session keeps
  them, an open one up to its last event, but those the tracker here runs
  (`sessions::running_here`), which a read places up to the latest tick and
  whose stored rows no read takes (`slices::place_session`). Time counts on
  the day it happened, by the clock that showed: a `clock_step` is a point
  where the counters stand, so time before it stays on the clock before it,
  and a moment the clock showed twice counts as the last time it did, so a
  session's play may lie past its start and end, and what depends on where
  play lies reads the play spans and finds sessions by their slices, and the
  tracker's running sessions through `running_here`, as the journal does for
  its strip, its days and the sessions of its week. The stretch a session's
  play covers comes from one helper (`extent::play_extent`): its start and
  end, an open session's up to where it ends for the sessions around it,
  widened to its stored stretches, and for one the tracker here runs, of
  which those that noted a step of the clock are found through the index
  `idx_session_events_strays`, every moment its record names, as for a
  launcher that noted one, whose pass may step aside in full. Placement stays
  on the clock, and what compares the play of two sessions of one PC goes by
  real time: each span keeps where it lay on its PC's timeline
  (`timeline_boot`, `timeline_machine`, `timeline_start`, `timeline_end`),
  worked out from the places its session's start, checkpoints, pauses and
  steps name, and between two of them by the clock, which a session notes
  every step of, the start and the machine bound to the session's PC
  (`timeline::start_of`, `timeline::machine_of`). Two spans of one machine
  never ran together where they lie in two starts of it, or in one start
  but apart there, also where the clock showed their time twice, and two
  that met there compare on the clock, which both read. A launcher steps
  aside that way (`Aside::for_pair`). For copies counted once and games side
  by side (`totals::Layered`) the pieces of one start whose lags, clock less
  timeline, agree make one pass of its clock, and at each moment of the
  clock the passes of a machine that cover it, of all its starts, count as
  that many moments of real time, which the passes of other machines and
  the pieces without a place meet on the clock (`totals::real_once`). A
  piece whose clock disagrees with one of its start that it met, past
  `SAME_START_SLACK_MS` and `CLOCK_DRIFT_PPM` of the time since the start,
  as when Windows' count of starts missed a restart, counts as of another
  start of its machine (`slices::same_start`), a guard that runs on every
  platform. Time added by hand names no place and takes, in each moment,
  the place where its PC showed that moment last in one start, from the
  records of the PC's other sessions, launchers' too
  (`slices::place_by_hand`), and is placed again when those change. Where
  two starts or two machines showed it, it takes one of them, the one with
  the greater bound key, which every device picks alike
  (`slices::latest_showing`). Other PCs, the other machine of a PC that
  took one over, time added by hand that no session of its PC showed and
  sessions without a place, of older versions or where the clock or the id
  of the machine does not read, compare on the clock. Time a launcher set
  aside for another game, where that game's spans on the same PC lie, stays
  in the record but counts nowhere, and launchers are placed after the games
  beside them, those added by hand included, and built again when those
  change (`slices::rebuild_around`). Time added by hand is set aside where
  another device recorded active play of the same shown game, or any
  device's read of a phone's usage history read it, its own included
  (`slices::recorded_elsewhere`), and is placed after the recorded sessions
  it may step aside for. Two games at once both count. A trim cuts at the
  time the clock showed its new end in the record as earlier corrections
  left it (`slices::counters_at`, which `spans_of` cuts by too), the one at
  the clock offset the player picked where it showed it twice
  (`ended_at_offset_ms`), else the last, so past a step back it may end
  later than before, and the chain check accepts that.
- What a session counts has one form, the stored result of every session
  no tracker here runs plus the tracker's running sessions placed at a
  read, and each page reads it in one transaction with the rows it shows
  and what it weighs them against, as a line its game's play before it,
  worked out by one rule for the journal and the list of every session,
  which a game's page words its lines and counts its hour marks from
  (`journal::before_lines`), and the year story its game's longest session
  (`each_page_takes_database_once`), the list of every session checking
  the chains it found unchecked after it on readers
  (`sessions::check_listed`), the first of them on the app's connection,
  as it works out the ledgers once for all readers.
- A session keeps its record, and `totals::show_counted_in` works out its
  parts, which add up to it: the time set aside (`set_aside_*`), the time
  counted with another copy of its game (`copy_overlap_*`, with
  `copy_overlap_device` where one other device holds it all) and the time
  counted (`counted_*`), and whether it is play (`counts_as_play`): it adds
  time, or it is open and none of its time counts with another copy. The
  record reaches the pages as `record_*`, which no page sums. Every count of
  sessions, in the journal, the stats and the library, takes those that are
  play (`countsAsPlay` reads the flag), and pages sum, pick, count and size
  by counted time. A line shows its counted time with a note for each part
  that counts elsewhere, and the correction dialog shows the record.
- A game's share of the time played comes from its part of it, the split
  (`totals::split_by_game`): in each quarter hour the active time counted
  once goes to the games by their own active time and the idle time by
  their own idle time, so the parts add up to the time played exactly. The
  game played most has the most of the active part, then of the time part,
  then the smaller id (`TopGame`), hidden games included, and pages
  quote it by the part it ranks by (`rankedPart`). Pages put a
  game's part beside a bar and in every share or "most of it", through
  `lib/shares.ts`, a game's own time only where they say how long it ran,
  and name no hidden top game where hidden games stay out. A launcher's
  part spreads each game's part of a quarter hour over the launchers of
  the copies that recorded it then (`totals::launchers_of`), so the
  launchers' parts add up to the time played too.
- Each moment of a phone's play counts in one of its copies (see Merges
  and trust): the one that ranks highest of those that hold it
  (`copies::Rank`), sound here first, then one only no key that counts
  here vouched for, then one that fails its check (`copies::Standing`),
  then corrected by the player, the newest correction first, then ended,
  then the longer read span, then by device and id. A copy yields the read
  spans of those ranked above it as it sees them, all of itself where they
  cover it but for the slack (`copies::cut`), so the choice follows from
  the copies a device holds, in any order they came. What it yields stays
  in its record, counts nowhere and shows as time counted once with a
  copy. Its stored stretches keep that apart from the time set aside, in
  stretches that count nothing and hold what it yields (`yielded_*`), so
  a read takes both from the stored rows. The journal reads the same
  slices: its strip draws every session no tracker here runs only where
  its stored stretches count time, which leaves what a copy yields and
  what is set aside off it, and it folds a
  copy that counts nothing in the week into the line of the copy beside it
  that holds the most of its time there, or shows no line for it where
  none does, and counts it as a session in the first week it counts time.
  That line corrects this device's own copy folded into it where that
  copy's read span covers the line's but for the slack of two copies
  (`usage::copies::own_copies`). A game's page folds the copies that count
  nothing at all the same way (`journal::fold_listed`). The slices of
  a copy that comes in, grows, takes a correction or is vouched for are
  built again with those of the copies beside it, each
  app's copies weighed at once (`copies::cuts_for`), and so are the copies
  beside a deleted game's. The settings keep each copy that meets another
  with how it stands with its check (`copies::trust_fingerprint`, its
  chains checked on eight readers side by side). The upkeep looks at that
  at a start and whenever a write asks (`Database::ask_look`): a write of
  another program, trust in a key by a pairing or a phone's link, a merge,
  which records trust and relays ledgers, and a ledger key read late. One
  that finds it moved builds every slice again on the upkeep thread, and
  one that fails runs again after a doubling wait until it succeeds, while
  the pages keep the slices they have (`slices::ensure_current`).
- Android sessions are read from the usage history after the fact, so they
  keep the `Local` label with a note on where they came from. A read ends a
  session at each set the clock log notes and at each restart, and goes on
  in a new one, so no session reaches over a clock it did not run in. Each
  pins in its start where it began on the phone's own timeline, which no
  set moves (`timeline`: Android's count of starts and the time since that
  start), null where the read cannot tell, as for play of an earlier start
  before the log began, play under a count of starts that holds two starts,
  as a phone that did not count one leaves, and a line of the usage journal
  it cannot move into the clock now.
