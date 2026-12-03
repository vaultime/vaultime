// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Updates a distribution package brings itself. Such a package names what
//! updates it in `PACKAGE_MANAGER_FILE`, and the app then never replaces the
//! files the package manager owns. A phone, which has no updater, learns of
//! a newer version from the website. The preview for macOS has none either
//! and asks nothing, as the website offers no download for a Mac yet.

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

/// What brings the updates of the program at `program`, like "the AUR",
/// when a package says so. The file sits below the folder above the
/// program's own, `/usr/lib/...` for `/usr/bin/vaultime`.
pub fn managed_by(program: &Path) -> Option<String> {
    let prefix = program.parent()?.parent()?;
    let text = fs::read_to_string(prefix.join(PACKAGE_MANAGER_FILE)).ok()?;
    let name = text.lines().next()?.trim();
    (!name.is_empty() && name.chars().count() <= PACKAGE_MANAGER_NAME_MAX_CHARS)
        .then(|| name.to_owned())
}

/// Whether this build asks the website for its newest version, as it has
/// no updater and the website has a download for it.
pub fn from_website() -> bool {
    cfg!(mobile)
}

/// The part of the website's `latest.json` read here, which the desktop's
/// updater reads in full.
#[derive(Deserialize)]
struct Manifest {
    version: String,
}

/// The version the website offers, when it is newer than `current`.
pub fn newer_release(current: &str) -> Result<Option<String>> {
    let (tls, _) = certificate::tls_with(None)?;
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
    fn the_website_names_a_newer_version_only_when_there_is_one() {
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
    fn only_a_phone_asks_the_website_for_a_newer_version() {
        // A Mac would be told of versions it has no download of.
        assert_eq!(from_website(), cfg!(mobile));
    }

    #[test]
    fn the_address_is_the_one_the_updater_reads() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(
            config["plugins"]["updater"]["endpoints"][0].as_str(),
            Some(RELEASE_MANIFEST_URL)
        );
    }

    #[test]
    fn a_package_names_what_brings_its_updates() {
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
}
