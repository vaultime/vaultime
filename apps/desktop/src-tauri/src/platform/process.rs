// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Process enumeration and game executable matching. Programs of other users
//! who are signed in to this computer too are left out, as what they play
//! is not this player's.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use sysinfo::UpdateKind;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[cfg(not(windows))]
use crate::constants::PROCESS_SETTLED_SECS;
use crate::paths::{file_name, path_key};

/// A snapshot of a running process relevant for game matching.
#[derive(Debug, Clone, PartialEq)]
pub struct RunningProcess {
    /// OS process ID.
    pub pid: u32,
    /// Process name, for example "game.exe".
    pub name: String,
    /// Full executable path, if available.
    pub exe_path: Option<String>,
    /// First word of the command line. Wine puts the Windows path of the game
    /// there, while the executable path is Wine's own.
    pub command: Option<String>,
    /// `path_key` of `exe_path`, worked out once for all the install folders
    /// a tick checks it against.
    exe_key: Option<String>,
    /// The Windows program Wine runs from its drive Z, which is the root of
    /// the file system, as a path here with its `path_key`.
    wine_program: Option<(String, String)>,
}

impl RunningProcess {
    pub fn new(pid: u32, name: String, exe_path: Option<String>, command: Option<String>) -> Self {
        let exe_key = exe_path.as_deref().map(path_key);
        let wine_program = command.as_deref().and_then(wine_path).map(|path| {
            let key = path_key(&path);
            (path, key)
        });
        Self {
            pid,
            name,
            exe_path,
            command,
            exe_key,
            wine_program,
        }
    }

    /// `path_key` of its program's own path.
    pub fn exe_key(&self) -> Option<&str> {
        self.exe_key.as_deref()
    }

    /// The path and the path key of the program it runs: the Windows program
    /// Wine runs from drive Z, else its own, so a game Wine runs lies in its
    /// folder as a native one does.
    pub fn program(&self) -> Option<(&str, &str)> {
        if let Some((path, key)) = &self.wine_program {
            return Some((path, key));
        }
        Some((self.exe_path.as_deref()?, self.exe_key.as_deref()?))
    }
}

/// The path here of a Windows path on Wine's drive Z, the root of the file
/// system.
#[cfg(unix)]
fn wine_path(command: &str) -> Option<String> {
    let rest = command
        .strip_prefix("Z:")
        .or_else(|| command.strip_prefix("z:"))?;
    rest.starts_with('\\').then(|| rest.replace('\\', "/"))
}

/// Wine runs no Windows program on Windows.
#[cfg(not(unix))]
fn wine_path(_command: &str) -> Option<String> {
    None
}

/// The running processes, read once per tick.
///
/// On Windows each tick takes the list of process ids and the program of
/// each id, read without opening the process, which any process allows. An
/// id that still names the program it named before is the same process, so
/// only new processes are opened, once, for the path Windows shows for their
/// program, and Windows is asked which login sessions they belong to.
/// Elsewhere sysinfo reads the list, whose process each one is and each
/// path, with each name and command line read again when the path changed
/// and while the process is young.
pub struct ProcessList {
    /// Measures the CPU time of game processes, where it stands in for
    /// input, and lists the processes outside Windows.
    system: System,
    /// The CPU time in milliseconds each measured process had used, and
    /// when that was read.
    cpu_times: HashMap<u32, (u64, Instant)>,
    #[cfg(windows)]
    known: HashMap<u32, Known>,
    /// Takes the paths read, kept between ticks.
    #[cfg(windows)]
    buffer: Vec<u16>,
    /// What each process ran at the last tick.
    #[cfg(not(windows))]
    programs: HashMap<u32, Program>,
    /// Lets a test have the list fail to load, as the system may.
    #[cfg(test)]
    pub(crate) failing: bool,
}

/// What a process runs, as a tick saw it.
#[cfg(not(windows))]
struct Program {
    /// When the process started, so an id taken over by a new process with
    /// the same program, as every Wine process has, is not taken for it.
    started: u64,
    /// The process as the tick read it, kept whole so its path key is
    /// worked out once.
    process: RunningProcess,
}

#[cfg(not(windows))]
impl Program {
    /// Whether a tick keeps what it saw of a process before: it started at
    /// the same time and runs the same path, with a command line once it
    /// runs one. A tick in the middle of an `exec` sees the new path before
    /// the new name and command line, and a loader like Wine renames its
    /// process and moves the game's path over its command line early in its
    /// start, so a process younger than `PROCESS_SETTLED_SECS` is read again.
    fn holds(&self, started: u64, exe_path: Option<&str>, run_time_secs: u64) -> bool {
        self.started == started
            && self.process.exe_path.as_deref() == exe_path
            && (self.process.command.is_some() || exe_path.is_none())
            && run_time_secs >= PROCESS_SETTLED_SECS
    }
}

/// A process seen in an earlier tick.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq)]
struct Known {
    /// The program as the id names it, in the form of the kernel.
    image: String,
    /// The process as the tick read it, kept whole so its path key is
    /// worked out once. None for one of another login session, which never
    /// counts.
    process: Option<RunningProcess>,
    /// Whether Windows told its login session. One it did not tell counts as
    /// this one's, and the next tick asks again.
    placed: bool,
}

impl Default for ProcessList {
    fn default() -> Self {
        Self {
            // sysinfo fails only on systems it does not support, and it
            // supports Windows, Linux and macOS.
            system: System::new().expect("sysinfo supports this system"),
            cpu_times: HashMap::new(),
            #[cfg(windows)]
            known: HashMap::new(),
            #[cfg(windows)]
            buffer: Vec::new(),
            #[cfg(not(windows))]
            programs: HashMap::new(),
            #[cfg(test)]
            failing: false,
        }
    }
}

impl ProcessList {
    /// The processes running now. Empty only when the list failed to load.
    #[cfg(windows)]
    pub fn refresh(&mut self) -> Vec<RunningProcess> {
        #[cfg(test)]
        if self.failing {
            return Vec::new();
        }
        let Some(ids) = windows_list::process_ids() else {
            return Vec::new();
        };
        let buffer = &mut self.buffer;
        // Read once, for the first new process of the tick.
        let mut in_session = None;
        self.known = carry_over(
            std::mem::take(&mut self.known),
            ids,
            |pid| windows_list::image_by_id(pid, buffer),
            |pid| {
                in_session
                    .get_or_insert_with(windows_list::ids_in_this_session)
                    .as_ref()
                    .map(|ids| ids.contains(&pid))
            },
            windows_list::shown_path,
        );
        self.known
            .values()
            .filter_map(|known| known.process.clone())
            .collect()
    }

