// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The X session management protocol, which KDE Plasma's ksmserver speaks
//! on X11 and Wayland alike and xfce4-session too, through libSM and libICE
//! loaded at runtime, so a system without them only misses this notice. A
//! logout sends `SaveYourself`, which Vaultime answers at once after a
//! fresh checkpoint, and once every client answered `Die`, after which
//! ksmserver waits 10 seconds for the clients to leave, or
//! `ShutdownCancelled`. Vaultime never asks to interact and tells the
//! manager never to start it again, so a restored session never starts a
//! second Vaultime.
//!
//! libICE ends the process by default when a connection fails, and libSM on
//! an error of the protocol, so Vaultime puts handlers of its own in their
//! place before it connects. Only this thread uses either library.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::fmt;
use std::io;
use std::sync::{Arc, OnceLock};

use libloading::Library;
use log::{info, warn};

use super::{Ending, within};
use crate::constants::{SESSION_END_CHECKPOINT_WAIT, SESSION_END_CLOSE_WAIT, XSMP_ERROR_BYTES};

/// Where the session manager listens, as the protocol names it.
const SESSION_MANAGER: &str = "SESSION_MANAGER";
const LIB_SM: &str = "libSM.so.6";
const LIB_ICE: &str = "libICE.so.6";
/// The version of the protocol Vaultime speaks, `SmProtoMajor` and
/// `SmProtoMinor`.
const PROTOCOL: (c_int, c_int) = (1, 0);

/// The callbacks Vaultime takes, `SmcSaveYourselfProcMask` and the rest.
const SAVE_YOURSELF_MASK: c_ulong = 1 << 0;
const DIE_MASK: c_ulong = 1 << 1;
const SAVE_COMPLETE_MASK: c_ulong = 1 << 2;
const SHUTDOWN_CANCELLED_MASK: c_ulong = 1 << 3;

/// `SmRestartNever`: the manager starts the client neither again nor in a
/// restored session.
const RESTART_NEVER: u8 = 3;
/// The types of the properties, `SmCARD8`, `SmARRAY8` and `SmLISTofARRAY8`.
const CARD8: &str = "CARD8";
const ARRAY8: &str = "ARRAY8";
const LIST_OF_ARRAY8: &str = "LISTofARRAY8";

/// `IceProcessMessagesSuccess`.
const PROCESSED: c_int = 0;

type SmcConn = *mut c_void;
type IceConn = *mut c_void;

#[repr(C)]
struct SmPropValue {
    length: c_int,
    value: *mut c_void,
}

#[repr(C)]
struct SmProp {
    name: *mut c_char,
    kind: *mut c_char,
    num_vals: c_int,
    vals: *mut SmPropValue,
}

type SaveYourselfProc = extern "C" fn(SmcConn, *mut c_void, c_int, c_int, c_int, c_int);
type NoticeProc = extern "C" fn(SmcConn, *mut c_void);

#[repr(C)]
struct Callback<F> {
    callback: F,
    client_data: *mut c_void,
}

/// `SmcCallbacks`.
#[repr(C)]
struct SmcCallbacks {
    save_yourself: Callback<SaveYourselfProc>,
    die: Callback<NoticeProc>,
    save_complete: Callback<NoticeProc>,
    shutdown_cancelled: Callback<NoticeProc>,
}

type SmcErrorHandler = extern "C" fn(SmcConn, c_int, c_int, c_ulong, c_int, c_int, *mut c_void);
type IceErrorHandler = extern "C" fn(IceConn, c_int, c_int, c_ulong, c_int, c_int, *mut c_void);
type IceIoErrorHandler = extern "C" fn(IceConn);

