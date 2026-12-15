// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::platform::session_end::tests::Recorded;

#[test]
fn logout_notes_then_closes() {
    let recorded = Arc::new(Recorded::default());
    let ending: Arc<dyn Ending> = Arc::clone(&recorded) as Arc<dyn Ending>;
    // The save right after the registration, and one of a checkpoint of the
    // whole session.
    assert_eq!(
        act_on(Notice::SaveYourself { shutdown: false }, &ending),
        Reply::Done
    );
    assert!(recorded.names().is_empty());
    assert_eq!(
        act_on(Notice::SaveYourself { shutdown: true }, &ending),
        Reply::Done
    );
    assert_eq!(act_on(Notice::ShutdownCancelled, &ending), Reply::Nothing);
    assert_eq!(act_on(Notice::SaveComplete, &ending), Reply::Nothing);
    assert_eq!(recorded.names(), ["checkpoint"]);
    assert_eq!(act_on(Notice::Die, &ending), Reply::Leave);
    // The quit follows once the connection is closed.
    assert_eq!(recorded.names(), ["checkpoint", "close"]);
}

#[test]
fn reads_unended_reason() {
    assert_eq!(written(b"refused\0\0"), "refused");
    // Cut off at the end of the buffer, without a zero.
    assert_eq!(written(b"refus"), "refus");
}

#[test]
fn asks_never_to_restart() {
    let properties = Properties::of_this_process();
    let named = |wanted: &str| {
        properties
            .0
            .iter()
            .find(|(name, ..)| *name == wanted)
            .unwrap_or_else(|| panic!("{wanted} is set"))
    };
    assert_eq!(named("RestartStyleHint").1, CARD8);
    assert_eq!(named("RestartStyleHint").2, [[RESTART_NEVER]]);
    // Those the protocol asks of every client.
    for (name, kind) in [
        ("Program", ARRAY8),
        ("RestartCommand", LIST_OF_ARRAY8),
        ("CloneCommand", LIST_OF_ARRAY8),
        ("UserID", ARRAY8),
    ] {
        assert_eq!(named(name).1, kind);
        assert!(!named(name).2.is_empty() && !named(name).2[0].is_empty());
    }
}

#[test]
fn no_manager_no_client() {
    // An address no manager listens at.
    let ending: Arc<dyn Ending> = Arc::new(Recorded::default());
    let nowhere = CString::new("local/nowhere:/nonexistent/vaultime-test").unwrap();
    if Lib::get().is_some() {
        assert!(matches!(
            listen_at(&nowhere, &ending),
            Err(Refused::Failed(_))
        ));
    }
}

/// The network ids of the fake manager, for a copy of the test that
/// connects to it.
const CHILD_MANAGER: &str = "VAULTIME_XSMP_TEST_MANAGER";
/// What the copy prints before each step, so its steps stand out from
/// the lines of the test harness, which may begin the same line.
const STEP: &str = "xsmp-step ";
/// How long the test waits for what it expects.
const WAIT: Duration = Duration::from_secs(10);
/// How long a manager should wait for the answer to `SaveYourself`.
const SAVE_WAIT: Duration = Duration::from_secs(1);

/// The copy: connects to the manager at `manager` and prints each step.
fn run_client(manager: &str) -> ! {
    struct Printing;
    impl Ending for Printing {
        fn checkpoint(&self) {
            println!("{STEP}checkpoint");
        }
        fn close(&self) {
            println!("{STEP}close");
        }
        fn quit(&self) {
            println!("{STEP}quit");
        }
    }
    let ending: Arc<dyn Ending> = Arc::new(Printing);
    let over = listen_at(&CString::new(manager).unwrap(), &ending);
    std::process::exit(if matches!(over, Ok(Over::Ended)) {
        0
    } else {
        2
    });
}

type SmsConn = *mut c_void;
type IceListenObj = *mut c_void;

/// `SmsCallbacks`.
#[repr(C)]
struct SmsCallbacks {
    register_client: Callback<extern "C" fn(SmsConn, *mut c_void, *mut c_char) -> c_int>,
    interact_request: Callback<extern "C" fn(SmsConn, *mut c_void, c_int)>,
    interact_done: Callback<extern "C" fn(SmsConn, *mut c_void, c_int)>,
    save_yourself_request:
        Callback<extern "C" fn(SmsConn, *mut c_void, c_int, c_int, c_int, c_int, c_int)>,
    save_yourself_phase2_request: Callback<extern "C" fn(SmsConn, *mut c_void)>,
    save_yourself_done: Callback<extern "C" fn(SmsConn, *mut c_void, c_int)>,
    close_connection: Callback<extern "C" fn(SmsConn, *mut c_void, c_int, *mut *mut c_char)>,
    set_properties: Callback<extern "C" fn(SmsConn, *mut c_void, c_int, *mut *mut SmProp)>,
    delete_properties: Callback<extern "C" fn(SmsConn, *mut c_void, c_int, *mut *mut c_char)>,
    get_properties: Callback<extern "C" fn(SmsConn, *mut c_void)>,
}

