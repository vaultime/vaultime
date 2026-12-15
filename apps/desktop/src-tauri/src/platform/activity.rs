// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Foreground window and user idle detection.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::{info, warn};

use super::{clock, controller};
use crate::constants::SUSPEND_DETECT_MS;

/// Snapshot of activity-related platform signals.
#[derive(Debug, Clone, Copy)]
pub struct ActivitySnapshot {
    pub foreground_pid: Option<u32>,
    pub foreground_supported: bool,
    /// False on Wayland while neither the compositor nor the X server of
    /// X11 apps tells which window has the focus, see `front_process`.
    pub foreground_known: bool,
    pub idle: IdleTime,
    /// When it was taken: after the controllers and the window in front were
    /// read and right before the idle time was. The tick measures the CPU
    /// use of games after it.
    pub captured_at: Instant,
}

/// What a tick knows of when the last input came, placed when the idle time
/// was read, so a tick that waits for the database after it does not take
/// the input for more recent than it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleTime {
    /// Read at this tick: the last input came then.
    Read(Instant),
    /// The read at this tick failed or saw input to some windows only, as
    /// `XWayland` does on a Wayland desktop. The player has been idle at
    /// most since then, as that read, the last good one or later
    /// controller input tells.
    AtMost(Instant),
    /// Nothing to go by: the system reads no idle time, or no read worked
    /// yet.
    Unknown,
}

impl IdleTime {
    /// Whether the time was read at this tick.
    pub fn is_read(self) -> bool {
        matches!(self, Self::Read(_))
    }

    /// When the last input came, as far as known.
    pub fn last_input(self) -> Option<Instant> {
        match self {
            Self::Read(at) | Self::AtMost(at) => Some(at),
            Self::Unknown => None,
        }
    }
}

/// Returns the best-effort activity snapshot for the current platform.
pub fn capture_activity_snapshot() -> ActivitySnapshot {
    static READINGS: Mutex<IdleReadings> = Mutex::new(IdleReadings::new());

    let controller_idle = controller::idle_duration();
    let (foreground_pid, foreground_known) = imp::foreground();
    let captured_at = Instant::now();
    let desktop = if idle_detection_strategy() == HEURISTIC {
        DesktopIdle::Unsupported
    } else {
        match imp::idle_duration() {
            None => DesktopIdle::Failed,
            Some(idle) if imp::idle_sees_every_window() => DesktopIdle::Read(idle),
            Some(idle) => DesktopIdle::Bound(idle),
        }
    };
    ActivitySnapshot {
        foreground_pid,
        foreground_supported: foreground_detection_strategy() != HEURISTIC,
        foreground_known,
        idle: READINGS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .note(desktop, controller_idle, captured_at, clock::asleep_ms()),
        captured_at,
    }
}

/// What the desktop said of the time since the last input at one tick.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DesktopIdle {
    /// It tells none.
    Unsupported,
    Failed,
    Read(Duration),
    /// Read from input to some windows only, as `XWayland` sees it on a
    /// Wayland desktop, so the player was idle at most this long.
    Bound(Duration),
}

/// Whether the desktop's idle time stops during a sleep, as the monotonic
/// clock does on Linux and macOS. On Windows it runs on through one.
pub(crate) const IDLE_TIME_STOPS_IN_SLEEP: bool =
    cfg!(any(target_os = "linux", target_os = "macos"));

/// The last input the desktop reported, to go by while its reads fail, and
/// what tells input from before a sleep.
pub(crate) struct IdleReadings {
    /// When the last input came, by the last good reading.
    last: Option<Instant>,
    /// How long the device had slept by the last snapshot, None before one
    /// or where that does not read.
    noted: Option<i64>,
    /// Input up to this time may have come before a sleep, with how long
    /// the device had slept before it, or before the sleeps in a row
    /// without input in between. It is the first snapshot after the
    /// sleep, as the sleep fell somewhere since the one before. The
    /// monotonic clock stops in one on Linux and macOS, and controller input
    /// counts from the snapshot that collects it, so such input would pass
    /// for recent.
    before_sleep: Option<(Instant, i64)>,
    /// Whether the last read failed, so a failure is logged once.
    failing: bool,
}

impl IdleReadings {
    pub(crate) const fn new() -> Self {
        Self {
            last: None,
            noted: None,
            before_sleep: None,
            failing: false,
        }
    }

    /// What a snapshot at `now`, when the device had slept `asleep_ms`,
    /// knows from what the desktop said and from `controller`, the time
    /// since controller input.
    pub(crate) fn note(
        &mut self,
        desktop: DesktopIdle,
        controller: Option<Duration>,
        now: Instant,
        asleep_ms: Option<i64>,
    ) -> IdleTime {
        if let Some(then) = self.noted
            && asleep_ms.is_some_and(|asleep| asleep - then > SUSPEND_DETECT_MS)
        {
            // Without input since the sleep before, the last input lies
            // past both.
            let then = match self.before_sleep {
                Some((before, earlier)) if self.last.is_none_or(|last| last <= before) => earlier,
                _ => then,
            };
            self.before_sleep = Some((now, then));
        }
        self.noted = asleep_ms;
        let after_sleep = |at: &Instant| self.before_sleep.is_none_or(|(before, _)| *at > before);
        let controller = controller
            .and_then(|idle| now.checked_sub(idle))
            .filter(after_sleep);
        // A reading longer than the monotonic clock ran cannot be placed,
        // which only a clock that started at boot could see, and tells as
        // little as a failed one.
        let (read, whole) = match desktop {
            // Controller input alone cannot tell idle time where the desktop
            // reports none.
            DesktopIdle::Unsupported => return IdleTime::Unknown,
            DesktopIdle::Read(idle) => (now.checked_sub(idle), true),
            DesktopIdle::Bound(idle) => (now.checked_sub(idle), false),
            DesktopIdle::Failed => (None, false),
        };
        // Where the idle time stopped in the sleep, input from before it
        // lies at least that sleep further back.
        let read = read.map(|read| match (self.before_sleep, asleep_ms) {
            (Some((before, then)), Some(asleep)) if IDLE_TIME_STOPS_IN_SLEEP && read <= before => {
                let slept = Duration::from_millis((asleep - then).max(0).unsigned_abs());
                read.checked_sub(slept).unwrap_or(read)
            }
            _ => read,
        });
        if let Some(read) = read {
            if self.failing {
                info!("the idle time reads again");
                self.failing = false;
            }
            self.last = Some(read);
            let last_input = latest(read, controller);
            // Input it saw proves the player there, and without it the
            // game's CPU use decides, as input elsewhere is not seen.
            return if whole {
                IdleTime::Read(last_input)
            } else {
                IdleTime::AtMost(last_input)
            };
        }
        if !self.failing {
            warn!(
                "the idle time did not read, going by the last reading and the CPU use of games until it does"
            );
            self.failing = true;
        }
        match (self.last.filter(after_sleep), controller) {
            (Some(last), controller) => IdleTime::AtMost(latest(last, controller)),
            (None, Some(controller)) => IdleTime::AtMost(controller),
            (None, None) => IdleTime::Unknown,
        }
    }
}

