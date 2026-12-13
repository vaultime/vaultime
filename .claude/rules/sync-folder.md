---
paths:
  - "apps/desktop/src-tauri/src/backup/folder/**"
  - "apps/desktop/src-tauri/src/backup/{folder,auto}.rs"
  - "apps/desktop/src-tauri/src/cloud/folder_keys.rs"
  - "apps/desktop/src/features/settings/{SyncFolder*,FolderRecoveryKeyDialog,OpenFolderDialogs,SlowStep}.tsx"
  - "apps/desktop/src/features/settings/{step-calls,sync-folder-context,keyring-first}.ts"
---

# Sync folder

The sync folder, its key and the player's steps on it. The docs of
`backup/folder.rs` and `backup/folder/` hold how each step works, with its
locks and its waits.

## The key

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
  format (`seal.rs`), each chunk bound to the file's kind, folder, PC tag
  and name, and padded. VTSYNC1 never changes. A new format takes a new
  version in the magic, which an older Vaultime reports as newer.

## The player's steps

- The player's steps on the sync folder run one at a time (`one_step`),
  each to its end with its own copy and undo, and one that starts meanwhile
  is refused at once with a message, never queued. The section counts the
  core steps it waits for (`useStepCalls`) and asks the core for the rest
  (`step_runs`, `asking_account`), so it shows a step started before it was
  shown again and locks its buttons while one is in flight.
- Every step but Stop and letting go of a pick first looks whether its
  folder answers (`answers`), and its waits end together at most
  `SYNC_FOLDER_WAIT_SECS` after it began (`within_wait`), so a drive or
  share that dropped ends it with a message. What a step writes once its
  folder answered is never left halfway.
- A new key's recovery key shows once, and its check stays in
  `sync_folder_recovery_unconfirmed` until the player says they keep it
  (`NewRecoveryKey`). Each step changes only its own checks, under the lock
  of the keys (`mark_keys`). Where the window cannot be kept out of
  screenshots, a recovery key or a code stays hidden until the player
  picks Show anyway.

## Copies

- A copy holds the lock of its folder (`PUBLISHING`, by `lock_key`, worked
  out from the path alone) from start to end, so one into a folder that
  does not answer holds up no other folder, and reads the sync folder again
  under it, so one that waited for a pick or Stop that changed the folder
  copies nothing. Copies and settles in the background take no part in the
  lock of the steps.
- After play a PC copies its play into the sync folder at the start of the
  next hour by its clock (`auto::hand_over_after_play`), once no game runs
  then, so the times its files change show the hour, never the minute.
  Backups after play (`vaultime-after-play`) are kept apart from the daily
  ones (`folder::Sort`), and History leaves them out. A merge or a restore
  takes the newest of either sort by its ledger, and a copy never prunes
  the one it just put there.

## Ways in

- A PC joins through the folder by a code from one that holds the key
  (`join.rs`): Noise NNpsk0 through files, and a key that only counts when
  a key file in the folder names it, kept before the requests go. Only the
  `.taken` word ends the code as done. Letting a PC in hands on the newest
  key this PC holds, and a key that changed since the code showed ends the
  code with what changed.
- A PC signed in to a cloud account keeps the newest key on its server,
  sealed with a key from the account key (`account.rs`), and one of the
  account that lacks it takes it from there, both only while cloud backup
  is on (`credentials::cloud_backup_on`). A key whose recovery key
  nobody said they keep stays off the server. The server's copy is the one
  authority between two keys of a generation that a PC holds: a step's copy
  replaces it, naming the key it replaces, and a copy in the background
  takes the server's key first (`take_at`), unless a step runs. No lock
  waits for the server
  (`account_copies`).
