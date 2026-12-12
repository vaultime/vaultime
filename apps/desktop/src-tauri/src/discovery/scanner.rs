// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Folder scanner that finds game executables in common install locations.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use log::info;
use walkdir::WalkDir;

use crate::constants::DISCOVERY_SCAN_DEPTH;
use crate::db::connection::Database;
use crate::error::Result;
use crate::paths::path_key;

use super::{DiscoveredGame, ON_MAC, bundle, is_executable, library_executables, metadata};

/// Scans the given folders for game executables.
///
/// Games already in the library come back with `already_added` set so the UI
/// can tell new finds from duplicates.
pub fn scan_folders(db: &Database, paths: &[String]) -> Result<Vec<DiscoveredGame>> {
    let existing = library_executables(db)?;
    let app_folders = app_folders();
    let mut seen = HashSet::new();
    let mut results = Vec::new();

    for root in paths.iter().map(Path::new).filter(|root| root.is_dir()) {
        info!("scanning folder for games: {}", root.display());
        let games_only = is_one_of(root, &app_folders);

        for found in programs_in(root, games_only) {
            let exe_path = found.program.to_string_lossy().into_owned();
            let name = found.program.file_name().unwrap_or_default();
            if !metadata::is_likely_game_executable(&name.to_string_lossy())
                || !seen.insert(path_key(&exe_path))
            {
                continue;
            }
            results.push(DiscoveredGame::new(
                &existing,
                found.title,
                &found.program,
                found
                    .folder
                    .map(|folder| folder.to_string_lossy().into_owned()),
                "folder_scan",
                None,
            ));
        }
    }

    info!("folder scan found {} candidate(s)", results.len());
    Ok(results)
}

/// A program a folder scan found, with the title and the folder it gives it.
struct Found {
    program: PathBuf,
    title: String,
    folder: Option<PathBuf>,
}

/// The programs in `root`. Of a macOS app bundle only the program its
/// `Info.plist` names, never the helpers and libraries inside it, and off a
/// Mac none. With `games_only` only the bundles marked as games, as in a
/// folder that holds every app.
fn programs_in(root: &Path, games_only: bool) -> Vec<Found> {
    let mut found = Vec::new();
    let mut walk = WalkDir::new(root)
        .max_depth(DISCOVERY_SCAN_DEPTH)
        .follow_links(false)
        .into_iter();
    while let Some(entry) = walk.next() {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if entry.file_type().is_dir() && bundle::is_bundle(path) {
            walk.skip_current_dir();
            if ON_MAC
                && (!games_only || bundle::is_game(path))
                && let Some(program) = bundle::program(path)
            {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                found.push(Found {
                    program,
                    title: metadata::clean_title(&name),
                    folder: Some(path.to_path_buf()),
                });
            }
        } else if !games_only && entry.file_type().is_file() && is_executable(path) {
            found.push(Found {
                program: path.to_path_buf(),
                title: metadata::infer_title(&path.to_string_lossy()),
                folder: path.parent().map(Path::to_path_buf),
            });
        }
    }
    found
}

/// Default folders to scan on this platform. Only existing folders are returned.
///
/// Steam libraries are left out because Steam discovery covers them. Tests
/// never look at the drives of the PC they run on.
pub fn default_scan_paths() -> Vec<String> {
    existing_folders(game_folders())
}

/// The usual install folders of the launchers on this platform, also those
/// that are not there yet. Tests never look at the drives of the PC they
/// run on.
pub(crate) fn game_folders() -> Vec<PathBuf> {
    if cfg!(test) {
        return Vec::new();
    }
    candidate_paths()
}

/// The path keys of the folders that hold the programs of the whole PC, so
/// none of them stands for one launcher's games: the home folder and, on
/// Windows, the system's folders for programs and their settings.
pub(crate) fn folders_of_every_program() -> HashSet<String> {
    let mut folders: Vec<PathBuf> = dirs::home_dir().into_iter().collect();
    #[cfg(windows)]
    for name in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "SystemRoot",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        folders.extend(std::env::var_os(name).map(PathBuf::from));
    }
    #[cfg(not(windows))]
    folders.extend(["/usr", "/usr/local", "/opt"].map(PathBuf::from));
    folders
        .iter()
        .map(|folder| crate::paths::folder_key(&folder.to_string_lossy()))
        .collect()
}

/// The folders of a Mac that hold every app, so a scan of one and the
/// programs seen running in one take only the bundles marked as games.
pub(crate) fn app_folders() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut folders = vec![PathBuf::from("/Applications")];
        if let Some(home) = dirs::home_dir() {
            folders.push(home.join("Applications"));
        }
        folders
    }
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

/// Whether a program seen running may be offered: from an app folder only
/// when the bundle it runs from is marked as a game.
pub(crate) fn may_offer(program: &Path, app_folders: &[PathBuf]) -> bool {
    !app_folders.iter().any(|folder| program.starts_with(folder))
        || bundle::of_program(program).is_some_and(bundle::is_game)
}

/// Whether `folder` is one of `folders`, as paths compare on this system.
fn is_one_of(folder: &Path, folders: &[PathBuf]) -> bool {
    let key = path_key(folder.to_string_lossy().trim_end_matches(['/', '\\']));
    folders
        .iter()
        .any(|each| path_key(&each.to_string_lossy()) == key)
}

/// The folders among `paths` that exist.
fn existing_folders(paths: Vec<PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| path.is_dir())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[cfg(windows)]
fn candidate_paths() -> Vec<PathBuf> {
    // Default library folders of the common launchers, relative to a drive root.
    const LIBRARY_FOLDERS: &[&str] = &[
        "Games",
        "Epic Games",
        "GOG Games",
        "XboxGames",
        r"Program Files\Epic Games",
        r"Program Files (x86)\GOG Galaxy\Games",
        r"Program Files\EA Games",
        r"Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games",
        r"Program Files (x86)\Battle.net\Games",
    ];

    fixed_drives()
        .into_iter()
        .flat_map(|drive| LIBRARY_FOLDERS.iter().map(move |folder| drive.join(folder)))
        .collect()
}

