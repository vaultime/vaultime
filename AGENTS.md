# Vaultime

Working guide for this repo. Update it when the structure or the rules change.

This file is public and read by anyone who works on the repo with an AI agent.
Keep it free of personal or private information. Maintainer-only notes such as
infrastructure, credentials locations, open tasks and decisions live in a local,
gitignored `PLAN.md`. Read it first when it exists, and never commit it.

## Product

Vaultime is a local-first desktop and Android app that tracks game playtime,
on a PC across launchers and standalone games, on a phone from the system's
usage history. It should feel like a polished game library with trustworthy
session history. Cloud backup is optional and runs on a Vaultime server that
players set up themselves, on a rented server or a NAS. The project runs no
cloud service. Its VPS only hosts the website and the downloads.

## Principles

- Build it the right way from the start. The security of every connection
  and the integrity of play data come before speed and simplicity.
- No insecure code and no gap in integrity wherever a proper design avoids
  it: nothing that tells others who or where a player is, trusts input it did
  not check, or can lose, double or bend play time. Such a gap is a bug, also
  when it looks rare.
- No shortcuts or quick fixes, and never a weakness that the docs, a message
  or the word "rare" explains where it can be fixed. When the right design is
  more work, do that work. What truly cannot be avoided fails safe and says
  what happened and what to do.

## Product rules

- The app stays fully usable offline. Cloud is an extra, never a dependency.
- Silent in the background: no notifications, toasts, reminders or windows
  that open by themselves. Only a database that does not open stops it with a
  message.
- Tracking logic lives in Rust. The pages only present, and the core works
  out every play time they show, so the journal and the stats agree.
- Play history is event-sourced, never a single mutable total. Runtime,
  active playtime and idle time are tracked and shown apart.
- Anti-tamper is integrity scoring, not prevention. Never overstate local
  guarantees. Trust labels: `Local`, `Suspicious`, `Recovered`, and `Edited`
  or `Manual` for the player's changes. A correction is an event with the old
  values and a reason, never an overwrite without a trace. `Verified` only
  for server-backed validation.
- No paywalls, subscriptions, tiers or billing. A player's server treats
  every account the same, and its limits only keep one account from filling
  it. Its operator opens sign-ups with `VAULTIME_OPEN_SIGNUPS` and may ask for
  one shared code, `VAULTIME_SIGNUP_CODE`. No invites, roles or admins.
- Scope: local tracking, a strong UI, local artwork and backups. Defer social
  features, plugins, an iOS app (iOS lets no app read how long other apps
  ran, and it cannot ship for free) and deep launcher integrations.

## Stack and platforms

- Tauri 2 with a Rust core (edition 2024, pinned in `rust-toolchain.toml`:
  bump it on purpose and fix new clippy lints in the same change), React,
  TypeScript, Tailwind CSS and shadcn/ui on Base UI, SQLite through rusqlite
  (bundled). The server is Rust, Axum and PostgreSQL, run with Docker Compose.
- Windows and Linux are first-class: every feature works on both, CI checks
  both. macOS ships too: CI checks the core on a Mac runner, and the release
  builds one universal app for Apple silicon and Intel Macs signed by
  Vaultime's own certificate, starts it (`packaging/macos/smoke-test.sh`)
  and publishes its disk image, `Vaultime.dmg` on the website, and the
  updater's archive of it. Only a test on a real Mac shows its tracking and
  what macOS asks, as a runner shows no prompt. The Android app
  shares the core and the pages and ships with the next release.
- `boot` is the start every app shares. `desktop.rs` adds the tracker,
  discovery, the tray, the window and the login item, and the phone shell in
  `phone/` runs the engine without a tracker. On Linux `--game-mode` runs
  the desktop's core for the Steam Deck's Game Mode without Tauri, so
  without the window, the tray, the updater or the login item
  (`game_mode/`). Code that only a desktop has, like the tray, window
  sizes, dialogs, the updater and the login item, sits behind
  `cfg(desktop)`, with its crates and its capability in `desktop.json`.

## Rules by area

The rules of each area live in an `AGENTS.md` next to its code, which adds
to this file and to those of the folders above it, or, for an area not
moved there yet, in `.claude/rules/`. Read the file of an area before you
create or change a file there, and name it in the brief of an agent sent
there. Claude Code loads an `AGENTS.md` only when its Read tool opens a
file in that folder or below, never on a write, a shell read or a search,
and a file of `.claude/rules/` once a file its `paths` name is read or
edited.

