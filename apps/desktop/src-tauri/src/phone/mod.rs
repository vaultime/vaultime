// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone app on top of the core. It never sees a game run but reads
//! what was played from the usage history, and its page says what the
//! desktop shows in message boxes. The core it opens is the process's one,
//! which tests check on every platform.

#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(mobile)]
pub(crate) mod app;
#[cfg(mobile)]
pub(crate) mod bars;
#[cfg(mobile)]
pub(crate) mod documents;
#[cfg(mobile)]
pub(crate) mod network;
#[cfg(mobile)]
pub(crate) mod notices;
#[cfg(test)]
pub(crate) mod pass;
pub(crate) mod shared;
pub(crate) mod side;
#[cfg(mobile)]
pub(crate) mod usage;
