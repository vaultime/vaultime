// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copies of one play a phone read twice under two ids: the sessions of one
//! app on one phone, under one device id or the ids of two installs on it,
//! that lie at one place on the phone's own timeline, which no set of its
//! clock moves, see `import::TIMELINE_FIELD`. A phone writes such a copy
//! once it can no longer go on with a session it held open, as after a
//! restore brought that session back or on an install that came after the
//! one that held it, and another device may keep a longer copy of the held
//! one than the phone. Each moment of the play counts in one copy only: in
//! the one that ranks highest of those that hold it, see `Rank` and `cut`.
//! Two such sessions are copies where they overlap on the timeline by more
//! than `USAGE_TIMELINE_SLACK_MS`, or by half the shorter one where that is
//! less, see `PlayCopy`.
//! Parts of one play, which a read ends where the phone's clock changed,
//! follow one another on the timeline, also where a set back made what the
//! clock showed overlap, and so do separate plays a set made show at one
//! time, so neither are copies. A session whose place is unknown compares
//! by what the clocks showed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::clock::PhoneClock;
pub(crate) use super::clock::Place;
use super::import::{CORRECTS_FIELD, PHONE_ID_FIELD, READ_CLOCK_FIELD, READ_START, TIMELINE_FIELD};
use crate::constants::USAGE_TIMELINE_SLACK_MS;
use crate::db::connection::Database;
use crate::db::repo::sessions::stored_session;
use crate::error::Result;
use crate::hex;
use crate::integrity::{self, ledger};
use crate::playtime::slices::{join_stretches, wall_ms};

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

/// The column of a read session's end as it was read, from its events: its
/// first end, or else its newest event but a correction, as an open one
/// holds, which `import::covered` measures alike, so neither a correction
/// that shortened it since nor a change of its row moves it as a copy.
pub(crate) fn read_end_column() -> &'static str {
    "COALESCE(
        (SELECT ended.event_time_wall FROM session_events AS ended
          WHERE ended.session_id = sessions.id AND ended.event_type = 'ended'
          ORDER BY ended.sequence LIMIT 1),
        (SELECT last.event_time_wall FROM session_events AS last
          WHERE last.session_id = sessions.id AND last.event_type != 'corrected'
          ORDER BY last.sequence DESC LIMIT 1))"
}

/// Whether the session `id` here passes its check, as only then may it
/// keep out, cut or end another copy of its play.
pub(crate) fn sound(conn: &Connection, id: &str) -> Result<bool> {
    Ok(standing(conn, id)? == Standing::Sound)
}

/// How a copy of phone play stands with the check here, the lowest first,
/// see `Rank`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Standing {
    /// It fails its check, and its events disagree with its row or each
    /// other, or a pin of this device's keys or of those it trusts for the
    /// device that recorded it disagrees with them, see
    /// `integrity::only_unvouched`.
    Failing,
    /// It fails its check only as no key that counts here vouched for it,
    /// as for play of a key the player did not confirm yet.
    Unvouched,
    /// It passes its check.
    Sound,
}

impl Standing {
    /// How it reads in the fingerprint of the trust that decides the choice
    /// of copies, see `trust_fingerprint`.
    fn mark(self) -> u8 {
        match self {
            Self::Failing => b'f',
            Self::Unvouched => b'u',
            Self::Sound => b's',
        }
    }
}

/// How the session `id` here stands with its check, see `Standing`.
pub(crate) fn standing(conn: &Connection, id: &str) -> Result<Standing> {
    let session = stored_session(conn, id)?;
    Ok(
        if integrity::validate_session_history(conn, &session)?.is_none() {
            Standing::Sound
        } else if integrity::only_unvouched(conn, &session)? {
            Standing::Unvouched
        } else {
            Standing::Failing
        },
    )
}

/// Whether the player corrected the session `id`.
fn corrected(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM session_events
                 WHERE session_id = ?1 AND event_type = 'corrected')",
        )?
        .query_row([id], |row| row.get(0))?)
}

/// A time in the format of session rows.
fn wall(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).map(integrity::format_timestamp)
}

/// Where another copy among `others`, the other copies of its play, takes
/// over from the open copy `this`, as `this` sees them, see
/// `PlayCopy::sees`: where a later one starts inside it, as the phone wrote
/// that one once it could no longer go on with this one, and where an ended
/// one starts, which its phone read whole. Of two open copies that start
/// together, but for their slack, the one that reaches further takes over.
/// None where none does, as for an ended copy. Its phone never adds to a
/// copy another took over from, see `left_open_on`.
pub(crate) fn taken_over_at(this: &PlayCopy, others: &[PlayCopy]) -> Option<String> {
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

/// How a copy of a phone's play ranks among the copies of its play. Where
/// they meet, the one ranked highest counts, see `cut`. First comes one that
/// passes its check here, then one only no key that counts here vouched for,
/// then one that fails, see `Standing`, so a copy changed outside Vaultime
/// never outranks honest play, then one the player corrected, the
/// one corrected last first, as a correction is the player's word on that
/// play and a read again is not, then one that ended, then the longer read
/// span, see `read_end_column`, then the device and the session by their
/// ids. Every key but the first comes from the copy itself, which merges
/// carry byte for byte, so devices that trust alike rank alike.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Rank {
    pub(crate) standing: Standing,
    /// When the player corrected it last, by that correction's own time.
    pub(crate) corrected_ms: Option<i64>,
    pub(crate) ended: bool,
    pub(crate) read_ms: i64,
    pub(crate) device_id: String,
    pub(crate) id: String,
}

