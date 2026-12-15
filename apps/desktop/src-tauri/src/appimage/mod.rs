// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `AppImage` runs from a copy of itself. Its runtime serves the image
//! from a FUSE mount in a process of its own, and at a logout, a shutdown
//! or the end of Game Mode systemd sends SIGTERM to that process too, which
//! takes the mount away while Vaultime still quits, so Vaultime could fault
//! on code or a file it had not read yet. A start from the mount copies it
//! once for each `AppImage` file into the data folder and runs the copy's
//! `AppRun` in its place, which moves into the copy, so every library,
//! `WebKit`'s helpers, which it starts from the folder it runs in, and every
//! file come from there. Where `APPIMAGE_EXTRACT_AND_RUN` has the runtime
//! extract the image instead, it runs in place: the runtime waits for
//! Vaultime and removes that folder only after it, and the signal of a
//! logout ends the runtime before that, while a copy would keep what
//! another program put into the folder, which the runtime reuses. `APPIMAGE`
//! keeps naming the `AppImage`, which the updater replaces, the login item
//! starts and `launch.json` names, and `APPDIR` names the copy. The entries
//! of the environment in the mount, by either of its paths, or the copies'
//! folder go, but in `APPIMAGE`, `ARGV0` and `OWD`, as `AppRun` adds its own
//! again and moves into the copy's `usr`, where the patched `WebKit` finds
//! its helpers by a path relative to the folder it runs in.
//!
//! The hash in a copy's name covers the file's path, size, the time its
//! content changed and the squashfs after the runtime's ELF: its
//! superblock, whose time the build leaves at 0, and its tables from the
//! inodes on, about 17 kB, which hold each file's time and block sizes, so
//! another build gets another copy also with its size and times kept.
//! Tables past `APPIMAGE_KEY_TABLES_MAX_BYTES` send the start to the mount.
//!
//! The copies run as the player, so only root and the player may change
//! them: every folder from `/` down to the copies' folder, links followed,
//! has to belong to one of them and let no one else write in it, the
//! player's own group aside, so no one else can swap a folder on the way
//! once it was checked, and the later steps go by path. The copies' folder
//! has to be the player's alone, each entry of a copy the player's, and
//! each entry of the image root's or the player's. A folder that fails
//! stays as it is. These checks see the accounts the system lists and
//! POSIX access lists alone.
//!
//! A start holds the lock on `APPIMAGE_COPY_LOCK_FILE` while it makes,
//! picks and removes copies, and a Vaultime holds a shared lock on
//! `APPIMAGE_COPY_USE_FILE` in the copy it runs from, taken before it starts
//! the copy and kept through that start, so a start removes only copies no
//! Vaultime runs from. A start that removes a copy releases its lock on it
//! once the folder is renamed, as NFS keeps an open file that is removed as
//! another one. Each lock goes on a file opened to read and write,
//! as NFS locks nothing else. A copy is made under a name of its own and
//! moved into place once whole, with a manifest of what it holds, which a
//! start checks before it runs it. Where no copy can be made, as on a full
//! disk, Vaultime runs from the mount as before and its log says why. The
//! steps a start took reach the copy's program in `STEPS_VAR`, which logs
//! them once a logger runs. A package runs in place and never copies.
//!
//! The manifest holds a hash of the content too, made while the copy reads
//! it, which a start checks only after a start that never got up. A start
//! leaves a mark in the copy before it runs it, `APPIMAGE_COPY_RUN_PREFIX`
//! and its process id, holding the signals to quit back from then on, which
//! the copy's program removes once it shows that the copy works, see
//! `copy_works`, so a mark that stays tells of a start that ended before by
//! a crash, a kill or a panic, or whose exec failed. A crash after, as at a
//! quit, says nothing of the copy. The next start that finds a mark while
//! no Vaultime runs from the copy reads all of it and makes it anew where
//! it differs, so a copy damaged on the disk never keeps Vaultime from
//! starting. Where it reads whole and the start after also never got up,
//! which its mark says with `again` and the boot it came in
//! (`/proc/sys/kernel/random/boot_id`), starts run from the mount until the
//! `AppImage` changes or the system starts again, so a copy that never gets
//! up for another reason costs no more than two starts in a boot. Damage
//! that stops no start, as in a helper of `WebKit`, a Vaultime that runs
//! from the copy finds in the background at the lowest priority, once
//! `APPIMAGE_COPY_CHECK_SECS` passed since the time of its manifest, which
//! a passed check sets, and the next start makes it anew. The copy's
//! program removes its mark and a damaged copy's manifest only where the
//! copies' folder passes the checks a start makes, as it may run without a
//! start before it or after the folder changed.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::{
    APPIMAGE_ACCOUNT_LOOKUP_BYTES, APPIMAGE_ACCOUNT_LOOKUP_MAX_BYTES, APPIMAGE_COPY_BUFFER_BYTES,
    APPIMAGE_COPY_CHECK_SECS, APPIMAGE_COPY_FOLDER, APPIMAGE_COPY_KEY_BYTES,
    APPIMAGE_COPY_LOCK_FILE, APPIMAGE_COPY_MANIFEST_FILE, APPIMAGE_COPY_OWN_PREFIX,
    APPIMAGE_COPY_POLL_MS, APPIMAGE_COPY_RUN_PREFIX, APPIMAGE_COPY_SPARE_BYTES,
    APPIMAGE_COPY_USE_FILE, APPIMAGE_COPY_WAIT_SECS, APPIMAGE_KEY_TABLES_MAX_BYTES,
    APPIMAGE_STEP_REMOVALS_MAX, APPIMAGE_STEP_TEXT_MAX_BYTES,
};

/// The program an `AppImage` starts in its folder, which sets up what its
/// program finds from the folder it lies in.
const APPRUN: &str = "AppRun";
/// What the name of a copy being made starts with. A copy's own name
/// starts with the version, never with a dot.
const STAGING_PREFIX: &str = ".copy-";
/// What the name of a copy being removed starts with.
const GONE_PREFIX: &str = ".gone-";
/// The variable that names the folder an `AppImage` runs from.
const APPDIR: &str = "APPDIR";
/// The variable that hands the steps a start took to the copy it runs,
/// one to a line, which the copy's program removes.
const STEPS_VAR: &str = "VAULTIME_APPIMAGE_STEPS";
/// The variables the `AppImage`'s runtime sets beside `APPDIR`, which name
/// the file, how it was started and the folder it was started in, never
/// its mount.
const RUNTIME_VARS: [&str; 3] = ["APPIMAGE", "ARGV0", "OWD"];
/// The rights a copy keeps of a file of the image: none to write for
/// others, and no set-user or set-group bit.
const KEPT_RIGHTS: u32 = 0o755;
/// The rights of the copies' folder, and the rights a folder of a copy
/// always grants its owner, so a later start can remove what it holds.
const OWNER_RIGHTS: u32 = 0o700;
/// The rights of a file or folder for its group and everyone else.
const SHARED_RIGHTS: u32 = 0o077;
/// The right of a folder's group to change what it holds.
const GROUP_WRITE: u32 = 0o020;
/// The right of everyone else to change what a folder holds.
const OTHERS_WRITE: u32 = 0o002;
/// The rights of the files a start writes itself, the locks and a copy's
/// manifest.
const FILE_RIGHTS: u32 = 0o600;
/// How many bytes make a megabyte, as messages count space.
const MEGABYTE_BYTES: u64 = 1_000_000;
/// How many links a path may lead through, as many as Linux follows.
const MAX_LINKS: usize = 40;
/// The attribute that holds a file's access list beyond its rights.
const ACCESS_LIST: &CStr = c"system.posix_acl_access";
/// The user id of root.
const ROOT: u32 = 0;
/// Which field of a line of `/proc/self/mountinfo` names the mount point.
const MOUNT_POINT_FIELD: usize = 4;
/// What an ELF file starts with.
const ELF_MAGIC: &[u8] = b"\x7fELF";
/// How long the header of a 64-bit ELF file and each of its section
/// headers are.
const ELF_HEADER_BYTES: usize = 64;
/// Where in the ELF header its class lies.
const ELF_CLASS_AT: usize = 4;
/// Where in the ELF header its byte order lies.
const ELF_DATA_AT: usize = 5;
/// The class of a 64-bit ELF file.
const ELF_CLASS_64: u8 = 2;
/// The byte order of an ELF file in little-endian order.
const ELF_DATA_LITTLE: u8 = 1;
/// Where in a 64-bit ELF header the section headers start.
const ELF_SHOFF_AT: usize = 0x28;
/// Where in a 64-bit ELF header the length of a section header lies.
const ELF_SHENTSIZE_AT: usize = 0x3a;
/// Where in a 64-bit ELF header the number of section headers lies.
const ELF_SHNUM_AT: usize = 0x3c;
/// Where in a 64-bit section header the section starts.
const ELF_SH_OFFSET_AT: usize = 0x18;
/// Where in a 64-bit section header the length of the section lies.
const ELF_SH_SIZE_AT: usize = 0x20;
/// What a squashfs superblock starts with.
const SQUASHFS_MAGIC: &[u8] = b"hsqs";
/// How long a squashfs superblock is.
const SUPERBLOCK_BYTES: usize = 96;
/// Where in a squashfs superblock the length of the file system lies.
const SUPERBLOCK_BYTES_USED_AT: usize = 40;
/// Where in a squashfs superblock its first table, of the inodes, starts.
const SUPERBLOCK_INODE_TABLE_AT: usize = 64;
/// The longest name of an entry Linux file systems take, `NAME_MAX`.
const NAME_MAX: usize = 255;
/// The longest path in a step a start hands to its copy: one the system
/// took, up to `PATH_MAX`, and the name of an entry in it.
const STEP_PATH_MAX_BYTES: usize = libc::PATH_MAX.unsigned_abs() as usize + 1 + NAME_MAX;
/// The longest step a start hands to its copy: two paths, as in one on a
/// copy it could not remove, whose error names a path too, and its text.
const STEP_MAX_BYTES: usize = 2 * STEP_PATH_MAX_BYTES + APPIMAGE_STEP_TEXT_MAX_BYTES;
/// The most steps a start hands to its copy: those on copies of other
/// `AppImage` files, the one on how many more it left out, the one on the
/// copy it read all of and the one on the copy it made.
const STEP_COUNT_MAX: usize = APPIMAGE_STEP_REMOVALS_MAX + 3;
/// The most bytes of `STEPS_VAR` the copy's program takes, which hold the
/// most steps a start hands on, each on a line, so it never cuts one of a
/// start.
const STEPS_MAX_BYTES: usize = STEP_COUNT_MAX * (STEP_MAX_BYTES + 1);
/// Where the checks of a path start, which tests move into a folder of
/// their own.
const TOP: &str = "/";
/// What the mark of a start holds that came after a start from the copy
/// that never got up, while the copy read whole, before the boot id.
const AGAIN: &[u8] = b"again";
/// Where Linux names the boot it runs in, which each start of the system
/// changes.
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// The niceness that lets a thread wait for every other on the processor.
const NICEST: libc::c_int = 19;
/// The kind of target `ioprio_set` takes that names a thread.
const IOPRIO_WHO_PROCESS: libc::c_int = 1;
/// The class of disk work that waits for every other.
const IOPRIO_CLASS_IDLE: libc::c_int = 3;
/// Where `ioprio_set` takes the class in its value.
const IOPRIO_CLASS_SHIFT: libc::c_int = 13;

/// How this start runs, which `log_start` logs once a logger runs.
#[derive(Debug)]
enum Note {
    /// From its copy in this folder, after the `steps` the start before the
    /// exec took.
    Copy { copy: PathBuf, steps: Vec<String> },
    /// From its copy in this folder, which it neither marks as working nor
    /// checks, as the copies' folder fails the checks of a start for
    /// `reason`, after the `steps` the start before the exec took.
    Unchecked {
        copy: PathBuf,
        reason: String,
        steps: Vec<String>,
    },
    /// From the `AppImage`'s mount, as no copy could be made for `reason`,
    /// after the `steps` it took.
    Mount { reason: String, steps: Vec<String> },
    /// In place, from the folder the `AppImage`'s runtime extracted it to.
    Extracted(PathBuf),
}

/// How this start runs, see `Note`.
static NOTE: OnceLock<Note> = OnceLock::new();

/// A shared lock on the copy this Vaultime runs from, held while it runs,
/// where the start before the exec kept none through it.
static HELD: OnceLock<File> = OnceLock::new();

/// The mark the start before the exec left in the copy this Vaultime
/// runs from, which `copy_works` removes.
static MARK: OnceLock<PathBuf> = OnceLock::new();

/// Runs the copy of the `AppImage` this start comes from, for the app with
/// `identifier`, in place of this process. Returns where it runs from a
/// copy already, from no `AppImage`, from the folder its runtime extracted
/// it to or where no copy can be made. Before any thread or window, as the
/// start replaces the process.
pub(crate) fn run_from_copy(identifier: &str) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let root = dirs::data_dir().map(|data| data.join(identifier).join(APPIMAGE_COPY_FOLDER));
    if let Some((root, copy)) = root
        .as_deref()
        .and_then(|root| Some((root, copy_of(root, &exe)?)))
    {
        let _ = NOTE.set(take_copy(root, Path::new(TOP), copy));
        return;
    }
    let appdir = std::env::var_os(APPDIR).map(PathBuf::from);
    let found = appimage_of(
        std::env::var_os("APPIMAGE").map(PathBuf::from),
        appdir.as_deref(),
        &exe,
    );
    let (Some(appimage), Some(mount)) = (found, appdir) else {
        return;
    };
    if !fuse_mount(&mount) {
        let _ = NOTE.set(Note::Extracted(mount));
        return;
    }
    let mut steps = Vec::new();
    let failed = match root {
        Some(root) => {
            let wait = Duration::from_secs(APPIMAGE_COPY_WAIT_SECS);
            let version = env!("CARGO_PKG_VERSION");
            let prepared = copies_folder(&root, Path::new(TOP)).and_then(|root| {
                let ready = prepare(&appimage, &mount, &root, version, &mut steps, |waited| {
                    waited < wait
                })?;
                Ok((ready, root))
            });
            match prepared {
                Ok((ready, root)) => start(ready, &mount, &root, &steps),
                Err(error) => error,
            }
        }
        None => io::Error::new(io::ErrorKind::NotFound, "this account has no data folder"),
    };
    let reason = failed.to_string();
    let _ = NOTE.set(Note::Mount { reason, steps });
}

/// Logs how this start runs, once a logger runs: from the copy of the
/// `AppImage`, or from its mount and why. A package logs nothing.
pub(crate) fn log_start() {
    match NOTE.get() {
        Some(Note::Copy { copy, steps }) => {
            for step in steps {
                log::info!("{step}");
            }
            log::info!("runs from its copy of the AppImage at {}", copy.display());
            check_later(copy.clone());
        }
        Some(Note::Unchecked {
            copy,
            reason,
            steps,
        }) => {
            for step in steps {
                log::info!("{step}");
            }
            log::warn!(
                "runs from its copy of the AppImage at {}, which it neither marks as working nor checks, as the copies' folder fails a check: {reason}",
                copy.display()
            );
        }
        Some(Note::Mount { reason, steps }) => {
            for step in steps {
                log::info!("{step}");
            }
            log::warn!("runs from the AppImage's own mount, as it made no copy: {reason}");
        }
        Some(Note::Extracted(folder)) => {
            log::info!(
                "runs in place from the folder its runtime extracted the AppImage to at {}",
                folder.display()
            );
        }
        None => {}
    }
}

