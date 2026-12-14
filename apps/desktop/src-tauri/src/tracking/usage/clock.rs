// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone's clock as a read of the usage history needs it. Android moves
//! its whole stored usage history by the difference whenever the clock is set
//! while the phone runs, and nothing across a restart, so a read tells how
//! far by when the phone started on its clock, and across restarts by the
//! phone's clock log.

use std::collections::BTreeMap;
use std::path::Path;

use log::warn;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::constants::{
    USAGE_CLOCK_LIMIT_MS, USAGE_CLOCK_LOG_LINE_END, USAGE_CLOCK_SET_MS, USAGE_READ_CLOCK_SETTING,
};
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};

/// Which start of the phone a read ran in, and when the phone started by
/// its clock at that read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PhoneClock {
    /// Android's count of the phone's starts.
    pub boot: i64,
    /// The wall clock less the time since the start, in milliseconds since
    /// 1970, which only setting the clock moves.
    pub started_ms: i64,
}

impl PhoneClock {
    /// The clock from the wall clock and the time since the phone started,
    /// read together.
    pub fn new(boot: i64, wall_ms: i64, since_boot_ms: i64) -> Self {
        Self {
            boot,
            started_ms: wall_ms.saturating_sub(since_boot_ms),
        }
    }

    /// How far the clock was set since `earlier`, as far as Android moved
    /// its stored history: nothing for a change Android leaves alone. None
    /// when `log` cannot tell, see `moved_since`.
    pub fn set_since(self, earlier: Self, log: &ClockLog) -> Option<i64> {
        self.moved_since(earlier, log).map(|set| {
            if set.abs() > USAGE_CLOCK_SET_MS {
                set
            } else {
                0
            }
        })
    }

    /// How far Android moved what it recorded while the clock was
    /// `earlier`: every change since, as it applies each in turn. Within one
    /// start of the phone that is the change of the clock. Across restarts
    /// it is, from `log`, the change in `earlier`'s start up to its end and
    /// in each later start from its beginning, as Android never applies the
    /// jump between two starts. None when the log does not follow every
    /// start since without a break, and when `earlier` may have run in
    /// another start under its count than the newest, see
    /// `ClockLog::in_newest_start`.
    pub fn moved_since(self, earlier: Self, log: &ClockLog) -> Option<i64> {
        if !log.in_newest_start(earlier) {
            return None;
        }
        if self.boot == earlier.boot {
            return Some(self.started_ms.saturating_sub(earlier.started_ms));
        }
        let boots = log.followed(self);
        let at = boots.iter().position(|boot| boot.boot == earlier.boot)?;
        let mut moved = boots[at].last_ms(self).saturating_sub(earlier.started_ms);
        for boot in &boots[at + 1..] {
            moved = moved.saturating_add(boot.last_ms(self).saturating_sub(boot.first_ms()?));
        }
        Some(moved)
    }
}

/// Where a moment lies on the phone's own timeline, which no set of its
/// clock moves: the start of the phone it happened in, by Android's count,
/// and how long after that start, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub boot: i64,
    pub since_boot_ms: i64,
}

/// What noted a line of the phone's clock log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Noted {
    /// The phone started, so Android counts in this clock from its start.
    Start,
    /// The clock was set, a moment before the line.
    Set,
    /// Vaultime found the clock changed since the line before, at a moment
    /// it cannot tell, or noted the first clock of a start it missed.
    Seen,
    /// As `Seen`, after Vaultime was stopped, so it heard no set since the
    /// line before even where the clock shows no change.
    Stopped,
}

impl Noted {
    /// The names the phone writes, the same as in `ClockLog.kt`.
    const NAMES: [(&str, Self); 4] = [
        ("start", Self::Start),
        ("set", Self::Set),
        ("seen", Self::Seen),
        ("stopped", Self::Stopped),
    ];
}

/// One line of the clock log: what noted it, the phone's clock then and how
/// long after the phone's start, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClockLine {
    noted: Noted,
    clock: PhoneClock,
    since_boot_ms: i64,
}

impl ClockLine {
    /// The line `line` holds, its parts split at each space as `ClockLog.kt`
    /// splits them, None for one cut short before its end mark, or with a
    /// negative count of starts or time since the start, or with a clock or
    /// a time since the start past `USAGE_CLOCK_LIMIT_MS`.
    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split(' ');
        let name = parts.next()?;
        let noted = Noted::NAMES.iter().find(|(known, _)| *known == name)?.1;
        let mut number = || parts.next()?.parse::<i64>().ok();
        let (boot, started_ms, since_boot_ms) = (number()?, number()?, number()?);
        let ends = parts.next() == Some(USAGE_CLOCK_LOG_LINE_END) && parts.next().is_none();
        let sound = boot >= 0
            && (0..=USAGE_CLOCK_LIMIT_MS).contains(&since_boot_ms)
            && (-USAGE_CLOCK_LIMIT_MS..=USAGE_CLOCK_LIMIT_MS).contains(&started_ms);
        (ends && sound).then_some(Self {
            noted,
            clock: PhoneClock { boot, started_ms },
            since_boot_ms,
        })
    }

    /// When it was written, by the clock then.
    fn at_ms(&self) -> i64 {
        self.clock.started_ms.saturating_add(self.since_boot_ms)
    }
}

