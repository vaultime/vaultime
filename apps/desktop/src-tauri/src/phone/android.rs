// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the core needs from Android before it reaches a cloud server: the
//! system's certificate checks and the Keystore for the sign-in and keys.

use jni::JavaVM;
use jni::objects::JObject;

/// Sets both up once the window gave the core the app's context. A part
/// that fails leaves only the cloud backup without it, which says so.
pub(crate) fn prepare() {
    match certificate_checks() {
        Ok(()) => log::info!("certificate checks set up"),
        Err(error) => log::error!("certificate checks could not be set up: {error}"),
    }
    match android_native_keyring_store::Store::new() {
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
        // SAFETY: as above. The verifier takes a global reference of its own.
        let app = unsafe { JObject::from_raw(env, context.context().cast()) };
        rustls_platform_verifier::android::init_with_env(env, app)
    })
}
