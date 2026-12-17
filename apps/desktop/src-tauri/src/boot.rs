// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The start every Vaultime shares, whatever it runs on: the data folder,
//! this device's id and ledger key, the database, and the work that keeps
//! them in shape.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use log::info;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::AppContext;
use crate::assets::{self, AssetManager};
use crate::constants::{
    APPEARANCE_DIR, ASSET_CACHE_DIR, AUTO_BACKUP_CHECK_INTERVAL, AUTO_BACKUP_INTERVAL,
    DATABASE_FILE, DEVICE_ID_FILE, DEVICE_KEY_FILE, DEVICE_KEY_PASSING_FILE, DEVICE_KEYS_FILE,
    LEDGER_KEY_CHANGED_EVENT, LEDGER_KEY_RETRY_INTERVAL, LIBRARY_CHANGED_EVENT,
    PLAY_SLICES_RETRY_INTERVAL, PLAY_SLICES_RETRY_INTERVAL_MAX,
};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::recovery::{self, Stop};
use crate::{backup, db, integrity, playtime};

/// What tells the pages that something changed, where pages run.
pub trait Tell: Send + Sync + 'static {
    /// Tells the pages of `event`.
    fn tell(&self, event: &str);
}

impl<R: Runtime> Tell for AppHandle<R> {
    fn tell(&self, event: &str) {
        let _ = self.emit(event, ());
    }
}

/// Tells nobody, where no pages run, as in the Steam Deck's Game Mode.
#[derive(Debug, Clone, Copy)]
pub struct Nobody;

impl Tell for Nobody {
    fn tell(&self, _event: &str) {}
}

/// What the start opened, for the shell that runs on top of it.
pub struct Core {
    pub context: AppContext,
    pub database: Arc<Database>,
    pub asset_cache_dir: PathBuf,
    pub appearance_dir: PathBuf,
    /// No database was there before this start.
    pub first_start: bool,
    /// What to tell the player after a start from an automatic backup.
    pub restored: Option<String>,
}

impl Core {
    pub fn assets(&self) -> AssetManager {
        AssetManager::new(self.asset_cache_dir.clone())
    }

    /// Hands the database, the artwork, the backgrounds, the context and
    /// the pairing to the commands.
    #[cfg(desktop)]
    pub fn manage<R: Runtime>(self, app: &AppHandle<R>) {
        app.manage(crate::pairing::device::Local::new(
            app,
            Arc::clone(&self.database),
            self.assets(),
            self.context.clone(),
            Arc::default(),
        ));
        app.manage(self.context);
        app.manage(self.database);
        app.manage(AssetManager::new(self.asset_cache_dir));
        app.manage(crate::appearance::BackgroundStore::new(self.appearance_dir));
    }
}

/// Opens the data folder at `app_dir`: removes what an interrupted backup
/// left, undoes a start from a backup that was cut short, loads this device's id and ledger key, opens the database and
/// registers the device in it. `ask` decides on a start from a backup when
/// the database does not open, as in `recovery::open_database`.
pub fn boot(app_dir: PathBuf, ask: impl FnOnce(&str, &Path) -> bool) -> Result<Core, Stop> {
    let asset_cache_dir = app_dir.join(ASSET_CACHE_DIR);
    let appearance_dir = app_dir.join(APPEARANCE_DIR);
    fs::create_dir_all(&asset_cache_dir).map_err(|error| {
        Stop::Fatal(format!(
            "Vaultime could not create its data folder {}. {error}",
            asset_cache_dir.display()
        ))
    })?;

    backup::sweep(&app_dir);
    let db_path = app_dir.join(DATABASE_FILE);
    recovery::undo_cut_short(&db_path)?;
    let first_start = !db_path.exists();
    let device_id = load_identity(&app_dir, &db_path, &asset_cache_dir)?;
    let platform = std::env::consts::OS.to_string();
    let version = env!("CARGO_PKG_VERSION").to_string();
    let context = AppContext {
        app_dir,
        device_id: device_id.clone(),
        app_version: version.clone(),
    };
    let (database, restored) = recovery::open_database(
        &context,
        &AssetManager::new(asset_cache_dir.clone()),
        &db_path,
        ask,
    )?;
    let database = Arc::new(database);

    if let Err(error) = describe_this_device(&database, &device_id) {
        let mut message = format!(
            concat!(
                "Vaultime could not register this ",
                device!(),
                " in its database. {}"
            ),
            error.user_message()
        );
        // The note of a start from a backup says where the old database went.
        if let Some(note) = &restored {
            message = format!("{message}\n\n{note}");
        }
        return Err(Stop::Fatal(message));
    }
    info!("device registered: {device_id} ({platform} v{version})");
    // The restore of a copied data folder signs before anything records,
    // so a key the store keeps locked is read as a restore at start reads
    // it, and its message says when that fails.
    let asked =
        backup::copied::waiting_copy().is_some() && !integrity::ledger::holds_key().unwrap_or(true);
    if asked && let Err(error) = integrity::ledger::hold_key_as_player() {
        log::warn!("the key of this new PC waits for the credential store: {error}");
    }
    begin_ledger(&database, restored.as_deref())?;
    restore_copy(&database, &asset_cache_dir, &context, asked)?;
    // The keys of a PC whose claim of this phone kept the sign-in but not
    // them go into the ledger now.
    if let Err(error) =
        crate::secure_storage::quietly(|| crate::commands::link::trust_noted(&database))
    {
        log::warn!("the keys of the PC that let this phone in wait for the next start: {error}");
    }
    if let Err(error) =
        database.with_conn(|conn| db::repo::settings::note_changes_from_before(conn, &device_id))
    {
        log::warn!("the player's changes from before were not noted: {error}");
    }
    // The slices follow this version's counting before the tray, the
    // window, the tracker or a phone's usage read reads or writes them. A
    // build that fails is left to the upkeep, which tries again.
    match playtime::slices::ensure_version(&database) {
        Ok(0) => {}
        Ok(count) => info!("worked out the play slices of {count} sessions for this version"),
        Err(error) => log::warn!("play slices not built for this version: {error}"),
    }

    Ok(Core {
        context,
        database,
        asset_cache_dir,
        appearance_dir,
        first_start,
        restored,
    })
}

/// This device's id and ledger key, loaded before the database opens, as a
/// restore at start checks sessions with it, and quietly, as nothing asks
/// the player before the window shows. A data folder copied from another
/// machine becomes a new device first, see `backup::copied`.
fn load_identity(app_dir: &Path, db_path: &Path, asset_cache_dir: &Path) -> Result<String, Stop> {
    let device_id = device_id(app_dir, db_path)?;
    let folder =
        crate::secure_storage::quietly(|| integrity::ledger::load_key(app_dir, &device_id))
            .map_err(|error| {
                Stop::Fatal(format!(
                    concat!(
                        "Vaultime could not load the key of this ",
                        device!(),
                        "'s ledger. {}"
                    ),
                    error.user_message()
                ))
            })?;
    if folder == integrity::ledger::Folder::Own {
        return Ok(device_id);
    }
    let assets = AssetManager::new(asset_cache_dir.to_owned());
    crate::secure_storage::quietly(|| backup::copied::convert(app_dir, &device_id, &assets)).map_err(
        |error| {
            Stop::Fatal(format!(
                concat!(
                    "Vaultime found its data folder copied from another machine and could not make it a ",
                    device!(),
                    " of its own. {}\n\nStart Vaultime again. Its data stays as it was until this works. If it keeps failing as its database does not open, move {} out of {}: Vaultime then starts as a new ",
                    device!(),
                    " without that play, and Settings, Local backups can restore one of the automatic backups in its backups folder."
                ),
                error.user_message(),
                DATABASE_FILE,
                app_dir.display()
            ))
        },
    )
}

/// Brings in the play of the data folder this PC was copied from, see
/// `backup::copied::restore_copy`. Nothing records before it did, so a
/// restore that fails stops the start and says how to go on without it.
/// After the store was `asked` for the key, its calls may ask again.
fn restore_copy(
    database: &Database,
    asset_cache_dir: &Path,
    context: &AppContext,
    asked: bool,
) -> Result<(), Stop> {
    let assets = AssetManager::new(asset_cache_dir.to_owned());
    let restore = || backup::copied::restore_copy(database, &assets, context);
    if asked {
        restore()
    } else {
        crate::secure_storage::quietly(restore)
    }
    .map_err(|error| {
            let backup = backup::copied::waiting_copy().unwrap_or_default();
            let next = if error.kind() == "locked" {
                "Start Vaultime again and let the credential store open when it asks, as it keeps the key the restore signs with.".to_owned()
            } else {
                format!(
                    "Start Vaultime again. If this keeps happening, move the backup {backup} out of its folder. Vaultime then starts without that play, and Settings, Other PCs can merge it later."
                )
            };
            Stop::Fatal(format!(
                concat!(
                    "Vaultime could not bring the play of the data folder copied from another machine into this new ",
                    device!(),
                    ". {}\n\n{}"
                ),
                error.user_message(),
                next
            ))
        })
}

