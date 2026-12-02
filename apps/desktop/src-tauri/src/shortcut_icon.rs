// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Puts back the icon of this program's shortcuts. Earlier versions gave the
//! shortcuts that start this program the logo in the accent, from icon files
//! in the appearance folder. Every shortcut that still shows one of those
//! files gets the icon of the program it starts again, as installers make
//! them, and the files go.

use std::fs;
use std::path::{Path, PathBuf};

use log::{info, warn};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_RoamingAppData, IShellLinkW, KF_FLAG_DEFAULT,
    SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use crate::constants::{SHORTCUT_PATH_UNITS, SHORTCUT_SEARCH_DEPTH};
use crate::paths::path_key;

/// How the icon files of earlier versions start their names.
const ICON_PREFIX: &str = "shortcut-icon-";
/// Their extensions, with the one of a file whose writing broke off.
const ICON_EXTENSIONS: [&str; 2] = ["ico", "partial"];
/// The pinned taskbar buttons, in the roaming app data folder.
const TASKBAR_PINS: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

/// Puts back the icon of every shortcut that shows an icon file of an
/// earlier version, off the calling thread. Without such a file it does
/// nothing, so the shortcuts are looked through once.
pub fn restore(appearance_dir: PathBuf) {
    if old_icons(&appearance_dir).is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("shortcut-icon".into())
        .spawn(move || {
            let _com = Com::start();
            restore_shortcuts(&shortcut_folders(), &appearance_dir);
        });
    if let Err(error) = spawned {
        warn!("could not start putting back the shortcut icons: {error}");
    }
}

/// The icon files earlier versions left in the appearance folder.
fn old_icons(appearance_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(appearance_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(ICON_PREFIX))
                && path.extension().is_some_and(|extension| {
                    ICON_EXTENSIONS
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                })
        })
        .collect()
}

/// The Start menu, the desktop and the pinned taskbar buttons of this user,
/// each with how deep shortcuts sit in it.
fn shortcut_folders() -> Vec<(PathBuf, usize)> {
    let mut folders = Vec::new();
    if let Some(programs) = known_folder(&FOLDERID_Programs) {
        folders.push((programs, SHORTCUT_SEARCH_DEPTH));
    }
    if let Some(desktop) = known_folder(&FOLDERID_Desktop) {
        folders.push((desktop, 1));
    }
    if let Some(roaming) = known_folder(&FOLDERID_RoamingAppData) {
        folders.push((roaming.join(TASKBAR_PINS), 1));
    }
    folders
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the id is a known folder id, and the path Windows hands back is
    // read once and then freed with the allocator that made it.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let folder = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast_const().cast()));
        folder
    }
}

/// Points every shortcut in `folders` that shows an icon file of an earlier
/// version at the icon of the program it starts, then removes the files no
/// shortcut that could not be changed still shows. A shortcut that does not
/// open, as one that is locked or kept online only, may show any of them,
/// so then they all stay for a later start. Returns the shortcuts changed.
fn restore_shortcuts(folders: &[(PathBuf, usize)], appearance_dir: &Path) -> Vec<PathBuf> {
    let icons: Vec<(PathBuf, String)> = old_icons(appearance_dir)
        .into_iter()
        .map(|icon| {
            let key = path_key(&icon.to_string_lossy());
            (icon, key)
        })
        .collect();
    let mut changed = Vec::new();
    let mut still_used = Vec::new();
    let mut unopened = false;
    let shortcuts = folders.iter().flat_map(|(folder, depth)| {
        walkdir::WalkDir::new(folder)
            .max_depth(*depth)
            .follow_links(false)
            .into_iter()
            .filter_map(std::result::Result::ok)
            .filter(|entry| {
                entry.file_type().is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
            })
            .map(walkdir::DirEntry::into_path)
    });
    for shortcut in shortcuts {
        let Some(link) = Shortcut::open(&shortcut) else {
            warn!("could not open {}", shortcut.display());
            unopened = true;
            continue;
        };
        let Some(current) = link.icon().map(|icon| path_key(&icon)) else {
            continue;
        };
        if !icons.iter().any(|(_, key)| *key == current) {
            continue;
        }
        let restored = link
            .target()
            .ok_or_else(|| "it names no program".to_owned())
            .and_then(|target| {
                link.point_at(&shortcut, Path::new(&target))
                    .map_err(|error| error.to_string())
            });
        match restored {
            Ok(()) => {
                info!("{} shows its program's icon again", shortcut.display());
                changed.push(shortcut);
            }
            Err(error) => {
                warn!(
                    "could not put back the icon of {}: {error}",
                    shortcut.display()
                );
                still_used.push(current);
            }
        }
    }
    for (icon, key) in &icons {
        if !unopened
            && !still_used.contains(key)
            && let Err(error) = fs::remove_file(icon)
        {
            warn!("could not remove {}: {error}", icon.display());
        }
    }
    changed
}

