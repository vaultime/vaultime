---
paths:
  - "apps/desktop/src-tauri/src/backup/folder/**"
  - "apps/desktop/src-tauri/src/backup/{folder,auto}.rs"
  - "apps/desktop/src-tauri/src/cloud/folder_keys.rs"
  - "apps/desktop/src/features/settings/{SyncFolder*,AddDeviceDialog*,FolderRecoveryKeyDialog,OpenFolderDialogs,SlowStep}.tsx"
  - "apps/desktop/src/features/settings/{step-calls,sync-folder-context,keyring-first}.ts"
---

# Sync folder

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
