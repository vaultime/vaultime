// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{ActiveSession, Front, GameObservation, TrackingSettings};
use crate::constants::{
    CHECKPOINT_INTERVAL, CLOCK_DRIFT_PPM, CLOCK_OFFSET_MAX_MS, CLOCK_STEP_RECORD_MS,
    FOREGROUND_GRACE, MAX_TICK_GAP_MS, PAUSE_SYNC_WINDOW_MS, PER_MILLION, POLL_INTERVAL,
    SUSPEND_DETECT_MS,
};
use crate::db::connection::Database;
use crate::db::repo::sessions;
use crate::db::repo::sessions::{Checkpoint, ClockStep, Flag, Pause};
use crate::integrity;
use crate::platform;
use crate::platform::activity::{ActivitySnapshot, IdleTime};
use crate::tracking::timeline::{self, Place};
use chrono::{DateTime, Utc};
use log::{error, warn};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// The clocks of one tick, read at the same moment, and how long the
/// tracker had waited for the database until then.
pub(super) struct Clocks {
    pub(super) now: Instant,
    pub(super) wall: DateTime<Utc>,
    /// The time since boot by the clock that counts through sleep, which
    /// nothing steps like the wall clock.
    pub(super) since_boot_ms: Option<i64>,
    /// How long the PC had slept since boot.
    pub(super) asleep_ms: Option<i64>,
    /// How long the tracker's thread had waited for the database in all.
    pub(super) waited_ms: i64,
    /// The keys of this start of the PC and of its machine, see
    /// `timeline::Keys`, worked out once an event of the tick asks for
    /// them, None where the system does not name its start, the id of the
    /// machine does not read or the clocks are of no PC.
    pub(super) boot: OnceCell<Option<timeline::Keys>>,
    /// The PC whose start `boot` names, see `on_pc`.
    pub(super) device_id: Option<String>,
}

impl Clocks {
    pub(super) fn read() -> Self {
        Self {
            now: Instant::now(),
            wall: Utc::now(),
            since_boot_ms: platform::clock::since_boot_ms(),
            asleep_ms: platform::clock::asleep_ms(),
            waited_ms: waited_for_database_ms(),
            boot: OnceCell::new(),
            device_id: None,
        }
    }

    /// The clocks of the PC `device_id`, so the events a tick writes say
    /// where they lie on its timeline.
    pub(super) fn on_pc(mut self, device_id: &str) -> Self {
        self.device_id = Some(device_id.to_owned());
        self
    }

    /// Where `since_boot_ms`, a reading of the clock that counts through
    /// sleep in this start, lies on the PC's timeline.
    fn place(&self, since_boot_ms: Option<i64>) -> Option<Place> {
        let keys = self
            .boot
            .get_or_init(|| self.device_id.as_deref().and_then(timeline::keys_now));
        timeline::place(keys.clone(), since_boot_ms)
    }
}

/// What the wall clock drifted in a pause left out, as time sync may set it
/// right soon after, see `PAUSE_SYNC_WINDOW_MS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_field_names, reason = "each field names its unit")]
pub(super) struct PauseDrift {
    /// The steps of the wall clock no event noted since the pause began, the
    /// pause's own first, with their signs, so a sync that undoes them adds
    /// up to nothing. Those of the pause before go on in it where it began
    /// while time sync might still set the clock right for that one.
    pub(super) unnoted_ms: i64,
    /// How long the pause lasted by the clock that counts through sleep,
    /// with the pause before where it goes on with that one's steps, as
    /// what it may drift grows with it, see `drift_allowed_ms`.
    pub(super) span_ms: i64,
    /// Until when time sync may set it right, by the clock that counts
    /// through sleep.
    pub(super) until_ms: i64,
}

/// The steps of the wall clock a session noted moved its clock back or
/// ahead past `CLOCK_OFFSET_MAX_MS` in all.
pub(super) const REASON_CLOCK_SET_BACK: &str = "clock_set_back";
pub(super) const REASON_CLOCK_SET_AHEAD: &str = "clock_set_ahead";
/// The monotonic clock ran ahead of the clock that counts through sleep,
/// which counts all it counts, so no second clock confirms that time.
pub(super) const REASON_MONOTONIC_JUMPED: &str = "monotonic_clock_jumped";

