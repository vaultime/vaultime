// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Updates a distribution package brings itself. Such a package names what
//! updates it in `PACKAGE_MANAGER_FILE`, and the app then never replaces the
//! files the package manager owns. A phone, which has no updater, learns of
//! a newer version from the website, unless an app store brings its updates:
//! the feature `google-play` names the store in `STORE`, so the app leaves
//! its updates to it.

use std::fs;
use std::path::Path;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use serde::Deserialize;

use crate::backup::remote::USER_AGENT;
use crate::cloud::certificate;
use crate::constants::{
    PACKAGE_MANAGER_FILE, PACKAGE_MANAGER_NAME_MAX_CHARS, RELEASE_CHECK_TIMEOUT,
    RELEASE_MANIFEST_URL,
};
use crate::error::{Result, VaultimeError};

/// The folder macOS starts an app from that came with a download it does
/// not trust yet, App Translocation, and removes again after a restart.
const TRANSLOCATION_FOLDER: &str = "AppTranslocation";

/// Whether `program` runs from a copy macOS moved to start it.
pub(crate) fn moved_by_macos(program: &Path) -> bool {
    program
        .components()
        .any(|part| part.as_os_str() == TRANSLOCATION_FOLDER)
}

/// What brings the updates of the program at `program`, like "the AUR",
/// when a package says so. The file sits below the folder above the
/// program's own, `/usr/lib/...` for `/usr/bin/vaultime`. A copy macOS
/// moved to start it lies where no update may change it, and the copy in
/// Applications updates instead.
pub fn managed_by(program: &Path) -> Option<String> {
    if moved_by_macos(program) {
        return Some(
            "Vaultime in Applications, as macOS opened this copy from a place it clears".into(),
        );
    }
    let prefix = program.parent()?.parent()?;
    let text = fs::read_to_string(prefix.join(PACKAGE_MANAGER_FILE)).ok()?;
    let name = text.lines().next()?.trim();
    (!name.is_empty() && name.chars().count() <= PACKAGE_MANAGER_NAME_MAX_CHARS)
        .then(|| name.to_owned())
}

/// The app store this build was made for, which brings its updates, or
/// none for a build from the website.
pub const STORE: Option<&str> = if cfg!(feature = "google-play") {
    Some("Google Play")
} else {
    None
};

/// Whether this build asks the website for its newest version, as it has
/// no updater and the website has a download for it.
pub fn from_website() -> bool {
    asks_website(cfg!(mobile), STORE)
}

/// Whether a build asks the website. A store takes no app that offers
/// updates from elsewhere, so a store build never asks.
fn asks_website(mobile: bool, store: Option<&str>) -> bool {
    mobile && store.is_none()
}

/// What brings the updates of a phone, as Settings names it.
pub fn phone_updates_from() -> &'static str {
    STORE.unwrap_or("a new download from the website")
}

/// The part of the website's `latest.json` read here, which the desktop's
/// updater reads in full.
#[derive(Deserialize)]
struct Manifest {
    version: String,
}

/// The version the website offers, when it is newer than `current`.
pub fn newer_release(current: &str) -> Result<Option<String>> {
    let (tls, _) = certificate::tls_with(None, None)?;
    let failed = |error: reqwest::Error| {
        VaultimeError::Offline(format!("the website did not answer: {error}"))
    };
    let manifest = Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(RELEASE_CHECK_TIMEOUT)
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .map_err(failed)?
        .get(RELEASE_MANIFEST_URL)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::text)
        .map_err(failed)?;
    Ok(newer_in(&manifest, current))
}

