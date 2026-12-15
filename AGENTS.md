# Vaultime

Working guide for this repo. Update it and the `AGENTS.md` of an area when
the structure or the rules change.

These files are public and read by anyone who works on the repo with an AI
agent. Keep them free of personal or private information. Maintainer-only
notes such as infrastructure, credentials locations, open tasks and
decisions live in a local, gitignored `PLAN.md`. Read it first when it
exists, and never commit it.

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
  every account the same (`apps/api/AGENTS.md`).
- Scope: local tracking, a strong UI, local artwork and backups. Defer social
  features, plugins, an iOS app (iOS lets no app read how long other apps
  ran, and it cannot ship for free) and deep launcher integrations.

## Stack and platforms

- Tauri 2 with a Rust core (edition 2024, pinned in `rust-toolchain.toml`:
  bump it on purpose and fix new clippy lints in the same change), React,
  TypeScript, Tailwind CSS and shadcn/ui on Base UI, SQLite through rusqlite
  (bundled). The server is Rust, Axum and PostgreSQL, run with Docker Compose.
- Windows and Linux are first-class: every feature works on both, CI checks
  both. macOS ships too and CI checks the core on a Mac runner, but only a
  test on a real Mac shows its tracking and what macOS asks, as a runner
  shows no prompt. The Android app shares the core and the pages.

## Invariants

Rules that span areas. The rules of each area add to them.

- The app reaches a cloud server only through the core, over https or plain
  http to a server on the same PC, so the window's content security policy
  names no outside address.
- Pages call the device they run on `DEVICE`, the core's messages
  `device!()`: a PC, a Mac or a device on Android. Devices in general or the
  other ones are `ANY_DEVICE` and `any_device!()`: a PC on a desktop, a
  device on Android. A test fails for a page that says PC itself.
- While a QR code, a typed code or a new recovery key shows, the window is
  kept out of screenshots (`FLAG_SECURE` on Android). Where it cannot be,
  as on Linux and a Mac, the secret stays hidden until the player picks
  Show anyway.
- Every schema change is a new migration, which raises `BACKUP_VERSION` when
  it adds or changes a table, a column or what rows mean, and every table
  and setting has its role in `db/roles.rs`.

## Layout and rules by area

Each folder marked `*` keeps the rules of its area in an `AGENTS.md`, which
adds to this file and to those of the folders above it. Read them before
you create or change a file there, and name them in the brief of an agent
sent there. Claude Code loads one only when its Read tool opens a file in
that folder or below, never on a write, a shell read or a search.

```text
apps/desktop/ *       Tauri app: React pages in src/ *, the Rust core in
                      src-tauri/ * with the core's invariants, the Android
                      project in src-tauri/gen/android/ *, and in the core's
                      src/: tracking/ * (also phone play), platform/ *,
                      game_mode/ *, appimage/ *, playtime/ *, integrity/ *
                      (ledger, trust), backup/ * (merges, sync folder),
                      cloud/ *, pairing/ * and phone/ *
apps/api/ *           Cloud backup server that players run, with its Dockerfile
deploy/server/        Its Docker Compose setup, under the rules of apps/api/
deploy/vps/           Install script of the website and downloads on our VPS
docs/                 Privacy policy, website and documentation (site/ *)
packaging/ *          Build images, smoke tests and store manifests
fastlane/             Store texts and pictures of the Android app for F-Droid
scripts/ *            Checks, packaging, the site, the release, screenshots
assets/               Brand assets, screenshots (logo rule: apps/desktop/src/)
.github/ *            CI, the release and their actions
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

- Frontend, from `apps/desktop`: `npm ci`, `npm run typecheck`,
  `npm run lint`, `npm test`, `npm run build`,
  `node --test ../../scripts/*.test.mjs`.
- Rust, from `apps/desktop/src-tauri` or `apps/api`: `cargo fmt`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Docker, from Windows: the scripts of `scripts/AGENTS.md`, like
  `scripts/linux-check.sh` for the Linux CI checks of both crates.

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
  images and lock files, are listed in `REUSE.toml`, files under other terms
  carry their own lines, and `LICENSES/` holds every license text. CI runs
  `reuse lint`, locally `uvx --from "reuse[charset-normalizer]" reuse lint`.

## Docs

- `README.md` is for users only and short: pitch, screenshots, features,
  download and a link to the documentation. No build steps, stack tables,
  infrastructure or internal structure.
- The user documentation in `docs/site` stays true to the code and never
  overstates what the trust checks guarantee (`docs/site/AGENTS.md`).
- Developer and maintainer information goes into `PLAN.md`, or into an
  `AGENTS.md` when it is a general rule safe to publish, which is as public
  as the code. How code works goes into the doc comment of its module.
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
- Ask the maintainer before every `v*` tag push: a tag publishes the update to
  every installed app and the server image, and a ruleset keeps `v*` tags from
  being moved or deleted. A release follows the Releases of `scripts/AGENTS.md`.
- Never commit generated files (`__pycache__`, build output, `.env`) or
  anything private: passwords, keys, tokens, server IPs or personal data.
  Secrets go into GitHub Actions secrets or local files outside the repo.
