// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Request ids and their stored answers. An app sends a change it may have
//! to send again, as after a lost answer, with an id in `Idempotency-Key`,
//! and every resend of that change with the same id. The server claims the
//! id before the change touches anything, so a resend beside its original
//! never spends the original's challenge, counts its password again or
//! drops what it made, and is told to ask again in a moment. The change
//! stores its answer in its own transaction, so an answer is stored exactly
//! when the change happened, and a resend gets that answer. A refusal or a
//! rollback frees the claim, on a task of its own, so the answer waits for
//! no database and a resend runs anew, or, in the moment before the claim
//! went, is asked to try again. A server stopped mid request leaves the
//! claim to its deadline, after which a resend takes it over. The same id
//! with another request is refused, as only a bug sends that.
//!
//! An id is claimed in a scope: the device of a signed-in change, or the
//! account of a move from 0.7, read from its token's signature before the
//! session is looked up, so a change that ends its own session, as a
//! deletion of the account, still answers its resend, as no foreign key
//! takes its row along. The deletion drops the other answers of the
//! account's devices, sessions and links itself (`forget_account`), and the
//! removal of a device those of its renewals (`forget_device_renewals`),
//! while those of devices removed before stay their day. A renewal is
//! claimed under its family of refresh tokens, a phone's claim of its
//! session under its link, and a sign-up, a registration or a recovered
//! password under its route. The answer is sealed under a key that comes
//! from the id, which the table holds only as a hash, so a copy of the
//! database holds no token that works. No log line names an id or its hash.
//! Requests without an id run as before.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Request, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use chrono::{DateTime, Utc};
use hkdf::Hkdf;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use tokio::time::Instant;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{
    device_of_late_token, device_of_token, family_to_renew, old_account_of_token, random_bytes,
};
use crate::constants::{
    REPLAY_ANSWER_MAX_BYTES, REPLAY_CLAIM_DEADLINE_SECS, REPLAY_CLAIM_TRIES,
    REPLAY_DEVICE_KEEP_SECS, REPLAY_PUBLIC_KEEP_SECS, REPLAYS_PER_DEVICE, REQUEST_ID_BYTES,
    SEAL_OVERHEAD_BYTES,
};
use crate::error::{AppError, AppResult};
use crate::limits::client_key;
use crate::models::{ClaimLinkRequest, RefreshRequest};
use crate::requests::Work;
use crate::routes::link_id;

/// The header that carries a request's id.
pub const ID_HEADER: HeaderName = HeaderName::from_static("idempotency-key");
/// The header of an answer that a resend got from the stored one.
pub const REPLAYED_HEADER: HeaderName = HeaderName::from_static("idempotent-replayed");
/// What the key of a stored answer is derived for.
const SEAL_INFO: &[u8] = b"vaultime replay answer v1";
/// The nonce of XChaCha20-Poly1305, fixed by its format.
const NONCE_BYTES: usize = 24;
/// The kind of a stored answer that holds the route's status and body.
const KIND_BODY: u8 = 0;
/// The kind of a stored answer that holds the id of a new backup, whose
/// answer a resend reads anew.
const KIND_BACKUP: u8 = 1;

/// What a request's id is claimed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The device of a signed-in change. A stored answer of a status
    /// alone, as a change of the account's keys keeps, holds no secret, so
    /// a resend gets it also once its token ran out, as the session may
    /// have ended meanwhile.
    Device,
    /// The device of a change that ends its session, the deletion of the
    /// account or the removal of a device. Its stored answer holds no
    /// secret, so a resend gets it also once its token ran out.
    Ending,
    /// The account of a session of 0.7, which its move to 0.8 ends, as an
    /// account of 0.7 has no device yet.
    OldAccount,
    /// The family of the refresh token a renewal names. Each renewal drops
    /// the answers of the family's renewals before it, whose tokens it uses
    /// or outlives.
    Family,
    /// The link whose token a phone's claim names.
    Link,
    /// The route of a request before a sign-in.
    Route,
}

impl Scope {
    /// How long the answer of a change in the scope stays stored, in
    /// seconds, where the change names no time of its own.
    fn keep_secs(self) -> i64 {
        match self {
            Self::Device | Self::Ending | Self::OldAccount => REPLAY_DEVICE_KEEP_SECS,
            Self::Family | Self::Link | Self::Route => REPLAY_PUBLIC_KEEP_SECS,
        }
    }

    /// Whether the request's token names the scope, which is then read
    /// before the body, so no body is read for a token that does not check
    /// out.
    fn in_token(self) -> bool {
        matches!(self, Self::Device | Self::Ending | Self::OldAccount)
    }

    /// The scope a request's token names, or none when it does not check
    /// out or the scope is not one of a token. The route then refuses it.
    fn of_token(self, state: &AppState, parts: &Parts) -> Option<String> {
        match self {
            Self::Device | Self::Ending => {
                device_of_token(&state.config, parts).map(|device| format!("device:{device}"))
            }
            Self::OldAccount => old_account_of_token(&state.config, parts)
                .map(|account| format!("account:{account}")),
            Self::Family | Self::Link | Self::Route => None,
        }
    }

    /// The scope a request before a sign-in names with `body` or its
    /// route, or none when it names none soundly. The route then refuses
    /// it, but a renewal whose token names no family that goes on, which
    /// is refused here as its route would refuse it, so a made-up one costs
    /// this lookup alone. One whose family goes on takes its account's
    /// place, so a resend counts with the account too.
    async fn of_body(
        self,
        state: &AppState,
        parts: &Parts,
        body: &[u8],
    ) -> AppResult<Option<String>> {
        Ok(match self {
            Self::Device | Self::Ending | Self::OldAccount => None,
            Self::Family => {
                let Ok(renewal) = serde_json::from_slice::<RefreshRequest>(body) else {
                    return Ok(None);
                };
                let work = parts.extensions.get::<Work>().cloned().unwrap_or_default();
                let family = family_to_renew(state, &work, &renewal.refresh_token).await?;
                Some(family_scope(family))
            }
            Self::Link => serde_json::from_slice::<ClaimLinkRequest>(body)
                .ok()
                .and_then(|claim| link_id(&claim.token).ok())
                .map(|link| format!("link:{link}")),
            Self::Route => Some(format!("route:{}", parts.uri.path())),
        })
    }

    /// Counts a request with an id before a sign-in against its client, so
    /// a flood of made-up ones ends before its claim writes a row. A device
    /// or a renewal shows a token of its own first.
    async fn counted(self, state: &AppState, parts: &mut Parts) -> AppResult<()> {
        if self.in_token() || self == Self::Family {
            return Ok(());
        }
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(|_| AppError::internal("the client's address is unknown"))?;
        let client = client_key(&state.config, peer, &parts.headers);
        if state.limits.claims_by_client.allow(&client) {
            Ok(())
        } else {
            Err(AppError::too_many_requests())
        }
    }
}

