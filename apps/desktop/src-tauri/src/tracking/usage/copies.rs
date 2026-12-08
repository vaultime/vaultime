// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copies of one play a phone read twice under two ids: the sessions of one
//! app on one phone, under one device id or the ids of two installs on it,
//! that overlap. A phone writes such a copy once it can no longer go on with
//! a session it held open, as after a restore brought that session back or
//! on an install that came after the one that held it, and another device
//! may keep a longer copy of the held one than the phone. Each moment of the
//! play counts in one copy only.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::import::{PHONE_ID_FIELD, USAGE_SOURCE};
use crate::db::repo::sessions::stored_session;
use crate::error::Result;
use crate::integrity::{self, STATUS_MANUAL, ledger};

/// One copy of a phone's play, as far as which copy counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlayCopy {
    pub(crate) id: String,
    pub(crate) start: String,
    /// Its end, or its newest event while it is open.
    pub(crate) end: String,
    pub(crate) open: bool,
}

impl PlayCopy {
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.id != other.id && other.start < self.end && self.start < other.end
    }
}

/// Up to when the open copy `this` counts beside `others`, the other copies
/// of its play: up to where a later one starts inside it, as the phone wrote
/// that one once it could no longer go on with this one, and from where an
/// ended one starts, which its phone read whole. Of two open copies with the
/// same start the one that reaches further counts. None when it counts
/// whole, as an ended copy always does.
pub(crate) fn counts_until(this: &PlayCopy, others: &[PlayCopy]) -> Option<String> {
    if !this.open {
        return None;
    }
    others
        .iter()
        .filter(|other| this.overlaps(other))
        .filter_map(|other| {
            if !other.open {
                Some(this.start.clone().max(other.start.clone()))
            } else if other.start > this.start {
                Some(other.start.clone())
            } else {
                let further = (&other.end, &other.id) > (&this.end, &this.id);
                (other.start == this.start && further).then(|| this.start.clone())
            }
        })
        .min()
}

/// Whether `this` adds nothing beside `other`, another copy of its play:
/// both ended, as a phone that read its days again writes, or `this` open
/// and counting none of its time beside `other`, see `counts_until`.
pub(crate) fn counts_nothing_beside(this: &PlayCopy, other: &PlayCopy) -> bool {
    if !this.overlaps(other) {
        return false;
    }
    if !this.open {
        return !other.open;
    }
    counts_until(this, std::slice::from_ref(other)).is_some_and(|until| until <= this.start)
}

/// What tells the copies of one play apart from other play: the app, the
/// device that read it and the phone its start names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadOf {
    pub(crate) package: String,
    pub(crate) device_id: String,
    pub(crate) phone_id: Option<String>,
}

/// The session `session_id` as a copy of a phone's play, with what it was
/// read of, None for one no phone read.
pub(crate) fn copy_of(conn: &Connection, session_id: &str) -> Result<Option<(PlayCopy, ReadOf)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.started_at_wall,
                COALESCE(sessions.ended_at_wall,
                    (SELECT last.event_time_wall FROM session_events AS last
                      WHERE last.session_id = sessions.id ORDER BY last.sequence DESC LIMIT 1),
                    sessions.started_at_wall),
                sessions.ended_at_wall IS NULL,
                COALESCE(json_extract(started.payload_json, '$.package'), ''),
                sessions.device_id,
                json_extract(started.payload_json, '$.{PHONE_ID_FIELD}')
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.id = ?1 AND json_extract(started.payload_json, '$.source') = ?2"
    ))?;
    Ok(stmt
        .query_row(params![session_id, USAGE_SOURCE], |row| {
            Ok((
                PlayCopy {
                    id: session_id.to_owned(),
                    start: row.get(0)?,
                    end: row.get(1)?,
                    open: row.get(2)?,
                },
                ReadOf {
                    package: row.get(3)?,
                    device_id: row.get(4)?,
                    phone_id: row.get(5)?,
                },
            ))
        })
        .optional()?)
}

