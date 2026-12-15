// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window in front and the player's input where gamescope runs the
//! session, as in the Steam Deck's Game Mode. gamescope keeps what has the
//! focus on the root window of its first Xwayland, the one Steam runs on:
//! the focus window, the display it lives on, and the Steam app ids of the
//! window with input focus and of the window it shows. It writes the
//! display's name with format 32, one item per byte, so only an X
//! display's name up to `:99` reads. The X server of that
//! display names the process behind the window through its resource
//! extension, which is the process this PC sees, also for a game in a
//! container that shares the PC's process ids. A game counts in front only
//! while the app with input focus is the app gamescope shows, so Steam's
//! menus or overlay over a game count as a switch away. A native Wayland
//! window leaves the focus unknown, so input decides for it as elsewhere on
//! Wayland. Idle time comes from `XInput2` raw events on gamescope's
//! displays, which see input to their X11 windows only, so it bounds idle
//! time and never reads it whole. Every reader takes a display by its name,
//! so it serves a gamescope on any display, as one that runs nested in a
//! window on the desktop, whose display the programs it runs name in their
//! `DISPLAY`, see `shown_inside`.

use std::collections::HashMap;
use std::io;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use log::{info, warn};
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use crate::constants::{GAMESCOPE_DISPLAY_NAME_MAX_BYTES, GAMESCOPE_INPUT_DISPLAYS_MAX};
use crate::platform::raw_input;

/// The focus window, an X window of the display `FOCUS_DISPLAY` names.
pub(crate) const FOCUSED_WINDOW: &str = "GAMESCOPE_FOCUSED_WINDOW";
/// The display the focus window lives on: an X display, or gamescope's own
/// Wayland display for a native Wayland window.
pub(crate) const FOCUS_DISPLAY: &str = "GAMESCOPE_FOCUS_DISPLAY";
/// The Steam app id of the window with input focus.
pub(crate) const FOCUSED_APP: &str = "GAMESCOPE_FOCUSED_APP";
/// The Steam app id of the focus window, which differs from the one with
/// input focus while Steam's menus or overlay take input over it.
pub(crate) const FOCUSED_APP_GFX: &str = "GAMESCOPE_FOCUSED_APP_GFX";
/// How Settings, Detection names the window in front read from gamescope.
pub(crate) const FOREGROUND_LABEL: &str = "gamescope";
/// How it names the idle time read from gamescope's displays.
pub(crate) const IDLE_LABEL: &str = "gamescope_input";
/// gamescope's own program, whose windows never count as a game in front.
const GAMESCOPE_PROGRAM: &str = "gamescope";

/// What gamescope's root says of the focus at one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Focus {
    /// The focus window, None while no window has the focus.
    window: Option<u32>,
    /// The X display it lives on, None for a Wayland window or a name that
    /// does not read.
    display: Option<String>,
    /// The Steam app id of the window with input focus, None where gamescope
    /// names none.
    app: Option<u32>,
    /// The Steam app id of the focus window, the same.
    gfx: Option<u32>,
}

/// What has the focus, as a tick goes by it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Front {
    /// No window, or Steam's menus or overlay over the window gamescope
    /// shows.
    Nothing,
    /// An X window, whose process the X server of its display names.
    Window { display: String, window: u32 },
    /// A window whose process cannot be told, as a native Wayland window.
    Unknown,
}

impl Focus {
    /// What has the focus. While the app with input focus is not the one
    /// gamescope shows, Steam takes the input over the game it shows.
    pub(crate) fn front(&self) -> Front {
        if self.app != self.gfx {
            return Front::Nothing;
        }
        match (self.window, &self.display) {
            (None, _) => Front::Nothing,
            (Some(window), Some(display)) => Front::Window {
                display: display.clone(),
                window,
            },
            (Some(_), None) => Front::Unknown,
        }
    }
}

