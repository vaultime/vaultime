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
  `phone/` runs the engine without a tracker. Code that only a desktop has,
  like the tray, window sizes, dialogs, the updater and the login item, sits
  behind `cfg(desktop)`, with its crates and its capability in
  `desktop.json`.
- Pages tell builds apart by `PHONE` and `MAC` in `lib/platform.ts` and ask
  `CAN` what a build can do: a phone picks no folders or programs
  (`CAN.useFiles`) but saves and opens single files through Android's
  picker (`CAN.saveFiles`, `saveFile` and `openFile` in `lib/platform.ts`,
  copied through its cache by `phone/documents.rs`), so a backup also
  travels as one zip file that every device restores (`backup/packed.rs`).
- Pages call the device they run on `DEVICE`, the core's messages
  `device!()`: a PC, a Mac or a device on Android. Devices in general or the
  other ones are `ANY_DEVICE` and `any_device!()`: a PC on a desktop, a
  device on Android. A test fails for a page that says PC itself.
- Activity: Windows reads the foreground window and idle time through Win32,
  Linux through x11rb (XWayland included) or GNOME's idle monitor over D-Bus
  on Wayland, with a CPU heuristic as the fallback, and macOS through AppKit
  and Quartz, which ask for no permission. Controllers count as activity:
  XInput and Raw Input HID reports on Windows (with the layouts Steam
  switches its, PlayStation and Switch controllers to, only Generic Desktop's
  controller usages, so Steam controllers open by device path), evdev on
  Linux, and GameController's extended gamepads on macOS 11.3 and later, read
  on the main queue only. Never open keyboards or mice directly.
- The Android window draws edge to edge. `PageEnvironment.kt` keeps the page
  clear of the bars, the cutout and the keyboard and tells it the rest as CSS
  variables before its scripts run (`--gesture-*`, `--keyboard`,
  `--os-contrast`, `--os-text-scale`, see `lib/page-environment.ts`), and
  `--window-*` for the size without the keyboard, which picks the shell, so
  typing never changes it. The bars take the page's window tone through
  `set_window_look`. `configChanges` keeps turning and text or display size
  from starting the page anew. Back closes an open dialog, menu or search
  first (`useBackCloses`), and on the first page it is Android's own.
- macOS asks before pairing or a server at home reach the network at home,
  and `src-tauri/Info.plist` says why. A phone leaves updates to the website:
  Settings, About reads its `latest.json` while open (`updates.rs`). A Mac
  updates itself as the other desktops do, from the archive of the universal
  app, which `latest.json` names for both kinds of Mac.
- A Mac holds an `NSProcessInfo` activity while Vaultime runs, so App Nap
  never slows the tracker's ticks. An observer of AppKit's activation reports
  keeps the front app for the tracker. A start from the login item launches as
  a background app, which macOS never activates, and turns into a regular app
  first thing in `setup`, before anything shows. Settings reads the login
  item's state through `SMAppService`. Vaultime takes macOS 13.3 or later
  (`minimumSystemVersion`), the first whose WebKit draws Tailwind 4, and a
  test keeps the platforms page the same. The menu bar of a Mac is Tauri's own
  with Settings added to the app menu (`app_menu` in `desktop.rs`), which
  sends the page `OPEN_SETTINGS_EVENT`.
- The keychain of a Mac names the build that wrote an entry by its code
  hash, also for an app signed alike, so after an update a quiet read finds
  the entry locked until the player lets the new build in. `would_ask` in
  `secure_storage.rs` counts both of the keychain's answers for that as
  locked: the one of a locked keychain and the one of an entry it would
  have to open to this build.
- Apple signs only the apps of its paid program, so the release signs the
  Mac app and its disk image with a certificate of Vaultime's own, made once
  by `packaging/macos/make-certificate.sh` and kept in the secrets
  `MACOS_CERTIFICATE_BASE64` and `MACOS_CERTIFICATE_PASSWORD`, which a tag
  needs. `packaging/macos/signing-keychain.sh` puts it in a keychain of the
  runner, as Tauri's own import takes only certificates Apple issued, and
  the bundler signs with the identity `APPLE_SIGNING_IDENTITY` names, while
  a local build stays ad hoc. The app's designated requirement names the
  certificate, and `packaging/macos/check-signer.sh` refuses a Mac app
  signed by any other than the one pinned in
  `packaging/macos/release-certificate-sha256.txt`, as macOS would take it
  for another app, so the certificate never changes. A manual run without
  the secrets signs with a throwaway certificate made the same way, which
  only that run's check takes.

## Domain

Core entities: `Game`, `GameAsset`, `Session`, `SessionEvent`, `Device`,
`BackupSnapshot`.

### Sessions and stats

- Session events are append-only and hash-chained, written only through
  `append_session_event`, which pins them. A session row's totals match its
  newest timing event. After the first closing event only corrections
  follow. The tracker writes a checkpoint on every change between active and
  idle and at least every 30 s, so the time between two checkpoints is all of
  one kind.
- Stats come from play slices (quarter hours worked out from the events) and
  play spans (each session's stretches between checkpoints, the source of the
  slices and of clock time counted once). Both are a cache: rebuild them when
  counting rules change, never edit history to match a rule, and keep enough
  metadata to recalculate. A start rebuilds them where their version differs
  before anything reads them (`slices::ensure_version`). Every session keeps
  them, an open one up to its last event, but those the tracker here runs
  (`sessions::running_here`), which a read places up to the latest tick and
  whose stored rows no read takes (`slices::place_session`). Time counts on
  the day it happened, by the clock that showed: a `clock_step` is a point
  where the counters stand, so time before it stays on the clock before it,
  and a moment the clock showed twice counts as the last time it did, so a
  session's play may lie past its start and end, and what depends on where
  play lies reads the play spans and finds sessions by their slices, and the
  tracker's running sessions through `running_here`, as the journal does for
  its strip, its days and the sessions of its week. The stretch a session's
  play covers comes from one helper (`extent::play_extent`): its start and
  end, an open session's up to where it ends for the sessions around it,
  widened to its stored stretches, and for one the tracker here runs, of
  which those that noted a step of the clock are found through the index
  `idx_session_events_strays`, every moment its record names, as for a
  launcher that noted one, whose pass may step aside in full. Placement stays
  on the clock, and what compares the play of two sessions of one PC goes by
  real time: each span keeps where it lay on its PC's timeline
  (`timeline_boot`, `timeline_machine`, `timeline_start`, `timeline_end`),
  worked out from the places its session's start, checkpoints, pauses and
  steps name, and between two of them by the clock, which a session notes
  every step of, the start and the machine bound to the session's PC
  (`timeline::start_of`, `timeline::machine_of`). Two spans of one machine
  never ran together where they lie in two starts of it, or in one start
  but apart there, also where the clock showed their time twice, and two
  that met there compare on the clock, which both read. A launcher steps
  aside that way (`Aside::for_pair`). For copies counted once and games side
  by side (`totals::Layered`) the pieces of one start whose lags, clock less
  timeline, agree make one pass of its clock, and at each moment of the
  clock the passes of a machine that cover it, of all its starts, count as
  that many moments of real time, which the passes of other machines and
  the pieces without a place meet on the clock (`totals::real_once`). A
  piece whose clock disagrees with one of its start that it met, past
  `SAME_START_SLACK_MS` and `CLOCK_DRIFT_PPM` of the time since the start,
  as when Windows' count of starts missed a restart, counts as of another
  start of its machine (`slices::same_start`), a guard that runs on every
  platform. Time added by hand names no place and takes, in each moment,
  the place where its PC showed that moment last in one start, from the
  records of the PC's other sessions, launchers' too
  (`slices::place_by_hand`), and is placed again when those change. Where
  two starts or two machines showed it, it takes one of them, the one with
  the greater bound key, which every device picks alike
  (`slices::latest_showing`). Other PCs, the other machine of a PC that
  took one over, time added by hand that no session of its PC showed and
  sessions without a place, of older versions or where the clock or the id
  of the machine does not read, compare on the clock. Time a launcher set
  aside for another game, where that game's spans on the same PC lie, stays
  in the record but counts nowhere, and launchers are placed after the games
  beside them, those added by hand included, and built again when those
  change (`slices::rebuild_around`). Time added by hand is set aside where
  another device recorded active play of the same shown game, or any
  device's read of a phone's usage history read it, its own included
  (`slices::recorded_elsewhere`), and is placed after the recorded sessions
  it may step aside for. Two games at once both count. A trim cuts at the
  time the clock showed its new end in the record as earlier corrections
  left it (`slices::counters_at`, which `spans_of` cuts by too), the one at
  the clock offset the player picked where it showed it twice
  (`ended_at_offset_ms`), else the last, so past a step back it may end
  later than before, and the chain check accepts that.
