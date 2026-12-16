// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tuning values and limits of the cloud API.

// Units

/// Bytes in one kibibyte.
pub const BYTES_PER_KIB: i64 = 1024;
/// Bytes in one mebibyte.
pub const BYTES_PER_MIB: i64 = 1024 * BYTES_PER_KIB;
/// Bytes in one gibibyte.
pub const BYTES_PER_GIB: i64 = 1024 * BYTES_PER_MIB;
/// Seconds in one minute.
pub const SECS_PER_MINUTE: i64 = 60;
/// Seconds in one hour.
pub const SECS_PER_HOUR: i64 = 60 * SECS_PER_MINUTE;

// Database

/// Most open connections in the `PostgreSQL` pool.
pub const DB_MAX_CONNECTIONS: u32 = 10;

// Auth

/// Lifetime of an access token in minutes.
pub const ACCESS_TOKEN_TTL_MINUTES: i64 = 15;
/// Lifetime of a refresh token in days.
pub const REFRESH_TOKEN_TTL_DAYS: i64 = 30;
/// Random bytes in a refresh token, before base64url encoding.
pub const REFRESH_TOKEN_BYTES: usize = 32;
/// Checks of a password of 0.7 that run at once. Each takes the 19 MiB the
/// hashes servers of 0.7 kept ask for.
pub const MAX_CONCURRENT_OLD_PASSWORD_CHECKS: usize = 4;
/// How long a move waits for a free check of its password of 0.7, in
/// seconds.
pub const OLD_PASSWORD_CHECK_WAIT_SECS: u64 = 10;
/// Longest name sign-in takes. Accounts of 0.7 are named by email addresses,
/// so it is the limit of the address format.
pub const SIGN_IN_NAME_MAX_CHARS: usize = 254;

// Keys of accounts from 0.8 on

/// Random bytes in the salt the app stretches a password with.
pub const KDF_SALT_BYTES: usize = 16;
/// Memory of Argon2id when the app stretches a password, in KiB, RFC 9106's
/// second recommended setting.
pub const DEFAULT_KDF_MEMORY_KIB: i32 = 64 * 1024;
/// Passes of Argon2id over that memory.
pub const DEFAULT_KDF_PASSES: i32 = 3;
/// Lanes of Argon2id.
pub const DEFAULT_KDF_LANES: i32 = 4;
/// Most memory the server lets an account's stretching take, in KiB, so an
/// app on a phone can still sign in.
pub const MAX_KDF_MEMORY_KIB: i32 = 1024 * 1024;
/// Most passes the server lets an account's stretching take.
pub const MAX_KDF_PASSES: i32 = 16;
/// Most lanes the server lets an account's stretching take.
pub const MAX_KDF_LANES: i32 = 16;
/// Bytes of a login key the app derives from the password or the recovery key.
pub const LOGIN_KEY_BYTES: usize = 32;
/// Bytes of the id an account key is known by.
pub const KEY_ID_BYTES: usize = 16;
/// Bytes of the account key the app makes. Same as `ACCOUNT_KEY_BYTES` in
/// the desktop core's `constants.rs`.
pub const ACCOUNT_KEY_BYTES: usize = 32;
/// The version byte the app puts before what it wraps, fixed by its format.
pub const WRAP_VERSION_BYTES: usize = 1;
/// Longest wrapped account key, in hex characters: the version byte, and
/// the account key with the key of 0.7 beside it, sealed.
pub const MAX_WRAP_HEX_CHARS: usize =
    2 * (WRAP_VERSION_BYTES + 2 * ACCOUNT_KEY_BYTES + SEAL_OVERHEAD_BYTES);
/// The sign-in the health check says this server speaks, where 2 is the
/// one with keys made on the device. Same as `SIGN_IN_VERSION` in the
/// desktop core's `constants.rs`.
pub const SIGN_IN_VERSION: u32 = 2;
/// Random bytes in a challenge the account's signing key signs.
pub const CHALLENGE_BYTES: usize = 32;
/// Open sign-in and recovery challenges one account keeps of each. A new
/// one ends the oldest beyond that, so the table stays small.
pub const MAX_OPEN_CHALLENGES_PER_ACCOUNT: i64 = 16;
/// Open challenges for changes one session keeps. A new one ends the
/// session's oldest beyond that, never another session's.
pub const MAX_OPEN_CHALLENGES_PER_SESSION: i64 = 16;
/// Challenges for changes one session may ask for per rate window. Each
/// signed change takes one, as each backup deleted on the Cloud page does.
pub const CHALLENGES_PER_WINDOW_PER_SESSION: u32 = 60;
/// How long a challenge may be used, in seconds.
pub const CHALLENGE_TTL_SECS: i64 = 5 * 60;
/// Fewest characters in a new username. The desktop pages check the same
/// in their `constants.ts`.
pub const USERNAME_MIN_CHARS: usize = 3;
/// Most characters in a new username. The desktop pages check the same in
/// their `constants.ts`.
pub const USERNAME_MAX_CHARS: usize = 64;
/// Whether the server takes new accounts when `VAULTIME_OPEN_SIGNUPS` is
/// unset. Closed, so a server only opens on purpose.
pub const DEFAULT_OPEN_SIGNUPS: bool = false;
/// Whether the server answers over https with a certificate of its own when
/// `VAULTIME_OWN_CERTIFICATE` is unset. Off, as Caddy or the proxy of a NAS
/// usually answers over https in front of it.
pub const DEFAULT_OWN_CERTIFICATE: bool = false;
/// Shortest access token secret, refresh token pepper and hash secret, in
/// characters.
/// Operators fill them in by hand, `openssl rand -hex 32` gives 64.
pub const MIN_SECRET_CHARS: usize = 32;
/// Shortest sign-up code, in characters. The server's daily count of wrong
/// codes keeps guessing a code this long slow, and it still fits a message.
pub const MIN_SIGNUP_CODE_CHARS: usize = 8;
/// Longest sign-up code, in bytes, the same as the app's
/// `SIGNUP_CODE_MAX_BYTES`, as the app sends none longer. Far more than
/// anyone types, so a sign-up stays far below `MAX_PUBLIC_REQUEST_BYTES`.
pub const MAX_SIGNUP_CODE_BYTES: usize = 256;
/// Wrong sign-up codes the whole server takes within a day of the first,
/// after which it takes no code until that day is over. However many
/// addresses guess, that holds guessing to this many tries in each day the
/// count runs, and friends who mistype their code never come near it.
pub const SIGN_UP_CODE_FAILURES_PER_DAY: i32 = 100;
/// How long the server's count of wrong sign-up codes runs before it
/// starts over, in seconds.
pub const SIGN_UP_CODE_FAILURES_FORGOTTEN_SECS: i64 = 24 * SECS_PER_HOUR;

