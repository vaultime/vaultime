// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key that writes each PC's ledger on the server, and how a backup
//! moves the newest entry the server holds for its PC. The server takes a
//! backup only when it continues from that entry, signed by that key, so a
//! second install that backs up as the same PC shows as a refusal instead of
//! a quiet fork, and the server cannot hand out an older backup as the newest.

use std::collections::HashSet;

use serde::Deserialize;

use crate::error::Result;

/// The writer the server keeps for a PC.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Writer {
    pub ledger_device_id: String,
    #[serde(rename = "writer_key")]
    pub key: String,
    pub head_sequence: i64,
    pub head_hash: String,
}

impl Writer {
    pub fn head(&self) -> (i64, &str) {
        (self.head_sequence, &self.head_hash)
    }
}

/// How this PC's next backup continues the server's ledger of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The server knows no key of this PC yet, so the account registers it.
    Register,
    /// The server's newest entry is one of this PC's chain.
    Continue,
    /// The server names an earlier key of this PC, which hands over.
    HandOver,
    /// The server names a key this PC took over with a backup of it, at an
    /// entry this PC holds, so the account moves the PC to this one.
    Reclaim,
    /// Another install now backs up as this PC.
    Moved,
}

/// What this PC knows of its own keys.
pub struct OwnKeys<'a> {
    /// The key it signs with now.
    pub current: &'a str,
    /// Keys it took over from a backup of the PC it continues as.
    pub taken_over: &'a HashSet<String>,
}

/// How the next backup continues from `writer`, the server's writer of this
/// PC. `holds` tells whether this PC's ledger holds an entry of a key, and
/// `can_hand_over` whether it still keeps the private half of an earlier
/// key of its own. A ledger that does not read is an error, never another
/// install.
pub fn step(
    writer: Option<&Writer>,
    own: &OwnKeys,
    holds: impl FnOnce(&str, (i64, &str)) -> Result<bool>,
    can_hand_over: impl FnOnce(&str) -> bool,
) -> Result<Step> {
    let Some(writer) = writer else {
        return Ok(Step::Register);
    };
    let key = writer.key.as_str();
    Ok(if key.eq_ignore_ascii_case(own.current) {
        if holds(key, writer.head())? {
            Step::Continue
        } else {
            Step::Moved
        }
    } else if can_hand_over(key) {
        Step::HandOver
    } else if own.taken_over.contains(&key.to_ascii_lowercase()) && holds(key, writer.head())? {
        // A PC that went on backing up after the backup this one took over
        // from is still in use, and the player decides which one counts.
        Step::Reclaim
    } else {
        Step::Moved
    })
}

/// What the writer key signs for a backup that brings its PC's ledger from
/// `base` to `head`. Same as the API's `writers.rs`.
pub fn backup_message(
    account: &str,
    pc: &str,
    base: (i64, &str),
    head: (i64, &str),
    checksum: &str,
) -> String {
    format!(
        "vaultime backup v1\n{account}\n{pc}\n{}:{}\n{}:{}\n{checksum}",
        base.0, base.1, head.0, head.1
    )
}

/// What the current writer key signs to let `new_key` take over from
/// `current`, the newest entry the server holds. Same as the API's
/// `writers.rs`.
pub fn handover_message(account: &str, pc: &str, current: (i64, &str), new_key: &str) -> String {
    format!(
        "vaultime handover v1\n{account}\n{pc}\n{}:{}\n{new_key}",
        current.0, current.1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "aa11";

    fn writer(key: &str) -> Writer {
        Writer {
            ledger_device_id: "desk".into(),
            key: key.into(),
            head_sequence: 9,
            head_hash: "h9".into(),
        }
    }

    fn step_for(writer_key: Option<&str>, holds: bool, earlier: bool, taken: &[&str]) -> Step {
        let taken_over: HashSet<String> = taken.iter().map(|key| (*key).to_owned()).collect();
        let own = OwnKeys {
            current: MINE,
            taken_over: &taken_over,
        };
        let row = writer_key.map(writer);
        step(
            row.as_ref(),
            &own,
            |_, head| Ok(holds && head == (9, "h9")),
            |_| earlier,
        )
        .unwrap()
    }

    #[test]
    fn unknown_pc_is_registered() {
        assert_eq!(step_for(None, false, false, &[]), Step::Register);
    }

    #[test]
    fn own_key_continues_from_chain() {
        // Only from an entry of its own chain.
        assert_eq!(step_for(Some(MINE), true, false, &[]), Step::Continue);
        assert_eq!(step_for(Some("AA11"), true, false, &[]), Step::Continue);
        assert_eq!(step_for(Some(MINE), false, false, &[]), Step::Moved);
    }

    #[test]
    fn earlier_key_hands_over() {
        // A key that was taken over is reclaimed.
        assert_eq!(step_for(Some("bb22"), false, true, &[]), Step::HandOver);
        assert_eq!(
            step_for(Some("bb22"), true, false, &["bb22"]),
            Step::Reclaim
        );
        assert_eq!(
            step_for(Some("BB22"), true, false, &["bb22"]),
            Step::Reclaim
        );
        assert_eq!(step_for(Some("cc33"), true, false, &["bb22"]), Step::Moved);
    }

    #[test]
    fn ledger_error_not_other_install() {
        let taken_over = HashSet::from(["bb22".to_owned()]);
        let own = OwnKeys {
            current: MINE,
            taken_over: &taken_over,
        };
        for key in [MINE, "bb22"] {
            let unreadable = || Err(crate::error::VaultimeError::Integrity("unreadable".into()));
            let stepped = step(Some(&writer(key)), &own, |_, _| unreadable(), |_| false);
            assert_eq!(stepped.unwrap_err().kind(), "integrity");
        }
    }

    #[test]
    fn taken_over_pc_stays_moved() {
        // A PC taken over that went on backing up is never taken back by itself.
        assert_eq!(step_for(Some("bb22"), false, false, &["bb22"]), Step::Moved);
    }

    #[test]
    fn messages_name_every_checked_part() {
        assert_eq!(
            backup_message("acc", "desk", (3, "b3"), (5, "h5"), "sum"),
            "vaultime backup v1\nacc\ndesk\n3:b3\n5:h5\nsum"
        );
        assert_eq!(
            handover_message("acc", "desk", (3, "b3"), "new"),
            "vaultime handover v1\nacc\ndesk\n3:b3\nnew"
        );
    }
}
