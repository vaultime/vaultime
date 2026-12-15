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
