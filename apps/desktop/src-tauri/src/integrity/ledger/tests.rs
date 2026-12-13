// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::constants::CHECKPOINT_PIN_INTERVAL_SECS;
use crate::constants::{DEVICE_KEY_FILE, DEVICE_KEYS_FILE};
use crate::db::connection::Database;
use crate::db::models::CreateGame;
use crate::db::repo::sessions::Checkpoint;
use crate::db::repo::{devices, games, map_db, sessions};
use crate::hex;
use crate::integrity::{self, STATUS_LOCAL, STATUS_SUSPICIOUS};
use rusqlite::Connection;
use serde_json::json;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const DEVICE: &str = "device";

fn setup() -> (Database, String) {
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, DEVICE, "linux", "0.0.0").unwrap();
    db.with_transaction(|conn| begin_if_empty(conn, "first_start"))
        .unwrap();
    let game = add_game(&db, "Game");
    (db, game)
}

fn add_game(db: &Database, title: &str) -> String {
    games::create_game(
        db,
        &CreateGame {
            title: title.into(),
            executable_path: Some(format!("/games/{title}")),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap()
    .id
}

/// A session of a minute with one checkpoint on the way.
fn played(db: &Database, game: &str) -> String {
    let session = sessions::create_session(db, game, DEVICE).unwrap();
    let checkpoint = Checkpoint {
        runtime_ms: 30_000,
        active_ms: 30_000,
        wall_elapsed_ms: 30_000,
        ..Checkpoint::default()
    };
    sessions::record_checkpoint(
        db,
        &session.id,
        &checkpoint,
        STATUS_LOCAL,
        chrono::Utc::now(),
    )
    .unwrap();
    sessions::end_session(db, &session.id, 60_000, 60_000, 0, STATUS_LOCAL).unwrap();
    session.id
}

fn listed(db: &Database, id: &str) -> crate::db::models::Session {
    sessions::list_all_sessions(db)
        .unwrap()
        .into_iter()
        .find(|session| session.id == id)
        .unwrap()
}

/// Why the stored session fails its check, read from its row as stored,
/// since the listing relabels a session it finds Suspicious.
fn problem(db: &Database, id: &str) -> Option<String> {
    db.with_conn(|conn| {
        let session = conn.query_row(
            "SELECT * FROM sessions WHERE id = ?1",
            [id],
            sessions::row_to_session,
        )?;
        integrity::validate_session_history(conn, &session)
    })
    .unwrap()
}

/// Changes the database the way another program could. The app's own
/// connection does not raise the data version, so the checks are
/// forgotten by hand.
fn outside(db: &Database, statement: &str) {
    db.with_conn(|conn| conn.execute_batch(statement).map_err(map_db))
        .unwrap();
    integrity::forget_checks();
}

fn ledger_report(db: &Database) -> LedgerReport {
    db.with_conn(report).unwrap()
}

/// A checkpoint after `seconds` of active play.
fn checkpoint_at(db: &Database, session: &str, seconds: i64) {
    let ms = seconds * 1_000;
    let checkpoint = Checkpoint {
        runtime_ms: ms,
        active_ms: ms,
        wall_elapsed_ms: ms,
        ..Checkpoint::default()
    };
    sessions::record_checkpoint(db, session, &checkpoint, STATUS_LOCAL, chrono::Utc::now())
        .unwrap();
}

/// A session left open as by a crash, with a checkpoint every half
/// minute up to `seconds`.
fn crashed_after(db: &Database, game: &str, seconds: i64) -> String {
    let session = sessions::create_session(db, game, DEVICE).unwrap();
    for at in (30..=seconds).step_by(30) {
        checkpoint_at(db, &session.id, at);
    }
    session.id
}

/// The event types the ledger pinned for a session, in order.
fn pinned_types(db: &Database, session: &str) -> Vec<String> {
    pinned_as(db, session, ENTRY_PINNED)
}

/// The event types entries of `entry_type` pinned for a session, in order.
fn pinned_as(db: &Database, session: &str, entry_type: &str) -> Vec<String> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT json_extract(payload_json, '$.event_type') FROM ledger_entries
                     WHERE session_id = ?1 AND entry_type = ?2 ORDER BY rowid",
        )?;
        let rows = stmt.query_map([session, entry_type], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_db)
    })
    .unwrap()
}

const HOUR_MS: i64 = 3_600_000;

#[test]
fn pins_checkpoint_each_new_interval() {
    let (db, game) = setup();
    let interval = CHECKPOINT_PIN_INTERVAL_SECS;
    let session = crashed_after(&db, &game, 2 * interval + 60);
    assert_eq!(
        pinned_types(&db, &session),
        ["started", "heartbeat", "heartbeat"]
    );
    assert_eq!(problem(&db, &session), None);
}

#[test]
fn honest_crash_keeps_recovered_time() {
    let (db, game) = setup();
    let seconds = CHECKPOINT_PIN_INTERVAL_SECS + 120;
    let session = crashed_after(&db, &game, seconds);
    let recovered = sessions::recover_session(&db, &session, "startup_orphan_cleanup").unwrap();
    assert_eq!(recovered.runtime_ms, seconds * 1_000);
    assert_eq!(recovered.integrity_status, integrity::STATUS_RECOVERED);
    assert_eq!(problem(&db, &session), None);
}

#[test]
fn raised_checkpoint_counts_one_interval() {
    // The last checkpoint is raised after a crash.
    let (db, game) = setup();
    let interval_ms = CHECKPOINT_PIN_INTERVAL_SECS * 1_000;
    // Pinned at the first interval, then two more minutes unpinned.
    let session = crashed_after(&db, &game, CHECKPOINT_PIN_INTERVAL_SECS + 120);
    db.with_conn(|conn| {
        raise_last_checkpoint(conn, &session, 100 * HOUR_MS);
        Ok(())
    })
    .unwrap();
    integrity::forget_checks();
    assert_eq!(
        problem(&db, &session).as_deref(),
        Some("unpinned_time_too_long")
    );

    let recovered = sessions::recover_session(&db, &session, "startup_orphan_cleanup").unwrap();
    assert_eq!(recovered.runtime_ms, 2 * interval_ms);
    assert_eq!(recovered.active_ms, 2 * interval_ms);
    assert_eq!(recovered.integrity_status, STATUS_SUSPICIOUS);
    assert_eq!(listed(&db, &session).integrity_status, STATUS_SUSPICIOUS);
    let counted: i64 = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                [&session],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(counted, 2 * interval_ms);
}

