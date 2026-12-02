// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The usage journal: what the phone's daily worker copied from the usage
//! history, which Android keeps only about ten days, so a read weeks later
//! still finds it. The worker writes a file of JSON lines per day and only
//! reads the list of packages to copy, which a read leaves for it.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use log::warn;

use super::events::RawUsageEvent;
use crate::constants::{USAGE_JOURNAL_EXTENSION, USAGE_PACKAGES_FILE};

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

/// The events of one file. A line that does not read, like the last one of
/// a copy cut short, is left out.
fn events_in(path: &Path) -> Vec<RawUsageEvent> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// The journal's events from `since_ms` on, in the order it holds them.
fn read(dir: &Path, since_ms: i64) -> Vec<RawUsageEvent> {
    day_files(dir)
        .iter()
        .flat_map(|path| events_in(path))
        .filter(|event| event.at_ms >= since_ms)
        .collect()
}

/// The journal's events from `since_ms` on that lie before the first of
/// `live`, the events Android still holds, followed by those. Android moves
/// its stored history when the clock is corrected while the journal keeps
/// the times it copied, so where both hold the same play, Android's copy in
/// the current time counts.
pub fn read_before(dir: &Path, since_ms: i64, live: Vec<RawUsageEvent>) -> Vec<RawUsageEvent> {
    let first_live = live.iter().map(|event| event.at_ms).min();
    let mut events: Vec<RawUsageEvent> = read(dir, since_ms)
        .into_iter()
        .filter(|event| first_live.is_none_or(|first| event.at_ms < first))
        .collect();
    events.extend(live);
    events
}

/// Removes the files whose every event lies before `read_until_ms`, which
/// no read needs again. The newest file stays, as the worker may still be
/// writing it.
pub fn prune(dir: &Path, read_until_ms: i64) {
    let files = day_files(dir);
    let Some((_, older)) = files.split_last() else {
        return;
    };
    for path in older {
        let done = events_in(path)
            .iter()
            .all(|event| event.at_ms < read_until_ms);
        if done && let Err(error) = fs::remove_file(path) {
            warn!("could not remove {}: {error}", path.display());
        }
    }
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
    fn reads_the_days_in_order_from_where_the_last_read_stopped() {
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
            read(&dir, 150),
            [paused(200, "a"), resumed(300, "b"), paused(400, "b")]
        );
        assert!(read(&dir.join("missing"), 0).is_empty());
    }

    #[test]
    fn the_journal_counts_only_before_what_android_still_holds() {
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
            read_before(&dir, 150, live),
            [paused(200, "a"), resumed(297, "b"), paused(397, "b")]
        );
        // With nothing from Android the journal counts whole.
        assert_eq!(read_before(&dir, 0, Vec::new()), read(&dir, 0));
        assert_eq!(read(&dir, 0).len(), 4);
    }

    #[test]
    fn prunes_the_days_no_read_needs_again_but_never_the_newest() {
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
    fn leaves_the_packages_for_the_worker() {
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