impl Rank {
    /// How `copy` ranks here.
    fn of(conn: &Connection, copy: &PlayCopy) -> Result<Self> {
        let mut corrected = conn.prepare_cached(
            "SELECT event_time_wall FROM session_events
                 WHERE session_id = ?1 AND event_type = 'corrected'",
        )?;
        let corrected_ms = corrected
            .query_map([&copy.id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .filter_map(|at| wall_ms(at))
            .max();
        Ok(Self {
            standing: standing(conn, &copy.id)?,
            corrected_ms,
            ended: !copy.open,
            read_ms: copy.length_ms(),
            device_id: copy.device_id.clone(),
            id: copy.id.clone(),
        })
    }
}

/// The stretches of `this`, by what its clock showed, that the copies of its
/// play ranked above it, `above`, hold: the read span of each as `this`
/// sees it, see `PlayCopy::sees`, and all of it where they cover it but for
/// its slack, see `PlayCopy::covered_by`, so a copy a few seconds off counts
/// nothing. Only whole read spans cut, never what those copies count in the
/// end, so what a copy yields follows from the copies of its play alone, in
/// whatever order they came.
pub(crate) fn cut(this: &PlayCopy, above: &[&PlayCopy]) -> Vec<(i64, i64)> {
    let above: Vec<&PlayCopy> = above
        .iter()
        .copied()
        .filter(|other| this.overlaps(other))
        .collect();
    if above.is_empty() {
        return Vec::new();
    }
    if this.covered_by(above.iter().copied()) {
        return vec![(i64::MIN, i64::MAX)];
    }
    join_stretches(
        above
            .iter()
            .filter_map(|other| match this.sees(other) {
                Seen::At(from, to) => Some((from, to)),
                Seen::Before | Seen::After => None,
            })
            .collect(),
    )
}

/// A copy of phone play as a rebuild weighs it, with what it was read of.
#[derive(Debug, Clone)]
struct Member {
    copy: PlayCopy,
    of: ReadOf,
    /// The session its start names as the one it corrects, see
    /// `CORRECTS_FIELD`.
    corrects: Option<String>,
}

/// The copies of phone play here that a rebuild weighs, each with the
/// copies of its play beside it.
struct Plays {
    members: Vec<Member>,
    index: HashMap<String, usize>,
    /// For each member, the members that are copies of its play.
    beside: Vec<Vec<usize>>,
    /// The ranks worked out so far, by member.
    ranks: HashMap<usize, Rank>,
}

impl Plays {
    /// The sessions here a phone's usage read wrote of `package`, or of
    /// every app, but those the player added by hand. The index of read
    /// starts by app finds those of one app.
    fn load(conn: &Connection, package: Option<&str>) -> Result<Self> {
        let of_app = if package.is_some() {
            "AND json_extract(started.payload_json, '$.package') = ?1"
        } else {
            ""
        };
        let members = members_where(conn, of_app, package)?;
        let index = members
            .iter()
            .enumerate()
            .map(|(at, member)| (member.copy.id.clone(), at))
            .collect();
        let beside = beside_of(&members);
        Ok(Self {
            members,
            index,
            beside,
            ranks: HashMap::new(),
        })
    }

    /// How the member `at` ranks, see `Rank`.
    fn rank(&mut self, conn: &Connection, at: usize) -> Result<Rank> {
        if let Some(rank) = self.ranks.get(&at) {
            return Ok(rank.clone());
        }
        let rank = Rank::of(conn, &self.members[at].copy)?;
        self.ranks.insert(at, rank.clone());
        Ok(rank)
    }

    /// The fingerprint of the standings of the members that meet another,
    /// see `trust_fingerprint`.
    fn fingerprint(&mut self, conn: &Connection) -> Result<String> {
        let mut marks: Vec<(String, Standing)> = Vec::new();
        for at in self.meeting() {
            let standing = self.rank(conn, at)?.standing;
            marks.push((self.members[at].copy.id.clone(), standing));
        }
        Ok(fingerprint_of(marks))
    }

    /// The members that meet another copy of their play.
    fn meeting(&self) -> Vec<usize> {
        (0..self.members.len())
            .filter(|&at| !self.beside[at].is_empty())
            .collect()
    }

    /// What the member `at` yields to the copies of its play ranked above
    /// it, see `cut`.
    fn cut_of(&mut self, conn: &Connection, at: usize) -> Result<Vec<(i64, i64)>> {
        if self.beside[at].is_empty() {
            return Ok(Vec::new());
        }
        let own = self.rank(conn, at)?;
        let mut above = Vec::new();
        for other in self.beside[at].clone() {
            if self.rank(conn, other)? > own {
                above.push(other);
            }
        }
        let above: Vec<&PlayCopy> = above
            .iter()
            .map(|&other| &self.members[other].copy)
            .collect();
        Ok(cut(&self.members[at].copy, &above))
    }
}

/// The copies of the play of each read session among `ids` here, by id, of
/// those that have any, see `beside_of`. Each app's copies are read once.
pub(crate) fn copies_of(conn: &Connection, ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
    Ok(CopiesRead::of(conn, ids)?.beside)
}

/// The copies of phone play a fold weighs: those of the play of each
/// session it asks for, see `copies_of`, with what the read of each app
/// found of every one of them, so what the fold names of them takes no read
/// of its own.
#[derive(Debug, Default)]
pub(crate) struct CopiesRead {
    /// The copies of the play of each session asked for that has any.
    pub(crate) beside: HashMap<String, Vec<String>>,
    /// Each of those sessions and of the copies beside it, by id.
    read: HashMap<String, Member>,
}

impl CopiesRead {
    /// The copies of the play of each read session among `ids` here.
    pub(crate) fn of(conn: &Connection, ids: &[String]) -> Result<Self> {
        let mut by_package: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for id in ids {
            if let Some(package) = read_package(conn, id)? {
                by_package.entry(package).or_default().push(id);
            }
        }
        let mut found = Self::default();
        for (package, ids) in by_package {
            let plays = Plays::load(conn, Some(&package))?;
            for id in ids {
                let Some(&at) = plays.index.get(id) else {
                    continue;
                };
                if plays.beside[at].is_empty() {
                    continue;
                }
                for &member in std::iter::once(&at).chain(&plays.beside[at]) {
                    let member = &plays.members[member];
                    found
                        .read
                        .entry(member.copy.id.clone())
                        .or_insert_with(|| member.clone());
                }
                let beside = plays.beside[at]
                    .iter()
                    .map(|&other| plays.members[other].copy.id.clone())
                    .collect();
                found.beside.insert(id.clone(), beside);
            }
        }
        Ok(found)
    }

    /// Whether `copy` is a copy a correction wrote of `other`, see
    /// `corrections::write_copy`: its start names `other`, see
    /// `CORRECTS_FIELD`, and both lie on the device that read them, as only
    /// that device writes such a copy.
    pub(crate) fn corrects(&self, copy: &str, other: &str) -> bool {
        matches!(
            (self.read.get(copy), self.read.get(other)),
            (Some(copy), Some(other))
                if copy.corrects.as_deref() == Some(other.copy.id.as_str())
                    && copy.copy.device_id == other.copy.device_id
        )
    }

    /// Whether one of `one` and `other` is a copy a correction wrote of the
    /// other, see `corrects`.
    pub(crate) fn paired(&self, one: &str, other: &str) -> bool {
        self.corrects(one, other) || self.corrects(other, one)
    }
}

/// The sessions here a phone's usage read wrote, but those the player
/// added by hand, that `filter` picks, an SQL condition on `sessions` and
/// the first event, `started`, which takes `param` as its one parameter.
/// Each takes its start from that event, as its row may have been changed.
fn members_where(conn: &Connection, filter: &str, param: Option<&str>) -> Result<Vec<Member>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id, started.event_time_wall, {},
                sessions.ended_at_wall IS NULL, sessions.device_id,
                COALESCE(json_extract(started.payload_json, '$.package'), ''),
                json_extract(started.payload_json, '$.{PHONE_ID_FIELD}'),
                CASE WHEN json_type(started.payload_json, '$.{CORRECTS_FIELD}') = 'text'
                     THEN json_extract(started.payload_json, '$.{CORRECTS_FIELD}') END,
                {}
           FROM session_events AS started
           JOIN sessions ON sessions.id = started.session_id
          WHERE {READ_START}
            {filter}",
        read_end_column(),
        place_columns()
    ))?;
    let read = |row: &rusqlite::Row<'_>| {
        Ok((
            [row.get::<_, String>(0)?, row.get(1)?, row.get(2)?],
            row.get::<_, bool>(3)?,
            ReadOf {
                device_id: row.get(4)?,
                package: row.get(5)?,
                phone_id: row.get(6)?,
            },
            [row.get::<_, Option<String>>(7)?, row.get(8)?, row.get(9)?],
        ))
    };
    let rows = match param {
        Some(param) => stmt.query_map([param], read)?,
        None => stmt.query_map([], read)?,
    };
    let mut members = Vec::new();
    for row in rows {
        let ([id, start, end], open, of, [corrects, pinned, read_clock]) = row?;
        let (Some(start_ms), Some(end_ms)) = (wall_ms(&start), wall_ms(&end)) else {
            continue;
        };
        members.push(Member {
            copy: PlayCopy {
                id,
                device_id: of.device_id.clone(),
                start_ms,
                end_ms,
                open,
                place: place_of(pinned.as_deref(), read_clock.as_deref(), start_ms),
            },
            of,
            corrects,
        });
    }
    Ok(members)
}

