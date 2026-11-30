// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tauri application setup and command registration.

pub mod appearance;
pub mod assets;
pub mod backup;
pub mod boot;
pub mod commands;
pub mod constants;
pub mod db;
mod desktop;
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

use std::path::PathBuf;

use log::LevelFilter;
use tauri::{Manager, RunEvent, WindowEvent};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

use assets::AssetManager;
use constants::{ART_SCHEME, LOG_FILES_KEPT, LOG_MAX_FILE_BYTES};
use tracking::engine::TrackingEngine;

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
        .setup(desktop::setup)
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
                boot::back_up_on_quit(app);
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
