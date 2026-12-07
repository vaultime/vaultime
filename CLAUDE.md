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

## Stack

- Desktop shell: Tauri 2
- Core: Rust, edition 2024
- Frontend: React, TypeScript, Tailwind CSS, shadcn/ui on Base UI
- Local storage: SQLite through rusqlite (bundled)
- Cloud server: Rust, Axum and PostgreSQL, run by players with Docker Compose

## Platforms

- Windows and Linux are both first-class. Every feature has to work on both
  and CI checks both.
- macOS is a preview. CI checks the core on a Mac runner, and the release
  workflow builds a universal disk image, signed only ad hoc, starts it
  (`packaging/macos/smoke-test.sh`) and keeps it as a workflow artifact,
  never published until someone tested its tracking on a real Mac. It reads
  the frontmost app from AppKit and the idle time from Quartz, neither of
  which asks for a permission, and reads controllers through
  GameController. Pairing and a server at home make macOS 15 and later
  ask for the network at home, and `src-tauri/Info.plist`, which Tauri
  merges into the app's own, says why. It leaves updates to the website,
  whose `latest.json` Settings, About reads while it is open, as on a
  phone (`updates.rs`).
- The Android app is the same core and pages. `boot` is the start every app
  shares. The desktop shell in `desktop.rs` adds the tracker, discovery, the
  tray, the window and the login item on top, the phone shell in `phone/`
  an engine without a tracker, and its page says what the desktop shows in
  message boxes. Code that only a desktop has, like the tray, window sizes,
  dialogs, the updater and the login item, sits behind `cfg(desktop)` with
  its crates and its capability in `desktop.json`. The pages know a phone
  build by `PHONE` and a Mac build by `MAC` in `lib/platform.ts`, from the
  platform the Tauri CLI builds for, and `CAN` leaves out what a phone
  cannot do. A phone picks no folders or programs (`CAN.useFiles`) but
  saves and opens single files (`CAN.saveFiles`) through Android's
  picker, which `saveFile` and `openFile` in `lib/platform.ts` choose,
  copied to and from its cache by `phone/documents.rs`. So a backup also
  goes as one zip file, which every device restores (`backup/packed.rs`).
  The pages call the device they run on `DEVICE` and the core's
  messages `device!()`, a PC on Windows and Linux, a Mac on macOS and a
  device on Android. Devices in general and the other ones, which may be
  PCs beside a Mac too, are `ANY_DEVICE` and `any_device!()`, a PC on a
  desktop and a device on Android. A test fails for a page that says PC
  itself. CI checks the core with clippy for
  `aarch64-linux-android`, builds the APK and starts it in the emulator,
  where the app also signs up on a server with a certificate of its own
  on the runner, trusts it by the fingerprint in its log and backs up.
- The Android window draws edge to edge, but its activity keeps the page
  clear of the system bars, the cutout and the keyboard itself, as WebView
  reports them only from version 140, and tells the page the rest as CSS
  variables on its root, set before its scripts run: `--gesture-*` for the
  strips where a swipe means back or home, which sliders keep clear of,
  `--keyboard`, `--window-*` for
  its size without the keyboard, which picks the shell, so typing never
  changes it (`lib/page-environment.ts`), `--os-contrast` for the contrast
  Android 14 and later ask for, and `--os-text-scale`, as
  WebView's own text zoom is off (`PageEnvironment.kt`). The layout checks
  tell a phone and a tablet the keyboard the same way. The bars take the
  window tone of the page through
  `set_window_look`, as the title bar does on a desktop. The smoke test
  checks that the page lies below the bars, hears them and colors them,
  and that turning, a larger text or display size never starts the page
  anew, which `configChanges` in the manifest keeps from happening. Android's back
  closes an open dialog, menu or search first, as the dialog and menu
  parts call `useBackCloses` (`lib/back-layers.ts`), which takes back over
  only while one is open, so on the first page Android plays its own back
  to home animation.
- Windows uses Win32 APIs for foreground and idle detection. Linux talks to
  the X server directly (x11rb, XWayland included) and reads GNOME's idle
  monitor over D-Bus on Wayland, with a CPU heuristic as the fallback.
- Controller input counts as activity: XInput and Raw Input HID reports on
  Windows, with the report layouts of Steam, PlayStation and Switch
  controllers that Steam switches them to, the evdev devices of controllers
  on Linux, and GameController's extended gamepads on macOS 11.3 and later,
  read only on the main queue through a handler that sets an atomic for
  the tracker. Never open keyboards or mice directly. Raw Input listens only to
  the controller usages of Generic Desktop, as vendor pages carry keyboard
  and mouse data too, so Steam controllers are opened by their device path.

