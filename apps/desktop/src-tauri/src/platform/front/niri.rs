// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! niri over its IPC socket: its event stream sends every window with its
//! process and which one has the focus, in full first and then each
//! change. X11 windows reach niri through xwayland-satellite and carry its
//! process, which hands them to the X server, see `activity`.

use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::Shared;
use super::lines::Lines;
use crate::constants::{COMPOSITOR_MESSAGE_MAX_BYTES, COMPOSITOR_REQUEST_TIMEOUT};
use crate::platform::activity::Focus;

/// Names niri's socket.
pub(super) const SOCKET_VAR: &str = "NIRI_SOCKET";
/// The request for the event stream, one line of JSON.
const EVENT_STREAM: &[u8] = b"\"EventStream\"\n";
/// The events of windows Vaultime reads.
const WINDOW_EVENTS: [&str; 4] = [
    "WindowsChanged",
    "WindowOpenedOrChanged",
    "WindowClosed",
    "WindowFocusChanged",
];

/// Reports the window in front of the niri at `socket` until it closes the
/// stream.
pub(super) fn read(socket: &Path, shared: &Arc<Shared>) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(COMPOSITOR_REQUEST_TIMEOUT))?;
    stream.write_all(EVENT_STREAM)?;
    let mut lines = Lines::new(stream, COMPOSITOR_MESSAGE_MAX_BYTES);
    let handled = lines.next_line()?.is_some_and(|answer| {
        serde_json::from_str::<Value>(&answer).is_ok_and(|answer| answer["Ok"] == "Handled")
    });
    if !handled {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "niri did not start its event stream",
        ));
    }
    let mut windows = Windows::default();
    while let Some(line) = lines.next_line()? {
        if windows.apply(&line)? {
            shared.report(windows.focus());
        }
    }
    Ok(())
}

/// A window as niri sends it, with the fields Vaultime reads.
#[derive(Deserialize)]
struct Window {
    id: u64,
    pid: Option<i32>,
    is_focused: bool,
}

/// The events of windows, as niri sends them.
#[derive(Deserialize)]
enum Event {
    WindowsChanged { windows: Vec<Window> },
    WindowOpenedOrChanged { window: Window },
    WindowClosed { id: u64 },
    WindowFocusChanged { id: Option<u64> },
}

/// The process of each window and which one has the focus, as the events
/// so far tell.
#[derive(Default)]
struct Windows {
    processes: HashMap<u64, Option<u32>>,
    focused: Option<u64>,
}

impl Windows {
    /// Takes in one event, returning whether it was one of windows.
    fn apply(&mut self, line: &str) -> io::Result<bool> {
        let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
        let event: serde_json::Map<String, Value> = serde_json::from_str(line).map_err(invalid)?;
        if !event
            .keys()
            .any(|name| WINDOW_EVENTS.contains(&name.as_str()))
        {
            return Ok(false);
        }
        let process = |window: &Window| {
            window
                .pid
                .and_then(|pid| u32::try_from(pid).ok())
                .filter(|&pid| pid > 0)
        };
        match serde_json::from_value(Value::Object(event)).map_err(invalid)? {
            Event::WindowsChanged { windows } => {
                self.processes = windows
                    .iter()
                    .map(|window| (window.id, process(window)))
                    .collect();
                self.focused = windows
                    .iter()
                    .find(|window| window.is_focused)
                    .map(|window| window.id);
            }
            // A window that took the focus may come with no event of its own
            // for the focus.
            Event::WindowOpenedOrChanged { window } => {
                self.processes.insert(window.id, process(&window));
                if window.is_focused {
                    self.focused = Some(window.id);
                } else if self.focused == Some(window.id) {
                    self.focused = None;
                }
            }
            Event::WindowClosed { id } => {
                self.processes.remove(&id);
                if self.focused == Some(id) {
                    self.focused = None;
                }
            }
            Event::WindowFocusChanged { id } => self.focused = id,
        }
        Ok(true)
    }

