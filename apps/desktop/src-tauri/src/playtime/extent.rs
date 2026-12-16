// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a session's play lies on the clock, the one answer the lookups
//! around a session read. A stored session's play lies where its stored
//! stretches and its start and end put it, an open one's up to where it
//! ends for the sessions around it. One the tracker here runs keeps no
//! stretches, and past a step of its clock its play lies outside its start
//! and end, so the few that noted one, the strays, are read from their
//! record.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension};

use crate::db::models::Session;
use crate::db::repo::map_db;
use crate::error::Result;
use crate::playtime::slices::{extent_of, placing_events, wall_ms};
use crate::tracking::live::LiveSessions;
use crate::tracking::usage::copies;

/// The events that may place a session's play outside its start and end:
/// the steps it noted while it ran or in a pause, and the clock flags of
/// older versions, which noted no step. The condition of
/// `idx_session_events_strays`, which a read names in full to use it.
pub(crate) const STRAY_EVENTS: &str = "(event_type = 'clock_step'
        OR event_type = 'tracking_gap'
            AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.clock_step_ms') END IS NOT NULL
        OR event_type = 'integrity_flagged'
            AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.reason') END
                IN ('wall_clock_moved_backwards', 'wall_clock_step_mismatch',
                    'wall_clock_drift_exceeded'))";

/// The sessions whose play may lie outside their start and end, see
/// `STRAY_EVENTS`. They are few, read through an index of their events.
pub(crate) fn strays(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT DISTINCT session_id FROM session_events WHERE {STRAY_EVENTS}"
    ))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Whether the play of `session_id` may lie outside its start and end.
pub(crate) fn is_stray(conn: &Connection, session_id: &str) -> Result<bool> {
    conn.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM session_events
             WHERE session_id = ?1 AND {STRAY_EVENTS})"
    ))?
    .query_row([session_id], |row| row.get(0))
    .map_err(map_db)
}

/// Where open sessions end for the lookups around them. One the tracker
/// here runs, see `sessions::running_here`, ends at its latest tick, or now
/// where that is not known, as while slices are built. Every other one
/// ends where it counts up to, see `copies::counted_end`: one another PC
/// left running, one the PC this one took over left running and one a
/// phone's usage read holds open.
pub(crate) struct Ends<'a> {
    /// The sessions the tracker here runs, read once.
    running: HashSet<String>,
    now_ms: i64,
    live: Option<&'a LiveSessions>,
}

impl<'a> Ends<'a> {
    pub(crate) fn new(
        conn: &Connection,
        now_ms: i64,
        live: Option<&'a LiveSessions>,
    ) -> Result<Self> {
        let running = crate::db::repo::sessions::running_here(conn)?
            .into_iter()
            .map(|session| session.id)
            .collect();
        Ok(Self::with_running(running, now_ms, live))
    }

    /// `new` with the ids of the sessions the tracker here runs, `running`,
    /// read before in the same transaction.
    pub(crate) fn with_running(
        running: HashSet<String>,
        now_ms: i64,
        live: Option<&'a LiveSessions>,
    ) -> Self {
        Self {
            running,
            now_ms,
            live,
        }
    }

    /// Whether the tracker here runs `session`.
    pub(crate) fn runs_here(&self, session: &Session) -> bool {
        self.running.contains(&session.id)
    }

    /// Where the open `session` ends, see `Ends`.
    pub(crate) fn end_of(&self, conn: &Connection, session: &Session) -> Result<i64> {
        if self.runs_here(session) {
            match self.live {
                None => return Ok(self.now_ms),
                Some(live) => {
                    if let Some((at_ms, _)) = live.counted(&session.id) {
                        return Ok(at_ms);
                    }
                }
            }
        }
        let start = wall_ms(&session.started_at_wall);
        Ok(copies::counted_end(conn, &session.id)?
            .as_deref()
            .and_then(wall_ms)
            .or(start)
            .unwrap_or(self.now_ms))
    }

    /// Where `session` ends, an open one as `end_of` says. None for a start
    /// that does not read.
    fn end(&self, conn: &Connection, session: &Session) -> Result<Option<i64>> {
        let Some(start) = wall_ms(&session.started_at_wall) else {
            return Ok(None);
        };
        Ok(Some(match session.ended_at_wall.as_deref() {
            Some(end) => wall_ms(end).unwrap_or(start),
            None => self.end_of(conn, session)?,
        }))
    }
}