/// A shortcut file, loaded for reading and writing.
struct Shortcut {
    link: IShellLinkW,
    file: IPersistFile,
}

impl Shortcut {
    fn open(path: &Path) -> Option<Self> {
        // SAFETY: COM is started on this thread, and the interfaces live as
        // long as this value.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            let name = HSTRING::from(path.as_os_str());
            // One that cannot be written is still read, so its icon file stays.
            file.Load(&name, STGM_READWRITE)
                .or_else(|_| file.Load(&name, STGM_READ))
                .ok()?;
            Some(Self { link, file })
        }
    }

    /// The program the shortcut starts.
    fn target(&self) -> Option<String> {
        let mut buffer = [0_u16; SHORTCUT_PATH_UNITS];
        // SAFETY: the buffer is passed with its length, and no find data is asked for.
        unsafe { self.link.GetPath(&mut buffer, std::ptr::null_mut(), 0) }.ok()?;
        text_of(&buffer)
    }

    /// The file its icon comes from.
    fn icon(&self) -> Option<String> {
        let mut buffer = [0_u16; SHORTCUT_PATH_UNITS];
        let mut index = 0;
        // SAFETY: the buffer is passed with its length, the index is a live i32.
        unsafe { self.link.GetIconLocation(&mut buffer, &raw mut index) }.ok()?;
        text_of(&buffer)
    }

    /// Sets the icon to the first one in `icon`, saves the shortcut and lets
    /// Explorer know it changed.
    fn point_at(&self, path: &Path, icon: &Path) -> windows::core::Result<()> {
        // SAFETY: COM is started on this thread, the strings outlive the calls.
        unsafe {
            self.link
                .SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
            self.file.Save(PCWSTR::null(), true)?;
            let wide = HSTRING::from(path.as_os_str());
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(wide.as_ptr().cast()),
                None,
            );
        }
        Ok(())
    }
}