fn family_scope(family: Uuid) -> String {
    format!("family:{family}")
}

/// Drops the stored answers of the renewals of `family` before the one
/// `tx` makes under `replay`, as the tokens they handed out are used now or
/// replaced. A running claim stays to its own request.
pub async fn forget_renewals(
    tx: &mut Transaction<'_, Postgres>,
    family: Uuid,
    replay: &Replay,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM cloud_replays
         WHERE scope = $1 AND state = 'done' AND claim IS DISTINCT FROM $2",
    )
    .bind(family_scope(family))
    .bind(replay.0.as_ref().map(|claim| claim.token))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Drops the stored answers of the renewals of `device`'s sessions, which
/// its removal in `tx` ends with their tokens, so none outlives it. No
/// resend got them once their family ended anyway (`Scope::of_body`).
pub async fn forget_device_renewals(
    tx: &mut Transaction<'_, Postgres>,
    device: Uuid,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM cloud_replays WHERE scope IN (
             SELECT 'family:' || family_id::TEXT FROM cloud_refresh_tokens WHERE device_id = $1
         )",
    )
    .bind(device)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Drops every answer and claim kept for the account `account_id`, whose
/// deletion `tx` makes under `replay`: those of its devices, of the
/// families of their sessions, of its links and of its move from 0.7. The
/// deletion's own claim stays, so its answer alone answers a resend.
pub async fn forget_account(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    replay: &Replay,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM cloud_replays
         WHERE claim IS DISTINCT FROM $2 AND scope IN (
             SELECT 'device:' || id::TEXT FROM cloud_devices WHERE account_id = $1
             UNION ALL
             SELECT 'family:' || family_id::TEXT FROM cloud_refresh_tokens WHERE account_id = $1
             UNION ALL
             SELECT 'link:' || id FROM cloud_links WHERE account_id = $1
             UNION ALL
             SELECT 'account:' || $1::TEXT
         )",
    )
    .bind(account_id)
    .bind(replay.0.as_ref().map(|claim| claim.token))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The claim a request holds on its id until its answer is stored or it
/// ends.
#[derive(Clone)]
struct Claim {
    db: PgPool,
    id: [u8; REQUEST_ID_BYTES],
    kind: Scope,
    scope: String,
    key_hash: [u8; 32],
    /// What tells this claim from one that took it over.
    token: Uuid,
    /// Whether the route stored its answer in its transaction.
    stored: Arc<AtomicBool>,
}

impl Claim {
    /// Stores `plain` as the answer with `status` in `tx`, the change's own
    /// transaction, while this request still holds the claim.
    async fn store(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (status, plain): (StatusCode, &[u8]),
        until: Option<DateTime<Utc>>,
    ) -> AppResult<()> {
        let sealed = seal(&self.id, &self.scope, &self.key_hash, plain)?;
        let stored = sqlx::query(
            "UPDATE cloud_replays
             SET state = 'done', status = $4, answer = $5,
                 expires_at = COALESCE($7, NOW() + make_interval(secs => $6))
             WHERE scope = $1 AND key_hash = $2 AND claim = $3 AND state = 'running'",
        )
        .bind(&self.scope)
        .bind(self.key_hash.as_slice())
        .bind(self.token)
        .bind(i16::try_from(status.as_u16()).unwrap_or(i16::MAX))
        .bind(sealed)
        .bind(self.kind.keep_secs())
        .bind(until)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        // A resend took the claim over past its deadline, so this change
        // rolls back.
        if stored == 0 {
            return Err(AppError::InProgress);
        }
        self.stored.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Frees the claim of a request that stored no answer, so a resend
    /// runs anew.
    async fn free(&self) {
        let freed = sqlx::query(
            "DELETE FROM cloud_replays
             WHERE scope = $1 AND key_hash = $2 AND claim = $3 AND state = 'running'",
        )
        .bind(&self.scope)
        .bind(self.key_hash.as_slice())
        .bind(self.token)
        .execute(&self.db)
        .await;
        if let Err(error) = freed {
            tracing::warn!(error = %error, "a request id stays claimed until its deadline");
        }
    }
}

/// The claim of a request's id for its route, none for a request without
/// one. The route stores its answer through it.
#[derive(Default)]
pub struct Replay(Option<Claim>);

impl<S: Sync> FromRequestParts<S> for Replay {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self(parts.extensions.get::<Claim>().cloned()))
    }
}

impl Replay {
    /// Whether the request sent an id, which a route's own rules may follow.
    pub fn sent(&self) -> bool {
        self.0.is_some()
    }

    /// Stores the answer of a change that answers with `status` alone.
    pub async fn store_status(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        status: StatusCode,
    ) -> AppResult<()> {
        match &self.0 {
            Some(claim) => claim.store(tx, (status, &[KIND_BODY]), None).await,
            None => Ok(()),
        }
    }

    /// Stores the answer of a change that answers `answer` as JSON with
    /// `status`.
    pub async fn store_json(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        status: StatusCode,
        answer: &impl Serialize,
    ) -> AppResult<()> {
        let Some(claim) = &self.0 else {
            return Ok(());
        };
        claim.store(tx, (status, &body_answer(answer)?), None).await
    }

    /// `store_json` for an answer that stays stored until `until`, as a
    /// renewal's stays while the token it handed out is good.
    pub async fn store_json_until(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        answer: &impl Serialize,
        until: DateTime<Utc>,
    ) -> AppResult<()> {
        let Some(claim) = &self.0 else {
            return Ok(());
        };
        claim
            .store(tx, (StatusCode::OK, &body_answer(answer)?), Some(until))
            .await
    }

    /// Stores the answer of a new backup as the backup's id, as the answer
    /// may list every image the backup names. A resend gets the backup as
    /// it is then, whose list of images it still waits for only shrinks.
    pub async fn store_backup(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        backup_id: Uuid,
    ) -> AppResult<()> {
        let Some(claim) = &self.0 else {
            return Ok(());
        };
        let plain = [&[KIND_BACKUP], backup_id.as_bytes().as_slice()].concat();
        claim.store(tx, (StatusCode::CREATED, &plain), None).await
    }
}

/// `answer` as JSON behind the kind of a stored body.
fn body_answer(answer: &impl Serialize) -> AppResult<Vec<u8>> {
    let mut plain = vec![KIND_BODY];
    serde_json::to_writer(&mut plain, answer)
        .map_err(|error| AppError::internal(format!("an answer did not serialize: {error}")))?;
    Ok(plain)
}

