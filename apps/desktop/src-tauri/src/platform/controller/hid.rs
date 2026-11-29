// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Input reports of controllers that `XInput` does not see. Most controllers
//! describe their reports to Windows, but those of Sony and Nintendo switch
//! to layouts of their own once Steam talks to them. The layouts follow
//! SDL's HIDAPI drivers.

use super::Axis;

const SONY: u16 = 0x054C;
const NINTENDO: u16 = 0x057E;

/// Both models of the `DualShock` 4, its Strikepad model and its wireless
/// adapter.
const DUALSHOCK_4: [u16; 4] = [0x05C4, 0x05C5, 0x09CC, 0x0BA0];
/// The `DualSense` and its Edge model.
const DUALSENSE: [u16; 2] = [0x0CE6, 0x0DF2];
/// Joy-Con, the Joy-Con charging grip and the Switch Pro Controller.
const SWITCH: [u16; 4] = [0x2006, 0x2007, 0x2009, 0x200E];

const PLAYSTATION_STATE: u8 = 0x01;
/// Bluetooth states of the `DualShock` 4 once Steam turned on its full reports.
const DUALSHOCK_4_BT_STATES: std::ops::RangeInclusive<u8> = 0x11..=0x19;
const DUALSHOCK_4_BT_LEN: usize = 78;
const DUALSHOCK_4_BT_HAS_INPUT: u8 = 0x80;
const DUALSENSE_BT_STATE: u8 = 0x31;
/// Lengths of the short `DualSense` state over Bluetooth, as Windows pads it.
const DUALSENSE_SHORT_LENS: [usize; 2] = [10, 78];
/// The third button byte of the short states counts reports in its upper
/// six bits.
const PLAYSTATION_COUNTER_FREE: u8 = 0x03;

const SWITCH_FULL_STATES: [u8; 2] = [0x30, 0x31];
const SWITCH_STICK_MAX: i64 = 0xFFF;

pub const GENERIC_DESKTOP: u16 = 0x01;
const SIMULATION: u16 = 0x02;
const BUTTON_PAGE: u16 = 0x09;
const CONSUMER: u16 = 0x0C;
/// X, Y, Z, Rx, Ry, Rz, slider, dial, wheel and hat switch.
const GENERIC_AXES: std::ops::RangeInclusive<u16> = 0x30..=0x39;

/// Controllers whose reports this module reads itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    DualShock4,
    DualSense,
    Switch,
}

impl Family {
    pub fn of(vendor: u16, product: u16) -> Option<Self> {
        match vendor {
            SONY if DUALSHOCK_4.contains(&product) => Some(Self::DualShock4),
            SONY if DUALSENSE.contains(&product) => Some(Self::DualSense),
            NINTENDO if SWITCH.contains(&product) => Some(Self::Switch),
            _ => None,
        }
    }

    /// Reads `report` if it is a state in this family's own layout.
    pub fn parse(self, report: &[u8]) -> Option<Report> {
        match self {
            Self::DualShock4 => dualshock_4(report),
            Self::DualSense => dualsense(report),
            Self::Switch => switch(report),
        }
    }
}

/// Which layout a report came in. A controller may send several, and the
/// axes of one only compare with the same layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    PlayStation,
    DualSense,
    Switch,
    /// A report the controller describes, by its report ID.
    Described(u8),
}

/// The parts of a report that move under a player's hands: buttons, sticks,
/// triggers and pads. Motion sensors, counters and the battery are left out,
/// as they change while the controller lies still.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub layout: Layout,
    /// One bit per button, the hat included.
    pub buttons: u128,
    pub axes: Vec<AxisValue>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisValue {
    pub value: i64,
    pub minimum: i64,
    pub maximum: i64,
}

impl AxisValue {
    fn byte(value: u8) -> Self {
        Self {
            value: value.into(),
            minimum: 0,
            maximum: u8::MAX.into(),
        }
    }
}

/// What a controller sent before, per layout, to tell a hand on it from
/// noise.
#[derive(Default)]
pub struct Pad {
    layouts: Vec<Seen>,
}

struct Seen {
    layout: Layout,
    buttons: u128,
    axes: Vec<Axis>,
}

