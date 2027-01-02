// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::library::{VcVm, watch};
use crate::os;
use crate::os_logos::{self, Logo};
use crate::vm_icon::{self, VmIcon};

const COLORS: u32 = 8;

mod imp {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    pub struct VcOsTile {
        /// What `picture` shows, to not decode it again.
        pub(super) image_source: RefCell<Option<String>>,
        pub(super) picture: gtk::Image,
        pub(super) letter: gtk::Label,
        pub(super) image: gtk::Image,
        pub(super) vm: glib::WeakRef<VcVm>,
        /// The ID and the name, if it shows an operating system.
        pub(super) os: RefCell<Option<(Option<String>, String)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcOsTile {
        const NAME: &'static str = "VcOsTile";
        type Type = super::VcOsTile;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for VcOsTile {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_css_class("os-tile");
            for widget in [
                self.letter.upcast_ref::<gtk::Widget>(),
                self.image.upcast_ref(),
                self.picture.upcast_ref(),
            ] {
                widget.add_css_class("tile");
                widget.set_halign(gtk::Align::Center);
                widget.set_valign(gtk::Align::Center);
                widget.set_accessible_role(gtk::AccessibleRole::Presentation);
            }
            let tile = self.obj();
            watch(&os_logos::logos(), "files-changed", &*tile, |tile| {
                tile.show_again();
            });
            // Some logos have another file for the dark style.
            watch(
                &adw::StyleManager::default(),
                "notify::dark",
                &*tile,
                |tile| {
                    tile.show_again();
                },
            );
            tile.connect_scale_factor_notify(super::VcOsTile::show_again);
        }
    }

    impl WidgetImpl for VcOsTile {}
    impl BinImpl for VcOsTile {}
}

glib::wrapper! {
    /// The icon of a VM: the one that the user picked, or else the logo of its
    /// operating system. Without the logo, it is a tile with a window for Windows,
    /// and with the first letter of the VM for others (doc 03, section 2.1).
    pub struct VcOsTile(ObjectSubclass<imp::VcOsTile>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for VcOsTile {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl VcOsTile {
    pub fn vm(&self) -> Option<VcVm> {
        self.imp().vm.upgrade()
    }

    pub fn set_vm(&self, vm: &VcVm) {
        let imp = self.imp();
        imp.vm.set(Some(vm));
        if vm.busy().is_some() {
            self.add_css_class("busy");
        } else {
            self.remove_css_class("busy");
        }
        let (stored, os) = vm.with(|vm| (vm.icon.clone(), vm.os.clone()));
        if stored.is_some() && self.child().is_some() && *imp.image_source.borrow() == stored {
            return;
        }
        imp.image_source.take();
        let is_windows = os.as_deref().is_some_and(os::is_windows);
        let icon = stored.as_deref().and_then(vm_icon::parse);
        let logo = match &icon {
            Some(VmIcon::Logo(logo)) if os_logos::logos().is_there(logo) => Some(*logo),
            None | Some(VmIcon::Logo(_)) => os.as_deref().and_then(os_logos::of_system),
            Some(_) => None,
        };
        if logo.is_some_and(|logo| self.show_logo(logo)) {
            return;
        }
        match icon {
            Some(VmIcon::Image(texture)) => {
                imp.picture.set_paintable(Some(&texture));
                self.show_picture();
                imp.image_source.replace(stored);
            }
            Some(VmIcon::Symbolic(name)) => self.show_symbol(name, color_of(vm.id().as_str())),
            None | Some(VmIcon::Logo(_)) if is_windows => self.show_symbol("vc-window-symbolic", 0),
            None | Some(VmIcon::Letter | VmIcon::Logo(_)) => {
                self.show_letter(&vm.display_name(), color_of(vm.id().as_str()));
            }
        }
    }

    /// Shows an operating system instead of a VM.
    pub fn set_os(&self, id: Option<&str>, name: &str) {
        self.imp()
            .os
            .replace(Some((id.map(str::to_owned), name.to_owned())));
        let logo = id.and_then(os_logos::of_system);
        if logo.is_some_and(|logo| self.show_logo(logo)) {
            return;
        }
        match id {
            Some(id) if os::is_windows(id) => self.show_symbol("vc-window-symbolic", 0),
            Some(id) => self.show_letter(name, color_of(id)),
            // Not a letter, because "Unknown" is no name.
            None => self.show_symbol("computer-symbolic", COLORS - 1),
        }
    }

    /// After a download, or on another screen.
    fn show_again(&self) {
        if let Some(vm) = self.vm() {
            self.set_vm(&vm);
            return;
        }
        let os = self.imp().os.borrow().clone();
        if let Some((id, name)) = os {
            self.set_os(id.as_deref(), &name);
        }
    }

    /// Returns whether it is downloaded.
    fn show_logo(&self, logo: &'static Logo) -> bool {
        // The sizes in style.css.
        let size = if self.has_css_class("large") {
            64
        } else if self.has_css_class("medium") {
            36
        } else {
            24
        };
        let paintable = os_logos::logos().paintable(logo, size, self.scale_factor());
        let Some(paintable) = paintable else {
            return false;
        };
        self.imp().picture.set_paintable(Some(&paintable));
        self.show_picture();
        true
    }

    fn show_picture(&self) {
        let picture = &self.imp().picture;
        picture.add_css_class("picture");
        self.set_child(Some(picture));
    }

    fn show_symbol(&self, name: &str, color: u32) {
        let image = &self.imp().image;
        image.set_icon_name(Some(name));
        self.set_child(Some(image));
        self.set_color(color);
    }

    fn show_letter(&self, name: &str, color: u32) {
        let first = name.chars().next();
        let first = first.map(|c| c.to_uppercase().to_string());
        let letter = &self.imp().letter;
        letter.set_text(&first.unwrap_or_default());
        self.set_child(Some(letter));
        self.set_color(color);
    }

    fn set_color(&self, color: u32) {
        for index in 0..COLORS {
            let class = format!("color-{index}");
            if let Some(tile) = self.child() {
                if index == color {
                    tile.add_css_class(&class);
                } else {
                    tile.remove_css_class(&class);
                }
            }
        }
    }
}

/// The same VM always gets the same color, even after a rename.
fn color_of(id: &str) -> u32 {
    let hash = id.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    hash % COLORS
}