type NewClientProc =
    extern "C" fn(SmsConn, *mut c_void, *mut c_ulong, *mut SmsCallbacks, *mut *mut c_char) -> c_int;
type HostBasedAuthProc = extern "C" fn(*mut c_char) -> c_int;

/// The manager's side of libSM and libICE.
struct Manager {
    _sm: Library,
    _ice: Library,
    initialize: unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        NewClientProc,
        *mut c_void,
        HostBasedAuthProc,
        c_int,
        *mut c_char,
    ) -> c_int,
    register_reply: unsafe extern "C" fn(SmsConn, *mut c_char) -> c_int,
    save_yourself: unsafe extern "C" fn(SmsConn, c_int, c_int, c_int, c_int),
    shutdown_cancelled: unsafe extern "C" fn(SmsConn),
    die: unsafe extern "C" fn(SmsConn),
    clean_up: unsafe extern "C" fn(SmsConn),
    free_property: unsafe extern "C" fn(*mut SmProp),
    free_reasons: unsafe extern "C" fn(c_int, *mut *mut c_char),
    listen: unsafe extern "C" fn(*mut c_int, *mut *mut IceListenObj, c_int, *mut c_char) -> c_int,
    free_listening: unsafe extern "C" fn(c_int, *mut IceListenObj),
    listen_number: unsafe extern "C" fn(IceListenObj) -> c_int,
    host_auth: unsafe extern "C" fn(IceListenObj, HostBasedAuthProc),
    network_ids: unsafe extern "C" fn(c_int, *mut IceListenObj) -> *mut c_char,
    accept: unsafe extern "C" fn(IceListenObj, *mut c_int) -> IceConn,
    status: unsafe extern "C" fn(IceConn) -> c_int,
    process: unsafe extern "C" fn(IceConn, *mut c_void, *mut c_int) -> c_int,
    number: unsafe extern "C" fn(IceConn) -> c_int,
    close: unsafe extern "C" fn(IceConn) -> c_int,
    /// Keeps libICE off TCP, which a manager on one machine needs not.
    no_listen: Option<unsafe extern "C" fn(*const c_char) -> c_int>,
}

impl Manager {
    fn get() -> &'static Self {
        static MANAGER: OnceLock<Manager> = OnceLock::new();
        // SAFETY: the symbols are taken at the types their headers give them.
        MANAGER.get_or_init(|| unsafe {
            // With Vaultime's handlers of libICE's errors, as its own would
            // end the test once the client's end of the connection goes.
            Lib::get().expect("libSM and libICE load");
            let ice = Library::new(LIB_ICE).expect("libICE loads");
            let sm = Library::new(LIB_SM).expect("libSM loads");
            Self {
                initialize: *sm.get(b"SmsInitialize\0").unwrap(),
                register_reply: *sm.get(b"SmsRegisterClientReply\0").unwrap(),
                save_yourself: *sm.get(b"SmsSaveYourself\0").unwrap(),
                shutdown_cancelled: *sm.get(b"SmsShutdownCancelled\0").unwrap(),
                die: *sm.get(b"SmsDie\0").unwrap(),
                clean_up: *sm.get(b"SmsCleanUp\0").unwrap(),
                free_property: *sm.get(b"SmFreeProperty\0").unwrap(),
                free_reasons: *sm.get(b"SmFreeReasons\0").unwrap(),
                listen: *ice.get(b"IceListenForConnections\0").unwrap(),
                free_listening: *ice.get(b"IceFreeListenObjs\0").unwrap(),
                listen_number: *ice.get(b"IceGetListenConnectionNumber\0").unwrap(),
                host_auth: *ice.get(b"IceSetHostBasedAuthProc\0").unwrap(),
                network_ids: *ice.get(b"IceComposeNetworkIdList\0").unwrap(),
                accept: *ice.get(b"IceAcceptConnection\0").unwrap(),
                status: *ice.get(b"IceConnectionStatus\0").unwrap(),
                process: *ice.get(b"IceProcessMessages\0").unwrap(),
                number: *ice.get(b"IceConnectionNumber\0").unwrap(),
                close: *ice.get(b"IceCloseConnection\0").unwrap(),
                no_listen: ice.get(b"_IceTransNoListen\0").ok().map(|symbol| *symbol),
                _sm: sm,
                _ice: ice,
            }
        })
    }
}