/// The calls of libSM and libICE Vaultime makes, with the libraries that
/// hold them, which stay loaded while Vaultime runs.
struct Lib {
    _sm: Library,
    _ice: Library,
    open: unsafe extern "C" fn(
        *mut c_char,
        *mut c_void,
        c_int,
        c_int,
        c_ulong,
        *mut SmcCallbacks,
        *const c_char,
        *mut *mut c_char,
        c_int,
        *mut c_char,
    ) -> SmcConn,
    close: unsafe extern "C" fn(SmcConn, c_int, *mut *mut c_char) -> c_int,
    set_properties: unsafe extern "C" fn(SmcConn, c_int, *mut *mut SmProp),
    save_yourself_done: unsafe extern "C" fn(SmcConn, c_int),
    ice_connection: unsafe extern "C" fn(SmcConn) -> IceConn,
    connection_number: unsafe extern "C" fn(IceConn) -> c_int,
    process_messages: unsafe extern "C" fn(IceConn, *mut c_void, *mut c_int) -> c_int,
    set_sm_error_handler: unsafe extern "C" fn(Option<SmcErrorHandler>) -> Option<SmcErrorHandler>,
    set_ice_error_handler: unsafe extern "C" fn(Option<IceErrorHandler>) -> Option<IceErrorHandler>,
    set_io_error_handler:
        unsafe extern "C" fn(Option<IceIoErrorHandler>) -> Option<IceIoErrorHandler>,
}

impl Lib {
    /// The libraries of the system, loaded once, with Vaultime's handlers
    /// of their errors in place. None where they do not load.
    fn get() -> Option<&'static Self> {
        static LIB: OnceLock<Option<Lib>> = OnceLock::new();
        LIB.get_or_init(|| match Self::load() {
            Ok(lib) => {
                // SAFETY: the handlers are functions of the right types that
                // do only what libICE and libSM allow them.
                unsafe {
                    (lib.set_io_error_handler)(Some(on_io_error));
                    (lib.set_ice_error_handler)(Some(on_ice_error));
                    (lib.set_sm_error_handler)(Some(on_sm_error));
                }
                Some(lib)
            }
            Err(error) => {
                log::debug!(
                    "libSM and libICE do not load, so the X session manager goes unheard: {error}"
                );
                None
            }
        })
        .as_ref()
    }

    fn load() -> Result<Self, libloading::Error> {
        // SAFETY: neither library runs initialization code with
        // preconditions, and each symbol is taken at the type its header
        // gives it.
        unsafe {
            let ice = Library::new(LIB_ICE)?;
            let sm = Library::new(LIB_SM)?;
            Ok(Self {
                open: *sm.get(b"SmcOpenConnection\0")?,
                close: *sm.get(b"SmcCloseConnection\0")?,
                set_properties: *sm.get(b"SmcSetProperties\0")?,
                save_yourself_done: *sm.get(b"SmcSaveYourselfDone\0")?,
                ice_connection: *sm.get(b"SmcGetIceConnection\0")?,
                set_sm_error_handler: *sm.get(b"SmcSetErrorHandler\0")?,
                connection_number: *ice.get(b"IceConnectionNumber\0")?,
                process_messages: *ice.get(b"IceProcessMessages\0")?,
                set_ice_error_handler: *ice.get(b"IceSetErrorHandler\0")?,
                set_io_error_handler: *ice.get(b"IceSetIOErrorHandler\0")?,
                _sm: sm,
                _ice: ice,
            })
        }
    }
}

/// Leaves a failed connection to `IceProcessMessages`, which then says so,
/// where libICE would end the process.
extern "C" fn on_io_error(_connection: IceConn) {}

/// Notes an error of libICE, where it would end the process.
extern "C" fn on_ice_error(
    _connection: IceConn,
    _swap: c_int,
    minor_opcode: c_int,
    _sequence: c_ulong,
    class: c_int,
    _severity: c_int,
    _values: *mut c_void,
) {
    warn!("the X session manager's connection failed: error {class} of message {minor_opcode}");
}

