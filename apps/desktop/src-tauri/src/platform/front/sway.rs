// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sway over its IPC socket: its events of windows and workspaces tell that
//! the focus may have moved, and its tree names the window that has it,
//! with its process.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use super::Shared;
use crate::constants::{COMPOSITOR_MESSAGE_MAX_BYTES, COMPOSITOR_REQUEST_TIMEOUT};
use crate::platform::activity::Focus;

/// Names Sway's socket.
pub(super) const SOCKET_VAR: &str = "SWAYSOCK";
/// What each message starts with.
const MAGIC: &[u8; 6] = b"i3-ipc";
/// The bytes before a message's payload: the magic, its length and its type.
const HEADER_BYTES: usize = MAGIC.len() + 2 * size_of::<u32>();
/// The message types and events of Sway's IPC.
const SUBSCRIBE: u32 = 2;
const GET_TREE: u32 = 4;
const WORKSPACE_EVENT: u32 = 0x8000_0000;
const WINDOW_EVENT: u32 = 0x8000_0003;
/// The events Vaultime subscribes to.
const EVENTS: &[u8] = br#"["window","workspace"]"#;
/// Changes of a window that leave the focus where it was.
const IN_PLACE: [&str; 3] = ["title", "mark", "urgent"];
/// The tree's types of a window, tiled and floating.
const WINDOW_TYPES: [&str; 2] = ["con", "floating_con"];
/// The shell of an X11 window.
const XWAYLAND: &str = "xwayland";

/// Reports the window in front of the Sway at `socket` until it closes
/// the connection. The tree comes on a connection of its own, as events
/// may come between a request and its answer.
pub(super) fn read(socket: &Path, shared: &Arc<Shared>) -> io::Result<()> {
    let mut events = UnixStream::connect(socket)?;
    send(&mut events, SUBSCRIBE, EVENTS)?;
    match receive(&mut events)? {
        Some((SUBSCRIBE, answer)) if subscribed(&answer) => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Sway did not take the subscription",
            ));
        }
    }
    let mut requests = UnixStream::connect(socket)?;
    requests.set_read_timeout(Some(COMPOSITOR_REQUEST_TIMEOUT))?;
    requests.set_write_timeout(Some(COMPOSITOR_REQUEST_TIMEOUT))?;
    shared.report(ask(&mut requests)?);
    while let Some((kind, payload)) = receive(&mut events)? {
        if moves_focus(kind, &payload) {
            shared.report(ask(&mut requests)?);
        }
    }
    Ok(())
}

/// Sends a message of type `kind`.
fn send(stream: &mut impl Write, kind: u32, payload: &[u8]) -> io::Result<()> {
    let length = u32::try_from(payload.len())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut message = Vec::with_capacity(HEADER_BYTES + payload.len());
    message.extend_from_slice(MAGIC);
    message.extend_from_slice(&length.to_ne_bytes());
    message.extend_from_slice(&kind.to_ne_bytes());
    message.extend_from_slice(payload);
    stream.write_all(&message)
}

/// The next message, with its type, None once the stream ended between two.
fn receive(stream: &mut impl Read) -> io::Result<Option<(u32, Vec<u8>)>> {
    let mut header = [0_u8; HEADER_BYTES];
    let mut read = 0;
    while read < HEADER_BYTES {
        match stream.read(&mut header[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => read += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let (magic, rest) = header.split_at(MAGIC.len());
    if magic != MAGIC {
        return Err(invalid("Sway sent a message without its magic"));
    }
    let (length, kind) = rest.split_at(size_of::<u32>());
    let length = u32::from_ne_bytes(length.try_into().map_err(|_| invalid("short header"))?);
    let kind = u32::from_ne_bytes(kind.try_into().map_err(|_| invalid("short header"))?);
    let length = usize::try_from(length)
        .ok()
        .filter(|&length| length <= COMPOSITOR_MESSAGE_MAX_BYTES)
        .ok_or_else(|| invalid("Sway sent a message longer than Vaultime reads"))?;
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload)?;
    Ok(Some((kind, payload)))
}

/// Whether Sway's answer to the subscription says it took it.
fn subscribed(answer: &[u8]) -> bool {
    serde_json::from_slice::<Value>(answer).is_ok_and(|answer| answer["success"] == true)
}

/// Whether an event of type `kind` may have moved the focus.
fn moves_focus(kind: u32, payload: &[u8]) -> bool {
    match kind {
        WORKSPACE_EVENT => true,
        WINDOW_EVENT => serde_json::from_slice::<Value>(payload).is_ok_and(|event| {
            event["change"]
                .as_str()
                .is_none_or(|change| !IN_PLACE.contains(&change))
        }),
        _ => false,
    }
}

/// Asks Sway for its tree and finds the window in front in it.
fn ask(stream: &mut UnixStream) -> io::Result<Focus> {
    send(stream, GET_TREE, &[])?;
    match receive(stream)? {
        Some((GET_TREE, tree)) => {
            let tree: Value = serde_json::from_slice(&tree)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            Ok(focus_in(&tree))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Sway did not send its tree",
        )),
    }
}

/// The window in front in Sway's tree. No node has the focus while a panel
/// or a lock screen has the keyboard, and a workspace has it while it is
/// empty.
fn focus_in(tree: &Value) -> Focus {
    let Some(node) = focused(tree) else {
        return Focus::Nothing;
    };
    if !node["type"]
        .as_str()
        .is_some_and(|kind| WINDOW_TYPES.contains(&kind))
    {
        return Focus::Nothing;
    }
    let pid = node["pid"]
        .as_i64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|&pid| pid > 0);
    // Sway asks the X server for the process of an X11 window, and without
    // its answer the X server is asked here.
    let own = pid.is_some() || node["shell"] != XWAYLAND;
    Focus::Window { pid, own }
}