/// The copy this device read of the play whose line another device's copy
/// holds, which a correction from that line corrects, see
/// `CopiesRead::own_copies`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct OwnCopy {
    pub session_id: String,
    /// Whether it counts first once corrected: none of the copies of its
    /// play stands better with its check here, and none that stands as well
    /// carries a correction, which may rank above by when it was made, see
    /// `Rank`.
    pub counts_first: bool,
}

impl CopiesRead {
    /// For each line of `lines`, the copies of phone play folded into the
    /// line of another copy of their play, the copy among them this device,
    /// `this_device`, read and that ended, whose read span covers the line's
    /// whole, see `PlayCopy::covered_by`. A correction of it then reaches all
    /// the line shows, as the line's copy yields to it all where it ranks
    /// above, see `cut`. Of two such copies the one that stands best with its
    /// check counts. Each folded copy is one the fold asked for, with the
    /// copies beside it.
    pub(crate) fn own_copies(
        &self,
        conn: &Connection,
        lines: &BTreeMap<String, Vec<String>>,
        this_device: &str,
    ) -> Result<BTreeMap<String, OwnCopy>> {
        let mut found = BTreeMap::new();
        for (line, folded) in lines {
            let Some(shown) = self.read.get(line) else {
                continue;
            };
            let mut best: Option<(Standing, &String)> = None;
            for id in folded {
                let Some(own) = self.read.get(id) else {
                    continue;
                };
                let own = &own.copy;
                if own.device_id != this_device || own.open || !shown.copy.covered_by([own]) {
                    continue;
                }
                let standing = standing(conn, id)?;
                if best.is_none_or(|(kept, _)| standing > kept) {
                    best = Some((standing, id));
                }
            }
            let Some((own, id)) = best else {
                continue;
            };
            let mut counts_first = true;
            for other in self.beside.get(id).into_iter().flatten() {
                let standing = standing(conn, other)?;
                if standing > own || standing == own && corrected(conn, other)? {
                    counts_first = false;
                    break;
                }
            }
            found.insert(
                line.clone(),
                OwnCopy {
                    session_id: id.clone(),
                    counts_first,
                },
            );
        }
        Ok(found)
    }

