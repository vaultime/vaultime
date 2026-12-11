// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::instant;
use super::linking::{Coming, games_coming};
use super::merged::{merged_heads_of, merged_of};
use super::{Candidate, Hashes, MergeConflict, MergePreview, Plan, Planned, Sorted, Staged, Take};
use crate::constants::RELAYED_SESSION_WAIT_SECS;
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::map_db;
use crate::db::repo::sessions::{row_to_session, stored_session};
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, ledger};
use crate::playtime::extent;
use crate::playtime::slices::wall_ms;
use crate::tracking::usage::copies::{self, Place, PlayCopy, ReadOf};
use crate::tracking::usage::{PHONE_ID_FIELD, READ_START};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Shown for a backup older than one of its device merged here before,
/// whichever way each came.
const OLDER: &str = concat!(
    "this backup of the ",
    any_device!(),
    " is older than one merged here before, so it could bring back play removed on that ",
    any_device!(),
    " since. Merge a newer backup of it. If the data of that ",
    any_device!(),
    " was set back outside Vaultime, restore a backup on it in Vaultime first, and its next backup merges."
);
/// Shown when the cloud hands out a backup older than one it gave here.
const OLDER_IN_CLOUD: &str = concat!(
    "this backup of the ",
    any_device!(),
    " is older than one merged here from the cloud before, so your server may be handing out an old copy. Pick Back up now on the Cloud page of that ",
    any_device!(),
    ", and its new backup merges. If the data of that ",
    any_device!(),
    " was set back outside Vaultime, restore a backup on it in Vaultime first."
);

/// Refuses backups that cannot be merged, then sorts every session in it.
/// An `automatic` merge leaves out the sessions `waits_for_its_device` names.
pub(super) fn plan(
    db: &Database,
    staged: &Staged,
    trust_new_keys: bool,
    registered: Option<&HashSet<String>>,
    automatic: bool,
) -> Result<Plan> {
    let source = staged.manifest.source_device_id.clone();
    let staged_db = staged.db()?;
    let head = staged_db.with_conn(|conn| ledger::backup_head(conn, &source))?;
    // A backup of a device merged before has to go on from the newest entry
    // of each of its keys merged here, whichever way that came, as an older
    // copy could bring back play removed there since. From the cloud, also
    // from the ones the cloud gave, so the server cannot hand out an older
    // one. A backup that keeps no ledger is refused below as such.
    if head.is_some() {
        let comes_after = |seen: &[ledger::Head]| {
            staged_db.with_conn(|conn| ledger::comes_after(conn, &source, seen))
        };
        let from_cloud = db.with_conn(|conn| merged_heads_of(conn, &source))?;
        if registered.is_some() && !comes_after(&from_cloud)? {
            return Err(VaultimeError::Refused(OLDER_IN_CLOUD.into()));
        }
        if !comes_after(&db.with_conn(|conn| merged_of(conn, &source))?.heads)? {
            return Err(VaultimeError::Refused(OLDER.into()));
        }
    }
    let (trust, unknown_keys) = staged_db.with_conn(|staged_conn| {
        db.with_conn(|local| {
            ledger::Trust::new(local, staged_conn, &source, trust_new_keys, registered)
        })
    })?;
    let key_entries =
        staged_db.with_conn(|conn| ledger::held_entries(conn, trust.source_keys()))?;
    // Sessions this PC recorded before it was set up again and took over its
    // old keys may come back, when the backup's PC took them in after
    // checking them with keys this PC counts as its own and none other. That
    // PC may have confirmed this PC's new key already.
    let taken_over = db.with_conn(ledger::taken_over_keys)?;
    let this = ledger::this_device()?;
    let own_keys = ledger::own_keys()?;
    let checked_with_taken_over = !taken_over.is_empty()
        && staged_db.with_conn(|conn| {
            let theirs = ledger::trusted_by(conn, trust.source_keys(), &this)?;
            Ok(!theirs.is_empty() && theirs.is_subset(&own_keys))
        })?;
    let (device_name, candidates) = read_candidates(staged_db, &source, checked_with_taken_over)?;
    let mut preview = MergePreview {
        backup_path: staged.path.to_string_lossy().into_owned(),
        backup_created_at: staged.manifest.created_at.clone(),
        device_id: source.clone(),
        device_name,
        new_sessions: 0,
        copies_here: 0,
        grown_sessions: 0,
        already_here: 0,
        newer_here: 0,
        removed_here: 0,
        running_there: 0,
        failing: 0,
        unknown_keys,
        first_merge: trust.first_merge(),
        known_through_others: trust.takes_registered().then_some(true),
        vouches_keys: trust.vouches_new_keys().then_some(true),
        records_trust: trust.adds_keys().then_some(true),
        vouched_now: 0,
        own_failing: 0,
        overlapping_manual: 0,
        conflicts: Vec::new(),
        games: Vec::new(),
    };
    let reads = Reads::of(staged_db)?;
    let (wanted, staying) = sort_candidates(db, candidates, &reads, &mut preview)?;
    let waiting = if automatic {
        Some(db.with_conn(|conn| merged_of(conn, &source))?.waiting)
    } else {
        None
    };
    let (mut sessions, left_out) = check_candidates(
        staged_db,
        &trust,
        wanted,
        staying,
        waiting.as_ref(),
        &mut preview,
    )?;
    drop_doubles(&mut sessions, &reads, &mut preview);
    count_copies(db, &sessions, &reads, &mut preview)?;
    let Coming {
        games,
        new_games,
        moved,
    } = games_coming(db, staged_db, &sessions)?;
    preview.games = games;
    preview.overlapping_manual = overlapping_manual(db, staged_db, &sessions)?;
    let relayed_keys = staged_db.with_conn(|conn| ledger::relayed_keys(conn, &this, &trust))?;
    let left_open =
        staged_db.with_conn(|conn| left_open(conn, &source, trust.source_keys(), &relayed_keys))?;
    Ok(Plan {
        preview,
        sessions,
        new_games,
        trust,
        head,
        key_entries,
        left_out,
        moved,
        relayed_keys,
        left_open,
    })
}