    /// The processes running now. Empty only when the list failed to load.
    #[cfg(not(windows))]
    pub fn refresh(&mut self) -> Vec<RunningProcess> {
        #[cfg(test)]
        if self.failing {
            return Vec::new();
        }
        // A launcher script that ends in `exec` hands its id and start time
        // to the game, which sysinfo takes for the same process, so the path
        // is read at every tick. sysinfo reads the name and command line only
        // for a new process. CPU time is measured for the game processes
        // alone, as reading it for every process costs twice as much as the
        // whole list.
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::Always)
                .with_cmd(UpdateKind::OnlyIfNotSet)
                .with_user(UpdateKind::OnlyIfNotSet),
        );
        // SAFETY: getuid has no preconditions and cannot fail.
        let me = unsafe { libc::getuid() };
        let mut before = std::mem::take(&mut self.programs);
        for process in self.system.processes().values() {
            if process
                .user_id()
                .is_some_and(|user| is_of_another_player(**user, me))
            {
                continue;
            }
            let pid = process.pid().as_u32();
            let exe_path = process.exe().map(|exe| exe.to_string_lossy().into_owned());
            let started = process.start_time();
            let program = match before.remove(&pid) {
                Some(program)
                    if program.holds(started, exe_path.as_deref(), process.run_time()) =>
                {
                    program
                }
                // The same process runs another program now, is still young,
                // or the id names a new process. Read from `/proc`, as sysinfo
                // reads them once and a start time that moved with the clock
                // leaves its own copy as it was.
                Some(_) => Program {
                    started,
                    process: RunningProcess::new(
                        pid,
                        proc_file(pid, "comm").map_or_else(
                            || process.name().to_string_lossy().into_owned(),
                            |comm| comm.trim_end().to_owned(),
                        ),
                        exe_path,
                        proc_file(pid, "cmdline").map_or_else(
                            || first_arg(process.cmd()),
                            |line| {
                                line.split('\0')
                                    .next()
                                    .filter(|arg| !arg.is_empty())
                                    .map(str::to_owned)
                            },
                        ),
                    ),
                },
                None => Program {
                    started,
                    process: RunningProcess::new(
                        pid,
                        process.name().to_string_lossy().into_owned(),
                        exe_path,
                        first_arg(process.cmd()),
                    ),
                },
            };
            self.programs.insert(pid, program);
        }
        self.programs
            .values()
            .map(|program| program.process.clone())
            .collect()
    }

    /// CPU usage of the given processes in percent of one core, since the
    /// last call that measured them. A process measured for the first time
    /// reads 0. It comes from the CPU time each process used, as the list
    /// refresh moves the start of sysinfo's own measure on Linux.
    pub fn cpu_usage(&mut self, pids: &[u32]) -> HashMap<u32, f32> {
        let pids: Vec<Pid> = pids.iter().copied().map(Pid::from_u32).collect();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        let now = Instant::now();
        let before = std::mem::take(&mut self.cpu_times);
        let mut usage = HashMap::with_capacity(pids.len());
        for pid in pids {
            let Some(process) = self.system.process(pid) else {
                continue;
            };
            let (pid, used_ms) = (pid.as_u32(), process.accumulated_cpu_time());
            let percent = before.get(&pid).map_or(0.0, |&(used_before_ms, at)| {
                let elapsed = now.saturating_duration_since(at);
                let used = Duration::from_millis(used_ms.saturating_sub(used_before_ms));
                if elapsed.is_zero() {
                    0.0
                } else {
                    used.div_duration_f32(elapsed) * 100.0
                }
            });
            self.cpu_times.insert(pid, (used_ms, now));
            usage.insert(pid, percent);
        }
        usage
    }
}

/// Whether a process of the user `user` is another player's than `me`. One
/// of root may be a game this player started through it.
#[cfg(any(not(windows), test))]
fn is_of_another_player(user: u32, me: u32) -> bool {
    user != me && user != 0
}

/// The first word of a command line as sysinfo read it.
#[cfg(not(windows))]
fn first_arg(cmd: &[std::ffi::OsString]) -> Option<String> {
    cmd.first().map(|arg| arg.to_string_lossy().into_owned())
}