    /// Of each line of `lines` and the copies of phone play folded into it,
    /// each that a correction wrote of another of them, see `corrects`, with
    /// the session it corrects, so the line tells corrections from reads
    /// again: one corrected from the first read, one whose correction does
    /// not count here, and another correction of the same read.
    pub(crate) fn corrections_in(
        &self,
        lines: &BTreeMap<String, Vec<String>>,
    ) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        for (line, folded) in lines {
            let shown: Vec<&String> = std::iter::once(line).chain(folded).collect();
            for copy in &shown {
                if let Some(corrected) = shown.iter().find(|other| self.corrects(copy, other)) {
                    found.insert((*copy).clone(), (*corrected).clone());
                }
            }
        }
        found
    }
}

/// For each of `members`, the others that are copies of its play: of the
/// same app, read on the same device or on the same phone, see
/// `copies_in`, that overlap it, see `PlayCopy::overlaps`. Copies whose
/// places are known meet only in one start of the phone, found by sweeping
/// them in the order of their places. One without a place meets any by what
/// the clocks showed.
fn beside_of(members: &[Member]) -> Vec<Vec<usize>> {
    fn link(members: &[Member], beside: &mut [Vec<usize>], one: usize, other: usize) {
        let (first, second) = (&members[one], &members[other]);
        if first.of.reads_alike(&second.of) && first.copy.overlaps(&second.copy) {
            beside[one].push(other);
            beside[other].push(one);
        }
    }
    let mut beside = vec![Vec::new(); members.len()];
    let mut placed: Vec<(Place, i64, usize)> = members
        .iter()
        .enumerate()
        .filter_map(|(at, member)| Some((member.copy.place?, member.copy.length_ms(), at)))
        .collect();
    placed.sort_unstable_by_key(|&(place, _, at)| (place.boot, place.since_boot_ms, at));
    let mut reaching: Vec<(Place, i64, usize)> = Vec::new();
    for &(place, length_ms, at) in &placed {
        reaching.retain(|&(earlier, earlier_ms, _)| {
            earlier.boot == place.boot
                && earlier.since_boot_ms.saturating_add(earlier_ms) > place.since_boot_ms
        });
        for &(_, _, earlier) in &reaching {
            link(members, &mut beside, earlier, at);
        }
        reaching.push((place, length_ms, at));
    }
    for (at, member) in members.iter().enumerate() {
        if member.copy.place.is_some() {
            continue;
        }
        for other in 0..members.len() {
            if other != at && (members[other].copy.place.is_some() || other > at) {
                link(members, &mut beside, at, other);
            }
        }
    }
    beside
}

/// A fingerprint of the choice of copies here: each copy that meets
/// another, by its id, with how it stands with its check, see `Standing`.
/// That follows from the copies, this device's keys, the keys it trusts,
/// the ledgers that fail their check and the pins, also where one of them
/// changed outside Vaultime, as by a database tool, a ledger cut back or a
/// copy removed while Vaultime was closed, and moves with no pin of new
/// play. A rebuild of every slice stores it, and the look of the upkeep at
/// a start, after an outside write and after a write of trust builds every
/// slice again where it finds another one, see `slices::ensure_current`.
/// The writes that bring, grow or vouch for a copy build those beside it
/// themselves. The chains of the copies are checked on the readers of `db`
/// side by side, see `sessions::chain_checks`, and only those that fail
/// weighed on its connection, see `Standing`, as a rebuild weighs them one
/// by one, see `cuts_for`. A copy removed meanwhile drops out, which only
/// makes the look build again.
pub(crate) fn trust_fingerprint(db: &Database) -> Result<String> {
    let meeting: Vec<String> = db.with_conn(|conn| {
        let plays = Plays::load(conn, None)?;
        Ok(plays
            .meeting()
            .into_iter()
            .map(|at| plays.members[at].copy.id.clone())
            .collect())
    })?;
    let checked = crate::db::repo::sessions::chain_checks(db, &meeting)?;
    db.with_conn(|conn| {
        let mut marks = Vec::with_capacity(checked.len());
        for (id, reason) in checked {
            let standing = match reason {
                None => Standing::Sound,
                Some(_) => match stored_session(conn, &id).optional()? {
                    Some(session) if integrity::only_unvouched(conn, &session)? => {
                        Standing::Unvouched
                    }
                    Some(_) => Standing::Failing,
                    None => continue,
                },
            };
            marks.push((id, standing));
        }
        Ok(fingerprint_of(marks))
    })
}

/// The fingerprint of `marks`, each copy that meets another with how it
/// stands, in any order.
fn fingerprint_of(mut marks: Vec<(String, Standing)>) -> String {
    marks.sort_unstable();
    let mut hasher = Sha256::new();
    for (id, standing) in &marks {
        hasher.update(id.as_bytes());
        hasher.update([b' ', standing.mark(), b'\n']);
    }
    hex::encode(&hasher.finalize())
}

