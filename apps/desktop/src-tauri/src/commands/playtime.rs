// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play time worked out for the pages, and playtime from before Vaultime.

use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;

use crate::constants::{RECENT_PLAY_MAX_DAYS, STEAM_SOURCE};
use crate::db::connection::Database;
use crate::db::models::EarlierPlaytime;
use crate::db::repo::earlier_playtime;
use crate::earlier;
use crate::error::VaultimeError;
use crate::playtime;
use crate::playtime::beside::StepsAsideHint;
use crate::playtime::journal::JournalWeek;
use crate::playtime::summaries::{MonthPlay, RecentPlay, YearPlay};
use crate::playtime::totals::{Bucket, LauncherPlay, PlayTotal};
use crate::tracking::live::LiveSessions;

fn parse_day(text: &str) -> Result<chrono::NaiveDate, VaultimeError> {
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|_| VaultimeError::Invalid(format!("not a date: {text}")))
}

/// Each game's play time per day, week, month, year or hour of the week,
/// from the local day `from` up to but not including `to`, both "2026-10-02".
#[tauri::command]
pub async fn get_play_totals(
    app: AppHandle,
    from: String,
    to: String,
    bucket: Bucket,
    game_id: Option<String>,
) -> Result<Vec<PlayTotal>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        playtime::totals::play_totals(
            &db,
            &live,
            &chrono::Local,
            parse_day(&from)?,
            parse_day(&to)?,
            bucket,
            game_id.as_deref(),
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
}

/// The journal's week from the local day `from`, a Monday, "2026-10-05".
#[tauri::command]
pub async fn get_journal_week(app: AppHandle, from: String) -> Result<JournalWeek, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        playtime::journal::journal_week(
            &db,
            &live,
            &chrono::Local,
            parse_day(&from)?,
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
}

/// The year `year` for the stats page.
#[tauri::command]
pub async fn get_year_play(app: AppHandle, year: i32) -> Result<YearPlay, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::summaries::year_play(
            &db,
            &live,
            &chrono::Local,
            year,
            playtime::summaries::today_of(&chrono::Local, now_ms),
            now_ms,
        )
    })
    .await
}

/// The month `month` of `year`, January as 1, for the stats page and the
/// recap of the journal. Refused for a month outside 1 to 12.
#[tauri::command]
pub async fn get_month_play(
    app: AppHandle,
    year: i32,
    month: u32,
) -> Result<MonthPlay, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::summaries::month_play(
            &db,
            &live,
            &chrono::Local,
            (year, month),
            playtime::summaries::today_of(&chrono::Local, now_ms),
            now_ms,
        )
    })
    .await
}

/// Every day with play up to today, for the stats page's all time view.
#[tauri::command]
pub async fn get_all_time_play(app: AppHandle) -> Result<YearPlay, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::summaries::all_time_play(
            &db,
            &live,
            &chrono::Local,
            playtime::summaries::today_of(&chrono::Local, now_ms),
            now_ms,
        )
    })
    .await
}

/// Each launcher's part of all the time played up to today, for the
/// library's view of a launcher.
#[tauri::command]
pub async fn get_launcher_play(app: AppHandle) -> Result<Vec<LauncherPlay>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::summaries::all_time_launchers(
            &db,
            &live,
            &chrono::Local,
            playtime::summaries::today_of(&chrono::Local, now_ms),
            now_ms,
        )
    })
    .await
}

/// The last `days` local days of play, today included, for the library.
#[tauri::command]
pub async fn get_recent_play(app: AppHandle, days: u32) -> Result<RecentPlay, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::summaries::recent_play(
            &db,
            &live,
            &chrono::Local,
            days.min(RECENT_PLAY_MAX_DAYS),
            playtime::summaries::today_of(&chrono::Local, now_ms),
            now_ms,
        )
    })
    .await
}

/// Where the first play lies, of all or of the game `game_id` as shown, so
/// a page reaches back to the year it lies in.
#[tauri::command]
pub async fn get_first_play(
    app: AppHandle,
    game_id: Option<String>,
) -> Result<Option<String>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let live = app.state::<Arc<LiveSessions>>();
        let now_ms = chrono::Utc::now().timestamp_millis();
        playtime::totals::first_play(&db, &live, game_id.as_deref(), now_ms)
    })
    .await
}

/// Why a game's page should suggest that it counts only while no other game
/// runs, or None.
#[tauri::command]
pub async fn get_steps_aside_hint(
    app: AppHandle,
    game_id: String,
) -> Result<Option<StepsAsideHint>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        playtime::beside::steps_aside_hint(
            &db,
            &game_id,
            &crate::integrity::ledger::this_device()?,
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
}

/// Playtime from before Vaultime, per game the library shows.
#[tauri::command]
pub async fn list_earlier_playtime(app: AppHandle) -> Result<Vec<EarlierPlaytime>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        earlier::shown_earlier_playtime(&db)
    })
    .await
}

/// What an import from Steam would add, without storing anything.
#[tauri::command]
pub async fn preview_steam_playtime(
    app: AppHandle,
) -> Result<earlier::SteamPlaytimePreview, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        earlier::preview_steam(&db)
    })
    .await
}

#[tauri::command]
pub async fn import_steam_playtime(
    app: AppHandle,
) -> Result<earlier::SteamPlaytimePreview, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        earlier::import_steam(&db)
    })
    .await
}

/// Removes all playtime imported from Steam. Returns how many games had some.
#[tauri::command]
pub fn remove_steam_playtime(db: State<'_, Arc<Database>>) -> Result<usize, VaultimeError> {
    earlier_playtime::clear_earlier_playtime(&db, STEAM_SOURCE)
}