/// What the fake manager saw of its one client.
#[derive(Default)]
struct Seen {
    client: Option<SmsConn>,
    registered: bool,
    properties: Vec<(String, String, Vec<Vec<u8>>)>,
    done: Vec<bool>,
    asked_to_interact: bool,
    closed: bool,
}

/// What the manager's callbacks note to, see `notices`.
///
/// # Safety
///
/// `data` points to the `RefCell` of the test, on its thread.
unsafe fn seen<'a>(data: *mut c_void) -> &'a RefCell<Seen> {
    // SAFETY: as the caller holds.
    unsafe { &*data.cast::<RefCell<Seen>>() }
}

extern "C" fn any_host(_host: *mut c_char) -> c_int {
    1
}

extern "C" fn new_client(
    client: SmsConn,
    data: *mut c_void,
    mask: *mut c_ulong,
    callbacks: *mut SmsCallbacks,
    _failure: *mut *mut c_char,
) -> c_int {
    let all = (1 << 10) - 1;
    // SAFETY: libSM hands both out for the manager to fill.
    unsafe {
        *mask = all;
        *callbacks = SmsCallbacks {
            register_client: Callback {
                callback: register_client,
                client_data: data,
            },
            interact_request: Callback {
                callback: interact_request,
                client_data: data,
            },
            interact_done: Callback {
                callback: interact_done,
                client_data: data,
            },
            save_yourself_request: Callback {
                callback: save_yourself_request,
                client_data: data,
            },
            save_yourself_phase2_request: Callback {
                callback: save_yourself_phase2_request,
                client_data: data,
            },
            save_yourself_done: Callback {
                callback: save_yourself_done,
                client_data: data,
            },
            close_connection: Callback {
                callback: close_connection,
                client_data: data,
            },
            set_properties: Callback {
                callback: set_properties,
                client_data: data,
            },
            delete_properties: Callback {
                callback: delete_properties,
                client_data: data,
            },
            get_properties: Callback {
                callback: get_properties,
                client_data: data,
            },
        };
        seen(data).borrow_mut().client = Some(client);
    }
    1
}

extern "C" fn register_client(client: SmsConn, data: *mut c_void, previous: *mut c_char) -> c_int {
    let manager = Manager::get();
    // SAFETY: a client the manager took, whose id libSM copies.
    unsafe {
        assert!(previous.is_null(), "a new client names no earlier id");
        (manager.register_reply)(client, c"1vaultime-test".as_ptr().cast_mut());
        seen(data).borrow_mut().registered = true;
    }
    1
}

extern "C" fn interact_request(_client: SmsConn, data: *mut c_void, _dialog: c_int) {
    // SAFETY: the data of the test.
    unsafe { seen(data) }.borrow_mut().asked_to_interact = true;
}

extern "C" fn interact_done(_client: SmsConn, _data: *mut c_void, _cancel: c_int) {}

extern "C" fn save_yourself_request(
    _client: SmsConn,
    _data: *mut c_void,
    _save_type: c_int,
    _shutdown: c_int,
    _interact_style: c_int,
    _fast: c_int,
    _global: c_int,
) {
}

extern "C" fn save_yourself_phase2_request(_client: SmsConn, _data: *mut c_void) {}

extern "C" fn save_yourself_done(_client: SmsConn, data: *mut c_void, success: c_int) {
    // SAFETY: the data of the test.
    unsafe { seen(data) }.borrow_mut().done.push(success != 0);
}

extern "C" fn close_connection(
    _client: SmsConn,
    data: *mut c_void,
    count: c_int,
    reasons: *mut *mut c_char,
) {
    // SAFETY: libSM hands the reasons over to free, and the data is the test's.
    unsafe {
        (Manager::get().free_reasons)(count, reasons);
        seen(data).borrow_mut().closed = true;
    }
}