/// The app a phone's usage read of the session `session_id` names, None
/// for one no phone read.
fn read_package(conn: &Connection, session_id: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT COALESCE(json_extract(started.payload_json, '$.package'), '')
                 FROM session_events AS started
                 WHERE started.session_id = ?1 AND {READ_START}"
        ))?
        .query_row([session_id], |row| row.get(0))
        .optional()?)
}

/// What a rebuild of some sessions places of phone play, see `cuts_for`.
#[derive(Debug, Default)]
pub(crate) struct Cuts {
    /// What each copy among them yields, see `cut`, by session, of those
    /// that yield something.
    yielded: HashMap<String, Vec<(i64, i64)>>,
    /// The copies here beside those sessions, whose cuts change with them.
    pub(crate) beside: BTreeSet<String>,
    /// Those of the sessions that copies of their play lie beside.
    pub(crate) met: BTreeSet<String>,
    /// For every read session weighed, the fingerprint of the trust its
    /// choice followed, see `trust_fingerprint`.
    pub(crate) trust: Option<String>,
}

impl Cuts {
    /// What the session `session_id` yields, see `cut`.
    pub(crate) fn of(&self, session_id: &str) -> &[(i64, i64)] {
        self.yielded.get(session_id).map_or(&[], Vec::as_slice)
    }
}

/// What a rebuild of the sessions `ids` places of phone play: what each
/// read session among them yields, and each copy of their play beside them
/// with what it yields, as that changes with them. Each app's copies are
/// read once, and None weighs every read session here.
pub(crate) fn cuts_for(conn: &Connection, ids: Option<&[String]>) -> Result<Cuts> {
    let mut cuts = Cuts::default();
    let Some(ids) = ids else {
        let mut plays = Plays::load(conn, None)?;
        for at in 0..plays.members.len() {
            let yielded = plays.cut_of(conn, at)?;
            if !yielded.is_empty() {
                cuts.yielded
                    .insert(plays.members[at].copy.id.clone(), yielded);
            }
        }
        cuts.trust = Some(plays.fingerprint(conn)?);
        return Ok(cuts);
    };
    let mut packages: BTreeSet<String> = BTreeSet::new();
    for id in ids {
        packages.extend(read_package(conn, id)?);
    }
    let asked: HashSet<&str> = ids.iter().map(String::as_str).collect();
    for package in packages {
        let mut plays = Plays::load(conn, Some(&package))?;
        let mut weighed: BTreeSet<usize> = BTreeSet::new();
        for id in ids {
            let Some(at) = plays.index.get(id).copied() else {
                continue;
            };
            if plays.beside[at].is_empty() {
                continue;
            }
            cuts.met.insert(id.clone());
            weighed.insert(at);
            for &other in &plays.beside[at] {
                weighed.insert(other);
                let other_id = &plays.members[other].copy.id;
                if !asked.contains(other_id.as_str()) {
                    cuts.beside.insert(other_id.clone());
                }
            }
        }
        for at in weighed {
            let yielded = plays.cut_of(conn, at)?;
            if !yielded.is_empty() {
                cuts.yielded
                    .insert(plays.members[at].copy.id.clone(), yielded);
            }
        }
    }
    Ok(cuts)
}

/// What tells the copies of one play apart from other play: the app, the
/// device that read it and the phone its start names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadOf {
    pub(crate) package: String,
    pub(crate) device_id: String,
    pub(crate) phone_id: Option<String>,
}

impl ReadOf {
    /// Whether what it names may hold copies of play `other` names: the
    /// same app, read on the same device or on the same phone.
    fn reads_alike(&self, other: &Self) -> bool {
        let same_phone = self.device_id == other.device_id
            || self.phone_id.is_some() && self.phone_id == other.phone_id;
        self.package == other.package && same_phone
    }
}

/// Those of `incoming`, copies of phone play that a merge brings, that a
/// copy here meets, see `PlayCopy::overlaps`, so they count once with it.
/// Each app's copies here are read once.
pub(crate) fn met_here(
    conn: &Connection,
    incoming: &[(PlayCopy, ReadOf)],
) -> Result<HashSet<String>> {
    let mut met = HashSet::new();
    let packages: BTreeSet<&str> = incoming.iter().map(|(_, of)| of.package.as_str()).collect();
    for package in packages {
        let plays = Plays::load(conn, Some(package))?;
        for (copy, of) in incoming.iter().filter(|(_, of)| of.package == package) {
            let meets = plays.members.iter().any(|here| {
                here.copy.id != copy.id && of.reads_alike(&here.of) && copy.overlaps(&here.copy)
            });
            if meets {
                met.insert(copy.id.clone());
            }
        }
    }
    Ok(met)
}

/// The session `session_id` as a copy of a phone's play, with what it was
/// read of, None for one no phone read or whose times do not read.
pub(crate) fn copy_of(conn: &Connection, session_id: &str) -> Result<Option<(PlayCopy, ReadOf)>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT started.event_time_wall, {},
                sessions.ended_at_wall IS NULL,
                COALESCE(json_extract(started.payload_json, '$.package'), ''),
                sessions.device_id,
                json_extract(started.payload_json, '$.{PHONE_ID_FIELD}'),
                {}
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.id = ?1 AND {READ_START}",
        read_end_column(),
        place_columns()
    ))?;
    let row = stmt
        .query_row([session_id], |row| {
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
        "SELECT sessions.id, started.event_time_wall, {},
                sessions.ended_at_wall IS NULL, sessions.device_id,
                {}
           FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE {READ_START}
            AND json_extract(started.payload_json, '$.package') = ?1
            AND (sessions.device_id = ?2
                 OR json_extract(started.payload_json, '$.{PHONE_ID_FIELD}') = ?3)
            AND sessions.id != ?4",
        read_end_column(),
        place_columns()
    ))?;
    let rows = stmt.query_map(
        params![of.package, of.device_id, of.phone_id, except],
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
    /// Where another copy took over from it, see `taken_over_at`.
    pub(crate) taken_over_at: Option<String>,
    /// Whether a later session of its app on its phone began at or after
    /// its start, see `PlayCopy::followed_by`, a later copy of its play or
    /// later play of the game. Its phone writes one only once it ended this
    /// one or could no longer go on with it, so nothing adds to it any more.
    pub(crate) later_copy: bool,
}

