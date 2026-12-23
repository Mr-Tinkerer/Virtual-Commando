// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::OnceCell;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_core::AddressSource;

use super::while_mapped;
use crate::library::{VcVm, watch};

/// Addresses change without an event.
pub const INTERVAL: Duration = Duration::from_secs(5);

/// Says where the address comes from.
pub fn address_title(source: AddressSource) -> String {
    let source = match source {
        AddressSource::GuestAgent => gettext("from the guest agent"),
        AddressSource::DhcpLease => gettext("from the host's network"),
        AddressSource::HostArp => gettext("last seen by the host"),
    };
    format!("{} · {source}", gettext("IP address"))
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcAddressRow {
        pub(super) vm: OnceCell<VcVm>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcAddressRow {
        const NAME: &'static str = "VcAddressRow";
        type Type = super::VcAddressRow;
        type ParentType = adw::ActionRow;
    }

    impl ObjectImpl for VcAddressRow {
        fn constructed(&self) {
            self.parent_constructed();
            let row = self.obj();
            row.add_css_class("property");
            row.set_visible(false);
            let copy = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text(gettext("Copy IP Address"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            copy.connect_clicked(glib::clone!(
                #[weak]
                row,
                move |_| row.copy()
            ));
            row.add_suffix(&copy);
        }
    }

    impl WidgetImpl for VcAddressRow {}
    impl ListBoxRowImpl for VcAddressRow {}
    impl PreferencesRowImpl for VcAddressRow {}
    impl ActionRowImpl for VcAddressRow {}
}

glib::wrapper! {
    /// The IP addresses of a VM. Hidden while the host knows none.
    pub struct VcAddressRow(ObjectSubclass<imp::VcAddressRow>)
        @extends adw::ActionRow, adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcAddressRow {
    /// Called once, right after it was created. `page` is what has to be on
    /// the screen for reading them, because the row itself can be hidden.
    pub fn set_vm(&self, vm: &VcVm, page: &impl IsA<gtk::Widget>) {
        let _ = self.imp().vm.set(vm.clone());
        watch(vm, "changed", self, Self::update);
        while_mapped(
            page,
            INTERVAL,
            glib::clone!(
                #[strong]
                vm,
                move |_| vm.read_addresses()
            ),
        );
        self.update();
    }

    fn update(&self) {
        let vm = self.imp().vm.get().expect("set by set_vm()");
        let addresses = vm.addresses();
        self.set_visible(addresses.is_some());
        let Some(known) = addresses else { return };
        let mut title = address_title(known.source);
        let others = known.addresses.len() - 1;
        if others > 0 {
            title = format!("{title} · +{others}");
        }
        self.set_title(&title);
        self.set_subtitle(&known.addresses[0].to_string());
        let all: Vec<String> = known.addresses.iter().map(ToString::to_string).collect();
        self.set_tooltip_text((others > 0).then(|| all.join("\n")).as_deref());
    }

    fn copy(&self) {
        let vm = self.imp().vm.get().expect("set by set_vm()");
        if let Some(known) = vm.addresses() {
            self.clipboard().set_text(&known.addresses[0].to_string());
            let text = gettext("IP address copied").to_variant();
            let _ = self.activate_action("win.toast", Some(&text));
        }
    }
}
