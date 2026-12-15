---
paths:
  - "apps/desktop/src-tauri/src/backup/merge/**"
  - "apps/desktop/src-tauri/src/backup/{restore,cloud_merge,paired,remote,checks}.rs"
  - "apps/desktop/src-tauri/src/db/repo/{games,clock}.rs"
  - "apps/desktop/src-tauri/src/tracking/usage/games.rs"
  - "apps/desktop/src-tauri/src/integrity/ledger/{trust,lifecycle}.rs"
  - "apps/desktop/src-tauri/src/db/dangling.rs"
---

# Merges and games

How the backups of other devices come in and how games link. The docs of
`backup/merge/`, `integrity/ledger/trust.rs` and `db/repo/clock.rs` hold
how each step works.

## Merges and trust

- Sessions of another PC come in by merge byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event.
- A session is taken in, with an `adopted` entry, only after it passes its
  check with the keys that count for the PC that recorded it
  (`ledger::Trust`): this PC's own for its own sessions and for a backup
  that claims to be this PC, the keys trusted for a PC, those alone, with
  those they handed over to in a sound ledger, for a PC seen without keys
  of its own those of the backup's PC if that one was trusted before, and
  the backup's keys for a PC never seen, which its first merge trusts in
  `trusted` entries. Any other new key counts only once the player
  confirms it, which also vouches for its sessions that came in unvouched.
  From the cloud, a first merge, and the first of a PC known only through
  others, counts only the keys that PC registered with the server.
- Newer backups of a PC whose keys this one trusts come in by themselves
  only when they need no confirmation and no session fails, and one that
  waits is tried again only once that may let it in (`merge::Retry`). Play
  relayed from a trusted PC counts only with that PC's own pins, whose
  sound ledgers a merge takes in byte for byte (`ledger::relayed_keys`).
- A backup has to come after the newest entry of each of its PC's keys
  merged here by any way (`ledger::comes_after`), so no older copy brings
  back play removed there. A restore keeps these records true to the
  library it brings (`merge::after_restore`).
- A backup must pass SQLite's integrity check and its foreign key check,
  as a restore copies tables with foreign keys off, and match a fresh
  database's schema, and a merge checks the rows and hashes it copied
  against its plan. A restore adopts only sessions that pass this way or
  that this PC's earlier pins confirm up to their newest timing event.
- A library that took in rows pointing at nothing before that check
  drops them once it holds the ledger key, at a start or as a key that
  waited reads (`ledger::waiting`), and shares nothing before, as
  `may_share` waits for it, while its automatic and saved backups and
  the merges the player starts wait too (`dangling::ensure_none`), as no
  restore takes their backups. Only the backup before a restore goes, as
  the restore is the way out. A session whose game or device is gone goes
  with a `removed` entry, as its check reads neither, so it may be
  pinned. The rows of a gone session or game go without one, and the
  history of backups names no device the library lacks. Every foreign key
  needs its fix there, which a test asks for.
- Each merge record keeps `made_at` (`merged::made_after`), which Home
  shows for each other device, and nothing decides by it.
- A fresh install (`ledger::fresh_install`) that restores another PC's
  backup with a sound ledger takes that PC over (`ledger::Takeover`),
  unless the player turns it off in the restore preview, and the restore
  then runs as on a PC with history. It continues as that PC, whose keys
  in the backup count as its own beside its new key, in a signed
  `took_over` entry that a start completes from
  (`ledger::taken_over_from`). A session the backup left running stays open
  and counts up to its last event (`ledger::left_by_takeover`). A PC with
  history never takes over, and neither does a phone.

## Games

- Only Android packages link by themselves, never a PC game or a title. A
  phone game the player picks takes in the games other devices recorded
  for its package only when it is created (`usage/games.rs`), so a game the
  player unlinked stays apart. A merge links a new phone game of another
  device by its package alone, never by the backup's own link
  (`merge/linking.rs`), so every device shows the app once, whatever way
  and order its games came by.
- Links between games of PCs travel: a merge takes the links of the
  backup's flat map and the links the player removed (`game_unlinks`),
  both ordered by the logical clock of `db/repo/clock.rs`, which also
  orders statuses and notes (`take_links`). So every device shows a linked
  game once, whatever order backups come in.