/// The open sessions of a phone's usage read in the backup in `staged`
/// that a restore brought back on their device: those of the backup's
/// own device `source` by its keys `source_keys`, and those of each device
/// whose ledger it relays by that device's keys among `relayed`, the
/// ledgers the merge takes in.
fn left_open(
    staged: &Connection,
    source: &str,
    source_keys: &HashSet<String>,
    relayed: &HashSet<String>,
) -> Result<BTreeSet<String>> {
    let mut left = copies::left_by_a_restore(staged, source, source_keys)?;
    for (device, keys) in ledger::devices_of(staged, relayed)? {
        if device != source {
            left.extend(copies::left_by_a_restore(staged, &device, &keys)?);
        }
    }
    Ok(left)
}

/// The sessions of other PCs in the backup, each with its event hashes, and
/// the name of the backup's PC. With `with_own`, also the sessions of this
/// PC, see `plan`. Read on the backup alone, so the tracker is not held up.
fn read_candidates(
    staged: &Database,
    source: &str,
    with_own: bool,
) -> Result<(Option<String>, Vec<Candidate>)> {
    let this = ledger::this_device()?;
    staged.with_conn(|conn| {
        refuse_unmergeable(conn, source, &this)?;
        let device_name = crate::db::repo::devices::clean_name_of(conn, source)?;
        let mut stmt = conn.prepare(
            "SELECT * FROM sessions WHERE device_id != ?1 OR ?2 ORDER BY started_at_wall",
        )?;
        let sessions = stmt
            .query_map(params![this, with_own], row_to_session)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut candidates = Vec::with_capacity(sessions.len());
        for session in sessions {
            let hashes = event_hashes(conn, &session.id)?;
            candidates.push((session, hashes));
        }
        Ok((device_name, candidates))
    })
}