/// What a Wayland compositor reports of the window that has the focus.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    /// No window has it, as on an empty workspace.
    Nothing,
    /// A window has it, of process `pid` where the compositor names one.
    /// `own` tells that the name is the process the window belongs to also
    /// for an X11 window, as Hyprland and Sway ask the X server for it.
    /// Where it may be an X11 window's own claim, or is none, the X server's
    /// answer goes first.
    Window { pid: Option<u32>, own: bool },
    /// A reader runs and has not reported yet, so which window has it is not
    /// told. No reader reports it.
    Pending,
}

/// The process in front and whether that is known, from `x11`, the process
/// of the X11 window in front as the X server names it, and `compositor`,
/// what the compositor reported, None where no reader fits and while the
/// compositor refuses one. On Wayland the X server knows the windows of X11 apps
/// only, and some compositors leave its window in front set or point it at
/// a window of their own once a Wayland window took the focus, so the
/// compositor decides where it reports. `x_server` tells the process of an
/// X server, which niri names for every X11 window, as they all reach it
/// through one. For those the X server's answer decides, and without one
/// the focus is unknown.
#[cfg(any(target_os = "linux", test))]
fn front_process(
    x11: Option<u32>,
    compositor: Option<Focus>,
    wayland: bool,
    x_server: impl Fn(u32) -> bool,
) -> (Option<u32>, bool) {
    match compositor {
        // While none of the X11 windows has the focus on Wayland, a
        // Wayland window has it, and which one cannot be told.
        None => (x11, x11.is_some() || !wayland),
        // The X server's window in front may be one the compositor left.
        Some(Focus::Pending) => (None, false),
        Some(Focus::Nothing) => (None, true),
        Some(Focus::Window { pid: Some(pid), .. }) if x_server(pid) => (x11, x11.is_some()),
        Some(Focus::Window { pid, own: true }) => (pid, true),
        Some(Focus::Window { pid, own: false }) => (x11.or(pid), true),
    }
}

/// The process in front and whether that is known, by `front`, unless the
/// session's lock screen is up, `locked`, which then has the focus, whatever
/// window the window manager still names.
#[cfg(any(target_os = "linux", test))]
fn unless_locked(locked: bool, front: impl FnOnce() -> (Option<u32>, bool)) -> (Option<u32>, bool) {
    if locked { (None, true) } else { front() }
}

/// Whether `window`, the X server's window in front on Wayland, is one of
/// the windows the window manager lists as its clients, `clients`, None
/// where it lists none. `KWin` since Plasma 6.5 and wlroots since 0.20
/// point it at a window of their own while a Wayland window has the focus.
#[cfg(any(target_os = "linux", test))]
fn listed_client(window: u32, clients: Option<impl IntoIterator<Item = u32>>) -> bool {
    clients.is_none_or(|clients| clients.into_iter().any(|client| client == window))
}

/// The process of the UWP app in a frame that process `frame` runs, from the
/// processes of the frame's child windows: the first one of another process.
#[cfg(any(windows, test))]
fn app_in_frame(frame: u32, children: impl IntoIterator<Item = u32>) -> Option<u32> {
    children.into_iter().find(|&pid| pid != frame)
}

/// The last input the desktop saw, or later controller input.
fn latest(desktop: Instant, controller: Option<Instant>) -> Instant {
    controller.map_or(desktop, |controller| desktop.max(controller))
}

/// Short label for the foreground detection strategy, shown in diagnostics.
pub fn foreground_detection_strategy() -> &'static str {
    imp::foreground_strategy()
}

/// Short label for the idle detection strategy, shown in diagnostics.
pub fn idle_detection_strategy() -> &'static str {
    imp::idle_strategy()
}

/// Lets go of what reading the window in front set up outside Vaultime,
/// as the script `KWin` runs for it, once tracking stops.
pub fn let_go() {
    #[cfg(target_os = "linux")]
    super::front::stop();
}

/// Starts keeping the app in front from the reports of macOS, from the app
/// in front now, once as Vaultime starts, on the main thread.
#[cfg(target_os = "macos")]
pub fn watch_front_app() {
    imp::watch_front_app();
}

