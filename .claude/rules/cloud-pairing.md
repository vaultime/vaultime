---
paths:
  - "apps/desktop/src-tauri/src/cloud/**"
  - "apps/desktop/src-tauri/src/pairing/**"
  - "apps/desktop/src-tauri/src/backup/{after_play,paired,remote,server}.rs"
  - "apps/desktop/src-tauri/src/{secure_storage,credentials}.rs"
  - "apps/desktop/src/features/cloud/**"
  - "apps/desktop/src/features/settings/{Pair*,AddDeviceDialog*,pair-attempts,paired-sync}.*"
  - "apps/desktop/src/lib/pairing.ts"
  - "apps/desktop/src-tauri/Info.plist"
  - "apps/api/**"
  - "deploy/server/**"
  - ".github/workflows/server-image.yml"
  - "apps/desktop/src-tauri/src/phone/{android,network}.rs"
  - "apps/desktop/src-tauri/src/integrity/ledger/claims.rs"
  - "apps/desktop/src-tauri/src/commands/window.rs"
  - "apps/desktop/src/components/layout/HiddenSecret.tsx"
---

# Cloud and pairing

The cloud client and server, phone links and pairing at home. The docs of
`cloud/`, `pairing/` and the server's `routes/` hold how each step works.

## Cloud

- Every change of a signed-in device carries one id for all its sends, in
  `Idempotency-Key`, and goes again after a lost answer, a failure or a
  send that still runs only to a server whose health check names replay
  (`cloud/client.rs`). Account changes and a phone's join and claim are
  refused on a server without it, which says it needs an update, while
  sign-ins, backups and renewals go on there. A renewal carries the id the
  sign-in record names for it before it goes, one at a time, reused until
  its answer was written, and a renewal answered from the server's memory
  with tokens that ran out renews once more at once. A renewal also sends
  the access token it replaces, expired or not, as its bearer token, which
  the server reads only to count the renewal among that device's requests.
  The requests that open a sign-in (sign-up, register, a recovered
  password, the move from 0.7) and the signed-in changes (password,
  recovery key, deletion) are written into the record with their id, their
  exact body and the recovery key to show before they go, one at a time
  (`cloud/account.rs` `open`, `change`). Finish sends them again from the
  record alone, the answer completes them, a final refusal lets go of
  them, and a lost one stays. A step without a recovery key to show
  finishes by itself (`finish_quietly`, before the pages' merges and
  backups, and at start for a step that opens a sign-in), and one with a
  key waits for Finish, which shows it. While a change waits,
  `Online::open` refuses, so nothing else uses the account, no renewal can
  end a sign-in that holds a key to show, and no other request pushes the
  change's answer out of the server's 64. Each challenge says whether the
  server replays (`note_replay`), and a change of the account goes only
  while it does. A sign-in that ended while a change waited asks the
  server for the change's kept answer with the token it went with,
  unsigned, so the request makes nothing. A server that let an answer go
  refuses a resend as a new request, so a resent sign-up refused for any
  reason, a resent new password refused as a wrong password and a move
  resent once the sign-in of 0.7 ended check their own login key first,
  which opens the account only where the step came through. A phone's
  claim carries one id for its join in memory, so overlapping and resent
  claims get the same sign-in, keeps it with the certificate the code
  named in one record write or with the authority the grant names in two,
  its key in its entry before the record, and records the PC's ledger keys
  after it, noted in `cloud_link_trust` before the writes, so a start
  records what a claim left (`trust_noted`), and only while a sign-in is
  kept. Sign-outs go through the certificate or the authority the record
  or the server trusts (`end_through`, `forget_and_end`), and that of a
  claim whose keep failed or that came for a code the player let go of
  through what the claim would have kept (`end_claimed`), as the join's
  agreement still opens the grant.
- Sign-outs a server has not heard of wait in `SIGN_OUT_SLOTS` slots of
  the credential store, each a whole entry with its server, path, refresh
  token, end and trusted certificate or authority, kept as bytes, as
  Windows keeps text as UTF-16 in twice the room. A new one takes the
  first free slot, telling deletes only its own, and the places 0.8
  filled read as slots, also as the UTF-16 Windows kept them in. A
  sign-out goes into its slot before the record goes, and where no slot
  takes it the server is told first. A full outbox refuses a new sign-in
  or join (`outbox_has_room`). A slot goes `SIGN_OUT_RETRY_DAYS` past the
  end its server named, counted at most `SIGN_OUT_END_MAX_DAYS` from when
  it was kept, so a server that names a later end holds no slot for ever
  (`PendingSignOut::new`). A store that does not give the record or its
  authority's key fails the sign-out and keeps both, while a record that
  does not read, a newer Vaultime's or a damaged one, goes, as nothing
  could end it (`record::to_end`).
- Every write to the credential store is read back and compared, and on
  Android an empty commit of the store's file says whether the disk took
  it, as the store keeps no answer of its own (`secure_storage.rs`). So a
  sign-in a full disk dropped fails at once instead of going missing at
  the next start. A Mac reads nothing back, as the keychain says itself
  when a write fails and a read would ask a player who allowed Vaultime
  only once a second time.
