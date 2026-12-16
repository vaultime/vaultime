// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The real routes on a database of their own, for the tests that need
//! PostgreSQL. `scripts/api-tests.sh` runs them, CI runs them with a
//! PostgreSQL service.

use std::future::pending;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::serve::Listener;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tower::ServiceExt;
use uuid::Uuid;

use crate::AppState;
use crate::config::Config;
use crate::connections::{Watched, unanswered_ends};
use crate::limits::{LimitKey, Limits, client_key};
use crate::requests::{Deadlines, serve};

/// The address every request of the tests comes from.
const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 40_000);

/// No test answer comes near this.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// The password every account of 0.7 of the tests signed in with.
pub const OLD_PASSWORD: &str = "an old password 1";
/// Its hash as a server of 0.7 kept it, with Argon2's defaults of then.
/// `scripts/cloud-e2e.sh` writes the same.
const OLD_PASSWORD_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$D5768hA4mhTR3UVbNcmMGA$Eoy+8v4fZNGW45j2sDzKmcYyVuBABhoIeNER/onhj7U";

pub struct Server {
    router: Router,
    pub db: PgPool,
    /// What the routes share, for a test that holds an upload lock or runs
    /// the maintenance.
    pub state: AppState,
    backup_root: PathBuf,
}

/// The tokens of one signed in app.
pub struct Session {
    pub access: String,
    pub refresh: String,
}

impl Session {
    pub fn of(answer: &Value) -> Self {
        let token = |key: &str| {
            answer[key]
                .as_str()
                .unwrap_or_else(|| panic!("no {key} in {answer}"))
                .to_owned()
        };
        Self {
            access: token("access_token"),
            refresh: token("refresh_token"),
        }
    }
}

/// A new request id, as the app makes one for each change.
pub fn new_id() -> String {
    hex::encode(Uuid::new_v4().as_bytes())
}

/// An answer with its headers.
pub struct Sent {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Sent {
    /// Whether it is the stored answer of an earlier send.
    pub fn replayed(&self) -> bool {
        self.headers
            .get("idempotent-replayed")
            .is_some_and(|value| value == "true")
    }
}

/// A listener of the one connection it holds.
struct One(Option<DuplexStream>);

impl Listener for One {
    type Io = Watched<DuplexStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, SocketAddr) {
        match self.0.take() {
            Some(stream) => (Watched::new(stream, unanswered_ends()), PEER),
            None => pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(PEER)
    }
}

/// A change signed over a challenge of its device, which a test may send
/// more than once, as an app resends it.
pub struct Change {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
    pub signature: String,
}

/// The tag a device of the tests named `name` goes by, as an app makes it
/// with its account's key. SQL makes the same with
/// `encode(sha256(convert_to(name, 'UTF8')), 'hex')`.
pub fn tag(name: &str) -> String {
    hex::encode(Sha256::digest(name.as_bytes()))
}

/// The keys an app of 0.8 would make for a new account. They only have the
/// right form, the server cannot tell them from real ones.
pub struct NewAccount {
    pub signer: SigningKey,
    body: Value,
}

impl NewAccount {
    pub fn new(username: &str) -> Self {
        let seed: [u8; 32] = Sha256::digest(username.to_lowercase().as_bytes()).into();
        let signer = SigningKey::from_bytes(&seed);
        let body = json!({
            "username": username,
            "kdf": { "salt": hex::encode(&seed[..16]), "memory_kib": 65536, "passes": 3, "lanes": 4 },
            "login_key": hex::encode(Sha256::digest([seed.as_slice(), b"login"].concat())),
            "recovery_login_key": hex::encode(Sha256::digest([seed.as_slice(), b"recovery"].concat())),
            "password_wrap": "aa".repeat(72),
            "recovery_wrap": "bb".repeat(72),
            "key_id": hex::encode(&seed[16..]),
            "signing_key": hex::encode(signer.verifying_key().to_bytes()),
            "device": {
                "client_device_id": tag(&format!("pc-{}", username.to_lowercase())),
                "device_name": "Vaultime Windows Desktop",
                "platform": "windows",
                "app_version": "0.8.0",
                "sealed_name": "00ff",
            },
        });
        Self { signer, body }
    }

    pub fn body(&self) -> &Value {
        &self.body
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Value)) {
        change(&mut self.body);
    }

    pub fn login_key(&self) -> String {
        self.body["login_key"].as_str().unwrap().to_owned()
    }

