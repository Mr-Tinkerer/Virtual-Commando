// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};

use super::VcMeter;
use crate::format;
use crate::library::{VcConnection, VcVm, items};

/// There are no events for the load, so it has to be read again and again.
const INTERVAL: Duration = Duration::from_secs(3);

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/host-card.ui")]
    pub struct VcHostCard {
        #[template_child]
        pub icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub uri: TemplateChild<gtk::Label>,
        #[template_child]
        pub cpu: TemplateChild<VcMeter>,
        #[template_child]
        pub memory: TemplateChild<VcMeter>,
        #[template_child]
        pub storage: TemplateChild<VcMeter>,
        #[template_child]
        pub counts: TemplateChild<gtk::Label>,
        #[template_child]
        pub software: TemplateChild<gtk::Label>,
        #[template_child]
        pub kvm: TemplateChild<gtk::Label>,
        pub connection: RefCell<Option<VcConnection>>,
        /// Only connected to the current connection.
        pub signals: std::cell::OnceCell<glib::SignalGroup>,
        pub timer: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcHostCard {
        const NAME: &'static str = "VcHostCard";
        type Type = super::VcHostCard;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            VcMeter::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcHostCard {
        fn constructed(&self) {
            self.parent_constructed();
            let signals = glib::SignalGroup::new::<VcConnection>();
            for signal in ["changed", "vms-changed", "host-changed"] {
                let card = self.obj().downgrade();
                signals.connect_closure(
                    signal,
                    false,
                    glib::closure_local!(move |_: VcConnection| {
                        if let Some(card) = card.upgrade() {
                            card.update();
                        }
                    }),
                );
            }
            let _ = self.signals.set(signals);
        }
    }

    impl WidgetImpl for VcHostCard {
        /// Only asks while someone can see the answer.
        fn map(&self) {
            self.parent_map();
            self.obj().read();
            let card = self.obj().downgrade();
            let timer = glib::timeout_add_local(INTERVAL, move || {
                let Some(card) = card.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                card.read();
                glib::ControlFlow::Continue
            });
            self.timer.replace(Some(timer));
        }

        fn unmap(&self) {
            if let Some(timer) = self.timer.take() {
                timer.remove();
            }
            self.parent_unmap();
        }
    }

    impl BinImpl for VcHostCard {}
}

glib::wrapper! {
    /// How busy the host of a connection is.
    pub struct VcHostCard(ObjectSubclass<imp::VcHostCard>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcHostCard {
    pub fn set_connection(&self, connection: Option<&VcConnection>) {
        let imp = self.imp();
        if imp.connection.borrow().as_ref() != connection {
            imp.connection.replace(connection.cloned());
            let signals = imp.signals.get().expect("set when constructed");
            signals.set_target(connection);
            self.read();
        }
        self.update();
    }

    fn read(&self) {
        if let Some(connection) = &*self.imp().connection.borrow() {
            connection.read_host();
        }
    }

    fn update(&self) {
        let imp = self.imp();
        let Some(connection) = imp.connection.borrow().clone() else {
            return;
        };
        let host = connection.host();
        imp.icon.set_icon_name(Some(connection.icon()));
        imp.title.set_label(&connection.label());
        imp.uri.set_label(connection.uri());

        let threads = host.cpu_threads.unwrap_or_default();
        imp.cpu.show(connection.cpu_load().map(|load| {
            let text = gettext("{percent}% of {threads} threads")
                .replace("{percent}", &format!("{:.0}", load * 100.0))
                .replace("{threads}", &threads.to_string());
            (load, text)
        }));
        imp.memory.show(
            host.memory
                .map(|memory| (memory.fraction(), format::usage(memory.used, memory.total))),
        );
        if let Some(pool) = &host.storage {
            let title = gettext("Storage · {pool}").replace("{pool}", &pool.name);
            imp.storage.set_title(title);
            imp.storage.warn_when_full(pool.usage.fraction());
        }
        imp.storage.show(host.storage.map(|pool| {
            let usage = pool.usage;
            (usage.fraction(), format::usage(usage.used, usage.total))
        }));

        imp.counts.set_label(&counts(&items(connection.vms())));
        let capabilities = connection.capabilities();
        imp.software.set_label(&capabilities.software);
        imp.kvm
            .set_visible(capabilities.hardware_acceleration.is_some());
        if capabilities.hardware_acceleration == Some(true) {
            imp.kvm.set_label(&gettext("KVM ✓"));
            imp.kvm.remove_css_class("warning");
        } else {
            imp.kvm.set_label(&gettext("No KVM"));
            imp.kvm.add_css_class("warning");
        }
    }
}

/// Such as "2 running · 4 shut off".
fn counts(vms: &[VcVm]) -> String {
    let mut counts = BTreeMap::new();
    for vm in vms {
        *counts.entry(vm.status()).or_insert(0) += 1;
    }
    if counts.is_empty() {
        return gettext("No virtual machines");
    }
    counts
        .into_iter()
        .map(|(status, count)| format!("{count} {}", status.text().to_lowercase()))
        .collect::<Vec<_>>()
        .join(" · ")
}
