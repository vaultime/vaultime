// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Controllers on macOS through Apple's `GameController` framework. It hands
//! out controller state on the main queue, so everything that touches it
//! runs there and the tracker only reads the atomics it leaves behind.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use log::info;
use objc2::rc::Retained;
use objc2::{ClassType, sel};
use objc2_game_controller::{
    GCController, GCControllerButtonInput, GCControllerElement, GCDevice, GCExtendedGamepad,
};

use super::Pad;

pub const STRATEGY: &str = "game_controller";

/// The label below macOS 11.3, where no controller is read, as on a system
/// without a controller reader.
pub const NO_STRATEGY: &str = "none";

/// `GameController` reports sticks from -1 to 1 and triggers from 0 to 1.
/// Scaled to the 16 bits other controller APIs report, the noise rule of
/// `Axis` works on whole numbers.
const AXIS_UNITS: i16 = i16::MAX;
const STICK: (i64, i64) = (-(AXIS_UNITS as i64), AXIS_UNITS as i64);
const TRIGGER: (i64, i64) = (0, AXIS_UNITS as i64);

/// Both sticks with two axes each, then both triggers.
const AXES: [(i64, i64); 6] = [STICK, STICK, STICK, STICK, TRIGGER, TRIGGER];

static INPUT: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicUsize = AtomicUsize::new(0);

pub fn input_since_last_poll() -> bool {
    DispatchQueue::main().exec_async(refresh);
    INPUT.swap(false, Ordering::Relaxed)
}

pub fn connected_count() -> usize {
    CONNECTED.load(Ordering::Relaxed)
}

/// Starts reading controllers that came since the last tick. Runs on the
/// main queue. A gamepad that already has a handler is read already.
fn refresh() {
    if !background_events_supported() {
        static TOLD: Once = Once::new();
        TOLD.call_once(|| info!("controllers count from macOS 11.3"));
        return;
    }
    // SAFETY: called on the main queue, where GameController hands out its
    // controllers and calls the handlers.
    let controllers = unsafe { GCController::controllers() }.to_vec();
    let mut connected = 0;
    for controller in &controllers {
        // SAFETY: as above, on the main queue.
        let Some(gamepad) = (unsafe { controller.extendedGamepad() }) else {
            continue;
        };
        connected += 1;
        // SAFETY: as above, on the main queue.
        if unsafe { gamepad.valueChangedHandler() }.is_null() {
            watch(controller, &gamepad);
        }
    }
    let before = CONNECTED.swap(connected, Ordering::Relaxed);
    if connected < before {
        info!("a controller left, {connected} connected");
    }
}

/// Whether this macOS lets an app in the background see controller input,
/// which 11.3 and later only do once asked. Safe on any thread, as it only
/// looks up a method.
pub fn background_events_supported() -> bool {
    GCController::class()
        .class_method(sel!(setShouldMonitorBackgroundEvents:))
        .is_some()
}

/// Asks for controller input while another app is in front. Only set once
/// a controller is there, as setting it before the first one connected
/// crashed on some macOS versions.
fn monitor_background_events() {
    // SAFETY: both exist from macOS 11.3, which `refresh` checked, and run on
    // the main queue.
    unsafe {
        if !GCController::shouldMonitorBackgroundEvents() {
            GCController::setShouldMonitorBackgroundEvents(true);
        }
    }
}

/// Sets the handler that counts the gamepad's input. `GameController` calls it
/// on the main queue for every change of a button, stick or trigger. Motion
/// is a profile of its own and never calls it.
fn watch(controller: &GCController, gamepad: &GCExtendedGamepad) {
    monitor_background_events();
    let (pressed, axes) = read(gamepad);
    let state = RefCell::new(Pad::new(pressed, axes, AXES));
    let handler = RcBlock::new(
        move |gamepad: NonNull<GCExtendedGamepad>, _element: NonNull<GCControllerElement>| {
            let mut pad = state.borrow_mut();
            // A read takes some 25 calls, hundreds of times a second for a
            // moving stick, and until the next tick takes it, one input is
            // as good as many.
            if INPUT.load(Ordering::Relaxed) {
                pad.missed();
                return;
            }
            // SAFETY: GameController passes the gamepad that changed, alive
            // for the call.
            let (pressed, axes) = read(unsafe { gamepad.as_ref() });
            if pad.changed(pressed, axes) {
                INPUT.store(true, Ordering::Relaxed);
            }
        },
    );
    // SAFETY: the block takes the arguments GameController passes, which
    // copies it, and runs on the main queue like this call.
    unsafe { gamepad.setValueChangedHandler(RcBlock::as_ptr(&handler)) };
    // SAFETY: on the main queue.
    let name = unsafe { controller.vendorName() }
        .map_or_else(|| "without a name".to_owned(), |name| name.to_string());
    info!("reading controller {name}");
}

/// The pressed buttons as bits, and the axes of `AXES` in `AXIS_UNITS`.
fn read(gamepad: &GCExtendedGamepad) -> (u32, [i64; AXES.len()]) {
    // SAFETY: only called on the main queue, see `watch`. Every element
    // here exists from macOS 11, the optional ones may be missing.
    unsafe {
        let dpad = gamepad.dpad();
        let buttons: [Option<Retained<GCControllerButtonInput>>; 15] = [
            Some(gamepad.buttonA()),
            Some(gamepad.buttonB()),
            Some(gamepad.buttonX()),
            Some(gamepad.buttonY()),
            Some(gamepad.leftShoulder()),
            Some(gamepad.rightShoulder()),
            Some(gamepad.buttonMenu()),
            gamepad.buttonOptions(),
            gamepad.buttonHome(),
            gamepad.leftThumbstickButton(),
            gamepad.rightThumbstickButton(),
            Some(dpad.up()),
            Some(dpad.down()),
            Some(dpad.left()),
            Some(dpad.right()),
        ];
        let pressed = buttons
            .iter()
            .enumerate()
            .filter(|(_, button)| button.as_ref().is_some_and(|button| button.isPressed()))
            .fold(0, |bits, (bit, _)| bits | 1 << bit);
        let (left, right) = (gamepad.leftThumbstick(), gamepad.rightThumbstick());
        let axes = [
            left.xAxis().value(),
            left.yAxis().value(),
            right.xAxis().value(),
            right.yAxis().value(),
            gamepad.leftTrigger().value(),
            gamepad.rightTrigger().value(),
        ];
        (
            pressed,
            axes.map(|value| (value * f32::from(AXIS_UNITS)).round() as i64),
        )
    }
}