/// The `AppImage` this program runs from: the one `appimage` names, where it
/// is a file at an absolute path and the program `exe`, by its full path,
/// lies in `appdir`, the image's mount, the folder its runtime extracted it
/// to or its copy, as a program started from any `AppImage` inherits both.
/// The runtime names its mount by `TMPDIR`, which may lead through a link,
/// so the mount counts by its full path too.
pub(crate) fn appimage_of(
    appimage: Option<PathBuf>,
    appdir: Option<&Path>,
    exe: &Path,
) -> Option<PathBuf> {
    let inside = appdir.is_some_and(|appdir| {
        appdir.is_absolute() && (exe.starts_with(appdir) || exe.starts_with(full_path(appdir)))
    });
    appimage.filter(|appimage| inside && appimage.is_absolute() && appimage.is_file())
}

/// Whether the folder at `path` is a FUSE mount of this user, as the
/// runtime's of the image is, by what `/proc/self/mountinfo` says of its
/// full path. The folder the runtime extracts the image to is none, nor
/// another user's mount there, whose files that user's program names.
fn fuse_mount(path: &Path) -> bool {
    fs::read("/proc/self/mountinfo").is_ok_and(|info| mounted_fuse(&info, &full_path(path), me()))
}

/// Whether `mountinfo`, as Linux writes `/proc/self/mountinfo`, names a
/// FUSE file system of `user` as the one on top at `point`: its fifth field
/// the mount point, the field after the one that holds `-` its type,
/// `fuse` or `fuse.` and a subtype, and the third after it its options,
/// which hold the `user_id` that `fusermount3` sets to the user who mounts.
fn mounted_fuse(mountinfo: &[u8], point: &Path, user: u32) -> bool {
    let owner = format!("user_id={user}");
    let on_top = mountinfo
        .split(|byte| *byte == b'\n')
        .rev()
        .find_map(|line| {
            let fields: Vec<&[u8]> = line.split(|byte| *byte == b' ').collect();
            let dash = fields.iter().position(|field| *field == b"-")?;
            (dash > MOUNT_POINT_FIELD
                && unescape(fields[MOUNT_POINT_FIELD]) == point.as_os_str().as_bytes())
            .then(|| fields[dash + 1..].to_vec())
        });
    on_top.is_some_and(|after| {
        let kind = after.first().copied().unwrap_or_default();
        let options = after.get(2).copied().unwrap_or_default();
        (kind == b"fuse" || kind.starts_with(b"fuse."))
            && options
                .split(|byte| *byte == b',')
                .any(|option| option == owner.as_bytes())
    })
}

/// A field of `/proc/self/mountinfo` with the octal escapes Linux writes
/// for a space, a tab, a line break and a backslash undone.
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(field.len());
    let mut at = 0;
    while at < field.len() {
        let digits = field.get(at + 1..at + 4).filter(|digits| {
            field[at] == b'\\' && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        });
        if let Some(digits) = digits {
            let value = digits
                .iter()
                .fold(0_u32, |value, digit| value * 8 + u32::from(digit - b'0'));
            plain.push(u8::try_from(value).unwrap_or(u8::MAX));
            at += 4;
        } else {
            plain.push(field[at]);
            at += 1;
        }
    }
    plain
}

/// `path` with every link resolved, or as it is where it does not resolve.
fn full_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// The user this process runs as.
fn me() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The steps the start before the exec took, which `STEPS_VAR` handed
/// over, taken out of the environment, so no program this one starts
/// inherits them. Any program may set it, so the log marks them as handed
/// over, and they come in whole lines up to `STEPS_MAX_BYTES`, each as
/// `shown` lets it.
fn take_steps() -> Vec<String> {
    let Some(steps) = std::env::var_os(STEPS_VAR) else {
        return Vec::new();
    };
    // SAFETY: before any thread, see `run_from_copy`.
    unsafe { std::env::remove_var(STEPS_VAR) };
    handed_steps(steps.as_bytes())
}

/// The steps in `value` of `STEPS_VAR`, as `take_steps` takes them.
fn handed_steps(value: &[u8]) -> Vec<String> {
    let kept = if value.len() > STEPS_MAX_BYTES {
        // Whole lines alone, which only a value from elsewhere runs past.
        let cut = &value[..STEPS_MAX_BYTES];
        &cut[..cut.iter().rposition(|byte| *byte == b'\n').unwrap_or(0)]
    } else {
        value
    };
    String::from_utf8_lossy(kept)
        .lines()
        .map(|line| line.chars().filter(|sign| shown(*sign)).collect::<String>())
        .filter(|line| !line.is_empty())
        .map(|line| format!("the start before the exec says: {line}"))
        .collect()
}

/// Whether the log shows `sign` of a step handed over: no control
/// character, no separator of lines or paragraphs and no mark that turns
/// the direction of the text, so a step stays on its line and reads as it
/// is.
fn shown(sign: char) -> bool {
    !sign.is_control()
        && !matches!(
            sign,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// The step of a start that removed the copy at `gone`.
fn removed_step(gone: &Path) -> String {
    format!("removed the copy of another AppImage at {}", gone.display())
}

/// The step of a start that could not remove the copy at `path` for
/// `error`.
fn not_removed_step(path: &Path, error: &io::Error) -> String {
    format!("could not remove {}: {error}", path.display())
}

/// The step of a start that left out the steps on `count` more copies of
/// other `AppImage` files.
fn left_out_step(count: usize) -> String {
    format!("left out what it did with {count} more copies of other AppImage files")
}

/// The step of a start that read all of the copy at `copy` in `millis`
/// milliseconds, after a start that never got up, as `read` found it.
fn read_step(copy: &Path, read: &io::Result<bool>, millis: u128) -> String {
    let found = match read {
        Ok(true) => "which is whole".to_owned(),
        Ok(false) => "which differs from its manifest".to_owned(),
        Err(error) => format!("which it could not read whole, so it makes it anew, as {error}"),
    };
    format!(
        "a start from {} never got up, so it read all of the copy, {found}, in {millis} ms",
        copy.display()
    )
}

/// The step of a start that made the copy at `copy`, with `made` in it, in
/// `millis` milliseconds.
fn copied_step(copy: &Path, made: &Tally, millis: u128) -> String {
    format!(
        "copied the AppImage to {} to run from it, {} entries and {} bytes in {millis} ms",
        copy.display(),
        made.entries,
        made.bytes
    )
}

/// The copy in the copies' folder `root` that the program `exe` runs from.
fn copy_of(root: &Path, exe: &Path) -> Option<PathBuf> {
    let root = fs::canonicalize(root).ok()?;
    let name = exe.strip_prefix(&root).ok()?.components().next()?;
    Some(root.join(name))
}

/// Takes over the copy at `copy` in the copies' folder `root` that this
/// Vaultime runs from: holds it and takes the steps handed over, and where
/// `copies_folder` passes `root` below `trusted`, which is `TOP` but in
/// tests, keeps the mark of its start for `copy_works`. How it runs.
fn take_copy(root: &Path, trusted: &Path, copy: PathBuf) -> Note {
    hold(&copy);
    let steps = take_steps();
    match copies_folder(root, trusted) {
        Ok(_) => {
            let _ = MARK.set(run_mark(&copy, std::process::id()));
            Note::Copy { copy, steps }
        }
        Err(error) => Note::Unchecked {
            copy,
            reason: error.to_string(),
            steps,
        },
    }
}

/// Holds a shared lock on the copy at `copy` while this process runs, so no
/// start removes it meanwhile. The start before the exec took one already
/// and kept it through the exec, which no program this one starts inherits.
fn hold(copy: &Path) {
    if close_on_exec_at(&copy.join(APPIMAGE_COPY_USE_FILE)) {
        return;
    }
    if let Ok(Some(file)) = use_lock(copy, Lock::Shared) {
        let _ = HELD.set(file);
    }
}

/// The mark the start of the process `pid` leaves in the copy at `copy`
/// before it runs it.
fn run_mark(copy: &Path, pid: u32) -> PathBuf {
    copy.join(format!("{APPIMAGE_COPY_RUN_PREFIX}{pid}"))
}

/// Removes the mark the start before the exec left in the copy this
/// Vaultime runs from, once it shows that the copy works: it is up, on the
/// desktop at the end of the setup, its core open and its window and tray
/// made, and in Game Mode once its core runs, or it ends in a way it
/// decides and says why, as where another Vaultime runs, Game Mode refuses
/// it, the player quits at the question to restore, it shows an error or a
/// signal asks it to quit before it is up, which only a program that runs
/// reaches and which says nothing of the copy. A crash, a kill or a panic before leaves it, and the next start
/// reads the copy, while a crash after, as at a quit, says nothing of the
/// copy. A Vaultime that runs from no copy has none.
pub(crate) fn copy_works() {
    let Some(mark) = MARK.get() else {
        return;
    };
    match fs::remove_file(mark) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            log::warn!(
                "could not remove the mark of its start at {}: {error}",
                mark.display()
            );
        }
        _ => {}
    }
}

/// Marks every descriptor this process holds on the file `file` as closed
/// on exec, so the lock the start before the exec kept through it stays
/// with this process but goes to no program it starts. Whether it held one.
fn close_on_exec_at(file: &Path) -> bool {
    let Ok(entries) = fs::read_dir("/proc/self/fd") else {
        return false;
    };
    let mut held = false;
    for entry in entries.flatten() {
        let Some(fd) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<RawFd>().ok())
        else {
            continue;
        };
        if fs::read_link(entry.path()).is_ok_and(|target| target == file) {
            held |= set_close_on_exec(fd, true).is_ok();
        }
    }
    held
}

/// Sets whether the descriptor `fd` closes on exec.
fn set_close_on_exec(fd: RawFd, close: bool) -> io::Result<()> {
    // SAFETY: reads the flags of a descriptor, which fails safe on any.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let flags = if close {
        flags | libc::FD_CLOEXEC
    } else {
        flags & !libc::FD_CLOEXEC
    };
    // SAFETY: as above, setting only the descriptor's own flags.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// How a lock on a copy is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lock {
    /// Beside others of its kind, by each Vaultime that runs from the copy.
    Shared,
    /// Alone, by a start that removes the copy.
    Alone,
}

/// The lock of kind `lock` on the copy at `copy`, or none where another
/// lock keeps it out.
fn use_lock(copy: &Path, lock: Lock) -> io::Result<Option<File>> {
    let path = copy.join(APPIMAGE_COPY_USE_FILE);
    let file = open_own(&path, OpenOptions::new().read(true).write(true))?;
    let taken = match lock {
        Lock::Shared => file.try_lock_shared(),
        Lock::Alone => file.try_lock(),
    };
    match taken {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(at(&path, error)),
    }
}

/// The file at `path` that a start wrote, opened with `options`, never
/// through a link, and refused where it is not this user's. A file to lock
/// is opened to read and write, as NFS takes a lock only on a file opened
/// to write.
fn open_own(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let file = options
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| at(path, error))?;
    if file.metadata()?.uid() != me() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} belongs to another user", path.display()),
        ));
    }
    Ok(file)
}

/// A copy to run, with the shared lock on it, and whether the start before
/// never got up while the copy read whole.
#[derive(Debug)]
struct Ready {
    copy: PathBuf,
    lock: File,
    again: bool,
}

/// The copy that the `AppImage` `appimage`, mounted at `mount`, runs from in
/// the copies' folder `root`, which `copies_folder` checked, made where it
/// is missing or not whole, with the shared lock on it, once the copies of
/// other `AppImage` files that no Vaultime runs from are gone, each step it
/// took in `notes`. A start waits for another start that works on the
/// copies while `waits` says so by the time waited.
fn prepare(
    appimage: &Path,
    mount: &Path,
    root: &Path,
    version: &str,
    notes: &mut Vec<String>,
    waits: impl FnMut(Duration) -> bool,
) -> io::Result<Ready> {
    let _working = lock_folder(root, waits)?;
    let name = copy_name(version, &Stamp::of(appimage)?);
    // First, so a new copy finds the room the old ones took.
    let removed = remove_unused(root, &name);
    let left_out = removed.len().saturating_sub(APPIMAGE_STEP_REMOVALS_MAX);
    for removed in removed.into_iter().take(APPIMAGE_STEP_REMOVALS_MAX) {
        notes.push(match removed {
            Ok(gone) => removed_step(&gone),
            Err(error) => error.to_string(),
        });
    }
    if left_out > 0 {
        notes.push(left_out_step(left_out));
    }
    let copy = root.join(&name);
    let mut is_whole = whole(&copy);
    let marks = if is_whole {
        left_marks(&copy)?
    } else {
        Vec::new()
    };
    if marks.iter().any(|mark| says_again(mark)) {
        return Err(io::Error::other(format!(
            "two starts in a row from its copy at {} never got up, though it read whole, so starts run from the mount until the AppImage changes or the system starts again",
            copy.display()
        )));
    }
    let mut again = false;
    if !marks.is_empty() {
        let began = Instant::now();
        let read = whole_in_full(&copy);
        notes.push(read_step(&copy, &read, began.elapsed().as_millis()));
        // One that could not be read is made anew, from the mount.
        is_whole = read.unwrap_or(false);
        if is_whole {
            for mark in marks {
                fs::remove_file(&mark).map_err(|error| at(&mark, error))?;
            }
            note_checked(&copy)?;
            again = true;
        }
    }
    if !is_whole {
        // A copy a start cut short goes, one a Vaultime runs from stays.
        if fs::symlink_metadata(&copy).is_ok() && !remove_if_unused(root, &copy)? {
            return Err(io::Error::other(format!(
                "{} is no whole copy, and it stays, as a Vaultime runs from it or it is no folder",
                copy.display()
            )));
        }
        let began = Instant::now();
        let made = make_copy(mount, root, &name)?;
        notes.push(copied_step(&copy, &made, began.elapsed().as_millis()));
    }
    match use_lock(&copy, Lock::Shared)? {
        Some(lock) => Ok(Ready { copy, lock, again }),
        None => Err(io::Error::other(format!(
            "its copy at {} is being removed",
            copy.display()
        ))),
    }
}

/// The marks starts left in the copy at `copy` that never got up, while no
/// Vaultime runs from it, as a Vaultime that runs may not be up yet. None
/// while one does, which leaves them to a later start.
fn left_marks(copy: &Path) -> io::Result<Vec<PathBuf>> {
    let Some(_alone) = use_lock(copy, Lock::Alone)? else {
        return Ok(Vec::new());
    };
    let mut marks = Vec::new();
    for entry in fs::read_dir(copy).map_err(|error| at(copy, error))? {
        let entry = entry?;
        if entry
            .file_name()
            .as_bytes()
            .starts_with(APPIMAGE_COPY_RUN_PREFIX.as_bytes())
        {
            marks.push(entry.path());
        }
    }
    Ok(marks)
}

/// What the mark of a start holds that came after a start that never got
/// up while the copy read whole: `AGAIN` and the boot it came in, where
/// Linux names it, so the next start of the system tries the copy again.
fn again_mark() -> Vec<u8> {
    let mut held = AGAIN.to_vec();
    if let Ok(boot) = fs::read(BOOT_ID) {
        held.push(b'\n');
        held.extend(boot.trim_ascii());
    }
    held
}

/// Whether the mark at `mark` says its start came after a start that never
/// got up while the copy read whole, in this boot, see `again_mark`.
fn says_again(mark: &Path) -> bool {
    let again = again_mark();
    open_own(mark, OpenOptions::new().read(true)).is_ok_and(|file| {
        let mut held = Vec::new();
        file.take(again.len() as u64 + 1)
            .read_to_end(&mut held)
            .is_ok_and(|_| held == again)
    })
}

/// Leaves the mark of this start, named by its process, which the exec
/// keeps, in the copy of `ready`, holding `AGAIN` where the start before
/// never got up.
fn leave_mark(ready: &Ready) -> io::Result<PathBuf> {
    let mark = run_mark(&ready.copy, std::process::id());
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(FILE_RIGHTS)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&mark)
        .and_then(|mut file| {
            file.write_all(&if ready.again {
                again_mark()
            } else {
                Vec::new()
            })
        })
        .map_err(|error| at(&mark, error))?;
    Ok(mark)
}

