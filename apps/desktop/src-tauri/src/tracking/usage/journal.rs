// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The usage journal: what the phone's daily worker copied from the usage
//! history, which Android keeps only about ten days, so a read weeks later
//! still finds it. The worker writes a file of JSON lines per day, each with
//! the clock it copied it in, and only reads the list of packages to copy,
//! which a read leaves for it.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use log::warn;

use super::clock::PhoneClock;
use super::events::RawUsageEvent;
use crate::constants::{USAGE_FIRST_READ_MS, USAGE_JOURNAL_EXTENSION, USAGE_PACKAGES_FILE};

/// The journal's files, oldest first, as their names are their days.
fn day_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == USAGE_JOURNAL_EXTENSION)
        })
        .collect();
    files.sort();
    files
}

/// What one file of the journal holds.
#[derive(Debug, Default)]
struct DayFile {
    events: Vec<RawUsageEvent>,
    /// Why some of it did not read, like a line a copy cut short or a file
    /// the phone would not open, None when all of it read.
    incomplete: Option<String>,
}

/// The events of one file, and whether any of it did not read.
fn events_in(path: &Path) -> DayFile {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            return DayFile {
                events: Vec::new(),
                incomplete: Some(error.to_string()),
            };
        }
    };
    let mut day = DayFile::default();
    let mut unread = 0;
    for line in BufReader::new(file).lines() {
        match line {
            Ok(line) => match serde_json::from_str(&line) {
                Ok(event) => day.events.push(event),
                Err(_) => unread += 1,
            },
            Err(error) => {
                day.incomplete = Some(error.to_string());
                return day;
            }
        }
    }
    if unread > 0 {
        day.incomplete = Some(format!("{unread} lines do not read"));
    }
    day
}

/// The journal's events from `since_ms` on in the clock now, in the order it
/// holds them. Android moved its history by every set of the clock since a
/// copy, so each moves as far as `moved` tells for the clock it was copied
/// in, None for a line of an older Vaultime, which names none. One `moved`
/// cannot tell keeps the time it was copied at and counts as unplaced, and
/// so does one it would move past `now_ms`, where no play lies, as after a
/// clock that lost its time. A file that does not read whole is said in the
/// log, and its events that read count.
fn read(
    dir: &Path,
    since_ms: i64,
    now_ms: i64,
    moved: impl Fn(Option<PhoneClock>) -> Option<i64>,
) -> Vec<RawUsageEvent> {
    let mut events = Vec::new();
    for path in day_files(dir) {
        let day = events_in(&path);
        if let Some(why) = &day.incomplete {
            warn!(
                "the usage journal {} did not read whole: {why}",
                path.display()
            );
        }
        for mut event in day.events {
            let at_ms = moved(event.copied_in)
                .map(|by| event.at_ms.saturating_add(by))
                .filter(|at_ms| *at_ms <= now_ms);
            match at_ms {
                Some(at_ms) => {
                    event.at_ms = at_ms;
                    event.copied_in = None;
                }
                None => event.unplaced = true,
            }
            if event.at_ms >= since_ms {
                events.push(event);
            }
        }
    }
    events
}

/// The journal's events from `since_ms` on that lie before the first of
/// `live`, the events Android still holds, followed by those, all in the
/// clock now as `read` moves them up to `now_ms`. Where both hold the same play, Android's
/// copy counts.
pub fn read_before(
    dir: &Path,
    (since_ms, now_ms): (i64, i64),
    live: Vec<RawUsageEvent>,
    moved: impl Fn(Option<PhoneClock>) -> Option<i64>,
) -> Vec<RawUsageEvent> {
    let first_live = live.iter().map(|event| event.at_ms).min();
    let mut events: Vec<RawUsageEvent> = read(dir, since_ms, now_ms, moved)
        .into_iter()
        .filter(|event| first_live.is_none_or(|first| event.at_ms < first))
        .collect();
    events.extend(live);
    events
}

/// Removes the files whose every event lies before `read_until_ms`, which
/// no read needs again. The newest file stays, as the worker may still be
/// writing it. One that did not read whole stays while a read could still
/// need its day, `USAGE_FIRST_READ_MS` before `read_until_ms`, as a file
/// that would not open may read later, and goes after that with a line in
/// the log.
pub fn prune(dir: &Path, read_until_ms: i64) {
    let files = day_files(dir);
    let Some((_, older)) = files.split_last() else {
        return;
    };
    for path in older {
        let day = events_in(path);
        if let Some(why) = day.incomplete {
            if !long_past(path, read_until_ms) {
                warn!(
                    "kept the usage journal {}, which did not read whole: {why}",
                    path.display()
                );
                continue;
            }
            warn!(
                "removed the usage journal {}, which never read whole and no read needs: {why}",
                path.display()
            );
            if let Err(error) = fs::remove_file(path) {
                warn!("could not remove {}: {error}", path.display());
            }
            continue;
        }
        let done = day.events.iter().all(|event| event.at_ms < read_until_ms);
        if done && let Err(error) = fs::remove_file(path) {
            warn!("could not remove {}: {error}", path.display());
        }
    }
}