/// How each session stands against this PC's copy: the ones to take in or to
/// vouch for now, and the ones that stay as they are here.
fn sort_candidates(
    db: &Database,
    candidates: Vec<Candidate>,
    reads: &Reads,
    preview: &mut MergePreview,
) -> Result<Sorted> {
    let mut wanted = Vec::new();
    let mut staying = Vec::new();
    let this = ledger::this_device()?;
    db.with_conn(|conn| {
        let left = ledger::left_by_takeover(conn, &this)?;
        for (session, theirs) in candidates {
            let ours = event_hashes(conn, &session.id)?;
            // This PC's own copy of its session always stays as it is, but
            // for one the PC it took over left running, which takes the end
            // it had there.
            if session.device_id == this && !ours.is_empty() && !left.contains(&session.id) {
                continue;
            }
            // A phone's usage read holds its play open while the game may
            // come back and only ever adds to it, so that comes in up to
            // where it was read. A tracker's session waits for its end.
            if session.ended_at_wall.is_none() && !reads.contains(&session.id) {
                preview.running_there += 1;
                continue;
            }
            if ledger::removed_here(conn, &session.id)? {
                preview.removed_here += 1;
                continue;
            }
            if ours.is_empty() && recorded_again(conn, &session, reads)? {
                preview.already_here += 1;
            } else if ours.is_empty() {
                wanted.push((session, Take::New, theirs));
            } else if ours == theirs {
                if unvouched_here(conn, &session.id)? {
                    wanted.push((session, Take::Vouch, theirs));
                } else {
                    preview.already_here += 1;
                }
            } else if theirs.starts_with(&ours) {
                let from_sequence = i64::try_from(ours.len()).unwrap_or(i64::MAX) + 1;
                wanted.push((session, Take::Grown { from_sequence }, theirs));
            } else if ours.starts_with(&theirs) {
                preview.newer_here += 1;
            } else {
                staying.push((session, "changed_on_both"));
            }
        }
        Ok(())
    })?;
    Ok((wanted, staying))
}

/// What tells apart the sessions of the backup a phone read from its usage
/// history: the app each was read for, the phone its start names, which
/// every install of Vaultime on that phone shares, its place on that
/// phone's timeline, and from and up to where it was read, as its events
/// say.
pub(super) struct Reads {
    reads: HashMap<String, Read>,
}

/// One session a phone read, as its start and its events say.
struct Read {
    /// When it began, as its start event says.
    start: String,
    package: String,
    phone_id: Option<String>,
    /// Up to where it was read, see `copies::read_end_column`.
    end: String,
    /// Where it began on its phone's timeline, see `copies::place_of`.
    place: Option<Place>,
}

impl Reads {
    fn of(staged: &Database) -> Result<Self> {
        staged.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT started.session_id,
                        COALESCE(json_extract(started.payload_json, '$.package'), ''),
                        json_extract(started.payload_json, '$.{PHONE_ID_FIELD}'),
                        {},
                        started.event_time_wall,
                        {}
                   FROM session_events AS started
                   JOIN sessions ON sessions.id = started.session_id
                  WHERE {READ_START}",
                copies::read_end_column(),
                copies::place_columns()
            ))?;
            let rows = stmt.query_map([], |row| {
                let started: String = row.get(4)?;
                let pinned: Option<String> = row.get(5)?;
                let read_clock: Option<String> = row.get(6)?;
                let place = wall_ms(&started).and_then(|start_ms| {
                    copies::place_of(pinned.as_deref(), read_clock.as_deref(), start_ms)
                });
                Ok((
                    row.get::<_, String>(0)?,
                    Read {
                        start: started,
                        package: row.get(1)?,
                        phone_id: row.get(2)?,
                        end: row.get(3)?,
                        place,
                    },
                ))
            })?;
            let reads = rows.collect::<rusqlite::Result<_>>().map_err(map_db)?;
            Ok(Self { reads })
        })
    }

    fn contains(&self, session_id: &str) -> bool {
        self.reads.contains_key(session_id)
    }

    /// The backup's session as a copy of a phone's play, with what it was
    /// read of, None for one no phone read or whose times do not read.
    fn copy(&self, session: &Session) -> Option<(PlayCopy, ReadOf)> {
        let read = self.reads.get(&session.id)?;
        Some((
            PlayCopy {
                id: session.id.clone(),
                device_id: session.device_id.clone(),
                start_ms: wall_ms(&read.start)?,
                end_ms: wall_ms(&read.end)?,
                open: session.ended_at_wall.is_none(),
                place: read.place,
            },
            ReadOf {
                package: read.package.clone(),
                device_id: session.device_id.clone(),
                phone_id: read.phone_id.clone(),
            },
        ))
    }
}

