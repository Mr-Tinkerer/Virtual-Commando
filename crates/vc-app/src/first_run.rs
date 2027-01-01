// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Checks if this computer can run VMs, and helps to fix it (doc 03, section
//! 3.11).

use std::cell::{OnceCell, RefCell};
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, glib};

use crate::errors;
use crate::logging::steps::{self, N_, Step};
use crate::providers::setup::{self, Check, CheckStatus, Fix};
use crate::widgets::VcLogosRow;

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/first-run.ui")]
    pub struct VcFirstRun {
        #[template_child]
        pub header: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub summary: TemplateChild<gtk::Label>,
        #[template_child]
        pub checks: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub again: TemplateChild<gtk::Button>,
        #[template_child]
        pub continue_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub command_note: TemplateChild<gtk::Label>,
        /// What the user has to do after the fixes so far.
        pub afterwards: RefCell<Option<String>>,
        /// Below the checks, but not one of them.
        pub logos: OnceCell<VcLogosRow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcFirstRun {
        const NAME: &'static str = "VcFirstRun";
        type Type = super::VcFirstRun;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcFirstRun {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("continue").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            let page = self.obj();
            self.continue_button.connect_clicked(glib::clone!(
                #[weak]
                page,
                move |_| page.emit_by_name::<()>("continue", &[])
            ));
            self.again.connect_clicked(glib::clone!(
                #[weak]
                page,
                move |_| {
                    Step::new("app.check-computer", N_("Check this computer"))
                        .run(|| steps::spawn(async move { page.check().await }));
                }
            ));
        }
    }

    impl WidgetImpl for VcFirstRun {}
    impl BinImpl for VcFirstRun {}
}

glib::wrapper! {
    /// Emits `continue` when the user is done with it.
    pub struct VcFirstRun(ObjectSubclass<imp::VcFirstRun>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VcFirstRun {
    pub fn header(&self) -> adw::HeaderBar {
        self.imp().header.get()
    }

    /// Runs the checks and shows them. Returns whether VMs will work.
    pub async fn check(&self) -> bool {
        let imp = self.imp();
        imp.again.set_sensitive(false);
        imp.checks.remove_all();
        imp.summary.set_label(&gettext(
            "Checking if this computer is ready to run virtual machines",
        ));
        imp.command_note.set_visible(false);
        let result = setup::check().await;
        imp.again.set_sensitive(true);
        match result {
            Ok(checks) => {
                for check in &checks {
                    let (check_name, detail) = (&check.title, &check.detail);
                    tracing::info!(status = ?check.status, name = check_name, detail, "checked");
                }
                self.show_checks(&checks);
                checks
                    .iter()
                    .all(|check| check.status != CheckStatus::Failed)
            }
            Err(error) => {
                errors::show(self, &error);
                self.show_logos();
                // Not knowing is no reason to get in the way.
                true
            }
        }
    }

    pub fn show_checks(&self, checks: &[Check]) {
        let imp = self.imp();
        imp.checks.remove_all();
        for check in checks {
            imp.checks.append(&self.row(check));
        }
        self.show_logos();
        let has = |status| checks.iter().any(|check| check.status == status);
        imp.summary.set_label(&if has(CheckStatus::Failed) {
            gettext("Virtual machines won't work well until this is fixed")
        } else if has(CheckStatus::Warning) {
            gettext("This computer can run virtual machines, but look at the warning")
        } else {
            gettext("This computer is ready to run virtual machines")
        });

        let commands: Vec<_> = checks
            .iter()
            .filter_map(|check| check.fix.as_ref())
            .map(|fix| {
                let command = glib::markup_escape_text(&fix.command_line());
                format!("<tt>{command}</tt>")
            })
            .collect();
        let mut note = Vec::new();
        if !commands.is_empty() {
            note.push(gettext("“Fix…” asks for your password and then runs:"));
            note.extend(commands);
        }
        if let Some(text) = &*imp.afterwards.borrow() {
            note.push(glib::markup_escape_text(text).into());
        }
        imp.command_note.set_visible(!note.is_empty());
        imp.command_note.set_markup(&note.join("\n"));
    }

    /// Asks the user to download the logos of operating systems.
    fn show_logos(&self) {
        let imp = self.imp();
        let row = imp.logos.get_or_init(VcLogosRow::for_first_run);
        imp.checks.append(row);
    }

    fn row(&self, check: &Check) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&check.title)
            .subtitle(&check.detail)
            .build();
        let (icon, class, label) = match check.status {
            CheckStatus::Ok => ("object-select-symbolic", "success", gettext("OK")),
            CheckStatus::Failed => ("dialog-error-symbolic", "error", gettext("Problem")),
            CheckStatus::Warning => ("dialog-warning-symbolic", "warning", gettext("Warning")),
            CheckStatus::Info => ("dialog-information-symbolic", "dimmed", gettext("Note")),
        };
        let icon = gtk::Image::from_icon_name(icon);
        icon.add_css_class(class);
        icon.update_property(&[gtk::accessible::Property::Label(&label)]);
        row.add_prefix(&icon);
        if let Some(fix) = &check.fix {
            let button = gtk::Button::builder()
                .label(gettext("_Fix…"))
                .use_underline(true)
                .valign(gtk::Align::Center)
                .css_classes(["suggested-action"])
                .build();
            let fix = fix.clone();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |button| {
                    // One password dialog is enough.
                    button.set_sensitive(false);
                    let fix = fix.clone();
                    Step::new("fix", N_("Fix a problem"))
                        .target(fix.id)
                        .run(|| steps::spawn(async move { page.run(fix).await }));
                }
            ));
            row.add_suffix(&button);
        }
        row
    }

    async fn run(&self, fix: Fix) {
        match fix.run().await {
            Ok(()) => {
                if fix.afterwards.is_some() {
                    self.imp().afterwards.replace(fix.afterwards);
                }
            }
            Err(error) => errors::show(self, &error),
        }
        self.check().await;
    }
}
