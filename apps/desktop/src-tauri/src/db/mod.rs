// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! SQLite access, migrations and repositories.

pub mod connection;
pub mod dangling;
pub mod migrate;
pub mod models;
pub mod repo;
pub mod roles;
pub mod upkeep;
