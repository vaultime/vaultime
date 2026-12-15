// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! `KWin` of Plasma 5.27 and 6, through a script Vaultime loads into it over
//! the session bus, which calls back with the process of each window `KWin`
//! activates. Every script of `KWin` calls from the name that owns
//! `org.kde.KWin`, so a call counts only from that name and with the token
//! of the script this reader wrote. The script lies in the session's own
//! folder, which no other user may enter, until it reported.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::message::Header;
use zbus::names::{BusName, OwnedUniqueName, UniqueName, WellKnownName};

use super::Shared;
use crate::constants::{KWIN_CALL_TIMEOUT, KWIN_START_TIMEOUT, KWIN_UNLOAD_POLL, POLL_INTERVAL};
use crate::platform::activity::Focus;

/// `KWin`'s name on the session bus.
const KWIN: &str = "org.kde.KWin";
/// `KWin`'s scripting, which loads and unloads scripts.
const SCRIPTING_PATH: &str = "/Scripting";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
/// A loaded script, which runs on `run`.
const SCRIPT: &str = "org.kde.kwin.Script";
/// Where Vaultime takes the script's calls, as the script names it.
const CALLBACK_PATH: &str = "/com/vaultime/Front";
/// The plugin name of the script, one of its own for a development build,
/// so it and an installed Vaultime never unload each other's.
const PLUGIN: &str = if cfg!(debug_assertions) {
    "vaultime-front-dev"
} else {
    "vaultime-front"
};
/// Vaultime's folder for the script in the session's folder.
const SCRIPT_FOLDER: &str = "vaultime";
/// The rights on that folder and the script: its user's alone.
const FOLDER_MODE: u32 = 0o700;
const SCRIPT_MODE: u32 = 0o600;
/// The errors of a call to an object or a method that is not there.
const NOT_THERE: [&str; 3] = [
    "org.freedesktop.DBus.Error.UnknownObject",
    "org.freedesktop.DBus.Error.UnknownMethod",
    "org.freedesktop.DBus.Error.UnknownInterface",
];

/// The script, one for Plasma 5.27 and 6, which names the window by the
/// signal of each. The process goes as text, which no number type of
/// JavaScript bends, and none is empty.
const SCRIPT_SOURCE: &str = r#"// Tells Vaultime the process of each window KWin activates, nothing else.
var target = "@TARGET@";
var token = "@TOKEN@";
function report(window) {
    callDBus(target, "/com/vaultime/Front", "com.vaultime.Front", "Front", token,
        window ? String(window.pid) : "");
}
if (workspace.windowActivated) {
    workspace.windowActivated.connect(report);
    report(workspace.activeWindow);
} else {
    workspace.clientActivated.connect(report);
    report(workspace.activeClient);
}
"#;

/// Whether a reader asked `KWin` to start every script it holds, which
/// rereads its settings on its main thread and also runs scripts the player
/// left stopped, so a reader asks at most once while Vaultime runs.
static STARTED_ALL: AtomicBool = AtomicBool::new(false);

/// How a reader waits on `KWin`.
struct Pace<'a> {
    /// How long the script may take to report once `KWin` ran it.
    start_wait: Duration,
    /// How often the reader checks that `KWin` still holds the script.
    check_every: Duration,
    /// Whether a reader asked `KWin` to start every script.
    started_all: &'a AtomicBool,
}

/// Whether `KWin` runs on the session bus.
pub(super) fn runs() -> bool {
    let Ok(bus) = session() else {
        return false;
    };
    DBusProxy::new(&bus)
        .ok()
        .and_then(|dbus| dbus.name_has_owner(kwin_name()).ok())
        .unwrap_or(false)
}

fn kwin_name() -> BusName<'static> {
    BusName::WellKnown(WellKnownName::from_static_str_unchecked(KWIN))
}

