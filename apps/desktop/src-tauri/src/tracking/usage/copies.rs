// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copies of one play a phone read twice under two ids: the sessions of one
//! app on one phone, under one device id or the ids of two installs on it,
//! that lie at one place on the phone's own timeline, which no set of its
//! clock moves, see `import::TIMELINE_FIELD`. A phone writes such a copy
//! once it can no longer go on with a session it held open, as after a
//! restore brought that session back or on an install that came after the
//! one that held it, and another device may keep a longer copy of the held
//! one than the phone. Each moment of the play counts in one copy only.
//! Parts of one play, which a read ends where the phone's clock changed,
//! follow one another on the timeline, also where a set back made what the
//! clock showed overlap, and so do separate plays a set made show at one
//! time, so neither are copies. A session whose place is unknown compares
//! by what the clocks showed.

use std::collections::{BTreeSet, HashSet};

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, params};

use super::clock::PhoneClock;
pub(crate) use super::clock::Place;
use super::import::{PHONE_ID_FIELD, READ_CLOCK_FIELD, TIMELINE_FIELD, USAGE_SOURCE};
use crate::constants::USAGE_TIMELINE_SLACK_MS;
use crate::db::repo::sessions::stored_session;
use crate::error::Result;
use crate::integrity::{self, STATUS_MANUAL, ledger};
use crate::playtime::slices::wall_ms;

/// One copy of a phone's play, as far as which copy counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlayCopy {
    pub(crate) id: String,
    /// The device that read it.
    pub(crate) device_id: String,
    /// When it began by what the clock showed, in milliseconds since 1970.
    pub(crate) start_ms: i64,
    /// Up to where it was read, see `read_end_column`.
    pub(crate) end_ms: i64,
    pub(crate) open: bool,
    /// Where it began on its phone's timeline, None where that is unknown.
    pub(crate) place: Option<Place>,
}

/// Where a copy lies as another sees it, see `PlayCopy::sees`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// In an earlier start of the phone.
    Before,
    /// From and to, by what the clock of the one that sees it showed.
    At(i64, i64),
    /// In a later start of the phone.
    After,
}

impl PlayCopy {
    pub(crate) fn length_ms(&self) -> i64 {
        self.end_ms.saturating_sub(self.start_ms).max(0)
    }

    /// Where `other` lies as it sees it: on the phone's timeline where both
    /// know their places, by what its own clock showed, as a read session
    /// lies in one clock, else by what each clock showed.
    fn sees(&self, other: &Self) -> Seen {
        match (self.place, other.place) {
            (Some(own), Some(theirs)) if theirs.boot < own.boot => Seen::Before,
            (Some(own), Some(theirs)) if theirs.boot > own.boot => Seen::After,
            (Some(own), Some(theirs)) => {
                let from = self
                    .start_ms
                    .saturating_add(theirs.since_boot_ms.saturating_sub(own.since_boot_ms));
                Seen::At(from, from.saturating_add(other.length_ms()))
            }
            _ => Seen::At(other.start_ms, other.end_ms),
        }
    }

    /// How far it and `other` may overlap and still be other play:
    /// `USAGE_TIMELINE_SLACK_MS`, or half the shorter of the two where that
    /// is less, so a short play read twice is a copy all the same.
    fn slack(&self, other: &Self) -> i64 {
        USAGE_TIMELINE_SLACK_MS.min(self.length_ms().min(other.length_ms()) / 2)
    }

