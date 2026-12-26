// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A dialog that waits for a key combination.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, glib};
use virtual_commando_console::{KeyCombo, from_gtk};

/// The keys that were held together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    /// With their GTK codes.
    keys: Vec<(u32, gdk::Key)>,
}

impl Recorded {
    /// Their Linux codes, in the order in which they were pressed.
    pub fn codes(&self) -> Vec<u32> {
        self.keys.iter().map(|(code, _)| from_gtk(*code)).collect()
    }

    /// `None` when there is more than one key besides the modifiers.
    pub fn combo(&self) -> Option<KeyCombo> {
        let mut others = self
            .keys
            .iter()
            .map(|(_, key)| *key)
            .filter(|key| KeyCombo::modifier(*key).is_none());
        let key = others.next();
        others
            .next()
            .is_none()
            .then(|| KeyCombo::new(self.modifiers(), key))
    }

    /// Whether these keys run a shortcut, also one from another layout.
    pub fn is_pressing(&self, combo: KeyCombo) -> bool {
        let Some(display) = gdk::Display::default() else {
            return false;
        };
        let modifiers = self.modifiers();
        self.keys
            .iter()
            .any(|(code, key)| combo.is_pressed_in_any_layout(&display, *key, *code, modifiers))
    }

    fn modifiers(&self) -> gdk::ModifierType {
        let modifiers = self
            .keys
            .iter()
            .filter_map(|(_, key)| KeyCombo::modifier(*key));
        modifiers.fold(gdk::ModifierType::empty(), |all, one| all | one)
    }

    fn names(&self) -> Vec<String> {
        let mut names = KeyCombo::new(self.modifiers(), None).names();
        let others = self
            .keys
            .iter()
            .filter(|(_, key)| KeyCombo::modifier(*key).is_none());
        names.extend(others.map(|(_, key)| {
            gtk::accelerator_get_label(key.to_upper(), gdk::ModifierType::empty()).into()
        }));
        names
    }
}

pub struct Texts {
    pub heading: String,
    pub body: String,
    /// On the button that uses the keys.
    pub button: String,
}

/// `check` returns what is wrong with the keys, if anything.
pub fn record(
    parent: &impl IsA<gtk::Widget>,
    texts: Texts,
    check: impl Fn(&Recorded) -> Option<String> + 'static,
    done: impl Fn(Recorded) + 'static,
) -> adw::AlertDialog {
    let caps = gtk::Box::builder()
        .spacing(6)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    let area = gtk::Box::builder().css_classes(["key-recorder"]).build();
    area.append(&caps);
    let problem = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["caption", "warning"])
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&area);
    content.append(&problem);

    let dialog = adw::AlertDialog::builder()
        .heading(texts.heading)
        .body(texts.body)
        .extra_child(&content)
        .close_response("cancel")
        .default_response("use")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("use", &texts.button);
    dialog.set_response_appearance("use", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("use", false);

    let recorded: Rc<RefCell<Recorded>> = Rc::default();
    let held: Rc<RefCell<Vec<u32>>> = Rc::default();
    let show = {
        let (recorded, dialog) = (Rc::clone(&recorded), dialog.downgrade());
        move || {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let recorded = recorded.borrow();
            super::show_keys(&caps, &recorded.names());
            if recorded.keys.is_empty() {
                let text = gettext("Press the keys now");
                caps.append(&gtk::Label::builder().label(text).build());
            }
            let error = check(&recorded).filter(|_| !recorded.keys.is_empty());
            problem.set_label(error.as_deref().unwrap_or_default());
            let is_ready = !recorded.keys.is_empty() && error.is_none();
            dialog.set_response_enabled("use", is_ready);
        }
    };
    show();
    let show = Rc::new(show);

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[strong]
        recorded,
        #[strong]
        held,
        #[strong]
        show,
        move |_, key, code, _| {
            let is_first = held.borrow().is_empty();
            // Without a modifier, these are for the dialog itself.
            let for_dialog = [
                gdk::Key::Tab,
                gdk::Key::Escape,
                gdk::Key::Return,
                gdk::Key::KP_Enter,
                gdk::Key::space,
            ];
            if is_first && for_dialog.contains(&key) {
                return glib::Propagation::Proceed;
            }
            if held.borrow().contains(&code) {
                return glib::Propagation::Stop;
            }
            held.borrow_mut().push(code);
            let mut recorded = recorded.borrow_mut();
            if is_first {
                *recorded = Recorded::default();
            }
            recorded.keys.push((code, key));
            drop(recorded);
            show();
            glib::Propagation::Stop
        }
    ));
    keys.connect_key_released(glib::clone!(
        #[strong]
        held,
        move |_, _, code, _| held.borrow_mut().retain(|other| *other != code)
    ));
    dialog.add_controller(keys);

    // Otherwise the desktop would keep some of them.
    let toplevel = parent.root().and_then(|root| root.surface());
    let toplevel = toplevel.and_downcast::<gdk::Toplevel>();
    if let Some(toplevel) = &toplevel {
        toplevel.inhibit_system_shortcuts(gdk::Event::NONE);
    }
    let is_done = Cell::new(false);
    dialog.connect_response(None, move |_, answer| {
        if let Some(toplevel) = &toplevel {
            toplevel.restore_system_shortcuts();
        }
        if answer == "use" && !is_done.replace(true) {
            done(recorded.borrow().clone());
        }
    });
    dialog.present(Some(parent));
    dialog
}