fn session() -> zbus::Result<Connection> {
    zbus::blocking::connection::Builder::session()?
        .method_timeout(KWIN_CALL_TIMEOUT)
        .build()
}

/// Reports the window in front of the session's `KWin` until it leaves the
/// bus or no longer holds the script, checking as often as the tracker
/// ticks.
pub(super) fn read(shared: &Arc<Shared>) -> io::Result<()> {
    let bus = session().map_err(failed)?;
    let folder = super::runtime_dir()?.join(SCRIPT_FOLDER);
    let pace = Pace {
        start_wait: KWIN_START_TIMEOUT,
        check_every: POLL_INTERVAL,
        started_all: &STARTED_ALL,
    };
    read_through(&bus, &folder, PLUGIN, &pace, shared)
}

/// Reports the window in front of the `KWin` on `bus` through the script of
/// `plugin` written to `folder`, at `pace`, until `KWin` leaves the bus or
/// no longer holds the script.
fn read_through(
    bus: &Connection,
    folder: &Path,
    plugin: &str,
    pace: &Pace<'_>,
    shared: &Arc<Shared>,
) -> io::Result<()> {
    let dbus = DBusProxy::new(bus).map_err(failed)?;
    let owner = dbus.get_name_owner(kwin_name()).map_err(failed)?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let (started, first_report): (_, Receiver<()>) = mpsc::sync_channel(1);
    bus.object_server()
        .at(
            CALLBACK_PATH,
            Callback {
                owner: owner.clone(),
                token: token.clone(),
                shared: Arc::clone(shared),
                started: Mutex::new(Some(started)),
            },
        )
        .map_err(failed)?;
    let ended = start_script(bus, folder, plugin, &token, pace, &first_report, shared)
        .and_then(|()| until_script_ends(bus, &dbus, &owner, plugin, pace.check_every));
    unload(bus, plugin);
    let _ = bus.object_server().remove::<Callback, _>(CALLBACK_PATH);
    ended
}

/// Writes the script that calls this connection with `token`, loads it as
/// `plugin`, runs it and waits for its first report as `pace` says.
fn start_script(
    bus: &Connection,
    folder: &Path,
    plugin: &str,
    token: &str,
    pace: &Pace<'_>,
    first_report: &Receiver<()>,
    shared: &Shared,
) -> io::Result<()> {
    let target = bus
        .unique_name()
        .ok_or_else(|| io::Error::other("the session bus gave no name"))?;
    // Kept until its first report shows that KWin read it.
    let script = ScriptFile::write(folder, target, token)?;
    // One a run of this build left loaded as it ended without unloading it.
    unload(bus, plugin);
    let id = load(bus, script.path(), plugin)?;
    let (undo_bus, undo_plugin) = (bus.clone(), plugin.to_owned());
    shared.undo_on_quit(move || unload(&undo_bus, &undo_plugin));
    run(bus, id)?;
    let silent = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "the script KWin ran did not report",
        )
    };
    if first_report.recv_timeout(pace.start_wait).is_ok() {
        return Ok(());
    }
    // KWin numbers a script by how many it holds, so after one before it
    // went, another script may hold the path of this one's id and ran in
    // its place. Starting every script KWin holds runs this one too, as KWin
    // itself does whenever its settings change.
    if pace.started_all.swap(true, Ordering::SeqCst) {
        return Err(silent());
    }
    bus.call_method(Some(KWIN), SCRIPTING_PATH, Some(SCRIPTING), "start", &())
        .map_err(failed)?;
    first_report
        .recv_timeout(pace.start_wait)
        .map_err(|_| silent())
}

/// Takes the calls of the script.
struct Callback {
    owner: OwnedUniqueName,
    token: String,
    shared: Arc<Shared>,
    /// Tells the reader of the first report, once.
    started: Mutex<Option<SyncSender<()>>>,
}