/// How long this thread had waited for the database connection in all.
pub(super) fn waited_for_database_ms() -> i64 {
    Database::lock_waited().as_millis() as i64
}

/// The time between two ticks on each clock, in milliseconds.
pub(super) struct ElapsedMs {
    pub(super) mono: i64,
    pub(super) wall: i64,
    /// By the clock that counts through sleep, None where it does not read
    /// or went back.
    pub(super) since_boot: Option<i64>,
    /// How long the PC slept, None where the system does not say.
    pub(super) slept: Option<i64>,
    /// How long the tracker waited for the database meanwhile.
    pub(super) waited: i64,
}

impl ElapsedMs {
    /// Whether the PC slept in between, so the time is skipped, not counted.
    /// The sleep clock tells where the system has one, and a step of the
    /// wall clock is checked like any other. Without it, any long stretch is
    /// taken as a sleep. A long stretch the tracker did not spend waiting
    /// for the database is one everywhere, as a standby that no clock tells,
    /// like the Modern Standby of Windows, freezes the tracker anywhere. A
    /// tick that only waited for the database, as during a long merge,
    /// counts in full.
    pub(super) fn is_gap(&self) -> bool {
        self.mono - self.waited > MAX_TICK_GAP_MS
            || match self.slept {
                Some(slept) => slept > SUSPEND_DETECT_MS,
                None => self.is_long(),
            }
    }

    /// Whether more time passed than a tick takes, so a game may have ended
    /// unseen in between: on the monotonic clock or the clock that counts
    /// through sleep, or where that does not read, on the wall clock.
    pub(super) fn is_long(&self) -> bool {
        self.mono.max(self.since_boot.unwrap_or(self.wall)) > MAX_TICK_GAP_MS
    }

    /// The time that really passed: by the clock that counts through sleep,
    /// or where that does not read, by the monotonic clock.
    pub(super) fn reference(&self) -> i64 {
        self.since_boot.unwrap_or(self.mono)
    }
}

pub(super) fn apply_observation(
    db: &Database,
    session: &mut ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    clocks: &Clocks,
) -> crate::error::Result<()> {
    let (now, current_wall) = (clocks.now, clocks.wall);
    let elapsed = session.elapsed(clocks);
    // As of the capture that saw them, so a wait for the database after it
    // does not stretch the grace that follows them. The CPU use measured
    // across a pause may be from before it, so it proves nothing after it.
    if observation.front == Front::Shown {
        session.last_foreground_at = Some(activity_snapshot.captured_at);
    }

    if observation.has_process_activity && !elapsed.is_gap() {
        session.last_signal_at = activity_snapshot.captured_at;
    }

    let delta_ms = elapsed.mono;
    if delta_ms <= 0 {
        return Ok(());
    }

    // The clocks move on only once the checkpoint, gap, step or flag before
    // them was stored, so a tick whose write fails is taken again in full by
    // the next one. A flag it found stays pending until stored, as the
    // retaken tick may hold too small a part to find it again.
    if elapsed.is_gap() {
        return leave_out_pause(db, session, &elapsed, clocks);
    }
    if elapsed
        .since_boot
        .is_some_and(|since_boot| delta_ms - since_boot > SUSPEND_DETECT_MS)
    {
        session.pending_flag.get_or_insert(REASON_MONOTONIC_JUMPED);
    }
    let unnoted_ms = note_clock_step(db, session, &elapsed, clocks)?;

    let parts = tick_parts(
        session,
        observation,
        tracking_settings,
        activity_snapshot,
        delta_ms,
    );
    // Each part counts as a tick of its own that ends where the next begins,
    // the last one at the clocks of this tick. A step of the wall clock too
    // small to note shows in the last part, as when it happened is not known.
    let count = parts.len();
    for (index, (active, part_ms)) in parts.into_iter().enumerate() {
        let last = index + 1 == count;
        let part_end = if last {
            (now, current_wall)
        } else {
            (
                session.last_tick_at + Duration::from_millis(part_ms.unsigned_abs()),
                (session.last_wall_at + chrono::Duration::milliseconds(part_ms)).min(current_wall),
            )
        };
        count_part(
            db,
            session,
            active,
            part_ms,
            part_end,
            clocks,
            last.then_some(unnoted_ms),
        )?;
    }
    // A step left as drift adds to what the pause before drifted.
    if let Some(pause) = session.pause_drift.as_mut() {
        pause.unnoted_ms = pause.unnoted_ms.saturating_add(unnoted_ms);
    }
    if let Some(last_input) = activity_snapshot.idle.last_input() {
        session.last_input_at = Some(last_input);
    }
    Ok(())
}