/// Notes an error of libSM, where it would end the process.
extern "C" fn on_sm_error(
    _connection: SmcConn,
    _swap: c_int,
    minor_opcode: c_int,
    _sequence: c_ulong,
    class: c_int,
    _severity: c_int,
    _values: *mut c_void,
) {
    warn!("the X session manager refused a message: error {class} of message {minor_opcode}");
}

/// Why Vaultime is no client of an X session manager.
#[derive(Debug)]
pub(super) enum Refused {
    /// None tells where it listens, or libSM does not load.
    NotServed(&'static str),
    /// The one named did not take Vaultime.
    Failed(String),
}

/// How Vaultime's time as a client of the X session manager ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Over {
    /// The session ended, and Vaultime quit.
    Ended,
    /// The connection failed or the manager left.
    Disconnected,
}

impl fmt::Display for Over {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ended => "the session ended",
            Self::Disconnected => "the connection to it ended",
        })
    }
}

/// A notice of the manager, as a callback took it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    /// Save, at a logout with `shutdown` set.
    SaveYourself { shutdown: bool },
    /// The session ends now.
    Die,
    /// The logout was called off.
    ShutdownCancelled,
    /// Every client saved.
    SaveComplete,
}

/// What the connection does after a notice.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// Tells the manager the save is done.
    Done,
    /// Leaves the manager, and Vaultime quits.
    Leave,
    Nothing,
}

/// Registers with the X session manager `SESSION_MANAGER` names and does
/// what each notice asks through `ending`, until the session ended or the
/// manager left.
pub(super) fn listen(ending: &Arc<dyn Ending>) -> Result<Over, Refused> {
    let Some(manager) = std::env::var_os(SESSION_MANAGER).filter(|value| !value.is_empty()) else {
        return Err(Refused::NotServed("no X session manager runs"));
    };
    let manager = CString::new(std::os::unix::ffi::OsStrExt::as_bytes(manager.as_os_str()))
        .map_err(|_| Refused::Failed("SESSION_MANAGER holds a zero byte".into()))?;
    listen_at(&manager, ending)
}

/// `listen` for the manager at the network ids `manager`.
fn listen_at(manager: &CStr, ending: &Arc<dyn Ending>) -> Result<Over, Refused> {
    let lib = Lib::get().ok_or(Refused::NotServed("libSM and libICE do not load"))?;
    let notices: Box<RefCell<Vec<Notice>>> = Box::default();
    let data = std::ptr::from_ref(&*notices).cast_mut().cast::<c_void>();
    let mut callbacks = SmcCallbacks {
        save_yourself: Callback {
            callback: on_save_yourself,
            client_data: data,
        },
        die: Callback {
            callback: on_die,
            client_data: data,
        },
        save_complete: Callback {
            callback: on_save_complete,
            client_data: data,
        },
        shutdown_cancelled: Callback {
            callback: on_shutdown_cancelled,
            client_data: data,
        },
    };
    let mut client_id: *mut c_char = std::ptr::null_mut();
    let mut error = [0_u8; XSMP_ERROR_BYTES];
    // SAFETY: every pointer is valid for the call, `notices` outlives the
    // connection, as it is closed before this returns or the process ends,
    // and libSM writes at most `XSMP_ERROR_BYTES` bytes of error.
    let connection = unsafe {
        (lib.open)(
            manager.as_ptr().cast_mut(),
            std::ptr::null_mut(),
            PROTOCOL.0,
            PROTOCOL.1,
            SAVE_YOURSELF_MASK | DIE_MASK | SAVE_COMPLETE_MASK | SHUTDOWN_CANCELLED_MASK,
            &raw mut callbacks,
            std::ptr::null(),
            &raw mut client_id,
            XSMP_ERROR_BYTES as c_int,
            error.as_mut_ptr().cast(),
        )
    };
    if connection.is_null() {
        return Err(Refused::Failed(written(&error)));
    }
    if !client_id.is_null() {
        // SAFETY: libSM made the id with malloc for the caller to free.
        unsafe { libc::free(client_id.cast()) };
    }
    let properties = Properties::of_this_process();
    properties.send(lib, connection);
    info!("the X session manager tells Vaultime of the session's end");
    Ok(answer_notices(lib, connection, &notices, ending))
}

