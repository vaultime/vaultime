// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the core needs from Android before it reaches a cloud server: the
//! system's certificate checks and the Keystore for the sign-in and keys.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::JavaVM;
use jni::objects::JObject;

use crate::secure_storage;

/// Whether the system's certificate checks are set up. The verifier stops
/// the app on a check it has to run without them.
static CERTIFICATE_CHECKS: AtomicBool = AtomicBool::new(false);

/// Sets both up once the window gave the core the app's context. A part
/// that fails leaves only the cloud backup without it, which says so.
pub(crate) fn prepare() {
    match certificate_checks() {
        Ok(()) => {
            CERTIFICATE_CHECKS.store(true, Ordering::Release);
            log::info!("certificate checks set up");
        }
        Err(error) => log::error!("certificate checks could not be set up: {error}"),
    }
    let file = HashMap::from([("filename", secure_storage::ANDROID_STORE_FILE)]);
    match android_native_keyring_store::Store::new_with_configuration(&file) {
        Ok(store) => {
            keyring_core::set_default_store(store);
            log::info!("the credential store opened");
        }
        Err(error) => log::error!("the credential store did not open: {error}"),
    }
}

/// Hands the verifier the app's context, through which it asks Android
/// whether a server's certificate is to be trusted.
fn certificate_checks() -> Result<(), jni::errors::Error> {
    let context = ndk_context::android_context();
    // SAFETY: the window put the process's own VM and a global reference to
    // the application into ndk-context, which hold for as long as it runs.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) };
    vm.attach_current_thread(|env| {
        // SAFETY: the reference is a global one, where the wrapper asks for
        // a local one. JNI takes both alike, and the wrapper only lends it
        // to this call, as dropping it deletes nothing. The verifier keeps
        // a global reference of its own.
        let app = unsafe { JObject::from_raw(env, context.context().cast()) };
        rustls_platform_verifier::android::init_with_env(env, app)
    })
}

/// Whether a server's certificate can be checked.
pub(crate) fn certificate_checks_ready() -> bool {
    CERTIFICATE_CHECKS.load(Ordering::Acquire)
}
