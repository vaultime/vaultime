---
paths:
  - "apps/desktop/src-tauri/src/integrity/**"
  - "apps/desktop/src-tauri/src/backup/{copied,restore}.rs"
  - "apps/desktop/src-tauri/src/recovery.rs"
---

# Ledger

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