#[test]
fn capped_recovery_ends_after_sleep() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let interval = CHECKPOINT_PIN_INTERVAL_SECS;
    let session = sessions::create_session(&db, &game, DEVICE).unwrap();
    let start = chrono::DateTime::parse_from_rfc3339(&session.started_at_wall)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let wall = |seconds: i64| start + chrono::Duration::seconds(seconds);
    let checkpoint = |runtime_secs: i64, at: i64| {
        let ms = runtime_secs * 1_000;
        let checkpoint = Checkpoint {
            runtime_ms: ms,
            active_ms: ms,
            wall_elapsed_ms: at * 1_000,
            ..Checkpoint::default()
        };
        sessions::record_checkpoint(&db, &session.id, &checkpoint, STATUS_LOCAL, wall(at)).unwrap();
    };
    // Pinned at the first interval. Then the PC sleeps two hours and play
    // goes on without pins, as written outside Vaultime, up to a crash.
    for at in (30..=interval + 60).step_by(30) {
        checkpoint(at, at);
    }
    let pinned: i64 = db
        .with_conn(|conn| {
            conn.query_row("SELECT MAX(rowid) FROM ledger_entries", [], |row| {
                row.get(0)
            })
            .map_err(map_db)
        })
        .unwrap();
    let asleep = 2 * HOUR_MS / 1_000;
    let woke = interval + 60 + asleep;
    let pause = sessions::Pause {
        wall_ms: asleep * 1_000,
        monotonic_ms: asleep * 1_000,
        since_boot_ms: Some(asleep * 1_000),
        place: None,
        clock_step_ms: None,
    };
    sessions::record_tracking_gap(
        &db,
        &session.id,
        (interval + 60) * 1_000,
        &pause,
        wall(woke),
        None,
    )
    .unwrap();
    for after in (30..=2 * interval).step_by(30) {
        checkpoint(interval + 60 + after, woke + after);
    }
    outside(
        &db,
        &format!("DELETE FROM ledger_entries WHERE rowid > {pinned}"),
    );

    let recovered = sessions::recover_session(&db, &session.id, "startup_orphan_cleanup").unwrap();
    assert_eq!(recovered.runtime_ms, 2 * interval * 1_000);
    // The record reaches the cap after the sleep, never inside it.
    let end = wall(woke + interval - 60);
    assert_eq!(
        recovered.ended_at_wall.as_deref(),
        Some(integrity::format_timestamp(end).as_str())
    );
    let (counted, last_end): (i64, i64) = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT (SELECT SUM(runtime_ms) FROM play_slices WHERE session_id = ?1),
                        (SELECT MAX(span_end) FROM play_spans WHERE session_id = ?1)",
                [&session.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(counted, 2 * interval * 1_000);
    assert_eq!(last_end, end.timestamp_millis());
    act_as(None);
}

#[test]
fn pre_pin_sessions_keep_time() {
    // Sessions started before checkpoints were pinned.
    let (db, game) = setup();
    // A start as versions before checkpoint pins wrote it.
    let session = uuid::Uuid::new_v4().to_string();
    db.with_transaction(|conn| {
        let wall = integrity::now_timestamp();
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall,
                     elapsed_monotonic_ms, active_ms, idle_ms, runtime_ms,
                     integrity_status, closed_cleanly)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, 'local', 0)",
            rusqlite::params![session, game, DEVICE, wall],
        )?;
        integrity::append_session_event(
            conn,
            &session,
            "started",
            &wall,
            Some(0),
            &json!({ "game_id": game, "device_id": DEVICE, "integrity_status": "local" })
                .to_string(),
        )
    })
    .unwrap();
    for at in (30..=CHECKPOINT_PIN_INTERVAL_SECS * 3).step_by(30) {
        checkpoint_at(&db, &session, at);
    }
    assert_eq!(pinned_types(&db, &session), ["started"]);
    let recovered = sessions::recover_session(&db, &session, "startup_orphan_cleanup").unwrap();
    assert_eq!(
        recovered.runtime_ms,
        CHECKPOINT_PIN_INTERVAL_SECS * 3 * 1_000
    );
    assert_eq!(recovered.integrity_status, integrity::STATUS_RECOVERED);
    assert_eq!(problem(&db, &session), None);
}

#[test]
fn pins_every_event_but_checkpoints() {
    let (db, game) = setup();
    let session = played(&db, &game);
    let pinned: Vec<String> = db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT json_extract(payload_json, '$.event_type') FROM ledger_entries
                         WHERE session_id = ?1 ORDER BY sequence",
            )?;
            let rows = stmt.query_map([&session], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>().map_err(map_db)
        })
        .unwrap();
    assert_eq!(pinned, ["started", "ended"]);
    assert_eq!(listed(&db, &session).integrity_status, STATUS_LOCAL);
    let report = ledger_report(&db);
    assert!(!report.broken);
    assert_eq!(report.covered_sessions, 1);
    assert_eq!(report.missing_sessions, 0);
}

#[test]
fn finds_rebuilt_session_chain() {
    // A session rebuilt with a sound chain but a longer end.
    let (db, game) = setup();
    let session = played(&db, &game);
    lengthen_end(&db, &session);
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_mismatch"));
    assert_eq!(listed(&db, &session).integrity_status, STATUS_SUSPICIOUS);
}