/// Claims the id a request sent in `scope` before its route runs, answers a
/// resend from the stored answer and frees the claim of a request that
/// stored none, also of one that ends early, as when its connection closes.
pub async fn claimed(
    State((state, scope)): State<(AppState, Scope)>,
    request: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let id = match request_id(&parts) {
        Ok(Some(id)) => id,
        Ok(None) => return next.run(Request::from_parts(parts, body)).await,
        Err(error) => return error.into_response(),
    };
    let by_token = scope.of_token(&state, &parts);
    if scope.in_token() && by_token.is_none() {
        return late(&state, (scope, id), (parts, body), next).await;
    }
    if let Err(error) = scope.counted(&state, &mut parts).await {
        return error.into_response();
    }
    let bytes = match buffered(&parts, body).await {
        Ok(bytes) => bytes,
        Err(refused) => return refused,
    };
    let name = match by_token {
        Some(name) => name,
        None => match scope.of_body(&state, &parts, &bytes).await {
            Ok(Some(name)) => name,
            Ok(None) => {
                return next
                    .run(Request::from_parts(parts, Body::from(bytes)))
                    .await;
            }
            Err(error) => return error.into_response(),
        },
    };
    // From before the claim, so the request ends before a resend may take
    // its claim over.
    let deadline = Instant::now() + Duration::from_secs(REPLAY_CLAIM_DEADLINE_SECS);
    let fingerprint = fingerprint(&parts, &bytes);
    let claim = match claim(&state.db, scope, name, id, fingerprint).await {
        Ok(Claimed::Mine(claim)) => claim,
        Ok(Claimed::Answer(response)) => return response,
        Err(error) => return error.into_response(),
    };
    run(
        claim,
        Request::from_parts(parts, Body::from(bytes)),
        next,
        deadline,
    )
    .await
}

/// A request whose token names no scope, which its route refuses. The
/// resend of a change that ended its session gets its stored answer also
/// once its token ran out, by a lookup that claims nothing, and so does
/// the resend of another change of a device whose answer is a status alone.
async fn late(
    state: &AppState,
    (scope, id): (Scope, [u8; REQUEST_ID_BYTES]),
    (parts, body): (Parts, Body),
    next: Next,
) -> Response {
    let device = match scope {
        Scope::Ending | Scope::Device => device_of_late_token(&state.config, &parts),
        _ => None,
    };
    let status_alone = scope == Scope::Device;
    let Some(device) = device else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    let bytes = match buffered(&parts, body).await {
        Ok(bytes) => bytes,
        Err(refused) => return refused,
    };
    let scope = format!("device:{device}");
    let sent = fingerprint(&parts, &bytes);
    match late_answer(&state.db, &scope, (id, sent), status_alone).await {
        Ok(Some(answer)) => answer,
        Ok(None) => {
            next.run(Request::from_parts(parts, Body::from(bytes)))
                .await
        }
        Err(error) => error.into_response(),
    }
}

/// The stored answer of `id` in `scope` for the request of `fingerprint`
/// while it is kept, none otherwise, and with `status_alone` none that
/// holds more than a status.
async fn late_answer(
    db: &PgPool,
    scope: &str,
    (id, fingerprint): ([u8; REQUEST_ID_BYTES], [u8; 32]),
    status_alone: bool,
) -> AppResult<Option<Response>> {
    let key_hash: [u8; 32] = Sha256::digest(id).into();
    let stored = sqlx::query_as::<_, (Vec<u8>, i16, Vec<u8>)>(
        "SELECT fingerprint, status, answer FROM cloud_replays
         WHERE scope = $1 AND key_hash = $2 AND state = 'done' AND expires_at > NOW()",
    )
    .bind(scope)
    .bind(key_hash.as_slice())
    .fetch_optional(db)
    .await?;
    let Some((_, status, answer)) = stored.filter(|(stored, ..)| *stored == fingerprint) else {
        return Ok(None);
    };
    let plain = open(&id, scope, &key_hash, &answer)?;
    if status_alone && plain[..] != [KIND_BODY] {
        return Ok(None);
    }
    Ok(Some(replayed(db, status, &plain).await?))
}

/// The id a request sent, or none. One of another form, or more than one,
/// is refused.
fn request_id(parts: &Parts) -> AppResult<Option<[u8; REQUEST_ID_BYTES]>> {
    let mut sent = parts.headers.get_all(ID_HEADER).iter();
    let Some(value) = sent.next() else {
        return Ok(None);
    };
    if sent.next().is_some() {
        return Err(AppError::BadRequestId);
    }
    parse_id(value.as_bytes())
        .map(Some)
        .ok_or(AppError::BadRequestId)
}

/// An id as the header's string: lowercase hex digits in double quotes.
fn parse_id(value: &[u8]) -> Option<[u8; REQUEST_ID_BYTES]> {
    let digits = value.strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    if digits.len() != 2 * REQUEST_ID_BYTES
        || !digits
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut id = [0_u8; REQUEST_ID_BYTES];
    hex::decode_to_slice(digits, &mut id).ok()?;
    Some(id)
}

/// The body of a request, read under the limit of its route as the route
/// would read it.
async fn buffered(parts: &Parts, body: Body) -> Result<Bytes, Response> {
    let mut request = Request::new(body);
    *request.extensions_mut() = parts.extensions.clone();
    Bytes::from_request(request, &())
        .await
        .map_err(IntoResponse::into_response)
}

/// What tells one request from another under one id: its method, its path
/// and its body. A resend may carry a new signature over a new challenge.
fn fingerprint(parts: &Parts, body: &[u8]) -> [u8; 32] {
    fingerprint_of(parts.method.as_str(), parts.uri.path(), body)
}

fn fingerprint_of(method: &str, path: &str, body: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b"\n");
    hasher.update(path.as_bytes());
    hasher.update(b"\n");
    hasher.update(body);
    hasher.finalize().into()
}

/// How a claim went.
enum Claimed {
    /// The request holds the claim and runs.
    Mine(Held),
    /// The answer of a resend, the stored one.
    Answer(Response),
}

/// A row of `cloud_replays` as a claim reads it.
#[derive(sqlx::FromRow)]
struct Stored {
    fingerprint: Vec<u8>,
    claim: Uuid,
    expired: bool,
    status: Option<i16>,
    answer: Option<Vec<u8>>,
}