## Layout

```text
apps/desktop/       Tauri app, React in src/, Rust in src-tauri/
apps/api/           Cloud backup server that players run, with its Dockerfile
deploy/server/      Docker Compose setup of that server, for players
deploy/vps/         Install script of the website and downloads on our VPS
docs/               Privacy policy, landing page and documentation (docs/site)
packaging/linux/    Linux build image, AppStream metadata and package smoke test
packaging/android/  Android build image, APK build and emulator smoke test
packaging/macos/    Smoke test of the macOS disk image
packaging/windows/  Smoke test of the Windows setup
packaging/aur/      PKGBUILD of the vaultime-bin AUR package, made from the deb
packaging/winget/   winget manifests of the latest release
fastlane/           Store texts, icon and pictures of the Android app, where
                    F-Droid looks, drawn by scripts/store-pictures.mjs
scripts/            Dev helpers: Linux checks, packaging, cloud round trip, site
                    deploy, release version and upload, logo, UI
                    screenshots, layout checks, social preview
assets/             Brand assets, the README screenshots and the social preview
LICENSES/           The text of every license in use
REUSE.toml          Licenses of the files without SPDX lines
```

## Commands

Frontend, from `apps/desktop`:

- `npm ci`
- `npm run tauri dev` starts the app. Debug builds keep their cloud sign-in
  in their own keyring entries, so trying one never signs out an installed
  Vaultime.
- `scripts/third-party-notices.mjs` writes `public/third-party-notices.txt`
  (gitignored) from `cargo metadata` and `package-lock.json`. Tauri runs it
  before every dev and build run, Settings, About shows it.
- `npm run typecheck`, `npm run lint`, `npm test` and `npm run build`
- Tests live next to the code as `*.test.ts` and run in six time zones (see
  `vitest.config.ts`) with a German locale, so code that mixes up local and
  UTC days fails somewhere. Only files whose code reads no date, time or clock
  run in one, listed in `ZONE_FREE` there. Component tests are `*.test.tsx`,
  render with Testing Library in happy-dom and run once. The logic tests share
  one module cache, so one that mocks a module imports it and the code under
  test after `vi.resetModules()` and resets them again in `afterEach`, as
  `platform.test.ts` and `tauri.test.ts` do, or the next file imports the
  mocked copies. A new page takes its route in `features/shell/pages.tsx` and
  its place, which the rail, the tabs and the palette read, in
  `features/shell/places.ts`. `App.test.tsx` opens every route on the sample
  data of `dev/mock-ipc.ts`, fails on any logged error and fails for a route
  that `dev/sample-pages.ts` leaves out, the list the layout checks measure
  too.
- `bash ../../scripts/layout-check.sh` runs the layout checks in `layout/`:
  every sample page, measured screen by screen by `layout/probe.ts` at the
  smallest free window and each preset in Edge on Windows and in WebKit,
  once more at the two largest text sizes of Settings in turn, the smallest
  window at the largest always, and
  as the Android app in Chromium: phones, tablets and foldables by touch and
  Chromebook windows by mouse, at Android's text scales in turn, so every
  page meets every scale and every size meets every scale. A page opens once
  and is measured at each size in turn, each page starting at another size.
  Each engine runs where it draws text as the app does, so the Linux passes
  run in Playwright's image through Docker. The probe finds a page wider
  than the window, a box that scrolls sideways, text off screen, cut off
  without an ellipsis, shortened in a control or in text marked
  `data-layout-whole`, like a tab's label, or over other text, edges a
  pixel or so apart, icons off the middle of their label, sentences about
  play that wrap with room for more than 75 characters a line as drawn or,
  below display size, fewer than 20 at the default text size, and by touch
  targets under 48 dp, measured where a touch lands, controls that show
  only on hover, and text smaller than fine print at the phone's text size,
  so text that does not grow with it, and in a window from
  840 pixels wide fields and buttons wider than a sheet, 640 pixels. A
  deliberate case, like a row meant to scroll sideways, carries
  `data-layout-allow="<rule> -- <reason>"`, though never for the length of
  a line. The popups of `layout/popups.ts`, every dialog, menu and
  chart card, open from their pages as a player opens them and are measured
  alone, at the sizes that squeeze them most and one more in turn, on a
  desktop also the smallest window at the largest text, and again
  at their end when they scroll. A test fails for a file that draws more
  popups than that list opens from it. Every page is walked with Tab, in a
  desktop window and in the compact shell of a Chromebook window, and a
  stop that shows no focus fails. Android findings fail as the
  desktop's do (`PHONE_GATE` and `TABLET_GATE` in `layout/pages.ts`).
  CI runs the Edge, WebKit and Android passes side by side, the Linux ones
  in the same image, whose tag a test keeps at the Playwright of
  `package-lock.json`, and keeps the reports with each finding boxed.
