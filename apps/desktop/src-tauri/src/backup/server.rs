// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The health check of the cloud server the player set up. The page reaches
//! the server only through the core, so its content security policy names no
//! outside address.

use log::warn;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};

use super::remote::{USER_AGENT, checked_base_url};
use crate::cloud::certificate;
use crate::cloud::client::{answer_wait, read_within};
use crate::constants::{CLOUD_ANSWER_MAX_BYTES, SIGN_IN_VERSION};
use crate::error::{Result, VaultimeError};

/// A Vaultime server, as its health check describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "CloudServerInfo"))]
pub struct ServerInfo {
    /// The address requests go to, without a trailing slash.
    pub address: String,
    /// Whether the server takes new accounts.
    pub signups_open: bool,
    /// Whether a new account needs the code the operator set.
    pub signup_code_required: bool,
}

#[derive(Deserialize)]
struct Health {
    service: String,
    #[serde(default)]
    signups_open: bool,
    /// Servers before 0.7.1 send none.
    #[serde(default)]
    signup_code_required: bool,
    /// Servers before 0.8 send none.
    #[serde(default)]
    sign_in: u32,
}

/// Checks that a Vaultime server answers at `address`.
pub fn check(address: &str) -> Result<ServerInfo> {
    let address = checked_base_url(&typed_address(address))?;
    let not_vaultime =
        || VaultimeError::Cloud("no Vaultime server answers at that address.".into());
    let (tls, refused) = certificate::tls_for(&address, None)?;
    let response = client(tls)?
        .get(format!("{address}/healthz"))
        .send()
        .map_err(|error| {
            warn!("no answer to the health check of {address}: {error}");
            refused.explain(if error.is_timeout() {
                VaultimeError::Cloud("the server took too long to answer. Try again later.".into())
            } else {
                VaultimeError::Offline(
                    "could not reach the server. Check the address and your connection.".into(),
                )
            })
        })?;
    if !response.status().is_success() {
        return Err(not_vaultime());
    }
    let health: Health =
        read_within(response, CLOUD_ANSWER_MAX_BYTES).map_err(|_| not_vaultime())?;
    // The name the server gives in its health check.
    if health.service != "vaultime-api" {
        return Err(not_vaultime());
    }
    if health.sign_in < SIGN_IN_VERSION {
        return Err(VaultimeError::Cloud(
            "this server runs an older Vaultime. Its owner needs to update it first.".into(),
        ));
    }
    Ok(ServerInfo {
        address,
        signups_open: health.signups_open,
        signup_code_required: health.signup_code_required,
    })
}

/// An address typed without a scheme means https.
pub(crate) fn typed_address(address: &str) -> String {
    let address = address.trim();
    if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    }
}

fn client(tls: rustls::ClientConfig) -> Result<Client> {
    Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(answer_wait(0, CLOUD_ANSWER_MAX_BYTES))
        // The API never redirects, and a redirect would take the body along.
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .map_err(|error| VaultimeError::Cloud(format!("failed to build HTTP client: {error}")))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// A server on this PC that answers one request with `status`, any extra
    /// `headers` and `body`, and hands back the request it got.
    fn answer_once(
        status: &str,
        headers: &'static str,
        body: &'static str,
    ) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let status = status.to_string();
        let served = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
            }
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (address, served)
    }

    #[test]
    fn server_says_if_signups_open() {
        let (address, served) = answer_once(
            "200 OK",
            "",
            r#"{"status":"ok","service":"vaultime-api","signups_open":true,"sign_in":2}"#,
        );
        let info = check(&format!("{address}/")).unwrap();
        assert_eq!(info.address, address, "the trailing slash goes");
        assert!(info.signups_open);
        assert!(
            !info.signup_code_required,
            "a server that names no code needs none"
        );
        assert!(served.join().unwrap().starts_with("GET /healthz "));
    }

    #[test]
    fn server_says_if_code_needed() {
        let (address, _served) = answer_once(
            "200 OK",
            "",
            r#"{"status":"ok","service":"vaultime-api","signups_open":true,"signup_code_required":true,"sign_in":2}"#,
        );
        assert!(check(&address).unwrap().signup_code_required);
    }

    #[test]
    fn old_server_named_as_older() {
        // A server of Vaultime 0.7, which names no sign in version.
        let (address, _served) = answer_once(
            "200 OK",
            "",
            r#"{"status":"ok","service":"vaultime-api","signups_open":true}"#,
        );
        let error = check(&address).unwrap_err().to_string();
        assert!(error.contains("older Vaultime"), "{error}");
    }

    #[test]
    fn other_server_not_taken() {
        // A server that answers the health check but is no Vaultime server.
        let (address, _served) = answer_once("200 OK", "", r#"{"status":"ok","service":"nginx"}"#);
        let error = check(&address).unwrap_err().to_string();
        assert!(error.contains("no Vaultime server"), "{error}");
    }

    #[test]
    fn long_health_not_taken() {
        // A health check as one, padded past the largest answer.
        let padding = " ".repeat(CLOUD_ANSWER_MAX_BYTES);
        let body = format!(
            r#"{{"status":"ok","service":"vaultime-api","signups_open":true,"sign_in":2}}{padding}"#
        );
        let (address, _served) = answer_once("200 OK", "", body.leak());
        let error = check(&address).unwrap_err().to_string();
        assert!(error.contains("no Vaultime server"), "{error}");
    }

    #[test]
    fn plain_http_only_here() {
        // Plain http works only for a server on this PC.
        let error = check("http://nas.local:8080").unwrap_err().to_string();
        assert!(error.contains("https"), "{error}");
        assert_eq!(
            typed_address(" nas.example.com/vaultime "),
            "https://nas.example.com/vaultime"
        );
        assert_eq!(
            typed_address("http://localhost:8080"),
            "http://localhost:8080"
        );
    }
}