/// Whether two sessions no phone read are the same play written twice under
/// two ids: of the same device and game with the same start and end,
/// neither added by hand. Two sessions of a game that a PC whose clock was
/// set back recorded overlapping stay two. Copies of a phone's play go by
/// its timeline, see `copies::PlayCopy`.
fn same_play(one: &Session, other: &Session) -> bool {
    let (Some(one_end), Some(other_end)) = (&one.ended_at_wall, &other.ended_at_wall) else {
        return false;
    };
    one.id != other.id
        && one.device_id == other.device_id
        && one.game_id == other.game_id
        && one.started_at_wall == other.started_at_wall
        && one_end == other_end
        && one.integrity_status != integrity::STATUS_MANUAL
        && other.integrity_status != integrity::STATUS_MANUAL
        && one.started_at_wall < *one_end
}

/// Whether a session not here by its id is play here already under another
/// id, a sound session here that is the same, see `same_play`. A copy here
/// that fails its check never keeps a sound one out. Every copy of a phone's
/// play comes in byte for byte, and which counts where they meet follows
/// from the copies a device holds, see `copies::Rank`.
fn recorded_again(conn: &Connection, session: &Session, reads: &Reads) -> Result<bool> {
    if session.integrity_status == integrity::STATUS_MANUAL || reads.contains(&session.id) {
        return Ok(false);
    }
    let Some(ended) = session.ended_at_wall.as_deref() else {
        return Ok(false);
    };
    let mut stmt = conn.prepare_cached(
        "SELECT * FROM sessions
             WHERE device_id = ?1 AND game_id = ?2 AND id != ?3
               AND ended_at_wall IS NOT NULL AND started_at_wall = ?4 AND ended_at_wall = ?5",
    )?;
    let here = stmt
        .query_map(
            params![
                session.device_id,
                session.game_id,
                session.id,
                session.started_at_wall,
                ended
            ],
            row_to_session,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for here in here.iter().filter(|here| same_play(session, here)) {
        if integrity::validate_session_history(conn, here)?.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Leaves out new sessions of the backup that another of its new sessions
/// holds already: of two sessions no phone read that are the same, see
/// `same_play`, it keeps the sound one, else the one with the smaller id.
/// Copies of a phone's play all come in, see `recorded_again`.
fn drop_doubles(sessions: &mut Vec<Planned>, reads: &Reads, preview: &mut MergePreview) {
    let mut other_play: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for (index, planned) in sessions.iter().enumerate() {
        let session = &planned.session;
        if !matches!(planned.take, Take::New)
            || session.integrity_status == integrity::STATUS_MANUAL
            || reads.contains(&session.id)
        {
            continue;
        }
        other_play
            .entry((&session.device_id, &session.game_id))
            .or_default()
            .push(index);
    }
    let mut dropped = HashSet::new();
    for indexes in other_play.values() {
        for (at, &one) in indexes.iter().enumerate() {
            for &other in &indexes[at + 1..] {
                let (a, b) = (&sessions[one], &sessions[other]);
                if dropped.contains(&one)
                    || dropped.contains(&other)
                    || !same_play(&a.session, &b.session)
                {
                    continue;
                }
                let keep_one = (a.vouched, std::cmp::Reverse(&a.session.id))
                    > (b.vouched, std::cmp::Reverse(&b.session.id));
                dropped.insert(if keep_one { other } else { one });
            }
        }
    }
    for &index in &dropped {
        preview.new_sessions -= 1;
        preview.already_here += 1;
        preview.failing -= usize::from(!sessions[index].vouched);
    }
    let mut index = 0;
    sessions.retain(|_| {
        index += 1;
        !dropped.contains(&(index - 1))
    });
}

/// Counts the new sessions that are copies of a phone's play here apart from
/// the new ones, as they count once with the copies here, see
/// `copies::met_here`.
fn count_copies(
    db: &Database,
    sessions: &[Planned],
    reads: &Reads,
    preview: &mut MergePreview,
) -> Result<()> {
    let incoming: Vec<(PlayCopy, ReadOf)> = sessions
        .iter()
        .filter(|planned| matches!(planned.take, Take::New))
        .filter_map(|planned| reads.copy(&planned.session))
        .collect();
    if incoming.is_empty() {
        return Ok(());
    }
    let met = db.with_conn(|conn| copies::met_here(conn, &incoming))?;
    preview.new_sessions -= met.len();
    preview.copies_here += met.len();
    Ok(())
}

/// Whether this PC's copy of a session is sound but no pin of this PC
/// vouches for it, as after a merge whose keys it did not trust yet.
fn unvouched_here(conn: &Connection, session_id: &str) -> Result<bool> {
    let session = stored_session(conn, session_id).optional()?;
    Ok(match session {
        Some(session) => {
            integrity::validate_session_history(conn, &session)?.as_deref() == Some("not_in_ledger")
        }
        None => false,
    })
}

/// Sessions added by hand here that overlap where the play of a session
/// that comes in lies, see `extent::extent_until`, read from the backup's
/// record, up to its newest event for one still running there.
fn overlapping_manual(db: &Database, staged: &Database, sessions: &[Planned]) -> Result<usize> {
    let incoming: Vec<(i64, i64)> = staged.with_conn(|conn| {
        let mut extents = Vec::new();
        for planned in sessions
            .iter()
            .filter(|planned| !matches!(planned.take, Take::Vouch))
        {
            let session = &planned.session;
            let end = match session.ended_at_wall.as_deref() {
                Some(end) => wall_ms(end),
                None => extent::newest_event_ms(conn, &session.id)?,
            };
            if let Some(end) = end {
                extents.extend(extent::extent_until(conn, session, end)?);
            }
        }
        Ok(extents)
    })?;
    let manual: Vec<(String, String)> = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT started_at_wall, ended_at_wall FROM sessions
                 WHERE integrity_status = ?1 AND ended_at_wall IS NOT NULL AND runtime_ms > 0",
        )?;
        let rows = stmt.query_map([integrity::STATUS_MANUAL], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_db)
    })?;
    Ok(manual
        .iter()
        .filter_map(|(start, end)| wall_ms(start).zip(wall_ms(end)))
        .filter(|(start, end)| incoming.iter().any(|(from, to)| from < end && to > start))
        .count())
}

