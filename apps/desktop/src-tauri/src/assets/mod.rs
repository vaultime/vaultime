// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Artwork scanning, thumbnail caching and cover selection.

pub mod app_icon;
pub mod art;
pub mod crop;
pub mod tint;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

use base64::Engine;
use image::ImageFormat;
use image::imageops::FilterType;
use log::warn;
use serde::Serialize;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::constants::{
    ART_THREADS_MAX, ARTWORK_BACKFILL_SETTING, ARTWORK_BACKFILL_VERSION,
    ARTWORK_PENALTY_SCREENSHOT_PATH, ARTWORK_SCORE_COVER, ARTWORK_SCORE_HERO, ARTWORK_SCORE_LOGO,
    ARTWORK_SCORE_POSTER, ARTWORK_SCORE_SCREENSHOT, ARTWORK_SCORE_STEAM_COVER,
    ARTWORK_SWEEP_MIN_AGE, ASSET_SCAN_DEPTH, ASSET_STAGING_DIR, BANNER_HEIGHT_PX, BANNER_WIDTH_PX,
    CACHED_JPEG_QUALITY, COVER_HEIGHT_PX, COVER_WIDTH_PX, ICON_MAX_SIZE_PX,
    MAX_ARTWORK_SOURCE_BYTES, MAX_LIBRARY_PREVIEWS, MAX_SCANNED_ASSETS, PLAYER_ARTWORK_SOURCE,
    SCREENSHOT_MAX_HEIGHT_PX, SCREENSHOT_MAX_WIDTH_PX, STEAM_SOURCE,
};
use crate::db::connection::Database;
use crate::db::models::{CropRect, Game, GameAsset, GameMetadata};
use crate::db::repo::{game_assets, games, settings};
use crate::discovery::steam;
use crate::error::{Result, VaultimeError};
use crop::{ArtworkSource, decode_artwork, fill_crop, render_cover};
use tint::ArtTint;

const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "ico"];

#[derive(Debug)]
pub struct AssetManager {
    cache_dir: PathBuf,
}

impl AssetManager {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self { cache_dir }
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }
}

/// The folder beside the cache at `cache_dir` where an image comes together
/// before it moves in, see `ASSET_STAGING_DIR`. It is on the same volume, so
/// the move is a rename.
pub(crate) fn staging_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.with_file_name(ASSET_STAGING_DIR)
}

/// A fresh name in the folder beside the cache at `cache_dir` for a file
/// that moves into the cache once whole.
pub(crate) fn passing_file(cache_dir: &Path) -> io::Result<PathBuf> {
    let staging = staging_dir(cache_dir);
    fs::create_dir_all(&staging)?;
    Ok(staging.join(format!("{}.tmp", uuid::Uuid::new_v4())))
}

/// Held while a restore swaps the artwork cache and while a file moves into
/// it, so a move never meets a swap halfway, which on Windows fails the one
/// that comes second.
static SWAPPING: Mutex<()> = Mutex::new(());

#[cfg(test)]
thread_local! {
    /// Runs on this thread when it finds `SWAPPING` taken and is about to
    /// wait for it, for tests of what that lock keeps apart.
    pub(crate) static SWAP_WAITING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

pub(crate) fn swapping_cache() -> MutexGuard<'static, ()> {
    match SWAPPING.try_lock() {
        Ok(guard) => return guard,
        Err(TryLockError::Poisoned(poisoned)) => return poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {}
    }
    #[cfg(test)]
    if let Some(waiting) = SWAP_WAITING.with(std::cell::RefCell::take) {
        waiting();
    }
    SWAPPING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `bytes` to `target` in the cache at `cache_dir` through a passing
/// file beside it, so the cache never holds a file still open and a reader
/// never finds half of one, and moves it in while no restore swaps the
/// cache. A file there already is replaced.
pub(crate) fn write_into_cache(cache_dir: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let passing = passing_file(cache_dir)?;
    let moved = fs::write(&passing, bytes).and_then(|()| {
        let _swap = swapping_cache();
        fs::rename(&passing, target)
    });
    if moved.is_err() {
        let _ = fs::remove_file(&passing);
    }
    moved
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameAssetView {
    pub id: String,
    pub game_id: String,
    pub asset_type: String,
    pub source: String,
    pub file_path: String,
    pub cache_path: Option<String>,
    pub hash: Option<String>,
    pub created_at: String,
    /// The cached image as the window loads it, None without one.
    pub image_url: Option<String>,
    /// Its thumbnail for tiles and lists, or the image where it is small.
    pub thumb_url: Option<String>,
    /// The colors of the image, worked out for the covers of the library.
    pub tint: Option<ArtTint>,
    pub is_preferred: bool,
}

pub fn list_game_assets(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
) -> Result<Vec<GameAssetView>> {
    let game = games::get_game(db, game_id)?;
    let assets = game_assets::list_assets_for_game(db, game_id)?;
    let preferred_asset_id = preferred_asset_id(&game);
    Ok(build_asset_views(
        &assets,
        preferred_asset_id.as_deref(),
        asset_manager.cache_dir(),
    ))
}

/// One cover per game with its thumbnail and colors. When the preferred
/// cover cannot be read, the next readable asset stands in.
pub fn list_preferred_game_assets(
    db: &Database,
    asset_manager: &AssetManager,
) -> Result<Vec<GameAssetView>> {
    let cache_dir = asset_manager.cache_dir();
    let mut by_game = game_assets::list_assets_by_game(db)?;
    // Each game's assets in the order they stand in, the preferred one first.
    let candidates: Vec<Vec<(GameAsset, bool)>> = games::list_all_games(db)?
        .iter()
        .map(|game| {
            let mut assets = by_game.remove(&game.id).unwrap_or_default();
            let preferred = resolve_preferred(&assets, preferred_asset_id(game).as_deref())
                .map(|asset| asset.id.clone());
            assets.sort_by_key(|asset| Some(&asset.id) != preferred.as_ref());
            assets
                .into_iter()
                .map(|asset| {
                    let is_preferred = Some(&asset.id) == preferred.as_ref();
                    (asset, is_preferred)
                })
                .collect()
        })
        .collect();

    // Covers whose thumbnail and colors are kept show right away, the others
    // open their image, on a few threads.
    let mut covers = Vec::with_capacity(candidates.len());
    let mut unread = Vec::new();
    for (index, assets) in candidates.iter().enumerate() {
        let mut cover = None;
        for (asset, is_preferred) in assets {
            let Some(cache_path) = asset.cache_path.as_deref() else {
                continue;
            };
            match art::known_cover(cache_dir, cache_path) {
                art::Known::Art(art) => cover = Some(asset_view(asset, Some(art), *is_preferred)),
                art::Known::Unread => unread.push(index),
                art::Known::Missing => continue,
            }
            break;
        }
        covers.push(cover);
    }
    let made = in_parallel(&unread, |&index| {
        candidates[index].iter().find_map(|(asset, is_preferred)| {
            let cache_path = asset.cache_path.as_deref()?;
            let art = art::cover_art(cache_dir, cache_path)
                .inspect_err(|error| log::debug!("cover {cache_path} not shown: {error}"))
                .ok()?;
            Some(asset_view(asset, Some(art), *is_preferred))
        })
    });
    for (index, cover) in unread.into_iter().zip(made) {
        covers[index] = cover;
    }
    Ok(covers.into_iter().flatten().collect())
}

/// Runs `work` on a few threads, as each item opens an image, and keeps the
/// order. An item whose work panicked gives None.
fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    work: impl Fn(&T) -> Option<R> + Sync,
) -> Vec<Option<R>> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(ART_THREADS_MAX)
        .min(items.len());
    if threads <= 1 {
        return items.iter().map(&work).collect();
    }
    let work = &work;
    std::thread::scope(|scope| {
        let parts: Vec<_> = items
            .chunks(items.len().div_ceil(threads))
            .map(|part| {
                (
                    part.len(),
                    scope.spawn(move || part.iter().map(work).collect::<Vec<_>>()),
                )
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|(count, part)| {
                part.join()
                    .unwrap_or_else(|_| std::iter::repeat_with(|| None).take(count).collect())
            })
            .collect()
    })
}

/// The covers of some games as data URLs, for pictures the page draws and
/// saves, which cannot take images of the art scheme.
pub fn cover_data_urls(
    db: &Database,
    asset_manager: &AssetManager,
    game_ids: &[String],
) -> Result<HashMap<String, String>> {
    let cache_dir = asset_manager.cache_dir();
    Ok(list_preferred_game_assets(db, asset_manager)?
        .into_iter()
        .filter(|cover| game_ids.contains(&cover.game_id))
        .filter_map(|cover| {
            let path = art::image_path(cache_dir, cover.cache_path.as_deref()?)?;
            Some((cover.game_id, data_url_of(&path).ok()?))
        })
        .collect())
}

/// Removes the artwork of the games `ids`, once their rows are gone.
pub(crate) fn remove_game_caches(asset_manager: &AssetManager, ids: &[String]) {
    for id in ids {
        remove_game_cache(asset_manager, id);
    }
}

/// A single folder or file name, never a path, so an id or name from a
/// restored backup cannot point outside the folder it is joined to. Names
/// Windows changes or reserves are refused too: it drops trailing dots and
/// spaces, so `...` would name the folder itself.
pub(crate) fn is_plain_name(value: &str) -> bool {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let mut components = Path::new(value).components();
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered_device = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.ends_with(|last: char| last.is_ascii_digit());
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) && !value.contains(['/', '\\', ':'])
        && !value.ends_with(['.', ' '])
        && !RESERVED.contains(&stem.as_str())
        && !numbered_device
}

