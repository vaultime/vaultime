Rules for `apps/desktop/src-tauri/src/backup/`, backups, merges, restores, copied data folders and the sync folder. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

`files.rs` writes the key files of the ledger, so it follows the Keys of
`apps/desktop/src-tauri/src/integrity/AGENTS.md`, whose Trust says which
keys count for a session that comes in. A restore and a copied data folder
give the PC a new key or take another PC's place (`restore.rs`,
`copied.rs`, `plan_takeover`), so they follow its Keys, Starts and breaks
and Takeovers too. `remote.rs` and `server.rs` reach the account's server,
so they follow the Requests of `apps/desktop/src-tauri/src/cloud/AGENTS.md`.

## Backups

- A backup cut short costs only itself, as a backup counts once its
  manifest is in place.
- Run `scripts/cloud-e2e.sh` after changes to the backup format.

## Merges

- Sessions of another PC come in by merge byte for byte, never hashed,
  pointed or signed again, as their game and PC are hashed in the start
  event.
- From the cloud, a first merge, and the first of a PC known only through
  others, counts only the keys that PC registered with the server.
- Newer backups of a PC whose keys this one trusts come in by themselves
  only when they need no confirmation and no session fails, and one that
  waits is tried again only once that may let it in (`merge::Retry`).
- A backup has to come after the newest entry of each of its PC's keys
  merged here by any way (`ledger::comes_after`), so no older copy brings
  back play removed there. A restore keeps these records true to the
  library it brings (`merge::after_restore`).
- A restore puts what this PC knows of a device or a game in place of its
  stand-in (`ledger::keep_seen`, `devices::ensure_device`,
  `games::keep_known`), a program, folder or launcher only from a game of
  this PC or for play it did not record, and a merge that takes the
  backup's PC in, with play or with keys that count here and wrote the
  backup's newest ledger entry, the backup's row of a stand-in's id where
  that is none (`copy::replace_stand_ins`): a game keeps the player's
  choices for the stand-in, one of this PC's own play stays its own and
  takes no program, folder or launcher, as a merge refuses a backup of
  this PC, another is placed as `copy_games` places one, and a phone game
  of another device links by its app (`linking::link_replaced_apps`).
- Each merge record keeps `made_at` (`merged::made_after`), which Home
  shows for each other device, and nothing decides by it.
- A merge links a new phone game of another device by its package alone,
  never by the backup's own link (`merge/linking.rs`), so every device
  shows the app once, whatever way and order its games came by. A rescue
  takes the links and removals of phone games too, as they are this
  device's own.
- Links between games of PCs travel: a merge takes the links of the
  backup's flat map and the links the player removed (`game_unlinks`),
  both ordered by the logical clock of `db/repo/clock.rs`, which also
  orders statuses and notes (`take_links`). So every device shows a linked
  game once, whatever order backups come in.
- A game's choices travel: its title, hidden flag, favorite and switch to
  step aside are registers of `game_choices` (`db/repo/choices.rs`),
  ordered by the same clock, the larger value on a tie. Every merge takes
  them after the links, newer wins, also of games not here yet, which wait
  for them (`choices::take_in`), but none past `clock::LIMIT` and no title
  blank as the player's edit reads it. A restore takes the backup's, and a
  rescue takes those of the database set aside by the clock. Only
  the player's steps make new choices, each with `clock::next` and the
  note of a player change. A game's row holds what it shows, worked out
  after every write, link change, merge, fill and restore
  (`choices::show_all`): a game and those linked to it show the newest
  choice of any of them made since the clock, or a flag set before it
  (`CHOICE_BEFORE_CLOCK`), else the game's own, so devices that link a pair
  the other way round show it alike. Flags from before come only from a
  library's own games as it updates, never from a copy of another device's
  game, and a merge, or a restore of another device's backup, takes none
  out of a backup made before the choices (`forget_before`), as its device
  may have cleared one since. A game's own
  value hidden behind a linked game's choice is kept at `CHOICE_OWN_CLOCK`,
  which no merge takes: a game that comes along, a stand-in's real row or
  a game an app moves to takes it into its row (`take_own_values`,
  `own_row`). A link the player makes keeps what the target showed against
  its own device's installs (`keep_after_link`), and a real row that takes
  a stand-in's place, in a merge or a restore, keeps the title it brought
  where a title chosen for an install of its device linked to the stand-in
  would show in its place (`keep_real_titles`), as no choice could keep a
  stand-in's title. That choice takes the number right after the install's,
  so it wins over no title chosen since on any device.