/// The stretch of the clock `session`'s play covers, in order: from its
/// start and its end, an open one's as `ends` says, widened to where its
/// stored stretches lie, which reach past the two once its clock was set
/// back. One the tracker here runs keeps none, so it covers every moment
/// its record names, see `record_extent`. None for a start that does not
/// read.
pub(crate) fn play_extent(
    conn: &Connection,
    session: &Session,
    ends: &Ends,
) -> Result<Option<(i64, i64)>> {
    if ends.runs_here(session) {
        return record_extent(conn, session, ends);
    }
    let (Some(start), Some(end)) = (wall_ms(&session.started_at_wall), ends.end(conn, session)?)
    else {
        return Ok(None);
    };
    let (first, last): (Option<i64>, Option<i64>) = conn
        .prepare_cached(
            "SELECT MIN(span_start), MAX(span_end) FROM play_spans
                 WHERE session_id = ?1 AND runtime_ms > 0",
        )?
        .query_row([&session.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let (from, to) = (start.min(end), start.max(end));
    Ok(Some((
        first.map_or(from, |first| first.min(from)),
        last.map_or(to, |last| last.max(to)),
    )))
}

/// Where the play of each of `sessions` ends, as `play_extent` has it, by
/// session. Only the stored stretches of a stray reach past its start and
/// end, so the strays and the sessions the tracker here runs are read as
/// `play_extent` reads them, every other one from its start and end. One
/// whose start does not read has none.
pub(crate) fn play_ends<'s>(
    conn: &Connection,
    sessions: impl IntoIterator<Item = &'s Session>,
    ends: &Ends,
) -> Result<HashMap<String, i64>> {
    let strays = strays(conn)?;
    let mut found = HashMap::new();
    for session in sessions {
        let extent = if strays.contains(&session.id) || ends.runs_here(session) {
            play_extent(conn, session, ends)?
        } else {
            match (wall_ms(&session.started_at_wall), ends.end(conn, session)?) {
                (Some(start), Some(end)) => Some((start.min(end), start.max(end))),
                _ => None,
            }
        };
        if let Some((_, end)) = extent {
            found.insert(session.id.clone(), end);
        }
    }
    Ok(found)
}

/// The stretch of the clock `session`'s record covers, from its start and
/// its end, an open one's as `ends` says, and for a stray every moment its
/// record names up to there, see `slices::extent_of`, the time a launcher
/// set aside included. None for a start that does not read.
pub(crate) fn record_extent(
    conn: &Connection,
    session: &Session,
    ends: &Ends,
) -> Result<Option<(i64, i64)>> {
    match ends.end(conn, session)? {
        Some(end) => extent_until(conn, session, end),
        None => Ok(None),
    }
}

/// `record_extent` with the end `end_ms`.
pub(crate) fn extent_until(
    conn: &Connection,
    session: &Session,
    end_ms: i64,
) -> Result<Option<(i64, i64)>> {
    let Some(start) = wall_ms(&session.started_at_wall) else {
        return Ok(None);
    };
    if !is_stray(conn, &session.id)? {
        return Ok(Some((start.min(end_ms), start.max(end_ms))));
    }
    let events = placing_events(conn, &session.id)?;
    Ok(extent_of(session, &events, end_ms))
}

/// The moment of the newest event of `session_id`, None without one.
pub(crate) fn newest_event_ms(conn: &Connection, session_id: &str) -> Result<Option<i64>> {
    Ok(copies::counted_end(conn, session_id)?
        .as_deref()
        .and_then(wall_ms))
}

/// The session `id` as stored, None once it is gone.
pub(crate) fn session(conn: &Connection, id: &str) -> Result<Option<Session>> {
    crate::db::repo::sessions::stored_session(conn, id)
        .optional()
        .map_err(map_db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;

    #[test]
    fn strays_read_through_index() {
        let db = Database::open_in_memory().unwrap();
        let plans = db
            .with_conn(|conn| {
                let mut plans = Vec::new();
                for sql in [
                    format!("SELECT DISTINCT session_id FROM session_events WHERE {STRAY_EVENTS}"),
                    format!(
                        "SELECT 1 FROM session_events WHERE session_id = 'a' AND {STRAY_EVENTS}"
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
            assert!(plan.contains("idx_session_events_strays"), "{plan}");
        }
    }
}
