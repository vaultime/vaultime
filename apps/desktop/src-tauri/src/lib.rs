// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tauri application setup and command registration.

/// What messages call devices that keep playtime in general and the other
/// ones, which may be PCs beside a Mac too: a PC on a desktop, and a device
/// on Android, which may be a phone, a tablet or a Chromebook. The pages say
/// the same with `ANY_DEVICE` in `lib/platform.ts`.
#[cfg(not(target_os = "android"))]
macro_rules! any_device {
    () => {
        "PC"
    };
}
#[cfg(target_os = "android")]
macro_rules! any_device {
    () => {
        "device"
    };
}

/// What messages call the device they run on: a Mac on macOS, else as
/// `any_device!()`. The pages say the same with `DEVICE`.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
macro_rules! device {
    () => {
        "PC"
    };
}
#[cfg(target_os = "macos")]
macro_rules! device {
    () => {
        "Mac"
    };
}
#[cfg(target_os = "android")]
macro_rules! device {
    () => {
        "device"
    };
}

pub mod appearance;
#[cfg(target_os = "linux")]
mod appimage;
pub mod assets;
pub mod backup;
pub mod boot;
mod check_symbols;
pub mod cloud;
pub mod color;
#[cfg(desktop)]
mod command_lane;
pub mod commands;
pub mod constants;
mod core_lock;
pub mod credentials;
pub mod db;
#[cfg(desktop)]
mod desktop;
pub mod discovery;
pub mod earlier;
pub mod error;
pub mod export;
#[cfg(target_os = "linux")]
mod game_mode;
pub mod hex;
pub mod integrity;
#[cfg(target_os = "linux")]
pub mod launcher_icon;
pub mod library;
pub mod logs;
#[cfg(desktop)]
mod main_thread;
pub mod pairing;
pub mod paths;
// The phone app, whose core is tested on every platform.
#[cfg(any(mobile, test))]
mod phone;
// What the phone asks of its file picker, tested on every platform.
#[cfg(any(mobile, test))]
mod picked;
pub mod platform;
pub mod playtime;
pub mod recovery;
pub mod screenshots;
pub mod secure_storage;
pub mod share;
#[cfg(windows)]
pub mod shortcut_icon;
#[cfg(desktop)]
pub mod status;
pub mod tracking;
#[cfg(desktop)]
pub mod tray;
pub mod updates;
#[cfg(desktop)]
mod webview_process;
#[cfg(desktop)]
pub mod window_look;
#[cfg(desktop)]
pub mod window_paint;
#[cfg(windows)]
mod window_rebuild;
#[cfg(desktop)]
pub mod window_size;

#[cfg(test)]
mod perf;
#[cfg(test)]
mod test_support;

use std::path::PathBuf;

use tauri::{Manager, RunEvent};

use assets::AssetManager;
use constants::ART_SCHEME;
use tracking::engine::TrackingEngine;

#[derive(Debug, Clone)]
pub struct AppContext {
    pub app_dir: PathBuf,
    /// The id this device started as. A restore that takes over another PC
    /// changes it while Vaultime runs, so what runs later asks
    /// `integrity::ledger::this_device`.
    pub device_id: String,
    pub app_version: String,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    boot::log_panics();
    let context = tauri::generate_context!();
    #[cfg(desktop)]
    let builder = {
        desktop::before_tauri(&context.config().identifier);
        desktop::builder(logs::plugin())
    };
    #[cfg(mobile)]
    let builder = phone::app::builder(logs::plugin());
    // Off the window's thread, where Tauri would run every command that is
    // not async. Android runs those on the webview's thread for requests.
    #[cfg(desktop)]
    let (commands, quit_wait) =
        command_lane::invoke_handler(command_handler()).unwrap_or_else(|error| {
            desktop::fatal(&format!(
                "Vaultime could not start the thread that runs what its window asks for. {error}"
            ))
        });
    #[cfg(mobile)]
    let commands = command_handler();
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        // Cached artwork, served from the disk instead of sent as text.
        .register_asynchronous_uri_scheme_protocol(ART_SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let assets = app.try_state::<AssetManager>();
                let cache_dir = assets.as_ref().map(|assets| assets.cache_dir());
                responder.respond(assets::art::respond(cache_dir, request.uri().path()));
            });
        })
        .invoke_handler(commands)
        .build(context)
        .expect("error while building Vaultime");
    #[cfg(desktop)]
    app.manage(quit_wait);
    #[cfg(target_os = "macos")]
    let app = desktop::launch_out_of_sight(app);
    app.run(|app, event| {
        // The window goes to come back once its webview is gone for good.
        #[cfg(windows)]
        if let RunEvent::ExitRequested { code, api, .. } = &event
            && window_rebuild::keeps_running(app, *code)
        {
            api.prevent_exit();
        }
        if let RunEvent::Exit = event {
            // A start from now on waits for the lock this quit holds, see
            // `core_lock`, instead of being handed to this Vaultime as it ends.
            // Then the changes the page sent before the quit are stored.
            #[cfg(desktop)]
            {
                core_lock::mark_quit();
                tauri_plugin_single_instance::destroy(app);
                command_lane::wait_at_quit(app);
            }
            // A notice to quit did all three already, see `desktop::quit`,
            // which leaves them nothing to do, as a second `destroy` finds
            // no name and the lane is waited for once, but the window's last
            // close and a restart come here first.
            if let Some(engine) = app.try_state::<TrackingEngine>() {
                engine.shutdown();
            }
            boot::back_up_on_quit(app);
        }
        // The Dock icon, or opening Vaultime again in the Finder, asks
        // the running app to reopen and starts no second instance.
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            tray::show_main_window(app, tray::ShowCause::MacReopen);
        }
    });
}

