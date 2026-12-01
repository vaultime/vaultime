// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Signing up, in and out, and the changes a signed-in device makes to its
//! account. Each takes what the player typed and keeps the sign-in in the
//! credential store, and the page learns only whether it worked. Every
//! change the server keeps is signed with the account key.

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::client::{Answer, Refusal, Server};
use super::keys::{AccountKey, KdfSettings, KdfWire, PasswordKeys, RecoveryKey, stretch};
use super::session::{self, Stored, Tokens};
use crate::backup::crypto::seal_pc_name;
use crate::constants::{MIN_PASSWORD_CHARS, MIN_PASSWORD_DISTINCT_CHARS};
use crate::error::{Result, VaultimeError};
use crate::hex;

/// This device as it names itself to the server.
pub struct ThisDevice {
    /// The id this install registers with, the same on every sign-in.
    pub client_device_id: String,
    /// The name the player gave it, sealed so only the account's devices
    /// read it.
    pub name: Option<String>,
}

#[derive(Serialize)]
struct DeviceBody<'a> {
    client_device_id: &'a str,
    device_name: &'static str,
    platform: &'static str,
    app_version: &'static str,
    sealed_name: Option<String>,
}

impl ThisDevice {
    fn body(&self, key: &AccountKey) -> Result<DeviceBody<'_>> {
        Ok(DeviceBody {
            client_device_id: &self.client_device_id,
            device_name: plain_label(),
            platform: std::env::consts::OS,
            app_version: env!("CARGO_PKG_VERSION"),
            sealed_name: self
                .name
                .as_deref()
                .map(|name| seal_pc_name(name, &key.names_key()))
                .transpose()?,
        })
    }
}

/// What the server shows for a device whose name the reader cannot open.
fn plain_label() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Vaultime Windows Desktop",
        "linux" => "Vaultime Linux Desktop",
        "macos" => "Vaultime macOS Desktop",
        "android" => "Vaultime Android Phone",
        _ => "Vaultime Desktop",
    }
}

#[derive(Deserialize)]
struct SessionReply {
    #[serde(flatten)]
    tokens: Tokens,
    account: AccountReply,
    device: DeviceReply,
}

#[derive(Deserialize)]
struct AccountReply {
    id: String,
    username: String,
}

#[derive(Deserialize)]
struct DeviceReply {
    id: String,
}

#[derive(Deserialize)]
struct SignInReply {
    challenge: String,
    password_wrap: String,
    key_id: String,
}

/// A new password: how it is stretched, its login key and the account key
/// it wraps.
#[derive(Serialize)]
struct NewPassword {
    kdf: KdfWire,
    login_key: String,
    password_wrap: String,
    sign_out_others: bool,
}

impl NewPassword {
    fn of(password: &str, key: &AccountKey, sign_out_others: bool) -> Result<Self> {
        if let Some(problem) = new_password_problem(password) {
            return Err(VaultimeError::Invalid(problem));
        }
        let settings = KdfSettings::new()?;
        let keys = stretch(password, &settings)?;
        Ok(Self {
            kdf: settings.wire(),
            login_key: hex::encode(&keys.login_key),
            password_wrap: key.wrap_with_password(&keys, &settings)?,
            sign_out_others,
        })
    }
}

/// Why a new password would be easy to guess, if it would.
pub fn new_password_problem(password: &str) -> Option<String> {
    let mut chars: Vec<char> = password.chars().collect();
    let count = chars.len();
    chars.sort_unstable();
    chars.dedup();
    if count < MIN_PASSWORD_CHARS {
        Some(format!(
            "use at least {MIN_PASSWORD_CHARS} characters for the password. This one has {count}."
        ))
    } else if chars.len() < MIN_PASSWORD_DISTINCT_CHARS {
        Some("this password repeats too few characters. Use more different ones.".into())
    } else {
        None
    }
}

/// Makes an account with new keys and signs this device in. Returns the
/// recovery key to show once.
pub fn sign_up(
    address: &str,
    username: &str,
    password: &str,
    signup_code: Option<&str>,
    device: &ThisDevice,
) -> Result<String> {
    let server = Server::new(address)?;
    let key = AccountKey::new()?;
    let recovery = RecoveryKey::new()?;
    let password = NewPassword::of(password, &key, false)?;
    let body = json!({
        "username": username.trim(),
        "signup_code": signup_code.map(str::trim).filter(|code| !code.is_empty()),
        "kdf": password.kdf,
        "login_key": password.login_key,
        "recovery_login_key": hex::encode(&recovery.login_key()),
        "password_wrap": password.password_wrap,
        "recovery_wrap": key.wrap_with_recovery(&recovery)?,
        "key_id": key.key_id(),
        "signing_key": hex::encode(key.signing_key().verifying_key().as_bytes()),
        "device": device.body(&key)?,
    });
    let reply: SessionReply = server
        .self_signed(
            "/v2/auth/signup",
            None,
            &body,
            ("vaultime signup v1", &key.signing_key()),
        )?
        .map_err(Refusal::into_error)?;
    keep_session(&server, reply, &key)?;
    Ok(recovery.display())
}