/// Writes a longer session over the ended event, hashed like the tracker
/// would, with the row to match.
fn lengthen_end(db: &Database, session: &str) {
    db.with_conn(|conn| {
            let (sequence, wall, previous): (i64, String, String) = conn
                .query_row(
                    "SELECT sequence, event_time_wall, hash_prev FROM session_events
                     WHERE session_id = ?1 AND event_type = 'ended'",
                    [&session],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
            let payload = r#"{"runtime_ms":7200000,"active_ms":7200000,"idle_ms":0,"integrity_status":"local","closed_cleanly":true}"#;
            let hash = integrity::compute_event_hash(
                session,
                sequence,
                "ended",
                &wall,
                Some(7_200_000),
                payload,
                Some(&previous),
            );
            conn.execute(
                "UPDATE session_events SET payload_json = ?1, event_time_monotonic = 7200000,
                     hash_self = ?2 WHERE session_id = ?3 AND sequence = ?4",
                rusqlite::params![payload, hash, session, sequence],
            )?;
            conn.execute(
                "UPDATE sessions SET runtime_ms = 7200000, elapsed_monotonic_ms = 7200000,
                     active_ms = 7200000 WHERE id = ?1",
                [&session],
            )
            .map_err(map_db)
        })
        .unwrap();
    integrity::forget_checks();
}

#[test]
fn unknown_session_is_suspicious() {
    // A session that no ledger knows.
    let (db, game) = setup();
    let slipped_in = played(&db, &game);
    let kept = played(&db, &game);
    outside(
        &db,
        &format!("DELETE FROM ledger_entries WHERE session_id = '{slipped_in}'"),
    );
    assert_eq!(problem(&db, &slipped_in).as_deref(), Some("not_in_ledger"));
    // Taking entries out of the middle broke the ledger the later session
    // relies on.
    assert_eq!(problem(&db, &kept).as_deref(), Some("ledger_broken"));
    assert!(ledger_report(&db).broken);
}

#[test]
fn changed_entry_breaks_ledger() {
    let (db, game) = setup();
    let session = played(&db, &game);
    outside(
        &db,
        "UPDATE ledger_entries SET payload_json = '{}' WHERE sequence = 1",
    );
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_broken"));
}

#[test]
fn rehashed_entry_still_needs_key() {
    let (db, game) = setup();
    let session = played(&db, &game);
    let key_id = key_id().unwrap();
    db.with_conn(|conn| {
        let (sequence, entry_type, recorded_at, session_id, previous): (
            i64,
            String,
            String,
            Option<String>,
            String,
        ) = conn.query_row(
            "SELECT sequence, entry_type, recorded_at, session_id, hash_prev
                     FROM ledger_entries ORDER BY sequence DESC LIMIT 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
        let payload = r#"{"sequence":1,"hash":"x"}"#;
        let hash = entry_hash(
            &key_id,
            sequence,
            &entry_type,
            session_id.as_deref(),
            &recorded_at,
            payload,
            Some(&previous),
        );
        conn.execute(
            "UPDATE ledger_entries SET payload_json = ?1, hash_self = ?2 WHERE sequence = ?3",
            rusqlite::params![payload, hash, sequence],
        )
        .map_err(map_db)
    })
    .unwrap();
    integrity::forget_checks();
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_broken"));
}

#[test]
fn tells_removed_from_missing_sessions() {
    let (db, game) = setup();
    let other = add_game(&db, "Other");
    played(&db, &game);
    let vanished = played(&db, &other);
    games::delete_game(&db, &game).unwrap();
    assert_eq!(ledger_report(&db).missing_sessions, 0);

    outside(
        &db,
        &format!("DELETE FROM sessions WHERE id = '{vanished}'"),
    );
    let report = ledger_report(&db);
    assert_eq!(report.missing_sessions, 1);
    assert!(!report.broken);
}

#[test]
fn report_reads_every_own_key() {
    // The ledger under every key of this PC, as after a restore.
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    played(&db, &game);
    let before = ledger_report(&db);
    assert_eq!(before.entries, 3);

    // A restore starts a new key, handed over by the old one.
    let key = NewKey::begin().unwrap();
    let handover = key.handover(DEVICE).unwrap();
    db.with_transaction(|conn| begin_new_key(conn, &handover, "restore"))
        .unwrap();
    key.keep();
    played(&db, &game);
    let after = ledger_report(&db);
    assert_ne!(after.key_id, before.key_id);
    assert_eq!(after.began_at, before.began_at);
    assert_eq!(after.entries, before.entries + 3);
    assert_eq!(after.covered_sessions, 2);
    act_as(None);
}

#[test]
fn damaged_key_file_set_aside() {
    // A new key takes the place of the damaged key file.
    let dir = crate::test_support::scratch("key");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(DEVICE_KEY_FILE), "not a key").unwrap();
    load_key(&dir, "key-test").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join(DEVICE_KEY_FILE).with_extension("damaged")).unwrap(),
        "not a key"
    );
    let public = key_id().unwrap();
    assert!(
        crate::secure_storage::load_ledger_key(&public)
            .unwrap()
            .is_some()
    );
    let listed = fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
    assert_eq!(listed.lines().collect::<Vec<_>>(), [public.as_str()]);
    // Kept from then on.
    load_key(&dir, "key-test").unwrap();
    assert_eq!(key_id().unwrap(), public);
    act_as(None);
}

