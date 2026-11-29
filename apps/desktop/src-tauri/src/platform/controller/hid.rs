// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Input reports of controllers that `XInput` does not see, as the
//! controllers describe them to Windows.

use super::Axis;

pub const GENERIC_DESKTOP: u16 = 0x01;
const SIMULATION: u16 = 0x02;
const BUTTON_PAGE: u16 = 0x09;
const CONSUMER: u16 = 0x0C;
/// X, Y, Z, Rx, Ry, Rz, slider, dial, wheel and hat switch.
const GENERIC_AXES: std::ops::RangeInclusive<u16> = 0x30..=0x39;

/// Which layout a report came in. A controller may send several, and the
/// axes of one only compare with the same layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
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

    #[test]
    fn keeps_each_layout_apart() {
        let mut pad = Pad::default();
        let report = |layout, buttons, value| Report {
            layout,
            buttons,
            axes: vec![AxisValue {
                value,
                minimum: 0,
                maximum: 255,
            }],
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
