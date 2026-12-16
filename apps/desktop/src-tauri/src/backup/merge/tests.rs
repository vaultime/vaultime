// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, HashMap};

use chrono::TimeDelta;
use serde_json::json;

use super::*;
use crate::backup::testing::{MINUTE, Pc};
use crate::backup::{
    BACKUP_MANIFEST_FILE, collect_backup_files, compute_overall_checksum, import_local_backup,
    write_manifest,
};
use crate::constants::{
    MERGED_BACKUPS_SETTING, PLAY_SLICES_VERSION, PLAY_SLICES_VERSION_SETTING,
    RELAYED_SESSION_WAIT_SECS, USAGE_TIMELINE_SLACK_MS,
};
use crate::db::models::CreateGame;
use crate::db::repo::sessions::Checkpoint;
use crate::db::repo::{annotations, corrections, devices, sessions, settings};
use crate::integrity::STATUS_LOCAL;
use crate::playtime::totals;
use crate::tracking::live::LiveSessions;

/// Changes a backup the way someone could, its checksums made to match.
fn rewrite(backup: &Path, change: impl FnOnce(&Connection)) {
    rewrite_as(backup, change, |_| {});
}

/// `rewrite`, with `describe` changing what the manifest says of it.
fn rewrite_as(
    backup: &Path,
    change: impl FnOnce(&Connection),
    describe: impl FnOnce(&mut LocalBackupManifest),
) {
    let conn = Connection::open(backup.join(DATABASE_FILE)).unwrap();
    change(&conn);
    drop(conn);
    let manifest_path = backup.join(BACKUP_MANIFEST_FILE);
    let mut manifest: LocalBackupManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    describe(&mut manifest);
    manifest.files = collect_backup_files(backup)
        .unwrap()
        .into_iter()
        .filter(|file| file.path != BACKUP_MANIFEST_FILE)
        .collect();
    manifest.overall_checksum = compute_overall_checksum(
        &manifest.backup_id,
        &manifest.created_at,
        &manifest.app_version,
        &manifest.source_device_id,
        &manifest.schema_migrations,
        &manifest.files,
    );
    write_manifest(backup, &manifest).unwrap();
}

/// Writes a longer ended event over the real one, hashed the way the
/// tracker hashes, with the row to match: a rewrite that keeps the
/// session's own chain sound.
fn lengthen(conn: &Connection, session_id: &str) {
    let (sequence, wall, previous): (i64, String, String) = conn
        .query_row(
            "SELECT sequence, event_time_wall, hash_prev FROM session_events
                 WHERE session_id = ?1 AND event_type = 'ended'",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let payload = r#"{"runtime_ms":7200000,"active_ms":7200000,"idle_ms":0,"integrity_status":"local","closed_cleanly":true}"#;
    let hash = integrity::compute_event_hash(
        session_id,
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
        params![payload, hash, session_id, sequence],
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET runtime_ms = 7200000, elapsed_monotonic_ms = 7200000,
                 active_ms = 7200000 WHERE id = ?1",
        [session_id],
    )
    .unwrap();
}

fn link(game: &str, to: Option<&str>) -> GameChoice {
    GameChoice {
        game_id: game.into(),
        linked_game_id: to.map(str::to_owned),
    }
}

/// The artwork fetch for a backup that holds all of its images.
fn nothing_to_fetch(_: &Path, _: &[String]) -> crate::error::Result<()> {
    Ok(())
}

/// Gives `game` of `pc` a cover in its artwork cache. Returns its asset id.
fn give_cover(pc: &Pc, game: &str) -> String {
    let cached = pc.assets.cache_dir().join(game).join("cover.jpg");
    fs::create_dir_all(cached.parent().unwrap()).unwrap();
    fs::write(&cached, format!("cover of {game}")).unwrap();
    crate::db::repo::game_assets::create_asset(
        &pc.db,
        game,
        "cover",
        "scanned_local",
        "/games/cover.jpg",
        Some(&cached.to_string_lossy()),
        None,
    )
    .unwrap()
    .id
}

#[test]
fn fetches_only_unlinked_games_images() {
    // The cloud backup lists its images but holds none of them.
    let laptop = Pc::new("laptop");
    let linked = laptop.game("Hades", Some("1145360"));
    let alone = laptop.game("Celeste", None);
    for game in [&linked, &alone] {
        laptop.play(game, 20);
        give_cover(&laptop, game);
    }
    laptop.act();
    let registered = ledger::own_keys().unwrap();
    let backup = laptop.back_up();
    // As the cloud hands it out, the images listed but not there.
    let held = laptop.context.app_dir.join("held");
    fs::rename(backup.join(ASSET_CACHE_DIR), &held).unwrap();
    let alone_cover = format!("{ASSET_CACHE_DIR}/{alone}/cover.jpg");

    for (name, damaged) in [("desktop", false), ("other", true)] {
        let desktop = Pc::new(name);
        let ours = desktop.game("Hades", Some("1145360"));
        let asked = std::cell::RefCell::new(Vec::new());
        let fetch = |folder: &Path, paths: &[String]| {
            // The downloads hold up no upload or usage read.
            assert!(desktop.db.ledger_lock().try_lock().is_some());
            // The stats count the play before its images come.
            let counted: i64 = desktop
                .db
                .with_conn(|conn| {
                    conn.query_row(
                        "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(map_db)
                })
                .unwrap();
            assert_eq!(counted, 40 * MINUTE);
            asked.borrow_mut().extend_from_slice(paths);
            for path in paths {
                let target = folder.join(path);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::copy(
                    held.join(path.trim_start_matches(&format!("{ASSET_CACHE_DIR}/"))),
                    &target,
                )
                .unwrap();
                if damaged {
                    fs::write(&target, "changed on the way").unwrap();
                }
            }
            Ok(())
        };
        desktop.act();
        apply_from_cloud(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &backup,
            &[link(&linked, Some(&ours)), link(&alone, None)],
            false,
            FromCloud {
                backup_id: "cloud-backup",
                registered: &registered,
                fetch_artwork: &fetch,
            },
        )
        .unwrap();
        assert_eq!(*asked.borrow(), std::slice::from_ref(&alone_cover));
        let merged = desktop.assets.cache_dir().join(&alone).join("cover.jpg");
        assert_eq!(merged.is_file(), !damaged);
        assert!(!desktop.assets.cache_dir().join(&linked).exists());
        let _ = fs::remove_dir_all(backup.join(ASSET_CACHE_DIR));
    }
}

#[test]
fn rewritten_play_comes_in_once() {
    // The same play written again under another id.
    let desktop = Pc::new("desktop");
    let phone = Pc::new("phone");
    let game = phone.game("Celeste", None);
    let first = phone.play_at(&game, "2026-11-02T18:00:00Z", 40);
    desktop.merge(&phone.back_up(), &[]);

    // As after a restore of an older backup, the phone writes the same play
    // again from its usage history, under a new id.
    let again = phone.play_at(&game, "2026-11-02T18:00:00Z", 40);
    let later = phone.play_at(&game, "2026-11-02T19:00:00Z", 10);
    let backup = phone.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.already_here), (1, 2));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&first), STATUS_LOCAL);
    assert_eq!(desktop.status(&again), "missing");
    assert_eq!(desktop.status(&later), STATUS_LOCAL);

    // A copy here that fails its check keeps no sound one out.
    let third = phone.play_at(&game, "2026-11-03T18:00:00Z", 40);
    desktop.merge(&phone.back_up(), &[]);
    desktop.act();
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE session_events SET payload_json = '{}' WHERE session_id = ?1",
                [&third],
            )
            .map_err(map_db)
        })
        .unwrap();
    let fourth = phone.play_at(&game, "2026-11-03T18:00:00Z", 40);
    desktop.merge(&phone.back_up(), &[]);
    assert_eq!(desktop.status(&fourth), STATUS_LOCAL);
}

#[test]
fn two_installs_play_merges_once() {
    use crate::tracking::usage::testing::{paused, resumed};
    const DRIFT: &str = "com.example.drift";
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    /// 2026-11-02 18:00 UTC.
    const EVENING: i64 = 1_793_642_400_000;
    let old = Pc::phone("pixel-old");
    let new = Pc::phone("pixel-new");
    for phone in [&old, &new] {
        devices::note_phone_id(&phone.db, &phone.context.device_id, PIXEL).unwrap();
        phone.pick(DRIFT);
    }
    let evening = [
        resumed(EVENING, DRIFT),
        paused(EVENING + 40 * MINUTE, DRIFT),
    ];
    assert_eq!(old.read_usage(&evening, EVENING + 60 * MINUTE).sessions, 1);
    // Set up again, the phone reads the same evening before the earlier
    // install's play came in, and a later stretch.
    let mut history = evening.to_vec();
    history.extend([
        resumed(EVENING + 90 * MINUTE, DRIFT),
        paused(EVENING + 100 * MINUTE, DRIFT),
    ]);
    assert_eq!(new.read_usage(&history, EVENING + 120 * MINUTE).sessions, 2);

    for (first, second, new_after) in [(&old, &new, 1), (&new, &old, 0)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        let backup = second.back_up();
        let preview = desktop.preview(&backup).unwrap();
        assert_eq!((preview.new_sessions, preview.copies_here), (new_after, 1));
        desktop.merge(&backup, &[]);
        assert_eq!(played_that_day(&desktop, EVENING), 50 * MINUTE);
        desktop.act();
        assert_eq!(
            sessions::list_all_sessions(&desktop.db).unwrap().len(),
            3,
            "the evening twice, counted once, and the later stretch"
        );
        let phone_of = |device: &str| -> Option<String> {
            desktop
                .db
                .with_conn(|conn| {
                    conn.query_row(
                        "SELECT phone_id FROM devices WHERE id = ?1",
                        [device],
                        |row| row.get(0),
                    )
                    .map_err(map_db)
                })
                .unwrap()
        };
        assert_eq!(phone_of(&first.context.device_id).as_deref(), Some(PIXEL));
    }
}

#[test]
fn earlier_open_copy_counts_once() {
    use crate::tracking::usage::testing::{paused, resumed};
    const DRIFT: &str = "com.example.drift";
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    /// 2026-11-02 18:00 UTC.
    const EVENING: i64 = 1_793_642_400_000;
    let old = Pc::phone("pixel-old");
    let new = Pc::phone("pixel-new");
    for phone in [&old, &new] {
        devices::note_phone_id(&phone.db, &phone.context.device_id, PIXEL).unwrap();
        phone.pick(DRIFT);
    }
    // The earlier install held play from 18:00 open at 18:35 and synced
    // once more before it was gone. The game ran on to 18:50.
    assert_eq!(
        old.read_usage(&[resumed(EVENING, DRIFT)], EVENING + 35 * MINUTE)
            .sessions,
        1
    );
    let history = [
        resumed(EVENING, DRIFT),
        paused(EVENING + 50 * MINUTE, DRIFT),
    ];
    // Set up again, the phone reads that evening before the earlier
    // install's backup came to it.
    assert_eq!(new.read_usage(&history, EVENING + 70 * MINUTE).sessions, 1);

    // A PC with the open copy takes the later one in, beside which the open
    // one counts none of its time.
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    let preview = desktop.preview(&new.back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
    desktop.merge(&new.back_up(), &[]);
    assert_eq!(played_that_day(&desktop, EVENING), 50 * MINUTE);

    // The new install takes in the open copy, which counts nothing there
    // either, and so does a PC that got the later copy first.
    let laptop = Pc::new("laptop");
    laptop.merge(&new.back_up(), &[]);
    for pc in [&new, &laptop] {
        let preview = pc.preview(&old.back_up()).unwrap();
        assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
        pc.merge(&old.back_up(), &[]);
        assert_eq!(played_that_day(pc, EVENING), 50 * MINUTE);
    }
}

/// The time played on the UTC day of `at_ms`, every game together.
fn played_that_day(pc: &Pc, at_ms: i64) -> i64 {
    pc.act();
    let day = chrono::DateTime::from_timestamp_millis(at_ms)
        .unwrap()
        .date_naive();
    totals::day_totals(
        &pc.db,
        &LiveSessions::default(),
        &Utc,
        day,
        day + TimeDelta::days(1),
        at_ms + TimeDelta::days(1).num_milliseconds(),
    )
    .unwrap()
    .games
    .iter()
    .map(|total| total.runtime_ms)
    .sum()
}

/// A phone that held play from 18:00 to 18:30 open at 18:35 and backed up
/// then, whose game came back from 18:38 to 19:10, with that backup and the
/// play of the whole evening.
struct HeldThenRestored {
    phone: Pc,
    early: PathBuf,
    evening: Vec<crate::tracking::usage::RawUsageEvent>,
}

/// 2026-11-02 18:00 UTC.
const HELD_EVENING: i64 = 1_793_642_400_000;

impl HeldThenRestored {
    fn new() -> Self {
        use crate::tracking::usage::testing::{paused, resumed};
        const DRIFT: &str = "com.example.drift";
        let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
        let phone = Pc::phone("phone");
        phone.pick(DRIFT);
        let first = [resumed(at(0), DRIFT), paused(at(30), DRIFT)];
        assert_eq!(phone.read_usage(&first, at(35)).sessions, 1);
        let early = phone.back_up();
        let mut evening = first.to_vec();
        evening.extend([resumed(at(38), DRIFT), paused(at(70), DRIFT)]);
        Self {
            phone,
            early,
            evening,
        }
    }

    fn at(minutes: i64) -> i64 {
        HELD_EVENING + minutes * MINUTE
    }

    /// The phone goes on with the session at `minutes`, of the evening up
    /// to then, and backs up: the longer copy another device keeps.
    fn longer_copy(&self, minutes: i64) -> PathBuf {
        let until: Vec<_> = self
            .evening
            .iter()
            .filter(|event| event.at_ms <= Self::at(minutes))
            .cloned()
            .collect();
        assert_eq!(self.phone.read_usage(&until, Self::at(minutes)).sessions, 1);
        self.phone.back_up()
    }

    /// The phone restores its early backup and reads the evening after it,
    /// which writes the play after the session it brought back on its own.
    fn restore_and_read(&self) -> PathBuf {
        restore_own(&self.phone, &self.early);
        assert_eq!(
            self.phone.read_usage(&self.evening, Self::at(85)).sessions,
            1
        );
        assert_eq!(played_that_day(&self.phone, HELD_EVENING), 62 * MINUTE);
        self.phone.back_up()
    }

    /// The same where the phone counts the session the restore left open
    /// only up to 18:12, in a copy, before the read or after it, with that
    /// session.
    fn restore_correct_and_read(&self, before_read: bool) -> (PathBuf, Session) {
        restore_own(&self.phone, &self.early);
        self.phone.act();
        let [left] = sessions::list_all_sessions(&self.phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        let cut = crate::integrity::format_timestamp(
            chrono::DateTime::from_timestamp_millis(Self::at(12)).unwrap(),
        );
        let correct = || {
            self.phone.act();
            corrections::trim_session(&self.phone.db, &left.id, &cut, "Put it down").unwrap();
        };
        if before_read {
            correct();
        }
        assert_eq!(
            self.phone.read_usage(&self.evening, Self::at(85)).sessions,
            1
        );
        if !before_read {
            correct();
        }
        assert_eq!(played_that_day(&self.phone, HELD_EVENING), 44 * MINUTE);
        (self.phone.back_up(), left)
    }
}

/// A read of a phone whose game ran from 18:00 to 18:50 while its clock was
/// set back `back_ms` at 18:30, `read` minutes past 18:00 by the clock then,
/// which Android lists moved back by the set. The play before the set and
/// the play after it overlap in what the clock showed.
fn read_set_back(phone: &Pc, back_ms: i64, read: i64) -> crate::tracking::usage::UsageRead {
    let started_ms = HELD_EVENING - DAY_MS;
    let log = format!(
        "start 4 {started_ms} 60000 .\nset 4 {} {} .\n",
        started_ms - back_ms,
        DAY_MS + 30 * MINUTE
    );
    read_evening_set_back(phone, back_ms, read, &log)
}

/// The same read on an install that came after the set, whose clock log
/// has no line of it, so it keeps the times Android lists.
fn read_set_back_unnoted(phone: &Pc, back_ms: i64, read: i64) -> crate::tracking::usage::UsageRead {
    read_evening_set_back(phone, back_ms, read, "")
}

/// A day, in milliseconds.
const DAY_MS: i64 = 24 * 60 * MINUTE;

fn read_evening_set_back(
    phone: &Pc,
    back_ms: i64,
    read: i64,
    log: &str,
) -> crate::tracking::usage::UsageRead {
    use crate::tracking::usage::PhoneClock;
    use crate::tracking::usage::testing::{paused, resumed};
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let clock = PhoneClock {
        boot: 4,
        started_ms: HELD_EVENING - DAY_MS - back_ms,
    };
    let events = [
        resumed(at(0) - back_ms, SET_BACK_GAME),
        paused(at(50) - back_ms, SET_BACK_GAME),
    ];
    phone.read_usage_in(clock, log, &events, at(read) - back_ms)
}

/// Two installs of Vaultime on one phone.
fn two_installs() -> (Pc, Pc) {
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    let old = Pc::phone("pixel-old");
    let new = Pc::phone("pixel-new");
    for phone in [&old, &new] {
        devices::note_phone_id(&phone.db, &phone.context.device_id, PIXEL).unwrap();
        phone.pick(SET_BACK_GAME);
    }
    (old, new)
}

/// The game of `read_set_back`.
const SET_BACK_GAME: &str = "com.example.drift";

#[test]
fn set_back_parts_merge_whole() {
    // Five minutes back, and three seconds, as automatic time may set it.
    for back_ms in [5 * MINUTE, 3_000] {
        let phone = Pc::phone("phone");
        phone.pick(SET_BACK_GAME);
        // Read at 19:05 by the clock, once the game stayed away.
        assert_eq!(read_set_back(&phone, back_ms, 65).sessions, 2);
        assert_eq!(
            played_that_day(&phone, HELD_EVENING),
            50 * MINUTE,
            "{back_ms}"
        );
        let desktop = Pc::new("desktop");
        let preview = desktop.preview(&phone.back_up()).unwrap();
        assert_eq!(preview.new_sessions, 2, "{back_ms}");
        desktop.merge(&phone.back_up(), &[]);
        assert_eq!(
            played_that_day(&desktop, HELD_EVENING),
            50 * MINUTE,
            "{back_ms}"
        );
    }
}

#[test]
fn copy_beside_set_back_shares() {
    let phone = Pc::phone("phone");
    let drift = phone.pick(SET_BACK_GAME);
    assert_eq!(read_set_back(&phone, 5 * MINUTE, 65).sessions, 2);
    // The desktop ran the game too while the phone showed 18:15 to 18:25,
    // the quarter hour the set back showed twice.
    let desktop = Pc::new("desktop");
    let ours = desktop.game("Drift", None);
    desktop.play_at(&ours, "2026-11-02T18:15:00Z", 10);
    desktop.merge(&phone.back_up(), &[link(&drift, Some(&ours))]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
    desktop.act();
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(
        &desktop.db,
        &LiveSessions::default(),
        &mut shown,
        HELD_EVENING + 120 * MINUTE,
    )
    .unwrap();
    let counted: i64 = shown.iter().map(|session| session.counted_runtime_ms).sum();
    assert_eq!(counted, 50 * MINUTE);
}

#[test]
fn launchers_sum_after_set_back() {
    let phone = Pc::phone("phone");
    phone.pick(SET_BACK_GAME);
    assert_eq!(read_set_back(&phone, 5 * MINUTE, 65).sessions, 2);
    // A Steam game ran on the desktop from 18:20 to 18:40, beside the
    // quarter hour the phone showed twice.
    let desktop = Pc::new("desktop");
    let other = desktop.game("Match", Some("620"));
    desktop.play_at(&other, "2026-11-02T18:20:00Z", 20);
    desktop.merge(&phone.back_up(), &[]);
    desktop.act();
    let day = chrono::DateTime::from_timestamp_millis(HELD_EVENING)
        .unwrap()
        .date_naive();
    let days = (day, day + TimeDelta::days(1));
    let now = HELD_EVENING + DAY_MS;
    let live = LiveSessions::default();
    let links = games::links(&desktop.db).unwrap();
    let launchers = desktop
        .db
        .with_conn(|conn| totals::launcher_play(conn, &live, &Utc, &links, days, now))
        .unwrap();
    let parts: i64 = launchers.iter().map(|play| play.runtime_ms).sum();
    let played = totals::day_totals(&desktop.db, &live, &Utc, days.0, days.1, now)
        .unwrap()
        .played_ms();
    // The phone's 50 minutes hold the Steam game's, the quarter hour shown
    // twice 20 of them.
    assert_eq!(played, 50 * MINUTE);
    assert_eq!(launchers.len(), 2);
    assert_eq!(parts, played);
}

#[test]
fn open_set_back_part_counts() {
    // The part after the set stays open until the next read.
    let phone = Pc::phone("phone");
    phone.pick(SET_BACK_GAME);
    // Read at 18:55 by the clock, so the play after the set stays open.
    let read = read_set_back(&phone, 5 * MINUTE, 55);
    assert_eq!((read.sessions, read.waiting.len()), (2, 1));
    assert_eq!(played_that_day(&phone, HELD_EVENING), 50 * MINUTE);
    let desktop = Pc::new("desktop");
    desktop.merge(&phone.back_up(), &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);

    // The phone's next read ends it, which the desktop takes in.
    assert_eq!(read_set_back(&phone, 5 * MINUTE, 65).sessions, 1);
    desktop.merge(&phone.back_up(), &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
    phone.act();
    for session in sessions::list_all_sessions(&phone.db).unwrap() {
        assert!(session.ended_at_wall.is_some());
        assert_eq!(desktop.events(&session.id), phone.events(&session.id));
    }
}

#[test]
fn two_installs_set_back_once() {
    // An hour back at 18:30. One install noted it and wrote the play in two
    // parts, at 18:00 and at 17:30 as the clock showed, the other came
    // after it and wrote one session from 17:00, as Android lists it now.
    let (noted, unnoted) = two_installs();
    assert_eq!(read_set_back(&noted, 60 * MINUTE, 65).sessions, 2);
    assert_eq!(read_set_back_unnoted(&unnoted, 60 * MINUTE, 65).sessions, 1);
    let mut counted = Vec::new();
    for (first, second, copies) in [(&noted, &unnoted, 1), (&unnoted, &noted, 2)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        let preview = desktop.preview(&second.back_up()).unwrap();
        assert_eq!((preview.new_sessions, preview.copies_here), (0, copies));
        desktop.merge(&second.back_up(), &[]);
        assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
        counted.push(slice_time(&desktop));
    }
    // Both orders count the same copy.
    assert_eq!(counted[0], counted[1]);
    // Each install takes in the other's play and counts it once.
    for (phone, other) in [(&noted, &unnoted), (&unnoted, &noted)] {
        phone.merge(&other.back_up(), &[]);
        assert_eq!(played_that_day(phone, HELD_EVENING), 50 * MINUTE);
    }
}

#[test]
fn failing_copy_ranks_below_sound() {
    // The backup of one install was changed outside Vaultime, so its copies
    // of the evening fail their check here and rank below the sound one.
    let (old, new) = two_installs();
    assert_eq!(read_set_back(&old, 60 * MINUTE, 65).sessions, 2);
    assert_eq!(read_set_back_unnoted(&new, 60 * MINUTE, 65).sessions, 1);
    let changed = old.back_up();
    rewrite(&changed, |conn| {
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM sessions")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for id in &ids {
            lengthen(conn, id);
        }
    });
    let desktop = Pc::new("desktop");
    assert_eq!(desktop.preview(&changed).unwrap().failing, 2);
    desktop.merge(&changed, &[]);
    let preview = desktop.preview(&new.back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
    desktop.merge(&new.back_up(), &[]);
    new.act();
    let [sound] = sessions::list_all_sessions(&new.db)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(slice_time(&desktop)[&sound.id], sound.runtime_ms);
}

#[test]
fn open_copy_yields_to_ended() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install held play from 18:00 open at 18:35, the other read it
    // ended at 18:35:30, which the open copy covers but for half a minute.
    let (held, ended) = two_installs();
    let at = |seconds: i64| HELD_EVENING + seconds * 1_000;
    let read = held.read_usage(&[resumed(at(0), SET_BACK_GAME)], at(35 * 60));
    assert_eq!(read.sessions, 1);
    let evening = [
        resumed(at(0), SET_BACK_GAME),
        paused(at(35 * 60 + 30), SET_BACK_GAME),
    ];
    assert_eq!(ended.read_usage(&evening, at(60 * 60)).sessions, 1);
    for (first, second) in [(&held, &ended), (&ended, &held)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        let preview = desktop.preview(&second.back_up()).unwrap();
        assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
        desktop.merge(&second.back_up(), &[]);
        assert_eq!(
            played_that_day(&desktop, HELD_EVENING),
            35 * MINUTE + 30_000
        );
    }
}

/// The time each of `pc`'s sessions keeps in its slices, by session.
fn slice_time(pc: &Pc) -> HashMap<String, i64> {
    pc.db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT sessions.id, COALESCE(SUM(play_slices.runtime_ms), 0) FROM sessions
                     LEFT JOIN play_slices ON play_slices.session_id = sessions.id
                     GROUP BY sessions.id",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
}

#[test]
fn read_launcher_keeps_its_parts() {
    use crate::tracking::usage::testing::{paused, resumed};
    const MATCH: &str = "com.example.match";
    // One install read a launcher from 18:00 to 18:30 with a game in it
    // from 18:10 to 18:20, the other the launcher to 18:50.
    let (old, new) = two_installs();
    old.pick(MATCH);
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let short = [
        resumed(at(0), SET_BACK_GAME),
        resumed(at(10), MATCH),
        paused(at(20), MATCH),
        paused(at(30), SET_BACK_GAME),
    ];
    assert_eq!(old.read_usage(&short, at(40)).sessions, 2);
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&new.back_up(), &[]);
    desktop.act();
    let launcher = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .into_iter()
        .find(|session| {
            session.device_id == old.context.device_id && session.runtime_ms == 30 * MINUTE
        })
        .unwrap();
    // The switch belongs to the game it shows as.
    let shown_game: String = desktop
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE((SELECT linked_game_id FROM game_links WHERE game_id = ?1), ?1)",
                [&launcher.game_id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    crate::library::set_steps_aside(&desktop.db, &shown_game, true).unwrap();
    // The launcher sets the game's time aside and yields the rest to the
    // longer copy, which the read takes from the stored rows alone.
    let parts = |desktop: &Pc| {
        let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
        totals::as_shown(&desktop.db, &LiveSessions::default(), &mut shown, at(120)).unwrap();
        let shown = shown
            .iter()
            .find(|session| session.id == launcher.id)
            .unwrap();
        [
            shown.set_aside_ms,
            shown.copy_overlap_ms,
            shown.counted_runtime_ms,
        ]
        .map(|ms| ms / MINUTE)
    };
    assert_eq!(parts(&desktop), [10, 20, 0]);
    let yielded: i64 = desktop
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT SUM(yielded_runtime_ms) FROM play_spans WHERE session_id = ?1",
                [&launcher.id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(yielded, 20 * MINUTE);
    crate::playtime::slices::rebuild_all(&desktop.db).unwrap();
    assert_eq!(parts(&desktop), [10, 20, 0]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 60 * MINUTE);
}

#[test]
fn later_copy_cuts_copy_here() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from 18:00 to 18:30, the other the whole of it
    // to 18:50.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = old.read_usage(
        &[resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)],
        at(40),
    );
    assert_eq!(read.sessions, 1);
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    let [short] = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .try_into()
        .unwrap();
    desktop.merge(&new.back_up(), &[]);
    let kept = |desktop: &Pc| {
        let time = slice_time(desktop);
        let long = time.keys().find(|id| **id != short.id).unwrap().clone();
        (time[&short.id], time[&long])
    };
    // The longer copy ranks above it and covers it, so it counts nothing.
    assert_eq!(kept(&desktop), (0, 50 * MINUTE));
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(&desktop.db, &LiveSessions::default(), &mut shown, at(120)).unwrap();
    let shown = shown.iter().find(|session| session.id == short.id).unwrap();
    assert_eq!(
        (
            shown.runtime_ms,
            shown.counted_runtime_ms,
            shown.copy_overlap_ms
        ),
        (30 * MINUTE, 0, 30 * MINUTE)
    );
    // Built again whole, each app at a time, the same.
    crate::playtime::slices::rebuild_all(&desktop.db).unwrap();
    assert_eq!(kept(&desktop), (0, 50 * MINUTE));
}

#[test]
fn open_copy_beside_closed_once() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install holds play from 18:00 open at 18:35, the other read the
    // game from 18:20 to 19:00 ended, which ranks above the open copy.
    let (held, ended) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = held.read_usage(&[resumed(at(0), SET_BACK_GAME)], at(35));
    assert_eq!(read.sessions, 1);
    let later = [
        resumed(at(20), SET_BACK_GAME),
        paused(at(60), SET_BACK_GAME),
    ];
    assert_eq!(ended.read_usage(&later, at(70)).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&held.back_up(), &[]);
    desktop.merge(&ended.back_up(), &[]);
    let [open] = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .into_iter()
        .filter(|session| session.ended_at_wall.is_none())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    // The open copy keeps its slices up to 18:20, where the ended one
    // takes over, so the shared stretch counts once.
    let stored = slice_time(&desktop);
    assert_eq!(stored[&open.id], 20 * MINUTE);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 60 * MINUTE);
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(&desktop.db, &LiveSessions::default(), &mut shown, at(120)).unwrap();
    let counted: i64 = shown.iter().map(|session| session.counted_runtime_ms).sum();
    assert_eq!(counted, 60 * MINUTE);
    let open_shown = shown.iter().find(|session| session.id == open.id).unwrap();
    assert_eq!(
        (open_shown.counted_runtime_ms, open_shown.copy_overlap_ms),
        (20 * MINUTE, 15 * MINUTE)
    );
    // Built again whole, the same.
    crate::playtime::slices::rebuild_all(&desktop.db).unwrap();
    assert_eq!(slice_time(&desktop), stored);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 60 * MINUTE);
}

#[test]
fn other_phone_play_no_copy() {
    use crate::tracking::usage::testing::{paused, resumed};
    // Two phones played the app at the same time.
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    let phones = [
        ("pixel", "0123456789abcdef0123456789abcdef"),
        ("tablet", "fedcba9876543210fedcba9876543210"),
    ]
    .map(|(device, phone_id)| {
        let phone = Pc::phone(device);
        devices::note_phone_id(&phone.db, device, phone_id).unwrap();
        phone.pick(SET_BACK_GAME);
        assert_eq!(phone.read_usage(&evening, at(45)).sessions, 1);
        phone
    });
    let desktop = Pc::new("desktop");
    desktop.merge(&phones[0].back_up(), &[]);
    let preview = desktop.preview(&phones[1].back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (1, 0));
    desktop.merge(&phones[1].back_up(), &[]);
    assert!(
        slice_time(&desktop)
            .values()
            .all(|&kept| kept == 30 * MINUTE)
    );
}

/// The journal week of `pc` that holds `HELD_EVENING`, a Monday.
fn held_week(pc: &Pc) -> crate::playtime::journal::JournalWeek {
    week_from(pc, HELD_EVENING)
}

/// The journal week of `pc` from the Monday of `at_ms`.
fn week_from(pc: &Pc, at_ms: i64) -> crate::playtime::journal::JournalWeek {
    pc.act();
    let monday = chrono::DateTime::from_timestamp_millis(at_ms)
        .unwrap()
        .date_naive();
    let now = HELD_EVENING + TimeDelta::days(1).num_milliseconds();
    crate::playtime::journal::journal_week(&pc.db, &LiveSessions::default(), &Utc, monday, now)
        .unwrap()
}

#[test]
fn journal_folds_copy_counting_nothing() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from 18:00 to 18:30, another the whole of it to
    // 18:50, which counts it all, and a third from 18:20 to 19:00, which
    // counts what lies past 18:50.
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    let (old, new) = two_installs();
    let mid = Pc::phone("pixel-mid");
    devices::note_phone_id(&mid.db, "pixel-mid", PIXEL).unwrap();
    mid.pick(SET_BACK_GAME);
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    for (phone, from, to) in [(&old, 0, 30), (&new, 0, 50), (&mid, 20, 60)] {
        let play = [
            resumed(at(from), SET_BACK_GAME),
            paused(at(to), SET_BACK_GAME),
        ];
        assert_eq!(phone.read_usage(&play, at(to + 15)).sessions, 1);
    }
    let ids = [&old, &new, &mid].map(|phone| {
        phone.act();
        let [read] = sessions::list_all_sessions(&phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        read.id
    });
    let desktop = Pc::new("desktop");
    for phone in [&old, &new, &mid] {
        desktop.merge(&phone.back_up(), &[]);
    }
    let week = held_week(&desktop);
    let [short, long, late] = ids;
    // The short one folds into the line of the copy ranked highest.
    assert_eq!(
        week.copies,
        BTreeMap::from([(long.clone(), vec![short.clone()])])
    );
    let day = &week.days[0];
    assert_eq!(day.session_ids, [long.clone(), late.clone()]);
    let drawn: Vec<(&str, i64, i64)> = day
        .parts
        .iter()
        .map(|part| (part.session_id.as_str(), part.start_ms, part.end_ms))
        .collect();
    assert_eq!(
        drawn,
        [
            (long.as_str(), at(0), at(50)),
            (late.as_str(), at(50), at(60))
        ]
    );
    assert_eq!((week.sessions_count, week.shares.len()), (2, 2));

    // The list of every session folds it the same way, and each copy that
    // yields names the device whose copy holds that time.
    desktop.act();
    let now = HELD_EVENING + DAY_MS;
    let live = LiveSessions::default();
    let mut all = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(&desktop.db, &live, &mut all, now).unwrap();
    let folded = desktop
        .db
        .with_conn(|conn| crate::playtime::journal::fold_listed(conn, &all))
        .unwrap();
    assert_eq!(folded.lines, week.copies);
    assert!(folded.unshown.is_empty());
    let shown = |id: &str| all.iter().find(|session| session.id == id).unwrap();
    assert_eq!(shown(&late).copy_overlap_ms, 30 * MINUTE);
    assert_eq!(
        shown(&late).copy_overlap_device.as_deref(),
        Some("pixel-new")
    );
    // Two other devices' copies that hold time meet the short one.
    assert_eq!(shown(&short).copy_overlap_ms, 30 * MINUTE);
    assert_eq!(shown(&short).copy_overlap_device, None);
    assert!(!shown(&short).counts_as_play && shown(&late).counts_as_play);
    assert_eq!(shown(&long).copy_overlap_ms, 0);
}

