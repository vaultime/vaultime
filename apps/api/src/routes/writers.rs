// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The writer of each PC's ledger: the one key that may bring the server's
//! copy of it forward, and the newest entry it brought. A backup names that
//! entry and is signed by that key, so a second install that writes as the
//! same PC, like a copy of its disk, is refused instead of forking the
//! history. The keys that wrote a PC's ledger here are the ones readers
//! trust for it.
//!
//! A PC's first key, like a key the old one did not hand over, comes with
//! the account's signature: for a PC set up again, or the real PC taking
//! its place back from a copy. So a token alone makes no backups, which
//! would push older ones out. A new key a restore makes starts a chain of
//! its own and takes over once the old key signs a handover from the newest
//! entry.
//!
//! An account keeps the keys of a limited number of PCs, and a PC a limited
//! number of keys. Past the first limit the PC without a backup here whose
//! newest key came first is forgotten with all its keys, and past the second
//! the PC's oldest keys make room, never one that signed a backup kept here
//! or one the request brings, so the account never gets stuck. A device that
//! meets play signed by a forgotten key asks the player before it counts it.
//!
//! A backup moves the entry when the server creates it, before its content
//! arrives, so the newest entry may belong to a backup whose upload broke
//! off. Its PC finds that entry in its own ledger and continues from it.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use ed25519_dalek::VerifyingKey;
use sqlx::{PgExecutor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::backups::{Holds, SOURCE_PC_FIELD, holds, room_for_pc, too_many_pcs};
use super::devices::lock_account;
use super::tags::device_tag;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, signed_by_session};
use crate::constants::{MAX_LEDGER_KEYS_PER_PC, MAX_LEDGER_PCS_PER_ACCOUNT};
use crate::error::{AppError, AppResult};
use crate::keys::{public_key, verify_signed};
use crate::models::{LedgerMoveRequest, MoveWriterRequest, WriterResponse};
use crate::replay::Replay;

/// An entry of a ledger: its sequence in the chain of its key, and its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    sequence: i64,
    hash: String,
}

impl Entry {
    fn of(sequence: i64, hash: &str) -> AppResult<Self> {
        let lower_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        if sequence < 1 || hash.len() != 64 || !hash.bytes().all(lower_hex) {
            return Err(AppError::bad_request(
                "a ledger entry is a sequence from 1 and a SHA-256 hash in lowercase hex",
            ));
        }
        Ok(Self {
            sequence,
            hash: hash.to_owned(),
        })
    }

    fn named(&self) -> String {
        format!("{}:{}", self.sequence, self.hash)
    }
}

/// Where a backup brought its PC's ledger, as its row keeps it.
pub(super) struct Head {
    pub writer_key: String,
    pub sequence: i64,
    pub hash: String,
}

/// A backup's move of its PC's ledger, signed by the key it names.
struct Step<'a> {
    pc: &'a str,
    writer_key: String,
    base: Entry,
    head: Entry,
    handover: Option<&'a str>,
}

impl<'a> Step<'a> {
    fn of(account_id: Uuid, request: &'a LedgerMoveRequest, checksum: &str) -> AppResult<Self> {
        let pc = pc_name(&request.ledger_device_id)?;
        let (writer_key, key) = writer_key(&request.writer_key)?;
        let head = Entry::of(request.head_sequence, request.head_hash.trim())?;
        let (Some(base_sequence), Some(base_hash)) =
            (request.base_sequence, request.base_hash.as_deref())
        else {
            return Err(AppError::bad_request(
                "base_sequence and base_hash name the entry the backup continues",
            ));
        };
        let base = Entry::of(base_sequence, base_hash.trim())?;
        let message = format!(
            "vaultime backup v1\n{account_id}\n{pc}\n{}\n{}\n{checksum}",
            base.named(),
            head.named(),
        );
        verify_signed(
            &key,
            message.as_bytes(),
            &request.writer_signature,
            "the backup is not signed by its writer key",
        )?;
        Ok(Self {
            pc,
            writer_key,
            base,
            head,
            handover: request.handover_signature.as_deref(),
        })
    }

