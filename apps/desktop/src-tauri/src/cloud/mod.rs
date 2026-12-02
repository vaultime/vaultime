// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud accounts on a Vaultime server the player runs: their keys, the
//! sign-in and the requests to the server. The page sees the server, the
//! account and its devices, never a token or a key.

pub mod account;
pub mod certificate;
pub mod client;
pub mod devices;
#[cfg(test)]
pub(crate) mod fake;
pub mod home;
pub mod keys;
pub mod link;
pub mod session;