    fn focus(&self) -> Focus {
        match self.focused {
            None => Focus::Nothing,
            Some(id) => Focus::Window {
                pid: self.processes.get(&id).copied().flatten(),
                own: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;
    use std::thread;

    use super::*;
    use crate::platform::front::Backend;
    use crate::platform::front::tests::wait_for;
    use crate::test_support::scratch;

    fn window(pid: u32) -> Focus {
        Focus::Window {
            pid: Some(pid),
            own: true,
        }
    }

    #[test]
    fn events_track_focused_window() {
        let mut windows = Windows::default();
        assert!(
            !windows
                .apply(r#"{"WorkspacesChanged":{"workspaces":[]}}"#)
                .unwrap()
        );
        let all = r#"{"WindowsChanged":{"windows":[
            {"id":1,"title":"foot","app_id":"foot","pid":100,"workspace_id":1,"is_focused":false,"is_floating":false,"is_urgent":false},
            {"id":2,"title":null,"app_id":null,"pid":200,"workspace_id":1,"is_focused":true,"is_floating":false,"is_urgent":false}]}}"#;
        assert!(windows.apply(&all.replace('\n', "")).unwrap());
        assert_eq!(windows.focus(), window(200));
        windows.apply(r#"{"WindowFocusChanged":{"id":1}}"#).unwrap();
        assert_eq!(windows.focus(), window(100));
        // A new window that comes with the focus.
        windows
            .apply(r#"{"WindowOpenedOrChanged":{"window":{"id":3,"pid":300,"is_focused":true}}}"#)
            .unwrap();
        assert_eq!(windows.focus(), window(300));
        windows.apply(r#"{"WindowClosed":{"id":3}}"#).unwrap();
        assert_eq!(windows.focus(), Focus::Nothing);
        windows
            .apply(r#"{"WindowOpenedOrChanged":{"window":{"id":4,"pid":null,"is_focused":true}}}"#)
            .unwrap();
        assert_eq!(
            windows.focus(),
            Focus::Window {
                pid: None,
                own: true
            }
        );
        windows
            .apply(r#"{"WindowFocusChanged":{"id":null}}"#)
            .unwrap();
        assert_eq!(windows.focus(), Focus::Nothing);
        assert!(windows.apply("not json").is_err());
    }

    #[test]
    fn niri_stream_reports_focus() {
        let folder = scratch("niri");
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("niri.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let shared = Arc::new(Shared::new(Backend::Niri));
        let reader = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let ended = read(&socket, &shared);
                shared.end();
                ended
            })
        };
        let (mut niri, _) = listener.accept().unwrap();
        let mut request = String::new();
        io::BufReader::new(&niri).read_line(&mut request).unwrap();
        assert_eq!(request.as_bytes(), EVENT_STREAM);
        niri.write_all(b"{\"Ok\":\"Handled\"}\n").unwrap();
        niri.write_all(
            b"{\"WindowsChanged\":{\"windows\":[{\"id\":1,\"pid\":100,\"is_focused\":true}]}}\n",
        )
        .unwrap();
        wait_for(|| shared.focus() == Some(window(100)));
        niri.write_all(b"{\"WindowFocusChanged\":{\"id\":null}}\n")
            .unwrap();
        wait_for(|| shared.focus() == Some(Focus::Nothing));
        drop(niri);
        reader.join().unwrap().unwrap();
        assert_eq!(shared.focus(), None, "an ended reader tells nothing");
    }

    #[test]
    fn refused_stream_fails() {
        let folder = scratch("niri");
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("niri.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut niri, _) = listener.accept().unwrap();
            niri.write_all(b"{\"Err\":\"no\"}\n").unwrap();
        });
        let shared = Arc::new(Shared::new(Backend::Niri));
        assert!(read(&socket, &shared).is_err());
        server.join().unwrap();
        assert_eq!(shared.focus(), None);
    }
}