/// The sessions here that a phone's usage read wrote of what `of` names,
/// on that device or another install on the same phone, but `except` and
/// those the player added by hand.
pub(crate) fn copies_in(conn: &Connection, of: &ReadOf, except: &str) -> Result<Vec<PlayCopy>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id, sessions.started_at_wall,
                COALESCE(sessions.ended_at_wall,
                    (SELECT last.event_time_wall FROM session_events AS last
                      WHERE last.session_id = sessions.id ORDER BY last.sequence DESC LIMIT 1),
                    sessions.started_at_wall),
                sessions.ended_at_wall IS NULL
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE json_extract(started.payload_json, '$.source') = ?1
            AND json_extract(started.payload_json, '$.package') = ?2
            AND (sessions.device_id = ?3
                 OR json_extract(started.payload_json, '$.{PHONE_ID_FIELD}') = ?4)
            AND sessions.id != ?5 AND sessions.integrity_status != ?6"
    ))?;
    let rows = stmt.query_map(
        params![
            USAGE_SOURCE,
            of.package,
            of.device_id,
            of.phone_id,
            except,
            STATUS_MANUAL
        ],
        |row| {
            Ok(PlayCopy {
                id: row.get(0)?,
                start: row.get(1)?,
                end: row.get(2)?,
                open: row.get(3)?,
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// How an open session a phone's usage read wrote stands beside the other
/// copies of its play here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Beside {
    /// Up to when it counts, see `counts_until`, None when whole.
    pub(crate) counts_until: Option<String>,
    /// Whether a later session of its app on its phone began at or after
    /// its start, a later copy of its play or later play of the game. Its
    /// phone writes one only once it ended this one or could no longer go
    /// on with it, so nothing adds to it any more.
    pub(crate) later_copy: bool,
}

/// How the open session `session_id` stands beside the other copies of its
/// play, None for one that ended or that no phone read.
pub(crate) fn beside_copies(conn: &Connection, session_id: &str) -> Result<Option<Beside>> {
    let Some((this, of)) = copy_of(conn, session_id)? else {
        return Ok(None);
    };
    if !this.open {
        return Ok(None);
    }
    let others = copies_in(conn, &of, session_id)?;
    Ok(Some(Beside {
        counts_until: counts_until(&this, &others),
        later_copy: others.iter().any(|other| other.start >= this.start),
    }))
}

/// Where the open session `session_id` ends as it counts, when nothing
/// runs it: where a later copy of its play starts inside it, see
/// `counts_until`, else at its newest event. None without events.
pub(crate) fn counted_end(conn: &Connection, session_id: &str) -> Result<Option<String>> {
    if let Some(until) = beside_copies(conn, session_id)?.and_then(|beside| beside.counts_until) {
        return Ok(Some(until));
    }
    Ok(conn
        .prepare_cached(
            "SELECT event_time_wall FROM session_events
                 WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
        )?
        .query_row([session_id], |row| row.get(0))
        .optional()?)
}

/// The open sessions a phone's usage read wrote on `device` that its phone
/// never adds to again, which end at their newest event: those a later
/// copy of their play or later play of the game follows, and on this phone
/// those a restore brought back, see `ledger::pinned_before_a_handover`.
pub(crate) fn left_open_on(conn: &Connection, device: &str) -> Result<HashSet<String>> {
    let this_phone = ledger::this_device().is_ok_and(|this| this == device);
    let mut stmt = conn.prepare_cached(
        "SELECT sessions.id FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND json_extract(started.payload_json, '$.source') = ?2",
    )?;
    let open = stmt
        .query_map(params![device, USAGE_SOURCE], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut left = HashSet::new();
    for id in open {
        let followed = beside_copies(conn, &id)?
            .is_some_and(|beside| beside.later_copy || beside.counts_until.is_some());
        if followed || this_phone && ledger::pinned_before_a_handover(conn, &id)? {
            left.insert(id);
        }
    }
    Ok(left)
}

/// The open sessions a phone's usage read wrote on `device` that a restore
/// brought back there, as that device's own ledger in `conn` shows with its
/// keys `keys`: those that pass their check with those keys, so one of
/// them pinned or took in each, and of which every key that pinned one
/// handed over since, see `ledger::pinned_before_a_handover_by`. The phone
/// never ends or adds to them, so another device that merged its backup
/// shows them as left open.
pub(crate) fn left_by_a_restore(
    conn: &Connection,
    device: &str,
    keys: &HashSet<String>,
) -> Result<BTreeSet<String>> {
    if keys.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT sessions.id FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND json_extract(started.payload_json, '$.source') = ?2",
    )?;
    let open = stmt
        .query_map(params![device, USAGE_SOURCE], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut left = BTreeSet::new();
    for id in open {
        let session = stored_session(conn, &id)?;
        let checked = integrity::validate_session_history_from(
            conn,
            &session,
            ledger::Viewpoint::Keys(keys),
        )?;
        if checked.is_none() && ledger::pinned_before_a_handover_by(conn, keys, &id)? {
            left.insert(id);
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(id: &str, start: &str, end: &str, open: bool) -> PlayCopy {
        PlayCopy {
            id: id.into(),
            start: format!("2026-11-30T20:{start}:00.000Z"),
            end: format!("2026-11-30T20:{end}:00.000Z"),
            open,
        }
    }

    fn at(minute: &str) -> Option<String> {
        Some(format!("2026-11-30T20:{minute}:00.000Z"))
    }

    #[test]
    fn open_copy_cut_at_later_start() {
        let held = copy("a", "00", "50", true);
        let later = copy("b", "38", "59", false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&later)), at("38"));
        assert_eq!(counts_until(&later, std::slice::from_ref(&held)), None);
        // An open later copy cuts it the same way, and counts whole itself.
        let open_later = PlayCopy {
            open: true,
            ..later.clone()
        };
        assert_eq!(
            counts_until(&held, std::slice::from_ref(&open_later)),
            at("38")
        );
        assert_eq!(counts_until(&open_later, std::slice::from_ref(&held)), None);
        // One that only meets it at its end cuts nothing.
        let after = copy("c", "50", "59", false);
        assert_eq!(counts_until(&held, &[after]), None);
    }

    #[test]
    fn open_copy_yields_to_ended_copy() {
        let held = copy("a", "00", "35", true);
        let whole = copy("b", "00", "50", false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&whole)), at("00"));
        assert_eq!(counts_until(&whole, std::slice::from_ref(&held)), None);
        // From where a later ended one starts, as it holds the rest.
        let rest = copy("c", "20", "50", false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&rest)), at("20"));
        assert!(counts_nothing_beside(&held, &whole));
        assert!(!counts_nothing_beside(&held, &rest));
        assert!(!counts_nothing_beside(&whole, &held));
        // Two ended copies are the same play read twice.
        assert!(counts_nothing_beside(&rest, &whole));
        assert!(counts_nothing_beside(&whole, &rest));
    }

    #[test]
    fn further_open_copy_counts() {
        let short = copy("a", "00", "35", true);
        let long = copy("b", "00", "50", true);
        assert_eq!(counts_until(&short, std::slice::from_ref(&long)), at("00"));
        assert_eq!(counts_until(&long, std::slice::from_ref(&short)), None);
        // The same reach leaves it to the ids, the same way everywhere.
        let twin = copy("c", "00", "50", true);
        let long_counts = counts_until(&long, std::slice::from_ref(&twin)).is_none();
        let twin_counts = counts_until(&twin, std::slice::from_ref(&long)).is_none();
        assert_ne!(long_counts, twin_counts);
        assert_eq!(counts_nothing_beside(&long, &twin), twin_counts);
        assert!(counts_nothing_beside(&short, &long));
        assert!(!counts_nothing_beside(&long, &short));
    }
}
