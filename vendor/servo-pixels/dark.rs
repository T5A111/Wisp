/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: dark colors for pages that have none of their own. Light surfaces become dark and dark
//! ink becomes light, while what already fits stays, so that a page with a dark design does not
//! change. Hues stay. A page is drawn this way if its theme is dark and this is on.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// What a white page becomes.
pub const CANVAS: [f32; 3] = [0.094, 0.094, 0.094];

/// The color of an area, a border or a shadow, as sRGB from 0 to 1.
pub fn surface(color: [f32; 3]) -> [f32; 3] {
    let [l, a, b] = to_oklab(color);
    if l <= 0.5 {
        return color;
    }
    // White is 0.21, the middle stays where it is.
    from_oklab([0.5 - (l - 0.5) * 0.58, a * 0.9, b * 0.9])
}

/// The color of text, its decorations and drawn icons.
pub fn ink(color: [f32; 3]) -> [f32; 3] {
    let [l, a, b] = to_oklab(color);
    if l >= 0.68 {
        return color;
    }
    from_oklab([0.93 - l * 0.3, a * 0.9, b * 0.9])
}

fn to_oklab(color: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = color.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.41222147 * r + 0.53633254 * g + 0.051445995 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
    [
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}

fn from_oklab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let x = (l + 0.39633778 * a + 0.21580376 * b).powi(3);
    let y = (l - 0.105561346 * a - 0.06385417 * b).powi(3);
    let z = (l - 0.08948418 * a - 1.2914855 * b).powi(3);
    [
        4.0767417 * x - 3.3077116 * y + 0.23096994 * z,
        -1.268438 * x + 2.6097574 * y - 0.34131938 * z,
        -0.0041960863 * x - 0.7034186 * y + 1.7076147 * z,
    ]
    .map(|c| {
        let c = c.clamp(0., 1.);
        if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1. / 2.4) - 0.055
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let light = |c: [f32; 3]| {
            let [r, g, b] = c.map(|c| {
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_stays_readable() {
        let white = surface([1.; 3]);
        assert!((0..3).all(|i| (white[i] - CANVAS[i]).abs() < 0.01), "{white:?}");
        for text in [[0.; 3], [0.2; 3], [0.46; 3], [0., 0., 0.93], [0.8, 0., 0.], [0., 0.5, 0.]] {
            assert!(contrast(ink(text), white) >= 4.5, "{text:?}");
        }
        // On a colored area as well, if it could be read before.
        for area in [[1., 1., 0.], [0.95; 3], [0.8, 0.9, 1.], [0.6; 3]] {
            assert!(contrast(ink([0.; 3]), surface(area)) >= 4.5, "{area:?}");
        }
    }

    #[test]
    fn a_dark_design_stays() {
        for area in [[0.; 3], [0.1, 0.1, 0.12], [0.2; 3]] {
            assert_eq!(surface(area), area);
        }
        for text in [[1.; 3], [0.8; 3]] {
            assert_eq!(ink(text), text);
        }
    }
}