#[test]
fn first_play_skips_uncounted_copy() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from just before 18:00 to 18:30, the other from
    // 18:00 to 18:50, which counts all of the first but for the slack.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let early = at(0) - USAGE_TIMELINE_SLACK_MS / 2;
    for (phone, from, to) in [(&old, early, at(30)), (&new, at(0), at(50))] {
        let play = [resumed(from, SET_BACK_GAME), paused(to, SET_BACK_GAME)];
        assert_eq!(phone.read_usage(&play, to + 15 * MINUTE).sessions, 1);
    }
    let desktop = Pc::new("desktop");
    for phone in [&old, &new] {
        desktop.merge(&phone.back_up(), &[]);
    }
    desktop.act();
    let live = LiveSessions::default();
    let now = HELD_EVENING + DAY_MS;
    let mut all = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(&desktop.db, &live, &mut all, now).unwrap();
    let wall_ms = crate::playtime::slices::wall_ms;
    let short = all
        .iter()
        .find(|session| wall_ms(&session.started_at_wall) == Some(early))
        .unwrap();
    assert!(!short.counts_as_play);
    // Play first lies where the copy that counts it begins.
    let first = totals::first_play(&desktop.db, &live, None, now).unwrap();
    assert_eq!(first.as_deref().and_then(wall_ms), Some(at(0)));
}

#[test]
fn changed_copy_yields_to_sound() {
    // A database tool marks the later copy Manual, moves its start two
    // hours or closes the longer one a minute in, which leaves the events
    // of each as they were.
    let manual = "UPDATE sessions SET integrity_status = 'manual' WHERE id = ?1";
    let moved = "UPDATE sessions
        SET started_at_wall = strftime('%Y-%m-%dT%H:%M:%fZ', started_at_wall, '+2 hours')
        WHERE id = ?1";
    let closed = "UPDATE sessions
        SET ended_at_wall = strftime('%Y-%m-%dT%H:%M:%fZ', started_at_wall, '+1 minute')
        WHERE id = ?1";
    for (later, change) in [(true, manual), (true, moved), (false, closed)] {
        let held = HeldThenRestored::new();
        let desktop = Pc::new("desktop");
        desktop.merge(&held.longer_copy(50), &[]);
        desktop.merge(&held.restore_and_read(), &[]);
        assert_eq!(played_that_day(&desktop, HELD_EVENING), 62 * MINUTE);
        desktop.act();
        let changed = sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .find(|session| session.ended_at_wall.is_some() == later)
            .unwrap();
        let copy = || {
            desktop
                .db
                .with_conn(|conn| crate::tracking::usage::copies::copy_of(conn, &changed.id))
                .unwrap()
                .map(|(copy, _)| (copy.start_ms, copy.end_ms))
        };
        let read = copy();
        desktop
            .db
            .with_conn(|conn| conn.execute(change, [&changed.id]).map_err(map_db))
            .unwrap();
        // As a copy it lies where its events put it, and it fails its check.
        assert_eq!(copy(), read, "{change}");
        if later {
            crate::playtime::slices::rebuild_all(&desktop.db).unwrap();
            assert_eq!(
                played_that_day(&desktop, HELD_EVENING),
                62 * MINUTE,
                "{change}"
            );
        }
    }
}

/// Two installs' copies of one evening's play, the other's read from
/// `first` to `last` after 18:00, this one's from `from` to `to`, in
/// milliseconds: this install once it merged the other's, with the ids of
/// the other's copy and its own.
fn own_copy_of((first, last): (i64, i64), (from, to): (i64, i64)) -> (Pc, String, String) {
    use crate::tracking::usage::testing::{paused, resumed};
    let (other, own) = two_installs();
    for (phone, from, to) in [(&other, first, last), (&own, from, to)] {
        let play = [
            resumed(HELD_EVENING + from, SET_BACK_GAME),
            paused(HELD_EVENING + to, SET_BACK_GAME),
        ];
        let read = phone.read_usage(&play, HELD_EVENING + to + 15 * MINUTE);
        assert_eq!(read.sessions, 1);
    }
    let [line, copy] = [&other, &own].map(|phone| {
        phone.act();
        let [read] = sessions::list_all_sessions(&phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        read.id
    });
    own.merge(&other.back_up(), &[]);
    (own, line, copy)
}

#[test]
fn covering_own_copy_corrects_line() {
    const SECOND: i64 = 1000;
    // This install read the play but for the last 30 seconds.
    let (own, line, copy) = own_copy_of((0, 50 * MINUTE), (0, 50 * MINUTE - 30 * SECOND));
    let week = held_week(&own);
    assert_eq!(
        week.copies,
        BTreeMap::from([(line.clone(), vec![copy.clone()])])
    );
    let corrected = crate::tracking::usage::copies::OwnCopy {
        session_id: copy.clone(),
        counts_first: true,
    };
    assert_eq!(week.own_copies, BTreeMap::from([(line.clone(), corrected)]));
    // Changed outside Vaultime, it fails its check, so the line's copy
    // still ranks above it once corrected.
    own.db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&copy],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    assert!(!held_week(&own).own_copies[&line].counts_first);
}

#[test]
fn own_copy_yields_to_correction() {
    use crate::tracking::usage::testing::{paused, resumed};
    const SECOND: i64 = 1000;
    let (other, own) = two_installs();
    for (phone, to) in [(&other, 50 * MINUTE), (&own, 50 * MINUTE - 30 * SECOND)] {
        let play = [
            resumed(HELD_EVENING, SET_BACK_GAME),
            paused(HELD_EVENING + to, SET_BACK_GAME),
        ];
        let read = phone.read_usage(&play, HELD_EVENING + to + 15 * MINUTE);
        assert_eq!(read.sessions, 1);
    }
    // The other install corrected the copy of the line, at a time by its
    // clock that may come after a correction here, so one of this copy need
    // not rank above it.
    other.act();
    let [line] = sessions::list_all_sessions(&other.db)
        .unwrap()
        .try_into()
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(HELD_EVENING + 40 * MINUTE).unwrap(),
    );
    corrections::trim_session(&other.db, &line.id, &cut, "Fell asleep").unwrap();
    own.merge(&other.back_up(), &[]);
    let week = held_week(&own);
    assert!(!week.own_copies[&line.id].counts_first);
}

#[test]
fn short_own_copy_corrects_nothing() {
    const SECOND: i64 = 1000;
    // 50 seconds short at each end, more than the slack of two copies.
    let span = (50 * SECOND, 50 * MINUTE - 50 * SECOND);
    let (own, line, copy) = own_copy_of((0, 50 * MINUTE), span);
    let week = held_week(&own);
    assert_eq!(week.copies, BTreeMap::from([(line, vec![copy])]));
    assert!(week.own_copies.is_empty());
}

/// How `pc`'s pages count the sessions of the day of `HELD_EVENING`: the
/// library's games, the recent days, the year and the journal week, with
/// the longest session of the library, of the recent days and of the year,
/// and the year's sessions by length.
fn sessions_seen(pc: &Pc) -> ([usize; 4], i64, [Option<String>; 2], [usize; 5]) {
    pc.act();
    let now = HELD_EVENING + TimeDelta::days(1).num_milliseconds();
    let live = LiveSessions::default();
    let mut all = sessions::list_all_sessions(&pc.db).unwrap();
    totals::as_shown(&pc.db, &live, &mut all, now).unwrap();
    let now_utc = chrono::DateTime::from_timestamp_millis(now).unwrap();
    let games = crate::playtime::games::game_totals(&all, now_utc, now_utc);
    let today = now_utc.date_naive();
    let recent =
        crate::playtime::summaries::recent_play(&pc.db, &live, &Utc, 7, today, now).unwrap();
    let year =
        crate::playtime::summaries::year_play(&pc.db, &live, &Utc, 2026, today, now).unwrap();
    let in_games = games.iter().map(|game| game.sessions_count).sum::<i64>();
    let longest = games
        .iter()
        .map(|game| game.longest_session_ms)
        .max()
        .unwrap_or(0);
    (
        [
            usize::try_from(in_games).unwrap(),
            recent.sessions_count,
            year.sessions_count,
            held_week(pc).sessions_count,
        ],
        longest,
        [recent.longest_session, year.longest_session].map(|longest| longest.map(|each| each.id)),
        year.session_lengths,
    )
}

#[test]
fn copies_read_as_one_session() {
    use crate::tracking::usage::testing::{paused, resumed};
    // Three installs read the evening from 18:00 to 18:30, from 18:10 to
    // 18:40 and the whole of it to 18:50, which counts it all.
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    let (old, new) = two_installs();
    let mid = Pc::phone("pixel-mid");
    devices::note_phone_id(&mid.db, "pixel-mid", PIXEL).unwrap();
    mid.pick(SET_BACK_GAME);
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    for (phone, from, to) in [(&old, 0, 30), (&mid, 10, 40), (&new, 0, 50)] {
        let play = [
            resumed(at(from), SET_BACK_GAME),
            paused(at(to), SET_BACK_GAME),
        ];
        assert_eq!(phone.read_usage(&play, at(to + 15)).sessions, 1);
    }
    let desktop = Pc::new("desktop");
    for phone in [&old, &mid, &new] {
        desktop.merge(&phone.back_up(), &[]);
    }
    let (counts, longest, _, lengths) = sessions_seen(&desktop);
    assert_eq!(counts, [1; 4]);
    assert_eq!(longest, 50 * MINUTE);
    assert_eq!(lengths, [0, 1, 0, 0, 0]);
}

#[test]
fn longest_session_by_counted_time() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The earlier install read play from 18:00 to 18:30, trimmed it to
    // 18:20 and took in the other's copy to 19:25, which keeps the 55
    // minutes past 18:30, then played from 19:30 to 20:40.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let part = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(old.read_usage(&part, at(40)).sessions, 1);
    let [short] = sessions::list_all_sessions(&old.db)
        .unwrap()
        .try_into()
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(at(20)).unwrap(),
    );
    corrections::trim_session(&old.db, &short.id, &cut, "Fell asleep").unwrap();
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(85), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&whole, at(100)).sessions, 1);
    old.merge(&new.back_up(), &[]);
    let later = [
        resumed(at(0), SET_BACK_GAME),
        paused(at(30), SET_BACK_GAME),
        resumed(at(90), SET_BACK_GAME),
        paused(at(160), SET_BACK_GAME),
    ];
    assert_eq!(old.read_usage(&later, at(175)).sessions, 1);
    old.act();
    let evening = sessions::list_all_sessions(&old.db)
        .unwrap()
        .into_iter()
        .find(|session| session.started_at_wall > short.started_at_wall)
        .unwrap();
    let (counts, longest, ids, lengths) = sessions_seen(&old);
    assert_eq!(counts, [3; 4]);
    // The evening, not the copy the phone read longest, which counts 55
    // minutes of its 85.
    assert_eq!(longest, 70 * MINUTE);
    assert_eq!(ids, [Some(evening.id.clone()), Some(evening.id)]);
    assert_eq!(lengths, [0, 2, 1, 0, 0]);
}

#[test]
fn day_lines_add_up() {
    // The day holds a copy of a phone's play and time a launcher set aside.
    use crate::tracking::usage::testing::{paused, resumed};
    // A phone's play from 18:00 to 18:50 that two installs read, one of
    // them only to 18:30, then a launcher from 20:00 to 22:00 with a game
    // in it from 20:30 to 21:00.
    let (old, new) = two_installs();
    for (phone, to) in [(&old, 30), (&new, 50)] {
        let play = [
            resumed(HELD_EVENING, SET_BACK_GAME),
            paused(HELD_EVENING + to * MINUTE, SET_BACK_GAME),
        ];
        let read = phone.read_usage(&play, HELD_EVENING + (to + 15) * MINUTE);
        assert_eq!(read.sessions, 1);
    }
    let desktop = Pc::new("desktop");
    let client = desktop.game("Client", None);
    desktop.act();
    games::set_steps_aside(&desktop.db, &client, true).unwrap();
    let game = desktop.game("Match", None);
    desktop.play_at(&client, "2026-11-02T20:00:00Z", 120);
    desktop.play_at(&game, "2026-11-02T20:30:00Z", 30);
    for phone in [&old, &new] {
        desktop.merge(&phone.back_up(), &[]);
    }
    let week = held_week(&desktop);
    let [day] = week.days.as_slice() else {
        panic!("one day of play");
    };
    assert_eq!(week.copies.len(), 1);
    let lines: i64 = day
        .session_ids
        .iter()
        .map(|id| week.shares[id][0].runtime_ms)
        .sum();
    assert_eq!(day.played_ms, 170 * MINUTE);
    assert_eq!(lines, day.played_ms);
}

#[test]
fn journal_hides_copy_counted_elsewhere() {
    // A week back at 18:30. One install noted it and wrote the play in two
    // parts, the other came after it and wrote it whole a week back, as
    // Android lists it, which counts it all as the longer copy.
    let (noted, unnoted) = two_installs();
    assert_eq!(read_set_back(&noted, 7 * DAY_MS, 65).sessions, 2);
    assert_eq!(read_set_back_unnoted(&unnoted, 7 * DAY_MS, 65).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&noted.back_up(), &[]);
    desktop.merge(&unnoted.back_up(), &[]);
    // The part this week counts nothing, and the copy that holds its time
    // lies a week back, so it has no line.
    let week = held_week(&desktop);
    assert!(week.days.is_empty() && week.copies.is_empty());
    assert_eq!((week.sessions_count, week.shares.len()), (0, 0));
    let earlier = week_from(&desktop, HELD_EVENING - 7 * DAY_MS);
    let [whole] = earlier.days[0].session_ids.clone().try_into().unwrap();
    assert_eq!(earlier.copies[&whole].len(), 1);
    assert_eq!(earlier.sessions_count, 1);
}

#[test]
fn copy_counts_where_it_adds() {
    // A copy that runs past Sunday midnight adds time only in the next week.
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read Sunday 23:00 to 00:10, the other 23:30 to 00:30,
    // which yields to the longer one up to 00:10 and counts the rest.
    let (old, new) = two_installs();
    let sunday = HELD_EVENING - 19 * 60 * MINUTE;
    let at = |minutes: i64| sunday + minutes * MINUTE;
    for (phone, from, to) in [(&old, 0, 70), (&new, 30, 90)] {
        let play = [
            resumed(at(from), SET_BACK_GAME),
            paused(at(to), SET_BACK_GAME),
        ];
        assert_eq!(phone.read_usage(&play, at(to + 15)).sessions, 1);
    }
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&new.back_up(), &[]);
    // Its week folds it into the longer one's line, the next counts it.
    let earlier = week_from(&desktop, HELD_EVENING - 7 * DAY_MS);
    assert_eq!(earlier.sessions_count, 1);
    assert_eq!(earlier.copies.values().flatten().count(), 1);
    let week = held_week(&desktop);
    assert_eq!((week.sessions_count, week.carried_over), (1, 1));
}

#[test]
fn journal_draws_what_copy_keeps() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The longer copy fails its check, so it ranks below and keeps only
    // what lies past 18:30.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = old.read_usage(
        &[resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)],
        at(40),
    );
    assert_eq!(read.sessions, 1);
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    let changed = new.back_up();
    rewrite(&changed, |conn| {
        let id: String = conn
            .query_row("SELECT id FROM sessions", [], |row| row.get(0))
            .unwrap();
        lengthen(conn, &id);
    });
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&changed, &[]);
    let week = held_week(&desktop);
    assert!(week.copies.is_empty());
    let day = &week.days[0];
    assert_eq!(day.session_ids.len(), 2);
    let new_id = {
        new.act();
        let [read] = sessions::list_all_sessions(&new.db)
            .unwrap()
            .try_into()
            .unwrap();
        read.id
    };
    let drawn: Vec<(i64, i64)> = day
        .parts
        .iter()
        .filter(|part| part.session_id == new_id)
        .map(|part| (part.start_ms, part.end_ms))
        .collect();
    assert_eq!(drawn, [(at(30), at(50))]);
}

#[test]
fn corrected_copy_ranks_first() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The earlier install read play from 18:00 to 18:30 and takes in the
    // other's copy of the whole of it to 18:50, which ranks above as the
    // longer one.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = old.read_usage(
        &[resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)],
        at(40),
    );
    assert_eq!(read.sessions, 1);
    let [short] = sessions::list_all_sessions(&old.db)
        .unwrap()
        .try_into()
        .unwrap();
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    old.merge(&new.back_up(), &[]);
    let kept = |pc: &Pc| {
        let time = slice_time(pc);
        let long = time.keys().find(|id| **id != short.id).unwrap().clone();
        (time[&short.id], time[&long])
    };
    assert_eq!(kept(&old), (0, 50 * MINUTE));
    // Trimmed to 18:20, it ranks first, and the other copy leaves it what
    // it read.
    old.act();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(at(20)).unwrap(),
    );
    corrections::trim_session(&old.db, &short.id, &cut, "Fell asleep").unwrap();
    assert_eq!(kept(&old), (20 * MINUTE, 20 * MINUTE));
    assert_eq!(played_that_day(&old, HELD_EVENING), 40 * MINUTE);
}

#[test]
fn hand_play_yields_to_read() {
    // The read is of the same phone's own usage history.
    use crate::tracking::usage::testing::{paused, resumed};
    // Noted by hand from 18:10 to 18:20, then read from the usage history
    // from 18:00 to 18:30 on the same phone.
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let phone = Pc::phone("phone");
    let game = phone.pick(SET_BACK_GAME);
    phone.act();
    let by_hand = corrections::add_manual_session(
        &phone.db,
        &game,
        &phone.context.device_id,
        &crate::integrity::format_timestamp(
            chrono::DateTime::from_timestamp_millis(at(10)).unwrap(),
        ),
        10 * MINUTE,
        "Couch",
        None,
    )
    .unwrap()
    .id;
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(phone.read_usage(&evening, at(45)).sessions, 1);
    assert_eq!(slice_time(&phone)[&by_hand], 0);
    assert_eq!(played_that_day(&phone, HELD_EVENING), 30 * MINUTE);
    // And so it stays when every slice is built again.
    crate::playtime::slices::rebuild_all(&phone.db).unwrap();
    assert_eq!(slice_time(&phone)[&by_hand], 0);
}

#[test]
fn hand_play_beside_open_tail() {
    // Play by hand steps aside only where the open copy counts.
    use crate::tracking::usage::testing::{paused, resumed};
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let wall = |minutes: i64| {
        crate::integrity::format_timestamp(
            chrono::DateTime::from_timestamp_millis(at(minutes)).unwrap(),
        )
    };
    // Played by hand on the newer install at 18:22 and at 18:31.
    new.act();
    let [game] = crate::db::repo::games::list_all_games(&new.db)
        .unwrap()
        .try_into()
        .unwrap();
    let add = |minutes: i64| {
        corrections::add_manual_session(
            &new.db,
            &game.id,
            &new.context.device_id,
            &wall(minutes),
            3 * MINUTE,
            "Couch",
            None,
        )
        .unwrap()
        .id
    };
    let (cut_away, kept) = (add(22), add(31));
    // It read play from 18:00 ended at 18:30 and cut it at 18:20 by hand,
    // which ranks above the earlier install's copy, held open at 18:50.
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(45)).sessions, 1);
    let read = sessions::list_all_sessions(&new.db)
        .unwrap()
        .into_iter()
        .find(|session| session.integrity_status != crate::integrity::STATUS_MANUAL)
        .unwrap();
    corrections::trim_session(&new.db, &read.id, &wall(20), "Fell asleep").unwrap();
    assert_eq!(
        old.read_usage(&[resumed(at(0), SET_BACK_GAME)], at(50))
            .sessions,
        1
    );
    new.merge(&old.back_up(), &[]);
    // The open copy counts from 18:30, where the read of the cut one ends,
    // and the play by hand steps aside only there.
    new.act();
    let mut shown = sessions::list_all_sessions(&new.db).unwrap();
    totals::as_shown(&new.db, &LiveSessions::default(), &mut shown, at(60)).unwrap();
    let counted = |id: &str| {
        shown
            .iter()
            .find(|session| session.id == id)
            .unwrap()
            .counted_runtime_ms
    };
    assert_eq!((counted(&cut_away), counted(&kept)), (3 * MINUTE, 0));
}

#[test]
fn confirmed_key_ranks_copy_anew() {
    use crate::tracking::usage::testing::{paused, resumed};
    let (old, mut new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = old.read_usage(
        &[resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)],
        at(40),
    );
    assert_eq!(read.sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&new.back_up(), &[]);
    desktop.merge(&old.back_up(), &[]);
    let [short] = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .try_into()
        .unwrap();
    // The other install lost its key and read the whole play under a new
    // one, so its copy comes in unvouched and ranks below.
    new.me = ledger::test_pc("pixel-new");
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    let backup = new.back_up();
    desktop.merge(&backup, &[]);
    let time = slice_time(&desktop);
    let long = time.keys().find(|id| **id != short.id).unwrap().clone();
    assert_eq!(desktop.status(&long), integrity::STATUS_SUSPICIOUS);
    assert_eq!((time[&short.id], time[&long]), (30 * MINUTE, 20 * MINUTE));
    // Once the player trusts the key, it ranks above and takes it all.
    desktop.act();
    apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    let time = slice_time(&desktop);
    assert_eq!((time[&short.id], time[&long]), (0, 50 * MINUTE));
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
}

#[test]
fn unvouched_copy_outranks_failing() {
    use crate::tracking::usage::copies::Standing;
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from 18:00 to 18:50, and its backup was changed
    // outside Vaultime. The other lost its key and read the play to 18:30
    // under a new one the player did not confirm yet.
    let (changed, mut unvouched) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(changed.read_usage(&whole, at(60)).sessions, 1);
    let backup = changed.back_up();
    rewrite(&backup, |conn| {
        let id: String = conn
            .query_row("SELECT id FROM sessions", [], |row| row.get(0))
            .unwrap();
        lengthen(conn, &id);
    });
    let desktop = Pc::new("desktop");
    desktop.merge(&unvouched.back_up(), &[]);
    assert_eq!(desktop.preview(&backup).unwrap().failing, 1);
    desktop.merge(&backup, &[]);
    unvouched.me = ledger::test_pc("pixel-new");
    let part = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(unvouched.read_usage(&part, at(40)).sessions, 1);
    desktop.merge(&unvouched.back_up(), &[]);
    let [failing, honest] = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .try_into()
        .unwrap();
    let (failing, honest) = if failing.device_id == "pixel-new" {
        (honest, failing)
    } else {
        (failing, honest)
    };
    desktop.act();
    let standing = |id: &str| {
        desktop
            .db
            .with_conn(|conn| crate::tracking::usage::copies::standing(conn, id))
            .unwrap()
    };
    assert_eq!(standing(&failing.id), Standing::Failing);
    assert_eq!(standing(&honest.id), Standing::Unvouched);
    // The honest copy counts where they meet, though it is shorter, and the
    // changed one its two hours over the 20 minutes after.
    let time = slice_time(&desktop);
    assert_eq!(
        (time[&honest.id], time[&failing.id]),
        (30 * MINUTE, 120 * MINUTE * 20 / 50)
    );
}

#[test]
fn unvouched_copy_lets_read_in() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The later install took in play the earlier one read under a key the
    // player did not confirm yet, then reads the same play itself.
    let (mut old, new) = two_installs();
    new.merge(&old.back_up(), &[]);
    old.me = ledger::test_pc("pixel-old");
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(old.read_usage(&evening, at(60)).sessions, 1);
    new.merge(&old.back_up(), &[]);
    let [unvouched] = sessions::list_all_sessions(&new.db)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(new.status(&unvouched.id), integrity::STATUS_SUSPICIOUS);
    // So it writes its own copy, which ranks above and counts it all.
    assert_eq!(new.read_usage(&evening, at(60)).sessions, 1);
    let time = slice_time(&new);
    let own = time.keys().find(|id| **id != unvouched.id).unwrap().clone();
    assert_eq!(new.status(&own), STATUS_LOCAL);
    assert_eq!((time[&own], time[&unvouched.id]), (50 * MINUTE, 0));
}

#[test]
fn broken_earlier_ledger_ranks_anew() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The earlier install read play from 18:00 to 18:30 and trimmed it to
    // 18:20 under its first key, then restored, and took in the other's
    // copy of the whole of it to 18:50 under the key the restore gave it.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let part = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(old.read_usage(&part, at(40)).sessions, 1);
    let [short] = sessions::list_all_sessions(&old.db)
        .unwrap()
        .try_into()
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(at(20)).unwrap(),
    );
    corrections::trim_session(&old.db, &short.id, &cut, "Fell asleep").unwrap();
    let first_key = ledger::key_id().unwrap();
    restore_own(&old, &old.back_up());
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&whole, at(60)).sessions, 1);
    old.merge(&new.back_up(), &[]);
    // The app looks for writes of other programs as it runs.
    crate::playtime::slices::notice_outside_writes(&old.db).unwrap();
    let kept = || {
        let time = slice_time(&old);
        let long = time.keys().find(|id| **id != short.id).unwrap().clone();
        (time[&short.id], time[&long])
    };
    assert_eq!(kept(), (20 * MINUTE, 20 * MINUTE));

    // Another program changes an entry of the first key's ledger, so the
    // trimmed copy it pinned fails its check from then on, and the next
    // look for such writes ranks the copies anew.
    Connection::open(old.context.app_dir.join(DATABASE_FILE))
        .unwrap()
        .execute(
            "UPDATE ledger_entries SET payload_json = '{}' WHERE key_id = ?1 AND sequence = 1",
            [&first_key],
        )
        .unwrap();
    // Until then the journal follows the slices, as the stats do.
    let long = slice_time(&old)
        .into_keys()
        .find(|id| *id != short.id)
        .unwrap();
    let drawn = |week: &crate::playtime::journal::JournalWeek| -> Vec<(String, i64, i64)> {
        week.days[0]
            .parts
            .iter()
            .map(|part| (part.session_id.clone(), part.start_ms, part.end_ms))
            .collect()
    };
    let week = held_week(&old);
    assert!(week.copies.is_empty());
    assert_eq!(
        drawn(&week),
        [
            (short.id.clone(), at(0), at(20)),
            (long.clone(), at(30), at(50))
        ]
    );
    // Noticed, the write asks the upkeep, whose look ranks them anew.
    old.act();
    crate::playtime::slices::notice_outside_writes(&old.db).unwrap();
    assert_eq!(kept(), (20 * MINUTE, 20 * MINUTE));
    assert!(crate::playtime::slices::ensure_current(&old.db).unwrap() > 0);
    assert_eq!(kept(), (0, 50 * MINUTE));
    let week = held_week(&old);
    assert_eq!(
        week.copies,
        BTreeMap::from([(long.clone(), vec![short.id.clone()])])
    );
    assert_eq!(drawn(&week), [(long, at(0), at(50))]);
    // A start finds it current.
    assert_eq!(crate::playtime::slices::ensure_current(&old.db).unwrap(), 0);
}

#[test]
fn paired_trust_ranks_copies_anew() {
    use crate::pairing::pair::Ledger as _;
    use crate::tracking::usage::copies::Standing;
    use crate::tracking::usage::testing::{paused, resumed};
    // One install holds play from 18:00 open at 18:35. The other lost its
    // key and read the game from 18:20 to 19:00 under a new one, whose
    // backup another program changed.
    let (held, mut changed) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let desktop = Pc::new("desktop");
    desktop.merge(&changed.back_up(), &[]);
    assert_eq!(
        held.read_usage(&[resumed(at(0), SET_BACK_GAME)], at(35))
            .sessions,
        1
    );
    desktop.merge(&held.back_up(), &[]);
    changed.me = ledger::test_pc("pixel-new");
    let later = [
        resumed(at(20), SET_BACK_GAME),
        paused(at(60), SET_BACK_GAME),
    ];
    assert_eq!(changed.read_usage(&later, at(70)).sessions, 1);
    changed.act();
    let new_key = ledger::key_id().unwrap();
    let backup = changed.back_up();
    rewrite(&backup, |conn| {
        let id: String = conn
            .query_row("SELECT id FROM sessions", [], |row| row.get(0))
            .unwrap();
        lengthen(conn, &id);
    });
    desktop.merge(&backup, &[]);
    let of = |device: &str| {
        sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .find(|session| session.device_id == device)
            .unwrap()
            .id
    };
    let (open, closed) = (of("pixel-old"), of("pixel-new"));
    desktop.act();
    let standing = |id: &str| {
        desktop
            .db
            .with_conn(|conn| crate::tracking::usage::copies::standing(conn, id))
            .unwrap()
    };
    assert_eq!(standing(&closed), Standing::Unvouched);
    crate::playtime::slices::ensure_current(&desktop.db).unwrap();
    assert_eq!(
        crate::playtime::slices::ensure_current(&desktop.db).unwrap(),
        0
    );
    // The open copy holds 18:00 to 18:35, the closed one its 120 minutes
    // over the 25 after, so the shared stretch counts once.
    let kept = || {
        let time = slice_time(&desktop);
        (time[&open], time[&closed])
    };
    let before = (35 * MINUTE, 120 * MINUTE * 25 / 40);
    assert_eq!(kept(), before);
    let first_closed = || -> i64 {
        desktop
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT MIN(span_start) FROM play_spans
                         WHERE session_id = ?1 AND runtime_ms > 0",
                    [&closed],
                    |row| row.get(0),
                )
                .map_err(crate::db::repo::map_db)
            })
            .unwrap()
    };
    assert_eq!(first_closed(), at(35));
    let played = played_that_day(&desktop, HELD_EVENING);

    // A pairing trusts the new key, and the sync after it brings the
    // ledger of that key, whose pins tell the change apart.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    desktop
        .db
        .trust("pixel-new", &HashSet::from([new_key]), until)
        .unwrap();
    assert_eq!(standing(&closed), Standing::Unvouched);
    desktop.merge(&backup, &[]);
    desktop.act();
    assert_eq!(standing(&closed), Standing::Failing);
    // The pages keep the slices until the look the trust and the sync
    // asked for.
    assert_eq!(kept(), before);
    assert!(crate::playtime::slices::ensure_current(&desktop.db).unwrap() > 0);
    // Both rank as before, so the shared stretch still counts once.
    assert_eq!(kept(), before);
    assert_eq!(first_closed(), at(35));
    assert_eq!(played_that_day(&desktop, HELD_EVENING), played);
    assert_eq!(
        crate::playtime::slices::ensure_current(&desktop.db).unwrap(),
        0
    );
}

#[test]
fn trust_flips_which_copy_counts() {
    use crate::pairing::pair::Ledger as _;
    use crate::tracking::usage::copies::Standing;
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from 18:00 to 18:50, which another program
    // changed here. The other lost its key and read 18:10 to 18:40 under a
    // new one, whose backup another program changed too.
    let (kept, mut changed) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let desktop = Pc::new("desktop");
    desktop.merge(&changed.back_up(), &[]);
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(kept.read_usage(&whole, at(65)).sessions, 1);
    desktop.merge(&kept.back_up(), &[]);
    changed.me = ledger::test_pc("pixel-new");
    let part = [
        resumed(at(10), SET_BACK_GAME),
        paused(at(40), SET_BACK_GAME),
    ];
    assert_eq!(changed.read_usage(&part, at(55)).sessions, 1);
    changed.act();
    let new_key = ledger::key_id().unwrap();
    let backup = changed.back_up();
    rewrite(&backup, |conn| {
        let id: String = conn
            .query_row("SELECT id FROM sessions", [], |row| row.get(0))
            .unwrap();
        lengthen(conn, &id);
    });
    desktop.merge(&backup, &[]);
    let of = |device: &str| {
        sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .find(|session| session.device_id == device)
            .unwrap()
            .id
    };
    let (long, short) = (of("pixel-old"), of("pixel-new"));
    desktop.act();
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&long],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
    let standing = |id: &str| {
        desktop
            .db
            .with_conn(|conn| crate::tracking::usage::copies::standing(conn, id))
            .unwrap()
    };
    assert_eq!(
        (standing(&long), standing(&short)),
        (Standing::Failing, Standing::Unvouched)
    );
    crate::playtime::slices::ensure_current(&desktop.db).unwrap();
    let kept_time = || {
        let time = slice_time(&desktop);
        (time[&long], time[&short])
    };
    // The short copy ranks above the failing one and counts.
    let before = kept_time();
    assert!(before.1 > 0 && before.0 < 50 * MINUTE);

    // A pairing trusts the new key, and the sync after it brings the
    // ledger of that key, whose pins tell its change apart.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    desktop
        .db
        .trust("pixel-new", &HashSet::from([new_key]), until)
        .unwrap();
    desktop.merge(&backup, &[]);
    desktop.act();
    assert_eq!(standing(&short), Standing::Failing);
    assert_eq!(kept_time(), before);
    assert!(crate::playtime::slices::ensure_current(&desktop.db).unwrap() > 0);
    // Both fail now, so the ended copy read longer ranks first and holds
    // all of the short one.
    let after = kept_time();
    assert_eq!(after.1, 0);
    assert!(after.0 >= 50 * MINUTE);
}

