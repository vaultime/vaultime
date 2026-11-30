// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tauri application setup and command registration.

pub mod appearance;
pub mod assets;
pub mod backup;
pub mod commands;
pub mod constants;
pub mod db;
pub mod discovery;
pub mod earlier;
pub mod error;
pub mod export;
pub mod hex;
pub mod integrity;
#[cfg(target_os = "linux")]
pub mod launcher_icon;
pub mod library;
pub mod paths;
pub mod platform;
pub mod playtime;
pub mod recovery;
pub mod screenshots;
pub mod secure_storage;
pub mod share;
#[cfg(windows)]
pub mod shortcut_icon;
pub mod tracking;
pub mod tray;
pub mod updates;
pub mod window_look;
pub mod window_size;

#[cfg(test)]
mod perf;
#[cfg(test)]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use log::{LevelFilter, info};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

use appearance::BackgroundStore;
use assets::AssetManager;
use constants::{
    APPEARANCE_DIR, ART_SCHEME, ASSET_CACHE_DIR, AUTO_BACKUP_CHECK_INTERVAL, AUTO_BACKUP_INTERVAL,
    DATABASE_FILE, DEVICE_ID_FILE, LIBRARY_CHANGED_EVENT, LOG_FILES_KEPT, LOG_MAX_FILE_BYTES,
};
use db::connection::Database;
use db::repo::devices;
use recovery::Stop;
use tracking::engine::TrackingEngine;
use tracking::live::LiveSessions;

#[derive(Debug, Clone)]
pub struct AppContext {
    pub app_dir: PathBuf,
    pub device_id: String,
    pub app_version: String,
}

pub fn run() {
    tauri::Builder::default()
        // Must be registered first. A second instance would track every game twice.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A login item that starts a second time stays out of sight, as
            // the first start does.
            if !args.iter().any(|arg| arg == tray::MINIMIZED_ARG) {
                tray::show_main_window(app);
            }
        }))
        .plugin(log_plugin())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg(tray::MINIMIZED_ARG)
                .build(),
        )
        .setup(setup)
        // Cached artwork, served from the disk instead of sent as text.
        .register_asynchronous_uri_scheme_protocol(ART_SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let assets = app.try_state::<AssetManager>();
                let cache_dir = assets.as_ref().map(|assets| assets.cache_dir());
                responder.respond(assets::art::respond(cache_dir, request.uri().path()));
            });
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::CloseRequested { api, .. }
                    if tray::close_to_tray(window.app_handle()) =>
                {
                    api.prevent_close();
                    tray::put_main_window_away(window.app_handle());
                }
                WindowEvent::Resized(_) => window_size::on_main_resized(window.app_handle()),
                _ => {}
            }
        })
        .invoke_handler(command_handler())
        .build(tauri::generate_context!())
        .expect("error while building Vaultime")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(engine) = app.try_state::<TrackingEngine>() {
                    engine.shutdown();
                }
                back_up_on_quit(app);
            }
        });
}

/// Logs to the console and to rotated files in the app's log folder.
fn log_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_log::Builder::new()
        .level(LevelFilter::Info)
        .targets([
            Target::new(TargetKind::Stdout),
            Target::new(TargetKind::LogDir { file_name: None }),
        ])
        .max_file_size(LOG_MAX_FILE_BYTES)
        .rotation_strategy(RotationStrategy::KeepSome(LOG_FILES_KEPT))
        .build()
}