/// The X display a value of `FOCUS_DISPLAY` with `format` names. gamescope
/// writes the name's bytes with format 32 and one item for each, so each
/// item holds the low half of the long Xlib read at eight times its place:
/// only the first lies within the name, and it holds an X display's whole
/// name with its end up to `:99`. A value of format 8, which a gamescope
/// that writes bytes would send, reads up to its end. Anything else, as
/// gamescope's Wayland display or a longer name, names no X display.
fn x_display_name(format: u8, value: &[u8]) -> Option<String> {
    let bytes = match format {
        8 => value.to_vec(),
        32 => {
            let first: [u8; 4] = value.get(..4)?.try_into().ok()?;
            // gamescope runs on little endian machines, as the Deck does.
            u32::from_ne_bytes(first).to_le_bytes().to_vec()
        }
        _ => return None,
    };
    let end = bytes.iter().position(|&byte| byte == 0);
    let name = match (format, end) {
        (_, Some(end)) => &bytes[..end],
        (8, None) => &bytes[..],
        // Cut off before its end.
        _ => return None,
    };
    let name = std::str::from_utf8(name).ok()?;
    is_x_display(name).then(|| name.to_owned())
}

/// Whether `name` is an X display on this machine, as `:1`.
fn is_x_display(name: &str) -> bool {
    name.strip_prefix(':')
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// gamescope's atoms on one display.
#[derive(Debug, Clone, Copy)]
struct Atoms {
    window: Atom,
    display: Atom,
    app: Atom,
    gfx: Atom,
}

/// A connection to one X display.
struct Display {
    connection: RustConnection,
    root: Window,
    /// Whether its X server names the process behind a window.
    resource: bool,
    atoms: Option<Atoms>,
}

impl Display {
    fn connect(name: &str) -> Option<Self> {
        let (connection, screen) = x11rb::connect(Some(name)).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        let resource = connection
            .res_query_version(1, 2)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some();
        Some(Self {
            connection,
            root,
            resource,
            atoms: None,
        })
    }

    fn atom(&self, name: &str) -> Result<Atom, ReplyError> {
        Ok(self
            .connection
            .intern_atom(false, name.as_bytes())?
            .reply()?
            .atom)
    }

    fn atoms(&mut self) -> Result<Atoms, ReplyError> {
        if let Some(atoms) = self.atoms {
            return Ok(atoms);
        }
        let atoms = Atoms {
            window: self.atom(FOCUSED_WINDOW)?,
            display: self.atom(FOCUS_DISPLAY)?,
            app: self.atom(FOCUSED_APP)?,
            gfx: self.atom(FOCUSED_APP_GFX)?,
        };
        self.atoms = Some(atoms);
        Ok(atoms)
    }

    /// The first value of a 32 bit property of the root, None for none or 0.
    fn cardinal(&self, property: Atom) -> Result<Option<u32>, ReplyError> {
        let reply = self
            .connection
            .get_property(false, self.root, property, AtomEnum::CARDINAL, 0, 1)?
            .reply()?;
        Ok(reply
            .value32()
            .and_then(|mut values| values.next())
            .filter(|&value| value != 0))
    }

    /// What gamescope's root says of the focus, None where the root holds
    /// no display gamescope focuses, as on any display but its first.
    fn focus(&mut self) -> Result<Option<Focus>, ReplyError> {
        let atoms = self.atoms()?;
        let display = self
            .connection
            .get_property(
                false,
                self.root,
                atoms.display,
                AtomEnum::ANY,
                0,
                GAMESCOPE_DISPLAY_NAME_MAX_BYTES.div_ceil(4),
            )?
            .reply()?;
        if display.type_ == u32::from(AtomEnum::NONE) {
            return Ok(None);
        }
        Ok(Some(Focus {
            window: self.cardinal(atoms.window)?,
            display: x_display_name(display.format, &display.value),
            app: self.cardinal(atoms.app)?,
            gfx: self.cardinal(atoms.gfx)?,
        }))
    }

    /// The process behind `window` as the X server knows it.
    fn client_pid(&self, window: Window) -> Result<Option<u32>, ReplyError> {
        if !self.resource {
            return Ok(None);
        }
        let spec = ClientIdSpec {
            client: window,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let reply = self.connection.res_query_client_ids(&[spec])?.reply()?;
        Ok(reply.ids.iter().find_map(|id| id.value.first().copied()))
    }
}

/// The connections by the name of their display.
static DISPLAYS: Mutex<Option<HashMap<String, Display>>> = Mutex::new(None);

/// Runs `read` on the connection to display `name`. A broken connection is
/// dropped and opened again on a later call.
fn with_display<T>(
    name: &str,
    read: impl FnOnce(&mut Display) -> Result<T, ReplyError>,
) -> Option<T> {
    let mut displays = DISPLAYS.lock().unwrap_or_else(PoisonError::into_inner);
    let displays = displays.get_or_insert_with(HashMap::new);
    if !displays.contains_key(name) {
        displays.insert(name.to_owned(), Display::connect(name)?);
    }
    let display = displays.get_mut(name)?;
    match read(display) {
        Ok(value) => Some(value),
        // A window that closed between two requests.
        Err(ReplyError::X11Error(_)) => None,
        Err(ReplyError::ConnectionError(error)) => {
            warn!("lost the connection to display {name}: {error}");
            displays.remove(name);
            None
        }
    }
}

/// What gamescope's root on display `name` says of the focus, None where it
/// holds none or does not answer.
pub(crate) fn focus_on(name: &str) -> Option<Focus> {
    with_display(name, Display::focus).flatten()
}

/// Whether gamescope keeps its focus on the root of display `name`, its
/// first Xwayland, on a connection of its own.
pub(crate) fn keeps_focus(name: &str) -> bool {
    Display::connect(name)
        .is_some_and(|mut display| display.focus().is_ok_and(|focus| focus.is_some()))
}

/// The display gamescope keeps its focus on where it runs this session,
/// the one `DISPLAY` names, read once.
pub(crate) fn session_display() -> Option<&'static str> {
    static SESSION: OnceLock<Option<String>> = OnceLock::new();
    SESSION
        .get_or_init(|| {
            let display = std::env::var("DISPLAY").ok()?;
            let runs = keeps_focus(&display);
            if runs {
                info!("gamescope runs this session on {display}");
            }
            runs.then_some(display)
        })
        .as_deref()
}

/// The displays whose input counts, the one gamescope keeps its focus on
/// first, then each X display it focused since, up to
/// `GAMESCOPE_INPUT_DISPLAYS_MAX`.
static INPUT_DISPLAYS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Notes that display `name` had the focus, so its input counts.
fn note_input_display(name: &str) {
    note_in(
        &mut INPUT_DISPLAYS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        name,
    );
}

/// Adds display `name` to `displays`, unless it holds it or
/// `GAMESCOPE_INPUT_DISPLAYS_MAX` already.
fn note_in(displays: &mut Vec<String>, name: &str) {
    if !displays.iter().any(|display| display == name)
        && displays.len() < GAMESCOPE_INPUT_DISPLAYS_MAX
    {
        displays.push(name.to_owned());
    }
}

/// The process in front and whether that is known, by gamescope's root on
/// display `root`. The focus is known while the root reads, but for a
/// window whose process its X server does not name.
pub(crate) fn foreground_on(root: &str) -> (Option<u32>, bool) {
    note_input_display(root);
    shown_on(root, note_input_display)
}

/// What gamescope shows inside its window where it runs nested in one on
/// the desktop: the process of the window it shows and whether that is
/// known, as `foreground_on` reads it, on the display the first of the
/// processes `inside` it names in its `DISPLAY`, as gamescope names its
/// Xwayland to the programs it runs. A display without gamescope's focus
/// on its root leaves it unknown.
pub(crate) fn shown_inside(inside: impl IntoIterator<Item = u32>) -> (Option<u32>, bool) {
    inside
        .into_iter()
        .find_map(display_of)
        .map_or((None, false), |display| shown_on(&display, |_| {}))
}

/// The process gamescope shows and whether that is known, by its root on
/// display `root`, with `seen` told the display of its focus window.
fn shown_on(root: &str, seen: impl Fn(&str)) -> (Option<u32>, bool) {
    let Some(focus) = focus_on(root) else {
        return (None, false);
    };
    match focus.front() {
        Front::Nothing => (None, true),
        Front::Unknown => (None, false),
        Front::Window { display, window } => {
            seen(&display);
            match with_display(&display, |display| display.client_pid(window)).flatten() {
                Some(pid) if !runs_gamescope(pid) => (Some(pid), true),
                _ => (None, false),
            }
        }
    }
}

/// The X display process `pid` names in its `DISPLAY`.
fn display_of(pid: u32) -> Option<String> {
    display_in(&std::fs::read(format!("/proc/{pid}/environ")).ok()?)
}

/// The X display that `environment`, its entries each ended by a zero
/// byte, names in `DISPLAY`.
fn display_in(environment: &[u8]) -> Option<String> {
    let name = environment
        .split(|&byte| byte == 0)
        .find_map(|entry| entry.strip_prefix(b"DISPLAY="))?;
    let name = std::str::from_utf8(name).ok()?;
    is_x_display(name).then(|| name.to_owned())
}

/// Whether process `pid` is gamescope itself, which shows every game it
/// runs and would count them all as in front: by its program, or by its
/// name where file capabilities keep others from reading its program, as
/// the tracker tells it.
fn runs_gamescope(pid: u32) -> bool {
    match std::fs::read_link(format!("/proc/{pid}/exe")) {
        Ok(program) => program
            .file_name()
            .is_some_and(|name| name == GAMESCOPE_PROGRAM),
        Err(_) => std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|name| names_gamescope(name.trim_end())),
    }
}