- `VITE_MOCK_IPC=1 npx vite build --outDir dist-mock`, then
  `npx vite preview --outDir dist-mock` shows the UI in a browser with sample
  data. `bash ../../scripts/ui-screenshots.sh <folder> [page ...]` captures
  pages with headless Edge, `HEIGHT=1800` for long ones.
- The landing page offers that UI as a demo, which `scripts/build-site.py`
  builds into `/demo` with `VITE_DEMO=1`: the made-up games only, and nothing
  that needs files, other PCs, the internet or the system. A new control that
  needs one of those shows only when `CAN` in `lib/platform.ts` says the
  build can do it, which the demo turns off, and the demo leaves no request
  outside its folder. Only the demo's router reads `DEMO` itself.

Rust, from `apps/desktop/src-tauri` or `apps/api`:

- `cargo fmt`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`, which in `src-tauri` also writes the TypeScript types of
  what the core sends to `src/lib/bindings` with ts-rs, from the Rust types
  marked `#[cfg_attr(test, derive(ts_rs::TS), ts(export))]`. `lib/types.ts`
  re-exports them, commit them as written, CI checks it. A type the pages
  narrow, like a status, extends the generated one there.

From a Windows machine, with Docker:

- `bash scripts/linux-check.sh` runs the Linux CI checks for both crates.
- `bash scripts/linux-package.sh` builds the Linux packages on Ubuntu 22.04
  and installs and starts them on Debian, Ubuntu, Fedora, Arch and openSUSE.
- `bash scripts/api-tests.sh` runs every server test, the ones against
  PostgreSQL included (feature `db-tests`, each test in a database of its
  own). A plain `cargo test` in `apps/api` leaves those out.
- `bash scripts/cloud-e2e.sh` builds the server image, runs it with
  PostgreSQL in Docker and a cloud backup round trip of the desktop core
  against it. Run it after changes to the backup format or the backup API.
- `docker build -t vaultime-server apps/api` builds the server image.
  `.github/workflows/server-image.yml` publishes it to GHCR for x86 and ARM
  when the release workflow runs it for a tag after the checks, or as `edge`
  when run by hand.
- `bash scripts/aur-check.sh` builds the AUR package in Arch Linux, writes
  its `.SRCINFO`, installs it and checks its libraries. The package names
  the AUR in `/usr/lib/vaultime/package-manager`, so the app leaves updates
  to it.

The Android project is `src-tauri/gen/android`, which `tauri android init`
wrote once and git keeps, and `tauri.android.conf.json` holds what a phone
build changes. The phone app is `org.vaultime.app`, the package it
publishes under, which never changes once published, while the desktop keeps
`com.vaultime.app`, the name of its data folders and keyring entries.
`bash scripts/android-build.sh [target ...]` builds the APK in
Docker into `dist-android/`, for phones (aarch64) unless told x86_64 for the
emulator, as the Tauri CLI on Windows needs Developer Mode. With more than
one target it also packs one APK of each from the same build, as the release
does. The core's library goes in compressed (`app/build.gradle.kts`), which
keeps the APK for phones under the 30 MB some stores take.
The build then runs the Kotlin tests in `app/src/test` with JUnit, so
Kotlin logic that needs no phone sits in plain functions those tests reach.
`packaging/android/smoke-test.sh` installs and starts an APK with adb, as CI
does in the emulator. A release build signs with the key at
`VAULTIME_ANDROID_KEYSTORE`, which the release workflow takes from its
secrets and needs for a tag, and with the debug key without it. A new key
makes players uninstall, so the release key never changes.

For winget, `bash scripts/winget-manifest.sh <version>` points the manifests
in `packaging/winget` at a published release, and
`winget validate --manifest packaging/winget` checks them.

Run the checks for everything you touched before calling work done, on both
Windows and Linux when platform code changed. CI treats warnings as errors.

Keep the suites fast and the coverage high: small focused tests, shared
setup, and timing or large-history tests behind `#[ignore]` as in `perf.rs`.
Check the suite time after adding tests, and cover the edges of new logic,
above all in tracking and integrity code.

The Rust version is pinned in `rust-toolchain.toml`. Bump it on purpose and fix
new clippy lints in the same change.

App logs: `%LOCALAPPDATA%\com.vaultime.app\logs` on Windows and
`~/.local/share/com.vaultime.app/logs` on Linux.

## Product rules