// Abuse limits
//
// Kept in memory only. See `limits.rs`.

/// Window the rate limits count requests in, in seconds.
pub const RATE_WINDOW_SECS: u64 = 10 * 60;
/// Asks for the password settings, sign-ups, sign-ins and recoveries one
/// client address may make per window, and checks of the current password
/// one session may make.
pub const AUTH_REQUESTS_PER_WINDOW_PER_CLIENT: u32 = 60;
/// Renewals one session may ask for per window, counted by its family of
/// refresh tokens once its token checked out, so no flood from its network
/// holds up a signed-in device. A device renews about four times an hour,
/// so this leaves room for many retries of lost answers, while a copied
/// token renews no more often.
pub const REFRESHES_PER_WINDOW_PER_SESSION: u32 = 60;
/// How often a joining phone asks for its session, in seconds. Same as
/// `LINK_POLL_MS` in the desktop pages' `constants.ts`.
pub const LINK_POLL_SECS: i64 = 2;
/// Requests of a phone joining by QR code one link may take per window,
/// counted once the link checked out: twice what a phone that asks every
/// `LINK_POLL_SECS` for the link's whole lifetime sends, so retries of lost
/// answers fit, and the window outlasts the link.
pub const LINK_REQUESTS_PER_WINDOW_PER_LINK: u32 = (2 * LINK_LIFETIME_SECS / LINK_POLL_SECS) as u32;
/// Requests with an id before a sign-in, a sign-up, the sign-in of a new
/// device, a recovered password or a phone's ask for its session, that one
/// client address may make per window. Counted before the id's claim writes
/// its row, so a flood of made-up ones writes nothing: each sign-up,
/// sign-in or recovery the client's limit for them lets through, and each
/// ask of one phone over a whole link.
pub const CLAIMS_PER_WINDOW_PER_CLIENT: u32 =
    AUTH_REQUESTS_PER_WINDOW_PER_CLIENT + LINK_REQUESTS_PER_WINDOW_PER_LINK;
/// Failed sign-ins per account name and window from one client address.
pub const LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT: u32 = 10;
/// Failed sign-ins per account name from one client address within
/// `SIGN_IN_FAILURES_FORGOTTEN_SECS`. Less than half of
/// `SIGN_IN_FAILURES_BEFORE_WAIT`, as one day of a name's count can span two
/// of an address, so one address stays below the wait while the server runs.
pub const LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT: u32 = 30;
/// Leading bits of an IPv6 address from a listed proxy by which the limits
/// count it, the block a home connection usually gets, so one home cannot
/// spread its tries over its addresses.
pub const FORWARDED_IPV6_PREFIX_BITS: u8 = 56;
/// Keys of their own a rate limiter tracks at most, so a flood of addresses
/// cannot fill the memory. Past it a new key counts under the narrowest
/// network of its client's ladder that counts already or has room
/// (`limits::Ladder`).
pub const RATE_LIMIT_OWN_KEYS: usize = 80_000;
/// Networks a full rate limiter tracks at most of each rung between an
/// address and the top. With `RATE_LIMIT_OWN_KEYS` they come to 112,000,
/// within the size class of 114,688 keys a limiter's map had before, about
/// 7 MiB.
pub const RATE_LIMIT_KEYS_PER_RUNG: usize = 8_000;
/// The rungs between an IPv6 address and the top, by their leading bits,
/// narrowest first: the network of a home, the block a home or a free
/// tunnel gets, and that of an internet provider. Behind a proxy only those
/// wider than `FORWARDED_IPV6_PREFIX_BITS` count. So a device that takes a
/// new address for each try still counts, and a flood from many networks
/// of one block counts under it.
pub const IPV6_RUNG_PREFIX_BITS: [u8; 3] = [64, 48, 32];
/// The rungs between an IPv4 address and the top, by their leading bits.
pub const IPV4_RUNG_PREFIX_BITS: [u8; 1] = [24];
/// Leading bits of the top rung of every address. A limiter has a place for
/// each such network of either family, 1 MiB made the first time a request
/// counts there, so nothing counts under one key for all.
pub const TOP_RUNG_PREFIX_BITS: u8 = 16;
/// Requests one account may have in flight at once, from the check of its
/// access token's signature, or of a renewal's refresh token, until its
/// answer went out, so one account cannot hold every connection the server
/// takes with slow downloads or long lists (`limits::places`). A device
/// makes a few at a time.
pub const MAX_REQUESTS_PER_ACCOUNT: usize = 16;
/// Requests one device may have in flight at once, counted as those of its
/// account, so one device leaves the others of its account room among
/// `MAX_REQUESTS_PER_ACCOUNT`.
pub const MAX_REQUESTS_PER_DEVICE: usize = 8;
const _: () = assert!(
    MAX_REQUESTS_PER_DEVICE < MAX_REQUESTS_PER_ACCOUNT,
    "one device leaves its account room"
);
/// Requests without an access token whose signature and expiry check that
/// all clients together may have in flight at once, from when their body
/// arrived whole until their answer went out whole, where answers piled up
/// unread on one connection hold the place of one request: a quarter of
/// `MAX_OPEN_CONNECTIONS`, so a flood of them leaves the rest to signed-in
/// devices and to connections the cap may close (`limits::places`).
/// Sign-ins, sign-ups, the joins of phones and renewals that name no device
/// count here.
pub const ANONYMOUS_SHARE: usize = MAX_OPEN_CONNECTIONS / 4;
/// How long a request that finds `ANONYMOUS_SHARE` taken is told to wait
/// before it asks again, in seconds, as long as a busy account waits.
pub const ANONYMOUS_BUSY_RETRY_SECS: i64 = ACCOUNT_BUSY_RETRY_SECS;
/// How long an account that has `MAX_REQUESTS_PER_ACCOUNT` in flight is
/// told to wait before it asks again, in seconds.
pub const ACCOUNT_BUSY_RETRY_SECS: i64 = 10;
/// Longest wait for another upload of the same account to finish, in seconds.
pub const UPLOAD_LOCK_WAIT_SECS: u64 = 60;
/// Longest pause between two parts of an upload, of another request's
/// body or of an answer before it counts as stalled, in seconds.
pub const UPLOAD_IDLE_SECS: u64 = 120;
/// How long an unfinished backup may make no progress, no artwork and no
/// content coming in, before the next upload of the account drops it, in
/// seconds: the longest wait for the account's upload lock and the longest
/// pause of an upload, so nothing that may still come loses its backup.
pub const UNSTARTED_UPLOAD_SECS: i64 = (UPLOAD_LOCK_WAIT_SECS + UPLOAD_IDLE_SECS) as i64;
/// Write buffer of an upload, in bytes. Large writes keep the trips to the
/// blocking pool few. An upload holds about twice this in memory, and each
/// account uploads one thing at a time.
pub const UPLOAD_WRITE_BUFFER_BYTES: usize = 1024 * 1024;
/// Bytes read from disk per chunk of a download.
pub const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
/// Devices one account may register, and PCs it keeps backups of at a time.
pub const MAX_DEVICES_PER_ACCOUNT: i64 = 50;
/// Device rows one account holds at most: its devices and the one an
/// account of 0.7 registers past them as it moves, once, while its devices
/// of 0.7 cannot remove theirs any more. The move to tags merges the moving
/// PC's row of 0.7 into it.
pub const MAX_DEVICE_ROWS_PER_ACCOUNT: i64 = MAX_DEVICES_PER_ACCOUNT + 1;
/// PCs whose ledger keys one account keeps. Keys stay for merges once a PC's
/// backups are gone, and a reinstalled phone is a new one, so this is well
/// above the PCs backed up at a time. A new PC past it makes the account
/// forget the keys of the PC without backups whose newest key came first.
pub const MAX_LEDGER_PCS_PER_ACCOUNT: i64 = 500;
/// Longest device id, name, platform, app version or backup label, in
/// characters. Same as `DEVICE_ID_MAX_CHARS` in the desktop core's
/// `constants.rs`, which pads a backup's sealed summary to hold the
/// longest id.
pub const MAX_DEVICE_FIELD_CHARS: usize = 200;
/// Length of the tag a device names itself by, in hex characters: an
/// HMAC-SHA256 its account's key makes of its id. Same as the app's
/// `DEVICE_TAG_HEX_CHARS`.
pub const DEVICE_TAG_HEX_CHARS: usize = 64;
/// Ids one request moves to their tags: every device and every PC with
/// keys of an account.
pub const MAX_TAG_MOVES_PER_REQUEST: usize =
    (MAX_DEVICES_PER_ACCOUNT + MAX_LEDGER_PCS_PER_ACCOUNT) as usize;