/// A failure only leaves unused files behind, so it is logged and not returned.
fn remove_game_cache(asset_manager: &AssetManager, game_id: &str) {
    if !is_plain_name(game_id) {
        return;
    }

    let game_cache_dir = asset_manager.cache_dir().join(game_id);
    match fs::remove_dir_all(&game_cache_dir) {
        Err(error) if error.kind() != ErrorKind::NotFound => warn!(
            "failed to remove cached artwork {}: {error}",
            game_cache_dir.display()
        ),
        _ => {}
    }
}

pub fn scan_game_assets(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
) -> Result<Vec<GameAssetView>> {
    let game = games::get_game(db, game_id)?;
    let existing = game_assets::list_assets_for_game(db, game_id)?;
    let (player, found): (Vec<GameAsset>, Vec<GameAsset>) = existing
        .into_iter()
        .partition(|asset| asset.source == PLAYER_ARTWORK_SOURCE);
    // A file the player added or framed is not offered again.
    let player_paths: HashSet<&str> = player
        .iter()
        .map(|asset| asset.file_path.as_str())
        .collect();
    let player_hashes: HashSet<&str> = player
        .iter()
        .filter_map(|asset| asset.hash.as_deref())
        .collect();
    let candidates: Vec<AssetCandidate> = find_candidates(&game)?
        .into_iter()
        .filter(|candidate| !player_paths.contains(candidate.path.to_string_lossy().as_ref()))
        .take(MAX_SCANNED_ASSETS)
        .collect();
    let candidate_paths: HashSet<String> = candidates
        .iter()
        .map(|candidate| candidate.path.to_string_lossy().into_owned())
        .collect();

    // Images found before and found again stay, with their ids, so the cover
    // in use stays. Images no longer found go once the scan found another.
    let (kept, gone): (Vec<GameAsset>, Vec<GameAsset>) = found.into_iter().partition(|asset| {
        candidate_paths.contains(&asset.file_path)
            && asset
                .cache_path
                .as_deref()
                .is_some_and(|path| Path::new(path).is_file())
    });
    let gone_ids: HashSet<&str> = gone.iter().map(|asset| asset.id.as_str()).collect();

    for candidate in &candidates {
        let path = candidate.path.to_string_lossy();
        let known = kept.iter().find(|asset| asset.file_path == path);
        let bytes = match read_artwork(&candidate.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                warn!(
                    "failed to read artwork candidate for {}: {error}",
                    game.title
                );
                continue;
            }
        };
        let hash = crate::hex::encode(&Sha256::digest(&bytes));
        // Unchanged since the last scan, or the player's own image already.
        if known.is_some_and(|asset| asset.hash.as_deref() == Some(hash.as_str()))
            || player_hashes.contains(hash.as_str())
        {
            continue;
        }
        let cached = match cache_candidate(asset_manager, &game, candidate, &bytes, hash) {
            Ok(cached) => cached,
            Err(error) => {
                warn!(
                    "failed to cache artwork candidate {} for game {}: {error}",
                    candidate.path.display(),
                    game.title
                );
                continue;
            }
        };
        match known {
            // The file changed, so its cached copy is made again under the same id.
            Some(asset) => {
                game_assets::refresh_asset_image(
                    db,
                    &asset.id,
                    &cached.asset_type,
                    &cached.cache_path,
                    &cached.hash,
                )?;
                cleanup_assets(asset_manager, std::slice::from_ref(asset));
            }
            None => {
                game_assets::create_asset(
                    db,
                    game_id,
                    &cached.asset_type,
                    &cached.source,
                    &cached.file_path,
                    Some(&cached.cache_path),
                    Some(&cached.hash),
                )?;
            }
        }
    }

    // Candidates come best first, so the first one found is the best.
    let all_assets = game_assets::list_assets_for_game(db, game_id)?;
    let best_found = candidates.iter().find_map(|candidate| {
        all_assets.iter().find(|asset| {
            asset.source != PLAYER_ARTWORK_SOURCE
                && !gone_ids.contains(asset.id.as_str())
                && asset.file_path == candidate.path.to_string_lossy().as_ref()
        })
    });
    // A scan that finds nothing, as for a game whose folder is gone or a
    // phone's game, which has none, keeps every image the game has.
    if best_found.is_some() {
        for asset in &gone {
            game_assets::delete_asset(db, &asset.id)?;
        }
        cleanup_assets(asset_manager, &gone);
    }
    ensure_preferred_asset(db, game_id, best_found.map(|asset| asset.id.as_str()))?;

    list_game_assets(db, asset_manager, game_id)
}

/// Scans every Steam game once for the covers Steam keeps, skipping games
/// that already have one or an image the user added. Returns how many games
/// were scanned. Runs again only when `ARTWORK_BACKFILL_VERSION` changes.
pub fn backfill_steam_covers(db: &Database, asset_manager: &AssetManager) -> Result<usize> {
    if settings::get_setting(db, ARTWORK_BACKFILL_SETTING)?.as_deref()
        == Some(ARTWORK_BACKFILL_VERSION)
    {
        return Ok(0);
    }

    let mut scanned = 0;
    for game in games::list_local_games(db)? {
        if game.launcher_source.as_deref() != Some(STEAM_SOURCE) {
            continue;
        }
        let assets = game_assets::list_assets_for_game(db, &game.id)?;
        if assets
            .iter()
            .any(|asset| asset.source == "steam_cache" || asset.source == PLAYER_ARTWORK_SOURCE)
        {
            continue;
        }
        match scan_game_assets(db, asset_manager, &game.id) {
            Ok(_) => scanned += 1,
            Err(error) => warn!("artwork backfill failed for {}: {error}", game.title),
        }
    }

    settings::set_setting(db, ARTWORK_BACKFILL_SETTING, ARTWORK_BACKFILL_VERSION)?;
    Ok(scanned)
}