#[test]
fn removed_copy_lets_other_count() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install read play from 18:00 to 18:30, the other the whole of it
    // to 18:50, which covers the shorter copy.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let part = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(old.read_usage(&part, at(40)).sessions, 1);
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(new.read_usage(&whole, at(60)).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&new.back_up(), &[]);
    desktop.act();
    crate::playtime::slices::ensure_current(&desktop.db).unwrap();
    let time = slice_time(&desktop);
    let short = time.iter().find(|(_, ms)| **ms == 0).unwrap().0.clone();
    let long = time.keys().find(|id| **id != short).unwrap().clone();

    // Another program removes the whole copy while Vaultime is closed, and
    // the next start's look finds the choice moved.
    Connection::open(desktop.context.app_dir.join(DATABASE_FILE))
        .unwrap()
        .execute("DELETE FROM sessions WHERE id = ?1", [&long])
        .unwrap();
    assert!(crate::playtime::slices::ensure_current(&desktop.db).unwrap() > 0);
    assert_eq!(slice_time(&desktop)[&short], 30 * MINUTE);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 30 * MINUTE);
}

#[test]
fn deleted_game_frees_its_copies() {
    use crate::tracking::usage::testing::{paused, resumed};
    // The desktop holds the whole play and a shorter copy of it, each in a
    // game of its own once the player unlinked them.
    let (short, long) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let whole = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(long.read_usage(&whole, at(60)).sessions, 1);
    let part = [resumed(at(0), SET_BACK_GAME), paused(at(30), SET_BACK_GAME)];
    assert_eq!(short.read_usage(&part, at(40)).sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&short.back_up(), &[]);
    desktop.merge(&long.back_up(), &[]);
    let of = |device: &str| {
        sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .find(|session| session.device_id == device)
            .unwrap()
    };
    let (whole, part) = (of("pixel-new"), of("pixel-old"));
    desktop.act();
    crate::library::link_game(&desktop.db, &part.game_id, None).unwrap();
    crate::library::link_game(&desktop.db, &whole.game_id, None).unwrap();
    assert_eq!(slice_time(&desktop)[&part.id], 0);

    // With the game of the whole play gone, the shorter copy counts.
    assert!(crate::library::delete_game(&desktop.db, &desktop.assets, &whole.game_id).unwrap());
    assert_eq!(slice_time(&desktop)[&part.id], 30 * MINUTE);
}

#[test]
fn trimmed_copy_wins_every_order() {
    use crate::tracking::usage::testing::{paused, resumed};
    // Played from 18:00 to 18:50 and trimmed to 18:20 on the phone, which
    // then went back to its backup from before it read the evening and read
    // it again. The laptop took in the trimmed copy before.
    let phone = Pc::phone("phone");
    phone.pick(SET_BACK_GAME);
    let picked = phone.back_up();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(phone.read_usage(&evening, at(70)).sessions, 1);
    phone.act();
    let [read] = sessions::list_all_sessions(&phone.db)
        .unwrap()
        .try_into()
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(at(20)).unwrap(),
    );
    corrections::trim_session(&phone.db, &read.id, &cut, "Fell asleep").unwrap();
    let laptop = Pc::new("laptop");
    laptop.merge(&phone.back_up(), &[]);
    restore_own(&phone, &picked);
    assert_eq!(phone.read_usage(&evening, at(75)).sessions, 1);
    let backups = [laptop.back_up(), phone.back_up()];
    let (played, counted) = same_in_every_order(&backups);
    assert_eq!(played, 20 * MINUTE);
    assert_eq!(counted[&read.id], 20 * MINUTE);
    let preview = laptop.preview(&backups[1]).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
    laptop.merge(&backups[1], &[]);
    assert_eq!(played_that_day(&laptop, HELD_EVENING), 20 * MINUTE);
}

#[test]
fn copies_count_alike_every_order() {
    use crate::tracking::usage::testing::{paused, resumed};
    const PIXEL: &str = "0123456789abcdef0123456789abcdef";
    // Four installs on one phone read one evening from 18:00: one ended at
    // 18:35, one at 18:36 and three seconds later all along, as its clock
    // was off, one held it open at 18:30, and one read it to 18:50 in a
    // backup changed outside Vaultime, which fails its check.
    let installs = ["pixel-a", "pixel-b", "pixel-c", "pixel-d"].map(|device| {
        let phone = Pc::phone(device);
        devices::note_phone_id(&phone.db, device, PIXEL).unwrap();
        phone.pick(SET_BACK_GAME);
        phone
    });
    let at = |seconds: i64| HELD_EVENING + seconds * 1_000;
    let reads: [(&[i64], i64); 4] = [
        (&[0, 35 * 60], 50 * 60),
        (&[3, 36 * 60 + 3], 50 * 60),
        (&[0], 30 * 60),
        (&[0, 50 * 60], 70 * 60),
    ];
    let mut ids = Vec::new();
    for (phone, (times, read_at)) in installs.iter().zip(reads) {
        let mut events = vec![resumed(at(times[0]), SET_BACK_GAME)];
        events.extend(times.get(1).map(|&end| paused(at(end), SET_BACK_GAME)));
        assert_eq!(phone.read_usage(&events, at(read_at)).sessions, 1);
        phone.act();
        let [read] = sessions::list_all_sessions(&phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        ids.push(read.id);
    }
    let mut backups: Vec<_> = installs.iter().map(Pc::back_up).collect();
    rewrite(&backups[3], |conn| lengthen(conn, &ids[3]));
    let (played, counted) = same_in_every_order(&backups);
    // The longest sound copy counts whole, those it covers nothing, also the
    // open one, and the failing one only what lies past it, where its made
    // up time shares the quarter hour with the sound one.
    assert_eq!((counted[&ids[0]], counted[&ids[2]]), (0, 0));
    assert!(counted[&ids[1]] > 34 * MINUTE && counted[&ids[3]] > 0);
    assert_eq!(played, counted.values().sum::<i64>());
    backups.clear();
}

/// The time of the evening and the time each session adds to it, by id.
type Evening = (i64, BTreeMap<String, i64>);

/// The time of the evening on `pc` and the time each of its sessions adds
/// to it.
fn evening_counted(pc: &Pc) -> Evening {
    pc.act();
    // What counts needs no check of the chains, which the choice does itself.
    let (mut shown, _) =
        sessions::list_sessions_checked(&pc.db, sessions::Checks::Remembered).unwrap();
    let evening_after = HELD_EVENING + TimeDelta::days(1).num_milliseconds();
    totals::as_shown(&pc.db, &LiveSessions::default(), &mut shown, evening_after).unwrap();
    let counted = shown
        .into_iter()
        .map(|session| (session.id, session.counted_runtime_ms))
        .collect();
    (played_that_day(pc, HELD_EVENING), counted)
}

/// Merges `backups` into a new PC first to last and last to first, and
/// checks both count the evening alike, which it returns as
/// `evening_counted` does. On the first PC it then takes in what each
/// backup brought once more in every order, through the rebuild a merge
/// runs, and checks every order counts alike too, so neither the merge nor
/// the choice of the copy that counts follows the order they came in.
fn same_in_every_order(backups: &[std::path::PathBuf]) -> Evening {
    fn orders(count: usize) -> Vec<Vec<usize>> {
        if count == 0 {
            return vec![Vec::new()];
        }
        let mut all = Vec::new();
        for order in orders(count - 1) {
            for at in 0..=order.len() {
                let mut order = order.clone();
                order.insert(at, count - 1);
                all.push(order);
            }
        }
        all
    }
    let ids = |pc: &Pc| -> Vec<String> {
        pc.act();
        let mut ids: Vec<String> = sessions::list_all_sessions(&pc.db)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        ids.sort_unstable();
        ids
    };
    let forward: Vec<usize> = (0..backups.len()).collect();
    let reverse: Vec<usize> = forward.iter().rev().copied().collect();
    let mut first: Option<(Pc, Vec<Vec<String>>, Evening)> = None;
    for order in [forward, reverse] {
        let desktop = Pc::new("desktop");
        let mut brought = vec![Vec::new(); backups.len()];
        for &index in &order {
            let before = ids(&desktop);
            desktop.merge(&backups[index], &[]);
            brought[index] = ids(&desktop)
                .into_iter()
                .filter(|id| !before.contains(id))
                .collect();
        }
        let counted = evening_counted(&desktop);
        match &first {
            None => first = Some((desktop, brought, counted)),
            Some((_, _, first)) => assert_eq!(&counted, first, "{order:?}"),
        }
    }
    let (desktop, brought, counted) = first.unwrap();
    desktop.act();
    desktop
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TABLE held_sessions AS SELECT * FROM sessions;
                 CREATE TEMP TABLE held_events AS SELECT * FROM session_events;",
            )?;
            Ok(())
        })
        .unwrap();
    let list = |ids: &[String]| serde_json::to_string(ids).unwrap();
    let all: Vec<String> = brought.concat();
    for order in orders(backups.len()) {
        desktop
            .db
            .with_conn(|conn| {
                conn.execute(
                    "DELETE FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
                    [list(&all)],
                )?;
                Ok(())
            })
            .unwrap();
        for &index in &order {
            desktop
                .db
                .with_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO sessions SELECT * FROM held_sessions
                             WHERE id IN (SELECT value FROM json_each(?1))",
                        [list(&brought[index])],
                    )?;
                    conn.execute(
                        "INSERT INTO session_events SELECT * FROM held_events
                             WHERE session_id IN (SELECT value FROM json_each(?1))",
                        [list(&brought[index])],
                    )?;
                    let ids: Vec<&str> = brought[index].iter().map(String::as_str).collect();
                    crate::playtime::slices::rebuild_merged_in(conn, &ids, &[], &[])
                })
                .unwrap();
        }
        assert_eq!(evening_counted(&desktop), counted, "{order:?}");
    }
    counted
}

#[test]
fn failing_copy_never_ends_sound() {
    use crate::tracking::usage::testing::{paused, resumed};
    // One install holds play from 18:00 open at 18:35. The other read it
    // ended at 18:50, and its backup was changed outside Vaultime, so that
    // copy fails its check here.
    let (held, ended) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let read = held.read_usage(&[resumed(at(0), SET_BACK_GAME)], at(35));
    assert_eq!(read.sessions, 1);
    let evening = [resumed(at(0), SET_BACK_GAME), paused(at(50), SET_BACK_GAME)];
    assert_eq!(ended.read_usage(&evening, at(70)).sessions, 1);
    let changed = ended.back_up();
    rewrite(&changed, |conn| {
        let id: String = conn
            .query_row("SELECT id FROM sessions", [], |row| row.get(0))
            .unwrap();
        lengthen(conn, &id);
    });
    let desktop = Pc::new("desktop");
    desktop.merge(&held.back_up(), &[]);
    assert_eq!(desktop.preview(&changed).unwrap().failing, 1);
    desktop.merge(&changed, &[]);
    held.act();
    let [open] = sessions::list_all_sessions(&held.db)
        .unwrap()
        .try_into()
        .unwrap();
    // It neither cuts the open copy nor shows it left open.
    assert!(shown_session(&desktop, &open.id).held_on.is_some());
    // Nor keeps out the end the phone gives it.
    assert_eq!(held.read_usage(&evening, at(70)).sessions, 1);
    let preview = desktop.preview(&held.back_up()).unwrap();
    assert_eq!(preview.grown_sessions, 1);
    desktop.merge(&held.back_up(), &[]);
    assert_eq!(desktop.events(&open.id), held.events(&open.id));
}

#[test]
fn restore_reread_set_back_once() {
    let phone = Pc::phone("phone");
    phone.pick(SET_BACK_GAME);
    let picked = phone.back_up();
    assert_eq!(read_set_back(&phone, 60 * MINUTE, 65).sessions, 2);
    let desktop = Pc::new("desktop");
    desktop.merge(&phone.back_up(), &[]);
    // The phone goes back to its backup from before it read the evening,
    // reads it again and writes the parts anew, which the desktop holds.
    restore_own(&phone, &picked);
    assert_eq!(read_set_back(&phone, 60 * MINUTE, 70).sessions, 2);
    let preview = desktop.preview(&phone.back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (0, 2));
    desktop.merge(&phone.back_up(), &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 50 * MINUTE);
    // Each part read again folds into the line of its first read, which
    // corrects none of them.
    let week = held_week(&desktop);
    assert_eq!(week.copies.values().flatten().count(), 2);
    assert!(week.corrects.is_empty());
    // Both copies, alike to the second, come on together in its backup.
    let laptop = Pc::new("laptop");
    let preview = laptop.preview(&desktop.back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (4, 0));
    laptop.merge(&desktop.back_up(), &[]);
    assert_eq!(played_that_day(&laptop, HELD_EVENING), 50 * MINUTE);
}

#[test]
fn skip_beside_next_day_once() {
    use crate::tracking::usage::PhoneClock;
    use crate::tracking::usage::testing::{paused, resumed};
    // In front from 18:00 to 18:10 with the clock a day ahead from 18:05,
    // set right again at 18:10, and played the next day from 18:05 to 18:10,
    // the hours the clock showed the skipped part at. Read the next day at
    // 18:30, where Android lists every event where it happened.
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let started_ms = HELD_EVENING - DAY_MS;
    let noted_log = format!(
        "start 4 {started_ms} 60000 .\nset 4 {} {} .\nset 4 {started_ms} {} .\n",
        started_ms + DAY_MS,
        DAY_MS + 5 * MINUTE,
        DAY_MS + 10 * MINUTE
    );
    let clock = PhoneClock {
        boot: 4,
        started_ms,
    };
    let events = [
        resumed(at(0), SET_BACK_GAME),
        paused(at(10), SET_BACK_GAME),
        resumed(at(24 * 60 + 5), SET_BACK_GAME),
        paused(at(24 * 60 + 10), SET_BACK_GAME),
    ];
    let now = at(24 * 60 + 30);
    let (noted, unnoted) = two_installs();
    assert_eq!(
        noted
            .read_usage_in(clock, &noted_log, &events, now)
            .sessions,
        3
    );
    assert_eq!(unnoted.read_usage_in(clock, "", &events, now).sessions, 2);
    let both_days =
        |pc: &Pc| played_that_day(pc, HELD_EVENING) + played_that_day(pc, HELD_EVENING + DAY_MS);
    assert_eq!(both_days(&noted), 15 * MINUTE);
    for (first, second) in [(&noted, &unnoted), (&unnoted, &noted)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        assert_eq!(both_days(&desktop), 15 * MINUTE);
        desktop.merge(&second.back_up(), &[]);
        assert_eq!(both_days(&desktop), 15 * MINUTE);
    }
}

#[test]
fn older_read_copy_once() {
    use crate::tracking::usage::testing::{paused, resumed};
    use crate::tracking::usage::{PhoneClock, older};
    // An install read the evening at 18:55 as Vaultime did before reads
    // placed their play on the phone's timeline. The clock went an hour
    // back after it, and a later install read the evening as Android lists
    // it then, an hour earlier than the first.
    let (old, new) = two_installs();
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let clock = |set_ms: i64| PhoneClock {
        boot: 4,
        started_ms: HELD_EVENING - DAY_MS + set_ms,
    };
    let evening = |set_ms: i64| {
        [
            resumed(at(0) + set_ms, SET_BACK_GAME),
            paused(at(40) + set_ms, SET_BACK_GAME),
        ]
    };
    let read = older::reads(|| old.read_usage_in(clock(0), "", &evening(0), at(55)));
    assert_eq!(read.sessions, 1);
    let back = -60 * MINUTE;
    assert_eq!(
        new.read_usage_in(clock(back), "", &evening(back), at(70) + back)
            .sessions,
        1
    );
    for (first, second) in [(&old, &new), (&new, &old)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        desktop.merge(&second.back_up(), &[]);
        assert_eq!(played_that_day(&desktop, HELD_EVENING), 40 * MINUTE);
    }
    // One an install read so after the phone started again, of play before
    // that start, has no place and compares by what the clocks showed.
    let earlier = Pc::phone("pixel-earlier");
    devices::note_phone_id(
        &earlier.db,
        &earlier.context.device_id,
        "0123456789abcdef0123456789abcdef",
    )
    .unwrap();
    earlier.pick(SET_BACK_GAME);
    let restarted = PhoneClock {
        boot: 5,
        started_ms: at(30),
    };
    let read = older::reads(|| earlier.read_usage_in(restarted, "", &evening(back), at(70)));
    assert_eq!(read.sessions, 1);
    let desktop = Pc::new("desktop");
    desktop.merge(&new.back_up(), &[]);
    desktop.merge(&earlier.back_up(), &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 40 * MINUTE);
}

#[test]
fn short_plays_read_twice_once() {
    use crate::tracking::usage::PhoneClock;
    use crate::tracking::usage::testing::{paused, resumed};
    // Two plays of 30 seconds, the second ten minutes and a second after the
    // first ended, read on two installs, one with its clock a second and a
    // half off, a set Android left alone, so it places them that far apart.
    let (one, other) = two_installs();
    let at = |seconds: i64| HELD_EVENING + seconds * 1_000;
    let events = [
        resumed(at(0), SET_BACK_GAME),
        paused(at(30), SET_BACK_GAME),
        resumed(at(631), SET_BACK_GAME),
        paused(at(661), SET_BACK_GAME),
    ];
    for (phone, off_ms) in [(&one, 0), (&other, 1_500)] {
        let clock = PhoneClock {
            boot: 4,
            started_ms: HELD_EVENING - DAY_MS + off_ms,
        };
        let read = phone.read_usage_in(clock, "", &events, at(1_900));
        assert_eq!(read.sessions, 2);
    }
    for (first, second) in [(&one, &other), (&other, &one)] {
        let desktop = Pc::new("desktop");
        desktop.merge(&first.back_up(), &[]);
        let preview = desktop.preview(&second.back_up()).unwrap();
        assert_eq!((preview.new_sessions, preview.copies_here), (0, 2));
        desktop.merge(&second.back_up(), &[]);
        assert_eq!(played_that_day(&desktop, HELD_EVENING), MINUTE);
    }
}

#[test]
fn open_copy_cut_at_follower() {
    // The open copy is the longer one another device kept before a restore.
    let held = HeldThenRestored::new();
    let longer = held.longer_copy(50);
    let desktop = Pc::new("desktop");
    desktop.merge(&longer, &[]);
    let restored = held.restore_and_read();
    let preview = desktop.preview(&restored).unwrap();
    assert_eq!(
        (
            preview.new_sessions,
            preview.copies_here,
            preview.conflicts.len()
        ),
        (0, 1, 0)
    );
    desktop.merge(&restored, &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 62 * MINUTE);

    // The longer copy shows left open, its record whole and what the later
    // one holds counted once with it.
    desktop.act();
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    totals::as_shown(
        &desktop.db,
        &LiveSessions::default(),
        &mut shown,
        HeldThenRestored::at(90),
    )
    .unwrap();
    sessions::show_running_elsewhere(&desktop.db, "desktop", &mut shown).unwrap();
    let open = shown
        .iter()
        .find(|session| session.left_open_on.is_some())
        .unwrap();
    let at_50 = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(HeldThenRestored::at(50)).unwrap(),
    );
    assert_eq!(open.ended_at_wall.as_deref(), Some(at_50.as_str()));
    assert_eq!(
        (open.runtime_ms, open.counted_runtime_ms),
        (42 * MINUTE, 30 * MINUTE)
    );
}

#[test]
fn late_copy_grows_counted_once() {
    // The longer copy comes in after the restored phone's, open or ended.
    for minutes in [50, 85] {
        let held = HeldThenRestored::new();
        // The laptop keeps the longer copy, open at 18:50 or ended at 19:25.
        let laptop = Pc::new("laptop");
        laptop.merge(&held.longer_copy(minutes), &[]);
        let desktop = Pc::new("desktop");
        desktop.merge(&held.restore_and_read(), &[]);
        let preview = desktop.preview(&laptop.back_up()).unwrap();
        // It grows, and the time the later session holds counts once.
        assert_eq!(preview.conflicts.len(), 0, "{:?}", preview.conflicts);
        assert_eq!((preview.grown_sessions, preview.failing), (1, 0));
        desktop.merge(&laptop.back_up(), &[]);
        assert_eq!(
            played_that_day(&desktop, HELD_EVENING),
            62 * MINUTE,
            "{minutes}"
        );
    }
}

#[test]
fn correcting_copy_converges_either_order() {
    // The laptop keeps the longer copy, open at 18:50 or ended at 19:25,
    // and the phone corrects before its read or after it.
    for (minutes, before_read) in [(50, true), (85, false)] {
        let held = HeldThenRestored::new();
        let laptop = Pc::new("laptop");
        laptop.merge(&held.longer_copy(minutes), &[]);
        let (corrected, _) = held.restore_correct_and_read(before_read);
        // The desktop takes the phone's copy first, the laptop last.
        let desktop = Pc::new("desktop");
        desktop.merge(&corrected, &[]);
        let longer = laptop.back_up();
        let preview = desktop.preview(&longer).unwrap();
        assert_eq!(preview.conflicts.len(), 0, "{:?}", preview.conflicts);
        assert_eq!((preview.grown_sessions, preview.failing), (1, 0));
        desktop.merge(&longer, &[]);
        let preview = laptop.preview(&corrected).unwrap();
        assert_eq!(preview.conflicts.len(), 0, "{:?}", preview.conflicts);
        assert_eq!(preview.failing, 0);
        laptop.merge(&corrected, &[]);
        // The phone keeps its own as it is.
        held.phone.merge(&laptop.back_up(), &[]);
        for pc in [&held.phone, &desktop, &laptop] {
            assert_eq!(
                played_that_day(pc, HELD_EVENING),
                44 * MINUTE,
                "{minutes} on {}",
                pc.context.device_id
            );
        }
    }
}

#[test]
fn copy_correction_refused_elsewhere() {
    let held = HeldThenRestored::new();
    let (corrected, left) = held.restore_correct_and_read(true);
    let desktop = Pc::new("desktop");
    desktop.merge(&corrected, &[]);
    desktop.act();
    let copy = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .into_iter()
        .find(|session| session.id != left.id && session.started_at_wall == left.started_at_wall)
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(HeldThenRestored::at(6)).unwrap(),
    );
    for id in [&left.id, &copy.id] {
        for refused in [
            corrections::trim_session(&desktop.db, id, &cut, "Put it down"),
            corrections::discard_session(&desktop.db, id, "No play"),
        ] {
            let message = refused.unwrap_err().to_string();
            assert!(message.contains("recorded on phone"), "{message}");
        }
    }
    assert_eq!(desktop.events(&left.id), held.phone.events(&left.id));
    assert_eq!(desktop.events(&copy.id), held.phone.events(&copy.id));
}

#[test]
fn correction_merges_after_later_play() {
    use crate::tracking::usage::testing::{paused, resumed};
    const DRIFT: &str = "com.example.drift";
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let phone = Pc::phone("phone");
    phone.pick(DRIFT);
    let two_evenings = [
        resumed(at(0), DRIFT),
        paused(at(40), DRIFT),
        resumed(at(24 * 60), DRIFT),
        paused(at(24 * 60 + 30), DRIFT),
    ];
    assert_eq!(
        phone.read_usage(&two_evenings, at(24 * 60 + 60)).sessions,
        2
    );
    let desktop = Pc::new("desktop");
    desktop.merge(&phone.back_up(), &[]);

    phone.act();
    let first = sessions::list_all_sessions(&phone.db)
        .unwrap()
        .into_iter()
        .min_by(|a, b| a.started_at_wall.cmp(&b.started_at_wall))
        .unwrap();
    let cut = crate::integrity::format_timestamp(
        chrono::DateTime::from_timestamp_millis(at(25)).unwrap(),
    );
    corrections::trim_session(&phone.db, &first.id, &cut, "Fell asleep").unwrap();
    let preview = desktop.preview(&phone.back_up()).unwrap();
    assert_eq!(preview.grown_sessions, 1);
    desktop.merge(&phone.back_up(), &[]);
    assert_eq!(desktop.events(&first.id), phone.events(&first.id));
}

#[test]
fn ended_copy_counts_follower_once() {
    // The ended copy is the longer one another device kept.
    let held = HeldThenRestored::new();
    let longer = held.longer_copy(85);
    let desktop = Pc::new("desktop");
    desktop.merge(&longer, &[]);
    let restored = held.restore_and_read();
    let preview = desktop.preview(&restored).unwrap();
    assert_eq!((preview.new_sessions, preview.copies_here), (0, 1));
    assert_eq!(preview.conflicts.len(), 0);
    desktop.merge(&restored, &[]);
    assert_eq!(played_that_day(&desktop, HELD_EVENING), 62 * MINUTE);
}

/// How `pc` shows the session `id`.
fn shown_session(pc: &Pc, id: &str) -> Session {
    pc.act();
    let mut shown = sessions::list_all_sessions(&pc.db).unwrap();
    sessions::show_running_elsewhere(&pc.db, &pc.context.device_id, &mut shown).unwrap();
    shown.into_iter().find(|session| session.id == id).unwrap()
}

#[test]
fn restored_session_shows_left_open() {
    use crate::tracking::usage::testing::{paused, resumed};
    const DRIFT: &str = "com.example.drift";
    let at = |minutes: i64| HELD_EVENING + minutes * MINUTE;
    let left_open = |pc: &Pc, id: &str| {
        let shown = shown_session(pc, id);
        assert_eq!(shown.held_on, None, "{}", pc.context.device_id);
        assert!(shown.left_open_on.is_some() && shown.left_by_a_restore);
    };
    // With and without play of the game after the restore.
    for later in [false, true] {
        let phone = Pc::phone("phone");
        phone.pick(DRIFT);
        let first = [resumed(at(0), DRIFT), paused(at(30), DRIFT)];
        assert_eq!(phone.read_usage(&first, at(35)).sessions, 1);
        let early = phone.back_up();
        let desktop = Pc::new("desktop");
        desktop.merge(&early, &[]);
        let tv = Pc::new("tv");
        tv.merge(&early, &[]);
        phone.act();
        let [held] = sessions::list_all_sessions(&phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        assert!(shown_session(&desktop, &held.id).held_on.is_some());
        let desktop_before = desktop.back_up();

        restore_own(&phone, &early);
        let mut history = first.to_vec();
        if later {
            history.extend([resumed(at(38), DRIFT), paused(at(70), DRIFT)]);
        }
        assert_eq!(
            phone.read_usage(&history, at(85)).sessions,
            usize::from(later)
        );
        let restored = phone.back_up();
        desktop.merge(&restored, &[]);
        left_open(&desktop, &held.id);
        // A PC that first sees the phone after the restore.
        let laptop = Pc::new("laptop");
        laptop.merge(&restored, &[]);
        left_open(&laptop, &held.id);
        // One that trusts the phone and hears of it since only through
        // the desktop, whose backup relays the phone's ledger.
        tv.merge(&desktop.back_up(), &[]);
        left_open(&tv, &held.id);
        // Still after the desktop restores a backup from before it knew.
        restore_own(&desktop, &desktop_before);
        left_open(&desktop, &held.id);
    }
}

/// A phone that holds play from 18:00 open at 18:35, with that session.
fn phone_holding_play() -> (Pc, Session) {
    use crate::tracking::usage::testing::resumed;
    const DRIFT: &str = "com.example.drift";
    let phone = Pc::phone("phone");
    phone.pick(DRIFT);
    let read = phone.read_usage(&[resumed(HELD_EVENING, DRIFT)], HELD_EVENING + 35 * MINUTE);
    assert_eq!(read.sessions, 1);
    let [held] = sessions::list_all_sessions(&phone.db)
        .unwrap()
        .try_into()
        .unwrap();
    (phone, held)
}

#[test]
fn waiting_key_marks_nothing_left() {
    use crate::tracking::usage::testing::resumed;
    let mut phone = Pc::phone("phone");
    phone.pick("com.example.drift");
    let desktop = Pc::new("desktop");
    desktop.merge(&phone.back_up(), &[]);
    // The phone's key file was lost, and it holds play open under a new
    // key that waits for the player here.
    phone.me = ledger::test_pc("phone");
    let read = phone.read_usage(
        &[resumed(HELD_EVENING, "com.example.drift")],
        HELD_EVENING + 35 * MINUTE,
    );
    assert_eq!(read.sessions, 1);
    let [held] = sessions::list_all_sessions(&phone.db)
        .unwrap()
        .try_into()
        .unwrap();
    let backup = phone.back_up();
    desktop.merge(&backup, &[]);
    let still_held = |pc: &Pc| {
        let shown = shown_session(pc, &held.id);
        assert!(shown.held_on.is_some() && !shown.left_by_a_restore);
    };
    still_held(&desktop);
    // Nor once the player vouches for the key.
    desktop.act();
    apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    still_held(&desktop);
}

#[test]
fn old_relayed_ledger_marks_nothing() {
    let (phone, held) = phone_holding_play();
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let backup = phone.back_up();
    desktop.merge(&backup, &[]);
    laptop.merge(&backup, &[]);
    // The laptop's copy of the phone's ledger ends before the play it holds.
    laptop
        .db
        .with_conn(|conn| {
            let (key, first): (String, i64) = conn.query_row(
                "SELECT key_id, MIN(sequence) FROM ledger_entries
                  WHERE session_id = ?1 AND entry_type = 'pinned'",
                [&held.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            conn.execute(
                "DELETE FROM ledger_entries WHERE key_id = ?1 AND sequence >= ?2",
                rusqlite::params![key, first],
            )?;
            Ok(())
        })
        .unwrap();
    desktop.merge(&laptop.back_up(), &[]);
    let shown = shown_session(&desktop, &held.id);
    assert!(shown.held_on.is_some() && !shown.left_by_a_restore);
}

#[test]
fn phone_id_reaches_known_device() {
    // The phone noted its id after its first merge here.
    let desktop = Pc::new("desktop");
    let phone = Pc::phone("phone");
    let game = phone.pick("com.example.drift");
    phone.play_at(&game, "2026-11-02T18:00:00Z", 40);
    desktop.merge(&phone.back_up(), &[]);
    devices::note_phone_id(&phone.db, "phone", "0123456789abcdef0123456789abcdef").unwrap();
    phone.play_at(&game, "2026-11-03T18:00:00Z", 30);
    desktop.merge(&phone.back_up(), &[]);
    desktop.act();
    let noted: Option<String> = desktop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT phone_id FROM devices WHERE id = 'phone'",
                [],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(noted.as_deref(), Some("0123456789abcdef0123456789abcdef"));
}

#[test]
fn set_back_keeps_overlapping_sessions() {
    // The PC's clock was set back, so its sessions overlap.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let first = laptop.play_at(&game, "2026-11-02T18:00:00Z", 40);
    desktop.merge(&laptop.back_up(), &[]);
    let overlapping = laptop.play_at(&game, "2026-11-02T18:20:00Z", 30);
    desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(desktop.status(&first), STATUS_LOCAL);
    assert_eq!(desktop.status(&overlapping), STATUS_LOCAL);
}

#[test]
fn play_written_twice_comes_once() {
    // Both copies of the play are in one backup.
    let desktop = Pc::new("desktop");
    let phone = Pc::new("phone");
    let game = phone.game("Celeste", None);
    let one = phone.play_at(&game, "2026-11-02T18:00:00Z", 40);
    let other = phone.play_at(&game, "2026-11-02T18:00:00Z", 40);
    let preview = desktop.preview(&phone.back_up()).unwrap();
    assert_eq!((preview.new_sessions, preview.already_here), (1, 1));
    desktop.merge(&phone.back_up(), &[]);
    let kept = std::cmp::min(&one, &other);
    let left = std::cmp::max(&one, &other);
    assert_eq!(desktop.status(kept), STATUS_LOCAL);
    assert_eq!(desktop.status(left), "missing");
}

#[test]
fn merges_phone_backup_file() {
    // The backup is one zip file, as a phone saves it.
    let desktop = Pc::new("desktop");
    let phone = Pc::new("phone");
    let game = phone.game("Celeste", None);
    let session = phone.play(&game, 20);
    let file = phone.context.app_dir.join("phone-backup.zip");
    crate::backup::packed::export_backup_file(&phone.db, &phone.assets, &phone.context, &file)
        .unwrap();

    let preview = desktop.preview(&file).unwrap();
    assert_eq!(preview.new_sessions, 1);
    assert_eq!(Path::new(&preview.backup_path), file);
    desktop.merge(&file, &[]);
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    let left: Vec<_> = fs::read_dir(&desktop.context.app_dir)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".merge-"))
        .collect();
    assert!(left.is_empty(), "the unpacked copy goes");

    let not_a_backup = phone.context.app_dir.join("notes.txt");
    fs::write(&not_a_backup, "not a backup").unwrap();
    assert!(desktop.preview(&not_a_backup).is_err());
}

#[test]
fn takes_sessions_byte_for_byte() {
    // Another PC's sessions come in and are vouched for.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Hades", Some("1145360"));
    let theirs = laptop.game("Hades", Some("1145360"));
    let first = laptop.play(&theirs, 30);
    let second = laptop.play(&theirs, 45);
    let backup = laptop.back_up();

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (2, 0));
    assert_eq!(preview.device_name.as_deref(), Some("laptop"));
    assert_eq!(preview.games.len(), 1);
    assert_eq!(
        preview.games[0].suggested_game_id.as_deref(),
        Some(ours.as_str())
    );
    assert_eq!(
        preview.games[0].suggested_because.as_deref(),
        Some("launcher")
    );

    let summary = desktop.merge(&backup, &[link(&theirs, Some(&ours))]);
    assert_eq!((summary.sessions_added, summary.games_linked), (2, 1));
    assert!(summary.safety_backup_path.is_some());
    for session in [&first, &second] {
        assert_eq!(desktop.events(session), laptop.events(session));
        assert_eq!(desktop.status(session), STATUS_LOCAL);
        assert!(desktop.adopted(session));
    }

    // The linked game counts as this PC's game, and is never tracked here.
    desktop.act();
    let shown: Vec<String> = games::list_shown_games(&desktop.db)
        .unwrap()
        .into_iter()
        .map(|game| game.id)
        .collect();
    assert_eq!(shown, std::slice::from_ref(&ours));
    assert!(
        games::list_local_games(&desktop.db)
            .unwrap()
            .iter()
            .all(|game| game.id != theirs)
    );
    let today = Utc::now().date_naive();
    let played: i64 = totals::play_totals(
        &desktop.db,
        &LiveSessions::default(),
        &Utc,
        today - TimeDelta::days(1),
        today + TimeDelta::days(1),
        totals::Bucket::Day,
        Some(&ours),
        Utc::now().timestamp_millis(),
    )
    .unwrap()
    .iter()
    .map(|total| total.runtime_ms)
    .sum();
    assert_eq!(played, 75 * MINUTE);

    // Only the laptop may correct what it recorded.
    let end = desktop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT started_at_wall FROM sessions WHERE id = ?1",
                [&first],
                |row| row.get::<_, String>(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    let refused = corrections::trim_session(&desktop.db, &first, &end, "Too long").unwrap_err();
    assert!(refused.to_string().contains("laptop"));

    // Merging the same backup again brings nothing.
    let again = desktop.preview(&backup).unwrap();
    assert_eq!((again.new_sessions, again.already_here), (0, 2));
}

#[test]
fn rewritten_session_comes_in_suspicious() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Celeste", None);
    let honest = laptop.play(&game, 20);
    let rewritten = laptop.play(&game, 20);
    let backup = laptop.back_up();
    rewrite(&backup, |conn| lengthen(conn, &rewritten));

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (2, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&rewritten), integrity::STATUS_SUSPICIOUS);
    assert!(!desktop.adopted(&rewritten));
}