    /// Whether it and `other` are copies of one play: they overlap by more
    /// than their slack, see `slack`.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        let Seen::At(from, to) = self.sees(other) else {
            return false;
        };
        let overlap = to.min(self.end_ms).saturating_sub(from.max(self.start_ms));
        self.id != other.id && overlap > self.slack(other)
    }

    /// Whether the copies of it among `others` cover it whole, but for less
    /// than its slack, see `slack`, so copies a few seconds apart cover one
    /// another, and so do the parts of one play the copy that holds it
    /// whole. One without length is never covered.
    pub(crate) fn covered_by<'a>(&self, others: impl IntoIterator<Item = &'a Self>) -> bool {
        let mut stretches: Vec<(i64, i64)> = others
            .into_iter()
            .filter(|other| self.overlaps(other))
            .filter_map(|other| match self.sees(other) {
                Seen::At(from, to) => Some((from.max(self.start_ms), to.min(self.end_ms))),
                Seen::Before | Seen::After => None,
            })
            .collect();
        stretches.sort_unstable();
        let (mut covered, mut reached) = (0_i64, self.start_ms);
        for (from, to) in stretches {
            let from = from.max(reached);
            if to > from {
                covered += to - from;
                reached = to;
            }
        }
        let length = self.length_ms();
        covered > 0 && length - covered <= USAGE_TIMELINE_SLACK_MS.min(length / 2)
    }

    /// Whether it, a sound copy here, keeps out `other`, a copy that comes
    /// in, where it covers it, see `covered_by`. An ended copy keeps out any
    /// copy, also a longer one, as an ended copy never yields, see
    /// `counts_until`, so both would count. An open copy yields, as it
    /// counts only up to where an ended copy or an open one that reaches
    /// further takes over, so it keeps out only an open copy no longer than
    /// itself, which a merge ranks no higher, and one that ranks higher
    /// comes in and takes over.
    pub(crate) fn keeps_out(&self, other: &Self) -> bool {
        !self.open || other.open && self.length_ms() >= other.length_ms()
    }

    /// Whether `other` begins at or after it, but for their slack, see
    /// `slack`: a later start of the phone, or a later place in its start.
    pub(crate) fn followed_by(&self, other: &Self) -> bool {
        match self.sees(other) {
            Seen::Before => false,
            Seen::After => true,
            Seen::At(from, _) => from.saturating_add(self.slack(other)) >= self.start_ms,
        }
    }
}

/// The columns of a read session's start `started` that tell where it lies
/// on its phone's timeline, see `place_of`: the pinned place as JSON, "null"
/// where the read could not tell and none where the start names none, and
/// the clock of the read.
pub(crate) fn place_columns() -> String {
    format!(
        "CASE WHEN json_type(started.payload_json, '$.{TIMELINE_FIELD}') = 'object'
                  THEN json_extract(started.payload_json, '$.{TIMELINE_FIELD}')
              WHEN json_type(started.payload_json, '$.{TIMELINE_FIELD}') IS NOT NULL
                  THEN 'null' END,
         json_extract(started.payload_json, '$.{READ_CLOCK_FIELD}')"
    )
}

/// Where a read session that began at `start_ms` by what the clock showed
/// lies on its phone's timeline, from the columns of `place_columns`: the
/// place its start pins, None where that says the read could not tell. A
/// session written before reads pinned it keeps the times Android listed
/// in `read_clock`, the clock of its read, so its place is its start less
/// when the phone started by that clock, in that start. That holds for play
/// in the start the read ran in, and play of an earlier start lies before
/// that start began, which leaves its place unknown.
pub(crate) fn place_of(
    pinned: Option<&str>,
    read_clock: Option<&str>,
    start_ms: i64,
) -> Option<Place> {
    if let Some(pinned) = pinned {
        return serde_json::from_str::<Option<Place>>(pinned).ok().flatten();
    }
    let clock: PhoneClock = serde_json::from_str(read_clock?).ok()?;
    let since_boot_ms = start_ms.checked_sub(clock.started_ms)?;
    (since_boot_ms >= 0).then_some(Place {
        boot: clock.boot,
        since_boot_ms,
    })
}

/// The column of a read session's end as it was read: its first end, or
/// its newest event while it is open, as `import::covered` measures it, so a
/// correction that shortened it since changes nothing of it as a copy. One
/// that ended without an end, which no read writes, ends at its row's end.
pub(crate) fn read_end_column() -> &'static str {
    "COALESCE(
        (SELECT ended.event_time_wall FROM session_events AS ended
          WHERE ended.session_id = sessions.id AND ended.event_type = 'ended'
          ORDER BY ended.sequence LIMIT 1),
        CASE WHEN sessions.ended_at_wall IS NULL THEN
            (SELECT last.event_time_wall FROM session_events AS last
              WHERE last.session_id = sessions.id ORDER BY last.sequence DESC LIMIT 1)
        END,
        sessions.ended_at_wall, sessions.started_at_wall)"
}