- The sign-in is one record, `cloud-sign-in` (`cloud/record.rs`): server,
  trust, account, key and tokens, written whole under `record::writing`.
  While signed in it holds the certificate or, on a phone that joined
  through a PC, the authority its server is trusted by, `Server::trusting`
  reaches the server by it, and the address entry serves Connect. It
  keeps to one credential of Windows (`CREDENTIAL_MAX_BYTES`) on every
  system, and `largest_record_fits` and `largest_steps_fit` build it with
  every part at its longest, the key of 0.7 beside the account's but for a
  sign-up, and each trust. The sign-in of 0.8 moves into it once, on a Mac
  only in front.
- The record names an authority by its pin, SHA-256 of its whole public
  key info, and its key waits in `cloud-sign-in-authority`, written and
  read back before the record unless it holds that key already, so a
  renewal leaves it alone. A read takes the key only where it matches the
  pin. A missing or other key leaves the sign-in the pin in place of a
  certificate's fingerprint, which no certificate has, so the phone trusts
  nothing beyond its own checks and asks as for a changed certificate, also
  once the record is written again. One sign-in is kept at a time and a
  renewal keeps its authority, so a crash between the two writes leaves
  only a key no record names, which the next write replaces and `clear`
  deletes after the record. A record of a development build that holds the
  key whole still reads.
- A renewal of the sign-in in the background waits for a store that takes
  the new tokens without asking (`cloud/session.rs`), and the Cloud page
  asks for Unlock.
- A Mac's keychain names the build that wrote an entry by its code hash,
  also for an app signed alike, so after an update a quiet read finds the
  entry locked until the player lets the new build in. `would_ask` in
  `secure_storage.rs` counts that answer as locked, as it does a locked
  keychain's.
- macOS asks before pairing or a server at home reach the network at home,
  and `src-tauri/Info.plist` says why.
- A server at home may use a certificate of its own
  (`VAULTIME_OWN_CERTIFICATE`). A device trusts it only after the player
  compared its fingerprint, and then only that certificate for that
  address, kept in the credential store (`cloud/certificate.rs`). Only a
  refusal for an unknown issuer offers it, never one for an expired or
  misnamed certificate. Such a refusal says what happened and what to do
  (`Refused::explain`): the certificate ran out, is not valid yet, names
  another server or breaks another rule, or a phone's authority ran out,
  never that the server could not be reached.
- On Android the core checks certificates with Android's own checks and
  keeps the sign-in in a store sealed by the Keystore (`phone/android.rs`).
  Gradle takes the Kotlin half of the checks at the version `Cargo.lock`
  names. Android 17 lets connections into the network at home only time out
  until the player allows Nearby devices, so a phone asks on Connect for a
  server there (`cloud/home.rs`), and while it may not, its checks wait and
  the Cloud page asks. A pass in the background then leaves the cloud alone
  and owes nothing for it, by the same look at the prefixes the phone
  reaches directly, which the worker hands it (`OnLinkPrefixes`).
- A PC hands its play over once a session ended and `AFTER_PLAY_SETTLE`
  passed with none running (`backup/after_play.rs`), so nothing goes out
  while a game runs: a guest syncs with its hosts, and the cloud upload goes
  once the newest cloud backup is `CLOUD_AFTER_PLAY_INTERVAL_SECS` old. A
  start counts as play that ended. The pages run that check where they run
  (`AFTER_PLAY_EVENT`), merges first. Where none run, as in Game Mode, the
  core runs the upload alone (`after_play::CloudHand::Core`, through the
  same `commands::cloud::back_up_if_due`, after the quiet finish of an
  account step as the pages run it), one at a time, again after
  `CLOUD_CORE_CHECK_RETRY` once one failed, so no upload goes twice.
- A phone syncs while Vaultime is in front, at once each time it comes back
  and every 15 minutes (`PHONE_PAIRED_SYNC_MS`, `PHONE_CLOUD_CHECK_MS`),
  and backs up once something changed and its newest backup is
  `PHONE_CLOUD_BACKUP_INTERVAL_SECS` old. While it is closed,
  `PhoneSyncWorker` hands the core a pass (`phone/pass.rs`) hourly and
  once `PHONE_CLOUD_BACKUP_INTERVAL_SECS` after Vaultime left the screen,
  with a network and a battery that is not low, once the journal copy
  found new play, after closing or while work is owed: a quiet read of a
  ledger key that waits, the read of the journal up to where the copy
  ended, the upload when due, the paired syncs in a network at home, the
  merges and the local backup, each only while `PHONE_PASS_BUDGET_SECS`
  lasts and its worker was not stopped. It takes the core the window
  shares (`phone/shared.rs`) without asking, restoring or making a key,
  shares nothing while `ledger::may_share` says no, never signs in, out or
  changes the account, and renews the sign-in under `RENEWAL` as a command
  does. It leaves the read to the window only where an earlier read
  stopped past the copy's end, which the reader would take for a clock
  that ran ahead (`ReadStart::ahead`).
