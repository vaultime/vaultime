// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of this device: its tokens and the account key, kept in the
//! system's credential store, never in the page. A request whose token the
//! server refuses renews the sign-in once and goes again, and a renewal the
//! server refuses signs this device out. Work in the background renews only
//! while the store can keep the new tokens without asking.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, TimeDelta, Utc};
use reqwest::blocking::{RequestBuilder, Response};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use super::client::{Answer, Refusal, Server, read_answer};
use super::keys::AccountKey;
use crate::backup::remote::checked_base_url;
use crate::constants::TOKEN_RENEWAL_MARGIN_SECS;
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, Secret, SecretText};

/// Shown when this device is not signed in.
pub const NOT_SIGNED_IN: &str = "sign in to use cloud backup.";

/// Renewals one at a time, so two requests never spend the same refresh
/// token, which the server takes for a stolen copy.
static RENEWAL: Mutex<()> = Mutex::new(());

/// Held over every write of the sign-in, so a renewal that ends late never
/// writes over a sign-out or another sign-in.
static WRITES: Mutex<()> = Mutex::new(());

fn writes() -> MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Set once a renewal brought tokens that look run out by this device's
/// clock, which then runs ahead of the server's. Every token would look run
/// out at once, so from then on only the server's refusal renews one.
#[cfg(not(test))]
fn clock_ahead() -> &'static AtomicBool {
    static CLOCK_AHEAD: AtomicBool = AtomicBool::new(false);
    &CLOCK_AHEAD
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn clock_ahead() -> &'static AtomicBool {
    thread_local! {
        static CLOCK_AHEAD: &'static AtomicBool = Box::leak(Box::default());
    }
    CLOCK_AHEAD.with(|flag| *flag)
}

/// Whether the access token of `stored` runs out soon by this device's clock.
fn runs_out_soon(stored: &Stored) -> bool {
    stored.expires_at <= Utc::now() + TimeDelta::seconds(TOKEN_RENEWAL_MARGIN_SECS)
}

/// What the credential store keeps of a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub server: String,
    pub account_id: String,
    pub username: String,
    /// The server's row of this device, which every token is bound to.
    pub device_id: String,
    pub access_token: SecretText,
    pub refresh_token: SecretText,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

