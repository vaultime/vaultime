// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::counting::{Clocks, apply_observation, parse_wall_timestamp, store_pending_flag};
use super::observe::observe_games;
use super::{ActiveSession, Front, GameObservation, Kept, Library, TrackingSettings};
use crate::constants::MISSED_TICKS_BEFORE_END;
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::sessions;
use crate::error::VaultimeError;
use crate::integrity;
use crate::platform::activity::{ActivitySnapshot, capture_activity_snapshot};
use crate::platform::process::RunningProcess;
use crate::tracking::live::LiveSessions;
use crate::tracking::seen::SeenPrograms;
use crate::tracking::timeline;
use chrono::{DateTime, Utc};
use log::{debug, error, info};
use std::collections::{HashMap, HashSet};

pub(super) fn poll_tick(
    db: &Database,
    device_id: &str,
    withheld: &HashSet<String>,
    live: &LiveSessions,
    kept: &mut Kept,
    seen: &mut SeenPrograms,
    active: &mut HashMap<String, ActiveSession>,
) -> crate::error::Result<()> {
    let looked = look(db, device_id, kept)?;
    act_on(db, device_id, withheld, live, seen, active, &looked);
    kept.library = Some(looked.library);
    Ok(())
}

/// What a tick saw, with the clocks read right after it, see `look`.
pub(super) struct Looked {
    library: Library,
    processes: Vec<RunningProcess>,
    activity: ActivitySnapshot,
    observed: HashMap<String, GameObservation>,
    clocks: Clocks,
}

/// Looks at the library, the running processes, the activity and which
/// games run, and reads the clocks right after, so the tick ends where the
/// games were seen. A wait for the database later in the tick, as while a
/// merge runs, then counts for a game only once the next tick sees it
/// still running. All clocks are read together, as reading them apart
/// would look like a clock change.
pub(super) fn look(
    db: &Database,
    device_id: &str,
    kept: &mut Kept,
) -> crate::error::Result<Looked> {
    kept.folders.expire();
    let library = Library::current(db, kept.library.take(), &mut kept.folders)?;
    let processes = kept.processes.refresh();
    // Vaultime itself always runs, so an empty list failed to load. Ending
    // every session on it would split them all.
    if processes.is_empty() {
        return Err(VaultimeError::Tracking(
            "the list of running processes came back empty".into(),
        ));
    }
    // Programs the player said are no game never count, whatever matches
    // them. They are recognized the way games are, through links and Wine.
    let processes: Vec<RunningProcess> = processes
        .into_iter()
        .filter(|process| !library.ignored.any(process))
        .collect();
    let activity = capture_activity_snapshot();
    let observed = observe_games(
        &library.games,
        &library.index,
        &processes,
        &activity,
        &mut kept.processes,
    );
    let clocks = Clocks::read().on_pc(device_id);
    Ok(Looked {
        library,
        processes,
        activity,
        observed,
        clocks,
    })
}

/// Acts on what a tick saw, `looked`: notes a program from a game folder in
/// front, asks for a look for new games when one no game of the library
/// runs, follows a game to its new version, starts a session for each game that began running, counts the
/// tick of those that run and ends those whose game is gone.
pub(super) fn act_on(
    db: &Database,
    device_id: &str,
    withheld: &HashSet<String>,
    live: &LiveSessions,
    seen: &mut SeenPrograms,
    active: &mut HashMap<String, ActiveSession>,
    looked: &Looked,
) {
    let Looked {
        library,
        processes,
        activity,
        observed,
        clocks,
    } = looked;
    let game_in_front = observed
        .values()
        .any(|observation| observation.front == Front::Shown);
    seen.note(db, processes, activity, game_in_front, &library.programs);
    seen.look_for_new(processes, |process| library.index.claims(process));
    library
        .updated
        .follow(db, processes, |process| library.index.claims(process));
    start_sessions(db, device_id, withheld, live, active, observed);
    count_running_sessions(
        db,
        live,
        active,
        observed,
        &library.settings,
        activity,
        clocks,
    );
    end_finished_sessions(db, live, active, observed, clocks);
    debug!(
        "poll tick: {} tracked, {} running, {} active sessions",
        library.games.len(),
        observed.values().filter(|state| state.is_running).count(),
        active.len(),
    );
}

/// Starts a session for each running game without one, but the games
/// `withheld`, which still have one open that did not close. Its live clock
/// starts at zero as of its start.
pub(super) fn start_sessions(
    db: &Database,
    device_id: &str,
    withheld: &HashSet<String>,
    live: &LiveSessions,
    active: &mut HashMap<String, ActiveSession>,
    observed_games: &HashMap<String, GameObservation>,
) {
    for (game_id, observation) in observed_games {
        if observation.is_running && !active.contains_key(game_id) && !withheld.contains(game_id) {
            let at = Clocks::read();
            let place = timeline::place(timeline::keys_now(device_id), at.since_boot_ms);
            match sessions::start_session(db, game_id, device_id, at.wall, place.as_ref()) {
                Ok(session) => {
                    info!("session started for game {game_id}: {}", session.id);
                    let active_session =
                        opened(session, game_id, &at, observation.front == Front::Shown);
                    live.update(
                        &active_session.session_id,
                        active_session.counters(),
                        active_session.last_wall_at,
                    );
                    active.insert(game_id.clone(), active_session);
                }
                Err(error) => {
                    error!("failed to start session for game {game_id}: {error}");
                }
            }
        }
    }
}