extern "C" fn set_properties(
    _client: SmsConn,
    data: *mut c_void,
    count: c_int,
    properties: *mut *mut SmProp,
) {
    // SAFETY: libSM hands over `count` properties and their list to free.
    unsafe {
        let mut seen = seen(data).borrow_mut();
        for index in 0..usize::try_from(count).unwrap() {
            let property = *properties.add(index);
            let values = (0..usize::try_from((*property).num_vals).unwrap())
                .map(|value| {
                    let value = &*(*property).vals.add(value);
                    std::slice::from_raw_parts(
                        value.value.cast::<u8>(),
                        usize::try_from(value.length).unwrap(),
                    )
                    .to_vec()
                })
                .collect();
            seen.properties.push((
                CStr::from_ptr((*property).name)
                    .to_string_lossy()
                    .into_owned(),
                CStr::from_ptr((*property).kind)
                    .to_string_lossy()
                    .into_owned(),
                values,
            ));
            (Manager::get().free_property)(property);
        }
        libc::free(properties.cast());
    }
}

extern "C" fn delete_properties(
    _client: SmsConn,
    _data: *mut c_void,
    _count: c_int,
    _names: *mut *mut c_char,
) {
}

extern "C" fn get_properties(_client: SmsConn, _data: *mut c_void) {}

/// Waits up to `limit` until `fd` can be read. Returns whether it can.
fn readable(fd: c_int, limit: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = c_int::try_from(limit.as_millis()).unwrap();
    // SAFETY: one valid `pollfd`, which the call fills.
    unsafe { libc::poll(&raw mut poll, 1, millis) > 0 }
}

/// Processes the messages on `connection` until `done` holds of what the
/// manager saw, or the connection ends, failing after `WAIT`.
fn pump(connection: IceConn, seen: &RefCell<Seen>, done: impl Fn(&Seen) -> bool) {
    let manager = Manager::get();
    let deadline = Instant::now() + WAIT;
    // SAFETY: the connection is open.
    let fd = unsafe { (manager.number)(connection) };
    while !done(&seen.borrow()) {
        assert!(Instant::now() < deadline, "the client did not get that far");
        if readable(fd, Duration::from_millis(100)) {
            // SAFETY: as above, and no borrow of `seen` holds meanwhile.
            let processed = unsafe {
                (manager.process)(connection, std::ptr::null_mut(), std::ptr::null_mut())
            };
            if processed != PROCESSED {
                return;
            }
        }
    }
}

/// The objects the fake manager listens on, which libICE closes with their
/// sockets once they drop, also as a test fails.
struct Listening {
    objects: *mut IceListenObj,
    count: c_int,
}

impl Listening {
    fn all(&self) -> &[IceListenObj] {
        // SAFETY: the list libICE handed out, which lives until the drop.
        unsafe { std::slice::from_raw_parts(self.objects, usize::try_from(self.count).unwrap()) }
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        // SAFETY: the list libICE handed out, not used after.
        unsafe { (Manager::get().free_listening)(self.count, self.objects) };
    }
}

/// Starts listening as a session manager that takes any client on this
/// machine, whose callbacks note to `data`. Returns where it listens, as
/// network ids, and on which objects.
fn listen_as_manager(data: *mut c_void) -> (String, Listening) {
    let manager = Manager::get();
    let mut error = [0_u8; XSMP_ERROR_BYTES];
    let mut count: c_int = 0;
    let mut listening: *mut IceListenObj = std::ptr::null_mut();
    // SAFETY: valid strings, callbacks and buffers, which live through the
    // test, and the listening objects libICE hands out until they drop.
    unsafe {
        assert_ne!(
            (manager.initialize)(
                c"vaultime-test".as_ptr(),
                c"1".as_ptr(),
                new_client,
                data,
                any_host,
                XSMP_ERROR_BYTES as c_int,
                error.as_mut_ptr().cast(),
            ),
            0,
            "{}",
            written(&error)
        );
        if let Some(no_listen) = manager.no_listen {
            no_listen(c"tcp".as_ptr());
        }
        assert_ne!(
            (manager.listen)(
                &raw mut count,
                &raw mut listening,
                XSMP_ERROR_BYTES as c_int,
                error.as_mut_ptr().cast()
            ),
            0,
            "{}",
            written(&error)
        );
        let listening = Listening {
            objects: listening,
            count,
        };
        for object in listening.all() {
            (manager.host_auth)(*object, any_host);
        }
        let ids = (manager.network_ids)(count, listening.objects);
        let named = CStr::from_ptr(ids).to_string_lossy().into_owned();
        libc::free(ids.cast());
        (named, listening)
    }
}