/// Roots of the local fixed drives, skipping removable and network drives.
#[cfg(windows)]
pub(crate) fn fixed_drives() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

    // SAFETY: GetLogicalDrives has no preconditions.
    let mask = unsafe { GetLogicalDrives() };

    (0..26_u8)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| char::from(b'A' + index))
        .filter(|letter| {
            let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
            // SAFETY: `root` is a null-terminated UTF-16 string that outlives the call.
            unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
        })
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .collect()
}

#[cfg(target_os = "linux")]
fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = dirs::home_dir() {
        // Heroic and Lutris both default to ~/Games.
        paths.push(home.join("Games"));
        paths.push(home.join("games"));
    }
    paths.push(PathBuf::from("/opt/games"));
    paths.push(PathBuf::from("/usr/games"));
    paths
}

#[cfg(target_os = "macos")]
fn candidate_paths() -> Vec<PathBuf> {
    app_folders()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn candidate_paths() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_folders_that_exist() {
        let here = std::env::temp_dir();
        let gone = here.join(format!("vaultime-gone-{}", uuid::Uuid::new_v4()));
        assert_eq!(
            existing_folders(vec![here.clone(), gone]),
            [here.to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn offers_from_an_app_folder_only_the_programs_of_games() {
        let apps = crate::test_support::scratch("scan-app-folder");
        let game = bundle::write_bundle_in(
            &apps.join("Velvet Static.app"),
            "VelvetStatic",
            Some("public.app-category.games"),
        );
        let pages = bundle::write_bundle_in(
            &apps.join("Pages.app"),
            "Pages",
            Some("public.app-category.productivity"),
        );
        let loose = apps.join("tool");
        let elsewhere = crate::test_support::scratch("scan-game-folder").join("Tunic/Tunic");
        let folders = [apps.to_path_buf()];

        assert!(may_offer(&game, &folders));
        assert!(!may_offer(&pages, &folders));
        assert!(!may_offer(&loose, &folders), "in no bundle");
        assert!(may_offer(&elsewhere, &folders), "outside the app folders");
        assert!(may_offer(&pages, &[]), "off a Mac");

        assert!(is_one_of(&apps, &folders));
        assert!(is_one_of(
            &PathBuf::from(format!("{}/", apps.display())),
            &folders
        ));
        assert!(!is_one_of(&apps.join("Games"), &folders));
    }

    #[test]
    fn takes_no_loose_program_where_only_games_count() {
        let root = crate::test_support::scratch("scan-games-only");
        std::fs::create_dir_all(&root).unwrap();
        let program = root.join(if cfg!(windows) { "Tunic.exe" } else { "Tunic" });
        std::fs::write(&program, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(programs_in(&root, false).len(), 1);
        assert!(programs_in(&root, true).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn takes_only_games_from_a_folder_of_every_app() {
        let root = crate::test_support::scratch("scan-every-app");
        let game = bundle::write_bundle_in(
            &root.join("Velvet Static.app"),
            "VelvetStatic",
            Some("public.app-category.action-games"),
        );
        bundle::write_bundle_in(
            &root.join("Pages.app"),
            "Pages",
            Some("public.app-category.productivity"),
        );
        bundle::write_bundle(&root.join("Steam.app"), "steam_osx");

        let found: Vec<_> = programs_in(&root, true)
            .into_iter()
            .map(|found| found.program)
            .collect();
        assert_eq!(found, [game]);
        assert_eq!(
            programs_in(&root, false).len(),
            3,
            "a folder the player picked"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn takes_only_the_program_an_app_bundle_names() {
        let root = crate::test_support::scratch("scan-bundle");
        let program = bundle::write_bundle(&root.join("Velvet_Static.app"), "VelvetStatic");
        let helpers = root.join("Velvet_Static.app/Contents/Frameworks/Helper.app/Contents/MacOS");
        std::fs::create_dir_all(&helpers).unwrap();
        for helper in [
            root.join("Velvet_Static.app/Contents/MacOS/crashpad_handler"),
            helpers.join("Helper"),
        ] {
            std::fs::write(&helper, b"").unwrap();
            // Runnable where the execute bit says so, as helpers are on a Mac.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        let found = programs_in(&root, false);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].program, program);
        assert_eq!(found[0].title, "Velvet Static");
        assert_eq!(
            found[0].folder.as_deref(),
            Some(root.join("Velvet_Static.app").as_path())
        );
    }

    /// A game built for every system ships its Mac bundle beside the program
    /// that runs here, and nothing in the bundle runs off a Mac.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn offers_nothing_from_an_app_bundle_off_a_mac() {
        let root = crate::test_support::scratch("scan-beside-bundle");
        let mac = bundle::write_bundle(&root.join("Velvet_Static.app"), "VelvetStatic");
        let program = root.join(if cfg!(windows) {
            "VelvetStatic.exe"
        } else {
            "VelvetStatic.x86_64"
        });
        std::fs::write(&program, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&mac, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let found: Vec<_> = programs_in(&root, false)
            .into_iter()
            .map(|found| found.program)
            .collect();
        assert_eq!(found, [program]);
        assert!(mac.is_file());
    }

    #[cfg(windows)]
    #[test]
    fn system_drive_is_fixed() {
        assert!(
            fixed_drives()
                .iter()
                .any(|drive| drive.join("Windows").is_dir())
        );
    }
}