impl Pad {
    /// Whether `report` shows a hand on the controller: a button changed or
    /// an axis moved further than noise does. The first report of a layout
    /// only sets where its axes rest.
    pub fn is_input(&mut self, report: &Report) -> bool {
        let seen = self
            .layouts
            .iter_mut()
            .find(|seen| seen.layout == report.layout && seen.axes.len() == report.axes.len());
        let Some(seen) = seen else {
            self.layouts.push(Seen {
                layout: report.layout,
                buttons: report.buttons,
                axes: report
                    .axes
                    .iter()
                    .map(|axis| Axis::new(axis.value, axis.minimum, axis.maximum))
                    .collect(),
            });
            return false;
        };
        let mut input = seen.buttons != report.buttons;
        seen.buttons = report.buttons;
        for (axis, value) in seen.axes.iter_mut().zip(&report.axes) {
            input |= axis.moved_to(value.value);
        }
        input
    }

    /// Whether the controller sent a state yet.
    pub fn reported(&self) -> bool {
        !self.layouts.is_empty()
    }
}

fn dualshock_4(report: &[u8]) -> Option<Report> {
    match *report.first()? {
        PLAYSTATION_STATE => playstation_short(&report[1..]),
        id if DUALSHOCK_4_BT_STATES.contains(&id)
            && report.len() >= DUALSHOCK_4_BT_LEN
            && report[1] & DUALSHOCK_4_BT_HAS_INPUT != 0 =>
        {
            playstation_short(&report[3..])
        }
        _ => None,
    }
}

fn dualsense(report: &[u8]) -> Option<Report> {
    match *report.first()? {
        PLAYSTATION_STATE if DUALSENSE_SHORT_LENS.contains(&report.len()) => {
            playstation_short(&report[1..])
        }
        PLAYSTATION_STATE => dualsense_full(&report[1..]),
        DUALSENSE_BT_STATE => dualsense_full(report.get(2..)?),
        _ => None,
    }
}

/// Both sticks, three button bytes with the hat, then both triggers.
fn playstation_short(state: &[u8]) -> Option<Report> {
    let state = state.get(..9)?;
    Some(Report {
        layout: Layout::PlayStation,
        buttons: u32::from_le_bytes([state[4], state[5], state[6] & PLAYSTATION_COUNTER_FREE, 0])
            .into(),
        axes: [state[0], state[1], state[2], state[3], state[7], state[8]]
            .map(AxisValue::byte)
            .to_vec(),
    })
}

/// Both sticks, both triggers, a counter, then the buttons with the hat.
fn dualsense_full(state: &[u8]) -> Option<Report> {
    let state = state.get(..10)?;
    Some(Report {
        layout: Layout::DualSense,
        buttons: u32::from_le_bytes([state[7], state[8], state[9], 0]).into(),
        axes: state[..6].iter().copied().map(AxisValue::byte).collect(),
    })
}

/// A counter, the battery, three button bytes, then both sticks with 12 bits
/// per axis. The short state of a Switch controller is one it describes.
fn switch(report: &[u8]) -> Option<Report> {
    if !SWITCH_FULL_STATES.contains(report.first()?) {
        return None;
    }
    let state = report.get(1..12)?;
    let axes = [5, 8]
        .into_iter()
        .flat_map(|at| {
            let (low, middle, high) = (state[at], state[at + 1], state[at + 2]);
            [
                i64::from(low) | (i64::from(middle & 0x0F) << 8),
                i64::from(middle >> 4) | (i64::from(high) << 4),
            ]
        })
        .map(|value| AxisValue {
            value,
            minimum: 0,
            maximum: SWITCH_STICK_MAX,
        })
        .collect();
    Some(Report {
        layout: Layout::Switch,
        buttons: u32::from_le_bytes([state[2], state[3], state[4], 0]).into(),
        axes,
    })
}

/// Whether a value a controller describes is a stick, trigger, wheel, pedal
/// or hat.
pub fn is_axis(page: u16, usage: u16) -> bool {
    page == SIMULATION || (page == GENERIC_DESKTOP && GENERIC_AXES.contains(&usage))
}

/// Folds the pressed buttons a controller describes into the bits of a
/// report. Buttons 1 to 128 get a bit each, the D-pad and system buttons of
/// Generic Desktop and the media buttons share them. Flags of other pages,
/// such as a battery that charges, are no hand on the controller.
pub fn fold_buttons(pressed: impl IntoIterator<Item = (u16, u16)>) -> u128 {
    pressed
        .into_iter()
        .filter(|&(page, _)| [BUTTON_PAGE, GENERIC_DESKTOP, CONSUMER].contains(&page))
        .fold(0, |bits, (page, usage)| {
            let bit = if page == BUTTON_PAGE {
                usage.wrapping_sub(1)
            } else {
                usage.wrapping_add(page)
            };
            bits | 1 << (bit % u128::BITS as u16)
        })
}

