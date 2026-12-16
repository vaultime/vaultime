Rules for `apps/desktop/src-tauri/src/integrity/`, the ledger, its keys and pins, trust and takeovers. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

Stand-ins of rows that point at nothing follow `apps/desktop/src-tauri/src/db/AGENTS.md`.

## Keys

- The key that signs the ledger lives in the system's credential store
  under the installed app's service in every build, local to the PC on
  Windows. Backups leave it out, and `device-key-binding` and `device-key`
  with it.
- On a PC only its own keys count: those `device-keys` lists and those its
  own ledgers name, by a handover in a sound one or a `took_over` entry
  (`ledger::count_own_keys`). Every session needs a pin of one of them:
  from its start, from when the ledger began, or from being taken in.
- Key files are written whole, synced and moved in place
  (`ledger::replace_file`, `backup::move_durably`), never appended to.
- Every restore gives the PC a new key, whose ledger begins with the old
  key's signed handover, and keeps the old one in `device-key-previous`.
  The first entry of a key carries the handover of the newest kept key
  while no ledger holds it (`ledger::first_entry`), so a crash between the
  key files and the swap loses none.

## Pins and the waiting key

- The ledger pins a session's chain at every event but checkpoints, a
  checkpoint each time the runtime enters a new
  `CHECKPOINT_PIN_INTERVAL_SECS` stretch, and notes removed sessions and
  restores. A session whose start names that interval may run at most one
  interval past its newest pinned checkpoint, and a recovery caps it there.
- Work in the background and the start read the key only quietly. A store
  that would ask leaves it waiting (`ledger/waiting.rs`): the tracker and a
  start's crash recovery run inside `ledger::recording` and owe their pins,
  every other write that signs fails, and what is written meanwhile names
  `signed_later` (`ledger/pins.rs`). Steps the player starts read the key
  as the player first.

## Starts and breaks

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
  its pins instead of going on the failing ledger. Sessions pinned only in
  the failing ledger stay `ledger_broken`, and a backup is refused only
  when its newest entry's ledger fails. A preview writes nothing.

## Trust

- A session is taken in, with an `adopted` entry, only after it passes its
  check with the keys that count for the PC that recorded it
  (`ledger::Trust`): this PC's own for its own sessions and for a backup
  that claims to be this PC, the keys trusted for a PC, those alone, with
  those they handed over to in a sound ledger, for a PC seen without keys
  of its own those of the backup's PC if that one was trusted before, and
  the backup's keys for a PC never seen, which its first merge trusts in
  `trusted` entries. Any other new key counts only once the player
  confirms it, which also vouches for its sessions that came in unvouched.
- Play relayed from a trusted PC counts only with that PC's own pins,
  whose sound ledgers a merge takes in byte for byte
  (`ledger::relayed_keys`).
- `trusted` and `took_over` entries count from an own ledger that passes
  its check and, each by its own signature, from one that fails
  (`checks::signed_payloads`). The pins of a failing one vouch for nothing.

## Clock checks

- The chain check repeats the clock judgement of the Clock of
  `apps/desktop/src-tauri/src/tracking/AGENTS.md` from the events of a
  session whose start names the limit (`integrity/clock_steps.rs`). A flag
  of an older clock check stays (`EarlierClockCheck`).

## Claims

- In a pairing each side signs the handshake's hash with the ledger keys
  it names, the one it signs with and as many others as a server keeps for
  a PC (`ledger::claims`). A device whose id the other trusts keys for
  counts as it only with a signature by one of them, else it pairs with its
  keys left for the player to confirm, never in place of a pin with another
  key.
- When a phone joins an account by a PC's code, each side's claim to its
  id is signed and weighed as in a pairing (`cloud/link.rs`).

## Takeovers

- A fresh install (`ledger::fresh_install`) that restores another PC's
  backup with a sound ledger takes that PC over (`ledger::Takeover`),
  unless the player turns it off in the restore preview, and the restore
  then runs as on a PC with history. It continues as that PC, whose keys
  in the backup count as its own beside its new key, in a signed
  `took_over` entry that a start completes from
  (`ledger::taken_over_from`). A session the backup left running stays
  open and counts up to its last event (`ledger::left_by_takeover`). A PC
  with history never takes over, and neither does a phone.
- A backup that holds no real row of its own PC offers no takeover
  (`ledger::plan_takeover`), as a stand-in hides whether it is a phone.
- A PC whose data folder is a copy from another machine, while it holds
  nothing of the player's own, may take over the PC it came from like a
  fresh install (`ledger::continues_copy`).