/// Takes the first client that connects to `listening` and sets its
/// connection up.
fn accept_client(listening: &[IceListenObj]) -> IceConn {
    let manager = Manager::get();
    let deadline = Instant::now() + WAIT;
    let connection = 'accepted: loop {
        assert!(Instant::now() < deadline, "the client never connected");
        for object in listening {
            // SAFETY: a listening object of libICE.
            let fd = unsafe { (manager.listen_number)(*object) };
            if readable(fd, Duration::from_millis(50)) {
                let mut status: c_int = 0;
                // SAFETY: as above.
                let connection = unsafe { (manager.accept)(*object, &raw mut status) };
                if !connection.is_null() {
                    break 'accepted connection;
                }
            }
        }
    };
    // SAFETY: the connection libICE accepted, which is open.
    while unsafe { (manager.status)(connection) } == 0 {
        assert!(Instant::now() < deadline, "the connection was never set up");
        // SAFETY: as above.
        let fd = unsafe { (manager.number)(connection) };
        if readable(fd, Duration::from_millis(100)) {
            // SAFETY: as above.
            unsafe { (manager.process)(connection, std::ptr::null_mut(), std::ptr::null_mut()) };
        }
    }
    connection
}

/// A copy of this test that connects to the manager at `ids`, with the
/// steps it prints.
fn start_client(ids: &str) -> (std::process::Child, mpsc::Receiver<String>) {
    let name = format!("{}::talks_to_session_manager", module_path!());
    let name = name.split_once("::").unwrap().1;
    let mut client = Command::new(std::env::current_exe().unwrap())
        .args([
            name,
            "--exact",
            "--nocapture",
            "--ignored",
            "--test-threads=1",
        ])
        .env(CHILD_MANAGER, ids)
        // No cookie of the desktop's own session manager.
        .env("ICEAUTHORITY", "/nonexistent/vaultime-test-iceauthority")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (step_in, steps) = mpsc::channel();
    let output = client.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Some((_, step)) = line.split_once(STEP) {
                let _ = step_in.send(step.to_owned());
            }
        }
    });
    (client, steps)
}

#[test]
#[ignore = "needs libSM"]
fn talks_to_session_manager() {
    if let Ok(manager) = std::env::var(CHILD_MANAGER) {
        run_client(&manager);
    }
    let manager = Manager::get();
    let seen: Box<RefCell<Seen>> = Box::default();
    let (ids, listening) = listen_as_manager(std::ptr::from_ref(&*seen).cast_mut().cast());
    let (mut client, steps) = start_client(&ids);
    let connection = accept_client(listening.all());
    pump(connection, &seen, |seen| {
        seen.registered && !seen.properties.is_empty()
    });
    let client_connection = seen.borrow().client.unwrap();
    let hint = seen
        .borrow()
        .properties
        .iter()
        .find(|(name, ..)| name == "RestartStyleHint")
        .map(|(_, kind, values)| (kind.clone(), values.clone()));
    assert_eq!(hint, Some((CARD8.into(), vec![vec![RESTART_NEVER]])));

    // A logout, called off, a save of the whole session, then a logout
    // that goes ahead.
    let asked = Instant::now();
    // SAFETY: the client's connection, which is open.
    unsafe { (manager.save_yourself)(client_connection, 0, 1, 2, 0) };
    pump(connection, &seen, |seen| seen.done.len() == 1);
    assert!(asked.elapsed() < SAVE_WAIT);
    assert_eq!(steps.recv_timeout(WAIT).unwrap(), "checkpoint");
    // SAFETY: as above.
    unsafe {
        (manager.shutdown_cancelled)(client_connection);
        (manager.save_yourself)(client_connection, 1, 0, 0, 0);
    }
    pump(connection, &seen, |seen| seen.done.len() == 2);
    // SAFETY: as above.
    unsafe { (manager.save_yourself)(client_connection, 0, 1, 2, 0) };
    pump(connection, &seen, |seen| seen.done.len() == 3);
    assert_eq!(steps.recv_timeout(WAIT).unwrap(), "checkpoint");
    // SAFETY: as above.
    unsafe { (manager.die)(client_connection) };
    pump(connection, &seen, |seen| seen.closed);
    assert_eq!(steps.recv_timeout(WAIT).unwrap(), "close");
    assert_eq!(steps.recv_timeout(WAIT).unwrap(), "quit");

    let status = client.wait().unwrap();
    assert!(status.success(), "{status}");
    assert_eq!(seen.borrow().done, [true, true, true]);
    assert!(!seen.borrow().asked_to_interact);
    // SAFETY: the client left, and neither is used after.
    unsafe {
        (manager.clean_up)(client_connection);
        (manager.close)(connection);
    }
}