- A phone joins an account by the QR code a signed-in PC shows after a
  click (`cloud/link.rs`), with a one-time secret the server never sees.
  Both screens show digits the player compares before the PC lets it in,
  the account's key reaches the phone sealed for it alone, and each side's
  claim to its id is signed and weighed as in a pairing. The phone reads
  the code from camera frames in the core with rqrr, as Tauri's scanner
  plugin needs Google's services.
- Once its own checks let the server's chain through, the PC finds the
  root it ends in among those of its system (`cloud/anchor.rs`, through
  rustls-native-certs on a desktop only), each tried alone with webpki for
  the server's name and the root's name constraints, and the grant hands
  the phone that authority's key, at most `AUTHORITY_KEY_MAX_BYTES`, worked
  out from a key of RSA of 8192 bits, the largest the checks take, and the
  end of its certificate, read from its DER (`not_after`), never its name
  or constraints. The phone tries each issuer a chain names as the
  authority's name, and takes a chain for the one name the PC checked. A
  root the list lacks, as it may one a Windows policy or a Mac profile
  adds, one that ran out and a larger key leave none. A grant for a phone
  whose sealed request names a version from `LINK_GRANT_GROWN_SINCE` on
  may take `LINK_GRANT_MAX_HEX_CHARS`, which holds the largest authority
  beside every ledger key and which the server takes, while one for an
  older phone, as a development build before its version is raised, keeps
  within `LINK_GRANT_OLD_MAX_HEX_CHARS`, the most a phone of 0.8 reads, and
  leaves the authority out where it would pass that (`grant_cap`).
  `anchor::rsa_8192` keeps a chain of such a key for the tests, as making
  one takes seconds.
- A phone whose own checks refuse the claim's chain as one of an unknown
  issuer keeps the grant's authority in the record (`Trust::Anchor`) where
  it vouches for the chain of the code's certificate for the server's name
  and fits, else that certificate. Its checks then take a chain to that
  authority, by webpki for the connection's name and dates, for the
  record's server alone, until the authority's own certificate runs out,
  and only where Android's own checks refuse it as one of an unknown
  issuer, so a chain they refuse for another reason stays refused. Each
  issuer the chain names is tried alone as the authority's name
  (`Anchor::check`), so a copy of the root another authority signed, sent
  along, still leads to it. One that reaches its key but expired, names
  another server or breaks a rule of an intermediate stays refused, and
  one of another authority asks as a changed certificate does
  (`anchor::another_issuer`). Like webpki it leaves the key usage of an
  intermediate aside, as only the authority's key makes one that may
  sign, and like Android for an authority its system does not list it
  asks for no revocation, as an authority at home publishes no list as a
  rule. What holds is the server certificate's own dates, the authority's
  end and the one server name, and a sign-out on the phone ends its trust
  in the authority. Its slot keeps the authority's key whole, as it keeps
  a certificate, only to tell the server of the sign-out, until the server
  heard of it or `SIGN_OUT_RETRY_DAYS` past the token's end (`ran_out`),
  the largest within `CREDENTIAL_MAX_BYTES` as `largest_slot_fits` builds
  it. The docs say so plainly: a server key that leaks works until its
  certificate ends, so short lifetimes are advised, and renewing often
  keeps no certificate short-lived by itself.
- While a QR code, a typed code or a new recovery key shows, the window is
  kept out of screenshots (`FLAG_SECURE` on Android). Where it cannot be,
  as on Linux and a Mac, the code stays hidden until the player picks Show
  anyway.
- `docker build -t vaultime-server apps/api` builds the server image.
  `server-image.yml` publishes it to GHCR for x86 and ARM when the release
  runs it for a tag, once the checks and the app builds passed, or as
  `edge` by hand.

## Pairing at home

- Pairing (`pairing/`) needs no server and happens only from a network at
  home, once the player lets the device in on the PC. The handshakes are
  Noise from snow: IKpsk2 for the QR code, XXpsk1 for the typed code, IK
  for every sync. The typed code's 130 bits are the one deviation from
  Noise's 256 (`wire.rs`).
- Each side decides once (`pair.rs`, `joins.rs`): the player's first answer
  stands, and the host's closed code turns the guest away and the guest's
  Cancel counts, both until the guest accepted, also before its join
  began. The host takes its pin back when the guest never confirms its
  own.
- Each side signs the handshake's hash with the ledger keys it names, the
  one it signs with and as many others as a server keeps for a PC
  (`ledger::claims`). A device whose id the other trusts keys for counts as
  it only with a signature by one of them, else it pairs with its keys left
  for the player to confirm, never in place of a pin with another key.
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
- A sync hands each side the other's newer backup and the images it lacks
  into `paired-backups/` (`backup/paired.rs`), where it merges as a sync
  folder backup does, only when it is the pinned device's own. A side that
  cannot take the other's backup says why, and the sync goes on.