/// Every command the page may call.
#[expect(clippy::too_many_lines, reason = "one line per command")]
fn command_handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::app::get_app_version,
        commands::app::get_device_id,
        commands::app::updates_managed_by,
        commands::app::get_backup_device_id,
        commands::app::is_development_build,
        commands::pcs::get_this_pc,
        commands::pcs::rename_this_pc,
        commands::pcs::list_devices,
        commands::games::list_game_links,
        commands::games::link_game,
        commands::pcs::preview_merge,
        commands::pcs::merge_backup,
        commands::cloud::load_cloud_session_secure,
        commands::cloud::has_cloud_backup_key_secure,
        commands::cloud::store_cloud_session_secure,
        commands::cloud::clear_cloud_session_secure,
        commands::cloud::store_cloud_backup_key_secure,
        commands::cloud::clear_cloud_backup_key_secure,
        commands::cloud::check_cloud_server,
        commands::cloud::seal_pc_name,
        commands::cloud::open_pc_names,
        commands::cloud::cloud_request,
        commands::games::list_games,
        commands::games::create_game,
        commands::games::update_game,
        commands::games::delete_game,
        commands::games::list_game_assets,
        commands::games::list_preferred_game_assets,
        commands::games::get_cover_data_urls,
        commands::games::scan_game_assets,
        commands::games::open_artwork_file,
        commands::games::open_game_asset_source,
        commands::games::import_game_asset,
        commands::games::crop_game_asset,
        commands::games::delete_game_asset,
        commands::games::set_preferred_game_asset,
        commands::sessions::list_sessions,
        commands::sessions::get_active_sessions,
        commands::sessions::get_library_revision,
        commands::playtime::get_play_totals,
        commands::playtime::get_journal_week,
        commands::playtime::get_year_play,
        commands::playtime::get_all_time_play,
        commands::playtime::get_recent_play,
        commands::playtime::get_steps_aside_hint,
        commands::games::set_game_steps_aside,
        commands::games::get_folder_match,
        commands::games::set_game_favorite,
        commands::discovery::list_ignored_programs,
        commands::discovery::list_seen_games,
        commands::discovery::ignore_program,
        commands::discovery::allow_program,
        commands::sessions::get_notable_events_for_game,
        commands::backups::list_backup_snapshots,
        commands::backups::get_auto_backup_folder,
        commands::backups::export_local_backup,
        commands::backups::inspect_local_backup,
        commands::backups::import_local_backup,
        commands::sync_folder::get_sync_folder,
        commands::sync_folder::set_sync_folder,
        commands::sync_folder::list_sync_folder_pcs,
        commands::sync_folder::preview_sync_merge,
        commands::sync_folder::merge_sync_backup,
        commands::sync_folder::discard_sync_merge,
        commands::sync_folder::merge_due_sync_backups,
        commands::sync_folder::inspect_sync_backup,
        commands::sync_folder::restore_sync_backup,
        commands::cloud::upload_remote_backup,
        commands::cloud::restore_remote_backup,
        commands::cloud::list_cloud_pcs,
        commands::cloud::preview_cloud_merge,
        commands::cloud::merge_cloud_backup,
        commands::cloud::discard_cloud_merge,
        commands::cloud::merge_due_cloud_backups,
        commands::app::list_settings,
        commands::app::set_setting,
        commands::app::get_tracking_diagnostics,
        commands::app::tray_status,
        commands::app::get_window_size,
        commands::app::set_window_size,
        commands::discovery::discover_games,
        commands::discovery::discover_steam_games,
        commands::discovery::discover_launcher_games,
        commands::discovery::get_default_scan_paths,
        commands::discovery::import_discovered_games,
        commands::discovery::list_found_games,
        commands::discovery::remember_offered_games,
        commands::playtime::list_earlier_playtime,
        commands::sessions::export_sessions,
        commands::app::save_share_image,
        commands::sessions::trim_session,
        commands::sessions::session_screenshots,
        commands::sessions::steam_screenshot,
        commands::sessions::preview_trim,
        commands::sessions::discard_session,
        commands::sessions::add_manual_session,
        commands::sessions::get_away_timer,
        commands::sessions::start_away_timer,
        commands::sessions::clear_away_timer,
        commands::games::list_status_changes,
        commands::games::set_game_status,
        commands::sessions::list_session_notes,
        commands::sessions::set_session_note,
        commands::playtime::preview_steam_playtime,
        commands::playtime::import_steam_playtime,
        commands::playtime::remove_steam_playtime,
        appearance::get_background_image,
        appearance::set_background_image,
        appearance::set_background_from_game,
        appearance::clear_background_image,
        window_look::set_window_look,
    ]
}

const DIALOG_TITLE: &str = "Vaultime";
const RESTORE: &str = "Restore the backup";
const QUIT: &str = "Quit";

/// Says why Vaultime cannot start and quits. Nothing runs yet at this point,
/// so quitting leaves nothing half done.
fn fatal(message: &str) -> ! {
    log::error!("{message}");
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title(DIALOG_TITLE)
        .set_description(message)
        .set_buttons(MessageButtons::Ok)
        .show();
    std::process::exit(1);
}