- The app stays fully usable offline. Cloud is an extra, never a dependency.
- Silent in the background. No notifications, toasts, reminders or windows
  that open by themselves. Vaultime shows things only when the player opens
  it. Only a database that does not open stops it with a message.
- Tracking logic lives in Rust. The frontend only presents data.
- Play history is event-sourced. Never rely on a single mutable total.
- Track and show runtime, active playtime and idle time separately.
- Anti-tamper is integrity scoring, not prevention. Never overstate local
  guarantees.
- Use honest trust labels: `Local`, `Suspicious`, `Recovered`, and `Edited`
  or `Manual` for changes the player made. A correction is an event with the
  old values and a reason, never an overwrite without a trace. Reserve
  `Verified` for server-backed validation.
- No paywalls, subscriptions, tiers or billing. The project runs no cloud
  service. A server a player runs treats every account the same, and its
  limits only keep one account from filling it. Its operator opens sign-ups
  with `VAULTIME_OPEN_SIGNUPS` and may ask new accounts for one shared code,
  `VAULTIME_SIGNUP_CODE`. There are no invites, roles or admins.
- The app reaches a cloud server only through the core, over https or over
  plain http to a server on the same PC, so the window's content security
  policy names no outside address. A server at home may answer over https
  with a certificate of its own (`VAULTIME_OWN_CERTIFICATE`), which a device
  trusts only after the player compared its fingerprint, and then that one
  certificate for that address, kept in the credential store
  (`cloud/certificate.rs`). Only a refusal for an unknown issuer offers it,
  never one for an expired or misnamed certificate. On Android the core
  checks certificates with Android's own checks and keeps the sign-in in a
  store sealed by the Keystore, both set up in `phone/android.rs`, and
  Gradle takes the Kotlin half of the checks at the version `Cargo.lock`
  names. Android 17 lets a connection into the network at home only time
  out until the player allows
  Nearby devices, so a phone asks on Connect for a server there
  (`cloud/home.rs`), and while it may not, its checks wait and the Cloud
  page asks. A phone syncs while Vaultime is in front: at once each time it
  comes back and every 15 minutes, backing up once something changed and
  its newest backup is 20 minutes old, past the server's 15 minutes between
  two with room for a clock that runs ahead.
- Pairing over the network at home (`pairing/`) needs no server. A PC
  opens a code, a QR code for a phone and 130 bits to type for a PC or a
  phone without a camera, and the device that takes it pairs once the
  player lets it in on the PC. The handshakes are Noise from snow: IKpsk2
  for the QR code, XXpsk3 for the typed code, IK for every sync. Each side
  pins the other's static key in `paired-devices.json` next to the
  database, which no backup carries, keeps its own in the credential store
  and trusts the other's ledger keys in the ledger. The PC listens only
  while a code is open or a guest is paired, on its private address with a
  default route, and answers a pairing only while a code is open and a sync
  only from a pinned key, telling any other key that it is no longer
  paired. A sync hands each side the other's backup for
  paired devices, only one newer than the one it holds and only the images
  it lacks, into `paired-backups/`, where it merges as a sync folder backup
  does, and only when it is the pinned device's own. A side that cannot
  take the other's backup says why and the sync goes on, so each side
  still gets what it can read, as from a phone that updates later.
- A phone also joins an account by the QR code a signed-in PC shows
  (`cloud/link.rs`). The code holds the server, the account and a one-time
  secret the server never sees. Both screens show digits the player
  compares before the PC lets the phone in, and the account's key reaches
  the phone sealed for it alone. The PC shows the code only after a click
  and keeps its window out of screenshots meanwhile. The phone reads the
  code from camera frames in the core with rqrr, as the scanner plugin of
  Tauri needs Google's services.

## Domain

- Core entities: `Game`, `GameAsset`, `Session`, `SessionEvent`, `Device`,
  `BackupSnapshot`.
- Session events are append-only and hash-chained. A session row keeps its
  totals, which have to match its newest timing event. The tracker writes a
  checkpoint on every change between active and idle and at least every
  30 s, so the time between two checkpoints is all of one kind.
- Stats come from play slices, quarter hours worked out from the events, and
  play spans, each session's stretches between checkpoints that the slices
  are spread from and that clock time counted once comes from. Both are a
  cache: rebuild them when counting rules change, never edit history to
  match a rule. Time counts on the day it happened, and time a launcher set
  aside for another game stays in the record but counts nowhere. The core
  works out every play time the pages show, so the journal and the stats
  agree.