/// Removes cached images that no asset uses any more, as a crash between
/// writing an image and its row leaves them behind. Only images in the game
/// folders of the cache go, once they are `ARTWORK_SWEEP_MIN_AGE` old, and
/// so do files of that age that a crash left in the folder beside it.
/// Returns how many images went.
pub fn sweep_cache(db: &Database, asset_manager: &AssetManager) -> Result<usize> {
    if let Ok(passing) = fs::read_dir(staging_dir(asset_manager.cache_dir())) {
        for file in passing.flatten() {
            let old = file
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= ARTWORK_SWEEP_MIN_AGE);
            if old && file.file_type().is_ok_and(|kind| kind.is_file()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
    // Matched by game folder and file name, so a cache that moved still counts.
    let used: HashSet<(String, String)> = game_assets::list_cache_paths(db)?
        .iter()
        .filter_map(|path| cache_key(Path::new(path)))
        .collect();
    let used_stems: HashSet<(String, String)> = used
        .iter()
        .filter_map(|(folder, file)| Some((folder.clone(), file.split_once('.')?.0.to_owned())))
        .collect();
    let Ok(folders) = fs::read_dir(asset_manager.cache_dir()) else {
        return Ok(0);
    };
    // Game folders and cached images are both named by a UUID.
    let is_id = |name: &str| uuid::Uuid::parse_str(name).is_ok();
    let mut removed = 0;
    for folder in folders.flatten() {
        if !folder.file_type().is_ok_and(|kind| kind.is_dir())
            || !is_id(&folder.file_name().to_string_lossy())
        {
            continue;
        }
        let Ok(files) = fs::read_dir(folder.path()) else {
            continue;
        };
        let folder_name = folder.file_name().to_string_lossy().into_owned();
        for file in files.flatten() {
            let path = file.path();
            let is_file = file.file_type().is_ok_and(|kind| kind.is_file());
            let cached_image = is_file
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(is_id)
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("jpg")
                            || extension.eq_ignore_ascii_case("png")
                    });
            let old = file
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= ARTWORK_SWEEP_MIN_AGE);
            let name = file.file_name().to_string_lossy().into_owned();
            // Colors and passing files go with their image, and a passing
            // file left by a crash goes too.
            let derived = is_file
                && art::derived_from(&name).is_some_and(|stem| {
                    art::is_passing(&name)
                        || !used_stems.contains(&(folder_name.clone(), stem.to_owned()))
                });
            let unused = cache_key(&path).is_some_and(|key| !used.contains(&key));
            if old && ((cached_image && unused) || derived) && fs::remove_file(&path).is_ok() {
                removed += usize::from(cached_image);
            }
        }
    }
    Ok(removed)
}

/// The game folder and file name of a cached image.
fn cache_key(path: &Path) -> Option<(String, String)> {
    let file = path.file_name()?.to_string_lossy().into_owned();
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    Some((folder, file))
}

/// Opens an image file for the crop dialog.
pub fn open_artwork_file(source_path: &str) -> Result<ArtworkSource> {
    let path = Path::new(source_path);
    let image = decode_artwork(&read_artwork(path)?, path)?;
    ArtworkSource::new(&image, true, None)
}

/// Opens the image behind a cover for the crop dialog: the original file
/// while it still holds the same image, otherwise the cached cover.
pub fn open_game_asset_source(
    db: &Database,
    game_id: &str,
    asset_id: &str,
) -> Result<ArtworkSource> {
    let (game, asset) = game_and_asset(db, game_id, asset_id)?;
    let (image, from_original) = asset_source(&asset)?;
    let crop = from_original
        .then(|| {
            parse_game_metadata(&game)
                .cover_crops
                .get(&asset.id)
                .copied()
        })
        .flatten();
    ArtworkSource::new(&image, from_original, crop)
}

/// Adds an image file as the game's cover, cut by `crop` or from the middle.
/// A file that is already one of the game's images is cut again instead of
/// added twice.
pub fn import_game_asset(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
    source_path: &str,
    crop: Option<CropRect>,
) -> Result<Vec<GameAssetView>> {
    add_cover(
        db,
        asset_manager,
        game_id,
        source_path,
        crop,
        PLAYER_ARTWORK_SOURCE,
    )?;
    list_game_assets(db, asset_manager, game_id)
}

/// `import_game_asset` for an image from `source`, like the player's own
/// picture or an app's icon. One the player picked, from
/// `PLAYER_ARTWORK_SOURCE`, notes their change in the same transaction.
pub(crate) fn add_cover(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
    source_path: &str,
    crop: Option<CropRect>,
    source: &str,
) -> Result<()> {
    let game = games::get_game(db, game_id)?;
    let path = Path::new(source_path);
    let bytes = read_artwork(path)?;
    let hash = crate::hex::encode(&Sha256::digest(&bytes));
    let image = decode_artwork(&bytes, path)?;
    let crop = crop.unwrap_or_else(|| fill_crop(image.width(), image.height()));
    let cache_path = cache_cover(asset_manager, &game, &image, crop)?;

    let replaced = db.with_transaction(|conn| {
        let existing = game_assets::list_assets_for_game_in(conn, game_id)?
            .into_iter()
            .find(|asset| asset.hash.as_deref() == Some(hash.as_str()));
        let asset = match &existing {
            // The same image from wherever the player picked it now.
            Some(asset) => game_assets::replace_asset_image_in(
                conn,
                &asset.id,
                "cover",
                source,
                source_path,
                &cache_path,
            )?,
            None => game_assets::create_asset_in(
                conn,
                game_id,
                "cover",
                source,
                source_path,
                Some(&cache_path),
                Some(&hash),
            )?,
        };
        use_cover_in(conn, game_id, &asset.id, Some(crop))?;
        if source == PLAYER_ARTWORK_SOURCE {
            settings::note_player_change(conn)?;
        }
        Ok(existing)
    })?;
    if let Some(asset) = replaced {
        drop_old_cover(asset_manager, &asset, &cache_path);
    }
    Ok(())
}

/// Deletes one of the game's images with its cached copy, never the file it
/// came from, so a scan of the folder finds a found image again. When it was
/// the cover, the next image takes over, the player's own first.
pub fn delete_game_asset(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
    asset_id: &str,
) -> Result<Vec<GameAssetView>> {
    let (_, asset) = game_and_asset(db, game_id, asset_id)?;
    db.with_transaction(|conn| {
        game_assets::delete_asset_in(conn, &asset.id)?;
        games::change_metadata_in(conn, game_id, |metadata| {
            metadata.cover_crops.remove(&asset.id);
        })?;
        // The next image takes over when it was the cover.
        ensure_preferred_asset_in(conn, game_id, None)?;
        settings::note_player_change(conn)
    })?;
    // Once no row points at it.
    cleanup_assets(asset_manager, std::slice::from_ref(&asset));
    list_game_assets(db, asset_manager, game_id)
}

/// Cuts one of the game's images again and makes it the cover. It stays one
/// asset, now marked as picked by the player so a folder scan keeps it.
pub fn crop_game_asset(
    db: &Database,
    asset_manager: &AssetManager,
    game_id: &str,
    asset_id: &str,
    crop: CropRect,
) -> Result<Vec<GameAssetView>> {
    let (game, asset) = game_and_asset(db, game_id, asset_id)?;
    let (image, from_original) = asset_source(&asset)?;
    let cache_path = cache_cover(asset_manager, &game, &image, crop)?;
    db.with_transaction(|conn| {
        game_assets::replace_asset_image_in(
            conn,
            &asset.id,
            "cover",
            PLAYER_ARTWORK_SOURCE,
            &asset.file_path,
            &cache_path,
        )?;
        // A crop of the cached cover says nothing about the original file.
        use_cover_in(conn, &game.id, &asset.id, from_original.then_some(crop))?;
        settings::note_player_change(conn)
    })?;
    drop_old_cover(asset_manager, &asset, &cache_path);
    list_game_assets(db, asset_manager, game_id)
}

fn game_and_asset(db: &Database, game_id: &str, asset_id: &str) -> Result<(Game, GameAsset)> {
    let game = games::get_game(db, game_id)?;
    let asset = game_assets::get_asset(db, asset_id)?;
    if asset.game_id != game.id {
        return Err(VaultimeError::Asset(
            "asset does not belong to the requested game".into(),
        ));
    }
    Ok((game, asset))
}

/// The original file when it still matches the hash taken when it was added,
/// so a moved or changed file, or a path from another PC, is never used.
/// Otherwise the cached copy. The original is read only when it is a local
/// path, as it may come from a restored backup.
fn asset_source(asset: &GameAsset) -> Result<(image::DynamicImage, bool)> {
    let original = Path::new(&asset.file_path);
    if let Some(expected) = asset.hash.as_deref()
        && is_local_path(original)
        && let Ok(bytes) = read_artwork(original)
        && crate::hex::encode(&Sha256::digest(&bytes)) == expected
        && let Ok(image) = decode_artwork(&bytes, original)
    {
        return Ok((image, true));
    }

    let cached = Path::new(
        asset
            .cache_path
            .as_deref()
            .ok_or_else(|| VaultimeError::Asset("artwork has no cached copy".into()))?,
    );
    Ok((decode_artwork(&read_artwork(cached)?, cached)?, false))
}

