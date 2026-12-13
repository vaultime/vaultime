// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Colors the page sends for the window around it.

/// `#rrggbb` as red, green and blue. Anything else is no color.
pub fn rgb(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |start: usize| u8::from_str_radix(&hex[start..start + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// Whether white stands out more than black on a color, by the contrast
/// ratio of WCAG 2, so icons and text over it take white.
pub fn light_text_on(color: [u8; 3]) -> bool {
    let [red, green, blue] = color.map(linear);
    let luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    let flare = 0.05;
    (1.0 + flare) / (luminance + flare) >= (luminance + flare) / flare
}

/// An sRGB channel as linear light, from 0 to 1.
fn linear(channel: u8) -> f64 {
    let value = f64::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_colors_only() {
        assert_eq!(rgb("#9d7cff"), Some([0x9d, 0x7c, 0xff]));
        assert_eq!(rgb("#9D7CFF"), Some([0x9d, 0x7c, 0xff]));
        for wrong in [
            "9d7cff",
            "#9d7cf",
            "#9d7cffa",
            "#9d7cfg",
            "red",
            "#9d7cff\"/>",
            "",
        ] {
            assert_eq!(rgb(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn picks_text_color_by_ground() {
        // White text on dark grounds and black on light ones.
        assert!(light_text_on([0x08, 0x08, 0x09]), "graphite");
        assert!(light_text_on([0x00, 0x00, 0x00]));
        assert!(!light_text_on([0xff, 0xff, 0xff]));
        assert!(!light_text_on([0xf2, 0xf1, 0xee]), "a light ground");
        // A saturated blue is dark to the eye, a yellow light.
        assert!(light_text_on([0x1e, 0x3a, 0xff]));
        assert!(!light_text_on([0xff, 0xd6, 0x00]));
    }

    #[test]
    fn turns_between_two_neighboring_greys() {
        // Luminance 0.178 against 0.181, either side of where white and
        // black stand out alike.
        assert!(light_text_on([0x75, 0x75, 0x75]));
        assert!(!light_text_on([0x76, 0x76, 0x76]));
    }
}
