// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keyboard, mouse and touch input as `XInput2` raw events, on a connection
//! of its own for each X display read. The idle counter of the screensaver
//! extension is no help while a game runs, because SDL resets it every 30
//! seconds.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};
use x11rb::connection::Connection;
use x11rb::cookie::VoidCookie;
use x11rb::protocol::Event;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
use x11rb::protocol::xproto::Window;
use x11rb::rust_connection::RustConnection;

struct RawInput {
    connection: RustConnection,
    root: Window,
    last_input: Mutex<Instant>,
    watching_motion: AtomicBool,
    alive: AtomicBool,
}

impl RawInput {
    fn connect(display: Option<&str>) -> Option<Self> {
        let (connection, screen) = x11rb::connect(display).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        let version = connection
            .xinput_xi_query_version(2, 2)
            .ok()?
            .reply()
            .ok()?;
        // Raw events reach every client that asks for them since XInput 2.1.
        if (version.major_version, version.minor_version) < (2, 1) {
            return None;
        }
        // The screensaver counter is the best guess until the first event.
        let idle = connection
            .screensaver_query_info(root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map_or(Duration::ZERO, |info| {
                Duration::from_millis(u64::from(info.ms_since_user_input))
            });
        let now = Instant::now();
        let input = Self {
            connection,
            root,
            last_input: Mutex::new(now.checked_sub(idle).unwrap_or(now)),
            watching_motion: AtomicBool::new(true),
            alive: AtomicBool::new(true),
        };
        input.select(true)?.check().ok()?;
        Some(input)
    }

    /// Connects and starts the thread that reads the events.
    fn start(display: Option<&str>) -> Option<Arc<Self>> {
        let input = Arc::new(Self::connect(display)?);
        let reader = Arc::clone(&input);
        thread::Builder::new()
            .name("vaultime-x11-input".into())
            .spawn(move || reader.run())
            .ok()?;
        match display {
            Some(display) => info!("reading X11 input events on {display}"),
            None => info!("reading X11 input events"),
        }
        Some(input)
    }

    fn select(&self, motion: bool) -> Option<VoidCookie<'_, RustConnection>> {
        let mut mask = XIEventMask::RAW_KEY_PRESS
            | XIEventMask::RAW_BUTTON_PRESS
            | XIEventMask::RAW_TOUCH_BEGIN;
        if motion {
            mask |= XIEventMask::RAW_MOTION;
        }
        let cookie = self
            .connection
            .xinput_xi_select_events(
                self.root,
                &[EventMask {
                    deviceid: Device::ALL.into(),
                    mask: vec![mask],
                }],
            )
            .ok()?;
        self.connection.flush().ok()?;
        self.watching_motion.store(motion, Ordering::Relaxed);
        Some(cookie)
    }

    /// Notes the time of every input until the connection ends. After a
    /// mouse move, motion is left out until the next tracking tick, so a
    /// moving mouse does not wake this thread a thousand times a second.
    fn run(&self) {
        loop {
            match self.connection.wait_for_event() {
                Ok(Event::XinputRawMotion(_)) => {
                    self.note_input();
                    // Moves already queued still arrive, so one request to stop is enough.
                    if self.watching_motion.load(Ordering::Relaxed)
                        && let Some(cookie) = self.select(false)
                    {
                        cookie.ignore_error();
                    }
                }
                Ok(
                    Event::XinputRawKeyPress(_)
                    | Event::XinputRawButtonPress(_)
                    | Event::XinputRawTouchBegin(_),
                ) => self.note_input(),
                Ok(_) => {}
                Err(error) => {
                    warn!("lost the X11 input events: {error}");
                    self.alive.store(false, Ordering::Relaxed);
                    return;
                }
            }
        }
    }

    fn note_input(&self) {
        *self
            .last_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn idle(&self) -> Duration {
        if !self.watching_motion.load(Ordering::Relaxed)
            && let Some(cookie) = self.select(true)
        {
            cookie.ignore_error();
        }
        self.last_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
    }
}

/// The readers by the display they read, None for the one `DISPLAY` names.
static READERS: Mutex<Option<HashMap<Option<String>, Arc<RawInput>>>> = Mutex::new(None);

/// Time since the last input on `display`, or on the display `DISPLAY` names
/// for None. A lost connection is opened again on a later call.
pub(crate) fn idle_on(display: Option<&str>) -> Option<Duration> {
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    let readers = readers.get_or_insert_with(HashMap::new);
    let key = display.map(str::to_owned);
    if readers
        .get(&key)
        .is_none_or(|input| !input.alive.load(Ordering::Relaxed))
    {
        match RawInput::start(display) {
            Some(input) => readers.insert(key.clone(), input),
            None => readers.remove(&key),
        };
    }
    Some(readers.get(&key)?.idle())
}