- What a session counts has one form, the stored result of every session
  no tracker here runs plus the tracker's running sessions placed at a
  read, and each page reads it in one transaction with the rows it shows
  and what it weighs them against, as a line its game's play before it,
  worked out by one rule for the journal and the list of every session,
  which a game's page words its lines and counts its hour marks from
  (`journal::before_lines`), and the year story its game's longest session
  (`each_page_takes_database_once`), the list of every session checking
  the chains it found unchecked after it on readers
  (`sessions::check_listed`), the first of them on the app's connection,
  as it works out the ledgers once for all readers.
- A session keeps its record, and `totals::show_counted_in` works out its
  parts, which add up to it: the time set aside (`set_aside_*`), the time
  counted with another copy of its game (`copy_overlap_*`, with
  `copy_overlap_device` where one other device holds it all) and the time
  counted (`counted_*`), and whether it is play (`counts_as_play`): it adds
  time, or it is open and none of its time counts with another copy. The
  record reaches the pages as `record_*`, which no page sums. Every count of
  sessions, in the journal, the stats and the library, takes those that are
  play (`countsAsPlay` reads the flag), and pages sum, pick, count and size
  by counted time. A line shows its counted time with a note for each part
  that counts elsewhere, and the correction dialog shows the record.
- A game's share of the time played comes from its part of it, the split
  (`totals::split_by_game`): in each quarter hour the active time counted
  once goes to the games by their own active time and the idle time by
  their own idle time, so the parts add up to the time played exactly. The
  game played most has the most of the active part, then of the time part,
  then the smaller id (`TopGame`), hidden games included, and pages
  quote it by the part it ranks by (`rankedPart`). Pages put a
  game's part beside a bar and in every share or "most of it", through
  `lib/shares.ts`, a game's own time only where they say how long it ran,
  and name no hidden top game where hidden games stay out. A launcher's
  part spreads each game's part of a quarter hour over the launchers of
  the copies that recorded it then (`totals::launchers_of`), so the
  launchers' parts add up to the time played too.
- Each moment of a phone's play counts in one of its copies (see Merges
  and trust): the one that ranks highest of those that hold it
  (`copies::Rank`), sound here first, then one only no key that counts
  here vouched for, then one that fails its check (`copies::Standing`),
  then corrected by the player, the newest correction first, then ended,
  then the longer read span, then by device and id. A copy yields the read
  spans of those ranked above it as it sees them, all of itself where they
  cover it but for the slack (`copies::cut`), so the choice follows from
  the copies a device holds, in any order they came. What it yields stays
  in its record, counts nowhere and shows as time counted once with a
  copy. Its stored stretches keep that apart from the time set aside, in
  stretches that count nothing and hold what it yields (`yielded_*`), so
  a read takes both from the stored rows. The journal reads the same
  slices: its strip draws every session no tracker here runs only where
  its stored stretches count time, which leaves what a copy yields and
  what is set aside off it, and it folds a
  copy that counts nothing in the week into the line of the copy beside it
  that holds the most of its time there, or shows no line for it where
  none does, and counts it as a session in the first week it counts time.
  That line corrects this device's own copy folded into it where that
  copy's read span covers the line's but for the slack of two copies
  (`usage::copies::own_copies`). A game's page folds the copies that count
  nothing at all the same way (`journal::fold_listed`). The slices of
  a copy that comes in, grows, takes a correction or is vouched for are
  built again with those of the copies beside it, each
  app's copies weighed at once (`copies::cuts_for`), and so are the copies
  beside a deleted game's. The settings keep each copy that meets another
  with how it stands with its check (`copies::trust_fingerprint`, its
  chains checked on eight readers side by side). The upkeep looks at that
  at a start and whenever a write asks (`Database::ask_look`): a write of
  another program, trust in a key by a pairing or a phone's link, a merge,
  which records trust and relays ledgers, and a ledger key read late. One
  that finds it moved builds every slice again on the upkeep thread, and
  one that fails runs again after a doubling wait until it succeeds, while
  the pages keep the slices they have (`slices::ensure_current`).
- Android sessions are read from the usage history after the fact, so they
  keep the `Local` label with a note on where they came from. A read ends a
  session at each set the clock log notes and at each restart, and goes on
  in a new one, so no session reaches over a clock it did not run in. Each
  pins in its start where it began on the phone's own timeline, which no
  set moves (`timeline`: Android's count of starts and the time since that
  start), null where the read cannot tell, as for play of an earlier start
  before the log began, play under a count of starts that holds two starts,
  as a phone that did not count one leaves, and a line of the usage journal
  it cannot move into the clock now.

### Ledger

- Each PC keeps a ledger, a hash chain signed with a key the system's
  credential store keeps, an entry per key under the installed app's
  service in every build, local to the PC on Windows. `device-key-binding`
  next to the database names the current key, the earlier ones and a
  marker of the machine (`ledger/binding.rs`), and a machine whose store
  takes nothing keeps the key in `device-key`, bound the same way, until
  one answers. Backups leave all of them out. The key files of earlier
  versions move into the store and go at a later start that still finds
  every key there (`ledger/loading.rs`), and a key file the binding does
  not name, an older Vaultime's after a downgrade, goes on as the current
  key with the bound one among the earlier. `device-keys` lists every
  public key it has signed with, and `ledger::count_own_keys` adds those its
  own ledgers name, by a handover in a sound one or a `took_over` entry.
  Key files are written whole, synced and moved in place
  (`ledger::replace_file`), never appended to, by a move that reached the
  disk when it returns (`backup::move_durably`, write-through on Windows). It pins a session's chain
  at every event but checkpoints, a checkpoint each time the runtime
  enters a new `CHECKPOINT_PIN_INTERVAL_SECS` stretch, and notes removed
  sessions and restores. A session whose start names that interval may
  run at most one interval past its newest pinned checkpoint, and a
  recovery caps it there.
