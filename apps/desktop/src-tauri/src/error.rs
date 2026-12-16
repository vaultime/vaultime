// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Error type of the desktop core. It reaches the frontend as its kind and
//! its message.

use std::fmt;

use serde::ser::SerializeStruct;

/// What the page says of a server's own certificate before the player
/// compares its fingerprint.
const UNTRUSTED_CERTIFICATE: &str = concat!(
    "This server answers with a certificate of its own, which this ",
    device!(),
    " does not trust yet."
);
/// The same when the address had another certificate the player trusted. A
/// phone trusts the one a code named, which only a new code renews, so it
/// says how.
const CHANGED_CERTIFICATE: &str = if cfg!(target_os = "android") {
    concat!(
        "This server answers with another certificate than the one this ",
        device!(),
        " trusted for it. Sign out and scan a new code from your computer."
    )
} else {
    concat!(
        "This server answers with another certificate than the one this ",
        device!(),
        " trusted for it."
    )
};
/// The same when the QR code named another certificate, the one the PC that
/// shows the code trusts for the address.
const CODE_CERTIFICATE: &str =
    "This server answers with another certificate than the one your computer trusts for it.";

/// Where the certificate came from that the checks of a server trusted by
/// its fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinnedBy {
    /// The player trusted it for the address on this device.
    ThisDevice,
    /// The QR code named it, as the PC that shows the code trusts it.
    Code,
}

#[derive(Debug)]
pub enum VaultimeError {
    Database(String),
    /// Local and remote backups, including archive and encryption errors.
    Backup(String),
    Tracking(String),
    Integrity(String),
    Asset(String),
    /// Secure storage and the cloud backup API.
    Cloud(String),
    /// The system has no credential store, as on Linux while no Secret
    /// Service runs, apart from one that is there but fails, which is
    /// `Cloud`. It counts as holding no key only while no note of the sync
    /// folder names one, and no unlock or restart brings it back.
    NoStore(String),
    /// The cloud server could not be reached at all.
    Offline(String),
    /// The server ended this device's sign-in, so it signs in again.
    SignedOut(String),
    /// Another install now backs up as this PC.
    WriterMoved(String),
    /// The server shows a certificate of its own that this device does not
    /// trust, with its fingerprint for the player to compare. `pinned` says
    /// where the certificate trusted for the address instead came from.
    UntrustedCertificate {
        fingerprint: String,
        pinned: Option<PinnedBy>,
    },
    /// What the page asked about is gone, like a game deleted meanwhile.
    NotFound(String),
    /// Rows of the library that point at nothing wait for their stand-ins,
    /// so nothing is shared, backed up or merged, see `db::dangling`.
    RepairOwed,
    /// Another program holds the database for longer than a connection waits.
    Busy(String),
    /// The credential store would have asked the player to unlock it, which
    /// work in the background never lets it do.
    Locked(String),
    /// Input the core refuses, with a message for the user.
    Invalid(String),
    /// A backup refused for what it holds, which trying the same one again
    /// never changes, with a message for the user.
    Refused(String),
    /// A pick of the sync folder that stopped halfway keeps its key until it
    /// can remove what it wrote in its folder, so a new pick that needs a
    /// key, or one of a folder that holds its key file, waits for the player
    /// to let it go, with a message that names it.
    PickLeft(String),
}