const HEURISTIC: &str = "heuristic";

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    };
    use windows_sys::core::BOOL;

    /// The window class of the frame `ApplicationFrameHost` draws around
    /// the window of a UWP app.
    const APP_FRAME_CLASS: &str = "ApplicationFrameWindow";
    /// Room for the longest window class name Windows allows.
    const CLASS_NAME_UNITS: usize = 256;

    pub fn foreground_strategy() -> &'static str {
        "win32_api"
    }

    pub fn idle_strategy() -> &'static str {
        "win32_api"
    }

    pub fn idle_sees_every_window() -> bool {
        true
    }

    pub fn foreground() -> (Option<u32>, bool) {
        (foreground_pid(), true)
    }

    fn foreground_pid() -> Option<u32> {
        // SAFETY: only reads window manager state.
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return None;
        }
        let pid = window_pid(window)?;
        // A UWP app in front shows as the frame around it, which
        // `ApplicationFrameHost` runs. The app's own window is a child of it.
        if class_name(window).as_deref() == Some(APP_FRAME_CLASS) {
            return Some(super::app_in_frame(pid, child_pids(window)).unwrap_or(pid));
        }
        Some(pid)
    }

    fn window_pid(window: HWND) -> Option<u32> {
        let mut pid = 0_u32;
        // SAFETY: only reads window manager state, and `pid` outlives the call.
        unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
        (pid != 0).then_some(pid)
    }

    fn class_name(window: HWND) -> Option<String> {
        let mut name = [0_u16; CLASS_NAME_UNITS];
        // SAFETY: writes at most `CLASS_NAME_UNITS` units into `name`.
        let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), CLASS_NAME_UNITS as i32) };
        let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
        Some(String::from_utf16_lossy(&name[..length]))
    }

    /// The processes of the child windows of `window`, in their order.
    fn child_pids(window: HWND) -> Vec<u32> {
        unsafe extern "system" fn note(child: HWND, found: LPARAM) -> BOOL {
            // SAFETY: `found` is the vector `child_pids` passes, which
            // outlives the enumeration.
            let found = unsafe { &mut *(found as *mut Vec<u32>) };
            if let Some(pid) = window_pid(child) {
                found.push(pid);
            }
            1
        }
        let mut found: Vec<u32> = Vec::new();
        // SAFETY: the callback only adds to `found`, which lives through the call.
        unsafe { EnumChildWindows(window, Some(note), &raw mut found as LPARAM) };
        found
    }

    pub fn idle_duration() -> Option<Duration> {
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };

        // SAFETY: `info` is a valid LASTINPUTINFO with `cbSize` set.
        if unsafe { GetLastInputInfo(&raw mut info) } == 0 {
            return None;
        }

        // `dwTime` is a 32-bit tick count. Subtracting from the 32-bit clock with
        // wrapping keeps the result correct after the 49.7 day rollover.
        // SAFETY: GetTickCount has no preconditions.
        let now = unsafe { GetTickCount() };
        Some(Duration::from_millis(u64::from(
            now.wrapping_sub(info.dwTime),
        )))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};

    use log::{info, warn};
    use x11rb::connection::Connection;
    use x11rb::cookie::VoidCookie;
    use x11rb::errors::ReplyError;
    use x11rb::protocol::Event;
    use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
    use x11rb::protocol::screensaver::ConnectionExt as _;
    use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};
    use x11rb::rust_connection::RustConnection;

    use super::HEURISTIC;
    use crate::platform::front;

    const GNOME_IDLE_MONITOR: &str = "org.gnome.Mutter.IdleMonitor";
    const GNOME_IDLE_MONITOR_PATH: &str = "/org/gnome/Mutter/IdleMonitor/Core";

    /// The X server's answer, with the compositor's once a reader of it
    /// reported, see `front`.
    pub fn foreground_strategy() -> &'static str {
        static X11: OnceLock<bool> = OnceLock::new();
        let x11 = *X11.get_or_init(|| with_x11(|_| Ok(Some(()))).is_some());
        match (front::reporting(), x11) {
            (Some(backend), x11) => backend.label(x11),
            (None, true) => "x11",
            (None, false) => HEURISTIC,
        }
    }

    pub fn idle_strategy() -> &'static str {
        static STRATEGY: OnceLock<&'static str> = OnceLock::new();
        STRATEGY.get_or_init(|| {
            // On Wayland the X server only sees input for X11 apps, so the
            // desktop's own idle monitor is the better source.
            let strategy = if wayland_session() && gnome_idle().is_some() {
                "gnome_dbus"
            } else if wayland_session() && wayland_idle().is_some() {
                "wayland_idle"
            } else if raw_input_idle().is_some() {
                "x11_input"
            } else if with_x11(|x11| Ok(Some(x11.screensaver))) == Some(true) {
                "x11"
            } else {
                HEURISTIC
            };
            info!("idle detection: {strategy}");
            strategy
        })
    }

    pub fn foreground() -> (Option<u32>, bool) {
        super::unless_locked(front::session_locked(), || {
            let x11 = with_x11(X11::foreground_pid);
            let wayland = wayland_session();
            let compositor = if wayland { front::focus() } else { None };
            super::front_process(x11, compositor, wayland, front::is_x_server)
        })
    }

    /// Whether the idle time read sees input to every window. On Wayland
    /// the X server sees input to `XWayland` windows only.
    pub fn idle_sees_every_window() -> bool {
        !(wayland_session() && matches!(idle_strategy(), "x11_input" | "x11"))
    }

    pub fn idle_duration() -> Option<Duration> {
        match idle_strategy() {
            "gnome_dbus" => gnome_idle(),
            "wayland_idle" => wayland_idle(),
            "x11_input" => raw_input_idle().or_else(|| with_x11(X11::idle)),
            "x11" => with_x11(X11::idle),
            _ => None,
        }
    }

    fn wayland_session() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
    }

    /// A connection to the X server, on Wayland the one for X11 apps.
    struct X11 {
        connection: RustConnection,
        root: Window,
        active_window: Atom,
        client_list: Atom,
        window_pid: Atom,
        screensaver: bool,
        /// Whether the X server can name the process behind a window.
        resource: bool,
    }

    impl X11 {
        fn connect() -> Option<Self> {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            let atom = |name: &[u8]| -> Option<Atom> {
                Some(connection.intern_atom(false, name).ok()?.reply().ok()?.atom)
            };
            let active_window = atom(b"_NET_ACTIVE_WINDOW")?;
            let client_list = atom(b"_NET_CLIENT_LIST")?;
            let window_pid = atom(b"_NET_WM_PID")?;
            let screensaver = connection
                .screensaver_query_version(1, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some();
            let resource = connection
                .res_query_version(1, 2)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some();
            info!(
                "connected to the X server, screensaver extension {screensaver}, resource extension {resource}"
            );
            Some(Self {
                connection,
                root,
                active_window,
                client_list,
                window_pid,
                screensaver,
                resource,
            })
        }

        /// Reads one 32 bit value of a window property.
        fn property(
            &self,
            window: Window,
            property: Atom,
            kind: AtomEnum,
        ) -> Result<Option<u32>, ReplyError> {
            let reply = self
                .connection
                .get_property(false, window, property, kind, 0, 1)?
                .reply()?;
            Ok(reply.value32().and_then(|mut values| values.next()))
        }

        fn foreground_pid(&self) -> Result<Option<u32>, ReplyError> {
            let window = self.property(self.root, self.active_window, AtomEnum::WINDOW)?;
            match window {
                None | Some(0) => Ok(None),
                Some(window) if wayland_session() && !self.lists_client(window)? => Ok(None),
                Some(window) => {
                    if self.resource
                        && let Some(pid) = self.client_pid(window)?
                    {
                        return Ok(Some(pid));
                    }
                    self.property(window, self.window_pid, AtomEnum::CARDINAL)
                }
            }
        }

        /// Whether the window manager lists `window` as one of its clients.
        fn lists_client(&self, window: Window) -> Result<bool, ReplyError> {
            let reply = self
                .connection
                .get_property(
                    false,
                    self.root,
                    self.client_list,
                    AtomEnum::WINDOW,
                    0,
                    u32::MAX,
                )?
                .reply()?;
            Ok(super::listed_client(window, reply.value32()))
        }

        /// The process behind `window` as the X server knows it. Unlike
        /// `_NET_WM_PID` it is the id this app sees, also for games in a
        /// Flatpak sandbox, which count their own ids from 1.
        fn client_pid(&self, window: Window) -> Result<Option<u32>, ReplyError> {
            let spec = ClientIdSpec {
                client: window,
                mask: ClientIdMask::LOCAL_CLIENT_PID,
            };
            let reply = self.connection.res_query_client_ids(&[spec])?.reply()?;
            Ok(reply.ids.iter().find_map(|id| id.value.first().copied()))
        }

        fn idle(&self) -> Result<Option<Duration>, ReplyError> {
            if !self.screensaver {
                return Ok(None);
            }
            let info = self.connection.screensaver_query_info(self.root)?.reply()?;
            Ok(Some(Duration::from_millis(u64::from(
                info.ms_since_user_input,
            ))))
        }
    }

    /// Runs `read` on the X connection. A broken connection is dropped and
    /// opened again on a later call, which recovers from an X server restart.
    fn with_x11<T>(read: impl FnOnce(&X11) -> Result<Option<T>, ReplyError>) -> Option<T> {
        static CONNECTION: Mutex<Option<X11>> = Mutex::new(None);

        let mut connection = CONNECTION.lock().unwrap_or_else(PoisonError::into_inner);
        if connection.is_none() {
            *connection = X11::connect();
        }
        match read(connection.as_ref()?) {
            Ok(value) => value,
            // For example a window that closed between two requests.
            Err(ReplyError::X11Error(_)) => None,
            Err(ReplyError::ConnectionError(error)) => {
                warn!("lost the connection to the X server: {error}");
                *connection = None;
                None
            }
        }
    }

    /// Keyboard and mouse input as `XInput2` raw events, on a connection of its
    /// own. The idle counter of the screensaver extension is no help while a
    /// game runs, because SDL resets it every 30 seconds.
    struct RawInput {
        connection: RustConnection,
        root: Window,
        last_input: Mutex<Instant>,
        watching_motion: AtomicBool,
        alive: AtomicBool,
    }

    impl RawInput {
        fn connect() -> Option<Self> {
            let (connection, screen) = x11rb::connect(None).ok()?;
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
        fn start() -> Option<Arc<Self>> {
            let input = Arc::new(Self::connect()?);
            let reader = Arc::clone(&input);
            thread::Builder::new()
                .name("vaultime-x11-input".into())
                .spawn(move || reader.run())
                .ok()?;
            info!("reading X11 input events");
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

    /// Time since the last input from the raw events. A lost connection is
    /// opened again on a later call.
    fn raw_input_idle() -> Option<Duration> {
        static RAW_INPUT: Mutex<Option<Arc<RawInput>>> = Mutex::new(None);

        let mut input = RAW_INPUT.lock().unwrap_or_else(PoisonError::into_inner);
        if input
            .as_ref()
            .is_none_or(|input| !input.alive.load(Ordering::Relaxed))
        {
            *input = RawInput::start();
        }
        Some(input.as_ref()?.idle())
    }

    /// Time since the last input as the Wayland desktop reports it. A lost
    /// connection is opened again on a later call.
    fn wayland_idle() -> Option<Duration> {
        static IDLE: Mutex<Option<Arc<wayland::Idle>>> = Mutex::new(None);

        let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
        if idle.as_ref().is_none_or(|idle| !idle.is_alive()) {
            *idle = wayland::start();
        }
        idle.as_ref()?.idle_for()
    }

    /// How long the player has been away on a Wayland desktop that offers
    /// input idle notifications of `ext-idle-notify`, which see input to
    /// every window. Its plain idle notifications are left alone, as the
    /// idle inhibitor of any app holds them back, which games keep while
    /// they run so the screen stays on.
    mod wayland {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex, PoisonError};
        use std::thread;
        use std::time::{Duration, Instant};

        use log::{info, warn};
        use wayland_client::globals::{GlobalListContents, registry_queue_init};
        use wayland_client::protocol::wl_registry::{self, WlRegistry};
        use wayland_client::protocol::wl_seat::WlSeat;
        use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
        use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
            self, ExtIdleNotificationV1,
        };
        use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

        use crate::constants::WAYLAND_IDLE_STEP_MS;

        /// The first version of the notifier with input idle notifications.
        const INPUT_IDLE_VERSION: u32 = 2;

        pub(super) struct Idle {
            /// When the last input came, as of the report that the player
            /// went idle. None while the player is there.
            idle_since: Mutex<Option<Instant>>,
            alive: AtomicBool,
        }

        impl Idle {
            fn new() -> Self {
                Self {
                    idle_since: Mutex::new(None),
                    alive: AtomicBool::new(true),
                }
            }

            pub(super) fn is_alive(&self) -> bool {
                self.alive.load(Ordering::Relaxed)
            }

            pub(super) fn idle_for(&self) -> Option<Duration> {
                self.idle_at(Instant::now())
            }

            /// The time since the last input as of `now`, None once the
            /// reports stopped.
            fn idle_at(&self, now: Instant) -> Option<Duration> {
                if !self.is_alive() {
                    return None;
                }
                let since = *self
                    .idle_since
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                Some(since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since)))
            }

            /// Notes a report at `now` that the player went idle, `idled`,
            /// or came back. The desktop reports idle a step after the last
            /// input.
            fn report(&self, idled: bool, now: Instant) {
                let step = Duration::from_millis(WAYLAND_IDLE_STEP_MS.into());
                let since = idled.then(|| now.checked_sub(step).unwrap_or(now));
                *self
                    .idle_since
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = since;
            }
        }

        struct State(Arc<Idle>);

        impl Dispatch<WlRegistry, GlobalListContents> for State {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        delegate_noop!(State: ignore WlSeat);
        delegate_noop!(State: ExtIdleNotifierV1);

        impl Dispatch<ExtIdleNotificationV1, ()> for State {
            fn event(
                state: &mut Self,
                _: &ExtIdleNotificationV1,
                event: ext_idle_notification_v1::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                let idled = match event {
                    ext_idle_notification_v1::Event::Idled => true,
                    ext_idle_notification_v1::Event::Resumed => false,
                    _ => return,
                };
                state.0.report(idled, Instant::now());
            }
        }

        /// Connects and starts the thread that reads the reports. None
        /// where the desktop offers no input idle notifications.
        pub(super) fn start() -> Option<Arc<Idle>> {
            let connection = Connection::connect_to_env().ok()?;
            let (globals, mut queue) = registry_queue_init::<State>(&connection).ok()?;
            let handle = queue.handle();
            let notifier: ExtIdleNotifierV1 =
                match globals.bind(&handle, INPUT_IDLE_VERSION..=INPUT_IDLE_VERSION, ()) {
                    Ok(notifier) => notifier,
                    Err(error) => {
                        info!("the Wayland desktop reports no input idle time: {error}");
                        return None;
                    }
                };
            let seat: WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
            let idle = Arc::new(Idle::new());
            let mut state = State(Arc::clone(&idle));
            let notification =
                notifier.get_input_idle_notification(WAYLAND_IDLE_STEP_MS, &seat, &handle, ());
            queue.roundtrip(&mut state).ok()?;
            thread::Builder::new()
                .name("vaultime-wayland-idle".into())
                .spawn(move || {
                    // Held for as long as the reports come.
                    let _held = (notifier, seat, notification);
                    loop {
                        if let Err(error) = queue.blocking_dispatch(&mut state) {
                            warn!("lost the idle reports of the Wayland desktop: {error}");
                            state.0.alive.store(false, Ordering::Relaxed);
                            return;
                        }
                    }
                })
                .ok()?;
            info!("reading the idle time of the Wayland desktop");
            Some(idle)
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn reports_tell_away_and_back() {
                let idle = Idle::new();
                let start = Instant::now();
                assert_eq!(idle.idle_at(start), Some(Duration::ZERO));
                idle.report(true, start);
                let step = Duration::from_millis(WAYLAND_IDLE_STEP_MS.into());
                let later = start + Duration::from_secs(10);
                assert_eq!(idle.idle_at(later), Some(Duration::from_secs(10) + step));
                idle.report(false, later);
                assert_eq!(idle.idle_at(later), Some(Duration::ZERO));
                idle.alive.store(false, Ordering::Relaxed);
                assert_eq!(idle.idle_at(later), None, "lost reports tell nothing");
            }
        }
    }

    /// GNOME reports the time since the last input over D-Bus, on X11 and Wayland.
    fn gnome_idle() -> Option<Duration> {
        static SESSION_BUS: OnceLock<Option<zbus::blocking::Connection>> = OnceLock::new();
        let bus = SESSION_BUS
            .get_or_init(|| zbus::blocking::Connection::session().ok())
            .as_ref()?;
        let reply = bus
            .call_method(
                Some(GNOME_IDLE_MONITOR),
                GNOME_IDLE_MONITOR_PATH,
                Some(GNOME_IDLE_MONITOR),
                "GetIdletime",
                &(),
            )
            .ok()?;
        let idle_ms: u64 = reply.body().deserialize().ok()?;
        Some(Duration::from_millis(idle_ms))
    }
}