- On a PC only its own keys count, so every session needs a pin of one of
  them: from its start, from when the ledger began, or from being taken in.
- A start begins the ledger (`ledger::open`) and stops when it cannot. An
  empty ledger takes in the sessions it finds only on a PC that had no key
  before. Else it was emptied, takes in none and goes on under a new key
  the old one hands over to. The binding notes a key made where none was
  as `unbegun` until the first entry under it committed
  (`ledger::note_began`), and a start that finds it so goes on with it,
  so a crash in between never reads as an emptied ledger.
- Work in the background and the start read the key only quietly. A store
  that would ask leaves it waiting (`ledger/waiting.rs`): the tracker and a
  start's crash recovery, run inside `ledger::recording`, owe their pins
  with the hashes this run wrote, every other write that signs fails, and
  sessions started meanwhile name `signed_later` instead of a pin interval,
  which their first checkpoint once the key read names (`ledger/pins.rs`).
  The checkpoints and the end of a session that ran when the key began to
  wait name `signed_later` too, so a recovery while it waits keeps their
  time (`pins::own_tail_limit`), and the late pin of that recovery vouches
  for it as a late pin of its newest checkpoint would.
  Once the key reads, quietly every `LEDGER_KEY_RETRY_INTERVAL`, as the
  window comes in front or by Unlock, the owed pins go in as `pinned_late`
  entries, which cover a session from its start, and sessions a run that
  closed first left get one with `held: false`. Nothing is shared or merged
  by itself while a pin is owed or the key is held in memory alone
  (`ledger::may_share`), and steps the player starts read the key as the
  player first. A store that answers without the key lost it, and the PC
  goes on under a new key without a handover.
- A data folder whose binding marks another machine is a copy
  (`backup/copied.rs`). Before its database opens it saves that database
  as a `vaultime-copied` backup, sets aside the old install's key list,
  pairings and record of its sync folder copies, removes its key files, takes a new id and key and notes `copied_from` in the binding.
  The start then restores that backup with the takeover off before
  anything records and stops while it fails. The new key's ledger names
  the copy in a `began` entry with reason `copied`. While it holds nothing
  of the player's own it may take over the PC it came from like a fresh
  install (`ledger::continues_copy`), and the takeover drops the note.
- A ledger of the current key that fails its check goes on under a new key
  (`ledger::go_on_after_break`), whose first entry names the break with the
  old key's handover. While that fails, a key the store keeps waits as
  for a locked store, also at a start, which goes on, so play since owes
  its pins instead of going on the failing ledger
  (`waiting::wait_after_break`). Sessions pinned only in
  the failing ledger stay `ledger_broken`, and a backup is refused only
  when its newest entry's ledger fails. A preview writes nothing.
- `trusted` and `took_over` entries count from an own ledger that passes
  its check and, each by its own signature, from one that fails
  (`checks::signed_payloads`). The pins of a failing one vouch for nothing.
- Every restore gives the PC a new key, whose ledger begins with the old
  key's signed handover, and keeps the old one in `device-key-previous`.
  The first entry of a key carries the handover of the newest kept key
  with a ledger while no ledger holds that one's (`ledger::first_entry`),
  so a crash between the key files and the swap loses none, also twice.

### Merges and trust

- Sessions of another PC come in by merge byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event. Never extend a merged PC's chain, and keep foreign games out of the
  tracker. Never close or recover a session another PC recorded: one still
  running stays open, out of the live views, and counts up to its last event
  until a merge brings its end.
- A session is taken in, with an `adopted` entry, only after it passes its
  check with the keys that count for the PC that recorded it
  (`ledger::Trust`): this PC's own for its own sessions and for a backup that
  claims to be this PC, the keys trusted for a PC, those alone, for a PC seen
  without keys of its own those of the backup's PC if that one was trusted
  before, and the backup's keys for a PC never seen, which its first merge
  trusts and records in `trusted` entries. A key that a trusted key of the
  backup's PC handed over to in a sound ledger counts too. Any other new key
  counts only once the player confirms it, which also vouches for its
  sessions that came in unvouched.
- From the cloud, a first merge, and the first of a PC known only through
  others, counts only the keys that PC registered with the server, which
  keeps every key it was given up to its limits. Past the limit of PCs it
  forgets the PC without a backup there that registered its newest key
  first, and past a PC's limit of keys that PC's oldest but those that
  signed a backup it keeps and the ones a request brings. Newer
  backups of a PC whose keys this one trusts, from a merge, a pairing or a
  phone's join code, come in by themselves only when they need no
  confirmation and no session fails. One that waits is tried again only once
  that may let it in (`merge::Retry`).
  Play relayed from a trusted PC counts only with that PC's own pins, which
  come with it: a merge takes in byte for byte the sound ledgers a backup
  holds of keys that count here (`ledger::relayed_keys`), and those keys count for
  their device as trusted here or handed over to in the backup. Only play
  relayed without them, as by an older version, waits in an automatic merge
  for up to `RELAYED_SESSION_WAIT_SECS`. A backup's heads are those of the
  ledgers that name its PC (`ledger::backup_head`). Two
  sessions of one device and game with the same start and end are the same
  play written twice and come in once. Copies of a phone's play are read
  sessions of one phone and app that overlap on its timeline by more than
  `USAGE_TIMELINE_SLACK_MS`, or half the shorter one where that is less
  (`copies::PlayCopy`), so the parts of one play and plays a set made show
  at one time are none. A session from before the field takes its place
  from its `read_clock`, and a pair with one whose place is unknown
  compares by what the clocks showed. A copy spans what was read, from its
  start to its first end, so a correction changes nothing of it as a copy
  (`copies::read_end_column`). A merge takes every copy byte for byte,
  also the newer version of a copy here, and which counts where they meet
  follows from the copies a device holds (see Sessions and stats), so
  devices that hold the same copies and trust alike count alike, in any
  order they came. The preview counts the copies of play here apart
  (`copies_here`). A copy that fails its check never cuts or ends a sound
  one. Where copies of one shown game that two games recorded ran in one
  quarter hour, the time their stretches overlap on the clock counts once,
  and it holds no more than it lasts or than the game with the most put in
  it, as a clock set back shows a quarter hour twice, but for time without
  a stretch of clock (`totals::counted_once`).
- A backup has to come after the newest entry of each of its PC's keys
  merged here by any way (`ledger::comes_after`), so no older copy brings
  back play removed there. A restore keeps these records true to the
  library it brings (`merge::after_restore`).
- Each merge record keeps `made_at`, when the newest backup merged of its
  device was made by that device's clock (`merged::made_after`), which Home
  shows for each other device ("Play from Kim's laptop up to 16:00"), and
  nothing decides by it.
- A backup must pass SQLite's integrity check and match a fresh database's
  schema, and a merge checks the rows and hashes it copied against its plan.
  A restore adopts only sessions that pass this way or that this PC's earlier
  pins confirm up to their newest timing event.