/// The running session `session` of `game_id`, with the clocks of its
/// start, `at`, read before the write that opened it, so its first tick
/// leaves out a wait to open it and a sleep during that wait. `in_front`
/// says whether the game had the window in front.
pub(super) fn opened(
    session: Session,
    game_id: &str,
    at: &Clocks,
    in_front: bool,
) -> ActiveSession {
    let mut active_session = ActiveSession::new(
        session.id,
        game_id.to_owned(),
        at.now,
        parse_wall_timestamp(&session.started_at_wall),
        session.integrity_status,
    );
    active_session.last_since_boot_ms = at.since_boot_ms;
    active_session.last_asleep_ms = at.asleep_ms;
    active_session.last_waited_ms = at.waited_ms;
    if in_front {
        active_session.last_foreground_at = Some(at.now);
    }
    active_session
}

/// Counts the tick of `clocks` for each session whose game runs. A session
/// whose game is missing keeps its counters and when they were counted.
pub(super) fn count_running_sessions(
    db: &Database,
    live: &LiveSessions,
    active: &mut HashMap<String, ActiveSession>,
    observed_games: &HashMap<String, GameObservation>,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    clocks: &Clocks,
) {
    // The counters show in the live views, so the library stays loaded.
    Database::live_writes(|| {
        count_each(
            db,
            live,
            active,
            observed_games,
            tracking_settings,
            activity_snapshot,
            clocks,
        );
    });
}

fn count_each(
    db: &Database,
    live: &LiveSessions,
    active: &mut HashMap<String, ActiveSession>,
    observed_games: &HashMap<String, GameObservation>,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    clocks: &Clocks,
) {
    for session in active.values_mut() {
        if let Some(observation) = observed_games.get(&session.game_id) {
            if !observation.is_running {
                continue;
            }

            let applied = apply_observation(
                db,
                session,
                *observation,
                tracking_settings,
                activity_snapshot,
                clocks,
            );
            live.update(
                &session.session_id,
                session.counters(),
                session.last_wall_at,
            );
            // One session that fails to store its tick holds up no other.
            if let Err(error) = applied {
                error!(
                    "failed to count a tick of session {}: {error}",
                    session.session_id
                );
            }
        }
    }
}

/// Ends the sessions of games that were missing for
/// `MISSED_TICKS_BEFORE_END` ticks in a row, as of the first of them. A
/// session the database fails to close stays to be ended on the next tick,
/// as long as its row is still open.
pub(super) fn end_finished_sessions(
    db: &Database,
    live: &LiveSessions,
    active: &mut HashMap<String, ActiveSession>,
    observed_games: &HashMap<String, GameObservation>,
    clocks: &Clocks,
) {
    let mut finished = Vec::new();
    for (game_id, session) in active.iter_mut() {
        let running = observed_games
            .get(game_id)
            .is_some_and(|observation| observation.is_running);
        if running {
            session.missed_ticks = 0;
            session.missing_since = None;
            continue;
        }
        session.missed_ticks += 1;
        if session.missing_since.is_none() {
            session.missing_since = Some(session.end_at(clocks));
        }
        if session.missed_ticks >= MISSED_TICKS_BEFORE_END {
            finished.push(game_id.clone());
        }
    }

    for game_id in finished {
        let Some(session) = active.get_mut(&game_id) else {
            continue;
        };
        let ended_at = session
            .missing_since
            .unwrap_or_else(|| session.end_at(clocks));
        if end_active_session(db, live, session, ended_at) {
            active.remove(&game_id);
        } else if !still_open(db, session) {
            live.remove(&session.session_id);
            active.remove(&game_id);
        }
    }
}

/// Closes a session with the counters of its last counted tick, as of
/// `ended_at`, flagged first when a flag is still pending. Returns whether
/// it closed.
pub(super) fn end_active_session(
    db: &Database,
    live: &LiveSessions,
    session: &mut ActiveSession,
    ended_at: DateTime<Utc>,
) -> bool {
    let fields = session.last_checkpoint_fields;
    let ended = store_pending_flag(
        db,
        session,
        session.runtime_ms,
        fields.wall_elapsed_ms,
        fields.drift_ms,
        session.last_wall_at,
    )
    .and_then(|_| {
        sessions::end_session_at(
            db,
            &session.session_id,
            (session.runtime_ms, session.active_ms, session.idle_ms),
            &session.integrity_status,
            &integrity::format_timestamp(ended_at),
        )
    });
    match ended {
        Ok(_) => {
            live.remove(&session.session_id);
            info!(
                "session ended for game {}: {} (runtime={}ms active={}ms idle={}ms)",
                session.game_id,
                session.session_id,
                session.runtime_ms,
                session.active_ms,
                session.idle_ms
            );
            true
        }
        Err(error) => {
            error!(
                "failed to end session {} for game {}: {error}",
                session.session_id, session.game_id
            );
            false
        }
    }
}

/// Whether the database may still hold the session open, so ending it is
/// worth another try. A session removed or closed meanwhile is not. One the
/// database cannot even read is tried again, as letting it go would leave
/// its row open until the next start.
fn still_open(db: &Database, session: &ActiveSession) -> bool {
    match db.with_conn(|conn| {
        sessions::stored_session(conn, &session.session_id).map_err(crate::db::repo::map_db)
    }) {
        Ok(stored) => stored.ended_at_wall.is_none(),
        Err(VaultimeError::NotFound(_)) => false,
        Err(_) => true,
    }
}
