// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Key codes. The app uses those of Linux (evdev), which GTK has too, plus 8.
//! SPICE wants what a PC keyboard sends (AT set 1), with 0x100 added for the
//! codes that start with 0xe0.

pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_CAPSLOCK: u32 = 58;
#[cfg(feature = "libmks")]
pub const KEY_NUMLOCK: u32 = 69;
#[cfg(feature = "libmks")]
pub const KEY_SCROLLLOCK: u32 = 70;
pub const KEY_PRINT: u32 = 99;
pub const KEY_RIGHTALT: u32 = 100;
pub const KEY_DELETE: u32 = 111;
const KEY_LEFTMETA: u32 = 125;
const KEY_RIGHTMETA: u32 = 126;
/// F1 to F12.
pub const KEY_F: [u32; 12] = [59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88];

/// Whether desktops use this key together with the mouse to move windows.
pub fn moves_windows(key: &u32) -> bool {
    [KEY_LEFTMETA, KEY_RIGHTMETA, KEY_LEFTALT, KEY_RIGHTALT].contains(key)
}

/// The Linux code of a key that GTK reports. It is the same on X11 and Wayland.
pub fn from_gtk(keycode: u32) -> u32 {
    keycode.saturating_sub(8)
}

/// Whether a key can type text: `Some(false)` for those that all PC keyboards
/// have, `Some(true)` for those that only some have, and `None` for the rest.
/// The number pad is not here, because Num Lock decides what it types.
pub fn text_key(key: u32) -> Option<bool> {
    match key {
        // The rows of digits and letters with Tab and Return, and Space.
        2..=13 | 15..=28 | 30..=41 | 43..=53 | 57 => Some(false),
        // Next to the left Shift, next to the right one (Brazil, Japan), and
        // the Yen key.
        86 | 89 | 124 => Some(true),
        _ => None,
    }
}

/// The letter that a US keyboard has on a key.
pub fn us_letter(key: u32) -> Option<char> {
    let (first, letters) = match key {
        16..=25 => (16, "qwertyuiop"),
        30..=38 => (30, "asdfghjkl"),
        44..=50 => (44, "zxcvbnm"),
        _ => return None,
    };
    letters.chars().nth((key - first) as usize)
}

/// `None` for keys that no PC keyboard has.
pub fn scancode(key: u32) -> Option<u32> {
    let code = SCANCODES.get(key as usize).copied()?;
    (code != 0).then_some(code.into())
}

/// What QEMU's D-Bus display wants ("qnum"): like `scancode`, but a code fits
/// into a byte.
#[cfg(feature = "libmks")]
pub fn qnum(key: u32) -> Option<u32> {
    let code = scancode(key)?;
    Some((code & 0x7f) | ((code & 0x100) >> 1))
}

/// By Linux key code. From the keycodemapdb project, which QEMU and spice-gtk
/// use too. Print Screen is 0x137 here, because QEMU does the rest.
#[rustfmt::skip]
const SCANCODES: [u16; 240] = [
    0x000, 0x001, 0x002, 0x003, 0x004, 0x005, 0x006, 0x007,
    0x008, 0x009, 0x00a, 0x00b, 0x00c, 0x00d, 0x00e, 0x00f,
    0x010, 0x011, 0x012, 0x013, 0x014, 0x015, 0x016, 0x017,
    0x018, 0x019, 0x01a, 0x01b, 0x01c, 0x01d, 0x01e, 0x01f,
    0x020, 0x021, 0x022, 0x023, 0x024, 0x025, 0x026, 0x027,
    0x028, 0x029, 0x02a, 0x02b, 0x02c, 0x02d, 0x02e, 0x02f,
    0x030, 0x031, 0x032, 0x033, 0x034, 0x035, 0x036, 0x037,
    0x038, 0x039, 0x03a, 0x03b, 0x03c, 0x03d, 0x03e, 0x03f,
    0x040, 0x041, 0x042, 0x043, 0x044, 0x045, 0x046, 0x047,
    0x048, 0x049, 0x04a, 0x04b, 0x04c, 0x04d, 0x04e, 0x04f,
    0x050, 0x051, 0x052, 0x053, 0x054, 0x076, 0x056, 0x057,
    0x058, 0x073, 0x078, 0x077, 0x079, 0x070, 0x07b, 0x05c,
    0x11c, 0x11d, 0x135, 0x137, 0x138, 0x05b, 0x147, 0x148,
    0x149, 0x14b, 0x14d, 0x14f, 0x150, 0x151, 0x152, 0x153,
    0x16f, 0x120, 0x12e, 0x130, 0x15e, 0x059, 0x14e, 0x146,
    0x10b, 0x07e, 0x072, 0x071, 0x07d, 0x15b, 0x15c, 0x15d,
    0x168, 0x105, 0x106, 0x107, 0x10c, 0x178, 0x064, 0x065,
    0x141, 0x13c, 0x175, 0x11e, 0x121, 0x066, 0x15f, 0x163,
    0x067, 0x068, 0x069, 0x113, 0x11f, 0x117, 0x102, 0x06a,
    0x112, 0x06b, 0x126, 0x16c, 0x166, 0x16b, 0x16a, 0x169,
    0x123, 0x06c, 0x17d, 0x119, 0x122, 0x110, 0x124, 0x131,
    0x118, 0x063, 0x000, 0x101, 0x132, 0x167, 0x000, 0x000,
    0x108, 0x075, 0x10f, 0x176, 0x17b, 0x109, 0x10a, 0x05d,
    0x05e, 0x05f, 0x055, 0x103, 0x177, 0x104, 0x05a, 0x074,
    0x179, 0x06d, 0x06f, 0x115, 0x116, 0x11a, 0x11b, 0x127,
    0x128, 0x129, 0x12b, 0x12c, 0x12d, 0x125, 0x12f, 0x133,
    0x134, 0x136, 0x139, 0x13a, 0x13b, 0x13d, 0x13e, 0x13f,
    0x140, 0x165, 0x142, 0x143, 0x144, 0x145, 0x114, 0x14a,
    0x14c, 0x154, 0x16d, 0x156, 0x157, 0x158, 0x159, 0x15a,
    0x164, 0x10e, 0x155, 0x170, 0x171, 0x172, 0x173, 0x174,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_codes_of_a_pc_keyboard() {
        assert_eq!(scancode(1), Some(0x01));
        assert_eq!(scancode(KEY_LEFTCTRL), Some(0x1d));
        assert_eq!(scancode(KEY_LEFTALT), Some(0x38));
        assert_eq!(scancode(KEY_RIGHTALT), Some(0x138));
        assert_eq!(scancode(KEY_DELETE), Some(0x153));
        assert_eq!(scancode(KEY_PRINT), Some(0x137));
        assert_eq!(scancode(KEY_F[11]), Some(0x58));
        assert_eq!(
            [16, 34, 50].map(us_letter),
            [Some('q'), Some('g'), Some('m')]
        );
        assert_eq!([26, 28].map(us_letter), [None; 2]);
        assert_eq!(scancode(0), None);
        assert_eq!(scancode(5000), None);
        #[cfg(feature = "libmks")]
        assert_eq!(
            [KEY_LEFTCTRL, KEY_RIGHTALT, KEY_DELETE, 0].map(qnum),
            [Some(0x1d), Some(0xb8), Some(0xd3), None]
        );
    }
}
