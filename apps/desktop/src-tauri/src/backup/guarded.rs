// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Folders macOS asks the player about before an app may reach them:
//! Desktop, Documents and Downloads, iCloud Drive and the folders of other
//! cloud drives, and every volume but the system's. A Vaultime that started
//! at login has shown no window, and a question of macOS on its behalf
//! would come out of nowhere, so the work Vaultime does by itself keeps out
//! of such a folder until the window showed once in this run. No other
//! system guards folders this way.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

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
    #[cfg(test)]
    if GUARDED.with(|guarded| guarded.borrow().iter().any(|root| path.starts_with(root))) {
        return true;
    }
    cfg!(target_os = "macos")
        && std::env::var_os("HOME").is_some_and(|home| {
            guarded_on_mac(path, Path::new(&home), &|volume| volume.is_symlink())
        })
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