/// Whether the session `id` here passes its check, as only then may it
/// keep out, cut or end another copy of its play.
pub(crate) fn sound(conn: &Connection, id: &str) -> Result<bool> {
    let session = stored_session(conn, id)?;
    Ok(integrity::validate_session_history(conn, &session)?.is_none())
}

/// A time in the format of session rows.
fn wall(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).map(integrity::format_timestamp)
}

/// Up to when the open copy `this` counts beside `others`, the other copies
/// of its play, as `this` sees them, see `PlayCopy::sees`: up to where a
/// later one starts inside it, as the phone wrote that one once it could no
/// longer go on with this one, and from where an ended one starts, which
/// its phone read whole. Of two open copies that start together, but for
/// their slack, the one that reaches further counts. None when it counts
/// whole, as an ended copy always does.
pub(crate) fn counts_until(this: &PlayCopy, others: &[PlayCopy]) -> Option<String> {
    if !this.open {
        return None;
    }
    others
        .iter()
        .filter(|other| this.overlaps(other))
        .filter_map(|other| {
            let Seen::At(from, to) = this.sees(other) else {
                return None;
            };
            let slack = this.slack(other);
            if !other.open {
                Some(this.start_ms.max(from))
            } else if from > this.start_ms.saturating_add(slack) {
                Some(from)
            } else {
                let together = from >= this.start_ms.saturating_sub(slack);
                let further = (to, &other.id) > (this.end_ms, &this.id);
                (together && further).then_some(this.start_ms)
            }
        })
        .min()
        .and_then(wall)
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
/// read of, None for one no phone read or whose times do not read.
pub(crate) fn copy_of(conn: &Connection, session_id: &str) -> Result<Option<(PlayCopy, ReadOf)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.started_at_wall, {},
                sessions.ended_at_wall IS NULL,
                COALESCE(json_extract(started.payload_json, '$.package'), ''),
                sessions.device_id,
                json_extract(started.payload_json, '$.{PHONE_ID_FIELD}'),
                {}
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.id = ?1 AND json_extract(started.payload_json, '$.source') = ?2",
        read_end_column(),
        place_columns()
    ))?;
    let row = stmt
        .query_row(params![session_id, USAGE_SOURCE], |row| {
            Ok((
                [row.get::<_, String>(0)?, row.get(1)?],
                row.get::<_, bool>(2)?,
                ReadOf {
                    package: row.get(3)?,
                    device_id: row.get(4)?,
                    phone_id: row.get(5)?,
                },
                [row.get::<_, Option<String>>(6)?, row.get(7)?],
            ))
        })
        .optional()?;
    Ok(
        row.and_then(|([start, end], open, of, [pinned, read_clock])| {
            let (start_ms, end_ms) = (wall_ms(&start)?, wall_ms(&end)?);
            let copy = PlayCopy {
                id: session_id.to_owned(),
                device_id: of.device_id.clone(),
                start_ms,
                end_ms,
                open,
                place: place_of(pinned.as_deref(), read_clock.as_deref(), start_ms),
            };
            Some((copy, of))
        }),
    )
}

/// The sessions here that a phone's usage read wrote of what `of` names,
/// on that device or another install on the same phone, but `except` and
/// those the player added by hand.
pub(crate) fn copies_in(conn: &Connection, of: &ReadOf, except: &str) -> Result<Vec<PlayCopy>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id, sessions.started_at_wall, {},
                sessions.ended_at_wall IS NULL, sessions.device_id,
                {}
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE json_extract(started.payload_json, '$.source') = ?1
            AND json_extract(started.payload_json, '$.package') = ?2
            AND (sessions.device_id = ?3
                 OR json_extract(started.payload_json, '$.{PHONE_ID_FIELD}') = ?4)
            AND sessions.id != ?5 AND sessions.integrity_status != ?6",
        read_end_column(),
        place_columns()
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
            Ok((
                [row.get::<_, String>(0)?, row.get(1)?, row.get(2)?],
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
                [row.get::<_, Option<String>>(5)?, row.get(6)?],
            ))
        },
    )?;
    let mut copies = Vec::new();
    for row in rows {
        let ([id, start, end], open, device_id, [pinned, read_clock]) = row?;
        let (Some(start_ms), Some(end_ms)) = (wall_ms(&start), wall_ms(&end)) else {
            continue;
        };
        copies.push(PlayCopy {
            id,
            device_id,
            start_ms,
            end_ms,
            open,
            place: place_of(pinned.as_deref(), read_clock.as_deref(), start_ms),
        });
    }
    Ok(copies)
}