/// Leaves out a pause between ticks, as a sleep, with the step of the wall
/// clock inside it where the clock that counts through sleep measured the
/// pause and the step passes what the pause may drift, see
/// `drift_allowed_ms`, and the flag when that step moves the session's
/// clock past `CLOCK_OFFSET_MAX_MS`. A pause that begins while time sync
/// might still set the clock right for the pause before goes on with what
/// that one drifted unnoted and how long it lasted, as one sync sets the
/// clock right for both. A smaller step adds up with the others no event noted. The
/// checkpoint before it goes first, on the clock before it, and the time
/// after it counts from the tick of `clocks`.
fn leave_out_pause(
    db: &Database,
    session: &mut ActiveSession,
    elapsed: &ElapsedMs,
    clocks: &Clocks,
) -> crate::error::Result<()> {
    let previous_wall = session.last_wall_at;
    save_checkpoint(db, session, previous_wall, clocks.now, clocks)?;
    let before = session.pause_drift.filter(|pause| {
        session
            .last_since_boot_ms
            .is_some_and(|began| began <= pause.until_ms)
    });
    let measured = elapsed
        .since_boot
        .map(|since_boot| (elapsed.wall - since_boot, since_boot));
    let step_ms = measured
        .filter(|&(step_ms, since_boot)| drifts_past(step_ms, since_boot, before))
        .map(|(step_ms, _)| step_ms);
    let unnoted_ms = measured.map_or(0, |(step_ms, _)| step_ms) - step_ms.unwrap_or(0);
    let offset_ms = session.clock_offset_ms + step_ms.unwrap_or(0);
    // How long it really lasted, or by the wall clock where nothing else
    // measured it.
    let paused_ms = session.paused_ms + elapsed.since_boot.unwrap_or(elapsed.wall.max(0));
    let flag = clock_flag(session, offset_ms, clocks.wall, paused_ms);
    let pause = Pause {
        wall_ms: elapsed.wall,
        monotonic_ms: elapsed.mono,
        since_boot_ms: elapsed.since_boot,
        place: clocks.place(clocks.since_boot_ms),
        clock_step_ms: step_ms,
    };
    sessions::record_tracking_gap(
        db,
        &session.session_id,
        session.runtime_ms,
        &pause,
        clocks.wall,
        flag.as_ref(),
    )?;
    // What the game did before the pause lies before it, also where the
    // monotonic clock left the pause out, as on Linux and macOS.
    let (began, left_out) = (
        session.last_tick_at,
        elapsed
            .since_boot
            .map_or(0, |since_boot| since_boot - elapsed.mono),
    );
    let left_out = Duration::from_millis(left_out.max(0).unsigned_abs());
    let before_pause = |at: Instant| {
        if at <= began {
            at.checked_sub(left_out).unwrap_or(at)
        } else {
            at
        }
    };
    session.last_signal_at = before_pause(session.last_signal_at);
    if let Some(at) = session.last_foreground_at {
        session.last_foreground_at = Some(before_pause(at));
    }
    session.last_tick_at = clocks.now;
    session.last_wall_at = clocks.wall;
    session.last_since_boot_ms = clocks.since_boot_ms;
    session.last_asleep_ms = clocks.asleep_ms;
    session.last_waited_ms = clocks.waited_ms;
    session.paused_ms = paused_ms;
    session.clock_offset_ms = offset_ms;
    session.unnoted_step_ms += unnoted_ms;
    // Time sync may set the clock right for the pause soon after it.
    session.pause_drift = measured
        .zip(clocks.since_boot_ms)
        .map(|((_, since_boot), now)| {
            let (drifted_ms, span_ms) =
                before.map_or((0, 0), |pause| (pause.unnoted_ms, pause.span_ms));
            PauseDrift {
                unnoted_ms: drifted_ms.saturating_add(unnoted_ms),
                span_ms: span_ms.saturating_add(since_boot),
                until_ms: now.saturating_add(PAUSE_SYNC_WINDOW_MS),
            }
        });
    if flag.is_some() {
        mark_flagged(db, session);
    }
    // Input before a sleep tells nothing of the time after it.
    session.last_input_at = None;
    Ok(())
}