    pub fn recovery_login_key(&self) -> String {
        self.body["recovery_login_key"].as_str().unwrap().to_owned()
    }

    pub fn username(&self) -> &str {
        self.body["username"].as_str().unwrap()
    }

    /// The header of a request signed over `challenge`, as the app makes it.
    pub fn sign_change(&self, challenge: &str, method: &str, path: &str, body: &Value) -> String {
        self.sign_bytes(challenge, method, path, body.to_string().as_bytes())
    }

    /// The same over a raw body, empty for a delete.
    pub fn sign_bytes(&self, challenge: &str, method: &str, path: &str, body: &[u8]) -> String {
        let digest = hex::encode(Sha256::digest(body));
        let message = format!("vaultime change v1\n{challenge}\n{method} {path}\n{digest}");
        let signature = hex::encode(self.signer.sign(message.as_bytes()).to_bytes());
        format!("{challenge}.{signature}")
    }

    /// `body` with the login key of the current password `current` and this
    /// account's key id, as a change of keys from a device proves them.
    pub fn proven(&self, mut body: Value, current: &str) -> Value {
        body["current_login_key"] = json!(current);
        body["key_id"] = self.body["key_id"].clone();
        body
    }

    /// What the app of an account of 0.7 sends to move it to these keys,
    /// with the password of 0.7 it was given.
    pub fn upgrade_body(&self, old_password: &str) -> Value {
        let mut body = self.body.clone();
        body["old_password"] = json!(old_password);
        body
    }

    /// The new keys' signature of a move whose body is `body`.
    pub fn signature_of_upgrade(&self, body: &Value) -> String {
        let digest = hex::encode(Sha256::digest(body.to_string().as_bytes()));
        let message = format!("vaultime upgrade v1\n{digest}");
        hex::encode(self.signer.sign(message.as_bytes()).to_bytes())
    }

    /// The signature of the sign-up as the app would make it.
    pub fn signature_of_body(&self) -> String {
        self.signature_as("vaultime signup v1")
    }

    /// The new keys' signature of the body under `label`.
    pub fn signature_as(&self, label: &str) -> String {
        let digest = hex::encode(Sha256::digest(self.body.to_string().as_bytes()));
        let message = format!("{label}\n{digest}");
        hex::encode(self.signer.sign(message.as_bytes()).to_bytes())
    }
}

/// A PC of an account of 0.8 that backs up as the app does: with its own
/// writer key, each backup bringing its ledger one entry on.
pub struct Pc {
    pub name: String,
    /// What it names itself by to the server, the tag of its name unless
    /// told.
    id: String,
    writer: SigningKey,
    account_id: Uuid,
    /// The newest entry of its ledger the server holds, 0 before the account
    /// registered it.
    head: i64,
}

impl Pc {
    pub fn new(name: &str, account_id: Uuid) -> Self {
        let seed: [u8; 32] = Sha256::digest(format!("writer {name}").as_bytes()).into();
        Self {
            name: name.to_owned(),
            id: tag(name),
            writer: SigningKey::from_bytes(&seed),
            account_id,
            head: 0,
        }
    }

    /// Names itself by `id` from now on, keeping its key and its ledger.
    pub fn names_itself(&mut self, id: &str) {
        self.id = id.to_owned();
    }

    pub fn writer_key(&self) -> String {
        hex::encode(self.writer.verifying_key().to_bytes())
    }

    fn entry(&self, sequence: i64) -> String {
        hex::encode(Sha256::digest(
            format!("{} {sequence}", self.name).as_bytes(),
        ))
    }

    /// What the account signs to let this PC write from its first entry on.
    pub fn registration(&self) -> Value {
        json!({
            "ledger_device_id": self.id, "writer_key": self.writer_key(),
            "head_sequence": 1, "head_hash": self.entry(1),
        })
    }

    /// A backup of `content` that brings the ledger one entry on, naming
    /// `blob_ids` as its artwork.
    pub fn backup(&self, content: &[u8], blob_ids: &[String]) -> Value {
        let checksum = hex::encode(Sha256::digest(content));
        let (base, head) = (self.head, self.head + 1);
        let message = format!(
            "vaultime backup v1\n{}\n{}\n{base}:{}\n{head}:{}\n{checksum}",
            self.account_id,
            self.id,
            self.entry(base),
            self.entry(head)
        );
        json!({
            "label": "Evening",
            "checksum": checksum,
            "metadata_json": { "source_device_id": self.id },
            "blob_ids": blob_ids,
            "ledger_device_id": self.id,
            "writer_key": self.writer_key(),
            "base_sequence": base,
            "base_hash": self.entry(base),
            "head_sequence": head,
            "head_hash": self.entry(head),
            "writer_signature": hex::encode(self.writer.sign(message.as_bytes()).to_bytes()),
        })
    }
}