/// The version `manifest` names, when it reads as one newer than `current`.
fn newer_in(manifest: &str, current: &str) -> Option<String> {
    let offered = serde_json::from_str::<Manifest>(manifest).ok()?.version;
    let offered = semver::Version::parse(offered.trim().trim_start_matches('v')).ok()?;
    (offered > semver::Version::parse(current).ok()?).then(|| offered.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn website_names_only_newer_versions() {
        let manifest = |version: &str| format!(r#"{{"version":"{version}","platforms":{{}}}}"#);
        assert_eq!(
            newer_in(&manifest("0.9.0"), "0.8.0").as_deref(),
            Some("0.9.0")
        );
        assert_eq!(
            newer_in(&manifest("v0.10.0"), "0.9.3").as_deref(),
            Some("0.10.0")
        );
        assert_eq!(newer_in(&manifest("0.8.0"), "0.8.0"), None);
        assert_eq!(newer_in(&manifest("0.7.1"), "0.8.0"), None);
        // A test build is older than the release it leads to.
        assert_eq!(
            newer_in(&manifest("0.8.0"), "0.8.0-rc.1").as_deref(),
            Some("0.8.0")
        );
        assert_eq!(newer_in(&manifest("soon"), "0.8.0"), None);
        assert_eq!(newer_in("<html>", "0.8.0"), None);
    }

    #[test]
    fn only_phone_asks_website() {
        // Every desktop has its updater, a Mac too.
        assert!(asks_website(true, None));
        assert!(!asks_website(false, None));
        assert_eq!(from_website(), cfg!(mobile) && STORE.is_none());
    }

    #[test]
    fn store_build_never_asks() {
        assert!(!asks_website(true, Some("Google Play")));
        assert!(!asks_website(false, Some("Google Play")));
        if let Some(store) = STORE {
            assert!(!from_website());
            assert_eq!(phone_updates_from(), store);
        }
    }

    #[test]
    fn address_matches_updater_endpoint() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(
            config["plugins"]["updater"]["endpoints"][0].as_str(),
            Some(RELEASE_MANIFEST_URL)
        );
    }

    #[test]
    fn update_needs_signed_version() {
        // An older release's signature never passes for a newer version.
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(
            config["plugins"]["updater"]["requireSignedVersion"].as_bool(),
            Some(true)
        );
    }

    #[test]
    fn package_names_its_updater() {
        // A marker file in the install names the package manager.
        let prefix = crate::test_support::scratch("updates-test");
        let program = prefix.join("bin").join("vaultime");
        assert_eq!(managed_by(&program), None);

        let marker = prefix.join(PACKAGE_MANAGER_FILE);
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, "the AUR\n").unwrap();
        assert_eq!(managed_by(&program).as_deref(), Some("the AUR"));

        fs::write(&marker, "  \n").unwrap();
        assert_eq!(managed_by(&program), None);
        fs::write(&marker, "x".repeat(PACKAGE_MANAGER_NAME_MAX_CHARS + 1)).unwrap();
        assert_eq!(managed_by(&program), None);
        fs::remove_dir_all(prefix).unwrap();
    }

    #[test]
    fn spots_copy_macos_moved() {
        // A copy that macOS moved elsewhere to start it.
        let moved = |path: &str| moved_by_macos(Path::new(path));
        assert!(moved(
            "/private/var/folders/x1/0b9k/T/AppTranslocation/0F1E-4C2A/d/Vaultime.app/Contents/MacOS/Vaultime"
        ));
        assert!(!moved("/Applications/Vaultime.app/Contents/MacOS/Vaultime"));
        assert!(!moved(
            "/Users/kim/AppTranslocations/Vaultime.app/Contents/MacOS/Vaultime"
        ));
    }

    #[test]
    fn moved_copy_leaves_updates() {
        // Its disk takes no update, the copy in Applications does.
        let moved = Path::new(
            "/private/var/folders/x1/0b9k/T/AppTranslocation/0F1E-4C2A/d/Vaultime.app/Contents/MacOS/Vaultime",
        );
        assert!(managed_by(moved).is_some_and(|by| by.starts_with("Vaultime in Applications")));
        let installed = Path::new("/Applications/Vaultime.app/Contents/MacOS/Vaultime");
        assert_eq!(managed_by(installed), None);
    }
}
