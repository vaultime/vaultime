// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Session tracking: process detection, session lifecycle and active or idle
//! time, where a session lies on the PC's own timeline, the timer for play
//! away, play read from a phone's usage history and the programs seen
//! running outside the library.

pub mod away;
pub mod engine;
pub mod live;
pub mod seen;
pub mod timeline;
pub mod usage;
