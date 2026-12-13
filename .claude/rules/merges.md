---
paths:
  - "apps/desktop/src-tauri/src/backup/merge/**"
  - "apps/desktop/src-tauri/src/backup/{restore,cloud_merge,paired,remote,checks}.rs"
  - "apps/desktop/src-tauri/src/db/repo/{games,clock}.rs"
  - "apps/desktop/src-tauri/src/tracking/usage/games.rs"
---

# Merges and games

## Merges and trust

- Sessions of another PC come in by merge byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event. Never extend a merged PC's chain, and keep foreign games out of the
  tracker. Never close or recover a session another PC recorded: one still
  running stays open, out of the live views, and counts up to its last event
  until a merge brings its end.
- A session is taken in, with an `adopted` entry, only after it passes its
  check with the keys that count for the PC that recorded it
  (`ledger::Trust`): this PC's own for its own sessions and for a backup that
  claims to be this PC, the keys trusted for a PC, those alone, for a PC seen
  without keys of its own those of the backup's PC if that one was trusted
  before, and the backup's keys for a PC never seen, which its first merge
  trusts and records in `trusted` entries. A key that a trusted key of the
  backup's PC handed over to in a sound ledger counts too. Any other new key
  counts only once the player confirms it, which also vouches for its
  sessions that came in unvouched.
- From the cloud, a first merge, and the first of a PC known only through
  others, counts only the keys that PC registered with the server, which
  keeps every key it was given up to its limits. Past the limit of PCs it
  forgets the PC without a backup there that registered its newest key
  first, and past a PC's limit of keys that PC's oldest but those that
  signed a backup it keeps and the ones a request brings. Newer
  backups of a PC whose keys this one trusts, from a merge, a pairing or a
  phone's join code, come in by themselves only when they need no
  confirmation and no session fails. One that waits is tried again only once
  that may let it in (`merge::Retry`).
  Play relayed from a trusted PC counts only with that PC's own pins, which
  come with it: a merge takes in byte for byte the sound ledgers a backup
  holds of keys that count here (`ledger::relayed_keys`), and those keys count for
  their device as trusted here or handed over to in the backup. Only play
  relayed without them, as by an older version, waits in an automatic merge
  for up to `RELAYED_SESSION_WAIT_SECS`. A backup's heads are those of the
  ledgers that name its PC (`ledger::backup_head`). Two
  sessions of one device and game with the same start and end are the same
  play written twice and come in once. Copies of a phone's play are read
  sessions of one phone and app that overlap on its timeline by more than
  `USAGE_TIMELINE_SLACK_MS`, or half the shorter one where that is less
  (`copies::PlayCopy`), so the parts of one play and plays a set made show
  at one time are none. A session from before the field takes its place
  from its `read_clock`, and a pair with one whose place is unknown
  compares by what the clocks showed. A copy spans what was read, from its
  start to its first end, so a correction changes nothing of it as a copy
  (`copies::read_end_column`). A merge takes every copy byte for byte,
  also the newer version of a copy here, and which counts where they meet
  follows from the copies a device holds (see Sessions and stats), so
  devices that hold the same copies and trust alike count alike, in any
  order they came. The preview counts the copies of play here apart
  (`copies_here`). A copy that fails its check never cuts or ends a sound
  one. Where copies of one shown game that two games recorded ran in one
  quarter hour, the time their stretches overlap on the clock counts once,
  and it holds no more than it lasts or than the game with the most put in
  it, as a clock set back shows a quarter hour twice, but for time without
  a stretch of clock (`totals::counted_once`).
- A backup has to come after the newest entry of each of its PC's keys
  merged here by any way (`ledger::comes_after`), so no older copy brings
  back play removed there. A restore keeps these records true to the
  library it brings (`merge::after_restore`).
- Each merge record keeps `made_at`, when the newest backup merged of its
  device was made by that device's clock (`merged::made_after`), which Home
  shows for each other device ("Play from Kim's laptop up to 16:00"), and
  nothing decides by it.
- A backup must pass SQLite's integrity check and match a fresh database's
  schema, and a merge checks the rows and hashes it copied against its plan.
  A restore adopts only sessions that pass this way or that this PC's earlier
  pins confirm up to their newest timing event.
- A fresh install (`ledger::fresh_install`: no sessions, no merged PC, only
  its own `began` entries) that restores another PC's backup with a sound
  ledger takes that PC over (`ledger::Takeover`), unless the player turns it
  off in the restore preview, and the restore then runs as on a PC with
  history. It continues as that PC, the backup's keys for
  it count as its own beside its new key (noted in a signed `took_over`
  entry, and written to `device-keys` and `device-id` only once the restored
  database is in place, which a start that finds them behind completes from
  that entry, `ledger::taken_over_from`), and a merge takes in
  that PC's sessions it lacks only when the backup's PC trusted only keys
  this PC counts as its own for it. A session the backup left running, all
  of whose pins come from taken over keys (`ledger::left_by_takeover`),
  stays open, runs nowhere here and counts up to its last event, until a
  merge brings the end it had there. A PC with history never takes over, and
  neither does a phone, which joins backups as a device of its own.

## Games

- Only Android packages link by themselves, never a PC game or a title. A
  phone game the player picks takes in the games other devices recorded for
  its package only when it is created (`usage/games.rs`), so a game the player
  unlinked stays apart. A restore keeps a phone game that the backup links to
  another device's game of its package one game with it, linked the other
  way round, and drops its other links to games of other devices. A merge
  links a new phone game of another device to the game its package shows
  as here when that is this device's, else to the phone game of its package
  added first on any device, never by the backup's own link, so the way and
  order games come by never change the links and every device shows the app
  once (`merge/linking.rs`). A game shown as the package that is not the
  first follows it with its links, and the first takes its title, cover,
  favorite and hidden state.
- Links between games of PCs travel: a merge takes the links of the
  backup's flat map (`take_links`) and the links the player removed
  (`game_unlinks`, a pair noted with every game the unlinked game counted
  with), both ordered by the logical clock of `db/repo/clock.rs`, which also
  orders statuses and notes. A removal voids the links of its pair made
  before it, a link made again after it counts, of two links of a game the
  later counts, and a game of this device stays the one the other counts as.
  So every device shows a linked game once, whatever order backups come in.