- `apps/desktop/AGENTS.md`: running the app.
- `apps/desktop/src-tauri/AGENTS.md`: the core, its start, lock and quit,
  the Mac, the credential store, logs, migrations and stand-ins, which
  games link by themselves.
- `apps/desktop/src-tauri/gen/android/AGENTS.md`: the Android project.
- `apps/desktop/src-tauri/src/tracking/AGENTS.md`: the tracker, the clock,
  the timeline, the play a phone reads and its copies.
- `apps/desktop/src-tauri/src/platform/AGENTS.md`: activity on each
  platform, the window in front, quit signals and the end of a session.
- `apps/desktop/src-tauri/src/game_mode/AGENTS.md`: Game Mode.
- `apps/desktop/src-tauri/src/appimage/AGENTS.md`: the AppImage's copies.
- `apps/desktop/src-tauri/src/playtime/AGENTS.md`: play slices and spans,
  what pages read.
- `apps/desktop/src-tauri/src/integrity/AGENTS.md`: the ledger, its keys
  and pins, starts and breaks, which keys count, clock checks, claims,
  takeovers.
- `apps/desktop/src-tauri/src/backup/AGENTS.md`: merges, their checks,
  restores, copied data folders, after play, paired backups, the sync
  folder's key, the player's steps on it, copies and ways in.
- `apps/desktop/src-tauri/src/cloud/AGENTS.md`: the cloud client, phone
  links.
- `apps/desktop/src-tauri/src/pairing/AGENTS.md`: pairing at home.
- `apps/desktop/src-tauri/src/phone/AGENTS.md`: the phone shell, its pass.
- `apps/desktop/src/AGENTS.md`: the pages.
- `apps/api/AGENTS.md`: the server.
- `packaging/AGENTS.md`: signing pins, smoke tests and store manifests.
- `scripts/AGENTS.md`: Docker checks, downloads and releases.
- `.github/AGENTS.md`: CI and the release.
- `docs/site/AGENTS.md`: the website and the user docs.
- `pages.md`: platforms on pages, the design system, frontend checks, site.
- `android.md`: the Android window, its build, signing and emulator runs.

## Invariants

Rules that span areas. The rules of each area add to them. The core
entities are `Game`, `GameAsset`, `Session`, `SessionEvent`, `Device` and
`BackupSnapshot`.

- Session events are append-only and hash-chained, written only through
  `append_session_event`, which pins them. A session row's totals match its
  newest timing event, and after the first closing event only corrections
  follow. The tracker writes a checkpoint on every change between active
  and idle and at least every `CHECKPOINT_INTERVAL`, so the time between
  two checkpoints is all of one kind.
- Games are linked, never merged. `game_links` maps a game to the game it
  counts as, another install on this PC (still tracked) or a game of another
  PC. The map stays flat: a linked game is never a target, and linking a
  target moves its links along. Linked games show as the game they count as,
  while launcher rules, like Steam's earlier playtime, read the game that
  recorded a session.
- Every edit of the player notes itself with `settings::note_player_change`,
  as a device shares its backups by itself, to the cloud and the sync
  folder, only once it holds something of the player's own
  (`backup::holds_own`): play it recorded or such a change. Discovery, phone
  app picks, automatic merges and restores add rows without it.
- The app reaches a cloud server only through the core, over https or plain
  http to a server on the same PC, so the window's content security policy
  names no outside address.
- One Vaultime runs on a data folder: its process holds the lock on
  `core.lock` there while it runs (`core_lock`), and a second start ends.
- Never close or recover a session another PC recorded, never extend a
  merged PC's chain, and keep foreign games out of the tracker. A session
  of another PC that still runs stays open, out of the live views, and
  counts up to its last event until a merge brings its end.
- Nothing is shared or merged by itself while a pin is owed or the ledger
  key is held in memory alone (`ledger::may_share`).
- A write that may move how a copy of phone play stands with its check
  (`copies::trust_fingerprint`), as trust in a key by a pairing or a
  phone's link, a merge or a ledger key read late, calls
  `Database::ask_look`, so the upkeep builds the slices again.
- Pages call the device they run on `DEVICE`, the core's messages
  `device!()`: a PC, a Mac or a device on Android. Devices in general or the
  other ones are `ANY_DEVICE` and `any_device!()`: a PC on a desktop, a
  device on Android. A test fails for a page that says PC itself.
- While a QR code, a typed code or a new recovery key shows, the window is
  kept out of screenshots (`FLAG_SECURE` on Android). Where it cannot be,
  as on Linux and a Mac, the secret stays hidden until the player picks
  Show anyway.
