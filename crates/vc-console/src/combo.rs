// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shortcuts for capturing and releasing the input. Unlike GTK's, they can be
//! modifiers alone, such as Ctrl+Alt.

use std::fmt;

use gtk::gdk::{self, Key, ModifierType, prelude::*};

use crate::keys;

const MODIFIERS: [(&str, ModifierType); 4] = [
    ("<Control>", ModifierType::CONTROL_MASK),
    ("<Alt>", ModifierType::ALT_MASK),
    ("<Shift>", ModifierType::SHIFT_MASK),
    ("<Super>", ModifierType::SUPER_MASK),
];

/// Its text is like that of a GTK accelerator: `<Control>g` or `<Control><Alt>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyCombo {
    pub modifiers: ModifierType,
    pub key: Option<Key>,
}

impl KeyCombo {
    /// Leaves out what does not belong to a shortcut, such as Caps Lock.
    pub fn new(modifiers: ModifierType, key: Option<Key>) -> Self {
        let known = MODIFIERS
            .iter()
            .fold(ModifierType::empty(), |all, (_, m)| all | *m);
        Self {
            modifiers: modifiers & known,
            key: key.map(|key| key.to_lower()),
        }
    }

    /// `None` for an empty text or one that makes no sense.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rest = text;
        let mut modifiers = ModifierType::empty();
        while rest.starts_with('<') {
            let (name, modifier) = MODIFIERS.iter().find(|(name, _)| rest.starts_with(name))?;
            modifiers |= *modifier;
            rest = &rest[name.len()..];
        }
        let key = match rest {
            "" => None,
            name => Some(Key::from_name(name)?),
        };
        let combo = Self::new(modifiers, key);
        combo.is_usable().then_some(combo)
    }

    /// Whether it cannot get in the way of normal typing. That takes a key
    /// with Ctrl, Alt or Super, a function key, or two modifiers.
    pub fn is_usable(&self) -> bool {
        let count = self.modifiers.bits().count_ones();
        let Some(key) = self.key else {
            return count >= 2;
        };
        let is_function_key = key.name().is_some_and(|name| {
            name.strip_prefix('F')
                .is_some_and(|number| number.parse::<u8>().is_ok())
        });
        is_function_key || !(self.modifiers - ModifierType::SHIFT_MASK).is_empty()
    }

    /// Whether pressing `key` completes it. Never for modifiers alone, because
    /// they could be the start of something longer.
    pub fn is_pressed(&self, key: Key, modifiers: ModifierType) -> bool {
        self.key.is_some() && *self == Self::new(modifiers, Some(key))
    }

    /// Like `is_pressed`, but also if only another layout has the key there.
    pub fn is_pressed_in_any_layout(
        &self,
        display: &gdk::Display,
        key: Key,
        keycode: u32,
        modifiers: ModifierType,
    ) -> bool {
        self.is_pressed(key, modifiers)
            || self.is_pressed_in_other_layout(display, keycode, modifiers)
    }

    /// Whether pressing the key with this code completes it, although the
    /// active layout has no key for it. The Russian one has no "g", for example.
    pub(crate) fn is_pressed_in_other_layout(
        &self,
        display: &gdk::Display,
        keycode: u32,
        modifiers: ModifierType,
    ) -> bool {
        let Some(key) = self.key.filter(|_| self.modifiers == modifiers) else {
            return false;
        };
        let shift = modifiers & ModifierType::SHIFT_MASK;
        let mappings = display.map_keyval(key).unwrap_or_default();
        let places: Vec<(i32, u32)> = mappings
            .iter()
            .map(|mapping| (mapping.group(), mapping.keycode()))
            // Not those that need another level, such as AltGr.
            .filter(|(group, keycode)| {
                display
                    .translate_key(*keycode, shift, *group)
                    .is_some_and(|(typed, ..)| typed.to_lower() == key)
            })
            .collect();
        let keyboard = display.default_seat().and_then(|seat| seat.keyboard());
        let active = keyboard.map(|keyboard| keyboard.active_layout_index());
        is_place_of(key, keycode, &places, active)
    }

    /// Which modifier a key is.
    pub fn modifier(key: Key) -> Option<ModifierType> {
        modifier(key)
    }

    /// The names of the keys, such as "Ctrl" and "G".
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = MODIFIERS
            .iter()
            .filter(|(_, modifier)| self.modifiers.contains(*modifier))
            .map(|(_, modifier)| {
                let label = gtk::accelerator_get_label(Key::VoidSymbol, *modifier);
                // GTK adds a plus sign, and the name of the key that is none.
                label.split('+').next().unwrap_or_default().into()
            })
            .collect();
        if let Some(key) = self.key {
            names.push(gtk::accelerator_get_label(key, ModifierType::empty()).into());
        }
        names
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, modifier) in MODIFIERS {
            if self.modifiers.contains(modifier) {
                f.write_str(name)?;
            }
        }
        f.write_str(self.key.and_then(|key| key.name()).as_deref().unwrap_or(""))
    }
}