/// Notes a step of the wall clock in the tick `elapsed` measures, against
/// the clock that counts through sleep, or the monotonic clock where that
/// does not read, see `step_to_note`. It goes in one write with the
/// checkpoint before it, on the clock before it, and with the flag when the
/// steps the session noted move its clock past `CLOCK_OFFSET_MAX_MS` in all.
/// The rest of the tick counts on the new clock. Returns the step it leaves
/// in the tick.
fn note_clock_step(
    db: &Database,
    session: &mut ActiveSession,
    elapsed: &ElapsedMs,
    clocks: &Clocks,
) -> crate::error::Result<i64> {
    let span_ms = elapsed.reference();
    let step_ms = elapsed.wall - span_ms;
    let since_start_ms = session.runtime_ms + session.paused_ms + span_ms;
    let pause = session.pause_drift.filter(|pause| {
        clocks
            .since_boot_ms
            .is_some_and(|now| now <= pause.until_ms)
    });
    let Some(noted_ms) = step_to_note(
        step_ms,
        span_ms,
        pause,
        session.unnoted_step_ms,
        since_start_ms,
    ) else {
        return Ok(step_ms);
    };
    let offset_ms = session.clock_offset_ms + noted_ms;
    // The last counted tick as the new clock shows it. Steps noted before
    // as they added up moved the clock at their own ticks already.
    let wall_after = session.last_wall_at + chrono::Duration::milliseconds(step_ms);
    let flag = clock_flag(session, offset_ms, wall_after, session.paused_ms);
    let before = session
        .has_unsaved_time()
        .then_some(session.last_checkpoint_fields);
    // Where the last counted tick lies, as the step goes in as of it.
    let step = ClockStep {
        wall_after,
        step_ms: noted_ms,
        monotonic_ms: elapsed.mono,
        since_boot_ms: elapsed.since_boot,
        slept_ms: elapsed.slept,
        offset_ms,
        place: clocks.place(session.last_since_boot_ms),
    };
    sessions::record_clock_step(
        db,
        &session.session_id,
        session.runtime_ms,
        before.as_ref().map(|checkpoint| {
            (
                checkpoint,
                session.integrity_status.as_str(),
                session.last_wall_at,
            )
        }),
        &step,
        flag.as_ref(),
    )?;
    if let Some(checkpoint) = before {
        session.stored = checkpoint;
        session.stored_at = clocks.now;
    }
    session.last_wall_at = wall_after;
    session.clock_offset_ms = offset_ms;
    session.unnoted_step_ms += step_ms - noted_ms;
    // Steps that added up went in with it, what the pause drifted too.
    if noted_ms != step_ms
        && let Some(pause) = session.pause_drift.as_mut()
    {
        pause.unnoted_ms = 0;
    }
    if flag.is_some() {
        mark_flagged(db, session);
    }
    Ok(0)
}

