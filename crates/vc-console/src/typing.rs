// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds the keys for a text.

use gtk::gdk::{self, Key, prelude::*};
use gtk::glib;

use crate::keys::{self, KEY_LEFTSHIFT, KEY_RIGHTALT};

/// The first level of a key with AltGr, and the last one that can be typed.
const ALTGR_LEVEL: i32 = 2;
const LAST_LEVEL: i32 = 3;

/// For each character, the keys to press together, and how many characters the
/// active keyboard layout does not have.
pub fn strokes(display: &gdk::Display, text: &str) -> (Vec<Vec<u32>>, usize) {
    let active = display
        .default_seat()
        .and_then(|seat| seat.keyboard())
        .map_or(0, |keyboard| keyboard.active_layout_index().max(0));
    // Keys that are the same in all layouts, such as Enter, only have the first.
    let group_of = |keycode| {
        display
            .translate_key(keycode, gdk::ModifierType::empty(), active)
            .map_or(active, |(_, group, ..)| group)
    };
    strokes_with(text, |character| {
        let key = match character {
            '\n' => Key::Return,
            '\t' => Key::Tab,
            // GDK knows that some of them have an older number too.
            character => key_of(character),
        };
        let mappings = display.map_keyval(key)?;
        best_key(
            mappings
                .iter()
                .map(|mapping| (mapping.group(), mapping.level(), mapping.keycode())),
            group_of,
        )
    })
}

/// The key that a person would press, out of all that have a character. Each
/// has its group (the layout), its level and the key code of GTK. `group_of`
/// returns the group that a key uses now, and mappings of other groups don't
/// count. Returns the key code and the level.
///
/// Keymaps also give characters to keys that no keyboard has, often without
/// Shift, and to the key next to the left Shift, which means something else in
/// guests with a US layout.
fn best_key(
    mappings: impl Iterator<Item = (i32, i32, u32)>,
    group_of: impl Fn(u32) -> i32,
) -> Option<(u32, i32)> {
    mappings
        .filter(|(_, level, _)| (0..=LAST_LEVEL).contains(level))
        .filter(|(group, _, keycode)| *group == group_of(*keycode))
        .filter_map(|(_, level, keycode)| {
            let place = keys::text_key(keys::from_gtk(keycode))?;
            // AltGr comes last, because guests differ most in what it gives.
            Some((level >= ALTGR_LEVEL, place, level, keycode))
        })
        .min()
        .map(|(.., level, keycode)| (keycode, level))
}

fn key_of(character: char) -> Key {
    let key = gdk::unicode_to_keyval(character.into());
    // SAFETY: every number is a valid key.
    #[allow(unsafe_code)]
    unsafe {
        glib::translate::from_glib(key)
    }
}

/// `find` returns the key code of GTK and the level of a key.
fn strokes_with(text: &str, find: impl Fn(char) -> Option<(u32, i32)>) -> (Vec<Vec<u32>>, usize) {
    let mut missing = 0;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let strokes = text
        .chars()
        .filter_map(|character| {
            let stroke = find(character).and_then(|(keycode, level)| {
                let mut stroke = match level {
                    0 => vec![],
                    1 => vec![KEY_LEFTSHIFT],
                    2 => vec![KEY_RIGHTALT],
                    3 => vec![KEY_LEFTSHIFT, KEY_RIGHTALT],
                    _ => return None,
                };
                stroke.push(keys::from_gtk(keycode));
                Some(stroke)
            });
            missing += usize::from(stroke.is_none());
            stroke
        })
        .collect();
    (strokes, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_becomes_keys() {
        let (strokes, missing) = strokes_with("aA\r\n@ä", |character| match character {
            'a' => Some((38, 0)),
            'A' => Some((38, 1)),
            '\n' => Some((36, 0)),
            '@' => Some((24, 2)),
            _ => None,
        });
        assert_eq!(
            strokes,
            [
                vec![30],
                vec![KEY_LEFTSHIFT, 30],
                vec![28],
                vec![KEY_RIGHTALT, 16]
            ]
        );
        assert_eq!(missing, 1);
    }

    /// The mappings are those of xkb-data 2.46.
    #[test]
    fn characters_come_from_the_keys_that_people_press() {
        let best = |mappings: &[(i32, i32, u32)]| best_key(mappings.iter().copied(), |_| 0);
        // "(" with a US layout: Shift+9, not the key 187 that no keyboard has.
        assert_eq!(best(&[(0, 0, 187), (0, 1, 18)]), Some((18, 1)));
        // "<" with a US layout: Shift+comma, not the key next to the left Shift.
        assert_eq!(best(&[(0, 0, 94), (0, 1, 59)]), Some((59, 1)));
        // "<" with a German layout, which has it only there.
        assert_eq!(best(&[(0, 0, 94)]), Some((94, 0)));
        // "|" with a British layout: there with Shift, not with AltGr.
        assert_eq!(best(&[(0, 2, 49), (0, 1, 94)]), Some((94, 1)));
        // Only on keys that QEMU does not know, or that need more than AltGr.
        assert_eq!(best(&[(0, 0, 187)]), None);
        assert_eq!(best(&[(0, 4, 24)]), None);
        assert_eq!(best(&[(0, 4, 24), (0, 2, 26)]), Some((26, 2)));
    }

    /// The mappings are those of the layouts "us,de,ru".
    #[test]
    fn only_the_active_layout_counts() {
        let type_with = |active: i32| {
            strokes_with("zä\n", |character| {
                let mappings: &[_] = match character {
                    'z' => &[(1, 0, 29), (0, 0, 52)],
                    'ä' => &[(1, 0, 48)],
                    _ => &[(0, 0, 36)],
                };
                // Enter only has the first group.
                best_key(mappings.iter().copied(), |keycode| {
                    if keycode == 36 { 0 } else { active }
                })
            })
        };
        assert_eq!(type_with(0), (vec![vec![44], vec![28]], 1));
        assert_eq!(type_with(1), (vec![vec![21], vec![40], vec![28]], 0));
        // The Russian layout has no Latin letters.
        assert_eq!(type_with(2), (vec![vec![28]], 2));
    }

    #[test]
    fn characters_without_a_usable_key_are_missing() {
        let (strokes, missing) = strokes_with("(a", |character| match character {
            '(' => best_key([(0, 0, 187)].into_iter(), |_| 0),
            _ => best_key([(0, 0, 38)].into_iter(), |_| 0),
        });
        assert_eq!(strokes, [vec![30]]);
        assert_eq!(missing, 1);
    }
}