/// Runs the `AppRun` of the copy `ready` in place of this process, with
/// the same arguments, the environment that `handed_env` makes of this
/// one, the `AppImage`'s mount at `mount` and the copies' folder `root`, with
/// the `steps` this start took, and the folder it runs in moved from the
/// mount into the copy, as `WebKit` starts its helpers from there. The
/// shared lock on the copy stays through the exec, and the mark of this
/// start goes into the copy first, named by this process, which the exec
/// keeps. From then on the signals to quit wait, through the exec and
/// `AppRun`, until the copy's program catches them, see
/// `quit_signals::hold_back`, so none ends the start with its mark left.
/// The mark stays where the exec fails, so the next start reads the copy.
/// Returns only where the exec failed, and why.
fn start(ready: Ready, mount: &Path, root: &Path, steps: &[String]) -> io::Error {
    // `AppRun` names the mount by the path `APPDIR` gives, the program it
    // starts and the folder it runs in by the full path.
    let real = full_path(mount);
    let mounts = [mount, real.as_path()];
    let mut command = Command::new(ready.copy.join(APPRUN));
    command
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(handed_env(std::env::vars_os(), &mounts, root, &ready.copy));
    if !steps.is_empty() {
        command.env(STEPS_VAR, steps.join("\n"));
    }
    let here = std::env::current_dir().ok();
    let inside = here.as_deref().and_then(|here| {
        mounts
            .iter()
            .find_map(|mount| here.strip_prefix(mount).ok())
    });
    if let Some(inside) = inside {
        command.current_dir(ready.copy.join(inside));
    }
    if let Err(error) = crate::platform::quit_signals::hold_back() {
        return error;
    }
    // SAFETY: the hook only blocks signals again, which a hook before an
    // exec may do, should the exec let them through for its program.
    unsafe {
        command.pre_exec(crate::platform::quit_signals::hold_back);
    }
    let mark = match leave_mark(&ready) {
        Ok(mark) => mark,
        Err(error) => return error,
    };
    if let Err(error) = set_close_on_exec(ready.lock.as_raw_fd(), false) {
        let _ = fs::remove_file(&mark);
        return error;
    }
    let error = command.exec();
    // Still here, so it runs from the mount, in the folder it started in,
    // and ignores SIGPIPE again, which the exec set back for the program it
    // would have started, so a write to a socket that closed fails instead
    // of ending Vaultime.
    if let Some(here) = here {
        let _ = std::env::set_current_dir(here);
    }
    // SAFETY: sets how one signal is handled, as the standard library does
    // at every start, before any thread runs.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    at(&ready.copy.join(APPRUN), error)
}

/// The environment `vars` for the copy at `copy`: `APPDIR` names the copy,
/// and every entry of a list, split at `:`, that lies in the mount, by one
/// of its paths in `mounts`, or in the copies' folder `root` goes, as
/// `AppRun` adds its own again from where it lies, and a variable that
/// keeps no entry goes too. The others stay as they are, and the runtime's
/// own, `RUNTIME_VARS`, stay whole, as the updater replaces and the login
/// item starts the file `APPIMAGE` names. `STEPS_VAR` goes, which only the
/// start sets.
fn handed_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    mounts: &[&Path],
    root: &Path,
    copy: &Path,
) -> Vec<(OsString, OsString)> {
    let mut gone = mounts.to_vec();
    gone.push(root);
    let mut handed: Vec<(OsString, OsString)> = vars
        .into_iter()
        .filter(|(name, _)| name != APPDIR && name != STEPS_VAR)
        .filter_map(|(name, value)| {
            if RUNTIME_VARS.iter().any(|kept| name == *kept) {
                return Some((name, value));
            }
            without_entries_in(&value, &gone).map(|value| (name, value))
        })
        .collect();
    handed.push((APPDIR.into(), copy.into()));
    handed
}

/// `value` without the entries of its list, split at `:`, that lie in one
/// of `folders`, or none where it kept none of them.
fn without_entries_in(value: &OsStr, folders: &[&Path]) -> Option<OsString> {
    let entries: Vec<&[u8]> = value.as_bytes().split(|byte| *byte == b':').collect();
    let kept: Vec<&[u8]> = entries
        .iter()
        .copied()
        .filter(|entry| {
            let path = Path::new(OsStr::from_bytes(entry));
            !folders.iter().any(|folder| path.starts_with(folder))
        })
        .collect();
    if kept.len() == entries.len() {
        Some(value.to_owned())
    } else if kept.is_empty() {
        None
    } else {
        Some(OsString::from_vec(kept.join(&b':')))
    }
}

/// What tells one `AppImage` file from another: where it lies, its size, when
/// its content changed and its squashfs, by `image_key`, which another
/// build changes, so a file replaced with its size and times kept, as by
/// `cp -p` or on exFAT, gets another one too. An inode's number stays out,
/// as some file systems, exFAT among them, hand out new ones at each
/// mount, and so does the time its inode changed, which a `chmod` moves.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    bytes: u64,
    /// When its content changed, in seconds and nanoseconds.
    modified: (i64, i64),
    /// The hash of the squashfs after the runtime, see `image_key`.
    image: Vec<u8>,
}

impl Stamp {
    fn of(appimage: &Path) -> io::Result<Self> {
        let path = fs::canonicalize(appimage).map_err(|error| at(appimage, error))?;
        let file = File::open(&path).map_err(|error| at(&path, error))?;
        let meta = file.metadata().map_err(|error| at(&path, error))?;
        let image = image_key(&file).map_err(|error| at(&path, error))?;
        Ok(Self {
            path,
            bytes: meta.size(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            image,
        })
    }
}

/// The SHA-256 of the squashfs an `AppImage` file holds after its runtime:
/// of its superblock and its tables, from the inodes on, which hold each
/// file's time of change and the size of each of its blocks, so another
/// build changes it also where the superblock stays, as its time does,
/// which the tool that builds the image leaves at 0. The tables come up to
/// `APPIMAGE_KEY_TABLES_MAX_BYTES`, as a start reads them.
fn image_key(file: &File) -> io::Result<Vec<u8>> {
    let (start, block) = superblock(file)?;
    let field = |at: usize| u64::from_le_bytes(block[at..at + 8].try_into().unwrap_or_default());
    let tables = field(SUPERBLOCK_INODE_TABLE_AT);
    let length = field(SUPERBLOCK_BYTES_USED_AT)
        .checked_sub(tables)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no squashfs of this kind"))?;
    if length > APPIMAGE_KEY_TABLES_MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "its squashfs holds {length} bytes of tables, more than the {APPIMAGE_KEY_TABLES_MAX_BYTES} a start reads"
            ),
        ));
    }
    let mut read = vec![0; usize::try_from(length).map_err(io::Error::other)?];
    let from = start
        .checked_add(tables)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no squashfs of this kind"))?;
    file.read_exact_at(&mut read, from)?;
    let mut hash = Sha256::new();
    hash.update(&block);
    hash.update(&read);
    Ok(hash.finalize().to_vec())
}

/// Where the squashfs an `AppImage` file holds after its runtime starts,
/// and its superblock. The runtime, a 64-bit ELF program in little-endian
/// order, ends where its section headers or its last section end,
/// whichever comes later, as the runtime finds it.
fn superblock(file: &File) -> io::Result<(u64, Vec<u8>)> {
    let not_an_appimage = || io::Error::new(io::ErrorKind::InvalidData, "no AppImage of this kind");
    let mut header = [0; ELF_HEADER_BYTES];
    file.read_exact_at(&mut header, 0)?;
    if !header.starts_with(ELF_MAGIC)
        || header[ELF_CLASS_AT] != ELF_CLASS_64
        || header[ELF_DATA_AT] != ELF_DATA_LITTLE
    {
        return Err(not_an_appimage());
    }
    let shoff = u64::from_le_bytes(
        header[ELF_SHOFF_AT..ELF_SHOFF_AT + 8]
            .try_into()
            .unwrap_or_default(),
    );
    let shentsize = u64::from(u16::from_le_bytes([
        header[ELF_SHENTSIZE_AT],
        header[ELF_SHENTSIZE_AT + 1],
    ]));
    let shnum = u64::from(u16::from_le_bytes([
        header[ELF_SHNUM_AT],
        header[ELF_SHNUM_AT + 1],
    ]));
    let table_end = shentsize
        .checked_mul(shnum)
        .and_then(|table| shoff.checked_add(table))
        .ok_or_else(not_an_appimage)?;
    let mut end = table_end;
    if shnum > 0 {
        let mut section = [0; ELF_HEADER_BYTES];
        file.read_exact_at(&mut section, table_end - shentsize)?;
        let field =
            |at: usize| u64::from_le_bytes(section[at..at + 8].try_into().unwrap_or_default());
        let section_end = field(ELF_SH_OFFSET_AT)
            .checked_add(field(ELF_SH_SIZE_AT))
            .ok_or_else(not_an_appimage)?;
        end = end.max(section_end);
    }
    let mut block = vec![0; SUPERBLOCK_BYTES];
    file.read_exact_at(&mut block, end)?;
    if !block.starts_with(SQUASHFS_MAGIC) {
        return Err(not_an_appimage());
    }
    Ok((end, block))
}

/// The name of the copy of the `AppImage` file with `stamp` for Vaultime
/// `version`: the version, which tells the copies apart at a look, and a
/// hash of the stamp, which costs a look at the file where a hash of its
/// content would read all of it at every start.
fn copy_name(version: &str, stamp: &Stamp) -> String {
    let mut hash = Sha256::new();
    hash.update(stamp.path.as_os_str().as_bytes());
    // A path holds no zero byte, so the numbers after it never shift into it.
    hash.update([0]);
    hash.update(stamp.bytes.to_le_bytes());
    for number in [stamp.modified.0, stamp.modified.1] {
        hash.update(number.to_le_bytes());
    }
    hash.update(&stamp.image);
    let digest = hash.finalize();
    format!(
        "{version}-{}",
        crate::hex::encode(&digest[..APPIMAGE_COPY_KEY_BYTES])
    )
}

/// The copies' folder `root` by its full path, which the programs that run
/// from a copy name too, made for this user alone where missing, once
/// `checked_path` passed it below `trusted`, which is `TOP` but in tests,
/// and it is this user's `alone`. A wider one is refused, as what it holds
/// may come from anyone, and stays as it is. One on a file system that runs
/// no programs is refused too.
fn copies_folder(root: &Path, trusted: &Path) -> io::Result<PathBuf> {
    let root = checked_path(root, trusted, me(), true)?;
    if !fits_path_lists(&root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} holds a character that the lists of paths the AppImage hands on cannot take, a `:`, a `;`, a `$` or a control character",
                root.display()
            ),
        ));
    }
    if !alone(&root, me())? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} belongs to another user or is open to others, so what it holds may come from anyone, and once it is removed Vaultime makes it anew",
                root.display()
            ),
        ));
    }
    if file_system(&root)?.f_flag & libc::ST_NOEXEC != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} lies on a file system that runs no programs",
                root.display()
            ),
        ));
    }
    Ok(root)
}

/// Whether `path` can go into the lists of paths `AppRun` hands on, which
/// split at `:`, the loader's at `;` too, and in which the loader reads
/// `$` as the start of a name to replace.
fn fits_path_lists(path: &Path) -> bool {
    !path
        .as_os_str()
        .as_bytes()
        .iter()
        .any(|byte| matches!(byte, b':' | b';' | b'$') || byte.is_ascii_control())
}

/// Whether the folder at `path` is `user`'s alone, which no one else may
/// enter, as `user` makes it.
fn alone(path: &Path, user: u32) -> io::Result<bool> {
    let meta = fs::symlink_metadata(path).map_err(|error| at(path, error))?;
    Ok(meta.uid() == user && meta.mode() & SHARED_RIGHTS == 0)
}

/// The folder the absolute path `path` leads to, by its full path, once
/// no one but root and `user` can change where it leads: each folder on
/// the way, links followed, belongs to one of them and lets no one else
/// write in it, but the folders `trusted` lies in. A folder that is
/// missing is made for `user` alone where `make` says so, in a folder
/// checked already. A link is read only in a folder checked already, so it
/// leads on as read.
fn checked_path(path: &Path, trusted: &Path, user: u32, make: bool) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is no full path", path.display()),
        ));
    }
    let mut real = PathBuf::from(TOP);
    let top = fs::symlink_metadata(&real).map_err(|error| at(&real, error))?;
    check_folder(&real, &top, trusted, user)?;
    let mut ahead = names(path);
    let mut links = 0;
    while let Some(name) = ahead.pop_front() {
        if name == ".." {
            // The folder above one reached from the top, so checked too.
            real.pop();
            continue;
        }
        let next = real.join(&name);
        let meta = match fs::symlink_metadata(&next) {
            Err(error) if make && error.kind() == io::ErrorKind::NotFound => {
                match DirBuilder::new().mode(OWNER_RIGHTS).create(&next) {
                    Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                        return Err(at(&next, error));
                    }
                    _ => fs::symlink_metadata(&next),
                }
            }
            found => found,
        }
        .map_err(|error| at(&next, error))?;
        if meta.file_type().is_symlink() {
            links += 1;
            if links > MAX_LINKS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{} leads through more than {MAX_LINKS} links",
                        path.display()
                    ),
                ));
            }
            let target = fs::read_link(&next).map_err(|error| at(&next, error))?;
            if target.is_absolute() {
                real = PathBuf::from(TOP);
            }
            for name in names(&target).into_iter().rev() {
                ahead.push_front(name);
            }
            continue;
        }
        check_folder(&next, &meta, trusted, user)?;
        real = next;
    }
    Ok(real)
}

/// The names the path `path` leads through, `..` among them.
fn names(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some(OsString::from("..")),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
        })
        .collect()
}

/// Checks that the folder at `path`, with `meta`, belongs to root or
/// `user` and lets no one else change what it holds, unless `trusted` lies
/// in it.
fn check_folder(path: &Path, meta: &fs::Metadata, trusted: &Path, user: u32) -> io::Result<()> {
    if trusted != path && trusted.starts_with(path) {
        return Ok(());
    }
    if !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} is no folder", path.display()),
        ));
    }
    let owned = meta.uid() == user || meta.uid() == ROOT;
    let shared = shared_writes(meta.mode(), || {
        own_group(meta.gid(), user) && !has_access_list(path)
    });
    if !owned || shared {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} can be changed by other users than root and this one",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// Whether others than a folder's owner may change what it holds, by its
/// `mode`, where `own_group` says whether its group is its owner's alone.
/// A folder whose sticky bit keeps others from what they did not make
/// still lets them make an entry before the owner does.
fn shared_writes(mode: u32, own_group: impl FnOnce() -> bool) -> bool {
    mode & OTHERS_WRITE != 0 || (mode & GROUP_WRITE != 0 && !own_group())
}

/// Whether only `user` writes through the group `gid`, as systems with a
/// group for each user let it write the user's files: the user's group,
/// named as the user, listing no one else and no other account's group.
fn own_group(gid: u32, user: u32) -> bool {
    let (Some((name, primary)), Some((group, members))) = (account(user), group(gid)) else {
        return false;
    };
    group_is_own(&name, primary, gid, &group, &members) && no_other_has(gid, user)
}

/// Whether no account but `user` has the group `gid` as its own, as far as
/// the system lists its accounts, as such an account is in the group
/// without the group listing it.
fn no_other_has(gid: u32, user: u32) -> bool {
    // The list is one for the whole process.
    static LISTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _listing = LISTING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // SAFETY: walks the system's list of accounts, which the lock keeps to
    // one walk at a time, and reads each entry before the next call.
    unsafe {
        libc::setpwent();
        let mut alone = true;
        loop {
            let entry = libc::getpwent();
            if entry.is_null() {
                break;
            }
            if (*entry).pw_gid == gid && (*entry).pw_uid != user {
                alone = false;
                break;
            }
        }
        libc::endpwent();
        alone
    }
}

/// Whether the group `gid` named `group` with `members` is the own group of
/// the user `name`, whose group is `primary`.
fn group_is_own(name: &[u8], primary: u32, gid: u32, group: &[u8], members: &[Vec<u8>]) -> bool {
    gid == primary && group == name && members.iter().all(|member| member == name)
}

