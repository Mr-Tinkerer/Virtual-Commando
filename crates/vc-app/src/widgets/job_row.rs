// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};
use virtual_commando_core::job::JobStep;

use super::jobs_card::show_fraction;
use crate::library::{StepState, VcJob, watch};

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/job-row.ui")]
    pub struct VcJobRow {
        #[template_child]
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub percent: TemplateChild<gtk::Label>,
        #[template_child]
        pub cancel: TemplateChild<gtk::Button>,
        #[template_child]
        pub bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub status: TemplateChild<gtk::Label>,
        #[template_child]
        pub steps: TemplateChild<gtk::Box>,
        pub job: OnceCell<VcJob>,
        pub shown_steps: RefCell<Vec<(JobStep, StepState)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcJobRow {
        const NAME: &'static str = "VcJobRow";
        type Type = super::VcJobRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcJobRow {}
    impl WidgetImpl for VcJobRow {}
    impl BinImpl for VcJobRow {}
}

glib::wrapper! {
    /// A job in the Jobs popover, with its steps.
    pub struct VcJobRow(ObjectSubclass<imp::VcJobRow>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcJobRow {
    pub fn new(job: &VcJob) -> Self {
        let row: Self = glib::Object::new();
        let imp = row.imp();
        let _ = imp.job.set(job.clone());
        imp.title.set_label(job.title());
        imp.cancel.connect_clicked(glib::clone!(
            #[weak]
            job,
            move |_| job.cancel()
        ));
        watch(job, "changed", &row, Self::update);
        row.update();
        row
    }

    fn update(&self) {
        let imp = self.imp();
        let job = imp.job.get().expect("set by new()");
        show_fraction(&imp.bar, &imp.percent, job.fraction());
        imp.cancel.set_visible(job.can_cancel());
        let status = job.status();
        imp.status.set_visible(!status.is_empty());
        imp.status.set_label(&status);

        let steps = job.steps();
        if *imp.shown_steps.borrow() == steps {
            return;
        }
        while let Some(step) = imp.steps.first_child() {
            imp.steps.remove(&step);
        }
        for (step, state) in &steps {
            imp.steps.append(&step_line(step, *state));
        }
        imp.steps.set_visible(!steps.is_empty());
        imp.shown_steps.replace(steps);
    }
}

fn step_line(step: &JobStep, state: StepState) -> gtk::Box {
    let line = gtk::Box::builder().spacing(10).build();
    let (icon, description): (gtk::Widget, _) = match state {
        StepState::Done => {
            let icon = gtk::Image::from_icon_name("object-select-symbolic");
            icon.add_css_class("success");
            (icon.upcast(), gettext("Done"))
        }
        StepState::Running => (adw::Spinner::new().upcast(), gettext("In progress")),
        StepState::Waiting => {
            let icon = gtk::Box::builder()
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .css_classes(["status-dot", "off"])
                .build();
            (icon.upcast(), gettext("Not started"))
        }
    };
    icon.set_width_request(16);
    icon.set_tooltip_text(Some(&description));
    line.append(&icon);

    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    let label = |label: &str| {
        gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build()
    };
    text.append(&label(&step.title));
    if !step.detail.is_empty() {
        let detail = label(&step.detail);
        detail.add_css_class("caption");
        detail.add_css_class("dimmed");
        text.append(&detail);
    }
    if state == StepState::Waiting {
        text.add_css_class("dimmed");
    }
    line.append(&text);
    line
}
