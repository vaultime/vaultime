// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions as a CSV or JSON file for spreadsheets and other tools. A session
//! that still runs is left out until it ends. Each keeps its record beside
//! what counts of it, which the stats and totals add up.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::PoisonError;
use std::time::Duration;

use chrono::{DateTime, Local, SecondsFormat};
use serde::{Deserialize, Serialize};

use crate::constants::{EXPORT_FORMAT_NAME, EXPORT_FORMAT_VERSION};
use crate::db::connection::Database;
use crate::db::models::{Game, Session};
use crate::db::repo::{annotations, games, sessions};
use crate::earlier;
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::playtime::totals;
use crate::tracking::live::LiveSessions;

/// Lets spreadsheet apps read the file as UTF-8.
const UTF8_BOM: &str = "\u{feff}";
/// Line ending of CSV, as RFC 4180 sets it.
const CSV_LINE_END: &str = "\r\n";
/// The record's columns first, as before, and what counts of it last, so
/// a sheet that reads columns by place keeps working.
const CSV_COLUMNS: [&str; 17] = [
    "game",
    "started_at",
    "ended_at",
    "runtime_seconds",
    "active_seconds",
    "idle_seconds",
    "trust",
    "note",
    "session_id",
    "game_id",
    "recorded_as",
    "launcher",
    "recorded_game_id",
    "counted_runtime_seconds",
    "counted_active_seconds",
    "counted_idle_seconds",
    "counts_as_play",
];

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum ExportFormat {
    Csv,
    Json,
}