/// How an open session a phone's usage read wrote stands beside the other
/// copies of its play here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Beside {
    /// Up to when it counts, see `counts_until`, None when whole.
    pub(crate) counts_until: Option<String>,
    /// Whether a later session of its app on its phone began at or after
    /// its start, see `PlayCopy::followed_by`, a later copy of its play or
    /// later play of the game. Its phone writes one only once it ended this
    /// one or could no longer go on with it, so nothing adds to it any more.
    pub(crate) later_copy: bool,
}

/// How the open session `session_id` stands beside the other copies of its
/// play, None for one that ended or that no phone read. Only those that
/// pass their check count, so one changed outside Vaultime never cuts or
/// ends a sound one.
pub(crate) fn beside_copies(conn: &Connection, session_id: &str) -> Result<Option<Beside>> {
    let Some((this, of)) = copy_of(conn, session_id)? else {
        return Ok(None);
    };
    if !this.open {
        return Ok(None);
    }
    let mut overlapping = Vec::new();
    let mut later_copy = false;
    for other in copies_in(conn, &of, session_id)? {
        let overlaps = this.overlaps(&other);
        let follows = !later_copy && this.followed_by(&other);
        if (overlaps || follows) && sound(conn, &other.id)? {
            later_copy |= follows;
            if overlaps {
                overlapping.push(other);
            }
        }
    }
    Ok(Some(Beside {
        counts_until: counts_until(&this, &overlapping),
        later_copy,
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

    const MINUTE: i64 = 60_000;
    /// 20:00 by the clock the copies below showed.
    const EVENING: i64 = 1_796_068_800_000;
    /// How long after the phone's start 20:00 came, by that clock.
    const EVENING_SINCE: i64 = 5 * 60 * MINUTE;

    /// A copy from `start` to `end` minutes past 20:00, placed on the
    /// timeline as the clock showed it.
    fn copy(id: &str, start: i64, end: i64, open: bool) -> PlayCopy {
        PlayCopy {
            id: id.into(),
            device_id: "phone".into(),
            start_ms: EVENING + start * MINUTE,
            end_ms: EVENING + end * MINUTE,
            open,
            place: Some(Place {
                boot: 4,
                since_boot_ms: EVENING_SINCE + start * MINUTE,
            }),
        }
    }

    /// The same copy shown `by` minutes later than it ran, as after a set
    /// of the clock, at its place on the timeline.
    fn shown_later(copy: PlayCopy, by: i64) -> PlayCopy {
        PlayCopy {
            start_ms: copy.start_ms + by * MINUTE,
            end_ms: copy.end_ms + by * MINUTE,
            ..copy
        }
    }

    fn unplaced(copy: PlayCopy) -> PlayCopy {
        PlayCopy {
            place: None,
            ..copy
        }
    }

    fn at(minute: i64) -> Option<String> {
        wall(EVENING + minute * MINUTE)
    }

    #[test]
    fn parts_of_one_play_no_copies() {
        // Played from 20:00 to 20:50 with the clock set back five minutes at
        // 20:30 and again at 20:45, so the parts show overlapping.
        let first = copy("a", 0, 30, false);
        let second = shown_later(copy("b", 30, 45, false), -5);
        let third = shown_later(copy("c", 45, 50, true), -10);
        for (one, other) in [(&first, &second), (&second, &third), (&first, &third)] {
            assert!(!one.overlaps(other) && !other.overlaps(one));
        }
        assert_eq!(counts_until(&third, &[first.clone(), second.clone()]), None);
        assert!(!second.covered_by([&first]));
        // A later part follows the open one, an earlier one does not.
        assert!(second.followed_by(&third) && !third.followed_by(&second));

        // A copy read again by another install lies at its place, whatever
        // its clock showed, and the parts cover it together.
        let again = PlayCopy {
            id: "d".into(),
            device_id: "other install".into(),
            ..shown_later(copy("d", 0, 50, false), 20)
        };
        assert!(first.overlaps(&again) && again.overlaps(&third));
        assert!(again.covered_by([&first, &second, &third]));
        assert!(!again.covered_by([&first, &second]));
        assert!(first.covered_by([&again]));
        // A copy at its start follows it too, as its phone wrote that one
        // once it could no longer go on with it.
        assert!(first.followed_by(&again) && again.followed_by(&first));
    }

    #[test]
    fn drifted_parts_no_copies() {
        // Parts of one play that touch, the second placed four seconds into
        // the first, as two reads by clocks a few seconds apart may.
        let drifted = |copy: PlayCopy| PlayCopy {
            start_ms: copy.start_ms - 4_000,
            end_ms: copy.end_ms - 4_000,
            place: copy.place.map(|place| Place {
                since_boot_ms: place.since_boot_ms - 4_000,
                ..place
            }),
            ..copy
        };
        let first = copy("a", 0, 30, false);
        let second = drifted(copy("b", 30, 50, true));
        for (one, other) in [(&first, &second), (&second, &first)] {
            assert!(!one.overlaps(other) && !one.covered_by([other]));
        }
        assert!(first.followed_by(&second));
        assert_eq!(counts_until(&second, std::slice::from_ref(&first)), None);
        // Also by what the clocks showed.
        let (first, second) = (unplaced(first), unplaced(second));
        assert!(!first.overlaps(&second) && !second.covered_by([&first]));
    }

    #[test]
    fn rank_decides_what_keeps_out() {
        let open = copy("a", 0, 35, true);
        let ended = copy("b", 0, 35, false);
        // An ended copy keeps out every copy, also a longer one, as it never
        // yields.
        assert!(ended.keeps_out(&open) && ended.keeps_out(&copy("c", 0, 50, false)));
        // An open one only an open one no longer than itself.
        assert!(!open.keeps_out(&ended) && !open.keeps_out(&copy("d", 0, 34, false)));
        assert!(!open.keeps_out(&copy("e", 0, 36, true)));
        assert!(open.keeps_out(&copy("f", 1, 35, true)));
    }

    #[test]
    fn skip_part_no_copy_of_next_day() {
        // A part shown a day on lies early on the timeline, so play of the
        // next day at the hours it showed is other play.
        let skipped = shown_later(copy("a", 5, 10, false), 24 * 60);
        let next_day = copy("b", 24 * 60 + 5, 24 * 60 + 10, false);
        assert!(!skipped.overlaps(&next_day));
        assert!(!next_day.covered_by([&skipped]));
        // Unknown places compare by what the clocks showed.
        assert!(unplaced(skipped.clone()).overlaps(&next_day));
        // Another start of the phone never meets it.
        let restarted = PlayCopy {
            place: Some(Place {
                boot: 5,
                since_boot_ms: EVENING_SINCE + 5 * MINUTE,
            }),
            ..skipped.clone()
        };
        assert!(!restarted.overlaps(&copy("c", 5, 10, false)));
        assert!(copy("c", 5, 10, true).followed_by(&restarted));
    }

    #[test]
    fn short_copy_by_half_its_length() {
        // A play of 30 seconds read twice, the copies 10 seconds apart.
        let short = |id: &str, from_ms: i64| PlayCopy {
            id: id.into(),
            device_id: "phone".into(),
            start_ms: EVENING + from_ms,
            end_ms: EVENING + from_ms + 30_000,
            open: false,
            place: Some(Place {
                boot: 4,
                since_boot_ms: EVENING_SINCE + from_ms,
            }),
        };
        let (one, other) = (short("a", 0), short("b", 10_000));
        assert!(one.overlaps(&other) && one.covered_by([&other]));
        // Placed 17 seconds apart, more than half its length, it is other
        // play.
        let apart = short("c", 17_000);
        assert!(!one.overlaps(&apart) && !one.covered_by([&apart]));
        // Two plays a minute or more apart never overlap, however long.
        assert!(!copy("d", 0, 30, false).overlaps(&copy("e", 31, 60, false)));
        // A copy a minute off still covers one that lasts an hour.
        let long = copy("f", 0, 60, false);
        let off = shown_later(copy("g", 1, 61, false), -1);
        assert!(long.covered_by([&off]));
        assert!(!long.covered_by([&copy("h", 2, 60, false)]));
    }

    #[test]
    fn open_copy_cut_at_later_start() {
        let held = copy("a", 0, 50, true);
        let later = copy("b", 38, 59, false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&later)), at(38));
        assert_eq!(counts_until(&later, std::slice::from_ref(&held)), None);
        // An open later copy cuts it the same way, and counts whole itself.
        let open_later = PlayCopy {
            open: true,
            ..later.clone()
        };
        assert_eq!(
            counts_until(&held, std::slice::from_ref(&open_later)),
            at(38)
        );
        assert_eq!(counts_until(&open_later, std::slice::from_ref(&held)), None);
        // One that only meets it at its end cuts nothing.
        let after = copy("c", 50, 59, false);
        assert_eq!(counts_until(&held, &[after]), None);
        // Where the later copy shows another time, the cut lies where it
        // starts on the timeline, by the held copy's clock.
        for later in [later, open_later] {
            let moved = shown_later(later, 3 * 60);
            assert_eq!(counts_until(&held, std::slice::from_ref(&moved)), at(38));
        }
    }

    #[test]
    fn open_copy_yields_to_ended_copy() {
        let held = copy("a", 0, 35, true);
        let whole = copy("b", 0, 50, false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&whole)), at(0));
        assert_eq!(counts_until(&whole, std::slice::from_ref(&held)), None);
        // From where a later ended one starts, as it holds the rest.
        let rest = copy("c", 20, 50, false);
        assert_eq!(counts_until(&held, std::slice::from_ref(&rest)), at(20));
        assert!(held.covered_by([&whole]));
        assert!(!held.covered_by([&rest]));
        assert!(!whole.covered_by([&held]));
    }

    #[test]
    fn further_open_copy_counts() {
        let short = copy("a", 0, 35, true);
        let long = copy("b", 0, 50, true);
        assert_eq!(counts_until(&short, std::slice::from_ref(&long)), at(0));
        assert_eq!(counts_until(&long, std::slice::from_ref(&short)), None);
        // A start a few seconds apart, as reads place one play, is the same.
        let late = PlayCopy {
            start_ms: long.start_ms + 3_000,
            place: long.place.map(|place| Place {
                since_boot_ms: place.since_boot_ms + 3_000,
                ..place
            }),
            ..long.clone()
        };
        assert_eq!(counts_until(&late, std::slice::from_ref(&short)), None);
        assert_eq!(counts_until(&short, std::slice::from_ref(&late)), at(0));
        // The same reach leaves it to the ids, the same way everywhere.
        let twin = copy("c", 0, 50, true);
        let long_counts = counts_until(&long, std::slice::from_ref(&twin)).is_none();
        let twin_counts = counts_until(&twin, std::slice::from_ref(&long)).is_none();
        assert_ne!(long_counts, twin_counts);
    }

    #[test]
    fn place_pinned_or_derived() {
        let pinned = r#"{"boot":4,"since_boot_ms":60000}"#;
        let place = Place {
            boot: 4,
            since_boot_ms: 60_000,
        };
        assert_eq!(place_of(Some(pinned), None, 0), Some(place));
        assert_eq!(
            place_of(Some("null"), Some(r#"{"boot":4,"started_ms":0}"#), 0),
            None
        );
        assert_eq!(place_of(Some("not a place"), None, 0), None);
        // A session from before the field, at the times its read listed.
        let read_clock = r#"{"boot":4,"started_ms":1000}"#;
        assert_eq!(place_of(None, Some(read_clock), 61_000), Some(place));
        assert_eq!(place_of(None, Some(read_clock), 999), None, "earlier start");
        assert_eq!(place_of(None, None, 61_000), None);
    }
}