- Each PC keeps a ledger, a hash chain signed with a key in `device-key`
  next to the database, which backups leave out. `device-keys` lists every
  public key the PC has signed with. It pins a session's chain at every
  event but checkpoints, a checkpoint each time the runtime enters a new
  `CHECKPOINT_PIN_INTERVAL_SECS` stretch, and notes removed sessions and
  restores. A session whose start names that interval may run at most one
  interval past its newest pinned checkpoint, and a recovery caps it there.
  On a PC
  only its own keys count, so every session there needs a pin of one of
  them: from its start, from when the ledger began, or from being taken in.
  Write session events only through `append_session_event`, which pins them.
  Every restore gives the PC a new key, whose ledger begins with the old
  key's signed handover, and keeps the old one in `device-key-previous`.
- Sessions of another PC come in by merge, byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event. A session is taken in, with an `adopted` entry, only after it passes
  its check with the keys that count for the PC that recorded it
  (`ledger::Trust`): this PC's own for its sessions and for a backup that
  claims to be this PC, the keys trusted for a PC (those alone), for a PC
  seen without keys of its own those of the backup's PC if that one was
  trusted before, and the backup's keys for PCs never seen. Keys of a PC never seen are trusted on its first merge and
  recorded with `trusted` entries. A key that a trusted key of the backup's
  PC handed over to in a sound ledger counts as well. Any other new key counts only when the
  player confirms it, which also vouches for its sessions that came in
  unvouched. From the cloud, a first merge counts only the keys that PC
  registered with the server, which keeps every key it was given, and the
  newer backups of a PC merged before come in by themselves only when they
  need no confirmation and no session fails its check. A cloud backup of a
  PC has to come after the newest ledger entry of it merged here before
  (`ledger::comes_after`), through its chain or a handover. A backup must pass SQLite's integrity check and match the
  schema a fresh database gets, and a merge checks the rows and hashes it
  copied against the plan. Raise `BACKUP_VERSION` with every migration
  that adds or changes a table or a column or what rows mean. A test makes
  one that changes a table raise it, and one that writes rows raise it or
  say why their meaning stays. A backup of a newer Vaultime with the same backup
  version comes in once its staged copy has this version's indexes and no
  names of newer migrations. A restore adopts only sessions that pass this
  way or that this PC's earlier pins confirm up to their newest timing
  event. After a session's first closing event only corrections follow.
  Never extend a chain recorded by a merged PC, and keep foreign games out
  of the tracker. Never close or recover a session another PC recorded: a
  running one from a restored backup stays open, out of the live views, and
  counts up to its last event until a merge brings its end.
- A fresh install (`ledger::fresh_install`: no sessions, no merged PC, a
  ledger of its own `began` entries only) that restores a backup of another
  PC with a sound ledger takes it over (`ledger::Takeover`): it continues as
  that PC, the keys the backup names for it count as its own beside its new
  key, written to `device-id` and `device-keys` and noted in a signed
  `took_over` entry. The player may decline it in the restore preview,
  where it is on by default, and the restore then runs as on a PC with
  history. A merge then takes in that PC's sessions it lacks only when the
  backup's PC trusted only keys this PC counts as its own for it. A PC with
  history never takes over, and neither does a phone, which joins backups
  as a device of its own.
- Games are linked, never merged. `game_links` maps a game to the game it
  counts as: another install on this PC, like a copy from a second launcher,
  which stays tracked, or a game of another PC. The map stays flat: a linked
  game is never a target, and linking a target moves its links along. The
  core shows linked games as the game they count as, while rules about a
  launcher, like Steam's earlier playtime, read the game that recorded a
  session. A phone game the player picks takes in the games other devices
  recorded for the same package, linked to it (`usage/games.rs`), only when
  it is created, so a game the player unlinked stays apart. Only Android
  packages link this way, never a PC game or a title. A restore keeps a
  phone game that the backup links to another device's game of its package
  one game with it, linked the other way round, and drops its other links
  to games of other devices. A merge lets a phone game of another device
  that is new here follow the first game of other devices of its package,
  here already or coming along, as it follows the game it counts as there
  (`merge/linking.rs`), so every device shows the app once.
- Every schema change is a new migration. Never edit a shipped migration.
- Every table and setting has its role in `db/roles.rs`: what a restore
  does with it, how the fingerprint of an automatic backup reads it, whether
  it stays with a PC and whether the page may change it. A test fails for a
  new one without. The pages read and save settings only through `SETTINGS`
  in `lib/settings.ts`, which says how each stored text reads, as the core
  reads it, and a test keeps its keys the same as those the page may change.
- The API migrations 0001 to 0004 carry no SPDX lines and never change,
  because databases recorded their checksums. `REUSE.toml` names their
  license. New migrations carry the lines.
- Keep enough metadata to recalculate totals when tracking rules change.