impl Server {
    /// The key the rate limits count the tests' requests under.
    pub fn client(&self) -> LimitKey {
        client_key(&self.state.config, PEER, &HeaderMap::new())
    }

    /// The id of the account `username`.
    pub async fn account_id(&self, username: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM cloud_accounts WHERE username = $1")
            .bind(username)
            .fetch_one(&self.db)
            .await
            .unwrap()
    }

    /// A PC of `account`, not registered yet.
    pub async fn pc(&self, account: &NewAccount, name: &str) -> Pc {
        Pc::new(
            name,
            self.account_id(&account.username().to_lowercase()).await,
        )
    }

    /// Lets `pc` back up, a change `account` signs on the device of `token`.
    pub async fn register_pc(&self, account: &NewAccount, token: &str, pc: &mut Pc) {
        let (status, answer) = self
            .change(
                account,
                token,
                Method::POST,
                "/v2/writers",
                &pc.registration(),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        pc.head = 1;
    }

    /// Creates a backup of `content` of `pc` from the device of `token`.
    pub async fn create_backup(
        &self,
        token: &str,
        pc: &mut Pc,
        content: &[u8],
        blob_ids: &[String],
    ) -> (StatusCode, Value) {
        let (status, answer) = self
            .send(
                Method::POST,
                "/v2/backups",
                Some(token),
                Some(pc.backup(content, blob_ids)),
            )
            .await;
        if status == StatusCode::CREATED {
            pc.head += 1;
        }
        (status, answer)
    }

    /// Sends `content` as the content of the backup `id`.
    pub async fn upload(&self, token: &str, id: &str, content: &[u8]) -> (StatusCode, Value) {
        let (status, bytes) = self
            .raw(
                Method::PUT,
                &format!("/v2/backups/{id}/content"),
                Some(token),
                "application/octet-stream",
                content.to_vec(),
            )
            .await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Backs `content` up as `pc`, registering it first if need be, and
    /// returns the backup's id.
    pub async fn back_up(
        &self,
        account: &NewAccount,
        token: &str,
        pc: &mut Pc,
        content: &[u8],
    ) -> String {
        if pc.head == 0 {
            self.register_pc(account, token, pc).await;
        }
        let (status, created) = self.create_backup(token, pc, content, &[]).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let id = created["id"].as_str().unwrap().to_owned();
        let (status, answer) = self.upload(token, &id, content).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        id
    }

    /// Open sign-ups and the limits of `Config::for_tests`.
    pub fn new(db: PgPool) -> Self {
        Self::with(db, |_| {})
    }

    pub fn with(db: PgPool, adjust: impl FnOnce(&mut Config)) -> Self {
        let backup_root =
            std::env::temp_dir().join(format!("vaultime-api-test-{}", Uuid::new_v4()));
        let mut config = Config {
            open_signups: true,
            backup_root: backup_root.clone(),
            ..Config::for_tests()
        };
        adjust(&mut config);
        let state = AppState {
            config: Arc::new(config),
            db: db.clone(),
            limits: Arc::new(Limits::new()),
        };
        let router = crate::routes::router(state.clone()).layer(MockConnectInfo(PEER));
        Self {
            router,
            db,
            state,
            backup_root,
        }
    }

    /// A connection the server serves under the deadlines of its own
    /// certificate, with room for `buffer` bytes the client has not read.
    pub fn connect(&self, buffer: usize) -> DuplexStream {
        let (client, stream) = tokio::io::duplex(buffer);
        let listener = One(Some(stream));
        tokio::spawn(serve(
            listener,
            self.router(),
            Deadlines::direct(),
            pending(),
        ));
        client
    }

    /// The routes, for a test that sends a request of its own.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (status, bytes) = match body {
            Some(body) => {
                self.raw(
                    method,
                    path,
                    token,
                    "application/json",
                    body.to_string().into_bytes(),
                )
                .await
            }
            None => self.raw(method, path, token, "", Vec::new()).await,
        };
        let answer = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (status, answer)
    }