/// Largest metadata of a backup, as every list writes it, in bytes. The
/// app sends about 4.2 KiB, its PC's tag, its sealed summary padded to the
/// widest and its sealed name, so this leaves room for nearly twice that.
/// It counts toward no storage, and every list of backups carries it, so it
/// stays small. Same as `CLOUD_BACKUP_METADATA_MAX_BYTES` in the desktop
/// core's `constants.rs`, whose test builds the largest the app sends.
pub const MAX_BACKUP_METADATA_BYTES: usize = 8 * 1024;
/// Longest sealed PC name, in hex characters: the longest name in UTF-8,
/// which the app pads every name to, sealed.
pub const MAX_SEALED_NAME_CHARS: usize =
    2 * (DEVICE_NAME_MAX_CHARS * UTF8_CHAR_MAX_BYTES + SEAL_OVERHEAD_BYTES);
/// Ledger keys one PC may register. A PC gets a new key when it is set up
/// again, so a handful is normal. A new key past it makes the account forget
/// the PC's oldest key that signed no backup kept there. Same as the app's
/// `MAX_LEDGER_KEYS_PER_PC`.
pub const MAX_LEDGER_KEYS_PER_PC: i64 = 64;
/// Sync folders whose key an account keeps. A player has one, and a new
/// folder comes only when they pick another place.
pub const MAX_FOLDER_KEYS_PER_ACCOUNT: i64 = 16;
/// The id of a sync folder as hex: 16 bytes.
pub const FOLDER_ID_HEX_CHARS: usize = 32;
/// The check of a sync folder's key as hex: 16 bytes.
pub const FOLDER_KEY_CHECK_HEX_CHARS: usize = 32;
/// Bytes of a sync folder's key. Same as `BACKUP_KEY_BYTES` in the desktop
/// core's `constants.rs`.
pub const FOLDER_KEY_BYTES: usize = 32;
/// Longest sealed key of a sync folder, in hex characters: the version
/// byte, and the key, sealed.
pub const MAX_SEALED_FOLDER_KEY_HEX_CHARS: usize =
    2 * (WRAP_VERSION_BYTES + FOLDER_KEY_BYTES + SEAL_OVERHEAD_BYTES);
/// How long a link for a phone to join by QR code stays open, in seconds.
/// The app takes it from the link's `expires_at`, so only the server sets it.
pub const LINK_LIFETIME_SECS: i64 = 5 * 60;
/// A link's token, its claim secret and their hashes, as hex: 32 bytes each.
pub const LINK_SECRET_HEX_CHARS: usize = 64;
/// Most bytes one character takes in UTF-8, fixed by the format.
pub const UTF8_CHAR_MAX_BYTES: usize = 4;
/// Most bytes one character takes in JSON, as an escaped control character
/// like `\u001f`, fixed by the format.
pub const JSON_CHAR_MAX_BYTES: usize = 6;
/// Most digits of a ledger's sequence, which counts from 1 as an `i64`.
pub const SEQUENCE_MAX_DIGITS: usize = i64::MAX.ilog10() as usize + 1;
/// A SHA-256 digest as hex, fixed by its format.
pub const SHA256_HEX_CHARS: usize = 64;
/// What the app's sealing adds to what it seals: the nonce and the tag of
/// XChaCha20-Poly1305, fixed by the format.
pub const SEAL_OVERHEAD_BYTES: usize = 24 + 16;
/// An Ed25519 public key as hex, fixed by its format.
pub const LEDGER_KEY_HEX_CHARS: usize = 64;
/// An Ed25519 signature as hex, fixed by its format.
pub const LEDGER_SIGNATURE_HEX_CHARS: usize = 128;
/// A ledger's device id, a UUID in its text form, fixed by its format.
pub const LEDGER_DEVICE_ID_CHARS: usize = 36;
/// Longest name of a device the app gives, in characters. Same as
/// `DEVICE_NAME_MAX_CHARS` in the desktop core's `constants.rs`.
pub const DEVICE_NAME_MAX_CHARS: usize = 40;
/// A phone's one-time X25519 key in base64url without padding, fixed by
/// its format.
pub const LINK_EPHEMERAL_CHARS: usize = 43;
/// The account key as a grant carries it, the key of 0.7 beside it, as hex.
pub const LINK_ACCOUNT_KEY_HEX_CHARS: usize = 2 * 2 * ACCOUNT_KEY_BYTES;
/// Bytes each ledger key adds to a phone's request or a PC's grant before
/// sealing: the key in the list and its proof, the key with its signature.
pub const LINK_KEY_BYTES: usize = r#""","#.len()
    + LEDGER_KEY_HEX_CHARS
    + r#"{"key":"","signature":""},"#.len()
    + LEDGER_KEY_HEX_CHARS
    + LEDGER_SIGNATURE_HEX_CHARS;