    /// Checks that the step continues from the PC's newest entry, with its
    /// writer key or with a key that one handed over to. Returns whether the
    /// key is new.
    async fn follows<'e>(
        &self,
        executor: impl PgExecutor<'e>,
        account_id: Uuid,
    ) -> AppResult<bool> {
        let current = sqlx::query_as::<_, (String, i64, String)>(
            "SELECT writer_key, head_sequence, head_hash FROM cloud_writers
             WHERE account_id = $1 AND ledger_device_id = $2",
        )
        .bind(account_id)
        .bind(self.pc)
        .fetch_optional(executor)
        .await?;
        let Some((current_key, sequence, hash)) = current else {
            return Err(AppError::writer_moved(
                "the account registers this PC before its first backup",
            ));
        };
        let (base, head) = (&self.base, &self.head);
        if *base != (Entry { sequence, hash }) {
            return Err(moved());
        }
        if current_key == self.writer_key {
            if head.sequence < base.sequence || (head.sequence == base.sequence && head != base) {
                return Err(AppError::bad_request(
                    "the backup's ledger is behind the entry it continues",
                ));
            }
            return Ok(false);
        }
        let Some(handover) = self.handover else {
            return Err(moved());
        };
        let message = format!(
            "vaultime handover v1\n{account_id}\n{}\n{}\n{}",
            self.pc,
            base.named(),
            self.writer_key,
        );
        verify_signed(
            &public_key("writer_key", &current_key)?,
            message.as_bytes(),
            handover,
            "the handover is not signed by the PC's writer key",
        )?;
        Ok(true)
    }
}

/// Checks a backup's move of its PC's ledger before anything changes, so
/// only the PC's writer gets as far as dropping its unfinished upload.
/// `advance` checks it again under the lock.
pub(super) async fn check(
    db: &PgPool,
    account_id: Uuid,
    request: &LedgerMoveRequest,
    checksum: &str,
) -> AppResult<()> {
    let step = Step::of(account_id, request, checksum)?;
    step.follows(db, account_id).await?;
    Ok(())
}

/// Checks a backup's move of its PC's ledger and makes it, inside the
/// transaction that creates the backup, so both happen or neither.
pub(super) async fn advance(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    request: &LedgerMoveRequest,
    checksum: &str,
) -> AppResult<Head> {
    let step = Step::of(account_id, request, checksum)?;
    // One move at a time per account, so the counts of keys hold.
    lock_account(tx, "writers", account_id).await?;
    if step.follows(&mut **tx, account_id).await? {
        make_room_for_keys(tx, account_id, step.pc, &[&step.writer_key]).await?;
    }
    set_writer(tx, account_id, step.pc, &step.writer_key, &step.head).await?;
    Ok(Head {
        writer_key: step.writer_key,
        sequence: step.head.sequence,
        hash: step.head.hash,
    })
}