## Tracking

- Match games conservatively by executable path, install folder and
  fingerprints.
- Use monotonic time for durations and compare it with wall-clock time to spot
  suspicious changes.
- Expect suspend and resume, crashes and unclear process exits.
- Keep debug visibility high. Tracking correctness is the biggest product risk.

## UX

- Premium and image-rich while open, quiet while it runs in the
  background. Never ship stock component styling.
- Type: Mona Sans wide and heavy for titles (`font-display`, 125 % width,
  760), with page titles at 28px, the hero titles of Home and game pages at
  66px, 52px in windows under 1280px, and section titles at 18px. Newsreader,
  a serif made for screens, for sentences about play (`font-prose`). Geist
  for interface text, with tabular figures for durations, counts and stats,
  and the units smaller in big numbers. Geist Mono only for running clocks,
  times of day, chart hours, codes and paths. Durations read "4h 05m", "142h"
  and "40m". Labels are small and in sentence case (`label-small`), never
  spaced capitals. Sizes come from the named scale in `index.css`, like
  `text-ui` (13px) and `text-meta` (11.5px), beside Tailwind's `text-xs` to
  `text-2xl`, never pixel classes, and `TEXT_SIZES` in `lib/utils.ts` tells
  `cn` the names. Only sizes bound to one drawing stay in pixels. On a
  phone they grow with its text size, on a desktop with the one picked in
  Settings, Appearance (`--app-text-scale`, set before the first paint by
  `theme-boot.js`, a setting that stays with the PC as it suits its
  screen), both as `--body-growth`, sentences about
  play and titles at half the rate (`--display-growth`), while spacing and
  boxes keep their size. Nothing on a phone is smaller than fine print
  (`text-fine`, 11px): chart ticks take its size on a touch screen, and the
  units of big numbers never go below it.
- Surfaces: panels (`panel`) and cards with a faint 1px inner line, hairline
  rules inside them, no glows. No live blurs in the app: art is blurred once
  into a canvas (`StillBlur`) and controls over the page take a fuller
  see-through fill, as a PC without a graphics chip works out a live blur
  again with every repaint. Controls share one system: buttons 34px high with
  8px corners and a faint fill, segmented choices (`segmented`, `segment`) and
  square step buttons. Under a coarse pointer each control takes a touch on
  48px each way and keeps its drawn size, as a box its `::after` lays over it
  reaches past its edges (`--touch-target`), so a control never clips its
  content and shortens its text in a span inside. Fields, a slider's track,
  rows of a list and controls that stand close are 48px there, so no box
  reaches over a neighbor, which the probe checks. A dialog sits in the
  middle of the window, and one
  whose content grows, like Discover after a scan, takes `grows` and sits near
  the top, so it grows down instead of jumping. Its footer sticks to its foot,
  so the buttons stay in view. Colors come from the tokens in `index.css`,
  which `lib/theme.ts` derives for the chosen look, never loose hex values in
  components. The website in `docs/site` uses the same fonts, the graphite
  tokens and classes of the same names, and is lit like a page of the app by
  Velvet Static, the made-up game of its screenshots and hero art: its accent
  is what the rule of the app takes from that game's cover. A guide takes the
  color of its picture, worked out by the same rule.
- The default look is lit by the game in front: the game a page is about,
  else the one the player picked for the other pages, else the one playing,
  else the one played last. Its art fills the window
  behind see-through panels, dimmed more where it would hide the text, and
  the accent, the color of active time, takes the strongest color of that
  art, a light grey for art without one. The window around the page and the
  tray icon match the page while it is seen, and show the game of Home while
  the window waits in the tray. The ground is
  graphite, a step above black, so the art carries the color. Players can
  pick light mode, another ground tone, a fixed accent, a picture of their
  own or no background. Every color derives from these choices in
  `lib/theme.ts`, so components use tokens only, like the `--accent` tokens
  and their classes such as `text-accent`. More contrast, as Android's
  level or `prefers-contrast: more` asks for it, brings faint text and lines
  nearer the text, fills the panels in front of art and dims the art. Game
  pages take a tint from the cover art.
- Shell like a music player: the rail, the page and the live bar are panels
  on the darker window tone. The rail lists Home, Journal and Stats, the
  library with All games, and the games played last, with Cloud and Settings
  in its foot. A bar over the top of the page holds back, forward and the
  search that opens the Ctrl+K command palette. A phone's touch screen
  leaves back and forward to Android's gesture, and the shortcut shows only
  with a mouse. The live bar at the bottom takes a wash of the running
  game's colors. A phone sees no game run, so in its place the read status
  says up to when the usage history is counted, on Home and in the foot of
  the wide rail, and the live bar shows only a timer for play away, which
  the compact shell shows over its tabs (`CompactTimerBar`).
