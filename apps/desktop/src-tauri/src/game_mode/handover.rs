// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hand-over from Game Mode to Desktop Mode. A switch of modes stops
//! the Vaultime of Game Mode, which then closes its sessions and backs up,
//! while Desktop Mode already starts its own from the login item. The
//! single instance plugin would hand that start to the Vaultime of Game
//! Mode, which shows no window and ends, so a desktop start that finds the
//! name of a running Vaultime owned by one of Game Mode waits for it to
//! end. A start from the login item waits as long as it takes, as it may
//! show no message, and one the player made up to
//! `GAME_MODE_HANDOVER_WAIT_SECS`, after which it says so and how to end
//! it, by its service of the account's systemd where the plugin started it
//! there.

use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::names::{BusName, WellKnownName};

use crate::constants::{GAME_MODE_ARG, GAME_MODE_HANDOVER_POLL};

/// What a desktop start found of a Vaultime of Game Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handover {
    /// None runs, or it ended within the wait.
    Free,
    /// It still runs after the wait.
    StillRuns,
}

/// Waits for a Vaultime of Game Mode that owns `name` on the session bus to
/// end, at most `wait`, without one until it ended, and returns its process
/// where it still runs. Without a session bus, or with a desktop Vaultime
/// as the owner, the start goes on as the single instance plugin has it.
pub(crate) fn wait(name: &str, wait: Option<Duration>) -> Option<u32> {
    let owner = NameOwner::of(name)?;
    let pid = owner.pid().filter(|&pid| runs_game_mode(pid))?;
    crate::boot::to_stderr(&format!(
        "vaultime: waits for the Vaultime of Game Mode, process {pid}, to end"
    ));
    let found = wait_for_end(
        || owner.pid() == Some(pid),
        Instant::now(),
        wait,
        GAME_MODE_HANDOVER_POLL,
        std::thread::sleep,
        Instant::now,
    );
    (found == Handover::StillRuns).then_some(pid)
}

/// Who owns a name on the session bus, asked again each time on one
/// connection.
pub(crate) struct NameOwner {
    proxy: DBusProxy<'static>,
    name: WellKnownName<'static>,
}

impl NameOwner {
    /// The owner of `name`, None without a session bus.
    pub(crate) fn of(name: &str) -> Option<Self> {
        let bus = Connection::session().ok()?;
        let proxy = DBusProxy::new(&bus).ok()?;
        let name = WellKnownName::try_from(name).ok()?.into_owned();
        Some(Self { proxy, name })
    }

    /// The process that owns the name now, None while none does.
    pub(crate) fn pid(&self) -> Option<u32> {
        self.proxy
            .get_connection_unix_process_id(BusName::from(self.name.clone()))
            .ok()
    }

    /// Whether a Vaultime that does not run for Game Mode owns the name.
    pub(crate) fn desktop(&self) -> bool {
        self.pid().is_some_and(|pid| !runs_game_mode(pid))
    }
}

/// How the player ends the Vaultime of Game Mode with process `pid`: by
/// the service of the account's own systemd that runs it, as the plugin
/// starts it, else by its process.
pub(crate) fn how_to_end(pid: u32) -> String {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    match user_unit(&cgroup) {
        Some(unit) => format!("systemctl --user stop {unit}"),
        None => format!("kill {pid}"),
    }
}

/// The service of the account's own systemd that `cgroup`, a process's
/// `/proc/<pid>/cgroup`, names, None for one of a login session or of the
/// system, which stopping would end with more than Vaultime, and for a
/// name a shell would read otherwise.
fn user_unit(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let (manager, unit) = path.rsplit_once('/')?;
    let below_user_manager = manager
        .split('/')
        .any(|part| part.starts_with("user@") && part.ends_with(".service"));
    let plain = unit
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.@:".contains(&byte));
    (below_user_manager && plain && unit.ends_with(".service")).then_some(unit)
}

/// Asks `still_runs` every `poll` from `start` until it says no or `wait`
/// passed by `now`, without a `wait` until it says no, sleeping with
/// `sleep` in between.
fn wait_for_end(
    mut still_runs: impl FnMut() -> bool,
    start: Instant,
    wait: Option<Duration>,
    poll: Duration,
    mut sleep: impl FnMut(Duration),
    mut now: impl FnMut() -> Instant,
) -> Handover {
    loop {
        if !still_runs() {
            return Handover::Free;
        }
        let Some(wait) = wait else {
            sleep(poll);
            continue;
        };
        let waited = now().saturating_duration_since(start);
        if waited >= wait {
            return Handover::StillRuns;
        }
        sleep(poll.min(wait.saturating_sub(waited)));
    }
}