#[test]
fn loaded_key_counts_earlier_keys() {
    // The keys this PC signed with before count as its own.
    let dir = crate::test_support::scratch("key");
    fs::create_dir_all(&dir).unwrap();
    let earlier = hex::encode(test_pc("before").0.verifying_key().as_bytes());
    fs::write(
        dir.join(DEVICE_KEYS_FILE),
        format!("{earlier}\nnot a key\n"),
    )
    .unwrap();

    load_key(&dir, "this-pc").unwrap();
    let current = key_id().unwrap();
    assert_eq!(this_device().unwrap(), "this-pc");
    assert_eq!(
        own_keys().unwrap(),
        HashSet::from([earlier.clone(), current.clone()])
    );

    // A takeover adds keys and a device id until it is undone.
    let taken = hex::encode(test_pc("desktop").0.verifying_key().as_bytes());
    let before = switch_identity("desktop", &HashSet::from([taken.clone()])).unwrap();
    assert_eq!(this_device().unwrap(), "desktop");
    assert!(own_keys().unwrap().contains(&taken));
    restore_identity(before);
    assert_eq!(this_device().unwrap(), "this-pc");
    assert_eq!(own_keys().unwrap(), HashSet::from([earlier, current]));
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn key_files_written_whole() {
    let dir = crate::test_support::scratch("key-files");
    fs::create_dir_all(&dir).unwrap();
    // A list whose last line has no line break.
    let earlier = hex::encode(test_pc("before").0.verifying_key().as_bytes());
    fs::write(dir.join(DEVICE_KEYS_FILE), &earlier).unwrap();

    load_key(&dir, "this-pc").unwrap();
    let current = key_id().unwrap();
    // Listed once its first entry committed.
    let listed = || fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
    assert_eq!(listed(), earlier);
    super::identity::note_began().unwrap();
    assert!(!binding::read(&dir).unwrap().unwrap().unbegun);
    assert_eq!(
        listed().lines().collect::<Vec<_>>(),
        [earlier.as_str(), current.as_str()]
    );
    for name in [DEVICE_KEYS_FILE, crate::constants::DEVICE_KEY_BINDING_FILE] {
        assert!(!dir.join(format!("{name}.new")).exists());
    }
    act_as(None);
}

#[test]
fn new_key_replaces_waiting_key() {
    let dir = crate::test_support::scratch("new-over-waiting");
    fs::create_dir_all(&dir).unwrap();
    // A first start's key whose ledger did not begin when a restore at the
    // start gives the PC a new key, which goes straight in place.
    load_key(&dir, "this-pc").unwrap();
    let mut key = NewKey::begin().unwrap();
    key.write_files(&dir).unwrap();
    key.keep();
    let new = key_id().unwrap();
    assert!(!binding::read(&dir).unwrap().unwrap().unbegun);
    load_key(&dir, "this-pc").unwrap();
    assert_eq!(key_id().unwrap(), new);
    act_as(None);
}

#[test]
fn new_key_keeps_old_one() {
    // It hands over from the old key, or puts it back when given up.
    let dir = crate::test_support::scratch("new-key");
    fs::create_dir_all(&dir).unwrap();
    load_key(&dir, "this-pc").unwrap();
    let old = key_id().unwrap();
    let read = |file: &str| fs::read_to_string(dir.join(file)).ok();
    let files = || [DEVICE_KEYS_FILE, crate::constants::DEVICE_KEY_BINDING_FILE].map(&read);
    let before = files();

    // Given up before it is kept, as when a restore fails.
    {
        let mut key = NewKey::begin().unwrap();
        assert_ne!(key_id().unwrap(), old);
        key.write_files(&dir).unwrap();
        assert_ne!(files(), before);
    }
    assert_eq!(key_id().unwrap(), old);
    assert_eq!(files(), before);
    assert_eq!(sign_as(&old, b"message").unwrap(), None);

    let mut key = NewKey::begin().unwrap();
    let new = key_id().unwrap();
    let (by, signature) = key.handover("this-pc").unwrap();
    assert_eq!(by, old);
    assert!(signed_by(
        &old,
        &identity::handover_message("this-pc", &new),
        &signature
    ));
    key.write_files(&dir).unwrap();
    key.keep();
    // The next start signs with the new key and can still sign as the old.
    load_key(&dir, "this-pc").unwrap();
    assert_eq!(key_id().unwrap(), new);
    assert_eq!(own_keys().unwrap(), HashSet::from([old.clone(), new]));
    let signature = sign_as(&old, b"message").unwrap().unwrap();
    assert!(signed_by(&old, "message", &signature));
    act_as(None);
    fs::remove_dir_all(&dir).ok();
}

/// Forgets the earlier keys the binding in `dir` names, as a lost list of
/// the keys restores replaced.
fn forget_earlier(dir: &Path) {
    let mut found = binding::read(dir).unwrap().unwrap();
    found.earlier.clear();
    binding::write(dir, &found).unwrap();
}

/// A PC with a key file in `dir` that played once, then restored, so a new
/// key took over from the old one. Returns the database, the game, the
/// session of the old key and the old key.
fn restored_once(dir: &Path) -> (Database, String, String, String) {
    fs::create_dir_all(dir).unwrap();
    load_key(dir, DEVICE).unwrap();
    let (db, game) = setup();
    let older = played(&db, &game);
    let old = key_id().unwrap();
    let mut key = NewKey::begin().unwrap();
    let handover = key.handover(DEVICE).unwrap();
    db.with_transaction(|conn| begin_new_key(conn, &handover, "restore"))
        .unwrap();
    key.write_files(dir).unwrap();
    key.keep();
    (db, game, older, old)
}

#[test]
fn handed_keys_survive_lost_list() {
    let dir = crate::test_support::scratch("own-keys");
    let (db, game, older, old) = restored_once(&dir);
    let later = played(&db, &game);

    fs::remove_file(dir.join(DEVICE_KEYS_FILE)).unwrap();
    forget_earlier(&dir);
    load_key(&dir, DEVICE).unwrap();
    integrity::forget_checks();
    assert!(!own_keys().unwrap().contains(&old));
    assert_eq!(problem(&db, &older).as_deref(), Some("not_in_ledger"));
    assert_eq!(problem(&db, &later), None);

    db.with_conn(count_own_keys).unwrap();
    integrity::forget_checks();
    assert!(own_keys().unwrap().contains(&old));
    assert_eq!(problem(&db, &older), None);
    // Listed again, so the next start counts it from the file.
    let listed = fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
    assert!(listed.lines().any(|line| line == old));
    load_key(&dir, DEVICE).unwrap();
    assert!(own_keys().unwrap().contains(&old));
    act_as(None);
}

#[test]
fn cut_restore_not_emptied() {
    let dir = crate::test_support::scratch("own-keys");
    fs::create_dir_all(&dir).unwrap();
    load_key(&dir, DEVICE).unwrap();
    let (db, game) = setup();
    let older = played(&db, &game);
    let old = key_id().unwrap();
    // A restore wrote the key files and went down before the swap, and
    // device-keys was lost since.
    let mut key = NewKey::begin().unwrap();
    key.write_files(&dir).unwrap();
    key.keep();
    fs::remove_file(dir.join(DEVICE_KEYS_FILE)).unwrap();
    load_key(&dir, DEVICE).unwrap();
    db.with_transaction(open).unwrap().keep().unwrap();
    integrity::forget_checks();
    assert!(own_keys().unwrap().contains(&old));
    assert_eq!(problem(&db, &older), None);
    assert_eq!(handed_over_to(&db, &key_id().unwrap()), Some(old));
    act_as(None);
}

#[test]
fn taken_keys_survive_lost_list() {
    let dir = crate::test_support::scratch("own-keys");
    fs::create_dir_all(&dir).unwrap();
    load_key(&dir, DEVICE).unwrap();
    let (db, _) = setup();
    let taken = hex::encode(test_pc("desktop").0.verifying_key().as_bytes());
    db.with_transaction(|conn| {
        append(
            conn,
            ENTRY_TOOK_OVER,
            None,
            &json!({ "device_id": DEVICE, "key_ids": [taken] }),
        )
    })
    .unwrap();
    assert!(!own_keys().unwrap().contains(&taken));
    db.with_conn(count_own_keys).unwrap();
    assert!(own_keys().unwrap().contains(&taken));
    act_as(None);
}

/// The key that handed over to `key` in a sound ledger with a good
/// signature, if one did.
fn handed_over_to(db: &Database, key: &str) -> Option<String> {
    let state = db.with_conn(ledger_state).unwrap();
    let (old, signature) = state.handovers.get(key)?;
    let device = state.devices.get(key)?;
    trust::handover_signed(old, device, key, signature).then(|| old.clone())
}

#[test]
fn cut_restore_keeps_handover() {
    let dir = crate::test_support::scratch("handover");
    fs::create_dir_all(&dir).unwrap();
    load_key(&dir, DEVICE).unwrap();
    let (db, game) = setup();
    played(&db, &game);
    let old = key_id().unwrap();
    // A restore wrote the key files, and the PC went down before it
    // swapped the database, which still lacks the new key's first entry.
    let mut key = NewKey::begin().unwrap();
    key.write_files(&dir).unwrap();
    key.keep();
    load_key(&dir, DEVICE).unwrap();
    let new = key_id().unwrap();
    assert_ne!(new, old);
    let later = played(&db, &game);
    assert_eq!(handed_over_to(&db, &new), Some(old.clone()));
    assert_eq!(problem(&db, &later), None);

    // Two restores that went down before the swap leave the key that
    // signed last to hand over to the one signing now.
    for _ in 0..2 {
        let mut key = NewKey::begin().unwrap();
        key.write_files(&dir).unwrap();
        key.keep();
    }
    load_key(&dir, DEVICE).unwrap();
    let after_two = key_id().unwrap();
    played(&db, &game);
    assert_eq!(handed_over_to(&db, &after_two), Some(new.clone()));

    // A key after a damaged entry gets no second handover of that key.
    crate::secure_storage::store_ledger_key(&after_two, "not a key").unwrap();
    crate::secure_storage::forget_held();
    load_key(&dir, DEVICE).unwrap();
    let after_damage = key_id().unwrap();
    db.with_transaction(begin_this_key).unwrap().keep().unwrap();
    assert_eq!(handed_over_to(&db, &after_damage), None);
    act_as(None);
}

#[test]
fn changed_ledger_rotates_key() {
    let (db, game) = setup();
    let taken = hex::encode(test_pc("desktop").0.verifying_key().as_bytes());
    let trusted = hex::encode(test_pc("laptop").0.verifying_key().as_bytes());
    db.with_transaction(|conn| {
        append(
            conn,
            ENTRY_TOOK_OVER,
            None,
            &json!({ "device_id": "test-pc", "key_ids": [taken] }),
        )?;
        trust_keys(conn, "laptop", &HashSet::from([trusted.clone()]))
    })
    .unwrap();
    let before = played(&db, &game);
    let old = key_id().unwrap();
    outside(
        &db,
        &format!(
            "UPDATE ledger_entries SET payload_json = '{{}}' WHERE key_id = '{old}' AND sequence = 1"
        ),
    );

    let after = played(&db, &game);
    let new = key_id().unwrap();
    assert_ne!(new, old);
    assert_eq!(handed_over_to(&db, &new), Some(old.clone()));
    let reason: String = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT json_extract(payload_json, '$.reason') FROM ledger_entries
                 WHERE key_id = ?1 AND sequence = 1",
                [&new],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(reason, "ledger_broken");
    // The break stays where it was, and play since is sound.
    assert_eq!(problem(&db, &before).as_deref(), Some("ledger_broken"));
    assert_eq!(problem(&db, &after), None);
    let report = ledger_report(&db);
    assert!(report.broken && report.goes_on);
    // What the old ledger noted, each entry signed, goes on in the new one.
    db.with_conn(|conn| {
        assert!(taken_over_keys(conn)?.contains(&taken));
        assert_eq!(
            known_keys(conn, "laptop")?,
            Some(HashSet::from([trusted.clone()]))
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn changed_ledger_keeps_trust() {
    let (db, game) = setup();
    let taken = hex::encode(test_pc("desktop").0.verifying_key().as_bytes());
    let trusted = hex::encode(test_pc("laptop").0.verifying_key().as_bytes());
    db.with_transaction(|conn| {
        append(
            conn,
            ENTRY_TOOK_OVER,
            None,
            &json!({ "device_id": "test-pc", "key_ids": [taken] }),
        )?;
        trust_keys(conn, "laptop", &HashSet::from([trusted.clone()]))
    })
    .unwrap();
    played(&db, &game);
    let key = key_id().unwrap();
    outside(
        &db,
        &format!(
            "UPDATE ledger_entries SET payload_json = '{{}}' WHERE key_id = '{key}' AND sequence = 1"
        ),
    );
    assert!(checked_in_full(&db).broken.contains(&key));
    // Each entry still holds by its own signature.
    db.with_conn(|conn| {
        assert!(taken_over_keys(conn)?.contains(&taken));
        assert_eq!(
            known_keys(conn, "laptop")?,
            Some(HashSet::from([trusted.clone()]))
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn forged_trust_counts_for_nothing() {
    let (db, _) = setup();
    let key = key_id().unwrap();
    let stranger = hex::encode(test_pc("intruder").0.verifying_key().as_bytes());
    let (forger, _) = test_pc("forger");
    db.with_conn(|conn| {
        let last = tail(conn, &key)?;
        write_entry(
            conn,
            &forger,
            &key,
            last,
            ENTRY_TRUSTED,
            None,
            &json!({ "device_id": "laptop", "key_id": stranger }),
        )
    })
    .unwrap();
    integrity::forget_checks();
    assert!(checked_in_full(&db).broken.contains(&key));
    let known = db.with_conn(|conn| known_keys(conn, "laptop")).unwrap();
    assert!(!known.unwrap_or_default().contains(&stranger));
}

#[test]
fn unbegun_new_key_leaves_nothing() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    played(&db, &game);
    let old = key_id().unwrap();
    let key = super::identity::signing_key().unwrap();
    crate::secure_storage::store_ledger_key(&old, &hex::encode(&key.to_bytes())).unwrap();
    outside(
        &db,
        &format!(
            "UPDATE ledger_entries SET payload_json = '{{}}' WHERE key_id = '{old}' AND sequence = 1;
             CREATE TRIGGER refused BEFORE INSERT ON ledger_entries
             WHEN NEW.key_id != '{old}' BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ),
    );
    let entries = || -> i64 {
        db.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM ledger_entries", [], |row| row.get(0))
                .map_err(map_db)
        })
        .unwrap()
    };
    let before = entries();
    // The key waits as for a locked store, and the tracker owes its pins.
    let session = recording(|| played(&db, &game));
    assert_eq!(key_id().unwrap(), old);
    assert_eq!(key_state().unwrap(), KeyState::Waiting);
    assert_eq!(entries(), before);
    let report = ledger_report(&db);
    assert!(report.broken && !report.goes_on);

    // Once a new key can begin, the play since is pinned under it.
    outside(&db, "DROP TRIGGER refused");
    assert_eq!(read_key(&db, false).unwrap(), KeyState::Ready);
    assert_ne!(key_id().unwrap(), old);
    assert_eq!(problem(&db, &session), None);
    let later = played(&db, &game);
    assert_eq!(problem(&db, &later), None);
    act_as(None);
}

#[test]
fn only_sound_ledgers_name_keys() {
    // The keys this PC counts as its own.
    let dir = crate::test_support::scratch("own-keys");
    let (db, _, _, old) = restored_once(&dir);
    let new = key_id().unwrap();
    // Another PC's ledger in the same file that claims a takeover counts
    // for nothing here.
    let stranger = hex::encode(test_pc("stranger").0.verifying_key().as_bytes());
    act_as(Some(&test_pc("other")));
    db.with_transaction(|conn| {
        append(
            conn,
            ENTRY_TOOK_OVER,
            None,
            &json!({ "device_id": "other", "key_ids": [stranger] }),
        )
    })
    .unwrap();
    // A handover the old key never signed names no key either.
    outside(
        &db,
        &format!(
            "UPDATE ledger_entries SET payload_json = json_set(payload_json, '$.handover', '00')
             WHERE key_id = '{new}' AND sequence = 1"
        ),
    );
    fs::remove_file(dir.join(DEVICE_KEYS_FILE)).unwrap();
    forget_earlier(&dir);
    load_key(&dir, DEVICE).unwrap();
    db.with_conn(count_own_keys).unwrap();
    let own = own_keys().unwrap();
    assert!(!own.contains(&old));
    assert!(!own.contains(&stranger));
    act_as(None);
}

#[test]
fn absurd_values_mark_suspicious() {
    // Out of range numbers in a pin or the chain cause no panic.
    let (db, game) = setup();
    let session = played(&db, &game);
    // A pin at a place no chain reaches, signed with this PC's key.
    db.with_conn(|conn| {
        append(
            conn,
            ENTRY_PINNED,
            Some(&session),
            &json!({ "sequence": i64::MIN, "hash": "x" }),
        )
    })
    .unwrap();
    integrity::forget_checks();
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_mismatch"));

    // Time far past any session, written through the chain with the row
    // to match.
    let open = sessions::create_session(&db, &game, DEVICE).unwrap();
    db.with_conn(|conn| {
        integrity::append_session_event(
            conn,
            &open.id,
            "heartbeat",
            &integrity::now_timestamp(),
            Some(i64::MAX),
            &json!({
                "runtime_ms": i64::MAX, "active_ms": i64::MAX, "idle_ms": 0,
                "integrity_status": "local",
            })
            .to_string(),
        )?;
        conn.execute(
            "UPDATE sessions SET runtime_ms = ?1, elapsed_monotonic_ms = ?1, active_ms = ?1
                 WHERE id = ?2",
            rusqlite::params![i64::MAX, open.id],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(problem(&db, &open.id).as_deref(), Some("time_out_of_range"));
    assert_eq!(listed(&db, &open.id).integrity_status, STATUS_SUSPICIOUS);
}

#[test]
fn dropped_takeover_changes_nothing() {
    // A takeover given up before it is kept.
    let pc = test_pc("before");
    act_as(Some(&pc));
    let dir = crate::test_support::scratch("takeover");
    fs::create_dir_all(&dir).unwrap();
    let id_file = dir.join(crate::constants::DEVICE_ID_FILE);
    fs::write(&id_file, "before").unwrap();
    let old_key = hex::encode(&[7; 32]);
    let takeover = Takeover {
        device_id: "after".into(),
        name: None,
        keys: HashSet::from([old_key.clone()]),
    };
    {
        let _change = TakingOver::begin(&takeover).unwrap();
        assert_eq!(this_device().unwrap(), "after");
        assert!(own_keys().unwrap().contains(&old_key));
        // No file changes before the restored database is in place.
        assert_eq!(fs::read_to_string(&id_file).unwrap(), "before");
    }
    assert_eq!(this_device().unwrap(), "before");
    assert!(!own_keys().unwrap().contains(&old_key));
    assert_eq!(fs::read_to_string(&id_file).unwrap(), "before");
    assert!(!dir.join(DEVICE_KEYS_FILE).exists());
    // Kept, it writes them.
    TakingOver::begin(&takeover).unwrap().keep(&dir);
    assert_eq!(fs::read_to_string(&id_file).unwrap(), "after");
    let listed = fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
    assert!(listed.lines().any(|line| line == old_key));
    act_as(None);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn ledger_names_taken_over_pc() {
    let pc = test_pc("before");
    act_as(Some(&pc));
    let (db, _) = setup();
    let keys = own_keys().unwrap();
    let named = |db: &Database| {
        db.with_conn(|conn| Ok((named_device(conn, &keys)?, last_named_device(conn, &keys)?)))
            .unwrap()
    };
    let before = Some("before".to_owned());
    assert_eq!(named(&db), (before.clone(), before));

    let takeover = Takeover {
        device_id: "after".into(),
        name: None,
        keys: HashSet::from([hex::encode(&[7; 32])]),
    };
    let change = TakingOver::begin(&takeover).unwrap();
    db.with_transaction(|conn| change.record(conn, "backup"))
        .unwrap();
    drop(change);
    let after = Some("after".to_owned());
    assert_eq!(named(&db), (after.clone(), after));
    // Keys this PC does not count as its own name nothing.
    let others = HashSet::from([hex::encode(&[9; 32])]);
    let by_others = db
        .with_conn(|conn| {
            Ok((
                named_device(conn, &others)?,
                last_named_device(conn, &others)?,
            ))
        })
        .unwrap();
    assert_eq!(by_others, (None, None));
    // An entry that no longer holds names nothing to compare with.
    outside(
        &db,
        "UPDATE ledger_entries SET payload_json = replace(payload_json, 'after', 'other')
         WHERE entry_type = 'took_over'",
    );
    let checked = db.with_conn(|conn| last_named_device(conn, &keys)).unwrap();
    assert_eq!(checked, None);
    act_as(None);
}

#[test]
fn begins_with_found_sessions() {
    let (db, game) = setup();
    let older = played(&db, &game);
    // As before ledgers existed.
    outside(&db, "DELETE FROM ledger_entries");
    assert_eq!(problem(&db, &older).as_deref(), Some("not_in_ledger"));

    let carried = db
        .with_transaction(|conn| begin_if_empty(conn, "first_start"))
        .unwrap();
    integrity::forget_checks();
    assert_eq!(carried, Some(1));
    assert_eq!(problem(&db, &older), None);
    let later = played(&db, &game);
    assert_eq!(problem(&db, &later), None);
    assert_eq!(
        db.with_transaction(|conn| begin_if_empty(conn, "first_start"))
            .unwrap(),
        None
    );
}

#[test]
fn new_key_begins_ledger_once() {
    // A key that has no entries yet begins a ledger of its own.
    let (db, game) = setup();
    let older = played(&db, &game);
    let entries = |db: &Database| -> i64 {
        db.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM ledger_entries", [], |row| row.get(0))
                .map_err(map_db)
        })
        .unwrap()
    };
    let begin = |db: &Database| {
        db.with_transaction(begin_this_key).unwrap().keep().unwrap();
    };
    let before = entries(&db);
    begin(&db);
    assert_eq!(entries(&db), before);

    // A new key, as after a damaged key file.
    act_as(Some(&test_pc(DEVICE)));
    begin(&db);
    begin(&db);
    assert_eq!(entries(&db), before + 1);
    assert_eq!(db.with_conn(this_tail).unwrap().unwrap().0, 1);

    // An empty ledger of a PC that never had a key begins as on a first
    // start, with its sessions.
    act_as(Some(&test_pc(DEVICE)));
    outside(&db, "DELETE FROM ledger_entries");
    db.with_transaction(begin_this_key).unwrap().keep().unwrap();
    integrity::forget_checks();
    assert_eq!(problem(&db, &older), None);
    act_as(None);
}

/// The ledgers as a check from every first entry sees them.
fn checked_in_full(db: &Database) -> LedgerState {
    db.with_conn(|conn| state_of(conn, &check_ledgers(conn)?))
        .unwrap()
}

/// A check from every first entry, to carry on from.
fn checked_now(db: &Database) -> Earlier {
    db.with_conn(|conn| Ok((newest_entry(conn)?.unwrap(), check_ledgers(conn)?)))
        .unwrap()
}

fn carried_on_from(db: &Database, earlier: Earlier) -> LedgerState {
    db.with_conn(|conn| state_of(conn, &chains_now(conn, Some(earlier))?))
        .unwrap()
}

#[test]
fn carried_check_matches_full_one() {
    // A check carried on with entries written since.
    let (db, game) = setup();
    played(&db, &game);
    let earlier = checked_now(&db);

    // More play here, and the ledger of another PC begun in this file.
    played(&db, &game);
    let other = test_pc("other");
    act_as(Some(&other));
    played(&db, &game);
    act_as(None);
    let state = carried_on_from(&db, earlier);
    assert_eq!(state, checked_in_full(&db));
    assert!(state.broken.is_empty());
    let other_key = hex::encode(other.0.verifying_key().as_bytes());
    assert_eq!(
        state.devices.get(&other_key).map(String::as_str),
        Some("other")
    );

    // An entry signed with another key breaks the ledger, and the entries
    // this PC writes after it never sign over it, so it stays broken.
    let key_id = key_id().unwrap();
    let earlier = checked_now(&db);
    db.with_conn(|conn| {
        let last = tail(conn, &key_id)?;
        write_entry(
            conn,
            &other.0,
            &key_id,
            last,
            ENTRY_PINNED,
            None,
            &json!({}),
        )
    })
    .unwrap();
    let state = carried_on_from(&db, earlier);
    assert_eq!(state.broken, HashSet::from([key_id.clone()]));
    assert_eq!(state, checked_in_full(&db));
    let earlier = checked_now(&db);
    played(&db, &game);
    let state = carried_on_from(&db, earlier);
    assert_eq!(state.broken, HashSet::from([key_id.clone()]));
    assert_eq!(state, checked_in_full(&db));
}

#[test]
fn outside_entry_never_signed_over() {
    let (db, game) = setup();
    played(&db, &game);
    let key_id = key_id().unwrap();
    // A pin made up in the database, linked right, with a signature that
    // is not this PC's.
    let (forged, _) = test_pc("forger");
    db.with_conn(|conn| {
        let last = tail(conn, &key_id)?;
        write_entry(conn, &forged, &key_id, last, ENTRY_PINNED, None, &json!({}))
    })
    .unwrap();
    assert_eq!(checked_in_full(&db).broken, HashSet::from([key_id.clone()]));

    // More play pins again, and the ledger still shows the change.
    played(&db, &game);
    played(&db, &game);
    assert_eq!(checked_in_full(&db).broken, HashSet::from([key_id]));
}

#[test]
fn filled_gap_rechecks_ledger() {
    let (db, game) = setup();
    played(&db, &game);
    let key_id = key_id().unwrap();
    let taken = db
        .with_conn(|conn| {
            let entry = conn.query_row(
                &format!(
                    "SELECT {ENTRY_COLUMNS} FROM ledger_entries
                             WHERE key_id = ?1 AND sequence = 2"
                ),
                [&key_id],
                ledger_row,
            )?;
            conn.execute(
                "DELETE FROM ledger_entries WHERE key_id = ?1 AND sequence = 2",
                [&key_id],
            )?;
            Ok(entry)
        })
        .unwrap();
    assert!(checked_in_full(&db).broken.contains(&key_id));
    let earlier = checked_now(&db);

    // Put back, the entry lies past the newest row checked.
    db.with_conn(|conn| {
        conn.execute(
            &format!(
                "INSERT INTO ledger_entries ({ENTRY_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
            ),
            rusqlite::params![
                taken.key_id,
                taken.sequence,
                taken.entry_type,
                taken.session_id,
                taken.recorded_at,
                taken.payload_json,
                taken.hash_prev,
                taken.hash_self,
                taken.signature
            ],
        )
        .map_err(map_db)
    })
    .unwrap();
    let state = carried_on_from(&db, earlier);
    assert!(state.broken.is_empty());
    assert_eq!(state, checked_in_full(&db));
}

#[test]
fn changed_row_stops_carried_check() {
    let (db, game) = setup();
    played(&db, &game);
    let earlier = checked_now(&db);
    // The newest row checked gives way to one that does not follow, under
    // the same row number.
    db.with_conn(|conn| {
        conn.execute_batch(
            "CREATE TEMP TABLE newest AS
                     SELECT * FROM ledger_entries ORDER BY rowid DESC LIMIT 1;
                 DELETE FROM ledger_entries
                     WHERE rowid = (SELECT MAX(rowid) FROM ledger_entries);
                 INSERT INTO ledger_entries
                     SELECT key_id, sequence, entry_type, session_id, recorded_at,
                            payload_json, hash_prev, 'changed', signature
                     FROM newest;
                 DROP TABLE newest;",
        )
        .map_err(map_db)
    })
    .unwrap();
    let state = carried_on_from(&db, earlier);
    assert!(state.broken.contains(&key_id().unwrap()));
    assert_eq!(state, checked_in_full(&db));
}

#[test]
fn outside_edit_shows_next_look() {
    // Another program changed an old entry and left its hash.
    let dir = crate::test_support::scratch("ledger-outside");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("vaultime.db");
    let db = Database::open(&path).unwrap();
    devices::ensure_device(&db, DEVICE, "linux", "0.0.0").unwrap();
    db.with_transaction(|conn| begin_if_empty(conn, "first_start"))
        .unwrap();
    let game = add_game(&db, "Game");
    played(&db, &game);
    assert!(db.with_conn(ledger_state).unwrap().broken.is_empty());
    let key = key_id().unwrap();

    // Its hash left as it was, so only hashing the entry again finds it.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE ledger_entries SET payload_json = '{}' WHERE sequence = 1",
            [],
        )
        .unwrap();
    played(&db, &game);
    let state = db.with_conn(ledger_state).unwrap();
    assert!(state.broken.contains(&key));
    assert_ne!(key_id().unwrap(), key, "it went on under a new key");
    drop(db);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn untrusted_device_known_by_none() {
    // A device seen in a merge without keys trusted for it.
    let (db, _) = setup();
    let known = |device: &str| db.with_conn(|conn| known_keys(conn, device)).unwrap();
    assert_eq!(known("phone"), Some(HashSet::new()));

    outside(
        &db,
        "INSERT INTO devices (id, platform, app_version, merged_at)
         VALUES ('laptop', 'windows', '0.7.0', '2026-12-01T20:00:00Z')",
    );
    assert_eq!(known("laptop"), None);

    let keys = HashSet::from(["ab".repeat(32)]);
    for device in ["laptop", "phone"] {
        db.with_conn(|conn| trust_keys(conn, device, &keys))
            .unwrap();
        assert_eq!(known(device), Some(keys.clone()), "{device}");
    }
}

#[test]
fn backup_comes_after_key_entry() {
    // And past it for a key this PC signed with before.
    let (db, _) = setup();
    let head = db
        .with_conn(|conn| backup_head(conn, &this_device()?))
        .unwrap()
        .unwrap();
    let other = Head {
        key: "another key".into(),
        sequence: 3,
        hash: "hash".into(),
    };
    let after = |seen: &[Head]| {
        db.with_conn(|conn| comes_after(conn, &this_device()?, seen))
            .unwrap()
    };
    assert!(after(&[]));
    assert!(after(std::slice::from_ref(&other)));
    // The same entry again comes after only as the key it signs with now.
    assert!(after(&[other.clone(), head.clone()]));
    assert!(!after(&[head.clone(), other.clone()]));
    // An install that went on with a key signed with before comes after.
    db.with_conn(|conn| trust_keys(conn, "laptop", &HashSet::from(["a laptop key".to_owned()])))
        .unwrap();
    assert!(after(&[head.clone(), other.clone()]));
    let forked = Head {
        hash: "another hash".into(),
        ..head
    };
    assert!(!after(&[other, forked]));
}

/// Whether the late pins of a session say this run held their hashes.
fn late_held(db: &Database, session: &str) -> Vec<bool> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT json_extract(payload_json, '$.held') FROM ledger_entries
             WHERE session_id = ?1 AND entry_type = 'pinned_late' ORDER BY rowid",
        )?;
        let rows = stmt.query_map([session], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_db)
    })
    .unwrap()
}

#[test]
fn owed_pins_sign_late() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let session = recording(|| played(&db, &game));
    assert!(pinned_types(&db, &session).is_empty());
    assert_eq!(problem(&db, &session), None);
    assert!(!may_share().unwrap());
    // Nothing else signs while the key waits.
    let refused = db.with_conn(|conn| record_removed(conn, &session, "gone"));
    assert_eq!(refused.unwrap_err().kind(), "locked");
    db.wait_for_look(Some(std::time::Duration::ZERO));
    assert_eq!(read_key(&db, false).unwrap(), KeyState::Ready);
    // The pins that went in ask the look at the trust of copies.
    assert!(db.look_asked());
    // A session that started while the key waited names no pin interval,
    // so its checkpoints go unpinned.
    assert_eq!(
        pinned_as(&db, &session, ENTRY_PINNED_LATE),
        ["started", "ended"]
    );
    assert_eq!(late_held(&db, &session), [true, true]);
    assert_eq!(problem(&db, &session), None);
    assert!(may_share().unwrap());
    act_as(None);
}

#[test]
fn no_owed_pins_no_look() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, _) = setup();
    let_key_wait();
    db.wait_for_look(Some(std::time::Duration::ZERO));
    assert_eq!(read_key(&db, false).unwrap(), KeyState::Ready);
    // No pin went in, so no copy ranks anew.
    assert!(!db.look_asked());
    act_as(None);
}

#[test]
fn new_unbegun_key_carries_sessions() {
    act_as(Some(&test_pc(DEVICE)));
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, DEVICE, "linux", "0.0.0").unwrap();
    let game = add_game(&db, "Game");
    // Play from before ledgers, on a first start whose key waits unbegun.
    let session = played(&db, &game);
    db.with_conn(|conn| {
        conn.execute("DELETE FROM ledger_entries", [])
            .map_err(map_db)
    })
    .unwrap();
    super::identity::with_identity(|pc| {
        pc.made_now = true;
        pc.key_before = false;
    })
    .unwrap();
    let_key_wait();
    begin_anew(&db, true).unwrap();
    // Its ledger began as a first start's, with the session carried.
    assert_eq!(problem(&db, &session), None);
    act_as(None);
}