/// The phone's clock log, `clock-log` in the data folder, which the phone
/// writes as it starts, as its clock is set and as Vaultime looks at the
/// clock, see `ClockLog.kt`. It tells how far Android moved its usage
/// history across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockLog {
    /// Its lines after the last one that does not read, in the order the
    /// phone wrote them, as a broken line may have been a set.
    lines: Vec<ClockLine>,
}

impl ClockLog {
    /// A log without lines, as on a phone that keeps none.
    #[cfg(test)]
    pub const EMPTY: Self = Self { lines: Vec::new() };

    /// The log `text` holds, its lines split at each line feed as
    /// `ClockLog.kt` splits them, empty ones left out.
    pub fn parse(text: &str) -> Self {
        let mut lines = Vec::new();
        for line in text.split('\n').filter(|line| !line.is_empty()) {
            match ClockLine::parse(line) {
                Some(line) => lines.push(line),
                None => lines.clear(),
            }
        }
        Self { lines }
    }

    /// The log at `path`, an empty one where there is none. One that does
    /// not read is said in the log and counts as empty. A line with bytes
    /// that are no UTF-8 is a broken line, as `ClockLog.kt` reads it.
    pub fn read(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => Self::parse(&String::from_utf8_lossy(&bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                warn!("the clock log {} did not read: {error}", path.display());
                Self::default()
            }
        }
    }

    /// Its lines of the phone's count of starts `boot`, in the order written.
    fn lines_of(&self, boot: i64) -> Vec<&ClockLine> {
        self.lines
            .iter()
            .filter(|line| line.clock.boot == boot)
            .collect()
    }

    /// Whether `clock` ran in the newest start under its count, as far as
    /// the log tells: always where the count holds one start, else only
    /// where a line of its newest start notes that clock, give or take a
    /// change Android leaves alone, and no line of an earlier one does, see
    /// `Started::doubtful`. Each read notes a clock that changed.
    fn in_newest_start(&self, clock: PhoneClock) -> bool {
        let started = Started::of(clock.boot, self.lines_of(clock.boot));
        let notes = |started_ms: i64| {
            started_ms.abs_diff(clock.started_ms) <= USAGE_CLOCK_SET_MS.unsigned_abs()
        };
        !started.doubtful
            || started
                .lines
                .iter()
                .any(|line| notes(line.clock.started_ms))
                && !started.earlier.iter().any(|&started_ms| notes(started_ms))
    }

    /// Whether its newest line of `clock`'s start notes `clock`, give or
    /// take a change Android leaves alone.
    pub fn holds(&self, clock: PhoneClock) -> bool {
        self.noted_at(clock).is_some()
    }

    /// How long after the phone's start the line that holds `clock` was
    /// written, see `holds`, None where no line holds it.
    pub(super) fn noted_at(&self, clock: PhoneClock) -> Option<i64> {
        self.lines
            .iter()
            .rev()
            .find(|line| line.clock.boot == clock.boot)
            .filter(|line| {
                line.clock.started_ms.abs_diff(clock.started_ms)
                    <= USAGE_CLOCK_SET_MS.unsigned_abs()
            })
            .map(|line| line.since_boot_ms)
    }

    /// The newest clock it notes in the phone's start `boot`.
    pub fn newest_in(&self, boot: i64) -> Option<PhoneClock> {
        self.lines
            .iter()
            .rev()
            .find(|line| line.clock.boot == boot)
            .map(|line| line.clock)
    }