/// A file of a process in `/proc`, none once the process ended.
#[cfg(not(windows))]
fn proc_file(pid: u32, file: &str) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/{file}")).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The parent of process `pid`, None once it ended and outside Linux, where
/// no program a game runs nested in is read.
pub fn parent_of(pid: u32) -> Option<u32> {
    #[cfg(target_os = "linux")]
    return parent_in_stat(&proc_file(pid, "stat")?);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// The parent in the stat line of a process, which follows its name in
/// brackets, and that name may hold any character.
#[cfg(any(target_os = "linux", test))]
fn parent_in_stat(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The processes of `ids`, those of `known` kept where their id still names
/// the same program. Processes that ended since the list was taken, and those
/// that run no program file, like the system's own, are left out. Of a new
/// process `is_ours` says once whether it belongs to this login session,
/// none where that does not read, and `shown_path` reads its path once
/// where it does.
#[cfg(any(windows, test))]
fn carry_over(
    mut known: HashMap<u32, Known>,
    ids: Vec<u32>,
    mut image_of: impl FnMut(u32) -> Option<String>,
    mut is_ours: impl FnMut(u32) -> Option<bool>,
    mut shown_path: impl FnMut(u32) -> Option<String>,
) -> HashMap<u32, Known> {
    let mut current = HashMap::with_capacity(ids.len());
    for pid in ids {
        let Some(image) = image_of(pid) else {
            continue;
        };
        let process = match known.remove(&pid) {
            Some(process) if process.image == image && process.placed => process,
            _ => {
                let Some(name) = file_name(&image).map(str::to_owned) else {
                    continue;
                };
                let ours = is_ours(pid);
                Known {
                    process: ours
                        .unwrap_or(true)
                        .then(|| RunningProcess::new(pid, name, shown_path(pid), None)),
                    placed: ours.is_some(),
                    image,
                }
            }
        };
        current.insert(pid, process);
    }
    current
}

#[cfg(windows)]
mod windows_list {
    use std::collections::HashSet;

    use windows_sys::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, STATUS_INFO_LENGTH_MISMATCH,
        UNICODE_STRING,
    };
    use windows_sys::Win32::System::ProcessStatus::EnumProcesses;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFOW, WTSEnumerateProcessesW, WTSFreeMemory,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    use crate::constants::{PROCESS_IDS_FIRST, PROCESS_PATH_UNITS_FIRST};

    /// The class of `NtQuerySystemInformation` that names the program of
    /// one process by its id. Windows has kept it since Vista without
    /// documenting it.
    const SYSTEM_PROCESS_ID_INFORMATION: SYSTEM_INFORMATION_CLASS = 88;

    /// The longest path Windows knows, in UTF-16 units.
    const LONG_PATH_UNITS: usize = 32_768;

    /// The most UTF-16 units a kernel string holds, its length being 16 bits
    /// of bytes.
    const NAME_UNITS_MAX: usize = 32_767;

    #[repr(C)]
    struct ProcessIdInformation {
        process_id: usize,
        image_name: UNICODE_STRING,
    }

    /// The ids of the running processes. Processes that ended are left out,
    /// also while something still holds them open.
    pub fn process_ids() -> Option<Vec<u32>> {
        let mut ids = vec![0_u32; PROCESS_IDS_FIRST];
        loop {
            let bytes = u32::try_from(size_of_val(ids.as_slice())).ok()?;
            let mut used = 0;
            // SAFETY: `ids` holds `bytes` bytes and outlives the call, which
            // writes how many it filled into `used`.
            if unsafe { EnumProcesses(ids.as_mut_ptr(), bytes, &raw mut used) } == 0 {
                return None;
            }
            // A list that fills the room may have been cut short.
            if used < bytes {
                ids.truncate(used as usize / size_of::<u32>());
                return Some(ids);
            }
            ids.resize(ids.len() * 2, 0);
        }
    }

    /// The ids of the processes in this login session, none where Windows
    /// does not tell. Its list names the session of other users' processes
    /// too, which one of them alone tells only to who may open it.
    pub fn ids_in_this_session() -> Option<HashSet<u32>> {
        let mut first: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the call writes where its list begins and how many entries
        // it has.
        let read = unsafe {
            WTSEnumerateProcessesW(
                WTS_CURRENT_SERVER_HANDLE,
                0,
                1,
                &raw mut first,
                &raw mut count,
            )
        };
        if read == 0 || first.is_null() {
            return None;
        }
        // SAFETY: the call above filled `count` entries from `first` on.
        let sessions: Vec<(u32, u32)> =
            unsafe { std::slice::from_raw_parts(first, count as usize) }
                .iter()
                .map(|process| (process.ProcessId, process.SessionId))
                .collect();
        // SAFETY: the list came from the call above, is freed once and not
        // read after.
        unsafe { WTSFreeMemory(first.cast()) };
        let me = std::process::id();
        let (_, mine) = *sessions.iter().find(|(pid, _)| *pid == me)?;
        Some(
            sessions
                .into_iter()
                .filter(|(_, session)| *session == mine)
                .map(|(pid, _)| pid)
                .collect(),
        )
    }

    /// The program of a process, as the kernel names it, read without
    /// opening the process. None once the process ended, and empty for one
    /// that runs no program file.
    pub fn image_by_id(pid: u32, buffer: &mut Vec<u16>) -> Option<String> {
        if buffer.len() < PROCESS_PATH_UNITS_FIRST {
            buffer.resize(PROCESS_PATH_UNITS_FIRST, 0);
        }
        loop {
            let room = u16::try_from(buffer.len() * 2).unwrap_or(u16::MAX - 1);
            let mut info = ProcessIdInformation {
                process_id: usize::try_from(pid).ok()?,
                image_name: UNICODE_STRING {
                    Length: 0,
                    MaximumLength: room,
                    Buffer: buffer.as_mut_ptr(),
                },
            };
            let size = u32::try_from(size_of::<ProcessIdInformation>()).ok()?;
            // SAFETY: `info` points at `buffer`, which holds `room` bytes,
            // and both outlive the call.
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_ID_INFORMATION,
                    (&raw mut info).cast(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            // The call names the room the path needs when it lacked it, and
            // where it names none the path gets all the room there is.
            let needed = usize::from(info.image_name.MaximumLength).div_ceil(2);
            let room_after = if needed > buffer.len() {
                needed
            } else {
                NAME_UNITS_MAX
            };
            if status == STATUS_INFO_LENGTH_MISMATCH && room_after > buffer.len() {
                buffer.resize(room_after, 0);
                continue;
            }
            if status < 0 {
                return None;
            }
            let units = usize::from(info.image_name.Length) / 2;
            return Some(String::from_utf16_lossy(&buffer[..units]));
        }
    }

    /// The path of the program a process runs, as Windows shows it. Reading
    /// it opens the process, which elevated processes allow too, but not
    /// protected ones.
    pub fn shown_path(pid: u32) -> Option<String> {
        // SAFETY: plain call, a failure returns null.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let path = path_of(handle);
        // SAFETY: the handle came from OpenProcess and is closed once.
        unsafe { CloseHandle(handle) };
        path
    }

    fn path_of(handle: HANDLE) -> Option<String> {
        let mut path = vec![0_u16; PROCESS_PATH_UNITS_FIRST];
        loop {
            let mut units = u32::try_from(path.len()).ok()?;
            // SAFETY: `path` holds `units` units and outlives the call, which
            // writes how many it used back into `units`.
            let read = unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    path.as_mut_ptr(),
                    &raw mut units,
                )
            };
            if read != 0 {
                return Some(String::from_utf16_lossy(&path[..units as usize]));
            }
            // SAFETY: plain call, about the call above on this thread.
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
                || path.len() >= LONG_PATH_UNITS
            {
                return None;
            }
            path.resize(LONG_PATH_UNITS, 0);
        }
    }
}

/// Checks whether a running process matches a game's registered executable.
///
/// The full path decides when the process has one, so two games that share a
/// file name like `Game.exe` stay apart. A different path still matches when
/// both lead to the same file, for example through a junction or a symlinked
/// library folder. The file name alone decides when the path is hidden, as for
/// protected processes, or when it belongs to a loader such as Wine, which
/// keeps the game's name but reports its own path.
pub fn matches_executable(process: &RunningProcess, game_executable: &str) -> bool {
    let Some(game_name) = file_name(game_executable) else {
        return false;
    };
    let Some(exe) = &process.exe_path else {
        return names_equal(&process.name, game_name);
    };

    // Names first, they rule out almost every process without allocating.
    match file_name(exe) {
        Some(exe_name) if names_equal(exe_name, game_name) => {
            paths_equal(exe, game_executable) || same_file(exe, game_executable)
        }
        // A loader such as Wine. Linux cuts process names to 15 characters,
        // so the Windows path at the start of the command line is checked too.
        Some(exe_name) if !names_equal(exe_name, &process.name) => {
            names_equal(&process.name, game_name)
                || process
                    .command
                    .as_deref()
                    .and_then(file_name)
                    .is_some_and(|name| names_equal(name, game_name))
        }
        _ => false,
    }
}