/// How the open session `session_id` stands beside the other copies of its
/// play, None for one that ended or that no phone read. Only those that
/// pass their check count, so one changed outside Vaultime never ends a
/// sound one.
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
        taken_over_at: taken_over_at(&this, &overlapping),
        later_copy,
    }))
}

/// Where the open session `session_id` ends as play, when nothing runs it:
/// at its newest event. One a phone's usage read wrote counts up to there
/// what it does not yield to copies of its play, see `cut`. None
/// without events.
pub(crate) fn counted_end(conn: &Connection, session_id: &str) -> Result<Option<String>> {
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
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND {READ_START}"
    ))?;
    let open = stmt
        .query_map([device], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut left = HashSet::new();
    for id in open {
        let followed = beside_copies(conn, &id)?
            .is_some_and(|beside| beside.later_copy || beside.taken_over_at.is_some());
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
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id FROM sessions
           JOIN session_events AS started
             ON started.session_id = sessions.id AND started.sequence = 1
          WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1
            AND {READ_START}"
    ))?;
    let open = stmt
        .query_map([device], |row| row.get::<_, String>(0))?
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
    use std::collections::BTreeMap;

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
    fn read_starts_use_index() {
        let db = Database::open_in_memory().unwrap();
        let of_app = "json_extract(started.payload_json, '$.package') = 'app'";
        let plans = db
            .with_conn(|conn| {
                let mut plans = Vec::new();
                for sql in [
                    format!(
                        "SELECT started.session_id FROM session_events AS started
                             WHERE {READ_START} AND {of_app}"
                    ),
                    format!(
                        "SELECT sessions.id FROM session_events AS started
                             JOIN sessions ON sessions.id = started.session_id
                             WHERE {READ_START} AND {of_app}"
                    ),
                ] {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = stmt.query_map([], |row| row.get::<_, String>(3))?;
                    plans.push(rows.collect::<rusqlite::Result<Vec<_>>>()?.join(" "));
                }
                Ok(plans)
            })
            .unwrap();
        for plan in plans {
            assert!(plan.contains("idx_read_starts_by_app"), "{plan}");
        }
        assert!(READ_START.contains(&format!("'{}'", super::super::USAGE_SOURCE)));
    }

    #[test]
    fn play_parts_are_no_copies() {
        // Played from 20:00 to 20:50 with the clock set back five minutes at
        // 20:30 and again at 20:45, so the parts show overlapping.
        let first = copy("a", 0, 30, false);
        let second = shown_later(copy("b", 30, 45, false), -5);
        let third = shown_later(copy("c", 45, 50, true), -10);
        for (one, other) in [(&first, &second), (&second, &third), (&first, &third)] {
            assert!(!one.overlaps(other) && !other.overlaps(one));
        }
        assert_eq!(
            taken_over_at(&third, &[first.clone(), second.clone()]),
            None
        );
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
        assert_eq!(taken_over_at(&second, std::slice::from_ref(&first)), None);
        // Also by what the clocks showed.
        let (first, second) = (unplaced(first), unplaced(second));
        assert!(!first.overlaps(&second) && !second.covered_by([&first]));
    }

    #[test]
    fn skip_part_misses_next_day() {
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
    fn short_copies_meet_by_half() {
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
    fn open_copy_cut_by_later() {
        // Cut where the later copy starts on the timeline.
        let held = copy("a", 0, 50, true);
        let later = copy("b", 38, 59, false);
        assert_eq!(taken_over_at(&held, std::slice::from_ref(&later)), at(38));
        assert_eq!(taken_over_at(&later, std::slice::from_ref(&held)), None);
        // An open later copy cuts it the same way, and counts whole itself.
        let open_later = PlayCopy {
            open: true,
            ..later.clone()
        };
        assert_eq!(
            taken_over_at(&held, std::slice::from_ref(&open_later)),
            at(38)
        );
        assert_eq!(
            taken_over_at(&open_later, std::slice::from_ref(&held)),
            None
        );
        // One that only meets it at its end cuts nothing.
        let after = copy("c", 50, 59, false);
        assert_eq!(taken_over_at(&held, &[after]), None);
        // Where the later copy shows another time, the cut lies where it
        // starts on the timeline, by the held copy's clock.
        for later in [later, open_later] {
            let moved = shown_later(later, 3 * 60);
            assert_eq!(taken_over_at(&held, std::slice::from_ref(&moved)), at(38));
        }
    }

    #[test]
    fn open_copy_yields_to_ended() {
        let held = copy("a", 0, 35, true);
        let whole = copy("b", 0, 50, false);
        assert_eq!(taken_over_at(&held, std::slice::from_ref(&whole)), at(0));
        assert_eq!(taken_over_at(&whole, std::slice::from_ref(&held)), None);
        // From where a later ended one starts, as it holds the rest.
        let rest = copy("c", 20, 50, false);
        assert_eq!(taken_over_at(&held, std::slice::from_ref(&rest)), at(20));
        assert!(held.covered_by([&whole]));
        assert!(!held.covered_by([&rest]));
        assert!(!whole.covered_by([&held]));
    }

    #[test]
    fn further_open_copy_counts() {
        let short = copy("a", 0, 35, true);
        let long = copy("b", 0, 50, true);
        assert_eq!(taken_over_at(&short, std::slice::from_ref(&long)), at(0));
        assert_eq!(taken_over_at(&long, std::slice::from_ref(&short)), None);
        // A start a few seconds apart, as reads place one play, is the same.
        let late = PlayCopy {
            start_ms: long.start_ms + 3_000,
            place: long.place.map(|place| Place {
                since_boot_ms: place.since_boot_ms + 3_000,
                ..place
            }),
            ..long.clone()
        };
        assert_eq!(taken_over_at(&late, std::slice::from_ref(&short)), None);
        assert_eq!(taken_over_at(&short, std::slice::from_ref(&late)), at(0));
        // The same reach leaves it to the ids, the same way everywhere.
        let twin = copy("c", 0, 50, true);
        let long_counts = taken_over_at(&long, std::slice::from_ref(&twin)).is_none();
        let twin_counts = taken_over_at(&twin, std::slice::from_ref(&long)).is_none();
        assert_ne!(long_counts, twin_counts);
    }

    #[test]
    fn rank_weighs_keys_in_order() {
        let rank = |sound: bool, corrected_ms, ended, read_ms, device: &str, id: &str| Rank {
            standing: if sound {
                Standing::Sound
            } else {
                Standing::Failing
            },
            corrected_ms,
            ended,
            read_ms,
            device_id: device.into(),
            id: id.into(),
        };
        // Each key outweighs all that follow it.
        let lowest = |sound, corrected_ms| rank(sound, corrected_ms, false, 1, "a", "a");
        let highest = |sound, corrected_ms| rank(sound, corrected_ms, true, 99, "z", "z");
        assert!(highest(false, Some(9)) < lowest(true, None));
        assert!(highest(true, None) < lowest(true, Some(1)));
        assert!(highest(true, Some(1)) < lowest(true, Some(2)));
        assert!(rank(true, None, false, 99, "z", "z") < rank(true, None, true, 1, "a", "a"));
        assert!(rank(true, None, true, 29, "z", "z") < rank(true, None, true, 30, "a", "a"));
        assert!(rank(true, None, true, 30, "a", "z") < rank(true, None, true, 30, "b", "a"));
        assert!(rank(true, None, true, 30, "a", "a") < rank(true, None, true, 30, "a", "b"));
        assert!(Standing::Failing < Standing::Unvouched && Standing::Unvouched < Standing::Sound);
    }

    #[test]
    fn cut_leaves_what_ranks_above() {
        let whole = copy("a", 0, 50, false);
        let part = copy("b", 20, 70, false);
        let read = vec![(EVENING + 20 * MINUTE, EVENING + 70 * MINUTE)];
        assert_eq!(cut(&whole, &[&part]), read);
        // Shown at another time, where it ran by this one's clock.
        assert_eq!(cut(&whole, &[&shown_later(part.clone(), 3 * 60)]), read);
        // Covered but for its slack, all of it.
        let off = shown_later(copy("c", 1, 51, true), -1);
        assert_eq!(cut(&whole, &[&off]), [(i64::MIN, i64::MAX)]);
        // Parts of one play cut nothing.
        assert!(cut(&whole, &[&copy("d", 50, 60, false)]).is_empty());
        // Without a place, by what the clocks showed.
        let moved = unplaced(shown_later(part.clone(), 3 * 60));
        assert!(cut(&whole, &[&moved]).is_empty());
        assert_eq!(cut(&unplaced(whole.clone()), &[&part]), read);
    }

    #[test]
    fn beside_finds_copies_of_play() {
        let member = |copy: PlayCopy, device: &str, phone: Option<&str>, package: &str| Member {
            copy: PlayCopy {
                device_id: device.into(),
                ..copy
            },
            of: ReadOf {
                package: package.into(),
                device_id: device.into(),
                phone_id: phone.map(Into::into),
            },
            corrects: None,
        };
        let other_start = PlayCopy {
            place: Some(Place {
                boot: 5,
                since_boot_ms: EVENING_SINCE,
            }),
            ..copy("g", 0, 50, false)
        };
        let members = [
            member(copy("a", 0, 50, false), "old", Some("pixel"), "drift"),
            // Another install on the same phone.
            member(copy("b", 0, 50, false), "new", Some("pixel"), "drift"),
            // Another phone and another app.
            member(copy("c", 0, 50, false), "other", Some("tablet"), "drift"),
            member(copy("d", 0, 50, false), "old", Some("pixel"), "puzzle"),
            // Read before reads named the phone, and without a place, so it
            // meets the play of another start shown at its time.
            member(unplaced(copy("e", 10, 40, false)), "old", None, "drift"),
            // Later play, and play of another start of the phone.
            member(copy("f", 60, 90, false), "new", Some("pixel"), "drift"),
            member(other_start, "old", Some("pixel"), "drift"),
        ];
        let mut beside = beside_of(&members);
        for each in &mut beside {
            each.sort_unstable();
        }
        assert_eq!(
            beside,
            [
                vec![1, 4],
                vec![0],
                vec![],
                vec![],
                vec![0, 6],
                vec![],
                vec![4]
            ]
        );
    }

    /// A copy one install on the phone read of one app, shown from `start`
    /// to `end` minutes past 20:00 and placed `since` minutes after 20:00 of
    /// its clock.
    fn part(id: &str, install: &str, (start, end): (i64, i64), since: i64) -> Member {
        Member {
            copy: PlayCopy {
                device_id: install.into(),
                place: Some(Place {
                    boot: 4,
                    since_boot_ms: EVENING_SINCE + since * MINUTE,
                }),
                ..copy(id, start, end, false)
            },
            of: ReadOf {
                package: "drift".into(),
                device_id: install.into(),
                phone_id: Some("pixel".into()),
            },
            corrects: None,
        }
    }

    #[test]
    fn corrections_pair_one_device() {
        // Two corrections of the first read, the second brought back by a
        // merge after a restore, one whose start names a read of another
        // install, and one naming a session of another line.
        let corrects = |id: &str, install: &str, corrected: Option<&str>| Member {
            corrects: corrected.map(Into::into),
            ..part(id, install, (0, 30), 0)
        };
        let read = CopiesRead {
            beside: HashMap::new(),
            read: [
                corrects("first", "old", None),
                corrects("copy", "old", Some("first")),
                corrects("again", "old", Some("first")),
                corrects("other", "new", Some("first")),
                corrects("stray", "old", Some("elsewhere")),
                corrects("elsewhere", "old", None),
            ]
            .into_iter()
            .map(|member| (member.copy.id.clone(), member))
            .collect(),
        };
        let ids = |ids: &[&str]| ids.iter().map(|&id| id.to_string()).collect::<Vec<_>>();
        let lines = BTreeMap::from([
            (
                "copy".to_string(),
                ids(&["first", "again", "other", "stray"]),
            ),
            ("elsewhere".to_string(), vec![]),
        ]);
        assert_eq!(
            read.corrections_in(&lines),
            BTreeMap::from([
                ("again".to_string(), "first".to_string()),
                ("copy".to_string(), "first".to_string()),
            ])
        );
    }

    /// What each of `members` yields to the copies of its play ranked
    /// above it, with those of `failing` failing their check, by id, of
    /// those that yield.
    fn yields(members: &[Member], failing: &[&str]) -> BTreeMap<String, Vec<(i64, i64)>> {
        let rank = |copy: &PlayCopy| Rank {
            standing: if failing.contains(&copy.id.as_str()) {
                Standing::Failing
            } else {
                Standing::Sound
            },
            corrected_ms: None,
            ended: !copy.open,
            read_ms: copy.length_ms(),
            device_id: copy.device_id.clone(),
            id: copy.id.clone(),
        };
        let beside = beside_of(members);
        let mut yields = BTreeMap::new();
        for (at, member) in members.iter().enumerate() {
            let own = rank(&member.copy);
            let above: Vec<&PlayCopy> = beside[at]
                .iter()
                .map(|&other| &members[other].copy)
                .filter(|other| rank(other) > own)
                .collect();
            let cut = cut(&member.copy, &above);
            if !cut.is_empty() {
                yields.insert(member.copy.id.clone(), cut);
            }
        }
        yields
    }

    const WHOLE: (i64, i64) = (i64::MIN, i64::MAX);

    #[test]
    fn parts_and_whole_counted_once() {
        // Two installs read one play with the clock set back five minutes at
        // 20:30, the parts of one tied with the other's, which the device
        // ids decide.
        let mut parts = vec![
            part("b", "x", (25, 45), 30),
            part("d", "y", (25, 45), 30),
            part("c", "x", (0, 30), 0),
            part("a", "y", (0, 30), 0),
        ];
        let whole = |ids: &[&str]| -> BTreeMap<String, Vec<(i64, i64)>> {
            ids.iter()
                .map(|id| ((*id).to_owned(), vec![WHOLE]))
                .collect()
        };
        assert_eq!(yields(&parts, &[]), whole(&["b", "c"]));
        // A third read it as one session, which covers the parts.
        parts.push(part("e", "z", (0, 50), 0));
        assert_eq!(yields(&parts, &[]), whole(&["a", "b", "c", "d"]));
    }

    #[test]
    fn failing_copy_ranks_last() {
        let pair = [part("a", "x", (0, 30), 0), part("b", "y", (0, 30), 0)];
        assert_eq!(yields(&pair, &["b"]).keys().collect::<Vec<_>>(), ["b"]);
        // Two failing copies count once.
        assert_eq!(yields(&pair, &["a", "b"]).keys().collect::<Vec<_>>(), ["a"]);
        // A failing one that reaches further counts only the rest.
        let longer = [part("a", "x", (0, 40), 0), part("b", "y", (0, 30), 0)];
        let read = vec![(EVENING, EVENING + 30 * MINUTE)];
        assert_eq!(
            yields(&longer, &["a"]),
            BTreeMap::from([("a".to_owned(), read)])
        );
    }

    #[test]
    fn skip_parts_yield_to_twins() {
        // A play from 20:00 to 20:10 whose clock showed a day on from 20:05,
        // and play of the next day at the hours that part showed, read on
        // two installs. Each copy meets only its twin.
        const DAY: i64 = 24 * 60;
        let parts = [
            part("a", "x", (0, 5), 0),
            part("b", "x", (DAY + 5, DAY + 10), 5),
            part("c", "x", (DAY + 5, DAY + 10), DAY + 5),
            part("d", "y", (0, 5), 0),
            part("e", "y", (DAY + 5, DAY + 10), 5),
            part("f", "y", (DAY + 5, DAY + 10), DAY + 5),
        ];
        let yielded: Vec<String> = yields(&parts, &[]).into_keys().collect();
        assert_eq!(yielded, ["a", "b", "c"]);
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
