// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pairing over the network at home: a PC shows a code, a phone or another
//! PC takes it, and from then on the two sync their newest backups directly,
//! each pinning the other's key. Every backup that comes in goes through the
//! merge checks like one from the sync folder.

pub mod code;
pub mod wire;