/// Whether the process runs a program from inside `folder`, at any depth.
#[cfg(test)]
pub fn runs_from_folder(process: &RunningProcess, folder: &str) -> bool {
    InstallFolder::new(folder).contains(process)
}

/// A game's install folder, resolved once, so checking many processes
/// against it needs no file system calls. It is also compared with links
/// resolved, so a library behind a junction or symlink still counts.
pub struct InstallFolder {
    keys: Vec<String>,
}

impl InstallFolder {
    pub fn new(folder: &str) -> Self {
        Self::with_mounts(folder, &Mounts::read())
    }

    /// `new` against the mounts read once for all the folders resolved
    /// together.
    pub fn with_mounts(folder: &str, mounts: &Mounts) -> Self {
        // The root of a drive or share holds every program on it, so it
        // never counts as a game's folder, also where a link leads there.
        if !below_a_root(folder) {
            return Self { keys: Vec::new() };
        }
        let resolved = std::fs::canonicalize(folder)
            .ok()
            .map(|path| strip_verbatim_prefix(&path.to_string_lossy()).to_owned());
        // A share that is not open now still names its folder.
        let checked = resolved.as_deref().unwrap_or(folder);
        if is_mount_point(checked, mounts) || is_network_place(checked) {
            return Self { keys: Vec::new() };
        }
        let resolved = resolved.filter(|path| below_a_root(path));
        let mut keys: Vec<String> = Vec::new();
        for candidate in std::iter::once(folder).chain(resolved.as_deref()) {
            let key = path_key(candidate).trim_end_matches(['/', '\\']).to_owned();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        Self { keys }
    }

    /// Whether the process runs a program from inside the folder, at any
    /// depth. The tracker asks a `FolderIndex`, which the tests hold to this.
    #[cfg(test)]
    pub fn contains(&self, process: &RunningProcess) -> bool {
        let Some((_, exe)) = process.program() else {
            return false;
        };
        self.keys.iter().any(|folder| is_inside(exe, folder))
    }

    /// Whether the folder is a whole drive or share, so no program counts as
    /// inside it.
    pub fn is_refused(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Executables by file name, so a process is checked only against the ones
/// it could be: those named like its program, its process or, for a loader
/// such as Wine, the program at the start of its command line.
pub struct ExecutableIndex {
    paths: Vec<String>,
    by_name: HashMap<String, Vec<usize>>,
}

impl ExecutableIndex {
    /// Indexes each executable under its position in `paths`. An empty path
    /// keeps its position and matches nothing.
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut index = Self {
            paths: Vec::new(),
            by_name: HashMap::new(),
        };
        for path in paths {
            if let Some(name) = file_name(path) {
                index
                    .by_name
                    .entry(name_key(name))
                    .or_default()
                    .push(index.paths.len());
            }
            index.paths.push(path.to_owned());
        }
        index
    }

    /// The positions of the executables the process matches, as
    /// `matches_executable` decides, in the order they were given.
    pub fn matches(&self, process: &RunningProcess) -> Vec<usize> {
        let names = [
            Some(process.name.as_str()),
            process.exe_path.as_deref().and_then(file_name),
            process.command.as_deref().and_then(file_name),
        ];
        let mut found: Vec<usize> = names
            .into_iter()
            .flatten()
            .filter_map(|name| self.by_name.get(&name_key(name)))
            .flatten()
            .copied()
            .collect();
        found.sort_unstable();
        found.dedup();
        found.retain(|&position| matches_executable(process, &self.paths[position]));
        found
    }

    /// Whether the process matches any of the executables.
    pub fn any(&self, process: &RunningProcess) -> bool {
        !self.matches(process).is_empty()
    }
}

/// Install folders by their keys, so a process is checked only against the
/// folders its program lies in.
#[derive(Default)]
pub struct FolderIndex {
    by_key: HashMap<String, Vec<usize>>,
}

impl FolderIndex {
    /// Indexes the folder under `position`.
    pub fn add(&mut self, position: usize, folder: &InstallFolder) {
        for key in &folder.keys {
            self.by_key.entry(key.clone()).or_default().push(position);
        }
    }

    /// The positions of the folders the process runs a program from, at any
    /// depth, as `InstallFolder::contains` decides.
    pub fn containing(&self, process: &RunningProcess) -> Vec<usize> {
        let Some((_, exe)) = process.program() else {
            return Vec::new();
        };
        let mut found: Vec<usize> = exe
            .match_indices(['/', '\\'])
            .filter(|&(at, _)| at > 0)
            .filter_map(|(at, _)| self.by_key.get(&exe[..at]))
            .flatten()
            .copied()
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// The key `names_equal` compares names by.
#[cfg(windows)]
fn name_key(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).collect()
}

#[cfg(not(windows))]
fn name_key(name: &str) -> String {
    name.to_owned()
}

/// Whether `path` names a folder below the root of a drive, a share or the
/// file system.
pub(crate) fn below_a_root(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|component| matches!(component, Component::Normal(_)))
}

/// The mounts install folders are checked against, read once for all the
/// folders resolved together. Only Linux lists them in one table, elsewhere
/// each folder is asked on its own.
#[derive(Default)]
pub struct Mounts {
    /// The mount points of the table, none where it cannot be read.
    #[cfg(target_os = "linux")]
    points: Option<Vec<String>>,
}

impl Mounts {
    pub fn read() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            points: std::fs::read_to_string("/proc/self/mountinfo")
                .ok()
                .map(|table| mount_points(&table).collect()),
        }
    }
}

/// Whether a drive or share is mounted at `path`. Linux lists every mount in
/// its mount table, where a btrfs subvolume that was never mounted is a
/// folder like any other.
#[cfg(target_os = "linux")]
fn is_mount_point(path: &str, mounts: &Mounts) -> bool {
    mounts.points.as_ref().map_or_else(
        || on_another_device(path),
        |points| {
            points
                .iter()
                .any(|point| Path::new(point) == Path::new(path))
        },
    )
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_mount_point(path: &str, _mounts: &Mounts) -> bool {
    on_another_device(path)
}

/// Whether the folder lies on another device than the one above it, as a
/// drive mounted at a folder does.
#[cfg(unix)]
fn on_another_device(path: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let path = Path::new(path);
    let device = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
    path.parent()
        .and_then(device)
        .is_some_and(|above| device(path).is_some_and(|here| here != above))
}

/// The mount points of a table in the format of `/proc/self/mountinfo`,
/// whose fifth field is the mount point.
#[cfg(any(target_os = "linux", test))]
fn mount_points(table: &str) -> impl Iterator<Item = String> + '_ {
    table
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(unescape_octal)
}