- A fresh install (`ledger::fresh_install`: no sessions, no merged PC, only
  its own `began` entries) that restores another PC's backup with a sound
  ledger takes that PC over (`ledger::Takeover`), unless the player turns it
  off in the restore preview, and the restore then runs as on a PC with
  history. It continues as that PC, the backup's keys for
  it count as its own beside its new key (noted in a signed `took_over`
  entry, and written to `device-keys` and `device-id` only once the restored
  database is in place, which a start that finds them behind completes from
  that entry, `ledger::taken_over_from`), and a merge takes in
  that PC's sessions it lacks only when the backup's PC trusted only keys
  this PC counts as its own for it. A session the backup left running, all
  of whose pins come from taken over keys (`ledger::left_by_takeover`),
  stays open, runs nowhere here and counts up to its last event, until a
  merge brings the end it had there. A PC with history never takes over, and
  neither does a phone, which joins backups as a device of its own.
- A device shares its backups by itself, to the cloud and the sync folder,
  only once it holds something of the player's own (`backup::holds_own`):
  play it recorded, or a change the player made to its library, which every
  edit of the player notes with `settings::note_player_change`. Discovery,
  phone app picks, automatic merges and restores add rows without it. The
  note names the device and goes with the library, and a library from
  before it counts by `settings::note_changes_from_before`. A paired device
  also gets play merged from others, as it may reach them only this way.

### Games

- Games are linked, never merged. `game_links` maps a game to the game it
  counts as, another install on this PC (still tracked) or a game of another
  PC. The map stays flat: a linked game is never a target, and linking a
  target moves its links along. Linked games show as the game they count as,
  while launcher rules, like Steam's earlier playtime, read the game that
  recorded a session.
- Only Android packages link by themselves, never a PC game or a title. A
  phone game the player picks takes in the games other devices recorded for
  its package only when it is created (`usage/games.rs`), so a game the player
  unlinked stays apart. A restore keeps a phone game that the backup links to
  another device's game of its package one game with it, linked the other
  way round, and drops its other links to games of other devices. A merge
  links a new phone game of another device to the game its package shows
  as here when that is this device's, else to the phone game of its package
  added first on any device, never by the backup's own link, so the way and
  order games come by never change the links and every device shows the app
  once (`merge/linking.rs`). A game shown as the package that is not the
  first follows it with its links, and the first takes its title, cover,
  favorite and hidden state.
- Links between games of PCs travel: a merge takes the links of the
  backup's flat map (`take_links`) and the links the player removed
  (`game_unlinks`, a pair noted with every game the unlinked game counted
  with), both ordered by the logical clock of `db/repo/clock.rs`, which also
  orders statuses and notes. A removal voids the links of its pair made
  before it, a link made again after it counts, of two links of a game the
  later counts, and a game of this device stays the one the other counts as.
  So every device shows a linked game once, whatever order backups come in.

### Schema and settings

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

## Tracking

- Match games conservatively by executable path, install folder and
  fingerprints.
- Count durations by the monotonic clock and place them by the wall clock.
  Each tick measures the wall clock against the clock that counts through
  sleep, or the monotonic clock where that does not read. A step past
  `CLOCK_STEP_RECORD_MS` and `CLOCK_DRIFT_PPM` of the tick, or small ones
  that add up past that for the session's time so far, goes into the
  session as a `clock_step`, in one write with the checkpoint before it,
  and one past that for a pause into its `tracking_gap`. The session
  stays Local while its noted steps move its clock by
  `CLOCK_OFFSET_MAX_MS` or less in all, a limit its start names,
  and a monotonic clock that runs ahead of the clock that counts through
  sleep flags it. A session ends by that clock, so no step no event notes
  reaches its end. The chain check repeats that judgement from the events
  of a session whose start names the limit (`integrity/clock_steps.rs`).
  A flag of an older clock check stays, and the core works out from the
  checkpoints how far the clock moved there (`EarlierClockCheck`).
- A PC session pins where it began on the PC's own timeline in its start
  (`timeline::Place`): the start of the PC, the machine it ran on and the
  time since by the clock that counts through sleep. The start is a keyed
  hash of the name its system gives it with the ids of the PC and of the
  machine (`timeline::boot_key`), so that name never leaves the PC, not
  even one that only counts the starts, and the machine a keyed hash of
  those ids (`timeline::machine_key`). Its checkpoints, `clock_step` and
  `tracking_gap` events carry the reading too, each as of its tick, and
  where the clock or the id of the machine does not read, there is none.
- Expect suspend and resume, crashes and unclear process exits.
- Keep debug visibility high. Tracking correctness is the biggest product
  risk.

## Cloud and pairing

- The app reaches a cloud server only through the core, over https or plain
  http to a server on the same PC, so the window's content security policy
  names no outside address.
- Work in the background calls the credential store only
  `secure_storage::quietly`, which never lets it ask the player and finds
  what the run read or wrote last while it stays locked. A renewal there
  waits for a store that takes the new tokens, and the Cloud page asks for
  Unlock.
- A server at home may use a certificate of its own
  (`VAULTIME_OWN_CERTIFICATE`). A device trusts it only after the player
  compared its fingerprint, and then only that certificate for that address,
  kept in the credential store (`cloud/certificate.rs`). Only a refusal for
  an unknown issuer offers it, never one for an expired or misnamed
  certificate.
- On Android the core checks certificates with Android's own checks and
  keeps the sign-in in a store sealed by the Keystore (`phone/android.rs`).
  Gradle takes the Kotlin half of the checks at the version `Cargo.lock`
  names. Android 17 lets connections into the network at home only time out
  until the player allows Nearby devices, so a phone asks on Connect for a
  server there (`cloud/home.rs`), and while it may not, its checks wait and
  the Cloud page asks.
- A PC hands its play over once a session ended and `AFTER_PLAY_SETTLE`
  passed with none running (`backup/after_play.rs`, told by each tick of
  the tracker), so a game that restarts joins it and nothing goes out while
  a game runs: a guest syncs with its hosts, and the pages run their cloud
  check, whose upload goes once the PC's newest cloud backup is
  `CLOUD_AFTER_PLAY_INTERVAL_SECS` old, else once it is. A start counts as
  play that ended for the cloud.
- A phone syncs while Vaultime is in front, at once each time it comes back
  and every 15 minutes, and backs up once something changed and its newest
  backup is 20 minutes old, past the server's 15 minutes between two with
  room for a clock that runs ahead.
- A phone joins an account by the QR code a signed-in PC shows after a
  click (`cloud/link.rs`), with the server, the account and a one-time secret
  the server never sees. Both screens show digits the player compares before
  the PC lets it in, the account's key reaches the phone sealed for it alone,
  and the PC keeps its window out of screenshots meanwhile. Where a window
  cannot be kept out, as on Linux and a Mac, such a code or a new recovery
  key stays hidden until the player picks Show anyway, and Android sets
  `FLAG_SECURE` while one shows. Each side's
  claim to its id is signed and weighed as in a pairing, the phone's over
  the code and its one-time key, the PC's over the link's transcript. The phone reads
  the code from camera frames in the core with rqrr, as Tauri's scanner
  plugin needs Google's services.
