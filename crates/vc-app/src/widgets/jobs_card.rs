// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{CompositeTemplate, glib};

use super::VcJobRow;
use crate::library::{JobStore, VcJob, items, watch};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/jobs-card.ui")]
    pub struct VcJobsCard {
        #[template_child]
        pub button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub percent: TemplateChild<gtk::Label>,
        #[template_child]
        pub bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub status: TemplateChild<gtk::Label>,
        #[template_child]
        pub list: TemplateChild<gtk::ListBox>,
        pub store: OnceCell<Rc<JobStore>>,
        /// The first job, which the card shows.
        pub signals: OnceCell<glib::SignalGroup>,
        pub first: RefCell<Option<VcJob>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcJobsCard {
        const NAME: &'static str = "VcJobsCard";
        type Type = super::VcJobsCard;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcJobsCard {}
    impl WidgetImpl for VcJobsCard {}
    impl BinImpl for VcJobsCard {}
}

glib::wrapper! {
    /// The card below the library while jobs run. Clicking it shows them all.
    pub struct VcJobsCard(ObjectSubclass<imp::VcJobsCard>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcJobsCard {
    /// Called once, right after it was created.
    pub fn set_store(&self, store: Rc<JobStore>) {
        let imp = self.imp();
        let signals = glib::SignalGroup::new::<VcJob>();
        signals.connect_closure(
            "changed",
            false,
            glib::closure_local!(
                #[watch(rename_to = card)]
                self,
                move |_: VcJob| card.update()
            ),
        );
        let _ = imp.signals.set(signals);
        imp.list.bind_model(Some(store.jobs()), |job| {
            let job = job.downcast_ref::<VcJob>().expect("a job");
            // Only the button in it takes the focus.
            gtk::ListBoxRow::builder()
                .child(&VcJobRow::new(job))
                .activatable(false)
                .focusable(false)
                .build()
                .upcast()
        });
        watch(store.jobs(), "items-changed", self, Self::jobs_changed);
        let _ = imp.store.set(store);
        self.jobs_changed();
    }

    fn jobs(&self) -> Vec<VcJob> {
        let store = self.imp().store.get();
        store.map_or_else(Vec::new, |store| items(store.jobs()))
    }

    fn jobs_changed(&self) {
        let imp = self.imp();
        let first = self.jobs().into_iter().next();
        let signals = imp.signals.get().expect("set by set_store()");
        signals.set_target(first.as_ref());
        if first.is_none() {
            imp.button.popdown();
        }
        self.set_visible(first.is_some());
        imp.first.replace(first);
        self.update();
    }

    fn update(&self) {
        let imp = self.imp();
        let Some(job) = imp.first.borrow().clone() else {
            return;
        };
        imp.title.set_label(job.title());
        show_fraction(&imp.bar, &imp.percent, job.fraction());

        let others = self.jobs().len() as u32 - 1;
        let mut parts = vec![job.status()];
        if others > 0 {
            let text = ngettext("{n} more job", "{n} more jobs", others);
            parts.push(text.replace("{n}", &others.to_string()));
        }
        parts.retain(|part| !part.is_empty());
        let status = parts.join(" · ");
        imp.status.set_visible(!status.is_empty());
        imp.status.set_label(&status);
        let label = gettext("Jobs: {job}").replace("{job}", job.title());
        imp.button
            .update_property(&[gtk::accessible::Property::Label(&label)]);
    }
}

pub(super) fn show_fraction(bar: &gtk::ProgressBar, percent: &gtk::Label, fraction: Option<f64>) {
    bar.set_visible(fraction.is_some());
    percent.set_visible(fraction.is_some());
    if let Some(fraction) = fraction {
        bar.set_fraction(fraction);
        percent.set_label(&format!("{:.0}%", fraction * 100.0));
    }
}