/// Until when an automatic merge leaves out `session`, which failed its
/// check with `problem`, if it does: a new one of a device this one trusts,
/// which came through the backup's device and so lacks that device's own
/// pins. That device's own backup brings it vouched, while the rest comes
/// in. It waits for a while after it ended, or from now for one a phone's
/// read holds open, or after this device first left it out, which `waiting`
/// notes, whichever came first, so a clock of its device that runs ahead
/// cannot stretch the wait. One that waited longer
/// comes in as any session that fails its check does, so the merge waits
/// for the player and says why.
fn waits_for_its_device(
    session: &Session,
    problem: Option<&str>,
    trust: &ledger::Trust,
    waiting: &BTreeMap<String, String>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if problem != Some("not_in_ledger") || !trust.relayed_from_trusted(&session.device_id) {
        return None;
    }
    let until = if let Some(noted) = waiting.get(&session.id) {
        instant(noted)?
    } else {
        let ended = match session.ended_at_wall.as_deref() {
            Some(ended) => instant(ended)?,
            None => now,
        };
        ended.min(now) + TimeDelta::seconds(RELAYED_SESSION_WAIT_SECS)
    };
    (until > now).then_some(until)
}

/// Checks each session that would come in with the keys that count for
/// the PC that recorded it. A new one that fails still comes in, unvouched,
/// unless an automatic merge, which brings what `waiting` noted, leaves it
/// out, see `waits_for_its_device`. Returns those apart, with until when
/// each waits. A grown one that fails leaves the copy here as it is, and
/// one here already that fails stays unvouched.
fn check_candidates(
    staged: &Database,
    trust: &ledger::Trust,
    wanted: Vec<(Session, Take, Hashes)>,
    staying: Vec<(Session, &'static str)>,
    waiting: Option<&BTreeMap<String, String>>,
    preview: &mut MergePreview,
) -> Result<(Vec<Planned>, BTreeMap<String, String>)> {
    let mut sessions = Vec::with_capacity(wanted.len());
    let mut left_out = BTreeMap::new();
    let now = Utc::now();
    staged.with_conn(|conn| {
        let mut stmt = conn.prepare_cached("SELECT title FROM games WHERE id = ?1")?;
        let mut conflict = |session: Session, reason: &str| -> Result<MergeConflict> {
            Ok(MergeConflict {
                game_title: stmt
                    .query_row([&session.game_id], |row| row.get(0))
                    .optional()?
                    .unwrap_or_default(),
                session_id: session.id,
                started_at_wall: session.started_at_wall,
                reason: reason.into(),
            })
        };
        for (session, reason) in staying {
            preview.conflicts.push(conflict(session, reason)?);
        }
        let this = ledger::this_device()?;
        for (session, take, hashes) in wanted {
            // A session this PC recorded before it was set up again counts
            // with the backup's PC's pins, as that PC checked it with the
            // keys this PC took over, and comes in only when it passes.
            let own = session.device_id == this;
            let keys = if own {
                trust.source_keys().clone()
            } else {
                trust.keys_for(&session.device_id)
            };
            let problem = integrity::validate_session_history_from(
                conn,
                &session,
                ledger::Viewpoint::Keys(&keys),
            )?;
            let vouched = problem.is_none();
            let until = waiting
                .filter(|_| matches!(take, Take::New))
                .and_then(|waiting| {
                    waits_for_its_device(&session, problem.as_deref(), trust, waiting, now)
                });
            if let Some(until) = until {
                left_out.insert(
                    session.id,
                    until.to_rfc3339_opts(SecondsFormat::Millis, true),
                );
                continue;
            }
            if own && !vouched {
                preview.own_failing += 1;
                continue;
            }
            match take {
                Take::Grown { .. } if !vouched => {
                    preview
                        .conflicts
                        .push(conflict(session, "update_fails_check")?);
                    continue;
                }
                Take::Grown { .. } => preview.grown_sessions += 1,
                Take::New => {
                    preview.new_sessions += 1;
                    preview.failing += usize::from(!vouched);
                }
                Take::Vouch if !vouched => {
                    preview.already_here += 1;
                    continue;
                }
                Take::Vouch => preview.vouched_now += 1,
            }
            sessions.push(Planned {
                session,
                take,
                vouched,
                hashes,
            });
        }
        Ok(())
    })?;
    Ok((sessions, left_out))
}

/// Refuses a backup of this PC, of a PC that keeps no ledger, and one whose
/// ledger of the key its PC signs with fails its check. An older key's
/// ledger that fails its check fails only the sessions it vouches for, as
/// after that PC went on under a new key.
fn refuse_unmergeable(staged: &Connection, source: &str, this: &str) -> Result<()> {
    let claimed = ledger::claimed_keys(staged, source)?;
    if source == this {
        let ours = ledger::own_keys()?;
        return Err(VaultimeError::Refused(
            if !claimed.is_empty() && claimed.is_disjoint(&ours) {
                concat!(
                    "This backup comes from a ",
                    any_device!(),
                    " that uses the same id as this one, so their sessions cannot be told apart."
                )
            } else {
                concat!(
                    "This backup comes from this ",
                    device!(),
                    ". Restore it to go back to it."
                )
            }
            .into(),
        ));
    }
    if claimed.is_empty() {
        return Err(VaultimeError::Refused(
            concat!(
                "The ",
                any_device!(),
                " this backup comes from keeps no ledger yet. Update Vaultime there and save a new backup."
            )
            .into(),
        ));
    }
    if !ledger::head_sound(staged, source)? {
        return Err(VaultimeError::Refused(
            concat!(
                "The ledger in this backup was changed outside Vaultime, so nothing can be merged from it. Start Vaultime on that ",
                any_device!(),
                " again, so its ledger goes on under a new key, then merge its next backup."
            )
            .into(),
        ));
    }
    Ok(())
}

/// The hash of each event of a session, in order.
pub(super) fn event_hashes(conn: &Connection, session_id: &str) -> Result<Hashes> {
    let mut stmt = conn.prepare_cached(
        "SELECT hash_self FROM session_events WHERE session_id = ?1 ORDER BY sequence",
    )?;
    let rows = stmt.query_map([session_id], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session one install on a phone read of one app, shown from `start`
    /// to `end` minutes past 20:00 and placed on the phone's timeline
    /// `since` minutes after 20:00 of its clock.
    fn part(id: &str, install: &str, (start, end): (i64, i64), since: i64) -> (Planned, Read) {
        const EVENING: i64 = 1_796_068_800_000;
        const MINUTE: i64 = 60_000;
        let at = |minutes: i64| {
            integrity::format_timestamp(
                DateTime::from_timestamp_millis(EVENING + minutes * MINUTE).unwrap(),
            )
        };
        let session = Session {
            id: id.into(),
            device_id: install.into(),
            game_id: format!("{install} game"),
            started_at_wall: at(start),
            ended_at_wall: Some(at(end)),
            integrity_status: integrity::STATUS_LOCAL.into(),
            ..Session::default()
        };
        let read = Read {
            start: at(start),
            package: "com.example.drift".into(),
            phone_id: Some("pixel".into()),
            end: at(end),
            place: Some(Place {
                boot: 4,
                since_boot_ms: (5 * 60 + since) * MINUTE,
            }),
        };
        let planned = Planned {
            session,
            take: Take::New,
            vouched: true,
            hashes: Vec::new(),
        };
        (planned, read)
    }

    /// The ids `drop_doubles` keeps of `parts`, given in the order `order`.
    fn kept(parts: &[(Planned, Read)], order: &[usize]) -> Vec<String> {
        let mut sessions = Vec::new();
        let mut reads = HashMap::new();
        for &index in order {
            let (planned, read) = &parts[index];
            reads.insert(
                planned.session.id.clone(),
                Read {
                    start: read.start.clone(),
                    package: read.package.clone(),
                    phone_id: read.phone_id.clone(),
                    end: read.end.clone(),
                    place: read.place,
                },
            );
            sessions.push(Planned {
                session: planned.session.clone(),
                take: Take::New,
                vouched: planned.vouched,
                hashes: Vec::new(),
            });
        }
        let mut preview = MergePreview {
            new_sessions: sessions.len(),
            failing: sessions.iter().filter(|planned| !planned.vouched).count(),
            ..MergePreview::default()
        };
        drop_doubles(&mut sessions, &Reads { reads }, &mut preview);
        assert_eq!(preview.new_sessions, sessions.len());
        let mut kept: Vec<String> = sessions
            .into_iter()
            .map(|planned| planned.session.id)
            .collect();
        kept.sort_unstable();
        kept
    }

    /// Every order of `count` items.
    fn orders(count: usize) -> Vec<Vec<usize>> {
        if count == 0 {
            return vec![Vec::new()];
        }
        let mut all = Vec::new();
        for order in orders(count - 1) {
            for at in 0..=order.len() {
                let mut order = order.clone();
                order.insert(at, count - 1);
                all.push(order);
            }
        }
        all
    }

    #[test]
    fn read_copies_all_come_in() {
        // Two installs on one phone read one play with the clock set back
        // five minutes at 20:30, and a third read it as one session. Which
        // copy counts follows from the copies a device holds.
        let parts = [
            part("b", "x", (25, 45), 30),
            part("d", "y", (25, 45), 30),
            part("c", "x", (0, 30), 0),
            part("a", "y", (0, 30), 0),
            part("e", "z", (0, 50), 0),
        ];
        for order in orders(parts.len()) {
            assert_eq!(kept(&parts, &order), ["a", "b", "c", "d", "e"], "{order:?}");
        }
    }

    #[test]
    fn trimmed_copy_keeps_read_span() {
        use crate::backup::testing::{MINUTE, Pc};
        use crate::db::repo::{corrections, sessions};
        use crate::tracking::usage::testing::{paused, resumed};
        const DRIFT: &str = "com.example.drift";
        const EVENING: i64 = 1_793_642_400_000;
        let at = |minutes: i64| EVENING + minutes * MINUTE;
        let phone = Pc::phone("phone");
        phone.pick(DRIFT);
        let evening = [resumed(at(0), DRIFT), paused(at(50), DRIFT)];
        assert_eq!(phone.read_usage(&evening, at(70)).sessions, 1);
        phone.act();
        let [read] = sessions::list_all_sessions(&phone.db)
            .unwrap()
            .try_into()
            .unwrap();
        let cut = integrity::format_timestamp(DateTime::from_timestamp_millis(at(20)).unwrap());
        let trimmed = corrections::trim_session(&phone.db, &read.id, &cut, "Fell asleep").unwrap();
        let reads = Reads::of(&phone.db).unwrap();
        let (copy, _) = reads.copy(&trimmed).unwrap();
        assert_eq!((copy.start_ms, copy.end_ms), (at(0), at(50)));
    }
}