/// Whether the day a journal file is named for ended more than
/// `USAGE_FIRST_READ_MS` before `read_until_ms`, in any time zone. A file
/// named otherwise never is.
fn long_past(path: &Path, read_until_ms: i64) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| chrono::NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok())
        .and_then(|day| day.succ_opt())
        .and_then(|next| next.succ_opt())
        .map(|after| {
            after
                .and_time(chrono::NaiveTime::MIN)
                .and_utc()
                .timestamp_millis()
        })
        .is_some_and(|ended| ended < read_until_ms.saturating_sub(USAGE_FIRST_READ_MS))
}

/// Leaves the packages of the phone games for the worker, one per line, so
/// it copies only their events and the screen's and the phone's own. They go
/// under a passing name first, so the worker never reads half the list.
pub fn leave_packages(dir: &Path, packages: &[String]) {
    let file = dir.join(USAGE_PACKAGES_FILE);
    let passing = file.with_extension("tmp");
    let written = fs::create_dir_all(dir)
        .and_then(|()| fs::write(&passing, packages.join("\n")))
        .and_then(|()| fs::rename(&passing, &file));
    if let Err(error) = written {
        warn!("could not leave the packages for the usage journal: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::testing::*;
    use super::*;

    /// A read's time, after every event the tests write.
    const NOW: i64 = 10_000;

    fn midnight(year: i32, month: u32, day: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp_millis()
    }

    fn write_day(dir: &Path, day: &str, events: &[RawUsageEvent]) {
        let lines: Vec<String> = events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap())
            .collect();
        fs::write(
            dir.join(format!("{day}.{USAGE_JOURNAL_EXTENSION}")),
            lines.join("\n"),
        )
        .unwrap();
    }

    #[test]
    fn reads_on_from_last_read() {
        // Days in order, past a line cut short, and a missing folder.
        let dir = crate::test_support::scratch("usage-journal");
        fs::create_dir_all(&dir).unwrap();
        write_day(&dir, "2026-11-29", &[resumed(100, "a"), paused(200, "a")]);
        write_day(&dir, "2026-11-30", &[resumed(300, "b"), paused(400, "b")]);
        // A copy cut short in the middle of a line.
        let mut cut =
            fs::read_to_string(dir.join(format!("2026-11-30.{USAGE_JOURNAL_EXTENSION}"))).unwrap();
        cut.push_str("\n{\"kind\":1,\"at_");
        fs::write(
            dir.join(format!("2026-11-30.{USAGE_JOURNAL_EXTENSION}")),
            cut,
        )
        .unwrap();
        fs::write(dir.join(USAGE_PACKAGES_FILE), "a\nb").unwrap();

        assert_eq!(
            read(&dir, 150, NOW, |_| Some(0)),
            [paused(200, "a"), resumed(300, "b"), paused(400, "b")]
        );
        assert!(read(&dir.join("missing"), 0, NOW, |_| Some(0)).is_empty());
    }

    #[test]
    fn moves_each_line_by_copy() {
        let dir = crate::test_support::scratch("usage-journal-moved");
        fs::create_dir_all(&dir).unwrap();
        let copied = |boot, event: RawUsageEvent| RawUsageEvent {
            copied_in: Some(PhoneClock {
                boot,
                started_ms: 0,
            }),
            ..event
        };
        // Copied before a set of 1000 that the log follows, after it, in a
        // start it cannot follow, and by an older Vaultime.
        write_day(
            &dir,
            "2026-11-29",
            &[
                copied(4, resumed(100, "a")),
                copied(5, paused(1200, "a")),
                copied(3, resumed(300, "b")),
                paused(400, "b"),
            ],
        );
        let moved = |clock: Option<PhoneClock>| match clock.map(|clock| clock.boot) {
            Some(4) => Some(1000),
            Some(5) => Some(0),
            _ => None,
        };
        let unplaced = |event: RawUsageEvent, boot| RawUsageEvent {
            unplaced: true,
            ..copied(boot, event)
        };
        let old = RawUsageEvent {
            unplaced: true,
            ..paused(400, "b")
        };
        assert_eq!(
            read(&dir, 0, NOW, moved),
            [
                resumed(1100, "a"),
                paused(1200, "a"),
                unplaced(resumed(300, "b"), 3),
                old.clone()
            ]
        );
        assert_eq!(
            read(&dir, 1150, NOW, moved)[0],
            paused(1200, "a"),
            "from the place in the clock now"
        );
        // A move past now, as Android lists no play there, keeps the time
        // it was copied at.
        let past_now = |clock: Option<PhoneClock>| match clock.map(|clock| clock.boot) {
            Some(4) => Some(2 * NOW),
            boot => moved(boot.map(|boot| PhoneClock {
                boot,
                started_ms: 0,
            })),
        };
        assert_eq!(
            read(&dir, 0, NOW, past_now),
            [
                unplaced(resumed(100, "a"), 4),
                paused(1200, "a"),
                unplaced(resumed(300, "b"), 3),
                old
            ]
        );
    }

    #[test]
    fn journal_counts_before_android_history() {
        // The journal counts only before what Android still holds.
        let dir = crate::test_support::scratch("usage-journal-live");
        fs::create_dir_all(&dir).unwrap();
        write_day(
            &dir,
            "2026-11-29",
            &[
                resumed(100, "a"),
                paused(200, "a"),
                resumed(300, "b"),
                paused(400, "b"),
            ],
        );
        // Android still holds the second stretch, moved back by a clock
        // correction after the worker copied it.
        let live = vec![resumed(297, "b"), paused(397, "b")];
        assert_eq!(
            read_before(&dir, (150, NOW), live, |_| Some(0)),
            [paused(200, "a"), resumed(297, "b"), paused(397, "b")]
        );
        // With nothing from Android the journal counts whole.
        assert_eq!(
            read_before(&dir, (0, NOW), Vec::new(), |_| Some(0)),
            read(&dir, 0, NOW, |_| Some(0))
        );
        assert_eq!(read(&dir, 0, NOW, |_| Some(0)).len(), 4);
    }

    #[test]
    fn prunes_unneeded_days_but_newest() {
        let dir = crate::test_support::scratch("usage-journal-prune");
        fs::create_dir_all(&dir).unwrap();
        write_day(&dir, "2026-11-28", &[resumed(100, "a")]);
        write_day(&dir, "2026-11-29", &[resumed(200, "a"), paused(300, "a")]);
        write_day(&dir, "2026-11-30", &[resumed(400, "a")]);

        prune(&dir, 250);
        let left: Vec<String> = day_files(&dir)
            .iter()
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["2026-11-29", "2026-11-30"]);

        prune(&dir, 1_000);
        assert_eq!(day_files(&dir).len(), 1, "the newest stays");
    }

    #[test]
    fn keeps_damaged_day_while_needed() {
        let dir = crate::test_support::scratch("usage-journal-unread");
        fs::create_dir_all(&dir).unwrap();
        write_day(&dir, "2026-11-27", &[resumed(100, "a"), paused(150, "a")]);
        // Old events beside a line that does not read, which may be play.
        let cut = dir.join(format!("2026-11-28.{USAGE_JOURNAL_EXTENSION}"));
        write_day(&dir, "2026-11-28", &[resumed(200, "a")]);
        let mut text = fs::read_to_string(&cut).unwrap();
        text.push_str("\n{\"kind\":2,\"at_");
        fs::write(&cut, text).unwrap();
        write_day(&dir, "2026-11-30", &[resumed(400, "a")]);

        assert!(events_in(&cut).incomplete.is_some());
        assert_eq!(events_in(&cut).events, [resumed(200, "a")]);
        // Read up to 2026-11-30, so a read may still need the 28th.
        prune(&dir, midnight(2026, 11, 30));
        let left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!left.contains(&format!("2026-11-27.{USAGE_JOURNAL_EXTENSION}")));
        assert!(left.contains(&format!("2026-11-28.{USAGE_JOURNAL_EXTENSION}")));
        assert!(left.contains(&format!("2026-11-30.{USAGE_JOURNAL_EXTENSION}")));

        // Once no read can need its day any more, it goes.
        prune(&dir, midnight(2026, 12, 1) + USAGE_FIRST_READ_MS);
        assert!(!cut.exists());
        assert_eq!(day_files(&dir).len(), 1, "the newest stays");
    }

    #[test]
    fn leaves_packages_for_worker() {
        let dir = crate::test_support::scratch("usage-journal-packages");
        leave_packages(
            &dir,
            &["com.example.game".into(), "com.example.puzzle".into()],
        );
        assert_eq!(
            fs::read_to_string(dir.join(USAGE_PACKAGES_FILE)).unwrap(),
            "com.example.game\ncom.example.puzzle"
        );
    }
}