/// Tokens of a session, as the server hands them out.
#[derive(Debug, Deserialize)]
pub struct Tokens {
    pub access_token: SecretText,
    pub refresh_token: SecretText,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Challenge {
    challenge: String,
}

/// Keeps a new sign-in, replacing any before it.
pub fn keep(stored: &Stored, key: &AccountKey) -> Result<()> {
    let _writes = writes();
    // The key of an account signed in before stays nowhere.
    if let Some(before) = kept().ok().flatten()
        && before.account_id != stored.account_id
    {
        secure_storage::clear_account_key(&before.account_id)?;
    }
    secure_storage::store_account_key(&stored.account_id, &key.stored())?;
    secure_storage::store_account_session(&to_json(stored)?)?;
    crate::backup::folder::forget_shared();
    Ok(())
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

/// Reads the sign-in, its key and the certificate trusted for its server as
/// the player asked, which may have the store ask to unlock it, so work in
/// the background finds them for the rest of the run. Says whether this
/// device is signed in.
pub fn unlock() -> Result<bool> {
    let Some(kept) = kept()? else {
        return Ok(false);
    };
    secure_storage::load_account_key(&kept.account_id)?;
    secure_storage::load_server_certificate(&checked_base_url(&kept.server)?)?;
    Ok(true)
}

/// Forgets the sign-in and the account key on this device. Returns the
/// sign-in it forgot, for the server to end.
pub fn forget() -> Result<Option<Stored>> {
    let _writes = writes();
    forget_kept()
}

/// The same, for a caller that holds `WRITES`.
fn forget_kept() -> Result<Option<Stored>> {
    let kept = kept().ok().flatten();
    secure_storage::clear_account_session()?;
    if let Some(kept) = &kept {
        secure_storage::clear_account_key(&kept.account_id)?;
    }
    crate::backup::folder::forget_shared();
    Ok(kept)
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
        let writes = writes();
        let stored = kept()?.ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
        let Some(key) = secure_storage::load_account_key(&stored.account_id)?
            .and_then(|text| AccountKey::from_stored(&text))
        else {
            // A sign-in without its key opens nothing, so the page shows this
            // device signed out instead of failing every call.
            forget_kept()?;
            return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
        };
        drop(writes);
        let online = Self {
            server: Server::new(&stored.server)?,
            account_id: stored.account_id.clone(),
            device_id: stored.device_id.clone(),
            key,
            stored: Mutex::new(stored),
        };
        if !clock_ahead().load(Ordering::Relaxed) && runs_out_soon(&online.tokens()) {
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
        read_answer(self.exchange(|server, token| Ok(build(server, token)))?)
    }

    /// The same for an answer read as it comes, like a download, or a
    /// request `build` may fail to make, like the upload of a file.
    pub fn exchange(
        &self,
        build: impl Fn(&Server, &str) -> Result<RequestBuilder>,
    ) -> Result<Answer<Response>> {
        let answer = self.server.exchange(build(&self.server, &self.token())?)?;
        match answer {
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                self.renew()?;
                self.server.exchange(build(&self.server, &self.token())?)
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
        self.change_with(method, path, body, None)
    }

    /// The same for a change the server makes once, failing with `lost`
    /// when its answer got lost, see `Server::send_once`.
    pub fn change_once<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
        lost: &str,
    ) -> Result<Answer<T>> {
        self.change_with(method, path, body, Some(lost))
    }

    fn change_with<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
        lost: Option<&str>,
    ) -> Result<Answer<T>> {
        let signer = self.key.signing_key();
        let attempt = || -> Result<Answer<T>> {
            let challenge: Challenge =
                self.call(Method::GET, "/v2/account/challenge", None::<&()>)?;
            let request = self.server.signed_request(
                method.clone(),
                path,
                Some(&*self.token()),
                body,
                (&challenge.challenge, &signer),
            )?;
            match lost {
                Some(lost) => self.server.send_once(request, lost),
                None => self.server.send(request),
            }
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

    fn token(&self) -> SecretText {
        self.tokens().access_token
    }

    /// Renews the tokens. Another request may have renewed them already, and
    /// then the kept ones are newer than this one's. A sign-out or another
    /// sign-in while the answer was on its way stays, and the server ends
    /// the tokens it handed out.
    fn renew(&self) -> Result<()> {
        let _turn = RENEWAL.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = self.tokens();
        let presented = kept()?.ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
        if presented.account_id != ours.account_id {
            return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
        }
        if presented.refresh_token != ours.refresh_token {
            *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = presented;
            return Ok(());
        }
        // A renewal spends the refresh token, so work in the background
        // renews only while the store can keep the new one without asking.
        if secure_storage::is_quiet() && !secure_storage::account_session_open()? {
            return Err(secure_storage::locked());
        }
        // The server says when the sign-in ran out, as this device's clock
        // may be set ahead.
        let renewed: Answer<Tokens> = self.server.send(
            self.server
                .request(Method::POST, "/v2/auth/refresh", None)
                .json(&json!({ "refresh_token": presented.refresh_token })),
        )?;
        let writes = writes();
        let still_kept = once_more(kept)?.is_some_and(|now| {
            now.account_id == presented.account_id && now.refresh_token == presented.refresh_token
        });
        let tokens = match renewed {
            Ok(tokens) if still_kept => tokens,
            Ok(tokens) => {
                drop(writes);
                end_on_server(&self.server, "/v2/auth/logout", &tokens.refresh_token);
                return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
            }
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                if still_kept {
                    forget_kept()?;
                }
                return Err(VaultimeError::SignedOut(refusal.message));
            }
            Err(refusal) => return Err(refusal.into_error()),
        };
        let next = Stored {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            refresh_expires_at: tokens.refresh_expires_at,
            ..presented
        };
        if runs_out_soon(&next) && !clock_ahead().swap(true, Ordering::Relaxed) {
            log::warn!(
                "this device's clock runs ahead of the cloud server's, so the sign-in is renewed only when the server asks"
            );
        }
        // This request goes on with the new tokens even when the store fails.
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = next.clone();
        let json = to_json(&next)?;
        if let Err(error) = once_more(|| secure_storage::store_account_session(&json)) {
            log::warn!("the renewed sign-in was not kept, so only this request uses it: {error}");
        }
        drop(writes);
        Ok(())
    }
}

/// Runs `step` on the credential store once more when it fails. A renewal
/// whose new tokens are lost keeps the old refresh token, which signs this
/// device out once the server's short grace for it ran out.
fn once_more<T>(step: impl Fn() -> Result<T>) -> Result<T> {
    step().or_else(|error| {
        log::warn!("the credential store failed during a renewal, trying once more: {error}");
        step()
    })
}

/// Tells the server at `path` that the sign-in of `refresh_token` ended, as
/// far as it can be reached.
pub(super) fn end_on_server(server: &Server, path: &str, refresh_token: &str) {
    let ended: Result<Answer<serde_json::Value>> = server.send(
        server
            .request(Method::POST, path, None)
            .json(&json!({ "refresh_token": refresh_token })),
    );
    if let Err(error) = ended {
        log::warn!("the server did not hear of the sign-out: {error}");
    }
}

fn to_json(stored: &Stored) -> Result<Secret> {
    serde_json::to_string(stored)
        .map(Zeroizing::new)
        .map_err(|error| VaultimeError::Cloud(format!("failed to keep the sign-in: {error}")))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::fake::{Request, serve, serve_with};
    use super::*;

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
        tokens_until(Utc::now() + TimeDelta::minutes(15))
    }

    fn tokens_until(expires_at: DateTime<Utc>) -> String {
        json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": expires_at,
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
        })
        .to_string()
    }

    fn expired() -> (&'static str, String) {
        (
            "401 Unauthorized",
            r#"{"error":{"message":"expired"}}"#.into(),
        )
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
            expired(),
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
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer old-access")
        );
        assert!(requests[1].head.starts_with("POST /v2/auth/refresh "));
        assert_eq!(requests[1].json()["refresh_token"], "old-refresh");
        assert_eq!(
            requests[2].header("authorization"),
            Some("Bearer new-access")
        );
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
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
    fn a_clock_set_ahead_still_asks_the_server_to_renew() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        let (stored, key) = signed_in(&address, TimeDelta::seconds(5));
        let ahead = Stored {
            refresh_expires_at: Utc::now() - TimeDelta::days(1),
            ..stored
        };
        keep(&ahead, &key).unwrap();
        assert_eq!(Online::open().unwrap().tokens().access_token, "new-access");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
        served.join().unwrap();
    }

    #[test]
    fn renewed_tokens_are_kept_through_a_credential_store_that_fails_once() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::fail_next(1, false);
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().refresh_token, "new-refresh");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
        served.join().unwrap();
    }

    #[test]
    fn renewed_tokens_serve_the_request_when_the_credential_store_fails_twice() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::fail_next(2, false);
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().access_token, "new-access");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "old-refresh");
        served.join().unwrap();
    }

    #[test]
    fn a_clock_far_ahead_renews_once_and_then_when_the_server_asks() {
        // Fresh tokens of a server whose clock runs a day behind this one's.
        let behind = || ("200 OK", tokens_until(Utc::now() - TimeDelta::days(1)));
        let storage = || ("200 OK", r#"{"backup_bytes":1}"#.to_owned());
        let (address, served) = serve(vec![
            behind(),
            storage(),
            storage(),
            expired(),
            behind(),
            storage(),
        ]);
        signed_in(&address, -TimeDelta::days(1));
        for _ in 0..3 {
            Online::open()
                .unwrap()
                .call::<Value>(Method::GET, "/v2/storage", None::<&()>)
                .unwrap();
        }
        let requests = served.join().unwrap();
        let sent: Vec<&str> = requests
            .iter()
            .map(|request| request.head.split(" HTTP/").next().unwrap())
            .collect();
        assert_eq!(
            sent,
            [
                "POST /v2/auth/refresh",
                "GET /v2/storage",
                "GET /v2/storage",
                "GET /v2/storage",
                "POST /v2/auth/refresh",
                "GET /v2/storage",
            ]
        );
    }

    #[test]
    fn a_refused_renewal_signs_this_device_out() {
        let (address, served) = serve(vec![
            expired(),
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

    /// Opens a sign-in about to run out, while `meanwhile` changes the kept
    /// one before the server's answer to the renewal comes. Hands back what
    /// the open did and what the server heard.
    fn renewed_while(
        answers: Vec<(&'static str, String)>,
        meanwhile: impl FnOnce() + Send + 'static,
    ) -> (Result<Online>, Vec<Request>) {
        let secrets = secure_storage::shared();
        let mut meanwhile = Some(meanwhile);
        let (address, served) = serve_with(answers, move |index| {
            if let (0, Some(change)) = (index, meanwhile.take()) {
                secure_storage::share(secrets.clone());
                change();
            }
        });
        signed_in(&address, TimeDelta::seconds(5));
        let opened = Online::open();
        (opened, served.join().unwrap())
    }

    #[test]
    fn a_renewal_that_ends_after_a_sign_out_ends_its_new_tokens_too() {
        let ended = ("200 OK", r#"{"success":true}"#.to_owned());
        let (opened, requests) = renewed_while(vec![("200 OK", tokens()), ended], || {
            forget().unwrap();
        });
        assert_eq!(opened.err().map(|error| error.kind()), Some("signed_out"));
        assert!(requests[1].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[1].json()["refresh_token"], "new-refresh");
        assert_eq!(kept().unwrap(), None);
    }

    #[test]
    fn a_renewal_that_ends_after_another_sign_in_leaves_it_alone() {
        let ended = ("200 OK", r#"{"success":true}"#.to_owned());
        for answers in [vec![("200 OK", tokens()), ended], vec![expired()]] {
            let other = Stored {
                account_id: "account-2".into(),
                refresh_token: "other-refresh".into(),
                ..signed_in("https://cloud.example.com", TimeDelta::minutes(15)).0
            };
            let key = AccountKey::new().unwrap();
            let signed_in_again = (other.clone(), key.clone());
            let (opened, _) = renewed_while(answers, move || {
                keep(&signed_in_again.0, &signed_in_again.1).unwrap();
            });
            assert_eq!(opened.err().map(|error| error.kind()), Some("signed_out"));
            assert_eq!(kept().unwrap(), Some(other));
            assert_eq!(
                secure_storage::load_account_key("account-2").unwrap(),
                Some(key.stored())
            );
        }
    }

    #[test]
    fn tokens_another_request_renewed_meanwhile_are_taken_as_they_are() {
        let (address, served) = serve(vec![expired(), ("200 OK", r#"{"backup_bytes":2}"#.into())]);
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
        assert_eq!(
            requests[1].header("authorization"),
            Some("Bearer renewed-access")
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
        assert!(requests[0].head.starts_with("GET /v2/account/challenge "));
        let expected = super::super::client::change_signature(
            &key.signing_key(),
            "c1",
            "DELETE",
            "/v2/devices/7",
            b"",
        );
        assert_eq!(
            requests[1].header("vaultime-signature"),
            Some(expected.as_str())
        );
    }

    #[test]
    fn a_sign_in_whose_key_is_gone_is_forgotten() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        secure_storage::clear_account_key(&stored.account_id).unwrap();
        let error = Online::open().err().unwrap();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert_eq!(kept().unwrap(), None);
    }

    #[test]
    fn background_reads_unlocked_sign_in() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        // A new run, whose store stays locked to the background.
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        let open = || {
            secure_storage::quietly(Online::open)
                .err()
                .map(|error| error.kind())
        };
        assert_eq!(open(), Some("locked"));
        assert_eq!(secure_storage::quietly(kept).unwrap_err().kind(), "locked");
        assert!(unlock().unwrap());
        assert_eq!(open(), None);
        assert_eq!(secure_storage::quietly(kept).unwrap(), Some(stored));
        secure_storage::lock_quietly(false);
    }

    #[test]
    fn background_renewal_needs_open_store() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        assert!(unlock().unwrap());
        // The refresh token stays unspent while the store would ask.
        assert_eq!(
            secure_storage::quietly(Online::open)
                .err()
                .map(|error| error.kind()),
            Some("locked")
        );
        secure_storage::lock_quietly(false);
        let online = secure_storage::quietly(Online::open).unwrap();
        assert_eq!(online.tokens().refresh_token, "new-refresh");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
        // The server heard only the renewal that the store could keep.
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn signing_out_forgets_the_tokens_and_the_key() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        assert_eq!(kept().unwrap(), Some(stored.clone()));
        assert_eq!(forget().unwrap(), Some(stored.clone()));
        assert_eq!(forget().unwrap(), None);
        assert_eq!(kept().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
    }
}