/// Signs this device in with the password.
pub fn sign_in(address: &str, username: &str, password: &str, device: &ThisDevice) -> Result<()> {
    let server = Server::new(address)?;
    let (reply, keys, settings) = log_in(&server, username, password)?;
    let key = AccountKey::open_password_wrap(&reply.password_wrap, &keys, &settings, &reply.key_id)
        .ok_or_else(foreign_key)?;
    register(&server, &reply.challenge, &key, device)
}

/// Signs this device out and forgets its keys. The server ends the session
/// when it can be reached.
pub fn sign_out() -> Result<()> {
    if let Some(kept) = session::kept().ok().flatten()
        && let Ok(server) = Server::new(&kept.server)
    {
        let ended: Result<Answer<serde_json::Value>> = server.send(
            server
                .request(Method::POST, "/v2/auth/logout", None)
                .json(&json!({ "refresh_token": kept.refresh_token })),
        );
        if let Err(error) = ended {
            log::warn!("the server did not hear of the sign-out: {error}");
        }
    }
    session::forget()
}

/// Asks the server for the account's settings and its sign-in with the
/// login key `password` gives.
fn log_in(
    server: &Server,
    username: &str,
    password: &str,
) -> Result<(SignInReply, PasswordKeys, KdfSettings)> {
    let username = username.trim();
    let wire: KdfWire = server.call(
        Method::POST,
        "/v2/auth/params",
        None,
        Some(&json!({ "username": username })),
    )?;
    let settings = KdfSettings::from_wire(&wire)?;
    let keys = stretch(password, &settings)?;
    let answer: Answer<SignInReply> = server.send(
        server
            .request(Method::POST, "/v2/auth/login", None)
            .json(&json!({ "username": username, "login_key": hex::encode(&keys.login_key) })),
    )?;
    let reply = answer.map_err(|refusal| {
        if refusal.status != StatusCode::UNAUTHORIZED {
            return refusal.into_error();
        }
        // Accounts of 0.7 are named by an email and have no keys yet.
        let hint = if username.contains('@') {
            " An account made with Vaultime 0.7 moves to this version on a device that is still signed in to it."
        } else {
            ""
        };
        VaultimeError::Invalid(format!("the username or password is wrong.{hint}"))
    })?;
    Ok((reply, keys, settings))
}

/// Registers this device with a challenge of the sign-in and keeps its
/// session.
fn register(server: &Server, challenge: &str, key: &AccountKey, device: &ThisDevice) -> Result<()> {
    let reply: SessionReply = server
        .signed(
            Method::POST,
            "/v2/devices/register",
            None,
            Some(&device.body(key)?),
            (challenge, &key.signing_key()),
        )?
        .map_err(Refusal::into_error)?;
    keep_session(server, reply, key)
}

fn keep_session(server: &Server, reply: SessionReply, key: &AccountKey) -> Result<()> {
    let stored = Stored {
        server: server.address().to_owned(),
        account_id: reply.account.id,
        username: reply.account.username,
        device_id: reply.device.id,
        access_token: reply.tokens.access_token,
        refresh_token: reply.tokens.refresh_token,
        expires_at: reply.tokens.expires_at,
        refresh_expires_at: reply.tokens.refresh_expires_at,
    };
    session::keep(&stored, key)
}

/// The server handed out a key that is not this account's.
fn foreign_key() -> VaultimeError {
    VaultimeError::Cloud("the server sent a key this password does not open.".into())
}

#[cfg(test)]
mod tests {
    use chrono::{TimeDelta, Utc};
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use sha2::{Digest, Sha256};

    use super::super::fake::serve;
    use super::*;

    const PASSWORD: &str = "correct horse battery staple";

    fn device() -> ThisDevice {
        ThisDevice {
            client_device_id: "install-1".into(),
            name: Some("Desk".into()),
        }
    }

    fn session_reply(username: &str) -> String {
        json!({
            "access_token": "access",
            "refresh_token": "refresh",
            "expires_at": Utc::now() + TimeDelta::minutes(15),
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
            "account": { "id": "account-1", "username": username },
            "device": { "id": "device-1" },
        })
        .to_string()
    }

    /// Checks that `header` signs `body` under `label` with `public`.
    fn verify(public: &str, message: &str, signature: &str) {
        let public: [u8; 32] = hex::decode(public).unwrap().try_into().unwrap();
        let signature = Signature::from_slice(&hex::decode(signature).unwrap()).unwrap();
        VerifyingKey::from_bytes(&public)
            .unwrap()
            .verify(message.as_bytes(), &signature)
            .unwrap();
    }

    fn digest(body: &str) -> String {
        hex::encode(&Sha256::digest(body.as_bytes()))
    }

