// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sessions: listing, correcting, notes and the export.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;
use crate::AppContext;
use crate::constants::RECENT_PLAY_MAX_DAYS;
use crate::db::connection::Database;
use crate::db::models::{Session, SessionNote};
use crate::db::repo::session_events::NotableEvent;
use crate::db::repo::{annotations, corrections, games, session_events, sessions};
use crate::error::VaultimeError;
use crate::integrity::ledger;
use crate::playtime;
use crate::playtime::games::{GameTotals, LauncherTime};
use crate::playtime::journal::PlayBefore;
use crate::playtime::milestones::{GameMilestones, ListedMarks, PlayRead};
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
    /// Those no line shows: no copy that counts holds their time, and none
    /// a correction pairs them with has a line, see `journal::fold_listed`.
    pub unshown_copies: Vec<String>,
    /// By line, the copy this device read among those folded into it that
    /// covers all the line shows, which a correction from the line
    /// corrects, see `usage::copies::CopiesRead::own_copies`.
    pub own_copies: BTreeMap<String, OwnCopy>,
    /// Of a line and the copies folded into it, each a correction wrote of
    /// another of them, with the session it corrects, see
    /// `usage::copies::CopiesRead::corrections_in`.
    pub corrects: BTreeMap<String, String>,
    /// By line, what the play of its game held before it, which its
    /// wording weighs it against, see `journal::before_lines`.
    pub before: BTreeMap<String, PlayBefore>,
    /// By game shown, its marks and its next hour mark, read with the
    /// sessions, see `playtime::milestones`.
    pub milestones: BTreeMap<String, GameMilestones>,
}

/// Every session, running ones as of the tracker's latest tick, each with
/// the time it set aside and the time it shares with another copy of its
/// game, and each game's totals. Trust labels of the last `recent_days` days
/// count as recent too. Unless `checked`, it takes only the checks it
/// remembers, which leaves most chains unchecked after a start.
#[tauri::command]
pub async fn list_sessions(
    app: AppHandle,
    recent_days: u32,
    checked: bool,
) -> Result<SessionList, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        session_list(&db, &live, recent_days, checked)
    })
    .await
}

/// `list_sessions` on `db`. The rows and what counts of them are read in
/// one transaction, so they agree, and the chains it left unchecked are
/// checked after it on readers, so the tracker never waits for them.
pub(crate) fn session_list(
    db: &Database,
    live: &LiveSessions,
    recent_days: u32,
    checked: bool,
) -> Result<SessionList, VaultimeError> {
    let this_device = ledger::this_device()?;
    // One full listing at a time, so a second one waits for the checks of
    // the first and takes them as remembered.
    let _full = checked.then(|| {
        db.listing_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });
    let now = chrono::Utc::now();
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    let (mut listing, folded, before, marks, launcher_of) = db.with_transaction(|conn| {
        let mut listing = sessions::listed_in(conn)?;
        let sharing = playtime::totals::as_shown_in(
            conn,
            live,
            &mut listing.sessions,
            now.timestamp_millis(),
        )?;
        let folded = playtime::journal::fold_listed(conn, &listing.sessions)?;
        // Weighed as the journal weighs its lines, before an open session
        // held elsewhere ends at its last event for the pages.
        let lines: Vec<&Session> = listing
            .sessions
            .iter()
            .filter(|session| !folded.contains(&session.id))
            .collect();
        let ends = playtime::extent::Ends::new(conn, now.timestamp_millis(), Some(live))?;
        let play = listing.sessions.iter().filter(|each| each.counts_as_play);
        let shown_as = games::links_in(conn)?;
        let before_vaultime = crate::earlier::shown_earlier_playtime_in(conn)?;
        let earlier = playtime::journal::earlier_by_game(&before_vaultime);
        let play_ends = playtime::extent::play_ends(conn, play, &ends)?;
        let before = playtime::journal::before_lines(
            &lines,
            &listing.sessions,
            &shown_as,
            &earlier,
            &play_ends,
        );
        let read = PlayRead {
            sessions: &listing.sessions,
            shown_as: &shown_as,
            earlier_ms: &earlier,
            before_vaultime: &before_vaultime,
            shared_at: &sharing.shared_at,
            games: None,
            marked: None,
            play_ends: &play_ends,
        };
        let marks =
            ListedMarks::read_in(conn, live, &chrono::Local, &read, now.timestamp_millis())?;
        sessions::show_running_elsewhere_in(conn, &this_device, &mut listing.sessions)?;
        let launcher_of = games::launchers_in(conn)?;
        Ok((listing, folded, before, marks, launcher_of))
    })?;
    if checked {
        sessions::check_listed(db, &mut listing)?;
    }
    // Records once the chains are checked, as a Suspicious session sets none.
    let milestones = marks.with_records(&chrono::Local, &listing.sessions, &listing.unchecked);
    let recent_since =
        now - chrono::TimeDelta::days(i64::from(recent_days.min(RECENT_PLAY_MAX_DAYS)));
    let all = listing.sessions;
    Ok(SessionList {
        games: playtime::games::game_totals(&all, recent_since, now),
        launchers: playtime::games::launcher_times(&all, &launcher_of),
        sessions: all,
        unchecked: listing.unchecked,
        copies: folded.lines,
        unshown_copies: {
            let mut unshown: Vec<String> = folded.unshown.into_iter().collect();
            unshown.sort();
            unshown
        },
        own_copies: folded.own,
        corrects: folded.corrects,
        before,
        milestones,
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
#[tauri::command]
pub async fn get_active_sessions(app: AppHandle) -> Result<ActiveSessions, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        active_sessions(&db, &live)
    })
    .await
}