#[test]
fn unkept_key_shares_nothing() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, _) = setup();
    // A key no store took yet, as on a first start with a locked store.
    super::identity::with_identity(|pc| pc.kept = super::binding::Kept::Memory).unwrap();
    assert_eq!(ensure_shareable().unwrap_err().kind(), "locked");
    let proved = prove(Side::Pc, DEVICE, &[], b"exchange");
    assert_eq!(proved.unwrap_err().kind(), "locked");
    // Once the store takes it, it shares.
    share_as_player(&db).unwrap();
    assert_eq!(key_state().unwrap(), KeyState::Ready);
    assert_eq!(prove(Side::Pc, DEVICE, &[], b"exchange").unwrap().len(), 1);
    act_as(None);
}

#[test]
fn checkpoints_pinned_after_key_reads() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let session = recording(|| {
        let session = sessions::create_session(&db, &game, DEVICE).unwrap();
        checkpoint_at(&db, &session.id, 30);
        session.id
    });
    assert_eq!(read_key(&db, false).unwrap(), KeyState::Ready);
    // The first checkpoint once the key read names the interval and is
    // pinned, as are those in each new stretch of it.
    let interval = CHECKPOINT_PIN_INTERVAL_SECS;
    for at in [60, interval + 60, 2 * interval + 60] {
        checkpoint_at(&db, &session, at);
    }
    assert_eq!(
        pinned_types(&db, &session),
        ["heartbeat", "heartbeat", "heartbeat"]
    );
    assert_eq!(problem(&db, &session), None);
    // A recovery caps it again from the newest pinned checkpoint.
    let limit = db
        .with_conn(|conn| {
            let events = integrity::load_session_events(conn, &session)?;
            own_tail_limit(conn, &session, &events)
        })
        .unwrap()
        .unwrap();
    assert_eq!(limit.interval_ms, interval * 1_000);
    act_as(None);
}