/// Whether the folder at `path` has an access list beyond its rights,
/// whose group bits then cap what others the list names may do instead of
/// saying what its group may. One that does not answer counts as having
/// one.
fn has_access_list(path: &Path) -> bool {
    let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: two strings that end in a zero byte and no buffer, which
    // asks only how long the value is.
    let size =
        unsafe { libc::lgetxattr(name.as_ptr(), ACCESS_LIST.as_ptr(), std::ptr::null_mut(), 0) };
    let error = io::Error::last_os_error().raw_os_error();
    size >= 0 || !matches!(error, Some(libc::ENODATA | libc::EOPNOTSUPP))
}

/// The name and the group of the account `uid`.
fn account(uid: u32) -> Option<(Vec<u8>, u32)> {
    let mut size = APPIMAGE_ACCOUNT_LOOKUP_BYTES;
    while size <= APPIMAGE_ACCOUNT_LOOKUP_MAX_BYTES {
        let mut buffer: Vec<libc::c_char> = vec![0; size];
        let mut entry = MaybeUninit::<libc::passwd>::uninit();
        let mut found = std::ptr::null_mut();
        // SAFETY: room for the entry and `size` bytes for its strings, which
        // the call fills where it finds the account.
        let code = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        if code == libc::ERANGE {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() {
            return None;
        }
        // SAFETY: filled, as the call found the account, with its name in
        // the buffer, which lives on.
        let entry = unsafe { entry.assume_init() };
        let name = unsafe { CStr::from_ptr(entry.pw_name) }.to_bytes().to_vec();
        return Some((name, entry.pw_gid));
    }
    None
}

/// The name and the members of the group `gid`.
fn group(gid: u32) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let mut size = APPIMAGE_ACCOUNT_LOOKUP_BYTES;
    while size <= APPIMAGE_ACCOUNT_LOOKUP_MAX_BYTES {
        let mut buffer: Vec<libc::c_char> = vec![0; size];
        let mut entry = MaybeUninit::<libc::group>::uninit();
        let mut found = std::ptr::null_mut();
        // SAFETY: room for the entry and `size` bytes for its strings and
        // its list, which the call fills where it finds the group.
        let code = unsafe {
            libc::getgrgid_r(
                gid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        if code == libc::ERANGE {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() {
            return None;
        }
        // SAFETY: filled, as the call found the group, with its name and its
        // list of names, which ends in a null, in the buffer, which lives on.
        let entry = unsafe { entry.assume_init() };
        let name = unsafe { CStr::from_ptr(entry.gr_name) }.to_bytes().to_vec();
        let mut members = Vec::new();
        let mut member = entry.gr_mem;
        while !member.is_null() && !unsafe { *member }.is_null() {
            members.push(unsafe { CStr::from_ptr(*member) }.to_bytes().to_vec());
            member = unsafe { member.add(1) };
        }
        return Some((name, members));
    }
    None
}

/// The lock on the copies' folder `root`, once no other start holds it,
/// waiting while `waits` says so by the time waited.
fn lock_folder(root: &Path, mut waits: impl FnMut(Duration) -> bool) -> io::Result<File> {
    let path = root.join(APPIMAGE_COPY_LOCK_FILE);
    let file = open_own(
        &path,
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(FILE_RIGHTS),
    )?;
    let began = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if waits(began.elapsed()) => {
                std::thread::sleep(Duration::from_millis(APPIMAGE_COPY_POLL_MS));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another start still works on the copies",
                ));
            }
            Err(TryLockError::Error(error)) => return Err(at(&path, error)),
        }
    }
}

/// Removes the folders a start made in the copies' folder `root` but the
/// copy named `keep` and copies another Vaultime runs from: the copies of
/// other `AppImage` files, and copies a start that ended left half made or
/// half removed. Anything else stays, as the folder may lead elsewhere.
/// Holds what was removed, or why it could not be.
fn remove_unused(root: &Path, keep: &str) -> Vec<io::Result<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => return vec![Err(at(root, error))],
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        if entry.file_name() == keep || !made_by_start(entry.file_name().as_bytes()) {
            continue;
        }
        let path = entry.path();
        match remove_if_unused(root, &path) {
            Ok(true) => removed.push(Ok(path)),
            Ok(false) => {}
            Err(error) => removed.push(Err(io::Error::new(
                error.kind(),
                not_removed_step(&path, &error),
            ))),
        }
    }
    removed
}

/// Whether a start makes an entry named `name` in the copies' folder: a
/// copy, named by `copy_name`, or one being made or removed.
fn made_by_start(name: &[u8]) -> bool {
    let staged = [STAGING_PREFIX, GONE_PREFIX].iter().any(|prefix| {
        name.strip_prefix(prefix.as_bytes())
            .is_some_and(|rest| uuid::Uuid::try_parse_ascii(rest).is_ok())
    });
    let key = 2 * APPIMAGE_COPY_KEY_BYTES;
    let copy = name.len() > key + 1
        && name[0].is_ascii_digit()
        && name[name.len() - key - 1] == b'-'
        && name[name.len() - key..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte));
    staged || copy
}

/// Removes the folder at `path` in the copies' folder `root` unless a
/// Vaultime runs from it, which holds a shared lock on its
/// `APPIMAGE_COPY_USE_FILE`. One without that file is none a Vaultime runs
/// from, as a start makes it before the copy moves into place. True once
/// gone. Anything else there is no copy, as the lock, and stays.
fn remove_if_unused(root: &Path, path: &Path) -> io::Result<bool> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(false);
    }
    let alone = match use_lock(path, Lock::Alone) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // Out of the way first, so a removal cut short leaves nothing under a
    // name a start would take for a copy.
    let staged = path
        .file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"."));
    let gone = if staged {
        path.to_owned()
    } else {
        let gone = root.join(format!("{GONE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::rename(path, &gone)?;
        gone
    };
    // No start takes a copy under that name, and NFS keeps a file removed
    // while open as another one, which would keep its folder.
    drop(alone);
    fs::remove_dir_all(&gone)?;
    Ok(true)
}

/// How much of a folder `Tally::of` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// What each entry is, which reads no content.
    Quick,
    /// Each file's content too.
    Full,
}

/// Who may own the entries of a folder: `user`, and root where `root` says
/// so.
#[derive(Debug, Clone, Copy)]
struct Owners {
    user: u32,
    root: bool,
}

impl Owners {
    /// The owners of the image, which its runtime mounts with the owners it
    /// holds, root, or extracts as this user.
    fn image() -> Self {
        Self {
            user: me(),
            root: true,
        }
    }

    /// The owner of a copy, this user, who made it.
    fn copy() -> Self {
        Self {
            user: me(),
            root: false,
        }
    }

    fn allow(self, uid: u32) -> bool {
        uid == self.user || (self.root && uid == ROOT)
    }
}

/// What a folder holds, as its manifest keeps it: how many entries and
/// bytes of files, a hash of each entry's path, kind, rights, size and the
/// target of a link, which reads no file's content, and a hash of each
/// file's content.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Tally {
    entries: u64,
    bytes: u64,
    /// The SHA-256 of what each entry is, in the order of their paths, in
    /// hex.
    layout: String,
    /// The SHA-256 of each file's path and the SHA-256 of its bytes, in the
    /// order of their paths, in hex, or nothing where it was not read.
    content: String,
}

/// The hashes a `Tally` makes as it goes.
struct Hashes {
    layout: Sha256,
    content: Option<Sha256>,
    /// What a file's content is read into, where it is read.
    buffer: Vec<u8>,
}

impl Tally {
    /// What the folder `folder` holds, but the files a start writes into a
    /// copy, as far as `look` reads, once it and each entry belong to
    /// `owners`.
    fn of(folder: &Path, owners: Owners, look: Look) -> io::Result<Self> {
        if !owners.allow(fs::symlink_metadata(folder)?.uid()) {
            return Err(foreign(folder));
        }
        let mut found = Self::default();
        let mut hashes = Hashes {
            layout: Sha256::new(),
            content: (look == Look::Full).then(Sha256::new),
            buffer: if look == Look::Full {
                vec![0; APPIMAGE_COPY_BUFFER_BYTES]
            } else {
                Vec::new()
            },
        };
        found.add(folder, Path::new(""), owners, &mut hashes)?;
        found.layout = crate::hex::encode(&hashes.layout.finalize());
        if let Some(content) = hashes.content {
            found.content = crate::hex::encode(&content.finalize());
        }
        Ok(found)
    }

    /// Whether `other` says the same of each entry, but its content.
    fn same_layout(&self, other: &Self) -> bool {
        (self.entries, self.bytes, &self.layout) == (other.entries, other.bytes, &other.layout)
    }

    /// Adds what the folder `folder`, at `inside` in the one counted,
    /// holds.
    fn add(
        &mut self,
        folder: &Path,
        inside: &Path,
        owners: Owners,
        hashes: &mut Hashes,
    ) -> io::Result<()> {
        let mut entries = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name();
            if inside.as_os_str().is_empty()
                && name
                    .as_bytes()
                    .starts_with(APPIMAGE_COPY_OWN_PREFIX.as_bytes())
            {
                continue;
            }
            let path = inside.join(&name);
            // Of the entry itself, as a link is never followed.
            let meta = entry.metadata()?;
            if !owners.allow(meta.uid()) {
                return Err(foreign(&entry.path()));
            }
            self.entries += 1;
            // A path holds no zero byte, so no two entries hash alike.
            hashes.layout.update(path.as_os_str().as_bytes());
            hashes.layout.update([0]);
            hashes.layout.update(meta.mode().to_le_bytes());
            if meta.is_dir() {
                self.add(&entry.path(), &path, owners, hashes)?;
            } else if meta.is_symlink() {
                let target = fs::read_link(entry.path())?;
                hashes.layout.update(target.as_os_str().as_bytes());
                hashes.layout.update([0]);
            } else {
                self.bytes += meta.len();
                hashes.layout.update(meta.len().to_le_bytes());
                if let Some(content) = &mut hashes.content {
                    let mut file = File::open(entry.path())?;
                    let (_, digest) = pass_on(&mut file, &mut hashes.buffer, |_| Ok(()))?;
                    add_file(content, &path, &digest);
                }
            }
        }
        Ok(())
    }
}

/// Adds the file at `path` in a folder, whose bytes have the SHA-256
/// `digest`, to the hash of the folder's `content`.
fn add_file(content: &mut Sha256, path: &Path, digest: &[u8]) {
    // A path holds no zero byte, so no two files hash alike.
    content.update(path.as_os_str().as_bytes());
    content.update([0]);
    content.update(digest);
}

/// Hands what `reader` holds to `sink`, as much as `buffer` holds at a
/// time. How many bytes it held, and their SHA-256.
fn pass_on(
    reader: &mut impl Read,
    buffer: &mut [u8],
    mut sink: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<(u64, Vec<u8>)> {
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        let read = match reader.read(buffer) {
            Ok(0) => return Ok((total, hash.finalize().to_vec())),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hash.update(&buffer[..read]);
        sink(&buffer[..read])?;
        total += read as u64;
    }
}

/// That the entry at `path` belongs to a user it may not.
fn foreign(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} belongs to another user", path.display()),
    )
}

/// The most bytes a manifest takes, by the largest one.
fn manifest_max_bytes() -> u64 {
    let digest = crate::hex::encode(&Sha256::digest(b""));
    let largest = Tally {
        entries: u64::MAX,
        bytes: u64::MAX,
        layout: digest.clone(),
        content: digest,
    };
    serde_json::to_vec(&largest).map_or(0, |text| text.len() as u64)
}

/// Whether the copy at `copy` holds what its manifest says of each entry
/// and the file each Vaultime that runs from it locks, so a copy a start
/// cut short, or one something removed files of, never runs. Reads no
/// content. Where it cannot tell, it is not.
fn whole(copy: &Path) -> bool {
    matches_manifest(copy, Look::Quick).unwrap_or(false)
}

/// Whether the copy at `copy` holds what its manifest says, content
/// included, which reads all of it, or the error that kept it from
/// telling, see `matches_manifest`.
fn whole_in_full(copy: &Path) -> io::Result<bool> {
    matches_manifest(copy, Look::Full)
}

/// Whether the copy at `copy` holds the file each Vaultime that runs from
/// it locks, which a start makes before the copy moves into place, and
/// what its manifest says, as `look` reads it. An error that says the copy
/// differs counts as such, see `tells_difference`, and any other stays
/// one.
fn matches_manifest(copy: &Path, look: Look) -> io::Result<bool> {
    let compare = || -> io::Result<bool> {
        let use_file = fs::symlink_metadata(copy.join(APPIMAGE_COPY_USE_FILE))?;
        if !use_file.is_file() || use_file.uid() != me() {
            return Ok(false);
        }
        let Some(manifest) = manifest(copy)? else {
            return Ok(false);
        };
        let found = Tally::of(copy, Owners::copy(), look)?;
        Ok(match look {
            Look::Quick => found.same_layout(&manifest),
            Look::Full => found == manifest,
        })
    };
    match compare() {
        Err(error) if tells_difference(&error) => Ok(false),
        answer => answer,
    }
}

/// Whether `error`, met while reading a copy, says that it differs from
/// its manifest: an entry gone or of another kind, another user's or one
/// this user may not read. Any other, as a disk that did not answer or no
/// file handle left, says nothing of the copy.
fn tells_difference(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::NotADirectory
            | io::ErrorKind::IsADirectory
            | io::ErrorKind::InvalidData
    )
}

/// The manifest of the copy at `copy`, none where it is too long or holds
/// none, or the error that met it.
fn manifest(copy: &Path) -> io::Result<Option<Tally>> {
    let manifest = copy.join(APPIMAGE_COPY_MANIFEST_FILE);
    let file = open_own(&manifest, OpenOptions::new().read(true))?;
    let mut text = Vec::new();
    let limit = manifest_max_bytes();
    file.take(limit + 1)
        .read_to_end(&mut text)
        .map_err(|error| at(&manifest, error))?;
    if text.len() as u64 > limit {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&text).ok())
}

/// Reads all of the copy at `copy` in the background, at the lowest
/// priority, where its last such check, which the time of its manifest
/// tells, lies `APPIMAGE_COPY_CHECK_SECS` back or ahead.
fn check_later(copy: PathBuf) {
    if !check_due(&copy, SystemTime::now()) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("appimage check".into())
        .spawn(move || {
            lower_priority();
            let began = Instant::now();
            match check_copy(&copy) {
                Ok(true) => log::info!(
                    "read all of its copy of the AppImage, which is whole, in {} ms",
                    began.elapsed().as_millis()
                ),
                Ok(false) => log::warn!(
                    "its copy of the AppImage at {} differs from its manifest, so the next start makes it anew",
                    copy.display()
                ),
                Err(error) => log::warn!("could not check its copy of the AppImage: {error}"),
            }
        });
    if let Err(error) = started {
        log::warn!("could not check its copy of the AppImage: {error}");
    }
}

/// Whether the check of all of the copy at `copy` is due at `now`.
fn check_due(copy: &Path, now: SystemTime) -> bool {
    let checked = fs::symlink_metadata(copy.join(APPIMAGE_COPY_MANIFEST_FILE))
        .and_then(|meta| meta.modified());
    let Ok(checked) = checked else {
        return false;
    };
    !now.duration_since(checked)
        .is_ok_and(|age| age < Duration::from_secs(APPIMAGE_COPY_CHECK_SECS))
}

/// Reads all of the copy at `copy` and marks it as checked, by the time of
/// its manifest, where it is whole, or as not whole, without its manifest,
/// where it is not, so the next start makes it anew. Whether it was whole.
fn check_copy(copy: &Path) -> io::Result<bool> {
    if whole_in_full(copy)? {
        note_checked(copy)?;
        return Ok(true);
    }
    let manifest = copy.join(APPIMAGE_COPY_MANIFEST_FILE);
    match fs::remove_file(&manifest) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(at(&manifest, error)),
        _ => Ok(false),
    }
}