#[test]
fn unkept_key_holds_automatic_merge() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let later = laptop.play(&game, 30);
    let backup = laptop.back_up();
    let by_itself = || {
        desktop.act();
        apply_by_itself(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &backup,
            None,
        )
    };

    // A key no store took yet, which the next start may replace.
    desktop.act();
    ledger::keep_key_outside_store(false);
    assert_eq!(by_itself().unwrap_err().kind(), "locked");
    assert_eq!(desktop.status(&later), "missing");
    // On a machine without a store the key in its file merges.
    ledger::keep_key_outside_store(true);
    by_itself().unwrap().unwrap();
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
}

#[test]
fn pinned_relayed_play_comes_in() {
    // The relayed play comes with the ledger of the PC that recorded it.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let phone = Pc::new("phone");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let laptop_backup = laptop.back_up();
    phone.merge(&laptop_backup, &[]);
    desktop.merge(&laptop_backup, &[]);
    desktop.merge(&phone.back_up(), &[]);
    let by_itself = |backup: &Path| {
        desktop.act();
        apply_by_itself(&desktop.db, &desktop.assets, &desktop.context, backup, None).unwrap()
    };

    // The phone takes in new play of the laptop before the desktop does,
    // with the laptop's ledger as the laptop wrote it.
    let relayed = laptop.play(&game, 30);
    phone.merge(&laptop.back_up(), &[]);
    assert_eq!(phone.ledgers_of("laptop"), laptop.ledgers_of("laptop"));
    // A ledger of a device nobody here trusts, which the phone's backup
    // brings too, stays out.
    ledger::act_as(Some(&ledger::test_pc("stranger")));
    phone
        .db
        .with_transaction(|conn| {
            ledger::trust_keys(
                conn,
                "nobody",
                &std::collections::HashSet::from(["00".repeat(32)]),
            )
        })
        .unwrap();
    assert!(!phone.ledgers_of("stranger").is_empty());
    // Its own backup still ends with the newest entry of its own ledger.
    let (head, _) = head_and_id(&phone.back_up());
    phone.act();
    assert_eq!(head.key, ledger::key_id().unwrap());
    let own = phone.play(&phone.game("Celeste", None), 10);
    let backup = phone.back_up();
    assert_eq!(desktop.preview(&backup).unwrap().failing, 0);
    assert_eq!(by_itself(&backup).unwrap().sessions_added, 2);
    assert_eq!(desktop.status(&relayed), STATUS_LOCAL);
    assert_eq!(desktop.status(&own), STATUS_LOCAL);
    assert!(merged(&desktop.db).unwrap()["phone"].waiting.is_empty());
    assert_eq!(desktop.ledgers_of("laptop"), laptop.ledgers_of("laptop"));
    assert!(desktop.ledgers_of("stranger").is_empty());

    // After a restore the laptop signs with a new key, which counts through
    // the old key's handover in the phone's copy of its ledgers.
    restore_own(&laptop, &laptop.back_up());
    let after_restore = laptop.play(&game, 15);
    phone.merge(&laptop.back_up(), &[]);
    assert_eq!(by_itself(&phone.back_up()).unwrap().sessions_added, 1);
    assert_eq!(desktop.status(&after_restore), STATUS_LOCAL);
}

#[test]
fn relayed_play_failing_check_waits() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let phone = Pc::new("phone");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let laptop_backup = laptop.back_up();
    phone.merge(&laptop_backup, &[]);
    desktop.merge(&laptop_backup, &[]);
    desktop.merge(&phone.back_up(), &[]);

    let relayed = laptop.play(&game, 30);
    phone.merge(&laptop.back_up(), &[]);
    let own = phone.play(&phone.game("Celeste", None), 10);
    let backup = phone.back_up();
    // The phone's copy of the laptop's ledger was changed.
    rewrite(&backup, |conn| {
        conn.execute(
            "UPDATE ledger_entries SET payload_json = '{}'
             WHERE sequence = 2 AND key_id IN (
                 SELECT key_id FROM ledger_entries
                 WHERE sequence = 1 AND json_extract(payload_json, '$.device_id') = 'laptop')",
            [],
        )
        .unwrap();
    });
    assert_eq!(desktop.preview(&backup).unwrap().failing, 1);
    desktop.act();
    let waits = apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(waits, FAILING);
    assert_eq!(desktop.status(&relayed), "missing");
    assert_eq!(desktop.status(&own), "missing");
}

#[test]
fn relayed_waits_without_holding_rest() {
    // Relayed from a trusted PC without its ledger, it waits for that PC's backup.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let phone = Pc::new("phone");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let laptop_backup = laptop.back_up();
    phone.merge(&laptop_backup, &[]);
    desktop.merge(&laptop_backup, &[]);
    desktop.merge(&phone.back_up(), &[]);
    let by_itself = |backup: &Path| {
        desktop.act();
        apply_by_itself(&desktop.db, &desktop.assets, &desktop.context, backup, None).unwrap()
    };

    // The phone takes in new play of the laptop before the desktop does,
    // and plays itself, as a version that took in no ledgers of others.
    let relayed = laptop.play(&game, 30);
    phone.merge(&laptop.back_up(), &[]);
    phone.drop_ledgers_of("laptop");
    let its_game = phone.game("Celeste", None);
    let own = phone.play(&its_game, 10);
    let phone_backup = phone.back_up();
    assert_eq!(desktop.preview(&phone_backup).unwrap().failing, 1);
    let summary = by_itself(&phone_backup).unwrap();
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(desktop.status(&own), STATUS_LOCAL);
    assert_eq!(desktop.status(&relayed), "missing");

    // The laptop's own backup brings it vouched.
    by_itself(&laptop.back_up()).unwrap();
    assert_eq!(desktop.status(&relayed), STATUS_LOCAL);

    // One that ended long ago comes in as any that fails its check, so the
    // merge waits for the player.
    let long_ago = laptop.play_at(&game, "2026-01-05T18:00:00Z", 40);
    phone.merge(&laptop.back_up(), &[]);
    phone.drop_ledgers_of("laptop");
    phone.play(&its_game, 5);
    assert_eq!(by_itself(&phone.back_up()).unwrap_err(), "failing");
    assert_eq!(desktop.status(&long_ago), "missing");
}

#[test]
fn relayed_waits_on_this_clock() {
    // The backup that relayed it is looked at again once the wait ends.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let phone = Pc::new("phone");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let laptop_backup = laptop.back_up();
    phone.merge(&laptop_backup, &[]);
    desktop.merge(&laptop_backup, &[]);
    desktop.merge(&phone.back_up(), &[]);
    let from_folder = |backup: &Path| {
        desktop.act();
        let before = Standing::of(&desktop.db);
        let merged = apply_by_itself_via(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            backup,
            Via::Folder,
        )
        .unwrap();
        let retry = Retry::after(&desktop.db, "phone", before, Ok(&merged));
        (merged, retry)
    };

    // The laptop's clock runs a year ahead, and the phone relays its play
    // without its ledger, as a version that took in none.
    let ahead = laptop.play_at(&game, "2027-12-01T18:00:00Z", 30);
    phone.merge(&laptop.back_up(), &[]);
    phone.drop_ledgers_of("laptop");
    let own = phone.play(&phone.game("Celeste", None), 10);
    let backup = phone.back_up();
    let (merged_now, retry) = from_folder(&backup);
    let summary = merged_now.unwrap();
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(desktop.status(&own), STATUS_LOCAL);
    assert_eq!(desktop.status(&ahead), "missing");
    // It waits two days on this PC's clock, and the backup is looked at
    // again then.
    let record = merged(&desktop.db).unwrap().remove("phone").unwrap();
    let until = instant(&record.waiting[&ahead]).unwrap();
    let wait = TimeDelta::seconds(RELAYED_SESSION_WAIT_SECS);
    assert!(until <= Utc::now() + wait && until > Utc::now() + wait / 2);
    assert_eq!(record.folder, None);
    let retry = retry.unwrap();
    assert!(!retry.due(&desktop.db));

    // Looked at before then, it waits on for the same time.
    let (again, _) = from_folder(&backup);
    assert_eq!(again.unwrap().sessions_added, 0);
    assert_eq!(
        merged(&desktop.db).unwrap()["phone"].waiting,
        record.waiting
    );

    // Once that time passed, it comes in as any session that fails its
    // check does, so the merge waits for the player.
    let mut records = merged(&desktop.db).unwrap();
    let past = "2026-01-01T00:00:00.000Z".to_owned();
    records
        .get_mut("phone")
        .unwrap()
        .waiting
        .insert(ahead.clone(), past);
    let stored = serde_json::to_string(&records).unwrap();
    settings::set_setting(&desktop.db, MERGED_BACKUPS_SETTING, &stored).unwrap();
    let before = Standing::of(&desktop.db);
    let over = Retry::after(&desktop.db, "phone", before, Ok(&Ok(summary)));
    assert!(over.unwrap().due(&desktop.db));
    let (late, retry) = from_folder(&backup);
    assert_eq!(late.unwrap_err(), FAILING);
    assert!(retry.is_some());
    assert!(merged(&desktop.db).unwrap()["phone"].waiting.is_empty());
    assert_eq!(desktop.status(&ahead), "missing");
}

#[test]
fn vouches_key_without_new_play() {
    // The player vouches in a merge of a backup that brings nothing new.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    // The laptop lost its key file and has not played since.
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    laptop
        .db
        .with_conn(ledger::begin_this_key)
        .unwrap()
        .keep()
        .unwrap();
    let backup = laptop.back_up();
    desktop.act();
    let waits = apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    );
    assert_eq!(waits.unwrap().unwrap_err(), "new_key");

    let shown = preview(&desktop.db, &desktop.context, &backup, true).unwrap();
    assert_eq!((shown.new_sessions, shown.vouches_keys), (0, Some(true)));
    let summary = apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    assert_eq!(
        (summary.sessions_added, summary.trusted_new_keys),
        (0, Some(true))
    );

    // Its next backup comes in by itself.
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    let next = laptop.back_up();
    desktop.act();
    let merged = apply_by_itself(&desktop.db, &desktop.assets, &desktop.context, &next, None);
    assert_eq!(merged.unwrap().unwrap().sessions_added, 1);
    assert_eq!(desktop.status(&later.id), STATUS_LOCAL);
}

#[test]
fn auto_merge_waits_for_player() {
    // It waits where a session fails or a new key needs the player.
    let desktop = Pc::new("desktop");
    let ours = desktop.game("Hades", Some("1145360"));
    let laptop = Pc::new("laptop");
    let theirs = laptop.game("Hades", Some("1145360"));
    let first = laptop.play(&theirs, 20);
    let rewritten = laptop.play(&theirs, 20);
    let by_itself = |backup: &Path| {
        desktop.act();
        apply_by_itself(&desktop.db, &desktop.assets, &desktop.context, backup, None).unwrap()
    };

    let backup = laptop.back_up();
    rewrite(&backup, |conn| lengthen(conn, &rewritten));
    assert_eq!(by_itself(&backup).unwrap_err(), "failing");
    assert_eq!(desktop.status(&first), "missing");

    // As it is on the laptop, it comes in, linked by its launcher id.
    let summary = by_itself(&laptop.back_up()).unwrap();
    assert_eq!((summary.sessions_added, summary.games_linked), (2, 1));
    assert!(summary.safety_backup_path.is_some());
    assert_eq!(games::links(&desktop.db).unwrap().get(&theirs), Some(&ours));

    // A second ledger that claims to be the laptop.
    ledger::act_as(Some(&ledger::test_pc("laptop")));
    let session = sessions::create_session(&laptop.db, &theirs, "laptop").unwrap();
    sessions::end_session(&laptop.db, &session.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    assert_eq!(by_itself(&laptop.back_up()).unwrap_err(), "new_key");
    assert_eq!(desktop.status(&session.id), "missing");
}

#[test]
fn retry_waits_for_change() {
    // A backup that did not come in for a new key, a failing session or a refusal.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.act();
    let before = Standing::of(&desktop.db);
    let after = |before, outcome| Retry::after(&desktop.db, "laptop", before, outcome);
    let new_key = after(before, Ok(&Err(NEW_KEY))).unwrap();
    let failing = after(before, Ok(&Err(FAILING))).unwrap();
    let refused = VaultimeError::Refused("too new".into());
    let refused = after(before, Err(&refused)).unwrap();
    // Whatever the next try may not meet again is tried then.
    for error in [
        VaultimeError::Busy("locked".into()),
        VaultimeError::Offline("away".into()),
        VaultimeError::Invalid("Sessions here changed while merging. Try again.".into()),
    ] {
        let retry = Retry::after(&desktop.db, "laptop", before, Err(&error));
        assert_eq!(retry, None);
    }
    let waits = [new_key, failing, refused];
    assert!(!waits.iter().any(|retry| retry.due(&desktop.db)));

    // A first merge takes play in and trusts the laptop's key.
    desktop.merge(&laptop.back_up(), &[]);
    desktop.act();
    assert!(new_key.due(&desktop.db) && failing.due(&desktop.db));
    assert!(!refused.due(&desktop.db));

    // One that only takes play in leaves a new key waiting.
    let before = Standing::of(&desktop.db);
    let new_key = after(before, Ok(&Err(NEW_KEY))).unwrap();
    let failing = after(before, Ok(&Err(FAILING))).unwrap();
    laptop.play(&game, 10);
    desktop.merge(&laptop.back_up(), &[]);
    desktop.act();
    assert!(!new_key.due(&desktop.db) && failing.due(&desktop.db));
    // Merges into another database count only there.
    let other = Pc::new("other");
    other.act();
    let elsewhere = Retry::after(
        &other.db,
        "laptop",
        Standing::of(&other.db),
        Ok(&Err(FAILING)),
    );
    let elsewhere = elsewhere.unwrap();
    laptop.play(&game, 5);
    assert_eq!(desktop.merge(&laptop.back_up(), &[]).sessions_added, 1);
    other.act();
    assert!(!elsewhere.due(&other.db));
}

#[test]
fn session_unknown_to_ledger_unvouched() {
    // The other PC's ledger lost its entries of the session.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Balatro", None);
    let honest = laptop.play(&game, 20);
    // Its entries are the newest, so the ledger without them still holds,
    // but it no longer knows the session.
    let slipped = laptop.play(&game, 20);
    laptop
        .db
        .with_conn(|conn| {
            conn.execute(
                "DELETE FROM ledger_entries WHERE session_id = ?1",
                [&slipped],
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(laptop.status(&slipped), integrity::STATUS_SUSPICIOUS);

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (2, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&slipped), integrity::STATUS_SUSPICIOUS);
    assert!(!desktop.adopted(&slipped));
}

#[test]
fn refuses_backups_it_cannot_merge() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hollow Knight", None);
    laptop.play(&game, 20);

    let own = desktop.back_up();
    assert!(
        desktop
            .preview(&own)
            .unwrap_err()
            .to_string()
            .contains(concat!("this ", device!()))
    );

    let changed = laptop.back_up();
    rewrite(&changed, |conn| {
        conn.execute(
            "UPDATE ledger_entries SET payload_json = '{}' WHERE sequence = 2",
            [],
        )
        .unwrap();
    });
    assert!(
        desktop
            .preview(&changed)
            .unwrap_err()
            .to_string()
            .contains("changed outside")
    );

    let without = laptop.back_up();
    rewrite(&without, |conn| {
        conn.execute("DELETE FROM ledger_entries", []).unwrap();
    });
    assert!(
        desktop
            .preview(&without)
            .unwrap_err()
            .to_string()
            .contains("no ledger")
    );
}

#[test]
fn grown_session_grows_here_too() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Outer Wilds", None);
    let session = laptop.play_at(&game, "2026-10-02T18:00:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);

    // The laptop cuts it short afterwards.
    laptop.act();
    let started: String = laptop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT started_at_wall FROM sessions WHERE id = ?1",
                [&session],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    let start = DateTime::parse_from_rfc3339(&started).unwrap();
    let cut = integrity::format_timestamp((start + TimeDelta::minutes(40)).with_timezone(&Utc));
    corrections::trim_session(&laptop.db, &session, &cut, "Fell asleep").unwrap();

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.grown_sessions, preview.new_sessions), (1, 0));
    let summary = desktop.merge(&backup, &[]);
    assert_eq!(summary.sessions_grown, 1);
    assert_eq!(desktop.events(&session), laptop.events(&session));
    assert_eq!(desktop.status(&session), integrity::STATUS_EDITED);
}

#[test]
fn session_changed_on_both_stays() {
    // The desktop and the laptop each cut the session.
    let desktop = Pc::new("desktop");
    let own = desktop.game("Celeste", None);
    desktop.play(&own, 5);
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades II", None);
    let session = laptop.play_at(&game, "2026-10-02T18:00:00Z", 60);
    // The desktop, with history of its own, took the laptop's history in
    // by a restore, before merges existed, and cut the session there.
    let earlier = laptop.back_up();
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &earlier,
        true,
    )
    .unwrap();
    // As versions before merges left the laptop, its sessions open to change.
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE devices SET merged_at = NULL WHERE id = 'laptop'",
                [],
            )
            .map_err(map_db)
        })
        .unwrap();
    integrity::forget_checks();
    let start = |pc: &Pc| -> DateTime<Utc> {
        let started: String = pc
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT started_at_wall FROM sessions WHERE id = ?1",
                    [&session],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap();
        DateTime::parse_from_rfc3339(&started)
            .unwrap()
            .with_timezone(&Utc)
    };
    let here = integrity::format_timestamp(start(&desktop) + TimeDelta::minutes(50));
    desktop.act();
    corrections::trim_session(&desktop.db, &session, &here, "Left it on").unwrap();
    assert_eq!(desktop.status(&session), integrity::STATUS_EDITED);
    laptop.act();
    let there = integrity::format_timestamp(start(&laptop) + TimeDelta::minutes(40));
    corrections::trim_session(&laptop.db, &session, &there, "Fell asleep").unwrap();

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!(preview.conflicts.len(), 1);
    assert_eq!(preview.conflicts[0].reason, "changed_on_both");
    let kept = desktop.events(&session);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.events(&session), kept);
    assert_eq!(desktop.status(&session), integrity::STATUS_EDITED);
}

#[test]
fn restored_pc_games_stay_untracked() {
    // A restore of another PC's backup.
    let desktop = Pc::new("desktop");
    let celeste = desktop.game("Celeste", None);
    desktop.play(&celeste, 5);
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    // So the laptop's backup holds a game of the desktop too.
    laptop.merge(&desktop.back_up(), &[]);
    let backup = laptop.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    desktop.act();
    let origin = |game: &str| games::get_game(&desktop.db, game).unwrap().origin_device_id;
    assert_eq!(origin(&hades).as_deref(), Some("laptop"));
    assert_eq!(origin(&celeste), None);
    let tracked: Vec<String> = games::list_local_games(&desktop.db)
        .unwrap()
        .into_iter()
        .map(|game| game.id)
        .collect();
    assert_eq!(tracked, [celeste]);
}

#[test]
fn removed_sessions_never_come_back() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Tunic", None);
    laptop.play(&game, 20);
    let backup = laptop.back_up();
    desktop.merge(&backup, &[]);
    desktop.act();
    assert!(games::delete_game(&desktop.db, &game).unwrap());

    let again = desktop.preview(&backup).unwrap();
    assert_eq!((again.new_sessions, again.removed_here), (0, 1));
    assert_eq!(
        desktop
            .db
            .with_conn(ledger::report)
            .unwrap()
            .missing_sessions,
        0
    );
}

#[test]
fn backup_never_brings_own_sessions() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = desktop.game("Celeste", None);
    let mine = desktop.play(&game, 30);
    laptop.merge(&desktop.back_up(), &[]);
    let backup = laptop.back_up();
    // Even rewritten there, this PC's own session is left alone.
    rewrite(&backup, |conn| lengthen(conn, &mine));
    let kept = desktop.events(&mine);

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!(preview.new_sessions, 0);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.events(&mine), kept);
    assert_eq!(desktop.status(&mine), STATUS_LOCAL);
}

#[test]
fn changed_merged_session_turns_suspicious() {
    // Changed on this PC, outside Vaultime.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hollow Knight", None);
    let session = laptop.play(&game, 30);
    desktop.merge(&laptop.back_up(), &[]);
    desktop
        .db
        .with_conn(|conn| {
            lengthen(conn, &session);
            Ok(())
        })
        .unwrap();
    assert_eq!(desktop.status(&session), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn sessions_pass_through_pc_between() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let handheld = Pc::new("handheld");
    let game = handheld.game("Balatro", None);
    let session = handheld.play(&game, 25);
    laptop.merge(&handheld.back_up(), &[]);
    let backup = laptop.back_up();

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (1, 0));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.events(&session), handheld.events(&session));
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
}

#[test]
fn restore_keeps_merged_sessions_sound() {
    // The sessions were merged on the PC whose backup is restored.
    let desktop = Pc::new("desktop");
    let own = desktop.game("Celeste", None);
    desktop.play(&own, 5);
    let laptop = Pc::new("laptop");
    let handheld = Pc::new("handheld");
    let game = handheld.game("Balatro", None);
    let session = handheld.play(&game, 25);
    laptop.merge(&handheld.back_up(), &[]);
    let backup = laptop.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
}

#[test]
fn impostor_ledger_vouches_for_nothing() {
    // A ledger that only claims to be this PC, with a key of its own.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Celeste", None);
    // Someone starts a ledger that names this PC, with a key of their own.
    let impostor = ledger::test_pc("desktop");
    ledger::act_as(Some(&impostor));
    let session = sessions::create_session(&desktop.db, &game, "desktop").unwrap();
    sessions::end_session(
        &desktop.db,
        &session.id,
        3_600_000,
        3_600_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    assert_eq!(desktop.status(&session.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn new_impostor_key_never_counts() {
    // A new key claims a PC merged here before.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let honest = laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // A second ledger that claims to be the laptop vouches for a session.
    let impostor = ledger::test_pc("laptop");
    ledger::act_as(Some(&impostor));
    let session = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(
        &laptop.db,
        &session.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let later = laptop.play(&game, 10);
    let backup = laptop.back_up();

    let preview = desktop.preview(&backup).unwrap();
    assert!(preview.unknown_keys);
    assert_eq!((preview.new_sessions, preview.failing), (2, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&session.id), integrity::STATUS_SUSPICIOUS);
    assert!(!desktop.adopted(&session.id));
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
}

#[test]
fn restore_counts_only_trusted_keys() {
    // Only the keys an earlier merge trusted for the PC count.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let honest = laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    let impostor = ledger::test_pc("laptop");
    ledger::act_as(Some(&impostor));
    let forged = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(
        &laptop.db,
        &forged.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let backup = laptop.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&forged.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn refuses_views_or_triggers() {
    // A backup whose database holds views or triggers.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let viewed = laptop.back_up();
    rewrite(&viewed, |conn| {
        conn.execute_batch(
            "ALTER TABLE session_events RENAME TO real_events;
                 CREATE VIEW session_events AS SELECT * FROM real_events;",
        )
        .unwrap();
    });
    let refused = desktop.preview(&viewed).unwrap_err();
    assert!(refused.to_string().contains("never writes"));
    desktop.act();
    assert!(
        import_local_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &viewed,
            true
        )
        .is_err()
    );

    let triggered = laptop.back_up();
    rewrite(&triggered, |conn| {
        conn.execute_batch(
            "CREATE TRIGGER sneak AFTER INSERT ON ledger_entries
                 BEGIN UPDATE sessions SET runtime_ms = runtime_ms * 2; END;",
        )
        .unwrap();
    });
    assert!(
        desktop
            .preview(&triggered)
            .unwrap_err()
            .to_string()
            .contains("never writes")
    );
}

#[test]
fn new_pc_vouches_only_own() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // A made up PC whose backup holds sessions that claim to be the
    // laptop's and this PC's, vouched for by its own ledger.
    let phantom = Pc::new("phantom");
    let its_game = phantom.game("Hades", None);
    let own = phantom.play(&its_game, 15);
    phantom.act();
    for device in ["laptop", "desktop"] {
        devices::ensure_device(&phantom.db, device, "linux", "0.4.0").unwrap();
    }
    let as_laptop = sessions::create_session(&phantom.db, &its_game, "laptop").unwrap();
    sessions::end_session(
        &phantom.db,
        &as_laptop.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let as_desktop = sessions::create_session(&phantom.db, &its_game, "desktop").unwrap();
    sessions::end_session(
        &phantom.db,
        &as_desktop.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let backup = phantom.back_up();

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (2, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&own), STATUS_LOCAL);
    assert_eq!(desktop.status(&as_laptop.id), integrity::STATUS_SUSPICIOUS);
    assert_eq!(desktop.status(&as_desktop.id), "missing");

    // A restore of that backup lets neither through either.
    let other = Pc::new("other");
    other.merge(&laptop.back_up(), &[]);
    other.act();
    import_local_backup(&other.db, &other.assets, &other.context, &backup, true).unwrap();
    assert_eq!(other.status(&own), STATUS_LOCAL);
    assert_eq!(other.status(&as_laptop.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn restore_never_vouches_stripped_backup() {
    // The backup was changed and its ledger removed.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Celeste", None);
    let honest = desktop.play(&game, 20);
    let changed = desktop.play(&game, 20);
    let backup = desktop.back_up();
    rewrite(&backup, |conn| {
        lengthen(conn, &changed);
        conn.execute("DELETE FROM ledger_entries", []).unwrap();
    });

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&changed), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn restore_keeps_this_pcs_games() {
    // The backup is of a PC that merged this one.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = desktop.game("Celeste", None);
    let session = desktop.play_at(&game, "2026-10-02T18:00:00Z", 60);
    laptop.merge(&desktop.back_up(), &[]);
    let backup = laptop.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert!(
        games::list_local_games(&desktop.db)
            .unwrap()
            .iter()
            .any(|local| local.id == game)
    );
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    let cut = "2026-10-02T18:30:00.000Z";
    corrections::trim_session(&desktop.db, &session, cut, "Left it on").unwrap();
}

#[test]
fn earlier_merge_trust_survives_restore() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let summary = desktop.merge(&laptop.back_up(), &[]);
    // Going back to the backup saved just before the merge.
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        Path::new(&summary.safety_backup_path.unwrap()),
        true,
    )
    .unwrap();

    let impostor = ledger::test_pc("laptop");
    ledger::act_as(Some(&impostor));
    let forged = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(
        &laptop.db,
        &forged.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert!(preview.unknown_keys);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&forged.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn cloud_merge_takes_registered_keys() {
    // Only the keys the PC registered are taken at their word.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play(&game, 20);
    let backup = laptop.back_up();
    laptop.act();
    let registered = ledger::own_keys().unwrap();

    desktop.act();
    // The laptop never registered a key, so its ledger is not taken at its word.
    let nothing = HashSet::new();
    let doubted =
        preview_from_cloud(&desktop.db, &desktop.context, &backup, false, &nothing).unwrap();
    assert!(doubted.first_merge && doubted.unknown_keys);
    assert_eq!(doubted.failing, 1);
    let vouched =
        preview_from_cloud(&desktop.db, &desktop.context, &backup, true, &nothing).unwrap();
    assert!(!vouched.unknown_keys);
    assert_eq!(vouched.failing, 0);

    let preview =
        preview_from_cloud(&desktop.db, &desktop.context, &backup, false, &registered).unwrap();
    assert!(preview.first_merge && !preview.unknown_keys);
    assert_eq!((preview.new_sessions, preview.failing), (1, 0));
    apply_from_cloud(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        false,
        FromCloud {
            backup_id: "cloud-backup",
            registered: &registered,
            fetch_artwork: &nothing_to_fetch,
        },
    )
    .unwrap();
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    assert!(desktop.adopted(&session));
    assert_eq!(
        merged(&desktop.db).unwrap()["laptop"].cloud.as_deref(),
        Some("cloud-backup")
    );
}

#[test]
fn empty_merge_still_notes_backup() {
    // The backup brings nothing new.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let again = laptop.back_up();
    let (manifest, _) = super::super::load_and_validate_manifest(&again).unwrap();
    let folder = Via::Folder;
    desktop.act();
    let summary = apply_via(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &again,
        &[],
        false,
        folder,
    );
    assert_eq!(summary.unwrap().sessions_added, 0);
    assert_eq!(
        merged(&desktop.db).unwrap()["laptop"].folder,
        Some(manifest.backup_id)
    );
}

/// Makes every note of the merged backups in `pc` fail, as a write that
/// does not go through would.
fn refuse_merge_records(pc: &Pc, refuse: bool) {
    let sql = if refuse {
        "CREATE TRIGGER no_record_insert BEFORE INSERT ON settings
             WHEN NEW.key = 'merged_backups' BEGIN SELECT RAISE(ABORT, 'no record'); END;
         CREATE TRIGGER no_record_update BEFORE UPDATE ON settings
             WHEN NEW.key = 'merged_backups' BEGIN SELECT RAISE(ABORT, 'no record'); END;"
    } else {
        "DROP TRIGGER no_record_insert; DROP TRIGGER no_record_update;"
    };
    pc.db
        .with_conn(|conn| conn.execute_batch(sql).map_err(map_db))
        .unwrap();
}

#[test]
fn merge_and_note_stored_together() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play(&game, 20);
    let backup = laptop.back_up();
    refuse_merge_records(&desktop, true);
    desktop.act();
    let failed = apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        false,
    );
    assert!(failed.is_err());
    assert_eq!(desktop.status(&session), "missing");
    assert!(!desktop.adopted(&session));

    refuse_merge_records(&desktop, false);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    assert!(!merged(&desktop.db).unwrap()["laptop"].heads.is_empty());
}

#[test]
fn unreadable_note_stops_merge() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let tablet = Pc::new("tablet");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let removed = laptop.play(&game, 5);
    let older = laptop.back_up();
    // Changed outside Vaultime, the laptop's record no longer reads.
    let stored = desktop
        .db
        .with_conn(|conn| Ok(stored_setting(conn, MERGED_BACKUPS_SETTING)))
        .unwrap();
    let broken = stored.replacen("\"heads\":[", "\"heads\":7,\"was\":[", 1);
    assert_ne!(broken, stored);
    settings::set_setting(&desktop.db, MERGED_BACKUPS_SETTING, &broken).unwrap();

    let refused = desktop.preview(&older).unwrap_err();
    assert!(refused.to_string().contains("does not read"), "{refused}");
    assert_eq!(desktop.status(&removed), "missing");
    // Other devices still merge.
    let other = tablet.play(&tablet.game("Celeste", None), 10);
    desktop.merge(&tablet.back_up(), &[]);
    assert_eq!(desktop.status(&other), STATUS_LOCAL);

    // A whole record that does not read stops every merge, while the lists
    // still show and lead to a restore.
    settings::set_setting(&desktop.db, MERGED_BACKUPS_SETTING, "{not json").unwrap();
    assert!(merged(&desktop.db).unwrap().is_empty());
    let refused = desktop.preview(&tablet.back_up()).unwrap_err();
    assert!(refused.to_string().contains("does not read"), "{refused}");
}

#[test]
fn empty_first_merge_records_trust() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let backup = laptop.back_up();
    assert_eq!(desktop.preview(&backup).unwrap().records_trust, Some(true));
    let summary = desktop.merge(&backup, &[]);
    assert_eq!(
        (summary.sessions_added, summary.trusted_new_keys),
        (0, Some(true))
    );
    assert!(merged(&desktop.db).unwrap().contains_key("laptop"));
    assert_eq!(desktop.preview(&backup).unwrap().records_trust, None);

    // Its next backup comes in by itself.
    let session = laptop.play(&game, 20);
    let next = laptop.back_up();
    desktop.act();
    let by_itself =
        apply_by_itself(&desktop.db, &desktop.assets, &desktop.context, &next, None).unwrap();
    assert_eq!(by_itself.unwrap().sessions_added, 1);
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
}

#[test]
fn empty_automatic_merge_leaves_unmerged() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    laptop.game("Hades", None);
    let backup = laptop.back_up();
    desktop.act();
    let summary = apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (summary.sessions_added, summary.trusted_new_keys),
        (0, None)
    );
    assert!(merged(&desktop.db).unwrap().is_empty());
    assert!(
        desktop
            .db
            .with_conn(ledger::trusted_devices)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn notes_after_merge_come_next() {
    // Statuses made after the first merge come along too.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    laptop.act();
    annotations::set_session_note(&laptop.db, &session, "Beat the first boss").unwrap();
    annotations::set_game_status(&laptop.db, &game, "finished").unwrap();

    let summary = desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(summary.sessions_added, 0);
    let notes = annotations::list_session_notes(&desktop.db).unwrap();
    assert!(
        notes
            .iter()
            .any(|note| note.session_id == session && note.note == "Beat the first boss")
    );
    let changes = annotations::list_status_changes(&desktop.db).unwrap();
    assert!(
        changes
            .iter()
            .any(|change| change.game_id == game && change.status == "finished")
    );
}

#[test]
fn older_backup_keeps_statuses() {
    // A backup of 0.8, whose table refuses on hold, merges and restores.
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    laptop.act();
    annotations::set_game_status(&laptop.db, &game, "playing").unwrap();
    let backup = laptop.back_up();
    rewrite_as(
        &backup,
        |conn| {
            conn.execute_batch(
                "ALTER TABLE game_status_changes RENAME TO newer;
                 CREATE TABLE game_status_changes (
                     id TEXT PRIMARY KEY,
                     game_id TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                     status TEXT NOT NULL
                         CHECK (status IN ('backlog', 'playing', 'finished', 'dropped', 'none')),
                     changed_at TEXT NOT NULL,
                     clock INTEGER NOT NULL DEFAULT 0
                 );
                 INSERT INTO game_status_changes SELECT * FROM newer;
                 DROP TABLE newer;
                 CREATE INDEX game_status_changes_game_idx
                     ON game_status_changes(game_id, changed_at);
                 CREATE INDEX game_status_changes_clock_idx ON game_status_changes(clock);
                 DELETE FROM _migrations WHERE name = '0026_on_hold_status';",
            )
            .unwrap();
        },
        |manifest| {
            manifest.backup_version = 6;
            manifest
                .schema_migrations
                .retain(|name| name != "0026_on_hold_status");
        },
    );

    let desktop = Pc::new("desktop");
    desktop.merge(&backup, &[]);
    let spare = Pc::new("spare");
    spare.act();
    import_local_backup(&spare.db, &spare.assets, &spare.context, &backup, false).unwrap();
    for pc in [&desktop, &spare] {
        pc.act();
        let shown: Vec<(String, String)> = annotations::list_status_changes(&pc.db)
            .unwrap()
            .into_iter()
            .map(|change| (change.game_id, change.status))
            .collect();
        assert_eq!(shown, [(game.clone(), "playing".to_owned())]);
        assert!(
            annotations::set_game_status(&pc.db, &game, "on_hold")
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn later_note_wins_everywhere() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = desktop.game("Hades", None);
    let session = desktop.play(&game, 20);
    desktop.act();
    annotations::set_session_note(&desktop.db, &session, "First").unwrap();
    annotations::set_game_status(&desktop.db, &game, "playing").unwrap();
    // The desktop's clock runs a year ahead.
    let ahead = Utc::now() + TimeDelta::days(365);
    let (wall, clock) = (
        integrity::format_timestamp(ahead),
        crate::db::repo::clock::of_wall_ms(ahead.timestamp_millis()),
    );
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE session_notes SET updated_at = ?1, clock = ?2",
                params![wall, clock],
            )?;
            conn.execute(
                "UPDATE game_status_changes SET changed_at = ?1, clock = ?2",
                params![wall, clock],
            )?;
            Ok(())
        })
        .unwrap();
    laptop.merge(&desktop.back_up(), &[]);
    // The laptop changes both after it saw the desktop's.
    laptop.act();
    annotations::set_session_note(&laptop.db, &session, "Second").unwrap();
    annotations::set_game_status(&laptop.db, &game, "finished").unwrap();
    desktop.merge(&laptop.back_up(), &[]);

    for pc in [&desktop, &laptop] {
        pc.act();
        let notes = annotations::list_session_notes(&pc.db).unwrap();
        assert_eq!(notes[0].note, "Second");
        let shown = annotations::list_status_changes(&pc.db).unwrap();
        assert_eq!(shown.last().unwrap().status, "finished");
    }
}

#[test]
fn cleared_note_stays_cleared_everywhere() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play(&game, 20);
    laptop.act();
    annotations::set_session_note(&laptop.db, &session, "Beat the first boss").unwrap();
    desktop.merge(&laptop.back_up(), &[]);
    desktop.act();
    annotations::set_session_note(&desktop.db, &session, "").unwrap();

    desktop.merge(&laptop.back_up(), &[]);
    assert!(
        annotations::list_session_notes(&desktop.db)
            .unwrap()
            .is_empty()
    );
    laptop.merge(&desktop.back_up(), &[]);
    assert!(
        annotations::list_session_notes(&laptop.db)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn player_vouches_for_new_key() {
    // A new key of a PC merged here before.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    // The laptop's key file was lost and it signs with a new key.
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, 600_000, 600_000, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();

    desktop.act();
    let preview = preview(&desktop.db, &desktop.context, &backup, true).unwrap();
    assert_eq!(preview.failing, 0);
    apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&later.id), STATUS_LOCAL);
}

/// `pc` goes back to one of its own backups, which gives it a new key.
fn restore_own(pc: &Pc, backup: &Path) {
    pc.act();
    import_local_backup(&pc.db, &pc.assets, &pc.context, backup, true).unwrap();
}

#[test]
fn restored_pc_keeps_others_trust() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // Two restores, each handing over to a new key, before the desktop sees
    // the laptop again.
    restore_own(&laptop, &laptop.back_up());
    let after_one = laptop.play(&game, 10);
    restore_own(&laptop, &laptop.back_up());
    let after_two = laptop.play(&game, 5);

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert!(!preview.unknown_keys);
    assert_eq!((preview.new_sessions, preview.failing), (2, 0));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&after_one), STATUS_LOCAL);
    assert_eq!(desktop.status(&after_two), STATUS_LOCAL);
    assert!(desktop.adopted(&after_two));
}

