// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Devices name themselves to the server by a tag the account key makes of
//! their id, the same on every device of the account and meaningless to the
//! server, which never learns a device's id. That matters as installs from
//! before the device id file go by their host name. Rows the server filed
//! under ids in the clear before move to the tags, see `move_listed`.

use std::collections::HashMap;

use hmac::{Hmac, Mac};
use reqwest::Method;
use serde_json::json;
use sha2::Sha256;
use zeroize::Zeroizing;

use super::client::Refusal;
use super::keys::AccountKey;
use super::session::Online;
use crate::constants::{ACCOUNT_KEY_BYTES, DEVICE_TAG_HEX_CHARS};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::Result;
use crate::hex;
use crate::integrity::ledger;

/// Makes the tags of an account.
pub struct Tags {
    key: Zeroizing<[u8; ACCOUNT_KEY_BYTES]>,
}

impl Tags {
    pub fn of(key: &AccountKey) -> Self {
        Self {
            key: key.device_tag_key(),
        }
    }

    /// The tag of `device_id`: an HMAC-SHA256 in lowercase hex.
    pub fn tag(&self, device_id: &str) -> String {
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&*self.key)
            .expect("HMAC takes keys of any length");
        mac.update(device_id.as_bytes());
        hex::encode(&mac.finalize().into_bytes())
    }

    /// Whether `listed`, as the server names a device, is `device_id`: by
    /// its tag, or in the clear on a row from before tags.
    pub fn names(&self, listed: &str, device_id: &str) -> bool {
        listed == device_id || listed == self.tag(device_id)
    }
}

/// Whether `text` has the form of a tag. Same check as the API's.
pub fn is_tag(text: &str) -> bool {
    text.len() == DEVICE_TAG_HEX_CHARS
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The devices this one knows, by their tags, to read what the server names
/// devices by.
pub struct Known {
    tags: Tags,
    by_tag: HashMap<String, String>,
}

impl Known {
    pub fn new(tags: Tags, ids: impl IntoIterator<Item = String>) -> Self {
        let by_tag = ids.into_iter().map(|id| (tags.tag(&id), id)).collect();
        Self { tags, by_tag }
    }

    /// This device and every device the database at `db` holds.
    pub fn of(db: &Database, key: &AccountKey) -> Result<Self> {
        let ids = devices::list_devices(db)?
            .into_iter()
            .map(|device| device.id)
            .chain([ledger::this_device()?]);
        Ok(Self::new(Tags::of(key), ids))
    }

    pub fn tags(&self) -> &Tags {
        &self.tags
    }

    /// Whether `device_id` is one of the devices this one knows.
    pub fn knows(&self, device_id: &str) -> bool {
        self.by_tag.contains_key(&self.tags.tag(device_id))
    }

    /// The id the server's name of a device stands for: the id of a known
    /// tag, or the name itself on a row from before tags. None for the tag
    /// of a device never seen here.
    pub fn id_of<'a>(&'a self, listed: &'a str) -> Option<&'a str> {
        if is_tag(listed) {
            self.by_tag.get(listed).map(String::as_str)
        } else {
            Some(listed)
        }
    }
}

/// Moves what the server filed under `ids`, ids in the clear it listed, to
/// their tags, a change the account signs. Only ids the server named are
/// sent, so it learns none it did not hold.
pub fn move_listed(online: &Online, ids: &[&str]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let tags = Tags::of(&online.key);
    let moves: Vec<_> = ids
        .iter()
        .map(|id| json!({ "device_id": id, "tag": tags.tag(id) }))
        .collect();
    online
        .change::<()>(Method::POST, "/v2/tags", Some(&json!({ "tags": moves })))?
        .map_err(Refusal::into_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_same_per_account() {
        let key = AccountKey::new().unwrap();
        let tag = Tags::of(&key).tag("KIMS-PC");
        assert!(is_tag(&tag), "{tag}");
        assert!(!tag.contains("KIMS"));
        assert_eq!(Tags::of(&key.clone()).tag("KIMS-PC"), tag);
        assert_ne!(Tags::of(&key).tag("DECK"), tag);
        assert_ne!(Tags::of(&AccountKey::new().unwrap()).tag("KIMS-PC"), tag);
    }

    #[test]
    fn tags_read_back_as_ids() {
        let key = AccountKey::new().unwrap();
        let known = Known::new(Tags::of(&key), ["desk".to_owned()]);
        let stranger = Tags::of(&key).tag("deck");
        assert_eq!(known.id_of(&Tags::of(&key).tag("desk")), Some("desk"));
        assert_eq!(known.id_of("laptop"), Some("laptop"), "a row of before");
        assert_eq!(known.id_of(&stranger), None);
        assert!(known.tags().names(&stranger, "deck"));
        assert!(known.tags().names("deck", "deck"));
        assert!(!known.tags().names(&stranger, "desk"));
        assert!(known.knows("desk") && !known.knows("deck"));
    }
}