/// How much of a tick's step of the wall clock a session notes: `step_ms`
/// alone once it passes what the tick, `span_ms` long, may drift, and soon
/// after a pause, `pause`, once it and what that pause drifted unnoted pass
/// what the pause and the tick may drift, so a sync that sets the clock
/// right for the pause moves nothing, else with `unnoted_ms`, the smaller
/// steps since its start that no event noted, once they add up past what
/// its time so far, `since_start_ms`, may drift, as many small steps move
/// its clock as far as one large one. None leaves the step to add up.
pub(super) fn step_to_note(
    step_ms: i64,
    span_ms: i64,
    pause: Option<PauseDrift>,
    unnoted_ms: i64,
    since_start_ms: i64,
) -> Option<i64> {
    if drifts_past(step_ms, span_ms, pause) {
        return Some(step_ms);
    }
    let added_up = unnoted_ms + step_ms;
    (added_up.unsigned_abs() > drift_allowed_ms(since_start_ms)).then_some(added_up)
}

/// Whether `step_ms` in a tick or a pause `span_ms` long passes what that
/// may drift, and soon after a pause, `pause`, whether it and what that
/// pause drifted unnoted pass what the pause and the span may drift.
fn drifts_past(step_ms: i64, span_ms: i64, pause: Option<PauseDrift>) -> bool {
    match pause {
        Some(pause) => {
            pause.unnoted_ms.saturating_add(step_ms).unsigned_abs()
                > drift_allowed_ms(pause.span_ms).saturating_add(drift_allowed_ms(span_ms))
        }
        None => step_ms.unsigned_abs() > drift_allowed_ms(span_ms),
    }
}

/// How far the wall clock may move apart from the clock that counts through
/// sleep in `span_ms` without a step: `CLOCK_STEP_RECORD_MS` and
/// `CLOCK_DRIFT_PPM` of the span, as time sync sets the wall clock right and
/// not that clock.
pub(super) fn drift_allowed_ms(span_ms: i64) -> u64 {
    let drift_ms = span_ms.max(0).saturating_mul(CLOCK_DRIFT_PPM) / PER_MILLION;
    CLOCK_STEP_RECORD_MS.saturating_add(drift_ms).unsigned_abs()
}

/// Why a session turns Suspicious once the steps it noted move its clock
/// `offset_ms` in all: past `CLOCK_OFFSET_MAX_MS`, back or ahead by its sign.
/// None within it.
pub(super) fn clock_reason(offset_ms: i64) -> Option<&'static str> {
    if offset_ms.unsigned_abs() <= CLOCK_OFFSET_MAX_MS.unsigned_abs() {
        return None;
    }
    Some(if offset_ms < 0 {
        REASON_CLOCK_SET_BACK
    } else {
        REASON_CLOCK_SET_AHEAD
    })
}

/// The flag due once the steps `session` noted move its clock `offset_ms`
/// in all, see `clock_reason`, dated `at` with its pauses as `paused_ms`.
/// None for a session flagged before, which stays Suspicious anyway.
fn clock_flag(
    session: &ActiveSession,
    offset_ms: i64,
    at: DateTime<Utc>,
    paused_ms: i64,
) -> Option<Flag<'static>> {
    let reason = clock_reason(offset_ms)?;
    if session.integrity_status == integrity::STATUS_SUSPICIOUS {
        return None;
    }
    let wall_elapsed_ms = at
        .signed_duration_since(session.started_at_wall)
        .num_milliseconds()
        .max(0);
    Some(Flag {
        reason,
        at,
        wall_elapsed_ms,
        drift_ms: wall_elapsed_ms - paused_ms - session.runtime_ms,
        offset_ms: Some(offset_ms),
    })
}

