// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! OS specific process, window and idle detection, controller input, the
//! clock of how long the PC slept, the signals that ask Vaultime to quit
//! and the notices of the login session's end.

pub mod activity;
pub mod clock;
pub mod controller;
#[cfg(target_os = "linux")]
mod front;
#[cfg(target_os = "linux")]
pub(crate) mod gamescope;
pub mod process;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod quit_signals;
#[cfg(target_os = "linux")]
mod raw_input;
#[cfg(target_os = "linux")]
pub mod session_end;