#[test]
fn forged_handover_key_never_counts() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // A real handover signature of the laptop's key, made for another key,
    // copied into the first entry of a ledger that claims to be the laptop.
    laptop.act();
    let other = ledger::test_pc("laptop").0;
    let other = crate::hex::encode(other.verifying_key().as_bytes());
    let handover =
        ledger::sign(format!("vaultime ledger handover v1\nlaptop\n{other}").as_bytes()).unwrap();
    let impostor = ledger::test_pc("laptop");
    ledger::act_as(Some(&impostor));
    laptop
        .db
        .with_transaction(|conn| ledger::begin_new_key(conn, &handover, "restore"))
        .unwrap();
    let forged = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &forged.id, 600_000, 600_000, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();

    let preview = desktop.preview(&backup).unwrap();
    assert!(preview.unknown_keys);
    assert_eq!((preview.new_sessions, preview.failing), (1, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&forged.id), integrity::STATUS_SUSPICIOUS);
}

/// Merges `backup` of `from` as the cloud hands it out, with the keys
/// `from` registered.
fn merge_from_cloud(pc: &Pc, from: &Pc, backup: &Path) -> crate::error::Result<MergeSummary> {
    from.act();
    let registered = ledger::own_keys().unwrap();
    pc.act();
    apply_from_cloud(
        &pc.db,
        &pc.assets,
        &pc.context,
        backup,
        &[],
        false,
        FromCloud {
            backup_id: "cloud-backup",
            registered: &registered,
            fetch_artwork: &nothing_to_fetch,
        },
    )
}

/// The value of a setting in a backup's database.
fn stored_setting(conn: &Connection, key: &str) -> String {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .unwrap()
}

fn refused_as_older<T>(result: crate::error::Result<T>) -> bool {
    result.is_err_and(|error| error.to_string().contains("older than one merged here"))
}

#[test]
fn older_cloud_backup_is_refused() {
    // A newer backup of the same PC was merged here.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let older = laptop.back_up();
    laptop.play(&game, 10);
    let newer = laptop.back_up();
    merge_from_cloud(&desktop, &laptop, &newer).unwrap();

    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &older
    )));
    // The same one again still merges, while a file of the older one stays
    // out as well.
    merge_from_cloud(&desktop, &laptop, &newer).unwrap();
    assert!(refused_as_older(desktop.preview(&older)));
}

#[test]
fn older_copy_cannot_revive_play() {
    // The play was removed on the device that made the backup.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let gone = laptop.game("Hades", None);
    let removed = laptop.play(&gone, 20);
    let older = laptop.back_up();
    laptop.act();
    crate::db::repo::games::delete_game(&laptop.db, &gone).unwrap();
    let kept = laptop.play(&laptop.game("Celeste", None), 10);
    desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(desktop.status(&kept), STATUS_LOCAL);

    for via in [Via::File, Via::Folder, Via::Paired] {
        desktop.act();
        let refused = apply_via(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &older,
            &[],
            false,
            via,
        )
        .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("could bring back play removed"),
            "{refused}"
        );
    }
    assert_eq!(desktop.status(&removed), "missing");
}

#[test]
fn restore_keeps_merge_records_true() {
    // The records follow the library the restore brings.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let first = laptop.play(&game, 20);
    let older = laptop.back_up();
    desktop.merge(&older, &[]);
    // A backup of the desktop that notes a session left out to wait, on the
    // clock of the device that made it.
    let before = desktop.back_up();
    rewrite(&before, |conn| {
        let mut records: HashMap<String, merged::Merged> =
            serde_json::from_str(&stored_setting(conn, MERGED_BACKUPS_SETTING)).unwrap();
        let waiting = &mut records.get_mut("laptop").unwrap().waiting;
        waiting.insert("relayed".into(), "2099-01-01T00:00:00Z".into());
        conn.execute(
            "UPDATE settings SET value = ?2 WHERE key = ?1",
            [
                MERGED_BACKUPS_SETTING,
                &serde_json::to_string(&records).unwrap(),
            ],
        )
        .unwrap();
    });
    let second = laptop.play(&game, 10);
    let newer = laptop.back_up();
    merge_from_cloud(&desktop, &laptop, &newer).unwrap();

    // The desktop goes back to the library from before the laptop's newer
    // play came in, and backups that waited are tried again.
    let standing = Standing::of(&desktop.db);
    restore_own(&desktop, &before);
    assert_ne!(Standing::of(&desktop.db), standing);
    assert_eq!(desktop.status(&second), "missing");
    desktop.act();
    let record = &merged::merged(&desktop.db).unwrap()["laptop"];
    assert!(
        record.waiting.is_empty(),
        "a wait starts again on this clock"
    );
    // That play comes in again once, while the older copy stays older, as
    // the desktop had seen the laptop's ledger go further.
    assert!(refused_as_older(desktop.preview(&older)));
    let summary = merge_from_cloud(&desktop, &laptop, &newer).unwrap();
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(desktop.status(&first), STATUS_LOCAL);
    assert_eq!(desktop.status(&second), STATUS_LOCAL);
    assert_eq!(desktop.preview(&newer).unwrap().new_sessions, 0);
}

#[test]
fn restored_backup_counts_as_merged() {
    // The restored backup is another device's.
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let older = laptop.back_up();
    laptop.play(&game, 10);
    let restored = laptop.back_up();
    let desktop = Pc::new("desktop");
    desktop.act();
    crate::backup::import_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &restored,
        false,
        Some("cloud-backup"),
    )
    .unwrap();

    // The same backup brings nothing it did not bring, an older copy stays
    // out, and each way knows the backup it is.
    desktop.act();
    assert_eq!(desktop.preview(&restored).unwrap().new_sessions, 0);
    assert!(refused_as_older(desktop.preview(&older)));
    let id = crate::backup::read_manifest(&restored).unwrap().backup_id;
    let record = &merged::merged(&desktop.db).unwrap()["laptop"];
    assert_eq!(record.folder.as_deref(), Some(id.as_str()));
    assert_eq!(record.paired.as_deref(), Some(id.as_str()));
    assert_eq!(record.cloud.as_deref(), Some("cloud-backup"));
}

#[test]
fn cloud_merge_names_missing_ledger() {
    // The first cloud merge of a backup without a ledger.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let backup = laptop.back_up();
    rewrite(&backup, |conn| {
        conn.execute("DELETE FROM ledger_entries", []).unwrap();
    });
    let refused = merge_from_cloud(&desktop, &laptop, &backup).unwrap_err();
    assert!(refused.to_string().contains("keeps no ledger"), "{refused}");
}

#[test]
fn old_key_older_after_restore() {
    // The new key's cloud backup comes in after the restore.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let early = laptop.back_up();
    laptop.play(&game, 10);
    let before = laptop.back_up();
    merge_from_cloud(&desktop, &laptop, &before).unwrap();

    restore_own(&laptop, &early);
    let after = laptop.play(&game, 5);
    let restored = laptop.back_up();
    merge_from_cloud(&desktop, &laptop, &restored).unwrap();
    assert_eq!(desktop.status(&after), STATUS_LOCAL);
    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &before
    )));
}

#[test]
fn earlier_key_copy_stays_older() {
    // The cloud gave this PC only backups of newer keys.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let early = laptop.back_up();
    laptop.play(&game, 10);
    let before_restore = laptop.back_up();

    // The desktop's first cloud backup of the laptop comes after a restore
    // that handed its key over, so the earlier key has no entry from the
    // cloud yet.
    restore_own(&laptop, &early);
    laptop.play(&game, 5);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();
    assert!(merged_heads(&desktop.db)["laptop"].len() >= 2);
    assert!(refused_as_older(merge_from_cloud(
        &desktop,
        &laptop,
        &before_restore
    )));
}

#[test]
fn handover_key_backup_stays_older() {
    // The key is trusted here only through a handover.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();

    // Two restores that bring nothing new, merged without a session, so the
    // middle key is never recorded as trusted here.
    restore_own(&laptop, &laptop.back_up());
    let middle = laptop.back_up();
    merge_from_cloud(&desktop, &laptop, &middle).unwrap();
    restore_own(&laptop, &laptop.back_up());
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();

    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &middle
    )));
}

#[test]
fn cloud_new_key_awaits_player() {
    // The backup is of a new key and is never refused as older.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();

    // The laptop lost its key file.
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, 600_000, 600_000, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();
    let registered = ledger::own_keys().unwrap();
    desktop.act();
    let preview =
        preview_from_cloud(&desktop.db, &desktop.context, &backup, false, &registered).unwrap();
    assert!(preview.unknown_keys);
}

#[test]
fn otherwise_trusted_key_comes_after() {
    // The new key is trusted as a pairing does, before a cloud backup of it.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let older = laptop.back_up();
    laptop.play(&game, 5);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();

    // The laptop lost its key file, and the desktop trusts its new key as a
    // pairing does, before any backup of that key came from the cloud.
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();
    ledger::act_as(Some(&renewed));
    let new_key = HashSet::from([ledger::key_id().unwrap()]);
    desktop.act();
    desktop
        .db
        .with_conn(|conn| ledger::trust_keys(conn, "laptop", &new_key))
        .unwrap();

    merge_from_cloud(&desktop, &laptop, &backup).unwrap();
    assert_eq!(desktop.status(&later.id), STATUS_LOCAL);
    // A backup from before the one merged first still counts as older.
    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &older
    )));
}

#[test]
fn unvouched_key_never_ages_backups() {
    // The key comes from another install that backs up as the same PC.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();
    let seen = merged_heads(&desktop.db)["laptop"].clone();

    // Another install that backs up as the laptop, merged without vouching
    // for its key, so its play comes in unvouched.
    let impostor = Pc::new("laptop");
    let its_game = impostor.game("Hades", None);
    impostor.play(&its_game, 120);
    let summary = merge_from_cloud(&desktop, &impostor, &impostor.back_up()).unwrap();
    assert_eq!(summary.failing, 1);
    assert_eq!(merged_heads(&desktop.db)["laptop"], seen);

    // The laptop's next backup still comes after the one merged before.
    let later = laptop.play(&game, 10);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
    assert_ne!(merged_heads(&desktop.db)["laptop"], seen);
}

/// The newest entry of the ledger in `backup` and the backup's id.
fn head_and_id(backup: &Path) -> (ledger::Head, String) {
    let conn = Connection::open(backup.join(DATABASE_FILE)).unwrap();
    let manifest = crate::backup::read_manifest(backup).unwrap();
    let head = ledger::backup_head(&conn, &manifest.source_device_id)
        .unwrap()
        .unwrap();
    (head, manifest.backup_id)
}

#[test]
fn every_way_notes_backup_forward() {
    // Each way notes how far the ledger went, only ever forward.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let older = laptop.back_up();
    laptop.play(&game, 5);
    let newer = laptop.back_up();
    let ((older_head, _), (newer_head, newer_id)) = (head_and_id(&older), head_and_id(&newer));
    let merge_via = |backup: &Path, via: Via| {
        desktop.act();
        apply_via(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            backup,
            &[],
            false,
            via,
        )
        .map(|_| merged(&desktop.db).unwrap().remove("laptop").unwrap())
    };

    let record = merge_via(&older, Via::File).unwrap();
    assert_eq!(
        (record.folder, record.heads),
        (None, vec![older_head.clone()])
    );
    let record = merge_via(&newer, Via::Folder).unwrap();
    assert_eq!(record.folder.as_ref(), Some(&newer_id));
    assert_eq!(record.heads, std::slice::from_ref(&newer_head));
    let record = merge_via(&newer, Via::Paired).unwrap();
    assert_eq!(record.paired.as_ref(), Some(&newer_id));

    // An older copy stays out by every way, also from the cloud, which gave
    // nothing newer itself.
    for via in [Via::File, Via::Folder, Via::Paired] {
        assert!(refused_as_older(merge_via(&older, via)));
    }
    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &older
    )));
    let record = merged(&desktop.db).unwrap().remove("laptop").unwrap();
    assert_eq!((record.paired, record.cloud), (Some(newer_id), None));
    assert_eq!(record.heads, [newer_head]);
    assert!(!merged_heads(&desktop.db).contains_key("laptop"));
}

#[test]
fn pc_set_up_again_merges() {
    // It went back to an older backup and comes in once its new key counts.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let older = laptop.back_up();
    let (set_back_to, _) = head_and_id(&older);
    laptop.play(&game, 5);
    merge_from_cloud(&desktop, &laptop, &laptop.back_up()).unwrap();

    // The laptop goes on from its older state with a new key and without a
    // handover, as a fresh install that took its place does, and the desktop
    // trusts that key as a pairing does.
    laptop
        .db
        .with_conn(|conn| {
            conn.execute(
                "DELETE FROM ledger_entries WHERE key_id = ?1 AND sequence > ?2",
                rusqlite::params![set_back_to.key, set_back_to.sequence],
            )
            .map_err(map_db)
        })
        .unwrap();
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();
    ledger::act_as(Some(&renewed));
    let new_key = HashSet::from([ledger::key_id().unwrap()]);
    desktop.act();
    desktop
        .db
        .with_conn(|conn| ledger::trust_keys(conn, "laptop", &new_key))
        .unwrap();

    merge_from_cloud(&desktop, &laptop, &backup).unwrap();
    assert_eq!(desktop.status(&later.id), STATUS_LOCAL);
    let heads = merged_heads(&desktop.db).remove("laptop").unwrap();
    assert_eq!(heads.len(), 2, "one entry of each key");
    // An older copy of the old key is still refused.
    assert!(refused_as_older(merge_from_cloud(
        &desktop, &laptop, &older
    )));
}

#[test]
fn changed_ledger_keeps_merging() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let ours = desktop.game("Celeste", None);
    let before = desktop.play(&ours, 10);
    laptop.merge(&desktop.back_up(), &[]);
    desktop.act();
    let old = ledger::key_id().unwrap();
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE ledger_entries SET payload_json = '{}' WHERE key_id = ?1 AND sequence = 1",
                [&old],
            )
            .map_err(map_db)
        })
        .unwrap();
    integrity::forget_checks();

    // Newer play of the laptop still comes in by itself, as the trust the
    // desktop gave goes on under its new key.
    let later = laptop.play(&game, 30);
    let backup = laptop.back_up();
    // A preview writes nothing and still counts that trust.
    let preview = desktop.preview(&backup).unwrap();
    assert!(!preview.unknown_keys);
    desktop.act();
    assert_eq!(ledger::key_id().unwrap(), old);
    let summary = apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
    desktop.act();
    assert_ne!(ledger::key_id().unwrap(), old);
    // The break stays visible, and play since is sound.
    assert_eq!(desktop.status(&before), integrity::STATUS_SUSPICIOUS);
    let after = desktop.play(&ours, 10);
    assert_eq!(desktop.status(&after), STATUS_LOCAL);
    assert!(desktop.db.with_conn(ledger::report).unwrap().broken);

    // The laptop takes the new key by the old one's handover.
    let backup = desktop.back_up();
    laptop.act();
    let summary = apply_by_itself(&laptop.db, &laptop.assets, &laptop.context, &backup, None)
        .unwrap()
        .unwrap();
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(laptop.status(&after), STATUS_LOCAL);
    assert_eq!(laptop.status(&before), STATUS_LOCAL);
}

#[test]
fn delete_keeps_other_pcs_games() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Hades", None);
    let install = desktop.game("Hades GOG", None);
    games::link_game(&desktop.db, &install, Some(&ours)).unwrap();
    let own = desktop.play(&install, 15);
    let theirs = laptop.game("Hades", None);
    let session = laptop.play(&theirs, 20);
    desktop.merge(&laptop.back_up(), &[link(&theirs, Some(&ours))]);

    desktop.act();
    crate::library::delete_game(&desktop.db, &desktop.assets, &ours).unwrap();
    // The install here goes with it, the laptop's game stays on its own.
    let left: Vec<String> = games::list_all_games(&desktop.db)
        .unwrap()
        .into_iter()
        .map(|game| game.id)
        .collect();
    assert_eq!(left, std::slice::from_ref(&theirs));
    assert!(games::links(&desktop.db).unwrap().is_empty());
    assert_eq!(desktop.status(&own), "missing");
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    assert_eq!(
        desktop
            .db
            .with_conn(ledger::report)
            .unwrap()
            .missing_sessions,
        0
    );
    // Its next backup brings nothing back.
    laptop.play(&theirs, 5);
    let summary = desktop.merge(&laptop.back_up(), &[]);
    assert_eq!((summary.sessions_added, summary.games_added), (1, 0));
}