#[test]
fn edit_before_late_pin() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let session = recording(|| played(&db, &game));
    lengthen_end(&db, &session);
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_mismatch"));
    read_key(&db, false).unwrap();
    assert_eq!(problem(&db, &session).as_deref(), Some("ledger_mismatch"));
    act_as(None);
}

#[test]
fn locked_read_keeps_waiting() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let session = recording(|| played(&db, &game));
    crate::secure_storage::lock_quietly(true);
    assert_eq!(read_key(&db, false).unwrap(), KeyState::Waiting);
    assert!(pinned_as(&db, &session, ENTRY_PINNED_LATE).is_empty());
    // The player's read may let the store ask.
    assert_eq!(read_key(&db, true).unwrap(), KeyState::Ready);
    assert_eq!(pinned_as(&db, &session, ENTRY_PINNED_LATE).len(), 2);
    crate::secure_storage::lock_quietly(false);
    act_as(None);
}

#[test]
fn restart_signs_left_play() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let session = recording(|| played(&db, &game));
    let start = db
        .with_conn(|conn| integrity::load_session_events(conn, &session))
        .unwrap()
        .remove(0);
    assert!(start.payload_json.contains(waiting::SIGNED_LATER_FIELD));
    assert!(!start.payload_json.contains(CHECKPOINT_PIN_FIELD));
    // Closed before the key read: a new run holds the key, not the hashes.
    identity::with_identity(|pc| pc.owed.clear()).unwrap();
    let key = identity::signing_key().unwrap_err();
    assert_eq!(key.kind(), "locked");
    assert_eq!(problem(&db, &session), None);
    read_key(&db, false).unwrap();
    assert_eq!(pinned_as(&db, &session, ENTRY_PINNED_LATE), ["ended"]);
    assert_eq!(late_held(&db, &session), [false]);
    assert_eq!(problem(&db, &session), None);
    act_as(None);
}