/// Readies this PC's ledger, see `integrity::ledger::open`. Sessions
/// recorded without a ledger would count as this PC's own without a pin, so
/// a ledger that does not begin stops the start, with the note of a start
/// from a backup, `restored`, which says where the old database went.
fn begin_ledger(database: &Database, restored: Option<&str>) -> Result<(), Stop> {
    let begun =
        match crate::secure_storage::quietly(|| database.with_transaction(integrity::ledger::open))
        {
            // Its first entry committed, so what began stays.
            Ok(begun) => {
                let carried = begun.carried;
                begun.keep().map(|()| carried)
            }
            Err(error) => {
                if let Err(error) = database.with_conn(integrity::ledger::drop_key_made_now) {
                    log::warn!("the key made at this start stays: {error}");
                }
                Err(error)
            }
        };
    match begun {
        Ok(Some(count)) => info!("the ledger of this PC began with {count} sessions"),
        Ok(None) => {}
        Err(error) => {
            let mut message = format!(
                concat!(
                    "Vaultime could not begin the ledger of this ",
                    device!(),
                    ", which vouches for its play. {}\n\nStart Vaultime again. If this keeps happening, look at the free space of the drive its data folder is on."
                ),
                error.user_message()
            );
            if let Some(note) = restored {
                message = format!("{message}\n\n{note}");
            }
            return Err(Stop::Fatal(message));
        }
    }
    // What an earlier run that waited for the key left to sign goes in
    // before anything is shared, and rows that point at nothing get their
    // stand-ins, see `db::dangling`, before the player's changes and the
    // slices are read from them. Should it fail, the key waits again and
    // the next try signs and fills it.
    if let Err(error) =
        crate::secure_storage::quietly(|| integrity::ledger::settle_at_start(database))
    {
        log::warn!("the play an earlier run left to sign waits: {error}");
    }
    Ok(())
}

/// What the page says about the start in a shell without message boxes of
/// its own, like a phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum StartNotice {
    /// The database did not open, and starting from the newest automatic
    /// backup would fix it.
    Asks { question: String },
    /// Vaultime cannot start, for this reason.
    Stopped { message: String },
    /// Vaultime started from an automatic backup.
    Restored { note: String },
}

/// Records this device in `database` as `device_id`, with the key it signs
/// with now and a first name where it has none. A restore does it again, as
/// the restored list names the key the device had then, or another device's
/// after a takeover.
pub(crate) fn describe_this_device(
    database: &Database,
    device_id: &str,
) -> crate::error::Result<()> {
    let platform = std::env::consts::OS;
    devices::ensure_device(database, device_id, platform, env!("CARGO_PKG_VERSION"))?;
    let key_id = integrity::ledger::key_id()?;
    let name = first_name().unwrap_or_else(|| platform.to_owned());
    devices::describe_this_device(database, device_id, &key_id, &name)
}

/// The name a PC goes by until the player names it: its host name.
#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn first_name() -> Option<String> {
    hostname::get()
        .ok()
        .map(|name| name.to_string_lossy().into_owned())
}

/// The name a Mac goes by until the player names it: the computer name its
/// Sharing settings give, like `Kim's MacBook Pro`, else its host name
/// without the ".local" of the network at home.
#[cfg(target_os = "macos")]
fn first_name() -> Option<String> {
    let computer = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    computer.or_else(|| {
        hostname::get()
            .ok()
            .map(|name| without_local(&name.to_string_lossy()))
    })
}

/// A host name without the ".local" that a Mac names itself by in the
/// network at home.
#[cfg(any(test, target_os = "macos"))]
fn without_local(name: &str) -> String {
    name.strip_suffix(".local").unwrap_or(name).to_owned()
}

/// The name a device goes by until the player names it. Android's host name
/// is always localhost, so it takes the maker and the model Android reports.
#[cfg(target_os = "android")]
fn first_name() -> Option<String> {
    let property = |name: &str| {
        std::process::Command::new("/system/bin/getprop")
            .arg(name)
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
    };
    maker_and_model(
        property("ro.product.manufacturer"),
        property("ro.product.model"),
    )
}

/// "Google Pixel 8" from google and Pixel 8, and a model that names its maker
/// already, like Nokia G42 by Nokia, stays as it is.
#[cfg(any(test, target_os = "android"))]
fn maker_and_model(maker: Option<String>, model: Option<String>) -> Option<String> {
    let model = model
        .map(|model| model.trim().to_owned())
        .filter(|model| !model.is_empty())?;
    let maker = maker.map_or_default(|maker| maker.trim().to_owned());
    if maker.is_empty() || model.to_lowercase().starts_with(&maker.to_lowercase()) {
        return Some(model);
    }
    let mut letters = maker.chars();
    let maker: String = letters
        .next()
        .map_or_default(|first| first.to_uppercase().chain(letters).collect());
    Some(format!("{maker} {model}"))
}

/// Starts as `boot` does for a shell whose page asks the player. Without
/// `restore` a database that does not open makes it ask, with `restore` the
/// start goes on from the newest automatic backup.
pub fn boot_asking_in_page(app_dir: PathBuf, restore: bool) -> Result<Core, StartNotice> {
    let mut question = String::new();
    let started = boot(app_dir, |reason, backup| {
        if !restore {
            question = recovery::restore_question(reason, backup);
        }
        restore
    });
    started.map_err(|stop| match stop {
        Stop::Declined => StartNotice::Asks { question },
        Stop::Fatal(message) => StartNotice::Stopped { message },
    })
}

/// Starts as `boot` does for work in the background, on a data folder the
/// app's start settled, see `integrity::ledger::settled`: it never lets the
/// credential store ask, never starts from a backup and makes no ledger
/// key. None where the database does not open, as the app's start asks
/// the player then.
pub fn boot_in_background(app_dir: PathBuf) -> Result<Option<Core>, String> {
    let started = integrity::ledger::without_new_keys(|| {
        crate::secure_storage::quietly(|| boot(app_dir, |_, _| false))
    });
    match started {
        Ok(core) => Ok(Some(core)),
        Err(Stop::Declined) => Ok(None),
        Err(Stop::Fatal(message)) => Err(message),
    }
}

/// Writes panics to the log file as well. Release builds on Windows have no
/// console, where the default hook prints them. Set first, so it hears a
/// panic in the start of Android's activity too, and once in a process, as
/// a phone's work in the background may have set it before the window.
pub fn log_panics() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(set_panic_hook);
}

/// Writes `line` to the standard error, which loses it where it is closed,
/// as a panic there would end Vaultime with its sessions open.
pub fn to_stderr(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn set_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        // Until the log plugin raised the level with its logger, logcat takes
        // the panic straight away. The default hook's reaches it only through
        // a thread, and a panic in a call from Java aborts before it wrote.
        #[cfg(target_os = "android")]
        if log::max_level() == log::LevelFilter::Off {
            android_logger::log(
                &log::Record::builder()
                    .level(log::Level::Error)
                    .module_path(Some(module_path!()))
                    .args(format_args!("thread {name} {info}"))
                    .build(),
            );
        }
        log::error!("thread {name} {info}");
        default_hook(info);
    }));
}

/// Upkeep that can take seconds, on a thread of its own so the window shows
/// right away: the play slices once the trust that picks a copy of phone
/// play changed, or their counting where the build at the start failed,
/// then the space of deleted rows given back. Each holds the
/// database while it runs, so the tracker and the pages wait for it and
/// never meet half of it. It looks again each time a write asks for it,
/// see `Database::ask_look`, and the pages keep the slices they have until
/// then. A build of the slices that failed, as on a full disk, is tried
/// again after `PLAY_SLICES_RETRY_INTERVAL`, then after twice the wait each
/// further time up to `PLAY_SLICES_RETRY_INTERVAL_MAX`, so one that keeps
/// failing seldom holds the database, until one succeeds.
pub fn start_upkeep(pages: impl Tell, database: Arc<Database>) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-upkeep".into())
        .spawn(move || {
            let current = || match playtime::slices::ensure_current(&database) {
                Ok(0) => true,
                Ok(count) => {
                    info!("worked out the play slices of {count} sessions");
                    pages.tell(LIBRARY_CHANGED_EVENT);
                    true
                }
                Err(error) => {
                    log::warn!("play slices not built: {error}");
                    false
                }
            };
            let built = current();
            if let Err(error) = db::upkeep::reclaim_space(&database) {
                log::warn!("database space not given back: {error}");
            }
            keep_looking(
                built,
                current,
                |wait| {
                    database.wait_for_look(wait);
                    true
                },
                PLAY_SLICES_RETRY_INTERVAL,
                PLAY_SLICES_RETRY_INTERVAL_MAX,
            );
        });
    if let Err(error) = spawned {
        log::warn!("could not start the upkeep: {error}");
    }
}

/// Runs `look` each time `wait` returns, which waits for an ask without a
/// time, and after a look that failed, whose `built` is false, for an ask
/// or at most `first`, then twice the last wait each further time up to
/// `longest`, so an ask is never used up by a look that failed. Stops when
/// `wait` returns false, which only a test does.
pub(crate) fn keep_looking(
    mut built: bool,
    mut look: impl FnMut() -> bool,
    mut wait: impl FnMut(Option<Duration>) -> bool,
    first: Duration,
    longest: Duration,
) {
    let mut retry: Option<Duration> = None;
    loop {
        retry = if built {
            None
        } else {
            Some(retry.map_or(first, |last| (last * 2).min(longest)))
        };
        if !wait(retry) {
            return;
        }
        built = look();
    }
}