- Pairing at home (`pairing/`) needs no server. A PC opens a code, a QR code
  for a phone and 130 bits to type, and the device that takes it pairs once
  the player lets it in on the PC, only from a network at home. The
  handshakes are Noise from snow: IKpsk2 for the QR code, XXpsk1 for the
  typed code, so the PC shows its key only to a device that proved the
  code, IK for every sync, which the PC ends at the first message of a key
  it gave no answer to. Each side decides once (`pair.rs`): the player's
  first answer stands, a closed code turns the guest away until it
  accepted, the guest's Cancel counts until then, also before its join
  began, as both name the page's attempt (`joins.rs`), a new page's join
  cancels one a page built anew left, and the host takes
  its pin back when the guest never confirms its own. The typed code's 130
  bits are the one deviation, as Noise asks for 256 (`wire.rs`). Each side signs the handshake's hash
  with the ledger keys it names, the one it signs with and as many others
  as a server keeps for a PC (`ledger::claims`). A device whose id the
  other trusts keys for counts as it only with a signature by one of them,
  else it pairs with its keys left for the player to confirm and the host
  says it only says it is that device, and it never takes the place of a
  pin with another key. Each side pins the other's static key
  in `paired-devices.json` next to the database, which no backup carries,
  keeps its own in the credential store and trusts the other's ledger keys
  in the ledger. Work in the background reads that key without asking and
  never makes one. The first time the window comes in front in a run, the
  core reads the keys it needs, which may ask (`credentials.rs`), and a
  store that stays locked waits for Unlock. Remove ends a pairing on both
  sides: the pin keeps the removal (`Pin::removal`) and nothing but a
  farewell passes. A host says it in place of its first offer, only after
  the guest's first frame, a guest that removed its host in place of that
  frame. The side that removed lets go of the pin once the other
  confirmed, the other keeps it as removed there until the player forgets
  it, and both let go of what the other handed over at once. Either
  record ends by itself after `PAIRING_REMOVAL_KEEP_SECS`.
- Before every sync a guest looks for its host (`look.rs`), only in a
  network at home it met the host in, known by range and router, on
  Android by range alone and only over Wi-Fi or
  Ethernet, from its address there: probes straight to the host's last
  addresses, then a broadcast, to ports of 49152 to 65535 that change every
  15 minutes, tagged with a key of both static keys and where they went
  (`find.rs`). The host hears on every address while a guest is paired,
  reads a probe only as sent to its own addresses at home or their
  broadcasts and since `PAIRING_PROBE_SKEW_SECS` before it began to hear,
  by the second the probe names, so one recorded more than that before a
  restart gets no second answer, and answers only
  from its private address with a default route (`answer.rs`). It takes
  connections only at the address of an open code and for
  `PAIRING_ANSWERED_SECS` at one it answered from, each time on a new port
  of that range (`listener.rs`). It lets a pairing in only while a code is
  open, and a sync only by the gate of an answer it gave, once, and only
  from the key it answered (`tickets.rs`), before it reads its own key. A
  guest removed since hears that it is no longer paired.
- A sync hands each side the other's backup for paired devices, only one
  newer than the one it holds and only the images it lacks, into
  `paired-backups/`, where it merges as a sync folder backup does, and only
  when it is the pinned device's own. A side that cannot take the other's
  backup says why and the sync goes on, so each side still gets what it can
  read.

## Sync folder

- The key of an encrypted sync folder lives only in the credential store
  (`backup/folder/key.rs`), every key of the newest generation and the one
  before, as two PCs that changed the key at once each made one. The folder
  holds key files with the key sealed by its recovery key, and no backup
  carries the key. Work in the background reads it without asking
  (`Reading::Background`) and leaves a locked store to the player's click.
  An entry that does not read holds no key, so the ways in stay open.
  `sync_folder_sealed` names the folder as picked, the check of the key this
  PC keeps and its folder id, written before the store takes the key, by a
  pick with the folder, and again whenever the store gives keys for the
  folder as picked without it, as after a restore of older settings. It is
  emptied only once no key of the sync folder stays and it names another
  folder than the one picked now, as after Stop. A store that gives no key,
  locked, failing, not there or without one, counts as holding none only
  while no note names one (`access_in`, one branch for all of them), so it
  never makes a folder this PC sealed plain, while a plain one it never
  sealed stays plain and takes copies, as on a system without a keyring,
  where a pick that would encrypt keeps the folder plain and says so, and a
  pick that needs no key goes through. A keyring that is there but fails, as
  when its prompt was dismissed, fails a pick that needs a key, which the
  player tries again. While a note names a key, Stop and every pick leave
  the folder as it is where the store fails, and Stop and a pick that needs
  a key where it is not there, while a pick that needs none goes through,
  and they say how to get the store back: unlock or start it, or set one up
  where none is there (`store_fails`). On Linux an entry sets the Secret
  Service up again while keyring's own setup of the run failed
  (`set_up_again`), so only one that is still missing counts as no store,
  and both ways to it read missing the same way (`secrets::missing`). A pick
  sets the folder under the lock of the keys (`holding_keys`), and every
  decision of a copy or a settle about the folder picked now, plain for a
  copy, a keep and a settle's write and removal, reads it under that lock,
  so none acts on a folder a pick replaced. A pick that failed puts back
  what it found only while its note is still so (`putting_back`), as a
  copy, its own or one in the background, may have taken the folder's key
  from the account and noted it meanwhile.
- The player's steps on the sync folder run one at a time: each holds one
  lock of the database to its end, its own copy and undo included
  (`one_step`), and one that starts meanwhile is refused at once with a
  message, never queued. Keeping a recovery key is no step, as it only takes
  a check out of the mark. The section counts the core steps it and its
  dialogs wait for (`useStepCalls`) and asks the core for the rest and what
  each waits for (`step_runs`), which counts the way in by the account from
  its start (`asking_account`), as it asks the account's server before it
  takes the lock and refuses no step meanwhile. The section locks its
  buttons while a step is in flight, Merge, Restore and Delete only for one
  that is no try with the account, says while a try asks the account, and
  times a slow step only while one waits for the folder, never while a
  folder picker, a keyring prompt or the account's server waits, as a step
  that reads the key as the player reads it untimed first
  (`keyringFirst`). A call it
  lets go of unanswered, as when a dialog closed, counts as running until
  the core says it ended. So it shows a step started before it was shown
  again, its quiet try with the account waits for one that runs, and a try
  that took nothing or was refused reads the key and the steps again. A code
  to add a PC is offered by the click that opens its dialog, and one that
  answers after the dialog closed ends then. Every step but Stop and letting
  go of a pick first looks whether its folder answers (`answers`), within
  its wait, so a drive or share that dropped ends it with a message, and the
  section says when a step still runs past `SYNC_FOLDER_WAIT_SECS`, as what
  a step writes once its folder answered is never left halfway. Copies and
  settles in the background take no part in the lock and keep the lock of
  the folder. The note's check and folder id are lowercase hex of their
  length, else it does not read (`note_parts`), and such a note names any
  folder but none once no folder is picked, so Stop clears it. A pick takes
  a folder only as `picked` reads it back, without spaces around it.
- Backups and image packs in an encrypted folder are sealed in the VTSYNC1
  format (`seal.rs`): the cloud's chunked XChaCha20-Poly1305 behind a clear
  header with the key's generation and check, each chunk bound to the
  file's kind, folder, PC tag and name, and padded, so a size tells only its
  top bits. VTSYNC1 never changes. A new format takes a new version in the
  magic, which an older Vaultime reports as newer.
