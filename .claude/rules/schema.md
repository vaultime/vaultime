---
paths:
  - "apps/desktop/src-tauri/migrations/**"
  - "apps/desktop/src-tauri/src/db/**"
  - "apps/api/migrations/**"
  - "apps/desktop/src/lib/settings.ts"
---

# Schema and settings

- Every schema change is a new migration, and a shipped one never changes.
  The API migrations 0001 to 0004 carry no SPDX lines, as databases recorded
  their checksums, and `REUSE.toml` names their license. New ones carry the
  lines.
- Raise `BACKUP_VERSION` with every migration that adds or changes a table, a
  column or what rows mean. A test makes a migration that changes a table
  raise it, and one that writes rows raise it or say why their meaning stays.
  A backup of a newer Vaultime with the same backup version comes in once its
  staged copy has this version's indexes and no newer migration names.
- Every table and setting has its role in `db/roles.rs`: what a restore does
  with it, how an automatic backup's fingerprint reads it, whether it stays
  with a PC and whether the page may change it. A test fails without one.
  Pages read and save settings only through `SETTINGS` in `lib/settings.ts`,
  which reads each stored text as the core does, and a test keeps its keys
  the same as those the page may change.