/// `get_active_sessions` on `db`, read in one transaction.
pub(crate) fn active_sessions(
    db: &Database,
    live: &LiveSessions,
) -> Result<ActiveSessions, VaultimeError> {
    let this_device = ledger::this_device()?;
    // One copy of the counters, so the times, the sessions and today's play
    // all come from the same ticks.
    let live = live.snapshot();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let today = playtime::summaries::today_of(&chrono::Local, now_ms);
    let (active, played_today_ms, revision) = db.with_transaction(|conn| {
        // Read first, so a change that lands meanwhile moves it again.
        playtime::slices::notice_outside_writes_in(db, conn)?;
        let revision = db.revision();
        let mut active = sessions::get_active_sessions_in(conn, &this_device)?;
        playtime::totals::as_shown_in(conn, &live, &mut active, now_ms)?;
        let played = playtime::summaries::played_on(conn, &live, &chrono::Local, today, now_ms)?;
        Ok((active, played, revision))
    })?;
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
#[tauri::command]
pub async fn get_notable_events_for_game(
    app: AppHandle,
    game_id: String,
) -> Result<Vec<NotableEvent>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        session_events::list_notable_events_for_game(&db, &game_id)
    })
    .await
}

/// The events of the sessions `session_ids` without the checkpoints, newest
/// first, so the journal reads only those of the week it shows.
#[tauri::command]
pub async fn get_notable_events_for_sessions(
    app: AppHandle,
    session_ids: Vec<String>,
) -> Result<Vec<NotableEvent>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        session_events::list_notable_events_for_sessions(&db, &session_ids)
    })
    .await
}

/// Saves every finished session as CSV or JSON and returns how many.
#[tauri::command]
pub async fn export_sessions(
    app: AppHandle,
    path: String,
    format: crate::export::ExportFormat,
) -> Result<usize, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let app_context = app.state::<AppContext>();
        crate::export::export_sessions(
            &db,
            &live,
            Path::new(&path),
            format,
            &app_context.app_version,
        )
    })
    .await
}

/// Counts a closed session only up to `ended_at`, with a reason, in the
/// stretch of its clock at `offset_ms` where its clock showed that moment
/// twice. It may wait for a restore or a merge, so it runs on the blocking
/// pool, where its wait holds up no later command.
#[tauri::command]
pub async fn trim_session(
    db: State<'_, Arc<Database>>,
    session_id: String,
    ended_at: String,
    offset_ms: Option<i64>,
    reason: String,
) -> Result<Session, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&db)?;
        corrections::trim_session_at(&db, &session_id, &ended_at, offset_ms, &reason)
    })
    .await
}

/// What a closed session would keep when it counted only up to `ended_at`,
/// at `offset_ms` as `trim_session` reads it.
#[tauri::command]
pub async fn preview_trim(
    app: AppHandle,
    session_id: String,
    ended_at: String,
    offset_ms: Option<i64>,
) -> Result<corrections::TrimPreview, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        corrections::preview_trim(&db, &session_id, &ended_at, offset_ms)
    })
    .await
}

/// Takes all time out of a closed session, with a reason.
#[tauri::command]
pub async fn discard_session(
    db: State<'_, Arc<Database>>,
    session_id: String,
    reason: String,
) -> Result<Session, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&db)?;
        corrections::discard_session(&db, &session_id, &reason)
    })
    .await
}

/// The timer running for play away from this PC, if any.
#[tauri::command]
pub async fn get_away_timer(app: AppHandle) -> Result<Option<AwayTimer>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        away::current(&db, &ledger::this_device()?)
    })
    .await
}

/// Starts timing play of `game_id` away from this PC.
#[tauri::command]
pub fn start_away_timer(
    db: State<'_, Arc<Database>>,
    game_id: String,
) -> Result<AwayTimer, VaultimeError> {
    away::start(&db, &game_id, &ledger::this_device()?)
}

/// Stops the timer, once its play was set aside.
#[tauri::command]
pub fn clear_away_timer(db: State<'_, Arc<Database>>) -> Result<(), VaultimeError> {
    away::clear(&db)
}

/// Saves the timed play as a Manual session and stops the timer, both or
/// neither. `launcher` is `steam` when Steam counted the play too.
#[tauri::command]
pub async fn save_away_play(
    db: State<'_, Arc<Database>>,
    game_id: String,
    started_at: String,
    runtime_ms: i64,
    reason: String,
    launcher: Option<String>,
) -> Result<Session, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&db)?;
        away::save(
            &db,
            &game_id,
            &started_at,
            runtime_ms,
            &reason,
            launcher.as_deref(),
        )
    })
    .await
}

/// Adds play Vaultime did not see, labeled Manual. `launcher` is `steam`
/// when Steam counted the play too.
#[tauri::command]
pub async fn add_manual_session(
    db: State<'_, Arc<Database>>,
    game_id: String,
    started_at: String,
    runtime_ms: i64,
    reason: String,
    launcher: Option<String>,
) -> Result<Session, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&db)?;
        corrections::add_manual_session_here(
            &db,
            &game_id,
            &started_at,
            runtime_ms,
            &reason,
            launcher.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn list_session_notes(app: AppHandle) -> Result<Vec<SessionNote>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        annotations::list_session_notes(&db)
    })
    .await
}

/// The Steam screenshots taken during each of these sessions that this PC recorded.
#[tauri::command]
pub async fn session_screenshots(
    app: AppHandle,
    session_ids: Vec<String>,
) -> Result<Vec<SessionScreenshots>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        screenshots::for_sessions(
            &db,
            &ledger::this_device()?,
            &session_ids,
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
}

/// One Steam screenshot in full, as a data URL.
#[tauri::command]
pub async fn steam_screenshot(app_id: String, file: String) -> Result<String, VaultimeError> {
    on_blocking_pool(move || screenshots::picture(&app_id, &file)).await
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