#[derive(Debug, Serialize)]
struct ExportedSession {
    id: String,
    /// The game the library shows it as.
    game_id: String,
    game: String,
    /// The game that recorded it, another install or a game of another PC
    /// when that one is linked to the game shown.
    recorded_game_id: String,
    recorded_as: String,
    /// The launcher of the game that recorded it, such as `steam`.
    launcher: Option<String>,
    started_at: String,
    ended_at: String,
    /// The record, which keeps time that counts elsewhere too, so it is
    /// never summed.
    runtime_seconds: u64,
    active_seconds: u64,
    idle_seconds: u64,
    /// What the session adds to the stats and totals: its record without
    /// the time set aside and the time counted with another copy of its game.
    counted_runtime_seconds: u64,
    counted_active_seconds: u64,
    counted_idle_seconds: u64,
    /// Whether it counts as a session of play, as it adds time.
    counts_as_play: bool,
    /// The trust label, such as `local` or `edited`.
    trust: String,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct ExportedGame {
    id: String,
    title: String,
    launcher: Option<String>,
    /// The game it counts as, when it is linked to one.
    counts_as: Option<String>,
    hidden: bool,
    status: Option<String>,
    /// Playtime from before Vaultime, counted by a launcher.
    earlier_seconds: u64,
    earlier_source: Option<String>,
}

#[derive(Debug, Serialize)]
struct JsonExport {
    format: &'static str,
    version: u32,
    exported_at: String,
    app_version: String,
    games: Vec<ExportedGame>,
    sessions: Vec<ExportedSession>,
}

/// What an export holds, read in one transaction, so what counts of each
/// session agrees with its row and the games it shows as.
struct Library {
    games: Vec<Game>,
    links: HashMap<String, String>,
    /// Newest first, each with what counts of it, see `totals::show_counted_in`.
    sessions: Vec<Session>,
    notes: HashMap<String, String>,
    /// The latest status of each game.
    statuses: HashMap<String, String>,
    /// Each game's playtime from before Vaultime, with its source.
    earlier: HashMap<String, (i64, String)>,
}

/// Reads every session with what counts of it, as every page counts it,
/// with `live` the tracker's counters, and the library around them, then
/// checks the chains it left unchecked.
fn read_library(db: &Database, live: &LiveSessions) -> Result<Library> {
    // One full listing at a time, as `sessions::list_sessions_checked` takes it.
    let _full = db
        .listing_lock()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (mut listing, mut library) = db.with_transaction(|conn| {
        let mut listing = sessions::listed_in(conn)?;
        for session in &mut listing.sessions {
            live.apply(session);
        }
        totals::show_counted_in(conn, live, &mut listing.sessions, now_ms)?;
        // Changes come oldest first, so the last one per game is its status.
        let mut statuses = HashMap::new();
        for change in annotations::counted_changes(conn)? {
            statuses.insert(change.game_id, change.status);
        }
        let library = Library {
            games: games::list_all_games_in(conn)?,
            links: games::links_in(conn)?,
            sessions: Vec::new(),
            notes: annotations::session_notes_in(conn)?
                .into_iter()
                .map(|note| (note.session_id, note.note))
                .collect(),
            statuses,
            earlier: earlier::earlier_playtime_in(conn)?
                .into_iter()
                .map(|entry| (entry.game_id, (entry.earlier_ms, entry.source)))
                .collect(),
        };
        Ok((listing, library))
    })?;
    sessions::check_listed(db, &mut listing)?;
    library.sessions = listing.sessions;
    Ok(library)
}

/// Writes every finished session to `path`, oldest first, and returns how
/// many it wrote. `live` holds the tracker's counters, so a game that runs
/// sets aside what it sets aside on the pages.
pub fn export_sessions(
    db: &Database,
    live: &LiveSessions,
    path: &Path,
    format: ExportFormat,
    app_version: &str,
) -> Result<usize> {
    let library = read_library(db, live)?;
    let sessions = exported_sessions(&library);
    let count = sessions.len();
    let contents = match format {
        ExportFormat::Csv => to_csv(&sessions),
        ExportFormat::Json => {
            let export = JsonExport {
                format: EXPORT_FORMAT_NAME,
                version: EXPORT_FORMAT_VERSION,
                exported_at: local_time(&integrity::now_timestamp()),
                app_version: app_version.to_string(),
                games: exported_games(library),
                sessions,
            };
            serde_json::to_string_pretty(&export).map_err(|error| {
                VaultimeError::Invalid(format!("could not build the export: {error}"))
            })?
        }
    };
    fs::write(path, contents)
        .map_err(|error| VaultimeError::Invalid(format!("could not save the export: {error}")))?;
    Ok(count)
}

/// Each finished session of `library`, oldest first.
fn exported_sessions(library: &Library) -> Vec<ExportedSession> {
    let games: HashMap<&str, &Game> = library
        .games
        .iter()
        .map(|game| (game.id.as_str(), game))
        .collect();
    let title = |id: &str| games.get(id).map_or_default(|game| game.title.clone());
    let mut exported: Vec<ExportedSession> = library
        .sessions
        .iter()
        .filter_map(|session| {
            let ended_at = session.ended_at_wall.as_deref().map(local_time)?;
            let shown = library
                .links
                .get(&session.game_id)
                .cloned()
                .unwrap_or_else(|| session.game_id.clone());
            Some(ExportedSession {
                game: title(&shown),
                game_id: shown,
                recorded_as: title(&session.game_id),
                launcher: games
                    .get(session.game_id.as_str())
                    .and_then(|game| game.launcher_source.clone()),
                recorded_game_id: session.game_id.clone(),
                started_at: local_time(&session.started_at_wall),
                ended_at,
                runtime_seconds: seconds(session.runtime_ms),
                active_seconds: seconds(session.active_ms),
                idle_seconds: seconds(session.idle_ms),
                counted_runtime_seconds: seconds(session.counted_runtime_ms),
                counted_active_seconds: seconds(session.counted_active_ms),
                counted_idle_seconds: seconds(session.counted_idle_ms),
                counts_as_play: session.counts_as_play,
                trust: session.integrity_status.clone(),
                note: library.notes.get(&session.id).cloned(),
                id: session.id.clone(),
            })
        })
        .collect();
    exported.reverse();
    exported
}

fn exported_games(library: Library) -> Vec<ExportedGame> {
    let Library {
        games,
        links,
        statuses,
        earlier,
        ..
    } = library;
    games
        .into_iter()
        .map(|game| {
            let earlier = earlier.get(&game.id).filter(|(ms, _)| *ms > 0);
            ExportedGame {
                counts_as: links.get(&game.id).cloned(),
                launcher: game.launcher_source,
                status: statuses
                    .get(&game.id)
                    .filter(|status| status.as_str() != annotations::STATUS_NONE)
                    .cloned(),
                earlier_seconds: earlier.map_or(0, |(ms, _)| seconds(*ms)),
                earlier_source: earlier.map(|(_, source)| source.clone()),
                hidden: game.is_hidden,
                title: game.title,
                id: game.id,
            }
        })
        .collect()
}

/// Local time with its offset, which spreadsheets and people read more easily
/// than UTC. A value that does not parse stays as stored.
fn local_time(stored: &str) -> String {
    DateTime::parse_from_rfc3339(stored).map_or_else(
        |_| stored.to_string(),
        |time| {
            time.with_timezone(&Local)
                .to_rfc3339_opts(SecondsFormat::Secs, false)
        },
    )
}

fn seconds(ms: i64) -> u64 {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0)).as_secs()
}