/// Writes a cropped cover into the game's cache folder and returns its path.
fn cache_cover(
    asset_manager: &AssetManager,
    game: &Game,
    image: &image::DynamicImage,
    crop: CropRect,
) -> Result<String> {
    let cover = image::DynamicImage::ImageRgba8(render_cover(image, crop)?);
    let cache_path = write_cached_image(asset_manager, game, &cover, true)?;
    Ok(cache_path.to_string_lossy().to_string())
}

/// Removes the cached file `asset` had before it was pointed at the new
/// cover at `cache_path`, once the change went in.
fn drop_old_cover(asset_manager: &AssetManager, asset: &GameAsset, cache_path: &str) {
    if asset.cache_path.as_deref() != Some(cache_path) {
        cleanup_assets(asset_manager, std::slice::from_ref(asset));
    }
}

/// Makes an asset the cover and remembers its crop, in a transaction of the
/// caller. Crops of assets that are gone are dropped on the way.
fn use_cover_in(
    conn: &rusqlite::Connection,
    game_id: &str,
    asset_id: &str,
    crop: Option<CropRect>,
) -> Result<()> {
    let assets: HashSet<String> = game_assets::list_assets_for_game_in(conn, game_id)?
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    games::change_metadata_in(conn, game_id, |metadata| {
        metadata.preferred_cover_asset_id = Some(asset_id.to_string());
        metadata.cover_crops.retain(|id, _| assets.contains(id));
        match crop {
            Some(crop) => metadata.cover_crops.insert(asset_id.to_string(), crop),
            None => metadata.cover_crops.remove(asset_id),
        };
    })?;
    Ok(())
}

pub fn set_preferred_game_asset(db: &Database, game_id: &str, asset_id: &str) -> Result<bool> {
    let game = games::get_game(db, game_id)?;
    let asset = game_assets::get_asset(db, asset_id)?;
    if asset.game_id != game.id {
        return Err(VaultimeError::Asset(
            "asset does not belong to the requested game".into(),
        ));
    }

    db.with_transaction(|conn| {
        games::change_metadata_in(conn, &game.id, |metadata| {
            metadata.preferred_cover_asset_id = Some(asset.id);
        })?;
        settings::note_player_change(conn)
    })?;
    Ok(true)
}

/// Keeps the cover the game has while it exists. Otherwise the player's own
/// image takes over, then the best found one, then any. The cover is read
/// in the transaction that writes it, so one the player picked meanwhile
/// stays.
fn ensure_preferred_asset(
    db: &Database,
    game_id: &str,
    best_found_asset_id: Option<&str>,
) -> Result<()> {
    db.with_transaction(|conn| ensure_preferred_asset_in(conn, game_id, best_found_asset_id))
}

/// `ensure_preferred_asset` in a transaction of the caller.
fn ensure_preferred_asset_in(
    conn: &rusqlite::Connection,
    game_id: &str,
    best_found_asset_id: Option<&str>,
) -> Result<()> {
    let assets = game_assets::list_assets_for_game_in(conn, game_id)?;
    let find = |asset_id: &str| assets.iter().find(|asset| asset.id == asset_id);
    games::change_metadata_in(conn, game_id, |metadata| {
        metadata.preferred_cover_asset_id = metadata
            .preferred_cover_asset_id
            .as_deref()
            .and_then(find)
            .or_else(|| {
                assets
                    .iter()
                    .find(|asset| asset.source == PLAYER_ARTWORK_SOURCE)
            })
            .or_else(|| best_found_asset_id.and_then(find))
            .or_else(|| assets.first())
            .map(|asset| asset.id.clone());
    })?;
    Ok(())
}

/// The preferred asset while it still exists, otherwise the first one.
fn resolve_preferred<'a>(
    assets: &'a [GameAsset],
    preferred_asset_id: Option<&str>,
) -> Option<&'a GameAsset> {
    preferred_asset_id
        .and_then(|asset_id| assets.iter().find(|asset| asset.id == asset_id))
        .or_else(|| assets.first())
}

fn build_asset_views(
    assets: &[GameAsset],
    preferred_asset_id: Option<&str>,
    cache_dir: &Path,
) -> Vec<GameAssetView> {
    let preferred = resolve_preferred(assets, preferred_asset_id);
    assets
        .iter()
        .take(MAX_LIBRARY_PREVIEWS)
        .map(|asset| {
            let art = asset
                .cache_path
                .as_deref()
                .and_then(|cache_path| art::image_art(cache_dir, cache_path));
            asset_view(asset, art, preferred.is_some_and(|p| p.id == asset.id))
        })
        .collect()
}

fn asset_view(asset: &GameAsset, art: Option<art::Art>, is_preferred: bool) -> GameAssetView {
    let (image_url, thumb_url, tint) = art.map_or((None, None, None), |art| {
        (Some(art.image_url), Some(art.thumb_url), art.tint)
    });
    GameAssetView {
        id: asset.id.clone(),
        game_id: asset.game_id.clone(),
        asset_type: asset.asset_type.clone(),
        source: asset.source.clone(),
        file_path: asset.file_path.clone(),
        cache_path: asset.cache_path.clone(),
        hash: asset.hash.clone(),
        created_at: asset.created_at.clone(),
        image_url,
        thumb_url,
        tint,
        is_preferred,
    }
}

/// Only the cached copy is shown. The original path can come from another PC
/// through a restored backup, so it is never read here.
fn data_url_of(path: &Path) -> Result<String> {
    let bytes = read_artwork(path)?;
    let mime = mime_for_path(path);
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{encoded}"))
}

fn find_candidates(game: &Game) -> Result<Vec<AssetCandidate>> {
    let roots = scan_roots(game);
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();

    // Steam keeps a portrait cover for every game it installs.
    if game.launcher_source.as_deref() == Some(STEAM_SOURCE)
        && let Some(folder) = &game.install_folder
        && let Some(cover) = steam::cached_cover(Path::new(folder))
    {
        seen.insert(cover.to_string_lossy().into_owned());
        candidates.push(AssetCandidate {
            path: cover,
            asset_type: "cover".into(),
            source: "steam_cache".into(),
            score: ARTWORK_SCORE_STEAM_COVER,
        });
    }

    for root in roots {
        for entry in WalkDir::new(root)
            .max_depth(ASSET_SCAN_DEPTH)
            .follow_links(false)
            .into_iter()
            .filter_map(std::result::Result::ok)
        {
            if !entry.file_type().is_file() {
                continue;
            }

            let path = entry.path();
            if !is_supported_image(path) {
                continue;
            }

            let canonical = path.to_string_lossy().to_string();
            if !seen.insert(canonical.clone()) {
                continue;
            }

            candidates.push(AssetCandidate {
                path: PathBuf::from(canonical),
                asset_type: classify_asset_type(path),
                source: "scanned_local".into(),
                score: score_candidate(path),
            });
        }
    }

    candidates.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(candidates)
}

fn scan_roots(game: &Game) -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(folder) = &game.install_folder {
        let path = PathBuf::from(folder);
        if path.is_dir() {
            roots.push(path);
        }
    }

    if let Some(executable) = &game.executable_path {
        let executable_path = PathBuf::from(executable);
        if let Some(parent) = executable_path.parent() {
            let path = parent.to_path_buf();
            if path.is_dir() && !roots.contains(&path) {
                roots.push(path);
            }
        }
    }

    roots
}

fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SUPPORTED_IMAGE_EXTENSIONS
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(extension))
        })
}

fn classify_asset_type(path: &Path) -> String {
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if name.contains("banner") || name.contains("hero") {
        "banner".into()
    } else if name.contains("icon") || name.contains("logo") {
        "icon".into()
    } else if name.contains("shot") || name.contains("screen") {
        "screenshot".into()
    } else {
        "cover".into()
    }
}

fn score_candidate(path: &Path) -> i32 {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let path_text = path.to_string_lossy().to_ascii_lowercase();

    let mut score = 0;
    if file_name.contains("cover") || file_name.contains("capsule") {
        score += ARTWORK_SCORE_COVER;
    }
    if file_name.contains("poster") || file_name.contains("banner") {
        score += ARTWORK_SCORE_POSTER;
    }
    if file_name.contains("hero") || file_name.contains("art") {
        score += ARTWORK_SCORE_HERO;
    }
    if file_name.contains("logo") || file_name.contains("icon") {
        score += ARTWORK_SCORE_LOGO;
    }
    if file_name.contains("screenshot") || file_name.contains("screen") {
        score += ARTWORK_SCORE_SCREENSHOT;
    }
    if path_text.contains("screenshot") {
        score -= ARTWORK_PENALTY_SCREENSHOT_PATH;
    }

    let depth_penalty = path.components().count() as i32;
    score - depth_penalty
}

