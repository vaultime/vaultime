// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Game Mode's status for a plugin's panel, read only, on a Unix socket at
//! `$XDG_RUNTIME_DIR/vaultime/game-mode.sock`. The folder is made for this
//! account alone and refused where another account holds it, the socket
//! takes only this account's own connections, and each connection closes
//! unanswered unless the kernel names this process's own user as its
//! peer. A connection sends one JSON line and gets one back, see
//! `status::game_mode`, within `GAME_MODE_STATUS_TIMEOUT`, and a line past
//! the longest request this version answers closes it. Connections are
//! answered one after the other, so the timeout is all a reader that
//! stalls holds up the others. Nothing it asks changes anything:
//! `systemctl --user stop` ends Vaultime. The types of the answer reach
//! plugin authors through ts-rs, see `GameModeAnswer`.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use log::{debug, info, warn};

use crate::constants::{
    GAME_MODE_SOCKET_FILE, GAME_MODE_SOCKET_FOLDER, GAME_MODE_STATUS_ACCEPT_PAUSE,
    GAME_MODE_STATUS_TIMEOUT,
};
use crate::db::connection::Database;
use crate::error::Result;
use crate::status::game_mode::{self, GameModeStatus};
use crate::tracking::live::LiveSessions;

/// The rights of the folder and of the socket: its owner's alone.
const FOLDER_MODE: u32 = 0o700;
const SOCKET_MODE: u32 = 0o600;
/// The rights of others on a file, which the session's folder grants none of.
const OTHERS_MODE: u32 = 0o077;
/// The rights a mode names, without its kind.
const RIGHTS: u32 = 0o777;

/// Serves the status of the play in `database` and `live` on its socket
/// from a thread of its own.
pub(super) fn serve(database: Arc<Database>, live: Arc<LiveSessions>) -> io::Result<PathBuf> {
    let folder = folder(&runtime_dir()?)?;
    serve_in(&folder, GAME_MODE_STATUS_TIMEOUT, move || {
        read_status(&database, &live)
    })
}

/// What a reader gets: the play of this PC, with whether its key waits.
fn read_status(database: &Database, live: &LiveSessions) -> Result<GameModeStatus> {
    // A takeover makes this PC another one while Vaultime runs.
    let device_id = crate::integrity::ledger::this_device()?;
    let play = crate::status::read(database, live, &device_id, Utc::now())?;
    let key_waits = !crate::integrity::ledger::may_share()?;
    Ok(game_mode::status(play, key_waits))
}

/// The session's folder, which has to be this user's alone.
fn runtime_dir() -> io::Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
    let held = std::fs::symlink_metadata(&runtime)?;
    if !held.is_dir() || held.uid() != own_uid() || held.mode() & OTHERS_MODE != 0 {
        return Err(refused(&runtime));
    }
    Ok(runtime)
}

/// The socket's folder in `runtime`, made for this user alone, and its
/// rights narrowed where they were wider. One another user holds, or a
/// link, is refused.
fn folder(runtime: &Path) -> io::Result<PathBuf> {
    let folder = runtime.join(GAME_MODE_SOCKET_FOLDER);
    match std::fs::DirBuilder::new().mode(FOLDER_MODE).create(&folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let held = std::fs::symlink_metadata(&folder)?;
    if !holds(held.is_dir(), held.uid(), own_uid()) {
        return Err(refused(&folder));
    }
    if held.mode() & RIGHTS != FOLDER_MODE {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(FOLDER_MODE))?;
    }
    Ok(folder)
}

/// Whether a folder that `is_dir` and that user `owner` holds may hold the
/// socket of user `me`. A link is no folder here.
fn holds(is_dir: bool, owner: u32, me: u32) -> bool {
    is_dir && owner == me
}

fn refused(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} is not this user's alone", path.display()),
    )
}