/// Gives a PC its writer key at a request the account signed: its first, or
/// another one for a PC set up again without its old key or for the real PC
/// taking its place back from a copy. Other devices ask once before they
/// trust a key that replaced another this way. The PC's other keys come
/// along, so a first merge of play they signed asks nothing.
pub async fn move_writer(
    session: DeviceSession,
    State(state): State<AppState>,
    replay: Replay,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let request: MoveWriterRequest = serde_json::from_slice(&body)
        .map_err(|error| AppError::bad_request(format!("the request is not a move: {error}")))?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let pc = pc_name(&request.ledger_device_id)?;
    let (writer_key, _) = writer_key(&request.writer_key)?;
    let head = Entry::of(request.head_sequence, request.head_hash.trim())?;
    let keys = keys_of(&writer_key, &request.other_keys)?;

    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    lock_account(&mut tx, "writers", session.account_id).await?;
    // Keys of a PC with backups from before it had keys, as from 0.7, make
    // it count with them.
    let held = holds(&mut tx, session.account_id, pc).await?;
    let registered = Holds { keys: true, ..held };
    if !room_for_pc(&mut tx, session.account_id, &[held], registered).await? {
        return Err(too_many_pcs());
    }
    make_room_for_pc(&mut tx, session.account_id, pc).await?;
    let wanted: Vec<&str> = keys.iter().map(String::as_str).collect();
    make_room_for_keys(&mut tx, session.account_id, pc, &wanted).await?;
    set_writer(&mut tx, session.account_id, pc, &writer_key, &head).await?;
    sqlx::query(
        "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
         SELECT $1, $2, key FROM UNNEST($3::TEXT[]) AS keys(key)
         ON CONFLICT DO NOTHING",
    )
    .bind(session.account_id)
    .bind(pc)
    .bind(&wanted)
    .execute(&mut *tx)
    .await?;
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The writer key first and the PC's other keys after it, each once and as
/// ledgers write it. They fit a PC's keys together.
fn keys_of(writer_key: &str, other_keys: &[String]) -> AppResult<Vec<String>> {
    let mut keys = vec![writer_key.to_owned()];
    for raw in other_keys {
        let (key, _) = parse_key("other_keys", raw)?;
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if i64::try_from(keys.len()).unwrap_or(i64::MAX) > MAX_LEDGER_KEYS_PER_PC {
        return Err(AppError::bad_request(format!(
            "a PC can register up to {MAX_LEDGER_KEYS_PER_PC} keys"
        )));
    }
    Ok(keys)
}

fn pc_name(raw: &str) -> AppResult<&str> {
    device_tag(raw, "ledger_device_id")
}

/// The key as hex, lowercase as ledgers write it, and parsed.
fn writer_key(raw: &str) -> AppResult<(String, VerifyingKey)> {
    parse_key("writer_key", raw)
}

/// The key of `field` as hex, lowercase as ledgers write it, and parsed.
fn parse_key(field: &str, raw: &str) -> AppResult<(String, VerifyingKey)> {
    let hex_key = raw.trim().to_ascii_lowercase();
    let key = public_key(field, &hex_key)?;
    Ok((hex_key, key))
}

/// Makes `key` the writer of `pc` with `head` as its newest entry, and one of
/// the keys readers trust for it.
async fn set_writer(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    pc: &str,
    writer_key: &str,
    head: &Entry,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO cloud_writers (account_id, ledger_device_id, writer_key, head_sequence, head_hash)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (account_id, ledger_device_id) DO UPDATE
         SET writer_key = EXCLUDED.writer_key,
             head_sequence = EXCLUDED.head_sequence,
             head_hash = EXCLUDED.head_hash,
             updated_at = NOW()",
    )
    .bind(account_id)
    .bind(pc)
    .bind(writer_key)
    .bind(head.sequence)
    .bind(&head.hash)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(account_id)
    .bind(pc)
    .bind(writer_key)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Makes room for a new PC in an account that keeps the keys of as many as
/// it may, by forgetting the PC without a backup here whose newest key came
/// first. Called under the account's writers lock.
async fn make_room_for_pc(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    pc: &str,
) -> AppResult<()> {
    let (known, pcs) = sqlx::query_as::<_, (bool, i64)>(
        "SELECT
             EXISTS(SELECT 1 FROM cloud_ledger_keys
                    WHERE account_id = $1 AND ledger_device_id = $2),
             (SELECT COUNT(DISTINCT ledger_device_id) FROM cloud_ledger_keys
              WHERE account_id = $1)",
    )
    .bind(account_id)
    .bind(pc)
    .fetch_one(&mut **tx)
    .await?;
    if known || pcs < MAX_LEDGER_PCS_PER_ACCOUNT {
        return Ok(());
    }
    let forgotten = sqlx::query_scalar::<_, String>(
        "SELECT keys.ledger_device_id FROM cloud_ledger_keys keys
         WHERE keys.account_id = $1
           AND NOT EXISTS (SELECT 1 FROM cloud_backups backups
                           WHERE backups.account_id = $1
                             AND backups.metadata_json->>$2 = keys.ledger_device_id)
         GROUP BY keys.ledger_device_id
         ORDER BY MAX(keys.first_seen_at), keys.ledger_device_id
         LIMIT 1",
    )
    .bind(account_id)
    .bind(SOURCE_PC_FIELD)
    .fetch_optional(&mut **tx)
    .await?;
    // Only PCs with backups here, which the account's devices cap, are left.
    let Some(forgotten) = forgotten else {
        return Err(AppError::conflict(format!(
            "an account can keep keys of up to {MAX_LEDGER_PCS_PER_ACCOUNT} PCs"
        )));
    };
    sqlx::query(
        "WITH keys AS (
             DELETE FROM cloud_ledger_keys WHERE account_id = $1 AND ledger_device_id = $2
         )
         DELETE FROM cloud_writers WHERE account_id = $1 AND ledger_device_id = $2",
    )
    .bind(account_id)
    .bind(&forgotten)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Makes room for `keys` of a PC that keeps as many as it may, by forgetting
/// its oldest keys but `keys` and those that signed a backup kept here. The
/// writer key they replace may go too. Called under the account's writers
/// lock, also with keys a PC holds already, to bring it back within its cap.
pub(super) async fn make_room_for_keys(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    pc: &str,
    keys: &[&str],
) -> AppResult<()> {
    let (new, kept) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT
             (SELECT COUNT(*) FROM UNNEST($3::TEXT[]) AS wanted(key)
              WHERE NOT EXISTS (SELECT 1 FROM cloud_ledger_keys
                                WHERE account_id = $1 AND ledger_device_id = $2
                                  AND public_key = wanted.key)),
             (SELECT COUNT(*) FROM cloud_ledger_keys
              WHERE account_id = $1 AND ledger_device_id = $2)",
    )
    .bind(account_id)
    .bind(pc)
    .bind(keys)
    .fetch_one(&mut **tx)
    .await?;
    let over = kept + new - MAX_LEDGER_KEYS_PER_PC;
    if over <= 0 {
        return Ok(());
    }
    let forgotten = sqlx::query(
        "DELETE FROM cloud_ledger_keys
         WHERE (account_id, ledger_device_id, public_key) IN (
             SELECT account_id, ledger_device_id, public_key FROM cloud_ledger_keys
             WHERE account_id = $1 AND ledger_device_id = $2
               AND public_key <> ALL($3::TEXT[])
               AND NOT EXISTS (SELECT 1 FROM cloud_backups backups
                               WHERE backups.account_id = $1
                                 AND backups.metadata_json->>$5 = $2
                                 AND backups.writer_key = public_key)
             ORDER BY first_seen_at, public_key
             LIMIT $4)",
    )
    .bind(account_id)
    .bind(pc)
    .bind(keys)
    .bind(over)
    .bind(SOURCE_PC_FIELD)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if i64::try_from(forgotten).unwrap_or(i64::MAX) < over {
        return Err(AppError::conflict(format!(
            "a PC can register up to {MAX_LEDGER_KEYS_PER_PC} keys"
        )));
    }
    Ok(())
}

/// The writer of every PC of the account and the newest entry it brought.
pub async fn list(
    session: DeviceSession,
    State(state): State<AppState>,
) -> AppResult<Json<Vec<WriterResponse>>> {
    let rows = sqlx::query_as::<_, WriterResponse>(
        "SELECT ledger_device_id, writer_key, head_sequence, head_hash, updated_at
         FROM cloud_writers
         WHERE account_id = $1
         ORDER BY ledger_device_id",
    )
    .bind(session.account_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

fn moved() -> AppError {
    AppError::writer_moved(
        "another install writes as this device, or the backup does not continue from the \
         newest entry the server holds",
    )
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::constants::{MAX_LEDGER_KEYS_PER_PC, MAX_LEDGER_PCS_PER_ACCOUNT};
    use crate::testing::{NewAccount, Server, error_of, tag};

    /// The tag of the PC of the tests.
    const PC: &str = "a11524cc1ec687afef408dd9b132d9b212fb044cb718fcf36ec9ab0e9d9fbcfa";

    fn key(name: &str) -> SigningKey {
        SigningKey::from_bytes(&Sha256::digest(name.as_bytes()).into())
    }

    fn hash(sequence: i64) -> String {
        hex::encode(Sha256::digest(sequence.to_string().as_bytes()))
    }

    fn public(key: &SigningKey) -> String {
        hex::encode(key.verifying_key().to_bytes())
    }

    /// `old`'s consent to `new` writing `PC` from the entry `base` on.
    fn handover(account_id: Uuid, old: &SigningKey, base: i64, new: &SigningKey) -> String {
        let message = format!(
            "vaultime handover v1\n{account_id}\n{PC}\n{base}:{}\n{}",
            hash(base),
            public(new)
        );
        hex::encode(old.sign(message.as_bytes()).to_bytes())
    }

    fn checksum(content: &[u8]) -> String {
        hex::encode(Sha256::digest(content))
    }

    /// A backup that brings `PC`'s ledger from `base` to `head`, signed by
    /// `writer` over `content`.
    fn backup(
        account_id: Uuid,
        writer: &SigningKey,
        base: i64,
        head: i64,
        content: &[u8],
    ) -> Value {
        let message = format!(
            "vaultime backup v1\n{account_id}\n{PC}\n{base}:{}\n{head}:{}\n{}",
            hash(base),
            hash(head),
            checksum(content)
        );
        json!({
            "checksum": checksum(content),
            "metadata_json": { "source_device_id": PC },
            "ledger_device_id": PC,
            "writer_key": hex::encode(writer.verifying_key().to_bytes()),
            "base_sequence": base,
            "base_hash": hash(base),
            "head_sequence": head,
            "head_hash": hash(head),
            "writer_signature": hex::encode(writer.sign(message.as_bytes()).to_bytes()),
        })
    }

    /// The account's move of `PC` to `key`, continuing from `head`.
    fn move_to(key: &SigningKey, head: i64) -> Value {
        json!({
            "ledger_device_id": PC, "writer_key": public(key),
            "head_sequence": head, "head_hash": hash(head),
        })
    }

    /// A device of the account that backs up `PC`.
    #[derive(Clone)]
    struct Device<'a> {
        server: &'a Server,
        token: String,
        account: Uuid,
    }

    impl<'a> Device<'a> {
        async fn of(server: &'a Server, token: String) -> Self {
            let account =
                sqlx::query_scalar("SELECT id FROM cloud_accounts WHERE username = 'anna'")
                    .fetch_one(&server.db)
                    .await
                    .unwrap();
            Self {
                server,
                token,
                account,
            }
        }

        async fn create(&self, body: Value) -> (StatusCode, Value) {
            self.server
                .send(Method::POST, "/v2/backups", Some(&self.token), Some(body))
                .await
        }

        /// Registers `PC` with `writer` at `head`, signed by the account.
        async fn register(&self, account: &NewAccount, writer: &SigningKey, head: i64) {
            let (status, answer) = self
                .server
                .change(
                    account,
                    &self.token,
                    Method::POST,
                    "/v2/writers",
                    &move_to(writer, head),
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        }

        /// Backs up content named after `head`, signed by `writer`.
        async fn back_up(&self, writer: &SigningKey, base: i64, head: i64) -> (StatusCode, Value) {
            let content = head.to_string();
            self.create(backup(self.account, writer, base, head, content.as_bytes()))
                .await
        }

        async fn get(&self, path: &str) -> Value {
            let (status, answer) = self
                .server
                .send(Method::GET, path, Some(&self.token), None)
                .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            answer
        }
    }

    #[sqlx::test]
    async fn backup_records_entry_and_writer(db: PgPool) {
        // The ledger entry it brings and the key that wrote it.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let writer = key("writer");
        let writer_key = hex::encode(writer.verifying_key().to_bytes());

        // A token alone makes no PC, the account registers it first.
        let (status, answer) = pc.back_up(&writer, 1, 3).await;
        assert_eq!(
            (status, error_of(&answer).0),
            (StatusCode::CONFLICT, "writer_moved")
        );
        pc.register(&anna, &writer, 1).await;
        let (status, created) = pc.back_up(&writer, 1, 3).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let path = format!("/v2/backups/{}", created["id"].as_str().unwrap());
        let octets = "application/octet-stream";
        let (status, _) = server
            .raw(
                Method::PUT,
                &format!("{path}/content"),
                Some(&pc.token),
                octets,
                b"3".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let listed = pc.get(&path).await;
        assert_eq!(listed["writer_key"], writer_key);
        assert_eq!(listed["head_sequence"], 3);
        assert_eq!(listed["head_hash"], hash(3));
        let writers = pc.get("/v2/writers").await;
        assert_eq!(writers[0]["writer_key"], writer_key);
        assert_eq!(writers[0]["head_sequence"], 3);
        assert_eq!(writers[0]["head_hash"], hash(3));
        let keys = pc.get("/v2/ledger-keys").await;
        assert_eq!(keys[0]["public_keys"], json!([writer_key]));
    }

    #[sqlx::test]
    async fn copy_of_pc_is_refused(db: PgPool) {
        // The PC itself continues from its newest entry.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_pending_backups_per_account = 10;
        });
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let copy = Device {
            token: server.add_device(&anna, "pc-anna-copy").await.access,
            ..pc.clone()
        };
        let writer = key("writer");
        pc.register(&anna, &writer, 1).await;
        assert_eq!(pc.back_up(&writer, 1, 3).await.0, StatusCode::CREATED);

        // A copy of the PC, same key, writes from where it was copied and is
        // refused.
        for base in [1, 2] {
            let (status, answer) = copy.back_up(&writer, base, 4).await;
            assert_eq!(
                (status, error_of(&answer).0),
                (StatusCode::CONFLICT, "writer_moved")
            );
        }
        // Another key needs a handover, and a ledger never steps back.
        assert_eq!(
            pc.back_up(&key("other"), 3, 4).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(pc.back_up(&writer, 3, 2).await.0, StatusCode::BAD_REQUEST);

        // A move that never got its content still holds, so the PC finds the
        // entry in its own ledger and continues from it.
        assert_eq!(pc.back_up(&writer, 3, 5).await.0, StatusCode::CREATED);
        assert_eq!(pc.back_up(&writer, 3, 6).await.0, StatusCode::CONFLICT);
        assert_eq!(pc.back_up(&writer, 5, 5).await.0, StatusCode::CREATED);
    }

    #[sqlx::test]
    async fn only_writer_drops_unfinished_upload(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let phone = Device {
            token: server.add_device(&anna, "phone-anna").await.access,
            ..pc.clone()
        };
        let writer = key("writer");
        pc.register(&anna, &writer, 1).await;
        let (status, unfinished) = pc.back_up(&writer, 1, 3).await;
        assert_eq!(status, StatusCode::CREATED, "{unfinished}");
        let path = format!("/v2/backups/{}", unfinished["id"].as_str().unwrap());

        // A session without the PC's key leaves its upload alone.
        let mut forged = backup(pc.account, &writer, 3, 4, b"4");
        forged["writer_signature"] = json!("00".repeat(64));
        assert_eq!(phone.create(forged).await.0, StatusCode::FORBIDDEN);
        assert_eq!(
            phone.back_up(&key("other"), 3, 4).await.0,
            StatusCode::CONFLICT
        );
        let octets = "application/octet-stream";
        let (status, _) = server
            .raw(
                Method::PUT,
                &format!("{path}/content"),
                Some(&phone.token),
                octets,
                b"junk".to_vec(),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(pc.get(&path).await["status"], "pending");

        // The PC itself starts over without it.
        assert_eq!(pc.back_up(&writer, 3, 4).await.0, StatusCode::CREATED);
        let (status, _) = server.send(Method::GET, &path, Some(&pc.token), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn restored_pc_writes_after_handover(db: PgPool) {
        // With a new key, and a PC at its limit forgets the old one.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_pending_backups_per_account = 10;
        });
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let (old, new) = (key("old"), key("new"));
        pc.register(&anna, &old, 1).await;
        assert_eq!(pc.back_up(&old, 1, 3).await.0, StatusCode::CREATED);

        // The new key starts its own chain, from the old key's newest entry.
        let handed_over = |signer: &SigningKey, base: i64| {
            let mut body = backup(pc.account, &new, 3, 1, b"1");
            body["handover_signature"] = json!(handover(pc.account, signer, base, &new));
            body
        };
        assert_eq!(
            pc.create(handed_over(&key("stranger"), 3)).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            pc.create(handed_over(&old, 2)).await.0,
            StatusCode::FORBIDDEN
        );
        let (status, answer) = pc.create(handed_over(&old, 3)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let writers = pc.get("/v2/writers").await;
        assert_eq!(writers[0]["writer_key"], public(&new));
        assert_eq!(writers[0]["head_sequence"], 1);
        let keys = pc.get("/v2/ledger-keys").await;
        assert_eq!(keys[0]["public_keys"], json!([public(&old), public(&new)]));

        // The old install, should it still run, is refused from then on.
        assert_eq!(pc.back_up(&old, 3, 4).await.0, StatusCode::CONFLICT);
        assert_eq!(pc.back_up(&new, 1, 2).await.0, StatusCode::CREATED);

        // A PC at its limit forgets its oldest key, here the one that hands
        // over, as the upload it signed went with the new one.
        sqlx::query(
            "UPDATE cloud_ledger_keys SET first_seen_at = NOW() + INTERVAL '1 day'
             WHERE public_key = $1",
        )
        .bind(public(&old))
        .execute(&server.db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
             SELECT $1, $2, md5(n::text) || md5(n::text) FROM generate_series(3, $3) AS n",
        )
        .bind(pc.account)
        .bind(PC)
        .bind(MAX_LEDGER_KEYS_PER_PC)
        .execute(&server.db)
        .await
        .unwrap();
        let third = key("third");
        let mut body = backup(pc.account, &third, 2, 1, b"1");
        body["handover_signature"] = json!(handover(pc.account, &new, 2, &third));
        let (status, answer) = pc.create(body).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let keys = pc.get("/v2/ledger-keys").await;
        let keys: Vec<String> = serde_json::from_value(keys[0]["public_keys"].clone()).unwrap();
        assert_eq!(keys.len(), MAX_LEDGER_KEYS_PER_PC as usize);
        assert!(keys.contains(&public(&old)) && keys.contains(&public(&third)));
        assert!(!keys.contains(&public(&new)));
    }

    #[sqlx::test]
    async fn account_moves_pc_between_keys(db: PgPool) {
        // An install set up again without the old key, and the real PC after it.
        let server = Server::with(db, |config| {
            config.min_backup_interval_secs = 0;
            config.max_pending_backups_per_account = 10;
        });
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let again = Device {
            token: server.add_device(&anna, "pc-anna-again").await.access,
            ..pc.clone()
        };
        let (old, new) = (key("old"), key("new"));
        pc.register(&anna, &old, 1).await;
        assert_eq!(pc.back_up(&old, 1, 3).await.0, StatusCode::CREATED);
        let to = move_to;

        // Set up again without the old key, the PC moves only with the
        // account's signature.
        let (status, _) = server
            .send(
                Method::POST,
                "/v2/writers",
                Some(&again.token),
                Some(to(&new, 1)),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer) = server
            .change(
                &anna,
                &again.token,
                Method::POST,
                "/v2/writers",
                &to(&new, 1),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        assert_eq!(pc.back_up(&old, 3, 4).await.0, StatusCode::CONFLICT);
        assert_eq!(again.back_up(&new, 1, 2).await.0, StatusCode::CREATED);

        // The real PC takes its place back, and the other install is refused.
        let (status, _) = server
            .change(&anna, &pc.token, Method::POST, "/v2/writers", &to(&old, 3))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(again.back_up(&new, 2, 3).await.0, StatusCode::CONFLICT);
        assert_eq!(pc.back_up(&old, 3, 4).await.0, StatusCode::CREATED);
        let writers = pc.get("/v2/writers").await;
        assert_eq!(writers[0]["writer_key"], public(&old));
        assert_eq!(writers[0]["head_sequence"], 4);
    }

    #[sqlx::test]
    async fn oldest_keys_make_room(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        // Keys numbered `from` to `to` of `pc_name`, or of a PC each, the
        // lower the number the older.
        let fill = |pc_name: &'static str, from: i64, to: i64| {
            let server = &server;
            let account = pc.account;
            async move {
                sqlx::query(
                    "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key, first_seen_at)
                     SELECT $1, COALESCE($2, encode(sha256(convert_to('pc-' || n, 'UTF8')), 'hex')),
                         md5(n::text) || md5(n::text), NOW() - INTERVAL '1 day' + n * INTERVAL '1 second'
                     FROM generate_series($3::BIGINT, $4::BIGINT) AS n",
                )
                .bind(account)
                .bind((!pc_name.is_empty()).then(|| tag(pc_name)))
                .bind(from)
                .bind(to)
                .execute(&server.db)
                .await
                .unwrap();
            }
        };
        let sql = |query: &'static str, value: String| {
            let server = &server;
            let account = pc.account;
            async move {
                sqlx::query(query)
                    .bind(account)
                    .bind(value)
                    .execute(&server.db)
                    .await
                    .unwrap();
            }
        };
        let register = |body: Value| {
            let (server, anna, token) = (&server, &anna, pc.token.clone());
            async move {
                server
                    .change(anna, &token, Method::POST, "/v2/writers", &body)
                    .await
                    .0
            }
        };
        // The oldest PC has a backup here, so the next oldest makes room,
        // with its writer.
        fill("", 1, MAX_LEDGER_PCS_PER_ACCOUNT).await;
        sql(
            "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, metadata_json)
             VALUES ($1, 'kept', repeat('a', 64), 0, NOW(),
                 jsonb_build_object('source_device_id', $2::TEXT))",
            tag("pc-1"),
        )
        .await;
        sql(
            "INSERT INTO cloud_writers (account_id, ledger_device_id, writer_key, head_sequence, head_hash)
             VALUES ($1, $2, md5('2') || md5('2'), 1, repeat('a', 64))",
            tag("pc-2"),
        )
        .await;
        assert_eq!(
            register(move_to(&key("writer"), 1)).await,
            StatusCode::NO_CONTENT
        );
        let listed = pc.get("/v2/ledger-keys").await;
        let of = |name: &str| {
            listed
                .as_array()
                .unwrap()
                .iter()
                .find(|listed| listed["ledger_device_id"] == name)
                .map(|listed| listed["public_keys"].as_array().unwrap().len())
        };
        assert_eq!(
            listed.as_array().unwrap().len(),
            MAX_LEDGER_PCS_PER_ACCOUNT as usize
        );
        assert_eq!((of(&tag("pc-1")), of(PC)), (Some(1), Some(1)));
        assert_eq!(of(&tag("pc-2")), None);
        let writers = pc.get("/v2/writers").await;
        assert_eq!(writers.as_array().unwrap().len(), 1, "{writers}");

        // A PC at its limit forgets its oldest key but the writer's.
        let known = |key: &SigningKey| {
            json!({
                "ledger_device_id": tag("pc-3"), "writer_key": public(key),
                "head_sequence": 1, "head_hash": hash(1),
            })
        };
        fill("pc-3", 1000, 1000 + MAX_LEDGER_KEYS_PER_PC - 3).await;
        assert_eq!(register(known(&key("last"))).await, StatusCode::NO_CONTENT);
        assert_eq!(
            register(known(&key("one more"))).await,
            StatusCode::NO_CONTENT
        );
        let oldest: String = sqlx::query_scalar("SELECT md5('3') || md5('3')")
            .fetch_one(&server.db)
            .await
            .unwrap();
        let listed = pc.get("/v2/ledger-keys").await;
        let keys: Vec<String> = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["ledger_device_id"] == tag("pc-3"))
            .map(|listed| serde_json::from_value(listed["public_keys"].clone()).unwrap())
            .unwrap();
        assert_eq!(keys.len(), MAX_LEDGER_KEYS_PER_PC as usize);
        assert!(keys.contains(&public(&key("last"))));
        assert!(!keys.contains(&oldest));
    }

    #[sqlx::test]
    async fn kept_backup_keys_stay(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let (old, new, third) = (key("old"), key("new"), key("third"));
        pc.register(&anna, &old, 1).await;
        assert_eq!(pc.back_up(&old, 1, 3).await.0, StatusCode::CREATED);
        let age = |key: String, days: i32| {
            let server = &server;
            async move {
                sqlx::query(
                    "UPDATE cloud_ledger_keys SET first_seen_at = NOW() - make_interval(days => $2)
                     WHERE public_key = $1",
                )
                .bind(key)
                .bind(days)
                .execute(&server.db)
                .await
                .unwrap();
            }
        };
        age(public(&old), 3).await;
        sqlx::query(
            "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key, first_seen_at)
             SELECT $1, $2, md5(n::text) || md5(n::text), NOW() - INTERVAL '1 day' + n * INTERVAL '1 second'
             FROM generate_series(2, $3) AS n",
        )
        .bind(pc.account)
        .bind(PC)
        .bind(MAX_LEDGER_KEYS_PER_PC)
        .execute(&server.db)
        .await
        .unwrap();
        let keys = || async {
            let listed = pc.get("/v2/ledger-keys").await;
            serde_json::from_value::<Vec<String>>(listed[0]["public_keys"].clone()).unwrap()
        };

        // The oldest key signed the backup kept here, so the next makes room.
        pc.register(&anna, &new, 3).await;
        let kept = keys().await;
        assert_eq!(kept.len(), MAX_LEDGER_KEYS_PER_PC as usize);
        assert!(kept.contains(&public(&old)) && kept.contains(&public(&new)));
        let second: String = sqlx::query_scalar("SELECT md5('2') || md5('2')")
            .fetch_one(&server.db)
            .await
            .unwrap();
        assert!(!kept.contains(&second));

        // The writer a key replaces signed nothing kept, so it may go.
        age(public(&new), 4).await;
        pc.register(&anna, &third, 3).await;
        let kept = keys().await;
        assert!(kept.contains(&public(&third)) && kept.contains(&public(&old)));
        assert!(!kept.contains(&public(&new)));
    }

    #[sqlx::test]
    async fn other_keys_come_along(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let (writer, earlier, taken) = (key("writer"), key("earlier"), key("taken"));
        let register = |others: Value| {
            let mut body = move_to(&writer, 1);
            body["other_keys"] = others;
            let (server, anna, token) = (&server, &anna, pc.token.clone());
            async move {
                server
                    .change(anna, &token, Method::POST, "/v2/writers", &body)
                    .await
                    .0
            }
        };
        assert_eq!(
            register(json!(["not a key"])).await,
            StatusCode::BAD_REQUEST
        );
        let too_many: Vec<String> = (0..MAX_LEDGER_KEYS_PER_PC)
            .map(|n| public(&key(&n.to_string())))
            .collect();
        assert_eq!(register(json!(too_many)).await, StatusCode::BAD_REQUEST);
        assert_eq!(pc.get("/v2/ledger-keys").await, json!([]));

        let others = json!([
            public(&earlier).to_uppercase(),
            public(&taken),
            public(&writer)
        ]);
        assert_eq!(register(others).await, StatusCode::NO_CONTENT);
        let listed = pc.get("/v2/ledger-keys").await;
        let mut keys: Vec<String> =
            serde_json::from_value(listed[0]["public_keys"].clone()).unwrap();
        keys.sort();
        let mut expected = vec![public(&writer), public(&earlier), public(&taken)];
        expected.sort();
        assert_eq!(keys, expected);
        assert_eq!(
            pc.get("/v2/writers").await[0]["writer_key"],
            public(&writer)
        );
    }

    #[sqlx::test]
    async fn writer_signs_backup_content(db: PgPool) {
        // A changed checksum, writer key, device or base each fails.
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let writer = key("writer");
        let body = || backup(pc.account, &writer, 1, 1, b"one");

        let mut forged = body();
        forged["checksum"] = json!(checksum(b"other"));
        assert_eq!(pc.create(forged).await.0, StatusCode::FORBIDDEN);
        let mut stolen = body();
        stolen["writer_key"] = json!(hex::encode(key("other").verifying_key().to_bytes()));
        assert_eq!(pc.create(stolen).await.0, StatusCode::FORBIDDEN);
        let mut elsewhere = body();
        elsewhere["metadata_json"] = json!({ "source_device_id": tag("pc-other") });
        assert_eq!(pc.create(elsewhere).await.0, StatusCode::BAD_REQUEST);
        let mut half = body();
        half["base_hash"] = Value::Null;
        assert_eq!(pc.create(half).await.0, StatusCode::BAD_REQUEST);

        assert_eq!(pc.get("/v2/writers").await, json!([]));
        pc.register(&anna, &writer, 1).await;
        assert_eq!(pc.create(body()).await.0, StatusCode::CREATED);
    }
}