fn tell(note: &str) {
    MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title(DIALOG_TITLE)
        .set_description(note)
        .set_buttons(MessageButtons::Ok)
        .show();
}

/// Opens the database, or quits with a message when it does not open and
/// the player does not start from a backup.
fn open_database(context: &AppContext, assets: &AssetManager, db_path: &Path) -> Database {
    match recovery::open_database(context, assets, db_path, ask_to_restore) {
        Ok((database, restored)) => {
            if let Some(note) = restored {
                tell(&note);
            }
            database
        }
        Err(Stop::Declined) => std::process::exit(1),
        Err(Stop::Fatal(message)) => fatal(&message),
    }
}

/// Asks whether to start from `backup`. True when the player agreed.
fn ask_to_restore(reason: &str, backup: &Path) -> bool {
    let answer = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(DIALOG_TITLE)
        .set_description(recovery::restore_question(reason, backup))
        .set_buttons(MessageButtons::OkCancelCustom(RESTORE.into(), QUIT.into()))
        .show();
    // Linux answers Ok for the first of two custom buttons.
    match answer {
        MessageDialogResult::Ok => true,
        MessageDialogResult::Custom(label) => label == RESTORE,
        _ => false,
    }
}

/// Writes panics to the log file as well. Release builds on Windows have no
/// console, where the default hook prints them.
fn log_panics() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        log::error!("thread {} {info}", thread.name().unwrap_or("unnamed"));
        default_hook(info);
    }));
}

/// Opens the database, registers this device, starts tracking and creates the tray.
fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    log_panics();
    let app_dir = app.path().app_data_dir().unwrap_or_else(|error| {
        fatal(&format!("Vaultime could not find its data folder. {error}"))
    });
    let asset_cache_dir = app_dir.join(ASSET_CACHE_DIR);
    let appearance_dir = app_dir.join(APPEARANCE_DIR);
    fs::create_dir_all(&asset_cache_dir).unwrap_or_else(|error| {
        fatal(&format!(
            "Vaultime could not create its data folder {}. {error}",
            asset_cache_dir.display()
        ))
    });

    backup::sweep(&app_dir);
    let db_path = app_dir.join(DATABASE_FILE);
    let first_start = !db_path.exists();
    let device_id = device_id(&app_dir, !first_start);
    // Before the database opens, as a restore at start checks sessions with it.
    integrity::ledger::load_key(&app_dir, &device_id).unwrap_or_else(|error| {
        fatal(&format!(
            "Vaultime could not load the key of this PC's ledger. {}",
            error.user_message()
        ))
    });
    let platform = std::env::consts::OS.to_string();
    let version = env!("CARGO_PKG_VERSION").to_string();
    let context = AppContext {
        app_dir,
        device_id: device_id.clone(),
        app_version: version.clone(),
    };
    let database = Arc::new(open_database(
        &context,
        &AssetManager::new(asset_cache_dir.clone()),
        &db_path,
    ));
    app.manage(window_look::WindowLookState::load(&database));

    let started = devices::ensure_device(&database, &device_id, &platform, &version)
        .and_then(|_| integrity::ledger::key_id())
        .and_then(|key_id| {
            let pc_name = hostname::get().map_or_else(
                |_| platform.clone(),
                |name| name.to_string_lossy().into_owned(),
            );
            devices::describe_this_device(&database, &device_id, &key_id, &pc_name)
        });
    if let Err(error) = started {
        fatal(&format!(
            "Vaultime could not register this PC in its database. {}",
            error.user_message()
        ));
    }
    info!("device registered: {device_id} ({platform} v{version})");
    match database.with_transaction(|conn| integrity::ledger::begin_if_empty(conn, "first_start")) {
        Ok(Some(count)) => info!("the ledger of this PC began with {count} sessions"),
        Ok(None) => {}
        Err(error) => log::warn!("the ledger of this PC did not begin: {error}"),
    }

    let upkeep_database = Arc::clone(&database);
    let live = Arc::new(LiveSessions::default());
    let engine = TrackingEngine::start(Arc::clone(&database), device_id.clone(), Arc::clone(&live));

    app.manage(context);
    start_automatic_backups(
        Arc::clone(&database),
        AssetManager::new(asset_cache_dir.clone()),
        app.state::<AppContext>().inner().clone(),
    );

    start_backfills(
        app.handle().clone(),
        Arc::clone(&database),
        AssetManager::new(asset_cache_dir.clone()),
    );

    app.manage(discovery::auto::FoundGames::default());
    discovery::auto::start(app.handle().clone(), Arc::clone(&database));

    // Earlier versions colored the shortcuts, and the launcher on Linux, in
    // the accent. Development builds never touched them.
    if !cfg!(debug_assertions) {
        #[cfg(windows)]
        shortcut_icon::restore(appearance_dir.clone());
        #[cfg(target_os = "linux")]
        launcher_icon::restore();
    }

    app.manage(database);
    app.manage(AssetManager::new(asset_cache_dir));
    app.manage(BackgroundStore::new(appearance_dir));
    app.manage(engine);
    app.manage(live);

    // New installs start with the system, so the first game of the day counts.
    // Later starts point a login item at this executable, so it never keeps
    // starting an older copy. Development builds leave the login items alone.
    if !cfg!(debug_assertions) {
        if first_start {
            enable_autostart(app.handle());
        } else {
            refresh_autostart(app.handle());
        }
    }

    // The window starts hidden and a login item leaves it out of sight.
    // Opening Vaultime again shows the window of this instance.
    // It takes its size while still hidden, so it never shows at another one.
    app.manage(tray::create(app.handle()));
    window_look::show_stored(app.handle());
    window_size::fit_main_window(app.handle(), true);
    if std::env::args().any(|arg| arg == tray::MINIMIZED_ARG) {
        tray::start_minimized(app.handle());
    } else {
        tray::show_main_window(app.handle());
    }
    // Last, as the window takes its size from the database.
    start_upkeep(app.handle().clone(), upkeep_database);

    Ok(())
}

