// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The devices signed in to the account, with the names they sealed opened.

use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::client::Refusal;
use super::session::Online;
use crate::backup::crypto::open_pc_name;
use crate::constants::CLOUD_DEVICE_LIST_MAX_BYTES;
use crate::error::{Result, VaultimeError};

/// A device signed in to the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CloudDevice {
    pub id: String,
    pub client_device_id: String,
    /// The name it gave itself, once opened, else a label of its platform.
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub registered_at: String,
    pub last_seen_at: String,
    /// Whether it is this device.
    #[serde(default)]
    pub this_device: bool,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(flatten)]
    device: CloudDevice,
    sealed_name: Option<String>,
}

/// The devices of the account, this one marked.
pub fn list(online: &Online) -> Result<Vec<CloudDevice>> {
    let listed: Vec<Listed> = online.list("/v2/devices", CLOUD_DEVICE_LIST_MAX_BYTES)?;
    let key = online.key.names_key();
    Ok(listed
        .into_iter()
        .map(
            |Listed {
                 mut device,
                 sealed_name,
             }| {
                if let Some(name) = sealed_name
                    .as_deref()
                    .and_then(|sealed| open_pc_name(sealed, &key))
                {
                    device.device_name = name;
                }
                device.this_device = device.id == online.device_id;
                device
            },
        )
        .collect())
}

/// Removes a device, which signs it out. Its backups stay.
pub fn remove(online: &Online, id: &str) -> Result<()> {
    // The id names a path, so it has to be a plain uuid.
    let id = uuid::Uuid::parse_str(id)
        .map_err(|_| VaultimeError::Invalid("not a device of the account".into()))?;
    online
        .change::<()>(Method::DELETE, &format!("/v2/devices/{id}"), None::<&()>)?
        .map_err(Refusal::into_error)
}

#[cfg(test)]
mod tests {
    use chrono::{TimeDelta, Utc};
    use serde_json::json;

    use super::*;
    use crate::backup::crypto::seal_pc_name;
    use crate::cloud::fake::serve;
    use crate::cloud::keys::AccountKey;
    use crate::cloud::session::{self, Stored};

    const OTHER: &str = "6f1d3b55-77a4-4a52-9a43-3a3ee1b0f0aa";

    fn signed_in(address: &str, key: &AccountKey) {
        let stored = Stored {
            server: address.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "this-row".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep(&stored, key, crate::cloud::record::Trust::None).unwrap();
    }

    fn row(id: &str, sealed: Option<String>) -> serde_json::Value {
        json!({
            "id": id, "client_device_id": "install", "device_name": "Vaultime Linux Desktop",
            "platform": "linux", "app_version": "0.8.0", "sealed_name": sealed,
            "registered_at": "2026-12-01T10:00:00Z", "last_seen_at": "2026-12-02T10:00:00Z",
        })
    }

    #[test]
    fn lists_devices_marking_this_one() {
        // A name sealed with another key shows the platform's name.
        let key = AccountKey::new().unwrap();
        let foreign = AccountKey::new().unwrap().names_key();
        let rows = json!([
            row(
                "this-row",
                Some(seal_pc_name("Desk", &key.names_key()).unwrap())
            ),
            row(OTHER, Some(seal_pc_name("Deck", &foreign).unwrap())),
        ]);
        let (address, served) = serve(vec![("200 OK", rows.to_string())]);
        signed_in(&address, &key);
        let devices = list(&Online::open().unwrap()).unwrap();
        served.join().unwrap();
        assert_eq!(
            devices
                .iter()
                .map(|device| (device.device_name.as_str(), device.this_device))
                .collect::<Vec<_>>(),
            [("Desk", true), ("Vaultime Linux Desktop", false)]
        );
    }

    #[test]
    fn removal_signs_plain_device_id() {
        // An id that could leave its path is refused.
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let online = Online::open().unwrap();
        assert!(remove(&online, "../backups").is_err());
        remove(&online, OTHER).unwrap();
        let requests = served.join().unwrap();
        assert!(
            requests[1]
                .head
                .starts_with(&format!("DELETE /v2/devices/{OTHER} "))
        );
        assert!(
            requests[1]
                .header("vaultime-signature")
                .is_some_and(|signature| signature.starts_with("c1."))
        );
    }
}
