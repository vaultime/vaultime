// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The copy of the sync folder's key the account's server keeps, sealed
//! with a key from the account key, so the account's devices open the
//! folder without a code. The server never sees the key, see
//! `backup::folder` for the rest.

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};

use super::client::Refusal;
use super::session::Online;
use crate::error::Result;

/// The key of one generation of a sync folder, sealed for the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderKeyCopy {
    pub generation: u32,
    pub key_check: String,
    pub sealed_key: String,
}

fn path(folder: &str) -> String {
    format!("/v2/folder-keys/{folder}")
}

/// The copy the server keeps for the sync folder `folder`, a folder id of
/// hex. None when it keeps none, also on a server without the route.
pub fn fetch(online: &Online, folder: &str) -> Result<Option<FolderKeyCopy>> {
    let answer =
        online.send(|server, token| server.request(Method::GET, &path(folder), Some(token)))?;
    match answer {
        Ok(copy) => Ok(Some(copy)),
        Err(refusal) if refusal.status == StatusCode::NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal.into_error()),
    }
}

/// What the server did with a copy `put` sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
    /// It keeps it.
    Kept,
    /// It turned it down with its message, as it keeps a newer key of that
    /// folder, another key of its generation the copy does not replace, or
    /// the keys of as many folders as an account may keep.
    Refused(String),
    /// It has no such route, as a server of an earlier version.
    Unknown,
}

/// What `put` sends: the copy, and the check of another key of its
/// generation whose copy it replaces.
#[derive(Serialize)]
struct Keeping<'a> {
    #[serde(flatten)]
    copy: &'a FolderKeyCopy,
    #[serde(skip_serializing_if = "Option::is_none")]
    replaces: Option<&'a str>,
}

/// Keeps `copy` for the sync folder `folder` on the server, a change the
/// account signs, in place of the copy of the key of the same generation
/// whose check is `replaces`, which the server swaps in the same change.
pub fn put(
    online: &Online,
    folder: &str,
    copy: &FolderKeyCopy,
    replaces: Option<&str>,
) -> Result<Put> {
    let keeping = Keeping { copy, replaces };
    match online.change::<()>(Method::PUT, &path(folder), Some(&keeping))? {
        Ok(()) => Ok(Put::Kept),
        Err(refusal) if refusal.status == StatusCode::CONFLICT => Ok(Put::Refused(refusal.message)),
        Err(refusal) if refusal.status == StatusCode::NOT_FOUND => Ok(Put::Unknown),
        Err(refusal) => Err(Refusal::into_error(refusal)),
    }
}

/// The key a copy `delete` removes has to be of.
#[derive(Serialize)]
struct Expected<'a> {
    key_check: &'a str,
}

/// Removes the copy the server keeps for the sync folder `folder` while it
/// is of the key whose check is `key_check`, a change the account signs.
/// False when it keeps none, keeps another key's, or has no such route.
pub fn delete(online: &Online, folder: &str, key_check: &str) -> Result<bool> {
    match online.change::<()>(Method::DELETE, &path(folder), Some(&Expected { key_check }))? {
        Ok(()) => Ok(true),
        Err(refusal) if matches!(refusal.status, StatusCode::NOT_FOUND | StatusCode::CONFLICT) => {
            Ok(false)
        }
        Err(refusal) => Err(Refusal::into_error(refusal)),
    }
}