/// macOS answers both without a permission prompt, where asking System
/// Events would need the player to allow automation.
#[cfg(target_os = "macos")]
mod imp {
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
        NSWorkspaceDidActivateApplicationNotification,
    };
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use objc2_foundation::{NSNotification, NSNotificationCenter};

    /// `kCGAnyInputEventType`, which the bindings leave out.
    const ANY_INPUT: CGEventType = CGEventType(u32::MAX);

    pub fn foreground_strategy() -> &'static str {
        "macos_system"
    }

    pub fn idle_strategy() -> &'static str {
        "macos_input"
    }

    /// The process of the app in front, kept from the reports of each app
    /// that comes to the front. `AppKit` renews its own answer only when the
    /// main run loop turns, which nothing promises the tracker's thread.
    pub(super) struct FrontApp(AtomicU32);

    impl FrontApp {
        pub(super) const fn new() -> Self {
            Self(AtomicU32::new(0))
        }

        /// Keeps the app each report on `center` names, from the app
        /// `AppKit` has in front now, so a game in front as Vaultime starts
        /// counts before another app comes to the front.
        pub(super) fn watch(&'static self, center: &NSNotificationCenter) {
            let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
                // SAFETY: the center passes a notification that lives while the block runs.
                self.remember(unsafe { notification.as_ref() });
            });
            // SAFETY: the name is AppKit's own and names no object. The block
            // runs where the report is posted, the main thread for AppKit's,
            // and only keeps a number, which any thread may do.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(NSWorkspaceDidActivateApplicationNotification),
                    None,
                    None,
                    &block,
                )
            };
            // The center holds it for as long as Vaultime runs.
            std::mem::forget(observer);
            if let Some(pid) = frontmost_pid() {
                // A report that came meanwhile is newer.
                let _ = self
                    .0
                    .compare_exchange(0, pid, Ordering::Relaxed, Ordering::Relaxed);
            }
        }

        fn remember(&self, notification: &NSNotification) {
            // SAFETY: a constant of AppKit, only read.
            let key = unsafe { NSWorkspaceApplicationKey };
            let pid = notification
                .userInfo()
                .and_then(|info| info.objectForKey(key))
                .and_then(|app| app.downcast::<NSRunningApplication>().ok())
                .and_then(|app| process(&app));
            if let Some(pid) = pid {
                self.0.store(pid, Ordering::Relaxed);
            }
        }

        /// The process of the app in front, once the watch knows one.
        pub(super) fn pid(&self) -> Option<u32> {
            Some(self.0.load(Ordering::Relaxed)).filter(|&pid| pid != 0)
        }
    }

    /// The app in front for the tracker.
    static FRONT_APP: FrontApp = FrontApp::new();

    pub fn watch_front_app() {
        autoreleasepool(|_| FRONT_APP.watch(&NSWorkspace::sharedWorkspace().notificationCenter()));
    }

    pub fn idle_sees_every_window() -> bool {
        true
    }

    pub fn foreground() -> (Option<u32>, bool) {
        (foreground_pid(), true)
    }

    pub(super) fn foreground_pid() -> Option<u32> {
        // Before the watch, and in tests, which leave AppKit's own center alone.
        FRONT_APP.pid().or_else(frontmost_pid)
    }

    /// The process of the app `AppKit` has in front, as of the last turn of
    /// the main run loop.
    pub(super) fn frontmost_pid() -> Option<u32> {
        // A thread without a pool of its own would keep what AppKit hands back.
        autoreleasepool(|_| {
            let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            process(&app)
        })
    }

    /// The process of `app`, which `AppKit` gives as -1 for an app without one.
    pub(super) fn process(app: &NSRunningApplication) -> Option<u32> {
        u32::try_from(app.processIdentifier())
            .ok()
            .filter(|&pid| pid != 0)
    }

    pub fn idle_duration() -> Option<Duration> {
        let seconds = CGEventSource::seconds_since_last_event_type(
            CGEventSourceStateID::CombinedSessionState,
            ANY_INPUT,
        );
        Duration::try_from_secs_f64(seconds).ok()
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use std::time::Duration;

    use super::HEURISTIC;

    pub fn foreground_strategy() -> &'static str {
        HEURISTIC
    }

    pub fn idle_strategy() -> &'static str {
        HEURISTIC
    }

    pub fn foreground() -> (Option<u32>, bool) {
        (None, true)
    }

    pub fn idle_duration() -> Option<Duration> {
        None
    }

    pub fn idle_sees_every_window() -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the signals this desktop offers. Run it in a desktop session
    /// or under `xvfb-run` with `cargo test -- --ignored --nocapture signals`.
    #[test]
    #[ignore = "needs a desktop session"]
    fn report_activity_signals() {
        #[cfg(target_os = "linux")]
        crate::platform::front::REACH_DESKTOP.store(true, std::sync::atomic::Ordering::SeqCst);
        println!("{:?}", capture_activity_snapshot());
        // The compositor's reader, which the first snapshot starts, reports
        // a moment later.
        std::thread::sleep(Duration::from_secs(1));
        println!(
            "foreground {}, idle {}",
            foreground_detection_strategy(),
            idle_detection_strategy()
        );
        println!("{:?}", capture_activity_snapshot());
        assert_ne!(idle_detection_strategy(), HEURISTIC);
    }

    #[test]
    fn controller_input_shortens_idle_time() {
        let now = Instant::now();
        let (earlier, later) = (now.checked_sub(Duration::from_secs(60)).unwrap(), now);
        assert_eq!(latest(earlier, Some(later)), later);
        assert_eq!(latest(later, Some(earlier)), later);
        assert_eq!(latest(earlier, None), earlier);
        let mut readings = IdleReadings::new();
        let second = Some(Duration::from_secs(1));
        assert_eq!(
            readings.note(DesktopIdle::Unsupported, second, now, None),
            IdleTime::Unknown
        );
    }

    #[test]
    fn compositor_decides_wayland_front() {
        let no_x_server = |_: u32| false;
        // No reader runs or it has not reported, as on GNOME.
        assert_eq!(
            front_process(Some(7), None, true, no_x_server),
            (Some(7), true)
        );
        assert_eq!(front_process(None, None, true, no_x_server), (None, false));
        assert_eq!(front_process(None, None, false, no_x_server), (None, true));
        // A reader that has not reported yet leaves an X11 window in front
        // unknown, as the compositor may have left it there.
        assert_eq!(
            front_process(Some(7), Some(Focus::Pending), true, no_x_server),
            (None, false)
        );
        // An X11 window left in front, which the compositor knows better.
        let stale = Some(7);
        assert_eq!(
            front_process(stale, Some(Focus::Nothing), true, no_x_server),
            (None, true)
        );
        let wayland = Focus::Window {
            pid: Some(42),
            own: true,
        };
        assert_eq!(
            front_process(stale, Some(wayland), true, no_x_server),
            (Some(42), true)
        );
        // A name that may be an X11 window's own claim of its process.
        let either = Focus::Window {
            pid: Some(42),
            own: false,
        };
        assert_eq!(
            front_process(Some(7), Some(either), true, no_x_server),
            (Some(7), true)
        );
        assert_eq!(
            front_process(None, Some(either), true, no_x_server),
            (Some(42), true)
        );
        let unnamed = Focus::Window {
            pid: None,
            own: false,
        };
        assert_eq!(
            front_process(None, Some(unnamed), true, no_x_server),
            (None, true)
        );
    }

    #[test]
    fn locked_session_shows_nothing() {
        assert_eq!(unless_locked(true, || (Some(7), true)), (None, true));
        assert_eq!(unless_locked(false, || (Some(7), true)), (Some(7), true));
        assert_eq!(unless_locked(false, || (None, false)), (None, false));
    }

    #[test]
    fn own_window_is_no_client() {
        // KWin's window for no focus, which its list of clients leaves out.
        assert!(!listed_client(9, Some([3, 4])));
        assert!(listed_client(4, Some([3, 4])));
        assert!(
            listed_client(9, None::<[u32; 0]>),
            "a manager that lists none"
        );
    }

    #[test]
    fn x_server_windows_ask_x11() {
        // niri names xwayland-satellite for every X11 window.
        const SATELLITE: u32 = 900;
        let x_server = |pid: u32| pid == SATELLITE;
        let x11_window = Focus::Window {
            pid: Some(SATELLITE),
            own: true,
        };
        assert_eq!(
            front_process(Some(9), Some(x11_window), true, x_server),
            (Some(9), true)
        );
        assert_eq!(
            front_process(None, Some(x11_window), true, x_server),
            (None, false),
            "without the X server's answer the X11 window is unknown"
        );
    }

    #[test]
    fn uwp_app_is_framed_process() {
        // The process inside the frame window, not the frame host.
        assert_eq!(app_in_frame(10, [10, 42, 43]), Some(42));
        assert_eq!(app_in_frame(10, [10, 10]), None);
        assert_eq!(app_in_frame(10, []), None);
    }

    /// Put a UWP app, such as the Calculator, in front within five seconds:
    /// `cargo test -- --ignored --nocapture uwp_app_in_front`.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a UWP app in front"]
    fn reads_uwp_app_in_front() {
        std::thread::sleep(Duration::from_secs(5));
        let pid = imp::foreground().0.unwrap();
        let mut system = sysinfo::System::new().unwrap();
        system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        let name = system
            .process(sysinfo::Pid::from_u32(pid))
            .map(|process| process.name().to_string_lossy().into_owned())
            .unwrap();
        println!("in front: {name} ({pid})");
        assert!(!name.eq_ignore_ascii_case("ApplicationFrameHost.exe"));
    }

    #[test]
    fn failed_read_ages_last_reading() {
        // A failed idle read goes by the last reading, aged by the time since.
        // A device that never slept meanwhile.
        const AWAKE: Option<i64> = Some(0);
        let (minute, second) = (Duration::from_secs(60), Duration::from_secs(1));
        let mut readings = IdleReadings::new();
        // Clear of where the monotonic clock starts, at boot on Windows.
        let start = Instant::now() + minute;
        let before = |at: Instant, by: Duration| at.checked_sub(by).unwrap();
        let failed = DesktopIdle::Failed;
        assert_eq!(readings.note(failed, None, start, AWAKE), IdleTime::Unknown);
        assert_eq!(
            readings.note(failed, Some(second), start, AWAKE),
            IdleTime::AtMost(before(start, second)),
            "controller input bounds it before any reading"
        );
        assert_eq!(
            readings.note(DesktopIdle::Read(second), None, start, AWAKE),
            IdleTime::Read(before(start, second))
        );
        assert!(!readings.failing);
        let later = start + minute;
        assert_eq!(
            readings.note(failed, None, later, AWAKE),
            IdleTime::AtMost(before(start, second)),
            "the reading ages with the time since"
        );
        assert!(readings.failing);
        assert_eq!(
            readings.note(failed, Some(second), later, AWAKE),
            IdleTime::AtMost(before(later, second))
        );
        assert_eq!(
            readings.note(DesktopIdle::Read(minute), None, later, AWAKE),
            IdleTime::Read(start)
        );
        assert!(!readings.failing);
    }

    #[test]
    fn xwayland_input_only_bounds_idle() {
        let minute = Duration::from_secs(60);
        let mut readings = IdleReadings::new();
        let now = Instant::now() + minute;
        let seen = now.checked_sub(minute).unwrap();
        assert_eq!(
            readings.note(DesktopIdle::Bound(minute), None, now, None),
            IdleTime::AtMost(seen),
            "input elsewhere is not seen, so a long reading proves no absence"
        );
        assert!(!readings.failing);
        let pad = Some(Duration::from_secs(1));
        assert_eq!(
            readings.note(DesktopIdle::Bound(minute), pad, now, None),
            IdleTime::AtMost(now.checked_sub(Duration::from_secs(1)).unwrap())
        );
        assert_eq!(
            readings.note(DesktopIdle::Failed, None, now, None),
            IdleTime::AtMost(seen)
        );
    }

    #[test]
    fn input_before_sleep_proves_nothing() {
        let second = Duration::from_secs(1);
        let mut readings = IdleReadings::new();
        let start = Instant::now() + Duration::from_secs(60);
        let read_at = start.checked_sub(second).unwrap();
        readings.note(DesktopIdle::Read(second), None, start, Some(1_000));
        let later = start + Duration::from_secs(10);
        let failed = DesktopIdle::Failed;
        assert_eq!(
            readings.note(failed, None, later, Some(1_000)),
            IdleTime::AtMost(read_at)
        );
        // An hour asleep since, which the monotonic clock of Linux and
        // macOS left out, so it did not move meanwhile.
        let woke = Some(1_000 + 3_600_000);
        assert_eq!(readings.note(failed, None, later, woke), IdleTime::Unknown);
        assert_eq!(
            readings.note(failed, Some(second * 5), later + second, woke),
            IdleTime::Unknown,
            "controller input from before the sleep proves nothing either"
        );
        let after = later + second * 5;
        assert_eq!(
            readings.note(failed, Some(second), after, woke),
            IdleTime::AtMost(after.checked_sub(second).unwrap()),
            "controller input since does"
        );
        // Where no sleep clock reads, a reading ages as the clock tells.
        let mut unclocked = IdleReadings::new();
        unclocked.note(DesktopIdle::Read(second), None, start, None);
        assert_eq!(
            unclocked.note(failed, None, later, None),
            IdleTime::AtMost(read_at)
        );
    }

    #[test]
    fn sleep_since_reading_is_idle() {
        // An idle reading from before a sleep and one taken after it.
        let second = Duration::from_secs(1);
        let mut readings = IdleReadings::new();
        let start = Instant::now() + Duration::from_secs(60);
        readings.note(DesktopIdle::Read(second), None, start, Some(1_000));
        // An hour asleep with no input since, which the idle time left out
        // where it stops in a sleep.
        let later = start + second * 5;
        let read_at = start.checked_sub(second).unwrap();
        let woke = Some(1_000 + 3_600_000);
        let shown = readings.note(DesktopIdle::Read(second * 6), None, later, woke);
        let input_at = if IDLE_TIME_STOPS_IN_SLEEP {
            read_at.checked_sub(Duration::from_secs(3_600)).unwrap()
        } else {
            read_at
        };
        assert_eq!(shown, IdleTime::Read(input_at));
        // Input after the sleep reads as it is.
        let after = later + second * 5;
        assert_eq!(
            readings.note(DesktopIdle::Read(second), None, after, woke),
            IdleTime::Read(after.checked_sub(second).unwrap())
        );
    }

    /// How far the monotonic clock and the idle time run in a sleep `slept`
    /// long.
    fn run_in_sleep(slept: Duration) -> Duration {
        if IDLE_TIME_STOPS_IN_SLEEP {
            Duration::ZERO
        } else {
            slept
        }
    }

    #[test]
    fn input_right_before_sleep_is_old() {
        // Input after the last snapshot before a sleep, which the first
        // snapshot after it reads.
        let (second, hour) = (Duration::from_secs(1), Duration::from_secs(3_600));
        let mut readings = IdleReadings::new();
        let start = Instant::now() + Duration::from_secs(60);
        readings.note(DesktopIdle::Read(second), None, start, Some(1_000));
        let input = start + second * 2;
        let later = start + second * 5 + run_in_sleep(hour);
        let woke = Some(1_000 + 3_600_000);
        let input_at = if IDLE_TIME_STOPS_IN_SLEEP {
            input.checked_sub(hour).unwrap()
        } else {
            input
        };
        // The controller's input counts from the snapshot that collects it.
        let idle = later.duration_since(input);
        let shown = readings.note(DesktopIdle::Read(idle), Some(Duration::ZERO), later, woke);
        assert_eq!(shown, IdleTime::Read(input_at));
        let next = later + second * 5;
        let idle = next.duration_since(input);
        assert_eq!(
            readings.note(DesktopIdle::Read(idle), Some(second * 5), next, woke),
            IdleTime::Read(input_at),
            "nor on the snapshots after it"
        );
    }

    #[test]
    fn sleeps_without_input_add_up() {
        let (second, hour) = (Duration::from_secs(1), Duration::from_secs(3_600));
        let mut readings = IdleReadings::new();
        let start = Instant::now() + Duration::from_secs(60);
        let input = start.checked_sub(second).unwrap();
        readings.note(DesktopIdle::Read(second), None, start, Some(1_000));
        // An hour asleep, then two more without input in between.
        let woke = start + second * 5 + run_in_sleep(hour);
        let read = |now: Instant| DesktopIdle::Read(now.duration_since(input));
        readings.note(read(woke), None, woke, Some(1_000 + 3_600_000));
        let again = woke + second * 5 + run_in_sleep(hour * 2);
        let shown = readings.note(read(again), None, again, Some(1_000 + 3 * 3_600_000));
        assert_eq!(readings.before_sleep, Some((again, 1_000)));
        if IDLE_TIME_STOPS_IN_SLEEP {
            assert_eq!(shown, IdleTime::Read(input.checked_sub(hour * 3).unwrap()));
        }
    }

    /// Screensaver resets, which SDL games send every 30 seconds, must not
    /// hide that the user left. Needs an X server with `xdotool` and `xset`:
    /// `xvfb-run cargo test -- --ignored --nocapture screensaver_resets`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs an X server with xdotool and xset"]
    fn x11_idle_ignores_screensaver_resets() {
        use std::process::Command;
        use std::thread::sleep;

        let run = |program: &str, args: &[&str]| {
            assert!(Command::new(program).args(args).status().unwrap().success());
        };
        let idle = || match capture_activity_snapshot().idle {
            IdleTime::Read(at) => at.elapsed(),
            other => panic!("no reading: {other:?}"),
        };
        let settle = Duration::from_millis(500);
        let away = Duration::from_secs(3);
        assert_eq!(idle_detection_strategy(), "x11_input");

        run("xdotool", &["mousemove_relative", "20", "20"]);
        sleep(settle);
        assert!(idle() < away);

        // Games that warp the pointer and SDL's screensaver resets are no input.
        // The XWayland of a headless Weston goes down on a warp.
        sleep(away);
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            run("xdotool", &["mousemove", "10", "10"]);
        }
        run("xset", &["s", "reset"]);
        sleep(settle);
        assert!(idle() >= away);

        // The tick above turned motion back on after the first move.
        run("xdotool", &["mousemove_relative", "20", "20"]);
        sleep(settle);
        assert!(idle() < away);

        sleep(away);
        run("xdotool", &["click", "1"]);
        sleep(settle);
        assert!(idle() < away);

        sleep(away);
        run("xdotool", &["key", "shift"]);
        sleep(settle);
        assert!(idle() < away);
    }

    /// The X connections come back after the X server restarts. Needs a
    /// compositor that starts it on demand, like `weston --xwayland`, and `xdotool`:
    /// `cargo test -- --ignored --nocapture xwayland_restart`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs Weston with XWayland"]
    fn x11_input_survives_xwayland_restart() {
        use std::process::Command;
        use std::thread::sleep;

        let run = |program: &str, args: &[&str]| {
            assert!(Command::new(program).args(args).status().unwrap().success());
        };
        let idle = || match capture_activity_snapshot().idle {
            IdleTime::Read(at) => at.elapsed(),
            other => panic!("no reading: {other:?}"),
        };
        let settle = Duration::from_millis(500);
        let away = Duration::from_secs(3);
        assert_eq!(idle_detection_strategy(), "x11_input");
        idle();

        run("pkill", &["-x", "Xwayland"]);
        sleep(settle);
        assert!(idle() < away, "a new connection starts from now");

        sleep(away);
        assert!(idle() >= away);
        run("xdotool", &["key", "shift"]);
        sleep(settle);
        assert!(idle() < away, "input reaches the new connection");
    }

    /// A CI runner has a desktop session, so macOS answers both there too.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_reads_focus_and_idle() {
        // The focus is the frontmost app.
        assert!(imp::foreground_pid().is_some(), "an app is in front");
        assert!(imp::idle_duration().is_some(), "macOS counts the idle time");
    }

    /// Posts the report macOS sends when an app comes to the front on a
    /// center of the test's own. One posted on `AppKit`'s from a test thread
    /// would change the app it has in front for the other tests. The report
    /// names a running app other than the one in front, with a process, as
    /// the reports of macOS do, so it has to change what the watch keeps.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_keeps_reported_front_app() {
        // An activation report of AppKit for another app, posted here.
        use objc2::rc::Retained;
        use objc2_app_kit::{
            NSWorkspace, NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
        };
        use objc2_foundation::{NSDictionary, NSNotificationCenter};

        static FRONT: imp::FrontApp = imp::FrontApp::new();
        let center = NSNotificationCenter::new();
        FRONT.watch(&center);
        let before = FRONT.pid();
        let (app, pid) = NSWorkspace::sharedWorkspace()
            .runningApplications()
            .to_vec()
            .into_iter()
            .find_map(|app| {
                let pid = imp::process(&app).filter(|&pid| Some(pid) != before)?;
                Some((app, pid))
            })
            .expect("another app with a process runs");
        // SAFETY: a constant of AppKit, only read.
        let key = unsafe { NSWorkspaceApplicationKey };
        let info = NSDictionary::from_slices(&[key], &[&*app]);
        // SAFETY: a dictionary of objects reads as one of any objects.
        let info: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(info) };
        // SAFETY: AppKit's own name and key, with the app it names, and no object.
        unsafe {
            center.postNotificationName_object_userInfo(
                NSWorkspaceDidActivateApplicationNotification,
                None,
                Some(&info),
            );
        }
        assert_eq!(FRONT.pid(), Some(pid));
    }

    /// A game in front as Vaultime starts counts before another app comes to
    /// the front, which is when macOS reports one.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_starts_from_front_app() {
        use objc2_foundation::NSNotificationCenter;

        static FRONT: imp::FrontApp = imp::FrontApp::new();
        FRONT.watch(&NSNotificationCenter::new());
        assert!(FRONT.pid().is_some(), "an app is in front");
        assert_eq!(FRONT.pid(), imp::frontmost_pid());
    }

    #[test]
    fn snapshot_flags_match_strategies() {
        let snapshot = capture_activity_snapshot();
        assert_eq!(
            snapshot.foreground_supported,
            foreground_detection_strategy() != HEURISTIC
        );
        if idle_detection_strategy() == HEURISTIC {
            assert_eq!(snapshot.idle, IdleTime::Unknown);
        }
    }
}