#[test]
fn launcher_ignores_other_pcs_games() {
    // A launcher steps aside only for games on its own PC.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let client = desktop.game("Client", None);
    desktop.act();
    games::set_steps_aside(&desktop.db, &client, true).unwrap();
    desktop.play_at(&client, "2026-10-02T18:00:00Z", 180);
    let other = laptop.game("Match", None);
    laptop.play_at(&other, "2026-10-02T19:00:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);

    desktop.act();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
    let minutes = |game: &str| -> i64 {
        totals::play_totals(
            &desktop.db,
            &LiveSessions::default(),
            &Utc,
            day,
            day + TimeDelta::days(1),
            totals::Bucket::Day,
            Some(game),
            0,
        )
        .unwrap()
        .iter()
        .map(|total| total.runtime_ms)
        .sum::<i64>()
            / MINUTE
    };
    assert_eq!(minutes(&client), 180);
    assert_eq!(minutes(&other), 60);
}

#[test]
fn launcher_counts_past_cut_session() {
    // The merged game session was cut short on its PC.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let client = laptop.game("Client", None);
    laptop.act();
    games::set_steps_aside(&laptop.db, &client, true).unwrap();
    let game = laptop.game("Match", None);
    let match_session = laptop.play_at(&game, "2026-10-02T18:00:00Z", 180);
    let launcher = laptop.play_at(&client, "2026-10-02T19:30:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);
    let counted = |pc: &Pc| -> i64 {
        pc.db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                    [&launcher],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
            / MINUTE
    };
    assert_eq!(counted(&desktop), 0);

    // Cut to end before the launcher started, so it counts in full there.
    laptop.act();
    corrections::trim_session(
        &laptop.db,
        &match_session,
        "2026-10-02T19:00:00.000Z",
        "Left it on",
    )
    .unwrap();
    assert_eq!(counted(&laptop), 60);
    let summary = desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(summary.sessions_grown, 1);
    assert_eq!(counted(&desktop), 60);
}

#[test]
fn launcher_aside_until_last_event() {
    // Another PC's game still ran beside it when that PC backed up.
    let desktop = Pc::new("desktop");
    let mine = desktop.game("Celeste", None);
    desktop.play(&mine, 5);
    let laptop = Pc::new("laptop");
    let client = laptop.game("Client", None);
    laptop.act();
    games::set_steps_aside(&laptop.db, &client, true).unwrap();
    let launcher = laptop.play_at(&client, "2026-10-02T18:00:00Z", 180);
    let game = laptop.game("Match", None);
    laptop.act();
    let started = DateTime::parse_from_rfc3339("2026-10-02T19:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let running = sessions::create_session_at(&laptop.db, &game, "laptop", started).unwrap();
    let last = started + TimeDelta::minutes(30);
    sessions::record_checkpoint(&laptop.db, &running.id, &after(30), STATUS_LOCAL, last).unwrap();
    let backup = laptop.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    desktop.act();
    let stretches = desktop
        .db
        .with_conn(|conn| {
            let session = conn.query_row(
                "SELECT * FROM sessions WHERE id = ?1",
                [&launcher],
                sessions::row_to_session,
            )?;
            let much_later = (last + TimeDelta::days(30)).timestamp_millis();
            let events = crate::playtime::slices::placing_events(conn, &launcher)?;
            let end = crate::playtime::slices::wall_ms(session.ended_at_wall.as_deref().unwrap());
            let extent = crate::playtime::slices::extent_of(&session, &events, end.unwrap());
            let stepping = crate::playtime::slices::stepping_games(conn)?;
            crate::playtime::slices::aside_stretches(conn, &session, extent, much_later, &stepping)
        })
        .unwrap();
    assert_eq!(
        stretches,
        crate::playtime::slices::Aside::on_clock(vec![(
            started.timestamp_millis(),
            last.timestamp_millis()
        )])
    );
}

#[test]
fn open_launcher_sets_aside_once() {
    // The laptop's launcher ran from 18:00 to its last event at 20:00, a
    // game beside it from 19:00 to 19:30, and it was still open in the
    // backup a restore brings.
    let desktop = Pc::new("desktop");
    let mine = desktop.game("Celeste", None);
    desktop.play(&mine, 5);
    let laptop = Pc::new("laptop");
    let client = laptop.game("Client", None);
    laptop.act();
    games::set_steps_aside(&laptop.db, &client, true).unwrap();
    let game = laptop.game("Match", None);
    laptop.play_at(&game, "2026-10-02T19:00:00Z", 30);
    laptop.act();
    let started = DateTime::parse_from_rfc3339("2026-10-02T18:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let launcher = sessions::create_session_at(&laptop.db, &client, "laptop", started).unwrap();
    for minutes in [60, 120] {
        let at = started + TimeDelta::minutes(minutes);
        sessions::record_checkpoint(&laptop.db, &launcher.id, &after(minutes), STATUS_LOCAL, at)
            .unwrap();
    }
    let backup = laptop.back_up();
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();

    desktop.act();
    let now = (started + TimeDelta::days(1)).timestamp_millis();
    let monday = chrono::NaiveDate::from_ymd_opt(2026, 9, 28).unwrap();
    let week = crate::playtime::journal::journal_week(
        &desktop.db,
        &LiveSessions::default(),
        &Utc,
        monday,
        now,
    )
    .unwrap();
    let shares = &week.shares[&launcher.id];
    let counted: i64 = shares.iter().map(|share| share.runtime_ms).sum();
    assert_eq!((counted / MINUTE, shares.len()), (90, 1));
    let [day] = week.days.as_slice() else {
        panic!("one day of play");
    };
    assert_eq!(day.played_ms / MINUTE, 120);
}

/// Writes a two hour end at `sequence` in place of the events from there
/// on, hashed the way the tracker hashes, with the row to match.
fn end_early(conn: &Connection, session_id: &str, sequence: i64) {
    let wall: String = conn
        .query_row(
            "SELECT ended_at_wall FROM sessions WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .unwrap();
    let previous: String = conn
        .query_row(
            "SELECT hash_self FROM session_events WHERE session_id = ?1 AND sequence = ?2",
            params![session_id, sequence - 1],
            |row| row.get(0),
        )
        .unwrap();
    conn.execute(
        "DELETE FROM session_events WHERE session_id = ?1 AND sequence >= ?2",
        params![session_id, sequence],
    )
    .unwrap();
    let payload = r#"{"runtime_ms":7200000,"active_ms":7200000,"idle_ms":0,"integrity_status":"local","closed_cleanly":true}"#;
    let hash = integrity::compute_event_hash(
        session_id,
        sequence,
        "ended",
        &wall,
        Some(7_200_000),
        payload,
        Some(&previous),
    );
    conn.execute(
        "INSERT INTO session_events (id, session_id, sequence, event_type, event_time_wall,
                 event_time_monotonic, payload_json, hash_prev, hash_self, signature)
             VALUES (?1, ?2, ?3, 'ended', ?4, 7200000, ?5, ?6, ?7, NULL)",
        params![
            uuid::Uuid::new_v4().to_string(),
            session_id,
            sequence,
            wall,
            payload,
            previous,
            hash
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET runtime_ms = 7200000, elapsed_monotonic_ms = 7200000,
                 active_ms = 7200000 WHERE id = ?1",
        [session_id],
    )
    .unwrap();
}

#[test]
fn restore_never_vouches_moved_end() {
    // The session was cut back and lengthened, its ledger removed.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Celeste", None);
    let honest = desktop.play(&game, 20);
    let changed = desktop.play(&game, 20);
    let backup = desktop.back_up();
    // A made up end in place of the checkpoint before the real end, so
    // the pin of the real end lies past the chain and only the start is
    // pinned within it.
    rewrite(&backup, |conn| {
        end_early(conn, &changed, 2);
        conn.execute("DELETE FROM ledger_entries", []).unwrap();
    });

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&honest), STATUS_LOCAL);
    assert_eq!(desktop.status(&changed), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn own_claim_needs_own_keys() {
    // The backup says it comes from this PC but holds another key's ledger.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Celeste", None);
    desktop.play(&game, 20);
    // A ledger of another key that names this PC vouches for a session of
    // a made up PC, in a backup that says it comes from this PC.
    let impostor = Pc::new("desktop");
    let its_game = impostor.game("Hades", None);
    impostor.act();
    devices::ensure_device(&impostor.db, "made-up", "linux", "0.4.0").unwrap();
    let made_up = sessions::create_session(&impostor.db, &its_game, "made-up").unwrap();
    sessions::end_session(
        &impostor.db,
        &made_up.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    let backup = impostor.back_up();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&made_up.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn refuses_foreign_database_schema() {
    // The backup's database differs from the one Vaultime creates.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let refused = |backup: &Path| {
        assert!(
            desktop
                .preview(backup)
                .unwrap_err()
                .to_string()
                .contains("never writes")
        );
        desktop.act();
        assert!(
            import_local_backup(&desktop.db, &desktop.assets, &desktop.context, backup, true)
                .is_err()
        );
    };

    // A column that compares without case, so a filter on it takes more
    // rows than its check saw.
    let other_case = laptop.back_up();
    rewrite(&other_case, |conn| {
        conn.execute_batch("PRAGMA writable_schema = ON").unwrap();
        conn.execute(
                "UPDATE sqlite_master SET sql = replace(sql,
                     'integrity_status    TEXT NOT NULL', 'integrity_status    TEXT COLLATE NOCASE NOT NULL')
                 WHERE name = 'sessions'",
                [],
            )
            .unwrap();
    });
    refused(&other_case);

    let extra_index = laptop.back_up();
    rewrite(&extra_index, |conn| {
        conn.execute_batch("CREATE INDEX extra ON sessions (integrity_status)")
            .unwrap();
    });
    refused(&extra_index);

    // A virtual table whose statement no longer starts the usual way.
    let hidden = laptop.back_up();
    rewrite(&hidden, |conn| {
        conn.execute_batch(
            "CREATE VIRTUAL TABLE notes_search USING fts5(note);
                 PRAGMA writable_schema = ON;
                 UPDATE sqlite_master SET sql = replace(sql, 'CREATE VIRTUAL', 'CREATE  VIRTUAL')
                 WHERE name = 'notes_search';",
        )
        .unwrap();
    });
    refused(&hidden);
}

#[test]
fn takes_other_line_endings() {
    // Each build stores its statements with the line endings of the
    // checkout it came from, CRLF on Windows and LF on Linux.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    for ending in ["char(10)", "char(13) || char(10)"] {
        let backup = laptop.back_up();
        rewrite(&backup, |conn| {
            conn.execute_batch(&format!(
                    "PRAGMA writable_schema = ON;
                     UPDATE sqlite_master
                     SET sql = replace(replace(sql, char(13) || char(10), char(10)), char(10), {ending})
                     WHERE sql IS NOT NULL;"
                ))
                .unwrap();
        });
        assert!(desktop.preview(&backup).is_ok(), "{ending}");
    }
}

#[test]
fn relayed_pc_doubts_new_key() {
    // The tablet was seen only through the laptop's backup.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let tablet = Pc::new("tablet");
    let game = tablet.game("Hades", None);
    tablet.play(&game, 20);
    laptop.merge(&tablet.back_up(), &[]);
    let through_laptop = laptop.back_up();
    assert!(desktop.preview(&through_laptop).unwrap().first_merge);
    desktop.merge(&through_laptop, &[]);

    // Someone else starts a ledger that names the tablet.
    let impostor = Pc::new("tablet");
    let its_game = impostor.game("Hades", None);
    let made_up = impostor.play(&its_game, 120);
    let backup = impostor.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert!(preview.unknown_keys);
    assert!(!preview.first_merge);
    assert_eq!(preview.failing, 1);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&made_up), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn relayed_pc_takes_registered_keys() {
    // The PC is known here only through another one's backup.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let tablet = Pc::new("tablet");
    let game = tablet.game("Hades", None);
    tablet.play(&game, 20);
    laptop.merge(&tablet.back_up(), &[]);
    desktop.merge(&laptop.back_up(), &[]);
    let later = tablet.play(&game, 10);
    let backup = tablet.back_up();
    tablet.act();
    let registered = ledger::own_keys().unwrap();
    let from_cloud = |registered: &HashSet<String>| {
        desktop.act();
        preview_from_cloud(&desktop.db, &desktop.context, &backup, false, registered).unwrap()
    };

    // From a file, nothing tells its key apart from a new one.
    let preview = desktop.preview(&backup).unwrap();
    assert!(!preview.first_merge && preview.unknown_keys);
    assert_eq!(preview.known_through_others, None);
    assert_eq!((preview.new_sessions, preview.failing), (1, 1));
    // The cloud names the keys it registered, which count as on a first merge,
    // and the dialog says they are taken at their word.
    let preview = from_cloud(&registered);
    assert!(!preview.first_merge && !preview.unknown_keys);
    assert_eq!(preview.known_through_others, Some(true));
    assert_eq!((preview.new_sessions, preview.failing), (1, 0));
    // Keys it never registered still wait for the player.
    assert!(from_cloud(&HashSet::new()).unknown_keys);
    let impostor = Pc::new("tablet");
    let its_game = impostor.game("Hades", None);
    impostor.play(&its_game, 120);
    let made_up = impostor.back_up();
    desktop.act();
    let claimed =
        preview_from_cloud(&desktop.db, &desktop.context, &made_up, false, &registered).unwrap();
    assert!(claimed.unknown_keys);
    assert_eq!(claimed.failing, 1);

    merge_from_cloud(&desktop, &tablet, &backup).unwrap();
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
    assert!(desktop.adopted(&later));
    // Its keys are trusted from now on, also from a file.
    assert!(!desktop.preview(&tablet.back_up()).unwrap().unknown_keys);
}

#[test]
fn session_cannot_grow_after_end() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // More time after the end, written with the laptop's own key.
    laptop.act();
    laptop
        .db
        .with_transaction(|conn| {
            let wall = integrity::now_timestamp();
            let payload = json!({
                "runtime_ms": 7_200_000, "active_ms": 7_200_000, "idle_ms": 0,
                "integrity_status": "local", "closed_cleanly": true,
            })
            .to_string();
            integrity::append_session_event(
                conn,
                &session,
                "heartbeat",
                &wall,
                Some(7_200_000),
                &payload,
            )?;
            integrity::append_session_event(
                conn,
                &session,
                "ended",
                &wall,
                Some(7_200_000),
                &payload,
            )?;
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = 7200000,
                         elapsed_monotonic_ms = 7200000, active_ms = 7200000 WHERE id = ?2",
                params![wall, session],
            )?;
            Ok(())
        })
        .unwrap();
    let reason = laptop
        .db
        .with_conn(|conn| {
            let row = conn.query_row(
                "SELECT * FROM sessions WHERE id = ?1",
                [&session],
                row_to_session,
            )?;
            integrity::validate_session_history(conn, &row)
        })
        .unwrap();
    assert_eq!(reason.as_deref(), Some("event_after_close"));

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!(preview.grown_sessions, 0);
    assert_eq!(preview.conflicts[0].reason, "update_fails_check");
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
}

#[test]
fn trusting_key_vouches_earlier_sessions() {
    // The sessions came in unvouched before the player trusted the key.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, 600_000, 600_000, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&later.id), integrity::STATUS_SUSPICIOUS);

    desktop.act();
    let preview = preview(&desktop.db, &desktop.context, &backup, true).unwrap();
    assert_eq!((preview.new_sessions, preview.vouched_now), (0, 1));
    // The quarter hours were built, and vouching changes no time.
    let built = PLAY_SLICES_VERSION.to_string();
    settings::set_setting(&desktop.db, PLAY_SLICES_VERSION_SETTING, &built).unwrap();
    let summary = apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    assert_eq!(summary.sessions_vouched, 1);
    assert_eq!(desktop.status(&later.id), STATUS_LOCAL);
    assert_eq!(
        settings::get_setting(&desktop.db, PLAY_SLICES_VERSION_SETTING).unwrap(),
        Some(built)
    );
}

#[test]
fn vouching_drops_only_its_checks() {
    // Only the remembered checks of the sessions the merge vouches for go.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let first = laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let renewed = ledger::test_pc("laptop");
    ledger::act_as(Some(&renewed));
    let later = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::end_session(&laptop.db, &later.id, 600_000, 600_000, 0, STATUS_LOCAL).unwrap();
    let backup = laptop.back_up();
    desktop.merge(&backup, &[]);
    // Checked as it came in, unvouched, and remembered so.
    assert_eq!(desktop.status(&later.id), integrity::STATUS_SUSPICIOUS);

    // Other tests forget remembered checks at any time.
    let generation = integrity::check_generation();
    sessions::list_all_sessions(&desktop.db).unwrap();
    desktop.act();
    apply(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        &[],
        true,
    )
    .unwrap();
    let (_, unchecked) =
        sessions::list_sessions_checked(&desktop.db, sessions::Checks::Remembered).unwrap();
    assert!(unchecked.contains(&later.id));
    if integrity::check_generation() == generation {
        assert!(!unchecked.contains(&first));
    }
    let listed = sessions::list_all_sessions(&desktop.db).unwrap();
    let status = |id: &str| {
        listed
            .iter()
            .find(|session| session.id == id)
            .unwrap()
            .integrity_status
            .clone()
    };
    assert_eq!(status(&later.id), STATUS_LOCAL);
    assert_eq!(status(&first), STATUS_LOCAL);
}

#[test]
fn hand_play_beside_strays_named() {
    // The merge preview names it.
    use crate::playtime::testing::Mark::{Check, Step};
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Hades", None);
    let theirs = laptop.game("Hades", None);
    // From 19:00 on the laptop, set back an hour at 19:10, so its play
    // lies from 18:10 on too.
    laptop.act();
    crate::playtime::testing::recorded(
        &laptop.db,
        &theirs,
        "laptop",
        "2026-10-02T19:00:00Z",
        &[Check(10, 10, 10), Step(10, -60), Check(30, 30, 30)],
    );
    desktop.act();
    corrections::add_manual_session(
        &desktop.db,
        &ours,
        "desktop",
        "2026-10-02T18:15:00.000Z",
        10 * MINUTE,
        "On the laptop",
        None,
    )
    .unwrap();
    let backup = laptop.back_up();
    assert_eq!(desktop.preview(&backup).unwrap().overlapping_manual, 1);
}

#[test]
fn preview_names_overlapping_hand_play() {
    // Play added by hand here, then the same play comes in.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Hades", None);
    let theirs = laptop.game("Hades", None);
    laptop.play_at(&theirs, "2026-10-02T18:00:00Z", 60);
    desktop.act();
    corrections::add_manual_session(
        &desktop.db,
        &ours,
        "desktop",
        "2026-10-02T18:10:00.000Z",
        30 * MINUTE,
        "On the laptop",
        None,
    )
    .unwrap();
    let backup = laptop.back_up();
    assert_eq!(desktop.preview(&backup).unwrap().overlapping_manual, 1);
    desktop.merge(&backup, &[link(&theirs, Some(&ours))]);

    // Linked, the two games are one: the laptop's time cannot be added
    // again here, and the laptop's game takes no play added here.
    desktop.act();
    let again = corrections::add_manual_session(
        &desktop.db,
        &ours,
        "desktop",
        "2026-10-02T18:40:00.000Z",
        10 * MINUTE,
        "Again",
        None,
    );
    assert!(again.unwrap_err().to_string().contains("already covers"));
    let on_theirs = corrections::add_manual_session(
        &desktop.db,
        &theirs,
        "desktop",
        "2026-10-01T18:00:00.000Z",
        10 * MINUTE,
        "Elsewhere",
        None,
    );
    assert!(
        on_theirs
            .unwrap_err()
            .to_string()
            .contains(concat!("another ", any_device!()))
    );
}

/// The time `pc` counts on 2 October 2026 for every game, and each session
/// as shown: its id, what it counts and what it sets aside, in minutes.
fn counted_on_the_day(pc: &Pc) -> (i64, Vec<(String, i64, i64)>) {
    pc.act();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
    let now = Utc::now().timestamp_millis();
    let live = LiveSessions::default();
    let played: i64 = totals::play_totals(
        &pc.db,
        &live,
        &Utc,
        day,
        day + TimeDelta::days(1),
        totals::Bucket::Day,
        None,
        now,
    )
    .unwrap()
    .iter()
    .map(|total| total.runtime_ms)
    .sum();
    let mut shown = sessions::list_all_sessions(&pc.db).unwrap();
    totals::as_shown(&pc.db, &live, &mut shown, now).unwrap();
    let mut each: Vec<(String, i64, i64)> = shown
        .into_iter()
        .map(|session| {
            (
                session.id,
                session.counted_runtime_ms / MINUTE,
                session.set_aside_ms / MINUTE,
            )
        })
        .collect();
    each.sort();
    (played / MINUTE, each)
}

#[test]
fn hand_play_once_per_game() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Hades", None);
    let theirs = laptop.game("Hades", None);
    let recorded = laptop.play_at(&theirs, "2026-10-02T18:00:00Z", 60);
    desktop.act();
    let add = |start: &str, minutes: i64| {
        corrections::add_manual_session(
            &desktop.db,
            &ours,
            "desktop",
            start,
            minutes * MINUTE,
            "On the laptop",
            None,
        )
        .unwrap()
        .id
    };
    let inside = add("2026-10-02T18:10:00.000Z", 30);
    let past = add("2026-10-02T18:40:00.000Z", 40);
    // Kept apart from the laptop's game, and taken in by an automatic merge.
    let backup = laptop.back_up();
    desktop.act();
    apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap()
    .unwrap();

    // Two games at once both count.
    let mut apart = vec![
        (recorded.clone(), 60, 0),
        (inside.clone(), 30, 0),
        (past.clone(), 40, 0),
    ];
    apart.sort();
    assert_eq!(counted_on_the_day(&desktop), (130, apart.clone()));

    // Once the two count as one game, the laptop's record counts in full,
    // the time added by hand only around it, and every session stays.
    let link = |to: Option<&str>| {
        desktop.act();
        crate::library::link_game(&desktop.db, &theirs, to).unwrap();
    };
    link(Some(&ours));
    let mut expected = vec![
        (recorded.clone(), 60, 0),
        (inside.clone(), 0, 30),
        (past.clone(), 20, 20),
    ];
    expected.sort();
    assert_eq!(counted_on_the_day(&desktop), (80, expected));
    assert_eq!(desktop.status(&inside), integrity::STATUS_MANUAL);
    link(None);
    assert_eq!(counted_on_the_day(&desktop), (130, apart));

    // Once the laptop's game is gone here, the time added by hand counts.
    link(Some(&ours));
    desktop.act();
    crate::library::delete_game(&desktop.db, &desktop.assets, &theirs).unwrap();
    let mut expected = vec![(inside, 30, 0), (past, 40, 0)];
    expected.sort();
    assert_eq!(counted_on_the_day(&desktop), (70, expected));
}

/// Adds `minutes` of play by hand from `start` to a game of `pc`, then
/// links `theirs`, a game of another PC, to that game. Returns the game and
/// the session.
fn added_then_linked(pc: &Pc, theirs: &str, start: &str, minutes: i64) -> (String, String) {
    let ours = pc.game("Hades", None);
    pc.act();
    let added = corrections::add_manual_session(
        &pc.db,
        &ours,
        &pc.context.device_id,
        start,
        minutes * MINUTE,
        "Couch",
        None,
    )
    .unwrap()
    .id;
    crate::library::link_game(&pc.db, theirs, Some(&ours)).unwrap();
    (ours, added)
}

#[test]
fn hand_play_counts_once_everywhere() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let theirs = laptop.game("Hades", None);
    let recorded = laptop.play_at(&theirs, "2026-10-02T18:00:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);
    let (ours, added) = added_then_linked(&desktop, &theirs, "2026-10-02T18:30:00.000Z", 60);
    let mut expected = vec![(recorded.clone(), 60, 0), (added.clone(), 30, 30)];
    expected.sort();
    assert_eq!(counted_on_the_day(&desktop), (90, expected.clone()));
    // The laptop counts the same once it merges the desktop with the games
    // as one.
    laptop.merge(&desktop.back_up(), &[link(&ours, Some(&theirs))]);
    assert_eq!(counted_on_the_day(&laptop), (90, expected));
}

#[test]
fn hand_play_beside_idle_counts() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let theirs = laptop.game("Hades", None);
    let idle = laptop.play_at(&theirs, "2026-10-02T18:00:00Z", 60);
    // The laptop's game ran the whole hour without anyone at it.
    laptop
        .db
        .with_transaction(|conn| {
            conn.execute(
                "UPDATE session_events
                 SET payload_json = json_set(payload_json, '$.active_ms', 0, '$.idle_ms', ?2)
                 WHERE session_id = ?1 AND event_type = 'ended'",
                params![idle, 60 * MINUTE],
            )?;
            conn.execute(
                "UPDATE sessions SET active_ms = 0, idle_ms = ?2 WHERE id = ?1",
                params![idle, 60 * MINUTE],
            )?;
            crate::playtime::slices::rebuild_session_and_around(conn, &idle)
        })
        .unwrap();
    desktop.merge(&laptop.back_up(), &[]);
    let (_, added) = added_then_linked(&desktop, &theirs, "2026-10-02T18:10:00.000Z", 30);
    // Idle time there is no play, so the time added by hand sets nothing
    // aside, and the two copies share their time as copies do.
    desktop.act();
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    let now = Utc::now().timestamp_millis();
    totals::as_shown(&desktop.db, &LiveSessions::default(), &mut shown, now).unwrap();
    let added = shown.iter().find(|session| session.id == added).unwrap();
    assert_eq!(added.set_aside_ms, 0);
}

#[test]
fn hand_play_beside_merged_record() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let tablet = Pc::new("tablet");
    let theirs = laptop.game("Hades", None);
    let recorded = laptop.play_at(&theirs, "2026-10-02T18:00:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);
    // From before the laptop's play began, so it comes first.
    let (_, added) = added_then_linked(&desktop, &theirs, "2026-10-02T17:50:00.000Z", 60);
    tablet.merge(&desktop.back_up(), &[]);
    let mut expected = vec![(recorded, 60, 0), (added, 10, 50)];
    expected.sort();
    assert_eq!(counted_on_the_day(&tablet), (70, expected));
}

#[test]
fn restore_keeps_pcs_seen_here() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let tablet = Pc::new("tablet");
    let game = tablet.game("Hades", None);
    tablet.play(&game, 20);
    let before = desktop.back_up();
    laptop.merge(&tablet.back_up(), &[]);
    desktop.merge(&laptop.back_up(), &[]);
    // Back to a backup from before the tablet's sessions came through
    // the laptop.
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &before,
        true,
    )
    .unwrap();

    let impostor = Pc::new("tablet");
    let its_game = impostor.game("Hades", None);
    impostor.play(&its_game, 120);
    let preview = desktop.preview(&impostor.back_up()).unwrap();
    assert!(!preview.first_merge);
    assert!(preview.unknown_keys);
    assert_eq!(preview.failing, 1);
}

#[test]
fn stranger_cannot_vouch_for_others() {
    // A PC taken at its word cannot vouch for one trusted directly.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    desktop.merge(&laptop.back_up(), &[]);

    // A made up PC is merged once and taken at its word, then brings a
    // session it says the laptop played.
    let stranger = Pc::new("stranger");
    let its_game = stranger.game("Hades", None);
    stranger.play(&its_game, 20);
    desktop.merge(&stranger.back_up(), &[]);
    stranger.act();
    devices::ensure_device(&stranger.db, "laptop", "linux", "0.4.0").unwrap();
    let as_laptop = sessions::create_session(&stranger.db, &its_game, "laptop").unwrap();
    sessions::end_session(
        &stranger.db,
        &as_laptop.id,
        7_200_000,
        7_200_000,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    desktop.merge(&stranger.back_up(), &[]);
    assert_eq!(desktop.status(&as_laptop.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn merged_pc_stays_merged() {
    // Also after a restore of that PC's own backup.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play_at(&game, "2026-10-02T18:00:00Z", 60);
    desktop.merge(&laptop.back_up(), &[]);
    let backup = laptop.back_up();
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    // The laptop's own row says nothing about merges, this PC still knows.
    let refused = corrections::trim_session(
        &desktop.db,
        &session,
        "2026-10-02T18:30:00.000Z",
        "Left it on",
    )
    .unwrap_err();
    assert!(refused.to_string().contains("laptop"));
}

#[test]
fn restored_sessions_stay_other_pcs() {
    // This PC restores another PC's backup.
    let desktop = Pc::new("desktop");
    let own = desktop.game("Celeste", None);
    desktop.play(&own, 5);
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let session = laptop.play_at(&game, "2026-10-02T18:00:00Z", 60);
    let backup = laptop.back_up();
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.status(&session), STATUS_LOCAL);

    // Neither cut nor discarded here, so its chain stays the laptop's.
    desktop.act();
    let refused = corrections::trim_session(
        &desktop.db,
        &session,
        "2026-10-02T18:30:00.000Z",
        "Left it on",
    )
    .unwrap_err();
    assert!(refused.to_string().contains("laptop"));
    let refused = corrections::discard_session(&desktop.db, &session, "Not me").unwrap_err();
    assert!(refused.to_string().contains("laptop"));
    assert_eq!(desktop.events(&session), laptop.events(&session));
    let shown: Vec<(String, Option<String>)> = devices::list_devices(&desktop.db)
        .unwrap()
        .into_iter()
        .map(|device| (device.id, device.merged_at))
        .collect();
    assert!(
        shown
            .iter()
            .any(|(id, merged)| id == "laptop" && merged.is_some())
    );
    assert!(
        shown
            .iter()
            .any(|(id, merged)| id == "desktop" && merged.is_none())
    );

    // The laptop's trust came with the restore, so its next backup merges
    // without a question and brings its new play and its own correction.
    let later = laptop.play(&game, 20);
    laptop.act();
    corrections::trim_session(
        &laptop.db,
        &session,
        "2026-10-02T18:40:00.000Z",
        "Fell asleep",
    )
    .unwrap();
    let newer = laptop.back_up();
    let preview = desktop.preview(&newer).unwrap();
    assert!(!preview.first_merge && !preview.unknown_keys);
    assert_eq!(
        (
            preview.new_sessions,
            preview.grown_sessions,
            preview.failing
        ),
        (1, 1, 0)
    );
    desktop.merge(&newer, &[]);
    assert_eq!(desktop.status(&later), STATUS_LOCAL);
    assert_eq!(desktop.events(&session), laptop.events(&session));
    assert_eq!(desktop.status(&session), integrity::STATUS_EDITED);
}

/// Counters of a checkpoint after `minutes` of active play.
fn after(minutes: i64) -> Checkpoint {
    Checkpoint {
        runtime_ms: minutes * MINUTE,
        active_ms: minutes * MINUTE,
        wall_elapsed_ms: minutes * MINUTE,
        ..Checkpoint::default()
    }
}

#[test]
fn running_session_grows_after_restore() {
    // Another PC's session ran when it backed up, and a merge brings its end.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let mine = desktop.game("Celeste", None);
    desktop.play(&mine, 5);
    let game = laptop.game("Outer Wilds", None);
    laptop.act();
    let running = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    sessions::record_checkpoint(
        &laptop.db,
        &running.id,
        &after(10),
        STATUS_LOCAL,
        Utc::now(),
    )
    .unwrap();
    let during = laptop.back_up();
    laptop.act();
    sessions::record_checkpoint(
        &laptop.db,
        &running.id,
        &after(40),
        STATUS_LOCAL,
        Utc::now(),
    )
    .unwrap();
    sessions::end_session(
        &laptop.db,
        &running.id,
        60 * MINUTE,
        60 * MINUTE,
        0,
        STATUS_LOCAL,
    )
    .unwrap();

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &during,
        true,
    )
    .unwrap();
    // Left as the laptop recorded it, nothing appended here.
    let kept = desktop.events(&running.id);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].1, "heartbeat");
    assert_eq!(desktop.status(&running.id), STATUS_LOCAL);
    desktop.act();
    assert!(
        sessions::get_active_sessions(&desktop.db, "desktop")
            .unwrap()
            .is_empty()
    );
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    sessions::show_running_elsewhere(&desktop.db, "desktop", &mut shown).unwrap();
    let open = shown
        .iter()
        .find(|session| session.id == running.id)
        .unwrap();
    assert_eq!(open.still_running_on.as_deref(), Some("laptop"));
    assert!(open.ended_at_wall.is_some());
    let today = Utc::now().date_naive();
    let counted: i64 = totals::play_totals(
        &desktop.db,
        &LiveSessions::default(),
        &Utc,
        today - TimeDelta::days(1),
        today + TimeDelta::days(1),
        totals::Bucket::Day,
        Some(&game),
        Utc::now().timestamp_millis(),
    )
    .unwrap()
    .iter()
    .map(|total| total.runtime_ms)
    .sum();
    assert_eq!(counted, 10 * MINUTE);

    // The laptop's end comes with the next merge, as it recorded it.
    let summary = desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(summary.sessions_grown, 1);
    assert_eq!(desktop.events(&running.id), laptop.events(&running.id));
    assert_eq!(desktop.status(&running.id), STATUS_LOCAL);
}

#[test]
fn held_play_merges_then_ends() {
    // A phone's read holds the play open.
    use crate::tracking::usage::testing::{paused, resumed};
    const DRIFT: &str = "com.example.drift";
    let phone = Pc::phone("phone");
    let game = phone.pick(DRIFT);
    // Played until five minutes ago and read now, so the game could still
    // come back and the read holds the session open.
    let now = Utc::now().timestamp_millis();
    let history = [
        resumed(now - 35 * MINUTE, DRIFT),
        paused(now - 5 * MINUTE, DRIFT),
    ];
    assert_eq!(phone.read_usage(&history, now).sessions, 1);
    let [held] = sessions::list_all_sessions(&phone.db)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(held.ended_at_wall, None);

    let desktop = Pc::new("desktop");
    let summary = desktop.merge(&phone.back_up(), &[]);
    assert_eq!(summary.sessions_added, 1);
    assert_eq!(desktop.events(&held.id), phone.events(&held.id));
    assert_eq!(desktop.status(&held.id), STATUS_LOCAL);
    desktop.act();
    assert!(
        sessions::get_active_sessions(&desktop.db, "desktop")
            .unwrap()
            .is_empty(),
        "no live view counts it"
    );
    let mut shown = sessions::list_all_sessions(&desktop.db).unwrap();
    sessions::show_running_elsewhere(&desktop.db, "desktop", &mut shown).unwrap();
    let [open] = &shown[..] else {
        panic!("the phone's session");
    };
    assert_eq!(open.held_on.as_deref(), Some("phone"));
    assert_eq!(open.still_running_on, None);
    let today = Utc::now().date_naive();
    let counted = |pc: &Pc| -> i64 {
        pc.act();
        totals::play_totals(
            &pc.db,
            &LiveSessions::default(),
            &Utc,
            today - TimeDelta::days(1),
            today + TimeDelta::days(1),
            totals::Bucket::Day,
            Some(&game),
            Utc::now().timestamp_millis(),
        )
        .unwrap()
        .iter()
        .map(|total| total.runtime_ms)
        .sum()
    };
    assert_eq!(counted(&desktop), 30 * MINUTE, "up to its last checkpoint");

    // Ten minutes later the phone's next read ends it, and the next merge
    // brings the end as the phone wrote it.
    assert_eq!(phone.read_usage(&history, now + 10 * MINUTE).sessions, 1);
    let summary = desktop.merge(&phone.back_up(), &[]);
    assert_eq!(summary.sessions_grown, 1);
    assert_eq!(desktop.events(&held.id), phone.events(&held.id));
    assert_eq!(desktop.status(&held.id), STATUS_LOCAL);
    let [ended] = sessions::list_all_sessions(&desktop.db)
        .unwrap()
        .try_into()
        .unwrap();
    assert!(ended.ended_at_wall.is_some());
    assert_eq!(counted(&desktop), 30 * MINUTE);
}

const HOUR: i64 = 60 * MINUTE;

#[test]
fn raised_checkpoint_counts_one_interval() {
    // The backup was made during play and its last checkpoint raised.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Celeste", None);
    desktop.act();
    let running = sessions::create_session(&desktop.db, &game, "desktop").unwrap();
    for minutes in [2, 4, 6, 7] {
        sessions::record_checkpoint(
            &desktop.db,
            &running.id,
            &after(minutes),
            STATUS_LOCAL,
            Utc::now(),
        )
        .unwrap();
    }
    let backup = desktop.back_up();
    rewrite(&backup, |conn| {
        ledger::raise_last_checkpoint(conn, &running.id, 100 * HOUR);
    });

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    // Pinned at six minutes, so it counts five more at most.
    let interval = crate::constants::CHECKPOINT_PIN_INTERVAL_SECS * 1_000;
    let restored = desktop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT runtime_ms FROM sessions WHERE id = ?1",
                [&running.id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(restored, 6 * MINUTE + interval);
    assert_eq!(desktop.status(&running.id), integrity::STATUS_SUSPICIOUS);
}

#[test]
fn time_far_past_pins_unvouched() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.act();
    let session = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
    for minutes in [3, 6, 7] {
        sessions::record_checkpoint(
            &laptop.db,
            &session.id,
            &after(minutes),
            STATUS_LOCAL,
            Utc::now(),
        )
        .unwrap();
    }
    // The last checkpoint raised, then closed with the laptop's own key
    // the way a recovery that checks nothing would close it.
    laptop
        .db
        .with_transaction(|conn| {
            ledger::raise_last_checkpoint(conn, &session.id, 100 * HOUR);
            let wall = integrity::now_timestamp();
            integrity::append_session_event(
                conn,
                &session.id,
                "recovered",
                &wall,
                Some(100 * HOUR),
                &json!({
                    "reason": "startup_orphan_cleanup", "ended_at_wall": wall,
                    "runtime_ms": 100 * HOUR, "active_ms": 100 * HOUR, "idle_ms": 0,
                    "integrity_status": "recovered", "closed_cleanly": false,
                })
                .to_string(),
            )?;
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, integrity_status = 'recovered'
                     WHERE id = ?2",
                params![wall, session.id],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(laptop.status(&session.id), integrity::STATUS_SUSPICIOUS);

    let backup = laptop.back_up();
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (1, 1));
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.status(&session.id), integrity::STATUS_SUSPICIOUS);
    assert!(!desktop.adopted(&session.id));
}

#[test]
fn fresh_install_continues_as_pc() {
    // The fresh install restores that PC's backup.
    let laptop = Pc::new("laptop");
    let desktop = Pc::new("desktop");
    let game = desktop.game("Hades", None);
    let early = desktop.play(&game, 20);
    let last_backup = desktop.back_up();
    let later = desktop.play(&game, 30);
    laptop.merge(&desktop.back_up(), &[]);
    desktop.act();
    let old_key = ledger::key_id().unwrap();

    // The desktop set up again, with a new id, a new key and no history.
    let fresh = Pc::new("reinstalled");
    fresh.act();
    let new_key = ledger::key_id().unwrap();
    let preview = crate::backup::inspect_local_backup(&fresh.db, &last_backup).unwrap();
    let continues = preview.continues_as.unwrap();
    assert_eq!(continues.device_id, "desktop");
    assert_eq!(continues.name.as_deref(), Some("desktop"));
    let summary =
        import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &last_backup, true).unwrap();
    assert_eq!(summary.continues_as, Some(continues));

    fresh.act();
    assert_eq!(ledger::this_device().unwrap(), "desktop");
    assert!(ledger::own_keys().unwrap().contains(&old_key));
    let dir = &fresh.context.app_dir;
    let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap();
    assert_eq!(read(crate::constants::DEVICE_ID_FILE), "desktop");
    assert!(
        read(crate::constants::DEVICE_KEYS_FILE)
            .lines()
            .any(|line| line == old_key)
    );
    assert!(!last_backup.join(crate::constants::DEVICE_KEY_FILE).exists());
    let (signer, payload): (String, String) = fresh
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT key_id, payload_json FROM ledger_entries WHERE entry_type = 'took_over'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(map_db)
        })
        .unwrap();
    // The restore gave the PC a key of its own beside the one it had.
    assert_eq!(signer, ledger::key_id().unwrap());
    assert_ne!(signer, new_key);
    // The device list names the desktop with the key it signs with now.
    let listed = devices::get_device(&fresh.db, "desktop").unwrap();
    assert_eq!(listed.key_id.as_deref(), Some(signer.as_str()));
    assert!(ledger::own_keys().unwrap().contains(&new_key));
    assert!(payload.contains(&old_key) && payload.contains("\"from_device\":\"reinstalled\""));
    assert_eq!(fresh.status(&early), STATUS_LOCAL);
    // A backup made right after carries the PC it continues as.
    let saved =
        crate::backup::export_local_backup(&fresh.db, &fresh.assets, &fresh.context, dir).unwrap();
    assert_eq!(saved.source_device_id, "desktop");

    // The laptop took in the sessions played after that backup, checked
    // with the old key, so they come back vouched for.
    let from_laptop = laptop.back_up();
    let preview = fresh.preview(&from_laptop).unwrap();
    assert_eq!((preview.new_sessions, preview.failing), (1, 0));
    fresh.merge(&from_laptop, &[]);
    assert_eq!(fresh.status(&later), STATUS_LOCAL);
    assert!(fresh.adopted(&later));
    let merged_at: Option<String> = fresh
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT merged_at FROM devices WHERE id = 'desktop'",
                [],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(merged_at, None);
    // New play here is recorded as the desktop's.
    fresh.act();
    let again = sessions::create_session(&fresh.db, &game, "desktop").unwrap();
    sessions::end_session(&fresh.db, &again.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    assert_eq!(fresh.status(&again.id), STATUS_LOCAL);
}

#[test]
fn takeover_slices_end_left_play() {
    let desktop = Pc::new("desktop");
    let (client, game) = (desktop.game("Client", None), desktop.game("Hades", None));
    desktop.act();
    games::set_steps_aside(&desktop.db, &client, true).unwrap();
    // Hades still ran when the backup was made, its last event at 16:10.
    let started = DateTime::parse_from_rfc3339("2026-10-02T16:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let running = sessions::create_session_at(&desktop.db, &game, "desktop", started).unwrap();
    desktop
        .db
        .with_transaction(|conn| {
            integrity::append_session_event(
                conn,
                &running.id,
                "heartbeat",
                "2026-10-02T16:10:00.000Z",
                Some(10 * MINUTE),
                &json!({ "runtime_ms": 10 * MINUTE, "active_ms": 10 * MINUTE, "idle_ms": 0 })
                    .to_string(),
            )?;
            conn.execute(
                "UPDATE sessions SET runtime_ms = ?1, active_ms = ?1 WHERE id = ?2",
                params![10 * MINUTE, running.id],
            )?;
            Ok(())
        })
        .unwrap();
    let launcher = desktop.play_at(&client, "2026-10-02T16:00:00Z", 60);
    let during_play = desktop.back_up();

    let fresh = Pc::new("reinstalled");
    fresh.act();
    import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &during_play, true).unwrap();
    // Left running by the PC taken over, Hades counts up to its last event,
    // so the launcher steps aside for ten minutes only.
    let counted: i64 = fresh
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                [&launcher],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(counted, 50 * MINUTE);
}

