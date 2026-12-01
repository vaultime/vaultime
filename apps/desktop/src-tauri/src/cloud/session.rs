// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of this device: its tokens and the account key, kept in the
//! system's credential store, never in the page. A request whose token the
//! server refuses renews the sign-in once and goes again, and a renewal the
//! server refuses signs this device out.

use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, TimeDelta, Utc};
use reqwest::blocking::RequestBuilder;
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::client::{Answer, Refusal, Server};
use super::keys::AccountKey;
use crate::constants::TOKEN_RENEWAL_MARGIN_SECS;
use crate::error::{Result, VaultimeError};
use crate::secure_storage;

/// Shown when this device is not signed in.
pub const NOT_SIGNED_IN: &str = "sign in to use cloud backup.";

/// Renewals one at a time, so two requests never spend the same refresh
/// token, which the server takes for a stolen copy.
static RENEWAL: Mutex<()> = Mutex::new(());

/// What the credential store keeps of a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub server: String,
    pub account_id: String,
    pub username: String,
    /// The server's row of this device, which every token is bound to.
    pub device_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

/// Tokens of a session, as the server hands them out.
#[derive(Debug, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Challenge {
    challenge: String,
}

/// Keeps a new sign-in, replacing any before it.
pub fn keep(stored: &Stored, key: &AccountKey) -> Result<()> {
    // The key of an account signed in before stays nowhere.
    if let Some(before) = kept().ok().flatten()
        && before.account_id != stored.account_id
    {
        secure_storage::clear_account_key(&before.account_id)?;
    }
    secure_storage::store_account_key(&stored.account_id, &key.stored())?;
    secure_storage::store_account_session(&to_json(stored)?)
}

/// The sign-in as kept, None while signed out.
pub fn kept() -> Result<Option<Stored>> {
    secure_storage::load_account_session()?
        .map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                VaultimeError::Cloud(format!("the kept sign-in is damaged: {error}"))
            })
        })
        .transpose()
}

/// Forgets the sign-in and the account key on this device.
pub fn forget() -> Result<()> {
    let kept = kept().ok().flatten();
    secure_storage::clear_account_session()?;
    if let Some(kept) = kept {
        secure_storage::clear_account_key(&kept.account_id)?;
    }
    Ok(())
}

/// This device's sign-in, ready for requests.
pub struct Online {
    pub server: Server,
    pub account_id: String,
    pub device_id: String,
    pub key: AccountKey,
    /// The tokens, which a renewal swaps.
    stored: Mutex<Stored>,
}

impl Online {
    /// The sign-in, renewed first when its token is about to run out.
    pub fn open() -> Result<Self> {
        let stored = kept()?.ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
        let key = secure_storage::load_account_key(&stored.account_id)?
            .and_then(|text| AccountKey::from_stored(&text))
            .ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
        let online = Self {
            server: Server::new(&stored.server)?,
            account_id: stored.account_id.clone(),
            device_id: stored.device_id.clone(),
            key,
            stored: Mutex::new(stored),
        };
        let margin = TimeDelta::seconds(TOKEN_RENEWAL_MARGIN_SECS);
        if online.tokens().expires_at <= Utc::now() + margin {
            online.renew()?;
        }
        Ok(online)
    }

