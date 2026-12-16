// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the processes of each tracked game do on a tick: which run, which
//! is in front and how busy they are. gamescope shows the game it runs
//! inside its own window, so its window in front counts for a game whose
//! process runs below it, see `fronts`, gamescope known by its program, or
//! by its name where file capabilities hide the program. With a launcher
//! or another game below the same gamescope, its own root tells which of
//! them it shows, see `gamescope::shown_inside`, on the display the game's
//! processes name in their `DISPLAY`.

use super::{Front, GameObservation};
use crate::constants::{
    FOLDER_MATCH_LAUNCHERS, INSTALL_FOLDER_REFRESH, PROCESS_ACTIVITY_CPU_PERCENT,
    PROCESS_ANCESTRY_MAX,
};
use crate::db::models::Game;
use crate::discovery::bundle;
use crate::discovery::metadata::is_likely_game_executable;
use crate::paths::file_name;
use crate::platform::activity::ActivitySnapshot;
use crate::platform::process::{
    self, ExecutableIndex, FolderIndex, InstallFolder, Mounts, ProcessList, RunningProcess,
};
use serde::Serialize;
use std::collections::HashMap;
use std::time::Instant;

/// What each tracked game with an executable is doing right now. `index`
/// is the one of `games`.
pub(super) fn observe_games(
    games: &[Game],
    index: &GameIndex,
    processes: &[RunningProcess],
    activity_snapshot: &ActivitySnapshot,
    list: &mut ProcessList,
) -> HashMap<String, GameObservation> {
    let matched: Vec<(&str, Vec<&RunningProcess>)> = games
        .iter()
        .zip(index.processes_once(processes))
        .filter(|(game, _)| game.executable_path.is_some())
        .map(|(game, found)| (game.id.as_str(), found))
        .collect();

    // CPU usage only stands in where the foreground window or input cannot be
    // read, also for a tick whose read of the input failed, so it is
    // measured there only and for the game processes alone.
    let cpu = if activity_snapshot.foreground_supported && activity_snapshot.idle.is_read() {
        HashMap::new()
    } else {
        let pids: Vec<u32> = matched
            .iter()
            .flat_map(|(_, found)| found.iter().map(|process| process.pid))
            .collect();
        list.cpu_usage(&pids)
    };

    let fronts = fronts(
        &matched,
        processes,
        activity_snapshot.foreground_pid,
        process::parent_of,
        shown_inside,
    );
    matched
        .into_iter()
        .zip(fronts)
        .map(|((game_id, found), front)| {
            (
                game_id.to_owned(),
                observe_game_processes(&found, front, &cpu),
            )
        })
        .collect()
}

/// The programs that show the games they run inside a window of their own,
/// by the file names of their programs. One whose program cannot be read,
/// as gamescope given file capabilities, which keep others from reading its
/// program, goes by its name, which its main thread may take from its
/// threads, as gamescope's takes `gamescope-wl`.
const NESTING_PROGRAMS: [&str; 1] = ["gamescope"];

/// The launchers whose games Vaultime finds, by the file names of their
/// programs, whatever their case: the Linux clients, and the Windows ones
/// as Wine runs them. Inside gamescope's window their library may have the
/// focus while a game they started runs there.
const LAUNCHER_PROGRAMS: [&str; 15] = [
    "steam",
    "heroic",
    "lutris",
    "itch",
    "battle.net.exe",
    "epicgameslauncher.exe",
    "galaxyclient.exe",
    "eadesktop.exe",
    "upc.exe",
    "ubisoftconnect.exe",
    "riot client.exe",
    "riotclientservices.exe",
    "amazon games.exe",
    "itch.exe",
    "wgc.exe",
];

fn runs_nesting_program(process: &RunningProcess) -> bool {
    match process.exe_path.as_deref() {
        Some(path) => file_name(path).is_some_and(|name| NESTING_PROGRAMS.contains(&name)),
        None => NESTING_PROGRAMS.iter().any(|program| {
            process
                .name
                .strip_prefix(program)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        }),
    }
}