/// The range of a described value, and whether it is signed. A descriptor
/// that writes an unsigned maximum in too few bytes reads as negative, so
/// such a range is taken as unsigned values of the field's size, and one
/// that is empty even then as the whole field.
pub fn logical_range(minimum: i32, maximum: i32, bits: u16) -> (i64, i64, bool) {
    if minimum < maximum {
        return (minimum.into(), maximum.into(), minimum < 0);
    }
    let mask = field_mask(bits);
    let (minimum, maximum) = (i64::from(minimum) & mask, i64::from(maximum) & mask);
    if minimum < maximum {
        (minimum, maximum, false)
    } else {
        (0, mask, false)
    }
}

/// A described signed value. Windows hands over the bits of the field.
pub fn sign_extend(raw: u32, bits: u16) -> i64 {
    let bits = u32::from(bits.clamp(1, 32));
    let shift = i64::BITS - bits;
    (i64::from(raw) << shift) >> shift
}

fn field_mask(bits: u16) -> i64 {
    (1_i64 << bits.clamp(1, 32)) - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds reports to a fresh pad and returns which ones counted.
    fn inputs(family: Family, reports: &[Vec<u8>]) -> Vec<bool> {
        let mut pad = Pad::default();
        reports
            .iter()
            .map(|report| pad.is_input(&family.parse(report).expect("a state")))
            .collect()
    }

    #[test]
    fn finds_families_by_vendor_and_product() {
        assert_eq!(Family::of(SONY, 0x0CE6), Some(Family::DualSense));
        assert_eq!(Family::of(SONY, 0x09CC), Some(Family::DualShock4));
        assert_eq!(Family::of(NINTENDO, 0x2009), Some(Family::Switch));
        // An unknown Sony device is left alone.
        assert_eq!(Family::of(SONY, 0x0268), None);
    }

    /// A short Sony state at rest: centered sticks, no hat.
    fn short_state() -> [u8; 9] {
        [0x80, 0x80, 0x80, 0x80, 0x08, 0, 0, 0, 0]
    }

    #[test]
    fn reads_the_dualshock_4_over_usb_and_bluetooth() {
        let usb = |change: fn(&mut [u8; 9])| {
            let mut state = short_state();
            change(&mut state);
            let mut report = vec![PLAYSTATION_STATE];
            report.extend_from_slice(&state);
            report.resize(64, 0);
            report
        };
        let rest = usb(|_| {});
        // The upper bits of the third button byte count reports.
        let counted = usb(|s| s[6] = 0xFC);
        let hat = usb(|s| s[4] = 0x02);
        let stick = usb(|s| s[2] = 0xF0);
        let wobble = usb(|s| s[0] = 0x88);
        assert_eq!(
            inputs(
                Family::DualShock4,
                &[rest.clone(), counted, wobble, hat, rest, stick]
            ),
            [false, false, false, true, true, true]
        );

        let bluetooth = |flags: u8, change: fn(&mut [u8; 9])| {
            let mut state = short_state();
            change(&mut state);
            let mut report = vec![0x11, flags, 0];
            report.extend_from_slice(&state);
            report.resize(DUALSHOCK_4_BT_LEN, 0);
            report
        };
        let rest = bluetooth(DUALSHOCK_4_BT_HAS_INPUT, |_| {});
        let cross = bluetooth(DUALSHOCK_4_BT_HAS_INPUT, |s| s[4] = 0x28);
        assert_eq!(inputs(Family::DualShock4, &[rest, cross]), [false, true]);
        assert_eq!(Family::DualShock4.parse(&bluetooth(0, |_| {})), None);
    }

    #[test]
    fn reads_the_dualsense_short_and_full() {
        let mut short = vec![PLAYSTATION_STATE];
        short.extend_from_slice(&short_state());
        assert_eq!(short.len(), DUALSENSE_SHORT_LENS[0]);
        assert_eq!(
            Family::DualSense.parse(&short).unwrap().layout,
            Layout::PlayStation
        );

        let full = |bluetooth: bool, change: fn(&mut [u8])| {
            let mut report = if bluetooth {
                vec![DUALSENSE_BT_STATE, 0]
            } else {
                vec![PLAYSTATION_STATE]
            };
            let mut state = vec![0x80, 0x80, 0x80, 0x80, 0, 0, 0, 0x08, 0, 0];
            // Sequence, motion and touchpad data change all the time.
            state.extend_from_slice(&[0x5A; 40]);
            change(&mut state);
            report.extend_from_slice(&state);
            report.resize(if bluetooth { 78 } else { 64 }, 0);
            report
        };
        for bluetooth in [false, true] {
            let rest = full(bluetooth, |_| {});
            let counter = full(bluetooth, |s| s[6] = 0x77);
            let motion = full(bluetooth, |s| s[15..27].fill(0x11));
            let trigger = full(bluetooth, |s| s[5] = 0xFF);
            let mute = full(bluetooth, |s| s[9] = 0x04);
            assert_eq!(
                Family::DualSense.parse(&rest).unwrap().layout,
                Layout::DualSense
            );
            assert_eq!(
                inputs(
                    Family::DualSense,
                    &[rest.clone(), counter, motion, trigger, rest, mute]
                ),
                [false, false, false, true, true, true]
            );
        }
    }

    #[test]
    fn reads_the_full_switch_state() {
        let state = |change: fn(&mut [u8])| {
            let mut report = vec![0x30_u8; 49];
            // Counter, battery, no buttons, both sticks centered at 0x800.
            report[1..12]
                .copy_from_slice(&[0x10, 0x8E, 0, 0, 0, 0x00, 0x08, 0x80, 0x00, 0x08, 0x80]);
            change(&mut report);
            report
        };
        let rest = state(|_| {});
        let counted = state(|r| r[1] = 0x11);
        let a = state(|r| r[3] = 0x08);
        // The right stick pushed up: Y is the upper 12 bits of its 3 bytes.
        let stick = state(|r| r[11] = 0xF0);
        let parsed = Family::Switch.parse(&rest).unwrap();
        assert_eq!(parsed.axes[0].value, 0x800);
        assert_eq!(parsed.axes[1].value, 0x800);
        assert_eq!(
            inputs(Family::Switch, &[rest.clone(), counted, a, rest, stick]),
            [false, false, true, true, true]
        );
        assert_eq!(Family::Switch.parse(&[0x3F, 0, 0, 0x08]), None);
    }

    #[test]
    fn keeps_each_layout_apart() {
        let mut pad = Pad::default();
        let report = |layout, buttons, value| Report {
            layout,
            buttons,
            axes: vec![AxisValue::byte(value)],
        };
        assert!(!pad.reported());
        assert!(!pad.is_input(&report(Layout::Described(1), 0, 0x80)));
        assert!(pad.reported());
        // A battery report in between does not reset the gamepad report.
        assert!(!pad.is_input(&report(Layout::Described(2), 0, 0x10)));
        assert!(pad.is_input(&report(Layout::Described(1), 0b100, 0x80)));
        assert!(!pad.is_input(&report(Layout::Described(2), 0, 0x12)));
        assert!(pad.is_input(&report(Layout::Described(1), 0b100, 0xF0)));
    }

    #[test]
    fn folds_described_buttons() {
        assert_eq!(fold_buttons([]), 0);
        assert_eq!(fold_buttons([(BUTTON_PAGE, 1), (BUTTON_PAGE, 3)]), 0b101);
        assert_eq!(fold_buttons([(BUTTON_PAGE, 128)]), 1 << 127);
        // The D-pad of Generic Desktop counts, a charging battery and vendor
        // pages do not.
        assert_ne!(fold_buttons([(GENERIC_DESKTOP, 0x90)]), 0);
        assert_ne!(fold_buttons([(CONSUMER, 0x223)]), 0);
        assert_eq!(fold_buttons([(0x85, 0x44)]), 0);
        assert_eq!(fold_buttons([(0xFF00, 1)]), 0);
    }

    #[test]
    fn reads_described_ranges() {
        assert!(is_axis(GENERIC_DESKTOP, 0x30));
        assert!(is_axis(GENERIC_DESKTOP, 0x39));
        assert!(is_axis(SIMULATION, 0xC4));
        assert!(!is_axis(GENERIC_DESKTOP, 0x3B));
        assert!(!is_axis(0xFF00, 0x30));

        assert_eq!(logical_range(0, 255, 8), (0, 255, false));
        assert_eq!(logical_range(-127, 127, 8), (-127, 127, true));
        // 0..255 written in one byte reads as 0..-1.
        assert_eq!(logical_range(0, -1, 8), (0, 255, false));
        assert_eq!(logical_range(0, -1, 16), (0, 65_535, false));
        // An empty range takes the whole field, so jitter stays below a step.
        assert_eq!(logical_range(0, 0, 8), (0, 255, false));

        assert_eq!(sign_extend(0xFB, 8), -5);
        assert_eq!(sign_extend(0x05, 8), 5);
        assert_eq!(sign_extend(0x8000, 16), -32_768);
        assert_eq!(sign_extend(u32::MAX, 32), -1);
    }
}
