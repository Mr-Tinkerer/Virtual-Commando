// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;

use crate::library::watch;
use crate::logging::steps::{self, N_, Step};
use crate::os_logos::{self, LOGOS, Logo, Trouble};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcLogosRow {
        pub download: gtk::Button,
        pub check: gtk::Button,
        pub remove: gtk::Button,
        pub spinner: adw::Spinner,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcLogosRow {
        const NAME: &'static str = "VcLogosRow";
        type Type = super::VcLogosRow;
        type ParentType = adw::ActionRow;
    }

    impl ObjectImpl for VcLogosRow {
        fn constructed(&self) {
            self.parent_constructed();
            let row = self.obj();
            row.set_title(&gettext("OS logos"));
            row.set_use_markup(false);
            row.add_suffix(&self.spinner);
            self.download.add_css_class("suggested-action");
            self.check.set_label(&gettext("Check for _Updates"));
            self.remove.set_label(&gettext("_Remove"));
            self.remove.add_css_class("flat");
            for button in [&self.download, &self.check, &self.remove] {
                button.set_use_underline(true);
                button.set_valign(gtk::Align::Center);
                row.add_suffix(button);
            }
            self.download.connect_clicked(|_| download());
            self.check.connect_clicked(|_| {
                let step = Step::new("logos.update", N_("Check the OS logos for updates"));
                step.run(|| {
                    steps::spawn(async {
                        os_logos::logos()
                            .download(LOGOS.iter().collect(), true)
                            .await;
                    })
                });
            });
            self.remove.connect_clicked(|_| {
                let step = Step::new("logos.remove", N_("Remove the OS logos"));
                step.run(|| os_logos::logos().remove());
            });
            watch(
                &os_logos::logos(),
                "changed",
                &*row,
                super::VcLogosRow::update,
            );
            row.update();
        }
    }

    impl WidgetImpl for VcLogosRow {}
    impl ListBoxRowImpl for VcLogosRow {}
    impl PreferencesRowImpl for VcLogosRow {}
    impl ActionRowImpl for VcLogosRow {}
}

glib::wrapper! {
    /// Downloads the logos of operating systems with one click, and says which
    /// ones are there.
    pub struct VcLogosRow(ObjectSubclass<imp::VcLogosRow>)
        @extends adw::ActionRow, adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for VcLogosRow {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// All that are missing, or only those that failed.
fn download() {
    let logos = os_logos::logos();
    let failed = logos.failed();
    let (step, wanted) = if failed.is_empty() {
        let step = Step::new("logos.download", N_("Download the OS logos"));
        (step, logos.sorted().1)
    } else {
        let step = Step::new("logos.retry", N_("Try to download the OS logos again"));
        (step, failed)
    };
    step.run(|| steps::spawn(async move { logos.download(wanted, false).await }));
}

fn names(logos: &[&Logo]) -> String {
    let titles: Vec<_> = logos.iter().map(|logo| logo.title).collect();
    titles.join(", ")
}

impl VcLogosRow {
    /// With an icon like the checks of this computer. What the user can do with
    /// the logos later is only in the preferences.
    pub fn for_first_run() -> Self {
        let row = Self::default();
        let icon = gtk::Image::from_icon_name("vc-download-symbolic");
        icon.add_css_class("dimmed");
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        row.add_prefix(&icon);
        for button in [&row.imp().check, &row.imp().remove] {
            row.remove(button);
        }
        row
    }

    fn update(&self) {
        let imp = self.imp();
        let logos = os_logos::logos();
        let progress = logos.progress();
        let failed = logos.failed();
        let (there, missing) = logos.sorted();

        imp.spinner.set_visible(progress.is_some());
        let may_download = !failed.is_empty() || !missing.is_empty();
        imp.download.set_visible(progress.is_none() && may_download);
        imp.download.set_label(&if failed.is_empty() {
            gettext("_Download")
        } else {
            gettext("_Try Again")
        });
        let has_logos = progress.is_none() && !there.is_empty();
        imp.check.set_visible(has_logos && !may_download);
        imp.remove.set_visible(has_logos);

        let text = if let Some((done, count)) = progress {
            gettext("Downloading {n} of {count}…")
                .replace("{n}", &(done + 1).min(count).to_string())
                .replace("{count}", &count.to_string())
        } else if logos.trouble() == Some(Trouble::Offline) {
            gettext("Could not download the logos. Check your internet connection.")
        } else if logos.trouble() == Some(Trouble::Disk) {
            gettext("Could not save the logos. Check if your home folder has free space.")
        } else if there.is_empty() && !failed.is_empty() {
            gettext("The logos are not available right now. Try again later.")
        } else if there.is_empty() {
            gettext(
                "Show each system’s real logo on its VMs. Downloaded from Dashboard Icons, other free collections and a few of the projects’ own sites.",
            )
        } else if !failed.is_empty() {
            gettext("Downloaded, but these are not available right now: {names}")
                .replace("{names}", &names(&failed))
        } else if !missing.is_empty() {
            gettext("Downloaded, but there are more now: {names}")
                .replace("{names}", &names(&missing))
        } else if logos.is_fresh() {
            gettext("Up to date · {names}").replace("{names}", &names(&there))
        } else {
            gettext("Downloaded · {names}").replace("{names}", &names(&there))
        };
        self.set_subtitle(&text);
        self.set_subtitle_lines(if failed.is_empty() { 2 } else { 0 });
        let is_cut = there.len() > 1 && failed.is_empty() && progress.is_none();
        self.set_tooltip_text(is_cut.then_some(text.as_str()));
    }
}