/// Answers the notices the manager sends on `connection`, which the
/// callbacks put in `notices`, until the session ended or the manager left.
fn answer_notices(
    lib: &Lib,
    connection: SmcConn,
    notices: &RefCell<Vec<Notice>>,
    ending: &Arc<dyn Ending>,
) -> Over {
    // SAFETY: the connection is open.
    let ice = unsafe { (lib.ice_connection)(connection) };
    // SAFETY: as above.
    let fd = unsafe { (lib.connection_number)(ice) };
    loop {
        // What the last messages brought, at first any that came with the
        // registration.
        let taken = std::mem::take(&mut *notices.borrow_mut());
        for notice in taken {
            match act_on(notice, ending) {
                // SAFETY: the connection is open.
                Reply::Done => unsafe { (lib.save_yourself_done)(connection, 1) },
                Reply::Leave => {
                    // SAFETY: as above, and it is not used after.
                    unsafe { (lib.close)(connection, 0, std::ptr::null_mut()) };
                    ending.quit();
                    return Over::Ended;
                }
                Reply::Nothing => {}
            }
        }
        if let Err(error) = wait_readable(fd) {
            warn!("could not wait for the X session manager: {error}");
            break;
        }
        // SAFETY: the connection is open, and the callbacks it runs only
        // push to `notices`, which no borrow holds meanwhile.
        let processed =
            unsafe { (lib.process_messages)(ice, std::ptr::null_mut(), std::ptr::null_mut()) };
        if processed != PROCESSED {
            break;
        }
    }
    // SAFETY: the connection failed, which this lets go of, and it is not
    // used after.
    unsafe { (lib.close)(connection, 0, std::ptr::null_mut()) };
    Over::Disconnected
}

/// Does what `notice` asks through `ending` and says what the connection
/// does after.
fn act_on(notice: Notice, ending: &Arc<dyn Ending>) -> Reply {
    match notice {
        Notice::SaveYourself { shutdown } => {
            // Only a logout gets a checkpoint, which one called off leaves
            // as it is, while the save of a checkpoint of the session or
            // the first one after the registration only gets its answer.
            if shutdown {
                let noting = Arc::clone(ending);
                if !within(SESSION_END_CHECKPOINT_WAIT, move || noting.checkpoint()) {
                    warn!(
                        "the checkpoint took longer than the X session manager should wait, so it goes on alone"
                    );
                }
            }
            Reply::Done
        }
        Notice::Die => {
            let closing = Arc::clone(ending);
            if !within(SESSION_END_CLOSE_WAIT, move || closing.close()) {
                warn!("the sessions took longer to close than the end of the session waits");
            }
            Reply::Leave
        }
        Notice::ShutdownCancelled => {
            info!("the end of the session was called off");
            Reply::Nothing
        }
        Notice::SaveComplete => Reply::Nothing,
    }
}

/// The text libSM or libICE wrote into `buffer`, up to its first zero or
/// its end, as neither promises to end it with one.
fn written(buffer: &[u8]) -> String {
    CStr::from_bytes_until_nul(buffer).map_or_else(
        |_| String::from_utf8_lossy(buffer).into_owned(),
        |text| text.to_string_lossy().into_owned(),
    )
}