/// Whether the key with this code stands for `key`, which has these places
/// (layout and key code) in the keymap. If the active layout has it, only what
/// the key types counts, so that the VM gets all others.
fn is_place_of(key: Key, keycode: u32, places: &[(i32, u32)], active: Option<i32>) -> bool {
    if places.iter().any(|(layout, _)| Some(*layout) == active) {
        return false;
    }
    if places.is_empty() {
        // The user has no layout with Latin letters at all.
        let letter = keys::us_letter(keys::from_gtk(keycode));
        return letter.is_some() && letter == key.to_unicode();
    }
    places.iter().any(|(_, place)| *place == keycode)
}

/// Which modifier a key is.
pub fn modifier(key: Key) -> Option<ModifierType> {
    Some(match key {
        Key::Control_L | Key::Control_R => ModifierType::CONTROL_MASK,
        // Shift and Alt together are Meta on many keyboards.
        Key::Alt_L | Key::Alt_R | Key::Meta_L | Key::Meta_R => ModifierType::ALT_MASK,
        Key::Shift_L | Key::Shift_R => ModifierType::SHIFT_MASK,
        Key::Super_L | Key::Super_R => ModifierType::SUPER_MASK,
        _ => return None,
    })
}

/// Notices when modifiers are pressed and released without anything else in
/// between. So Ctrl+Alt+Del is never taken for Ctrl+Alt.
#[derive(Debug, Default)]
pub struct ModifierTracker {
    held: Vec<(u32, ModifierType)>,
    /// Everything that was held since the first one was pressed.
    all: Option<ModifierType>,
    is_spoiled: bool,
}

impl ModifierTracker {
    pub fn press(&mut self, keycode: u32, key: Key) {
        match modifier(key) {
            Some(modifier) => {
                if !self.held.iter().any(|(held, _)| *held == keycode) {
                    self.held.push((keycode, modifier));
                }
                self.all = Some(self.all.unwrap_or(ModifierType::empty()) | modifier);
            }
            None => self.spoil(),
        }
    }

    /// Something else was pressed, such as a mouse button.
    pub fn spoil(&mut self) {
        self.is_spoiled = !self.held.is_empty();
    }

    /// Returns the modifiers when the first of them is released.
    pub fn release(&mut self, keycode: u32) -> Option<KeyCombo> {
        let was_held = self.held.iter().any(|(held, _)| *held == keycode);
        self.held.retain(|(held, _)| *held != keycode);
        let combo = (was_held && !self.is_spoiled)
            .then(|| self.all.map(|all| KeyCombo::new(all, None)))
            .flatten();
        if was_held {
            self.is_spoiled = true;
        }
        if self.held.is_empty() {
            self.reset();
        }
        combo
    }