- A window narrower than 600 or lower than 480 CSS pixels, Material's compact
  class, as on a phone, takes the compact shell instead (`useCompactWindow`):
  tabs at the foot for Home, Journal, Stats and Library (`TABS` in
  `places.ts`), which give way to the keyboard while it is up, and an app
  bar over the page with Up on pages opened from a
  tab, the page's title once it scrolled away, search, which then fills the
  window, and the rail's foot on the pages of the tabs. A tab goes back to
  its page where the history holds it (`useTabPlaces`), else takes the place
  of another tab's page or of one of its own, so back leads Home, and on
  Android the rails lead to the tabs' pages the same way (`useTabLink`). A window
  from 600 to 839 pixels wide, Material's medium class, as a tablet held
  upright, takes the narrow rail beside the top bar instead
  (`useWindowClass`): the places of the tabs, each icon over its label, and
  Cloud and Settings at its foot. The window's size decides, never the
  device, and the page keeps its place in every shell, so crossing a line
  keeps its state. Back and forward return to where a page was left
  (`ScrollPlaces`).
- The window opens at a fixed preset size unless the player picks Free, so
  pages are laid out for those sizes, down to 1024x640, and still work in a
  free window down to 900x600. The layout checks hold every page to that at
  each of those sizes.
- Pages take their side margin from `--gutter` (`px-(--gutter)`), which the
  compact shell sets to Material's 16px.
- In a narrow box a part of a page changes its shape, decided by the box,
  not the window: the year's days become month calendars, rows of the
  journal and of sessions (`EntryRow`) put the time over the sentence, and
  rows of settings a wide control under the label. A row of choices too
  wide for a phone scrolls as a strip of its own (`strip`), and a row of a
  title and its numbers wraps. The box is measured
  against its text, in `em` or with `useTextWidth`, so a larger text size
  changes the shape where it no longer fits. Rows keep a least height, never
  a fixed one, and a width capped in pixels grows with `--body-growth`.
- Write about play in plain sentences ("A long evening in Elden Ring"), not
  tables. Sessions read like a journal, with wording that varies from session
  to session but stays the same for each one.
- In the journal, each game gets a mark in the main color of its artwork,
  grey for black, white or grey art. Art with two strong colors shows both.
  A game whose first color looks like another game of the week or like the
  accent takes its second color, and a color shifts only when neither fits.
  Its title in the entries takes its mark, both colors for two-colored art.
- Logo: clock hands at five past eleven forming a V inside a rounded vault
  frame. The frame, the hands and the wordmark take the accent and the pivot
  the text color, in a ring cut out of the hands that sets it apart even
  from a grey accent, and icons sit on a graphite tile. The logo files show it
  as the app does where no game lends it a color, in the grey accent, and
  the website in its own accent. The wordmark is Mona Sans 700 at full width
  (`font-wordmark`), and `scripts/build-brand.py` outlines it for the logo
  files. The lockups keep the proportions of the
  logo in the app, the mark a little taller than the letters. The app draws
  the tray icon from those files in the accent of the window, and in the
  menu bar of a Mac the mark alone in one color, as a template image that
  macOS colors like the bar. The window's
  own icon, which the taskbar, the shortcuts and the Linux launcher show,
  stays the bundled logo, as desktops show those from the installed files.
  The icon of a Mac puts its tile on Apple's grid, a rounded square of 824
  in 1024 (`vaultime-icon-macos.svg`), as macOS 26 shrinks an icon of
  another shape onto a grey plate.
- Show integrity state clearly without exaggerated security claims.

## Scope

- Focus on local tracking, a strong UI, local artwork and backups.
- Defer social features, plugins, an iOS app and deep launcher integrations.
  iOS lets no app read how long other apps ran, and it cannot ship for free.
- The Android app, which counts phone games from the system's usage history
  and joins backups as one more device, ships with the next release. The
  macOS build stays a preview until someone has tested its tracking on a
  real Mac. Android sessions read from the usage history are written after
  the fact, so they keep the `Local` label with a note on where they came
  from.

## Code style

- Comments are short and plain. Only write one when it says something the code
  cannot. No comment beats a comment that repeats the code.
- In comments, docs, UI copy and commit messages: no em or en dashes, no
  semicolons in sentences, no decorative banner comments and no filler words
  like "robust", "seamless", "leverage" or "comprehensive".
- Never name other playtime trackers or competing apps in code, comments,
  docs, UI copy, the website or commit messages. Launchers and tools Vaultime
  reads data from may be named.
