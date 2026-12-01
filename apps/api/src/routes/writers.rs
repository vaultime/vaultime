// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The writer of each PC's ledger: the one key that may bring the server's
//! copy of it forward, and the newest entry it brought. A backup names that
//! entry and is signed by that key, so a second install that writes as the
//! same PC, like a copy of its disk, is refused instead of forking the
//! history. The keys that wrote a PC's ledger here are the ones readers
//! trust for it.
//!
//! A backup moves the entry when the server creates it, before its content
//! arrives, so the newest entry may belong to a backup whose upload broke
//! off. Its PC finds that entry in its own ledger and continues from it.

use axum::Json;
use axum::extract::State;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::devices::lock_account;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::constants::{MAX_DEVICE_FIELD_CHARS, MAX_DEVICES_PER_ACCOUNT};
use crate::error::{AppError, AppResult};
use crate::keys::{public_key, verify_signed};
use crate::models::{LedgerMoveRequest, WriterResponse};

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

    fn named(entry: Option<&Self>) -> String {
        entry.map_or_else(
            || "none".to_owned(),
            |entry| format!("{}:{}", entry.sequence, entry.hash),
        )
    }
}

/// Where a backup brought its PC's ledger, as its row keeps it.
pub(super) struct Head {
    pub writer_key: String,
    pub sequence: i64,
    pub hash: String,
}