/// Counts `part_ms` as active or idle time that ended at `(now, wall)`, a
/// part of the tick of `clocks`. The last part comes with the step of the
/// wall clock the tick left unnoted, `unnoted_step`.
fn count_part(
    db: &Database,
    session: &mut ActiveSession,
    active: bool,
    part_ms: i64,
    (now, current_wall): (Instant, DateTime<Utc>),
    clocks: &Clocks,
    unnoted_step: Option<i64>,
) -> crate::error::Result<()> {
    // The time between two checkpoints stays all active or all idle.
    if session
        .last_tick_active
        .is_some_and(|was_active| was_active != active)
    {
        let previous_wall = session.last_wall_at;
        save_checkpoint(db, session, previous_wall, now, clocks)?;
    }
    let runtime_ms = session.runtime_ms + part_ms;
    let wall_elapsed_ms = current_wall
        .signed_duration_since(session.started_at_wall)
        .num_milliseconds()
        .max(0);
    let drift_ms = wall_elapsed_ms - session.paused_ms - runtime_ms;
    let flagged = store_pending_flag(
        db,
        session,
        runtime_ms,
        wall_elapsed_ms,
        drift_ms,
        current_wall,
    )?;

    // Only whole milliseconds count, so the rest stays for the next tick
    // and steps measured against the monotonic clock never pile up.
    session.last_tick_at += Duration::from_millis(part_ms.unsigned_abs());
    session.last_wall_at = current_wall;
    // The sleep, the wait and the step left unnoted move on with the last
    // part only, so a write that fails before it leaves the rest of the
    // tick to the next one with the wait that explains it, which measures
    // the same step again. The clock that counts through sleep moves with
    // the parts before it, as the monotonic clock does.
    if let Some(unnoted_ms) = unnoted_step {
        session.last_since_boot_ms = clocks.since_boot_ms;
        session.last_asleep_ms = clocks.asleep_ms;
        session.last_waited_ms = clocks.waited_ms;
        session.unnoted_step_ms += unnoted_ms;
    } else {
        session.last_since_boot_ms = session.last_since_boot_ms.map(|ms| ms + part_ms);
    }
    session.last_tick_active = Some(active);

    session.runtime_ms = runtime_ms;
    if active {
        session.active_ms += part_ms;
    } else {
        session.idle_ms += part_ms;
    }
    session.last_checkpoint_fields = Checkpoint {
        runtime_ms,
        active_ms: session.active_ms,
        idle_ms: session.idle_ms,
        wall_elapsed_ms,
        drift_ms,
    };

    if flagged || now.saturating_duration_since(session.stored_at) >= CHECKPOINT_INTERVAL {
        save_checkpoint(db, session, current_wall, now, clocks)?;
    }
    Ok(())
}

/// The active and idle parts of a tick of `delta_ms`, in their order. A tick
/// no longer than the idle threshold and one poll interval counts as a
/// whole, by how it ends, as every tick at the lowest threshold is longer
/// than the threshold alone. A longer one, as when the tracker waited on the
/// database, holds input that the idle time read at its end cannot tell. So
/// it counts as active only up to the threshold after the inputs known, the
/// last one before it and the one read at its end, and idle elsewhere. Where
/// the game's window does not count, or the idle time at its end does not
/// prove that no input came after it, it counts as a whole, but for the
/// grace after the game was last seen in front, which may run out within
/// it, see `grace_part`.
pub(super) fn tick_parts(
    session: &ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    delta_ms: i64,
) -> Vec<(bool, i64)> {
    let last_input = activity_snapshot.idle.last_input();
    let tick_at = session.last_tick_at + Duration::from_millis(delta_ms.unsigned_abs());
    let threshold_ms = tracking_settings.idle_threshold.as_millis() as i64;
    let split = delta_ms > threshold_ms + POLL_INTERVAL.as_millis() as i64
        && activity_snapshot.idle.is_read()
        && window_counts(
            session,
            observation,
            tracking_settings,
            activity_snapshot,
            tick_at,
        );
    if !split {
        let active = should_count_as_active(
            session,
            observation,
            tracking_settings,
            activity_snapshot,
            tick_at,
        );
        if !active
            && let Some(active_ms) = grace_part(
                session,
                observation,
                tracking_settings,
                activity_snapshot,
                tick_at,
            )
            .filter(|&active_ms| active_ms < delta_ms)
        {
            return vec![(true, active_ms), (false, delta_ms - active_ms)];
        }
        return vec![(active, delta_ms)];
    }
    // Where each input's active time lies, in milliseconds since the tick
    // before, cut to this tick.
    let start = session.last_tick_at;
    let offset = |at: Instant| match at.checked_duration_since(start) {
        Some(after) => after.as_millis() as i64,
        None => -(start.duration_since(at).as_millis() as i64),
    };
    let covered: Vec<(i64, i64)> = [session.last_input_at, last_input]
        .into_iter()
        .flatten()
        .map(|input| {
            let input = offset(input);
            (
                input.clamp(0, delta_ms),
                (input + threshold_ms).clamp(0, delta_ms),
            )
        })
        .filter(|(from, to)| from < to)
        .collect();
    let mut bounds: Vec<i64> = covered.iter().flat_map(|&(from, to)| [from, to]).collect();
    bounds.extend([0, delta_ms]);
    bounds.sort_unstable();
    bounds.dedup();
    let mut parts: Vec<(bool, i64)> = Vec::new();
    for pair in bounds.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let active = covered
            .iter()
            .any(|&(start, end)| start <= from && to <= end);
        match parts.last_mut() {
            Some((kind, ms)) if *kind == active => *ms += to - from,
            _ => parts.push((active, to - from)),
        }
    }
    parts
}