## Checks

- A backup must pass SQLite's integrity check and, once its staged copy
  got its stand-ins (`dangling::fill_staged`, on the schema of its own
  version, before its migrations), its foreign key check, as a restore
  copies tables with foreign keys off, and match a fresh database's
  schema, and a merge checks the rows and hashes it copied against its
  plan. A restore adopts only sessions that pass this way or that this
  PC's earlier pins confirm up to their newest timing event.
- Staging refuses a backup with a number of the logical clock that is no
  whole number or lies past `clock::LIMIT` in any of its tables
  (`clock::holds_out_of_range`), for a merge, a restore and a copied data
  folder alike, as the clock counts on from the newest number the library
  holds and one near the end of the range would stop it for good. A
  change made here follows the wall clock no further than the year 3000
  (`clock::next`, `clock::WALL_LIMIT`), far below that limit. A library
  never holds a number near it: every take-in sets a number past
  `clock::TAKE_IN_LIMIT`, half the limit, or one that is no whole number
  to `clock::WALL_LIMIT` (`clock::bring_in_range`), staging for a merge, a
  restore and a copied data folder, a rescue in its copy of the database
  set aside, and migration `0029_clock_range` in a library and in the
  staged copy of an older backup, so the numbers a library makes after
  them stay far below the limit and no device refuses its backups.
- A rescue (`rescue.rs`) takes in each session, and each table that holds
  what the player wrote (`rescue::WRITTEN`), in a transaction of its own,
  as SQLite fails everything in one after a page that does not read, so a
  damaged page costs only its session or table. A table whose numbers of
  the clock do not come down stays out whole, and the note after the start
  says that part of the database did not read.
- A restore looks that no game runs (`TrackingEngine::may_restore`), then
  fetches, unpacks or copies its backup into staging with tracking going on
  and pauses tracking for the import alone (`while_paused`). The import
  refuses while a game runs, once this device recorded play since the
  restore began (`Recorded::check`), as it would replace that play, and once
  Vaultime quits.

## Copied data folders

- A data folder whose binding marks another machine is a copy
  (`copied.rs`). Before its database opens it is saved as a
  `vaultime-copied` backup, and the PC leaves the old install's keys,
  pairings and sync folder record behind and takes a new id and key. The
  start restores that backup with the takeover off before anything records
  and stops while that fails.

## After play

- A PC hands its play over once a session ended and `AFTER_PLAY_SETTLE`
  passed with none running (`backup/after_play.rs`), so nothing goes out
  while a game runs: a guest syncs with its hosts, and the cloud upload
  goes once the newest cloud backup is `CLOUD_AFTER_PLAY_INTERVAL_SECS`
  old. A start counts as play that ended. The pages run that check where
  they run (`AFTER_PLAY_EVENT`), merges first. Where none run, as in Game
  Mode, the core runs the upload alone (`after_play::CloudHand::Core`,
  through the same `commands::cloud::back_up_if_due`, after the quiet
  finish of an account step as the pages run it), one at a time, again
  after `CLOUD_CORE_CHECK_RETRY` once one failed, so no upload goes twice.
- After play a PC copies its play into the sync folder at the start of the
  next hour by its clock (`auto::hand_over_after_play`), once no game runs
  then, so the times its files change show the hour, never the minute.
  Backups after play (`vaultime-after-play`) are kept apart from the daily
  ones (`folder::Sort`), and History leaves them out. A merge or a restore
  takes the newest of either sort by its ledger, and a copy never prunes
  the one it just put there.

## Paired backups

- A sync hands each side the other's newer backup and the images it lacks
  into `paired-backups/` (`backup/paired.rs`), where it merges as a sync
  folder backup does, only when it is the pinned device's own. The rest of
  a sync follows `apps/desktop/src-tauri/src/pairing/AGENTS.md`.

