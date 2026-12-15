// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Row types shared by the repositories and the IPC layer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Game {
    pub id: String,
    pub title: String,
    pub executable_path: Option<String>,
    pub install_folder: Option<String>,
    pub launcher_source: Option<String>,
    pub metadata_json: String,
    pub is_hidden: bool,
    pub created_at: String,
    pub updated_at: String,
    /// The PC this game came from with merged sessions. Empty or this PC's
    /// id for the games of this PC, the only ones the tracker watches.
    pub origin_device_id: Option<String>,
}

/// A game's status from a moment on: `backlog`, `playing`, `on_hold`,
/// `finished`, `dropped`, or `none` when it was cleared.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameStatusChange {
    pub id: String,
    pub game_id: String,
    pub status: String,
    pub changed_at: String,
}

/// A short note the player wrote on a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SessionNote {
    pub session_id: String,
    pub note: String,
    pub updated_at: String,
}

/// Playtime from before Vaultime, imported from a launcher.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct EarlierPlaytime {
    pub game_id: String,
    /// Where it came from, `steam`.
    pub source: String,
    /// The launcher's total at the import.
    pub launcher_minutes: i64,
    /// Runtime Vaultime had tracked for the game before the import.
    pub tracked_before_ms: i64,
    /// The launcher's total without the part Vaultime had tracked.
    pub earlier_ms: i64,
    pub last_played_at: Option<String>,
    pub imported_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameMetadata {
    pub preferred_cover_asset_id: Option<String>,
    /// How the player cut each cover from its original file, by asset id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cover_crops: BTreeMap<String, CropRect>,
    /// Counts only while no other game runs, like a launcher or a game's
    /// client. Its time beside another game is set aside.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steps_aside: bool,
    /// One of the player's favorites, which the library lists apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// The launcher's own id for the game, like the Steam app id, so the same
    /// game can be told apart on another PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_id: Option<String>,
    /// Stands in for a game that sessions name but the
    /// library lacked, see `db::dangling`, until the player renames it or
    /// points it at a program, or a merge brings its row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stand_in: bool,
    /// Fields this version does not know, as a newer one wrote them, kept so
    /// that a write here does not drop them.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// The part of an image that becomes a cover, in fractions of the image width
/// and height. It reaches past the edges when the image was zoomed out to fit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CropRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "CreateGameInput", optional_fields = nullable))]
pub struct CreateGame {
    pub title: String,
    pub executable_path: Option<String>,
    pub install_folder: Option<String>,
    pub launcher_source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "UpdateGameInput", optional_fields = nullable))]
pub struct UpdateGame {
    pub title: Option<String>,
    pub executable_path: Option<String>,
    pub install_folder: Option<String>,
    pub launcher_source: Option<String>,
    pub is_hidden: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameAsset {
    pub id: String,
    pub game_id: String,
    pub asset_type: String,
    pub source: String,
    pub file_path: String,
    pub cache_path: Option<String>,
    pub hash: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Session {
    pub id: String,
    pub game_id: String,
    pub device_id: String,
    pub started_at_wall: String,
    pub ended_at_wall: Option<String>,
    pub elapsed_monotonic_ms: i64,
    /// The record: active, idle and runtime as the session's events hold
    /// them, which the time set aside, the time counted with another copy
    /// and the time counted add up to. They reach the pages as `record_*`,
    /// so a page that sums sessions never takes them for counted time.
    #[serde(rename = "record_active_ms")]
    pub active_ms: i64,
    #[serde(rename = "record_idle_ms")]
    pub idle_ms: i64,
    #[serde(rename = "record_runtime_ms")]
    pub runtime_ms: i64,
    pub integrity_status: String,
    pub closed_cleanly: bool,
    /// Runtime, active and idle time set aside because the game steps aside
    /// for others. Worked out from the play slices, never stored.
    #[serde(default)]
    pub set_aside_ms: i64,
    #[serde(default)]
    pub set_aside_active_ms: i64,
    #[serde(default)]
    pub set_aside_idle_ms: i64,
    /// Runtime, active and idle time that counts with another copy of the
    /// same game, like a linked install or the game on another PC. One game
    /// cannot be played twice at once, so time two copies ran through at
    /// once counts once, shared between them, and a phone's read session
    /// leaves what a copy of its play ranked above it holds to that copy,
    /// see `usage::copies::cut`. Worked out from the play slices, never
    /// stored.
    #[serde(default)]
    pub copy_overlap_ms: i64,
    #[serde(default)]
    pub copy_overlap_active_ms: i64,
    #[serde(default)]
    pub copy_overlap_idle_ms: i64,
    /// The device whose copy holds that time, where one device other than
    /// the session's own holds all of it. Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub copy_overlap_device: Option<String>,
    /// Runtime, active and idle time the session adds to totals: its record
    /// without the time set aside and the time counted with another copy.
    /// Worked out for the pages, never stored.
    #[serde(default)]
    pub counted_runtime_ms: i64,
    #[serde(default)]
    pub counted_active_ms: i64,
    #[serde(default)]
    pub counted_idle_ms: i64,
    /// Whether it is play, as every count of sessions takes it, see
    /// `playtime::games::counts_as_play`. Worked out for the pages, never
    /// stored.
    #[serde(default)]
    pub counts_as_play: bool,
    /// The game the session was recorded with, when it is shown as the game
    /// that one is linked to. Never stored, the session keeps its own game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub recorded_game_id: Option<String>,
    /// The PC whose session was still running when the backup it came with
    /// was made, for a session shown up to its last event, which
    /// `ended_at_wall` then holds. Never stored, the session stays open
    /// until a merge brings its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub still_running_on: Option<String>,
    /// The phone whose read of its usage history holds the session open, as
    /// its game may still come back, for a session shown up to its last
    /// checkpoint, which `ended_at_wall` then holds. Never stored, only that
    /// phone's next read continues or ends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub held_on: Option<String>,
    /// The phone that left a session of its usage read open for good, as a
    /// restore brought it back there or the phone wrote a later copy of its
    /// play, for a session shown up to where it counts, which `ended_at_wall`
    /// then holds. Never stored. Nothing adds to it any more, and the play
    /// after it counts as a session of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub left_open_on: Option<String>,
    /// Whether a restore on that phone left it open. Never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub left_by_a_restore: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SessionEvent {
    pub id: String,
    pub session_id: String,
    pub sequence: i64,
    pub event_type: String,
    pub event_time_wall: String,
    pub event_time_monotonic: Option<i64>,
    pub payload_json: String,
    pub hash_prev: Option<String>,
    pub hash_self: Option<String>,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Device {
    pub id: String,
    pub platform: String,
    pub app_version: String,
    /// The public key the PC signs its ledger with, in hex.
    pub key_id: Option<String>,
    pub registered_at: String,
    /// What the player calls the PC. It starts as the PC's own name, or for
    /// a stand-in, see `db::dangling`, as the one Vaultime gave it.
    pub name: Option<String>,
    /// When sessions of this PC were last merged here. Such sessions can
    /// only be corrected there.
    pub merged_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct BackupSnapshot {
    pub id: String,
    pub created_at: String,
    pub source_device_id: Option<String>,
    pub checksum: String,
    pub remote_path: Option<String>,
    pub restore_point_label: Option<String>,
    /// Set on the entry of failed automatic backups while the system refuses
    /// Vaultime their folder, as macOS does until the player allows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub refused_by_system: Option<bool>,
}
