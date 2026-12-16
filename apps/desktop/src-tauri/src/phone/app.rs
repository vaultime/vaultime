// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone's window: its plugins, its start on the process's core and
//! what the page says about that start.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use tauri::{AppHandle, Emitter, Manager, Wry};

use super::shared::{CORE, Opened};
use super::side::{self, PhoneSide};
use super::usage::Plugins;
use super::{bars, documents, network, notices, usage};
use crate::AppContext;
use crate::appearance::BackgroundStore;
use crate::boot::{self, StartNotice};
use crate::commands::on_blocking_pool;
use crate::constants::{LIBRARY_CHANGED_EVENT, PAIRING_CHANGED_EVENT};
use crate::db::connection::Database;
use crate::discovery::auto::FoundGames;
use crate::error::VaultimeError;
use crate::pairing::device::Local;
use crate::tracking::engine::TrackingEngine;
use crate::tracking::live::LiveSessions;

/// How the start went, until the page has told the player.
pub(crate) struct Start {
    app_dir: Option<PathBuf>,
    notice: Mutex<Option<StartNotice>>,
}

pub(crate) fn builder(log: tauri::plugin::TauriPlugin<Wry>) -> tauri::Builder<Wry> {
    tauri::Builder::default()
        .plugin(logger())
        .plugin(log)
        .plugin(bars::plugin())
        .plugin(documents::plugin())
        .plugin(network::plugin())
        .plugin(notices::plugin())
        .plugin(usage::plugin())
        .setup(setup)
}

/// Sets the process's logger up before the other plugins, see
/// `logs::attach`.
fn logger() -> tauri::plugin::TauriPlugin<Wry> {
    tauri::plugin::Builder::new("phone-log")
        .setup(|app, _| {
            crate::logs::attach(&app.path().app_log_dir()?, crate::logs::Style::Phone);
            Ok(())
        })
        .build()
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // The window put the app's context into ndk-context, which work in the
    // background in the same process never touches.
    #[cfg(target_os = "android")]
    {
        let context = ndk_context::android_context();
        // SAFETY: the window put the process's own VM and a global
        // reference to the application into ndk-context, which hold for as
        // long as the process runs.
        unsafe { super::android::prepare(context.vm(), context.context()) };
    }
    documents::sweep(app.handle());
    let start = match app.path().app_data_dir() {
        Ok(app_dir) => Start {
            notice: Mutex::new(open_core(app.handle(), &app_dir, false)),
            app_dir: Some(app_dir),
        },
        Err(error) => {
            let message = format!("Vaultime could not find its data folder. {error}");
            log::error!("{message}");
            Start {
                app_dir: None,
                notice: Mutex::new(Some(StartNotice::Stopped { message })),
            }
        }
    };
    app.manage(start);
    Ok(())
}

/// Takes the process's core, which opens it where nothing did yet, and
/// runs the window on it, or says why it cannot.
fn open_core(app: &AppHandle, app_dir: &Path, restore: bool) -> Option<StartNotice> {
    match CORE.open_asking(app_dir, restore) {
        Ok((core, restored)) => {
            run(app, &core);
            restored.map(|note| StartNotice::Restored { note })
        }
        Err(notice) => {
            if let StartNotice::Stopped { message } = &notice {
                log::error!("{message}");
            }
            Some(notice)
        }
    }
}

fn run(app: &AppHandle, core: &Opened) {
    core.note_window();
    let database = Arc::clone(&core.database);
    boot::start_automatic_backups(Arc::clone(&database), core.assets(), core.context.clone());
    boot::start_key_retries(app.clone(), Arc::clone(&database));
    boot::start_backfills(app.clone(), Arc::clone(&database), core.assets());
    // After the pairing is managed, which the read syncs with.
    manage(app, core);
    start_reading(app.clone(), Arc::clone(&database), core.context.clone());
    // Nothing runs live, so running and found games stay empty.
    app.manage(TrackingEngine::idle());
    app.manage(Arc::new(LiveSessions::default()));
    app.manage(FoundGames::default());
    boot::start_upkeep(app.clone(), database);
}

/// Hands the database, the artwork, the backgrounds, the context and the
/// pairing to the commands. The pairing asks the plugins for the network at
/// home and tells the pages when a merge brought play in and when a sync
/// was noted.
fn manage(app: &AppHandle, core: &Opened) {
    let (merged, noted) = (app.clone(), app.clone());
    app.manage(core.local(
        Arc::new(Plugins(app.clone())),
        Box::new(move || {
            let _ = merged.emit(LIBRARY_CHANGED_EVENT, ());
        }),
        Box::new(move || {
            let _ = noted.emit(PAIRING_CHANGED_EVENT, ());
        }),
    ));
    app.manage(core.context.clone());
    app.manage(Arc::clone(&core.database));
    app.manage(core.assets());
    app.manage(BackgroundStore::new(core.appearance_dir.clone()));
}

/// Says in the log whether usage access is on and reads the usage history
/// once, on a thread of its own so the page shows right away. Play it wrote
/// goes to the paired computers at once, as after every read.
fn start_reading(app: AppHandle, database: Arc<Database>, context: AppContext) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-usage".into())
        .spawn(move || {
            let plugins = Plugins(app.clone());
            match plugins.access() {
                Ok(granted) => log::info!("usage access is {}", if granted { "on" } else { "off" }),
                Err(error) => log::warn!("{error}"),
            }
            match side::read_now(&plugins, &database, &context) {
                Ok(read) if read.sessions > 0 => {
                    let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
                    sync_paired(&app);
                }
                Ok(_) => {}
                Err(error) => log::warn!("the usage history was not read: {error}"),
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start reading the usage history: {error}");
    }
}

/// Syncs with the computers this phone paired with, one after another.
/// Each host takes one sync at a time, so one the page asks for meanwhile
/// follows this one.
fn sync_paired(app: &AppHandle) {
    let Some(local) = app.try_state::<Arc<Local>>() else {
        return;
    };
    if let Err(error) = crate::pairing::device::sync_all(&local) {
        log::warn!("could not sync with the paired computers after the read: {error}");
    }
}

/// What the page tells the player before it shows the library. A start from
/// a backup is told once, a problem until it is solved. Off the main thread,
/// as it waits while `start_from_backup` restores.
#[tauri::command]
pub async fn get_start_notice(app: AppHandle) -> Result<Option<StartNotice>, VaultimeError> {
    on_blocking_pool(move || {
        let start = app.state::<Start>();
        let mut notice = start.notice.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(tell(&mut notice))
    })
    .await
}

/// Starts from the newest automatic backup, once the player agreed to.
#[tauri::command]
pub async fn start_from_backup(app: AppHandle) -> Result<Option<StartNotice>, VaultimeError> {
    on_blocking_pool(move || {
        let start = app.state::<Start>();
        let mut notice = start.notice.lock().unwrap_or_else(PoisonError::into_inner);
        if let (Some(StartNotice::Asks { .. }), Some(app_dir)) = (&*notice, &start.app_dir) {
            *notice = open_core(&app, app_dir, true);
        }
        Ok(tell(&mut notice))
    })
    .await
}

fn tell(notice: &mut Option<StartNotice>) -> Option<StartNotice> {
    if matches!(notice, Some(StartNotice::Restored { .. })) {
        notice.take()
    } else {
        notice.clone()
    }
}
