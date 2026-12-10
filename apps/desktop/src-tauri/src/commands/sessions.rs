// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions: listing, correcting, notes and the export.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::State;

use crate::AppContext;
use crate::constants::RECENT_PLAY_MAX_DAYS;
use crate::db::connection::Database;
use crate::db::models::{Session, SessionEvent, SessionNote};
use crate::db::repo::{annotations, corrections, games, session_events, sessions};
use crate::error::VaultimeError;
use crate::integrity::ledger;
use crate::playtime;
use crate::playtime::games::{GameTotals, LauncherTime};
use crate::screenshots::{self, SessionScreenshots};
use crate::tracking::away::{self, AwayTimer};
use crate::tracking::live::LiveSessions;
use crate::tracking::usage::copies::OwnCopy;

/// Every session, each game's totals of them and the time each launcher's
/// copies of a game recorded.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SessionList {
    pub sessions: Vec<Session>,
    pub games: Vec<GameTotals>,
    pub launchers: Vec<LauncherTime>,
    /// Sessions whose chain is not checked yet, with their stored status.
    pub unchecked: Vec<String>,
    /// Copies of a phone's play that count nothing, by the session whose
    /// line they fold into, as the journal folds them.
    pub copies: BTreeMap<String, Vec<String>>,
    /// Those whose time no copy that counts holds, which no line shows.
    pub unshown_copies: Vec<String>,
    /// By line, the copy this device read among those folded into it that
    /// covers all the line shows, which a correction from the line
    /// corrects, see `usage::copies::own_copies`.
    pub own_copies: BTreeMap<String, OwnCopy>,
}

/// Every session, running ones as of the tracker's latest tick, each with
/// the time it set aside and the time it shares with another copy of its
/// game, and each game's totals. Trust labels of the last `recent_days` days
/// count as recent too. Unless `checked`, it takes only the checks it
/// remembers, which leaves most chains unchecked after a start.
#[tauri::command(async)]
pub fn list_sessions(
    db: State<'_, Arc<Database>>,
    live: State<'_, Arc<LiveSessions>>,
    recent_days: u32,
    checked: bool,
) -> Result<SessionList, VaultimeError> {
    let checks = if checked {
        sessions::Checks::All
    } else {
        sessions::Checks::Remembered
    };
    let (mut all, unchecked) = sessions::list_sessions_checked(&db, checks)?;
    let now = chrono::Utc::now();
    playtime::totals::as_shown(&db, &live, &mut all, now.timestamp_millis())?;
    let folded = db.with_conn(|conn| {
        playtime::journal::fold_listed(conn, &live, &all, now.timestamp_millis())
    })?;
    sessions::show_running_elsewhere(&db, &ledger::this_device()?, &mut all)?;
    let recent_since =
        now - chrono::TimeDelta::days(i64::from(recent_days.min(RECENT_PLAY_MAX_DAYS)));
    let launcher_of: HashMap<_, _> = games::list_all_games(&db)?
        .into_iter()
        .map(|game| (game.id, game.launcher_source))
        .collect();
    Ok(SessionList {
        games: playtime::games::game_totals(&all, recent_since, now),
        launchers: playtime::games::launcher_times(&all, &launcher_of),
        sessions: all,
        unchecked,
        copies: folded.lines,
        unshown_copies: {
            let mut unshown: Vec<String> = folded.unshown.into_iter().collect();
            unshown.sort();
            unshown
        },
        own_copies: folded.own,
    })
}

/// This PC's running sessions and today's play, for the live bar.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ActiveSessions {
    pub sessions: Vec<Session>,
    /// Clock time with a game running today, as the journal counts it.
    pub played_today_ms: i64,
    /// When the tracker counted each session's times, in Unix milliseconds,
    /// so its clock can run on from there.
    pub counted_at_ms: HashMap<String, i64>,
    /// The revision of the library, which the page reloads when it moved.
    pub revision: u64,
}

/// The running sessions as of the tracker's latest tick, and today's play.
#[tauri::command(async)]
pub fn get_active_sessions(
    db: State<'_, Arc<Database>>,
    live: State<'_, Arc<LiveSessions>>,
) -> Result<ActiveSessions, VaultimeError> {
    // Read first, so a change that lands meanwhile moves it again.
    playtime::slices::notice_outside_writes(&db)?;
    let revision = db.revision();
    // One copy of the counters, so the times, the sessions and today's play
    // all come from the same ticks.
    let live = live.snapshot();
    let mut active = sessions::get_active_sessions(&db, &ledger::this_device()?)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    playtime::totals::as_shown(&db, &live, &mut active, now_ms)?;
    let played_today_ms = playtime::summaries::played_on(
        &db,
        &live,
        &chrono::Local,
        playtime::summaries::today_of(&chrono::Local, now_ms),
        now_ms,
    )?;
    // A session the tracker has not counted yet runs on from now.
    let counted_at_ms = active
        .iter()
        .map(|session| {
            let counted = live.counted_at_ms(&session.id).unwrap_or(now_ms);
            (session.id.clone(), counted)
        })
        .collect();
    Ok(ActiveSessions {
        sessions: active,
        played_today_ms,
        counted_at_ms,
        revision,
    })
}

