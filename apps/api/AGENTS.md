Rules for `apps/api/`, the cloud backup server that players run. They add to the root `AGENTS.md`.

## Migrations

- Every schema change is a new migration, and a shipped one never changes.
  The migrations 0001 to 0004 carry no SPDX lines, as databases recorded
  their checksums, and `REUSE.toml` names their license. New ones carry
  the lines.
