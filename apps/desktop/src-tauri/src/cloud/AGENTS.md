Rules for `apps/desktop/src-tauri/src/cloud/`, the cloud client and phone links. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

`folder_keys.rs` keeps the sync folder's key on the account's server, so
it follows the Ways in of `apps/desktop/src-tauri/src/backup/AGENTS.md`.
A claim to a device's id follows the Claims of
`apps/desktop/src-tauri/src/integrity/AGENTS.md`.

## Requests

- Run `scripts/cloud-e2e.sh` after changes to the backup API.
- Every change of a signed-in device carries one id for all its sends, in
  `Idempotency-Key`, and goes again after a lost answer, a failure or a
  send that still runs only to a server whose health check names replay
  (`cloud/client.rs`). Account changes and a phone's join and claim are
  refused on a server without it, which says it needs an update, while
  sign-ins, backups and renewals go on there. Each challenge says whether
  the server replays (`note_replay`), and a change of the account goes only
  while it does.
- A renewal carries the id the sign-in record names for it before it goes,
  one at a time, reused until its answer was written, and a renewal
  answered from the server's memory with tokens that ran out renews once
  more at once. A renewal also sends the access token it replaces, expired
  or not, as its bearer token, which the server reads only to count the
  renewal among that device's requests.

## Account steps

- The requests that open a sign-in (sign-up, register, a recovered
  password, the move from 0.7) and the signed-in changes (password,
  recovery key, deletion) are written into the record with their id, their
  exact body and the recovery key to show before they go, one at a time
  (`cloud/account.rs` `open`, `change`). Finish sends them again from the
  record alone, the answer completes them, a final refusal lets go of
  them, and a lost one stays. A step without a recovery key to show
  finishes by itself (`finish_quietly`, before the pages' merges and
  backups, and at start for a step that opens a sign-in), and one with a
  key waits for Finish, which shows it.
- While a change waits, `Online::open` refuses, so nothing else uses the
  account, no renewal can end a sign-in that holds a key to show, and no
  other request pushes the change's answer out of the server's 64. A
  sign-in that ended while a change waited asks the server for the
  change's kept answer with the token it went with, unsigned, so the
  request makes nothing. A server that let an answer go refuses a resend
  as a new request, so a resent sign-up refused for any reason, a resent
  new password refused as a wrong password and a move resent once the
  sign-in of 0.7 ended check their own login key first, which opens the
  account only where the step came through.
- A renewal of the sign-in in the background waits for a store that takes
  the new tokens without asking (`cloud/session.rs`), and the Cloud page
  asks for Unlock.

## Sign-in record

- The sign-in is one record, `cloud-sign-in` (`cloud/record.rs`): server,
  trust, account, key and tokens, written whole under `record::writing`.
  It keeps to one credential of Windows (`CREDENTIAL_MAX_BYTES`) on every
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
  once the record is written again.

## Sign-outs

- Sign-outs go through the certificate or the authority the record or the
  server trusts (`end_through`, `forget_and_end`), and that of a claim
  whose keep failed or that came for a code the player let go of through
  what the claim would have kept (`end_claimed`), as the join's agreement
  still opens the grant.
- Sign-outs a server has not heard of wait in `SIGN_OUT_SLOTS` slots of
  the credential store (`cloud/session.rs`). A sign-out goes into its slot
  before the record goes, and where no slot takes it the server is told
  first. A full outbox refuses a new sign-in or join (`outbox_has_room`).
  A slot goes `SIGN_OUT_RETRY_DAYS` past the end its server named, counted
  at most `SIGN_OUT_END_MAX_DAYS` from when it was kept, so a server that
  names a later end holds no slot for ever (`PendingSignOut::new`). A
  store that does not give the record or its authority's key fails the
  sign-out and keeps both, while a record that does not read, a newer
  Vaultime's or a damaged one, goes, as nothing could end it
  (`record::to_end`).
- The slot of a phone's sign-out keeps the authority's key whole, as it
  keeps a certificate, only to tell the server of the sign-out, until the
  server heard of it or `SIGN_OUT_RETRY_DAYS` past the token's end
  (`ran_out`), the largest within `CREDENTIAL_MAX_BYTES` as
  `largest_slot_fits` builds it.

## Certificates

- A server at home may use a certificate of its own
  (`VAULTIME_OWN_CERTIFICATE`). A device trusts it only after the player
  compared its fingerprint, and then only that certificate for that
  address, kept in the credential store (`cloud/certificate.rs`), until it
  runs out, which a server's own never does, so a phone's pin of a
  certificate it saw never outlives it. Only a refusal for an unknown
  issuer offers it, never one for an expired or misnamed certificate.
  Such a refusal says what happened and what to do
  (`Refused::explain`): the certificate ran out, is not valid yet, names
  another server or breaks another rule, or a phone's authority ran out,
  never that the server could not be reached.

## Authorities

- Once its own checks let the server's chain through, the PC finds the
  root it ends in among those of its system (`cloud/anchor.rs`, through
  rustls-native-certs on a desktop only), each tried alone with webpki for
  the server's name and the root's name constraints, and the grant hands
  the phone that authority's key, at most `AUTHORITY_KEY_MAX_BYTES`, worked
  out from a key of RSA of 8192 bits, the largest the checks take, and the
  end of its certificate, read from its DER (`not_after`), never its name
  or constraints. The phone tries each issuer a chain names as the
  authority's name, and takes a chain for the one name the PC checked.
- A grant for a phone whose sealed request names a version from
  `LINK_GRANT_GROWN_SINCE` on may take `LINK_GRANT_MAX_HEX_CHARS`, which
  holds the largest authority beside every ledger key and which the server
  takes, while one for an older phone, as a development build before its
  version is raised, keeps within `LINK_GRANT_OLD_MAX_HEX_CHARS`, the most
  a phone of 0.8 reads, and leaves the authority out where it would pass
  that (`grant_cap`).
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
  (`anchor::another_issuer`). A sign-out on the phone ends its trust in
  the authority. What the user docs say of this trust follows the User
  docs of `docs/site/AGENTS.md`.

## Phone links

- A phone joins an account by the QR code a signed-in PC shows after a
  click (`cloud/link.rs`), with a one-time secret the server never sees.
  Both screens show digits the player compares before the PC lets it in,
  the account's key reaches the phone sealed for it alone, and each side's
  claim to its id is signed and weighed as in a pairing. The phone reads
  the code from camera frames in the core with rqrr, as Tauri's scanner
  plugin needs Google's services.
- A phone's claim carries one id for its join in memory, so overlapping and
  resent claims get the same sign-in, keeps it with the certificate the
  code named in one record write or with the authority the grant names in
  two, its key in its entry before the record, and records the PC's ledger
  keys after it, noted in `cloud_link_trust` before the writes, so a start
  records what a claim left (`trust_noted`), and only while a sign-in is
  kept.

## Network at home

- Android 17 lets connections into the network at home only time out until
  the player allows Nearby devices, so a phone asks on Connect for a server
  there (`cloud/home.rs`), and while it may not, its checks wait and the
  Cloud page asks.
