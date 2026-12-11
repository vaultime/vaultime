// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A PC for tests of backups that go from one PC to another.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, TimeDelta, Utc};
use ed25519_dalek::SigningKey;
use rusqlite::params;
use serde_json::json;

use super::export_local_backup;
use super::merge::{self, GameChoice, MergePreview, MergeSummary};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE};
use crate::db::connection::Database;
use crate::db::models::CreateGame;
use crate::db::repo::sessions::{self, Checkpoint};
use crate::db::repo::{devices, games, map_db};
use crate::error::Result;
use crate::integrity::{self, STATUS_LOCAL, ledger};
use crate::playtime::slices;
use crate::test_support::Scratch;

pub(crate) use crate::test_support::MINUTE;

/// Writes a database with every migration applied to `path`, the bytes of
/// one migrated once a run, as the migrations take half of a PC's setup.
fn migrated_into(path: &Path) {
    static MIGRATED: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = MIGRATED.get_or_init(|| {
        let folder = crate::test_support::scratch("migrated");
        fs::create_dir_all(&*folder).unwrap();
        let file = folder.join(DATABASE_FILE);
        Database::open_in_memory()
            .unwrap()
            .with_conn(|conn| {
                conn.execute("VACUUM INTO ?1", [file.to_string_lossy()])
                    .map_err(map_db)?;
                Ok(())
            })
            .unwrap();
        fs::read(&file).unwrap()
    });
    fs::write(path, bytes).unwrap();
}

/// One PC with a library, a ledger and a key of its own.
pub(crate) struct Pc {
    pub(crate) context: AppContext,
    pub(crate) db: Database,
    pub(crate) assets: AssetManager,
    pub(crate) me: (SigningKey, String),
    /// Last, so the database has closed when the folder goes.
    _folder: Scratch,
}

impl Pc {
    pub(crate) fn new(device: &str) -> Self {
        let folder = crate::test_support::scratch(&format!("merge-{device}"));
        let app_dir = folder.to_path_buf();
        fs::create_dir_all(&app_dir).unwrap();
        migrated_into(&app_dir.join(DATABASE_FILE));
        let pc = Self {
            db: Database::open(&app_dir.join(DATABASE_FILE)).unwrap(),
            assets: AssetManager::new(app_dir.join(ASSET_CACHE_DIR)),
            context: AppContext {
                app_dir,
                device_id: device.into(),
                app_version: "0.4.0".into(),
            },
            me: ledger::test_pc(device),
            _folder: folder,
        };
        pc.act();
        devices::ensure_device(&pc.db, device, "linux", "0.4.0").unwrap();
        devices::describe_this_device(&pc.db, device, &ledger::key_id().unwrap(), device).unwrap();
        pc.db
            .with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        pc
    }