/// A phone's request beside its keys before sealing, every field at its
/// longest: its one-time key, its ledger's id, the hash of its claim, its
/// name and its platform and version as a device row takes them.
pub const LINK_REQUEST_FIXED_BYTES: usize = r#"{"ephemeral":"","device_id":"","ledger_keys":[],"claim_hash":"","name":"","platform":"","app_version":"","proofs":[]}"#.len()
    + LINK_EPHEMERAL_CHARS
    + LEDGER_DEVICE_ID_CHARS
    + LINK_SECRET_HEX_CHARS
    + (DEVICE_NAME_MAX_CHARS + 2 * MAX_DEVICE_FIELD_CHARS) * JSON_CHAR_MAX_BYTES;
/// A PC's grant beside its keys before sealing: the account key and the
/// PC's ledger id.
pub const LINK_GRANT_FIXED_BYTES: usize =
    r#"{"account_key":"","device_id":"","ledger_keys":[],"proofs":[]}"#.len()
        + LINK_ACCOUNT_KEY_HEX_CHARS
        + LEDGER_DEVICE_ID_CHARS;
/// Bits of the largest key of RSA the app's TLS library checks a signature
/// with, fixed by its algorithms. Same as `RSA_KEY_MAX_BITS` in the desktop
/// core's `constants.rs`.
pub const RSA_KEY_MAX_BITS: usize = 8192;
/// Bytes of the largest public exponent of RSA the app's TLS library
/// takes: 33 bits, or 32 with the zero byte that keeps the top one
/// positive, fixed by it. Same as `RSA_EXPONENT_MAX_BYTES` in the desktop
/// core's `constants.rs`.
pub const RSA_EXPONENT_MAX_BYTES: usize = 5;
/// Bytes of the algorithm a public key info of RSA names, rsaEncryption
/// with its empty parameters, fixed by RFC 3279.
pub const RSA_ALGORITHM_BYTES: usize = 15;
/// Most bytes of the key of the authority a PC's grant hands a phone: its
/// public key info without its outer header, for a key of RSA of
/// `RSA_KEY_MAX_BITS` with the largest exponent, which takes more than any
/// key of elliptic curves. Same as `AUTHORITY_KEY_MAX_BYTES` in the desktop
/// core's `constants.rs`, worked out the same way there.
pub const LINK_AUTHORITY_KEY_MAX_BYTES: usize = {
    // The modulus with the zero byte that keeps it positive and the
    // exponent, in a sequence in a bit string with its count of unused
    // bits, after the algorithm.
    let modulus = RSA_KEY_MAX_BITS / u8::BITS as usize + 1;
    let numbers = der_bytes(modulus) + der_bytes(RSA_EXPONENT_MAX_BYTES);
    RSA_ALGORITHM_BYTES + der_bytes(1 + der_bytes(numbers))
};
/// Most digits of the end of a certificate in seconds since 1970: the end
/// of 9999, the latest a certificate names, fixed by RFC 5280.
pub const CERTIFICATE_END_MAX_DIGITS: usize = 12;
/// Bytes the authority of the server adds to a PC's grant for a phone of
/// 0.9 or later before sealing: its key in base64url without padding and
/// the end of its certificate.
pub const LINK_GRANT_AUTHORITY_BYTES: usize = r#","anchor":{"key":"","until":}"#.len()
    + base64_chars(LINK_AUTHORITY_KEY_MAX_BYTES)
    + CERTIFICATE_END_MAX_DIGITS;
/// Longest sealed request of a joining phone, as hex: every field at its
/// longest and as many ledger keys with their proofs as a PC may register,
/// which the app sends at most, sealed. Same as `LINK_REQUEST_MAX_HEX_CHARS`
/// in the desktop core's `constants.rs`, whose test builds the largest.
pub const MAX_LINK_REQUEST_HEX_CHARS: usize = 2
    * (LINK_REQUEST_FIXED_BYTES
        + MAX_LEDGER_KEYS_PER_PC as usize * LINK_KEY_BYTES
        + SEAL_OVERHEAD_BYTES);
/// Longest grant a PC seals for a phone, as hex: the account key, the
/// authority of the server and as many ledger keys with their proofs as a
/// PC may register, the last in each of the two lists without its comma,
/// which the app sends at most, sealed. Same as `LINK_GRANT_MAX_HEX_CHARS`
/// in the desktop core's `constants.rs`, worked out the same way there,
/// whose test builds a grant this long. A phone before 0.9 reads a grant
/// without the authority at most, and the PC keeps within that for one.
pub const MAX_LINK_GRANT_HEX_CHARS: usize = 2
    * (LINK_GRANT_FIXED_BYTES
        + LINK_GRANT_AUTHORITY_BYTES
        + MAX_LEDGER_KEYS_PER_PC as usize * LINK_KEY_BYTES
        - ",,".len()
        + SEAL_OVERHEAD_BYTES);
/// How often the server removes stale uploads, unused artwork and expired
/// sessions, in seconds.
pub const MAINTENANCE_INTERVAL_SECS: u64 = 60 * 60;
/// Files no row names whose storage keys the hourly warning about them
/// lists. It counts all of them, so the line stays short however many there
/// are.
pub const UNNAMED_FILES_LOGGED: usize = 5;

// Sign-in failures
//
// Kept in the database per account name. See `failures.rs`.