- No magic numbers. Every value that tunes behavior (durations, limits,
  thresholds, sizes, defaults) is a named constant in one file per codebase:
  `apps/desktop/src/lib/constants.ts`, `apps/desktop/src-tauri/src/constants.rs`
  and `apps/api/src/constants.rs`. Put the unit in the name (`_MS`, `_SECS`,
  `_BYTES`) and give each a one-line doc comment. A value used by both the
  frontend and the core says so in both files. Exempt are 0, 1 and plain
  arithmetic, values fixed by an outside format or API, tests and sample data,
  and styling, which lives in Tailwind classes and the theme in `index.css`.
- Every source file starts with the two SPDX lines of its neighbors. The
  server, the files in `apps/api` and `deploy/server`, is `AGPL-3.0-or-later`,
  everything else, the install script of the website in `deploy/vps`
  included, `GPL-3.0-or-later`. Outside code needs a license that fits both.
  Files that cannot carry the lines, such as JSON, Markdown, images and lock
  files, are listed in `REUSE.toml`, the logo files and the app icons under
  `LicenseRef-Vaultime-Brand`, as the licenses do not cover the name and the
  logo. The AppStream metadata is `CC0-1.0`. The Android robot that marks
  phone games is Google's, `CC-BY-3.0` in a file of its own, and the
  third-party notices credit it as its terms ask. `LICENSES/` holds the text of
  every license in use. CI checks it all with `reuse lint`, locally
  `uvx --from "reuse[charset-normalizer]" reuse lint`, as reuse needs that
  extra on Windows.
- Match the style of the surrounding code.
- Pages take system calls, like file dialogs, links, the log, events,
  restarts, updates and the login item, from `lib/platform.ts`, and core
  calls from `lib/tauri.ts`, never from `@tauri-apps` directly. ESLint
  checks it.
- ESLint checks accessibility with jsx-a11y. A deliberate exception, like a
  chart bar that takes the focus to show its numbers, gets an inline
  `eslint-disable-next-line` with its reason after `--`. Radio groups use
  `RadioGroup`, which owns the arrow keys.
- Keep dependencies on current stable versions and drop unused ones.

## Docs

- `README.md` is for users only and stays short: pitch, screenshots, features,
  download and a link to the documentation. No build steps, stack tables,
  infrastructure or internal structure.
- The user documentation is one Markdown file per page in `docs/site/docs`,
  with its sidebar in `DOCS_NAV` in `scripts/build-site.py`, and the guides to
  the playtime of each launcher are the same in `docs/site/guides`, with
  `GUIDES_NAV`. Keep both accurate to the code and never overstate what the
  trust checks guarantee.
- Developer and maintainer information goes into `PLAN.md` (local, gitignored),
  or into `CLAUDE.md` when it is a general rule that is safe to publish.
- `CHANGELOG.md` records user-visible changes per release.

## Git

- Never add `Co-Authored-By` trailers or any other AI attribution to commits
  or pull requests.
- Commit subjects use `<file or module>: <message>`, for example
  `desktop/tracking: skip time while the machine sleeps` or
  `CLAUDE.md: add commit rules`. The message is lowercase and imperative. A
  plain body is optional.
- A commit holds one behavior with its tests and docs, in about 400 changed
  lines or fewer, lock files and generated files left out, and builds and
  passes the checks on its own. Land a larger feature as a series of such
  steps. Only a pure move of code may be larger.
- Work reaches `main` only through a branch, so CI on `main` stays green.
  Push the branch, run CI on it with `gh workflow run ci.yml --ref <branch>`,
  and once it passes open a pull request whose description says what changed,
  why, and how it was checked.
- Author and committer are the local git identity. Merge pull requests by
  fast-forwarding `main` locally and pushing, because the GitHub merge buttons
  replace the committer.
- In a release, the release commit with the version bump and the dated
  `CHANGELOG.md` entry comes last. Re-create it when fixes come in. Land it on
  `main` through a pull request and wait for CI on `main` before the tag. `python
  scripts/release-version.py <version>` writes the version everywhere, the
  server included, and refuses one whose tag exists or that lacks its store
  notes, `fastlane/metadata/android/en-US/changelogs/<version code>.txt`.
  The release workflow checks the tag against every file and those notes
  first.
- Ask the maintainer before every `v*` tag push. A tag publishes the update
  to every installed app and the server image, and a ruleset keeps `v*` tags
  from being moved or deleted.
- Never commit generated files such as `__pycache__`, build output or `.env`.
- Never commit anything private: passwords, keys, tokens, server IPs or
  personal data. Secrets go into GitHub Actions secrets or local files outside
  the repo.
