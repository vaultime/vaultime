Rules for `apps/api/`, the cloud backup server that players run. They add to the root `AGENTS.md`.

## Accounts

- The server treats every account the same, and its limits only keep one
  account from filling it. Its operator opens sign-ups with
  `VAULTIME_OPEN_SIGNUPS` and may ask for one shared code,
  `VAULTIME_SIGNUP_CODE`. No invites, roles or admins.

## Requests

- A renewal sends the access token it replaces, expired or not, as its
  bearer token, which the server reads only to count the renewal among that
  device's requests.
- The server keeps the 64 answers clients count on (`REPLAYS_PER_DEVICE`):
  a client whose change waits sends nothing else (`Online::open`), so no
  other request pushes the change's answer out. A request for a change's
  kept answer, unsigned and with the token the change went with, makes
  nothing.
- The server's cap on a grant (`MAX_LINK_GRANT_HEX_CHARS`) takes the
  core's `LINK_GRANT_MAX_HEX_CHARS`, the most a PC seals for a phone whose
  sealed request names a version from `LINK_GRANT_GROWN_SINCE` on.

## Migrations

- Every schema change is a new migration, and a shipped one never changes.
  The migrations 0001 to 0004 carry no SPDX lines, as databases recorded
  their checksums, and `REUSE.toml` names their license. New ones carry
  the lines.

## Commands

- `docker build -t vaultime-server apps/api` builds the server image.
- `scripts/api-tests.sh` runs every server test, also those against
  PostgreSQL (feature `db-tests`), which a plain `cargo test` leaves out.
- Run `scripts/cloud-e2e.sh` after changes to the backup API.