/// The revision of the library, which moves with every change the pages load.
#[tauri::command]
pub fn get_library_revision(db: State<'_, Arc<Database>>) -> u64 {
    db.revision()
}

/// The events of a game's sessions and those of the games linked to it,
/// newest first, without the checkpoints, which only place time.
#[tauri::command(async)]
pub fn get_notable_events_for_game(
    db: State<'_, Arc<Database>>,
    game_id: String,
) -> Result<Vec<SessionEvent>, VaultimeError> {
    session_events::list_notable_events_for_game(&db, &game_id)
}

/// The events of the sessions `session_ids` without the checkpoints, newest
/// first, so the journal reads only those of the week it shows.
#[tauri::command(async)]
pub fn get_notable_events_for_sessions(
    db: State<'_, Arc<Database>>,
    session_ids: Vec<String>,
) -> Result<Vec<SessionEvent>, VaultimeError> {
    session_events::list_notable_events_for_sessions(&db, &session_ids)
}

/// Saves every finished session as CSV or JSON and returns how many.
#[tauri::command(async)]
pub fn export_sessions(
    db: State<'_, Arc<Database>>,
    app_context: State<'_, AppContext>,
    path: String,
    format: crate::export::ExportFormat,
) -> Result<usize, VaultimeError> {
    crate::export::export_sessions(&db, Path::new(&path), format, &app_context.app_version)
}

/// Counts a closed session only up to `ended_at`, with a reason. It waits
/// for a restore or a merge, so it runs off the main thread.
#[tauri::command(async)]
pub fn trim_session(
    db: State<'_, Arc<Database>>,
    session_id: String,
    ended_at: String,
    reason: String,
) -> Result<Session, VaultimeError> {
    crate::integrity::ledger::read_key_for_player(&db)?;
    corrections::trim_session(&db, &session_id, &ended_at, &reason)
}

/// What a closed session would keep when it counted only up to `ended_at`.
#[tauri::command(async)]
pub fn preview_trim(
    db: State<'_, Arc<Database>>,
    session_id: String,
    ended_at: String,
) -> Result<corrections::TrimPreview, VaultimeError> {
    corrections::preview_trim(&db, &session_id, &ended_at)
}

/// Takes all time out of a closed session, with a reason.
#[tauri::command(async)]
pub fn discard_session(
    db: State<'_, Arc<Database>>,
    session_id: String,
    reason: String,
) -> Result<Session, VaultimeError> {
    crate::integrity::ledger::read_key_for_player(&db)?;
    corrections::discard_session(&db, &session_id, &reason)
}

/// The timer running for play away from this PC, if any.
#[tauri::command(async)]
pub fn get_away_timer(db: State<'_, Arc<Database>>) -> Result<Option<AwayTimer>, VaultimeError> {
    away::current(&db)
}

/// Starts timing play of `game_id` away from this PC.
#[tauri::command(async)]
pub fn start_away_timer(
    db: State<'_, Arc<Database>>,
    game_id: String,
) -> Result<AwayTimer, VaultimeError> {
    away::start(&db, &game_id, &ledger::this_device()?)
}

/// Stops the timer, once its play was saved or set aside.
#[tauri::command(async)]
pub fn clear_away_timer(db: State<'_, Arc<Database>>) -> Result<(), VaultimeError> {
    away::clear(&db)
}

/// Adds play Vaultime did not see, labeled Manual. `launcher` is `steam`
/// when Steam counted the play too.
#[tauri::command(async)]
pub fn add_manual_session(
    db: State<'_, Arc<Database>>,
    game_id: String,
    started_at: String,
    runtime_ms: i64,
    reason: String,
    launcher: Option<String>,
) -> Result<Session, VaultimeError> {
    crate::integrity::ledger::read_key_for_player(&db)?;
    corrections::add_manual_session_here(
        &db,
        &game_id,
        &started_at,
        runtime_ms,
        &reason,
        launcher.as_deref(),
    )
}

#[tauri::command(async)]
pub fn list_session_notes(db: State<'_, Arc<Database>>) -> Result<Vec<SessionNote>, VaultimeError> {
    annotations::list_session_notes(&db)
}

/// The Steam screenshots taken during each of these sessions that this PC recorded.
#[tauri::command(async)]
pub fn session_screenshots(
    db: State<'_, Arc<Database>>,
    session_ids: Vec<String>,
) -> Result<Vec<SessionScreenshots>, VaultimeError> {
    screenshots::for_sessions(
        &db,
        &ledger::this_device()?,
        &session_ids,
        chrono::Utc::now().timestamp_millis(),
    )
}

/// One Steam screenshot in full, as a data URL.
#[tauri::command(async)]
pub fn steam_screenshot(app_id: String, file: String) -> Result<String, VaultimeError> {
    screenshots::picture(&app_id, &file)
}

/// Sets the note of a session, an empty note clears it.
#[tauri::command]
pub fn set_session_note(
    db: State<'_, Arc<Database>>,
    session_id: String,
    note: String,
) -> Result<Option<SessionNote>, VaultimeError> {
    annotations::set_session_note(&db, &session_id, &note)
}