fn to_csv(sessions: &[ExportedSession]) -> String {
    let mut csv = String::from(UTF8_BOM);
    csv.push_str(&CSV_COLUMNS.join(","));
    csv.push_str(CSV_LINE_END);
    for session in sessions {
        let [
            runtime,
            active,
            idle,
            counted_runtime,
            counted_active,
            counted_idle,
        ] = [
            session.runtime_seconds,
            session.active_seconds,
            session.idle_seconds,
            session.counted_runtime_seconds,
            session.counted_active_seconds,
            session.counted_idle_seconds,
        ]
        .map(|seconds| seconds.to_string());
        let counts_as_play = session.counts_as_play.to_string();
        let row = [
            session.game.as_str(),
            &session.started_at,
            &session.ended_at,
            &runtime,
            &active,
            &idle,
            &session.trust,
            session.note.as_deref().unwrap_or_default(),
            &session.id,
            &session.game_id,
            &session.recorded_as,
            session.launcher.as_deref().unwrap_or_default(),
            &session.recorded_game_id,
            &counted_runtime,
            &counted_active,
            &counted_idle,
            &counts_as_play,
        ];
        let fields: Vec<String> = row.into_iter().map(csv_field).collect();
        csv.push_str(&fields.join(","));
        csv.push_str(CSV_LINE_END);
    }
    csv
}

