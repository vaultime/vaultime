// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::GameObservation;
use crate::constants::{
    FOLDER_MATCH_LAUNCHERS, INSTALL_FOLDER_REFRESH, PROCESS_ACTIVITY_CPU_PERCENT,
};
use crate::db::models::Game;
use crate::discovery::metadata::is_likely_game_executable;
use crate::paths::file_name;
use crate::platform::activity::ActivitySnapshot;
use crate::platform::process::{
    ExecutableIndex, FolderIndex, InstallFolder, Mounts, ProcessList, RunningProcess,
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

    matched
        .into_iter()
        .map(|(game_id, found)| {
            (
                game_id.to_owned(),
                observe_game_processes(&found, activity_snapshot, &cpu),
            )
        })
        .collect()
}

/// The programs of the library's games and the install folders of their
/// own, indexed to match processes against. Built when the library is read
/// and again once its folders are resolved anew.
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
        let executables = ExecutableIndex::new(
            games
                .iter()
                .map(|game| game.executable_path.as_deref().unwrap_or_default()),
        );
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

fn observe_game_processes(
    matched_processes: &[&RunningProcess],
    activity_snapshot: &ActivitySnapshot,
    cpu: &HashMap<u32, f32>,
) -> GameObservation {
    if matched_processes.is_empty() {
        return GameObservation::default();
    }

    let has_foreground_window = activity_snapshot
        .foreground_pid
        .is_some_and(|foreground_pid| {
            matched_processes
                .iter()
                .any(|process| process.pid == foreground_pid)
        });

    let has_process_activity = matched_processes.iter().any(|process| {
        cpu.get(&process.pid)
            .is_some_and(|usage| *usage >= PROCESS_ACTIVITY_CPU_PERCENT)
    });

    GameObservation {
        is_running: true,
        has_foreground_window,
        has_process_activity,
    }
}