    /// What it tells of the phone's clock before `now`, the clock the phone
    /// shows now: in which clock each moment Android lists happened.
    pub(super) fn follow(&self, now: PhoneClock) -> Following {
        let starts = self.followed(now);
        let mut later = vec![0_i64; starts.len()];
        for index in (1..starts.len()).rev() {
            let start = &starts[index];
            let moved = start
                .first_ms()
                .map_or(0, |first| start.last_ms(now).saturating_sub(first));
            later[index - 1] = later[index].saturating_add(moved);
        }
        let mut parts: Vec<Part> = Vec::new();
        let mut from_ms = i64::MAX;
        let opening = starts
            .first()
            .filter(|start| !start.lines.is_empty())
            .map(|start| Opening {
                boot: start.boot,
                from_start: start.from_start && !start.doubtful,
                noted: start
                    .lines
                    .iter()
                    .map(|line| (line.clock.started_ms, line.since_boot_ms))
                    .collect(),
                earlier: start.earlier.clone(),
            });
        for (index, start) in starts.iter().enumerate() {
            let last = start.last_ms(now);
            // Where the start began in the clock now.
            let origin = last.saturating_add(later[index]);
            let Some(first) = start.lines.first() else {
                continue;
            };
            if index == 0 {
                from_ms = origin.saturating_add(if start.from_start {
                    0
                } else {
                    first.since_boot_ms
                });
            }
            let mut add = |since_boot_ms: i64, started_ms: i64, sure: bool| {
                let part = Part {
                    from_ms: origin.saturating_add(since_boot_ms),
                    clock: PhoneClock {
                        boot: start.boot,
                        started_ms,
                    },
                    moved_ms: last.saturating_sub(started_ms).saturating_add(later[index]),
                    sure,
                };
                if parts
                    .last()
                    .is_none_or(|before| (before.clock, before.sure) != (part.clock, part.sure))
                {
                    parts.push(part);
                }
            };
            add(0, first.clock.started_ms, true);
            let mut shown = first.clock.started_ms;
            for pair in start.lines.windows(2) {
                let (before, line) = (pair[0], pair[1]);
                let changed =
                    line.clock.started_ms.abs_diff(shown) > USAGE_CLOCK_SET_MS.unsigned_abs();
                match line.noted {
                    Noted::Set if changed => add(line.since_boot_ms, line.clock.started_ms, true),
                    Noted::Seen | Noted::Start if changed => {
                        add(before.since_boot_ms, line.clock.started_ms, false);
                        add(line.since_boot_ms, line.clock.started_ms, true);
                    }
                    Noted::Stopped => {
                        add(before.since_boot_ms, line.clock.started_ms, false);
                        add(line.since_boot_ms, line.clock.started_ms, true);
                    }
                    _ => continue,
                }
                shown = line.clock.started_ms;
            }
            // A set the log has no line of yet, at a moment it cannot tell.
            let newest = start
                .lines
                .last()
                .map_or(first.since_boot_ms, |line| line.since_boot_ms);
            if start.boot == now.boot
                && now.started_ms.abs_diff(shown) > USAGE_CLOCK_SET_MS.unsigned_abs()
            {
                add(newest, now.started_ms, false);
            }
        }
        Following {
            now,
            from_ms,
            opening,
            parts,
            doubtful: starts
                .iter()
                .filter(|start| start.doubtful)
                .map(|start| start.boot)
                .collect(),
        }
    }

    /// The starts of the phone it follows without a break up to `now`'s,
    /// oldest first. A start before one counts only when that one's lines
    /// begin with the phone's start, as else a set before them is unknown,
    /// and so does the end of the start before. A start whose clock began
    /// before the last line of the one before is a break too, as a clock
    /// that went back across a restart, like one whose chip lost power,
    /// leaves Android's history out of order, and so is a count that holds
    /// more than one start, which hides how they followed one another.
    fn followed(&self, now: PhoneClock) -> Vec<Started<'_>> {
        let mut by_boot: BTreeMap<i64, Vec<&ClockLine>> = BTreeMap::new();
        for line in &self.lines {
            by_boot.entry(line.clock.boot).or_default().push(line);
        }
        let lines = by_boot.remove(&now.boot).unwrap_or_default();
        let mut boots = vec![Started::of(now.boot, lines)];
        while let Some(earliest) = boots
            .last()
            .filter(|boot| boot.from_start && !boot.doubtful)
        {
            let Some(lines) = by_boot.remove(&(earliest.boot - 1)) else {
                break;
            };
            let began = earliest.lines[0].clock.started_ms;
            if lines.last().is_some_and(|last| began < last.at_ms()) {
                break;
            }
            boots.push(Started::of(earliest.boot - 1, lines));
        }
        boots.reverse();
        boots
    }
}

/// One start of the phone as the clock log follows it.
#[derive(Debug)]
struct Started<'a> {
    boot: i64,
    /// The lines of the newest start under its count.
    lines: Vec<&'a ClockLine>,
    /// Whether its lines begin with the phone's start, so the clock Android
    /// counted in from it is known. A set right after the start line that
    /// changes the clock no more than Android leaves alone, as automatic
    /// time does after most starts, notes no set, so it changes nothing.
    from_start: bool,
    /// Whether its count holds more than one start, as a phone that did not
    /// count a start leaves: a start line after the first line of the count,
    /// or a time since the start that goes back. Android counts each start
    /// once, so nothing tells in which of them a clock of the count ran, nor
    /// where on the phone's timeline its play lies.
    doubtful: bool,
    /// The clocks the lines of its earlier starts under the count note.
    earlier: Vec<i64>,
}