/// Sign-in tries for one account name, within a day of the first, before
/// each further try waits. More than twice what one address may try at it
/// in a day while the server runs.
pub const SIGN_IN_FAILURES_BEFORE_WAIT: i32 = 100;
const _: () = assert!(
    2 * LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT < SIGN_IN_FAILURES_BEFORE_WAIT.unsigned_abs(),
    "one address stays below the wait over the two days a name's count spans"
);
/// The first wait after that many, in seconds. Each further wrong password doubles it.
pub const SIGN_IN_FIRST_WAIT_SECS: i64 = 60;
/// The longest wait between two tries, in seconds. With the count starting
/// over each day, a name tried all day long takes about 130 guesses a day.
pub const SIGN_IN_LONGEST_WAIT_SECS: i64 = 60 * 60;
/// How long a name's count of wrong passwords runs before it starts over,
/// in seconds. Also the day over which one address's tries at a name count.
pub const SIGN_IN_FAILURES_FORGOTTEN_SECS: i64 = 24 * 60 * 60;

// Backup limits
//
// Defaults for the `VAULTIME_*` backup settings. They only exist to stop abuse.

/// Largest accepted backup upload in bytes. Also the largest artwork blob.
pub const DEFAULT_MAX_BACKUP_BYTES: i64 = 512 * BYTES_PER_MIB;
/// Storage one account may use for backups and artwork together, in bytes,
/// counted as stored: compressed and encrypted.
pub const DEFAULT_MAX_ACCOUNT_BYTES: i64 = BYTES_PER_GIB;
/// Storage an image counts for at least, in bytes: a block of a common file
/// system, which its file takes however small it is. So the storage of an
/// account also holds how many images, rows and files it keeps.
pub const IMAGE_BLOCK_BYTES: i64 = 4 * 1024;
/// Unfinished uploads allowed per account at the same time.
pub const DEFAULT_MAX_PENDING_BACKUPS_PER_ACCOUNT: i64 = 1;
/// Complete backups kept per account before the oldest are rotated out.
pub const DEFAULT_MAX_COMPLETE_BACKUPS_PER_ACCOUNT: i64 = 30;
/// The most `VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT` takes, about three
/// months of daily backups, so a list of an account's backups has a largest
/// size the app can wait for.
pub const MAX_COMPLETE_BACKUPS_PER_ACCOUNT: i64 = 100;
/// Backups an account holds at most, complete and unfinished: as many as
/// rotation keeps, or the newest of each of its PCs and the newest of all
/// where those are more, and one unfinished backup of each PC. A new backup
/// waits while an account holds as many, so no list of its backups grows
/// past them, also while rotation fails. Same as `CLOUD_LISTED_BACKUPS_MAX`
/// in the desktop core's `constants.rs`.
pub const MAX_LISTED_BACKUPS: i64 =
    if MAX_COMPLETE_BACKUPS_PER_ACCOUNT > MAX_DEVICES_PER_ACCOUNT + 1 {
        MAX_COMPLETE_BACKUPS_PER_ACCOUNT
    } else {
        MAX_DEVICES_PER_ACCOUNT + 1
    } + MAX_DEVICES_PER_ACCOUNT;
/// Shortest time between two backups of a PC, in seconds.
pub const DEFAULT_MIN_BACKUP_INTERVAL_SECS: i64 = 15 * SECS_PER_MINUTE;
/// Age in seconds after which an unfinished upload is removed. Artwork that no
/// backup refers to is kept this long after its upload too, so a PC whose
/// unfinished backup went finds the images it just uploaded when it tries
/// again.
pub const DEFAULT_STALE_PENDING_BACKUP_SECS: i64 = 60 * SECS_PER_MINUTE;

// Artwork blobs