/// Reads this device's ledger key again quietly every
/// `LEDGER_KEY_RETRY_INTERVAL` while it waits for the credential store, the
/// store did not take it yet, play waits to be signed or the stand-ins of
/// rows that point at nothing failed, see `integrity::ledger::may_share`,
/// on a thread of its own for as long as Vaultime runs, as a ledger that
/// fails its check and cannot go on under a new key lets the key wait at
/// any time.
pub fn start_key_retries(pages: impl Tell, database: Arc<Database>) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-ledger-key".into())
        .spawn(move || {
            loop {
                std::thread::sleep(LEDGER_KEY_RETRY_INTERVAL);
                if !integrity::ledger::may_share().unwrap_or(true) {
                    retry_key(&pages, &database);
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start reading the ledger key again: {error}");
    }
}

/// Reads this device's ledger key quietly once, see `read_key_again`, and
/// tells the pages when that changed where it stands, as the sessions it
/// signed then count again.
pub fn retry_key(pages: &impl Tell, database: &Database) {
    if read_key_again(database) {
        pages.tell(LEDGER_KEY_CHANGED_EVENT);
        pages.tell(LIBRARY_CHANGED_EVENT);
    }
}

/// Reads this device's ledger key quietly once, see
/// `integrity::ledger::read_key`, and says whether that changed where it
/// stands or whether it shares, as a fill that failed before may go
/// through, also for a pass in the background, where no window reads it.
pub fn read_key_again(database: &Database) -> bool {
    let stands = || {
        integrity::ledger::key_state()
            .ok()
            .zip(integrity::ledger::may_share().ok())
    };
    let before = stands();
    match crate::secure_storage::quietly(|| integrity::ledger::read_key(database, false)) {
        Ok(after) if stands() != before => {
            info!("the ledger key of this device is {after:?} now");
            // The pins owed went in, which copies of phone play rank by.
            database.ask_look();
            true
        }
        Ok(_) => false,
        Err(error) => {
            log::warn!("the ledger key did not read: {error}");
            false
        }
    }
}

/// Backs up at the start where a backup on quit may have been missed, see
/// `back_up_at_start`, then checks every `AUTO_BACKUP_CHECK_INTERVAL` whether the daily
/// automatic backup is due.
pub fn start_automatic_backups(database: Arc<Database>, assets: AssetManager, context: AppContext) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-auto-backup".into())
        .spawn(move || {
            // A pick of the sync folder that stopped halfway, as in a crash.
            if cfg!(desktop)
                && let Err(error) = backup::folder::settle_left_pick(&database)
            {
                log::warn!(
                    "a pick of the sync folder that stopped halfway was not settled: {error}"
                );
            }
            let mut checked = backup::auto::back_up_at_start(&database, &assets, &context);
            loop {
                if let Err(error) = checked {
                    log::warn!("automatic backup failed: {error}");
                }
                if let Err(error) = db::upkeep::optimize(&database) {
                    log::warn!("database statistics not refreshed: {error}");
                }
                std::thread::sleep(AUTO_BACKUP_CHECK_INTERVAL);
                checked = backup::auto::back_up_if_due(
                    &database,
                    &assets,
                    &context,
                    AUTO_BACKUP_INTERVAL,
                );
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not start automatic backups: {error}");
    }
}

/// Work left from older versions and the artwork cache sweep, once per start
/// on a thread of its own. On a desktop, existing Steam games pick up
/// Steam's covers without a manual scan. One after the other, so the sweep
/// never meets a cover a backfill is still saving.
pub fn start_backfills(
    #[cfg_attr(
        mobile,
        expect(unused_variables, reason = "phones have no launcher to read")
    )]
    pages: impl Tell,
    database: Arc<Database>,
    assets: AssetManager,
) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-backfill".into())
        .spawn(move || {
            #[cfg(desktop)]
            desktop_backfills(&pages, &database, &assets);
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

/// The backfills of what PC launchers know.
#[cfg(desktop)]
fn desktop_backfills(pages: &impl Tell, database: &Database, assets: &AssetManager) {
    match assets::backfill_steam_covers(database, assets) {
        Ok(0) => {}
        Ok(count) => {
            info!("scanned {count} Steam games for their covers");
            pages.tell(LIBRARY_CHANGED_EVENT);
        }
        Err(error) => log::warn!("artwork backfill failed: {error}"),
    }
    match crate::discovery::backfill_launcher_ids(database) {
        Ok(0) => {}
        Ok(count) => info!("stored the launcher ids of {count} games"),
        Err(error) => log::warn!("launcher id backfill failed: {error}"),
    }
}

/// Quitting saves the day's play, unless the last backup is recent.
pub fn back_up_on_quit<R: Runtime>(app: &AppHandle<R>) {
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

/// Identifier for this PC, kept in a file next to the database. A backup
/// restored from another PC therefore never brings that PC's id along, and a
/// new hostname does not make a new device. A file that does not read stops
/// the start, as another id would put this PC's play under another PC, and
/// so does one that names another PC than this PC's ledger in the database
/// at `db_path`. One that is gone, empty or damaged takes the id the ledger
/// names, see `recovered_id`, and a fresh install a new one.
fn device_id(app_dir: &Path, db_path: &Path) -> Result<String, Stop> {
    let path = app_dir.join(DEVICE_ID_FILE);
    let saved = match fs::read(&path) {
        Ok(saved) => {
            let id = saved_id(&saved);
            if id.is_none() {
                log::warn!("the device id file is empty or damaged, so the id is found again");
            }
            id
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(Stop::Fatal(format!(
                concat!(
                    "Vaultime could not read the id of this ",
                    device!(),
                    " from {}. {}\n\nA program such as a sync tool or a virus scanner may hold the file. Close it, or wait a moment, and start Vaultime again."
                ),
                path.display(),
                error
            )));
        }
    };
    let has_database = db_path.try_exists().map_err(|error| {
        Stop::Fatal(format!(
            "Vaultime could not look for its database at {}. {error}",
            db_path.display()
        ))
    })?;
    if let Some(saved) = saved {
        if has_database && let Some(taken) = check_against_ledger(app_dir, db_path, &path, &saved)?
        {
            return Ok(taken);
        }
        return Ok(saved);
    }

    let id = if has_database {
        recovered_id(app_dir, db_path, &path)?
    } else {
        uuid::Uuid::new_v4().to_string()
    };
    // Should this fail, the next start finds the id in the ledger again.
    if let Err(error) = integrity::ledger::replace_file(&path, &id) {
        log::warn!("could not save the device id: {error}");
    }
    Ok(id)
}

/// The id a device id file holds. None when it is empty or damaged, as a
/// write that did not finish or a crash can leave it, also full of zeros.
fn saved_id(saved: &[u8]) -> Option<String> {
    let id = std::str::from_utf8(saved).ok()?.trim();
    (!id.is_empty() && !id.chars().any(char::is_control)).then(|| id.to_owned())
}

/// Stops the start when this PC's ledger in the database at `db_path` names
/// another PC than its id file at `id_path`, `saved`, as a damaged file or
/// one copied from another PC would put its play under that PC. A ledger
/// that does not read or names no PC leaves it to the file. A takeover that
/// went down once its restored database was in place is the one exception:
/// its signed `took_over` entry names the PC this one continues as, and the
/// start completes the files it left behind and returns that PC's id.
fn check_against_ledger(
    app_dir: &Path,
    db_path: &Path,
    id_path: &Path,
    saved: &str,
) -> Result<Option<String>, Stop> {
    let named = open_read_only(db_path).and_then(|conn| {
        if !has_ledger(&conn)? {
            return Ok(None);
        }
        let keys = own_public_keys(app_dir, true)?;
        let named = integrity::ledger::last_named_device(&conn, &keys)?;
        let taken = match &named {
            Some(named) if named != saved => {
                integrity::ledger::taken_over_from(&conn, &keys, saved, named)?
            }
            _ => None,
        };
        Ok(named.map(|named| (named, taken)))
    });
    match named {
        Ok(Some((named, Some(keys)))) if named != saved => {
            info!(
                "a takeover of {named} went down before its files were written, so this start writes them"
            );
            if let Err(error) = integrity::ledger::write_takeover_files(app_dir, &named, &keys) {
                log::warn!("the files of the takeover are written at the next start: {error}");
            }
            Ok(Some(named))
        }
        Ok(Some((named, None))) if named != saved => Err(Stop::Fatal(format!(
            concat!(
                "Vaultime could not tell which ",
                device!(),
                " this is. The file {} names it {}, but its ledger names it {}.\n\nIf the file came from another ",
                device!(),
                " or was damaged, delete it and start Vaultime again, so it takes the id the ledger names."
            ),
            id_path.display(),
            saved,
            named
        ))),
        Ok(_) => Ok(None),
        Err(error) => {
            log::warn!("the device id was not checked against the ledger: {error}");
            Ok(None)
        }
    }
}

/// The database at `db_path`, read-only.
fn open_read_only(db_path: &Path) -> crate::error::Result<rusqlite::Connection> {
    rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| {
        crate::error::VaultimeError::Database(format!("its database did not open: {error}"))
    })
}

/// Whether `conn` holds a ledger with entries, which a database from before
/// ledgers lacks.
fn has_ledger(conn: &rusqlite::Connection) -> crate::error::Result<bool> {
    let read = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, bool>(0));
    read(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ledger_entries')",
    )
    .and_then(|table| Ok(table && read("SELECT EXISTS(SELECT 1 FROM ledger_entries)")?))
    .map_err(|error| {
        crate::error::VaultimeError::Database(format!("its database did not read: {error}"))
    })
}

/// The id of this PC for a data folder whose id file at `id_path` is gone:
/// the one its own ledger names, signed by a key `device-keys` or the key
/// file holds. A database with no ledger at all comes from an install from
/// before both, which went by its host name.
fn recovered_id(app_dir: &Path, db_path: &Path, id_path: &Path) -> Result<String, Stop> {
    let stop = |reason: String| {
        Stop::Fatal(format!(
            concat!(
                "Vaultime could not tell which ",
                device!(),
                " this is. The file {} that names it is gone, and {}.\n\nPut the file back from a copy of the data folder, then start Vaultime again."
            ),
            id_path.display(),
            reason
        ))
    };
    let conn = open_read_only(db_path).map_err(|error| stop(error.user_message()))?;
    let keys = own_public_keys(app_dir, false).map_err(|error| stop(error.user_message()))?;
    if !has_ledger(&conn).map_err(|error| stop(error.user_message()))? {
        // Keys without a ledger mean it was emptied, which no install
        // from before ledgers can tell from.
        if !keys.is_empty() {
            return Err(stop("its ledger was emptied".into()));
        }
        return hostname::get()
            .map(|name| name.to_string_lossy().into_owned())
            .map_err(|error| stop(format!("this {} has no host name: {error}", device!())));
    }
    let keys = own_public_keys(app_dir, true).map_err(|error| stop(error.user_message()))?;
    match integrity::ledger::named_device(&conn, &keys) {
        Ok(Some(id)) => {
            log::warn!("the device id file was gone, the ledger names this PC {id}");
            Ok(id)
        }
        Ok(None) => Err(stop(
            concat!("its ledger names no ", device!(), " of its keys").into(),
        )),
        Err(error) => Err(stop(error.user_message())),
    }
}

/// The public keys this PC signed its ledger with, as `device-keys` lists
/// them, the binding names them and the key files of an older Vaultime
/// hold them, in hex, and with `passing` the one a first start made, whose
/// first entry may have committed, also under its passing name. Not for
/// telling an emptied ledger, as that key may have signed nothing.
fn own_public_keys(
    app_dir: &Path,
    passing: bool,
) -> crate::error::Result<std::collections::HashSet<String>> {
    let read = |name: &str| match fs::read_to_string(app_dir.join(name)) {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(crate::error::VaultimeError::Integrity(format!(
            "failed to read {name}: {error}"
        ))),
    };
    let mut keys: std::collections::HashSet<String> = read(DEVICE_KEYS_FILE)?
        .lines()
        .map(str::trim)
        .filter(|line| crate::hex::decode(line).is_some_and(|bytes| bytes.len() == 32))
        .map(str::to_lowercase)
        .collect();
    keys.extend(integrity::ledger::bound_keys(app_dir, passing)?);
    let files: &[&str] = if passing {
        &[DEVICE_KEY_FILE, DEVICE_KEY_PASSING_FILE]
    } else {
        &[DEVICE_KEY_FILE]
    };
    for name in files {
        let seed = crate::hex::decode(read(name)?.trim())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
        if let Some(seed) = seed {
            let key = ed25519_dalek::SigningKey::from_bytes(&seed);
            keys.insert(crate::hex::encode(key.verifying_key().as_bytes()));
        }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{
        CHECKPOINT_PIN_INTERVAL_SECS, DEVICE_KEY_BINDING_FILE, DEVICE_KEY_PREVIOUS_FILE,
    };
    use rusqlite::OptionalExtension;

    #[test]
    fn failed_look_tried_until_built() {
        let mut looks = [false, false, true, true].into_iter();
        let mut waits = Vec::new();
        keep_looking(
            false,
            || looks.next().unwrap(),
            |wait| {
                waits.push(wait.map(|wait| wait.as_secs()));
                waits.len() < 5
            },
            Duration::from_secs(1),
            Duration::from_secs(3),
        );
        // Doubled up to the longest while it fails, then only asks wake it.
        assert_eq!(waits, [Some(1), Some(2), Some(3), None, None]);
    }

    #[test]
    fn mac_host_name_drops_local() {
        assert_eq!(without_local("Kims-MacBook-Pro.local"), "Kims-MacBook-Pro");
        assert_eq!(without_local("studio"), "studio");
        assert_eq!(without_local("local"), "local");
    }

    #[test]
    fn phone_named_by_maker_model() {
        let name = |maker: Option<&str>, model: Option<&str>| {
            maker_and_model(maker.map(str::to_owned), model.map(str::to_owned))
        };
        assert_eq!(
            name(Some("google"), Some("Pixel 8\n")).as_deref(),
            Some("Google Pixel 8")
        );
        assert_eq!(
            name(Some("samsung"), Some("SM-S911B")).as_deref(),
            Some("Samsung SM-S911B")
        );
        assert_eq!(
            name(Some("OnePlus"), Some("OnePlus 12")).as_deref(),
            Some("OnePlus 12")
        );
        assert_eq!(name(None, Some("Pixel 8")).as_deref(), Some("Pixel 8"));
        assert_eq!(name(Some("google"), Some(" ")), None);
        assert_eq!(name(Some("google"), None), None);
    }

    #[test]
    fn opens_fresh_data_folder_twice() {
        // The second start keeps the device id and its key.
        let dir = crate::test_support::scratch("boot");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(first.first_start && first.restored.is_none());
        assert!(first.asset_cache_dir.is_dir());
        let device_id = first.context.device_id.clone();
        let device = devices::get_device(&first.database, &device_id).unwrap();
        assert_eq!(device.platform, std::env::consts::OS);
        assert_eq!(device.app_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(device.key_id, Some(integrity::ledger::key_id().unwrap()));
        drop(first);

        let again = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(!again.first_start);
        assert_eq!(again.context.device_id, device_id);
        assert_eq!(
            devices::get_device(&again.database, &device_id)
                .unwrap()
                .key_id,
            device.key_id,
            "the key stays"
        );
    }

    #[test]
    fn page_start_restores_once_told() {
        // A start that asks in the page about a damaged database.
        let dir = crate::test_support::scratch("boot-asks");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        crate::db::repo::settings::set_setting(
            &first.database,
            crate::constants::WINDOW_SIZE_SETTING,
            "large",
        )
        .unwrap();
        backup::auto::back_up_now(&first.database, &first.assets(), &first.context).unwrap();
        drop(first);
        fs::write(dir.join(DATABASE_FILE), "this is no database").unwrap();

        let Err(StartNotice::Asks { question }) = boot_asking_in_page(dir.to_path_buf(), false)
        else {
            panic!("a damaged database asks first");
        };
        assert!(question.contains("not a database"), "{question}");
        assert_eq!(
            fs::read_to_string(dir.join(DATABASE_FILE)).unwrap(),
            "this is no database",
            "nothing changes before the player agrees"
        );

        let restored = boot_asking_in_page(dir.to_path_buf(), true).unwrap();
        assert!(restored.restored.is_some());
        assert_eq!(
            crate::db::repo::settings::get_setting(
                &restored.database,
                crate::constants::WINDOW_SIZE_SETTING
            )
            .unwrap()
            .as_deref(),
            Some("large")
        );
        drop(restored);

        // Without a backup to start from there is nothing to ask.
        fs::remove_dir_all(dir.join(crate::constants::AUTO_BACKUP_DIR)).unwrap();
        fs::write(dir.join(DATABASE_FILE), "this is no database").unwrap();
        assert!(matches!(
            boot_asking_in_page(dir.to_path_buf(), false),
            Err(StartNotice::Stopped { .. })
        ));
    }

    #[test]
    fn device_id_created_once() {
        let dir = crate::test_support::scratch("device-test");
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join(DATABASE_FILE);

        let fresh = device_id(&dir, &db_path).unwrap();
        assert!(uuid::Uuid::parse_str(&fresh).is_ok());
        assert_eq!(device_id(&dir, &db_path).unwrap(), fresh);

        // A database from before the ledger came with an install that went
        // by its host name.
        drop(Database::open(&db_path).unwrap());
        fs::remove_file(dir.join(DEVICE_ID_FILE)).unwrap();
        let existing = device_id(&dir, &db_path).unwrap();
        assert_eq!(existing, hostname::get().unwrap().to_string_lossy());
    }

    #[test]
    fn unreadable_device_id_stops_start() {
        let dir = crate::test_support::scratch("device-unread");
        // A folder in its place reads as an error that is no missing file,
        // as one a virus scanner holds does.
        fs::create_dir_all(dir.join(DEVICE_ID_FILE)).unwrap();
        let Err(Stop::Fatal(message)) = device_id(&dir, &dir.join(DATABASE_FILE)) else {
            panic!("the start stops");
        };
        assert!(message.contains("virus scanner"), "{message}");
        assert!(dir.join(DEVICE_ID_FILE).is_dir(), "nothing replaced it");
    }

    #[test]
    fn lost_device_id_comes_back() {
        // The ledger brings the id back, also over a damaged file.
        let dir = crate::test_support::scratch("device-lost");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = first.context.device_id.clone();
        drop(first);
        let db_path = dir.join(DATABASE_FILE);

        fs::remove_file(dir.join(DEVICE_ID_FILE)).unwrap();
        assert_eq!(device_id(&dir, &db_path).unwrap(), id);
        assert_eq!(fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(), id);
        // Empty after a write that did not finish, full of zeros after a
        // crash, or no text at all.
        for damaged in [&b""[..], &[0; 36], &[0xff, 0xfe, 0x41]] {
            fs::write(dir.join(DEVICE_ID_FILE), damaged).unwrap();
            assert_eq!(device_id(&dir, &db_path).unwrap(), id);
            assert_eq!(fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(), id);
        }

        // A file that names another PC, as one cut short by an older
        // version or copied from another PC, stops the start.
        fs::write(dir.join(DEVICE_ID_FILE), &id[..8]).unwrap();
        let Err(Stop::Fatal(message)) = device_id(&dir, &db_path) else {
            panic!("the start stops");
        };
        assert!(
            message.contains(&id[..8]) && message.contains(&id),
            "{message}"
        );
        assert_eq!(
            fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(),
            &id[..8]
        );

        // Without the keys it signed with, the ledger cannot say.
        fs::remove_file(dir.join(DEVICE_ID_FILE)).unwrap();
        fs::remove_file(dir.join(DEVICE_KEYS_FILE)).unwrap();
        fs::remove_file(dir.join(DEVICE_KEY_BINDING_FILE)).unwrap();
        let Err(Stop::Fatal(message)) = device_id(&dir, &db_path) else {
            panic!("the start stops");
        };
        assert!(message.contains("names no"), "{message}");
        assert!(!dir.join(DEVICE_ID_FILE).exists());
        // Nor can it check a file then.
        fs::write(dir.join(DEVICE_ID_FILE), "another").unwrap();
        assert_eq!(device_id(&dir, &db_path).unwrap(), "another");
    }

    /// A game with a session in `database` that `device` started now and
    /// that runs. Returns the session's id.
    fn running(database: &Database, device: &str) -> String {
        use crate::db::repo::{games, sessions};
        let game = games::create_game(
            database,
            &crate::db::models::CreateGame {
                title: "Game".into(),
                executable_path: Some("/games/game".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id;
        sessions::create_session(database, &game, device)
            .unwrap()
            .id
    }

    /// A game with a finished session of a minute in `database`, as
    /// `device` recorded it. Returns the session's id.
    fn played_once(database: &Database, device: &str) -> String {
        let session = running(database, device);
        db::repo::sessions::end_session(
            database,
            &session,
            60_000,
            60_000,
            0,
            integrity::STATUS_LOCAL,
        )
        .unwrap();
        session
    }

    /// Checkpoints of the running `session`, one in each pin interval from
    /// `from_secs` to `to_secs` of active play.
    fn checkpoints(database: &Database, session: &str, from_secs: i64, to_secs: i64) {
        use crate::db::repo::sessions::{self, Checkpoint};
        let interval = usize::try_from(CHECKPOINT_PIN_INTERVAL_SECS).unwrap();
        for at in (from_secs..=to_secs).step_by(interval) {
            let ms = at * 1_000;
            let checkpoint = Checkpoint {
                runtime_ms: ms,
                active_ms: ms,
                wall_elapsed_ms: ms,
                ..Checkpoint::default()
            };
            let (status, at) = (integrity::STATUS_LOCAL, chrono::Utc::now());
            sessions::record_checkpoint(database, session, &checkpoint, status, at).unwrap();
        }
    }

    /// Changes the first entry of this PC's ledger as another program could.
    fn break_ledger(database: &Database) {
        let key = integrity::ledger::key_id().unwrap();
        execute(
            database,
            &format!(
                "UPDATE ledger_entries SET payload_json = '{{}}'
                 WHERE key_id = '{key}' AND sequence = 1"
            ),
        );
        integrity::forget_checks();
    }

    /// The event types of a session the ledger pinned late, in order.
    fn pinned_late(database: &Database, session: &str) -> Vec<String> {
        database
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT json_extract(payload_json, '$.event_type') FROM ledger_entries
                     WHERE session_id = ?1 AND entry_type = 'pinned_late' ORDER BY rowid",
                )?;
                let rows = stmt.query_map([session], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>()
                    .map_err(db::repo::map_db)
            })
            .unwrap()
    }

    /// Recovers `session` as the tracker does at a start.
    fn recovered(database: &Database, session: &str) -> db::models::Session {
        integrity::ledger::recording(|| {
            db::repo::sessions::recover_session(database, session, "startup_orphan_cleanup")
        })
        .unwrap()
    }

    /// Why a session fails its check in `database`, if it does.
    fn problem_of(database: &Database, id: &str) -> Option<String> {
        integrity::forget_checks();
        database
            .with_conn(|conn| {
                let session = conn.query_row(
                    "SELECT * FROM sessions WHERE id = ?1",
                    [id],
                    db::repo::sessions::row_to_session,
                )?;
                integrity::validate_session_history(conn, &session)
            })
            .unwrap()
    }

    fn execute(database: &Database, sql: &str) {
        database
            .with_conn(|conn| conn.execute_batch(sql).map_err(db::repo::map_db))
            .unwrap();
    }

    #[test]
    fn emptied_ledger_carries_nothing() {
        let dir = crate::test_support::scratch("emptied-ledger");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = first.context.device_id.clone();
        let old = integrity::ledger::key_id().unwrap();
        let session = played_once(&first.database, &id);
        execute(&first.database, "DELETE FROM ledger_entries");
        drop(first);

        // Its id cannot come back from a ledger that is gone.
        fs::remove_file(dir.join(DEVICE_ID_FILE)).unwrap();
        let Err(Stop::Fatal(message)) = device_id(&dir, &dir.join(DATABASE_FILE)) else {
            panic!("the start stops");
        };
        assert!(message.contains("emptied"), "{message}");
        fs::write(dir.join(DEVICE_ID_FILE), &id).unwrap();

        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let new = integrity::ledger::key_id().unwrap();
        assert_ne!(new, old);
        assert_eq!(
            problem_of(&second.database, &session).as_deref(),
            Some("not_in_ledger")
        );
        let (reason, by): (String, String) = second
            .database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT json_extract(payload_json, '$.reason'),
                            json_extract(payload_json, '$.handed_over_by')
                     FROM ledger_entries WHERE key_id = ?1 AND sequence = 1",
                    [&new],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        assert_eq!(
            (reason.as_str(), by.as_str()),
            ("ledger_gone", old.as_str())
        );
        let later = played_once(&second.database, &id);
        assert_eq!(problem_of(&second.database, &later), None);
        drop(second);
        // The next start keeps the new key.
        boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_id().unwrap(), new);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copied_folder_becomes_new_pc() {
        let dir = crate::test_support::scratch("copied-folder");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        // The old install's record of what it put into the sync folder.
        let published = dir.join(crate::constants::SYNC_PUBLISHED_FILE);
        fs::write(&published, format!(r#"{{"device":"{old}","backups":[]}}"#)).unwrap();
        // The folder moves to another machine, with the store along.
        integrity::ledger::act_on_machine(Some("other-machine"));
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let new = second.context.device_id.clone();
        assert_ne!(new, old);
        // It stays with that install, so Continue as starts a record anew.
        assert!(!published.exists());
        assert_eq!(integrity::ledger::this_device().unwrap(), new);
        assert_eq!(fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(), new);
        let from = integrity::ledger::copied_from().unwrap();
        assert!(from.is_some_and(|from| from.restored));
        // The old PC's play came in as that PC's and counts.
        let owner: String = second
            .database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT device_id FROM sessions WHERE id = ?1",
                    [&session],
                    |row| row.get(0),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        assert_eq!(owner, old);
        assert_eq!(problem_of(&second.database, &session), None);
        // The new PC's ledger begins by naming the copy.
        let named: String = second
            .database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT json_extract(payload_json, '$.copied_from.device_id') FROM ledger_entries
                     WHERE entry_type = 'began' AND json_extract(payload_json, '$.reason') = 'copied'",
                    [],
                    |row| row.get(0),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        assert_eq!(named, old);
        assert!(dir.join(format!("{DEVICE_KEYS_FILE}.copied")).exists());
        drop(second);
        // The next start goes on as the new PC.
        let third = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(third.context.device_id, new);
        assert_eq!(problem_of(&third.database, &session), None);
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copied_folder_keeps_choices() {
        use crate::db::repo::choices::{self, Choice};
        use crate::db::repo::games;
        let dir = crate::test_support::scratch("copied-choices");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        let game: String = first
            .database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT game_id FROM sessions WHERE id = ?1",
                    [&session],
                    |row| row.get(0),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        games::set_favorite(&first.database, &game, true).unwrap();
        let held = |database: &Database| {
            database
                .with_conn(|conn| choices::register(conn, &game, Choice::Favorite))
                .unwrap()
        };
        let before = held(&first.database);
        drop(first);
        integrity::ledger::act_on_machine(Some("other-machine"));
        let copy = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        // The copy restores its own backup, choices and their clocks along.
        assert!(
            games::get_game(&copy.database, &game)
                .unwrap()
                .metadata_json
                .contains("favorite")
        );
        assert_eq!(held(&copy.database), before);
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    /// Turns the folder at `dir` of the PC `old` into a new PC as a start on
    /// another machine does, up to where it went down before the copied play
    /// came in. Returns the backup that waits.
    fn copied_halfway(dir: &Path, old: &str) -> PathBuf {
        integrity::ledger::act_on_machine(Some("other-machine"));
        let folder = integrity::ledger::load_key(dir, old).unwrap();
        assert_eq!(folder, integrity::ledger::Folder::Copied);
        let assets = AssetManager::new(dir.join(ASSET_CACHE_DIR));
        backup::copied::convert(dir, old, &assets).unwrap();
        PathBuf::from(backup::copied::waiting_copy().unwrap())
    }

    fn owner_of(database: &Database, session: &str) -> Option<String> {
        database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT device_id FROM sessions WHERE id = ?1",
                    [session],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db::repo::map_db)
            })
            .unwrap()
    }

    #[test]
    fn copy_goes_on_after_crash() {
        let dir = crate::test_support::scratch("copy-crash");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        // The new key never reached the locked store before the start went
        // down, so the next one takes another and keeps the copy's note.
        crate::secure_storage::lock_quietly(true);
        copied_halfway(&dir, &old);
        crate::secure_storage::lock_quietly(false);
        crate::secure_storage::forget_held();
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_ne!(second.context.device_id, old);
        assert_eq!(
            owner_of(&second.database, &session).as_deref(),
            Some(old.as_str())
        );
        assert_eq!(problem_of(&second.database, &session), None);
        assert!(
            integrity::ledger::copied_from()
                .unwrap()
                .is_some_and(|from| from.restored)
        );
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copy_restore_reads_locked_key() {
        let dir = crate::test_support::scratch("copy-locked");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        copied_halfway(&dir, &old);
        // The store keeps the new key locked at the start that goes on.
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        crate::secure_storage::lock_quietly(false);
        assert_eq!(
            owner_of(&second.database, &session).as_deref(),
            Some(old.as_str())
        );
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copy_drops_old_key_files() {
        let dir = crate::test_support::scratch("copy-key-files");
        // No store answers, so the old PC keeps its key in its file.
        crate::secure_storage::fail_next(1, false);
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        assert!(dir.join(DEVICE_KEY_FILE).exists());
        drop(first);
        // Writes that went down before their move left keys staged too, as
        // a removal that failed left the key of a first start.
        let staged = [DEVICE_KEY_FILE, DEVICE_KEY_PREVIOUS_FILE]
            .map(|name| integrity::ledger::staged_path(&dir.join(name)));
        let passing = dir.join(DEVICE_KEY_PASSING_FILE);
        for path in staged.iter().chain([&passing]) {
            fs::copy(dir.join(DEVICE_KEY_FILE), path).unwrap();
        }
        integrity::ledger::act_on_machine(Some("other-machine"));
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_ne!(second.context.device_id, old);
        assert!(!dir.join(format!("{DEVICE_KEY_FILE}.copied")).exists());
        // The new key is in the store, so no key file is left.
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert!(staged.iter().all(|path| !path.exists()));
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copy_survives_failed_ledger_begin() {
        let dir = crate::test_support::scratch("copy-unbegun");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        // The new PC's ledger cannot begin, as on a disk the copy's backup
        // filled.
        copied_halfway(&dir, &old);
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        execute(
            &database,
            "CREATE TRIGGER refused BEFORE INSERT ON ledger_entries
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        drop(database);
        let Err(Stop::Fatal(message)) = boot(dir.to_path_buf(), |_, _| unreachable!()) else {
            panic!("the start stops");
        };
        assert!(message.contains("could not begin the ledger"), "{message}");

        // Once it can, it goes on as the copy and brings the old PC's play.
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        execute(&database, "DROP TRIGGER refused");
        drop(database);
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_ne!(second.context.device_id, old);
        assert_eq!(
            owner_of(&second.database, &session).as_deref(),
            Some(old.as_str())
        );
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn failed_copy_restore_stops_start() {
        let dir = crate::test_support::scratch("copy-fails");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        let backup = copied_halfway(&dir, &old);
        let manifest = backup.join(backup::BACKUP_MANIFEST_FILE);
        fs::write(&manifest, "{").unwrap();
        let Err(Stop::Fatal(message)) = boot(dir.to_path_buf(), |_, _| unreachable!()) else {
            panic!("the start stops");
        };
        assert!(message.contains(&*backup.to_string_lossy()), "{message}");
        // The player moved the backup away, so the PC goes on without it.
        fs::rename(&backup, backup.with_file_name("moved-away")).unwrap();
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(owner_of(&second.database, &session), None);
        assert!(
            integrity::ledger::copied_from()
                .unwrap()
                .is_some_and(|from| from.restored)
        );
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copied_dangling_folder_keeps_play() {
        let dir = crate::test_support::scratch("copy-dangling");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        // As a restore with an earlier version left its game and device out,
        // before a start of this version on that machine filled them.
        rusqlite::Connection::open(dir.join(DATABASE_FILE))
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = (SELECT game_id FROM sessions WHERE id = '{session}');
                 DELETE FROM devices WHERE id = '{old}';"
            ))
            .unwrap();
        integrity::ledger::act_on_machine(Some("other-machine"));
        let copy = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_ne!(copy.context.device_id, old);
        assert!(
            integrity::ledger::copied_from()
                .unwrap()
                .is_some_and(|from| from.restored)
        );
        // All its play came in as the old PC's, under stand-ins that came
        // from that PC.
        assert_eq!(
            owner_of(&copy.database, &session).as_deref(),
            Some(old.as_str())
        );
        assert!(stood_in(&copy.database, &session));
        assert_eq!(problem_of(&copy.database, &session), None);
        let (origin, platform): (Option<String>, String) = copy
            .database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT games.origin_device_id, devices.platform FROM sessions
                     JOIN games ON games.id = sessions.game_id
                     JOIN devices ON devices.id = sessions.device_id
                     WHERE sessions.id = ?1",
                    [&session],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        assert_eq!(origin.as_deref(), Some(old.as_str()));
        assert_eq!(platform, crate::constants::STAND_IN_PLATFORM);
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    /// A PC that played once, its id and key, the session and a backup of
    /// it, in a folder that stays while the first value lives.
    fn backed_up_pc(name: &str) -> (crate::test_support::Scratch, [String; 3], PathBuf) {
        let dir = crate::test_support::scratch(name);
        let pc = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = pc.context.device_id.clone();
        let key = integrity::ledger::key_id().unwrap();
        let session = played_once(&pc.database, &id);
        let out = dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let saved =
            backup::export_local_backup(&pc.database, &pc.assets(), &pc.context, &out).unwrap();
        (dir, [id, key, session], PathBuf::from(saved.backup_path))
    }

    /// Restores `backup` in `pc` with the takeover on, going down as by a
    /// crash at `step`.
    fn takeover_down_at(pc: &Core, backup: &Path, step: &'static str) {
        backup::crash_restores_at(Some(step));
        let restored =
            backup::import_local_backup(&pc.database, &pc.assets(), &pc.context, backup, true);
        backup::crash_restores_at(None);
        assert!(restored.is_err());
    }

    #[test]
    fn takeover_down_before_swap() {
        let (_old, [old, _, _], backup) = backed_up_pc("takeover-old-before");
        let dir = crate::test_support::scratch("takeover-before");
        let fresh = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let new = fresh.context.device_id.clone();
        takeover_down_at(&fresh, &backup, backup::BEFORE_SWAP);
        drop(fresh);
        // Nothing of the takeover was written, so the start goes on as before.
        let again = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(again.context.device_id, new);
        assert_ne!(new, old);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn takeover_down_after_swap() {
        let (_old, [old, key, session], backup) = backed_up_pc("takeover-old-after");
        let dir = crate::test_support::scratch("takeover-after");
        let fresh = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        takeover_down_at(&fresh, &backup, backup::AFTER_SWAP);
        drop(fresh);
        // The start completes the files from the signed took_over entry.
        let again = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(again.context.device_id, old);
        assert_eq!(fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(), old);
        let listed = fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
        assert!(listed.lines().any(|line| line == key));
        assert_eq!(problem_of(&again.database, &session), None);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn start_clears_cut_short_restore() {
        let dir = crate::test_support::scratch("cut-short-restore");
        let cache = dir.join(ASSET_CACHE_DIR);
        let put = |path: PathBuf, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        // Down between the artwork and the database: the cover of a game
        // the backup lacks was set aside, one both have is there.
        let previous = dir.join(".restore-1").join("previous-asset-cache");
        put(previous.join("mine").join("cover.jpg"), "mine");
        put(previous.join("both").join("cover.jpg"), "old");
        put(cache.join("both").join("cover.jpg"), "new");
        put(dir.join(".merge-1").join(DATABASE_FILE), "theirs");

        boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let read = |game: &str| fs::read_to_string(cache.join(game).join("cover.jpg")).unwrap();
        assert_eq!((read("mine"), read("both")), ("mine".into(), "new".into()));
        assert!(!dir.join(".restore-1").exists());
        assert!(!dir.join(".merge-1").exists());
        integrity::ledger::act_as(None);
    }

    /// A data folder of a PC that played once, copied to another machine
    /// and started there: its folder, the old and new ids, the session and
    /// the backup of the copy.
    fn copied_pc(name: &str) -> (crate::test_support::Scratch, [String; 3], PathBuf, Core) {
        let dir = crate::test_support::scratch(name);
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        integrity::ledger::act_on_machine(Some("other-machine"));
        let copy = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let new = copy.context.device_id.clone();
        let backup = integrity::ledger::copied_from()
            .unwrap()
            .unwrap()
            .backup
            .unwrap();
        (dir, [old, new, session], PathBuf::from(backup), copy)
    }

    #[test]
    fn continue_as_down_before_swap() {
        let (dir, [_, new, _], backup, copy) = copied_pc("continue-before");
        takeover_down_at(&copy, &backup, backup::BEFORE_SWAP);
        drop(copy);
        let again = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(again.context.device_id, new);
        // Still a copy, which may continue as the old PC.
        assert!(integrity::ledger::copied_from().unwrap().is_some());
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn continue_as_down_after_swap() {
        let (dir, [old, _, session], backup, copy) = copied_pc("continue-after");
        takeover_down_at(&copy, &backup, backup::AFTER_SWAP);
        drop(copy);
        let again = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(again.context.device_id, old);
        assert_eq!(fs::read_to_string(dir.join(DEVICE_ID_FILE)).unwrap(), old);
        assert!(integrity::ledger::copied_from().unwrap().is_none());
        assert_eq!(problem_of(&again.database, &session), None);
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn copy_continues_as_old_pc() {
        let dir = crate::test_support::scratch("copy-continues");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        let session = played_once(&first.database, &old);
        drop(first);
        integrity::ledger::act_on_machine(Some("other-machine"));
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let backup = integrity::ledger::copied_from()
            .unwrap()
            .unwrap()
            .backup
            .unwrap();
        let assets = second.assets();
        let summary = backup::import_local_backup(
            &second.database,
            &assets,
            &second.context,
            Path::new(&backup),
            true,
        )
        .unwrap();
        assert_eq!(
            summary.continues_as.map(|pc| pc.device_id),
            Some(old.clone())
        );
        assert_eq!(integrity::ledger::this_device().unwrap(), old);
        assert_eq!(problem_of(&second.database, &session), None);
        // No longer a copy, now and at the next start.
        assert!(integrity::ledger::copied_from().unwrap().is_none());
        assert!(
            !fs::read_to_string(dir.join(DEVICE_KEY_BINDING_FILE))
                .unwrap()
                .contains("copied_from")
        );
        drop(second);
        let third = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(third.context.device_id, old);
        assert!(integrity::ledger::copied_from().unwrap().is_none());
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn played_copy_stays_new_pc() {
        // A copied data folder that recorded play of its own.
        let dir = crate::test_support::scratch("copy-stays");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let old = first.context.device_id.clone();
        played_once(&first.database, &old);
        drop(first);
        integrity::ledger::act_on_machine(Some("other-machine"));
        let second = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let new = second.context.device_id.clone();
        let may = |db: &Database| {
            db.with_conn(|conn| integrity::ledger::continues_copy(conn, &old))
                .unwrap()
        };
        assert!(may(&second.database));
        played_once(&second.database, &new);
        assert!(!may(&second.database));
        let backup = integrity::ledger::copied_from()
            .unwrap()
            .unwrap()
            .backup
            .unwrap();
        let summary = backup::import_local_backup(
            &second.database,
            &second.assets(),
            &second.context,
            Path::new(&backup),
            true,
        )
        .unwrap();
        assert_eq!(summary.continues_as, None);
        assert_eq!(integrity::ledger::this_device().unwrap(), new);
        integrity::ledger::act_on_machine(Some("test-machine"));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn locked_store_starts() {
        use integrity::ledger::KeyState;
        let dir = crate::test_support::scratch("locked-store");
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let key = integrity::ledger::key_id().unwrap();
        drop(first);
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_id().unwrap(), key);
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        crate::secure_storage::lock_quietly(false);
        let read = integrity::ledger::read_key(&started.database, false).unwrap();
        assert_eq!(read, KeyState::Ready);
        integrity::ledger::act_as(None);
    }

    /// A data folder in the scratch folder `name` whose session lost its
    /// game, as a restore of an older version left it, with foreign keys
    /// off, and that session.
    fn orphaned_folder(name: &str) -> (crate::test_support::Scratch, String) {
        let dir = crate::test_support::scratch(name);
        let first = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let session = played_once(&first.database, &first.context.device_id);
        execute(
            &first.database,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = (SELECT game_id FROM sessions WHERE id = '{session}');
                 PRAGMA foreign_keys=ON;"
            ),
        );
        drop(first);
        crate::secure_storage::forget_held();
        (dir, session)
    }

    /// Whether the game of `session` in `database` stands in for one the
    /// library lacked.
    fn stood_in(database: &Database, session: &str) -> bool {
        let game: String = database
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT game_id FROM sessions WHERE id = ?1",
                    [session],
                    |row| row.get(0),
                )
                .map_err(db::repo::map_db)
            })
            .unwrap();
        db::repo::games::get_game(database, &game)
            .is_ok_and(|game| db::repo::games::is_stand_in(&game))
    }

    #[test]
    fn start_fills_dangling_session() {
        let (dir, session) = orphaned_folder("dangling-start");
        // A start whose store keeps the key locked fills it all the same.
        crate::secure_storage::lock_quietly(true);
        let locked = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        crate::secure_storage::lock_quietly(false);
        assert!(stood_in(&locked.database, &session));
        assert_eq!(problem_of(&locked.database, &session), None);
        drop(locked);

        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(stood_in(&started.database, &session));
        let report = started
            .database
            .with_conn(integrity::ledger::report)
            .unwrap();
        assert_eq!(report.missing_sessions, 0);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn late_key_shares_filled_library() {
        let (dir, session) = orphaned_folder("dangling-late-key");
        crate::secure_storage::lock_quietly(true);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(stood_in(&started.database, &session));
        assert!(!integrity::ledger::may_share().unwrap());
        // The store opens while Vaultime runs, and a retry reads the key.
        crate::secure_storage::lock_quietly(false);
        assert!(read_key_again(&started.database));
        assert!(stood_in(&started.database, &session));
        assert!(integrity::ledger::may_share().unwrap());
        assert!(!binding_owes(&dir));
        let report = started
            .database
            .with_conn(integrity::ledger::report)
            .unwrap();
        assert_eq!(report.missing_sessions, 0);
        integrity::ledger::act_as(None);
    }

    /// Whether the binding in the data folder `dir` says its key owes
    /// something.
    fn binding_owes(dir: &Path) -> bool {
        let binding = fs::read_to_string(dir.join(DEVICE_KEY_BINDING_FILE)).unwrap();
        serde_json::from_str::<serde_json::Value>(&binding).unwrap()["owes"] == true
    }

    #[test]
    fn upgrade_fills_dangling_session() {
        // The key reads at the start, and the binding owes nothing.
        let (dir, session) = orphaned_folder("dangling-upgrade");
        assert!(!binding_owes(&dir));
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(stood_in(&started.database, &session));
        assert_eq!(problem_of(&started.database, &session), None);
        assert!(integrity::ledger::may_share().unwrap());
        assert!(!binding_owes(&dir));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn failed_fill_tried_at_start() {
        let (dir, session) = orphaned_folder("dangling-fill-fails");
        // The stand-in cannot go in, as on a failing disk.
        rusqlite::Connection::open(dir.join(DATABASE_FILE))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER refused BEFORE INSERT ON games
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        let failed = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(!stood_in(&failed.database, &session));
        assert!(owner_of(&failed.database, &session).is_some());
        assert!(!integrity::ledger::may_share().unwrap());
        assert!(binding_owes(&dir));
        execute(&failed.database, "DROP TRIGGER refused");
        drop(failed);
        crate::secure_storage::forget_held();

        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert!(stood_in(&started.database, &session));
        assert!(integrity::ledger::may_share().unwrap());
        assert!(!binding_owes(&dir));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn failed_key_leaves_no_file() {
        let dir = crate::test_support::scratch("new-key-fails");
        drop(boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap());
        let key = integrity::ledger::key_id().unwrap();
        crate::secure_storage::forget_held();
        crate::secure_storage::lock_quietly(true);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        crate::secure_storage::lock_quietly(false);
        // Sign with a new key, which no store takes, and whose ledger
        // cannot begin.
        execute(
            &started.database,
            "CREATE TRIGGER refused BEFORE INSERT ON ledger_entries
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        crate::secure_storage::fail_next(1, false);
        assert!(integrity::ledger::begin_anew(&started.database, true).is_err());
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        execute(&started.database, "DROP TRIGGER refused");
        drop(started);
        // The next start goes on with the key the binding names.
        drop(boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap());
        assert_eq!(integrity::ledger::key_id().unwrap(), key);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn play_after_break_awaits_key() {
        use integrity::ledger::KeyState;
        let dir = crate::test_support::scratch("break-store-refuses");
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = started.context.device_id.clone();
        let before = played_once(&started.database, &id);
        let old = integrity::ledger::key_id().unwrap();
        // Changed outside Vaultime while it runs, and the store takes no
        // new key for now.
        break_ledger(&started.database);
        crate::secure_storage::fail_next(usize::MAX, false);
        let after = integrity::ledger::recording(|| played_once(&started.database, &id));
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        // Its owed pins go on the new key's ledger, never the broken one.
        assert_eq!(problem_of(&started.database, &after), None);
        crate::secure_storage::fail_next(0, false);

        // Once it takes one, the play since is pinned under it.
        let read = integrity::ledger::read_key(&started.database, false).unwrap();
        assert_eq!(read, KeyState::Ready);
        assert_ne!(integrity::ledger::key_id().unwrap(), old);
        assert_eq!(problem_of(&started.database, &after), None);
        assert_eq!(
            problem_of(&started.database, &before).as_deref(),
            Some("ledger_broken")
        );
        integrity::ledger::act_as(None);
    }

    /// Two hours of play, in seconds, that a crash must keep.
    const PLAYED_SECS: i64 = 7_200;

    /// A PC in the scratch folder `name` whose ledger broke while a game
    /// ran, with a store that keeps its key and takes no new one, and that
    /// went down two hours later. Returns the folder, the session and its
    /// runtime in seconds then.
    fn down_after_break(name: &str) -> (crate::test_support::Scratch, String, i64) {
        let dir = crate::test_support::scratch(name);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = started.context.device_id.clone();
        let session = running(&started.database, &id);
        let interval = CHECKPOINT_PIN_INTERVAL_SECS;
        checkpoints(&started.database, &session, interval, 2 * interval);
        break_ledger(&started.database);
        crate::secure_storage::fail_next(usize::MAX, false);
        let end = 2 * interval + PLAYED_SECS;
        integrity::ledger::recording(|| {
            checkpoints(&started.database, &session, 3 * interval, end);
        });
        drop(started);
        crate::secure_storage::forget_held();
        (dir, session, end)
    }

    #[test]
    fn crash_after_break_keeps_time() {
        use integrity::ledger::KeyState;
        let (dir, session, end) = down_after_break("break-crash");
        // The next start finds the store as it was, so the key waits.
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        let session = recovered(&started.database, &session);
        assert_eq!(session.runtime_ms, end * 1_000);

        // Unlock signs the recovery late, which keeps the time.
        crate::secure_storage::fail_next(0, false);
        let read = integrity::ledger::read_key(&started.database, true).unwrap();
        assert_eq!(read, KeyState::Ready);
        assert_eq!(pinned_late(&started.database, &session.id), ["recovered"]);
        assert_eq!(
            problem_of(&started.database, &session.id).as_deref(),
            Some("ledger_broken")
        );
        integrity::ledger::act_as(None);
    }

    #[test]
    fn restart_after_break_signs_play() {
        use integrity::ledger::KeyState;
        let (dir, session, end) = down_after_break("break-restart");
        // The store takes the new key at the next start, which signs the
        // session at its newest checkpoint.
        crate::secure_storage::fail_next(0, false);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Ready);
        assert_eq!(pinned_late(&started.database, &session), ["heartbeat"]);
        let session = recovered(&started.database, &session);
        assert_eq!(session.runtime_ms, end * 1_000);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn second_wait_signs_late() {
        let dir = crate::test_support::scratch("break-second-wait");
        drop(boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap());
        crate::secure_storage::forget_held();
        // A game starts while a locked store keeps the key waiting.
        crate::secure_storage::lock_quietly(true);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = started.context.device_id.clone();
        let session = integrity::ledger::recording(|| running(&started.database, &id));
        crate::secure_storage::lock_quietly(false);
        integrity::ledger::read_key(&started.database, false).unwrap();
        let interval = CHECKPOINT_PIN_INTERVAL_SECS;
        checkpoints(&started.database, &session, interval, interval);
        // Then the ledger breaks while the store takes no new key, and the
        // game runs up to a crash.
        break_ledger(&started.database);
        crate::secure_storage::fail_next(usize::MAX, false);
        let end = interval + PLAYED_SECS;
        integrity::ledger::recording(|| {
            checkpoints(&started.database, &session, 2 * interval, end);
        });
        drop(started);
        crate::secure_storage::forget_held();

        crate::secure_storage::fail_next(0, false);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let late = pinned_late(&started.database, &session);
        assert_eq!(late, ["started", "heartbeat"]);
        let session = recovered(&started.database, &session);
        assert_eq!(session.runtime_ms, end * 1_000);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn play_from_break_keeps_time() {
        use integrity::ledger::KeyState;
        let dir = crate::test_support::scratch("break-at-play");
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = started.context.device_id.clone();
        break_ledger(&started.database);
        crate::secure_storage::fail_next(usize::MAX, false);
        // The game's start finds the break, and it runs up to a crash.
        let session = integrity::ledger::recording(|| {
            let session = running(&started.database, &id);
            let interval = CHECKPOINT_PIN_INTERVAL_SECS;
            checkpoints(&started.database, &session, interval, PLAYED_SECS);
            session
        });
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        assert_eq!(problem_of(&started.database, &session), None);
        drop(started);
        crate::secure_storage::forget_held();

        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let session = recovered(&started.database, &session);
        assert_eq!(session.runtime_ms, PLAYED_SECS * 1_000);
        crate::secure_storage::fail_next(0, false);
        integrity::ledger::read_key(&started.database, true).unwrap();
        // The late pin of the recovery vouches for the time it kept.
        assert_eq!(problem_of(&started.database, &session.id), None);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn break_at_start_awaits_key() {
        use integrity::ledger::KeyState;
        let dir = crate::test_support::scratch("break-at-start");
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        let id = started.context.device_id.clone();
        let before = played_once(&started.database, &id);
        let old = integrity::ledger::key_id().unwrap();
        break_ledger(&started.database);
        drop(started);
        crate::secure_storage::forget_held();

        // A start that finds the break while the store takes no new key
        // goes on with the key waiting.
        crate::secure_storage::fail_next(usize::MAX, false);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        let after = integrity::ledger::recording(|| played_once(&started.database, &id));
        drop(started);
        crate::secure_storage::forget_held();

        // So does a restart before Unlock, and Unlock signs the play since.
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_state().unwrap(), KeyState::Waiting);
        assert_eq!(problem_of(&started.database, &after), None);
        crate::secure_storage::fail_next(0, false);
        let read = integrity::ledger::read_key(&started.database, true).unwrap();
        assert_eq!(read, KeyState::Ready);
        assert_ne!(integrity::ledger::key_id().unwrap(), old);
        assert_eq!(pinned_late(&started.database, &after), ["ended"]);
        assert_eq!(problem_of(&started.database, &after), None);
        assert_eq!(
            problem_of(&started.database, &before).as_deref(),
            Some("ledger_broken")
        );
        integrity::ledger::act_as(None);
    }

    #[test]
    fn unbegun_ledger_stops_start() {
        let dir = crate::test_support::scratch("ledger-unbegun");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(DEVICE_ID_FILE), "this-pc").unwrap();
        // A database from before ledgers, which cannot take an entry now.
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        devices::ensure_device(&database, "this-pc", "linux", "0.0.0").unwrap();
        let session = played_once(&database, "this-pc");
        execute(
            &database,
            "DELETE FROM ledger_entries;
             CREATE TRIGGER refused BEFORE INSERT ON ledger_entries
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        drop(database);

        let Err(Stop::Fatal(message)) = boot(dir.to_path_buf(), |_, _| unreachable!()) else {
            panic!("the start stops");
        };
        assert!(message.contains("could not begin the ledger"), "{message}");
        assert!(!dir.join(DEVICE_KEY_BINDING_FILE).exists());

        // Once it can, it begins with the sessions it finds.
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        execute(&database, "DROP TRIGGER refused");
        drop(database);
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(problem_of(&started.database, &session), None);
        integrity::ledger::act_as(None);
    }

    /// A data folder of `this-pc` from before ledgers with one session,
    /// whose start went down after it loaded its key. Returns the session.
    fn down_after_key(dir: &Path) -> String {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(DEVICE_ID_FILE), "this-pc").unwrap();
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        devices::ensure_device(&database, "this-pc", "linux", "0.0.0").unwrap();
        let session = played_once(&database, "this-pc");
        execute(&database, "DELETE FROM ledger_entries");
        drop(database);
        integrity::ledger::load_key(dir, "this-pc").unwrap();
        assert!(unbegun(dir));
        session
    }

    /// Whether the binding in `dir` says the ledger of its key did not begin.
    fn unbegun(dir: &Path) -> bool {
        fs::read_to_string(dir.join(DEVICE_KEY_BINDING_FILE))
            .unwrap()
            .contains("\"unbegun\": true")
    }

    #[test]
    fn first_start_down_before_begin() {
        let dir = crate::test_support::scratch("down-before-begin");
        let session = down_after_key(&dir);

        // The next start begins as a first one, with the sessions it finds.
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(problem_of(&started.database, &session), None);
        assert!(!unbegun(&dir));
        integrity::ledger::act_as(None);
    }

    #[test]
    fn first_start_down_before_move() {
        let dir = crate::test_support::scratch("down-before-move");
        let session = down_after_key(&dir);
        let key = integrity::ledger::key_id().unwrap();
        // The first entry committed, the binding was not told.
        let database = Database::open(&dir.join(DATABASE_FILE)).unwrap();
        drop(database.with_transaction(integrity::ledger::open).unwrap());
        drop(database);

        // The next start goes on with that key and notes it began.
        let started = boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_id().unwrap(), key);
        assert_eq!(problem_of(&started.database, &session), None);
        assert!(!unbegun(&dir));
        let listed = fs::read_to_string(dir.join(DEVICE_KEYS_FILE)).unwrap();
        assert!(listed.contains(&key));
        drop(started);
        boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        assert_eq!(integrity::ledger::key_id().unwrap(), key);
        integrity::ledger::act_as(None);
    }

    #[test]
    fn database_lookup_failure_stops_start() {
        let dir = crate::test_support::scratch("device-unlooked");
        fs::create_dir_all(&dir).unwrap();
        // No system takes a name with a zero in it.
        let Err(Stop::Fatal(message)) = device_id(&dir, Path::new("vault\0time.db")) else {
            panic!("the start stops");
        };
        assert!(message.contains("look for its database"), "{message}");
        assert!(!dir.join(DEVICE_ID_FILE).exists(), "no id made up");
    }
}