#[zbus::interface(name = "com.vaultime.Front")]
impl Callback {
    /// Notes the process of the window `KWin` activated, `pid` as the script
    /// writes it.
    fn front(
        &self,
        #[zbus(header)] header: Header<'_>,
        token: &str,
        pid: &str,
    ) -> zbus::fdo::Result<()> {
        let from_kwin = header
            .sender()
            .is_some_and(|sender| sender.as_str() == self.owner.as_str());
        if !from_kwin || token != self.token {
            return Err(zbus::fdo::Error::AccessDenied(
                "only Vaultime's script in KWin reports the window in front".into(),
            ));
        }
        let focus =
            front_of(pid).ok_or_else(|| zbus::fdo::Error::InvalidArgs("no process".into()))?;
        self.shared.report(focus);
        if let Some(started) = self
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = started.try_send(());
        }
        Ok(())
    }
}

/// The window in front as the script writes its process: empty for none,
/// zero or less for a window `KWin` names no process of. Before Plasma 6.4
/// `KWin` names the process an X11 window claims.
fn front_of(pid: &str) -> Option<Focus> {
    if pid.is_empty() {
        return Some(Focus::Nothing);
    }
    let pid: i64 = pid.parse().ok()?;
    Some(Focus::Window {
        pid: u32::try_from(pid).ok().filter(|&pid| pid > 0),
        own: false,
    })
}

/// The script on disk, removed once dropped.
struct ScriptFile(PathBuf);

