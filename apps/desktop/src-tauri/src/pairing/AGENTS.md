Rules for `apps/desktop/src-tauri/src/pairing/`, pairing at home. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

The claims both sides sign follow the Claims of
`apps/desktop/src-tauri/src/integrity/AGENTS.md`, the backups a sync
hands over the Paired backups of
`apps/desktop/src-tauri/src/backup/AGENTS.md`.

- Pairing (`pairing/`) needs no server and happens only from a network at
  home, once the player lets the device in on the PC. The handshakes are
  Noise from snow: IKpsk2 for the QR code, XXpsk1 for the typed code, IK
  for every sync. The typed code's 130 bits are the one deviation from
  Noise's 256 (`wire.rs`).
- Each side decides once (`pair.rs`, `joins.rs`): the player's first answer
  stands, and the host's closed code turns the guest away and the guest's
  Cancel counts, both until the guest accepted, also before its join
  began. A quit of the guest cancels so too. The host takes its pin back
  when the guest never confirms its own.
- Each side pins the other's static key in `paired-devices.json` next to
  the database, which no backup carries, keeps its own in the credential
  store, and trusts the other's ledger keys in the ledger. Work in the
  background reads that key without asking and never makes one
  (`credentials.rs`).
- Remove ends a pairing on both sides: the pin keeps the removal
  (`Pin::removal`), and nothing but a farewell passes until both let go,
  at the latest after `PAIRING_REMOVAL_KEEP_SECS`.
- A guest looks for its host before every sync only in a network at home it
  met the host in (`look.rs`), with probes that name neither device on
  ports that change every epoch (`find.rs`). The host answers only from its
  private address at home (`answer.rs`), takes connections only at the
  address of an open code or one it answered from (`listener.rs`), and lets
  a sync in only by the gate of an answer it gave, once, from the key it
  answered, before it reads its own key (`tickets.rs`).
- A side that cannot take the other's backup says why, and the sync goes
  on.
