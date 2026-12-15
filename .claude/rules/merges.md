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
- A backup must pass SQLite's integrity check and, once its staged copy
  got its stand-ins (`dangling::fill_staged`, on the schema of its own
  version, before its migrations), its foreign key check, as a restore
  copies tables with foreign keys off, and match a fresh database's
  schema, and a merge checks the rows and hashes it copied against its
  plan. A restore adopts only sessions that pass this way or that this
  PC's earlier pins confirm up to their newest timing event.
- The staged copy of every backup, and at every start, with or without
  the ledger key, a library that took in rows pointing at nothing before
  that check, give them stand-ins (`db::dangling`): a game for each game
  id that sessions name, with the same id, a fixed title, no program,
  folder or launcher and `stand_in` in its metadata, and a device for
  each device id that sessions name, of the platform `unknown` and
  merged. A session's
  check reads neither row, so its hashes and pins stay, and nothing is
  signed, removed or noted as the player's. Only rows that still point at
  nothing go, unsigned: the events, notes, slices and spans of a session
  not rebuilt and the images, statuses and links of a game nothing names,
  and the history of backups names no device the library lacks. A staged
  stand-in game is the backup's own where its device played it, else it
  comes from the device of its first session, and a restore or merge
  places it as any game of the backup. A backup that holds no real row of
  its own PC offers no takeover (`ledger::plan_takeover`), as a stand-in
  hides whether it is a phone. A restore puts what this PC knows of a
  device or a game in place of its stand-in (`ledger::keep_seen`,
  `devices::ensure_device`, `games::keep_known`), a program, folder or
  launcher only from a game of this PC or for play it did not record, and
  a merge that takes the backup's PC in, with play or with keys that count
  here and wrote the backup's newest ledger entry, the backup's row of a
  stand-in's id where that is none (`copy::replace_stand_ins`): a game
  keeps the player's choices for the stand-in, one of this PC's own play
  stays its own and takes no program, folder or launcher, as a merge
  refuses a backup of this PC, another is placed as `copy_games` places
  one, and a phone game of another device links by its app
  (`linking::link_replaced_apps`). A stand-in matches no title in a
  merge's suggestions or discovery. Renaming a stand-in or pointing it at
  a program clears its flag, so what the player chose stays. While a
  library's fill fails, `may_share` waits, and so do its automatic and
  saved backups and the merges the player starts
  (`dangling::ensure_none`). Only the backup before a restore goes, as the
  restore is the way out. Every foreign key needs its fix there, which a
  test asks for.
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
