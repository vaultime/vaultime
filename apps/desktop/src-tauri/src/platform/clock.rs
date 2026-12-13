// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long the PC has slept since it started. Between two ticks it tells a
//! suspend apart from a change of the system clock, the same way on every
//! system, whether or not the monotonic clock stops during sleep. And the
//! time since the device started, which a restart of Vaultime keeps.

use serde::{Deserialize, Serialize};

/// A reading of the clock that counts from the start of the device through
/// sleep, with the start it counts from, so two readings of the same start
/// give the time between them, whatever the wall clock did meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinceBoot {
    /// What the system calls this start of the device.
    pub boot: String,
    pub ms: i64,
}

impl SinceBoot {
    /// The time since the device started, None where the system does not
    /// tell it or which start it is.
    pub fn now() -> Option<Self> {
        Some(Self {
            boot: boot_id()?,
            ms: since_boot_ms()?,
        })
    }

    /// The milliseconds from `earlier` to this reading, None when the
    /// device started again in between: under another name of its start,
    /// or with a clock that reads less than before.
    pub fn since(&self, earlier: &Self) -> Option<i64> {
        (self.boot == earlier.boot && self.ms >= earlier.ms).then(|| self.ms - earlier.ms)
    }
}

/// Whether the name of a start alone tells every restart of the device.
/// Windows keeps its count of starts in an undocumented value, which is not
/// relied on alone.
pub const BOOT_ID_VOUCHES: bool = !cfg!(windows);

/// What the kernel calls this start of the device.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_owned()).filter(|id| !id.is_empty())
}

/// The time since the device started, sleep included, in milliseconds.
/// Only a restart, which ends every session, sets it back, and nothing
/// steps it like the wall clock. None where the system does not tell it.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn since_boot_ms() -> Option<i64> {
    clock_ms(libc::CLOCK_BOOTTIME)
}

/// What macOS calls this start of the Mac.
#[cfg(target_os = "macos")]
pub(crate) fn boot_id() -> Option<String> {
    let mut id = [0_u8; 64];
    let mut length = id.len();
    // SAFETY: sysctlbyname writes at most `length` bytes into `id` and the
    // length it wrote into `length`.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            id.as_mut_ptr().cast(),
            &raw mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let id = String::from_utf8_lossy(&id[..length.min(id.len())]);
    Some(id.trim_end_matches('\0').to_owned()).filter(|id| !id.is_empty())
}

/// Its monotonic clock counts through sleep.
#[cfg(target_os = "macos")]
pub fn since_boot_ms() -> Option<i64> {
    clock_ms(libc::CLOCK_MONOTONIC)
}

/// The number of this start of Windows, which it counts up at each start.
#[cfg(windows)]
pub(crate) fn boot_id() -> Option<String> {
    windows_registry::LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PrefetchParameters")
        .and_then(|key| key.get_u32("BootId"))
        .ok()
        .map(|id| id.to_string())
}

/// The interrupt time, which counts through sleep.
#[cfg(windows)]
pub fn since_boot_ms() -> Option<i64> {
    use windows_sys::Win32::System::WindowsProgramming::QueryInterruptTime;
    // It counts in units of 100 nanoseconds.
    const UNITS_PER_MS: u64 = 10_000;
    let mut since_boot = 0_u64;
    // SAFETY: only writes to the value it is given.
    unsafe { QueryInterruptTime(&raw mut since_boot) };
    i64::try_from(since_boot / UNITS_PER_MS).ok()
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
pub(crate) fn boot_id() -> Option<String> {
    None
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
pub fn since_boot_ms() -> Option<i64> {
    None
}

/// Milliseconds the PC spent asleep since boot: the clock that counts
/// through sleep minus the one that does not. Only differences between two
/// readings mean anything, since under WSL2 the result can be negative.
#[cfg(target_os = "linux")]
pub fn asleep_ms() -> Option<i64> {
    Some(clock_ms(libc::CLOCK_BOOTTIME)? - clock_ms(libc::CLOCK_MONOTONIC)?)
}

/// Milliseconds the Mac spent asleep since boot: its raw monotonic clock
/// counts through sleep, the raw uptime clock does not. Both run unslewed
/// on the same ticks, as `clock_gettime(3)` says, so only sleep parts them.
#[cfg(target_os = "macos")]
pub fn asleep_ms() -> Option<i64> {
    Some(clock_ms(libc::CLOCK_MONOTONIC_RAW)? - clock_ms(libc::CLOCK_UPTIME_RAW)?)
}

/// One of the system's clocks in milliseconds.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn clock_ms(clock: libc::clockid_t) -> Option<i64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime only writes to the timespec it is given.
    let result = unsafe { libc::clock_gettime(clock, &raw mut time) };
    (result == 0).then(|| time.tv_sec * 1000 + time.tv_nsec / 1_000_000)
}

/// Milliseconds the PC spent asleep since boot: the interrupt time that
/// counts through sleep minus the one that does not.
#[cfg(windows)]
pub fn asleep_ms() -> Option<i64> {
    use windows_sys::Win32::System::WindowsProgramming::{
        QueryInterruptTime, QueryUnbiasedInterruptTime,
    };
    // Both count in units of 100 nanoseconds.
    const UNITS_PER_MS: u64 = 10_000;
    let (mut with_sleep, mut without_sleep) = (0_u64, 0_u64);
    // SAFETY: both only write to the value they are given.
    let read = unsafe {
        QueryInterruptTime(&raw mut with_sleep);
        QueryUnbiasedInterruptTime(&raw mut without_sleep)
    };
    if read == 0 {
        return None;
    }
    i64::try_from(with_sleep.saturating_sub(without_sleep) / UNITS_PER_MS).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn asleep_ms() -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    use super::SinceBoot;

    #[test]
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        windows
    ))]
    fn uptime_runs_within_one_start() {
        // The time since boot, read twice and against a restart.
        let before = SinceBoot::now().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let after = SinceBoot::now().unwrap();
        assert_eq!(after.boot, before.boot);
        let between = after.since(&before).unwrap();
        // Timer resolution can move the difference by a few milliseconds.
        assert!((10..1_000).contains(&between), "{between}");
        assert_eq!(before.since(&after), None, "never back");
        let restarted = SinceBoot {
            boot: format!("{}-after", before.boot),
            ms: after.ms + 1,
        };
        assert_eq!(restarted.since(&before), None);
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn awake_time_adds_no_sleep() {
        let before = super::asleep_ms().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let after = super::asleep_ms().unwrap();
        // Timer resolution can move the difference by a few milliseconds.
        assert!((after - before).abs() < 100);
    }
}