impl ScriptFile {
    /// Writes the script that calls `target` with `token` to a new file in
    /// `folder`, which only this user may enter.
    fn write(folder: &Path, target: &UniqueName<'_>, token: &str) -> io::Result<Self> {
        match DirBuilder::new().mode(FOLDER_MODE).create(folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        super::own_folder(folder)?;
        let path = folder.join(format!("front-{}.js", uuid::Uuid::new_v4().simple()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(SCRIPT_MODE)
            .open(&path)?;
        let script = Self(path);
        file.write_all(script_source(target.as_str(), token).as_bytes())?;
        Ok(script)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The script that calls `target` with `token`. Both are plain names, a
/// unique name of the bus and hex, so neither leaves its string.
fn script_source(target: &str, token: &str) -> String {
    SCRIPT_SOURCE
        .replace("@TARGET@", target)
        .replace("@TOKEN@", token)
}

/// Loads the script at `path` as `plugin`, while `KWin` unloads the one
/// before on its next turn.
fn load(bus: &Connection, path: &Path, plugin: &str) -> io::Result<i32> {
    let path = path
        .to_str()
        .ok_or_else(|| io::Error::other("the script's path is no text"))?;
    let deadline = Instant::now() + KWIN_CALL_TIMEOUT;
    loop {
        let id: i32 = call(
            bus,
            SCRIPTING_PATH,
            SCRIPTING,
            "loadScript",
            &(path, plugin),
        )
        .map_err(failed)?;
        if id >= 0 {
            return Ok(id);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("KWin keeps a script of Vaultime loaded"));
        }
        thread::sleep(KWIN_UNLOAD_POLL);
    }
}

/// Runs the loaded script of `id`, which Plasma 5 names by its id alone.
fn run(bus: &Connection, id: i32) -> io::Result<()> {
    let run_at = |path: &str| {
        bus.call_method(Some(KWIN), path, Some(SCRIPT), "run", &())
            .map(drop)
    };
    match run_at(&format!("{SCRIPTING_PATH}/Script{id}")) {
        Err(error) if not_there(&error) => run_at(&format!("/{id}")),
        ran => ran,
    }
    .map_err(failed)
}

/// Unloads the script of `plugin`. A `KWin` that is gone holds none.
fn unload(bus: &Connection, plugin: &str) {
    let _ = call::<bool>(bus, SCRIPTING_PATH, SCRIPTING, "unloadScript", &(plugin,));
}

fn call<R: DeserializeOwned + zbus::zvariant::Type>(
    bus: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> zbus::Result<R> {
    bus.call_method(Some(KWIN), path, Some(interface), method, body)?
        .body()
        .deserialize()
}

fn not_there(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, _, _) if NOT_THERE.contains(&name.as_str()))
}

/// Waits until `KWin`'s name goes to another or to none, as when `KWin`
/// restarts, or `KWin` no longer holds the script of `plugin`, as when
/// another program unloaded it, checking every `every`, as `KWin` tells of
/// neither.
fn until_script_ends(
    bus: &Connection,
    dbus: &DBusProxy,
    owner: &OwnedUniqueName,
    plugin: &str,
    every: Duration,
) -> io::Result<()> {
    loop {
        thread::sleep(every);
        let same = dbus
            .get_name_owner(kwin_name())
            .is_ok_and(|now| now.as_str() == owner.as_str());
        if !same {
            return Err(io::Error::other("KWin left the session bus"));
        }
        let held: bool =
            call(bus, SCRIPTING_PATH, SCRIPTING, "isScriptLoaded", &(plugin,)).map_err(failed)?;
        if !held {
            return Err(io::Error::other("KWin no longer holds the script"));
        }
    }
}

fn failed(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(error)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::platform::front::Backend;
    use crate::platform::front::tests::wait_for;
    use crate::test_support::{Scratch, scratch};

    /// The plugin name of the tests.
    const TEST_PLUGIN: &str = "vaultime-front-test";
    /// The interface of Vaultime's calls, as the script names it.
    const CALLBACK_INTERFACE: &str = "com.vaultime.Front";
    /// How often the readers of the tests check that `KWin` holds the script.
    const TEST_CHECK: Duration = Duration::from_millis(20);
    /// How long they wait for a script that never reports.
    const SILENT_WAIT: Duration = Duration::from_millis(100);
    /// How long they wait for a script whose id another holds, which the
    /// test reports for once `KWin` started it.
    const TAKEN_WAIT: Duration = Duration::from_millis(500);

    #[test]
    fn script_writes_process_as_text() {
        assert_eq!(front_of(""), Some(Focus::Nothing));
        let window = |pid| Focus::Window { pid, own: false };
        assert_eq!(front_of("4242"), Some(window(Some(4242))));
        assert_eq!(front_of("0"), Some(window(None)));
        assert_eq!(front_of("-1"), Some(window(None)));
        assert_eq!(front_of("99999999999"), Some(window(None)));
        for garbage in ["abc", "42.5", " 42", "0x2a"] {
            assert_eq!(front_of(garbage), None, "{garbage}");
        }
        let script = script_source(":1.42", "abc");
        assert!(script.contains(r#"var target = ":1.42";"#));
        assert!(script.contains(&format!(r#""{CALLBACK_PATH}", "{CALLBACK_INTERFACE}""#)));
        assert!(!script.contains('@'));
    }

    /// A bus of the test's own, as the session's would let the test reach
    /// the `KWin` of the desktop it runs on.
    struct Bus {
        daemon: Child,
        address: String,
        _folder: Scratch,
    }

    impl Bus {
        fn start() -> Self {
            let folder = scratch("bus");
            fs::create_dir_all(&folder).unwrap();
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .arg(format!(
                    "--address=unix:path={}",
                    folder.join("bus").display()
                ))
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon runs the fake KWin's bus");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Self {
                daemon,
                address: address.trim().to_owned(),
                _folder: folder,
            }
        }

        fn connect(&self) -> Connection {
            zbus::blocking::connection::Builder::address(self.address.as_str())
                .unwrap()
                .method_timeout(KWIN_CALL_TIMEOUT)
                .build()
                .unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// Where the fake `KWin` serves a script it loaded.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Paths {
        Plasma6,
        Plasma5,
        /// Another script of `KWin` holds the path of the new one's id.
        Taken,
    }

    /// The scripts the fake `KWin` holds, by plugin name with their files.
    #[derive(Default)]
    struct Held {
        scripts: Vec<(String, PathBuf)>,
    }

    /// `KWin`'s scripting, which hands what a script holds to the test as it
    /// runs.
    struct FakeScripting {
        held: Arc<Mutex<Held>>,
        paths: Paths,
        ran: mpsc::Sender<(String, u32)>,
    }

    /// What a script holds, with the rights of its file.
    fn read_script(file: &Path) -> (String, u32) {
        let read = fs::read_to_string(file).unwrap_or_default();
        let mode = fs::metadata(file).map_or(0, |held| held.permissions().mode());
        (read, mode)
    }

    #[zbus::interface(name = "org.kde.kwin.Scripting")]
    impl FakeScripting {
        #[zbus(name = "loadScript")]
        async fn load_script(
            &self,
            #[zbus(object_server)] server: &zbus::ObjectServer,
            file_path: String,
            plugin_name: String,
        ) -> i32 {
            let id = {
                let mut held = self.held.lock().unwrap();
                if held.scripts.iter().any(|(name, _)| *name == plugin_name) {
                    return -1;
                }
                held.scripts.push((plugin_name, file_path.clone().into()));
                i32::try_from(held.scripts.len() - 1).unwrap()
            };
            let ran = self.ran.clone();
            let file = PathBuf::from(file_path);
            match self.paths {
                Paths::Plasma6 => {
                    let path = format!("{SCRIPTING_PATH}/Script{id}");
                    server.at(path, FakeScript { file, ran }).await.unwrap();
                }
                Paths::Plasma5 => {
                    server
                        .at(format!("/{id}"), FakeScript { file, ran })
                        .await
                        .unwrap();
                }
                Paths::Taken => {
                    let path = format!("{SCRIPTING_PATH}/Script{id}");
                    server.at(path, OtherScript).await.unwrap();
                }
            }
            id
        }

        #[zbus(name = "unloadScript")]
        fn unload_script(&self, plugin_name: String) -> bool {
            let mut held = self.held.lock().unwrap();
            let had = held.scripts.iter().any(|(name, _)| *name == plugin_name);
            held.scripts.retain(|(name, _)| *name != plugin_name);
            had
        }

        #[zbus(name = "isScriptLoaded")]
        fn is_script_loaded(&self, plugin_name: String) -> bool {
            let held = self.held.lock().unwrap();
            held.scripts.iter().any(|(name, _)| *name == plugin_name)
        }

        /// Runs every script it holds.
        #[zbus(name = "start")]
        fn start(&self) {
            for (_, file) in &self.held.lock().unwrap().scripts {
                let _ = self.ran.send(read_script(file));
            }
        }
    }

    struct FakeScript {
        file: PathBuf,
        ran: mpsc::Sender<(String, u32)>,
    }

    #[zbus::interface(name = "org.kde.kwin.Script")]
    impl FakeScript {
        #[zbus(name = "run")]
        fn run(&self) {
            let _ = self.ran.send(read_script(&self.file));
        }
    }

    /// Another script, which runs already.
    struct OtherScript;

    #[zbus::interface(name = "org.kde.kwin.Script")]
    impl OtherScript {
        #[zbus(name = "run")]
        #[expect(
            clippy::unused_self,
            reason = "a script that runs already does nothing"
        )]
        fn run(&self) {}
    }

    /// The fake `KWin` on `bus`, with the scripts it holds and those it runs.
    fn fake_kwin(
        bus: &Bus,
        paths: Paths,
    ) -> (Connection, Arc<Mutex<Held>>, mpsc::Receiver<(String, u32)>) {
        let held = Arc::new(Mutex::new(Held::default()));
        let (ran, scripts) = mpsc::channel();
        let scripting = FakeScripting {
            held: Arc::clone(&held),
            paths,
            ran,
        };
        let kwin = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .name(KWIN)
            .unwrap()
            .serve_at(SCRIPTING_PATH, scripting)
            .unwrap()
            .build()
            .unwrap();
        (kwin, held, scripts)
    }

    /// A reader of the `KWin` on `bus`, with its script in `folder`.
    type Reader = (Connection, Arc<Shared>, thread::JoinHandle<io::Result<()>>);

    /// Starts a reader of the `KWin` on `bus` with its script in `folder`,
    /// the first of this run.
    fn start_reader(bus: &Bus, folder: &Path, start_wait: Duration) -> Reader {
        start_reader_after(bus, folder, start_wait, &Arc::default())
    }

    /// Starts a reader as `start_reader` does, in a run where `started_all`
    /// tells whether one asked `KWin` to start every script.
    fn start_reader_after(
        bus: &Bus,
        folder: &Path,
        start_wait: Duration,
        started_all: &Arc<AtomicBool>,
    ) -> Reader {
        let vaultime = bus.connect();
        let shared = Arc::new(Shared::new(Backend::KWin));
        let reader = {
            let (vaultime, folder, shared, started_all) = (
                vaultime.clone(),
                folder.to_path_buf(),
                Arc::clone(&shared),
                Arc::clone(started_all),
            );
            thread::spawn(move || {
                let pace = Pace {
                    start_wait,
                    check_every: TEST_CHECK,
                    started_all: &started_all,
                };
                let ended = read_through(&vaultime, &folder, TEST_PLUGIN, &pace, &shared);
                shared.end();
                ended
            })
        };
        (vaultime, shared, reader)
    }

    /// The value the script gives `name`.
    fn value_of<'a>(script: &'a str, name: &str) -> &'a str {
        let start = format!("var {name} = \"");
        let rest = &script[script.find(&start).unwrap() + start.len()..];
        &rest[..rest.find('"').unwrap()]
    }

    fn report(from: &Connection, target: &str, token: &str, pid: &str) -> zbus::Result<()> {
        from.call_method(
            Some(target),
            CALLBACK_PATH,
            Some(CALLBACK_INTERFACE),
            "Front",
            &(token, pid),
        )
        .map(drop)
    }

    /// Reports `pid` as the script `KWin` ran next would.
    fn report_from_script(
        kwin: &Connection,
        scripts: &mpsc::Receiver<(String, u32)>,
        pid: &str,
    ) -> (String, String) {
        let (script, mode) = scripts.recv_timeout(KWIN_START_TIMEOUT).unwrap();
        assert_eq!(mode & 0o777, SCRIPT_MODE, "only this user reads it");
        let (target, token) = (value_of(&script, "target"), value_of(&script, "token"));
        report(kwin, target, token, pid).unwrap();
        (target.to_owned(), token.to_owned())
    }

    #[test]
    fn kwin_reports_from_its_script() {
        let window = |pid| Focus::Window {
            pid: Some(pid),
            own: false,
        };
        for paths in [Paths::Plasma6, Paths::Plasma5] {
            let bus = Bus::start();
            let (kwin, held, scripts) = fake_kwin(&bus, paths);
            let folder = scratch("kwin");
            let (vaultime, shared, reader) = start_reader(&bus, &folder, KWIN_START_TIMEOUT);
            let (target, token) = report_from_script(&kwin, &scripts, "4242");
            assert_eq!(target, vaultime.unique_name().unwrap().as_str());
            wait_for(|| shared.focus() == Some(window(4242)));
            wait_for(|| fs::read_dir(&folder).unwrap().next().is_none());

            // Another program of the session, with the token too, and
            // another script of KWin, without it, are turned away.
            assert!(report(&bus.connect(), &target, &token, "1").is_err());
            assert!(report(&kwin, &target, "another", "1").is_err());
            assert!(report(&kwin, &target, &token, "abc").is_err());
            assert_eq!(shared.focus(), Some(window(4242)));
            report(&kwin, &target, &token, "").unwrap();
            wait_for(|| shared.focus() == Some(Focus::Nothing));

            if paths == Paths::Plasma6 {
                // Vaultime quits: the script goes, and the reader ends.
                let undo = shared.undo.lock().unwrap().take().unwrap();
                undo();
                assert!(held.lock().unwrap().scripts.is_empty());
            } else {
                // KWin leaves the bus.
                kwin.release_name(KWIN).unwrap();
            }
            assert!(reader.join().unwrap().is_err());
            assert_eq!(shared.focus(), None, "an ended reader tells nothing");
        }
    }

    #[test]
    fn unloaded_script_ends_reader() {
        // Another program of the session unloads the script.
        let bus = Bus::start();
        let (kwin, _held, scripts) = fake_kwin(&bus, Paths::Plasma6);
        let folder = scratch("kwin");
        let (_vaultime, shared, reader) = start_reader(&bus, &folder, KWIN_START_TIMEOUT);
        report_from_script(&kwin, &scripts, "7");
        wait_for(|| shared.focus().is_some());
        bus.connect()
            .call_method(
                Some(KWIN),
                SCRIPTING_PATH,
                Some(SCRIPTING),
                "unloadScript",
                &(TEST_PLUGIN,),
            )
            .unwrap();
        assert!(reader.join().unwrap().is_err());
        assert_eq!(shared.focus(), None);
    }

    #[test]
    fn taken_id_runs_through_start() {
        let bus = Bus::start();
        let (kwin, _held, scripts) = fake_kwin(&bus, Paths::Taken);
        let folder = scratch("kwin");
        let (_vaultime, shared, reader) = start_reader(&bus, &folder, TAKEN_WAIT);
        report_from_script(&kwin, &scripts, "7");
        wait_for(|| shared.focus().is_some());
        kwin.release_name(KWIN).unwrap();
        assert!(reader.join().unwrap().is_err());
    }

    #[test]
    fn silent_script_ends_reader() {
        let bus = Bus::start();
        let (_kwin, held, scripts) = fake_kwin(&bus, Paths::Plasma6);
        let folder = scratch("kwin");
        let started_all = Arc::default();
        let (_vaultime, shared, reader) =
            start_reader_after(&bus, &folder, SILENT_WAIT, &started_all);
        // Run, then started again, and silent both times.
        for _ in 0..2 {
            scripts.recv_timeout(KWIN_START_TIMEOUT).unwrap();
        }
        let ended = reader.join().unwrap().unwrap_err();
        assert_eq!(ended.kind(), io::ErrorKind::TimedOut);
        assert_eq!(shared.focus(), None);
        assert!(held.lock().unwrap().scripts.is_empty(), "its script goes");
        assert!(fs::read_dir(&folder).unwrap().next().is_none());
        // The next reader of the run leaves the other scripts alone.
        let (_vaultime, _shared, reader) =
            start_reader_after(&bus, &folder, SILENT_WAIT, &started_all);
        scripts.recv_timeout(KWIN_START_TIMEOUT).unwrap();
        assert!(reader.join().unwrap().is_err());
        assert!(
            scripts.try_recv().is_err(),
            "KWin started every script again"
        );
    }

    #[test]
    fn stale_script_makes_room() {
        // A script of the same plugin name from a run that ended unloaded.
        let bus = Bus::start();
        let (kwin, held, scripts) = fake_kwin(&bus, Paths::Plasma6);
        held.lock()
            .unwrap()
            .scripts
            .push((TEST_PLUGIN.into(), PathBuf::from("/gone.js")));
        let folder = scratch("kwin");
        let (_vaultime, shared, reader) = start_reader(&bus, &folder, KWIN_START_TIMEOUT);
        report_from_script(&kwin, &scripts, "7");
        wait_for(|| shared.focus().is_some());
        kwin.release_name(KWIN).unwrap();
        assert!(reader.join().unwrap().is_err());
    }
}
