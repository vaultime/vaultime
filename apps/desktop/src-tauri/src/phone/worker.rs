// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the worker in Kotlin enters a pass in the background, `PhoneSync`
//! in the app. It runs in the app's process, also before or without the
//! window, so it sets up the log, the panic hook, the certificate checks
//! and the Keystore itself, each once in the process, from the context it
//! gets, never through ndk-context. A panic never crosses into Java, which
//! would end the process.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jni::objects::{JObject, JString};
use jni::sys::jint;
use jni::{EnvUnowned, Outcome as Called, jni_sig, jni_str};

use super::pass::{self, Limits, Outcome};
use super::shared::CORE;
use super::side::{PhoneSide, Snapshot};
use crate::constants::{
    LOG_FOLDER, PHONE_PASS_BUDGET_SECS, PHONE_PASS_DONE, PHONE_PASS_OWED, PHONE_PASS_WAITS,
};

/// Runs one pass on the data folder `data_dir` with what the phone told in
/// `snapshot`, JSON, see `side::Snapshot`, and the application's `context`,
/// until the worker's own `stopped`, a `java.util.concurrent.atomic`
/// `AtomicBoolean`, is set. Returns `PHONE_PASS_OWED` when work is owed,
/// `PHONE_PASS_WAITS` when the play its copy brought still waits, also
/// after a failure or a panic, which the log says, else `PHONE_PASS_DONE`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_vaultime_app_PhoneSync_00024Companion_pass<'caller>(
    mut env: EnvUnowned<'caller>,
    _companion: JObject<'caller>,
    context: JObject<'caller>,
    data_dir: JString<'caller>,
    snapshot: JString<'caller>,
    stopped: JObject<'caller>,
) -> jint {
    let called = env.with_env(|env| -> Result<Outcome, jni::errors::Error> {
        let data_dir = PathBuf::from(data_dir.try_to_string(env)?);
        crate::logs::attach(&data_dir.join(LOG_FOLDER), crate::logs::Style::Phone);
        crate::boot::log_panics();
        let vm = env.get_java_vm()?;
        // SAFETY: the VM is the process's own, and the context a local
        // reference of this call, which holds while it runs.
        unsafe { super::android::prepare(vm.get_raw().cast(), context.as_raw().cast()) };
        let snapshot = snapshot.try_to_string(env)?;
        let side: Arc<dyn PhoneSide> = match serde_json::from_str::<Snapshot>(&snapshot) {
            Ok(snapshot) => Arc::new(snapshot),
            Err(error) => {
                log::error!("the worker's snapshot does not read: {error}");
                return Ok(Outcome::Waits);
            }
        };
        let stopped = env.new_global_ref(&stopped)?;
        let stopped = || {
            vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
                env.call_method(stopped.as_obj(), jni_str!("get"), jni_sig!("()Z"), &[])?
                    .z()
            })
            // A flag that does not read ends the pass, as a stop would.
            .unwrap_or(true)
        };
        let limits = Limits::new(&stopped, Duration::from_secs(PHONE_PASS_BUDGET_SECS));
        Ok(pass::pass(&CORE, &data_dir, &side, &limits))
    });
    match called.into_outcome() {
        Called::Ok(Outcome::Owed) => PHONE_PASS_OWED,
        Called::Ok(Outcome::Waits) => PHONE_PASS_WAITS,
        Called::Ok(Outcome::Done) => PHONE_PASS_DONE,
        Called::Err(error) => {
            log::error!("the pass in the background failed: {error}");
            PHONE_PASS_WAITS
        }
        Called::Panic(_) => {
            log::error!("the pass in the background panicked");
            PHONE_PASS_WAITS
        }
    }
}