- The key is bound to the folder as picked (`held`, `belongs`): only that
  path is offered it, or another one whose key files name its folder, or
  that has no key files and holds this PC's tag folder, so a pick of
  another folder never seals with it. A copy reads its folder once at its
  start and only that folder's keys (`access_at`). A new folder gets a key
  of its own on the pick, kept beside the old one, and the note
  `set_folder` writes with the folder is the pick's only commit
  (`Keys::fold`): until then that key is never offered, noted or kept, and
  every settle removes it with its key file and what this PC sealed with
  it, also where its folder is the one picked now. A folder the store
  gives keys for gets no new key. While that removal cannot happen, as its
  folder is away or does not answer, a copy into it holds it past the
  wait, or one of them does not go, the key stays, and a new pick that
  needs a key fails, as does a pick of a folder that holds its key file
  (`PickLeft`), told by that file, never by paths and without a look at
  the folder it was made for. Whether a pick is of the folder picked
  before comes from its key files too (`same_folder`). The key goes by
  itself once its folder is back, at the next start, pick or Stop, which
  settle it first, or once the player lets it go, which looks at no folder
  that may not answer and leaves what it wrote there unreadable. The
  section offers no way in where the folder picked holds such a key file.
- A copy holds the lock of its folder (`PUBLISHING`, one for each folder
  backups go in, worked out from the path alone, `lock_key`, so it never
  changes with whether the folder is there) from start to end, so one into
  a folder that does not answer holds up no other folder, and reads the
  sync folder again under it, so one that waited for a pick or Stop that
  changed the folder copies nothing. Two spellings of one folder get two
  locks, so a plain copy reads the sync folder again before each file and
  the folder's key before its backup goes in whole and drops it otherwise,
  and a pick reads the folder again once it holds the lock, as a copy may
  have put a backup in meanwhile. A pick takes it from before it keeps
  a new key until that key's file is in, Encrypt and a change of the key
  only around what a copy must not see half done, and Stop only to remove
  what a pick left. A way in reads the folder once and keeps a key only for
  that one (`take_at`), as one from the account may come in a copy that
  read the folder before a pick, and a code asked again checks its key file
  again. Each step of the player runs `within_wait`: its waits for copies, and for folders a pick left,
  which it looks at on a helper thread for at most
  `SYNC_FOLDER_PROBE_SECS` (`answered`), end together at most
  `SYNC_FOLDER_WAIT_SECS` after it began, its own first copy included, and
  only its first settle waits at all (`key::Wait`). The folder a step
  works in is read as any folder. Past that a removal waits for a later
  settle, and the others fail and name the folder. A step's first copy
  that fails says why in the section, also where it failed before it
  reached the folder (`first_copy`), and a pick of the folder as it is
  picked keeps it all the same.
- A new key's recovery key shows once, and its check stays in
  `sync_folder_recovery_unconfirmed`, written with the folder it belongs
  to, until the player says they keep it, which the page does by that
  check (`NewRecoveryKey`). Each step changes only its own checks, under
  the lock of the keys, as the player keeps a recovery key also while a
  step runs (`mark_keys`): it adds the check of the key it made and takes
  it out when
  it fails, a change takes out the key before's once it is done, the
  recovery key takes out the check of the key it opened, and Stop takes out
  every mark with every key. A check of a key that went may stay, as only
  the newest key's is asked about. So the section offers a new key for one
  whose recovery key nobody kept. Where the window cannot be kept out of
  screenshots, the key stays hidden until the player picks Show anyway.
- A PC joins through the folder by a code from one that holds the key
  (`join.rs`): Noise NNpsk0 through files, a key that only counts when a key
  file in the folder names it, and kept before the requests go. Its `.taken`
  word, sealed with the handshake, tells the other PC it kept the key, and
  only that word ends the code there as done. Each side keeps the folder its
  files went in, which ending the code cleans. Where the window cannot be
  kept out of screenshots, the code stays hidden until the player picks Show
  anyway. Letting a PC in hands on the newest key this PC holds then, which
  a way in or the account may have put in place of the key of its generation
  the code showed with, and a key that changed since ends the code with what
  changed, also where this PC lost the key or a newer Vaultime encrypted the
  folder. Letting in a code past its request leaves it as it is.
- A PC signed in to a cloud account keeps the newest key on its server,
  sealed with a key from the account key (`account.rs`), and one of the
  account that lacks it takes it from there, both only while cloud backup
  is on (`credentials::cloud_backup_on`), as a locked store may hide a
  sign-in, which keeps the switch on. Settings tries that without
  asking too, and a store that would ask waits for the player's Unlock. A
  key whose recovery key nobody said they keep stays off the server, as the
  step that made it can still go back. Only a copy of this key or of a newer
  generation counts as kept there. A copy the server turns down, as it keeps
  another key of that generation from a change on another PC at the same
  time, or the keys of as many folders as an account may, the section names,
  and the next copy asks again. The server's copy is the one authority
  between two keys of a generation that a PC holds both of, as only a way in
  brings: a step's copy (`take`) replaces it, in one change that names the
  key it replaces (`replaces`), and a copy in the background takes the
  server's key first instead (`take_at`), unless a step runs, so every PC
  follows that copy and none turns it back. A PC that holds two keys of one
  generation asks the server at every copy, so it follows a later change
  there too. The copy goes once the copy into the folder let go of its lock,
  a step's on a thread of its own, the way in by the account fetches the
  server's copy before it takes the lock of the steps, a copy in the
  background before it takes the lock of its folder (`account_copies`), and
  a step's own copy into the folder asks the server nothing, so no lock
  waits for the server. A pick that gives the folder a new folder id in
  place of the one its note names drops the account's copy of that one, on a
  thread of its own once the pick answered, and the server removes it only
  while it is of the key the removal names, so the limit counts only folders
  in use.
- After play a PC copies its play into the sync folder at the start of the
  next hour by its clock (`auto::hand_over_after_play`), once no game runs
  then, and an hour it slept through past `AFTER_PLAY_HOUR_GRACE` or a copy
  that failed waits for the next, so the times its files change show the
  hour, never the minute. It copies the newest daily backup while that holds
  what the database holds, else a backup of its own sort
  (`vaultime-after-play`), kept two deep in the data folder and in the sync
  folder beside the daily three (`folder::Sort`, sealed with `after_play` in
  its head), which History leaves out. A merge or a restore takes the newest
  of either sort by its ledger, and a copy never prunes the one it just put
  there, as a clock that ran ahead may have given those before it later
  times. A start counts as play that ended, as the backups at quit and at a
  start skip one within the hour after the newest.

## UX

Premium and image-rich while open, quiet in the background. Never ship stock
component styling.

- **Type.** Mona Sans wide and heavy for titles (`font-display`, 125 %
  width, 760): page titles 28px, the hero titles of Home and game pages 66px
  (52px under 1280px), section titles 18px. Newsreader for sentences about
  play (`font-prose`). Geist for interface text, with tabular figures for
  durations, counts and stats and smaller units in big numbers. Geist Mono
  only for running clocks, times of day, chart hours, codes and paths.
  Durations read "4h 05m", "142h", "40m". Labels are small and in sentence
  case (`label-small`), never spaced capitals.