    /// A phone, which counts its games from the usage history.
    pub(crate) fn phone(device: &str) -> Self {
        let phone = Self::new(device);
        phone
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE devices SET platform = 'android' WHERE id = ?1",
                    [device],
                )?;
                Ok(())
            })
            .unwrap();
        phone
    }

    pub(crate) fn act(&self) {
        ledger::act_as(Some(&self.me));
    }

    /// The player picks the app `package` as a game on this phone.
    pub(crate) fn pick(&self, package: &str) -> String {
        self.act();
        let icons = self.context.app_dir.join("app-icons");
        crate::tracking::usage::games::add(
            &self.db,
            &self.assets,
            &icons,
            package,
            "Neon Drift",
            None,
        )
        .unwrap()
        .id
    }

    /// A read of this phone's usage history at `now_ms`, of a phone that
    /// tells no clock.
    pub(crate) fn read_usage(
        &self,
        events: &[crate::tracking::usage::RawUsageEvent],
        now_ms: i64,
    ) -> crate::tracking::usage::UsageRead {
        use crate::tracking::usage;
        self.act();
        let start = usage::read_start(&self.db, None, &usage::ClockLog::EMPTY, now_ms).unwrap();
        usage::read(
            &self.db,
            &self.context.device_id,
            start,
            None,
            events,
            now_ms,
        )
        .unwrap()
    }

    /// A read of this phone's usage history `events`, as Android lists it
    /// at `now_ms`, with the phone's clock at `clock` and its clock log
    /// `log`.
    pub(crate) fn read_usage_in(
        &self,
        clock: crate::tracking::usage::PhoneClock,
        log: &str,
        events: &[crate::tracking::usage::RawUsageEvent],
        now_ms: i64,
    ) -> crate::tracking::usage::UsageRead {
        use crate::tracking::usage;
        self.act();
        let log = usage::ClockLog::parse(log);
        let start = usage::read_start(&self.db, Some(clock), &log, now_ms).unwrap();
        usage::read(
            &self.db,
            &self.context.device_id,
            start,
            Some(clock),
            events,
            now_ms,
        )
        .unwrap()
    }

    /// A game found on this device, as discovery adds one.
    pub(crate) fn game(&self, title: &str, steam: Option<&str>) -> String {
        self.act();
        let input = CreateGame {
            title: title.into(),
            executable_path: Some(format!("/games/{title}.exe")),
            install_folder: None,
            launcher_source: steam.map(|_| "steam".to_owned()),
        };
        let game = self
            .db
            .with_conn(|conn| games::create_game_in(conn, &input))
            .unwrap();
        if let Some(app_id) = steam {
            games::set_launcher_id(&self.db, &game.id, app_id).unwrap();
        }
        game.id
    }

    /// A tracked session of `minutes`, all active, closed with a checkpoint
    /// on the way.
    pub(crate) fn play(&self, game: &str, minutes: i64) -> String {
        self.act();
        let session = sessions::create_session(&self.db, game, &self.context.device_id).unwrap();
        let half = minutes * MINUTE / 2;
        let checkpoint = Checkpoint {
            runtime_ms: half,
            active_ms: half,
            wall_elapsed_ms: half,
            ..Checkpoint::default()
        };
        sessions::record_checkpoint(&self.db, &session.id, &checkpoint, STATUS_LOCAL, Utc::now())
            .unwrap();
        sessions::end_session(
            &self.db,
            &session.id,
            minutes * MINUTE,
            minutes * MINUTE,
            0,
            STATUS_LOCAL,
        )
        .unwrap();
        session.id
    }

    /// A closed session from `start`, as the tracker of that time wrote it.
    pub(crate) fn play_at(&self, game: &str, start: &str, minutes: i64) -> String {
        self.act();
        let started = DateTime::parse_from_rfc3339(start)
            .unwrap()
            .with_timezone(&Utc);
        let session =
            sessions::create_session_at(&self.db, game, &self.context.device_id, started).unwrap();
        let runtime = minutes * MINUTE;
        let end = integrity::format_timestamp(started + TimeDelta::milliseconds(runtime));
        self.db
            .with_transaction(|conn| {
                integrity::append_session_event(
                    conn,
                    &session.id,
                    "ended",
                    &end,
                    Some(runtime),
                    &json!({
                        "runtime_ms": runtime, "active_ms": runtime, "idle_ms": 0,
                        "integrity_status": "local", "closed_cleanly": true,
                    })
                    .to_string(),
                )?;
                conn.execute(
                    "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2,
                         elapsed_monotonic_ms = ?2, active_ms = ?2, closed_cleanly = 1
                     WHERE id = ?3",
                    params![end, runtime, session.id],
                )?;
                slices::rebuild_session_and_around(conn, &session.id)
            })
            .unwrap();
        session.id
    }

    pub(crate) fn back_up(&self) -> PathBuf {
        self.act();
        let exports = self.context.app_dir.join("exports");
        fs::create_dir_all(&exports).unwrap();
        // Backups made within the same second need folders of their own.
        let folder = exports.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&folder).unwrap();
        PathBuf::from(
            export_local_backup(&self.db, &self.assets, &self.context, &folder)
                .unwrap()
                .backup_path,
        )
    }

    pub(crate) fn preview(&self, backup: &Path) -> Result<MergePreview> {
        self.act();
        merge::preview(&self.db, &self.context, backup, false)
    }

    pub(crate) fn merge(&self, backup: &Path, choices: &[GameChoice]) -> MergeSummary {
        self.act();
        merge::apply(
            &self.db,
            &self.assets,
            &self.context,
            backup,
            choices,
            false,
        )
        .unwrap()
    }

    /// The label the session list shows, checked afresh.
    pub(crate) fn status(&self, session_id: &str) -> String {
        self.act();
        integrity::forget_checks();
        sessions::list_all_sessions(&self.db)
            .unwrap()
            .into_iter()
            .find(|session| session.id == session_id)
            .map_or_else(|| "missing".into(), |session| session.integrity_status)
    }

    pub(crate) fn events(&self, session_id: &str) -> Vec<(i64, String, String, Option<String>)> {
        self.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT sequence, event_type, payload_json, hash_self FROM session_events
                         WHERE session_id = ?1 ORDER BY sequence",
                )?;
                let rows = stmt.query_map([session_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?;
                rows.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap()
    }

    /// Drops the ledgers of `device` this PC took in with its play, as a PC
    /// of a version that took in none.
    pub(crate) fn drop_ledgers_of(&self, device: &str) {
        self.db
            .with_conn(|conn| {
                conn.execute(
                    "DELETE FROM ledger_entries WHERE key_id IN (
                         SELECT key_id FROM ledger_entries
                         WHERE sequence = 1 AND json_extract(payload_json, '$.device_id') = ?1)",
                    [device],
                )
                .map_err(map_db)
            })
            .unwrap();
        integrity::forget_checks();
    }

    /// Every entry of the ledgers this PC holds that name `device`, all
    /// their columns, in order.
    pub(crate) fn ledgers_of(&self, device: &str) -> Vec<Vec<String>> {
        self.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT key_id, sequence, entry_type, COALESCE(session_id, ''), recorded_at,
                            payload_json, COALESCE(hash_prev, ''), hash_self, signature
                     FROM ledger_entries WHERE key_id IN (
                         SELECT key_id FROM ledger_entries
                         WHERE sequence = 1 AND json_extract(payload_json, '$.device_id') = ?1)
                     ORDER BY key_id, sequence",
                )?;
                let rows = stmt.query_map([device], |row| {
                    (0..9)
                        .map(|column| {
                            row.get_ref(column).map(|value| match value {
                                rusqlite::types::ValueRef::Integer(number) => number.to_string(),
                                other => {
                                    String::from_utf8_lossy(other.as_bytes().unwrap_or_default())
                                        .into_owned()
                                }
                            })
                        })
                        .collect::<rusqlite::Result<Vec<String>>>()
                })?;
                rows.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap()
    }

    pub(crate) fn adopted(&self, session_id: &str) -> bool {
        self.db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM ledger_entries
                     WHERE session_id = ?1 AND entry_type = 'adopted'",
                    [session_id],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
            > 0
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        ledger::act_as(None);
    }
}

/// Writes the manifest of the backup at `backup_dir` again for the files it
/// holds now, as if it had been made with them, for tests of what a sound
/// manifest cannot tell.
pub(crate) fn reseal(backup_dir: &Path) {
    let mut manifest = super::read_manifest(backup_dir).unwrap();
    for file in &mut manifest.files {
        (file.bytes, file.sha256) = super::hash_file(&backup_dir.join(&file.path)).unwrap();
    }
    manifest.overall_checksum = super::compute_overall_checksum(
        &manifest.backup_id,
        &manifest.created_at,
        &manifest.app_version,
        &manifest.source_device_id,
        &manifest.schema_migrations,
        &manifest.files,
    );
    super::write_manifest(backup_dir, &manifest).unwrap();
}