impl<'a> Started<'a> {
    /// The start `boot` from the lines of its count, in the order written.
    fn of(boot: i64, lines: Vec<&'a ClockLine>) -> Self {
        let mut starts: Vec<Vec<&ClockLine>> = Vec::new();
        for line in lines {
            match starts.last_mut() {
                Some(start)
                    if line.noted != Noted::Start
                        && start
                            .last()
                            .is_some_and(|before| line.since_boot_ms >= before.since_boot_ms) =>
                {
                    start.push(line);
                }
                _ => starts.push(vec![line]),
            }
        }
        let lines = starts.pop().unwrap_or_default();
        let from_start = lines
            .first()
            .is_some_and(|first| first.noted == Noted::Start);
        Self {
            boot,
            lines,
            from_start,
            doubtful: !starts.is_empty(),
            earlier: starts
                .iter()
                .flatten()
                .map(|line| line.clock.started_ms)
                .collect(),
        }
    }

    /// The clock Android counted in from its beginning, where its lines
    /// begin with it.
    fn first_ms(&self) -> Option<i64> {
        self.from_start.then(|| self.lines[0].clock.started_ms)
    }

    /// Its last clock: `now`'s for the start the phone runs in, else its
    /// last line's.
    fn last_ms(&self, now: PhoneClock) -> i64 {
        if self.boot == now.boot {
            return now.started_ms;
        }
        self.lines
            .last()
            .map_or(now.started_ms, |line| line.clock.started_ms)
    }
}

/// Where the clock log places a moment Android lists now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shown {
    /// What the clock showed then, in milliseconds since 1970.
    pub(super) at_ms: i64,
    /// The phone's clock then.
    pub(super) clock: PhoneClock,
    /// How far the log tells it.
    pub(super) known: Known,
}

/// How far the clock log tells when a moment happened by the clock then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Known {
    /// It tells the clock then.
    Sure,
    /// The clock was set around it at a moment the log missed, as while
    /// Vaultime was stopped, so it counts in the clock after that set.
    Unseen,
    /// It lies before the log began, so it keeps the time Android lists.
    BeforeLog,
}

/// What the clock log tells of the phone's clock before now, see
/// `ClockLog::follow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Following {
    now: PhoneClock,
    /// From where in the clock now the log places what Android lists.
    from_ms: i64,
    /// The first start it follows.
    opening: Option<Opening>,
    /// The parts of the starts it follows, oldest first.
    parts: Vec<Part>,
    /// The counts of starts it follows that hold more than one start, see
    /// `Started::doubtful`.
    doubtful: Vec<i64>,
}

/// The first start the clock log follows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Opening {
    boot: i64,
    /// Whether the log follows it from the phone's start, never where its
    /// count holds two starts, see `Started::doubtful`.
    from_start: bool,
    /// The clock and the time since the phone's start of each of its lines.
    noted: Vec<(i64, i64)>,
    /// The clocks the lines of earlier starts under its count note.
    earlier: Vec<i64>,
}

/// A part of a start of the phone in which its clock stayed the same, as far
/// as the log tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    /// Where it begins in the clock now, in milliseconds since 1970.
    from_ms: i64,
    clock: PhoneClock,
    /// How far Android moved what happened in it since, by every set after.
    moved_ms: i64,
    /// False where the clock was set at a moment the log cannot tell: the
    /// part then holds the clock after that set.
    sure: bool,
}

impl Following {
    /// Whether the count of starts `boot` holds more than one start of the
    /// phone, as far as the log follows it, see `Started::doubtful`.
    pub(super) fn doubtful(&self, boot: i64) -> bool {
        self.doubtful.contains(&boot)
    }

    /// What the clock showed when what Android lists at `listed_ms` in the
    /// clock now happened: that time less every set since. Before the log
    /// began it keeps the time Android lists, in the clock now, as nothing
    /// tells how far Android moved it.
    pub(super) fn shown(&self, listed_ms: i64) -> Shown {
        let part = (listed_ms >= self.from_ms)
            .then(|| {
                self.parts
                    .iter()
                    .rev()
                    .find(|part| part.from_ms <= listed_ms)
            })
            .flatten();
        match part {
            Some(part) => Shown {
                at_ms: listed_ms.saturating_sub(part.moved_ms),
                clock: part.clock,
                known: if part.sure {
                    Known::Sure
                } else {
                    Known::Unseen
                },
            },
            None => Shown {
                at_ms: listed_ms,
                clock: self.now,
                known: Known::BeforeLog,
            },
        }
    }

