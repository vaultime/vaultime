Rules for `apps/desktop/src-tauri/`, the core. They add to the root `AGENTS.md`.

## Schema and migrations

- A shipped migration never changes. A test makes a migration that changes
  a table raise `BACKUP_VERSION`, and one that writes rows raise it or say
  why their meaning stays.
- A migration that copies rows into a table made anew takes only rows
  whose parents are there, as `0026` does, since a start migrates before
  it gives rows that point at nothing their stand-ins (`db::dangling`).
  One that makes `sessions` or `earlier_playtime` anew adds the stand-ins
  of their games and devices first, so no play goes.

## Stand-ins

- Rows that point at nothing get their stand-ins at every start, with or
  without the ledger key, as that signs nothing (`db::dangling`). A fill
  that fails keeps `owes` set, also in the binding, so the next read or
  start tries again, and until then nothing is shared, backed up or
  merged. A backup or merge tries the fill again first
  (`dangling::ensure_none`).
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