/// Whether a process's name is gamescope's, which its main thread may take
/// from one of its threads, as `gamescope-wl`.
fn names_gamescope(name: &str) -> bool {
    name.strip_prefix(GAMESCOPE_PROGRAM)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// The time since the last input on the displays whose input counts, the
/// latest of them, None while none reads.
pub(crate) fn idle() -> Option<Duration> {
    let displays = INPUT_DISPLAYS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    displays
        .iter()
        .filter_map(|display| raw_input::idle_on(Some(display)))
        .min()
}

/// Calls `on_gone` on a thread of its own once display `name` stops
/// answering, as once gamescope ended.
pub(crate) fn watch(name: &str, on_gone: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let (connection, _) = x11rb::connect(Some(name)).map_err(io::Error::other)?;
    let name = name.to_owned();
    thread::Builder::new()
        .name("vaultime-gamescope".into())
        .spawn(move || {
            loop {
                // No events are asked for, so this returns once the
                // connection ends.
                if let Err(error) = connection.wait_for_event() {
                    warn!("display {name} stopped answering: {error}");
                    on_gone();
                    return;
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use x11rb::protocol::xproto::{CreateWindowAux, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    use super::*;

    /// The Steam app id gamescope gives Steam's own windows.
    const STEAM: u32 = 769;
    /// A game's Steam app id.
    const GAME: u32 = 1_245_620;

    /// Gamescope's value of `FOCUS_DISPLAY` for `name` as it writes it: one
    /// item for each byte and its end, each the low half of a long read at
    /// eight times its place, past the name's end from the second on.
    fn as_gamescope_writes(name: &str) -> Vec<u32> {
        let mut memory = name.as_bytes().to_vec();
        memory.push(0);
        let items = memory.len();
        // What lies past the name in gamescope's memory.
        memory.resize(items * 8, 0xA5);
        (0..items)
            .map(|item| {
                let low: [u8; 4] = memory[item * 8..item * 8 + 4].try_into().unwrap();
                u32::from_le_bytes(low)
            })
            .collect()
    }

    fn bytes_of(items: &[u32]) -> Vec<u8> {
        items.iter().flat_map(|item| item.to_ne_bytes()).collect()
    }

    #[test]
    fn reads_x_display_names() {
        for name in [":0", ":1", ":42"] {
            let value = bytes_of(&as_gamescope_writes(name));
            assert_eq!(x_display_name(32, &value).as_deref(), Some(name));
            assert_eq!(x_display_name(8, b":1\0").as_deref(), Some(":1"));
        }
        assert_eq!(x_display_name(8, b":12").as_deref(), Some(":12"));
    }

    #[test]
    fn wayland_display_names_none() {
        // gamescope's own Wayland display, for a native Wayland window.
        let value = bytes_of(&as_gamescope_writes("gamescope-0"));
        assert_eq!(x_display_name(32, &value), None);
        assert_eq!(x_display_name(8, b"gamescope-0\0"), None);
        // A display past :99 does not fit the first item with its end.
        assert_eq!(
            x_display_name(32, &bytes_of(&as_gamescope_writes(":100"))),
            None
        );
        assert_eq!(x_display_name(32, &[]), None);
        assert_eq!(x_display_name(16, b":1\0\0"), None);
        assert_eq!(x_display_name(8, b":\0"), None);
        assert_eq!(x_display_name(8, b":1.0\0"), None);
    }

    fn focus(window: Option<u32>, display: Option<&str>, app: u32, gfx: u32) -> Focus {
        Focus {
            window,
            display: display.map(str::to_owned),
            app: Some(app),
            gfx: Some(gfx),
        }
    }

    #[test]
    fn steam_over_game_is_nothing() {
        let game = focus(Some(5), Some(":1"), GAME, GAME);
        assert_eq!(
            game.front(),
            Front::Window {
                display: ":1".into(),
                window: 5
            }
        );
        // The Quick Access menu or the overlay over the game.
        assert_eq!(
            focus(Some(5), Some(":1"), STEAM, GAME).front(),
            Front::Nothing
        );
        // Steam's own window in front is a window like any other.
        assert_eq!(
            focus(Some(3), Some(":0"), STEAM, STEAM).front(),
            Front::Window {
                display: ":0".into(),
                window: 3
            }
        );
    }

    #[test]
    fn front_without_window_or_display() {
        assert_eq!(focus(None, Some(":0"), GAME, GAME).front(), Front::Nothing);
        // A native Wayland window.
        assert_eq!(focus(Some(9), None, GAME, GAME).front(), Front::Unknown);
        // A gamescope that names no app ids decides by the window alone.
        let plain = Focus {
            window: Some(9),
            display: Some(":1".into()),
            app: None,
            gfx: None,
        };
        assert!(matches!(plain.front(), Front::Window { window: 9, .. }));
        let no_input = Focus {
            app: None,
            ..focus(Some(9), Some(":1"), GAME, GAME)
        };
        assert_eq!(no_input.front(), Front::Nothing);
    }

    #[test]
    fn display_names_check() {
        assert!(is_x_display(":0"));
        assert!(is_x_display(":10"));
        assert!(!is_x_display(":"));
        assert!(!is_x_display("0"));
        assert!(!is_x_display(":1x"));
        assert!(!is_x_display("host:0"));
    }

    #[test]
    fn reads_display_from_environment() {
        let environment = b"WAYLAND_DISPLAY=wayland-0\0GAMESCOPE_WAYLAND_DISPLAY=gamescope-0\0DISPLAY=:2\0HOME=/home/deck\0";
        assert_eq!(display_in(environment).as_deref(), Some(":2"));
        assert_eq!(display_in(b"DISPLAY=host:0\0"), None, "a remote display");
        assert_eq!(display_in(b"XDISPLAY=:1\0"), None);
        assert_eq!(display_in(b""), None);
    }

    #[test]
    fn gamescope_goes_by_name() {
        assert!(names_gamescope("gamescope"));
        assert!(names_gamescope("gamescope-wl"));
        assert!(!names_gamescope("gamescopereaper"));
        assert!(!names_gamescope("steam"));
        // This test's own process, whose program reads.
        assert!(!runs_gamescope(std::process::id()));
    }

    #[test]
    fn input_displays_stay_few() {
        // A list of the test's own, as the ignored tests read the shared one.
        let mut displays = Vec::new();
        for number in 0..GAMESCOPE_INPUT_DISPLAYS_MAX * 2 {
            note_in(&mut displays, &format!(":{number}"));
        }
        note_in(&mut displays, ":0");
        assert_eq!(displays.len(), GAMESCOPE_INPUT_DISPLAYS_MAX);
        assert_eq!(displays[0], ":0");
    }

    /// The display a copy of this test maps a window on.
    const CHILD_DISPLAY: &str = "VAULTIME_GAMESCOPE_TEST_DISPLAY";
    /// What that copy prints before the id of the window it mapped.
    const MAPPED: &str = "mapped window ";

    /// Maps a window on display `name`, prints its id and waits to be ended.
    fn map_window(name: &str) -> ! {
        let (connection, screen) = x11rb::connect(Some(name)).unwrap();
        let root = connection.setup().roots[screen].root;
        let window = connection.generate_id().unwrap();
        connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )
            .unwrap();
        connection.map_window(window).unwrap();
        connection.sync().unwrap();
        println!("{MAPPED}{window}");
        std::thread::sleep(Duration::from_mins(1));
        panic!("not ended");
    }

    /// Sets gamescope's atoms on the root of `display`.
    fn set_focus(display: &str, window: u32, focus_display: &[u32], app: u32, gfx: u32) {
        let (connection, screen) = x11rb::connect(Some(display)).unwrap();
        let root = connection.setup().roots[screen].root;
        let atom = |name: &str| {
            connection
                .intern_atom(false, name.as_bytes())
                .unwrap()
                .reply()
                .unwrap()
                .atom
        };
        let cardinal = AtomEnum::CARDINAL;
        for (name, value) in [
            (FOCUSED_WINDOW, window),
            (FOCUSED_APP, app),
            (FOCUSED_APP_GFX, gfx),
        ] {
            connection
                .change_property32(PropMode::REPLACE, root, atom(name), cardinal, &[value])
                .unwrap();
        }
        connection
            .change_property32(
                PropMode::REPLACE,
                root,
                atom(FOCUS_DISPLAY),
                cardinal,
                focus_display,
            )
            .unwrap();
        connection.sync().unwrap();
    }

    #[test]
    #[ignore = "needs Xvfb"]
    fn reads_focus_window_pid() {
        if let Ok(display) = std::env::var(CHILD_DISPLAY) {
            map_window(&display);
        }
        let mut xvfb = crate::test_support::Xvfb::start();
        let display = xvfb.display.clone();
        assert!(!keeps_focus(&display), "no gamescope atoms yet");
        let name = format!("{}::reads_focus_window_pid", module_path!());
        let name = name.split_once("::").unwrap().1;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                name,
                "--exact",
                "--nocapture",
                "--ignored",
                "--test-threads=1",
            ])
            .env(CHILD_DISPLAY, &display)
            // As gamescope names its display to the programs it runs.
            .env("DISPLAY", &display)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let window = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            // The test harness writes the test's name before it on the line.
            .find_map(|line| {
                line.rsplit_once(MAPPED)
                    .map(|(_, id)| id.trim().parse::<u32>().unwrap())
            })
            .expect("the copy mapped a window");
        let here = as_gamescope_writes(&display);
        set_focus(&display, window, &here, GAME, GAME);
        assert!(keeps_focus(&display));
        assert_eq!(foreground_on(&display), (Some(child.id()), true));
        // The same gamescope nested in a window, asked by what runs in it.
        assert_eq!(shown_inside([child.id()]), (Some(child.id()), true));
        // Steam's menu over the game.
        set_focus(&display, window, &here, STEAM, GAME);
        assert_eq!(foreground_on(&display), (None, true));
        assert_eq!(shown_inside([child.id()]), (None, true));
        // A native Wayland window.
        set_focus(
            &display,
            window,
            &as_gamescope_writes("gamescope-0"),
            GAME,
            GAME,
        );
        assert_eq!(foreground_on(&display), (None, false));
        let _ = child.kill();
        let _ = child.wait();
        xvfb.end();
        assert_eq!(
            foreground_on(&display),
            (None, false),
            "the display is gone"
        );
    }

    #[test]
    #[ignore = "needs Xvfb"]
    fn watch_sees_display_end() {
        let mut xvfb = crate::test_support::Xvfb::start();
        let (gone, ended) = std::sync::mpsc::channel();
        watch(&xvfb.display, move || gone.send(()).unwrap()).unwrap();
        assert!(ended.recv_timeout(Duration::from_millis(200)).is_err());
        xvfb.end();
        ended.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}