    /// Whether the log follows what a read recorded in the clock `earlier`,
    /// so no set it missed lies between that read and the log: the start of
    /// that clock is one it follows after the first, or the first, which it
    /// follows from the phone's start or where a line notes that clock, at
    /// or before the read where `earlier` says when it ran.
    pub(super) fn follows(&self, earlier: Kept) -> bool {
        let Some(opening) = &self.opening else {
            return false;
        };
        let clock = earlier.clock;
        if clock.boot != opening.boot {
            return clock.boot > opening.boot && clock.boot <= self.now.boot;
        }
        let notes = |started_ms: i64| {
            started_ms.abs_diff(clock.started_ms) <= USAGE_CLOCK_SET_MS.unsigned_abs()
        };
        // Of a count that holds two starts, a clock an earlier one notes
        // may have run in it.
        if opening.earlier.iter().any(|&started_ms| notes(started_ms)) {
            return false;
        }
        opening.from_start
            || opening.noted.iter().any(|&(started_ms, since_boot_ms)| {
                notes(started_ms)
                    && earlier
                        .since_boot_ms
                        .is_none_or(|read| since_boot_ms <= read)
            })
    }

    /// The moments in the clock now between `from_ms` and `to_ms` where the
    /// clock changed, or where the log began or its sureness changed, so
    /// each stretch between two of them lies in one clock.
    pub(super) fn cuts(&self, from_ms: i64, to_ms: i64) -> Vec<i64> {
        self.parts
            .iter()
            .map(|part| part.from_ms)
            .chain(std::iter::once(self.from_ms))
            .filter(|cut| from_ms < *cut && *cut < to_ms)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// The time since the phone's start a read keeps for the line that held its
/// clock where no line did: before every line, as no line notes a negative
/// time.
pub(super) const UNNOTED_MS: i64 = -1;

/// The clock a read counted in, kept beside where it stopped, and how long
/// after the phone's start the line of the clock log was written that held
/// that clock as the read found it, `UNNOTED_MS` where none did, which reads
/// before this field kept no note of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Kept {
    #[serde(flatten)]
    pub(super) clock: PhoneClock,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) since_boot_ms: Option<i64>,
}