/// Waits until `fd` has something to read, or failed.
fn wait_readable(fd: c_int) -> io::Result<()> {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: one valid `pollfd`, which the call fills.
        if unsafe { libc::poll(&raw mut poll, 1, -1) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The notices of `data`, the list the connection was opened with.
///
/// # Safety
///
/// `data` points to the `RefCell` of `listen_at`, on its thread.
unsafe fn notices<'a>(data: *mut c_void) -> &'a RefCell<Vec<Notice>> {
    // SAFETY: as the caller holds.
    unsafe { &*data.cast::<RefCell<Vec<Notice>>>() }
}

extern "C" fn on_save_yourself(
    _connection: SmcConn,
    data: *mut c_void,
    _save_type: c_int,
    shutdown: c_int,
    _interact_style: c_int,
    _fast: c_int,
) {
    // SAFETY: libSM hands back the data of `listen_at` on its thread.
    let notices = unsafe { notices(data) };
    notices.borrow_mut().push(Notice::SaveYourself {
        shutdown: shutdown != 0,
    });
}

extern "C" fn on_die(_connection: SmcConn, data: *mut c_void) {
    // SAFETY: as above.
    unsafe { notices(data) }.borrow_mut().push(Notice::Die);
}

extern "C" fn on_save_complete(_connection: SmcConn, data: *mut c_void) {
    // SAFETY: as above.
    unsafe { notices(data) }
        .borrow_mut()
        .push(Notice::SaveComplete);
}

extern "C" fn on_shutdown_cancelled(_connection: SmcConn, data: *mut c_void) {
    // SAFETY: as above.
    unsafe { notices(data) }
        .borrow_mut()
        .push(Notice::ShutdownCancelled);
}

/// The properties a client sets, which the protocol asks of every client:
/// its program, how to start and clone it, its user, its process and that
/// the manager never starts it.
struct Properties(Vec<(&'static str, &'static str, Vec<Vec<u8>>)>);

impl Properties {
    fn of_this_process() -> Self {
        let program = std::env::current_exe().map_or_else(
            |_| b"vaultime".to_vec(),
            |exe| std::os::unix::ffi::OsStrExt::as_bytes(exe.as_os_str()).to_vec(),
        );
        let user = std::env::var("USER").unwrap_or_else(|_| {
            // SAFETY: always succeeds.
            unsafe { libc::getuid() }.to_string()
        });
        Self(vec![
            ("Program", ARRAY8, vec![program.clone()]),
            ("RestartCommand", LIST_OF_ARRAY8, vec![program.clone()]),
            ("CloneCommand", LIST_OF_ARRAY8, vec![program]),
            ("UserID", ARRAY8, vec![user.into_bytes()]),
            (
                "ProcessID",
                ARRAY8,
                vec![std::process::id().to_string().into_bytes()],
            ),
            ("RestartStyleHint", CARD8, vec![vec![RESTART_NEVER]]),
        ])
    }

    /// Sets them on `connection`.
    fn send(&self, lib: &Lib, connection: SmcConn) {
        let names: Vec<(CString, CString)> = self
            .0
            .iter()
            .map(|(name, kind, _)| {
                (
                    CString::new(*name).unwrap_or_default(),
                    CString::new(*kind).unwrap_or_default(),
                )
            })
            .collect();
        let mut values: Vec<Vec<SmPropValue>> = self
            .0
            .iter()
            .map(|(_, _, values)| {
                values
                    .iter()
                    .map(|value| SmPropValue {
                        length: c_int::try_from(value.len()).unwrap_or(0),
                        value: value.as_ptr().cast_mut().cast(),
                    })
                    .collect()
            })
            .collect();
        let mut props: Vec<SmProp> = names
            .iter()
            .zip(values.iter_mut())
            .map(|((name, kind), values)| SmProp {
                name: name.as_ptr().cast_mut(),
                kind: kind.as_ptr().cast_mut(),
                num_vals: c_int::try_from(values.len()).unwrap_or(0),
                vals: values.as_mut_ptr(),
            })
            .collect();
        let mut pointers: Vec<*mut SmProp> = props.iter_mut().map(std::ptr::from_mut).collect();
        // SAFETY: every pointer lives through the call, which copies what
        // it points to into the message, and writes through none.
        unsafe {
            (lib.set_properties)(
                connection,
                c_int::try_from(pointers.len()).unwrap_or(0),
                pointers.as_mut_ptr(),
            );
        }
    }
}

#[cfg(test)]
mod tests;
