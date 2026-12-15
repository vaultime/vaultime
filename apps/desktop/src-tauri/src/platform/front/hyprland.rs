// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hyprland 0.40 and later, over the two sockets in its folder of the
//! session: its events tell that the window in front changed, by the
//! window's address alone, and a request names that window's process.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use super::Shared;
use super::lines::{Lines, read_to_end};
use crate::constants::{COMPOSITOR_MESSAGE_MAX_BYTES, COMPOSITOR_REQUEST_TIMEOUT};
use crate::platform::activity::Focus;

/// Names the folder of the running Hyprland's sockets.
pub(super) const SIGNATURE_VAR: &str = "HYPRLAND_INSTANCE_SIGNATURE";
/// The socket of the events.
pub(super) const EVENTS: &str = ".socket2.sock";
/// The socket of the requests.
const REQUESTS: &str = ".socket.sock";
/// The event of a change of the window in front, with its address in hex
/// and empty for none.
const FOCUS_EVENT: &str = "activewindowv2>>";
/// The request for the window in front, which Hyprland answers in JSON.
const ACTIVE_WINDOW: &[u8] = b"j/activewindow";
/// What the address carries in the answer and not in the event.
const HEX_PREFIX: &str = "0x";

/// The folder of the running Hyprland's sockets in the session's folder.
pub(super) fn folder() -> io::Result<PathBuf> {
    let signature = std::env::var_os(SIGNATURE_VAR)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Hyprland names no folder"))?;
    let mut parts = Path::new(&signature).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Hyprland names its folder with a path",
        ));
    }
    Ok(super::runtime_dir()?.join("hypr").join(signature))
}

/// Reports the window in front of the Hyprland whose sockets lie in
/// `folder` until it closes its events.
pub(super) fn read(folder: &Path, shared: &Arc<Shared>) -> io::Result<()> {
    let events = UnixStream::connect(folder.join(EVENTS))?;
    let mut lines = Lines::new(events, COMPOSITOR_MESSAGE_MAX_BYTES);
    let mut front = ask(folder)?;
    shared.report(front.focus);
    while let Some(line) = lines.next_line()? {
        let Some(address) = line.strip_prefix(FOCUS_EVENT) else {
            continue;
        };
        // The same window again, as after its title changed. Events may come
        // out of order, so the answer and not the event tells the window.
        if !address.is_empty() && front.address.as_deref() == Some(address) {
            continue;
        }
        front = ask(folder)?;
        shared.report(front.focus);
    }
    Ok(())
}

/// The window in front as Hyprland names it.
#[derive(Debug, PartialEq, Eq)]
struct Front {
    focus: Focus,
    /// Its address as the events write it, None without one.
    address: Option<String>,
}