/// Whether `process` runs a launcher, by its program, the Windows program
/// Wine runs, which its command line names, or its name, by which a script
/// goes.
fn runs_launcher(process: &RunningProcess) -> bool {
    [
        process.exe_path.as_deref().and_then(file_name),
        process.command.as_deref().and_then(file_name),
        Some(process.name.as_str()),
    ]
    .into_iter()
    .flatten()
    .any(|name| {
        LAUNCHER_PROGRAMS
            .iter()
            .any(|launcher| name.eq_ignore_ascii_case(launcher))
    })
}

/// The programs of the library's games, the one inside an app bundle for a
/// game named by its bundle, see `bundle::runs_for`, and the install
/// folders of their own, indexed to match processes against. Built when the
/// library is read and again once its folders are resolved anew.
pub(super) struct GameIndex {
    games: usize,
    executables: ExecutableIndex,
    own_folders: FolderIndex,
    /// The game each game counts as, by position, from `links`.
    shown: Vec<String>,
    /// When each game was added and its id, by position, so the oldest
    /// comes first.
    age: Vec<(String, String)>,
    /// When `FolderCache` resolved the folders it holds.
    resolved_at: Instant,
}

impl GameIndex {
    /// The index of `games`, which count as the games `links` names.
    pub(super) fn new(
        games: &[Game],
        links: &HashMap<String, String>,
        folders: &mut FolderCache,
    ) -> Self {
        let programs: Vec<String> = games
            .iter()
            .map(|game| {
                game.executable_path
                    .as_deref()
                    .map_or_default(bundle::runs_for)
            })
            .collect();
        let executables = ExecutableIndex::new(programs.iter().map(String::as_str));
        let mut own_folders = FolderIndex::default();
        for (position, game) in games.iter().enumerate() {
            if game.executable_path.is_some()
                && let Some(folder) = own_folder(game)
            {
                own_folders.add(position, folders.get(folder));
            }
        }
        Self {
            games: games.len(),
            executables,
            own_folders,
            shown: games
                .iter()
                .map(|game| links.get(&game.id).unwrap_or(&game.id).clone())
                .collect(),
            age: games
                .iter()
                .map(|game| (game.created_at.clone(), game.id.clone()))
                .collect(),
            resolved_at: folders.resolved_at,
        }
    }

    /// Whether its folders are the ones `folders` holds now.
    pub(super) fn is_current(&self, folders: &FolderCache) -> bool {
        self.resolved_at == folders.resolved_at
    }

    /// The running processes of each game, in the order of the games: those
    /// that run its executable and, where its launcher gives it a folder of
    /// its own, the game programs in that folder. A game without an
    /// executable has none.
    #[cfg(test)]
    pub(super) fn processes_of<'a>(
        &self,
        processes: &'a [RunningProcess],
    ) -> Vec<Vec<&'a RunningProcess>> {
        let mut found = vec![Vec::new(); self.games];
        for process in processes {
            for position in self.positions(process).1 {
                found[position].push(process);
            }
        }
        found
    }

    /// `processes_of`, but each process for one game, as a process runs one
    /// game and two rows that both took it would count its play twice, as
    /// after a restore and a merge brought a second row of one program.
    /// Where games that count as different games take it, the one that runs
    /// it as its program goes before one whose folder holds it, then the
    /// oldest. Installs that count as one game all keep it, as their copies
    /// count once.
    pub(super) fn processes_once<'a>(
        &self,
        processes: &'a [RunningProcess],
    ) -> Vec<Vec<&'a RunningProcess>> {
        let mut found = vec![Vec::new(); self.games];
        for process in processes {
            let (by_program, positions) = self.positions(process);
            let Some(first) = positions
                .iter()
                .copied()
                .min_by_key(|position| (!by_program.contains(position), &self.age[*position]))
            else {
                continue;
            };
            let shown = &self.shown[first];
            for position in positions {
                if self.shown[position] == *shown {
                    found[position].push(process);
                }
            }
        }
        found
    }

    /// The games that run the process as their program, and those with the
    /// games whose own folder holds it as a game program, by position.
    fn positions(&self, process: &RunningProcess) -> (Vec<usize>, Vec<usize>) {
        let by_program = self.executables.matches(process);
        let mut positions = by_program.clone();
        let in_own_folders = self.own_folders.containing(process);
        if !in_own_folders.is_empty() && runs_a_game_program(process) {
            positions.extend(in_own_folders);
            positions.sort_unstable();
            positions.dedup();
        }
        (by_program, positions)
    }

    /// Whether a game of the library runs the process, as `processes_of`
    /// matches it.
    pub(super) fn claims(&self, process: &RunningProcess) -> bool {
        self.executables.any(process)
            || (!self.own_folders.containing(process).is_empty() && runs_a_game_program(process))
    }
}

