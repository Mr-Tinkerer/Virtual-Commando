// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Where the guest's screen is inside the widget.

/// How the guest's screen fills the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// As large as possible without cutting anything off.
    #[default]
    Fit,
    /// One pixel of the guest is one pixel of the monitor.
    OneToOne,
}

/// How much larger the console may be than the guest's screen before that is
/// enlarged. Guests often round their size, and a picture that is enlarged by
/// a few pixels is only blurred.
const SHARP_UP_TO: f64 = 1.02;

/// How many whole pixels of the monitor fit into a length in units of GTK.
/// `scale` is the number of pixels in one unit.
pub fn whole_pixels(length: i32, scale: f64) -> i32 {
    // The product can be just below the whole number that it stands for.
    (f64::from(length) * scale + 0.001).floor() as i32
}

/// In the units of GTK, which can be larger than a pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// The size of one pixel of the guest.
    pub factor: f64,
    /// Whether the guest's pixels are exactly those of the monitor.
    pub is_sharp: bool,
}

impl Placement {
    /// `scale` is the number of the monitor's pixels in one unit of GTK.
    pub fn new(space: (i32, i32), guest: (u32, u32), scale: f64, scaling: Scaling) -> Option<Self> {
        if space.0 <= 0 || space.1 <= 0 || guest.0 == 0 || guest.1 == 0 {
            return None;
        }
        let (width, height) = (f64::from(guest.0), f64::from(guest.1));
        let fit = (f64::from(space.0) / width).min(f64::from(space.1) / height);
        // Not by `fit`, which can be just below 1 for a screen that fits.
        let has_room =
            |space: i32, guest: u32| i64::from(guest) <= i64::from(whole_pixels(space, scale));
        let is_sharp = scaling == Scaling::OneToOne
            || (has_room(space.0, guest.0)
                && has_room(space.1, guest.1)
                && fit * scale < SHARP_UP_TO);
        let factor = if is_sharp { 1.0 / scale } else { fit };
        let (width, height) = (width * factor, height * factor);
        // On a whole pixel, because half of one would blur everything.
        let centre = |space: i32, size: f64| {
            let gap = ((f64::from(space) - size) / 2.0).max(0.0);
            (gap * scale).round() / scale
        };
        Some(Self {
            x: centre(space.0, width),
            y: centre(space.1, height),
            width,
            height,
            factor,
            is_sharp,
        })
    }

    /// The guest's pixel at a point of the widget, or the closest one.
    pub fn to_guest(self, x: f64, y: f64) -> (i32, i32) {
        let pixel = |point: f64, size: f64| {
            let last = (size / self.factor).round() - 1.0;
            (point / self.factor).floor().clamp(0.0, last.max(0.0)) as i32
        };
        (
            pixel(x - self.x, self.width),
            pixel(y - self.y, self.height),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(space: (i32, i32), guest: (u32, u32), scale: f64, scaling: Scaling) -> Placement {
        Placement::new(space, guest, scale, scaling).unwrap()
    }

    #[test]
    fn the_screen_is_centred_and_keeps_its_shape() {
        let wide = place((1000, 500), (1000, 1000), 1.0, Scaling::Fit);
        assert_eq!(
            (wide.x, wide.y, wide.width, wide.height),
            (250.0, 0.0, 500.0, 500.0)
        );
        assert_eq!(wide.to_guest(250.0, 0.0), (0, 0));
        assert_eq!(wide.to_guest(749.9, 499.9), (999, 999));
        // Next to it, the closest pixel counts.
        assert_eq!(wide.to_guest(0.0, 900.0), (0, 999));

        let small = place((1000, 500), (100, 100), 1.0, Scaling::Fit);
        assert_eq!(small.factor, 5.0);
    }

    #[test]
    fn pixels_stay_sharp_when_they_can() {
        // The guest rounded its width to a multiple of 8.
        let rounded = place((1003, 700), (1000, 700), 1.0, Scaling::Fit);
        assert!(rounded.is_sharp);
        assert_eq!((rounded.x, rounded.width), (2.0, 1000.0));

        let dense = place((800, 600), (1600, 1200), 2.0, Scaling::Fit);
        assert!(dense.is_sharp);
        assert_eq!((dense.width, dense.factor), (800.0, 0.5));
        assert_eq!(dense.to_guest(400.0, 300.0), (800, 600));

        let whole = place((100, 100), (640, 480), 1.0, Scaling::OneToOne);
        assert_eq!((whole.x, whole.y, whole.width), (0.0, 0.0, 640.0));
        assert!(!place((100, 100), (640, 480), 1.0, Scaling::Fit).is_sharp);
    }

    #[test]
    fn a_guest_of_the_size_of_the_console_is_sharp() {
        // Wayland has scales in steps of 1/120.
        for scale in (120..=360).map(|step| f64::from(step) / 120.0) {
            for size in 320..1320 {
                let space = (size + 300, size);
                let guest = (whole_pixels(space.0, scale), whole_pixels(space.1, scale));
                let guest = (guest.0 as u32, guest.1 as u32);
                let place = place(space, guest, scale, Scaling::Fit);
                assert!(place.is_sharp, "{space:?} at {scale}");
                assert_eq!(place.factor, 1.0 / scale);
            }
        }
        assert_eq!(whole_pixels(602, 1.25), 752);
        assert_eq!(whole_pixels(600, 1.25), 750);
        // One pixel more than there is does not fit.
        assert!(!place((1000, 602), (1250, 753), 1.25, Scaling::Fit).is_sharp);
    }

    #[test]
    fn nothing_has_no_place() {
        assert_eq!(Placement::new((0, 10), (5, 5), 1.0, Scaling::Fit), None);
        assert_eq!(Placement::new((10, 10), (0, 5), 1.0, Scaling::Fit), None);
    }
}
