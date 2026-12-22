// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::library::VcVm;
use crate::os;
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
        }
    }

    impl WidgetImpl for VcOsTile {}
    impl BinImpl for VcOsTile {}
}

glib::wrapper! {
    /// The icon of a VM: the one that the user picked, or else a tile with its first letter, or a window for
    /// Windows, whose logo must not be used (doc 03, section 2.1).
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
        let (stored, is_windows) = vm.with(|vm| {
            let is_windows = vm.os.as_deref().is_some_and(os::is_windows);
            (vm.icon.clone(), is_windows)
        });
        if stored.is_some() && self.child().is_some() && *imp.image_source.borrow() == stored {
            return;
        }
        imp.image_source.take();
        let icon = stored.as_deref().and_then(vm_icon::parse);
        let color = match icon {
            Some(VmIcon::Image(texture)) => {
                imp.picture.set_paintable(Some(&texture));
                imp.picture.add_css_class("picture");
                self.set_child(Some(&imp.picture));
                imp.image_source.replace(stored);
                return;
            }
            Some(VmIcon::Symbolic(name)) => {
                imp.image.set_icon_name(Some(name));
                self.set_child(Some(&imp.image));
                color_of(vm.id().as_str())
            }
            None if is_windows => {
                imp.image.set_icon_name(Some("vc-window-symbolic"));
                self.set_child(Some(&imp.image));
                0
            }
            None | Some(VmIcon::Letter) => {
                let first = vm.display_name().chars().next();
                let letter = first.map(|c| c.to_uppercase().to_string());
                imp.letter.set_text(&letter.unwrap_or_default());
                self.set_child(Some(&imp.letter));
                color_of(vm.id().as_str())
            }
        };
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