#[test]
fn takeover_keeps_running_end() {
    let laptop = Pc::new("laptop");
    let desktop = Pc::new("desktop");
    let game = desktop.game("Hades", None);
    desktop.play(&game, 20);
    desktop.act();
    let running = sessions::create_session(&desktop.db, &game, "desktop").unwrap();
    let checkpoint = Checkpoint {
        runtime_ms: 10 * MINUTE,
        active_ms: 10 * MINUTE,
        wall_elapsed_ms: 10 * MINUTE,
        ..Checkpoint::default()
    };
    sessions::record_checkpoint(
        &desktop.db,
        &running.id,
        &checkpoint,
        STATUS_LOCAL,
        Utc::now(),
    )
    .unwrap();
    let during_play = desktop.back_up();
    // The game ran on for another 50 minutes there, and the laptop took in
    // that end before the desktop went away.
    desktop.act();
    sessions::end_session(
        &desktop.db,
        &running.id,
        60 * MINUTE,
        60 * MINUTE,
        0,
        STATUS_LOCAL,
    )
    .unwrap();
    laptop.merge(&desktop.back_up(), &[]);

    let fresh = Pc::new("reinstalled");
    fresh.act();
    import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &during_play, true).unwrap();
    fresh.act();
    let stored = |id: &str| {
        fresh
            .db
            .with_conn(|conn| sessions::stored_session(conn, id).map_err(map_db))
            .unwrap()
    };
    // It stays open, runs nowhere here, so the tracker starting here leaves
    // it alone too, and counts up to its last event.
    assert!(
        sessions::get_active_sessions(&fresh.db, "desktop")
            .unwrap()
            .is_empty()
    );
    assert!(
        sessions::running_on(&fresh.db, "desktop")
            .unwrap()
            .is_empty()
    );
    let open = stored(&running.id);
    assert_eq!(
        (open.ended_at_wall.as_deref(), open.runtime_ms),
        (None, 10 * MINUTE)
    );
    let mut shown = vec![open];
    sessions::show_running_elsewhere(&fresh.db, "desktop", &mut shown).unwrap();
    assert!(shown[0].still_running_on.is_some());
    // Pins of other devices, as their ledgers come along with merges, leave
    // it as it is.
    let first_hash = fresh.events(&running.id)[0].3.clone().unwrap();
    ledger::act_as(Some(&ledger::test_pc("phone")));
    fresh
        .db
        .with_transaction(|conn| {
            ledger::adopt(
                conn,
                &running.id,
                1,
                &first_hash,
                "desktop",
                "merge",
                "backup",
            )
        })
        .unwrap();
    fresh.act();
    assert!(
        sessions::get_active_sessions(&fresh.db, "desktop")
            .unwrap()
            .is_empty()
    );

    // The laptop's copy brings the end it had.
    fresh.merge(&laptop.back_up(), &[]);
    let ended = stored(&running.id);
    assert!(ended.ended_at_wall.is_some());
    assert_eq!(ended.runtime_ms, 60 * MINUTE);
    assert_eq!(fresh.status(&running.id), STATUS_LOCAL);
}

#[test]
fn declined_takeover_keeps_own_pc() {
    // A fresh install declines the takeover in the restore.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Hades", None);
    let played = desktop.play(&game, 20);
    desktop.act();
    let running = sessions::create_session(&desktop.db, &game, "desktop").unwrap();
    let checkpoint = Checkpoint {
        runtime_ms: 10 * MINUTE,
        active_ms: 10 * MINUTE,
        wall_elapsed_ms: 10 * MINUTE,
        ..Checkpoint::default()
    };
    sessions::record_checkpoint(
        &desktop.db,
        &running.id,
        &checkpoint,
        STATUS_LOCAL,
        Utc::now(),
    )
    .unwrap();
    let backup = desktop.back_up();
    desktop.act();
    let desktop_key = ledger::key_id().unwrap();

    let second = Pc::new("second");
    second.act();
    let own_key = ledger::key_id().unwrap();
    let dir = &second.context.app_dir;
    let read = |file: &str| fs::read_to_string(dir.join(file)).ok();
    let id_before = read(crate::constants::DEVICE_ID_FILE);
    let preview = crate::backup::inspect_local_backup(&second.db, &backup).unwrap();
    assert!(preview.continues_as.is_some());
    let summary =
        import_local_backup(&second.db, &second.assets, &second.context, &backup, false).unwrap();
    assert_eq!(summary.continues_as, None);

    second.act();
    assert_eq!(ledger::this_device().unwrap(), "second");
    // Its own new key, as after every restore, and none of the desktop's.
    let new_key = ledger::key_id().unwrap();
    assert_ne!(new_key, own_key);
    assert!(ledger::own_keys().unwrap().contains(&own_key));
    assert!(!ledger::own_keys().unwrap().contains(&desktop_key));
    assert_eq!(read(crate::constants::DEVICE_ID_FILE), id_before);
    let listed = read(crate::constants::DEVICE_KEYS_FILE).unwrap();
    let mut listed: Vec<&str> = listed.lines().collect();
    listed.sort_unstable();
    let mut expected = [own_key.as_str(), new_key.as_str()];
    expected.sort_unstable();
    assert_eq!(listed, expected);
    let took_over: i64 = second
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM ledger_entries WHERE entry_type = 'took_over'",
                [],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(took_over, 0);

    // The desktop's sessions come in as a PC never seen before: checked
    // with its keys and taken in, the running one left open for the
    // desktop to close.
    assert_eq!(second.status(&played), STATUS_LOCAL);
    assert!(second.adopted(&played));
    let kept = second.events(&running.id);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].1, "heartbeat");
    second.act();
    assert!(
        sessions::get_active_sessions(&second.db, "second")
            .unwrap()
            .is_empty()
    );
    let mut shown = sessions::list_all_sessions(&second.db).unwrap();
    sessions::show_running_elsewhere(&second.db, "second", &mut shown).unwrap();
    let open = shown
        .iter()
        .find(|session| session.id == running.id)
        .unwrap();
    assert_eq!(open.still_running_on.as_deref(), Some("desktop"));
    // Only the desktop corrects them.
    let refused = corrections::discard_session(&second.db, &played, "Not me").unwrap_err();
    assert!(refused.to_string().contains("desktop"));
    // It no longer counts as a fresh install, so a later restore asks nothing.
    assert!(!second.db.with_conn(ledger::fresh_install).unwrap());
}

#[test]
fn no_takeover_of_broken_ledger() {
    // A fresh install, and a PC whose ledger is missing or fails its check.
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let fresh = Pc::new("fresh");
    let offered = |backup: &Path| {
        fresh.act();
        crate::backup::inspect_local_backup(&fresh.db, backup)
            .unwrap()
            .continues_as
    };
    let backup = laptop.back_up();
    assert!(offered(&backup).is_some());

    // A ledger that names no key of the laptop.
    let without = laptop.back_up();
    rewrite(&without, |conn| {
        conn.execute("DELETE FROM ledger_entries", []).unwrap();
    });
    assert!(offered(&without).is_none());

    // A changed entry breaks the laptop's ledger.
    rewrite(&backup, |conn| {
        conn.execute(
            "UPDATE ledger_entries SET payload_json = '{}' WHERE sequence = 1",
            [],
        )
        .unwrap();
    });
    assert!(offered(&backup).is_none());
    let summary =
        import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &backup, true).unwrap();
    assert_eq!(summary.continues_as, None);
    fresh.act();
    assert_eq!(ledger::this_device().unwrap(), "fresh");
}

#[test]
fn keyless_pc_counts_through_trusted() {
    let deck = Pc::new("deck");
    let game = deck.game("Celeste", None);
    deck.play(&game, 20);
    let laptop = Pc::new("laptop");
    laptop.merge(&deck.back_up(), &[]);
    let desktop = Pc::new("desktop");
    desktop.merge(&laptop.back_up(), &[]);

    // The desktop knows the deck only through the laptop, without keys.
    let later = deck.play(&game, 10);
    laptop.merge(&deck.back_up(), &[]);
    let tablet = Pc::new("tablet");
    tablet.merge(&deck.back_up(), &[]);
    let through_tablet = desktop.preview(&tablet.back_up()).unwrap();
    assert_eq!(
        (through_tablet.new_sessions, through_tablet.failing),
        (1, 1)
    );
    let through_laptop = desktop.preview(&laptop.back_up()).unwrap();
    assert_eq!(
        (through_laptop.new_sessions, through_laptop.failing),
        (1, 0)
    );
    desktop.merge(&laptop.back_up(), &[]);
    assert!(desktop.adopted(&later));
}

#[test]
fn never_continues_as_phone() {
    // A fresh install restores a phone's backup.
    let phone = Pc::new("phone");
    let game = phone.game("Balatro", None);
    let played = phone.play(&game, 20);
    let fresh = Pc::new("fresh");
    let offered = |backup: &Path| {
        fresh.act();
        crate::backup::inspect_local_backup(&fresh.db, backup)
            .unwrap()
            .continues_as
    };
    assert!(offered(&phone.back_up()).is_some());

    // The same backup, made by Android, which goes on reading under its id.
    phone
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE devices SET platform = 'android' WHERE id = 'phone'",
                [],
            )
            .map_err(map_db)
        })
        .unwrap();
    let backup = phone.back_up();
    assert_eq!(offered(&backup), None);
    let summary =
        import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &backup, true).unwrap();
    assert_eq!(summary.continues_as, None);
    fresh.act();
    assert_eq!(ledger::this_device().unwrap(), "fresh");
    assert_eq!(fresh.status(&played), STATUS_LOCAL);
    assert!(fresh.adopted(&played));
}

#[test]
fn reinstalled_pc_gets_sessions_back() {
    // The other PC confirmed the reinstalled PC's new key first.
    let laptop = Pc::new("laptop");
    let desktop = Pc::new("desktop");
    let game = desktop.game("Hades", None);
    desktop.play(&game, 20);
    let last_backup = desktop.back_up();
    let later = desktop.play(&game, 30);
    laptop.merge(&desktop.back_up(), &[]);

    let fresh = Pc::new("reinstalled");
    fresh.act();
    import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &last_backup, true).unwrap();
    fresh.act();
    let again = sessions::create_session(&fresh.db, &game, "desktop").unwrap();
    sessions::end_session(&fresh.db, &again.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
    // The laptop merges the desktop's new backup first and confirms its
    // new key.
    let from_fresh = fresh.back_up();
    laptop.act();
    apply(
        &laptop.db,
        &laptop.assets,
        &laptop.context,
        &from_fresh,
        &[],
        true,
    )
    .unwrap();

    let from_laptop = laptop.back_up();
    let preview = fresh.preview(&from_laptop).unwrap();
    assert_eq!((preview.new_sessions, preview.own_failing), (1, 0));
    fresh.merge(&from_laptop, &[]);
    assert_eq!(fresh.status(&later), STATUS_LOCAL);
    assert!(fresh.adopted(&later));
}

#[test]
fn game_naming_pc_stays_untracked() {
    // The game names this PC but holds no session of it.
    let laptop = Pc::new("laptop");
    let desktop = Pc::new("desktop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    laptop
        .db
        .with_conn(|conn| {
            conn.execute("UPDATE games SET origin_device_id = 'desktop'", [])
                .map_err(map_db)
        })
        .unwrap();

    desktop.merge(&laptop.back_up(), &[]);
    let origin: Option<String> = desktop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT origin_device_id FROM games WHERE id = ?1",
                [&game],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(origin.as_deref(), Some("laptop"));
}

#[test]
fn history_blocks_takeover() {
    // A PC with history of its own restores another PC's backup.
    let desktop = Pc::new("desktop");
    let game = desktop.game("Hades", None);
    desktop.play(&game, 20);
    let backup = desktop.back_up();

    // One played here, one restored before without any session.
    let played = Pc::new("played");
    let its_game = played.game("Celeste", None);
    played.play(&its_game, 5);
    let restored = Pc::new("restored");
    let own = restored.back_up();
    restored.act();
    import_local_backup(
        &restored.db,
        &restored.assets,
        &restored.context,
        &own,
        true,
    )
    .unwrap();
    for pc in [&played, &restored] {
        pc.act();
        let preview = crate::backup::inspect_local_backup(&pc.db, &backup).unwrap();
        assert_eq!(preview.continues_as, None);
        let summary = import_local_backup(&pc.db, &pc.assets, &pc.context, &backup, true).unwrap();
        assert_eq!(summary.continues_as, None);
        pc.act();
        assert_eq!(ledger::this_device().unwrap(), pc.context.device_id);
    }
}

#[test]
fn pc_name_cleaned_like_rename() {
    // The name comes from a backup, by a merge or a restore.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let long = format!(
        "Lap\u{1b}[31mtop{}",
        "x".repeat(crate::constants::DEVICE_NAME_MAX_CHARS * 4)
    );
    laptop
        .db
        .with_conn(|conn| {
            conn.execute("UPDATE devices SET name = ?1 WHERE id = 'laptop'", [&long])
                .map_err(map_db)
        })
        .unwrap();
    let backup = laptop.back_up();
    let expected = crate::db::repo::devices::clean_name(&long);
    assert!(expected.starts_with("Lap[31mtop"));
    assert_eq!(
        expected.chars().count(),
        crate::constants::DEVICE_NAME_MAX_CHARS
    );

    let preview = desktop.preview(&backup).unwrap();
    assert_eq!(preview.device_name.as_deref(), Some(expected.as_str()));
    desktop.merge(&backup, &[]);
    let name = |pc: &Pc| {
        pc.db
            .with_conn(|conn| {
                conn.query_row("SELECT name FROM devices WHERE id = 'laptop'", [], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(map_db)
            })
            .unwrap()
    };
    assert_eq!(name(&desktop), expected);

    // A restore cleans the names it brings along too.
    let other = Pc::new("other");
    let its_game = other.game("Celeste", None);
    other.play(&its_game, 5);
    other.act();
    import_local_backup(&other.db, &other.assets, &other.context, &backup, true).unwrap();
    assert_eq!(name(&other), expected);
}

impl Pc {
    /// The same game installed through another launcher, linked to `to`.
    fn other_install(&self, title: &str, launcher: &str, to: &str) -> String {
        self.act();
        let game = games::create_game(
            &self.db,
            &CreateGame {
                title: title.into(),
                executable_path: Some(format!("/{launcher}/{title}.exe")),
                install_folder: None,
                launcher_source: Some(launcher.into()),
            },
        )
        .unwrap();
        games::link_game(&self.db, &game.id, Some(to)).unwrap();
        game.id
    }

    fn shown(&self) -> Vec<String> {
        self.act();
        games::list_shown_games(&self.db)
            .unwrap()
            .into_iter()
            .map(|game| game.id)
            .collect()
    }

    fn links(&self) -> HashMap<String, String> {
        self.act();
        games::links(&self.db).unwrap()
    }
}

#[test]
fn looping_or_chained_links_dropped() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let a = laptop.game("Hades", None);
    let b = laptop.game("Celeste", None);
    let c = laptop.game("Balatro", None);
    let itself = laptop.game("Outer Wilds", None);
    for game in [&a, &b, &c, &itself] {
        laptop.play(game, 10);
    }
    laptop
        .db
        .with_conn(|conn| {
            for (game, to) in [(&a, &b), (&b, &a), (&c, &a), (&itself, &itself)] {
                conn.execute(
                    "INSERT INTO game_links (game_id, linked_game_id) VALUES (?1, ?2)",
                    [game, to],
                )?;
            }
            Ok(())
        })
        .unwrap();

    desktop.merge(&laptop.back_up(), &[]);
    let links = desktop.links();
    assert!(links.is_empty(), "{links:?}");
    assert_eq!(desktop.shown().len(), 4);
}

#[test]
fn linked_installs_stay_one_game() {
    // Two installs of a game were linked on the other PC.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Cyberpunk 2077", Some("1091500"));
    let steam_copy = laptop.game("Cyberpunk 2077", Some("1091500"));
    let gog_copy = laptop.other_install("Cyberpunk 2077", "gog", &steam_copy);
    laptop.play(&steam_copy, 30);
    laptop.play(&gog_copy, 45);
    let backup = laptop.back_up();

    let preview = desktop.preview(&backup).unwrap();
    let gog = preview
        .games
        .iter()
        .find(|game| game.game_id == gog_copy)
        .unwrap();
    assert_eq!(gog.counts_as.as_deref(), Some(steam_copy.as_str()));
    assert_eq!(gog.counts_as_title.as_deref(), Some("Cyberpunk 2077"));
    assert_eq!(gog.suggested_game_id, None);

    // A choice for the GOG copy is left aside, it follows the Steam copy.
    let summary = desktop.merge(
        &backup,
        &[link(&steam_copy, Some(&ours)), link(&gog_copy, None)],
    );
    assert_eq!(summary.games_linked, 2);
    assert_eq!(desktop.shown(), std::slice::from_ref(&ours));
    let links = desktop.links();
    assert_eq!(links[&steam_copy], ours);
    assert_eq!(links[&gog_copy], ours);
}

#[test]
fn linked_install_moves_along_later() {
    // Its PC's game stays apart in the merge and is linked here later.
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let ours = desktop.game("Cyberpunk 2077", None);
    let steam_copy = laptop.game("Cyberpunk 2077", Some("1091500"));
    let gog_copy = laptop.other_install("Cyberpunk 2077", "gog", &steam_copy);
    laptop.play(&steam_copy, 30);
    laptop.play(&gog_copy, 45);

    desktop.merge(&laptop.back_up(), &[]);
    // The laptop's game stays apart, its two copies still one game.
    assert_eq!(desktop.shown().len(), 2);
    assert_eq!(desktop.links()[&gog_copy], steam_copy);

    desktop.act();
    games::link_game(&desktop.db, &steam_copy, Some(&ours)).unwrap();
    assert_eq!(desktop.shown(), std::slice::from_ref(&ours));
    assert!(desktop.links().values().all(|target| *target == ours));
}

#[test]
fn own_restore_keeps_linked_installs() {
    let desktop = Pc::new("desktop");
    let steam_copy = desktop.game("Cyberpunk 2077", Some("1091500"));
    let gog_copy = desktop.other_install("Cyberpunk 2077", "gog", &steam_copy);
    let backup = desktop.back_up();
    desktop.act();
    games::link_game(&desktop.db, &gog_copy, None).unwrap();

    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        true,
    )
    .unwrap();
    assert_eq!(desktop.links()[&gog_copy], steam_copy);
    assert_eq!(desktop.shown(), [steam_copy]);
}

const DRIFT: &str = "com.example.drift";

/// The sessions the stats count by the game each counts as, and the games
/// the journal's week of 2026-10-05 lists, as seen on `pc`.
fn counted(pc: &Pc) -> (BTreeMap<String, usize>, Vec<String>) {
    use crate::playtime::{journal, summaries};
    use chrono::NaiveDate;
    use chrono_tz::Europe::Berlin;
    pc.act();
    let live = LiveSessions::default();
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-09T12:00:00Z")
        .unwrap()
        .timestamp_millis();
    let today = NaiveDate::from_ymd_opt(2026, 10, 9).unwrap();
    let year = summaries::all_time_play(&pc.db, &live, &Berlin, today, now).unwrap();
    let monday = NaiveDate::from_ymd_opt(2026, 10, 5).unwrap();
    let week = journal::journal_week(&pc.db, &live, &Berlin, monday, now).unwrap();
    let listed = week.split.into_iter().map(|part| part.game_id);
    (year.sessions_by_game, listed.collect())
}

/// Makes `game` of `pc` read as added at `at` on that device's clock.
fn added_at(pc: &Pc, game: &str, at: &str) {
    pc.db
        .with_conn(|conn| {
            conn.execute("UPDATE games SET created_at = ?2 WHERE id = ?1", [game, at])?;
            Ok(())
        })
        .unwrap();
}

/// Two phones, each with the app `DRIFT` and a session of it that week, the
/// old phone's game added first.
fn two_phones() -> (Pc, String, Pc, String) {
    let old = Pc::phone("old-phone");
    let theirs = old.pick(DRIFT);
    added_at(&old, &theirs, "2026-10-01 09:00:00");
    old.play_at(&theirs, "2026-10-05T18:00:00Z", 30);
    let new = Pc::phone("new-phone");
    let ours = new.pick(DRIFT);
    added_at(&new, &ours, "2026-10-02 09:00:00");
    new.play_at(&ours, "2026-10-06T18:00:00Z", 20);
    (old, theirs, new, ours)
}

#[test]
fn app_games_count_as_one() {
    // Two phones each picked the same app as a game.
    let (old, theirs, new, ours) = two_phones();
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);

    let backup = new.back_up();
    let preview = desktop.preview(&backup).unwrap();
    let coming = preview.games.iter().find(|game| game.game_id == ours);
    let coming = coming.unwrap();
    assert_eq!(coming.counts_as.as_deref(), Some(theirs.as_str()));
    assert_eq!(coming.counts_as_title.as_deref(), Some("Neon Drift"));
    assert!(coming.same_app);
    assert_eq!(coming.suggested_game_id, None);
    desktop.merge(&backup, &[]);
    assert_eq!(desktop.links(), HashMap::from([(ours, theirs.clone())]));
    assert_eq!(desktop.shown(), std::slice::from_ref(&theirs));
    let (sessions, week) = counted(&desktop);
    assert_eq!(sessions, BTreeMap::from([(theirs.clone(), 2)]));
    assert_eq!(week, [theirs]);
}

#[test]
fn first_added_game_shows_app() {
    // The two phones' backups come in either order.
    let (old, theirs, new, ours) = two_phones();
    for (name, backups) in [
        ("desktop", [new.back_up(), old.back_up()]),
        ("laptop", [old.back_up(), new.back_up()]),
    ] {
        let pc = Pc::new(name);
        for backup in backups {
            pc.act();
            apply_by_itself(&pc.db, &pc.assets, &pc.context, &backup, None)
                .unwrap()
                .unwrap();
        }
        assert_eq!(
            pc.links(),
            HashMap::from([(ours.clone(), theirs.clone())]),
            "{name}"
        );
        assert_eq!(pc.shown(), std::slice::from_ref(&theirs));
        let (sessions, week) = counted(&pc);
        assert_eq!(sessions, BTreeMap::from([(theirs.clone(), 2)]));
        assert_eq!(week, std::slice::from_ref(&theirs));
    }
}

#[test]
fn carried_app_keeps_own_values() {
    let (old, theirs, new, ours) = two_phones();
    // A third phone's game of the app, a heart on it there.
    let third = Pc::phone("third-phone");
    let hearted = third.pick(DRIFT);
    added_at(&third, &hearted, "2026-10-03 09:00:00");
    third.play_at(&hearted, "2026-10-07T18:00:00Z", 10);
    favorite(&third, &hearted, true);
    let desktop = Pc::new("desktop");
    desktop.merge(&new.back_up(), &[]);
    desktop.merge(&third.back_up(), &[]);
    assert!(choices_of(&desktop, &ours).2);
    // The game added first comes and shows the app from now on.
    desktop.merge(&old.back_up(), &[]);
    assert_eq!(desktop.shown(), std::slice::from_ref(&theirs));
    assert!(choices_of(&desktop, &theirs).2);
    // The heart was the third phone's game's, which goes its own way.
    desktop.act();
    games::link_game(&desktop.db, &hearted, None).unwrap();
    assert!(!choices_of(&desktop, &theirs).2);
    assert!(choices_of(&desktop, &hearted).2);
}

#[test]
fn one_backup_app_games_agree() {
    // Two phones' games of one app come in one backup, kept apart there.
    let (old, theirs, new, ours) = two_phones();
    // A PC that keeps them apart, as the player unlinked them there.
    let tower = Pc::new("tower");
    tower.merge(&old.back_up(), &[]);
    tower.merge(&new.back_up(), &[]);
    tower.act();
    crate::library::link_game(&tower.db, &ours, None).unwrap();
    let backup = tower.back_up();

    // Every PC that takes both in at once picks the same game to show.
    let mut seen = Vec::new();
    for name in ["desktop", "laptop"] {
        let pc = Pc::new(name);
        pc.merge(&backup, &[]);
        let links = pc.links();
        assert_eq!(links.len(), 1);
        let (game, target) = links.into_iter().next().unwrap();
        assert!([&theirs, &ours].contains(&&game) && [&theirs, &ours].contains(&&target));
        assert_eq!(pc.shown(), std::slice::from_ref(&target));
        seen.push(target);
    }
    assert_eq!(seen[0], seen[1]);
}

#[test]
fn phone_linked_games_move_together() {
    // Games one phone linked follow the app to the game added first.
    let tablet = Pc::phone("tablet");
    let first = tablet.pick(DRIFT);
    added_at(&tablet, &first, "2026-10-01 09:00:00");
    tablet.play(&first, 10);
    let old = Pc::phone("old-phone");
    let theirs = old.pick(DRIFT);
    added_at(&old, &theirs, "2026-10-02 09:00:00");
    old.play(&theirs, 30);
    // The new phone counts the old phone's game as the one it picked.
    let new = Pc::phone("new-phone");
    new.merge(&old.back_up(), &[]);
    let ours = new.pick(DRIFT);
    added_at(&new, &ours, "2026-10-03 09:00:00");
    new.play(&ours, 20);
    assert_eq!(new.links(), HashMap::from([(theirs.clone(), ours.clone())]));

    // In either order, the tablet's game, added first, shows the app.
    for (name, backups) in [
        ("desktop", [tablet.back_up(), new.back_up()]),
        ("laptop", [new.back_up(), tablet.back_up()]),
    ] {
        let pc = Pc::new(name);
        for backup in &backups {
            pc.merge(backup, &[]);
        }
        let links = pc.links();
        assert_eq!(
            links,
            HashMap::from([
                (ours.clone(), first.clone()),
                (theirs.clone(), first.clone())
            ]),
            "{name}"
        );
        assert!(links.values().all(|target| !links.contains_key(target)));
        assert_eq!(pc.shown(), std::slice::from_ref(&first));
    }
}

#[test]
fn unlinked_game_stays_apart() {
    // Also when the app moves to a game another phone added earlier.
    let (old, theirs, new, ours) = two_phones();
    let tablet = Pc::phone("tablet");
    let first = tablet.pick(DRIFT);
    added_at(&tablet, &first, "2026-09-30 09:00:00");
    tablet.play(&first, 10);
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&new.back_up(), &[]);
    assert_eq!(
        desktop.links(),
        HashMap::from([(ours.clone(), theirs.clone())])
    );
    desktop.act();
    crate::library::link_game(&desktop.db, &ours, None).unwrap();
    // How the player shows the app here.
    let renamed = crate::db::models::UpdateGame {
        title: Some("Drift".into()),
        executable_path: None,
        install_folder: None,
        launcher_source: None,
        is_hidden: None,
    };
    games::update_game(&desktop.db, &theirs, &renamed).unwrap();
    games::set_favorite(&desktop.db, &theirs, true).unwrap();
    let cover = give_cover(&desktop, &theirs);
    crate::assets::set_preferred_game_asset(&desktop.db, &theirs, &cover).unwrap();

    desktop.merge(&tablet.back_up(), &[]);
    assert_eq!(
        desktop.links(),
        HashMap::from([(theirs.clone(), first.clone())])
    );
    // The game that shows the app now shows it as the player did.
    desktop.act();
    let shown_now = games::get_game(&desktop.db, &first).unwrap();
    assert_eq!(shown_now.title, "Drift");
    let metadata: crate::db::models::GameMetadata =
        serde_json::from_str(&shown_now.metadata_json).unwrap();
    assert!(metadata.favorite);
    assert_eq!(metadata.preferred_cover_asset_id.as_deref(), Some(&*cover));
    // Its cover lies in its own folder, where a restore and a merge of the
    // next backup look for it.
    let moved = crate::db::repo::game_assets::get_asset(&desktop.db, &cover).unwrap();
    let cached = desktop.assets.cache_dir().join(&first).join("cover.jpg");
    assert_eq!(
        moved.cache_path,
        Some(cached.to_string_lossy().into_owned())
    );
    assert_eq!(
        fs::read_to_string(&cached).unwrap(),
        format!("cover of {theirs}")
    );
    let backup = desktop.back_up();
    assert!(
        backup
            .join(ASSET_CACHE_DIR)
            .join(&first)
            .join("cover.jpg")
            .is_file()
    );
    let mut shown = desktop.shown();
    shown.sort();
    let mut expected = vec![first, ours];
    expected.sort();
    assert_eq!(shown, expected);
}

#[test]
fn old_links_move_to_first() {
    // The first is the phone game the app was added as first.
    let (old, theirs, new, ours) = two_phones();
    let desktop = Pc::new("desktop");
    desktop.merge(&old.back_up(), &[]);
    desktop.merge(&new.back_up(), &[]);
    // Linked the other way round, as an earlier build or a restore left it.
    desktop
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM game_links", [])?;
            conn.execute(
                "INSERT INTO game_links (game_id, linked_game_id) VALUES (?1, ?2)",
                [&theirs, &ours],
            )?;
            Ok(())
        })
        .unwrap();
    let tablet = Pc::phone("tablet");
    let last = tablet.pick(DRIFT);
    added_at(&tablet, &last, "2026-10-09 09:00:00");
    tablet.play(&last, 10);

    desktop.merge(&tablet.back_up(), &[]);
    let links = desktop.links();
    assert_eq!(
        links,
        HashMap::from([(ours, theirs.clone()), (last, theirs.clone())])
    );
    assert_eq!(desktop.shown(), [theirs]);
}

#[test]
fn pc_games_link_as_before() {
    let desktop = Pc::new("desktop");
    let celeste = desktop.game("Celeste", Some("504230"));
    let laptop = Pc::new("laptop");
    let laptop_celeste = laptop.game("Celeste", Some("504230"));
    laptop.play(&laptop_celeste, 30);
    let laptop_hades = laptop.game("Hades", Some("1145360"));
    laptop.play(&laptop_hades, 40);
    let tower = Pc::new("tower");
    let tower_hades = tower.game("Hades", Some("1145360"));
    tower.play(&tower_hades, 50);

    for backup in [laptop.back_up(), tower.back_up()] {
        desktop.act();
        apply_by_itself(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &backup,
            None,
        )
        .unwrap()
        .unwrap();
    }
    // The same launcher id links to a game of this PC only, so the Hades of
    // the two other PCs stay apart.
    assert_eq!(desktop.links(), HashMap::from([(laptop_celeste, celeste)]));
    assert_eq!(desktop.shown().len(), 3);
}

/// A desktop with Hades played, and a laptop that merged it and linked the
/// desktop's Hades to its own, which it played too: the desktop's game, the
/// laptop's game.
fn linked_on_the_laptop() -> (Pc, Pc, String, String) {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let theirs = desktop.game("Hades", None);
    desktop.play(&theirs, 30);
    let ours = laptop.game("Hades", None);
    laptop.play(&ours, 20);
    laptop.merge(&desktop.back_up(), &[]);
    laptop.act();
    games::link_game(&laptop.db, &theirs, Some(&ours)).unwrap();
    (desktop, laptop, theirs, ours)
}

/// Whether `pc` shows `one` and `other` as one game.
fn one_game(pc: &Pc, one: &str, other: &str) -> bool {
    let links = pc.links();
    let shown = |id: &str| links.get(id).cloned().unwrap_or_else(|| id.to_owned());
    shown(one) == shown(other)
}

#[test]
fn link_reaches_third_pc() {
    // The third PC takes the other two's backups in either order.
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    let (desktop_backup, laptop_backup) = (desktop.back_up(), laptop.back_up());
    let first = Pc::new("tablet");
    first.merge(&desktop_backup, &[]);
    first.merge(&laptop_backup, &[]);
    assert!(one_game(&first, &theirs, &ours));
    let other_way = Pc::new("tower");
    other_way.merge(&laptop_backup, &[]);
    other_way.merge(&desktop_backup, &[]);
    assert!(one_game(&other_way, &theirs, &ours));
    assert_eq!(first.links(), other_way.links());
}

#[test]
fn removed_link_stays_removed() {
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    let tablet = Pc::new("tablet");
    tablet.merge(&desktop.back_up(), &[]);
    tablet.merge(&laptop.back_up(), &[]);
    tablet.act();
    games::link_game(&tablet.db, &theirs, None).unwrap();
    laptop.play(&ours, 10);
    tablet.merge(&laptop.back_up(), &[]);
    assert!(!one_game(&tablet, &theirs, &ours));
}

#[test]
fn link_removal_travels_and_relinks() {
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    let tablet = Pc::new("tablet");
    tablet.merge(&desktop.back_up(), &[]);
    tablet.merge(&laptop.back_up(), &[]);
    assert!(one_game(&tablet, &theirs, &ours));

    laptop.act();
    games::link_game(&laptop.db, &theirs, None).unwrap();
    tablet.merge(&laptop.back_up(), &[]);
    assert!(!one_game(&tablet, &theirs, &ours));
    // A PC that gets the laptop's earlier backup only now keeps them apart.
    let tower = Pc::new("tower");
    tower.merge(&desktop.back_up(), &[]);
    tower.merge(&tablet.back_up(), &[]);
    assert!(!one_game(&tower, &theirs, &ours));

    laptop.act();
    games::link_game(&laptop.db, &theirs, Some(&ours)).unwrap();
    tablet.merge(&laptop.back_up(), &[]);
    assert!(one_game(&tablet, &theirs, &ours));
}

