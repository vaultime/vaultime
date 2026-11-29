// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Input reports of controllers that `XInput` does not see. Most controllers
//! describe their reports to Windows, but those of Valve, Sony and Nintendo
//! switch to layouts of their own once Steam talks to them. The layouts
//! follow SDL's HIDAPI drivers.

use super::Axis;

const VALVE: u16 = 0x28DE;
const SONY: u16 = 0x054C;
const NINTENDO: u16 = 0x057E;

/// Steam Controllers, wired or with their receivers, the one of 2026 also
/// over Bluetooth, and the Steam Deck. The first Steam Controller sends its
/// reports in pieces over Bluetooth, so it is left out there.
const STEAM_CONTROLLERS: [u16; 9] = [
    0x1101, 0x1102, 0x1142, 0x1201, 0x1205, 0x1302, 0x1303, 0x1304, 0x1305,
];
/// Both models of the `DualShock` 4, its Strikepad model and its wireless
/// adapter.
const DUALSHOCK_4: [u16; 4] = [0x05C4, 0x05C5, 0x09CC, 0x0BA0];
/// The `DualSense` and its Edge model.
const DUALSENSE: [u16; 2] = [0x0CE6, 0x0DF2];
/// Joy-Con, the Joy-Con charging grip and the Switch Pro Controller.
const SWITCH: [u16; 4] = [0x2006, 0x2007, 0x2009, 0x200E];

const TRITON_STATE: u8 = 0x42;
const TRITON_STATE_BLE: u8 = 0x45;
const TRITON_STATE_TIMESTAMP: u8 = 0x47;
/// Where the pads start in a Triton state, before and after the timestamp
/// of the timestamped state.
const TRITON_PADS: usize = 18;
const TRITON_PADS_AFTER_TIMESTAMP: usize = 20;

/// Older Steam Controllers and the Steam Deck use no report IDs, so their
/// reports start with 0, then each message with this version, its type and
/// its length.
const VALVE_REPORT_ID: u8 = 0;
const VALVE_VERSION: [u8; 2] = [0x01, 0x00];
const VALVE_HEADER_LEN: usize = 4;
const VALVE_STATE: u8 = 1;
const VALVE_BLE_STATE: u8 = 7;
const DECK_STATE: u8 = 9;
/// The analog triggers of the older Steam Controller sit in bytes 3 and 4
/// of its button bits.
const VALVE_TRIGGER_BITS: u64 = 0xFFFF << 24;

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
    Steam,
    DualShock4,
    DualSense,
    Switch,
}

impl Family {
    pub fn of(vendor: u16, product: u16) -> Option<Self> {
        match vendor {
            VALVE if STEAM_CONTROLLERS.contains(&product) => Some(Self::Steam),
            SONY if DUALSHOCK_4.contains(&product) => Some(Self::DualShock4),
            SONY if DUALSENSE.contains(&product) => Some(Self::DualSense),
            NINTENDO if SWITCH.contains(&product) => Some(Self::Switch),
            _ => None,
        }
    }