#[test]
fn recovery_while_waiting_keeps_time() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    // Pinned until a crash, then recovered by a start whose key waits.
    let seconds = CHECKPOINT_PIN_INTERVAL_SECS + 120;
    let session = crashed_after(&db, &game, seconds);
    let_key_wait();
    let recovered =
        recording(|| sessions::recover_session(&db, &session, "startup_orphan_cleanup").unwrap());
    assert_eq!(recovered.runtime_ms, seconds * 1_000);
    assert_eq!(problem(&db, &session), None);
    // Closed before the key read, the next run signs the recovery late.
    identity::with_identity(|pc| pc.owed.clear()).unwrap();
    read_key(&db, false).unwrap();
    assert_eq!(pinned_as(&db, &session, ENTRY_PINNED_LATE), ["recovered"]);
    assert_eq!(problem(&db, &session), None);
    act_as(None);
}

#[test]
fn rolled_back_pin_dropped() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let_key_wait();
    let undone = recording(|| {
        db.with_transaction(|conn| {
            let session = uuid::Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO sessions (id, game_id, device_id, started_at_wall, runtime_ms,
                     elapsed_monotonic_ms, active_ms, idle_ms, integrity_status, closed_cleanly)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, 'local', 0)",
                rusqlite::params![session, game, DEVICE, integrity::now_timestamp()],
            )
            .map_err(map_db)?;
            integrity::append_session_event(
                conn,
                &session,
                "started",
                &integrity::now_timestamp(),
                Some(0),
                "{}",
            )?;
            Err::<(), _>(crate::error::VaultimeError::Tracking("undone".into()))
        })
    });
    assert!(undone.is_err());
    assert!(identity::with_identity(|pc| pc.owed.is_empty()).unwrap());
    act_as(None);
}

#[test]
fn new_key_signs_owed_play() {
    act_as(Some(&test_pc(DEVICE)));
    let (db, game) = setup();
    let old = key_id().unwrap();
    let_key_wait();
    let session = recording(|| played(&db, &game));
    assert_eq!(begin_anew(&db, true).unwrap(), KeyState::Ready);
    let new = key_id().unwrap();
    assert_ne!(new, old);
    assert!(own_keys().unwrap().contains(&old));
    assert_eq!(pinned_as(&db, &session, ENTRY_PINNED_LATE).len(), 2);
    assert_eq!(problem(&db, &session), None);
    // Nothing that could sign a handover was left.
    assert_eq!(handed_over_to(&db, &new), None);
    act_as(None);
}