/// Claims `id` in `scope`, in statements of their own, so a resend waits
/// for no transaction of its original. A stored answer that expired and a
/// claim past its deadline count as none, and this request takes their
/// place.
async fn claim(
    db: &PgPool,
    kind: Scope,
    scope: String,
    id: [u8; REQUEST_ID_BYTES],
    fingerprint: [u8; 32],
) -> AppResult<Claimed> {
    let key_hash: [u8; 32] = Sha256::digest(id).into();
    let token = Uuid::new_v4();
    let mine = Claim {
        db: db.clone(),
        id,
        kind,
        scope: scope.clone(),
        key_hash,
        token,
        stored: Arc::default(),
    };
    // Armed before a statement that may claim runs, so a request dropped
    // while it commits frees what it claimed.
    let mut held = Held(None);
    for _ in 0..REPLAY_CLAIM_TRIES {
        let stored = sqlx::query_as::<_, Stored>(
            "SELECT fingerprint, claim, expires_at <= NOW() AS expired, status, answer
             FROM cloud_replays WHERE scope = $1 AND key_hash = $2",
        )
        .bind(&scope)
        .bind(key_hash.as_slice())
        .fetch_optional(db)
        .await?;
        let taken = match stored {
            None => {
                held.0 = Some(mine.clone());
                insert(db, kind, &scope, (&key_hash, &fingerprint), token).await?
            }
            Some(row) if row.expired => {
                held.0 = Some(mine.clone());
                take_over(db, &scope, (&key_hash, &fingerprint), (row.claim, token)).await?
            }
            Some(row) if row.fingerprint != fingerprint => return Err(AppError::RequestIdReused),
            Some(Stored {
                status: Some(status),
                answer: Some(answer),
                ..
            }) => {
                let plain = open(&id, &scope, &key_hash, &answer)?;
                return Ok(Claimed::Answer(replayed(db, status, &plain).await?));
            }
            Some(_) => return Err(AppError::InProgress),
        };
        if taken {
            return Ok(Claimed::Mine(held));
        }
        held.0 = None;
    }
    Err(AppError::InProgress)
}

/// Adds the claim of an id the scope does not hold yet, and says whether
/// it went in. A device's claim first makes room among its stored answers.
async fn insert(
    db: &PgPool,
    kind: Scope,
    scope: &str,
    (key_hash, fingerprint): (&[u8; 32], &[u8; 32]),
    token: Uuid,
) -> AppResult<bool> {
    let mut tx = db.begin().await?;
    if matches!(kind, Scope::Device | Scope::Ending) {
        make_room(&mut tx, scope).await?;
    }
    let inserted = sqlx::query(
        "INSERT INTO cloud_replays
             (scope, key_hash, fingerprint, claim, state, claimed_at, expires_at)
         VALUES ($1, $2, $3, $4, 'running', NOW(), NOW() + make_interval(secs => $5))
         ON CONFLICT (scope, key_hash) DO NOTHING",
    )
    .bind(scope)
    .bind(key_hash.as_slice())
    .bind(fingerprint.as_slice())
    .bind(token)
    .bind(deadline_secs())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(inserted == 1)
}

/// Keeps a place for one more claim of the device of `scope` within
/// `REPLAYS_PER_DEVICE`, dropping its oldest stored answers, never the claim
/// of a change that still runs. One claim of the device at a time, until
/// `tx` ends, so the cap holds.
async fn make_room(tx: &mut Transaction<'_, Postgres>, scope: &str) -> AppResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('replays:' || $1, 0))")
        .bind(scope)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM cloud_replays WHERE scope = $1 AND expires_at <= NOW()")
        .bind(scope)
        .execute(&mut **tx)
        .await?;
    let running = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM cloud_replays WHERE scope = $1 AND state = 'running'",
    )
    .bind(scope)
    .fetch_one(&mut **tx)
    .await?;
    if running >= REPLAYS_PER_DEVICE {
        return Err(AppError::Busy {
            message: "this device has as many changes running as it may. Try again in a moment."
                .into(),
            retry_after_secs: deadline_secs(),
        });
    }
    sqlx::query(
        "DELETE FROM cloud_replays
         WHERE scope = $1 AND state = 'done' AND key_hash NOT IN (
             SELECT key_hash FROM cloud_replays WHERE scope = $1 AND state = 'done'
             ORDER BY expires_at DESC, key_hash LIMIT $2
         )",
    )
    .bind(scope)
    .bind(REPLAYS_PER_DEVICE - 1 - running)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Takes the place of the expired row of an id that claim `old` holds, and
/// says whether it did.
async fn take_over(
    db: &PgPool,
    scope: &str,
    (key_hash, fingerprint): (&[u8; 32], &[u8; 32]),
    (old, token): (Uuid, Uuid),
) -> AppResult<bool> {
    let taken = sqlx::query(
        "UPDATE cloud_replays
         SET fingerprint = $3, claim = $5, state = 'running', claimed_at = NOW(),
             status = NULL, answer = NULL, expires_at = NOW() + make_interval(secs => $6)
         WHERE scope = $1 AND key_hash = $2 AND claim = $4 AND expires_at <= NOW()",
    )
    .bind(scope)
    .bind(key_hash.as_slice())
    .bind(fingerprint.as_slice())
    .bind(old)
    .bind(token)
    .bind(deadline_secs())
    .execute(db)
    .await?
    .rows_affected();
    Ok(taken == 1)
}

fn deadline_secs() -> i64 {
    i64::try_from(REPLAY_CLAIM_DEADLINE_SECS).unwrap_or(i64::MAX)
}

/// The stored answer with `status`, as a resend gets it. A new backup's
/// comes from a fresh read of the backup, or says that it is gone.
async fn replayed(db: &PgPool, status: i16, plain: &[u8]) -> AppResult<Response> {
    let broken = || AppError::internal("a stored answer is not one");
    let status = u16::try_from(status)
        .ok()
        .and_then(|status| StatusCode::from_u16(status).ok())
        .ok_or_else(broken)?;
    let mut response = match plain.split_first() {
        Some((&KIND_BODY, [])) => status.into_response(),
        Some((&KIND_BODY, body)) => (
            status,
            [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
            body.to_vec(),
        )
            .into_response(),
        Some((&KIND_BACKUP, id)) => {
            let id = Uuid::from_slice(id).map_err(|_| broken())?;
            let created = crate::routes::created_again(db, id)
                .await?
                .ok_or_else(|| AppError::not_found("backup not found"))?;
            (status, Json(created)).into_response()
        }
        _ => return Err(broken()),
    };
    response
        .headers_mut()
        .insert(REPLAYED_HEADER, HeaderValue::from_static("true"));
    Ok(response)
}

/// Runs the route of a request that holds `claim`, until `deadline`, and
/// frees the claim when the route stored no answer, on a task of its own
/// (`Held`), so the answer waits for no database.
async fn run(mut held: Held, mut request: Request, next: Next, deadline: Instant) -> Response {
    if let Some(claim) = &held.0 {
        request.extensions_mut().insert(claim.clone());
    }
    let response = tokio::time::timeout_at(deadline, next.run(request))
        .await
        .unwrap_or_else(|_| {
            AppError::internal("a request ran past the deadline of its id").into_response()
        });
    if held
        .0
        .as_ref()
        .is_some_and(|claim| claim.stored.load(Ordering::SeqCst) && response.status().is_success())
    {
        held.0 = None;
    }
    response
}

/// Frees the claim it holds as it drops, on a task of its own: that of a
/// request whose route stored no answer, and of one dropped before its
/// route ended, as when its connection closed, also while the claim was
/// made. A route whose answer is stored keeps it, as the claim frees only a
/// row that still runs.
struct Held(Option<Claim>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(claim) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { claim.free().await });
        }
    }
}