/// Whether process `pid` is a Vaultime started for Game Mode.
fn runs_game_mode(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| asks_game_mode(&line))
}

/// Whether the command line `line`, its arguments each ended by a zero byte,
/// asks for Game Mode.
fn asks_game_mode(line: &[u8]) -> bool {
    line.split(|&byte| byte == 0)
        .skip(1)
        .any(|arg| arg == GAME_MODE_ARG.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::constants::GAME_MODE_HANDOVER_WAIT_SECS;

    #[test]
    fn spots_game_mode_start() {
        assert!(asks_game_mode(
            b"/home/deck/Vaultime.AppImage\0--game-mode\0"
        ));
        assert!(!asks_game_mode(b"/usr/bin/vaultime\0--minimized\0"));
        assert!(!asks_game_mode(b"--game-mode\0"), "the program itself");
        assert!(!asks_game_mode(b""));
        // This test's own process.
        assert!(!runs_game_mode(std::process::id()));
    }

    /// `wait_for_end` up to `wait` on a clock that moves only as it sleeps,
    /// with a Vaultime that ends after `runs_for`, or never.
    fn waited_up_to(wait: Option<Duration>, runs_for: Option<Duration>) -> (Handover, Duration) {
        let start = Instant::now();
        let clock = Cell::new(start);
        let found = wait_for_end(
            || runs_for.is_none_or(|runs_for| clock.get() < start + runs_for),
            start,
            wait,
            GAME_MODE_HANDOVER_POLL,
            |slept| clock.set(clock.get() + slept),
            || clock.get(),
        );
        (found, clock.get() - start)
    }

    /// The same up to `GAME_MODE_HANDOVER_WAIT_SECS`.
    fn waited(runs_for: Option<Duration>) -> (Handover, Duration) {
        waited_up_to(
            Some(Duration::from_secs(GAME_MODE_HANDOVER_WAIT_SECS)),
            runs_for,
        )
    }

    #[test]
    fn waits_until_it_ends() {
        let ends = Duration::from_secs(3);
        let (found, after) = waited(Some(ends));
        assert_eq!(found, Handover::Free);
        assert!(after >= ends && after < ends + GAME_MODE_HANDOVER_POLL * 2);
        assert_eq!(
            waited(Some(Duration::ZERO)),
            (Handover::Free, Duration::ZERO)
        );
    }

    #[test]
    fn docs_name_the_wait() {
        let wait = format!("up to {GAME_MODE_HANDOVER_WAIT_SECS} seconds");
        assert!(include_str!("../../../../../docs/site/docs/steam-deck.md").contains(&wait));
        assert!(include_str!("../../../../../docs/site/docs/game-mode-plugins.md").contains(&wait));
    }

    #[test]
    fn login_start_waits_it_out() {
        let ends = Duration::from_secs(GAME_MODE_HANDOVER_WAIT_SECS * 10);
        let (found, after) = waited_up_to(None, Some(ends));
        assert_eq!(found, Handover::Free);
        assert!(after >= ends && after < ends + GAME_MODE_HANDOVER_POLL * 2);
    }

    #[test]
    fn names_unit_to_stop() {
        let user = "/user.slice/user-1000.slice/user@1000.service";
        assert_eq!(
            user_unit(&format!("0::{user}/app.slice/vaultime-game-mode.service\n")),
            Some("vaultime-game-mode.service")
        );
        assert_eq!(
            user_unit("0::/user.slice/user-1000.slice/session-2.scope\n"),
            None
        );
        assert_eq!(user_unit("0::/system.slice/vaultime.service\n"), None);
        assert_eq!(user_unit(&format!("0::{user}/init.scope\n")), None);
        assert_eq!(
            user_unit(&format!("0::{user}/app.slice/a;b.service\n")),
            None
        );
        assert_eq!(user_unit(""), None);
        // This test's own process, which no such service runs.
        assert!(!how_to_end(std::process::id()).is_empty());
    }

    #[test]
    fn gives_up_after_wait() {
        let (found, after) = waited(None);
        assert_eq!(found, Handover::StillRuns);
        assert_eq!(after, Duration::from_secs(GAME_MODE_HANDOVER_WAIT_SECS));
    }
}