- Work in the background calls the credential store only through
  `secure_storage::quietly`, which never lets it ask the player.
- Every schema change is a new migration, which raises `BACKUP_VERSION` when
  it changes a table, a column or what rows mean, and every table and
  setting has its role in `db/roles.rs`.
- Match games conservatively by executable path, install folder and
  fingerprints. Expect suspend and resume, crashes and unclear process
  exits, and keep debug visibility high, as tracking correctness is the
  biggest product risk.

## Layout

```text
apps/desktop/       Tauri app, React in src/, Rust in src-tauri/
apps/api/           Cloud backup server that players run, with its Dockerfile
deploy/server/      Docker Compose setup of that server, for players
deploy/vps/         Install script of the website and downloads on our VPS
docs/               Privacy policy, landing page and documentation (docs/site)
packaging/          Build images, smoke tests and store manifests: linux,
                    android, macos, windows, aur (from the deb), winget
fastlane/           Store texts, icon and pictures of the Android app, where
                    F-Droid looks, drawn by scripts/store-pictures.mjs
scripts/            Checks, packaging, cloud round trip, site deploy, release,
                    logo, UI screenshots, layout checks, social preview
assets/             Brand assets, the README screenshots and the social preview
LICENSES/           The text of every license in use
REUSE.toml          Licenses of the files without SPDX lines
.claude/rules/      The rules of each area, see Rules by area
```

## Commands

Run the checks for everything you touched before calling work done, on both
Windows and Linux when platform code changed. CI treats warnings as errors.
Keep the suites fast and the coverage high: small focused tests, shared
setup, timing or large-history tests behind `#[ignore]` as in `perf.rs`.
Check the suite time after adding tests, and cover the edges of new logic,
above all in tracking and integrity code. Name tests short and plain, the
behavior in about five words at most, like `quit_backup_in_data_folder` or
`it("hides the secret")`. Setup and edge details go into the test or a
one-line comment, never into the name. Tests live next to the code, those
of the scripts as `scripts/*.test.mjs` for `node --test`.

### Frontend, from `apps/desktop`

- `npm ci`, `npm run typecheck`, `npm run lint`, `npm test`, `npm run build`,
  `node --test ../../scripts/*.test.mjs`.
- `npm run tauri dev` starts the app. A debug build keeps its cloud sign-in
  and its pairings apart from an installed Vaultime, while both read one
  data folder with its ledger key and sync folder key.

### Rust, from `apps/desktop/src-tauri` or `apps/api`

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- In `src-tauri`, `cargo test` writes the TypeScript types of what the core
  sends to `src/lib/bindings` (ts-rs, types marked
  `#[cfg_attr(test, derive(ts_rs::TS), ts(export))]`), which `lib/types.ts`
  re-exports. Commit them as written. A type the pages narrow extends the
  generated one there.
- `bash scripts/mac-clippy.sh`, from anywhere in the repo, runs clippy on the
  core for macOS on Windows or Linux. It links nothing, so only CI's Mac
  runner builds and tests the Mac code.
- App logs: `%LOCALAPPDATA%\com.vaultime.app\logs` on Windows,
  `~/.local/share/com.vaultime.app/logs` on Linux.

### Docker, from Windows

- `scripts/linux-check.sh`: the Linux CI checks of both crates.
- `scripts/linux-package.sh`: builds the Linux packages on Ubuntu 22.04 and
  starts them on Debian, Ubuntu, Fedora, Arch and openSUSE. The AppImage's
  check needs FUSE in containers, or `VAULTIME_PACKAGE_WITHOUT_FUSE=1`.
- `scripts/api-tests.sh`: every server test, also those against PostgreSQL
  (feature `db-tests`), which a plain `cargo test` leaves out.
- `scripts/cloud-e2e.sh`: a cloud round trip of the core against the server
  image. Run it after changes to the backup format or the backup API.
- `scripts/android-build.sh`: the Android APK, see `android.md`.
- `scripts/aur-check.sh`: builds the AUR package, writes its `.SRCINFO`,
  installs it and checks it. The package leaves updates to the AUR
  (`/usr/lib/vaultime/package-manager`).
- Build volumes, containers and networks carry a hash of the worktree's
  path (`scripts/docker-worktree.sh`), as cargo would take another
  worktree's build for current, and the scripts run the image they built by
  its id. That file says how to remove the volumes of old worktrees.

### Packages