/// Undoes the `\ooo` escapes the kernel writes in the mount table for a
/// space, tab, newline or backslash.
#[cfg(any(target_os = "linux", test))]
fn unescape_octal(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'\\')
            .then(|| field.get(index + 1..index + 4))
            .flatten()
            .filter(|digits| digits.bytes().all(|digit| (b'0'..=b'7').contains(&digit)))
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        if let Some(byte) = escaped {
            unescaped.push(byte);
            index += 4;
        } else {
            unescaped.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&unescaped).into_owned()
}

/// Whether `path` is a share, or a folder above shares, where GNOME and KDE
/// open network places: a share is a folder of its own in
/// `/run/user/<uid>/gvfs`, and `<protocol>/<host>/<share>` in
/// `/run/user/<uid>/kio-fuse-*`.
fn is_network_place(path: &str) -> bool {
    let Ok(rest) = Path::new(path).strip_prefix("/run/user") else {
        return false;
    };
    // The parts of a path given as text are text.
    let parts: Vec<&str> = rest.iter().filter_map(OsStr::to_str).collect();
    let is_uid = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    match parts.as_slice() {
        [uid, "gvfs", below @ ..] if is_uid(uid) => below.len() <= 1,
        [uid, place, below @ ..] if is_uid(uid) && place.starts_with("kio-fuse-") => {
            below.len() <= 3
        }
        _ => false,
    }
}

/// Whether a drive is mounted at `path`: the folder is the root of the volume
/// it lies on, as a drive letter's root is, or a folder a drive is mounted at.
#[cfg(windows)]
fn is_mount_point(path: &str, _mounts: &Mounts) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // The root is the path or a part of it, with a backslash at the end.
    let mut root = vec![0_u16; wide.len() + 1];
    let Ok(capacity) = u32::try_from(root.len()) else {
        return false;
    };
    // SAFETY: `wide` is null-terminated and `root` holds `capacity` units,
    // both outlive the call.
    if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), capacity) } == 0 {
        return false;
    }
    let end = root
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(root.len());
    path_key(&String::from_utf16_lossy(&root[..end])) == path_key(path)
}

#[cfg(not(any(unix, windows)))]
fn is_mount_point(_path: &str, _mounts: &Mounts) -> bool {
    false
}

/// True when `path` lies below `folder`, both given as path keys.
#[cfg(test)]
fn is_inside(path: &str, folder: &str) -> bool {
    !folder.is_empty()
        && path.len() > folder.len()
        && path.starts_with(folder)
        && path[folder.len()..].starts_with(['/', '\\'])
}

