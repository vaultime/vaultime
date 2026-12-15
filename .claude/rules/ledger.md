---
paths:
  - "apps/desktop/src-tauri/src/integrity/**"
  - "apps/desktop/src-tauri/src/backup/{copied,restore}.rs"
  - "apps/desktop/src-tauri/src/recovery.rs"
  - "apps/desktop/src-tauri/src/boot.rs"
  - "apps/desktop/src-tauri/src/backup/files.rs"
---

# Ledger

The ledger of each PC signs the pins of its sessions. The docs of
`integrity/ledger/` and `backup/copied.rs` hold how each step works.

## Keys

- Each PC keeps a ledger, a hash chain signed with a key the system's
  credential store keeps, under the installed app's service in every build
  and local to the PC on Windows. `device-key-binding` next to the database
  names the current key, the earlier ones and a marker of the machine
  (`ledger/binding.rs`), and a machine whose store takes nothing keeps the
  key in `device-key`, bound the same way, until one answers. Backups leave
  all of them out.
- On a PC only its own keys count: those `device-keys` lists and those its
  own ledgers name, by a handover in a sound one or a `took_over` entry
  (`ledger::count_own_keys`). Every session needs a pin of one of them:
  from its start, from when the ledger began, or from being taken in.
- Key files are written whole, synced and moved in place
  (`ledger::replace_file`, `backup::move_durably`), never appended to.

## Pins

- The ledger pins a session's chain at every event but checkpoints, a
  checkpoint each time the runtime enters a new
  `CHECKPOINT_PIN_INTERVAL_SECS` stretch, and notes removed sessions and
  restores. A session whose start names that interval may run at most one
  interval past its newest pinned checkpoint, and a recovery caps it there.
- Work in the background and the start read the key only quietly. A store
  that would ask leaves it waiting (`ledger/waiting.rs`): the tracker and a
  start's crash recovery run inside `ledger::recording` and owe their pins,
  every other write that signs fails, and what is written meanwhile names
  `signed_later` (`ledger/pins.rs`). The key is read again quietly every
  `LEDGER_KEY_RETRY_INTERVAL` and the first time the window comes in front
  in a run (`credentials::on_front`), and by Unlock. Once it reads, the
  owed pins go in as `pinned_late` entries. Steps the player starts read
  the key as the player first.
- Rows that point at nothing get their stand-ins at every start, with or
  without the key, as that signs nothing (`db::dangling`). A fill that
  fails keeps `owes` set, also in the binding, so the next read or start
  tries again, and until then nothing is shared, backed up or merged. A
  backup or merge tries the fill again first (`dangling::ensure_none`).
- Before the stand-ins, earlier playtime of a game the library lacks goes,
  as the launcher's next import brings it again and a stand-in's would
  count beside the game. Then a session whose row is gone comes back from
  its events where they reach and match every pin of it in an entry that
  holds and no such entry notes it removed
  (`integrity::session_from_events`), so no pinned play goes and none that
  lost its end comes back. One of this PC that comes back open, also from
  a fill after the start, is closed as Recovered by the tracker, which
  looks for sessions it does not run each time the library changed
  (`Tracker::tick`), as at a start.
- A stand-in gets its title or name when it is made, in the order of its
  first session, numbered from the second on after the highest number in
  use (`dangling::number_stand_ins`), so several are told apart and none
  changes its name later. A merge names the stand-ins it brings the same
  way after those here.

## Starts, breaks and copies

- A start begins the ledger (`ledger::open`) and stops when it cannot. An
  empty ledger takes in the sessions it finds only on a PC that had no key
  before. Else it was emptied, takes in none and goes on under a new key
  the old one hands over to. A key made where none was stays `unbegun`
  until its first entry committed (`ledger::note_began`), so a crash in
  between never reads as an emptied ledger. A store that answers without
  the key lost it, and the PC goes on under a new key without a handover.
- A ledger of the current key that fails its check goes on under a new key
  whose first entry names the break (`ledger::go_on_after_break`). While
  that fails, a key the store keeps waits as for a locked store, also at a
  start, which goes on (`waiting::wait_after_break`), so play since owes
  its pins instead of going on the failing ledger. Sessions pinned
  only in the failing ledger stay `ledger_broken`, and a backup is refused
  only when its newest entry's ledger fails. A preview writes nothing.
- `trusted` and `took_over` entries count from an own ledger that passes
  its check and, each by its own signature, from one that fails
  (`checks::signed_payloads`). The pins of a failing one vouch for nothing.
- Every restore gives the PC a new key, whose ledger begins with the old
  key's signed handover, and keeps the old one in `device-key-previous`.
  The first entry of a key carries the handover of the newest kept key
  while no ledger holds it (`ledger::first_entry`), so a crash between the
  key files and the swap loses none.
- A data folder whose binding marks another machine is a copy
  (`backup/copied.rs`). Before its database opens it is saved as a
  `vaultime-copied` backup, and the PC leaves the old install's keys,
  pairings and sync folder record behind and takes a new id and key. The
  start restores that backup with the takeover off before anything records
  and stops while that fails. While the PC holds nothing of the player's
  own it may take over the PC it came from like a fresh install
  (`ledger::continues_copy`).