/// Upkeep that can take seconds, on a thread of its own so the window shows
/// right away: the play slices once their counting changed, as after an
/// update, then the space of deleted rows given back. Each holds the
/// database while it runs, so the tracker and the pages wait for it and
/// never meet half of it.
fn start_upkeep(app: tauri::AppHandle, database: Arc<Database>) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-upkeep".into())
        .spawn(move || {
            match playtime::slices::ensure_current(&database) {
                Ok(0) => {}
                Ok(count) => {
                    info!("worked out the play slices of {count} sessions");
                    let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
                }
                Err(error) => log::warn!("play slices not built: {error}"),
            }
            if let Err(error) = db::upkeep::reclaim_space(&database) {
                log::warn!("database space not given back: {error}");
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start the upkeep: {error}");
    }
}

/// Work left from older versions and the artwork cache sweep, once per start
/// on a thread of its own. Existing Steam games pick up Steam's covers
/// without a manual scan.
fn start_backfills(app: tauri::AppHandle, database: Arc<Database>, assets: AssetManager) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-backfill".into())
        .spawn(move || {
            match assets::backfill_steam_covers(&database, &assets) {
                Ok(0) => {}
                Ok(count) => {
                    info!("scanned {count} Steam games for their covers");
                    let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
                }
                Err(error) => log::warn!("artwork backfill failed: {error}"),
            }
            match discovery::backfill_launcher_ids(&database) {
                Ok(0) => {}
                Ok(count) => info!("stored the launcher ids of {count} games"),
                Err(error) => log::warn!("launcher id backfill failed: {error}"),
            }
            match assets::sweep_cache(&database, &assets) {
                Ok(0) => {}
                Ok(count) => info!("removed {count} cached images no game uses"),
                Err(error) => log::warn!("artwork cache sweep failed: {error}"),
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start the backfills: {error}");
    }
}

/// Checks every `AUTO_BACKUP_CHECK_INTERVAL` whether the daily automatic
/// backup is due.
fn start_automatic_backups(database: Arc<Database>, assets: AssetManager, context: AppContext) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-auto-backup".into())
        .spawn(move || {
            loop {
                if let Err(error) =
                    backup::auto::back_up_if_due(&database, &assets, &context, AUTO_BACKUP_INTERVAL)
                {
                    log::warn!("automatic backup failed: {error}");
                }
                if let Err(error) = db::upkeep::optimize(&database) {
                    log::warn!("database statistics not refreshed: {error}");
                }
                std::thread::sleep(AUTO_BACKUP_CHECK_INTERVAL);
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start automatic backups: {error}");
    }
}

/// Quitting saves the day's play, unless the last backup is recent.
fn back_up_on_quit(app: &tauri::AppHandle) {
    let (Some(database), Some(assets), Some(context)) = (
        app.try_state::<Arc<Database>>(),
        app.try_state::<AssetManager>(),
        app.try_state::<AppContext>(),
    ) else {
        return;
    };
    if let Err(error) = backup::auto::back_up_on_quit(&database, &assets, &context) {
        log::warn!("automatic backup on quit failed: {error}");
    }
}

fn enable_autostart(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt;

    match app.autolaunch().enable() {
        Ok(()) => info!("new install, starts with the system from now on"),
        Err(error) => log::warn!("could not turn on starting with the system: {error}"),
    }
}

/// The login item stores the path of the executable that enabled it, which an
/// install to another folder leaves pointing at the old one.
fn refresh_autostart(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt;

    let autolaunch = app.autolaunch();
    if !autolaunch.is_enabled().unwrap_or(false) || turned_off_by_desktop(app) {
        return;
    }
    if let Err(error) = autolaunch.enable() {
        log::warn!("could not update the login item: {error}");
    }
}

/// Whether the desktop turned the login item off inside its file, which a
/// rewrite would undo. On Linux the item counts as on while its file exists.
#[cfg(target_os = "linux")]
fn turned_off_by_desktop(app: &tauri::AppHandle) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let entry = home
        .join(".config")
        .join("autostart")
        .join(format!("{}.desktop", app.package_info().name));
    fs::read_to_string(entry).is_ok_and(|entry| desktop_entry_off(&entry))
}

#[cfg(not(target_os = "linux"))]
fn turned_off_by_desktop(_app: &tauri::AppHandle) -> bool {
    false
}

/// Whether a desktop entry is switched off: with `Hidden`, as XFCE and KDE
/// do, or with a desktop's own `X-...-Autostart-enabled`, as GNOME,
/// Cinnamon and MATE do.
#[cfg(any(target_os = "linux", test))]
fn desktop_entry_off(entry: &str) -> bool {
    entry.lines().any(|line| {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let (key, value) = (key.trim(), value.trim());
        (key == "Hidden" && value.eq_ignore_ascii_case("true"))
            || (key.starts_with("X-")
                && key.ends_with("-Autostart-enabled")
                && value.eq_ignore_ascii_case("false"))
    })
}

/// Identifier for this PC, kept in a file next to the database. A backup
/// restored from another PC therefore never brings that PC's id along, and a
/// new hostname does not make a new device. Installs from before the file
/// keep their hostname, which their sessions already use.
fn device_id(app_dir: &Path, existing_install: bool) -> String {
    let path = app_dir.join(DEVICE_ID_FILE);
    if let Ok(saved) = fs::read_to_string(&path)
        && !saved.trim().is_empty()
    {
        return saved.trim().to_owned();
    }

    let id = existing_install
        .then(|| hostname::get().ok())
        .flatten()
        .map_or_else(
            || uuid::Uuid::new_v4().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
    if let Err(error) = fs::write(&path, &id) {
        log::warn!("could not save the device id: {error}");
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_created_once_and_kept() {
        let dir = crate::test_support::scratch("device-test");
        fs::create_dir_all(&dir).unwrap();

        let fresh = device_id(&dir, false);
        assert!(uuid::Uuid::parse_str(&fresh).is_ok());
        assert_eq!(device_id(&dir, true), fresh);

        fs::remove_file(dir.join(DEVICE_ID_FILE)).unwrap();
        let existing = device_id(&dir, true);
        assert_eq!(existing, hostname::get().unwrap().to_string_lossy());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tells_a_login_item_the_desktop_turned_off() {
        let entry = "[Desktop Entry]\nType=Application\nName=Vaultime\nExec=/usr/bin/vaultime --minimized\n";
        assert!(!desktop_entry_off(entry));
        for off in [
            "Hidden=true",
            "X-GNOME-Autostart-enabled=false",
            "X-MATE-Autostart-enabled = False",
        ] {
            assert!(desktop_entry_off(&format!("{entry}{off}\n")), "{off}");
        }
        assert!(!desktop_entry_off(&format!(
            "{entry}X-GNOME-Autostart-enabled=true\nHidden=false\n"
        )));
    }
}