/// Most artwork ids one backup may refer to. A backup names every image of
/// its PC's artwork cache in the one request that creates it, which the app
/// cannot split, so this lies far above the largest library. Same as
/// `CLOUD_BACKUP_IMAGES_MAX` in the desktop core's `constants.rs`.
pub const MAX_BLOB_IDS_PER_BACKUP: usize = 100_000;
/// Ids of the account's images one page of their list holds, as no cap
/// holds how many an account has. A page answers within a few seconds at
/// `LEAST_TRANSFER_BYTES_PER_SEC`. Same as `CLOUD_IMAGE_PAGE_IDS` in the
/// desktop core's `constants.rs`.
pub const BLOB_PAGE_IDS: usize = 1_000;
/// Largest request that creates a backup, in bytes: every artwork id it
/// may name, its label, checksum and metadata at their longest, and the
/// move of its PC's ledger with a handover.
pub const MAX_BACKUP_REQUEST_BYTES: usize = r#"{"label":"","checksum":"","metadata_json":,"blob_ids":[],"ledger_device_id":"","writer_key":"","base_sequence":,"base_hash":"","head_sequence":,"head_hash":"","writer_signature":"","handover_signature":""}"#.len()
    + MAX_BLOB_IDS_PER_BACKUP * (r#""""#.len() + SHA256_HEX_CHARS)
    + (MAX_BLOB_IDS_PER_BACKUP - 1)
    + MAX_DEVICE_FIELD_CHARS * JSON_CHAR_MAX_BYTES
    + SHA256_HEX_CHARS
    + MAX_BACKUP_METADATA_BYTES
    + DEVICE_TAG_HEX_CHARS
    + LEDGER_KEY_HEX_CHARS
    + 2 * (SEQUENCE_MAX_DIGITS + SHA256_HEX_CHARS + LEDGER_SIGNATURE_HEX_CHARS);

// Deadlines of requests
//
// See `requests.rs`.

/// Longest a client that reaches the server directly may take to send a
/// request's head, in seconds, from when its connection is ready for one:
/// once its handshake finished, or once the answer before went out. Twice
/// the 15 s `CLOUD_IDLE_CONNECTION_TIMEOUT` of the desktop core, so the
/// server never closes a connection the app is about to use again, while
/// one that sends nothing or a head byte by byte ends.
pub const HEAD_TIMEOUT_SECS: u64 = 30;
/// The same behind a reverse proxy, counted from when the connection came
/// or the answer before went out, in seconds, longer than proxies keep a
/// connection open for their next
/// request: Caddy 2 minutes, Traefik 90 s, nginx 60 s. A proxy sends a head
/// on only once it came whole.
pub const PROXIED_HEAD_TIMEOUT_SECS: u64 = 5 * 60;
/// The slowest a request's body or an answer may come or go, in bytes per
/// second, below what a phone on a weak mobile network manages. Once its
/// `TRANSFER_GRACE_SECS` passed, each has to have moved at every moment at
/// least what the time since its grace takes at this rate, so one that
/// trickles ends right after its grace while a slow phone still finishes,
/// whatever the size. An upload holds the account's upload lock no longer
/// than its pace allows. Same as `CLOUD_LEAST_TRANSFER_BYTES_PER_SEC` in the
/// desktop core's `constants.rs`, which waits as long as a transfer's size
/// takes at this pace.
pub const LEAST_TRANSFER_BYTES_PER_SEC: u64 = 8 * 1024;
/// Time a request's body or an answer gets before it has to keep up with
/// `LEAST_TRANSFER_BYTES_PER_SEC`, in seconds, twice the 30 s the app waits
/// for a request that moves no backup or image. Same as
/// `CLOUD_TRANSFER_GRACE` in the desktop core's `constants.rs`.
pub const TRANSFER_GRACE_SECS: u64 = 60;
/// Largest move of an account's devices to their tags, in bytes: as many
/// moves as one request takes, each id at its longest.
pub const TAG_MOVES_MAX_BYTES: usize = r#"{"tags":[]}"#.len()
    + MAX_TAG_MOVES_PER_REQUEST
        * (r#"{"device_id":"","tag":""}"#.len()
            + MAX_DEVICE_FIELD_CHARS * JSON_CHAR_MAX_BYTES
            + DEVICE_TAG_HEX_CHARS)
    + (MAX_TAG_MOVES_PER_REQUEST - 1);
/// Largest body of a signed-in request other than an upload, a new backup's
/// and the move of an account of 0.7, in bytes: the move of an account's
/// devices to their tags, the largest, which a test builds with the others.
pub const MAX_REQUEST_BYTES: usize = TAG_MOVES_MAX_BYTES;
/// Largest body of a request of an app of 0.7, in bytes: axum's default of
/// 2 MiB, which a server of 0.7 took. So the move of an account of 0.7
/// carries any password of 0.7, and a route of 0.7 this server dropped says
/// it is gone to every request an app of 0.7 sends.
pub const MAX_OLD_APP_REQUEST_BYTES: usize = 2 * 1024 * 1024;
/// Largest body of a request to a route that takes no session, which
/// anyone may call, in bytes, so the server buffers little for anyone: the
/// largest such request, a phone's join with its sealed request at its
/// longest. A sign-up with every field at its longest takes under 6 KiB.
pub const MAX_PUBLIC_REQUEST_BYTES: usize =
    r#"{"token":"","request":""}"#.len() + LINK_SECRET_HEX_CHARS + MAX_LINK_REQUEST_HEX_CHARS;

// https with a certificate of its own

/// Folder in the data folder that keeps the certificate.
pub const CERTIFICATE_DIR: &str = "certificate";
/// The certificate, as PEM.
pub const CERTIFICATE_FILE: &str = "certificate.pem";
/// Its private key, as PEM, readable by the server alone.
pub const CERTIFICATE_KEY_FILE: &str = "key.pem";
/// The name in the certificate. Players pin it by its fingerprint, so no
/// address needs to be in it.
pub const CERTIFICATE_NAME: &str = "vaultime";
/// Longest a client may take for its TLS handshake.
pub const TLS_HANDSHAKE_TIMEOUT_SECS: u64 = 10;
/// TLS handshakes the server works on at once. Past them each new
/// connection closes the handshake that waited longest of the address with
/// the most in the source with the most (`connections::Connections`), which
/// frees a place among `MAX_OPEN_CONNECTIONS` too, so a flood of connections
/// that never finish their handshake can use up neither memory nor file
/// handles, and one from one address closes its own handshakes first.
pub const MAX_PENDING_TLS_HANDSHAKES: usize = 256;
/// Connections of clients that reach the server directly open at once,
/// with its own certificate or past a proxy not listed in
/// `VAULTIME_TRUSTED_PROXIES`, those in their handshake included, whatever
/// their addresses. Past them a new one closes a connection without a
/// request in flight, which a request is only once its body arrived whole
/// or an upload holds its account's lock (`requests::Work`): one that never
/// carried a signed-in request while there is one, the least recently
/// active of the address with the most such connections in the source with
/// the most, else the least recently active of the device that holds the
/// most such connections (`connections::Connections`). While every
/// connection has a request in flight the server closes the new one, until
/// one of them ends, which the deadlines of each request (`requests.rs`)
/// see to. So no flood uses up memory or file handles, one from one address
/// closes its own connections first, none closes the connections of
/// signed-in devices while others are left, and no request in flight ends
/// for a new connection.
pub const MAX_OPEN_CONNECTIONS: usize = 512;
/// Leading bits of an IPv6 address by which a full table of connections
/// tells one source from another, the block a home connection usually gets,
/// as a home could else spread a flood over the 256 networks of 64 bits in
/// it (`connections::Connections`).
pub const CONNECTION_SOURCE_IPV6_PREFIX_BITS: u8 = FORWARDED_IPV6_PREFIX_BITS;
/// The same for an IPv4 address, the smallest network one is usually
/// handed, so a host that takes addresses of its network counts as one
/// source.
pub const CONNECTION_SOURCE_IPV4_PREFIX_BITS: u8 = 24;
/// Longest a connection to a server with its own certificate may go
/// without a byte either way before the server cuts it, in seconds, as one
/// whose request waits for its answer: the longest wait of a request for
/// its account's upload lock and the longest pause of an upload, so nothing
/// the server still allows is cut.
pub const TLS_IDLE_SECS: u64 = UPLOAD_LOCK_WAIT_SECS + UPLOAD_IDLE_SECS;
/// Wait before taking connections again after the system refused one.
pub const ACCEPT_RETRY_MS: u64 = 1000;
/// How often the log says again a kind of line that clients can cause at
/// will, like one of a connection that ends early, in seconds. Each such
/// interval the listener says how many came since, so no device fills the
/// disk and no count waits for one more.
pub const LOG_REPEAT_INTERVAL_SECS: u64 = 60;

// Largest answers
//
// The app waits for an answer as long as its largest takes at
// `LEAST_TRANSFER_BYTES_PER_SEC` and reads no more, so each is worked out
// from the caps of what it holds, and `answers_fit` in `routes/mod.rs`
// builds it. The desktop core keeps the same values in its `constants.rs`,
// so a later server that raises a cap behind one keeps its answers to older
// apps within it. The answers that list nothing also hold the stored answer
// of a request id. Only the tests read the others, so only they build them.

/// A UUID in its text form, fixed by its format.
pub const UUID_CHARS: usize = 36;
/// Longest time an answer names: the widest chrono reads, with the
/// microseconds PostgreSQL keeps, as in `+262142-12-31T23:59:59.999999Z`.
pub const TIMESTAMP_MAX_CHARS: usize = 30;
/// Most digits of a time in seconds as an access token's claims hold it.
pub const TOKEN_TIME_MAX_DIGITS: usize = usize::MAX.ilog10() as usize + 1;
/// Longest text of a device or a backup the server takes, as JSON.
pub const DEVICE_FIELD_MAX_BYTES: usize = MAX_DEVICE_FIELD_CHARS * JSON_CHAR_MAX_BYTES;

/// Characters of `bytes` in base64url without padding.
pub const fn base64_chars(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}

/// Bytes of a DER value whose contents take `length` bytes: its tag, its
/// length in one byte below 128, else its bytes after one that counts them,
/// and the contents. Same as `der_bytes` in the desktop core's
/// `constants.rs`.
pub const fn der_bytes(length: usize) -> usize {
    let length_bytes = if length < 0x80 {
        1
    } else {
        1 + length.bit_width().div_ceil(u8::BITS) as usize
    };
    1 + length_bytes + length
}

/// Largest device a list names, every field at its longest. A device of
/// 0.7 may still go by an id in the clear.
pub const MAX_DEVICE_BYTES: usize = r#"{"id":"","client_device_id":"","device_name":"","platform":"","app_version":"","sealed_name":"","registered_at":"","last_seen_at":""}"#.len()
    + UUID_CHARS
    + 4 * DEVICE_FIELD_MAX_BYTES
    + MAX_SEALED_NAME_CHARS
    + 2 * TIMESTAMP_MAX_CHARS;
/// An HS256 signature, fixed by its format.
pub const HS256_SIGNATURE_BYTES: usize = 32;
/// Longest access token of a device: the head jsonwebtoken writes, the
/// claims with its account, session and device and two times, and the
/// signature, each in base64url, apart by dots.
pub const ACCESS_TOKEN_MAX_CHARS: usize = base64_chars(r#"{"typ":"JWT","alg":"HS256"}"#.len())
    + ".".len()
    + base64_chars(
        r#"{"sub":"","exp":,"iat":,"sid":"","did":""}"#.len()
            + 3 * UUID_CHARS
            + 2 * TOKEN_TIME_MAX_DIGITS,
    )
    + ".".len()
    + base64_chars(HS256_SIGNATURE_BYTES);
/// Largest session of a device, in bytes: its tokens and their ends, its
/// account by a name of 0.7 at its longest, and the device. Same as
/// `CLOUD_SESSION_MAX_BYTES` in the desktop core's `constants.rs`.
pub const MAX_SESSION_BYTES: usize = r#"{"access_token":"","refresh_token":"","expires_at":"","refresh_expires_at":"","account":{"id":"","username":""},"device":}"#.len()
    + ACCESS_TOKEN_MAX_CHARS
    + base64_chars(REFRESH_TOKEN_BYTES)
    + 2 * TIMESTAMP_MAX_CHARS
    + UUID_CHARS
    + SIGN_IN_NAME_MAX_CHARS * JSON_CHAR_MAX_BYTES
    + MAX_DEVICE_BYTES;
/// Largest answer that lists nothing, in bytes: a phone's claim, with its
/// session and the grant a PC sealed for it. Same as
/// `CLOUD_ANSWER_MAX_BYTES` in the desktop core's `constants.rs`.
pub const MAX_SINGLE_ANSWER_BYTES: usize =
    r#"{"session":,"grant":""}"#.len() + MAX_SESSION_BYTES + MAX_LINK_GRANT_HEX_CHARS;

// Request ids
//
// See `replay.rs`.

/// The request ids this server takes, which the health check and the answer
/// to a challenge name, where 1 is the first: each change a device may send
/// again, with its answer stored for a resend. The app reads it before it
/// changes an account or claims a phone's session, which it sends only to a
/// server that replays them.
pub const REPLAY_VERSION: u32 = 1;
/// Random bytes of a request id, which the app sends as twice as many
/// lowercase hex digits in `Idempotency-Key`.
pub const REQUEST_ID_BYTES: usize = 16;
/// Answers of changes one device keeps stored at a time. A new change past
/// them drops the oldest stored answer of the device, never the claim of a
/// change that still runs, and is refused while all of them run. A claim
/// comes after its request took a place among the device's requests in
/// flight (`limits::places`), so the claims that run stay far below it:
/// only one that a dropped request frees after its places went back, or
/// one a stopped server left until its deadline, comes on top.
pub const REPLAYS_PER_DEVICE: i64 = 64;
const _: () = assert!(
    (MAX_REQUESTS_PER_DEVICE as i64) < REPLAYS_PER_DEVICE,
    "the requests a device has in flight never take every place of its stored answers"
);
/// How long the answer of a change of a signed-in device, or of a move from
/// 0.7, stays stored for a resend, in seconds, so a device that lost the
/// answer learns it also after a night switched off.
pub const REPLAY_DEVICE_KEEP_SECS: i64 = 24 * SECS_PER_HOUR;
/// How long the answer of a sign-up, a registration, a recovered password
/// or a phone's claim stays stored for a resend, in seconds. An app resends
/// within minutes, and a claim's answer outlives its link. A renewal's
/// answer stays instead until the token it handed out is used or runs out
/// (`rotate`), as in a strict family only the resend of a renewal renews
/// the token it replaced, so a device that lost the answer and comes back
/// days later would else find its sign-in ended.
pub const REPLAY_PUBLIC_KEEP_SECS: i64 = 15 * SECS_PER_MINUTE;
/// How long after it ran out the access token a renewal replaces still
/// counts the renewal among its device's places, in seconds: the life of
/// the refresh token issued with it, by the end of which its renewal came,
/// and that of the token the renewal handed out, until which the renewal's
/// answer stays stored, as no renewal with that token works or gets its
/// answer again later. So a resend of a renewal never counts among the
/// requests without a sign-in, which a flood may fill.
pub const REPLACED_TOKEN_GRACE_SECS: i64 = 2 * REFRESH_TOKEN_TTL_DAYS * 24 * SECS_PER_HOUR;
const _: () = assert!(
    REPLAY_PUBLIC_KEEP_SECS > LINK_LIFETIME_SECS,
    "a claim's answer outlives its link"
);
/// Longest a request may run once it claimed its id, in seconds. The server
/// cancels one that runs longer, and a resend then takes its claim over. It
/// is the longest a request may wait for its answer, which a connection to a
/// server with its own certificate may stay silent for, so no request the
/// server allows is cut. Only a server stopped mid request leaves a claim
/// that long.
pub const REPLAY_CLAIM_DEADLINE_SECS: u64 = TLS_IDLE_SECS;
/// How long a resend beside its original, which still runs, is told to wait
/// before it asks again, in seconds.
pub const REPLAY_RETRY_AFTER_SECS: i64 = 1;
/// How often a claim looks again at an id whose row another request removed
/// or took meanwhile, before it answers as for a resend beside its original.
pub const REPLAY_CLAIM_TRIES: usize = 3;
/// The byte in front of a stored answer that says what kind it is.
pub const REPLAY_KIND_BYTES: usize = 1;
/// Largest stored answer, in bytes: its kind, the largest answer that lists
/// nothing, and the seal. A new backup's answer, which may list every image
/// it names, is stored as the backup's id.
pub const REPLAY_ANSWER_MAX_BYTES: usize =
    REPLAY_KIND_BYTES + MAX_SINGLE_ANSWER_BYTES + SEAL_OVERHEAD_BYTES;

#[cfg(test)]
pub use answers::*;

#[cfg(test)]
mod answers {
    use super::*;

    /// Most digits of a size, an age or a sequence an answer names, each a
    /// count from 0 within an `i64`.
    pub const COUNT_MAX_DIGITS: usize = i64::MAX.ilog10() as usize + 1;
    /// A backup's storage key, its account and its id, as `insert_backup`
    /// names it.
    pub const BACKUP_STORAGE_KEY_CHARS: usize = 2 * UUID_CHARS + "/.vaultime.enc".len();
    /// Longest state of a backup: `pending` or `complete`.
    pub const BACKUP_STATUS_MAX_CHARS: usize = "complete".len();

    /// Bytes of a JSON list of `items`, each `item_bytes` long.
    pub const fn json_list_bytes(items: usize, item_bytes: usize) -> usize {
        "[]".len() + items * item_bytes + items.saturating_sub(1)
    }

    /// Largest list of an account's devices, in bytes, as many rows as it
    /// holds at most. Same as `CLOUD_DEVICE_LIST_MAX_BYTES` in the desktop
    /// core's `constants.rs`.
    pub const MAX_DEVICE_LIST_BYTES: usize =
        json_list_bytes(MAX_DEVICE_ROWS_PER_ACCOUNT as usize, MAX_DEVICE_BYTES);
    /// Largest list of the writers of an account's PCs, one for each PC with
    /// keys, in bytes. Same as `CLOUD_WRITER_LIST_MAX_BYTES` in the desktop
    /// core's `constants.rs`.
    pub const MAX_WRITER_LIST_BYTES: usize = json_list_bytes(
        MAX_LEDGER_PCS_PER_ACCOUNT as usize,
        r#"{"ledger_device_id":"","writer_key":"","head_sequence":,"head_hash":"","updated_at":""}"#
            .len()
            + DEVICE_TAG_HEX_CHARS
            + LEDGER_KEY_HEX_CHARS
            + COUNT_MAX_DIGITS
            + SHA256_HEX_CHARS + TIMESTAMP_MAX_CHARS,
    );
    /// Largest list of the keys of an account's PCs, in bytes: as many PCs and
    /// keys as it keeps, each PC by an id of 0.7 at its longest. Same as
    /// `CLOUD_LEDGER_KEY_LIST_MAX_BYTES` in the desktop core's `constants.rs`.
    pub const MAX_LEDGER_KEY_LIST_BYTES: usize = json_list_bytes(
        MAX_LEDGER_PCS_PER_ACCOUNT as usize,
        r#"{"ledger_device_id":"","public_keys":}"#.len()
            + DEVICE_FIELD_MAX_BYTES
            + json_list_bytes(
                MAX_LEDGER_KEYS_PER_PC as usize,
                r#""""#.len() + LEDGER_KEY_HEX_CHARS,
            ),
    );
    /// Largest backup an answer names, every field at its longest. Same as
    /// `CLOUD_BACKUP_RECORD_MAX_BYTES` in the desktop core's `constants.rs`.
    pub const MAX_BACKUP_RECORD_BYTES: usize = r#"{"id":"","label":"","storage_key":"","checksum":"","size_bytes":,"backup_created_at":"","uploaded_at":"","age_secs":,"status":"","client_device_id":"","metadata_json":,"writer_key":"","head_sequence":,"head_hash":""}"#.len()
        + UUID_CHARS
        + 2 * DEVICE_FIELD_MAX_BYTES
        + BACKUP_STORAGE_KEY_CHARS
        + 2 * SHA256_HEX_CHARS
        + 3 * COUNT_MAX_DIGITS
        + 2 * TIMESTAMP_MAX_CHARS
        + BACKUP_STATUS_MAX_CHARS
        + MAX_BACKUP_METADATA_BYTES
        + LEDGER_KEY_HEX_CHARS;
    /// Largest list of an account's backups, in bytes. Same as
    /// `CLOUD_BACKUP_LIST_MAX_BYTES` in the desktop core's `constants.rs`.
    pub const MAX_BACKUP_LIST_BYTES: usize =
        json_list_bytes(MAX_LISTED_BACKUPS as usize, MAX_BACKUP_RECORD_BYTES);
    /// Largest answer to a new backup, in bytes: the backup and every image it
    /// may name, which the account lacks. One that names fewer takes 67 bytes
    /// less for each.
    pub const MAX_CREATED_BACKUP_BYTES: usize = MAX_BACKUP_RECORD_BYTES
        + r#","missing_blob_ids":"#.len()
        + json_list_bytes(MAX_BLOB_IDS_PER_BACKUP, r#""""#.len() + SHA256_HEX_CHARS);
    /// Largest page of the ids of an account's images, in bytes. Same as
    /// `CLOUD_IMAGE_PAGE_MAX_BYTES` in the desktop core's `constants.rs`.
    pub const MAX_BLOB_PAGE_BYTES: usize =
        json_list_bytes(BLOB_PAGE_IDS, r#""""#.len() + SHA256_HEX_CHARS);
}