    /// Sends what `build` makes with the current token, renewing the
    /// sign-in once when the server refuses the token.
    pub fn send<T: DeserializeOwned>(
        &self,
        build: impl Fn(&Server, &str) -> RequestBuilder,
    ) -> Result<Answer<T>> {
        let answer = self.server.send(build(&self.server, &self.token()))?;
        match answer {
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                self.renew()?;
                self.server.send(build(&self.server, &self.token()))
            }
            answer => Ok(answer),
        }
    }

    /// A JSON request, failing on a refusal.
    pub fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<T> {
        self.send(|server, token| {
            let request = server.request(method.clone(), path, Some(token));
            match body {
                Some(body) => request.json(body),
                None => request,
            }
        })?
        .map_err(Refusal::into_error)
    }

    /// A change to the account, signed by the account key over a challenge
    /// the server hands out for it.
    pub fn change<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<Answer<T>> {
        let signer = self.key.signing_key();
        let attempt = || -> Result<Answer<T>> {
            let challenge: Challenge =
                self.call(Method::GET, "/v2/account/challenge", None::<&()>)?;
            self.server.signed(
                method.clone(),
                path,
                Some(&self.token()),
                body,
                (&challenge.challenge, &signer),
            )
        };
        match attempt()? {
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                self.renew()?;
                attempt()
            }
            answer => Ok(answer),
        }
    }

    pub fn tokens(&self) -> Stored {
        self.stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn token(&self) -> String {
        self.tokens().access_token
    }

    /// Renews the tokens. Another request may have renewed them already, and
    /// then the kept ones are newer than this one's.
    fn renew(&self) -> Result<()> {
        let _turn = RENEWAL.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = self.tokens();
        let kept = kept()?.ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
        if kept.account_id != ours.account_id {
            return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
        }
        if kept.refresh_token != ours.refresh_token {
            *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = kept;
            return Ok(());
        }
        if kept.refresh_expires_at <= Utc::now() {
            forget()?;
            return Err(VaultimeError::SignedOut(
                "your cloud sign-in ran out. Sign in again.".into(),
            ));
        }
        let renewed: Answer<Tokens> = self.server.send(
            self.server
                .request(Method::POST, "/v2/auth/refresh", None)
                .json(&json!({ "refresh_token": kept.refresh_token })),
        )?;
        let tokens = match renewed {
            Ok(tokens) => tokens,
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                forget()?;
                return Err(VaultimeError::SignedOut(refusal.message));
            }
            Err(refusal) => return Err(refusal.into_error()),
        };
        let next = Stored {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            refresh_expires_at: tokens.refresh_expires_at,
            ..kept
        };
        secure_storage::store_account_session(&to_json(&next)?)?;
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = next;
        Ok(())
    }
}