/// Checks a backup's move of its PC's ledger and makes it, inside the
/// transaction that creates the backup, so both happen or neither.
pub(super) async fn advance(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    request: &LedgerMoveRequest,
    checksum: &str,
) -> AppResult<Head> {
    let pc = request.ledger_device_id.trim();
    if pc.is_empty() || pc.chars().count() > MAX_DEVICE_FIELD_CHARS {
        return Err(AppError::bad_request(
            "ledger_device_id is missing or too long",
        ));
    }
    let writer_key = request.writer_key.trim().to_ascii_lowercase();
    let key = public_key("writer_key", &writer_key)?;
    let head = Entry::of(request.head_sequence, request.head_hash.trim())?;
    let base = match (request.base_sequence, request.base_hash.as_deref()) {
        (None, None) => None,
        (Some(sequence), Some(hash)) => Some(Entry::of(sequence, hash.trim())?),
        _ => {
            return Err(AppError::bad_request(
                "base_sequence and base_hash come together",
            ));
        }
    };
    let message = format!(
        "vaultime backup v1\n{account_id}\n{pc}\n{}\n{}\n{checksum}",
        Entry::named(base.as_ref()),
        Entry::named(Some(&head)),
    );
    verify_signed(
        &key,
        message.as_bytes(),
        &request.writer_signature,
        "the backup is not signed by its writer key",
    )?;

    // One move at a time per account, so the count of PCs below holds.
    lock_account(tx, "writers", account_id).await?;
    let current = sqlx::query_as::<_, (String, i64, String)>(
        "SELECT writer_key, head_sequence, head_hash FROM cloud_writers
         WHERE account_id = $1 AND ledger_device_id = $2",
    )
    .bind(account_id)
    .bind(pc)
    .fetch_optional(&mut **tx)
    .await?;
    match current {
        None => {
            if base.is_some() {
                return Err(moved());
            }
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
            if !known && pcs >= MAX_DEVICES_PER_ACCOUNT {
                return Err(AppError::conflict(format!(
                    "an account can back up up to {MAX_DEVICES_PER_ACCOUNT} PCs"
                )));
            }
        }
        Some((current_key, sequence, hash)) => {
            let current_head = Entry { sequence, hash };
            if current_key != writer_key || base.as_ref() != Some(&current_head) {
                return Err(moved());
            }
            if head.sequence < current_head.sequence
                || (head.sequence == current_head.sequence && head != current_head)
            {
                return Err(AppError::bad_request(
                    "the backup's ledger is behind the entry it continues",
                ));
            }
        }
    }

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
    .bind(&writer_key)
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
    .bind(&writer_key)
    .execute(&mut **tx)
    .await?;
    Ok(Head {
        writer_key,
        sequence: head.sequence,
        hash: head.hash,
    })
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

    use crate::testing::{NewAccount, Server, error_of};

    const PC: &str = "pc-anna";

    fn key(name: &str) -> SigningKey {
        SigningKey::from_bytes(&Sha256::digest(name.as_bytes()).into())
    }

    fn hash(sequence: i64) -> String {
        hex::encode(Sha256::digest(sequence.to_string().as_bytes()))
    }

    fn checksum(content: &[u8]) -> String {
        hex::encode(Sha256::digest(content))
    }

    /// A backup that brings `PC`'s ledger from `base` to `head`, signed by
    /// `writer` over `content`.
    fn backup(
        account_id: Uuid,
        writer: &SigningKey,
        base: Option<i64>,
        head: i64,
        content: &[u8],
    ) -> Value {
        let named = |sequence: Option<i64>| {
            sequence.map_or_else(
                || "none".to_owned(),
                |sequence| format!("{sequence}:{}", hash(sequence)),
            )
        };
        let message = format!(
            "vaultime backup v1\n{account_id}\n{PC}\n{}\n{}\n{}",
            named(base),
            named(Some(head)),
            checksum(content)
        );
        json!({
            "checksum": checksum(content),
            "backup_created_at": "2026-12-02T20:00:00Z",
            "metadata_json": { "source_device_id": PC },
            "ledger_device_id": PC,
            "writer_key": hex::encode(writer.verifying_key().to_bytes()),
            "base_sequence": base,
            "base_hash": base.map(hash),
            "head_sequence": head,
            "head_hash": hash(head),
            "writer_signature": hex::encode(writer.sign(message.as_bytes()).to_bytes()),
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

        /// Backs up content named after `head`, signed by `writer`.
        async fn back_up(
            &self,
            writer: &SigningKey,
            base: Option<i64>,
            head: i64,
        ) -> (StatusCode, Value) {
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
    async fn a_backup_records_the_entry_it_brings_and_the_key_that_wrote_it(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let writer = key("writer");
        let writer_key = hex::encode(writer.verifying_key().to_bytes());

        let (status, created) = pc.back_up(&writer, None, 3).await;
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
    async fn a_pc_continues_from_its_newest_entry_and_a_copy_of_it_is_refused(db: PgPool) {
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
        assert_eq!(pc.back_up(&writer, None, 3).await.0, StatusCode::CREATED);

        // A copy of the PC, same key, writes from where it was copied and is
        // refused, whether it thinks it is first or continues an older entry.
        for base in [None, Some(2)] {
            let (status, answer) = copy.back_up(&writer, base, 4).await;
            assert_eq!(
                (status, error_of(&answer).0),
                (StatusCode::CONFLICT, "writer_moved")
            );
        }
        // Another key needs a handover, and a ledger never steps back.
        assert_eq!(
            pc.back_up(&key("other"), Some(3), 4).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            pc.back_up(&writer, Some(3), 2).await.0,
            StatusCode::BAD_REQUEST
        );

        // A move that never got its content still holds, so the PC finds the
        // entry in its own ledger and continues from it.
        assert_eq!(pc.back_up(&writer, Some(3), 5).await.0, StatusCode::CREATED);
        assert_eq!(
            pc.back_up(&writer, Some(3), 6).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(pc.back_up(&writer, Some(5), 5).await.0, StatusCode::CREATED);
    }

    #[sqlx::test]
    async fn a_backup_is_signed_by_its_writer_over_its_content(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let pc = Device::of(&server, server.sign_up_device(&anna).await.access).await;
        let writer = key("writer");
        let body = || backup(pc.account, &writer, None, 1, b"one");

        let mut forged = body();
        forged["checksum"] = json!(checksum(b"other"));
        assert_eq!(pc.create(forged).await.0, StatusCode::FORBIDDEN);
        let mut stolen = body();
        stolen["writer_key"] = json!(hex::encode(key("other").verifying_key().to_bytes()));
        assert_eq!(pc.create(stolen).await.0, StatusCode::FORBIDDEN);
        let mut elsewhere = body();
        elsewhere["metadata_json"] = json!({ "source_device_id": "pc-other" });
        assert_eq!(pc.create(elsewhere).await.0, StatusCode::BAD_REQUEST);
        let mut half = body();
        half["base_sequence"] = json!(1);
        assert_eq!(pc.create(half).await.0, StatusCode::BAD_REQUEST);

        assert_eq!(pc.get("/v2/writers").await, json!([]));
        assert_eq!(pc.create(body()).await.0, StatusCode::CREATED);
    }
}
