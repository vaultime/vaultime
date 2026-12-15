// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the core needs from Android before it reaches a cloud server: the
//! system's certificate checks and the Keystore for the sign-in and keys,
//! and the process's VM with the application's context, which the store's
//! writes check their file through. Each is set up from the application's
//! context by whichever comes first, the window's start or a pass in the
//! background, and one that failed is tried again by the next. None of it
//! reads ndk-context, which only the window sets, once in the process, and
//! which a process the worker started never has.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use android_native_keyring_store::by_store::store::StoreConfig;
use android_native_keyring_store::{AndroidContext, Store};
use jni::objects::JObject;
use jni::refs::Global;
use jni::{Env, JavaVM};

use crate::secure_storage;

/// Whether the system's certificate checks are set up. The verifier stops
/// the app on a check it has to run without them.
static CERTIFICATE_CHECKS: AtomicBool = AtomicBool::new(false);

/// The process's VM and the application's context, kept from the first
/// `prepare` that could keep them.
static APP: OnceLock<App> = OnceLock::new();

struct App {
    vm: JavaVM,
    context: Global<JObject<'static>>,
}

/// Sets up in the process what is not set up yet. A part that fails leaves
/// only the cloud backup without it, which says so, until a later call sets
/// it up.
///
/// # Safety
///
/// `vm` is the process's VM and `context` a reference to the application's
/// context that holds while the call runs.
pub(crate) unsafe fn prepare(vm: *mut c_void, context: *mut c_void) {
    // The window and a pass may start at once, and the store goes in once.
    static PREPARING: Mutex<()> = Mutex::new(());
    let _preparing = PREPARING.lock().unwrap_or_else(PoisonError::into_inner);
    if APP.get().is_none() {
        // SAFETY: as the caller vouches.
        match unsafe { keep_app(vm, context) } {
            Ok(app) => drop(APP.set(app)),
            Err(error) => log::error!("the application's context could not be kept: {error}"),
        }
    }
    if !certificate_checks_ready() {
        // SAFETY: as the caller vouches.
        match unsafe { certificate_checks(vm, context) } {
            Ok(()) => {
                CERTIFICATE_CHECKS.store(true, Ordering::Release);
                log::info!("certificate checks set up");
            }
            Err(error) => log::error!("certificate checks could not be set up: {error}"),
        }
    }
    // Only with the context, which the store's writes check their file
    // through, see `with_app`.
    if APP.get().is_some() && keyring_core::get_default_store().is_none() {
        // SAFETY: as the caller vouches.
        match unsafe { open_store(vm, context) } {
            Ok(store) => {
                keyring_core::set_default_store(store);
                log::info!("the credential store opened");
            }
            Err(error) => log::error!("the credential store did not open: {error}"),
        }
    }
}

/// The VM and a global reference to the context of its own.
///
/// # Safety
///
/// As for `prepare`.
unsafe fn keep_app(vm: *mut c_void, context: *mut c_void) -> jni::errors::Result<App> {
    // SAFETY: the caller hands the process's own VM.
    let vm = unsafe { JavaVM::from_raw(vm.cast()) };
    let context = vm.attach_current_thread(|env| {
        // SAFETY: the reference holds while the call runs, as the caller
        // vouches. The wrapper only lends it to this call, as dropping it
        // deletes nothing.
        let app = unsafe { JObject::from_raw(env, context.cast()) };
        env.new_global_ref(&app)
    })?;
    Ok(App { vm, context })
}

/// Runs `call` on this thread, attached to the VM, with the application's
/// context, None before a `prepare` kept them.
pub(crate) fn with_app<T>(
    call: impl FnOnce(&mut Env, &JObject<'static>) -> jni::errors::Result<T>,
) -> Option<jni::errors::Result<T>> {
    let app = APP.get()?;
    Some(
        app.vm
            .attach_current_thread(|env| call(env, app.context.as_obj())),
    )
}

/// Hands the verifier the app's context, through which it asks Android
/// whether a server's certificate is to be trusted. It keeps a global
/// reference of its own.
///
/// # Safety
///
/// As for `prepare`.
unsafe fn certificate_checks(
    vm: *mut c_void,
    context: *mut c_void,
) -> Result<(), jni::errors::Error> {
    // SAFETY: the caller hands the process's own VM.
    let vm = unsafe { JavaVM::from_raw(vm.cast()) };
    vm.attach_current_thread(|env| {
        // SAFETY: as in `keep_app`.
        let app = unsafe { JObject::from_raw(env, context.cast()) };
        rustls_platform_verifier::android::init_with_env(env, app)
    })
}

/// The Keystore's store of the sign-in and keys, in the file earlier
/// versions kept it in, opened from the app's context. Its key needs no
/// unlocked phone, so work in the background reads it while the screen is
/// locked, once the phone was unlocked after its start.
///
/// # Safety
///
/// As for `prepare`.
unsafe fn open_store(
    vm: *mut c_void,
    context: *mut c_void,
) -> keyring_core::Result<std::sync::Arc<Store>> {
    let failed =
        |error: store_jni::errors::Error| keyring_core::Error::PlatformFailure(Box::new(error));
    // SAFETY: the caller hands the process's own VM.
    let vm = unsafe { store_jni::JavaVM::from_raw(vm.cast()) }.map_err(failed)?;
    let mut env = vm.attach_current_thread().map_err(failed)?;
    // SAFETY: the reference holds while the call runs, as the caller
    // vouches, and the store takes a global reference of its own.
    let app = unsafe { store_jni::objects::JObject::from_raw(context.cast()) };
    let context = AndroidContext::new(&mut env, &app)?;
    let file = HashMap::from([("filename", secure_storage::ANDROID_STORE_FILE)]);
    Store::new_with_context(context, StoreConfig::from_configuration(&file)?)
}

/// Whether a server's certificate can be checked.
pub(crate) fn certificate_checks_ready() -> bool {
    CERTIFICATE_CHECKS.load(Ordering::Acquire)
}