fn text_of(buffer: &[u16]) -> Option<String> {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    (end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}

/// COM for this thread, as long as the value lives.
struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: called once on this thread, and ended by the drop below
        // only when it started.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful start on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;

    use super::*;

    fn folder() -> crate::test_support::Scratch {
        let folder = crate::test_support::scratch("shortcut-test");
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A shortcut to `target` showing the first icon in `icon`.
    fn make_shortcut(path: &Path, target: &Path, icon: &Path) {
        // SAFETY: COM is started by the caller, the strings outlive the calls.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
            link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)
                .unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(&HSTRING::from(path.as_os_str()), true).unwrap();
        }
    }

    /// The short form Windows gives `path`, or the path where its volume
    /// keeps no short names. A temp folder can sit under one, as on CI.
    fn short_path(path: &Path) -> PathBuf {
        let mut buffer = [0_u16; SHORTCUT_PATH_UNITS];
        // SAFETY: the buffer outlives the call, which writes inside it only.
        let length =
            unsafe { GetShortPathNameW(&HSTRING::from(path.as_os_str()), Some(&mut buffer)) }
                as usize;
        if length > 0 && length < buffer.len() {
            PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
        } else {
            path.to_path_buf()
        }
    }

    /// The comparison key of `path` with short names resolved, as a shortcut
    /// gives its target in the long form.
    fn resolved(path: &str) -> String {
        path_key(&fs::canonicalize(path).unwrap().to_string_lossy())
    }

    fn icon_of(shortcut: &Path) -> String {
        resolved(&Shortcut::open(shortcut).unwrap().icon().unwrap())
    }

    #[test]
    fn finds_only_the_icon_files_of_earlier_versions() {
        let appearance = folder();
        assert!(old_icons(&appearance.join("missing")).is_empty());
        for name in [
            "shortcut-icon-2bb5a0-framed.ico",
            "shortcut-icon-ff0000.ICO",
            "shortcut-icon-2bb5a0-framed.partial",
            "background.jpg",
            "shortcut-icon-notes.txt",
            "icon.ico",
        ] {
            fs::write(appearance.join(name), b"x").unwrap();
        }
        let mut found: Vec<String> = old_icons(&appearance)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                "shortcut-icon-2bb5a0-framed.ico",
                "shortcut-icon-2bb5a0-framed.partial",
                "shortcut-icon-ff0000.ICO",
            ]
        );
        fs::remove_dir_all(appearance).unwrap();
    }

    #[test]
    fn shortcuts_showing_an_old_icon_get_their_programs_icon_back() {
        let _com = Com::start();
        let scratch = folder();
        let root = short_path(&scratch);
        let (programs, pins, appearance) = (
            root.join("Programs"),
            root.join("Pins"),
            root.join("appearance"),
        );
        for created in [programs.join("Games"), pins.clone(), appearance.clone()] {
            fs::create_dir_all(created).unwrap();
        }
        let ours = root.join("vaultime.exe");
        let older = root.join("old install").join("vaultime.exe");
        let other = root.join("other.exe");
        fs::create_dir_all(older.parent().unwrap()).unwrap();
        for program in [&ours, &older, &other] {
            fs::write(program, b"MZ").unwrap();
        }
        let teal = appearance.join("shortcut-icon-2bb5a0-framed.ico");
        let orange = appearance.join("shortcut-icon-f08a2c-framed.ico");
        let unused = appearance.join("shortcut-icon-ff0000.ico");
        for icon in [&teal, &orange, &unused] {
            fs::write(icon, b"icon").unwrap();
        }
        make_shortcut(&programs.join("Vaultime.lnk"), &ours, &teal);
        make_shortcut(&pins.join("Vaultime.lnk"), &ours, &orange);
        // A shortcut of an earlier install folder still showed the logo too.
        make_shortcut(&programs.join(r"Games\Old Vaultime.lnk"), &older, &teal);
        make_shortcut(&programs.join(r"Games\Other.lnk"), &other, &other);

        let folders = [(programs.clone(), SHORTCUT_SEARCH_DEPTH), (pins.clone(), 1)];
        let mut changed = restore_shortcuts(&folders, &appearance);
        changed.sort();
        let mut expected = vec![
            programs.join("Vaultime.lnk"),
            programs.join(r"Games\Old Vaultime.lnk"),
            pins.join("Vaultime.lnk"),
        ];
        expected.sort();
        assert_eq!(changed, expected);
        let key = |path: &Path| resolved(&path.to_string_lossy());
        assert_eq!(icon_of(&programs.join("Vaultime.lnk")), key(&ours));
        assert_eq!(icon_of(&pins.join("Vaultime.lnk")), key(&ours));
        assert_eq!(
            icon_of(&programs.join(r"Games\Old Vaultime.lnk")),
            key(&older)
        );
        assert_eq!(icon_of(&programs.join(r"Games\Other.lnk")), key(&other));
        assert!(old_icons(&appearance).is_empty());

        // With the files gone there is nothing left to do.
        assert!(restore_shortcuts(&folders, &appearance).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_old_icon_stays_while_a_shortcut_does_not_open() {
        let _com = Com::start();
        let root = folder();
        let (programs, appearance) = (root.join("Programs"), root.join("appearance"));
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(&appearance).unwrap();
        let ours = root.join("vaultime.exe");
        fs::write(&ours, b"MZ").unwrap();
        let teal = appearance.join("shortcut-icon-2bb5a0-framed.ico");
        let orange = appearance.join("shortcut-icon-f08a2c-framed.ico");
        for icon in [&teal, &orange] {
            fs::write(icon, b"icon").unwrap();
        }
        let shortcut = programs.join("Vaultime.lnk");
        make_shortcut(&shortcut, &ours, &teal);
        // One that does not load, as a locked one or one kept online only.
        let unread = programs.join("Pinned.lnk");
        fs::write(&unread, b"not a shortcut").unwrap();

        let folders = [(programs.clone(), SHORTCUT_SEARCH_DEPTH)];
        assert_eq!(
            restore_shortcuts(&folders, &appearance),
            std::slice::from_ref(&shortcut)
        );
        assert!(teal.exists() && orange.exists());

        // A later start that opens every shortcut lets them go.
        fs::remove_file(&unread).unwrap();
        assert!(restore_shortcuts(&folders, &appearance).is_empty());
        assert!(old_icons(&appearance).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_icon_a_shortcut_still_shows_stays() {
        let _com = Com::start();
        let root = folder();
        let (programs, appearance) = (root.join("Programs"), root.join("appearance"));
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(&appearance).unwrap();
        let ours = root.join("vaultime.exe");
        fs::write(&ours, b"MZ").unwrap();
        let teal = appearance.join("shortcut-icon-2bb5a0-framed.ico");
        fs::write(&teal, b"icon").unwrap();
        let shortcut = programs.join("Vaultime.lnk");
        make_shortcut(&shortcut, &ours, &teal);
        // A read-only shortcut cannot be saved.
        let mut permissions = fs::metadata(&shortcut).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&shortcut, permissions.clone()).unwrap();

        let folders = [(programs.clone(), SHORTCUT_SEARCH_DEPTH)];
        assert!(restore_shortcuts(&folders, &appearance).is_empty());
        assert!(teal.exists());

        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "Windows has no other mode bits"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&shortcut, permissions).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
