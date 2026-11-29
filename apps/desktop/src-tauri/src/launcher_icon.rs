// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Puts back the icon of this program's launcher on Linux. Earlier versions
//! wrote the logo in the accent into the user's own icon folder, which
//! desktops take before the installed icon. Those files go, so the app menu
//! and the dock show the icon the package installed again.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use log::{info, warn};

use crate::constants::{LAUNCHER_ICON_NAME, LAUNCHER_ICON_SIZES};

/// Removes the launcher icons earlier versions wrote for this user.
pub fn restore() {
    if let Some(user) = dirs::data_dir() {
        remove_icons(&user.join("icons").join("hicolor"));
    }
}

/// Where an earlier version wrote the icon of `size` pixels for `scale`.
fn icon_path(theme: &Path, size: u32, scale: u32) -> PathBuf {
    let folder = if scale == 1 {
        format!("{size}x{size}")
    } else {
        format!("{size}x{size}@{scale}")
    };
    theme
        .join(folder)
        .join("apps")
        .join(format!("{LAUNCHER_ICON_NAME}.png"))
}

/// Removes the icons under the hicolor folder `theme`, with any file whose
/// writing broke off. Returns whether one was there.
fn remove_icons(theme: &Path) -> bool {
    let mut removed = false;
    for (size, scale) in LAUNCHER_ICON_SIZES {
        let icon = icon_path(theme, size, scale);
        for path in [icon.with_extension("partial"), icon] {
            match fs::remove_file(&path) {
                Ok(()) => removed = true,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => warn!("could not remove {}: {error}", path.display()),
            }
        }
    }
    if removed {
        // Desktops read the icons of a theme again once its folder changed.
        let touched =
            fs::File::open(theme).and_then(|folder| folder.set_modified(SystemTime::now()));
        if let Err(error) = touched {
            warn!("could not mark {} as changed: {error}", theme.display());
        }
        info!("the launcher shows the installed icon again");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_every_size_once_and_leaves_other_icons() {
        let root =
            std::env::temp_dir().join(format!("vaultime-launcher-test-{}", uuid::Uuid::new_v4()));
        let theme = root.join("hicolor");
        assert!(!remove_icons(&theme));
        for (size, scale) in LAUNCHER_ICON_SIZES {
            let icon = icon_path(&theme, size, scale);
            fs::create_dir_all(icon.parent().unwrap()).unwrap();
            fs::write(&icon, b"png").unwrap();
        }
        let partial = icon_path(&theme, 32, 1).with_extension("partial");
        fs::write(&partial, b"half").unwrap();
        let other = theme.join("32x32").join("apps").join("other-app.png");
        fs::write(&other, b"png").unwrap();

        assert!(remove_icons(&theme));
        for (size, scale) in LAUNCHER_ICON_SIZES {
            assert!(!icon_path(&theme, size, scale).exists(), "{size}@{scale}");
        }
        assert_eq!(
            icon_path(&theme, 128, 2),
            theme.join("128x128@2/apps/vaultime.png")
        );
        assert!(!partial.exists());
        assert!(other.exists());
        assert!(!remove_icons(&theme));
        fs::remove_dir_all(root).unwrap();
    }
}