- `scripts/winget-manifest.sh <version>` points `packaging/winget` at a
  published release, and `winget validate --manifest packaging/winget`
  checks it.

## Code style

- Match the surrounding code. Comments are short and plain and only say what
  the code cannot.
- In comments, docs, UI copy and commit messages: no em or en dashes, no
  semicolons in sentences, no decorative banners and no filler words like
  "robust", "seamless", "leverage" or "comprehensive".
- Never name other playtime trackers or competing apps anywhere. Launchers
  and tools Vaultime reads data from may be named.
- Never name another project, company, product or paper as the model or
  source of an idea in code, comments, tests, docs, the site, commits or
  pull requests. Say what the code does instead. A standard is named only
  where the code follows it, like a header, a format or its parameters.
- No magic numbers. Every value that tunes behavior is a named constant with
  its unit in the name (`_MS`, `_SECS`, `_BYTES`) and a one-line doc comment,
  in `apps/desktop/src/lib/constants.ts`,
  `apps/desktop/src-tauri/src/constants.rs` or `apps/api/src/constants.rs`. A
  value shared by the pages and the core says so in both. Exempt are 0, 1,
  plain arithmetic, values fixed by an outside format or API, tests and
  sample data, and styling, which lives in Tailwind classes and `index.css`.
  A limit that has to hold a maximum, as a body cap holds the largest
  request, is worked out in code from the maxima it holds, and a test
  builds that largest case, so the limit follows when one of them changes.
- Keep dependencies on current stable versions and drop unused ones.
- Every source file starts with the two SPDX lines of its neighbors:
  `AGPL-3.0-or-later` for the server (`apps/api`, `deploy/server`),
  `GPL-3.0-or-later` for everything else. Outside code needs a license that
  fits both. Files that cannot carry the lines, such as JSON, Markdown,
  images and lock files, are listed in `REUSE.toml`, the logo files and app
  icons as `LicenseRef-Vaultime-Brand`, as the licenses do not cover the name
  and the logo. Files under other terms carry their own lines: the AppStream
  metadata `CC0-1.0`, and Google's Android robot `CC-BY-3.0`, credited in the
  third-party notices. `LICENSES/` holds every license text. CI runs
  `reuse lint`, locally `uvx --from "reuse[charset-normalizer]" reuse lint`.

## Docs

- `README.md` is for users only and short: pitch, screenshots, features,
  download and a link to the documentation. No build steps, stack tables,
  infrastructure or internal structure.
- The user documentation is one Markdown file per page in `docs/site/docs`
  (sidebar `DOCS_NAV` in `scripts/build-site.py`), the launcher guides the
  same in `docs/site/guides` (`GUIDES_NAV`). Keep both true to the code and
  never overstate what the trust checks guarantee.
- Developer and maintainer information goes into `PLAN.md`, or into
  an `AGENTS.md` or a file of `.claude/rules/` when it is a general rule
  safe to publish. Both are as public as the code.
- `CHANGELOG.md` records user-visible changes per release.

## Git

- Never add `Co-Authored-By` or any other AI attribution to commits or pull
  requests.
- Subjects read `<file or module>: <message>`, lowercase and imperative, like
  `desktop/tracking: skip time while the machine sleeps`. A plain body is
  optional.
- A commit holds one behavior with its tests and docs, and builds and passes
  the checks on its own. A larger feature lands as a series of such steps,
  split where the behavior splits, never by line count.
- Work reaches `main` only through a branch: push it, run
  `gh workflow run ci.yml --ref <branch>`, and once it passes open a pull
  request that says what changed, why, and how it was checked. Author and
  committer are the local git identity, so merge by fast-forwarding `main`
  locally and pushing, as GitHub's merge buttons replace the committer.
- In a release, the release commit with the version bump and the dated
  `CHANGELOG.md` entry comes last and is re-created when fixes come in. It
  lands on `main` through a pull request, and the tag waits for CI on `main`
  to pass. `python scripts/release-version.py <version>` writes the version
  everywhere and refuses one whose tag exists or that lacks its store notes
  (`fastlane/metadata/android/en-US/changelogs/<version code>.txt`), which
  the release workflow checks again.
- Ask the maintainer before every `v*` tag push: a tag publishes the update to
  every installed app and the server image, and a ruleset keeps `v*` tags from
  being moved or deleted.
- Never commit generated files (`__pycache__`, build output, `.env`) or
  anything private: passwords, keys, tokens, server IPs or personal data.
  Secrets go into GitHub Actions secrets or local files outside the repo.
