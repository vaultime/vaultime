// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which Vaultime a plugin starts in Game Mode: each start in Desktop Mode
//! but a development build names its own program and version in
//! `launch.json` in the data folder, written whole and moved in place, so
//! the plugin starts the copy the player keeps up to date, never a second
//! one with its own updater and an older database. An `AppImage` names
//! itself as the file `APPIMAGE` names, as its program runs from its mount
//! or its copy, see `appimage`, which both go, but only while the program
//! runs from one, which `APPDIR` names, as a program started from any
//! `AppImage` inherits both. Any program of the account may change the
//! file, so a plugin that starts what it names must run as the player,
//! never as root.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::constants::LAUNCH_FILE;

/// What `launch.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "GameModeLaunch"))]
pub struct Launch {
    /// The program to start with `--game-mode`.
    pub path: PathBuf,
    /// The version of Vaultime it is.
    pub version: String,
}

/// Writes `launch.json` into the data folder `app_dir` for this start.
pub(crate) fn write(app_dir: &Path) -> io::Result<()> {
    let program = program(
        std::env::var_os("APPIMAGE").map(PathBuf::from),
        std::env::var_os("APPDIR").map(PathBuf::from),
        std::env::current_exe()?,
    );
    write_to(&app_dir.join(LAUNCH_FILE), &program)
}

/// What starts this Vaultime: the `AppImage` that `appimage` names, where
/// the running program `exe` comes from it, see `appimage::appimage_of`,
/// else `exe`.
fn program(appimage: Option<PathBuf>, appdir: Option<PathBuf>, exe: PathBuf) -> PathBuf {
    crate::appimage::appimage_of(appimage, appdir.as_deref(), &exe).unwrap_or(exe)
}

/// Writes `launch.json` at `path` naming `program`, whole.
fn write_to(path: &Path, program: &Path) -> io::Result<()> {
    let launch = Launch {
        path: program.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let text = serde_json::to_string(&launch)?;
    crate::integrity::ledger::replace_file(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appimage_goes_first() {
        let folder = crate::test_support::scratch("launch-program");
        std::fs::create_dir_all(&*folder).unwrap();
        let appimage = folder.join("Vaultime.AppImage");
        let appdir = Some(PathBuf::from("/tmp/.mount_Vaultime"));
        let exe = PathBuf::from("/tmp/.mount_Vaultime/usr/bin/vaultime");
        assert_eq!(
            program(Some(appimage.clone()), appdir.clone(), exe.clone()),
            exe,
            "no such file"
        );
        std::fs::write(&appimage, b"").unwrap();
        assert_eq!(
            program(Some(appimage.clone()), appdir.clone(), exe.clone()),
            appimage
        );
        assert_eq!(
            program(
                Some("Vaultime.AppImage".into()),
                appdir.clone(),
                exe.clone()
            ),
            exe
        );
        assert_eq!(program(None, appdir, exe.clone()), exe);
    }

    #[test]
    fn copy_names_appimage() {
        // The program runs from the AppImage's copy in the data folder.
        let folder = crate::test_support::scratch("launch-copy");
        std::fs::create_dir_all(&*folder).unwrap();
        let appimage = folder.join("Vaultime.AppImage");
        std::fs::write(&appimage, b"").unwrap();
        let copy = PathBuf::from(
            "/home/deck/.local/share/com.vaultime.app/appimage/0.9.0-0123456789abcdef",
        );
        let exe = copy.join("usr/bin/vaultime");
        assert_eq!(program(Some(appimage.clone()), Some(copy), exe), appimage);
    }

    #[test]
    fn inherited_appimage_is_ignored() {
        // A package's Vaultime started from another program's AppImage.
        let folder = crate::test_support::scratch("launch-inherited");
        std::fs::create_dir_all(&*folder).unwrap();
        let other = folder.join("Other.AppImage");
        std::fs::write(&other, b"").unwrap();
        let exe = PathBuf::from("/usr/bin/vaultime");
        let appdir = Some(PathBuf::from("/tmp/.mount_Other"));
        assert_eq!(program(Some(other.clone()), appdir, exe.clone()), exe);
        assert_eq!(program(Some(other), None, exe.clone()), exe);
    }

    #[test]
    fn writes_path_and_version() {
        let folder = crate::test_support::scratch("launch-file");
        std::fs::create_dir_all(&*folder).unwrap();
        let path = folder.join(LAUNCH_FILE);
        std::fs::write(&path, b"{\"path\":\"/old\"").unwrap();
        write_to(&path, Path::new("/home/deck/Vaultime.AppImage")).unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["path"], "/home/deck/Vaultime.AppImage");
        assert_eq!(written["version"], env!("CARGO_PKG_VERSION"));
        let staged = std::fs::read_dir(&*folder).unwrap().count();
        assert_eq!(staged, 1, "nothing staged is left");
    }
}