/// Whether the program a process runs is named like a game. Its file name
/// decides, as Linux cuts the process name to 15 characters, and for Wine
/// the Windows program it runs.
fn runs_a_game_program(process: &RunningProcess) -> bool {
    process
        .program()
        .and_then(|(path, _)| file_name(path))
        .is_some_and(is_likely_game_executable)
}

/// The install folder whose game programs count for the game too, as its
/// launcher gives every game a folder of its own.
pub(super) fn own_folder(game: &Game) -> Option<&str> {
    let source = game.launcher_source.as_deref()?;
    if FOLDER_MATCH_LAUNCHERS.contains(&source) {
        game.install_folder.as_deref()
    } else {
        None
    }
}

/// What the tracker makes of a game's install folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum FolderMatch {
    /// Only the game's program counts, as its launcher gives games no folder
    /// of their own, or the game names no folder or program, or is not
    /// tracked here.
    Unused,
    /// Any game program in the folder counts too.
    Counts,
    /// Only the program counts, as the folder is a whole drive or share.
    Refused,
}

/// Whether the game programs in a game's install folder count for it. This
/// resolves the folder's links and mounts.
pub fn folder_match(game: &Game) -> FolderMatch {
    // The tracker watches the games `list_local_games` lists.
    let this = crate::integrity::ledger::this_device().ok();
    let local = game.origin_device_id.is_none() || game.origin_device_id == this;
    let tracked = game.executable_path.is_some() && local;
    match own_folder(game).filter(|_| tracked) {
        None => FolderMatch::Unused,
        Some(folder) if InstallFolder::new(folder).is_refused() => FolderMatch::Refused,
        Some(_) => FolderMatch::Counts,
    }
}

/// Install folders with their links resolved, so a tick needs no file
/// system calls. Links are resolved again after `INSTALL_FOLDER_REFRESH`.
pub(super) struct FolderCache {
    pub(super) folders: HashMap<String, InstallFolder>,
    /// The mounts the folders are resolved against, read with the first.
    mounts: Option<Mounts>,
    pub(super) resolved_at: Instant,
}

impl Default for FolderCache {
    fn default() -> Self {
        Self {
            folders: HashMap::new(),
            mounts: None,
            resolved_at: Instant::now(),
        }
    }
}

impl FolderCache {
    pub(super) fn expire(&mut self) {
        if self.resolved_at.elapsed() >= INSTALL_FOLDER_REFRESH {
            self.folders.clear();
            self.mounts = None;
            self.resolved_at = Instant::now();
        }
    }

    pub(super) fn get(&mut self, folder: &str) -> &InstallFolder {
        if !self.folders.contains_key(folder) {
            let mounts = self.mounts.get_or_insert_with(Mounts::read);
            self.folders.insert(
                folder.to_owned(),
                InstallFolder::with_mounts(folder, mounts),
            );
        }
        &self.folders[folder]
    }
}

/// What a game whose processes are `matched_processes` does, with `front`
/// where the window in front leaves it.
fn observe_game_processes(
    matched_processes: &[&RunningProcess],
    front: Front,
    cpu: &HashMap<u32, f32>,
) -> GameObservation {
    if matched_processes.is_empty() {
        return GameObservation::default();
    }

    let has_process_activity = matched_processes.iter().any(|process| {
        cpu.get(&process.pid)
            .is_some_and(|usage| *usage >= PROCESS_ACTIVITY_CPU_PERCENT)
    });

    GameObservation {
        is_running: true,
        front,
        has_process_activity,
    }
}