- **Sizes** come from the named scale in `index.css` (like `text-ui` and
  `text-meta`) and Tailwind's `text-xs` to `text-2xl`, never pixel classes,
  and `TEXT_SIZES` in `lib/utils.ts` tells `cn` the names. Only sizes bound
  to one drawing stay in pixels. Text grows with the phone's text size and
  with the desktop's from Settings, Appearance (`--app-text-scale`, set
  before the first paint by `theme-boot.js`), as `--body-growth`, sentences
  about play and titles at half the rate (`--display-growth`). Spacing and
  boxes keep their size. Nothing on a phone is smaller than fine print
  (`text-fine`, 11px): chart ticks take its size on a touch screen, and the
  units of big numbers never go below it.
- **Surfaces.** Panels (`panel`) and cards with a faint 1px inner line and
  hairline rules, no glows. No live blurs, which a PC without a graphics chip
  works out again on every repaint: art is blurred once into a canvas
  (`StillBlur`), and controls over the page take a fuller see-through fill.
- **Controls** share one system: buttons 34px high with 8px corners and a
  faint fill, segmented choices (`segmented`, `segment`) and square step
  buttons. Under a coarse pointer every control takes a 48px touch through
  its `::after` (`--touch-target`) without changing its drawn size, so a
  control never clips its content and shortens its text in a span inside,
  and
  fields, slider tracks, list rows and controls that stand close are 48px,
  so no touch box reaches over a neighbor. A dialog sits in the middle, one
  whose content grows takes `grows` and sits near the top, and its footer
  sticks to its foot.
- **Color** comes only from the tokens in `index.css`, which `lib/theme.ts`
  derives for the chosen look (like `--accent` and `text-accent`), never
  loose hex values. The default look is lit by the game in front: the one a
  page is about, else the one picked for the other pages, else the one
  playing, else the one played last. Its art fills the window behind
  see-through panels, dimmed where it would hide text, and the accent, the
  color of active time, takes its strongest color, a light grey without one.
  The ground is graphite, a step above black. The window frame and the tray
  icon match the page while it is seen, and Home's game while the window
  waits in the tray. Game pages take a tint from their cover. Players can
  pick light mode, another ground tone, a fixed accent, a picture of their
  own or no background. More contrast, from Android or
  `prefers-contrast: more`, brings faint text and lines nearer the text,
  fills panels in front of art and dims the art.
- **Shell**, like a music player: the rail, the page and the live bar are
  panels on the darker window tone. The rail lists Home, Journal and Stats,
  the library, the games played last, and Cloud and Settings at its foot. A
  bar over the page holds back, forward and the search that opens the Ctrl+K
  palette, and on a phone's touch screen back and forward are Android's
  gesture and the shortcut shows only with a mouse. The live bar takes a wash
  of the running game's colors. A phone sees no game run, so its read status
  says up to when the usage history is counted, and its live bar only times
  play away (`CompactTimerBar` in the compact shell).
- **Window classes** follow the window, never the device, and a page keeps
  its place and state across them. Back and forward return to where a page
  was left (`ScrollPlaces`). Compact, narrower than 600 or lower than 480
  CSS pixels (`useCompactWindow`), has tabs for Home, Journal, Stats and
  Library (`TABS` in `places.ts`), which give way to the keyboard, and an app
  bar with Up on pages opened from a tab, the page title once it scrolled
  away, a search that fills the window, and the rail's foot with Cloud and
  Settings on the pages of the tabs. A tab returns to its page or takes
  another's place so back leads Home (`useTabPlaces`, `useTabLink`). Medium,
  600 to 839 pixels wide (`useWindowClass`), has the narrow rail. The window
  opens at a preset size unless the player picks Free, so pages are laid out
  down to 1024x640 and work in a free window down to 900x600. Side margins
  come from `--gutter`.
- **Narrow boxes** change a part's shape, decided by the box measured against
  its text (`em` or `useTextWidth`), so a larger text size changes it too:
  the year's days become month calendars, journal and session rows
  (`EntryRow`) put the time over the sentence, settings put a wide control
  under its label, a row of choices scrolls as a `strip`, and a title row
  wraps. Rows keep a least height, never a fixed one, and pixel caps grow
  with `--body-growth`.
- **Words.** Write about play in plain sentences ("A long evening in Elden
  Ring"), not tables, like a journal, with wording that varies from session
  to session but stays the same for each. Show integrity state clearly
  without exaggerated security claims.
- **Marks.** Each game gets a journal mark in its art's main color, grey for
  black, white or grey art, both colors for art with two strong ones. A game
  whose first color looks like another of the week or the accent takes its
  second, and a color shifts only when neither fits. Its title in entries
  takes its mark.
- **Logo**: clock hands at five past eleven forming a V inside a rounded
  vault frame, in the accent, with the pivot in the text color inside a ring
  cut from the hands, icons on a graphite tile. The logo files use the grey
  accent and the website its own. The wordmark is Mona Sans 700 at full width
  (`font-wordmark`), outlined by `scripts/build-brand.py`, and lockups keep
  the app's proportions. The tray icon takes the window's accent, and a Mac's
  menu bar the mark alone as a template image. The window's own icon stays
  the bundled logo. A Mac's icon puts its tile on Apple's 824 in 1024 grid
  (`vaultime-icon-macos.svg`).
- **The website** (`docs/site`) uses the app's fonts, graphite tokens and
  class names and is lit by Velvet Static, the made-up game of its
  screenshots, whose cover gives its accent by the app's rule. A guide takes
  the color of its picture the same way.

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
one-line comment, never into the name.

### Frontend, from `apps/desktop`

- `npm ci`, `npm run typecheck`, `npm run lint`, `npm test`, `npm run build`.
  `npm run tauri dev` starts the app, and debug builds keep their cloud
  sign-in in keyring entries of their own, so trying one never signs out an
  installed Vaultime, and pair with a key, pins and received backups of
  their own (`paired-devices-dev.json`, `paired-backups-dev`). The ledger key
  and the sync folder's key stay in the installed app's entries, as both
  builds read one data folder.
  Before every dev and build run Tauri runs
  `scripts/third-party-notices.mjs`, which writes the gitignored
  `public/third-party-notices.txt` that Settings, About shows. A phone's
  Gradle build runs it again with the Java and Kotlin libraries each build
  packs, from its resolved runtime classpath with the licenses their Maven
  files name (`AndroidNotices` in `app/build.gradle.kts`), into an asset
  that Settings, About reads there through the core (`phone/notices.rs`),
  as the pages are built into the core before Gradle runs.
- Tests live next to the code, those of the release scripts as
  `scripts/*.test.mjs` for `node --test`. Logic tests (`*.test.ts`) run in
  six time zones with a German locale (`vitest.config.ts`) so local and UTC
  mix-ups fail, except files whose code reads no clock (`ZONE_FREE`), which
  run in one. Component tests (`*.test.tsx`) render with Testing Library in
  happy-dom and run in one time zone. Logic tests share one module cache: a
  test that mocks a module imports it and the code under test after
  `vi.resetModules()` and resets in `afterEach`, as `platform.test.ts` does,
  or the next file imports the mocked copies.
- A new page takes its route in `features/shell/pages.tsx`, its place in
  `features/shell/places.ts` and an entry in `dev/sample-pages.ts`.
  `App.test.tsx` opens every route on the sample data of `dev/mock-ipc.ts`
  and fails on a logged error or a route that list leaves out.
- `VITE_MOCK_IPC=1 npx vite build --outDir dist-mock` and
  `npx vite preview --outDir dist-mock` show the UI with sample data, and
  `bash ../../scripts/ui-screenshots.sh <folder> [page ...]` captures pages.
  The landing page's demo (`/demo`, `VITE_DEMO=1`, built by
  `scripts/build-site.py`) shows made-up games only, needs no files, other
  PCs, internet or system, and leaves no request outside its folder: a
  control that needs one shows only when `CAN` allows it, and only the
  demo's router reads `DEMO`.
