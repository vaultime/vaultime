// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tauri IPC command handlers.
//!
//! On a desktop every command starts on the command lane, a thread of its
//! own that takes them in the order they reach the core, see `command_lane`.
//! Commands that read the database or the disk use `#[tauri::command(async)]`,
//! so they run beside the lane and never hold up the commands after them, not
//! even while another thread holds the database. Small writes are not async,
//! so the lane runs them one at a time in the order they reach the core,
//! and a change sent once another answered wins over it. Cloud transfers,
//! pairings and syncs with paired devices, the network checks of a phone
//! and every step that reads a key as the player asked, which may have the
//! OS credential store ask them, run on the blocking pool, see
//! `on_blocking_pool`. A read of the store that never asks runs where its
//! command runs.

use crate::error::VaultimeError;

pub mod account;
pub mod app;
pub mod backups;
pub mod cloud;
pub mod discovery;
pub mod games;
pub mod link;
pub mod pairing;
pub mod pcs;
pub mod playtime;
pub mod sessions;
pub mod sync_folder;
#[cfg(desktop)]
pub mod window;

/// Runs work that waits on the network, the player or the OS credential
/// store on the blocking pool. A command marked async runs on a worker of
/// the async runtime, which every other async command answers on, and
/// reqwest's blocking client must not run there at all: debug builds panic.
pub(crate) async fn on_blocking_pool<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| VaultimeError::Cloud(format!("the task stopped: {error}")))?
}