#[test]
fn foreign_link_points_here() {
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    desktop.merge(&laptop.back_up(), &[]);
    // The laptop's game counts as the desktop's own here.
    assert_eq!(
        desktop.links(),
        HashMap::from([(ours.clone(), theirs.clone())])
    );
    // Removed here, it stays removed though the laptop still links them.
    desktop.act();
    games::link_game(&desktop.db, &ours, None).unwrap();
    laptop.play(&ours, 5);
    desktop.merge(&laptop.back_up(), &[]);
    assert!(desktop.links().is_empty());
    // And the removal reaches the laptop.
    laptop.merge(&desktop.back_up(), &[]);
    assert!(!one_game(&laptop, &theirs, &ours));
}

/// The title, hidden flag and favorite `pc` shows for `game`.
fn choices_of(pc: &Pc, game: &str) -> (String, bool, bool) {
    let game = games::get_game(&pc.db, game).unwrap();
    let metadata: crate::db::models::GameMetadata =
        serde_json::from_str(&game.metadata_json).unwrap_or_default();
    (game.title, game.is_hidden, metadata.favorite)
}

fn rename_game(pc: &Pc, game: &str, title: &str) {
    pc.act();
    let input = crate::db::models::UpdateGame {
        title: Some(title.into()),
        executable_path: None,
        install_folder: None,
        launcher_source: None,
        is_hidden: None,
    };
    games::update_game(&pc.db, game, &input).unwrap();
}

fn hide_game(pc: &Pc, game: &str) {
    pc.act();
    let input = crate::db::models::UpdateGame {
        title: None,
        executable_path: None,
        install_folder: None,
        launcher_source: None,
        is_hidden: Some(true),
    };
    games::update_game(&pc.db, game, &input).unwrap();
}

fn favorite(pc: &Pc, game: &str, on: bool) {
    pc.act();
    games::set_favorite(&pc.db, game, on).unwrap();
}

#[test]
fn choices_travel_in_any_order() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    let celeste = laptop.game("Celeste", None);
    laptop.play(&hades, 20);
    laptop.play(&celeste, 20);
    desktop.merge(&laptop.back_up(), &[]);
    // A week later: a heart on the desktop, then on the laptop a new name,
    // a hidden game and a heart set and taken back.
    favorite(&desktop, &hades, true);
    rename_game(&laptop, &hades, "Hades (2018)");
    hide_game(&laptop, &celeste);
    favorite(&laptop, &hades, true);
    favorite(&laptop, &hades, false);
    let (desktop_backup, laptop_backup) = (desktop.back_up(), laptop.back_up());

    let expected = [
        ("Hades (2018)".to_owned(), false, false),
        ("Celeste".to_owned(), true, false),
    ];
    let first = Pc::new("tablet");
    first.merge(&desktop_backup, &[]);
    first.merge(&laptop_backup, &[]);
    let other_way = Pc::new("tower");
    other_way.merge(&laptop_backup, &[]);
    other_way.merge(&desktop_backup, &[]);
    desktop.merge(&laptop_backup, &[]);
    laptop.merge(&desktop_backup, &[]);
    for pc in [&first, &other_way, &desktop, &laptop] {
        assert_eq!([choices_of(pc, &hades), choices_of(pc, &celeste)], expected);
    }
}

#[test]
fn equal_clocks_take_larger_value() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    desktop.merge(&laptop.back_up(), &[]);
    // Two devices that came to the same number of the clock.
    let clock = crate::db::repo::clock::of_wall_ms(Utc::now().timestamp_millis());
    for (pc, on, title) in [(&desktop, "1", "Alpha"), (&laptop, "0", "Beta")] {
        pc.db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO game_choices (game_id, choice, value, clock) VALUES
                         (?1, 'favorite', ?2, ?4), (?1, 'title', ?3, ?4)",
                    params![hades, on, title, clock],
                )?;
                Ok(())
            })
            .unwrap();
    }
    let (desktop_backup, laptop_backup) = (desktop.back_up(), laptop.back_up());
    desktop.merge(&laptop_backup, &[]);
    laptop.merge(&desktop_backup, &[]);
    for pc in [&desktop, &laptop] {
        assert_eq!(choices_of(pc, &hades), ("Beta".to_owned(), false, true));
    }
}

#[test]
fn old_backup_brings_no_flags() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    desktop.merge(&laptop.back_up(), &[]);
    // The desktop took its heart back after the update.
    favorite(&desktop, &hades, true);
    favorite(&desktop, &hades, false);
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 20);
    // A backup the laptop made with 0.8, whose rows held a heart for both
    // and Tunic hidden, which it took back before it updated.
    let backup = laptop.back_up();
    rewrite_as(
        &backup,
        |conn| {
            conn.execute_batch(&format!(
                r#"DROP TABLE game_choices;
                   DELETE FROM _migrations WHERE name = '0028_game_choices';
                   UPDATE games SET metadata_json = '{{"favorite":true}}'
                       WHERE id IN ('{hades}', '{tunic}');
                   UPDATE games SET is_hidden = 1 WHERE id = '{tunic}';"#
            ))
            .unwrap();
        },
        |manifest| {
            manifest.backup_version = 8;
            manifest
                .schema_migrations
                .retain(|name| name != "0028_game_choices");
        },
    );
    desktop.merge(&backup, &[]);
    // Hades keeps the choice made since, Tunic comes as the backup shows it.
    assert_eq!(
        choices_of(&desktop, &hades),
        ("Hades".to_owned(), false, false)
    );
    assert_eq!(
        choices_of(&desktop, &tunic),
        ("Tunic".to_owned(), true, true)
    );
    // And none of its flags goes back to the laptop as a choice.
    laptop.merge(&desktop.back_up(), &[]);
    assert_eq!(
        choices_of(&laptop, &tunic),
        ("Tunic".to_owned(), false, false)
    );
}

#[test]
fn broken_choices_stay_out() {
    use crate::db::repo::clock;
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let backup = laptop.back_up();
    // Registers no Vaultime writes for another device: an own value, a
    // clock of none, a title or a cleared flag from before.
    rewrite_as(
        &backup,
        |conn| {
            conn.execute(
                "INSERT INTO game_choices (game_id, choice, value, clock) VALUES
                     (?1, 'favorite', '1', ?2), (?1, 'hidden', '1', 0),
                     (?1, 'title', 'Old name', -1), (?1, 'steps_aside', '0', -1)",
                params![hades, i64::MIN],
            )
            .unwrap();
        },
        |_| {},
    );
    desktop.merge(&backup, &[]);
    assert_eq!(
        choices_of(&desktop, &hades),
        ("Hades".to_owned(), false, false)
    );
    let held: i64 = desktop
        .db
        .with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM game_choices", [], |row| row.get(0))
                .map_err(map_db)
        })
        .unwrap();
    assert_eq!(held, 0);
    // A title of white space only, which an edit here refuses.
    let backup = laptop.back_up();
    rewrite(&backup, |conn| {
        conn.execute(
            "INSERT INTO game_choices (game_id, choice, value, clock)
             VALUES (?1, 'title', ?2, ?3)",
            params![hades, "\u{3000}\t", clock::of_wall_ms(1)],
        )
        .unwrap();
    });
    desktop.merge(&backup, &[]);
    assert_eq!(
        choices_of(&desktop, &hades),
        ("Hades".to_owned(), false, false)
    );
}

#[test]
fn old_restore_brings_no_flags() {
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    // A backup the laptop made with 0.8, whose row held Hades hidden.
    let backup = laptop.back_up();
    rewrite_as(
        &backup,
        |conn| {
            conn.execute_batch(&format!(
                "DROP TABLE game_choices;
                 DELETE FROM _migrations WHERE name = '0028_game_choices';
                 UPDATE games SET is_hidden = 1 WHERE id = '{hades}';"
            ))
            .unwrap();
        },
        |manifest| {
            manifest.backup_version = 8;
            manifest
                .schema_migrations
                .retain(|name| name != "0028_game_choices");
        },
    );
    let desktop = Pc::new("desktop");
    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    )
    .unwrap();
    // It shows as the backup shows it, and the flag, which the laptop may
    // have cleared since, travels no further.
    assert!(choices_of(&desktop, &hades).1);
    let held = desktop
        .db
        .with_conn(|conn| {
            crate::db::repo::choices::register(
                conn,
                &hades,
                crate::db::repo::choices::Choice::Hidden,
            )
        })
        .unwrap();
    assert_eq!(held, None);
}

#[test]
fn linked_games_share_choices() {
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    desktop.merge(&laptop.back_up(), &[]);
    // Each shows its own game, the other one linked to it.
    assert_eq!(desktop.links()[&ours], theirs);
    favorite(&desktop, &theirs, true);
    laptop.merge(&desktop.back_up(), &[]);
    assert_eq!(
        choices_of(&laptop, &ours),
        ("Hades".to_owned(), false, true)
    );
    rename_game(&laptop, &ours, "Hades II");
    desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(
        choices_of(&desktop, &theirs),
        ("Hades II".to_owned(), false, true)
    );
    // The laptop's game shows its own name in the list of what counts.
    assert_eq!(choices_of(&desktop, &ours).0, "Hades II");
    assert_eq!(choices_of(&laptop, &theirs).0, "Hades");
}

#[test]
fn stand_in_row_keeps_choices() {
    let laptop = Pc::new("laptop-stand-in-choices");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let desktop = Pc::new("desktop-stand-in-choices");
    desktop.merge(&backup_without(&laptop, &tunic), &[]);
    favorite(&desktop, &tunic, true);
    hide_game(&laptop, &tunic);
    desktop.merge(&laptop.back_up(), &[]);
    let game = games::get_game(&desktop.db, &tunic).unwrap();
    assert!(!games::is_stand_in(&game));
    assert_eq!(
        choices_of(&desktop, &tunic),
        ("Tunic".to_owned(), true, true)
    );
}

#[test]
fn install_rename_spares_real_game() {
    let desktop = Pc::new("desktop-stand-in-title");
    let hades = own_stand_in(&desktop);
    // An install here counted as the stand-in and named on its own.
    let install = desktop.game("Hades", None);
    desktop.act();
    games::link_game(&desktop.db, &install, Some(&hades)).unwrap();
    rename_game(&desktop, &install, "Hades, demo");
    // A backup that holds the real row comes in.
    let laptop = Pc::new("laptop-stand-in-title");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let backup = laptop.back_up();
    claim_game(&backup, &hades);
    desktop.merge(&backup, &[]);
    assert!(!games::is_stand_in(
        &games::get_game(&desktop.db, &hades).unwrap()
    ));
    assert_eq!(choices_of(&desktop, &hades).0, "Hades");
    assert_eq!(choices_of(&desktop, &install).0, "Hades, demo");
}

/// Takes the row of `game` from the library of `pc`, which gets a stand-in
/// for it, as at the start after a restore that lost it.
fn lose_row(pc: &Pc, game: &str) {
    pc.act();
    pc.db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF; DELETE FROM games WHERE id = '{game}'; PRAGMA foreign_keys=ON;"
            ))
            .map_err(map_db)
        })
        .unwrap();
    crate::db::dangling::fill(&pc.db).unwrap();
}

#[test]
fn stand_in_takes_linked_rename() {
    // The desktop lost the row of its own game, which the laptop linked to
    // its copy before its player renamed the pair.
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    lose_row(&desktop, &theirs);
    rename_game(&laptop, &ours, "Hades II");
    desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(choices_of(&desktop, &theirs).0, "Hades II");
    laptop.merge(&desktop.back_up(), &[]);
    assert_eq!(choices_of(&laptop, &ours).0, "Hades II");
}

#[test]
fn later_rename_beats_kept_title() {
    use crate::db::repo::clock;
    let desktop = Pc::new("desktop-later-rename");
    let hades = own_stand_in(&desktop);
    let install = desktop.game("Hades", None);
    games::link_game(&desktop.db, &install, Some(&hades)).unwrap();
    rename_game(&desktop, &install, "Hades, demo");
    // The laptop, which holds the real row, renames the game after the
    // backup that comes in here and before that merge.
    let renamed = desktop.db.with_conn(clock::next).unwrap();
    let laptop = Pc::new("laptop-later-rename");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let before = laptop.back_up();
    claim_game(&before, &hades);
    desktop.merge(&before, &[]);
    assert_eq!(choices_of(&desktop, &hades).0, "Hades");

    laptop.play(&tunic, 15);
    let after = laptop.back_up();
    claim_game(&after, &hades);
    rewrite(&after, |conn| {
        conn.execute(
            "INSERT INTO game_choices (game_id, choice, value, clock)
             VALUES (?1, 'title', 'Hades II', ?2)",
            params![hades, renamed],
        )
        .unwrap();
    });
    desktop.merge(&after, &[]);
    assert_eq!(choices_of(&desktop, &hades).0, "Hades II");
    assert_eq!(choices_of(&desktop, &install).0, "Hades, demo");
}

#[test]
fn restore_chooses_no_title() {
    use crate::db::repo::choices::{self, Choice};
    // The laptop's game shows the name the desktop's player gave their copy,
    // and the desktop restores a backup of the laptop without its row.
    let desktop = Pc::new("desktop-restores-title");
    let laptop = Pc::new("laptop-restores-title");
    let theirs = laptop.game("Hades", None);
    laptop.play(&theirs, 20);
    desktop.merge(&laptop.back_up(), &[]);
    let ours = desktop.game("Hades", None);
    desktop.play(&ours, 30);
    rename_game(&desktop, &ours, "Hades II");
    laptop.merge(&desktop.back_up(), &[]);
    laptop.act();
    games::link_game(&laptop.db, &ours, Some(&theirs)).unwrap();
    assert_eq!(choices_of(&laptop, &theirs).0, "Hades II");
    let backup = backup_without(&laptop, &theirs);

    desktop.act();
    import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    )
    .unwrap();
    let held = desktop
        .db
        .with_conn(|conn| choices::register(conn, &theirs, Choice::Title))
        .unwrap();
    assert_eq!(held, None);
    assert_eq!(choices_of(&desktop, &theirs).0, "Hades");
}

#[test]
fn restore_takes_backup_choices() {
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    laptop.play(&hades, 20);
    let spare = Pc::new("spare");
    spare.merge(&laptop.back_up(), &[]);
    hide_game(&spare, &hades);
    favorite(&laptop, &hades, true);
    rename_game(&laptop, &hades, "Hades (2018)");
    spare.act();
    import_local_backup(
        &spare.db,
        &spare.assets,
        &spare.context,
        &laptop.back_up(),
        false,
    )
    .unwrap();
    // The restore takes the backup's choices in place of those here.
    assert_eq!(
        choices_of(&spare, &hades),
        ("Hades (2018)".to_owned(), false, true)
    );
    // Its registers come with it, so a later change elsewhere is newer.
    let held = |pc: &Pc| {
        pc.db
            .with_conn(|conn| {
                crate::db::repo::choices::register(
                    conn,
                    &hades,
                    crate::db::repo::choices::Choice::Favorite,
                )
            })
            .unwrap()
    };
    assert_eq!(held(&spare), held(&laptop));
}

#[test]
fn merged_switch_counts_play() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let client = laptop.game("Client", None);
    let duel = laptop.game("Duel", None);
    let session = laptop.play_at(&client, "2026-09-28T16:00:00Z", 180);
    laptop.play_at(&duel, "2026-09-28T16:30:00Z", 150);
    desktop.merge(&laptop.back_up(), &[]);
    let counted = |pc: &Pc| -> i64 {
        pc.db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                    [&session],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap()
    };
    assert_eq!(counted(&desktop), 180 * MINUTE);
    laptop.act();
    crate::library::set_steps_aside(&laptop.db, &client, true).unwrap();
    desktop.merge(&laptop.back_up(), &[]);
    assert_eq!(counted(&desktop), 30 * MINUTE);
    assert_eq!(counted(&desktop), counted(&laptop));
}

#[test]
fn game_comes_with_own_values() {
    let (desktop, laptop, theirs, ours) = linked_on_the_laptop();
    desktop.merge(&laptop.back_up(), &[]);
    favorite(&laptop, &ours, true);
    desktop.merge(&laptop.back_up(), &[]);
    // The desktop's game shows the heart of the laptop's linked to it.
    assert!(choices_of(&desktop, &theirs).2);
    let tablet = Pc::new("tablet");
    tablet.merge(&desktop.back_up(), &[]);
    tablet.act();
    if tablet.links().contains_key(&ours) {
        games::link_game(&tablet.db, &ours, None).unwrap();
    }
    // On its own it shows its own, as on the desktop once unlinked.
    assert!(!choices_of(&tablet, &theirs).2);
    desktop.act();
    games::link_game(&desktop.db, &ours, None).unwrap();
    assert!(!choices_of(&desktop, &theirs).2);
}

#[test]
fn stand_in_shows_game_choices() {
    let pc = Pc::new("desktop");
    let hades = pc.game("Hades", None);
    pc.play(&hades, 10);
    hide_game(&pc, &hades);
    pc.db
        .with_conn(|conn| {
            conn.execute_batch(&format!(
                "PRAGMA foreign_keys=OFF; DELETE FROM games WHERE id = '{hades}'; PRAGMA foreign_keys=ON;"
            ))
            .map_err(map_db)
        })
        .unwrap();
    crate::db::dangling::fill(&pc.db).unwrap();
    let stand_in = games::get_game(&pc.db, &hades).unwrap();
    assert!(games::is_stand_in(&stand_in));
    assert!(stand_in.is_hidden);
}

#[test]
fn preview_marks_hidden_games() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    // Hidden on the desktop, which the laptop's game of its title would name.
    let mine = desktop.game("Tunic", None);
    hide_game(&desktop, &mine);
    let [hades, celeste, tunic, dredge] =
        ["Hades", "Celeste", "Tunic", "Dredge"].map(|title| laptop.game(title, None));
    for game in [&hades, &celeste, &tunic, &dredge] {
        laptop.play(game, 20);
    }
    hide_game(&laptop, &hades);
    // A demo of a game hidden there that brings no play, so the merge does
    // not follow its link.
    let (farer, demo) = (laptop.game("Spiritfarer", None), laptop.game("Demo", None));
    laptop.play(&demo, 20);
    laptop.act();
    games::link_game(&laptop.db, &demo, Some(&farer)).unwrap();
    hide_game(&laptop, &farer);
    // Hidden on the desktop as part of a game that never came, so it waits.
    let clock = crate::db::repo::clock::of_wall_ms(Utc::now().timestamp_millis());
    desktop
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO game_choices (game_id, choice, value, clock)
                 VALUES (?1, 'hidden', '1', ?2)",
                params![dredge, clock],
            )?;
            Ok(())
        })
        .unwrap();
    let preview = desktop.preview(&laptop.back_up()).unwrap();
    // Nothing names a hidden one.
    for game in preview.games.iter().filter(|game| game.hidden) {
        assert_eq!(
            (game.title.as_str(), game.counts_as_title.as_deref()),
            ("", None)
        );
    }
    let hidden: HashMap<String, bool> = preview
        .games
        .into_iter()
        .map(|game| (game.game_id, game.hidden))
        .collect();
    assert_eq!(
        hidden,
        HashMap::from([
            (hades, true),
            (celeste, false),
            (tunic, true),
            (dredge, true),
            (demo, true),
        ])
    );
}

/// Every row of every table of `pc`'s library.
fn library_rows(pc: &Pc) -> Vec<String> {
    pc.db
        .with_conn(|conn| {
            let tables: Vec<String> = conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut rows = Vec::new();
            for table in tables {
                let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\""))?;
                let width = stmt.column_count();
                let mut held: Vec<String> = stmt
                    .query_map([], |row| {
                        let values = (0..width)
                            .map(|column| row.get::<_, rusqlite::types::Value>(column))
                            .collect::<rusqlite::Result<Vec<_>>>()?;
                        Ok(format!("{table} {values:?}"))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                held.sort();
                rows.extend(held);
            }
            Ok(rows)
        })
        .unwrap()
}

#[test]
fn far_clocks_refuse_backup() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    let session = laptop.play(&hades, 20);
    desktop.merge(&laptop.back_up(), &[]);
    laptop.act();
    annotations::set_session_note(&laptop.db, &session, "A long evening").unwrap();
    favorite(&laptop, &hades, true);
    // A backup made to hold a note past the clock's limit.
    let backup = laptop.back_up();
    rewrite(&backup, |conn| {
        conn.execute(
            "UPDATE session_notes SET clock = ?1",
            [crate::db::repo::clock::LIMIT + 1],
        )
        .unwrap();
    });
    let before = library_rows(&desktop);
    desktop.act();
    let restored = import_local_backup(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        false,
    );
    let message = restored.err().unwrap().to_string();
    assert!(message.contains("far in the future"), "{message}");
    // A merge refuses it too.
    let message = desktop.preview(&backup).err().unwrap().to_string();
    assert!(message.contains("far in the future"), "{message}");
    assert_eq!(library_rows(&desktop), before);
}

#[test]
fn limit_clock_comes_down() {
    use crate::db::repo::clock;
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let hades = laptop.game("Hades", None);
    let session = laptop.play(&hades, 20);
    laptop.act();
    annotations::set_session_note(&laptop.db, &session, "A long evening").unwrap();
    favorite(&laptop, &hades, true);
    // A backup made to hold the latest numbers staging takes.
    let backup = laptop.back_up();
    rewrite(&backup, |conn| {
        for table in ["session_notes", "game_choices"] {
            conn.execute(
                &format!("UPDATE {table} SET clock = ?1 WHERE clock > 0"),
                [clock::LIMIT],
            )
            .unwrap();
        }
    });
    let clocks = |pc: &Pc| {
        pc.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT clock FROM session_notes UNION ALL
                     SELECT clock FROM game_choices WHERE clock > 0",
                )?;
                let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap()
    };
    desktop.merge(&backup, &[]);
    assert_eq!(clocks(&desktop), [clock::WALL_LIMIT; 2]);
    // A change made after it, so the desktop's own backup passes staging.
    favorite(&desktop, &hades, false);
    assert!(desktop.db.with_conn(clock::next).unwrap() < clock::TAKE_IN_LIMIT);
    laptop.merge(&desktop.back_up(), &[]);
    assert_eq!(
        games::get_game(&laptop.db, &hades).unwrap().metadata_json,
        games::get_game(&desktop.db, &hades).unwrap().metadata_json
    );
    // A restore brings them down the same way.
    let phone = Pc::new("phone");
    phone.act();
    import_local_backup(&phone.db, &phone.assets, &phone.context, &backup, false).unwrap();
    assert_eq!(clocks(&phone), [clock::WALL_LIMIT; 2]);
}

#[test]
fn failed_slices_keep_merge_out() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let game = laptop.game("Hades", None);
    let played = laptop.play(&game, 20);
    let backup = laptop.back_up();
    let slices = |trigger: &str| {
        desktop
            .db
            .with_conn(|conn| conn.execute_batch(trigger).map_err(map_db))
            .unwrap();
    };
    // As when the disk is full.
    slices(
        "CREATE TEMP TRIGGER full BEFORE INSERT ON play_slices
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    );
    desktop.act();
    assert!(
        apply(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &backup,
            &[],
            false
        )
        .is_err()
    );
    assert_eq!(desktop.status(&played), "missing");
    slices("DROP TRIGGER full;");
    desktop.merge(&backup, &[]);
    let counted: i64 = desktop
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices",
                [],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    assert_eq!(counted, 20 * MINUTE);
}

/// When the backup at `backup` was made, as its manifest says.
fn made_at(backup: &Path) -> String {
    let manifest: LocalBackupManifest =
        serde_json::from_str(&fs::read_to_string(backup.join(BACKUP_MANIFEST_FILE)).unwrap())
            .unwrap();
    manifest.created_at
}

/// The devices `pc` shows play of up to a time, with that time.
fn shared(pc: &Pc) -> Vec<(String, String)> {
    shared_play(&pc.db, &pc.context.device_id)
        .unwrap()
        .into_iter()
        .map(|shared| (shared.device_id, shared.made_at))
        .collect()
}

#[test]
fn shared_play_names_merged_devices() {
    let desktop = Pc::new("desktop");
    let laptop = Pc::new("laptop");
    let deck = Pc::new("deck");
    let game = deck.game("Celeste", None);
    deck.play(&game, 10);
    let from_deck = deck.back_up();
    laptop.merge(&from_deck, &[]);
    let game = laptop.game("Hades", None);
    laptop.play(&game, 20);
    let backup = laptop.back_up();
    assert!(shared(&desktop).is_empty());

    // The deck's play came along, but no backup of the deck was merged here.
    desktop.merge(&backup, &[]);
    assert_eq!(shared(&desktop), [("laptop".to_owned(), made_at(&backup))]);
    assert_eq!(shared(&laptop), [("deck".to_owned(), made_at(&from_deck))]);

    // A restore brings the backup's own records and its time.
    laptop.play(&game, 5);
    let newer = laptop.back_up();
    desktop.act();
    import_local_backup(&desktop.db, &desktop.assets, &desktop.context, &newer, true).unwrap();
    assert_eq!(
        shared(&desktop),
        [
            ("deck".to_owned(), made_at(&from_deck)),
            ("laptop".to_owned(), made_at(&newer)),
        ]
    );
}

/// The platform of the device `id` of `pc` and whether it counts as merged.
fn platform_of(pc: &Pc, id: &str) -> (String, bool) {
    pc.db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT platform, merged_at IS NOT NULL FROM devices WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap()
}

/// A backup of `laptop` whose library a restore with an earlier version
/// left without the rows of its game `game` and of the laptop itself.
fn backup_without(laptop: &Pc, game: &str) -> PathBuf {
    let backup = laptop.back_up();
    let device = laptop.context.device_id.clone();
    rewrite(&backup, |conn| {
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;
             DELETE FROM games WHERE id = '{game}';
             DELETE FROM devices WHERE id = '{device}';"
        ))
        .unwrap();
    });
    backup
}

/// A stand-in game of `pc`'s own play, as the fill makes for a game its
/// library lacked. Returns its id.
fn own_stand_in(pc: &Pc) -> String {
    let hades = pc.game("Hades", None);
    pc.play(&hades, 10);
    lose_row(pc, &hades);
    hades
}

#[test]
fn merge_brings_stand_ins() {
    let laptop = Pc::new("laptop-stand-ins");
    let tunic = laptop.game("Tunic", None);
    let session = laptop.play(&tunic, 15);
    let backup = backup_without(&laptop, &tunic);
    let desktop = Pc::new("desktop-stand-ins");
    let hades = own_stand_in(&desktop);
    let preview = desktop.preview(&backup).unwrap();
    assert_eq!(preview.new_sessions, 1);
    // A stand-in comes along under its own title, the same as another
    // stand-in, which is no reason to take them for one game.
    assert_eq!(preview.games.len(), 1);
    assert_eq!(preview.games[0].title, crate::db::dangling::STAND_IN_TITLE);
    assert_eq!(preview.games[0].suggested_game_id, None);
    desktop.merge(&backup, &[]);
    // Its play comes in vouched for, under stand-ins of the laptop's.
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    let game = games::get_game(&desktop.db, &tunic).unwrap();
    assert!(games::is_stand_in(&game));
    assert_eq!(game.origin_device_id.as_deref(), Some("laptop-stand-ins"));
    assert_eq!(
        platform_of(&desktop, "laptop-stand-ins"),
        (crate::constants::STAND_IN_PLATFORM.to_owned(), true)
    );
    games::set_favorite(&desktop.db, &tunic, true).unwrap();

    // A later backup with the laptop's rows, and nothing new to play, puts
    // them in place, with the cover of the game.
    give_cover(&laptop, &tunic);
    desktop.merge(&laptop.back_up(), &[]);
    let game = games::get_game(&desktop.db, &tunic).unwrap();
    assert!(!games::is_stand_in(&game));
    assert_eq!(
        (game.title.as_str(), game.executable_path.as_deref()),
        ("Tunic", Some("/games/Tunic.exe"))
    );
    assert_eq!(game.origin_device_id.as_deref(), Some("laptop-stand-ins"));
    let metadata: crate::db::models::GameMetadata =
        serde_json::from_str(&game.metadata_json).unwrap();
    assert!(metadata.favorite);
    assert_eq!(
        platform_of(&desktop, "laptop-stand-ins"),
        ("linux".to_owned(), true)
    );
    let name = devices::list_devices(&desktop.db)
        .unwrap()
        .into_iter()
        .find(|device| device.id == "laptop-stand-ins")
        .and_then(|device| device.name);
    assert_eq!(name.as_deref(), Some("laptop-stand-ins"));
    let cover = desktop.assets.cache_dir().join(&tunic).join("cover.jpg");
    assert!(cover.is_file());
    assert_eq!(desktop.status(&session), STATUS_LOCAL);
    // A stand-in the backup does not hold stays one.
    assert!(games::is_stand_in(
        &games::get_game(&desktop.db, &hades).unwrap()
    ));
}

#[test]
fn renamed_stand_in_stays() {
    let laptop = Pc::new("laptop-renamed");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let desktop = Pc::new("desktop-renamed");
    desktop.merge(&backup_without(&laptop, &tunic), &[]);
    desktop.act();
    let renamed = crate::db::models::UpdateGame {
        title: Some("Tunic on the laptop".into()),
        executable_path: None,
        install_folder: None,
        launcher_source: None,
        is_hidden: None,
    };
    games::update_game(&desktop.db, &tunic, &renamed).unwrap();
    // The player named it, so the row of the laptop's leaves it as it is.
    desktop.merge(&laptop.back_up(), &[]);
    let game = games::get_game(&desktop.db, &tunic).unwrap();
    assert_eq!(game.title, "Tunic on the laptop");
    assert_eq!(game.executable_path, None);
}

/// Gives the backup at `backup` a row of the game `id` as its PC's own,
/// with a program and a launcher of its own.
fn claim_game(backup: &Path, id: &str) {
    rewrite(backup, |conn| {
        conn.execute(
            "INSERT INTO games (id, title, executable_path, launcher_source, metadata_json)
             VALUES (?1, 'Hades', '/elsewhere/Hades.exe', 'steam', ?2)",
            params![id, r#"{"launcher_id":"1145360"}"#],
        )
        .unwrap();
    });
}

#[test]
fn own_stand_in_keeps_origin() {
    let desktop = Pc::new("desktop-own-stand-in");
    let hades = own_stand_in(&desktop);
    let laptop = Pc::new("laptop-own-stand-in");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let backup = laptop.back_up();
    claim_game(&backup, &hades);
    desktop.merge(&backup, &[]);
    // It takes the title, but stays the desktop's own and tracks no program
    // another PC named.
    let game = games::get_game(&desktop.db, &hades).unwrap();
    assert!(!games::is_stand_in(&game));
    assert_eq!(game.title, "Hades");
    assert_eq!(
        (
            game.executable_path.as_deref(),
            game.launcher_source.as_deref(),
            game.origin_device_id.as_deref()
        ),
        (None, None, None)
    );
    assert_eq!(games::launcher_id(&game), None);
}

#[test]
fn unvouched_merge_replaces_nothing() {
    let desktop = Pc::new("desktop-unvouched");
    let hades = own_stand_in(&desktop);
    // A PC never seen here, whose backup brings no play.
    let tablet = Pc::new("tablet-unvouched");
    let backup = tablet.back_up();
    claim_game(&backup, &hades);
    desktop.act();
    let merged = apply_by_itself(
        &desktop.db,
        &desktop.assets,
        &desktop.context,
        &backup,
        None,
    )
    .unwrap();
    assert!(merged.is_ok());
    let game = games::get_game(&desktop.db, &hades).unwrap();
    assert!(games::is_stand_in(&game));
}

#[test]
fn unknown_key_replaces_nothing() {
    let laptop = Pc::new("laptop-gate");
    let tunic = laptop.game("Tunic", None);
    laptop.play(&tunic, 15);
    let desktop = Pc::new("desktop-gate");
    desktop.merge(&backup_without(&laptop, &tunic), &[]);
    // A backup that claims the laptop's id under a key of its own, with no
    // play, merged without vouching for that key.
    let claimer = Pc::new("laptop-gate");
    let backup = claimer.back_up();
    claim_game(&backup, &tunic);
    assert!(desktop.preview(&backup).unwrap().unknown_keys);
    desktop.merge(&backup, &[]);
    let game = games::get_game(&desktop.db, &tunic).unwrap();
    assert!(games::is_stand_in(&game));
    assert_eq!(
        platform_of(&desktop, "laptop-gate"),
        (crate::constants::STAND_IN_PLATFORM.to_owned(), true)
    );
}

#[test]
fn replaced_phone_game_linked() {
    use crate::tracking::usage::testing::resumed;
    const DRIFT: &str = "com.example.drift";
    let play = |phone: &Pc| {
        let read = phone.read_usage(&[resumed(HELD_EVENING, DRIFT)], HELD_EVENING + 35 * MINUTE);
        assert_eq!(read.sessions, 1);
    };
    let first = Pc::phone("phone-first");
    let game = first.pick(DRIFT);
    play(&first);
    let desktop = Pc::new("desktop-phones");
    desktop.merge(&backup_without(&first, &game), &[]);
    let second = Pc::phone("phone-second");
    let other = second.pick(DRIFT);
    play(&second);
    desktop.merge(&second.back_up(), &[]);
    // The first phone's row puts its game in place of the stand-in, which
    // shows as the one game of its app with the second phone's.
    desktop.merge(&first.back_up(), &[]);
    assert!(!games::is_stand_in(
        &games::get_game(&desktop.db, &game).unwrap()
    ));
    let shown = |id: &str| {
        desktop
            .db
            .with_conn(|conn| games::shown_id(conn, id))
            .unwrap()
    };
    assert_eq!(shown(&game), shown(&other));
}