/// Every command the page may call.
#[expect(clippy::too_many_lines, reason = "one line per command")]
fn command_handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::app::get_app_version,
        commands::app::get_device_id,
        commands::app::updates_managed_by,
        commands::app::newer_release,
        #[cfg(desktop)]
        commands::app::open_log_folder,
        #[cfg(target_os = "macos")]
        commands::backups::open_privacy_settings,
        #[cfg(mobile)]
        commands::app::save_logs,
        commands::app::is_development_build,
        commands::pcs::get_this_pc,
        commands::pcs::rename_this_pc,
        commands::pcs::unlock_ledger_key,
        commands::pcs::sign_with_new_key,
        commands::pcs::list_devices,
        commands::pcs::list_shared_play,
        commands::games::list_game_links,
        commands::games::link_game,
        commands::pcs::preview_merge,
        commands::pcs::merge_backup,
        commands::cloud::check_cloud_server,
        commands::cloud::trust_server_certificate,
        commands::account::cloud_account,
        commands::account::cloud_sign_up,
        commands::account::cloud_sign_in,
        commands::account::cloud_recover,
        commands::account::cloud_change_password,
        commands::account::cloud_new_recovery_key,
        commands::account::cloud_save_recovery_key,
        commands::account::cloud_describe_device,
        commands::account::cloud_old_account,
        commands::account::cloud_pending,
        commands::account::cloud_finish,
        commands::account::cloud_finish_quietly,
        commands::account::cloud_move_old_account,
        commands::account::cloud_sign_out,
        commands::account::cloud_delete_account,
        commands::link::cloud_open_link,
        commands::link::cloud_link_status,
        commands::link::cloud_approve_link,
        commands::link::cloud_close_link,
        commands::link::cloud_scan_code,
        commands::link::cloud_join_link,
        commands::link::cloud_claim_link,
        commands::pairing::pairing_devices,
        #[cfg(desktop)]
        commands::pairing::pairing_open,
        #[cfg(desktop)]
        commands::pairing::pairing_status,
        #[cfg(desktop)]
        commands::pairing::pairing_answer,
        #[cfg(desktop)]
        commands::pairing::pairing_close,
        commands::pairing::pairing_cancel_join,
        commands::pairing::pairing_scan_code,
        commands::pairing::pairing_join_scanned,
        commands::pairing::pairing_join_typed,
        commands::pairing::pairing_sync,
        commands::pairing::pairing_sync_all,
        commands::pairing::pairing_remove,
        commands::pairing::pairing_forget,
        commands::pairing::pairing_unlock,
        commands::pairing::pairing_preview_merge,
        commands::pairing::pairing_merge,
        commands::pairing::pairing_discard_merge,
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
        commands::playtime::get_launcher_play,
        commands::playtime::get_recent_play,
        commands::playtime::get_first_play,
        commands::playtime::get_steps_aside_hint,
        commands::games::set_game_steps_aside,
        commands::games::get_folder_match,
        commands::games::set_game_favorite,
        commands::discovery::list_ignored_programs,
        commands::discovery::list_seen_games,
        commands::discovery::ignore_program,
        commands::discovery::allow_program,
        commands::sessions::get_notable_events_for_game,
        commands::sessions::get_notable_events_for_sessions,
        commands::backups::list_backup_snapshots,
        commands::backups::get_auto_backup_folder,
        commands::backups::export_local_backup,
        commands::backups::export_backup_file,
        commands::backups::record_saved_backup,
        commands::backups::inspect_local_backup,
        commands::backups::import_local_backup,
        commands::sync_folder::get_sync_folder,
        commands::sync_folder::set_sync_folder,
        commands::sync_folder::sync_folder_key_state,
        commands::sync_folder::sync_folder_step_runs,
        commands::sync_folder::unlock_sync_folder_key,
        commands::sync_folder::let_go_of_sync_folder_pick,
        commands::sync_folder::open_sync_folder_with_recovery_key,
        commands::sync_folder::change_sync_folder_key,
        commands::sync_folder::open_sync_folder_with_account,
        commands::sync_folder::encrypt_sync_folder,
        commands::sync_folder::delete_sync_folder_plain_backups,
        commands::sync_folder::offer_sync_folder_code,
        commands::sync_folder::look_at_sync_folder_code,
        commands::sync_folder::let_in_sync_folder_pc,
        commands::sync_folder::end_sync_folder_code,
        commands::sync_folder::take_sync_folder_code,
        commands::sync_folder::wait_for_sync_folder_key,
        commands::sync_folder::stop_waiting_for_sync_folder_key,
        commands::sync_folder::confirm_sync_folder_recovery_key,
        commands::sync_folder::save_sync_folder_recovery_key,
        commands::sync_folder::list_sync_folder_pcs,
        commands::sync_folder::preview_sync_merge,
        commands::sync_folder::merge_sync_backup,
        commands::sync_folder::discard_sync_merge,
        commands::sync_folder::merge_due_sync_backups,
        commands::sync_folder::inspect_sync_backup,
        commands::sync_folder::restore_sync_backup,
        commands::cloud::discard_cloud_merge,
        commands::cloud::cloud_backups,
        commands::cloud::cloud_delete_backup,
        commands::cloud::cloud_devices,
        commands::cloud::cloud_remove_device,
        commands::cloud::cloud_storage,
        commands::cloud::cloud_upload,
        commands::cloud::cloud_restore,
        commands::cloud::cloud_pcs,
        commands::cloud::cloud_preview_merge,
        commands::cloud::cloud_merge,
        commands::cloud::cloud_merge_due,
        commands::cloud::cloud_back_up_if_due,
        commands::cloud::cloud_reclaim_pc,
        commands::app::list_settings,
        commands::app::set_setting,
        commands::app::get_tracking_diagnostics,
        #[cfg(desktop)]
        commands::window::tray_status,
        #[cfg(desktop)]
        commands::window::login_item,
        #[cfg(target_os = "macos")]
        commands::window::open_login_items,
        #[cfg(desktop)]
        commands::window::get_window_size,
        #[cfg(desktop)]
        commands::window::set_window_size,
        #[cfg(desktop)]
        commands::window::protect_window,
        #[cfg(desktop)]
        commands::window::window_show_waiting,
        #[cfg(desktop)]
        commands::window::window_painted,
        commands::discovery::discover_games,
        commands::discovery::discover_steam_games,
        commands::discovery::discover_launcher_games,
        commands::discovery::get_default_scan_paths,
        commands::discovery::import_discovered_games,
        commands::discovery::list_found_games,
        commands::discovery::keep_added_games,
        commands::discovery::link_added_game,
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
        commands::sessions::save_away_play,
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
        #[cfg(desktop)]
        window_look::set_window_look,
        #[cfg(mobile)]
        phone::bars::set_window_look,
        #[cfg(mobile)]
        phone::bars::protect_window,
        #[cfg(mobile)]
        phone::app::get_start_notice,
        #[cfg(mobile)]
        phone::app::start_from_backup,
        #[cfg(mobile)]
        phone::usage::usage_access,
        #[cfg(mobile)]
        phone::usage::open_usage_access,
        #[cfg(mobile)]
        phone::usage::open_app_info,
        #[cfg(mobile)]
        phone::usage::pauses_when_unused,
        #[cfg(mobile)]
        phone::usage::open_pause_settings,
        #[cfg(mobile)]
        phone::usage::read_usage,
        #[cfg(mobile)]
        phone::usage::hide_clock_guess,
        #[cfg(mobile)]
        phone::usage::list_phone_apps,
        #[cfg(mobile)]
        phone::usage::add_phone_games,
        #[cfg(mobile)]
        phone::network::may_reach_server,
        #[cfg(mobile)]
        phone::network::allow_server,
        #[cfg(mobile)]
        phone::network::may_reach_home,
        #[cfg(mobile)]
        phone::network::allow_home,
        #[cfg(mobile)]
        phone::network::open_app_settings,
        #[cfg(mobile)]
        phone::notices::android_notices,
        #[cfg(mobile)]
        phone::documents::stage_document,
        #[cfg(mobile)]
        phone::documents::save_document,
        #[cfg(mobile)]
        phone::documents::open_document,
        #[cfg(mobile)]
        phone::documents::discard_document,
        #[cfg(mobile)]
        phone::documents::remove_unsaved_document,
    ]
}