fn cache_candidate(
    asset_manager: &AssetManager,
    game: &Game,
    candidate: &AssetCandidate,
    bytes: &[u8],
    hash: String,
) -> Result<CachedAsset> {
    let image = decode_artwork(bytes, &candidate.path)?;
    let processed = process_image(image, &candidate.asset_type);
    // Artwork is opaque and much smaller as JPEG, icons keep their transparency.
    let cache_path = write_cached_image(
        asset_manager,
        game,
        &processed,
        candidate.asset_type != "icon",
    )?;

    Ok(CachedAsset {
        file_path: candidate.path.to_string_lossy().to_string(),
        cache_path: cache_path.to_string_lossy().to_string(),
        asset_type: candidate.asset_type.clone(),
        source: candidate.source.clone(),
        hash,
    })
}

/// Writes an image under a new name in the game's cache folder, see
/// `write_into_cache`.
fn write_cached_image(
    asset_manager: &AssetManager,
    game: &Game,
    image: &image::DynamicImage,
    as_jpeg: bool,
) -> Result<PathBuf> {
    let game_cache_dir = asset_manager.cache_dir().join(&game.id);
    fs::create_dir_all(&game_cache_dir).map_err(|error| {
        VaultimeError::Asset(format!(
            "failed to create game asset cache {}: {error}",
            game_cache_dir.display()
        ))
    })?;

    let asset_id = uuid::Uuid::new_v4().to_string();
    let cache_path = game_cache_dir.join(format!(
        "{asset_id}.{}",
        if as_jpeg { "jpg" } else { "png" }
    ));
    // Encoded first, so a write cut short, as on a full disk, fails. Saving
    // straight to the file drops the errors of its last write.
    let mut bytes = Vec::new();
    let encoded = if as_jpeg {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, CACHED_JPEG_QUALITY)
            .encode_image(&image.to_rgb8())
    } else {
        image.write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
    };
    let written = encoded.and_then(|()| {
        write_into_cache(asset_manager.cache_dir(), &cache_path, &bytes)
            .map_err(image::ImageError::IoError)
    });
    written.map_err(|error| {
        VaultimeError::Asset(format!(
            "failed to write cached image {}: {error}",
            cache_path.display()
        ))
    })?;
    Ok(cache_path)
}

fn process_image(image: image::DynamicImage, asset_type: &str) -> image::DynamicImage {
    match asset_type {
        "banner" => image.resize_to_fill(BANNER_WIDTH_PX, BANNER_HEIGHT_PX, FilterType::Lanczos3),
        "icon" => image.thumbnail(ICON_MAX_SIZE_PX, ICON_MAX_SIZE_PX),
        "screenshot" => image.resize(
            SCREENSHOT_MAX_WIDTH_PX,
            SCREENSHOT_MAX_HEIGHT_PX,
            FilterType::Lanczos3,
        ),
        _ => image.resize_to_fill(COVER_WIDTH_PX, COVER_HEIGHT_PX, FilterType::Lanczos3),
    }
}

/// Reads an image file unless it is too large to be artwork.
fn read_artwork(path: &Path) -> Result<Vec<u8>> {
    read_file_limited(path, MAX_ARTWORK_SOURCE_BYTES).map_err(|error| {
        VaultimeError::Asset(format!(
            "failed to read artwork {}: {error}",
            path.display()
        ))
    })
}

/// Reads a regular file of at most `limit` bytes. A device, pipe or folder is
/// refused before it is opened, as opening a pipe waits for a writer, and
/// again on the opened file. Reading stops past the limit, so a file that
/// grows meanwhile cannot fill the memory either.
pub(crate) fn read_file_limited(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let not_a_file = || io::Error::new(ErrorKind::InvalidInput, "not a regular file");
    let too_large = || io::Error::new(ErrorKind::FileTooLarge, "too large");
    if !fs::metadata(path)?.is_file() {
        return Err(not_a_file());
    }
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(not_a_file());
    }
    if metadata.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Whether a path names a file on this PC. On Windows a network path makes
/// the system connect to that host and hand it the player's sign-in, so a
/// path that came from a restored backup is never opened when it is one.
fn is_local_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}

/// Deletes cached copies, never a file outside the cache.
fn cleanup_assets(asset_manager: &AssetManager, assets: &[GameAsset]) {
    for asset in assets {
        if let Some(cache_path) = asset.cache_path.as_deref().map(Path::new)
            && cache_path.starts_with(asset_manager.cache_dir())
            && !cache_path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            let _ = fs::remove_file(cache_path);
            for derived in art::derived_files(cache_path) {
                let _ = fs::remove_file(derived);
            }
        }
    }
}

fn parse_game_metadata(game: &Game) -> GameMetadata {
    serde_json::from_str(&game.metadata_json).unwrap_or_default()
}

fn preferred_asset_id(game: &Game) -> Option<String> {
    parse_game_metadata(game).preferred_cover_asset_id
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "image/png",
    }
}

#[derive(Debug)]
struct AssetCandidate {
    path: PathBuf,
    asset_type: String,
    source: String,
    score: i32,
}

#[derive(Debug)]
struct CachedAsset {
    file_path: String,
    cache_path: String,
    asset_type: String,
    source: String,
    hash: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;

    #[test]
    fn only_plain_names_pass() {
        for name in ["2f0e9c3a-game-id", "cover.png", "Elden Ring"] {
            assert!(is_plain_name(name), "{name}");
        }
        for name in [
            "", ".", "..", "...", " ", "cover.", "cover ", "a/b", "a\\b", "C:x", "/etc", "CON",
            "nul.png", "com1", "LPT9.txt",
        ] {
            assert!(!is_plain_name(name), "{name}");
        }
    }

    fn create_game(db: &Database) -> Game {
        games::create_game(
            db,
            &CreateGame {
                title: "Cached Game".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
    }

    /// Scans a real Steam game and prints what it picked as the cover. Set
    /// `VAULTIME_GAME_FOLDER` to a Steam install folder and run
    /// `cargo test -- --ignored --nocapture real_steam_cover`.
    #[test]
    #[ignore = "reads a local Steam install"]
    fn picks_a_real_steam_cover() {
        let folder = std::env::var("VAULTIME_GAME_FOLDER").unwrap();
        let db = Database::open_in_memory().unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Real Game".into(),
                executable_path: None,
                install_folder: Some(folder),
                launcher_source: Some("steam".into()),
            },
        )
        .unwrap();
        let (_scratch, cache) = test_cache();
        let assets = scan_game_assets(&db, &cache, &game.id).unwrap();
        for asset in &assets {
            println!(
                "asset {} {} preferred={}",
                asset.source, asset.file_path, asset.is_preferred
            );
        }
        let preferred = assets.iter().find(|asset| asset.is_preferred).unwrap();
        println!(
            "{} assets, cover {} from {}, shown at {}",
            assets.len(),
            preferred.file_path,
            preferred.source,
            preferred.image_url.as_deref().unwrap_or_default()
        );
        assert_eq!(preferred.source, "steam_cache");
        fs::remove_dir_all(cache.cache_dir()).unwrap();
    }

    fn test_cache() -> (crate::test_support::Scratch, AssetManager) {
        // A folder of its own, as the folder beside it holds what comes in.
        let dir = crate::test_support::scratch("asset-test");
        let cache = dir.join(crate::constants::ASSET_CACHE_DIR);
        fs::create_dir_all(&cache).unwrap();
        (dir, AssetManager::new(cache))
    }

    #[test]
    fn steam_backfill_runs_once() {
        // Games from other launchers are skipped.
        let db = Database::open_in_memory().unwrap();
        create_game(&db);
        let (_scratch, cache) = test_cache();
        assert_eq!(backfill_steam_covers(&db, &cache).unwrap(), 0);
        assert_eq!(
            settings::get_setting(&db, ARTWORK_BACKFILL_SETTING)
                .unwrap()
                .as_deref(),
            Some(ARTWORK_BACKFILL_VERSION)
        );

        games::create_game(
            &db,
            &CreateGame {
                title: "Steam Game".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some("steam".into()),
            },
        )
        .unwrap();
        // Already ran for this version, so nothing is scanned.
        assert_eq!(backfill_steam_covers(&db, &cache).unwrap(), 0);
        settings::set_setting(&db, ARTWORK_BACKFILL_SETTING, "0").unwrap();
        assert_eq!(backfill_steam_covers(&db, &cache).unwrap(), 1);
        fs::remove_dir_all(cache.cache_dir()).unwrap();
    }