- `bash ../../scripts/layout-check.sh` runs the layout checks of `layout/`.
  `layout/probe.ts` measures every sample page and every popup of
  `layout/popups.ts` in Edge, WebKit and as the Android app in Chromium,
  across the window presets, the text sizes, and phone, tablet, foldable and
  Chromebook sizes by touch or mouse, a menu also as it stays open while the
  window changes, and walks every page with Tab. It fails for overflow, also
  of a page a phone zooms out to fit, which it measures against the size it
  asked for, clipped or overlapping text, text shortened in a control or
  in text marked `data-layout-whole` (like a tab's label), edges a pixel
  apart, icons off center, sentences about play with room for over 75
  characters a line or, below display size, under 20 at the default text
  size, touch targets under 48 dp, hover-only controls, text below fine
  print, which an exception may keep smaller down to 9 pixels
  (`TINY_TEXT_FLOOR_PX`), stops without visible focus, and from 840 pixels
  wide, fields and
  buttons over 640 pixels. Android findings fail as the desktop's do
  (`PHONE_GATE` and `TABLET_GATE` in `layout/pages.ts`). A deliberate case
  carries `data-layout-allow="<rule> -- <reason>"`, never for line length. A
  test fails for a file that draws more popups than the list opens. Each
  engine runs where it draws text as the app does, so the Linux passes run
  in Playwright's image through Docker, whose tag a test keeps at the
  Playwright of `package-lock.json`.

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
  starts them on Debian, Ubuntu, Fedora, Arch and openSUSE.
- `scripts/api-tests.sh`: every server test, also those against PostgreSQL
  (feature `db-tests`), which a plain `cargo test` leaves out.
- `scripts/cloud-e2e.sh`: a cloud round trip of the core against the server
  image. Run it after changes to the backup format or the backup API.
- `scripts/aur-check.sh`: builds the AUR package, writes its `.SRCINFO`,
  installs it and checks it. The package leaves updates to the AUR
  (`/usr/lib/vaultime/package-manager`).
- `docker build -t vaultime-server apps/api` builds the server image.
  `server-image.yml` publishes it to GHCR for x86 and ARM when the release
  runs it for a tag, once the checks and the app builds passed, or as
  `edge` by hand.

### Android

- The project is `src-tauri/gen/android`, which `tauri android init` wrote
  once and git keeps, and `tauri.android.conf.json` holds what a phone build
  changes. The phone app
  is `org.vaultime.app`, which never changes once published. The desktop
  keeps `com.vaultime.app`, the name of its data folders and keyring entries.
- `scripts/android-build.sh [target ...]` builds the APK in Docker into
  `dist-android/` (aarch64 by default, x86_64 for the emulator), as the Tauri
  CLI on Windows needs Developer Mode, one APK per target from the same
  build. The core's library goes in compressed, which
  keeps the phone APK under the 30 MB some stores take, and the build runs
  the Kotlin tests in `app/src/test`, so Kotlin logic that needs no phone
  sits in plain functions they reach. `packaging/android/smoke-test.sh`
  starts an APK with adb. CI clippy-checks the core for
  `aarch64-linux-android` and runs the APK in the emulator, including a
  cloud backup against a server with a certificate of its own, and a release
  runs its own APKs there the same way before it publishes them
  (`.github/actions/android-emulator`). Both build with Gradle set up by
  `.github/actions/gradle`, whose init script puts Google's mirror of Maven
  Central first, as Maven Central turns busy shared runners away, and keeps
  the build files as F-Droid and local builds read them. It restores the
  newest entry of what Gradle downloaded, which CI saves from main only
  after a build that passed, under a key that names the downloads.
- A release signs with the key at `VAULTIME_ANDROID_KEYSTORE`, which the
  release workflow takes from its secrets and needs for a tag, and a build
  without it with the debug key. A new key makes players uninstall, so the
  release key never changes. The SHA-256 digest of its certificate is
  pinned in `packaging/android/release-certificate-sha256.txt`, and
  `packaging/android/check-signer.sh` refuses an APK signed by any other
  before a release publishes it.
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
- Pages take system calls from `lib/platform.ts` and core calls from
  `lib/tauri.ts`, never from `@tauri-apps` directly (ESLint checks it).
  jsx-a11y checks accessibility, and a deliberate exception gets an inline
  `eslint-disable-next-line` with its reason after `--`. A group of
  choices drawn as `role="radio"` buttons uses `RadioGroup`, which gives
  them the arrow keys, while native radio inputs bring their own.
- Keep dependencies on current stable versions and drop unused ones.
- Every source file starts with the two SPDX lines of its neighbors:
  `AGPL-3.0-or-later` for the server (`apps/api`, `deploy/server`),
  `GPL-3.0-or-later` for everything else. Outside code needs a license that
  fits both. Files that cannot carry the lines, such as JSON, Markdown,
  images and lock files, are listed in `REUSE.toml`, the logo files and app
  icons as `LicenseRef-Vaultime-Brand`, as the licenses do not cover the name
  and the logo. Files under other terms carry their own lines: the AppStream
  metadata `CC0-1.0`, and Google's Android robot `CC-BY-3.0`, credited in the
  third-party notices.
  `LICENSES/` holds every license text. CI runs `reuse lint`, locally
  `uvx --from "reuse[charset-normalizer]" reuse lint`.

## Docs

- `README.md` is for users only and short: pitch, screenshots, features,
  download and a link to the documentation. No build steps, stack tables,
  infrastructure or internal structure.
- The user documentation is one Markdown file per page in `docs/site/docs`
  (sidebar `DOCS_NAV` in `scripts/build-site.py`), the launcher guides the
  same in `docs/site/guides` (`GUIDES_NAV`). Keep both true to the code and
  never overstate what the trust checks guarantee.
- Developer and maintainer information goes into `PLAN.md`, or into
  `CLAUDE.md` when it is a general rule safe to publish.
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
  to pass.
  `python scripts/release-version.py <version>` writes the version everywhere
  and refuses one whose tag exists or that lacks its store notes
  (`fastlane/metadata/android/en-US/changelogs/<version code>.txt`), which
  the release workflow checks again.
- Ask the maintainer before every `v*` tag push: a tag publishes the update to
  every installed app and the server image, and a ruleset keeps `v*` tags from
  being moved or deleted.
- Never commit generated files (`__pycache__`, build output, `.env`) or
  anything private: passwords, keys, tokens, server IPs or personal data.
  Secrets go into GitHub Actions secrets or local files outside the repo.
