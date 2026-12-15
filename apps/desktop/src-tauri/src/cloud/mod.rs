// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud accounts on a Vaultime server the player runs: their keys, the
//! sign-in and the requests to the server. The page sees the server, the
//! account and its devices, never a token or the account key. A recovery
//! key reaches it only to be shown once, and a link only as the text of its
//! QR code, which carries the link's one-time secret.

pub mod account;
pub mod anchor;
pub mod certificate;
pub mod client;
pub mod devices;
#[cfg(test)]
pub(crate) mod fake;
pub mod folder_keys;
pub mod home;
pub mod keys;
pub mod link;
pub mod record;
pub mod session;
pub mod tags;
