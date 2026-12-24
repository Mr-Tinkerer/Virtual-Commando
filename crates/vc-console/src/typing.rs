// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds the keys for a text.

use gtk::gdk::{self, Key, prelude::*};
use gtk::glib;

use crate::keys::{self, KEY_LEFTSHIFT, KEY_RIGHTALT};

/// For each character, the keys to press together, and how many characters the
/// keyboard does not have.
pub fn strokes(display: &gdk::Display, text: &str) -> (Vec<Vec<u32>>, usize) {
    strokes_with(text, |character| {
        let key = match character {
            '\n' => Key::Return,
            '\t' => Key::Tab,
            // GDK knows that some of them have an older number too.
            character => key_of(character),
        };
        let mappings = display.map_keyval(key)?;
        mappings
            .iter()
            .map(|mapping| (mapping.group(), mapping.level(), mapping.keycode()))
            .min()
            .map(|(_, level, keycode)| (keycode, level))
    })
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
}