## Sync folder key

- The key of an encrypted sync folder lives only in the credential store
  (`backup/folder/key.rs`), every key of the newest generation and the one
  before. The folder holds key files with the key sealed by its recovery
  key, and no backup carries the key. Work in the background reads it
  without asking (`Reading::Background`) and leaves a locked store to the
  player's click. An entry that does not read holds no key, so the ways in
  stay open.
- `sync_folder_sealed` names the folder as picked, the check of the key
  this PC keeps and its folder id. A store that gives no key, locked,
  failing, not there or without one, counts as holding none only while no
  note names one (`access_in`), so a folder this PC sealed never turns
  plain, while a plain one it never sealed stays plain and takes copies.
  While a note names a key, Stop and every pick leave the folder as it is
  where the store fails, and Stop and a pick that needs a key where it is
  not there, while a pick that needs none goes through, and they say how
  to get the store back (`store_fails`). On Linux only a Secret Service
  that is still missing counts as no store (`secure_storage::set_up_again`,
  `secrets::missing`).
- The key is bound to the folder as picked (`held`, `belongs`), so a pick
  of another folder never seals with it, and a copy reads its folder once
  at its start and only that folder's keys (`access_at`). A new folder's
  key counts only once the note `set_folder` writes with the folder commits
  the pick (`Keys::fold`). Until then it is never offered, noted or kept,
  and every settle removes it with what this PC sealed with it. While that
  removal cannot happen, the key stays and a new pick that needs a key
  fails (`PickLeft`). Whether a pick is of the folder picked before comes
  from its key files, never from paths (`same_folder`).
- Every write of the folder or its note, and every decision of a copy or a
  settle about the folder picked now, runs under the lock of the keys
  (`holding_keys`), so none acts on a folder a pick replaced. A pick that
  failed puts back what it found only while its note is still so
  (`putting_back`).
- Backups and image packs in an encrypted folder are sealed in the VTSYNC1
  format (`seal.rs`), each chunk bound to the file's kind, folder,
  PC tag and name, and padded. VTSYNC1 never changes. A new format takes a
  new version in the magic, which an older Vaultime reports as newer.

## The player's steps on the sync folder

- The player's steps on the sync folder run one at a time (`one_step`),
  each to its end with its own copy and undo, and one that starts meanwhile
  is refused at once with a message, never queued.
- Every step but Stop and letting go of a pick first looks whether its
  folder answers (`answers`), and its waits end together at most
  `SYNC_FOLDER_WAIT_SECS` after it began (`within_wait`), so a drive or
  share that dropped ends it with a message. What a step writes once its
  folder answered is never left halfway.
- A new key's recovery key shows once, and its check stays in
  `sync_folder_recovery_unconfirmed` until the player says they keep it
  (`NewRecoveryKey`). Each step changes only its own checks, under the lock
  of the keys (`mark_keys`).

## Copies into the sync folder

- A copy holds the lock of its folder (`PUBLISHING`, by `lock_key`, worked
  out from the path alone) from start to end, so one into a folder that
  does not answer holds up no other folder, and reads the sync folder again
  under it, so one that waited for a pick or Stop that changed the folder
  copies nothing. Copies and settles in the background take no part in the
  lock of the steps.

## Ways in

- A PC joins through the folder by a code from one that holds the key
  (`join.rs`): Noise NNpsk0 through files, and a key that only
  counts when a key file in the folder names it, kept before the requests
  go. Only the `.taken` word ends the code as done. Letting a PC in hands
  on the newest key this PC holds, and a key that changed since the code
  showed ends the code with what changed.
- A PC signed in to a cloud account keeps the newest key on its server,
  sealed with a key from the account key (`account.rs`), and one of
  the account that lacks it takes it from there, both only while cloud
  backup is on (`credentials::cloud_backup_on`). A key whose recovery key
  nobody said they keep stays off the server. The server's copy is the one
  authority between two keys of a generation that a PC holds: a step's copy
  replaces it, naming the key it replaces, and a copy in the background
  takes the server's key first (`take_at`), unless a step runs. No lock
  waits for the server (`account_copies`).