    #[test]
    fn a_new_account_signs_itself_and_keeps_its_sign_in() {
        let (address, served) = serve(vec![("201 Created", session_reply("anna"))]);
        let recovery = sign_up(&address, " Anna ", PASSWORD, Some(" code "), &device()).unwrap();
        assert!(RecoveryKey::parse(&recovery).is_some());

        let requests = served.join().unwrap();
        let sent = requests[0].json();
        assert_eq!(sent["username"], "Anna");
        assert_eq!(sent["signup_code"], "code");
        assert_eq!(sent["device"]["client_device_id"], "install-1");
        assert!(sent["device"]["sealed_name"].is_string());
        let public = sent["signing_key"].as_str().unwrap();
        let signature = requests[0].header("vaultime-signature").unwrap();
        verify(
            public,
            &format!("vaultime signup v1\n{}", digest(&requests[0].body)),
            signature,
        );

        let kept = session::kept().unwrap().unwrap();
        assert_eq!(
            (kept.username.as_str(), kept.device_id.as_str()),
            ("anna", "device-1")
        );
        let online = session::Online::open().unwrap();
        assert_eq!(online.key.key_id(), sent["key_id"].as_str().unwrap());
        // The recovery key the player saves opens the wrap the server keeps.
        let recovery = RecoveryKey::parse(&recovery).unwrap();
        let opened = AccountKey::open_recovery_wrap(
            sent["recovery_wrap"].as_str().unwrap(),
            &recovery,
            sent["key_id"].as_str().unwrap(),
        );
        assert!(opened == Some(online.key));
    }

    #[test]
    fn a_sign_in_opens_the_wrap_and_registers_this_device_over_the_challenge() {
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let keys = stretch(PASSWORD, &settings).unwrap();
        let login = json!({
            "account_id": "account-1",
            "challenge": "c7",
            "password_wrap": key.wrap_with_password(&keys, &settings).unwrap(),
            "key_id": key.key_id(),
        });
        let (address, served) = serve(vec![
            ("200 OK", serde_json::to_string(&settings.wire()).unwrap()),
            ("200 OK", login.to_string()),
            ("200 OK", session_reply("anna")),
        ]);
        sign_in(&address, "anna", PASSWORD, &device()).unwrap();

        let requests = served.join().unwrap();
        assert_eq!(
            requests[1].json()["login_key"],
            hex::encode(&keys.login_key)
        );
        let header = requests[2].header("vaultime-signature").unwrap();
        let (challenge, signature) = header.split_once('.').unwrap();
        assert_eq!(challenge, "c7");
        verify(
            &hex::encode(key.signing_key().verifying_key().as_bytes()),
            &format!(
                "vaultime change v1\nc7\nPOST /v2/devices/register\n{}",
                digest(&requests[2].body)
            ),
            signature,
        );
        assert!(session::Online::open().unwrap().key == key);
    }

    #[test]
    fn weak_settings_from_the_server_never_get_the_password() {
        let weak = json!({ "salt": "00".repeat(16), "memory_kib": 1024, "passes": 1, "lanes": 1 });
        let (address, served) = serve(vec![("200 OK", weak.to_string())]);
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert!(error.to_string().contains("stretch"), "{error}");
        assert_eq!(served.join().unwrap().len(), 1);
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn a_wrong_password_says_so_and_points_old_accounts_to_the_move() {
        let settings = serde_json::to_string(&KdfSettings::new().unwrap().wire()).unwrap();
        let refused = r#"{"error":{"message":"invalid username or password"}}"#.to_owned();
        for (name, hint) in [("anna", false), ("anna@example.com", true)] {
            let (address, _served) = serve(vec![
                ("200 OK", settings.clone()),
                ("401 Unauthorized", refused.clone()),
            ]);
            let error = sign_in(&address, name, PASSWORD, &device()).unwrap_err();
            assert_eq!(error.kind(), "invalid");
            assert_eq!(error.to_string().contains("0.7"), hint, "{error}");
        }
    }

    #[test]
    fn new_passwords_need_length_and_variety() {
        assert!(new_password_problem("short").is_some());
        assert!(new_password_problem(&"ab".repeat(10)).is_some());
        assert!(new_password_problem(PASSWORD).is_none());
        assert!(new_password_problem("\u{1F3AE}a\u{1F3B2}bcdefghijklmn").is_none());
    }

    #[test]
    fn signing_out_ends_the_session_and_forgets_the_keys_even_offline() {
        let (address, served) = serve(vec![("200 OK", r#"{"success":true}"#.into())]);
        let stored = Stored {
            server: address,
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh-1".into(),
            expires_at: Utc::now(),
            refresh_expires_at: Utc::now(),
        };
        session::keep(&stored, &AccountKey::new().unwrap()).unwrap();
        sign_out().unwrap();
        let requests = served.join().unwrap();
        assert_eq!(requests[0].json()["refresh_token"], "refresh-1");
        assert_eq!(session::kept().unwrap(), None);

        // A server that hangs up at once, as a closed port on Windows takes
        // seconds to refuse.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let offline = Stored {
            server: format!("http://{}", listener.local_addr().unwrap()),
            ..stored
        };
        let hung_up = std::thread::spawn(move || drop(listener.accept().unwrap()));
        session::keep(&offline, &AccountKey::new().unwrap()).unwrap();
        sign_out().unwrap();
        hung_up.join().unwrap();
        assert_eq!(session::kept().unwrap(), None);
    }
}