/// The node of `node` or below it that has the focus.
fn focused(node: &Value) -> Option<&Value> {
    if node["focused"] == true {
        return Some(node);
    }
    ["nodes", "floating_nodes"]
        .into_iter()
        .filter_map(|children| node[children].as_array())
        .flatten()
        .find_map(focused)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;
    use std::thread;

    use super::*;
    use crate::platform::front::Backend;
    use crate::platform::front::tests::wait_for;
    use crate::test_support::scratch;

    /// A tree with the window of `pid` focused, or the workspace without one.
    fn tree(pid: Option<i64>, shell: &str) -> Value {
        let window = serde_json::json!({
            "type": "con", "focused": pid.is_some(), "pid": pid.unwrap_or(0),
            "shell": shell, "app_id": "foot", "nodes": [], "floating_nodes": []
        });
        serde_json::json!({
            "type": "root", "focused": false, "nodes": [{
                "type": "output", "focused": false, "nodes": [{
                    "type": "workspace", "focused": pid.is_none(),
                    "nodes": if pid.is_some() { vec![window] } else { vec![] },
                    "floating_nodes": []
                }],
                "floating_nodes": []
            }],
            "floating_nodes": []
        })
    }

    /// A reader that hands out one byte at a time.
    struct Trickle<'a>(&'a [u8]);
    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let Some((&first, rest)) = self.0.split_first() else {
                return Ok(0);
            };
            buffer[0] = first;
            self.0 = rest;
            Ok(1)
        }
    }

    #[test]
    fn frames_split_across_reads() {
        let mut sent = Vec::new();
        send(&mut sent, GET_TREE, b"{}").unwrap();
        send(&mut sent, WINDOW_EVENT, br#"{"change":"focus"}"#).unwrap();
        let mut stream = Trickle(&sent);
        assert_eq!(
            receive(&mut stream).unwrap(),
            Some((GET_TREE, b"{}".to_vec()))
        );
        let (kind, payload) = receive(&mut stream).unwrap().unwrap();
        assert!(moves_focus(kind, &payload));
        assert_eq!(receive(&mut stream).unwrap(), None);
        assert!(receive(&mut &b"i3-ipc\x05"[..]).is_err(), "cut off");
        assert!(receive(&mut &b"i3-ipx\0\0\0\0\x04\0\0\0"[..]).is_err());
    }

    #[test]
    fn events_tell_focus_moves() {
        assert!(moves_focus(WINDOW_EVENT, br#"{"change":"close"}"#));
        assert!(!moves_focus(WINDOW_EVENT, br#"{"change":"title"}"#));
        assert!(moves_focus(WORKSPACE_EVENT, br#"{"change":"focus"}"#));
        assert!(!moves_focus(GET_TREE, b"{}"));
    }

    #[test]
    fn tree_names_focused_window() {
        let window = |pid| Focus::Window {
            pid: Some(pid),
            own: true,
        };
        assert_eq!(focus_in(&tree(Some(42), "xdg_shell")), window(42));
        assert_eq!(focus_in(&tree(Some(7), XWAYLAND)), window(7));
        assert_eq!(
            focus_in(&tree(Some(0), XWAYLAND)),
            Focus::Window {
                pid: None,
                own: false
            },
            "an X11 window Sway names no process of"
        );
        assert_eq!(focus_in(&tree(None, "xdg_shell")), Focus::Nothing);
        // A panel with the keyboard leaves every node unfocused.
        assert_eq!(
            focus_in(&serde_json::json!({"type": "root", "nodes": []})),
            Focus::Nothing
        );
    }

    #[test]
    fn sway_events_read_tree() {
        let folder = scratch("sway");
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("sway-ipc.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let current = Arc::new(Mutex::new(tree(Some(100), "xdg_shell")));
        let shared = Arc::new(Shared::new(Backend::Sway));
        let reader = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let ended = read(&socket, &shared);
                shared.end();
                ended
            })
        };
        let (mut sway, _) = listener.accept().unwrap();
        assert_eq!(
            receive(&mut sway).unwrap(),
            Some((SUBSCRIBE, EVENTS.to_vec()))
        );
        send(&mut sway, SUBSCRIBE, br#"{"success": true}"#).unwrap();
        let (mut trees, _) = listener.accept().unwrap();
        {
            let current = Arc::clone(&current);
            thread::spawn(move || {
                while let Ok(Some((GET_TREE, _))) = receive(&mut trees) {
                    let tree = serde_json::to_vec(&*current.lock().unwrap()).unwrap();
                    send(&mut trees, GET_TREE, &tree).unwrap();
                }
            });
        }
        let window = |pid| Focus::Window {
            pid: Some(pid),
            own: true,
        };
        wait_for(|| shared.focus() == Some(window(100)));
        *current.lock().unwrap() = tree(Some(200), XWAYLAND);
        send(&mut sway, WINDOW_EVENT, br#"{"change":"focus"}"#).unwrap();
        wait_for(|| shared.focus() == Some(window(200)));
        // The last window closed, which Sway tells by its close alone.
        *current.lock().unwrap() = tree(None, "xdg_shell");
        send(&mut sway, WINDOW_EVENT, br#"{"change":"close"}"#).unwrap();
        wait_for(|| shared.focus() == Some(Focus::Nothing));

        drop(sway);
        reader.join().unwrap().unwrap();
        assert_eq!(shared.focus(), None, "an ended reader tells nothing");
    }
}