/// Notes that all of the copy at `copy` was read and is whole, by the time
/// of its manifest, so the check in the background waits its turn again.
fn note_checked(copy: &Path) -> io::Result<()> {
    let manifest = copy.join(APPIMAGE_COPY_MANIFEST_FILE);
    let file = open_own(&manifest, OpenOptions::new().write(true))?;
    file.set_modified(SystemTime::now())
        .map_err(|error| at(&manifest, error))
}

/// Lets the work of this thread wait for every other, on the processor and
/// on the disk.
fn lower_priority() {
    // SAFETY: gettid has no preconditions and cannot fail.
    let thread = unsafe { libc::gettid() };
    // SAFETY: sets the priorities of this thread alone, which fails safe.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, thread.cast_unsigned(), NICEST);
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            thread,
            IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT,
        );
    }
}

/// Copies the folder `source` into the copies' folder `root` as the copy
/// named `name`: under a name of its own first, moved into place once whole
/// and on the disk, so a copy cut short never counts as one, and removed
/// where it fails. Refused where the disk keeps less than
/// `APPIMAGE_COPY_SPARE_BYTES` free beside it. Returns what it holds.
fn make_copy(source: &Path, root: &Path, name: &str) -> io::Result<Tally> {
    let needed =
        Tally::of(source, Owners::image(), Look::Quick).map_err(|error| at(source, error))?;
    let disk = file_system(root)?;
    let free = u128::from(disk.f_bavail) * u128::from(disk.f_frsize);
    if free < u128::from(needed.bytes) + u128::from(APPIMAGE_COPY_SPARE_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "the disk of {} has {} MB free, and the copy takes {} MB and leaves {} MB free",
                root.display(),
                free / u128::from(MEGABYTE_BYTES),
                needed.bytes.div_ceil(MEGABYTE_BYTES),
                APPIMAGE_COPY_SPARE_BYTES / MEGABYTE_BYTES
            ),
        ));
    }
    let staging = root.join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
    DirBuilder::new()
        .mode(OWNER_RIGHTS)
        .create(&staging)
        .map_err(|error| at(&staging, error))?;
    let made = fill(source, &staging, &root.join(name));
    if made.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    made
}

/// Copies `source` into the empty folder `staging`, writes the file each
/// Vaultime that runs from it locks and its manifest, with the hash of the
/// content the copy read, and moves it to `copy`, each on the disk before
/// the next step.
fn fill(source: &Path, staging: &Path, copy: &Path) -> io::Result<Tally> {
    let mut files = Vec::new();
    let mut buffer = vec![0; APPIMAGE_COPY_BUFFER_BYTES];
    copy_tree(source, staging, Path::new(""), &mut files, &mut buffer)?;
    let mut made =
        Tally::of(staging, Owners::copy(), Look::Quick).map_err(|error| at(staging, error))?;
    // In the order `Tally::add` goes, as a path sorts by its parts.
    files.sort();
    let mut content = Sha256::new();
    for (path, digest) in &files {
        add_file(&mut content, path, digest);
    }
    made.content = crate::hex::encode(&content.finalize());
    for (file, content) in [
        (APPIMAGE_COPY_USE_FILE, Vec::new()),
        (APPIMAGE_COPY_MANIFEST_FILE, serde_json::to_vec(&made)?),
    ] {
        let path = staging.join(file);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_RIGHTS)
            .open(&path)
            .and_then(|mut file| file.write_all(&content))
            .map_err(|error| at(&path, error))?;
    }
    // On the disk before the copy moves into place, so a power cut never
    // leaves a copy there whose files hold other bytes. One sync of the
    // file system flushes the disk once, where a sync of each file would
    // flush it for every one, which takes seconds on a slow disk.
    // SAFETY: syncs the file system of a descriptor the call holds.
    if unsafe { libc::syncfs(File::open(staging)?.as_raw_fd()) } != 0 {
        return Err(at(staging, io::Error::last_os_error()));
    }
    fs::rename(staging, copy).map_err(|error| at(copy, error))?;
    if let Some(root) = copy.parent() {
        File::open(root)?.sync_all()?;
    }
    Ok(made)
}

/// Copies what the folder `from` holds into the folder `to`, at `inside`
/// in the copy, keeping links as they are and the rights of files and
/// folders as `copy_rights` lets them, with each file's path and the
/// SHA-256 of its bytes in `files`, read through `buffer`. Any other kind
/// of file fails the copy.
fn copy_tree(
    from: &Path,
    to: &Path,
    inside: &Path,
    files: &mut Vec<(PathBuf, Vec<u8>)>,
    buffer: &mut [u8],
) -> io::Result<()> {
    for entry in fs::read_dir(from).map_err(|error| at(from, error))? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let meta = entry.metadata().map_err(|error| at(&source, error))?;
        let rights = Permissions::from_mode(copy_rights(meta.mode(), meta.is_dir()));
        if meta.is_dir() {
            DirBuilder::new()
                .mode(OWNER_RIGHTS)
                .create(&target)
                .map_err(|error| at(&target, error))?;
            copy_tree(
                &source,
                &target,
                &inside.join(entry.file_name()),
                files,
                buffer,
            )?;
            fs::set_permissions(&target, rights).map_err(|error| at(&target, error))?;
        } else if meta.is_symlink() {
            let points_to = fs::read_link(&source).map_err(|error| at(&source, error))?;
            std::os::unix::fs::symlink(points_to, &target).map_err(|error| at(&target, error))?;
        } else if meta.is_file() {
            let mut reader = File::open(&source).map_err(|error| at(&source, error))?;
            let mut writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(OWNER_RIGHTS)
                .open(&target)
                .map_err(|error| at(&target, error))?;
            let (copied, digest) = pass_on(&mut reader, buffer, |bytes| writer.write_all(bytes))
                .map_err(|error| at(&target, error))?;
            files.push((inside.join(entry.file_name()), digest));
            // Whatever the process's umask took away.
            writer
                .set_permissions(rights)
                .map_err(|error| at(&target, error))?;
            if copied != meta.len() {
                return Err(io::Error::other(format!(
                    "{} changed while it was copied",
                    source.display()
                )));
            }
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} is no file, folder or link, which a copy cannot hold",
                    source.display()
                ),
            ));
        }
    }
    Ok(())
}

/// The rights a copy gives an entry of the image with `mode`: those
/// `KEPT_RIGHTS` lets it keep, and for a `folder` all its owner's, so a
/// later start can remove what it holds.
fn copy_rights(mode: u32, folder: bool) -> u32 {
    let kept = mode & KEPT_RIGHTS;
    if folder { kept | OWNER_RIGHTS } else { kept }
}

/// What the system says of the file system that holds `path`.
fn file_system(path: &Path) -> io::Result<libc::statvfs> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut stats = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a path that ends in a zero byte and room for the answer,
    // which the call fills where it succeeds.
    if unsafe { libc::statvfs(name.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(at(path, io::Error::last_os_error()));
    }
    // SAFETY: filled, as the call succeeded.
    Ok(unsafe { stats.assume_init() })
}

