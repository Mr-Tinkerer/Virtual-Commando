// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Writes everything of one session to a text file for a bug report
//! (planning/07-logging.md, section 6). Nothing is sent anywhere.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use tracing::Span;
use virtual_commando_core::{ErrorDetail, ErrorKind, Time, VcError};
use virtual_commando_libvirt::crash_report::{Coredumpctl, Crash, Dump, Search};

use crate::library::{JobStore, Library, VcVm, items};
use crate::logging::steps::{self, N_, Step};
use crate::logging::{self, End, Record, report};
use crate::logs_page::{
    earlier_runs, locked, read_session, run_label, this_session, unlock_all, unreadable,
};
use crate::{crash_dump, errors, format};

/// A long text makes the preview slow. The file has everything.
const PREVIEW: usize = 200_000;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VcReportDialog {
        pub session: adw::ComboRow,
        pub locked: adw::ActionRow,
        pub hides_private: adw::SwitchRow,
        pub with_dump: adw::SwitchRow,
        pub size: gtk::Label,
        pub preview: gtk::TextView,
        pub copy: gtk::Button,
        pub save: gtk::Button,

        /// The choices of `session`. `None` is this one.
        pub runs: RefCell<Vec<Option<PathBuf>>>,
        pub folders: RefCell<Vec<String>>,
        pub text: RefCell<Rc<str>>,
        /// When the text was made, which is in it and in the name of the file.
        pub file_name: RefCell<String>,
        /// Goes up with each time it loads, so that a slow one is not shown.
        pub loading: Cell<u32>,
        pub coredumpctl: RefCell<Coredumpctl>,
        /// What the system has of the crash that ended the session at this
        /// path, so that it is only asked once.
        pub crash: RefCell<Option<(PathBuf, Search)>>,
        pub jobs: OnceCell<Rc<JobStore>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcReportDialog {
        const NAME: &'static str = "VcReportDialog";
        type Type = super::VcReportDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for VcReportDialog {}
    impl WidgetImpl for VcReportDialog {}
    impl AdwDialogImpl for VcReportDialog {}
}

glib::wrapper! {
    pub struct VcReportDialog(ObjectSubclass<imp::VcReportDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl VcReportDialog {
    /// `run` is the file of an earlier session.
    pub fn new(library: &Library, run: Option<PathBuf>) -> Self {
        let dialog: Self = glib::Object::new();
        let imp = dialog.imp();
        imp.folders.replace(folders(library));
        let _ = imp.jobs.set(Rc::clone(library.jobs()));
        let mut runs = vec![None];
        let mut labels = vec![this_session()];
        if let Some(run) = run {
            labels.push(gettext("The chosen session"));
            runs.push(Some(run));
        }
        let chosen = u32::try_from(runs.len() - 1).unwrap_or(0);
        imp.runs.replace(runs);
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        imp.session.set_model(Some(&gtk::StringList::new(&labels)));
        imp.session.set_selected(chosen);
        imp.hides_private.set_active(true);
        dialog.lay_out();
        dialog.connect();
        dialog.load();
        let weak = dialog.downgrade();
        glib::spawn_future_local(async move {
            let runs = earlier_runs().await.unwrap_or_default();
            let Some(dialog) = weak.upgrade() else { return };
            let imp = dialog.imp();
            let chosen = dialog.run();
            let mut labels = vec![this_session()];
            labels.extend(runs.iter().map(run_label));
            let mut paths = vec![None];
            paths.extend(runs.into_iter().map(|run| Some(run.path)));
            let position = paths.iter().position(|path| *path == chosen).unwrap_or(0);
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            imp.runs.replace(paths);
            if let Some(model) = imp.session.model().and_downcast::<gtk::StringList>() {
                model.splice(0, model.n_items(), &labels);
            }
            imp.session
                .set_selected(u32::try_from(position).unwrap_or(0));
        });
        dialog
    }

    fn run(&self) -> Option<PathBuf> {
        let imp = self.imp();
        let runs = imp.runs.borrow();
        runs.get(imp.session.selected() as usize).cloned().flatten()
    }

    fn lay_out(&self) {
        let imp = self.imp();
        self.set_title(&gettext("Save Report"));
        self.set_content_width(640);
        self.set_content_height(620);

        imp.session.set_title(&gettext("Session"));
        imp.session.set_use_subtitle(true);
        imp.locked
            .add_prefix(&gtk::Image::from_icon_name("changes-prevent-symbolic"));
        imp.locked
            .set_subtitle(&gettext("Unlock to have it in the report"));
        imp.locked.set_visible(false);
        let unlock = gtk::Button::builder()
            .label(gettext("_Unlock All…"))
            .use_underline(true)
            .valign(gtk::Align::Center)
            .build();
        unlock.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                Step::new("logs.unlock", N_("Unlock QEMU's logs")).run(|| {
                    steps::spawn(async move {
                        if unlock_all(dialog.upcast_ref()).await {
                            dialog.load();
                        }
                    })
                });
            }
        ));
        imp.locked.add_suffix(&unlock);
        imp.hides_private
            .set_title(&gettext("Hide Private Details"));
        imp.hides_private.set_subtitle(&gettext(
            "Replaces names of VMs, users, hosts and files, and IP and MAC addresses, with stand-ins that keep the type, such as win11-1",
        ));
        imp.with_dump
            .set_title(&gettext("Save the Memory Dump Too"));
        imp.with_dump.set_visible(false);
        let options = adw::PreferencesGroup::builder()
            .description(gettext(
                "The report has everything that was logged in the session.",
            ))
            .build();
        options.add(&imp.session);
        options.add(&imp.locked);
        options.add(&imp.hides_private);
        options.add(&imp.with_dump);

        imp.preview.set_editable(false);
        imp.preview.set_monospace(true);
        imp.preview.set_wrap_mode(gtk::WrapMode::WordChar);
        imp.preview.set_top_margin(12);
        imp.preview.set_bottom_margin(12);
        imp.preview.set_left_margin(12);
        imp.preview.set_right_margin(12);
        imp.preview.add_css_class("caption");
        imp.preview
            .update_property(&[gtk::accessible::Property::Label(&gettext("Preview"))]);
        let scrolled = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(180)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["card", "report"])
            .child(&imp.preview)
            .build();
        let heading = gtk::Label::builder()
            .label(gettext("Preview"))
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build();
        imp.size.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        imp.size.add_css_class("dim-label");
        imp.size.add_css_class("caption");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&heading);
        line.append(&imp.size);
        let note = gtk::Label::builder()
            .label(gettext(
                "Read it before you share it. A name inside a message of another program can be missed.",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&options);
        content.append(&line);
        content.append(&scrolled);
        content.append(&note);

        let cancel = gtk::Button::with_mnemonic(&gettext("_Cancel"));
        cancel.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                dialog.close();
            }
        ));
        imp.copy.set_label(&gettext("C_opy"));
        imp.copy.set_use_underline(true);
        imp.save.set_label(&gettext("_Save…"));
        imp.save.set_use_underline(true);
        imp.save.add_css_class("suggested-action");
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&imp.save);
        header.pack_end(&imp.copy);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&content)
            .build();
        let view = adw::ToolbarView::builder().content(&scrolled).build();
        view.add_top_bar(&header);
        self.set_child(Some(&view));
    }

    fn connect(&self) {
        let imp = self.imp();
        imp.session.connect_selected_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                // It is a new choice for each session.
                dialog.imp().with_dump.set_active(false);
                dialog.load();
            }
        ));
        imp.hides_private.connect_active_notify(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.load()
        ));
        imp.copy.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                Step::new("logs.copy-report", N_("Copy the report")).run(|| {
                    let text = dialog.imp().text.borrow().clone();
                    dialog.clipboard().set_text(&text);
                    let message = gettext("Report copied").to_variant();
                    let _ = dialog.activate_action("win.toast", Some(&message));
                });
            }
        ));
        imp.save.connect_clicked(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                Step::new("logs.save-report", N_("Save the report"))
                    .run(|| steps::spawn(async move { dialog.save().await }));
            }
        ));
    }

    /// Makes the text again.
    fn load(&self) {
        let imp = self.imp();
        let loading = imp.loading.get() + 1;
        imp.loading.set(loading);
        imp.copy.set_sensitive(false);
        imp.save.set_sensitive(false);
        // systemd can take a few seconds to look for a crash.
        imp.size.set_label(&gettext("Loading…"));
        let known = imp.crash.borrow().clone();
        let coredumpctl = imp.coredumpctl.borrow().clone();
        let span = Span::current();
        let run = self.run();
        let folders = imp.folders.borrow().clone();
        let hides_private = imp.hides_private.is_active();
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let end = run
                    .as_deref()
                    .map_or(Ok(End::StillRunning), logging::end_of)?;
                let records = read_session(run.as_deref())?;
                let crash = run.filter(|_| end == End::Missing).map(|run| match known {
                    Some((path, crash)) if path == run => (path, crash),
                    _ => {
                        let crash = span.in_scope(|| find_crash(&coredumpctl, &run, &records));
                        (run, crash)
                    }
                });
                let created = Time::now();
                let search = crash.as_ref().map(|(_, search)| search);
                let text = report::text(&records, &folders, hides_private, created, end, search);
                let name = report::file_name(created);
                std::io::Result::Ok((text, name, locked(&records), crash))
            })
            .await;
            let Some(dialog) = weak.upgrade() else { return };
            if dialog.imp().loading.get() != loading {
                return;
            }
            match result {
                Ok(Ok((text, name, locked, crash))) => {
                    dialog.imp().crash.replace(crash);
                    dialog.show_dump_choice();
                    dialog.show_text(text, name, locked);
                }
                Ok(Err(error)) => {
                    dialog.imp().size.set_label("");
                    errors::show(&dialog, &unreadable(&error));
                }
                Err(_) => {}
            }
        });
    }

    fn crash(&self) -> Option<Crash> {
        match &*self.imp().crash.borrow() {
            Some((_, Search::Found(crash))) => Some(crash.clone()),
            _ => None,
        }
    }

    fn show_dump_choice(&self) {
        let row = &self.imp().with_dump;
        let crash = self.crash();
        row.set_visible(crash.is_some());
        let dump = crash.map(|crash| crash.dump);
        let can_save = matches!(dump, Some(Dump::Kept { .. }));
        row.set_sensitive(can_save);
        if !can_save {
            row.set_active(false);
        }
        row.set_subtitle(&match dump {
            Some(Dump::Kept { .. }) => gettext(
                "A second file with everything that was in the app's memory when it crashed. It can have passwords, names and pictures of VM screens. “Hide Private Details” can't remove them. Never attach it to a public issue.",
            ),
            Some(Dump::Deleted) => gettext("The system has already deleted it"),
            Some(Dump::NotReadable) => gettext("The system does not let you read it"),
            Some(Dump::NotKept) | None => gettext("The system did not keep it"),
        });
    }

    fn show_text(&self, text: String, file_name: String, locked: usize) {
        let imp = self.imp();
        let mut end = text.len().min(PREVIEW);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let mut preview = text[..end].to_owned();
        if end < text.len() {
            preview.push_str("\n…\n");
            preview.push_str(&gettext(
                "The preview ends here. Copy and Save have the whole text.",
            ));
        }
        imp.preview.buffer().set_text(&preview);
        imp.size.set_label(&format!(
            "{file_name} · {}",
            format::bytes(text.len() as u64)
        ));
        imp.text.replace(text.into());
        imp.file_name.replace(file_name);
        imp.locked.set_visible(locked > 0);
        let count = u32::try_from(locked).unwrap_or(u32::MAX);
        // Translators: {} is a number.
        let title = ngettext(
            "{} QEMU log is still locked",
            "{} QEMU logs are still locked",
            count,
        );
        imp.locked
            .set_title(&title.replace("{}", &count.to_string()));
        imp.copy.set_sensitive(true);
        imp.save.set_sensitive(true);
    }

    async fn save(&self) {
        let is_wanted = self.imp().with_dump.is_active();
        let crash = self.crash().filter(|_| is_wanted);
        let window = self.root().and_downcast::<gtk::Window>();
        let chooser = gtk::FileDialog::builder()
            .title(gettext("Save Report"))
            .initial_name(self.imp().file_name.borrow().as_str())
            .build();
        let Ok(file) = chooser.save_future(window.as_ref()).await else {
            return;
        };
        let path = file.path();
        if crash.is_some() && path.is_none() {
            let text = gettext(
                "The memory dump can only be saved on this computer. Choose another folder.",
            );
            errors::show(self, &VcError::new(ErrorKind::Unsupported, text));
            return;
        }
        let text = self.imp().text.borrow().as_bytes().to_vec();
        let flags = gio::FileCreateFlags::REPLACE_DESTINATION;
        let saved = file.replace_contents_future(text, None, false, flags).await;
        match saved {
            Ok(_) => {
                tracing::info!(with_dump = crash.is_some(), "report saved");
                if let (Some(crash), Some(path), Some(jobs)) = (crash, path, self.imp().jobs.get())
                {
                    let coredumpctl = self.imp().coredumpctl.borrow().clone();
                    jobs.add(crash_dump::save(coredumpctl, crash, path), None);
                }
                let message = gettext("Report saved").to_variant();
                let _ = self.activate_action("win.toast", Some(&message));
                self.close();
            }
            Err((_, error)) => {
                let text = gettext("The report could not be saved.");
                let detail = ErrorDetail {
                    message: error.to_string(),
                    source: "file".into(),
                    code: String::new(),
                };
                let error = VcError::new(ErrorKind::Failed, text).with_detail(detail);
                errors::show(self, &error);
            }
        }
    }
}

fn folders(library: &Library) -> Vec<String> {
    let mut folders = Vec::new();
    for connection in library.iter() {
        let vms = items::<VcVm>(connection.vms()).into_iter();
        folders.extend(vms.filter_map(|vm| vm.with(|vm| vm.folder.clone())));
    }
    folders
}

/// Asks the system about the crash that ended a session. Blocks.
fn find_crash(coredumpctl: &Coredumpctl, run: &Path, records: &[Arc<Record>]) -> Search {
    let start = logging::start_of(run).or_else(|| Some(records.first()?.time));
    match (report::process_id(records), start) {
        (Some(pid), Some(start)) => {
            // Only one session runs at a time, so it crashed before the next.
            let runs = run.parent().and_then(|folder| logging::runs(folder).ok());
            let later = runs.into_iter().flatten().map(|run| run.start);
            let next = later.filter(|later| *later > start).min();
            coredumpctl.find(pid, start, next)
        }
        // Written by an older version.
        _ => Search::Failed("the log does not have the process ID".into()),
    }
}