/// Quotes a field when it needs it. Spreadsheets run a cell that starts like
/// a formula, so such text gets a leading apostrophe and stays text.
fn csv_field(value: &str) -> String {
    let value = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{corrections, devices};
    use chrono::Utc;

    const DEVICE: &str = "test-device";
    const HOUR_MS: i64 = 3_600_000;

    fn setup() -> (Database, String, crate::test_support::Scratch) {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "windows", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "=Hades, \"II\"".into(),
                executable_path: Some("C:/Games/Hades II/Hades2.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let dir = crate::test_support::scratch("export");
        fs::create_dir_all(&dir).unwrap();
        (db, game.id, dir)
    }

    fn add(db: &Database, game_id: &str, hours_ago: i64, reason: &str) -> String {
        let start = (Utc::now() - chrono::Duration::hours(hours_ago))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        corrections::add_manual_session(db, game_id, DEVICE, &start, HOUR_MS, reason, None)
            .unwrap()
            .id
    }

    #[test]
    fn csv_finished_sessions_oldest_first() {
        let (db, game_id, dir) = setup();
        let older = add(&db, &game_id, 30, "");
        let newer = add(&db, &game_id, 5, "");
        annotations::set_session_note(&db, &newer, "Beat the boss, finally").unwrap();
        sessions::create_session(&db, &game_id, DEVICE).unwrap();

        let path = dir.join("sessions.csv");
        let count = export_sessions(
            &db,
            &LiveSessions::default(),
            &path,
            ExportFormat::Csv,
            "0.1.0",
        )
        .unwrap();
        assert_eq!(count, 2);

        let csv = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = csv
            .trim_start_matches(UTF8_BOM)
            .split(CSV_LINE_END)
            .collect();
        assert_eq!(lines[0], CSV_COLUMNS.join(","));
        assert!(lines[1].starts_with("\"'=Hades, \"\"II\"\"\","));
        assert!(lines[1].contains(&older));
        assert!(lines[1].contains(",3600,3600,0,manual,,"));
        assert!(lines[2].contains(&newer));
        assert!(lines[2].contains(",\"Beat the boss, finally\","));
        assert_eq!(lines[3], "");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn json_games_carry_earlier_playtime() {
        // Games carry their status too.
        let (db, game_id, dir) = setup();
        add(&db, &game_id, 5, "On the Steam Deck");
        annotations::set_game_status(&db, &game_id, "finished").unwrap();

        let path = dir.join("sessions.json");
        export_sessions(
            &db,
            &LiveSessions::default(),
            &path,
            ExportFormat::Json,
            "0.1.0",
        )
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();

        assert_eq!(json["format"], EXPORT_FORMAT_NAME);
        assert_eq!(json["version"], EXPORT_FORMAT_VERSION);
        assert_eq!(json["games"][0]["status"], "finished");
        assert_eq!(json["games"][0]["earlier_seconds"], 0);
        assert!(json["games"][0]["earlier_source"].is_null());
        assert_eq!(json["sessions"][0]["runtime_seconds"], 3600);
        assert_eq!(json["sessions"][0]["trust"], "manual");
        assert!(json["sessions"][0]["note"].is_null());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn linked_install_names_both_games() {
        // The game shown and the one that recorded the session.
        let (db, game_id, dir) = setup();
        let gog = games::create_game(
            &db,
            &CreateGame {
                title: "Hades II (GOG)".into(),
                executable_path: Some("D:/GOG/Hades II/Hades2.exe".into()),
                install_folder: None,
                launcher_source: Some("gog".into()),
            },
        )
        .unwrap();
        add(&db, &gog.id, 5, "");
        games::link_game(&db, &gog.id, Some(&game_id)).unwrap();

        let path = dir.join("sessions.json");
        export_sessions(
            &db,
            &LiveSessions::default(),
            &path,
            ExportFormat::Json,
            "0.1.0",
        )
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let session = &json["sessions"][0];
        assert_eq!(session["game_id"], game_id.as_str());
        assert_eq!(session["recorded_game_id"], gog.id.as_str());
        assert_eq!(session["recorded_as"], "Hades II (GOG)");
        assert_eq!(session["launcher"], "gog");
        let linked = json["games"]
            .as_array()
            .unwrap()
            .iter()
            .find(|game| game["id"] == gog.id.as_str())
            .unwrap();
        assert_eq!(linked["counts_as"], game_id.as_str());

        let csv_path = dir.join("sessions.csv");
        export_sessions(
            &db,
            &LiveSessions::default(),
            &csv_path,
            ExportFormat::Csv,
            "0.1.0",
        )
        .unwrap();
        let csv = fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains(&format!(
            ",Hades II (GOG),gog,{},3600,3600,0,true\r\n",
            gog.id
        )));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn counted_columns_add_up() {
        use crate::playtime::testing;
        let db = testing::database();
        let (client, match_game) = (testing::game(&db, "Client"), testing::game(&db, "Match"));
        games::set_steps_aside(&db, &client, true).unwrap();
        // The client from 18:00 to 21:00, a match inside it from 19:00 to 20:00.
        testing::played(&db, &client, "2026-10-02T18:00:00Z", 180);
        testing::played(&db, &match_game, "2026-10-02T19:00:00Z", 60);
        let dir = crate::test_support::scratch("export-counted");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sessions.json");
        let live = LiveSessions::default();
        export_sessions(&db, &live, &path, ExportFormat::Json, "0.1.0").unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let rows = json["sessions"].as_array().unwrap();
        let client_row = rows.iter().find(|row| row["game"] == "Client").unwrap();
        assert_eq!(client_row["runtime_seconds"], 180 * 60);
        assert_eq!(client_row["counted_runtime_seconds"], 120 * 60);
        assert_eq!(client_row["counted_active_seconds"], 120 * 60);
        assert_eq!(client_row["counts_as_play"], true);
        // The counted columns add up to the time played, the record does not.
        let sum = |column: &str| {
            rows.iter()
                .map(|row| row[column].as_u64().unwrap())
                .sum::<u64>()
        };
        assert_eq!(sum("counted_runtime_seconds"), 180 * 60);
        assert_eq!(sum("runtime_seconds"), 240 * 60);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn times_keep_their_offset() {
        let local = local_time("2026-09-29T18:12:05.250Z");
        let parsed = DateTime::parse_from_rfc3339(&local).unwrap();
        assert_eq!(
            parsed.with_timezone(&Utc),
            DateTime::parse_from_rfc3339("2026-09-29T18:12:05Z").unwrap()
        );
        assert_eq!(local_time("not a time"), "not a time");
    }

    #[test]
    fn quotes_fields_and_defuses_formulas() {
        assert_eq!(csv_field("Celeste"), "Celeste");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("two\nlines"), "\"two\nlines\"");
        assert_eq!(csv_field("=1+1"), "'=1+1");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("-5"), "'-5");
    }
}