    #[test]
    fn icon_cached_as_whole_png() {
        // The icon's see-through pixels stay as they are.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let icon = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 32, |x, _| {
            image::Rgba([220, 30, 30, if x < 16 { 0 } else { 255 }])
        }));
        let cache_path = write_cached_image(&asset_manager, &game, &icon, false).unwrap();
        assert_eq!(cache_path.extension().unwrap(), "png");
        let read = image::open(&cache_path).unwrap().to_rgba8();
        assert_eq!(read, icon.to_rgba8());
        fs::remove_dir_all(asset_manager.cache_dir()).ok();
    }

    #[test]
    fn missing_preferred_cover_falls_back() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(60, 80));
        let readable = write_cached_image(&asset_manager, &game, &image, true).unwrap();
        let add_asset = |cache_path: &Path| {
            game_assets::create_asset(
                &db,
                &game.id,
                "cover",
                "scanned_local",
                "/games/cover.png",
                Some(&cache_path.to_string_lossy()),
                None,
            )
            .unwrap()
        };
        let missing = add_asset(
            &asset_manager
                .cache_dir()
                .join(&game.id)
                .join(format!("{}.jpg", uuid::Uuid::new_v4())),
        );
        let fallback = add_asset(&readable);
        set_preferred_game_asset(&db, &game.id, &missing.id).unwrap();

        let covers = list_preferred_game_assets(&db, &asset_manager).unwrap();
        assert_eq!(covers.len(), 1);
        assert_eq!(covers[0].id, fallback.id);
        let name = readable.file_name().unwrap().to_string_lossy();
        assert!(covers[0].image_url.as_deref().unwrap().ends_with(&*name));

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn data_urls_cover_asked_games() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let other = games::create_game(
            &db,
            &CreateGame {
                title: "Other".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(60, 80));
        for owner in [&game, &other] {
            let cache_path = write_cached_image(&asset_manager, owner, &image, true).unwrap();
            game_assets::create_asset(
                &db,
                &owner.id,
                "cover",
                "scanned_local",
                "/games/cover.jpg",
                Some(&cache_path.to_string_lossy()),
                None,
            )
            .unwrap();
        }

        let urls = cover_data_urls(&db, &asset_manager, std::slice::from_ref(&game.id)).unwrap();
        assert_eq!(urls.len(), 1);
        assert!(urls[&game.id].starts_with("data:image/jpeg;base64,"));

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn covers_come_with_kept_colors() {
        // The colors are worked out once and go with the image.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let plain = games::create_game(
            &db,
            &CreateGame {
                title: "Plain".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let red = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            60,
            80,
            image::Rgb([220, 30, 30]),
        ));
        let cache_path = write_cached_image(&asset_manager, &game, &red, true).unwrap();
        let red_cover = game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "scanned_local",
            "/games/cover.png",
            Some(&cache_path.to_string_lossy()),
            None,
        )
        .unwrap();
        // A cached file that is no image shows no cover.
        let broken = asset_manager
            .cache_dir()
            .join(&plain.id)
            .join(format!("{}.jpg", uuid::Uuid::new_v4()));
        fs::create_dir_all(broken.parent().unwrap()).unwrap();
        fs::write(&broken, b"no image").unwrap();
        game_assets::create_asset(
            &db,
            &plain.id,
            "cover",
            "scanned_local",
            "/games/plain.png",
            Some(&broken.to_string_lossy()),
            None,
        )
        .unwrap();

        let tint_of = |game_id: &str| {
            list_preferred_game_assets(&db, &asset_manager)
                .unwrap()
                .into_iter()
                .find(|view| view.game_id == game_id)
                .map(|view| view.tint.unwrap())
        };
        let tint = tint_of(&game.id).unwrap();
        assert_eq!(tint.colors.len(), 1);
        assert_eq!(tint_of(&plain.id), None);

        // The next listing reads what was kept instead of the image.
        let kept = art::derived_files(&cache_path).pop().unwrap();
        let mut changed = tint.clone();
        changed.strength = 0.5;
        fs::write(
            &kept,
            serde_json::to_vec(&serde_json::json!({
                "rules": crate::constants::ART_RULES_VERSION,
                "tint": changed,
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(tint_of(&game.id), Some(changed));

        // The colors go with the image.
        delete_game_asset(&db, &asset_manager, &game.id, &red_cover.id).unwrap();
        assert!(!cache_path.exists());
        assert!(!kept.exists());

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    /// Writes a wide PNG, red on the left and blue on the right.
    fn write_logo(path: &Path) {
        image::RgbImage::from_fn(400, 200, |x, _| {
            if x < 200 {
                image::Rgb([220, 30, 30])
            } else {
                image::Rgb([30, 60, 230])
            }
        })
        .save_with_format(path, ImageFormat::Png)
        .unwrap();
    }

    fn crop_of(db: &Database, game_id: &str, asset_id: &str) -> Option<CropRect> {
        parse_game_metadata(&games::get_game(db, game_id).unwrap())
            .cover_crops
            .get(asset_id)
            .copied()
    }

    #[test]
    fn reimporting_file_recuts_it() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let logo = asset_manager.cache_dir().join("logo.png");
        write_logo(&logo);
        let fit = CropRect {
            x: 0.0,
            y: -0.83,
            width: 1.0,
            height: 2.67,
        };

        let first = import_game_asset(&db, &asset_manager, &game.id, &logo.to_string_lossy(), None)
            .unwrap();
        assert_eq!(first.len(), 1);
        let first_cache = first[0].cache_path.clone().unwrap();
        let second = import_game_asset(
            &db,
            &asset_manager,
            &game.id,
            &logo.to_string_lossy(),
            Some(fit),
        )
        .unwrap();

        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, first[0].id);
        assert!(second[0].is_preferred);
        assert!(!Path::new(&first_cache).exists());
        assert_eq!(crop_of(&db, &game.id, &second[0].id), Some(fit));
        let source = open_game_asset_source(&db, &game.id, &second[0].id).unwrap();
        assert!(source.from_original);
        assert_eq!(source.crop, Some(fit));
        assert_eq!((source.width, source.height), (400, 200));

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn picked_cover_counts_as_own() {
        let pc = crate::backup::testing::Pc::new("own-cover");
        let (_scratch, asset_manager) = test_cache();
        let game = pc.game("Hades", None);
        assert!(!crate::backup::holds_own(&pc.db).unwrap());
        let logo = asset_manager.cache_dir().join("logo.png");
        write_logo(&logo);
        pc.act();
        import_game_asset(&pc.db, &asset_manager, &game, &logo.to_string_lossy(), None).unwrap();
        assert!(crate::backup::holds_own(&pc.db).unwrap());
    }

    /// Makes the note of the player's change fail to go in.
    fn refuse_note(db: &Database) {
        db.with_conn(|conn| {
            conn.execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse_note BEFORE INSERT ON settings
                     WHEN NEW.key = '{}' BEGIN SELECT RAISE(ABORT, 'refused'); END",
                crate::constants::PLAYER_CHANGES_SETTING
            ))?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn import_keeps_note_of_change() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let logo = asset_manager.cache_dir().join("logo.png");
        write_logo(&logo);
        refuse_note(&db);
        assert!(
            import_game_asset(&db, &asset_manager, &game.id, &logo.to_string_lossy(), None)
                .is_err()
        );
        assert!(
            game_assets::list_assets_for_game(&db, &game.id)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            preferred_asset_id(&games::get_game(&db, &game.id).unwrap()),
            None
        );
    }

    #[test]
    fn pick_keeps_note_of_change() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        write_logo(&cover.parent().unwrap().join("screenshot-1.png"));
        let found = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        let other = found.iter().find(|asset| !asset.is_preferred).unwrap();
        let shown = preferred_asset_id(&games::get_game(&db, &game.id).unwrap());
        refuse_note(&db);
        assert!(set_preferred_game_asset(&db, &game.id, &other.id).is_err());
        assert_eq!(
            preferred_asset_id(&games::get_game(&db, &game.id).unwrap()),
            shown
        );
    }

    #[test]
    fn crop_keeps_note_of_change() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, _) = scanned_game(&db, &asset_manager);
        let scanned = game_assets::list_assets_for_game(&db, &game.id)
            .unwrap()
            .remove(0);
        let whole = CropRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        refuse_note(&db);
        assert!(crop_game_asset(&db, &asset_manager, &game.id, &scanned.id, whole).is_err());
        let kept = game_assets::get_asset(&db, &scanned.id).unwrap();
        assert_eq!(kept.source, scanned.source);
        assert_eq!(kept.cache_path, scanned.cache_path);
        assert!(Path::new(kept.cache_path.as_deref().unwrap()).is_file());
        assert_eq!(crop_of(&db, &game.id, &scanned.id), None);
    }

    #[test]
    fn delete_keeps_note_of_change() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, _) = scanned_game(&db, &asset_manager);
        let scanned = game_assets::list_assets_for_game(&db, &game.id)
            .unwrap()
            .remove(0);
        refuse_note(&db);
        assert!(delete_game_asset(&db, &asset_manager, &game.id, &scanned.id).is_err());
        let kept = game_assets::get_asset(&db, &scanned.id).unwrap();
        assert!(Path::new(kept.cache_path.as_deref().unwrap()).is_file());
        assert_eq!(
            preferred_asset_id(&games::get_game(&db, &game.id).unwrap()),
            Some(scanned.id)
        );
    }

    #[test]
    fn recrop_falls_back_to_cache() {
        // The original file changed since the import.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let logo = asset_manager.cache_dir().join("logo.png");
        write_logo(&logo);
        let asset_id =
            import_game_asset(&db, &asset_manager, &game.id, &logo.to_string_lossy(), None)
                .unwrap()[0]
                .id
                .clone();

        fs::write(&logo, b"something else").unwrap();
        let source = open_game_asset_source(&db, &game.id, &asset_id).unwrap();
        assert!(!source.from_original);
        assert_eq!(source.crop, None);
        assert_eq!(
            (source.width, source.height),
            (COVER_WIDTH_PX, COVER_HEIGHT_PX)
        );

        let whole = CropRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        let assets = crop_game_asset(&db, &asset_manager, &game.id, &asset_id, whole).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(crop_of(&db, &game.id, &asset_id), None);

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn recropped_scanned_image_survives_rescan() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let folder = asset_manager.cache_dir().join("Game Folder");
        fs::create_dir_all(&folder).unwrap();
        write_logo(&folder.join("cover.png"));
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Scanned Game".into(),
                executable_path: None,
                install_folder: Some(folder.to_string_lossy().to_string()),
                launcher_source: None,
            },
        )
        .unwrap();

        let scanned = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        assert_eq!(scanned.len(), 1);
        let crop = fill_crop(400, 200);
        let cropped = crop_game_asset(&db, &asset_manager, &game.id, &scanned[0].id, crop).unwrap();
        assert_eq!(cropped[0].id, scanned[0].id);
        assert_eq!(cropped[0].source, "user_picked");

        let rescanned = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        assert_eq!(rescanned.len(), 1);
        assert_eq!(rescanned[0].id, scanned[0].id);
        assert!(rescanned[0].is_preferred);
        assert_eq!(crop_of(&db, &game.id, &scanned[0].id), Some(crop));

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn crop_needs_image_of_game() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let other = create_game(&db);
        let logo = asset_manager.cache_dir().join("logo.png");
        write_logo(&logo);
        let asset_id = import_game_asset(
            &db,
            &asset_manager,
            &other.id,
            &logo.to_string_lossy(),
            None,
        )
        .unwrap()[0]
            .id
            .clone();

        assert!(open_game_asset_source(&db, &game.id, &asset_id).is_err());
        assert!(
            crop_game_asset(
                &db,
                &asset_manager,
                &game.id,
                &asset_id,
                fill_crop(400, 200)
            )
            .is_err()
        );

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    /// A game whose folder holds `cover.png`, scanned once.
    fn scanned_game(db: &Database, asset_manager: &AssetManager) -> (Game, PathBuf) {
        let folder = asset_manager.cache_dir().join("Game Folder");
        fs::create_dir_all(&folder).unwrap();
        let cover = folder.join("cover.png");
        write_logo(&cover);
        let game = games::create_game(
            db,
            &CreateGame {
                title: "Scanned Game".into(),
                executable_path: None,
                install_folder: Some(folder.to_string_lossy().to_string()),
                launcher_source: None,
            },
        )
        .unwrap();
        scan_game_assets(db, asset_manager, &game.id).unwrap();
        (game, cover)
    }

    #[test]
    fn delete_removes_row_and_cache() {
        // The original image file in the game folder stays.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        let scanned = list_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);
        let cached = PathBuf::from(scanned.cache_path.clone().unwrap());
        assert!(cached.exists());

        let left = delete_game_asset(&db, &asset_manager, &game.id, &scanned.id).unwrap();
        assert!(left.is_empty());
        assert!(game_assets::get_asset(&db, &scanned.id).is_err());
        assert!(!cached.exists());
        assert!(cover.exists(), "the original file stays");

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn deleted_cover_hands_over() {
        // The cover in use goes and the next image takes its place.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, _) = scanned_game(&db, &asset_manager);
        let logo = asset_manager.cache_dir().join("logo.png");
        image::RgbImage::from_pixel(300, 400, image::Rgb([40, 200, 90]))
            .save_with_format(&logo, ImageFormat::Png)
            .unwrap();
        let assets =
            import_game_asset(&db, &asset_manager, &game.id, &logo.to_string_lossy(), None)
                .unwrap();
        let picked = assets.iter().find(|asset| asset.is_preferred).unwrap();
        assert_eq!(picked.source, "user_picked");

        let left = delete_game_asset(&db, &asset_manager, &game.id, &picked.id).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].source, "scanned_local");
        assert!(left[0].is_preferred);
        assert_eq!(
            preferred_asset_id(&games::get_game(&db, &game.id).unwrap()).as_deref(),
            Some(left[0].id.as_str())
        );

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn scan_finds_deleted_image_again() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, _) = scanned_game(&db, &asset_manager);
        let scanned = list_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);
        delete_game_asset(&db, &asset_manager, &game.id, &scanned.id).unwrap();

        let rescanned = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        assert_eq!(rescanned.len(), 1);
        assert_eq!(rescanned[0].source, "scanned_local");

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn scan_keeps_images_and_cover() {
        // The cover the player picked stays in use.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        let folder = cover.parent().unwrap().to_path_buf();
        write_logo(&folder.join("screenshot-1.png"));
        let first = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        assert_eq!(first.len(), 2);
        let chosen = first
            .iter()
            .find(|asset| !asset.is_preferred)
            .unwrap()
            .id
            .clone();
        set_preferred_game_asset(&db, &game.id, &chosen).unwrap();

        let again = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        let ids = |assets: &[GameAssetView]| {
            let mut ids: Vec<String> = assets.iter().map(|asset| asset.id.clone()).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(&again), ids(&first));
        assert!(
            again
                .iter()
                .find(|asset| asset.id == chosen)
                .unwrap()
                .is_preferred
        );

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn empty_scan_keeps_cover() {
        // A phone's game without a folder and a game whose folder is gone.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        // A phone's game: no folder, a cover made from its app icon.
        let phone_game = create_game(&db);
        let icon = asset_manager.cache_dir().join("icon.png");
        write_logo(&icon);
        add_cover(
            &db,
            &asset_manager,
            &phone_game.id,
            &icon.to_string_lossy(),
            None,
            crate::constants::APP_ICON_SOURCE,
        )
        .unwrap();
        // A game whose folder is gone.
        let (moved, cover) = scanned_game(&db, &asset_manager);
        fs::remove_dir_all(cover.parent().unwrap()).unwrap();

        for game in [&phone_game, &moved] {
            let before = list_game_assets(&db, &asset_manager, &game.id).unwrap();
            let after = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
            assert_eq!(after.len(), 1);
            assert_eq!(after[0].id, before[0].id);
            assert!(after[0].is_preferred);
            assert!(Path::new(after[0].cache_path.as_deref().unwrap()).is_file());
        }

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn scan_drops_images_that_left() {
        // New images in the folder come in, and the old cached copy goes.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        let old = list_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);
        let old_cache = PathBuf::from(old.cache_path.clone().unwrap());
        fs::remove_file(&cover).unwrap();
        write_logo(&cover.parent().unwrap().join("poster.png"));

        let rescanned = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        assert_eq!(rescanned.len(), 1);
        assert_ne!(rescanned[0].id, old.id);
        assert!(rescanned[0].is_preferred);
        assert!(!old_cache.exists());

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn delete_spares_files_outside_cache() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, root) = test_cache();
        let asset_manager = AssetManager::new(root.cache_dir().join("cache"));
        fs::create_dir_all(asset_manager.cache_dir()).unwrap();
        let outside = root.cache_dir().join("outside.png");
        fs::write(&outside, b"png").unwrap();
        let game = create_game(&db);
        let asset = game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "scanned_local",
            "/games/cover.png",
            Some(&outside.to_string_lossy()),
            None,
        )
        .unwrap();

        delete_game_asset(&db, &asset_manager, &game.id, &asset.id).unwrap();
        assert!(game_assets::get_asset(&db, &asset.id).is_err());
        assert!(outside.exists());

        fs::remove_dir_all(root.cache_dir()).unwrap();
    }

    #[test]
    fn delete_needs_image_of_game() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, _) = scanned_game(&db, &asset_manager);
        let other = create_game(&db);
        let scanned = list_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);

        assert!(delete_game_asset(&db, &asset_manager, &other.id, &scanned.id).is_err());
        assert!(game_assets::get_asset(&db, &scanned.id).is_ok());

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn cache_removal_ignores_path_ids() {
        // An id that leads out of the cache is no folder name.
        let (_scratch, asset_manager) = test_cache();
        let outside = asset_manager.cache_dir().join("outside");
        let cache = AssetManager::new(asset_manager.cache_dir().join("cache"));
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(cache.cache_dir()).unwrap();

        remove_game_cache(&cache, "../outside");
        assert!(outside.exists());

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn classifies_cover_asset() {
        assert_eq!(
            classify_asset_type(Path::new("/games/CoolGame/cover.png")),
            "cover"
        );
    }

    #[test]
    fn scores_cover_above_screenshot() {
        assert!(
            score_candidate(Path::new("/games/cover.png"))
                > score_candidate(Path::new("/games/screenshots/shot01.png"))
        );
    }

    #[test]
    fn scan_recaches_changed_file() {
        // The changed file keeps its id.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        let before = list_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);
        image::RgbImage::from_pixel(400, 200, image::Rgb([40, 200, 90]))
            .save_with_format(&cover, ImageFormat::Png)
            .unwrap();

        let after = scan_game_assets(&db, &asset_manager, &game.id)
            .unwrap()
            .remove(0);
        assert_eq!(after.id, before.id);
        assert_ne!(after.hash, before.hash);
        assert_ne!(after.cache_path, before.cache_path);
        assert!(!Path::new(before.cache_path.as_deref().unwrap()).exists());
        assert!(after.is_preferred);

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn moved_image_keeps_new_path() {
        // The same image imported again from another place.
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let first = asset_manager.cache_dir().join("first.png");
        let moved = asset_manager.cache_dir().join("moved.png");
        write_logo(&first);
        fs::copy(&first, &moved).unwrap();

        let added = import_game_asset(
            &db,
            &asset_manager,
            &game.id,
            &first.to_string_lossy(),
            None,
        )
        .unwrap();
        let again = import_game_asset(
            &db,
            &asset_manager,
            &game.id,
            &moved.to_string_lossy(),
            None,
        )
        .unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].id, added[0].id);
        assert_eq!(again[0].file_path, moved.to_string_lossy());

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn cover_read_right_before_kept() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let (game, cover) = scanned_game(&db, &asset_manager);
        write_logo(&cover.parent().unwrap().join("poster.png"));
        let assets = scan_game_assets(&db, &asset_manager, &game.id).unwrap();
        let (picked, other) = (&assets[0].id, &assets[1].id);
        set_preferred_game_asset(&db, &game.id, picked).unwrap();

        // A scan offering another image as the best keeps what the player picked.
        ensure_preferred_asset(&db, &game.id, Some(other)).unwrap();
        assert_eq!(
            preferred_asset_id(&games::get_game(&db, &game.id).unwrap()).as_deref(),
            Some(picked.as_str())
        );

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn sweep_removes_old_unused_images() {
        let db = Database::open_in_memory().unwrap();
        let (_scratch, asset_manager) = test_cache();
        let game = create_game(&db);
        let folder = asset_manager.cache_dir().join(&game.id);
        fs::create_dir_all(&folder).unwrap();
        let staging = staging_dir(asset_manager.cache_dir());
        fs::create_dir_all(&staging).unwrap();
        let in_folder = |folder: &Path, name: &str, age_hours: u64| {
            let path = folder.join(name);
            fs::write(&path, b"image").unwrap();
            let when = std::time::SystemTime::now() - std::time::Duration::from_hours(age_hours);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(when)
                .unwrap();
            path
        };
        let file = |name: &str, age_hours: u64| in_folder(&folder, name, age_hours);
        let id = || uuid::Uuid::new_v4().to_string();
        let used_id = id();
        let orphan_id = id();
        let used = file(&format!("{used_id}.jpg"), 2);
        let used_tint = file(&format!("{used_id}.tint.json"), 2);
        let orphan = file(&format!("{orphan_id}.png"), 2);
        let orphan_tint = file(&format!("{orphan_id}.tint.json"), 2);
        let passing = file(&format!("{used_id}.tint.5e1f.tmp"), 2);
        let young = file(&format!("{}.jpg", id()), 0);
        let foreign = file("notes.txt", 2);
        let named = file("cover.jpg", 2);
        let left = in_folder(&staging, &format!("{}.tmp", id()), 2);
        let coming = in_folder(&staging, &format!("{}.tmp", id()), 0);
        game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "scanned_local",
            "/games/cover.png",
            Some(&used.to_string_lossy()),
            None,
        )
        .unwrap();

        // The colors of an image go with it, a passing file left by a crash
        // goes too, in the cache or beside it, and only images count.
        assert_eq!(sweep_cache(&db, &asset_manager).unwrap(), 1);
        for gone in [&orphan, &orphan_tint, &passing, &left] {
            assert!(!gone.exists(), "{}", gone.display());
        }
        for kept in [&used, &used_tint, &young, &foreign, &named, &coming] {
            assert!(kept.exists(), "{}", kept.display());
        }

        fs::remove_dir_all(asset_manager.cache_dir()).unwrap();
    }

    #[test]
    fn metadata_keeps_newer_fields() {
        let metadata: GameMetadata =
            serde_json::from_str(r#"{"preferred_cover_asset_id":"a","later":{"x":1}}"#).unwrap();
        let written = serde_json::to_value(&metadata).unwrap();
        assert_eq!(written["preferred_cover_asset_id"], "a");
        assert_eq!(written["later"]["x"], 1);
    }

    #[test]
    fn reads_regular_files_within_limit() {
        // Folders, devices and larger files are refused.
        let (_scratch, dir) = test_cache();
        let file = dir.cache_dir().join("small.bin");
        fs::write(&file, [7_u8; 16]).unwrap();
        assert_eq!(read_file_limited(&file, 16).unwrap().len(), 16);
        assert_eq!(
            read_file_limited(&file, 15).unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
        assert_eq!(
            read_file_limited(dir.cache_dir(), 16).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        #[cfg(unix)]
        assert!(read_file_limited(Path::new("/dev/zero"), 16).is_err());
        fs::remove_dir_all(dir.cache_dir()).unwrap();
    }

    #[test]
    fn opens_only_local_originals() {
        #[cfg(windows)]
        {
            assert!(is_local_path(Path::new(r"C:\Games\cover.png")));
            assert!(is_local_path(Path::new(r"\\?\C:\Games\cover.png")));
            assert!(!is_local_path(Path::new(r"\\host\share\cover.png")));
            assert!(!is_local_path(Path::new(r"\\?\UNC\host\share\cover.png")));
            assert!(!is_local_path(Path::new("cover.png")));
        }
        #[cfg(not(windows))]
        {
            assert!(is_local_path(Path::new("/games/cover.png")));
            assert!(!is_local_path(Path::new("cover.png")));
        }
    }
}