/// What a program that shows the games it runs nested in its window shows
/// there, asked with the game processes `inside` it: the process and
/// whether that is known, see `gamescope::shown_inside`.
#[cfg(target_os = "linux")]
fn shown_inside(inside: Vec<u32>) -> (Option<u32>, bool) {
    crate::platform::gamescope::shown_inside(inside)
}

#[cfg(not(target_os = "linux"))]
fn shown_inside(_inside: Vec<u32>) -> (Option<u32>, bool) {
    (None, false)
}

/// Where the window in front, of process `front`, leaves each of `games` by
/// its processes: shown where it is a window of the game's own, or the
/// window of a program that shows the games it runs nested in it, of
/// `processes`, with the game running below it by `parent_of`, which names
/// each process's parent. Launchers start the games they run too, so only
/// such a program counts for the programs below it. Where `shown_inside`,
/// asked with the game processes below it, tells which process it shows, a
/// game there counts only while that is one of its own or runs below one,
/// and else a launcher or another game below it makes which of them has the
/// focus there unknown.
pub(super) fn fronts(
    games: &[(&str, Vec<&RunningProcess>)],
    processes: &[RunningProcess],
    front: Option<u32>,
    parent_of: impl Fn(u32) -> Option<u32>,
    shown_inside: impl FnOnce(Vec<u32>) -> (Option<u32>, bool),
) -> Vec<Front> {
    let own = |found: &[&RunningProcess]| {
        front.is_some_and(|front| found.iter().any(|process| process.pid == front))
    };
    let nesting = front.filter(|&front| {
        processes
            .iter()
            .any(|process| process.pid == front && runs_nesting_program(process))
    });
    let Some(nesting) = nesting else {
        return games
            .iter()
            .map(|(_, found)| {
                if own(found) {
                    Front::Shown
                } else {
                    Front::Hidden
                }
            })
            .collect();
    };
    let below = |pid| descends_from(pid, nesting, &parent_of);
    let nested: Vec<bool> = games
        .iter()
        .map(|(_, found)| found.iter().any(|process| below(process.pid)))
        .collect();
    let inside: Vec<u32> = games
        .iter()
        .flat_map(|(_, found)| found.iter().map(|process| process.pid))
        .filter(|&pid| below(pid))
        .collect();
    let (shown, known) = if inside.is_empty() {
        (None, false)
    } else {
        shown_inside(inside)
    };
    let holds_shown = |found: &[&RunningProcess]| {
        shown.is_some_and(|shown| {
            found.iter().any(|process| {
                process.pid == shown || descends_from(shown, process.pid, &parent_of)
            })
        })
    };
    let alone = nested.iter().filter(|&&nested| nested).count() == 1
        && !processes
            .iter()
            .any(|process| runs_launcher(process) && below(process.pid));
    games
        .iter()
        .zip(nested)
        .map(|((_, found), nested)| match (own(found), nested) {
            (true, _) => Front::Shown,
            (false, true) if known && holds_shown(found) => Front::Shown,
            (false, true) if known => Front::Hidden,
            (false, true) if alone => Front::Shown,
            (false, true) => Front::Unknown,
            (false, false) => Front::Hidden,
        })
        .collect()
}

/// Whether process `pid` runs below `ancestor`, looking up to
/// `PROCESS_ANCESTRY_MAX` parents.
fn descends_from(pid: u32, ancestor: u32, parent_of: impl Fn(u32) -> Option<u32>) -> bool {
    let mut current = pid;
    for _ in 0..PROCESS_ANCESTRY_MAX {
        match parent_of(current) {
            Some(parent) if parent == ancestor => return true,
            Some(parent) if parent != 0 && parent != current => current = parent,
            _ => return false,
        }
    }
    false
}