/// `plain` sealed under the key of `id` in `scope`, bound to the scope and
/// the hash of the id, behind its nonce.
fn seal(
    id: &[u8; REQUEST_ID_BYTES],
    scope: &str,
    key_hash: &[u8; 32],
    plain: &[u8],
) -> AppResult<Vec<u8>> {
    if plain.len() > REPLAY_ANSWER_MAX_BYTES - SEAL_OVERHEAD_BYTES {
        return Err(AppError::internal(
            "an answer is larger than the answers stored for a resend",
        ));
    }
    let nonce = random_bytes::<NONCE_BYTES>()?;
    let payload = Payload {
        msg: plain,
        aad: &[scope.as_bytes(), key_hash].concat(),
    };
    let sealed = cipher(id, scope)?
        .encrypt(&XNonce::from(nonce), payload)
        .map_err(|_| AppError::internal("an answer could not be sealed"))?;
    Ok([nonce.as_slice(), &sealed].concat())
}

/// What `seal` sealed, refused when anything about it changed.
fn open(
    id: &[u8; REQUEST_ID_BYTES],
    scope: &str,
    key_hash: &[u8; 32],
    sealed: &[u8],
) -> AppResult<Vec<u8>> {
    let broken = || AppError::internal("a stored answer does not open");
    let (nonce, text) = sealed.split_at_checked(NONCE_BYTES).ok_or_else(broken)?;
    let nonce: [u8; NONCE_BYTES] = nonce.try_into().map_err(|_| broken())?;
    let payload = Payload {
        msg: text,
        aad: &[scope.as_bytes(), key_hash].concat(),
    };
    cipher(id, scope)?
        .decrypt(&XNonce::from(nonce), payload)
        .map_err(|_| broken())
}

/// The cipher of the answers of `id` in `scope`.
fn cipher(id: &[u8; REQUEST_ID_BYTES], scope: &str) -> AppResult<XChaCha20Poly1305> {
    let mut key = [0_u8; 32];
    Hkdf::<Sha256>::new(Some(scope.as_bytes()), id)
        .expand(SEAL_INFO, &mut key)
        .map_err(|_| AppError::internal("no key for a stored answer"))?;
    Ok(XChaCha20Poly1305::new((&key).into()))
}

/// Drops stored answers and claims that expired.
pub async fn prune(db: &PgPool) -> AppResult<()> {
    sqlx::query("DELETE FROM cloud_replays WHERE expires_at <= NOW()")
        .execute(db)
        .await?;
    Ok(())
}