impl fmt::Display for VaultimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(msg) => write!(f, "database error: {msg}"),
            Self::Backup(msg) => write!(f, "backup error: {msg}"),
            Self::Tracking(msg) => write!(f, "tracking error: {msg}"),
            Self::Integrity(msg) => write!(f, "integrity error: {msg}"),
            Self::Asset(msg) => write!(f, "asset error: {msg}"),
            Self::Cloud(msg) => write!(f, "cloud error: {msg}"),
            Self::NoStore(msg) => write!(f, "no credential store: {msg}"),
            Self::Offline(msg) => write!(f, "offline: {msg}"),
            Self::SignedOut(msg) => write!(f, "signed out: {msg}"),
            Self::WriterMoved(msg) => write!(f, "writer moved: {msg}"),
            Self::UntrustedCertificate {
                fingerprint,
                pinned,
            } => {
                let pinned = match pinned {
                    None => "",
                    Some(PinnedBy::ThisDevice) => " (changed)",
                    Some(PinnedBy::Code) => " (not the code's)",
                };
                write!(f, "untrusted certificate: {fingerprint}{pinned}")
            }
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::RepairOwed => write!(
                f,
                "integrity error: {}",
                crate::integrity::ledger::REPAIR_OWED
            ),
            Self::Busy(msg) => write!(f, "busy: {msg}"),
            Self::Locked(msg) => write!(f, "locked: {msg}"),
            Self::Invalid(msg) | Self::Refused(msg) | Self::PickLeft(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for VaultimeError {}

impl VaultimeError {
    /// What kind of failure it is, so the page can tell them apart. Same as
    /// `CoreErrorKind` in `lib/types.ts`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::Backup(_) => "backup",
            Self::Tracking(_) => "tracking",
            Self::Integrity(_) | Self::RepairOwed => "integrity",
            Self::Asset(_) => "asset",
            // The page tells them apart by nothing but the message.
            Self::Cloud(_) | Self::NoStore(_) => "cloud",
            Self::Offline(_) => "offline",
            Self::SignedOut(_) => "signed_out",
            Self::WriterMoved(_) => "writer_moved",
            Self::UntrustedCertificate { .. } => "untrusted_certificate",
            Self::NotFound(_) => "not_found",
            Self::Busy(_) => "busy",
            Self::Locked(_) => "locked",
            Self::Invalid(_) | Self::Refused(_) => "invalid",
            Self::PickLeft(_) => "pick_left",
        }
    }

    /// The message for the page: without the category the logs carry, and
    /// starting with a capital letter.
    pub fn user_message(&self) -> String {
        let message = match self {
            Self::UntrustedCertificate { pinned, .. } => {
                return match pinned {
                    None => UNTRUSTED_CERTIFICATE,
                    Some(PinnedBy::ThisDevice) => CHANGED_CERTIFICATE,
                    Some(PinnedBy::Code) => CODE_CERTIFICATE,
                }
                .into();
            }
            Self::RepairOwed => crate::integrity::ledger::REPAIR_OWED,
            Self::Database(message)
            | Self::Backup(message)
            | Self::Tracking(message)
            | Self::Integrity(message)
            | Self::Asset(message)
            | Self::Cloud(message)
            | Self::NoStore(message)
            | Self::Offline(message)
            | Self::SignedOut(message)
            | Self::WriterMoved(message)
            | Self::NotFound(message)
            | Self::Busy(message)
            | Self::Locked(message)
            | Self::Invalid(message)
            | Self::Refused(message)
            | Self::PickLeft(message) => message.as_str(),
        };
        let mut chars = message.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }
}

impl serde::Serialize for VaultimeError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut error = serializer.serialize_struct("VaultimeError", 4)?;
        error.serialize_field("kind", self.kind())?;
        error.serialize_field("message", &self.user_message())?;
        if let Self::UntrustedCertificate {
            fingerprint,
            pinned,
        } = self
        {
            error.serialize_field("fingerprint", fingerprint)?;
            // For the page, changed means another one this device trusted.
            error.serialize_field("changed", &(*pinned == Some(PinnedBy::ThisDevice)))?;
        } else {
            error.skip_field("fingerprint")?;
            error.skip_field("changed")?;
        }
        error.end()
    }
}

pub type Result<T> = std::result::Result<T, VaultimeError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_gets_kind_and_message() {
        // The message leaves out the category that the text form starts with.
        let error = VaultimeError::NotFound("this session is gone".into());
        assert_eq!(error.to_string(), "not found: this session is gone");
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::json!({ "kind": "not_found", "message": "This session is gone" })
        );
    }

    #[test]
    fn missing_store_named_in_log() {
        // The log tells a system without a keyring from a cloud problem.
        let error = VaultimeError::NoStore("secure storage error: no keyring".into());
        assert_eq!(
            error.to_string(),
            "no credential store: secure storage error: no keyring"
        );
        assert_eq!(error.kind(), "cloud");
    }

    #[test]
    fn untrusted_certificate_brings_fingerprint() {
        // It also says where the certificate trusted before came from.
        for (pinned, changed, message) in [
            (None, false, UNTRUSTED_CERTIFICATE),
            (Some(PinnedBy::ThisDevice), true, CHANGED_CERTIFICATE),
            (Some(PinnedBy::Code), false, CODE_CERTIFICATE),
        ] {
            let error = VaultimeError::UntrustedCertificate {
                fingerprint: "AB:CD".into(),
                pinned,
            };
            let sent = serde_json::to_value(&error).unwrap();
            assert_eq!(sent["kind"], "untrusted_certificate");
            assert_eq!(sent["fingerprint"], "AB:CD");
            assert_eq!(sent["changed"], changed);
            assert_eq!(sent["message"], message);
        }
        let other = serde_json::to_value(VaultimeError::Offline("gone".into())).unwrap();
        assert_eq!(other.get("changed"), None);
        // A refused backup reads like any input the core refuses.
        let refused = serde_json::to_value(VaultimeError::Refused("too new".into())).unwrap();
        assert_eq!(
            refused,
            serde_json::json!({ "kind": "invalid", "message": "Too new" })
        );
    }
}