/// The active part, in milliseconds from its start, of a tick that ends at
/// `tick_at` with the game no longer counting, where the grace after the
/// capture that last saw it in front ran out within the tick. When the game
/// left the front is not known, so the grace runs from that capture. A tick
/// counted by its end alone would cut the grace short by up to a poll
/// interval, as it ends a little more than a poll interval after the one
/// before.
fn grace_part(
    session: &ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    tick_at: Instant,
) -> Option<i64> {
    if !activity_snapshot.foreground_supported {
        return None;
    }
    let grace_end = session.last_foreground_at?.checked_add(FOREGROUND_GRACE)?;
    let active_ms = grace_end
        .checked_duration_since(session.last_tick_at)?
        .as_millis() as i64;
    (grace_end < tick_at
        && active_ms > 0
        && should_count_as_active(
            session,
            observation,
            tracking_settings,
            activity_snapshot,
            grace_end,
        ))
    .then_some(active_ms)
}

/// Flags the session Suspicious for the reason a clock check left pending,
/// with the counters and clocks given, dated `at`. Returns whether it stored
/// a flag. A failed write keeps the reason pending.
pub(super) fn store_pending_flag(
    db: &Database,
    session: &mut ActiveSession,
    runtime_ms: i64,
    wall_elapsed_ms: i64,
    drift_ms: i64,
    at: DateTime<Utc>,
) -> crate::error::Result<bool> {
    let Some(reason) = session.pending_flag else {
        return Ok(false);
    };
    if session.integrity_status == integrity::STATUS_SUSPICIOUS {
        session.pending_flag = None;
        return Ok(false);
    }
    let flag = Flag {
        reason,
        at,
        wall_elapsed_ms,
        drift_ms,
        offset_ms: None,
    };
    sessions::flag_session_suspicious(db, &session.session_id, runtime_ms, &flag)?;
    mark_flagged(db, session);
    Ok(true)
}

/// Notes that the session's flag is stored, which settles any pending one.
fn mark_flagged(db: &Database, session: &mut ActiveSession) {
    session.pending_flag = None;
    session.integrity_status = integrity::STATUS_SUSPICIOUS.into();
    // Its trust label shows in the library too.
    db.bump_revision();
}

/// Stores the counters as of the last counted tick, which happened at
/// `wall`, and where it lies on the PC's timeline in the start of
/// `clocks`, unless the database has them already, as of `now`.
pub(super) fn save_checkpoint(
    db: &Database,
    session: &mut ActiveSession,
    wall: DateTime<Utc>,
    now: Instant,
    clocks: &Clocks,
) -> crate::error::Result<()> {
    if !session.has_unsaved_time() {
        return Ok(());
    }
    let checkpoint = session.last_checkpoint_fields;
    sessions::record_placed_checkpoint(
        db,
        &session.session_id,
        &checkpoint,
        &session.integrity_status,
        wall,
        clocks.place(session.last_since_boot_ms).as_ref(),
    )?;
    session.stored = checkpoint;
    session.stored_at = now;
    Ok(())
}