    /// Reads `report` if it is a state in this family's own layout.
    pub fn parse(self, report: &[u8]) -> Option<Report> {
        match self {
            Self::Steam => steam(report),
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
    SteamController,
    SteamDeck,
    Triton,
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
    fn stick(value: i16) -> Self {
        Self {
            value: value.into(),
            minimum: i16::MIN.into(),
            maximum: i16::MAX.into(),
        }
    }

    /// Steam triggers use the positive half of a signed 16-bit value.
    fn trigger(value: i64) -> Self {
        Self {
            value,
            minimum: 0,
            maximum: i16::MAX.into(),
        }
    }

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

fn steam(report: &[u8]) -> Option<Report> {
    match *report.first()? {
        TRITON_STATE | TRITON_STATE_BLE => triton(report, TRITON_PADS),
        TRITON_STATE_TIMESTAMP => triton(report, TRITON_PADS_AFTER_TIMESTAMP),
        _ => valve_message(report),
    }
}

/// The Steam Controller of 2026: a sequence number, the buttons, both
/// triggers, both sticks, then each pad with its pressure.
fn triton(report: &[u8], pads: usize) -> Option<Report> {
    let mut axes = vec![
        AxisValue::trigger(i16_at(report, 6)?.into()),
        AxisValue::trigger(i16_at(report, 8)?.into()),
    ];
    for at in [10, 12, 14, 16, pads, pads + 2, pads + 6, pads + 8] {
        axes.push(AxisValue::stick(i16_at(report, at)?));
    }
    Some(Report {
        layout: Layout::Triton,
        buttons: u32_at(report, 2)?.into(),
        axes,
    })
}

/// Windows keeps the report ID of 0 in front of the message, which hidapi
/// drops.
fn valve_message(report: &[u8]) -> Option<Report> {
    let header = 1;
    if report.first() != Some(&VALVE_REPORT_ID)
        || report.get(header..header + 2) != Some(&VALVE_VERSION[..])
    {
        return None;
    }
    let payload = report.get(header + VALVE_HEADER_LEN..)?;
    match report[header + 2] {
        VALVE_STATE | VALVE_BLE_STATE => steam_controller(payload),
        DECK_STATE => steam_deck(payload),
        _ => None,
    }
}

/// A packet number, the buttons with both triggers inside, then both pads.
/// The left pad doubles as the stick.
fn steam_controller(payload: &[u8]) -> Option<Report> {
    let buttons = u64_at(payload, 4)?;
    let mut axes = vec![AxisValue::byte(payload[7]), AxisValue::byte(payload[8])];
    for at in [12, 14, 16, 18] {
        axes.push(AxisValue::stick(i16_at(payload, at)?));
    }
    Some(Report {
        layout: Layout::SteamController,
        buttons: (buttons & !VALVE_TRIGGER_BITS).into(),
        axes,
    })
}

/// A packet number, the buttons, both pads, motion, then the triggers and
/// both sticks.
fn steam_deck(payload: &[u8]) -> Option<Report> {
    let mut axes = vec![
        AxisValue::trigger(u16_at(payload, 40)?.into()),
        AxisValue::trigger(u16_at(payload, 42)?.into()),
    ];
    for at in [12, 14, 16, 18, 44, 46, 48, 50] {
        axes.push(AxisValue::stick(i16_at(payload, at)?));
    }
    Some(Report {
        layout: Layout::SteamDeck,
        buttons: u64_at(payload, 4)?.into(),
        axes,
    })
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

fn i16_at(bytes: &[u8], at: usize) -> Option<i16> {
    Some(i16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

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
        assert_eq!(Family::of(VALVE, 0x1302), Some(Family::Steam));
        assert_eq!(Family::of(VALVE, 0x1142), Some(Family::Steam));
        assert_eq!(Family::of(SONY, 0x0CE6), Some(Family::DualSense));
        assert_eq!(Family::of(SONY, 0x09CC), Some(Family::DualShock4));
        assert_eq!(Family::of(NINTENDO, 0x2009), Some(Family::Switch));
        // A Valve VR controller and an unknown Sony device are left alone.
        assert_eq!(Family::of(VALVE, 0x2101), None);
        assert_eq!(Family::of(SONY, 0x0268), None);
    }

    fn triton(id: u8, pads: usize, change: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut report = vec![0_u8; 64];
        report[0] = id;
        // The timestamp before the pads of the timestamped state ticks on.
        put(&mut report, 18, &[0x34, 0x12]);
        // Pressure changes while a thumb rests on a pad.
        put(&mut report, pads + 4, &[0x00, 0x10]);
        change(&mut report);
        report
    }

    #[test]
    fn reads_the_new_steam_controller() {
        let rest = triton(TRITON_STATE, TRITON_PADS, |_| {});
        let report = Family::Steam.parse(&rest).unwrap();
        assert_eq!(report.layout, Layout::Triton);
        assert_eq!(report.axes.len(), 10);

        let pressed = triton(TRITON_STATE, TRITON_PADS, |r| r[2] = 0x01);
        let stick = triton(TRITON_STATE, TRITON_PADS, |r| {
            put(r, 10, &20_000_i16.to_le_bytes());
        });
        let trigger = triton(TRITON_STATE, TRITON_PADS, |r| {
            put(r, 8, &30_000_i16.to_le_bytes());
        });
        let pad = triton(TRITON_STATE, TRITON_PADS, |r| {
            put(r, 26, &(-15_000_i16).to_le_bytes());
        });
        let jitter = triton(TRITON_STATE, TRITON_PADS, |r| {
            put(r, 10, &900_i16.to_le_bytes());
            put(r, 1, &[7]);
            put(r, 22, &[0xFF, 0x7F]);
            put(r, 30, &[0x55; 20]);
        });
        assert_eq!(
            inputs(
                Family::Steam,
                &[rest.clone(), jitter, pressed, rest.clone(), stick]
            ),
            [false, false, true, true, true]
        );
        assert_eq!(
            inputs(Family::Steam, &[rest.clone(), trigger]),
            [false, true]
        );
        assert_eq!(inputs(Family::Steam, &[rest, pad]), [false, true]);
    }

    #[test]
    fn skips_the_timestamp_of_the_timestamped_triton_state() {
        let rest = triton(TRITON_STATE_TIMESTAMP, TRITON_PADS_AFTER_TIMESTAMP, |_| {});
        let ticked = triton(TRITON_STATE_TIMESTAMP, TRITON_PADS_AFTER_TIMESTAMP, |r| {
            put(r, 18, &[0xFF, 0x7F]);
        });
        let pad = triton(TRITON_STATE_TIMESTAMP, TRITON_PADS_AFTER_TIMESTAMP, |r| {
            put(r, 20, &25_000_i16.to_le_bytes());
        });
        assert_eq!(
            inputs(Family::Steam, &[rest.clone(), ticked, rest, pad]),
            [false, false, false, true]
        );
    }

    fn valve(kind: u8, change: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut payload = vec![0_u8; 60];
        // The packet number counts up with every report.
        put(&mut payload, 0, &[9, 9, 9, 9]);
        change(&mut payload);
        let mut report = vec![VALVE_REPORT_ID];
        report.extend_from_slice(&VALVE_VERSION);
        report.extend_from_slice(&[kind, 60]);
        report.extend_from_slice(&payload);
        report
    }

    #[test]
    fn reads_older_steam_controllers() {
        for kind in [VALVE_STATE, VALVE_BLE_STATE] {
            let rest = valve(kind, |_| {});
            let button = valve(kind, |p| p[4] = 0x80);
            let trigger = valve(kind, |p| p[8] = 200);
            let pad = valve(kind, |p| put(p, 16, &12_000_i16.to_le_bytes()));
            let gyro = valve(kind, |p| put(p, 20, &[0x7F; 20]));
            let parsed = Family::Steam.parse(&rest).unwrap();
            assert_eq!(parsed.layout, Layout::SteamController);
            assert_eq!(parsed.buttons, 0, "the triggers are not buttons");
            assert_eq!(
                inputs(
                    Family::Steam,
                    &[rest.clone(), gyro, button, rest, trigger, pad]
                ),
                [false, false, true, true, true, true]
            );
        }
        // hidapi's form without the report ID never reaches Vaultime.
        assert_eq!(Family::Steam.parse(&valve(VALVE_STATE, |_| {})[1..]), None);
    }

    #[test]
    fn reads_the_steam_deck() {
        let rest = valve(DECK_STATE, |_| {});
        let stick = valve(DECK_STATE, |p| {
            put(p, 46, &(-20_000_i16).to_le_bytes());
        });
        let trigger = valve(DECK_STATE, |p| put(p, 42, &20_000_u16.to_le_bytes()));
        let back = valve(DECK_STATE, |p| p[11] = 0x02);
        let motion = valve(DECK_STATE, |p| put(p, 20, &[0x40; 20]));
        assert_eq!(
            Family::Steam.parse(&rest).unwrap().layout,
            Layout::SteamDeck
        );
        assert_eq!(
            inputs(
                Family::Steam,
                &[rest.clone(), motion, stick, rest, trigger, back]
            ),
            [false, false, true, true, true, true]
        );
    }

    #[test]
    fn ignores_other_steam_messages() {
        assert_eq!(Family::Steam.parse(&valve(3, |_| {})), None);
        assert_eq!(Family::Steam.parse(&[0x43, 0, 0, 0]), None);
        // A Triton battery report whose bytes look like a message header.
        let mut battery = valve(VALVE_STATE, |_| {});
        battery[0] = 0x43;
        assert_eq!(Family::Steam.parse(&battery), None);
        assert_eq!(Family::Steam.parse(&[]), None);
        // Too short for its layout.
        assert_eq!(Family::Steam.parse(&[TRITON_STATE, 0, 0]), None);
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