/// Asks the Hyprland whose sockets lie in `folder` for the window in front.
/// It answers on its main thread, so the request goes out at once and the
/// connection closes with the answer.
fn ask(folder: &Path) -> io::Result<Front> {
    let mut stream = UnixStream::connect(folder.join(REQUESTS))?;
    stream.set_read_timeout(Some(COMPOSITOR_REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(COMPOSITOR_REQUEST_TIMEOUT))?;
    stream.write_all(ACTIVE_WINDOW)?;
    parse_active_window(&read_to_end(&mut stream, COMPOSITOR_MESSAGE_MAX_BYTES)?)
}

/// The fields of Hyprland's answer Vaultime reads.
#[derive(Deserialize)]
struct ActiveWindow {
    address: Option<String>,
    pid: Option<i64>,
    xwayland: Option<bool>,
}

/// The window in Hyprland's answer, which is `{}` while none has the focus.
fn parse_active_window(answer: &[u8]) -> io::Result<Front> {
    let window: ActiveWindow = serde_json::from_slice(answer)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let Some(address) = window.address else {
        return Ok(Front {
            focus: Focus::Nothing,
            address: None,
        });
    };
    let pid = window
        .pid
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|&pid| pid > 0);
    // Hyprland asks the X server for the process of an X11 window, and
    // without its answer the X server is asked here.
    let own = pid.is_some() || window.xwayland == Some(false);
    let address = address.strip_prefix(HEX_PREFIX).unwrap_or(&address);
    Ok(Front {
        focus: Focus::Window { pid, own },
        address: Some(address.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;
    use crate::platform::front::Backend;
    use crate::platform::front::tests::wait_for;
    use crate::test_support::scratch;

    #[test]
    fn reads_active_window_answer() {
        assert_eq!(
            parse_active_window(b"{}").unwrap(),
            Front {
                focus: Focus::Nothing,
                address: None
            }
        );
        let window = br#"{"address": "0x55d1e0a4b2c0", "class": "foot", "title": "~", "pid": 4242, "xwayland": false}"#;
        assert_eq!(
            parse_active_window(window).unwrap(),
            Front {
                focus: Focus::Window {
                    pid: Some(4242),
                    own: true
                },
                address: Some("55d1e0a4b2c0".into())
            }
        );
        // An X11 window whose process the X server did not tell Hyprland.
        let unnamed = br#"{"address": "0x1", "pid": -1, "xwayland": true}"#;
        assert_eq!(
            parse_active_window(unnamed).unwrap().focus,
            Focus::Window {
                pid: None,
                own: false
            }
        );
        assert!(parse_active_window(b"unknown request").is_err());
    }

    #[test]
    fn hyprland_events_ask_again() {
        let folder = scratch("hyprland");
        std::fs::create_dir_all(&folder).unwrap();
        let events = UnixListener::bind(folder.join(EVENTS)).unwrap();
        let requests = UnixListener::bind(folder.join(REQUESTS)).unwrap();
        let answer = Arc::new(Mutex::new(
            br#"{"address": "0xa", "pid": 100, "xwayland": false}"#.to_vec(),
        ));
        let asked = Arc::new(AtomicUsize::new(0));
        {
            let (answer, asked) = (Arc::clone(&answer), Arc::clone(&asked));
            thread::spawn(move || {
                for stream in requests.incoming() {
                    let mut stream = stream.unwrap();
                    let mut request = vec![0; ACTIVE_WINDOW.len()];
                    stream.read_exact(&mut request).unwrap();
                    assert_eq!(request, ACTIVE_WINDOW);
                    asked.fetch_add(1, Ordering::SeqCst);
                    stream.write_all(&answer.lock().unwrap()).unwrap();
                }
            });
        }
        let shared = Arc::new(Shared::new(Backend::Hyprland));
        let reader = {
            let (folder, shared) = (folder.to_path_buf(), Arc::clone(&shared));
            thread::spawn(move || {
                let ended = read(&folder, &shared);
                shared.end();
                ended
            })
        };
        let (mut hyprland, _) = events.accept().unwrap();
        let window = |pid| Focus::Window {
            pid: Some(pid),
            own: true,
        };
        wait_for(|| shared.focus() == Some(window(100)));

        *answer.lock().unwrap() = br#"{"address": "0xb", "pid": 200, "xwayland": false}"#.to_vec();
        hyprland
            .write_all(b"activewindow>>foot,~\nactivewindowv2>>b\n")
            .unwrap();
        wait_for(|| shared.focus() == Some(window(200)));
        // A new title of the same window asks nothing.
        let before = asked.load(Ordering::SeqCst);
        hyprland
            .write_all(b"activewindowv2>>b\nworkspace>>2\n")
            .unwrap();
        *answer.lock().unwrap() = b"{}".to_vec();
        hyprland.write_all(b"activewindowv2>>\n").unwrap();
        wait_for(|| shared.focus() == Some(Focus::Nothing));
        assert_eq!(asked.load(Ordering::SeqCst), before + 1);

        // Hyprland goes: the reader ends and tells nothing.
        drop(hyprland);
        reader.join().unwrap().unwrap();
        assert_eq!(shared.focus(), None);
    }
}
