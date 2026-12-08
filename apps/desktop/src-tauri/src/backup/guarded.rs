// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Folders macOS asks the player about before an app may reach them:
//! Desktop, Documents and Downloads, iCloud Drive and the folders of other
//! cloud drives, and every volume but the system's. A Vaultime that started
//! at login has shown no window, and a question of macOS on its behalf
//! would come out of nowhere, so the work Vaultime does by itself keeps out
//! of such a folder until the window showed once in this run. No other
//! system guards folders this way.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::constants::GUARDED_LINK_HOPS_MAX;

/// Whether the window showed in this run.
static WINDOW_SHOWN: AtomicBool = AtomicBool::new(false);

/// The folders macOS guards in the home folder.
const GUARDED_IN_HOME: [&str; 5] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library/Mobile Documents",
    "Library/CloudStorage",
];

/// Where macOS shows every volume, the system's own as a link to `/`.
const VOLUMES: &str = "/Volumes";

#[cfg(test)]
thread_local! {
    /// Folders the tests on this thread take for guarded ones.
    static GUARDED: std::cell::RefCell<Vec<std::path::PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Whether the window showed, as the tests on this thread have it.
    static SHOWN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Notes that the window showed, from when on work Vaultime does by itself
/// may reach guarded folders, as a question of macOS then comes from an app
/// the player opened.
pub fn note_window_shown() {
    WINDOW_SHOWN.store(true, Ordering::Relaxed);
    #[cfg(test)]
    SHOWN.with(|shown| shown.set(Some(true)));
}

/// Whether work Vaultime does by itself may reach `path` now.
pub fn may_reach(path: &Path) -> bool {
    window_shown() || !guarded(path)
}

fn window_shown() -> bool {
    #[cfg(test)]
    if let Some(shown) = SHOWN.with(std::cell::Cell::get) {
        return shown;
    }
    WINDOW_SHOWN.load(Ordering::Relaxed)
}

/// Whether macOS asks the player before Vaultime reaches `path`, told by
/// the path alone, as looking at the folder is what makes macOS ask.
pub fn asks_about(path: &Path) -> bool {
    guarded(path)
}

fn guarded(path: &Path) -> bool {
    if !cfg!(any(target_os = "macos", test)) {
        return false;
    }
    let home = std::env::var_os("HOME")
        .filter(|_| cfg!(target_os = "macos"))
        .map(PathBuf::from);
    #[cfg(test)]
    let roots = GUARDED.with(|guarded| guarded.borrow().clone());
    #[cfg(not(test))]
    let roots = Vec::new();
    guarded_among(
        path,
        home,
        roots,
        &|link| std::fs::read_link(link).ok(),
        &|volume| volume.is_symlink(),
    )
}

/// `guarded` of `path` with the home folder at `home` and `roots` taken for
/// guarded folders too, each compared as it is named and as the links on
/// its way lead, the form the walk reaches it in, as a Mac's /var leads to
/// /private/var.
fn guarded_among(
    path: &Path,
    home: Option<PathBuf>,
    roots: Vec<PathBuf>,
    read_link: &dyn Fn(&Path) -> Option<PathBuf>,
    is_volume_link: &dyn Fn(&Path) -> bool,
) -> bool {
    let both = |place: PathBuf| -> Vec<PathBuf> {
        let led = resolved(&place, read_link);
        std::iter::once(place).chain(led).collect()
    };
    let homes: Vec<PathBuf> = home.into_iter().flat_map(both).collect();
    let roots: Vec<PathBuf> = roots.into_iter().flat_map(both).collect();
    let by_name = |path: &Path| {
        roots.iter().any(|root| path.starts_with(root))
            || homes
                .iter()
                .any(|home| guarded_on_mac(path, home, is_volume_link))
    };
    through_links(path, &by_name, read_link)
}

/// Whether `path` lies in a place `guarded` tells by its name, also through
/// links on the way: each link's name is read with `read_link`, never the
/// folder it leads to, and only on the way to such a place, never in it, so
/// telling never makes macOS ask. Too many links count as guarded.
fn through_links(
    path: &Path,
    guarded: &dyn Fn(&Path) -> bool,
    read_link: &dyn Fn(&Path) -> Option<PathBuf>,
) -> bool {
    let mut path = lexical(path);
    for _ in 0..=GUARDED_LINK_HOPS_MAX {
        match next_link(&path, guarded, read_link) {
            Step::Guarded => return true,
            Step::Led(led) => path = led,
            Step::End => return false,
        }
    }
    true
}

/// `path` with every link on its way followed by its name, none past
/// `GUARDED_LINK_HOPS_MAX` links.
fn resolved(path: &Path, read_link: &dyn Fn(&Path) -> Option<PathBuf>) -> Option<PathBuf> {
    let mut path = lexical(path);
    for _ in 0..=GUARDED_LINK_HOPS_MAX {
        match next_link(&path, &|_| false, read_link) {
            Step::Led(led) => path = led,
            Step::Guarded | Step::End => return Some(path),
        }
    }
    None
}

/// What the walk of `path` from its root finds first.
enum Step {
    /// A part of the way that lies in a guarded place.
    Guarded,
    /// The path the first link on the way leads to.
    Led(PathBuf),
    /// Neither.
    End,
}

fn next_link(
    path: &Path,
    guarded: &dyn Fn(&Path) -> bool,
    read_link: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Step {
    let parts: Vec<Component> = path.components().collect();
    let mut way = PathBuf::new();
    for (index, part) in parts.iter().enumerate() {
        way.push(part);
        if guarded(&way) {
            return Step::Guarded;
        }
        if matches!(part, Component::Normal(_))
            && let Some(target) = read_link(&way)
        {
            let mut led = way.parent().unwrap_or(Path::new("")).join(target);
            led.extend(&parts[index + 1..]);
            return Step::Led(lexical(&led));
        }
    }
    Step::End
}

/// `path` without its `.` and `..` parts, which only links before them
/// could change, and those were followed already.
fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    clean
}

/// Whether `path` lies in a folder macOS guards, with the home folder at
/// `home`. `is_link` tells a volume's folder in `/Volumes` that links to the
/// system's own. Names count without regard to case, as on the Mac's disk.
fn guarded_on_mac(path: &Path, home: &Path, is_link: &dyn Fn(&Path) -> bool) -> bool {
    let lower = |path: &Path| -> Vec<String> {
        path.components()
            .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let parts = lower(path);
    let under = |root: &Path| parts.starts_with(&lower(root));
    if GUARDED_IN_HOME
        .iter()
        .any(|folder| under(&home.join(folder)))
    {
        return true;
    }
    let volumes = Path::new(VOLUMES);
    under(volumes)
        && path
            .components()
            .nth(lower(volumes).len())
            .is_some_and(|volume| !is_link(&volumes.join(volume)))
}

/// Takes `root` for a guarded folder on this thread, as one in Documents on
/// a Mac whose window has not shown yet.
#[cfg(test)]
pub(crate) fn guard_for_test(root: &Path) {
    GUARDED.with(|guarded| guarded.borrow_mut().push(root.to_path_buf()));
    SHOWN.with(|shown| shown.set(Some(false)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_folders_by_path() {
        let home = Path::new("/Users/kim");
        let none_link = |_: &Path| false;
        let guarded = |path: &str| guarded_on_mac(Path::new(path), home, &none_link);
        assert!(guarded("/Users/kim/Documents/Vaultime backups"));
        assert!(guarded("/Users/kim/documents"));
        assert!(guarded("/Users/kim/Desktop/backups"));
        assert!(guarded("/Users/kim/Downloads"));
        assert!(guarded(
            "/Users/kim/Library/Mobile Documents/com~apple~CloudDocs/Vaultime"
        ));
        assert!(guarded("/Users/kim/Library/CloudStorage/Dropbox/Vaultime"));
        assert!(guarded("/Volumes/Backup drive/Vaultime"));
        assert!(!guarded("/Users/kim/Backups"));
        assert!(!guarded("/Users/kim/Library/Application Support/Vaultime"));
        assert!(!guarded("/Users/kim/Documentsish"));
        assert!(!guarded("/Users/other/Documents"));
        assert!(!guarded("/Volumes"));
        // The system's own volume is no other drive.
        let system = |volume: &Path| volume.ends_with("Macintosh HD");
        assert!(!guarded_on_mac(
            Path::new("/Volumes/Macintosh HD/Users/kim/Backups"),
            home,
            &system
        ));
    }

    #[test]
    fn links_lead_into_guarded_folders() {
        let links: std::collections::HashMap<PathBuf, PathBuf> = [
            ("/Users/kim/Sync", "/Users/kim/Documents/Sync"),
            ("/Users/kim/Backups", "../kim/Library/CloudStorage/Box"),
            ("/Users/kim/Loop", "/Users/kim/Loop"),
            ("/Users/kim/Elsewhere", "/opt/backups"),
        ]
        .into_iter()
        .map(|(link, target)| (PathBuf::from(link), PathBuf::from(target)))
        .collect();
        let read_link = |link: &Path| links.get(link).cloned();
        let home = Path::new("/Users/kim");
        let by_name = |path: &Path| guarded_on_mac(path, home, &|_| false);
        let guarded = |path: &str| through_links(Path::new(path), &by_name, &read_link);
        assert!(guarded("/Users/kim/Sync/Vaultime"));
        assert!(guarded("/Users/kim/Backups/Vaultime"));
        assert!(guarded("/Users/kim/Loop/Vaultime"), "a loop waits");
        assert!(!guarded("/Users/kim/Elsewhere/Vaultime"));
        assert!(!guarded("/Users/kim/Plain/Vaultime"));
    }

    #[test]
    fn guarded_folder_behind_link() {
        // The folder lies behind a link, as a Mac's temporary folders do
        // behind /var, and is named the way through it.
        let links: std::collections::HashMap<PathBuf, PathBuf> = [
            ("/scratch/alias", "real"),
            ("/scratch/real/Backups", "Documents/Backups"),
            ("/scratch/real/Docs", "/scratch/alias/Documents"),
        ]
        .into_iter()
        .map(|(link, target)| (PathBuf::from(link), PathBuf::from(target)))
        .collect();
        let read_link = |link: &Path| links.get(link).cloned();
        let roots = || vec![PathBuf::from("/scratch/alias/Documents")];
        let guarded =
            |path: &str| guarded_among(Path::new(path), None, roots(), &read_link, &|_| false);
        assert!(guarded("/scratch/alias/Backups"));
        assert!(guarded("/scratch/alias/Docs/Backups"));
        assert!(guarded("/scratch/real/Documents/Backups"));
        assert!(!guarded("/scratch/alias/Elsewhere"));
    }

    #[cfg(unix)]
    #[test]
    fn link_into_guarded_folder_waits() {
        // The folder itself lies behind a link, as a Mac's temporary
        // folders do behind /var.
        let scratch = crate::test_support::scratch("guarded-link");
        std::fs::create_dir_all(scratch.join("real")).unwrap();
        std::os::unix::fs::symlink("real", scratch.join("alias")).unwrap();
        let folder = scratch.join("alias");
        let documents = folder.join("Documents");
        std::fs::create_dir_all(documents.join("Backups")).unwrap();
        std::os::unix::fs::symlink(&documents, folder.join("Docs")).unwrap();
        std::os::unix::fs::symlink("Documents/Backups", folder.join("Backups")).unwrap();
        guard_for_test(&documents);
        assert!(!may_reach(&folder.join("Docs").join("Backups")));
        assert!(!may_reach(&folder.join("Backups")));
        assert!(may_reach(&folder.join("Elsewhere")));
    }

    #[test]
    fn only_guarded_folders_wait() {
        let folder = crate::test_support::scratch("guarded");
        let documents = folder.join("Documents");
        guard_for_test(&documents);
        assert!(!may_reach(&documents.join("backups")));
        assert!(may_reach(&folder.join("elsewhere")));
        note_window_shown();
        assert!(may_reach(&documents.join("backups")));
    }
}