/// Serves `status` on the socket in `folder`, each connection held at most
/// `timeout`, from a thread of its own.
fn serve_in(
    folder: &Path,
    timeout: Duration,
    status: impl Fn() -> Result<GameModeStatus> + Send + 'static,
) -> io::Result<PathBuf> {
    let path = folder.join(GAME_MODE_SOCKET_FILE);
    let listener = bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(SOCKET_MODE))?;
    thread::Builder::new()
        .name("vaultime-status".into())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        if let Err(error) = respond(stream, timeout, &status) {
                            debug!("a status request went unanswered: {error}");
                        }
                    }
                    Err(error) => {
                        warn!("the status socket took no connection: {error}");
                        thread::sleep(GAME_MODE_STATUS_ACCEPT_PAUSE);
                    }
                }
            }
        })?;
    info!("serving the status at {}", path.display());
    Ok(path)
}

/// Listens at `path`, in place of a socket an earlier run left there,
/// which no process answers.
fn bind(path: &Path) -> io::Result<UnixListener> {
    match UnixListener::bind(path) {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "another Vaultime serves the status",
                ));
            }
            std::fs::remove_file(path)?;
            UnixListener::bind(path)
        }
        bound => bound,
    }
}

/// Answers one connection, unless its peer is another user.
fn respond(
    mut stream: UnixStream,
    timeout: Duration,
    status: impl FnOnce() -> Result<GameModeStatus>,
) -> io::Result<()> {
    if peer_uid(&stream)? != own_uid() {
        return Ok(());
    }
    let Some(line) = read_request(&mut stream, Instant::now() + timeout)? else {
        return Ok(());
    };
    let answer = game_mode::answer(&line, status).map_err(io::Error::other)?;
    let mut line = serde_json::to_vec(&answer)?;
    line.push(b'\n');
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&line)
}

/// The request line, whole by `deadline`, as a reader that sends a byte at
/// a time would hold the others up for each. None for one past the longest
/// request or cut off.
fn read_request(stream: &mut UnixStream, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
    let mut line = vec![0; game_mode::request_max_bytes()];
    let mut filled = 0;
    while filled < line.len() {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::TimedOut, "the request came too slowly")
            })?;
        stream.set_read_timeout(Some(left))?;
        let read = match stream.read(&mut line[filled..]) {
            Ok(0) => return Ok(None),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if let Some(end) = line[filled..filled + read]
            .iter()
            .position(|&byte| byte == b'\n')
        {
            line.truncate(filled + end + 1);
            return Ok(Some(line));
        }
        filled += read;
    }
    Ok(None)
}

/// The user of the process at the other end of `stream`, as the kernel
/// knows it.
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = libc::socklen_t::try_from(size_of::<libc::ucred>())
        .map_err(|_| io::Error::other("ucred has no size a socket takes"))?;
    // SAFETY: `peer` and `length` live through the call, which fills them.
    let read = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut length,
        )
    };
    if read != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(peer.uid)
}

fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::constants::GAME_MODE_PROTOCOL_VERSION;

    /// How long a test lets a connection wait.
    const TIMEOUT: Duration = Duration::from_millis(200);

    fn sample() -> Result<GameModeStatus> {
        Ok(game_mode::status(
            crate::status::PlayStatus::default(),
            false,
        ))
    }

    /// A folder of the test's own for the socket, gone once the first
    /// drops.
    fn socket_folder(name: &str) -> (crate::test_support::Scratch, PathBuf) {
        let runtime = crate::test_support::scratch(name);
        std::fs::create_dir_all(&*runtime).unwrap();
        let folder = folder(&runtime).unwrap();
        (runtime, folder)
    }

    /// Sends `request` and reads all that comes back.
    fn ask(path: &Path, request: &[u8]) -> Vec<u8> {
        let mut stream = UnixStream::connect(path).unwrap();
        stream.set_read_timeout(Some(TIMEOUT * 10)).unwrap();
        stream.write_all(request).unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        answer
    }

    #[test]
    fn answers_one_status_line() {
        let (_runtime, folder) = socket_folder("status-line");
        let path = serve_in(&folder, TIMEOUT, sample).unwrap();
        let answer = ask(&path, b"{\"v\": 1, \"ask\": \"status\"}\n");
        assert_eq!(answer.last(), Some(&b'\n'));
        let answer: serde_json::Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(answer["v"], GAME_MODE_PROTOCOL_VERSION);
        assert_eq!(answer["status"]["running"], serde_json::json!([]));
        let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & RIGHTS;
        assert_eq!(mode(&path), SOCKET_MODE);
        assert_eq!(mode(&folder), FOLDER_MODE);
    }

    #[test]
    fn long_request_gets_nothing() {
        let (_runtime, folder) = socket_folder("status-long");
        let path = serve_in(&folder, TIMEOUT, sample).unwrap();
        let mut long = vec![b' '; game_mode::request_max_bytes()];
        long.extend_from_slice(b"{\"v\":1,\"ask\":\"status\"}\n");
        assert!(ask(&path, &long).is_empty());
    }

    #[test]
    fn dripping_request_gets_nothing() {
        let (_runtime, folder) = socket_folder("status-drip");
        let path = serve_in(&folder, TIMEOUT, sample).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.set_read_timeout(Some(TIMEOUT * 10)).unwrap();
        // Each piece well within the timeout, the whole line not.
        for piece in b"{\"v\":1,\"ask\":\"status\"}\n".chunks(5) {
            if stream.write_all(piece).is_err() {
                break;
            }
            thread::sleep(TIMEOUT / 2);
        }
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        assert!(answer.is_empty());
    }

    #[test]
    fn slow_reader_holds_nobody() {
        let (_runtime, folder) = socket_folder("status-slow");
        let path = serve_in(&folder, TIMEOUT, sample).unwrap();
        // Connected without a word.
        let _silent = UnixStream::connect(&path).unwrap();
        let asked = Instant::now();
        assert!(!ask(&path, b"{\"v\":1,\"ask\":\"status\"}\n").is_empty());
        assert!(asked.elapsed() < TIMEOUT * 5);
    }

    #[test]
    fn stale_socket_is_replaced() {
        let (_runtime, folder) = socket_folder("status-stale");
        // What a run that ended left.
        drop(UnixListener::bind(folder.join(GAME_MODE_SOCKET_FILE)).unwrap());
        let path = serve_in(&folder, TIMEOUT, sample).unwrap();
        assert!(!ask(&path, b"{\"v\":1,\"ask\":\"status\"}\n").is_empty());
        // One that still answers is left alone.
        assert!(serve_in(&folder, TIMEOUT, sample).is_err());
    }

    #[test]
    fn wide_folder_is_narrowed() {
        let runtime = crate::test_support::scratch("status-wide");
        let wide = runtime.join(GAME_MODE_SOCKET_FOLDER);
        std::fs::create_dir_all(&wide).unwrap();
        std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
        folder(&runtime).unwrap();
        assert_eq!(
            std::fs::metadata(&wide).unwrap().mode() & RIGHTS,
            FOLDER_MODE
        );
    }

    #[test]
    fn foreign_folder_is_refused() {
        assert!(holds(true, 1000, 1000));
        assert!(!holds(true, 0, 1000), "another user's folder");
        assert!(!holds(false, 1000, 1000), "a link or a file");
        // A link in the folder's place.
        let runtime = crate::test_support::scratch("status-link");
        std::fs::create_dir_all(&*runtime).unwrap();
        std::os::unix::fs::symlink("/tmp", runtime.join(GAME_MODE_SOCKET_FOLDER)).unwrap();
        assert!(folder(&runtime).is_err());
    }

    #[test]
    fn peer_is_own_user() {
        let (one, _other) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&one).unwrap(), own_uid());
    }
}