fn to_json(stored: &Stored) -> Result<String> {
    serde_json::to_string(stored)
        .map_err(|error| VaultimeError::Cloud(format!("failed to keep the sign-in: {error}")))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use serde_json::Value;

    use super::*;

    /// A server on this PC that answers each request in turn with one of
    /// `answers`, and hands back the requests it got.
    fn serve(answers: Vec<(&'static str, String)>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = thread::spawn(move || {
            answers
                .into_iter()
                .map(|(status, body)| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0; 4096];
                    loop {
                        let read = stream.read(&mut buffer).unwrap();
                        request.extend_from_slice(&buffer[..read]);
                        let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let length = text
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length: "))
                                .map_or(0, |length| length.trim().parse::<usize>().unwrap());
                            if request.len() >= end + 4 + length {
                                break;
                            }
                        }
                    }
                    write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                    String::from_utf8_lossy(&request).into_owned()
                })
                .collect()
        });
        (address, served)
    }

    fn signed_in(server: &str, expires_in: TimeDelta) -> (Stored, AccountKey) {
        let stored = Stored {
            server: server.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            expires_at: Utc::now() + expires_in,
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        let key = AccountKey::new().unwrap();
        keep(&stored, &key).unwrap();
        (stored, key)
    }

    fn tokens() -> String {
        json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": Utc::now() + TimeDelta::minutes(15),
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
        })
        .to_string()
    }

    #[test]
    fn a_sign_in_to_another_account_forgets_the_key_of_the_one_before() {
        let (stored, _) = signed_in("http://127.0.0.1:9", TimeDelta::minutes(15));
        let other = Stored {
            account_id: "account-2".into(),
            ..stored.clone()
        };
        keep(&other, &AccountKey::new().unwrap()).unwrap();
        assert_eq!(secure_storage::load_account_key("account-1").unwrap(), None);
        assert!(
            secure_storage::load_account_key("account-2")
                .unwrap()
                .is_some()
        );
        // The same account keeps its key.
        keep(&other, &AccountKey::new().unwrap()).unwrap();
        assert!(
            secure_storage::load_account_key("account-2")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_refused_token_is_renewed_once_and_the_request_goes_again() {
        let (address, served) = serve(vec![
            (
                "401 Unauthorized",
                r#"{"error":{"message":"expired"}}"#.into(),
            ),
            ("200 OK", tokens()),
            ("200 OK", r#"{"backup_bytes":1}"#.into()),
        ]);
        signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let storage: Value = online
            .call(Method::GET, "/v2/storage", None::<&()>)
            .unwrap();
        assert_eq!(storage["backup_bytes"], 1);

        let requests = served.join().unwrap();
        assert!(requests[0].contains("Bearer old-access"), "{}", requests[0]);
        assert!(requests[1].starts_with("POST /v2/auth/refresh "));
        assert!(requests[1].contains("old-refresh"));
        assert!(requests[2].contains("Bearer new-access"), "{}", requests[2]);
        let kept = kept().unwrap().unwrap();
        assert_eq!(kept.refresh_token, "new-refresh");
    }

    #[test]
    fn a_token_about_to_run_out_is_renewed_before_the_first_request() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().access_token, "new-access");
        served.join().unwrap();
    }

    #[test]
    fn a_refused_renewal_signs_this_device_out() {
        let (address, served) = serve(vec![
            (
                "401 Unauthorized",
                r#"{"error":{"message":"expired"}}"#.into(),
            ),
            (
                "401 Unauthorized",
                r#"{"error":{"message":"this device was removed from the account"}}"#.into(),
            ),
        ]);
        let (stored, _) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let error = online
            .call::<Value>(Method::GET, "/v2/storage", None::<&()>)
            .unwrap_err();
        assert_eq!(error.kind(), "signed_out");
        assert!(error.to_string().contains("removed"), "{error}");
        assert_eq!(kept().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
        served.join().unwrap();
        assert_eq!(
            Online::open().err().map(|error| error.kind()),
            Some("signed_out")
        );
    }

    #[test]
    fn tokens_another_request_renewed_meanwhile_are_taken_as_they_are() {
        let (address, served) = serve(vec![
            (
                "401 Unauthorized",
                r#"{"error":{"message":"expired"}}"#.into(),
            ),
            ("200 OK", r#"{"backup_bytes":2}"#.into()),
        ]);
        let (stored, key) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let renewed = Stored {
            access_token: "renewed-access".into(),
            refresh_token: "renewed-refresh".into(),
            ..stored
        };
        keep(&renewed, &key).unwrap();
        let storage: Value = online
            .call(Method::GET, "/v2/storage", None::<&()>)
            .unwrap();
        assert_eq!(storage["backup_bytes"], 2);
        let requests = served.join().unwrap();
        assert!(
            requests[1].contains("Bearer renewed-access"),
            "{}",
            requests[1]
        );
    }

    #[test]
    fn a_change_signs_a_challenge_the_server_handed_out() {
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        let (_, key) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let answer: Answer<Value> = online
            .change(Method::DELETE, "/v2/devices/7", None::<&()>)
            .unwrap();
        assert!(answer.is_ok());
        let requests = served.join().unwrap();
        assert!(requests[0].starts_with("GET /v2/account/challenge "));
        let expected = super::super::client::change_signature(
            &key.signing_key(),
            "c1",
            "DELETE",
            "/v2/devices/7",
            b"",
        );
        assert!(
            requests[1].contains(&format!("vaultime-signature: {expected}")),
            "{}",
            requests[1]
        );
    }

    #[test]
    fn signing_out_forgets_the_tokens_and_the_key() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        assert_eq!(kept().unwrap(), Some(stored.clone()));
        forget().unwrap();
        forget().unwrap();
        assert_eq!(kept().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
    }
}