/// Windows canonical paths start with `\\?\`, process paths do not.
fn strip_verbatim_prefix(path: &str) -> &str {
    path.strip_prefix(r"\\?\")
        .filter(|rest| !rest.starts_with("UNC"))
        .unwrap_or(path)
}

/// Whether the process file at `exe` is the game file, with links resolved.
/// When the process path cannot be resolved from here, for example because
/// the game runs in a container, the matching file name has to do.
fn same_file(exe: &str, game_executable: &str) -> bool {
    let Ok(exe) = std::fs::canonicalize(exe) else {
        return true;
    };
    std::fs::canonicalize(game_executable)
        .is_ok_and(|game| paths_equal(&exe.to_string_lossy(), &game.to_string_lossy()))
}

fn paths_equal(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

/// Ignores case like `path_key`, without allocating.
#[cfg(windows)]
fn names_equal(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(not(windows))]
fn names_equal(a: &str, b: &str) -> bool {
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_names_parent() {
        assert_eq!(parent_in_stat("4242 (game) S 4200 4242 4242 0"), Some(4200));
        // A name with brackets and spaces of its own.
        assert_eq!(parent_in_stat("7 (a) b (c)) R 1 7 7"), Some(1));
        assert_eq!(parent_in_stat("garbage"), None);
    }

    #[test]
    fn full_path_match() {
        let proc = RunningProcess::new(
            1,
            "game".into(),
            Some("/opt/games/cool-game/game".into()),
            None,
        );
        assert!(matches_executable(&proc, "/opt/games/cool-game/game"));
    }

    #[test]
    fn filename_match() {
        let proc = RunningProcess::new(2, "game".into(), None, None);
        assert!(matches_executable(&proc, "/opt/games/cool-game/game"));
    }

    #[test]
    fn no_match() {
        let proc = RunningProcess::new(3, "firefox".into(), Some("/usr/bin/firefox".into()), None);
        assert!(!matches_executable(&proc, "/opt/games/cool-game/game"));
    }

    /// Two folders with a file of the same name, in a fresh temp folder.
    fn same_named_games() -> (crate::test_support::Scratch, String, String) {
        let root = crate::test_support::scratch("match-test");
        let first = root.join("first").join("game");
        let second = root.join("second").join("game");
        for path in [&first, &second] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        (
            root,
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned(),
        )
    }

    #[test]
    fn same_name_elsewhere_never_matches() {
        let (root, first, second) = same_named_games();
        let proc = RunningProcess::new(5, "game".into(), Some(second), None);
        assert!(!matches_executable(&proc, &first));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unresolvable_path_matches_by_name() {
        // A process path that does not resolve here, as in a container.
        let proc = RunningProcess::new(6, "game".into(), Some("/container/only/game".into()), None);
        assert!(matches_executable(&proc, "/opt/games/cool-game/game"));
    }

    #[test]
    fn wine_game_matches_by_command() {
        // A Wine game whose process name the system cut short.
        let proc = RunningProcess::new(
            12,
            "SomeVeryLongGam".into(),
            Some("/usr/bin/wine64-preloader".into()),
            Some(r"Z:\home\me\Games\SomeVeryLongGameName.exe".into()),
        );
        assert!(matches_executable(
            &proc,
            "/home/me/Games/SomeVeryLongGameName.exe"
        ));
        assert!(!matches_executable(&proc, "/home/me/Games/OtherGame.exe"));
    }

    #[cfg(unix)]
    #[test]
    fn wine_program_is_windows_one() {
        let proc = RunningProcess::new(
            13,
            "Tunic.exe".into(),
            Some("/usr/bin/wine64-preloader".into()),
            Some(r"Z:\home\me\Games\Tunic\Tunic.exe".into()),
        );
        assert_eq!(
            proc.program().map(|(path, _)| path),
            Some("/home/me/Games/Tunic/Tunic.exe")
        );
        let other = RunningProcess::new(
            14,
            "x".into(),
            Some("/bin/x".into()),
            Some("C:\\x.exe".into()),
        );
        assert_eq!(other.program().map(|(path, _)| path), Some("/bin/x"));
    }

    #[test]
    fn loader_process_matches_by_name() {
        let proc = RunningProcess::new(
            7,
            "game.exe".into(),
            Some("/usr/bin/wine64-preloader".into()),
            None,
        );
        assert!(matches_executable(&proc, "/home/me/Games/Cool/game.exe"));
    }

    #[test]
    fn known_path_skips_name_match() {
        // Another program whose path is known.
        let proc = RunningProcess::new(8, "firefox".into(), Some("/usr/bin/firefox".into()), None);
        assert!(!matches_executable(&proc, "/opt/games/firefox-game/game"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_library_matches() {
        let (root, first, _) = same_named_games();
        let link = root.join("library");
        std::os::unix::fs::symlink(root.join("first"), &link).unwrap();
        let proc = RunningProcess::new(9, "game".into(), Some(first), None);
        assert!(matches_executable(
            &proc,
            &link.join("game").to_string_lossy()
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn library_behind_a_junction_matches() {
        let (root, first, _) = same_named_games();
        let link = root.join("library");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(root.join("first"))
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let proc = RunningProcess::new(10, "game".into(), Some(first), None);
        assert!(matches_executable(
            &proc,
            &link.join("game").to_string_lossy()
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn running(exe: &str) -> RunningProcess {
        RunningProcess::new(11, file_name(exe).unwrap().into(), Some(exe.into()), None)
    }

    #[cfg(windows)]
    #[test]
    fn runs_from_folder_any_depth() {
        let folder = r"C:\Games\Hades II";
        assert!(runs_from_folder(
            &running(r"C:\Games\Hades II\Ship\Hades2.exe"),
            folder
        ));
        assert!(runs_from_folder(
            &running(r"c:\games\hades ii\Release\Hades2.exe"),
            r"C:\Games\Hades II\"
        ));
        assert!(!runs_from_folder(
            &running(r"C:\Games\Hades II Demo\Hades2.exe"),
            folder
        ));
        assert!(!runs_from_folder(&running(r"C:\Games\Hades II"), folder));
    }

    #[cfg(windows)]
    #[test]
    fn root_is_no_install_folder() {
        // The root of a drive or of a network share.
        let browser = running(r"C:\Program Files\Browser\browser.exe");
        for root in [r"C:\", "C:", "c:/", r"\\?\C:\"] {
            assert!(!runs_from_folder(&browser, root), "{root}");
        }
        assert!(!below_a_root(r"\\server\share"));
        assert!(!below_a_root(r"\\?\UNC\server\share\"));
        assert!(below_a_root(r"\\server\share\Game"));
        assert!(below_a_root(r"D:\Game"));
    }

    #[cfg(windows)]
    #[test]
    fn resolved_path_keeps_its_key() {
        // A verbatim path has the key of the path it names.
        assert_eq!(path_key(r"\\?\C:\Games\Foo"), path_key(r"C:\Games\Foo"));
        assert_eq!(
            path_key(r"\\?\UNC\nas\games\Foo"),
            path_key(r"\\nas\games\Foo")
        );
        // A game on a mapped drive runs from the share the drive stands for.
        assert!(is_inside(
            &path_key(r"\\nas\games\Foo\Binaries\Foo.exe"),
            &path_key(r"\\?\UNC\nas\games\Foo")
        ));
    }

    #[cfg(windows)]
    #[test]
    fn volume_root_is_mount_point() {
        // A folder on the volume is no mount point.
        let drive = std::env::var("SystemDrive").unwrap();
        assert!(is_mount_point(&format!(r"{drive}\"), &Mounts::default()));
        let folder = crate::test_support::scratch("mount");
        std::fs::create_dir(&folder).unwrap();
        let resolved = std::fs::canonicalize(&folder).unwrap();
        assert!(!is_mount_point(
            strip_verbatim_prefix(&resolved.to_string_lossy()),
            &Mounts::default()
        ));
        let game = running(&format!(r"{}\game.exe", folder.display()));
        assert!(runs_from_folder(&game, &folder.to_string_lossy()));
        std::fs::remove_dir(&folder).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mount_is_no_install_folder() {
        // /proc is a file system of its own, as a drive mounted at a folder is.
        assert!(!runs_from_folder(&running("/proc/self/exe"), "/proc"));
        let folder = crate::test_support::scratch("mount");
        std::fs::create_dir(&folder).unwrap();
        let game = running(&format!("{}/game", folder.display()));
        assert!(runs_from_folder(&game, &folder.to_string_lossy()));
        std::fs::remove_dir(&folder).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn folders_use_given_mount_table() {
        // Folders resolved together share one read of the mount table.
        let folder = crate::test_support::scratch("mounted");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.to_string_lossy().into_owned();
        assert!(!InstallFolder::with_mounts(&path, &Mounts::read()).is_refused());
        let resolved = std::fs::canonicalize(&folder).unwrap();
        let mounted = Mounts {
            points: Some(vec![resolved.to_string_lossy().into_owned()]),
        };
        assert!(InstallFolder::with_mounts(&path, &mounted).is_refused());
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn mount_table_names_mount_points() {
        let table = r"22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,subvol=/root
35 22 0:21 /home /home rw,relatime shared:28 - btrfs /dev/nvme0n1p2 rw,subvol=/home
61 22 8:17 / /mnt/My\040Games rw,relatime shared:33 - ext4 /dev/sdb1 rw
70 22 0:55 / /run/user/1000/gvfs rw,nosuid,nodev,relatime shared:40 - fuse.gvfsd-fuse gvfsd-fuse rw
";
        assert_eq!(
            mount_points(table).collect::<Vec<_>>(),
            ["/", "/home", "/mnt/My Games", "/run/user/1000/gvfs"]
        );
        assert_eq!(unescape_octal(r"/mnt/a\134b\011c"), "/mnt/a\\b\tc");
        assert_eq!(unescape_octal(r"/mnt/a\9b\04"), r"/mnt/a\9b\04");
    }

    #[test]
    fn share_is_no_install_folder() {
        // A share that GVFS or KIO opened, also while it is closed.
        for place in [
            "/run/user/1000/gvfs/smb-share:server=nas,share=games",
            "/run/user/1000/gvfs",
            "/run/user/1000/kio-fuse-AbCdEf/smb/nas/games",
            "/run/user/1000/kio-fuse-AbCdEf/smb/nas",
        ] {
            assert!(is_network_place(place), "{place}");
        }
        for folder in [
            "/run/user/1000/gvfs/smb-share:server=nas,share=games/Hades",
            "/run/user/1000/kio-fuse-AbCdEf/smb/nas/games/Hades",
            "/run/user/me/gvfs/share",
            "/home/me/gvfs/share",
        ] {
            assert!(!is_network_place(folder), "{folder}");
        }
        if cfg!(unix) {
            // Also while the share is not open, so its folder does not exist.
            let share = "/run/user/1000/gvfs/smb-share:server=nas,share=games";
            assert!(!runs_from_folder(
                &running(&format!("{share}/Hades/hades")),
                share
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn runs_from_folder_any_depth() {
        let folder = "/games/hades";
        assert!(runs_from_folder(&running("/games/hades/bin/hades"), folder));
        assert!(!runs_from_folder(
            &running("/games/hades-demo/hades"),
            folder
        ));
        assert!(!runs_from_folder(&running("/games/other/hades"), "/"));
    }

    #[test]
    fn windows_path_matches_by_name() {
        let proc = RunningProcess::new(4, "game.exe".into(), None, None);
        assert!(matches_executable(&proc, r"C:\Games\Cool\game.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn paths_ignore_case_and_separators() {
        // Windows paths and file names, also with letters beyond ASCII.
        assert!(paths_equal(
            r"C:\Games\Cool\Game.exe",
            "c:/games//cool/game.EXE"
        ));
        assert!(names_equal("Ärger.exe", "äRGER.EXE"));
        assert!(!names_equal("Ärger.exe", "Arger.exe"));
    }

    fn process(pid: u32, name: &str, exe: Option<&str>, command: Option<&str>) -> RunningProcess {
        RunningProcess::new(
            pid,
            name.into(),
            exe.map(Into::into),
            command.map(Into::into),
        )
    }

    /// Files under a fresh temp folder, made so links and names resolve.
    fn files(names: &[&str]) -> (crate::test_support::Scratch, Vec<String>) {
        let root = crate::test_support::scratch("index-test");
        let paths = names
            .iter()
            .map(|name| {
                let path = root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, b"").unwrap();
                path.to_string_lossy().into_owned()
            })
            .collect();
        (root, paths)
    }

    #[test]
    fn executables_match_one_by_one() {
        // The executable index, against matching each executable alone.
        let (root, files) = files(&["first/game.exe", "second/game.exe", "Other/Tool.exe"]);
        let executables = [
            files[0].as_str(),
            files[1].as_str(),
            files[2].as_str(),
            "",
            r"C:\Games\Cool\Cool.exe",
            r"C:\Games\Launcher\Launcher.exe",
        ];
        let shouted = files[2].replace("Tool.exe", "TOOL.EXE");
        let processes = [
            process(1, "game.exe", Some(&files[0]), None),
            process(2, "game.exe", Some(&files[1]), None),
            process(3, "game.exe", None, None),
            process(4, "TOOL.EXE", Some(&shouted), None),
            process(5, "Cool.exe", Some("/usr/bin/wine64-preloader"), None),
            process(
                6,
                "Launcher.ex",
                Some("/usr/bin/wine"),
                Some(r"C:\Games\Launcher\Launcher.exe"),
            ),
            process(
                7,
                "wine64-preloader",
                Some("/usr/bin/wine64-preloader"),
                None,
            ),
            process(8, "firefox", Some("/usr/bin/firefox"), None),
        ];
        let index = ExecutableIndex::new(executables);
        for process in &processes {
            let one_by_one: Vec<usize> = (0..executables.len())
                .filter(|&position| matches_executable(process, executables[position]))
                .collect();
            assert_eq!(index.matches(process), one_by_one, "{process:?}");
        }
        assert_eq!(index.matches(&processes[1]), [1]);
        assert_eq!(index.matches(&processes[2]), [0, 1]);
        assert_eq!(index.matches(&processes[4]), [4]);
        assert_eq!(index.matches(&processes[5]), [5]);
        assert!(!index.any(&processes[7]));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_index_finds_program_folders() {
        let (root, files) = files(&[
            "Games/Foo/bin/a.exe",
            "Games/FooBar/b.exe",
            "Games/Foo/Sub/c.exe",
            "Games/Foo.exe",
            "Other/d.exe",
        ]);
        let folders: Vec<InstallFolder> = ["Games/Foo", "Games/FooBar", "Games/Foo/Sub", "Other"]
            .iter()
            .map(|folder| InstallFolder::new(&root.join(folder).to_string_lossy()))
            .collect();
        let mut index = FolderIndex::default();
        for (position, folder) in folders.iter().enumerate() {
            index.add(position, folder);
        }
        let mut processes: Vec<RunningProcess> = files
            .iter()
            .enumerate()
            .map(|(pid, path)| process(u32::try_from(pid).unwrap(), "x.exe", Some(path), None))
            .collect();
        processes.push(process(90, "x.exe", None, None));
        processes.push(process(91, "x.exe", Some(&files[0].to_uppercase()), None));
        for process in &processes {
            let one_by_one: Vec<usize> = (0..folders.len())
                .filter(|&position| folders[position].contains(process))
                .collect();
            assert_eq!(index.containing(process), one_by_one, "{process:?}");
        }
        assert_eq!(index.containing(&processes[0]), [0]);
        assert_eq!(index.containing(&processes[2]), [0, 2]);
        assert!(index.containing(&processes[3]).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn id_keeps_process_while_unchanged() {
        // A process id keeps its entry while it names the same program.
        let game = r"\Device\HarddiskVolume3\Games\game.exe";
        let tool = r"\Device\HarddiskVolume3\Tools\tool.exe";
        let other = r"\Device\HarddiskVolume3\Tools\other.exe";
        let image = |images: &[(u32, &str)], pid: u32| {
            images
                .iter()
                .find(|(id, _)| *id == pid)
                .map(|(_, image)| (*image).to_owned())
        };
        let mut opened = Vec::new();
        // 2 runs no program file, 3 ended since the list was taken.
        let first = carry_over(
            HashMap::new(),
            vec![1, 2, 3, 4],
            |pid| image(&[(1, game), (2, ""), (4, tool)], pid),
            |_| Some(true),
            |pid| {
                opened.push(pid);
                Some(format!("C:\\shown\\{pid}"))
            },
        );
        let mut ids: Vec<u32> = first.keys().copied().collect();
        ids.sort_unstable();
        assert_eq!(ids, [1, 4]);
        let process = |known: &Known| known.process.clone().unwrap();
        assert_eq!(process(&first[&1]).name, "game.exe");
        assert_eq!(
            process(&first[&1]).exe_path.as_deref(),
            Some("C:\\shown\\1")
        );
        opened.sort_unstable();
        assert_eq!(opened, [1, 4]);

        // The id of the tool passed on to another program.
        let mut opened = Vec::new();
        let second = carry_over(
            first.clone(),
            vec![1, 4],
            |pid| image(&[(1, game), (4, other)], pid),
            |_| Some(true),
            |pid| {
                opened.push(pid);
                None
            },
        );
        assert_eq!(opened, [4]);
        assert_eq!(second[&1], first[&1]);
        assert_eq!(process(&second[&4]).name, "other.exe");
        assert!(process(&second[&4]).exe_path.is_none());

        let third = carry_over(
            second,
            vec![4],
            |pid| image(&[(4, other)], pid),
            |_| Some(true),
            |_| None,
        );
        assert_eq!(third.keys().copied().collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn other_logins_games_never_count() {
        let image = |_| Some(r"\Device\HarddiskVolume3\Games\game.exe".to_owned());
        let mut asked = Vec::new();
        let first = carry_over(
            HashMap::new(),
            vec![1, 2],
            image,
            |pid| {
                asked.push(pid);
                Some(pid == 1)
            },
            |pid| {
                assert_eq!(pid, 1, "another login's process is never opened");
                None
            },
        );
        assert_eq!(asked, [1, 2]);
        assert!(first[&1].process.is_some());
        assert!(first[&2].process.is_none());
        // Asked once, as a process never changes its session.
        let second = carry_over(
            first.clone(),
            vec![1, 2],
            image,
            |pid| panic!("{pid} was asked again"),
            |_| None,
        );
        assert_eq!(second, first);
        // One whose session did not read counts and is asked again.
        let unread = carry_over(HashMap::new(), vec![2], image, |_| None, |_| None);
        assert!(unread[&2].process.is_some());
        let read = carry_over(unread, vec![2], image, |_| Some(false), |_| None);
        assert!(read[&2].process.is_none());

        assert!(is_of_another_player(1001, 1000));
        assert!(!is_of_another_player(1000, 1000));
        assert!(!is_of_another_player(0, 1000), "started through root");
    }

    #[cfg(windows)]
    #[test]
    fn session_holds_this_process() {
        let ids = windows_list::ids_in_this_session().unwrap();
        assert!(ids.contains(&std::process::id()));
        assert!(!ids.contains(&4), "the system's own runs in no login");
    }

    /// A process that waits half a minute, for a test to see.
    fn sleeper() -> std::process::Child {
        let mut command = if cfg!(windows) {
            let mut command = std::process::Command::new("ping");
            command.args(["-n", "30", "127.0.0.1"]);
            command
        } else {
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            command
        };
        command.stdout(std::process::Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn list_shows_process_lifetime() {
        let mut list = ProcessList::default();
        list.refresh();
        let mut child = sleeper();
        let pid = child.id();
        let name = if cfg!(windows) { "ping.exe" } else { "sleep" };
        // Linux may list the child before it runs its program, under the
        // name of the thread that started it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let listed = loop {
            let listed = list
                .refresh()
                .into_iter()
                .find(|process| process.pid == pid)
                .expect("the new process is listed");
            if names_equal(&listed.name.to_lowercase(), name)
                || std::time::Instant::now() > deadline
            {
                break listed;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(names_equal(&listed.name.to_lowercase(), name), "{listed:?}");
        assert!(listed.exe_path.is_some(), "{listed:?}");
        child.kill().unwrap();
        child.wait().unwrap();
        // Windows may list a process for a moment after it ended.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while list.refresh().iter().any(|process| process.pid == pid) {
            assert!(
                std::time::Instant::now() < deadline,
                "the ended process is gone"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn young_process_is_read_again() {
        // What a tick saw of a process in its first seconds.
        let preloader = Program {
            started: 100,
            process: RunningProcess::new(
                1,
                "wine64-preloade".into(),
                Some("/usr/bin/wine64-preloader".into()),
                Some("/usr/bin/wine64-preloader".into()),
            ),
        };
        let exe = preloader.process.exe_path.clone();
        let exe = exe.as_deref();
        // Wine renames it and moves the game's path over its command line
        // within its first ticks.
        assert!(!preloader.holds(100, exe, 0));
        assert!(!preloader.holds(100, exe, PROCESS_SETTLED_SECS - 1));
        assert!(preloader.holds(100, exe, PROCESS_SETTLED_SECS));
        // Another start or program under the id is read at any age.
        assert!(!preloader.holds(101, exe, 3_600));
        assert!(!preloader.holds(100, Some("/usr/bin/sleep"), 3_600));
        // So is a command line still empty while there is a path.
        let empty = Program {
            process: RunningProcess {
                command: None,
                ..preloader.process.clone()
            },
            ..preloader
        };
        assert!(!empty.holds(100, exe, 3_600));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exec_program_listed_as_itself() {
        use std::io::Write;
        let mut list = ProcessList::default();
        // A launcher script that waits for a line, then runs the game in its
        // own process.
        let mut child = std::process::Command::new("sh")
            .args(["-c", "read line; exec sleep 30"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut listed = || {
            list.refresh()
                .into_iter()
                .find(|process| process.pid == pid)
                .expect("the process is listed")
        };
        let runs_sleep = |process: &RunningProcess| {
            process
                .exe_path
                .as_deref()
                .is_some_and(|exe| exe.ends_with("/sleep"))
        };
        let script = listed();
        assert!(!runs_sleep(&script), "{script:?}");

        child.stdin.take().unwrap().write_all(b"go\n").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // A tick during the `exec` may see the new path before the new
        // command line, the next one has both.
        let game = loop {
            let game = listed();
            let done = runs_sleep(&game) && game.command.is_some();
            if done || std::time::Instant::now() > deadline {
                break game;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(runs_sleep(&game), "{game:?}");
        assert_eq!(game.name, "sleep");
        assert_eq!(game.command.as_deref(), Some("sleep"));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn cpu_usage_counts_between_ticks() {
        let mut list = ProcessList::default();
        let me = std::process::id();
        list.refresh();
        list.cpu_usage(&[me]);
        // A busy core until the next tick, which lists the processes before
        // it measures, as a tick does.
        let busy_until = Instant::now() + Duration::from_millis(300);
        let mut spins = 0_u64;
        while Instant::now() < busy_until {
            spins = std::hint::black_box(spins + 1);
        }
        list.refresh();
        let usage = list.cpu_usage(&[me])[&me];
        assert!(
            usage >= crate::constants::PROCESS_ACTIVITY_CPU_PERCENT,
            "{usage}"
        );
    }

    #[test]
    fn list_processes_runs() {
        let mut list = ProcessList::default();
        list.refresh();
        // The second tick hands out the processes it kept.
        let procs = list.refresh();
        // Should at least find the current test process.
        assert!(!procs.is_empty());
        for process in &procs {
            assert_eq!(process.exe_key, process.exe_path.as_deref().map(path_key));
        }
    }
}