/// The clock of the read that set where the last read stopped, None when
/// that read had none.
pub(super) fn stored_in(conn: &Connection) -> Result<Option<Kept>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [USAGE_READ_CLOCK_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

/// Keeps `clock` beside where a read stopped, or drops the one kept before
/// when the read had none.
pub(super) fn store_in(conn: &Connection, clock: Option<Kept>) -> Result<()> {
    let Some(clock) = clock else {
        conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            [USAGE_READ_CLOCK_SETTING],
        )?;
        return Ok(());
    };
    let value = serde_json::to_string(&clock)
        .map_err(|error| VaultimeError::Tracking(error.to_string()))?;
    settings::put_setting(conn, USAGE_READ_CLOCK_SETTING, &value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_796_000_000_000;
    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;
    /// When the phone started again as its start 8, by its clock then.
    const RESTART: i64 = START + 5 * HOUR;

    fn log(lines: &[String]) -> ClockLog {
        ClockLog::parse(&lines.join("\n"))
    }

    fn line(name: &str, boot: i64, started_ms: i64) -> String {
        format!("{name} {boot} {started_ms} 60000 .")
    }

    fn clock(boot: i64, started_ms: i64) -> PhoneClock {
        PhoneClock { boot, started_ms }
    }

    /// A clock kept by a read that noted no time since the start.
    fn kept(boot: i64, started_ms: i64) -> Kept {
        Kept {
            clock: clock(boot, started_ms),
            since_boot_ms: None,
        }
    }

    #[test]
    fn follows_set_clock_within_start() {
        let clock = PhoneClock::new(7, START + 5_000, 5_000);
        assert_eq!(clock.started_ms, START);
        let none = ClockLog::default();
        let later = |boot, wall_ms, since_boot_ms| {
            PhoneClock::new(boot, wall_ms, since_boot_ms).set_since(clock, &none)
        };
        assert_eq!(later(7, START + 65_000, 65_000), Some(0), "no change");
        assert_eq!(
            later(7, START + 65_000 + USAGE_CLOCK_SET_MS, 65_000),
            Some(0),
            "a change Android leaves alone"
        );
        assert_eq!(later(7, START + 3_600_000, 60_000), Some(3_540_000));
        assert_eq!(later(7, START - 3_600_000, 60_000), Some(-3_660_000));
        assert_eq!(later(8, START + 9_000_000, 1_000), None, "a restart");

        // What Android recorded moves by every change, small ones included.
        let moved = |boot, started_ms| PhoneClock { boot, started_ms }.moved_since(clock, &none);
        assert_eq!(moved(7, START + 1_500), Some(1_500));
        assert_eq!(moved(7, START - 3_600_000), Some(-3_600_000));
        assert_eq!(moved(8, START), None, "a restart");
    }

    #[test]
    fn restart_moves_nothing() {
        // Set an hour back before the read, then started again.
        let lines = log(&[
            line("start", 7, START),
            line("set", 7, START - HOUR),
            line("start", 8, RESTART),
        ]);
        let now = clock(8, RESTART);
        assert_eq!(now.moved_since(clock(7, START - HOUR), &lines), Some(0));
        assert_eq!(now.set_since(clock(7, START - HOUR), &lines), Some(0));
    }

    #[test]
    fn sets_around_restart_count() {
        let read = clock(7, START);
        // A day ahead after the read, then started again.
        let mut lines = vec![
            line("start", 7, START),
            line("set", 7, START + DAY),
            line("start", 8, RESTART + DAY),
        ];
        let now = clock(8, RESTART + DAY);
        assert_eq!(now.moved_since(read, &log(&lines)), Some(DAY));
        // And back by a day once it runs again.
        lines.push(line("set", 8, RESTART));
        let now = clock(8, RESTART);
        assert_eq!(now.moved_since(read, &log(&lines)), Some(0));
        assert_eq!(
            now.moved_since(clock(8, RESTART + DAY), &log(&lines)),
            Some(-DAY)
        );
    }

    #[test]
    fn two_restarts_add_up() {
        let lines = log(&[
            line("start", 7, START),
            line("set", 7, START + DAY),
            line("start", 8, RESTART + DAY),
            line("seen", 8, RESTART + DAY + HOUR),
            line("start", 9, RESTART + 2 * DAY),
            line("set", 9, RESTART + 2 * DAY - 2 * HOUR),
        ]);
        let now = clock(9, RESTART + 2 * DAY - 2 * HOUR);
        assert_eq!(
            now.moved_since(clock(7, START), &lines),
            Some(DAY + HOUR - 2 * HOUR)
        );
        assert_eq!(
            now.moved_since(clock(8, RESTART + DAY), &lines),
            Some(HOUR - 2 * HOUR)
        );
        // The log has no line of what it may not have heard yet.
        assert_eq!(
            clock(9, RESTART + 2 * DAY).moved_since(clock(7, START + DAY), &lines),
            Some(HOUR)
        );
    }

    #[test]
    fn gap_in_log_tells_nothing() {
        let read = clock(7, START);
        let now = clock(9, RESTART);
        let missing = log(&[line("start", 7, START), line("start", 9, RESTART)]);
        assert_eq!(
            now.moved_since(read, &missing),
            None,
            "a start without lines"
        );
        // Seen first, as after Vaultime was stopped when the phone started.
        let seen = log(&[
            line("start", 7, START),
            line("seen", 8, RESTART - DAY),
            line("start", 9, RESTART),
        ]);
        assert_eq!(now.moved_since(read, &seen), None);
        assert_eq!(
            now.moved_since(clock(8, RESTART - 2 * DAY), &seen),
            Some(DAY)
        );
        // A clock that began before the last line of the start before, as
        // when its chip lost power and automatic time set it right after.
        let behind = log(&[
            line("start", 7, START),
            line("start", 8, START - 30 * DAY),
            line("set", 8, RESTART),
        ]);
        assert_eq!(clock(8, RESTART).moved_since(read, &behind), None);
        // A broken line may have been a set.
        let broken = log(&[
            line("start", 7, START),
            "set 7".into(),
            line("start", 8, RESTART),
        ]);
        assert_eq!(clock(8, RESTART).moved_since(read, &broken), None);
        assert_eq!(clock(6, START).moved_since(read, &broken), None);
    }

    #[test]
    fn uncounted_start_breaks_follow() {
        // Started again at RESTART without counting it, so a second start
        // line notes the same count.
        let twice = log(&[line("start", 7, START), line("start", 7, RESTART)]);
        let now = clock(7, RESTART);
        assert_eq!(now.moved_since(clock(7, START), &twice), None);
        assert_eq!(now.set_since(clock(7, START), &twice), None);
        // Within the newest start the clock follows as before.
        let later = clock(7, RESTART + HOUR);
        assert_eq!(later.moved_since(clock(7, RESTART), &twice), Some(HOUR));
        // Its time since the start going back says the same.
        let back = log(&[line("start", 7, START), format!("seen 7 {RESTART} 30000 .")]);
        assert_eq!(now.moved_since(clock(7, START), &back), None);
        assert_eq!(later.moved_since(clock(7, RESTART), &back), Some(HOUR));
        // A clock of both starts tells nothing.
        let same = log(&[line("start", 7, START), line("start", 7, START + 1_000)]);
        assert_eq!(clock(7, START).moved_since(clock(7, START), &same), None);
        // A later count follows only the newest start of it, and nothing
        // before it.
        let counted = log(&[
            line("start", 6, START - DAY),
            line("start", 7, START),
            line("start", 7, RESTART),
            line("start", 8, RESTART + DAY),
        ]);
        let next = clock(8, RESTART + DAY);
        assert_eq!(next.moved_since(clock(7, RESTART), &counted), Some(0));
        assert_eq!(next.moved_since(clock(7, START), &counted), None);
        assert_eq!(next.moved_since(clock(6, START - DAY), &counted), None);
    }

    #[test]
    fn small_changes_across_restart() {
        let lines = |set: i64| {
            log(&[
                line("start", 7, START),
                line("set", 7, START + set),
                line("start", 8, RESTART),
            ])
        };
        let now = clock(8, RESTART);
        assert_eq!(now.set_since(clock(7, START), &lines(1_500)), Some(0));
        assert_eq!(now.set_since(clock(7, START), &lines(3_000)), Some(3_000));
        assert_eq!(now.moved_since(clock(7, START), &lines(1_500)), Some(1_500));
        // Automatic time right after a start breaks nothing.
        let timed = log(&[
            line("start", 7, START),
            line("start", 8, RESTART),
            line("set", 8, RESTART + 400),
        ]);
        assert_eq!(
            clock(8, RESTART + 400).moved_since(clock(7, START), &timed),
            Some(400)
        );
    }

    /// A line of the log `minutes` after the phone's start.
    fn noted(name: &str, boot: i64, started_ms: i64, minutes: i64) -> String {
        format!("{name} {boot} {started_ms} {} .", minutes * 60_000)
    }

    #[test]
    fn uncounted_start_follows_newest() {
        let twice = log(&[line("start", 7, START), line("start", 7, START + DAY)]);
        let following = twice.follow(clock(7, START + DAY));
        assert!(following.follows(kept(7, START + DAY)));
        assert!(!following.follows(kept(7, START)), "the earlier start");
        assert!(
            !following.follows(kept(7, START + HOUR)),
            "a clock no line notes"
        );
        // A clock both starts note may have run in either.
        let close = log(&[line("start", 7, START), line("start", 7, START + 1_000)]);
        assert!(!close.follow(clock(7, START)).follows(kept(7, START)));
    }

    #[test]
    fn follow_places_each_moment() {
        const MINUTE: i64 = 60_000;
        // A day ahead an hour after the start, an hour back at a moment
        // Vaultime missed by two hours after it, then stopped meanwhile.
        let lines = log(&[
            noted("start", 7, START, 1),
            noted("set", 7, START + DAY, 60),
            noted("seen", 7, START + DAY - HOUR, 120),
            noted("stopped", 7, START + DAY - HOUR, 180),
        ]);
        let now = clock(7, START + DAY - HOUR);
        let following = lines.follow(now);
        let listed = |minutes: i64| START + DAY - HOUR + minutes * MINUTE;
        let shown = |minutes| following.shown(listed(minutes));
        assert_eq!(
            shown(30),
            Shown {
                at_ms: START + 30 * MINUTE,
                clock: clock(7, START),
                known: Known::Sure
            }
        );
        assert_eq!(shown(90).at_ms, START + DAY - HOUR + 90 * MINUTE);
        assert_eq!(shown(90).known, Known::Unseen, "after a set the log missed");
        assert_eq!(
            (shown(150).clock, shown(150).known),
            (now, Known::Unseen),
            "while stopped"
        );
        assert_eq!(shown(200).known, Known::Sure);
        assert!(following.follows(kept(7, START + DAY)));
        assert!(!following.follows(kept(6, START)), "before the log");
        assert_eq!(
            following.cuts(listed(0), listed(200)),
            [listed(60), listed(120), listed(180)]
        );
        // A set the log has no line of yet.
        let behind = lines.follow(clock(7, START + 2 * DAY));
        assert_eq!(
            behind.shown(START + 2 * DAY + 200 * MINUTE).known,
            Known::Unseen
        );
        // Before a log that begins after the start, the time Android lists.
        let late = log(&[noted("seen", 7, START, 100)]);
        let shown = late.follow(clock(7, START)).shown(START + 50 * MINUTE);
        assert_eq!(
            (shown.at_ms, shown.known),
            (START + 50 * MINUTE, Known::BeforeLog)
        );
        // A clock of that start other than the first line's may lie before a
        // set the log missed.
        assert!(late.follow(clock(7, START)).follows(kept(7, START + 1_000)));
        assert!(!late.follow(clock(7, START)).follows(kept(7, START - HOUR)));
        let set_after = log(&[
            noted("seen", 7, START, 100),
            noted("set", 7, START + HOUR, 200),
        ]);
        assert!(
            set_after
                .follow(clock(7, START + HOUR))
                .follows(kept(7, START + HOUR))
        );
        assert!(
            !ClockLog::EMPTY
                .follow(clock(7, START))
                .follows(kept(7, START))
        );
        // A line of the read's clock written after the read, as when the
        // note of a set between failed and took the log with it.
        let after_read = Kept {
            since_boot_ms: Some(150 * MINUTE),
            ..kept(7, START + HOUR)
        };
        assert!(!set_after.follow(clock(7, START + HOUR)).follows(after_read));
        let read_later = Kept {
            since_boot_ms: Some(250 * MINUTE),
            ..after_read
        };
        assert!(set_after.follow(clock(7, START + HOUR)).follows(read_later));
    }

    #[test]
    fn reads_phone_clock_log() {
        // Broken and garbled lines too, and the names that ClockLog.kt shares.
        let text = format!(
            "{}\n\nstart 8 {RESTART} 1 . extra\n{}\n",
            line("start", 7, START),
            line("stopped", 8, RESTART)
        );
        let read = ClockLog::parse(&text);
        assert_eq!(read.newest_in(8), Some(clock(8, RESTART)));
        assert_eq!(read.newest_in(7), None, "only what follows a broken line");
        // A line cut in its last number, numbers no phone writes, and lines
        // `ClockLog.kt` splits otherwise.
        for broken in [
            format!("set 7 {START} 6000"),
            format!("set -1 {START} 6000 ."),
            format!("set 7 {START} -6000 ."),
            format!("set 7 {} 6000 .", i64::MAX),
            format!("set 7 {} 6000 .", -USAGE_CLOCK_LIMIT_MS - 1),
            format!("set 7 {START} {} .", USAGE_CLOCK_LIMIT_MS + 1),
            format!("set 7  {START} 6000 ."),
            format!("set 7 {START} 6000 .\r\n"),
        ] {
            let text = format!("{}\n{broken}", line("start", 7, START));
            assert_eq!(ClockLog::parse(&text).newest_in(7), None, "{broken}");
        }
        assert_eq!(
            ClockLog::parse(&line("seen", 7, START)).newest_in(7),
            Some(clock(7, START))
        );
        assert!(read.holds(clock(8, RESTART + USAGE_CLOCK_SET_MS)));
        assert!(
            !read.holds(clock(8, RESTART + HOUR)),
            "a set it has no line of yet"
        );
        assert!(!read.holds(clock(9, RESTART)), "a start it has no line of");
        let dir = crate::test_support::scratch("clock-log");
        assert_eq!(ClockLog::read(&dir.join("missing")), ClockLog::default());
        // A garbled byte breaks its line and drops the lines before it, as
        // any broken line does, and the lines after it still read.
        let garbled = [
            line("start", 7, START).into_bytes(),
            b"\nset 7 1\xff2 6000 .\n".to_vec(),
            line("stopped", 8, RESTART).into_bytes(),
        ]
        .concat();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("garbled"), garbled).unwrap();
        let read = ClockLog::read(&dir.join("garbled"));
        assert_eq!(
            (read.newest_in(7), read.newest_in(8)),
            (None, Some(clock(8, RESTART)))
        );

        // The names and the file `ClockLog.kt` writes, which builds for Android only.
        let kotlin = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/src/main/java/org/vaultime/app/ClockLog.kt"),
        )
        .unwrap();
        assert!(kotlin.contains(&format!(
            "const val FILE = \"{}\"",
            crate::constants::USAGE_CLOCK_LOG_FILE
        )));
        assert!(kotlin.contains(&format!(
            "const val LINE_END = \"{USAGE_CLOCK_LOG_LINE_END}\""
        )));
        let limit = kotlin
            .split("const val CLOCK_LIMIT_MS = ")
            .nth(1)
            .and_then(|rest| rest.split('L').next())
            .map(|digits| digits.replace('_', ""));
        assert_eq!(limit, Some(USAGE_CLOCK_LIMIT_MS.to_string()));
        for (name, _) in Noted::NAMES {
            let constant = name.to_uppercase();
            assert!(
                kotlin.contains(&format!("const val {constant} = \"{name}\"")),
                "{name}"
            );
        }
    }

    #[test]
    fn keeps_clock_beside_place() {
        // Storing none drops it, also with broken and older values.
        let db = crate::db::connection::Database::open_in_memory().unwrap();
        let clock = Kept {
            clock: PhoneClock::new(3, START, 1_000),
            since_boot_ms: Some(1_000),
        };
        db.with_conn(|conn| {
            assert_eq!(stored_in(conn)?, None);
            store_in(conn, Some(clock))?;
            assert_eq!(stored_in(conn)?, Some(clock));
            store_in(conn, None)?;
            assert_eq!(stored_in(conn)?, None);
            settings::put_setting(conn, USAGE_READ_CLOCK_SETTING, "not a clock")?;
            assert_eq!(stored_in(conn)?, None);
            // As a read before the time since the start was kept left it.
            let older = serde_json::to_string(&clock.clock).unwrap();
            settings::put_setting(conn, USAGE_READ_CLOCK_SETTING, &older)?;
            assert_eq!(stored_in(conn)?.map(|kept| kept.since_boot_ms), Some(None));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn phone_sends_clocks_core_reads() {
        // The names `Clocks` in phone/usage.rs reads, which builds for Android only.
        let plugin = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/src/main/java/org/vaultime/app/UsagePlugin.kt"),
        )
        .unwrap();
        for name in ["boot", "wallMs", "sinceBootMs"] {
            assert!(plugin.contains(&format!(".put(\"{name}\"")), "{name}");
        }
    }
}
