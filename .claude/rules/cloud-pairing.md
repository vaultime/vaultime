---
paths:
  - "apps/desktop/src-tauri/src/cloud/**"
  - "apps/desktop/src-tauri/src/pairing/**"
  - "apps/desktop/src-tauri/src/backup/{after_play,remote,server}.rs"
  - "apps/desktop/src-tauri/src/{secure_storage,credentials}.rs"
  - "apps/desktop/src/features/cloud/**"
  - "apps/desktop/src/features/settings/{Pair*,pair-attempts,paired-sync}.*"
  - "apps/api/**"
  - "deploy/server/**"
---

# Cloud and pairing

- The keychain of a Mac names the build that wrote an entry by its code
  hash, also for an app signed alike, so after an update a quiet read finds
  the entry locked until the player lets the new build in. `would_ask` in
  `secure_storage.rs` counts both of the keychain's answers for that as
  locked: the one of a locked keychain and the one of an entry it would
  have to open to this build.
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

## Server image

- `docker build -t vaultime-server apps/api` builds the server image.
  `server-image.yml` publishes it to GHCR for x86 and ARM when the release
  runs it for a tag, once the checks and the app builds passed, or as
  `edge` by hand.
