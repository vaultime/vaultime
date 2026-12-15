Rules for `apps/desktop/src-tauri/`, the core. They add to the root `AGENTS.md`.

## Invariants of the core

- Only Android packages link by themselves, never a PC game or a title.

## Credential store

- Every write to the credential store is read back and compared, and on
  Android an empty commit of the store's file says whether the disk took
  it, as the store keeps no answer of its own (`secure_storage.rs`). So a
  sign-in a full disk dropped fails at once instead of going missing at
  the next start. A Mac reads nothing back, as the keychain says itself
  when a write fails and a read would ask a player who allowed Vaultime
  only once a second time.
- A Mac's keychain names the build that wrote an entry by its code hash,
  so after an update a quiet read finds the entry locked: `would_ask` in
  `secure_storage.rs` counts that answer as locked, as it does a locked
  keychain's.
- Work in the background reads the static key of pairing without asking
  and never makes one (`credentials.rs`).

## Window, updates and bundle

- macOS asks before pairing or a server at home reach the network at home,
  and `src-tauri/Info.plist` says why.

## Schema and migrations

- A shipped migration never changes. A test makes a migration that changes
  a table raise `BACKUP_VERSION`, and one that writes rows raise it or say
  why their meaning stays.
- A migration that copies rows into a table made anew takes only rows
  whose parents are there, as `0026` does, since a start migrates before
  it gives rows that point at nothing their stand-ins (`db::dangling`).
  One that makes `sessions` or `earlier_playtime` anew adds the stand-ins
  of their games and devices first, so no play goes.
- Every foreign key needs its fix in the stand-in fill of `db::dangling`,
  which a test asks for.

## Stand-ins

- The staged copy of every backup, and at every start, with or without
  the ledger key, a library that took in rows pointing at nothing before
  the foreign key check of Checks in
  `apps/desktop/src-tauri/src/backup/AGENTS.md`, give them stand-ins
  (`db::dangling`): a game for each game id that sessions name, with the
  same id, a fixed title, no program, folder or launcher and `stand_in` in
  its metadata, and a device for each device id that sessions name, of the
  platform `unknown` and merged. A session's check reads neither row, so
  its hashes and pins stay, and nothing is signed, removed or noted as the
  player's. Only rows that still point at nothing go, unsigned: the events,
  notes, slices and spans of a session not rebuilt and the images,
  statuses and links of a game nothing names, and the history of backups
  names no device the library lacks.
- Rows that point at nothing get their stand-ins at every start, with or
  without the ledger key, as that signs nothing (`db::dangling`). A fill
  that fails keeps `owes` set, also in the binding, so the next read or
  start tries again, and until then nothing is shared, backed up or
  merged: while a library's fill fails, `may_share` waits, and so do its
  automatic and saved backups and the merges the player starts. A backup
  or merge tries the fill again first (`dangling::ensure_none`). Only the
  backup before a restore goes, as the restore is the way out.
- A staged stand-in game is the backup's own where its device played it,
  else it comes from the device of its first session, and a restore or
  merge places it as any game of the backup. A stand-in matches no title
  in a merge's suggestions or discovery. Renaming a stand-in or pointing it
  at a program clears its flag, so what the player chose stays.
- Before the stand-ins, earlier playtime of a game the library lacks goes,
  as the launcher's next import brings it again and a stand-in's would
  count beside the game. Then a session whose row is gone comes back from
  its events where they reach and match every pin of it in an entry that
  holds and no such entry notes it removed
  (`integrity::session_from_events`), so no pinned play goes and none that
  lost its end comes back. One of this PC that comes back open, also from
  a fill after the start, is closed as Recovered by the tracker, which
  looks for sessions it does not run each time the library changed
  (`Tracker::tick`), as at a start.
- A stand-in gets its title or name when it is made, in the order of its
  first session, numbered from the second on after the highest number in
  use (`dangling::number_stand_ins`), so several are told apart and none
  changes its name later. A merge names the stand-ins it brings the same
  way after those here.

## Rules of other folders

- `boot.rs` follows the Keys, the Pins and the waiting key, the Starts and
  breaks and the Takeovers of `apps/desktop/src-tauri/src/integrity/AGENTS.md`
  and the Copied data folders of
  `apps/desktop/src-tauri/src/backup/AGENTS.md`, and `recovery.rs` the
  Starts and breaks and the Keys of the first.
- `db/repo/games.rs` and `db/repo/clock.rs` follow the Merges of
  `apps/desktop/src-tauri/src/backup/AGENTS.md`, where a restore and a
  merge put known rows in place of stand-ins and links travel.
- `db/repo/sessions.rs` follows `apps/desktop/src-tauri/src/playtime/AGENTS.md`,
  and `db/repo/corrections.rs` the trim in its Slices and spans and the
  Copies of a phone's play of `apps/desktop/src-tauri/src/tracking/AGENTS.md`.