    /// A request with a body of any type, answered as bytes. It declares its
    /// length, as an app does.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_LENGTH, body.len());
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if !content_type.is_empty() {
            request = request.header(header::CONTENT_TYPE, content_type);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    /// An account of 0.7 named by `email`, with the hash of `OLD_PASSWORD`,
    /// and the session of its app, as a server of 0.7 left them. No route
    /// makes one any more.
    pub async fn old_account(&self, email: &str) -> Session {
        let account_id: Uuid =
            sqlx::query_scalar("INSERT INTO cloud_accounts (username) VALUES ($1) RETURNING id")
                .bind(email)
                .fetch_one(&self.db)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO cloud_account_passwords (account_id, password_hash) VALUES ($1, $2)",
        )
        .bind(account_id)
        .bind(OLD_PASSWORD_HASH)
        .execute(&self.db)
        .await
        .unwrap();
        let config = &self.state.config;
        let refresh = crate::auth::generate_refresh_token().unwrap();
        sqlx::query(
            "INSERT INTO cloud_refresh_tokens (account_id, family_id, token_hash, expires_at)
             VALUES ($1, $2, $3, NOW() + INTERVAL '30 days')",
        )
        .bind(account_id)
        .bind(Uuid::new_v4())
        .bind(crate::auth::hash_refresh_token(
            &refresh,
            &config.refresh_token_pepper,
        ))
        .execute(&self.db)
        .await
        .unwrap();
        let (access, _) = crate::auth::create_access_token(config, account_id, email).unwrap();
        Session { access, refresh }
    }

    /// Signs up an account of 0.8 with `signature` in its header.
    pub async fn sign_up_with_keys(
        &self,
        account: &NewAccount,
        signature: String,
    ) -> (StatusCode, Value) {
        self.send_signed(
            Method::POST,
            "/v2/auth/signup",
            None,
            &account.body,
            signature,
        )
        .await
    }

    /// Signs up `account` and returns the session of its first device.
    pub async fn sign_up_device(&self, account: &NewAccount) -> Session {
        let (status, answer) = self
            .sign_up_with_keys(account, account.signature_of_body())
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        Session::of(&answer)
    }

    /// Signs `account` in on one more device, named `name`.
    pub async fn add_device(&self, account: &NewAccount, name: &str) -> Session {
        let device = json!({
            "client_device_id": tag(name), "device_name": "Vaultime Android",
            "platform": "android", "app_version": "0.8.0",
        });
        let (status, answer) = self.register_device(account, &device).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        Session::of(&answer)
    }

