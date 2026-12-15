---
paths:
  - "apps/desktop/src-tauri/migrations/**"
  - "apps/desktop/src-tauri/src/db/**"
  - "apps/api/migrations/**"
  - "apps/desktop/src/lib/settings.ts"
---

# Schema and settings

Migrations and the roles of tables and settings. The docs of `db/` and
`backup/checks.rs` hold how a backup of another version is read.

- Every schema change is a new migration, and a shipped one never changes.
  The API migrations 0001 to 0004 carry no SPDX lines, as databases recorded
  their checksums, and `REUSE.toml` names their license. New ones carry the
  lines.
- Raise `BACKUP_VERSION` with every migration that adds or changes a table, a
  column or what rows mean. A test makes a migration that changes a table
  raise it, and one that writes rows raise it or say why their meaning stays.
- A migration that copies rows into a table made anew takes only rows
  whose parents are there, as `0026` does, since a start migrates before
  it gives rows that point at nothing their stand-ins (`db::dangling`).
  One that makes `sessions` or `earlier_playtime` anew adds the stand-ins
  of their games and devices first, so no play goes.
- Every table and setting has its role in `db/roles.rs`: what a restore does
  with it, how an automatic backup's fingerprint reads it, whether it stays
  with a PC and whether the page may change it. A test fails without one.