/// The length of `answer` sealed as a stored answer, for the test of the
/// largest.
#[cfg(test)]
pub fn sealed_bytes(answer: &impl Serialize) -> usize {
    seal(
        &[0; REQUEST_ID_BYTES],
        "device:",
        &[0; 32],
        &body_answer(answer).unwrap(),
    )
    .unwrap()
    .len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; REQUEST_ID_BYTES] = [7; REQUEST_ID_BYTES];
    const SCOPE: &str = "device:00000000-0000-0000-0000-000000000001";

    #[test]
    fn id_is_quoted_lowercase_hex() {
        let hex = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            parse_id(format!("\"{hex}\"").as_bytes()).map(hex::encode),
            Some(hex.to_owned())
        );
        for wrong in [
            hex.to_owned(),
            format!("\"{}\"", hex.to_uppercase()),
            format!("\"{hex}0\""),
            format!("\"{}\"", &hex[1..]),
            format!("\"{}g\"", &hex[1..]),
            format!("\"{hex}"),
            format!(":{hex}:"),
        ] {
            assert_eq!(parse_id(wrong.as_bytes()), None, "{wrong}");
        }
    }

    #[test]
    fn sealed_answer_opens_bound() {
        let key_hash: [u8; 32] = Sha256::digest(ID).into();
        let sealed = seal(&ID, SCOPE, &key_hash, b"answer").unwrap();
        assert_eq!(open(&ID, SCOPE, &key_hash, &sealed).unwrap(), b"answer");
        assert_ne!(seal(&ID, SCOPE, &key_hash, b"answer").unwrap(), sealed);
        // Another id, scope or hash opens nothing, nor a changed byte.
        let other: [u8; 32] = Sha256::digest([8; REQUEST_ID_BYTES]).into();
        assert!(open(&[8; REQUEST_ID_BYTES], SCOPE, &key_hash, &sealed).is_err());
        assert!(open(&ID, "device:another", &key_hash, &sealed).is_err());
        assert!(open(&ID, SCOPE, &other, &sealed).is_err());
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(open(&ID, SCOPE, &key_hash, &changed).is_err());
        assert!(open(&ID, SCOPE, &key_hash, &sealed[..NONCE_BYTES]).is_err());
    }

    #[test]
    fn answer_cap_holds() {
        // `answers_fit` in routes/mod.rs seals the largest answer.
        let key_hash = [0; 32];
        let largest = vec![0; REPLAY_ANSWER_MAX_BYTES - SEAL_OVERHEAD_BYTES];
        assert_eq!(
            seal(&ID, SCOPE, &key_hash, &largest).unwrap().len(),
            REPLAY_ANSWER_MAX_BYTES
        );
        let larger = vec![0; largest.len() + 1];
        assert!(seal(&ID, SCOPE, &key_hash, &larger).is_err());
    }

    #[test]
    fn fingerprint_covers_request() {
        let first = fingerprint_of("POST", "/v2/tags", b"{}");
        assert_eq!(first, fingerprint_of("POST", "/v2/tags", b"{}"));
        for other in [
            fingerprint_of("PUT", "/v2/tags", b"{}"),
            fingerprint_of("POST", "/v2/writers", b"{}"),
            fingerprint_of("POST", "/v2/tags", b"{ }"),
            fingerprint_of("POST", "/v2/tags\n", b"{}"),
        ] {
            assert_ne!(other, first);
        }
    }

    #[tokio::test]
    async fn stored_answer_replays_as_sent() {
        // Only a new backup's answer reads the database.
        let db = PgPool::connect_lazy("postgres://localhost/none").unwrap();
        let empty = replayed(&db, 204, &[KIND_BODY]).await.unwrap();
        assert_eq!(empty.status(), StatusCode::NO_CONTENT);
        assert_eq!(empty.headers()[REPLAYED_HEADER], "true");
        assert!(empty.headers().get(CONTENT_TYPE).is_none());
        let body = body_answer(&serde_json::json!({ "a": 1 })).unwrap();
        let json = replayed(&db, 201, &body).await.unwrap();
        assert_eq!(json.status(), StatusCode::CREATED);
        assert_eq!(json.headers()[CONTENT_TYPE], "application/json");
        for (status, plain) in [(204, &[][..]), (204, &[9]), (-1, &[KIND_BODY])] {
            assert!(replayed(&db, status, plain).await.is_err());
        }
        assert!(replayed(&db, 201, &[KIND_BACKUP, 1]).await.is_err());
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use axum::Router;
    use axum::handler::Handler;
    use axum::http::Method;
    use axum::middleware::from_fn_with_state;
    use axum::routing::post;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;
    use crate::constants::{CLAIMS_PER_WINDOW_PER_CLIENT, MAX_REQUESTS_PER_DEVICE};
    use crate::testing::{NewAccount, Server, Session, error_of, new_id, tag, until_held_up};

    const CURRENT: &str = "/v2/devices/current";

    /// What a PC sends to rename itself to `name`.
    fn renamed(name: &str) -> Value {
        json!({
            "client_device_id": tag("pc-anna"), "device_name": name,
            "platform": "windows", "app_version": "0.9.0",
        })
    }

    /// A link's opening with the id `byte` makes.
    fn link(byte: u8) -> Value {
        json!({ "id": hex::encode([byte; 32]) })
    }

    async fn signed_up(server: &Server) -> (NewAccount, Session) {
        let anna = NewAccount::new("anna");
        let desk = server.sign_up_device(&anna).await;
        (anna, desk)
    }

    /// The scope of the only device of the tests' database.
    async fn device_scope(db: &PgPool) -> String {
        let device: Uuid = sqlx::query_scalar("SELECT id FROM cloud_devices")
            .fetch_one(db)
            .await
            .unwrap();
        format!("device:{device}")
    }

    fn key_hash_of(id: &str) -> [u8; 32] {
        Sha256::digest(hex::decode(id).unwrap()).into()
    }

    async fn rows(db: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_replays")
            .fetch_one(db)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn resend_gets_stored_answer(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server).await;
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("Desk")),
            )
            .await;
        let id = new_id();
        let first = server.send_change(&rename, &desk.access, Some(&id)).await;
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        assert!(!first.replayed());
        // The first spent the challenge, which the resend never reaches.
        let again = server.send_change(&rename, &desk.access, Some(&id)).await;
        assert_eq!(again.status, StatusCode::NO_CONTENT);
        assert!(again.replayed());
        let bare = server.send_change(&rename, &desk.access, None).await;
        assert_eq!(bare.status, StatusCode::FORBIDDEN);

        // An answer with a body comes back as it went, not made anew.
        let id = new_id();
        let token = (Some(desk.access.as_str()), None);
        let opened = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
        let resent = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(
            (resent.status, &resent.body),
            (StatusCode::CREATED, &opened.body)
        );
        assert!(resent.replayed());
        assert_eq!(resent.headers["content-type"], "application/json");

        // Another device's id is its own.
        let phone = server.add_device(&anna, "phone-anna").await;
        let token = (Some(phone.access.as_str()), None);
        let theirs = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(theirs.status, StatusCode::CREATED);
        assert!(!theirs.replayed());
    }

    #[sqlx::test]
    async fn late_token_gets_status_alone(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server).await;
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("Desk")),
            )
            .await;
        let id = new_id();
        let first = server.send_change(&rename, &desk.access, Some(&id)).await;
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        // Its answer is a status alone, which a token that ran out gets.
        let late = crate::auth::ran_out(&server.state.config, &desk.access);
        let again = server.send_change(&rename, &late, Some(&id)).await;
        assert_eq!(again.status, StatusCode::NO_CONTENT);
        assert!(again.replayed());

        // An answer with a body stays with a token that is good.
        let id = new_id();
        let token = (Some(desk.access.as_str()), None);
        let opened = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
        let token = (Some(late.as_str()), None);
        let resent = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(resent.status, StatusCode::UNAUTHORIZED);
        assert!(!resent.replayed());
    }

    #[sqlx::test]
    async fn other_body_refused(db: PgPool) {
        let server = Server::new(db);
        let (anna, desk) = signed_up(&server).await;
        let id = new_id();
        let token = (Some(desk.access.as_str()), None);
        let opened = server
            .request(Method::POST, "/v2/links", token, Some(&link(1)), Some(&id))
            .await;
        assert_eq!(opened.status, StatusCode::CREATED);
        let other = server
            .request(Method::POST, "/v2/links", token, Some(&link(2)), Some(&id))
            .await;
        assert_eq!(other.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error_of(&other.body).0, "idempotency_key_reused");
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("Desk")),
            )
            .await;
        let elsewhere = server.send_change(&rename, &desk.access, Some(&id)).await;
        assert_eq!(elsewhere.status, StatusCode::UNPROCESSABLE_ENTITY);

        // An id of another form is refused before anything runs.
        let upper = id.to_uppercase();
        let refused = server
            .send_change(&rename, &desk.access, Some(&upper))
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
        assert_eq!(error_of(&refused.body).0, "bad_idempotency_key");
        let renamed = server
            .send_change(&rename, &desk.access, Some(&new_id()))
            .await;
        assert_eq!(renamed.status, StatusCode::NO_CONTENT, "{}", renamed.body);
    }

    #[sqlx::test]
    async fn resend_beside_original_waits(db: PgPool) {
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server).await;
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("Desk")),
            )
            .await;
        let id = new_id();
        // The original waits for the account, which a change holds.
        let mut change = db.begin().await.unwrap();
        sqlx::query("SELECT id FROM cloud_accounts FOR UPDATE")
            .execute(&mut *change)
            .await
            .unwrap();
        let original = server.send_change(&rename, &desk.access, Some(&id));
        let resend = async {
            until_held_up(&db).await;
            let resent = server.send_change(&rename, &desk.access, Some(&id)).await;
            change.rollback().await.unwrap();
            resent
        };
        let (first, resent) = tokio::join!(original, resend);
        assert_eq!(first.status, StatusCode::NO_CONTENT, "{}", first.body);
        assert_eq!(resent.status, StatusCode::CONFLICT);
        assert_eq!(error_of(&resent.body).0, "request_in_progress");
        assert_eq!(resent.headers["retry-after"], "1");
        // It spent neither the challenge nor the claim of its original.
        let after = server.send_change(&rename, &desk.access, Some(&id)).await;
        assert_eq!(after.status, StatusCode::NO_CONTENT);
        assert!(after.replayed());
    }

    #[sqlx::test]
    async fn busy_device_claims_nothing(db: PgPool) {
        // Its places come before the claim, so a device past them writes
        // no row.
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server).await;
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("desk")),
            )
            .await;
        let device: Uuid = sqlx::query_scalar("SELECT id FROM cloud_devices")
            .fetch_one(&db)
            .await
            .unwrap();
        let places = &server.state.limits.requests_by_device;
        let held: Vec<_> = (0..MAX_REQUESTS_PER_DEVICE)
            .map(|_| places.hold(device).unwrap())
            .collect();
        let busy = server
            .send_change(&rename, &desk.access, Some(&new_id()))
            .await;
        assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS, "{}", busy.body);
        assert_eq!(rows(&db).await, 0);
        drop(held);
        let done = server
            .send_change(&rename, &desk.access, Some(&new_id()))
            .await;
        assert_eq!(done.status, StatusCode::NO_CONTENT, "{}", done.body);
    }

    #[sqlx::test]
    async fn stale_claim_taken_over(db: PgPool) {
        // A server stopped mid request left the claim past its deadline.
        let server = Server::new(db.clone());
        let (anna, desk) = signed_up(&server).await;
        let rename = server
            .signed(
                &anna,
                &desk.access,
                Method::POST,
                CURRENT,
                Some(renamed("Desk")),
            )
            .await;
        let (stale, fresh) = (new_id(), new_id());
        let body = renamed("Desk").to_string();
        for (id, age) in [(&stale, deadline_secs() + 1), (&fresh, 1)] {
            sqlx::query(
                "INSERT INTO cloud_replays
                     (scope, key_hash, fingerprint, claim, state, claimed_at, expires_at)
                 VALUES ($1, $2, $3, $4, 'running', NOW() - make_interval(secs => $5),
                     NOW() - make_interval(secs => $5) + make_interval(secs => $6))",
            )
            .bind(device_scope(&db).await)
            .bind(key_hash_of(id).as_slice())
            .bind(fingerprint_of("POST", CURRENT, body.as_bytes()).as_slice())
            .bind(Uuid::new_v4())
            .bind(age)
            .bind(deadline_secs())
            .execute(&db)
            .await
            .unwrap();
        }
        let waiting = server
            .send_change(&rename, &desk.access, Some(&fresh))
            .await;
        assert_eq!(waiting.status, StatusCode::CONFLICT);
        let taken = server
            .send_change(&rename, &desk.access, Some(&stale))
            .await;
        assert_eq!(taken.status, StatusCode::NO_CONTENT, "{}", taken.body);
        assert!(!taken.replayed());
        let again = server
            .send_change(&rename, &desk.access, Some(&stale))
            .await;
        assert!(again.replayed());
    }

    /// A route that stores its answer and commits, then fails, as when the
    /// answer goes nowhere.
    async fn failed_after_commit(
        State(state): State<AppState>,
        replay: Replay,
    ) -> AppResult<StatusCode> {
        let mut tx = state.db.begin().await?;
        replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
        tx.commit().await?;
        Err(AppError::internal("the answer got lost on the way"))
    }

    /// A route that stores its answer, then refuses before it commits.
    async fn refused_before_commit(
        State(state): State<AppState>,
        replay: Replay,
    ) -> AppResult<StatusCode> {
        let mut tx = state.db.begin().await?;
        replay.store_status(&mut tx, StatusCode::NO_CONTENT).await?;
        Err(AppError::conflict("refused after all"))
    }

    #[sqlx::test]
    async fn bad_token_body_unread(db: PgPool) {
        // A body that never ends would hold the request up once read.
        let server = Server::new(db);
        let device = from_fn_with_state((server.state.clone(), Scope::Device), claimed);
        let refused = || async { StatusCode::UNAUTHORIZED };
        let routes = Router::new().route("/held", post(refused.layer(device)));
        let endless = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/held")
            .header("authorization", "Bearer made.up.token")
            .header(ID_HEADER, format!("\"{}\"", new_id()))
            .body(Body::from_stream(endless))
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), routes.oneshot(request))
            .await
            .expect("the body was read")
            .unwrap();
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn made_up_renewal_ends_early(db: PgPool) {
        // Before its route, which would look its token up again.
        let server = Server::new(db.clone());
        let family = from_fn_with_state((server.state.clone(), Scope::Family), claimed);
        let reached = || async { StatusCode::ACCEPTED };
        let routes = Router::new().route("/renew", post(reached.layer(family)));
        let renewal = |refresh: &str| {
            Request::builder()
                .method(Method::POST)
                .uri("/renew")
                .header(CONTENT_TYPE, "application/json")
                .header(ID_HEADER, format!("\"{}\"", new_id()))
                .body(Body::from(json!({ "refresh_token": refresh }).to_string()))
                .unwrap()
        };
        let made_up = routes.clone().oneshot(renewal("made-up")).await.unwrap();
        assert_eq!(made_up.status(), StatusCode::UNAUTHORIZED);
        // A token of a sign-in that goes on reaches it.
        let session = server.sign_up_device(&NewAccount::new("anna")).await;
        let live = routes.oneshot(renewal(&session.refresh)).await.unwrap();
        assert_eq!(live.status(), StatusCode::ACCEPTED);
    }

    #[sqlx::test]
    async fn committed_change_replays(db: PgPool) {
        // Also after the route failed, while a rollback frees the claim.
        let server = Server::new(db.clone());
        let (_, desk) = signed_up(&server).await;
        let state = server.state.clone();
        let device = || from_fn_with_state((state.clone(), Scope::Device), claimed);
        let routes = Router::new()
            .route("/lost", post(failed_after_commit.layer(device())))
            .route("/refused", post(refused_before_commit.layer(device())))
            .with_state(state.clone());
        let send = |path: &'static str, id: String| {
            let request = Request::builder()
                .method(Method::POST)
                .uri(path)
                .header("authorization", format!("Bearer {}", desk.access))
                .header(ID_HEADER, format!("\"{id}\""))
                .body(Body::empty())
                .unwrap();
            routes.clone().oneshot(request)
        };
        let id = new_id();
        let lost = send("/lost", id.clone()).await.unwrap();
        assert_eq!(lost.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let resent = send("/lost", id).await.unwrap();
        assert_eq!(resent.status(), StatusCode::NO_CONTENT);
        assert_eq!(resent.headers()[REPLAYED_HEADER], "true");

        // The resend runs anew once the claim went, and is refused again,
        // not told to wait.
        let id = new_id();
        for _ in 0..2 {
            let refused = send("/refused", id.clone()).await.unwrap();
            let body = axum::body::to_bytes(refused.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(error_of(&body), ("conflict", "refused after all"));
            until_rows(&db, 1).await;
        }
    }

    /// Waits until `cloud_replays` holds `count` rows, as once a claim's
    /// release on a task of its own went through.
    async fn until_rows(db: &PgPool, count: i64) {
        for _ in 0..500 {
            if rows(db).await == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("cloud_replays never held {count} rows");
    }

    #[sqlx::test]
    async fn answer_waits_for_no_release(db: PgPool) {
        // The release of a refused change's claim waits for a lock the test
        // holds.
        let server = Server::new(db.clone());
        let (_, desk) = signed_up(&server).await;
        let state = server.state.clone();
        let device = from_fn_with_state((state.clone(), Scope::Device), claimed);
        let routes = Router::new()
            .route("/refused", post(refused_before_commit.layer(device)))
            .with_state(state);
        sqlx::query(
            "CREATE FUNCTION held() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN PERFORM pg_advisory_xact_lock(7); RETURN OLD; END $$",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TRIGGER held BEFORE DELETE ON cloud_replays
             FOR EACH ROW EXECUTE FUNCTION held()",
        )
        .execute(&db)
        .await
        .unwrap();
        let mut holding = db.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(7)")
            .execute(&mut *holding)
            .await
            .unwrap();
        let request = Request::builder()
            .method(Method::POST)
            .uri("/refused")
            .header("authorization", format!("Bearer {}", desk.access))
            .header(ID_HEADER, format!("\"{}\"", new_id()))
            .body(Body::empty())
            .unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), routes.oneshot(request))
            .await
            .expect("the answer waited for the claim's release")
            .unwrap();
        assert_eq!(answer.status(), StatusCode::CONFLICT);
        assert_eq!(rows(&db).await, 1, "the claim waits for its release");
        holding.rollback().await.unwrap();
        until_rows(&db, 0).await;
    }

    /// Every row of `cloud_replays` as text, as a dump of the table holds it.
    async fn dump(db: &PgPool) -> Vec<String> {
        sqlx::query_scalar("SELECT r::TEXT FROM cloud_replays r")
            .fetch_all(db)
            .await
            .unwrap()
    }

    /// Whether `dump` holds `token` in the clear or as the hex of its bytes.
    fn holds(dump: &[String], token: &str) -> bool {
        let hex = hex::encode(token);
        dump.iter()
            .any(|row| row.contains(token) || row.contains(&hex))
    }

    #[sqlx::test]
    async fn no_token_readable(db: PgPool) {
        let server = Server::new(db.clone());
        let anna = NewAccount::new("anna");
        let signature = anna.signature_of_body();
        let signed = (None, Some(signature.as_str()));
        let path = "/v2/auth/signup";
        let session = server
            .request(
                Method::POST,
                path,
                signed,
                Some(anna.body()),
                Some(&new_id()),
            )
            .await;
        assert_eq!(session.status, StatusCode::CREATED, "{}", session.body);
        let dump = dump(&db).await;
        assert_eq!(dump.len(), 1);
        for key in ["access_token", "refresh_token"] {
            assert!(!holds(&dump, session.body[key].as_str().unwrap()), "{key}");
        }
        // The check sees a token where one is.
        assert!(holds(&[hex::encode("a token")], "a token"));
    }

    #[sqlx::test]
    async fn made_up_flood_writes_nothing(db: PgPool) {
        // A made-up request frees its claim, and once the client used up
        // its count, the next one claims nothing.
        let server = Server::new(db.clone());
        let made_up = json!({ "device_name": "not a device" });
        let path = "/v2/devices/register";
        let send = |id: Option<String>| {
            let made_up = &made_up;
            let server = &server;
            async move {
                server
                    .request(
                        Method::POST,
                        path,
                        (None, None),
                        Some(made_up),
                        id.as_deref(),
                    )
                    .await
                    .status
            }
        };
        assert_eq!(send(Some(new_id())).await, StatusCode::BAD_REQUEST);
        let client = server.client();
        for _ in 1..CLAIMS_PER_WINDOW_PER_CLIENT {
            assert!(server.state.limits.claims_by_client.allow(&client));
        }
        assert_eq!(send(Some(new_id())).await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(send(None).await, StatusCode::BAD_REQUEST, "no id, no count");
        until_rows(&db, 0).await;
    }

    #[sqlx::test]
    async fn answers_capped_and_pruned(db: PgPool) {
        let server = Server::new(db.clone());
        let (_, desk) = signed_up(&server).await;
        let scope = device_scope(&db).await;
        // The device holds as many stored answers as it may, the first
        // stored the oldest.
        sqlx::query(
            "INSERT INTO cloud_replays
                 (scope, key_hash, fingerprint, claim, state, claimed_at, status, answer,
                  expires_at)
             SELECT $1, sha256(convert_to(n::TEXT, 'UTF8')), sha256(''::BYTEA),
                 gen_random_uuid(), 'done', NOW(), 204, decode('00', 'hex'),
                 NOW() + make_interval(mins => n)
             FROM generate_series(1, $2) AS n",
        )
        .bind(&scope)
        .bind(i32::try_from(REPLAYS_PER_DEVICE).unwrap())
        .execute(&db)
        .await
        .unwrap();
        let token = (Some(desk.access.as_str()), None);
        let opened = server
            .request(
                Method::POST,
                "/v2/links",
                token,
                Some(&link(1)),
                Some(&new_id()),
            )
            .await;
        assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
        assert_eq!(rows(&db).await, REPLAYS_PER_DEVICE);
        let oldest: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM cloud_replays
                 WHERE key_hash = sha256(convert_to('1', 'UTF8')))",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(!oldest, "the oldest answer went");

        // A claim of a change that runs is never dropped, so a device whose
        // places all run waits.
        sqlx::query(
            "UPDATE cloud_replays SET state = 'running', status = NULL, answer = NULL,
                 expires_at = NOW() + INTERVAL '1 minute'",
        )
        .execute(&db)
        .await
        .unwrap();
        let busy = server
            .request(
                Method::POST,
                "/v2/links",
                token,
                Some(&link(2)),
                Some(&new_id()),
            )
            .await;
        assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS, "{}", busy.body);
        assert_eq!(rows(&db).await, REPLAYS_PER_DEVICE);

        // Pruning drops what expired and keeps the rest.
        sqlx::query(
            "UPDATE cloud_replays SET expires_at = NOW() - INTERVAL '1 second'
             WHERE key_hash IN (SELECT key_hash FROM cloud_replays LIMIT 10)",
        )
        .execute(&db)
        .await
        .unwrap();
        prune(&db).await.unwrap();
        assert_eq!(rows(&db).await, REPLAYS_PER_DEVICE - 10);
    }
}