/// `error` with the path it came at.
fn at(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::process::{Output, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Names the part a test binary run again by a test plays.
    const CHILD_ROLE: &str = "VAULTIME_TEST_APPIMAGE_ROLE";
    /// The folder that run works in.
    const CHILD_FOLDER: &str = "VAULTIME_TEST_APPIMAGE_FOLDER";
    /// The test binary, which a copy's `AppRun` runs again.
    const CHILD_EXE: &str = "VAULTIME_TEST_APPIMAGE_EXE";
    /// How the copy's program in a run of the test binary ends: `up`, once
    /// it got up, `exit`, before, or `open`, which opens the copies' folder
    /// to others first and ends as `up`.
    const CHILD_END: &str = "VAULTIME_TEST_APPIMAGE_END";
    /// How long a test waits for a run of the test binary, in seconds.
    const CHILD_WAIT_SECS: u64 = 30;
    /// The rights a mode names, without its kind.
    const RIGHTS: u32 = 0o777;

    /// A folder as an `AppImage`'s mount holds one: a program, a folder with
    /// a library and a link to it, a link out of the image and a file
    /// others may write.
    fn image(at: &Path) {
        fs::create_dir_all(at.join("usr/lib")).unwrap();
        fs::write(at.join(APPRUN), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(at.join(APPRUN), Permissions::from_mode(0o755)).unwrap();
        fs::write(at.join("usr/lib/libwebkit.so.0"), vec![7; 4096]).unwrap();
        std::os::unix::fs::symlink("usr/lib/libwebkit.so.0", at.join("libwebkit.so")).unwrap();
        std::os::unix::fs::symlink("/usr/share/fonts", at.join("fonts")).unwrap();
        fs::write(at.join("icon.png"), b"png").unwrap();
        fs::set_permissions(at.join("icon.png"), Permissions::from_mode(0o777)).unwrap();
    }

    /// The names in the folder `folder`, sorted.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The `AppImage` file a test starts from.
    fn appimage_file(folder: &Path) -> PathBuf {
        let file = folder.join("Vaultime.AppImage");
        fs::write(&file, appimage_bytes(1)).unwrap();
        file
    }

    /// The bytes of an `AppImage` of `build`: a 64-bit ELF header with one
    /// section header after it, a squashfs superblock after that, alike in
    /// each build, and its tables, which hold the build.
    fn appimage_bytes(build: u32) -> Vec<u8> {
        image_with_tables(&build.to_le_bytes())
    }

    /// The bytes of an `AppImage` whose squashfs holds `tables`.
    fn image_with_tables(tables: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 2 * ELF_HEADER_BYTES];
        bytes[..ELF_MAGIC.len()].copy_from_slice(ELF_MAGIC);
        bytes[ELF_CLASS_AT] = ELF_CLASS_64;
        bytes[ELF_DATA_AT] = ELF_DATA_LITTLE;
        bytes[ELF_SHOFF_AT..ELF_SHOFF_AT + 8].copy_from_slice(&64_u64.to_le_bytes());
        bytes[ELF_SHENTSIZE_AT..ELF_SHENTSIZE_AT + 2].copy_from_slice(&64_u16.to_le_bytes());
        bytes[ELF_SHNUM_AT..ELF_SHNUM_AT + 2].copy_from_slice(&1_u16.to_le_bytes());
        let mut block = vec![0; SUPERBLOCK_BYTES];
        block[..SQUASHFS_MAGIC.len()].copy_from_slice(SQUASHFS_MAGIC);
        let used = (SUPERBLOCK_BYTES + tables.len()) as u64;
        block[SUPERBLOCK_BYTES_USED_AT..SUPERBLOCK_BYTES_USED_AT + 8]
            .copy_from_slice(&used.to_le_bytes());
        block[SUPERBLOCK_INODE_TABLE_AT..SUPERBLOCK_INODE_TABLE_AT + 8]
            .copy_from_slice(&(SUPERBLOCK_BYTES as u64).to_le_bytes());
        bytes.extend(block);
        bytes.extend(tables);
        bytes
    }

    /// The copies' folder in the test's folder `folder`, which the test
    /// trusts as a start trusts `/`.
    fn copies(folder: &Path) -> PathBuf {
        copies_folder(&folder.join(APPIMAGE_COPY_FOLDER), folder).unwrap()
    }

    /// A folder of a test, which it trusts, and one in it with `mode`.
    fn folder_with(name: &str, mode: u32) -> (crate::test_support::Scratch, PathBuf) {
        let folder = crate::test_support::scratch(name);
        let inner = folder.join("data");
        fs::create_dir_all(&inner).unwrap();
        fs::set_permissions(&inner, Permissions::from_mode(mode)).unwrap();
        (folder, inner)
    }

    /// Waits for the copies' folder's lock as long as a run of the test
    /// binary may, as the child of another test that forked while this
    /// test held it holds it too, until its exec.
    fn briefly(waited: Duration) -> bool {
        waited < Duration::from_secs(CHILD_WAIT_SECS)
    }

    fn stamp(bytes: u64, modified: i64, build: u8) -> Stamp {
        Stamp {
            path: "/home/kim/Vaultime.AppImage".into(),
            bytes,
            modified: (modified, 0),
            image: vec![build; SUPERBLOCK_BYTES],
        }
    }

    /// This test binary run again for the test `name` in the folder `cwd`,
    /// with `vars`.
    fn rerun(name: &str, vars: &[(&str, &OsStr)], cwd: &Path) -> std::process::Child {
        let name = format!("{}::{name}", module_path!());
        let name = name.split_once("::").unwrap().1;
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .current_dir(cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (variable, value) in vars {
            command.env(variable, value);
        }
        command.spawn().unwrap()
    }

    /// Asserts that the run `output` of the test binary passed.
    fn passed(output: &Output) {
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Lets go of the copy `ready` holds, and waits until no process holds
    /// it, as one another test started meanwhile holds its lock until it
    /// runs its program.
    fn let_go(ready: Ready) {
        let copy = ready.copy.clone();
        drop(ready);
        wait_until(|| use_lock(&copy, Lock::Alone).unwrap().is_some());
    }

    /// Waits until `done` holds, at most `CHILD_WAIT_SECS`.
    fn wait_until(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(CHILD_WAIT_SECS);
        while !done() {
            assert!(Instant::now() < end, "waited in vain");
            std::thread::sleep(Duration::from_millis(APPIMAGE_COPY_POLL_MS));
        }
    }

    /// The folder a run of the test binary works in.
    fn child_folder() -> PathBuf {
        PathBuf::from(std::env::var_os(CHILD_FOLDER).unwrap())
    }

    /// Prepares the copy of the image in the run's folder, as a start does.
    fn child_ready() -> (PathBuf, PathBuf, Ready) {
        let folder = child_folder();
        let mount = folder.join("mount");
        let root = copies(&folder);
        let appimage = folder.join("Vaultime.AppImage");
        let ready = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        (mount, root, ready)
    }

    #[test]
    fn name_follows_file() {
        let name = copy_name("0.9.0", &stamp(1, 2, 3));
        assert_eq!(name, copy_name("0.9.0", &stamp(1, 2, 3)));
        assert!(name.starts_with("0.9.0-"), "{name}");
        assert_eq!(name.len(), "0.9.0-".len() + 2 * APPIMAGE_COPY_KEY_BYTES);
        let others = [
            copy_name("0.9.1", &stamp(1, 2, 3)),
            copy_name("0.9.0", &stamp(9, 2, 3)),
            copy_name("0.9.0", &stamp(1, 9, 3)),
            // As a build written with its size and times kept.
            copy_name("0.9.0", &stamp(1, 2, 9)),
            copy_name(
                "0.9.0",
                &Stamp {
                    path: "/home/kim/Applications/Vaultime.AppImage".into(),
                    ..stamp(1, 2, 3)
                },
            ),
        ];
        for other in others {
            assert_ne!(other, name);
        }
    }

    #[test]
    fn stamp_changes_with_write() {
        let folder = crate::test_support::scratch("appimage-stamp");
        fs::create_dir_all(&*folder).unwrap();
        let file = appimage_file(&folder);
        let before = Stamp::of(&file).unwrap();
        assert_eq!(before, Stamp::of(&file).unwrap());
        // Another build of as many bytes with the time kept, as `cp -p` does.
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, appimage_bytes(2)).unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let after = Stamp::of(&file).unwrap();
        assert_eq!(
            (after.bytes, after.modified),
            (before.bytes, before.modified)
        );
        assert_ne!(after, before);
        // A file that holds no squashfs after its runtime.
        fs::write(&file, b"\x7fELF").unwrap();
        assert!(Stamp::of(&file).is_err());
        let mut bytes = appimage_bytes(1);
        bytes[2 * ELF_HEADER_BYTES] = b'x';
        fs::write(&file, bytes).unwrap();
        let error = Stamp::of(&file).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        // Tables that end past the file, or longer than a start reads.
        let mut bytes = appimage_bytes(1);
        bytes.pop();
        fs::write(&file, bytes).unwrap();
        assert!(Stamp::of(&file).is_err());
        let mut bytes = image_with_tables(b"");
        let at = 2 * ELF_HEADER_BYTES + SUPERBLOCK_BYTES_USED_AT;
        let used = SUPERBLOCK_BYTES as u64 + APPIMAGE_KEY_TABLES_MAX_BYTES + 1;
        bytes[at..at + 8].copy_from_slice(&used.to_le_bytes());
        fs::write(&file, bytes).unwrap();
        let error = Stamp::of(&file).unwrap_err();
        assert!(error.to_string().contains("bytes of tables"), "{error}");
    }

    #[test]
    fn only_fuse_mounts_copy() {
        let info = b"36 35 98:0 / /mnt rw - ext4 /dev/sda1 rw\n\
            41 30 0:44 / /tmp/.mount_Vaulti\\040x ro,nosuid - fuse.squashfuse squashfuse ro,user_id=1000,group_id=1000\n\
            42 30 0:45 / /run/user/1000/doc rw shared:9 - fuse.portal portal rw,user_id=1000,group_id=1000\n\
            43 30 0:46 / /media/game rw - fuse /dev/fuse rw,user_id=0,group_id=0,allow_other\n\
            44 30 0:47 / /tmp/appimage_extracted_0123 rw - ext4 /dev/sda2 rw\n\
            45 44 0:48 / /tmp/appimage_extracted_0123 rw - fuse.evil evil rw,user_id=1001,group_id=1001,allow_other\n\
            46 30 0:49 / /tmp/under rw - fuse.mine mine rw,user_id=1000,group_id=1000\n\
            47 46 98:0 / /tmp/under rw - ext4 /dev/sda1 rw\n";
        assert!(mounted_fuse(info, Path::new("/tmp/.mount_Vaulti x"), 1000));
        assert!(
            mounted_fuse(info, Path::new("/run/user/1000/doc"), 1000),
            "with optional fields"
        );
        assert!(!mounted_fuse(info, Path::new("/mnt"), 1000));
        // Another user's mount, by root and by anyone else, and one under
        // another mount.
        assert!(!mounted_fuse(info, Path::new("/media/game"), 1000));
        assert!(mounted_fuse(info, Path::new("/media/game"), 0));
        assert!(!mounted_fuse(
            info,
            Path::new("/tmp/appimage_extracted_0123"),
            1000
        ));
        assert!(!mounted_fuse(info, Path::new("/tmp/under"), 1000));
        // `user_id=1000` is not `user_id=10000`.
        assert!(!mounted_fuse(info, Path::new("/tmp/.mount_Vaulti x"), 100));
        assert!(!mounted_fuse(info, Path::new("/tmp/.mount_Vaulti"), 1000));
        let folder = crate::test_support::scratch("appimage-fuse");
        fs::create_dir_all(&*folder).unwrap();
        assert!(!fuse_mount(&folder));
        assert_eq!(unescape(b"a\\134b\\011c\\9"), b"a\\b\tc\\9");
    }

    #[test]
    fn steps_are_marked_and_cut() {
        let steps = handed_steps(b"copied the AppImage\n\x1b[31mred\r\n\n");
        assert_eq!(
            steps,
            [
                "the start before the exec says: copied the AppImage",
                "the start before the exec says: [31mred",
            ]
        );
        let turned = handed_steps("a\u{2028}b\u{202e}c\u{2066}d\u{200f}".as_bytes());
        assert_eq!(turned, ["the start before the exec says: abcd"]);
        // Whole lines up to the cap, from a value that runs past it.
        let line = "a".repeat(STEP_MAX_BYTES);
        let long = format!("{line}\n").repeat(STEP_COUNT_MAX + 1);
        let kept = handed_steps(long.as_bytes());
        assert_eq!(kept.len(), STEP_COUNT_MAX);
        assert!(kept.iter().all(|step| step.ends_with(&line)));
        assert!(handed_steps(&vec![b'a'; STEPS_MAX_BYTES + 1]).is_empty());
    }

    #[test]
    fn steps_hold_largest_start() {
        let path = PathBuf::from(format!(
            "/{}/{}",
            "p".repeat(libc::PATH_MAX.unsigned_abs() as usize - 1),
            "n".repeat(NAME_MAX)
        ));
        assert_eq!(path.as_os_str().len(), STEP_PATH_MAX_BYTES);
        // The longest message of an error a removal may meet.
        let errors = (1..4096)
            .map(io::Error::from_raw_os_error)
            .map(|error| at(&path, error))
            .chain([foreign(&path)]);
        let error = errors.max_by_key(|error| error.to_string().len()).unwrap();
        let most = Tally {
            entries: u64::MAX,
            bytes: u64::MAX,
            ..Tally::default()
        };
        let removals =
            std::iter::repeat_n(not_removed_step(&path, &error), APPIMAGE_STEP_REMOVALS_MAX);
        let unread = Err(at(&path, io::Error::from(error.kind())));
        let longest_read = [Ok(true), Ok(false), unread, Err(error)]
            .iter()
            .map(|read| read_step(&path, read, u128::MAX))
            .max_by_key(String::len)
            .unwrap();
        let steps: Vec<String> = removals
            .chain([
                removed_step(&path),
                left_out_step(usize::MAX),
                longest_read,
                copied_step(&path, &most, u128::MAX),
            ])
            .collect();
        for step in &steps {
            assert!(step.len() <= STEP_MAX_BYTES, "{}", step.len());
        }
        // As many as a start hands on: no step on a removed copy past the
        // most.
        let handed = steps[..APPIMAGE_STEP_REMOVALS_MAX]
            .iter()
            .chain(&steps[APPIMAGE_STEP_REMOVALS_MAX + 1..])
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(handed.len(), STEP_COUNT_MAX);
        let value = handed.join("\n");
        assert!(value.len() <= STEPS_MAX_BYTES);
        assert_eq!(handed_steps(value.as_bytes()).len(), STEP_COUNT_MAX);
        // The kernel's longest string of the environment, `MAX_ARG_STRLEN`.
        let max_arg_strlen = 32 * 4096;
        assert!(STEPS_VAR.len() + 1 + STEPS_MAX_BYTES < max_arg_strlen);
    }

    #[test]
    fn path_lists_need_plain_paths() {
        assert!(fits_path_lists(Path::new(
            "/home/kim/.local/share/com.vaultime.app/appimage"
        )));
        assert!(fits_path_lists(Path::new("/home/Kim Lee/data")));
        for path in [
            "/home/a:b/data",
            "/home/a;b",
            "/home/$LIB",
            "/home/a\nb",
            "/home/a\x7fb",
        ] {
            assert!(!fits_path_lists(Path::new(path)), "{path:?}");
        }
        let (folder, data) = folder_with("appimage-colon", 0o755);
        let error = copies_folder(&data.join("a:b"), &folder).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
    }

    #[test]
    fn env_points_at_copy() {
        let mount = Path::new("/tmp/.mount_VaultiAbc");
        let root = Path::new("/home/kim/.local/share/com.vaultime.app/appimage");
        let copy = root.join("0.9.0-0123456789abcdef");
        let vars = [
            ("APPDIR", "/tmp/.mount_VaultiAbc"),
            ("APPIMAGE", "/home/kim/Vaultime.AppImage"),
            ("ARGV0", "./Vaultime.AppImage"),
            // Started from inside the mount.
            ("OWD", "/tmp/.mount_VaultiAbc/usr"),
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_VaultiAbc/usr/lib/:/tmp/.mount_VaultiAbc/lib/:/opt/lib",
            ),
            (
                "XDG_DATA_DIRS",
                "/tmp/.mount_VaultiAbc/usr/share:/usr/share:",
            ),
            ("GTK_PATH", "/tmp/.mount_VaultiAbc//usr/lib/gtk-3.0"),
            // By the mount's full path, where /tmp leads through a link.
            ("PYTHONHOME", "/run/tmp/.mount_VaultiAbc/usr/"),
            // An older copy's, as after the restart of an update.
            (
                "PATH",
                "/home/kim/.local/share/com.vaultime.app/appimage/0.8.0-fedcba9876543210/usr/bin/:/usr/bin",
            ),
            // Another AppImage's mount whose name starts the same.
            ("OTHER", "/tmp/.mount_VaultiAbcd/usr/lib"),
            ("EMPTY", ""),
            ("HOME", "/home/kim"),
            (STEPS_VAR, "copied the AppImage"),
        ];
        let handed: std::collections::BTreeMap<OsString, OsString> = handed_env(
            vars.iter().map(|(name, value)| (name.into(), value.into())),
            &[mount, Path::new("/run/tmp/.mount_VaultiAbc")],
            root,
            &copy,
        )
        .into_iter()
        .collect();
        let get = |name: &str| {
            handed
                .get(OsStr::new(name))
                .map(|value| value.to_str().unwrap())
        };
        assert_eq!(get("APPDIR"), copy.to_str());
        assert_eq!(get("APPIMAGE"), Some("/home/kim/Vaultime.AppImage"));
        assert_eq!(get("ARGV0"), Some("./Vaultime.AppImage"));
        assert_eq!(get("OWD"), Some("/tmp/.mount_VaultiAbc/usr"));
        assert_eq!(get("LD_LIBRARY_PATH"), Some("/opt/lib"));
        assert_eq!(get("XDG_DATA_DIRS"), Some("/usr/share:"));
        assert_eq!(get("GTK_PATH"), None);
        assert_eq!(get("PYTHONHOME"), None);
        assert_eq!(get("PATH"), Some("/usr/bin"));
        assert_eq!(get("OTHER"), Some("/tmp/.mount_VaultiAbcd/usr/lib"));
        assert_eq!(get("EMPTY"), Some(""));
        assert_eq!(get("HOME"), Some("/home/kim"));
        assert_eq!(get(STEPS_VAR), None, "only the start sets it");
        assert_eq!(handed.len(), vars.len() - 3);
    }

    #[test]
    fn env_keeps_other_bytes() {
        // Values need not be text.
        let value = OsString::from_vec(b"/opt/\xff:/tmp/.mount_X/lib".to_vec());
        let kept = without_entries_in(&value, &[Path::new("/tmp/.mount_X")]).unwrap();
        assert_eq!(kept.as_bytes(), b"/opt/\xff");
    }

    #[test]
    fn copy_keeps_modes_and_links() {
        let folder = crate::test_support::scratch("appimage-copy");
        let mount = folder.join("mount");
        image(&mount);
        let root = copies(&folder);
        let made = make_copy(&mount, &root, "0.9.0-00").unwrap();
        let copy = root.join("0.9.0-00");
        let source = Tally::of(&mount, Owners::image(), Look::Quick).unwrap();
        assert_eq!((made.entries, made.bytes), (source.entries, source.bytes));
        assert_eq!(made.entries, 7);
        assert!(whole(&copy));
        let rights = |path: &str| fs::symlink_metadata(copy.join(path)).unwrap().mode() & RIGHTS;
        assert_eq!(rights(APPRUN), 0o755);
        assert_eq!(rights("icon.png"), 0o755, "others may not write");
        assert_eq!(rights("usr"), 0o755);
        assert_eq!(rights(APPIMAGE_COPY_USE_FILE), FILE_RIGHTS);
        assert_eq!(
            fs::read_link(copy.join("libwebkit.so")).unwrap(),
            Path::new("usr/lib/libwebkit.so.0")
        );
        assert_eq!(
            fs::read_link(copy.join("fonts")).unwrap(),
            Path::new("/usr/share/fonts")
        );
        assert_eq!(
            fs::read(copy.join("libwebkit.so")).unwrap(),
            vec![7; 4096],
            "the link reads in the copy"
        );
        assert_eq!(names(&root), ["0.9.0-00"], "nothing staged is left");
    }

    #[test]
    fn own_files_share_prefix() {
        for file in [APPIMAGE_COPY_MANIFEST_FILE, APPIMAGE_COPY_USE_FILE] {
            assert!(file.starts_with(APPIMAGE_COPY_OWN_PREFIX), "{file}");
        }
        // A copy's own name starts with the version.
        assert!(!APPIMAGE_COPY_OWN_PREFIX.starts_with(char::is_numeric));
    }

    #[test]
    fn copy_rights_are_narrowed() {
        assert_eq!(copy_rights(0o100_755, false), 0o755);
        assert_eq!(copy_rights(0o100_644, false), 0o644);
        assert_eq!(copy_rights(0o104_777, false), 0o755, "no set-user bit");
        assert_eq!(
            copy_rights(0o040_555, true),
            0o755,
            "its owner removes what it holds"
        );
        assert_eq!(copy_rights(0o040_700, true), 0o700);
    }

    #[test]
    fn failed_copy_leaves_nothing() {
        let folder = crate::test_support::scratch("appimage-failed");
        let mount = folder.join("mount");
        image(&mount);
        let fifo = CString::new(mount.join("usr/pipe").as_os_str().as_bytes()).unwrap();
        // SAFETY: a path that ends in a zero byte.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let root = copies(&folder);
        let error = make_copy(&mount, &root, "0.9.0-00").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn damaged_copy_is_not_whole() {
        let folder = crate::test_support::scratch("appimage-damaged");
        let mount = folder.join("mount");
        image(&mount);
        let root = copies(&folder);
        make_copy(&mount, &root, "0.9.0-00").unwrap();
        let copy = root.join("0.9.0-00");
        // A file that holds less, as after a power cut.
        fs::write(copy.join("usr/lib/libwebkit.so.0"), vec![7; 10]).unwrap();
        assert!(!whole(&copy));
        fs::write(copy.join("usr/lib/libwebkit.so.0"), vec![7; 4096]).unwrap();
        assert!(whole(&copy));
        fs::set_permissions(copy.join(APPRUN), Permissions::from_mode(0o644)).unwrap();
        assert!(!whole(&copy), "a program that no longer runs");
        fs::set_permissions(copy.join(APPRUN), Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(copy.join("libwebkit.so")).unwrap();
        std::os::unix::fs::symlink("usr/lib/other.so", copy.join("libwebkit.so")).unwrap();
        assert!(!whole(&copy), "a link that leads elsewhere");
        fs::remove_file(copy.join("libwebkit.so")).unwrap();
        std::os::unix::fs::symlink("usr/lib/libwebkit.so.0", copy.join("libwebkit.so")).unwrap();
        assert!(whole(&copy));
        fs::remove_file(copy.join("icon.png")).unwrap();
        assert!(!whole(&copy), "a file gone");
        fs::write(copy.join("icon.png"), b"png").unwrap();
        fs::set_permissions(copy.join("icon.png"), Permissions::from_mode(0o755)).unwrap();
        assert!(whole(&copy));
        fs::remove_file(copy.join(APPIMAGE_COPY_USE_FILE)).unwrap();
        assert!(!whole(&copy), "no file to lock");
        fs::write(copy.join(APPIMAGE_COPY_USE_FILE), b"").unwrap();
        assert!(whole(&copy));
        let manifest = fs::read(copy.join(APPIMAGE_COPY_MANIFEST_FILE)).unwrap();
        fs::write(copy.join(APPIMAGE_COPY_MANIFEST_FILE), b"{").unwrap();
        assert!(!whole(&copy), "a manifest that does not read");
        fs::write(copy.join(APPIMAGE_COPY_MANIFEST_FILE), manifest).unwrap();
        assert!(whole(&copy));
        fs::remove_file(copy.join(APPIMAGE_COPY_MANIFEST_FILE)).unwrap();
        assert!(!whole(&copy), "no manifest");
    }

    #[test]
    fn foreign_entries_are_refused() {
        let folder = crate::test_support::scratch("appimage-foreign");
        let mount = folder.join("mount");
        image(&mount);
        let other = Owners {
            user: me().wrapping_add(1),
            root: false,
        };
        let error = Tally::of(&mount, other, Look::Quick).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(Tally::of(&mount, Owners::copy(), Look::Quick).is_ok());
        assert!(!other.allow(ROOT), "a copy is its user's alone");
        assert!(
            Owners {
                root: true,
                ..other
            }
            .allow(ROOT),
            "an image may be root's"
        );
    }

    /// Writes as many other bytes into the file at `path`, as a bad block
    /// or a restore that keeps sizes does.
    fn spoil(path: &Path) {
        let mut bytes = fs::read(path).unwrap();
        bytes[0] ^= 1;
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn content_hash_finds_damage() {
        let folder = crate::test_support::scratch("appimage-content");
        let mount = folder.join("mount");
        image(&mount);
        let root = copies(&folder);
        let made = make_copy(&mount, &root, "0.9.0-00").unwrap();
        let copy = root.join("0.9.0-00");
        assert_eq!(made.content.len(), 64, "read while copied");
        let read = Tally::of(&copy, Owners::copy(), Look::Full).unwrap();
        assert_eq!(read, made, "the same as a full read");
        assert!(whole_in_full(&copy).unwrap());
        spoil(&copy.join("usr/lib/libwebkit.so.0"));
        assert!(whole(&copy), "a quick look reads no content");
        assert!(!whole_in_full(&copy).unwrap());
    }

    #[test]
    fn failed_check_keeps_manifest() {
        if std::env::var(CHILD_ROLE).as_deref() == Ok("check") {
            let copy = child_folder().join(APPIMAGE_COPY_FOLDER).join("0.9.0-00");
            let mut limit = MaybeUninit::<libc::rlimit>::uninit();
            // SAFETY: asks for the limit of open files, with room for it.
            assert_eq!(
                unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) },
                0
            );
            // SAFETY: filled, as the call succeeded.
            let mut limit = unsafe { limit.assume_init() };
            // No file handle left, as an error that says nothing of the copy.
            limit.rlim_cur = 0;
            // SAFETY: the limit read above, lowered.
            assert_eq!(
                unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) },
                0
            );
            let checked = check_copy(&copy);
            assert!(checked.is_err(), "{checked:?}");
            assert!(
                copy.join(APPIMAGE_COPY_MANIFEST_FILE).exists(),
                "kept for a later check"
            );
            std::process::exit(0);
        }
        let folder = crate::test_support::scratch("appimage-check-error");
        let mount = folder.join("mount");
        image(&mount);
        make_copy(&mount, &copies(&folder), "0.9.0-00").unwrap();
        let child = rerun(
            "failed_check_keeps_manifest",
            &[
                (CHILD_ROLE, OsStr::new("check")),
                (CHILD_FOLDER, folder.as_os_str()),
            ],
            &folder,
        );
        passed(&child.wait_with_output().unwrap());
    }

    #[test]
    fn crash_checks_all_of_copy() {
        let folder = crate::test_support::scratch("appimage-crash");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let library = Path::new("usr/lib/libwebkit.so.0");
        let first = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        let copy = first.copy.clone();
        let_go(first);
        spoil(&copy.join(library));
        // A start after one that ended as it should reads no content.
        let again = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        let_go(again);
        assert_ne!(fs::read(copy.join(library)).unwrap(), vec![7; 4096]);
        // One that crashed or was killed left its mark.
        fs::write(run_mark(&copy, 1), b"").unwrap();
        let mut notes = Vec::new();
        let made = prepare(&appimage, &mount, &root, "0.9.0", &mut notes, briefly).unwrap();
        assert!(notes[0].contains("differs from its manifest"), "{notes:?}");
        assert!(notes[1].starts_with("copied the AppImage to "), "{notes:?}");
        assert_eq!(fs::read(made.copy.join(library)).unwrap(), vec![7; 4096]);
        assert!(!run_mark(&copy, 1).exists());
    }

    #[test]
    fn crash_keeps_whole_copy() {
        let folder = crate::test_support::scratch("appimage-whole");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let first = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        let copy = first.copy.clone();
        let made = fs::metadata(&copy).unwrap().ino();
        let_go(first);
        fs::write(run_mark(&copy, 1), b"").unwrap();
        let mut notes = Vec::new();
        prepare(&appimage, &mount, &root, "0.9.0", &mut notes, briefly).unwrap();
        assert!(notes[0].contains("which is whole"), "{notes:?}");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(fs::metadata(&copy).unwrap().ino(), made);
        assert!(!run_mark(&copy, 1).exists());
    }

    #[test]
    fn marks_wait_while_copy_runs() {
        let folder = crate::test_support::scratch("appimage-marks");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        // A Vaultime that runs from the copy, whose mark tells nothing.
        let running = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        fs::write(run_mark(&running.copy, 1), b"").unwrap();
        let mut notes = Vec::new();
        let again = prepare(&appimage, &mount, &root, "0.9.0", &mut notes, briefly).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert!(run_mark(&again.copy, 1).exists(), "left to a later start");
    }

    #[test]
    fn background_check_marks_copy() {
        let folder = crate::test_support::scratch("appimage-check");
        let mount = folder.join("mount");
        image(&mount);
        let root = copies(&folder);
        make_copy(&mount, &root, "0.9.0-00").unwrap();
        let copy = root.join("0.9.0-00");
        let now = SystemTime::now();
        let interval = Duration::from_secs(APPIMAGE_COPY_CHECK_SECS);
        assert!(!check_due(&copy, now), "read while copied");
        assert!(check_due(&copy, now + interval));
        // A clock set back since.
        assert!(check_due(&copy, now - interval));
        assert!(check_copy(&copy).unwrap());
        let checked = fs::metadata(copy.join(APPIMAGE_COPY_MANIFEST_FILE))
            .unwrap()
            .modified()
            .unwrap();
        assert!(checked >= now, "checked now");
        spoil(&copy.join("usr/lib/libwebkit.so.0"));
        assert!(!check_copy(&copy).unwrap());
        assert!(!whole(&copy), "made anew at the next start");
        assert!(!check_due(&copy, now + interval), "nothing to check");
    }

    #[test]
    fn manifest_cap_fits_largest() {
        let largest = serde_json::to_vec(&Tally {
            entries: u64::MAX,
            bytes: u64::MAX,
            layout: "f".repeat(64),
            content: "f".repeat(64),
        })
        .unwrap();
        assert_eq!(manifest_max_bytes(), largest.len() as u64);
        assert!(serde_json::from_slice::<Tally>(&largest).is_ok());
    }

    #[test]
    fn docs_name_spare_space() {
        let spare = format!(
            "less than {} MB free",
            APPIMAGE_COPY_SPARE_BYTES / MEGABYTE_BYTES
        );
        assert_eq!(APPIMAGE_COPY_SPARE_BYTES % MEGABYTE_BYTES, 0);
        assert!(include_str!("../../../../../docs/site/docs/getting-started.md").contains(&spare));
    }

    #[test]
    fn removes_unused_copies() {
        let folder = crate::test_support::scratch("appimage-remove");
        let root = copies(&folder);
        let new = "0.9.0-0000000000000001";
        let used = "0.8.0-0000000000000002";
        let free = "0.8.0-0000000000000003";
        let old = "0.8.0-0000000000000004";
        let cut = format!(".copy-{}", uuid::Uuid::new_v4());
        let gone = format!(".gone-{}", uuid::Uuid::new_v4());
        for name in [new, used, free, old, &cut, &gone, "photos"] {
            fs::create_dir_all(root.join(name).join("usr/bin")).unwrap();
            fs::write(root.join(name).join("usr/bin/vaultime"), b"elf").unwrap();
        }
        // Copies whose lock no Vaultime holds, and one a Vaultime holds.
        for name in [used, free] {
            fs::write(root.join(name).join(APPIMAGE_COPY_USE_FILE), b"").unwrap();
        }
        // A file nothing made, and a link to a folder outside.
        fs::write(root.join("stray"), b"").unwrap();
        fs::create_dir_all(folder.join("outside")).unwrap();
        std::os::unix::fs::symlink(folder.join("outside"), root.join("link")).unwrap();
        let lock = lock_folder(&root, briefly).unwrap();
        // A Vaultime that runs from an older copy.
        let running = use_lock(&root.join(used), Lock::Shared).unwrap().unwrap();
        let mut removed: Vec<PathBuf> = remove_unused(&root, new)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        removed.sort();
        let mut expected: Vec<PathBuf> = [cut.as_str(), &gone, free, old]
            .iter()
            .map(|name| root.join(name))
            .collect();
        expected.sort();
        assert_eq!(removed, expected);
        assert_eq!(
            names(&root),
            [
                APPIMAGE_COPY_LOCK_FILE,
                used,
                new,
                "link",
                "photos",
                "stray"
            ]
        );
        assert!(folder.join("outside").is_dir());
        drop((running, lock));
    }

    #[test]
    fn names_a_start_makes() {
        let name = copy_name("0.9.0", &stamp(1, 2, 3));
        assert!(made_by_start(name.as_bytes()));
        assert!(made_by_start(
            format!(".copy-{}", uuid::Uuid::new_v4()).as_bytes()
        ));
        assert!(made_by_start(
            format!(".gone-{}", uuid::Uuid::new_v4()).as_bytes()
        ));
        for other in [
            "photos",
            ".copy-cut",
            "0.9.0-0123",
            "0.9.0-0123456789ABCDEF",
            "x0.9.0-0123456789abcdef",
            "-0123456789abcdef",
            APPIMAGE_COPY_LOCK_FILE,
        ] {
            assert!(!made_by_start(other.as_bytes()), "{other}");
        }
    }

    #[test]
    fn prepare_reuses_whole_copy() {
        let folder = crate::test_support::scratch("appimage-prepare");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let first = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert!(whole(&first.copy));
        let made = fs::metadata(&first.copy).unwrap().ino();
        let_go(first);
        let again = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert_eq!(
            fs::metadata(&again.copy).unwrap().ino(),
            made,
            "not made again"
        );
        // The copy of the version before, which no Vaultime runs from now.
        let_go(again);
        let mut notes = Vec::new();
        let newer = prepare(&appimage, &mount, &root, "0.9.1", &mut notes, briefly).unwrap();
        let name = newer.copy.file_name().unwrap().to_str().unwrap();
        assert_eq!(names(&root), [APPIMAGE_COPY_LOCK_FILE, name]);
        assert!(notes[0].starts_with("removed the copy of another AppImage at "));
        assert!(notes[1].starts_with("copied the AppImage to "));
    }

    #[test]
    fn prepare_keeps_running_copy() {
        // A Vaultime runs from the copy of the version before an update.
        let folder = crate::test_support::scratch("appimage-running");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let running = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        let newer = prepare(&appimage, &mount, &root, "0.9.1", &mut Vec::new(), briefly).unwrap();
        assert!(whole(&running.copy));
        assert_ne!(running.copy, newer.copy);
    }

    #[test]
    fn replaces_copy_cut_short() {
        let folder = crate::test_support::scratch("appimage-cut");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let first = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        let copy = first.copy.clone();
        let_go(first);
        fs::remove_file(copy.join(APPIMAGE_COPY_MANIFEST_FILE)).unwrap();
        let again = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert_eq!(again.copy, copy);
        assert!(whole(&copy));
        // One a Vaultime still runs from stays, and this start runs from the mount.
        fs::remove_file(copy.join(APPIMAGE_COPY_MANIFEST_FILE)).unwrap();
        let error =
            prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap_err();
        assert!(error.to_string().contains("no whole copy"), "{error}");
        let_go(again);
    }

    #[test]
    fn falls_back_without_copy() {
        let folder = crate::test_support::scratch("appimage-fallback");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        // A data folder that cannot hold one.
        let blocked = folder.join("file");
        fs::write(&blocked, b"").unwrap();
        let error = copies_folder(&blocked.join(APPIMAGE_COPY_FOLDER), &folder).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotADirectory, "{error}");
        // Another start that still copies.
        let root = copies(&folder);
        let other = lock_folder(&root, briefly).unwrap();
        let mut asked = 0;
        let error = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), |_| {
            asked += 1;
            asked < 3
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(asked, 3, "asked at each look");
        drop(other);
        // A mount that went.
        fs::remove_dir_all(&mount).unwrap();
        assert!(prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).is_err());
        assert_eq!(names(&root), [APPIMAGE_COPY_LOCK_FILE], "nothing half made");
    }

    #[test]
    fn copies_folder_is_own() {
        let folder = crate::test_support::scratch("appimage-rights");
        let root = folder.join("data").join(APPIMAGE_COPY_FOLDER);
        let made = copies_folder(&root, &folder).unwrap();
        assert_eq!(fs::metadata(&made).unwrap().mode() & RIGHTS, OWNER_RIGHTS);
        // Opened to others later, so what it holds may come from anyone.
        fs::set_permissions(&root, Permissions::from_mode(0o755)).unwrap();
        let error = copies_folder(&root, &folder).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            fs::metadata(&root).unwrap().mode() & RIGHTS,
            0o755,
            "left as it is"
        );
        // One another user holds.
        fs::set_permissions(&root, Permissions::from_mode(OWNER_RIGHTS)).unwrap();
        assert!(alone(&root, me()).unwrap());
        assert!(!alone(&root, me().wrapping_add(1)).unwrap());
    }

    #[test]
    fn path_checks_every_folder() {
        let (folder, data) = folder_with("appimage-path", 0o755);
        let root = data.join("app/appimage");
        assert_eq!(
            checked_path(&root, &folder, me(), true).unwrap(),
            fs::canonicalize(&root).unwrap()
        );
        assert_eq!(
            fs::metadata(data.join("app")).unwrap().mode() & RIGHTS,
            0o700
        );
        for (mode, why) in [
            (0o777, "others may write"),
            (0o1777, "others may make entries"),
        ] {
            fs::set_permissions(&data, Permissions::from_mode(mode)).unwrap();
            let error = checked_path(&root, &folder, me(), false).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{why}");
        }
        fs::set_permissions(&data, Permissions::from_mode(0o755)).unwrap();
        // A folder of another user, which root makes so, and for anyone
        // else the test's folders are another user's.
        let user = if me() == ROOT {
            std::os::unix::fs::chown(&data, Some(me().wrapping_add(1)), None).unwrap();
            me()
        } else {
            me().wrapping_add(1)
        };
        let error = checked_path(&root, &folder, user, false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "another's");
        assert_eq!(
            checked_path(Path::new("data/app"), &folder, me(), false)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn path_follows_checked_links() {
        let (folder, data) = folder_with("appimage-links", 0o755);
        fs::create_dir_all(folder.join("disk/app")).unwrap();
        // The data folder moved to another disk, by a link in a checked folder.
        std::os::unix::fs::symlink("../disk/app", data.join("app")).unwrap();
        let root = data.join("app/appimage");
        let real = checked_path(&root, &folder, me(), true).unwrap();
        assert_eq!(
            real,
            fs::canonicalize(folder.join("disk/app/appimage")).unwrap()
        );
        // The folder it leads to is checked as well.
        fs::set_permissions(folder.join("disk"), Permissions::from_mode(0o777)).unwrap();
        let error = checked_path(&root, &folder, me(), false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        // A link that leads to itself.
        std::os::unix::fs::symlink("loop", data.join("loop")).unwrap();
        let error = checked_path(&data.join("loop/appimage"), &folder, me(), false).unwrap_err();
        assert!(error.to_string().contains("links"), "{error}");
    }

    #[test]
    fn group_writes_only_own() {
        assert!(!shared_writes(0o755, || false));
        assert!(!shared_writes(0o775, || true), "the owner's own group");
        assert!(shared_writes(0o775, || false));
        assert!(shared_writes(0o757, || true));
        assert!(shared_writes(0o1777, || true), "a sticky folder");
        let kim = b"kim".as_slice();
        assert!(group_is_own(kim, 1000, 1000, kim, &[]));
        assert!(group_is_own(kim, 1000, 1000, kim, &[kim.to_vec()]));
        assert!(!group_is_own(kim, 1000, 1000, kim, &[b"bob".to_vec()]));
        assert!(!group_is_own(kim, 1000, 1000, b"users", &[]));
        assert!(
            !group_is_own(kim, 1000, 100, kim, &[]),
            "not the user's group"
        );
        // Root's account has group 0, and no account a group of this id.
        assert!(!no_other_has(0, me().wrapping_add(1)));
        assert!(no_other_has(u32::MAX - 2, me()));
    }

    #[test]
    fn access_list_shares_group() {
        let (_folder, data) = folder_with("appimage-acl", 0o775);
        assert!(!has_access_list(&data));
        // Another user's entry, which the group bits then cap.
        let mut list = 2_u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [
            (0x01_u16, 7_u16, u32::MAX),
            (0x02, 7, me().wrapping_add(1)),
            (0x04, 7, u32::MAX),
            (0x10, 7, u32::MAX),
            (0x20, 5, u32::MAX),
        ] {
            list.extend(tag.to_le_bytes());
            list.extend(perm.to_le_bytes());
            list.extend(id.to_le_bytes());
        }
        let name = CString::new(data.as_os_str().as_bytes()).unwrap();
        // SAFETY: two strings that end in a zero byte and the value's bytes.
        let set = unsafe {
            libc::lsetxattr(
                name.as_ptr(),
                ACCESS_LIST.as_ptr(),
                list.as_ptr().cast(),
                list.len(),
                0,
            )
        };
        if set != 0 {
            let error = io::Error::last_os_error();
            // A file system without access lists has none to check.
            assert_eq!(error.raw_os_error(), Some(libc::EOPNOTSUPP), "{error}");
            return;
        }
        assert!(has_access_list(&data));
    }

    #[test]
    fn starts_once_together() {
        // Two starts of one AppImage at once make one copy, the second
        // waiting while the first copies.
        let folder = crate::test_support::scratch("appimage-together");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        // Held until both starts wait for it, so they overlap.
        let held = lock_folder(&root, briefly).unwrap();
        let waiting = Arc::new(AtomicUsize::new(0));
        let starts: Vec<_> = (0..2)
            .map(|_| {
                let (appimage, mount, root) = (appimage.clone(), mount.clone(), root.clone());
                let waiting = Arc::clone(&waiting);
                std::thread::spawn(move || {
                    let wait = Duration::from_secs(APPIMAGE_COPY_WAIT_SECS);
                    let mut looked = false;
                    let mut notes = Vec::new();
                    let ready = prepare(&appimage, &mount, &root, "0.9.0", &mut notes, |waited| {
                        if !looked {
                            looked = true;
                            waiting.fetch_add(1, Ordering::SeqCst);
                        }
                        waited < wait
                    })
                    .unwrap();
                    (ready, notes)
                })
            })
            .collect();
        wait_until(|| waiting.load(Ordering::SeqCst) == 2);
        drop(held);
        let done: Vec<(Ready, Vec<String>)> = starts
            .into_iter()
            .map(|start| start.join().unwrap())
            .collect();
        assert_eq!(done[0].0.copy, done[1].0.copy);
        let copied = done
            .iter()
            .flat_map(|(_, notes)| notes)
            .filter(|note| note.starts_with("copied the AppImage"))
            .count();
        assert_eq!(copied, 1, "one copy made");
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            2,
            "the copy and the lock"
        );
    }

    #[test]
    fn finds_copy_it_runs_from() {
        let folder = crate::test_support::scratch("appimage-runs");
        let root = folder.join("appimage");
        let exe = Path::new("usr/bin/vaultime");
        assert_eq!(
            copy_of(&root, &root.join("0.9.0-00").join(exe)),
            None,
            "no copies yet"
        );
        fs::create_dir_all(root.join("0.9.0-00/usr/bin")).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        assert_eq!(
            copy_of(&root, &root.join("0.9.0-00").join(exe)),
            Some(root.join("0.9.0-00"))
        );
        assert_eq!(
            copy_of(&root, Path::new("/tmp/.mount_Vaulti/usr/bin/vaultime")),
            None
        );
        assert_eq!(copy_of(&root, Path::new("/usr/bin/vaultime")), None);
    }

    #[test]
    fn mount_found_through_link() {
        // TMPDIR leads through a link, the program's path never does.
        let folder = crate::test_support::scratch("appimage-link");
        let mount = folder.join("real/.mount_Vaulti");
        fs::create_dir_all(mount.join("usr/bin")).unwrap();
        std::os::unix::fs::symlink(folder.join("real"), folder.join("tmp")).unwrap();
        let appimage = appimage_file(&folder);
        let exe = fs::canonicalize(&mount).unwrap().join("usr/bin/vaultime");
        let appdir = folder.join("tmp/.mount_Vaulti");
        assert_eq!(
            appimage_of(Some(appimage.clone()), Some(&appdir), &exe),
            Some(appimage)
        );
    }

    /// Plays the part a run of the test binary was given, if any: a start,
    /// which runs the copy's `AppRun` in its place, or the copy's program,
    /// which `AppRun` runs in its place.
    fn play_role() {
        match std::env::var(CHILD_ROLE).as_deref() {
            Ok("start") => {
                let (mount, root, ready) = child_ready();
                panic!(
                    "the exec failed: {}",
                    start(ready, &mount, &root, &["copied the AppImage".into()])
                );
            }
            Ok("copy") => run_as_copy(),
            _ => {}
        }
    }

    /// Starts the image in the folder `folder` from a run of the test
    /// binary for the test `name`, whose `AppRun` runs the test binary again
    /// as the copy's program, which ends as `end` says once the test lets it,
    /// and waits for the copy's report, by line.
    fn start_copy(name: &str, folder: &Path, end: &str) -> (std::process::Child, Vec<String>) {
        let mount = folder.join("mount");
        image(&mount);
        let script = format!("#!/bin/sh\n{CHILD_ROLE}=copy exec \"${CHILD_EXE}\" \"$@\"\n");
        fs::write(mount.join(APPRUN), script).unwrap();
        appimage_file(folder);
        let exe = std::env::current_exe().unwrap();
        // Started in the mount, as from a file manager that opened it.
        let child = rerun(
            name,
            &[
                (CHILD_ROLE, OsStr::new("start")),
                (CHILD_FOLDER, folder.as_os_str()),
                (CHILD_EXE, exe.as_os_str()),
                (CHILD_END, OsStr::new(end)),
            ],
            &mount.join("usr"),
        );
        let report = folder.join("report");
        wait_until(|| report.exists());
        let report = fs::read_to_string(report).unwrap();
        (child, report.lines().map(str::to_owned).collect())
    }

    #[test]
    fn lock_stays_through_exec() {
        play_role();
        let folder = crate::test_support::scratch("appimage-exec");
        let (child, lines) = start_copy("lock_stays_through_exec", &folder, "up");
        let copy = PathBuf::from(&lines[2]);
        assert_eq!(lines[0], child.id().to_string(), "one process all along");
        assert_eq!(
            Path::new(&lines[1]),
            copy.join("usr"),
            "moved into the copy"
        );
        assert_eq!(
            copy.parent(),
            Some(
                fs::canonicalize(folder.join(APPIMAGE_COPY_FOLDER))
                    .unwrap()
                    .as_path()
            )
        );
        assert_eq!(lines[3], "false", "a program it starts has no lock");
        assert_eq!(lines[4], "true", "the steps handed over and taken out");
        assert_eq!(lines[5], "true", "the start's mark, named by the process");
        assert_eq!(lines[6], "true", "the copies' folder checked again");
        assert_eq!(lines[7], "true", "the signals to quit wait for its catch");
        assert!(
            use_lock(&copy, Lock::Alone).unwrap().is_none(),
            "the copy's program holds it"
        );
        fs::write(folder.join("go"), b"").unwrap();
        passed(&child.wait_with_output().unwrap());
        assert!(
            use_lock(&copy, Lock::Alone).unwrap().is_some(),
            "free once it ended"
        );
        assert!(
            !run_mark(&copy, child_pid(&lines)).exists(),
            "gone once it was up"
        );
    }

    /// Whether this thread holds back every signal to quit, by its status.
    fn holds_back_quit_signals() -> bool {
        let status = fs::read_to_string("/proc/thread-self/status").unwrap();
        let blocked = status
            .lines()
            .find_map(|line| line.strip_prefix("SigBlk:"))
            .unwrap();
        let mask = u64::from_str_radix(blocked.trim(), 16).unwrap();
        crate::platform::quit_signals::QUIT_SIGNALS
            .iter()
            .all(|&signal| mask & (1 << (signal - 1)) != 0)
    }

    /// The process a copy's report names.
    fn child_pid(lines: &[String]) -> u32 {
        lines[0].parse().unwrap()
    }

    #[test]
    fn killed_copy_is_checked() {
        play_role();
        let folder = crate::test_support::scratch("appimage-killed");
        let (mut child, lines) = start_copy("killed_copy_is_checked", &folder, "exit");
        let copy = PathBuf::from(&lines[2]);
        // As systemd ends what is left after its wait.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            run_mark(&copy, child_pid(&lines)).exists(),
            "left by the kill"
        );
        let root = copies(&folder);
        let appimage = folder.join("Vaultime.AppImage");
        let mut notes = Vec::new();
        let mount = folder.join("mount");
        prepare(&appimage, &mount, &root, "0.9.0", &mut notes, briefly).unwrap();
        assert!(notes[0].contains("which is whole"), "{notes:?}");
        assert!(!run_mark(&copy, child_pid(&lines)).exists());
    }

    #[test]
    fn open_folder_keeps_mark() {
        play_role();
        let folder = crate::test_support::scratch("appimage-open");
        let (child, lines) = start_copy("open_folder_keeps_mark", &folder, "open");
        let copy = PathBuf::from(&lines[2]);
        assert_eq!(lines[6], "false", "the copies' folder failed its check");
        fs::write(folder.join("go"), b"").unwrap();
        passed(&child.wait_with_output().unwrap());
        assert!(
            run_mark(&copy, child_pid(&lines)).exists(),
            "left where a start finds it"
        );
    }

    #[test]
    fn end_before_up_is_checked() {
        play_role();
        let folder = crate::test_support::scratch("appimage-early");
        let (child, lines) = start_copy("end_before_up_is_checked", &folder, "exit");
        let copy = PathBuf::from(&lines[2]);
        // As after an error it showed or a panic, which end by `exit`.
        fs::write(folder.join("go"), b"").unwrap();
        passed(&child.wait_with_output().unwrap());
        assert!(run_mark(&copy, child_pid(&lines)).exists(), "never got up");
        let root = copies(&folder);
        let mut notes = Vec::new();
        let ready = prepare(
            &folder.join("Vaultime.AppImage"),
            &folder.join("mount"),
            &root,
            "0.9.0",
            &mut notes,
            briefly,
        )
        .unwrap();
        assert!(notes[0].contains("never got up"), "{notes:?}");
        assert!(ready.again, "its own start says so");
    }

    #[test]
    fn twice_not_up_uses_mount() {
        let folder = crate::test_support::scratch("appimage-twice");
        let mount = folder.join("mount");
        image(&mount);
        let appimage = appimage_file(&folder);
        let root = copies(&folder);
        let first = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert!(!first.again);
        let copy = first.copy.clone();
        let_go(first);
        // A start that never got up, from a copy that reads whole.
        fs::write(run_mark(&copy, 1), b"").unwrap();
        let second = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert!(second.again);
        let mark = leave_mark(&second).unwrap();
        assert_eq!(fs::read(&mark).unwrap(), again_mark());
        let_go(second);
        // That one never got up either.
        for _ in 0..2 {
            let error =
                prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap_err();
            assert!(error.to_string().contains("two starts in a row"), "{error}");
        }
        // As in a boot before, which the next start of the system leaves.
        fs::write(&mark, b"again\n00000000-0000-0000-0000-000000000000").unwrap();
        let mut notes = Vec::new();
        let retried = prepare(&appimage, &mount, &root, "0.9.0", &mut notes, briefly).unwrap();
        assert!(notes[0].contains("which is whole"), "{notes:?}");
        assert!(retried.again);
        let mark = leave_mark(&retried).unwrap();
        let_go(retried);
        assert!(prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).is_err());
        assert!(mark.exists(), "until the AppImage changes");
        fs::write(&appimage, appimage_bytes(2)).unwrap();
        let newer = prepare(&appimage, &mount, &root, "0.9.0", &mut Vec::new(), briefly).unwrap();
        assert_ne!(newer.copy, copy);
        assert!(!copy.exists(), "gone with its marks");
    }

    /// What the copy's program does in `lock_stays_through_exec`: holds its
    /// copy, reports what it found and ends once the test says so.
    fn run_as_copy() -> ! {
        let copy = PathBuf::from(std::env::var_os(APPDIR).unwrap());
        let folder = child_folder();
        let root = folder.join(APPIMAGE_COPY_FOLDER);
        let end = std::env::var(CHILD_END).unwrap();
        if end == "open" {
            // As where the folder changed after the start checked it.
            fs::set_permissions(&root, Permissions::from_mode(RIGHTS)).unwrap();
        }
        let (checked, steps) = match take_copy(&root, &folder, copy.clone()) {
            Note::Copy { steps, .. } => (true, steps),
            Note::Unchecked { steps, .. } => (false, steps),
            other => panic!("{other:?}"),
        };
        let handed = steps
            .iter()
            .any(|step| *step == "the start before the exec says: copied the AppImage")
            && std::env::var_os(STEPS_VAR).is_none();
        let lock = copy.join(APPIMAGE_COPY_USE_FILE);
        let seen = Command::new("/bin/sh")
            .args(["-c", "for fd in /proc/self/fd/*; do readlink \"$fd\"; done"])
            .output()
            .unwrap();
        let inherited = String::from_utf8_lossy(&seen.stdout)
            .lines()
            .any(|line| Path::new(line) == lock);
        let marked = run_mark(&copy, std::process::id()).exists();
        let held = holds_back_quit_signals();
        let report = format!(
            "{}\n{}\n{}\n{inherited}\n{handed}\n{marked}\n{checked}\n{held}\n",
            std::process::id(),
            std::env::current_dir().unwrap().display(),
            copy.display()
        );
        fs::write(folder.join("report.part"), report).unwrap();
        fs::rename(folder.join("report.part"), folder.join("report")).unwrap();
        wait_until(|| folder.join("go").exists());
        if end != "exit" {
            copy_works();
        }
        std::process::exit(0);
    }

    #[test]
    fn failed_start_restores() {
        if std::env::var(CHILD_ROLE).as_deref() == Ok("fail") {
            let (mount, root, ready) = child_ready();
            fs::remove_file(ready.copy.join(APPRUN)).unwrap();
            let here = std::env::current_dir().unwrap();
            let copy = ready.copy.clone();
            let error = start(ready, &mount, &root, &["copied the AppImage".into()]);
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
            assert!(
                run_mark(&copy, std::process::id()).exists(),
                "the next start reads the copy"
            );
            assert_eq!(std::env::current_dir().unwrap(), here, "back in the mount");
            let mut action = MaybeUninit::<libc::sigaction>::uninit();
            // SAFETY: asks how SIGPIPE is handled, with room for the answer.
            let asked =
                unsafe { libc::sigaction(libc::SIGPIPE, std::ptr::null(), action.as_mut_ptr()) };
            assert_eq!(asked, 0);
            // SAFETY: filled, as the call succeeded.
            let handler = unsafe { action.assume_init() }.sa_sigaction;
            assert_eq!(handler, libc::SIG_IGN, "SIGPIPE ignored again");
            std::process::exit(0);
        }
        let folder = crate::test_support::scratch("appimage-restores");
        let mount = folder.join("mount");
        image(&mount);
        appimage_file(&folder);
        let child = rerun(
            "failed_start_restores",
            &[
                (CHILD_ROLE, OsStr::new("fail")),
                (CHILD_FOLDER, folder.as_os_str()),
            ],
            &mount.join("usr"),
        );
        passed(&child.wait_with_output().unwrap());
    }
}