    /// The window lost the keyboard, so nobody tells about releases.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The modifiers that a key event has, on every kind of keyboard.
pub fn modifiers_of(state: gdk::ModifierType) -> ModifierType {
    KeyCombo::new(state, None).modifiers
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL_ALT: ModifierType = ModifierType::CONTROL_MASK.union(ModifierType::ALT_MASK);

    #[test]
    fn combos_survive_being_stored() {
        for text in [
            "<Control>g",
            "<Control><Alt>",
            "<Control><Alt>Return",
            "F12",
        ] {
            assert_eq!(KeyCombo::parse(text).unwrap().to_string(), text);
        }
        // Typing would become impossible, or they mean nothing.
        for text in [
            "",
            "g",
            "<Shift>g",
            "<Control>",
            "<Hyper>g",
            "<Control>nokey",
            "F",
        ] {
            assert_eq!(KeyCombo::parse(text), None, "{text}");
        }
    }

    #[test]
    fn caps_lock_does_not_change_a_combo() {
        let combo = KeyCombo::parse("<Control>g").unwrap();
        let control = ModifierType::CONTROL_MASK;
        assert!(combo.is_pressed(Key::g, control));
        assert!(combo.is_pressed(Key::G, control | ModifierType::LOCK_MASK));
        assert!(!combo.is_pressed(Key::G, control | ModifierType::SHIFT_MASK));
        assert!(!combo.is_pressed(Key::g, ModifierType::empty()));
        assert!(
            !KeyCombo::parse("<Control><Alt>")
                .unwrap()
                .is_pressed(Key::Alt_L, CTRL_ALT)
        );
    }

    /// The places are those of the layouts "us,ru,de".
    #[test]
    fn a_layout_without_the_key_uses_the_place_in_another() {
        let g = [(0, 42), (2, 42)];
        assert!(is_place_of(Key::g, 42, &g, Some(1)));
        assert!(!is_place_of(Key::g, 43, &g, Some(1)));
        // Recorded with the Russian layout, and pressed with the US one.
        assert!(is_place_of(Key::Cyrillic_pe, 42, &[(1, 42)], Some(0)));
        // The German layout has its own "z". The "z" of the US one is its "y".
        let z = [(0, 52), (2, 29)];
        assert!(!is_place_of(Key::z, 52, &z, Some(2)));
        assert!(!is_place_of(Key::z, 29, &z, Some(0)));
    }

    #[test]
    fn letters_have_a_place_without_any_latin_layout() {
        assert!(is_place_of(Key::g, 42, &[], Some(0)));
        assert!(!is_place_of(Key::g, 43, &[], Some(0)));
        assert!(!is_place_of(Key::Cyrillic_pe, 42, &[], Some(0)));
        // A key that has no letter on a US keyboard.
        assert!(!is_place_of(Key::VoidSymbol, 36, &[], Some(0)));
    }

    #[test]
    fn modifiers_count_when_they_are_released() {
        let mut keys = ModifierTracker::default();
        keys.press(37, Key::Control_L);
        keys.press(64, Key::Alt_L);
        assert_eq!(keys.release(37), Some(KeyCombo::new(CTRL_ALT, None)));
        assert_eq!(keys.release(64), None);

        // One alone, and then again both, in the other order.
        keys.press(37, Key::Control_L);
        let control = KeyCombo::new(ModifierType::CONTROL_MASK, None);
        assert_eq!(keys.release(37), Some(control));
        keys.press(64, Key::Alt_L);
        keys.press(37, Key::Control_L);
        assert_eq!(keys.release(64), Some(KeyCombo::new(CTRL_ALT, None)));
    }

    #[test]
    fn longer_combos_are_not_taken_for_modifiers() {
        let mut keys = ModifierTracker::default();
        keys.press(37, Key::Control_L);
        keys.press(64, Key::Alt_L);
        keys.press(119, Key::Delete);
        assert_eq!(keys.release(119), None);
        assert_eq!(keys.release(37), None);
        assert_eq!(keys.release(64), None);
        // Typing before does not matter.
        keys.press(38, Key::a);
        keys.press(37, Key::Control_L);
        assert!(keys.release(37).is_some());
        // Nobody told us that the window lost the keyboard.
        keys.press(37, Key::Control_L);
        keys.reset();
        assert_eq!(keys.release(37), None);
    }
}
