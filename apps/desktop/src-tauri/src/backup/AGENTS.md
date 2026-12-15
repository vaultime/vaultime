Rules for `apps/desktop/src-tauri/src/backup/`, backups, merges, restores, copied data folders and the sync folder. They add to `apps/desktop/src-tauri/AGENTS.md` and the root `AGENTS.md`.

`files.rs` writes the key files of the ledger, so it follows the Keys of
`apps/desktop/src-tauri/src/integrity/AGENTS.md`, whose Trust says which
keys count for a session that comes in. A restore and a copied data folder
give the PC a new key or take another PC's place (`restore.rs`,
`copied.rs`, `plan_takeover`), so they follow its Keys, Starts and breaks
and Takeovers too.

## Merges

- Sessions of another PC come in by merge byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event.
- From the cloud, a first merge, and the first of a PC known only through
  others, counts only the keys that PC registered with the server.
- Newer backups of a PC whose keys this one trusts come in by themselves
  only when they need no confirmation and no session fails, and one that
  waits is tried again only once that may let it in (`merge::Retry`).
- A backup has to come after the newest entry of each of its PC's keys
  merged here by any way (`ledger::comes_after`), so no older copy brings
  back play removed there. A restore keeps these records true to the
  library it brings (`merge::after_restore`).
- A restore puts what this PC knows of a device or a game in place of its
  stand-in (`ledger::keep_seen`, `devices::ensure_device`,
  `games::keep_known`), a program, folder or launcher only from a game of
  this PC or for play it did not record, and a merge that takes the
  backup's PC in, with play or with keys that count here and wrote the
  backup's newest ledger entry, the backup's row of a stand-in's id where
  that is none (`copy::replace_stand_ins`): a game keeps the player's
  choices for the stand-in, one of this PC's own play stays its own and
  takes no program, folder or launcher, as a merge refuses a backup of
  this PC, another is placed as `copy_games` places one, and a phone game
  of another device links by its app (`linking::link_replaced_apps`).
- Each merge record keeps `made_at` (`merged::made_after`), which Home
  shows for each other device, and nothing decides by it.
- A merge links a new phone game of another device by its package alone,
  never by the backup's own link (`merge/linking.rs`), so every device
  shows the app once, whatever way and order its games came by.
- Links between games of PCs travel: a merge takes the links of the
  backup's flat map and the links the player removed (`game_unlinks`),
  both ordered by the logical clock of `db/repo/clock.rs`, which also
  orders statuses and notes (`take_links`). So every device shows a linked
  game once, whatever order backups come in.

## Checks

- A backup must pass SQLite's integrity check and, once its staged copy
  got its stand-ins (`dangling::fill_staged`, on the schema of its own
  version, before its migrations), its foreign key check, as a restore
  copies tables with foreign keys off, and match a fresh database's
  schema, and a merge checks the rows and hashes it copied against its
  plan. A restore adopts only sessions that pass this way or that this
  PC's earlier pins confirm up to their newest timing event.

## Copied data folders

- A data folder whose binding marks another machine is a copy
  (`copied.rs`). Before its database opens it is saved as a
  `vaultime-copied` backup, and the PC leaves the old install's keys,
  pairings and sync folder record behind and takes a new id and key. The
  start restores that backup with the takeover off before anything records
  and stops while that fails.