    /// Signs `account` in on `device`, which the sign-in registers.
    pub async fn register_device(
        &self,
        account: &NewAccount,
        device: &Value,
    ) -> (StatusCode, Value) {
        let (status, answer) = self.log_in(account.username(), &account.login_key()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let challenge = answer["challenge"].as_str().unwrap();
        let signature = account.sign_change(challenge, "POST", "/v2/devices/register", device);
        self.send_signed(
            Method::POST,
            "/v2/devices/register",
            None,
            device,
            signature,
        )
        .await
    }

    /// A change from the device of `token`, signed by `account` over a fresh
    /// challenge as the app does it.
    pub async fn change(
        &self,
        account: &NewAccount,
        token: &str,
        method: Method,
        path: &str,
        body: &Value,
    ) -> (StatusCode, Value) {
        let challenge = self.challenge(token).await;
        let signature = account.sign_change(&challenge, method.as_str(), path, body);
        self.send_signed(method, path, Some(token), body, signature)
            .await
    }

    /// Sends a signed request with an empty body, as a delete is.
    pub async fn send_signed_bytes(
        &self,
        method: Method,
        path: &str,
        token: &str,
        signature: String,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header("vaultime-signature", signature)
            .body(Body::empty())
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// `body` to `path` as a change `account` signs on the device of
    /// `token`, over a fresh challenge. No body signs an empty one.
    pub async fn signed(
        &self,
        account: &NewAccount,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Change {
        let challenge = self.challenge(token).await;
        let bytes = body.as_ref().map(Value::to_string).unwrap_or_default();
        let signature = account.sign_bytes(&challenge, method.as_str(), path, bytes.as_bytes());
        Change {
            method,
            path: path.to_owned(),
            body,
            signature,
        }
    }

    /// Sends `change` from the device of `token`, with `id` as its request
    /// id where given.
    pub async fn send_change(&self, change: &Change, token: &str, id: Option<&str>) -> Sent {
        self.request(
            change.method.clone(),
            &change.path,
            (Some(token), Some(&change.signature)),
            change.body.as_ref(),
            id,
        )
        .await
    }

    /// A request with a JSON body, a token, a signature and a request id,
    /// each where given, answered with its headers.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        (token, signature): (Option<&str>, Option<&str>),
        body: Option<&Value>,
        id: Option<&str>,
    ) -> Sent {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(signature) = signature {
            request = request.header("vaultime-signature", signature);
        }
        if let Some(id) = id {
            request = request.header("idempotency-key", format!("\"{id}\""));
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        Sent {
            status,
            headers,
            body,
        }
    }

    /// A challenge for a change the device of `token` signs.
    pub async fn challenge(&self, token: &str) -> String {
        let (status, answer) = self
            .send(Method::GET, "/v2/account/challenge", Some(token), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["challenge"].as_str().unwrap().to_owned()
    }

    /// Deletes `path` from the device of `token`, signed by `account` over a
    /// fresh challenge as the app does it.
    pub async fn delete_signed(
        &self,
        account: &NewAccount,
        token: &str,
        path: &str,
    ) -> (StatusCode, Value) {
        let challenge = self.challenge(token).await;
        let signature = account.sign_bytes(&challenge, "DELETE", path, b"");
        self.send_signed_bytes(Method::DELETE, path, token, signature)
            .await
    }

    pub async fn log_in(&self, username: &str, login_key: &str) -> (StatusCode, Value) {
        let body = json!({ "username": username, "login_key": login_key });
        self.send(Method::POST, "/v2/auth/login", None, Some(body))
            .await
    }

    /// A JSON request that a proxy on this machine passes on from `client`.
    pub async fn send_from(
        &self,
        client: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", client)
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// A JSON request with `signature` in its signature header.
    pub async fn send_signed(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: &Value,
        signature: String,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("vaultime-signature", signature);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    pub async fn refresh(&self, refresh_token: &str) -> (StatusCode, Value) {
        self.send(
            Method::POST,
            "/v1/auth/refresh",
            None,
            Some(json!({ "refresh_token": refresh_token })),
        )
        .await
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.backup_root);
    }
}

/// Waits until a request on this test's database waits for a lock, as one
/// that a transaction of the test holds up.
pub async fn until_held_up(db: &PgPool) {
    for _ in 0..1000 {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'
             )",
        )
        .fetch_one(db)
        .await
        .unwrap();
        if waiting {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no request waited for a lock");
}

/// Waits until no request id is claimed by a request that runs, as once
/// the release of a claim, which runs on a task of its own, went through.
pub async fn until_claims_free(db: &PgPool) {
    for _ in 0..1000 {
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM cloud_replays WHERE state = 'running')",
        )
        .fetch_one(db)
        .await
        .unwrap();
        if !running {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("a claim was never released");
}

/// Makes every delete of a row of `table` fail, as a database that breaks
/// would, until `allow_deletes`.
pub async fn refuse_deletes(db: &PgPool, table: &str) {
    sqlx::query(
        "CREATE OR REPLACE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'deletes refused'; END $$",
    )
    .execute(db)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER refuse BEFORE DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION refuse()"
    )))
    .execute(db)
    .await
    .unwrap();
}

/// Lets deletes of rows of `table` through again.
pub async fn allow_deletes(db: &PgPool, table: &str) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP TRIGGER refuse ON {table}"
    )))
    .execute(db)
    .await
    .unwrap();
}

/// Holds every account as a change of its keys does, with the generation
/// of their keys counted up, until the transaction ends.
pub async fn key_change(db: &PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SELECT id FROM cloud_accounts FOR UPDATE")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE cloud_account_keys SET key_generation = key_generation + 1")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

/// A request body of `content` that says on the first channel when the
/// server reads it and comes once the test sends on the second.
pub fn held_body(content: &'static [u8]) -> (Body, oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (reading, read) = oneshot::channel();
    let (go, went) = oneshot::channel::<()>();
    let body = Body::from_stream(futures_util::stream::once(async move {
        let _ = reading.send(());
        let _ = went.await;
        Ok::<_, std::io::Error>(Bytes::from_static(content))
    }));
    (body, read, go)
}

/// The code and message of an error answer.
pub fn error_of(answer: &Value) -> (&str, &str) {
    (
        answer["error"]["code"].as_str().unwrap_or_default(),
        answer["error"]["message"].as_str().unwrap_or_default(),
    )
}
