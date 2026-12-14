// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Devices name themselves to the server by a tag their account's key
//! makes of their id, the same on every device of the account and
//! meaningless to the server. Apps before named them by their ids, which
//! for installs from before the device id file are their host names, so a
//! device moves what the server filed under the ids it knows to their tags,
//! at a request the account signs. The server cannot make tags itself. It
//! takes a device only by its tag, so an app that still sends ids fails
//! with a message to update it.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::backups::{Holds, SOURCE_PC_FIELD, holds, metadata_fits, room_for_pc};
use super::devices::lock_account;
use super::writers::make_room_for_keys;
use crate::AppState;
use crate::auth::DeviceSession;
use crate::challenges::{Lock, signed_by_session};
use crate::constants::{DEVICE_TAG_HEX_CHARS, MAX_DEVICE_FIELD_CHARS, MAX_TAG_MOVES_PER_REQUEST};
use crate::error::{AppError, AppResult};
use crate::replay::Replay;

/// Whether `text` has the form of a tag: an HMAC-SHA256 in lowercase hex.
pub(super) fn is_tag(text: &str) -> bool {
    text.len() == DEVICE_TAG_HEX_CHARS
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `raw` as a device's tag, or a refusal of an id that names `field`, as
/// an older app sends it.
pub(super) fn device_tag<'a>(raw: &'a str, field: &str) -> AppResult<&'a str> {
    let tag = raw.trim();
    if is_tag(tag) {
        Ok(tag)
    } else {
        Err(AppError::bad_request(format!(
            "{field} is not a tag. Update Vaultime: this server takes devices only by the \
             tags newer versions make of their ids"
        )))
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct MovesRequest {
    tags: Vec<MoveRequest>,
}

#[derive(Debug, Deserialize)]
struct MoveRequest {
    device_id: String,
    tag: String,
}

/// A device id in the clear and the tag its rows move to.
struct Move {
    device_id: String,
    tag: String,
}

impl Move {
    fn of(request: &MoveRequest) -> AppResult<Self> {
        let device_id = request.device_id.trim();
        if device_id.is_empty() || device_id.chars().count() > MAX_DEVICE_FIELD_CHARS {
            return Err(AppError::bad_request("device_id is missing or too long"));
        }
        if is_tag(device_id) {
            return Err(AppError::bad_request("device_id is a tag already"));
        }
        let tag = device_tag(&request.tag, "tag")?;
        Ok(Self {
            device_id: device_id.to_owned(),
            tag: tag.to_owned(),
        })
    }
}

fn checked(body: &[u8]) -> AppResult<Vec<Move>> {
    let request: MovesRequest = serde_json::from_slice(body)
        .map_err(|error| AppError::bad_request(format!("the request lists no tags: {error}")))?;
    if request.tags.is_empty() || request.tags.len() > MAX_TAG_MOVES_PER_REQUEST {
        return Err(AppError::bad_request(format!(
            "a request moves 1 to {MAX_TAG_MOVES_PER_REQUEST} ids"
        )));
    }
    let moves = request
        .tags
        .iter()
        .map(Move::of)
        .collect::<AppResult<Vec<_>>>()?;
    let mut ids: Vec<&str> = moves.iter().map(|each| each.device_id.as_str()).collect();
    let mut tags: Vec<&str> = moves.iter().map(|each| each.tag.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    tags.sort_unstable();
    tags.dedup();
    if ids.len() != moves.len() || tags.len() != moves.len() {
        return Err(AppError::bad_request("each id and each tag comes once"));
    }
    Ok(moves)
}

/// Moves the devices, ledger keys, writers and backups the account filed
/// under each id to its tag, at a request the account signed. Rows the tag
/// holds already stay, as newer apps wrote them. The keys and backups of an
/// id that would make one PC more count with backups than the account
/// keeps stay under the id, where every app reads them as before, and move
/// once there is room, as a new PC's first backup waits for it, so no
/// device stops backing up for the rows of another.
pub async fn move_to_tags(
    session: DeviceSession,
    State(state): State<AppState>,
    replay: Replay,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<StatusCode> {
    let moves = checked(&body)?;
    let signed = signed_by_session(&state.db, &session, &headers, (&method, &uri), &body).await?;
    let account_id = session.account_id;
    let mut tx = state.db.begin().await?;
    signed.hold(&mut tx, Lock::Share).await?;
    // In the order a registration and a backup take them.
    lock_account(&mut tx, "devices", account_id).await?;
    lock_account(&mut tx, "writers", account_id).await?;
    for each in &moves {
        let id = holds(&mut tx, account_id, &each.device_id).await?;
        let tag = holds(&mut tx, account_id, &each.tag).await?;
        let joined = Holds {
            keys: id.keys || tag.keys,
            backups: id.backups || tag.backups,
        };
        if room_for_pc(&mut tx, account_id, &[id, tag], joined).await? {
            move_ledger(&mut tx, account_id, each).await?;
            move_backups(&mut tx, account_id, each).await?;
            keys_within_cap(&mut tx, account_id, &each.tag).await?;
        }
        move_device(&mut tx, account_id, session.device_id, each).await?;
    }
    replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Moves the PC's keys, those the tag lacks, and its writer, unless the
/// tag has one, which is newer.
async fn move_ledger(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    each: &Move,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE cloud_ledger_keys k SET ledger_device_id = $3
         WHERE k.account_id = $1 AND k.ledger_device_id = $2
           AND NOT EXISTS (
               SELECT 1 FROM cloud_ledger_keys t
               WHERE t.account_id = $1 AND t.ledger_device_id = $3
                 AND t.public_key = k.public_key
           )",
    )
    .bind(account_id)
    .bind(&each.device_id)
    .bind(&each.tag)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE cloud_writers SET ledger_device_id = $3
         WHERE account_id = $1 AND ledger_device_id = $2
           AND NOT EXISTS (
               SELECT 1 FROM cloud_writers WHERE account_id = $1 AND ledger_device_id = $3
           )",
    )
    .bind(account_id)
    .bind(&each.device_id)
    .bind(&each.tag)
    .execute(&mut **tx)
    .await?;
    for table in ["cloud_ledger_keys", "cloud_writers"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE account_id = $1 AND ledger_device_id = $2"
        )))
        .bind(account_id)
        .bind(&each.device_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Keeps the keys of the PC `tag` names within its cap once an id's keys
/// joined the tag's, as a registration does: its oldest keys go, never its
/// writer's or one that signed a backup kept here, whose rows moved first.
async fn keys_within_cap(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    tag: &str,
) -> AppResult<()> {
    let writer = sqlx::query_scalar::<_, String>(
        "SELECT writer_key FROM cloud_writers WHERE account_id = $1 AND ledger_device_id = $2",
    )
    .bind(account_id)
    .bind(tag)
    .fetch_optional(&mut **tx)
    .await?;
    let kept: Vec<&str> = writer.iter().map(String::as_str).collect();
    make_room_for_keys(tx, account_id, tag, &kept).await
}

/// Names the tag in the backups of the id. A tag may be longer than the id,
/// so metadata the move takes past its cap keeps only the PC, as migration
/// 0030 holds the rows of 0.7.
async fn move_backups(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    each: &Move,
) -> AppResult<()> {
    let moved = sqlx::query_as::<_, (Uuid, Value)>(
        "UPDATE cloud_backups
         SET metadata_json = jsonb_set(metadata_json, ARRAY[$4], to_jsonb($3::TEXT))
         WHERE account_id = $1 AND metadata_json->>$4 = $2
         RETURNING id, metadata_json",
    )
    .bind(account_id)
    .bind(&each.device_id)
    .bind(&each.tag)
    .bind(SOURCE_PC_FIELD)
    .fetch_all(&mut **tx)
    .await?;
    let past: Vec<Uuid> = moved
        .into_iter()
        .filter(|(_, metadata)| !metadata_fits(metadata))
        .map(|(id, _)| id)
        .collect();
    if !past.is_empty() {
        sqlx::query(
            "UPDATE cloud_backups SET metadata_json = jsonb_build_object($2::TEXT, $3::TEXT)
             WHERE id = ANY($1)",
        )
        .bind(&past)
        .bind(SOURCE_PC_FIELD)
        .bind(&each.tag)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Moves the device row of the id to the tag. Where the tag has a row too,
/// both are one device, as two installs with one id share a row, so one
/// takes what refers to the other, which goes: the row of the session that
/// asks, so it keeps its id, else the tag's.
async fn move_device(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    asking: Uuid,
    each: &Move,
) -> AppResult<()> {
    let row = |client_device_id: &str| {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM cloud_devices WHERE account_id = $1 AND client_device_id = $2",
        )
        .bind(account_id)
        .bind(client_device_id.to_owned())
    };
    let Some(clear) = row(&each.device_id).fetch_optional(&mut **tx).await? else {
        return Ok(());
    };
    let kept = match row(&each.tag).fetch_optional(&mut **tx).await? {
        Some(tagged) => {
            let (kept, gone) = if clear == asking {
                (clear, tagged)
            } else {
                (tagged, clear)
            };
            for table in ["cloud_backups", "cloud_refresh_tokens", "cloud_links"] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE {table} SET device_id = $1 WHERE device_id = $2"
                )))
                .bind(kept)
                .bind(gone)
                .execute(&mut **tx)
                .await?;
            }
            sqlx::query("DELETE FROM cloud_devices WHERE id = $1")
                .bind(gone)
                .execute(&mut **tx)
                .await?;
            kept
        }
        None => clear,
    };
    sqlx::query("UPDATE cloud_devices SET client_device_id = $1 WHERE id = $2")
        .bind(&each.tag)
        .bind(kept)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_is_lowercase_hex() {
        assert!(is_tag(&"0a".repeat(32)));
        assert!(!is_tag(&"0A".repeat(32)));
        assert!(!is_tag(&"0a".repeat(31)));
        assert!(!is_tag("desk"));
        assert!(!is_tag(&format!("{}g", "0".repeat(63))));
    }

    #[test]
    fn ids_and_tags_unique() {
        let tag = |n: u8| format!("{n:02x}").repeat(32);
        let body = |moves: &[(&str, String)]| {
            let tags: Vec<_> = moves
                .iter()
                .map(|(id, tag)| serde_json::json!({ "device_id": id, "tag": tag }))
                .collect();
            serde_json::json!({ "tags": tags }).to_string()
        };
        assert!(checked(body(&[("desk", tag(1)), ("deck", tag(2))]).as_bytes()).is_ok());
        assert!(checked(body(&[("desk", tag(1)), ("desk", tag(2))]).as_bytes()).is_err());
        assert!(checked(body(&[("desk", tag(1)), ("deck", tag(1))]).as_bytes()).is_err());
        assert!(checked(body(&[(&tag(3), tag(1))]).as_bytes()).is_err());
        assert!(checked(body(&[("desk", "desk".into())]).as_bytes()).is_err());
        assert!(checked(body(&[]).as_bytes()).is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};
    use sqlx::PgPool;

    use crate::constants::{
        MAX_BACKUP_METADATA_BYTES, MAX_DEVICES_PER_ACCOUNT, MAX_LEDGER_KEYS_PER_PC,
    };
    use crate::testing::{NewAccount, Server, error_of, tag as tag_of};

    fn tag(n: u8) -> String {
        format!("{n:02x}").repeat(32)
    }

    fn moves(pairs: &[(&str, String)]) -> Value {
        let tags: Vec<_> = pairs
            .iter()
            .map(|(id, tag)| json!({ "device_id": id, "tag": tag }))
            .collect();
        json!({ "tags": tags })
    }

    /// Files what the server holds under the tag of `name` under `name`, as
    /// an app from before tags left it.
    async fn in_the_clear(server: &Server, name: &str) {
        for sql in [
            "UPDATE cloud_ledger_keys SET ledger_device_id = $2 WHERE ledger_device_id = $1",
            "UPDATE cloud_writers SET ledger_device_id = $2 WHERE ledger_device_id = $1",
            "UPDATE cloud_devices SET client_device_id = $2 WHERE client_device_id = $1",
            "UPDATE cloud_backups
             SET metadata_json = jsonb_set(metadata_json, '{source_device_id}', to_jsonb($2::TEXT))
             WHERE metadata_json->>'source_device_id' = $1",
        ] {
            sqlx::query(sql)
                .bind(tag_of(name))
                .bind(name)
                .execute(&server.db)
                .await
                .unwrap();
        }
    }

    async fn get(server: &Server, token: &str, path: &str) -> Value {
        let (status, answer) = server.send(Method::GET, path, Some(token), None).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    #[sqlx::test]
    async fn clear_id_asks_to_update(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let device = json!({
            "client_device_id": "KIMS-PC", "device_name": "Vaultime Windows Desktop",
            "platform": "windows", "app_version": "0.8.0",
        });
        let (status, answer) = server.register_device(&anna, &device).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error_of(&answer).1.contains("Update Vaultime"), "{answer}");
        let mut pc = server.pc(&anna, "kims-pc").await;
        pc.names_itself("KIMS-PC");
        let (status, answer) = server
            .change(
                &anna,
                &desk,
                Method::POST,
                "/v2/writers",
                &pc.registration(),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error_of(&answer).1.contains("Update Vaultime"), "{answer}");
    }

    #[sqlx::test]
    async fn rows_move_to_tag(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        let mut pc = server.pc(&anna, "kims-pc").await;
        let backup = server.back_up(&anna, &desk, &mut pc, b"one").await;
        let mut other = server.pc(&anna, "deck").await;
        server.back_up(&anna, &desk, &mut other, b"two").await;
        in_the_clear(&server, "kims-pc").await;
        in_the_clear(&server, "pc-anna").await;

        // A token alone moves nothing.
        let body = moves(&[("kims-pc", tag(1)), ("pc-anna", tag(2))]);
        let (status, _) = server
            .send(Method::POST, "/v2/tags", Some(&desk), Some(body.clone()))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let writers = get(&server, &desk, "/v2/writers").await;
        let named: Vec<&str> = writers
            .as_array()
            .unwrap()
            .iter()
            .map(|writer| writer["ledger_device_id"].as_str().unwrap())
            .collect();
        let deck = tag_of("deck");
        let mut expected = [tag(1), deck];
        expected.sort();
        assert_eq!(named, expected);
        let keys = get(&server, &desk, "/v2/ledger-keys").await;
        let moved = keys
            .as_array()
            .unwrap()
            .iter()
            .find(|pc| pc["ledger_device_id"] == tag(1))
            .unwrap();
        assert_eq!(moved["public_keys"], json!([pc.writer_key()]));
        let listed = get(&server, &desk, &format!("/v2/backups/{backup}")).await;
        assert_eq!(listed["metadata_json"]["source_device_id"], tag(1));
        let devices = get(&server, &desk, "/v2/devices").await;
        assert_eq!(devices[0]["client_device_id"], tag(2));
        // The PC goes on writing as its tag.
        pc.names_itself(&tag(1));
        let (status, _) = server.create_backup(&desk, &mut pc, b"three", &[]).await;
        assert_eq!(status, StatusCode::CREATED);
    }

    #[sqlx::test]
    async fn rows_a_tag_holds_stay(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let anna = NewAccount::new("anna");
        let first = server.sign_up_device(&anna).await;
        let mut clear = server.pc(&anna, "pc-anna").await;
        server
            .back_up(&anna, &first.access, &mut clear, b"old")
            .await;
        in_the_clear(&server, "pc-anna").await;
        // The same PC signed in again as its tag, and registered its key anew.
        let again = server.add_device(&anna, "pc-anna").await.access;
        let mut tagged = server.pc(&anna, "pc-anna set up again").await;
        tagged.names_itself(&tag_of("pc-anna"));
        server.register_pc(&anna, &again, &mut tagged).await;

        let body = moves(&[("pc-anna", tag_of("pc-anna"))]);
        let (status, answer) = server
            .change(&anna, &again, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let writers = get(&server, &again, "/v2/writers").await;
        assert_eq!(writers.as_array().unwrap().len(), 1);
        assert_eq!(writers[0]["writer_key"], tagged.writer_key());
        let keys = get(&server, &again, "/v2/ledger-keys").await;
        let mut held: Vec<String> = serde_json::from_value(keys[0]["public_keys"].clone()).unwrap();
        held.sort();
        let mut both = vec![clear.writer_key(), tagged.writer_key()];
        both.sort();
        assert_eq!(held, both);
        // One device row stays, the asking session's, and the other's
        // session goes on with it.
        let devices = get(&server, &again, "/v2/devices").await;
        assert_eq!(devices.as_array().unwrap().len(), 1);
        assert_eq!(devices[0]["client_device_id"], tag_of("pc-anna"));
        let body = json!({ "refresh_token": first.refresh });
        let (status, answer) = server
            .send(Method::POST, "/v2/auth/refresh", None, Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[sqlx::test]
    async fn moved_keys_keep_cap(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let anna = NewAccount::new("anna");
        let first = server.sign_up_device(&anna).await.access;
        let mut clear = server.pc(&anna, "pc-anna").await;
        server.back_up(&anna, &first, &mut clear, b"old").await;
        in_the_clear(&server, "pc-anna").await;
        let again = server.add_device(&anna, "pc-anna").await.access;
        let mut tagged = server.pc(&anna, "pc-anna set up again").await;
        tagged.names_itself(&tag_of("pc-anna"));
        server.register_pc(&anna, &again, &mut tagged).await;
        // Keys of earlier installs on both sides, older than the two above,
        // which together pass the cap by the two keys above.
        let on_tag = 30;
        for (pc, count) in [
            ("pc-anna".to_owned(), MAX_LEDGER_KEYS_PER_PC - on_tag),
            (tag_of("pc-anna"), on_tag),
        ] {
            sqlx::query(
                "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key, first_seen_at)
                 SELECT a.id, $1, encode(sha256(convert_to($1 || n, 'UTF8')), 'hex'),
                     NOW() - n * INTERVAL '1 day'
                 FROM cloud_accounts a, generate_series(1, $2) AS n",
            )
            .bind(&pc)
            .bind(count)
            .execute(&server.db)
            .await
            .unwrap();
        }

        let body = moves(&[("pc-anna", tag_of("pc-anna"))]);
        let (status, answer) = server
            .change(&anna, &again, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let keys = get(&server, &again, "/v2/ledger-keys").await;
        let held: Vec<String> = serde_json::from_value(keys[0]["public_keys"].clone()).unwrap();
        assert_eq!(held.len(), usize::try_from(MAX_LEDGER_KEYS_PER_PC).unwrap());
        // The writer and the key of the backup kept here stay.
        assert!(held.contains(&tagged.writer_key()));
        assert!(held.contains(&clear.writer_key()));
    }

    #[sqlx::test]
    async fn moved_metadata_keeps_cap(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        // Backups of 0.7 by an id in the clear, one with metadata at its cap,
        // which the longer tag takes past it.
        let named =
            |summary: usize| json!({ "source_device_id": "d", "summary": "a".repeat(summary) });
        let room = MAX_BACKUP_METADATA_BYTES - serde_json::to_vec(&named(0)).unwrap().len();
        let mut ids = Vec::new();
        for (n, metadata) in [named(room), named(1)].iter().enumerate() {
            let id: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                     backup_created_at, status, metadata_json)
                 SELECT a.id, a.id::text || '/' || $2::TEXT || '.vaultime.enc', repeat('a', 64),
                     0, NOW(), 'complete', $1
                 FROM cloud_accounts a
                 RETURNING id",
            )
            .bind(metadata)
            .bind(n.to_string())
            .fetch_one(&server.db)
            .await
            .unwrap();
            ids.push(id);
        }

        let body = moves(&[("d", tag(1))]);
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

        let path = |id: &uuid::Uuid| format!("/v2/backups/{id}");
        assert_eq!(
            get(&server, &desk, &path(&ids[0])).await["metadata_json"],
            json!({ "source_device_id": tag(1) })
        );
        assert_eq!(
            get(&server, &desk, &path(&ids[1])).await["metadata_json"],
            json!({ "source_device_id": tag(1), "summary": "a" })
        );
    }

    /// Gives the account backups of as many PCs with keys as it keeps, the
    /// PCs `pc-1` on, by SQL, as their requests would only take time.
    async fn full_of_pcs(server: &Server) {
        sqlx::query(
            "WITH pcs AS (
                 SELECT a.id AS account_id, encode(sha256(convert_to('pc-' || n, 'UTF8')), 'hex') AS pc
                 FROM cloud_accounts a, generate_series(1, $1) AS n
             ), keys AS (
                 INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
                 SELECT account_id, pc, repeat('a', 64) FROM pcs
             )
             INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, metadata_json)
             SELECT account_id, account_id::text || '/' || pc || '.vaultime.enc', repeat('a', 64),
                 0, NOW(), jsonb_build_object('source_device_id', pc)
             FROM pcs",
        )
        .bind(MAX_DEVICES_PER_ACCOUNT)
        .execute(&server.db)
        .await
        .unwrap();
    }

    /// Adds a backup that names `pc`, as an app of 0.7 left one, and returns
    /// its id.
    async fn backup_of(server: &Server, pc: &str) -> uuid::Uuid {
        sqlx::query_scalar(
            "INSERT INTO cloud_backups (account_id, storage_key, checksum, size_bytes,
                 backup_created_at, metadata_json)
             SELECT a.id, a.id::text || '/' || md5($1) || '.vaultime.enc', repeat('a', 64), 0,
                 NOW(), jsonb_build_object('source_device_id', $1::TEXT)
             FROM cloud_accounts a
             RETURNING id",
        )
        .bind(pc)
        .fetch_one(&server.db)
        .await
        .unwrap()
    }

    /// Lets the first PC of `full_of_pcs` go, as when its backups are deleted.
    async fn one_pc_goes(server: &Server) {
        sqlx::query(
            "DELETE FROM cloud_backups
             WHERE metadata_json->>'source_device_id' = encode(sha256(convert_to('pc-1', 'UTF8')), 'hex')",
        )
        .execute(&server.db)
        .await
        .unwrap();
    }

    #[sqlx::test]
    async fn moves_wait_for_room(db: PgPool) {
        let server = Server::with(db, |config| config.min_backup_interval_secs = 0);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        full_of_pcs(&server).await;
        // A backup of 0.7 by an id without keys, whose PC registered its key
        // as its tag since.
        let old = backup_of(&server, "old-pc").await;
        let mut pc = server.pc(&anna, "old-pc").await;
        server.register_pc(&anna, &desk, &mut pc).await;
        let source = async |id| {
            let path = format!("/v2/backups/{id}");
            get(&server, &desk, &path).await["metadata_json"]["source_device_id"].clone()
        };

        // The move would make one PC more count with backups, so the backup
        // stays by its id and the PC waits as a new one does.
        let body = moves(&[("old-pc", tag_of("old-pc"))]);
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        assert_eq!(source(old).await, "old-pc");
        let (status, answer) = server.create_backup(&desk, &mut pc, b"new", &[]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert!(error_of(&answer).1.contains("no longer uses"), "{answer}");

        one_pc_goes(&server).await;
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        assert_eq!(source(old).await, tag_of("old-pc"));
        let (status, answer) = server.create_backup(&desk, &mut pc, b"new", &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    #[sqlx::test]
    async fn late_keys_wait_for_room(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        full_of_pcs(&server).await;
        // Backups that came to a PC's tag before it had keys, as from 0.7.
        backup_of(&server, &tag_of("late-pc")).await;
        let pc = server.pc(&anna, "late-pc").await;

        let (status, answer) = server
            .change(
                &anna,
                &desk,
                Method::POST,
                "/v2/writers",
                &pc.registration(),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert!(error_of(&answer).1.contains("no longer uses"), "{answer}");
        one_pc_goes(&server).await;
        let (status, answer) = server
            .change(
                &anna,
                &desk,
                Method::POST,
                "/v2/writers",
                &pc.registration(),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    }

    #[sqlx::test]
    async fn moved_keys_wait_for_room(db: PgPool) {
        let server = Server::new(db);
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await.access;
        full_of_pcs(&server).await;
        // Keys of 0.7 by an id without backups, and backups under its tag
        // without keys.
        let clear = server.pc(&anna, "mixed-pc").await;
        sqlx::query(
            "INSERT INTO cloud_ledger_keys (account_id, ledger_device_id, public_key)
             SELECT id, 'mixed-pc', $1 FROM cloud_accounts",
        )
        .bind(clear.writer_key())
        .execute(&server.db)
        .await
        .unwrap();
        backup_of(&server, &tag_of("mixed-pc")).await;

        let body = moves(&[("mixed-pc", tag_of("mixed-pc"))]);
        let (status, answer) = server
            .change(&anna, &desk, Method::POST, "/v2/tags", &body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        let keys = get(&server, &desk, "/v2/ledger-keys").await;
        let named: Vec<&str> = keys
            .as_array()
            .unwrap()
            .iter()
            .map(|pc| pc["ledger_device_id"].as_str().unwrap())
            .collect();
        assert!(named.contains(&"mixed-pc"), "{keys}");
        assert!(!named.contains(&tag_of("mixed-pc").as_str()), "{keys}");
    }
}
