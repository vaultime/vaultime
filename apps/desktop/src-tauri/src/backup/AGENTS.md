Rules for `apps/desktop/src-tauri/src/backup/`, backups, merges, restores, copied data folders and the sync folder. They add to `apps/desktop/src-tauri/AGENTS.md` and the root `AGENTS.md`.

`files.rs` writes the key files of the ledger, so it follows the Keys of
`apps/desktop/src-tauri/src/integrity/AGENTS.md`. A restore and a copied
data folder give the PC a new key or take another PC's place
(`restore.rs`, `copied.rs`, `plan_takeover`), so they follow its Keys,
Starts and breaks and Takeovers too.

## Copied data folders

- A data folder whose binding marks another machine is a copy
  (`copied.rs`). Before its database opens it is saved as a
  `vaultime-copied` backup, and the PC leaves the old install's keys,
  pairings and sync folder record behind and takes a new id and key. The
  start restores that backup with the takeover off before anything records
  and stops while that fails.