pub(super) fn should_count_as_active(
    session: &ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    now: Instant,
) -> bool {
    !away_by_input(
        session,
        observation,
        tracking_settings,
        activity_snapshot,
        now,
    ) && window_counts(
        session,
        observation,
        tracking_settings,
        activity_snapshot,
        now,
    )
}

/// Whether the player counts as away by the time since the last input, or
/// by the game's CPU use where that does not read.
fn away_by_input(
    session: &ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    now: Instant,
) -> bool {
    let threshold = tracking_settings.idle_threshold;
    let idle_for = |at: Instant| now.saturating_duration_since(at);
    match activity_snapshot.idle {
        IdleTime::Read(at) => idle_for(at) >= threshold,
        // A read that failed or saw some windows only, which still proves
        // recent input.
        IdleTime::AtMost(at) if idle_for(at) < threshold => false,
        // Else the game's CPU use stands in, as where no idle time reads.
        IdleTime::AtMost(_) | IdleTime::Unknown => {
            !observation.has_process_activity
                && now.saturating_duration_since(session.last_signal_at) >= threshold
        }
    }
}

/// Whether the game counts as played by where its window is, or by its CPU
/// use where the window in front does not read.
fn window_counts(
    session: &ActiveSession,
    observation: GameObservation,
    tracking_settings: &TrackingSettings,
    activity_snapshot: &ActivitySnapshot,
    now: Instant,
) -> bool {
    let threshold = tracking_settings.idle_threshold;
    if tracking_settings.treat_background_as_active {
        return true;
    }

    if activity_snapshot.foreground_supported {
        if observation.front == Front::Shown {
            return true;
        }

        // On Wayland a game that never showed up as the X11 window in front
        // runs as a Wayland window, and whether it has the focus cannot be
        // told, nor which program has it inside gamescope's window while a
        // launcher or another game runs there beside the game. Then input
        // alone decides for a game never seen in front. One seen in front
        // before has lost the focus.
        if (!activity_snapshot.foreground_known || observation.front == Front::Unknown)
            && session.last_foreground_at.is_none()
        {
            return true;
        }

        if let Some(last_foreground_at) = session.last_foreground_at {
            return now.saturating_duration_since(last_foreground_at) <= FOREGROUND_GRACE;
        }

        return false;
    }

    observation.has_process_activity
        || now.saturating_duration_since(session.last_signal_at) < threshold
}

pub(super) fn parse_wall_timestamp(value: &str) -> DateTime<Utc> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map_or_else(|_| Utc::now(), |timestamp| timestamp.with_timezone(&Utc))
}

/// Closes the sessions of this PC left open from a previous run, as after a
/// crash, or given back open by a fill while it runs, but those in `tracked`
/// and those a phone's usage read holds open, which `sessions::left_open`
/// leaves out. Returns the games of the ones that did not close, which get
/// no new session until they do.
pub(super) fn close_orphaned_sessions(
    db: &Database,
    device_id: &str,
    tracked: &HashMap<String, ActiveSession>,
) -> crate::error::Result<HashSet<String>> {
    let orphans: Vec<_> = sessions::left_open(db, device_id)?
        .into_iter()
        .filter(|open| {
            !tracked
                .values()
                .any(|session| session.session_id == open.id)
        })
        .collect();
    let mut still_open = HashSet::new();
    if orphans.is_empty() {
        return Ok(still_open);
    }
    warn!(
        "found {} session(s) of this PC left open that nothing tracks, closing",
        orphans.len()
    );
    for session in orphans {
        if let Err(error) = sessions::recover_session(db, &session.id, "startup_orphan_cleanup") {
            error!("failed to close orphaned session {}: {error}", session.id);
            still_open.insert(session.game_id);
        }
    }
    Ok(still_open)
}
