// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The wizard for new VMs (doc 03, section 3.5). What the user has chosen is a
//! `Draft`, and the pages only show and change it.

mod draft;
mod pages;
#[cfg(test)]
mod tests;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, gio, glib};
use virtual_commando_core::{ErrorKind, PowerAction, VcError, VmId};
use virtual_commando_libvirt::osinfo::{self, OsInfo};
use virtual_commando_libvirt::{BlockedFolders, DomainEdit};
use virtual_commando_xml::{DiskFormat, DiskSource, DomainDef, Firmware, NicSource};

use self::draft::{Defaults, Draft, FirmwareChoice, Source};
use super::editor::{self, Choice, Image, ImagePlace, Preset};
use super::{call, definition, devices};
use crate::library::{VcConnection, VcVm, items};
use crate::logging::steps::{self, N_, Step};
use crate::main_view::VcMainView;
use crate::widgets::VcOsTile;
use crate::{errors, format, settings, vm_actions};

/// How long to wait for more letters of a path.
const TYPING_PAUSE: Duration = Duration::from_millis(400);

/// The pages in their order.
const PAGES: [&str; 4] = ["source", "os", "resources", "summary"];

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/new-vm-dialog.ui")]
    pub struct VcNewVmDialog {
        #[template_child]
        pub window_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub back_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub working: TemplateChild<adw::Spinner>,
        #[template_child]
        pub steps: TemplateChild<gtk::Box>,
        #[template_child]
        pub narrow_step: TemplateChild<gtk::Label>,
        #[template_child]
        pub pages: TemplateChild<adw::NavigationView>,

        #[template_child]
        pub from_media: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub from_disk: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub image_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub image_problem: TemplateChild<gtk::Image>,
        #[template_child]
        pub browse_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub problem_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub detected_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub detecting: TemplateChild<adw::Spinner>,
        #[template_child]
        pub detected_tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub change_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub access_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub access_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub used_row: TemplateChild<adw::ActionRow>,

        #[template_child]
        pub os_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub os_tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub os_choice: TemplateChild<adw::ComboRow>,

        #[template_child]
        pub name_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub name_problem: TemplateChild<gtk::Image>,
        #[template_child]
        pub vcpus_row: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub memory_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub memory_scale: TemplateChild<gtk::Scale>,
        #[template_child]
        pub memory_spin: TemplateChild<gtk::SpinButton>,
        #[template_child]
        pub disk_row: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub pool_row: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub existing_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub network_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub network_kind: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub network_choice: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub firmware_row: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub tpm_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub customize_row: TemplateChild<adw::SwitchRow>,

        #[template_child]
        pub ready_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub ready_tile: TemplateChild<VcOsTile>,
        #[template_child]
        pub sum_os: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_source: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_hardware: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_disk: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_firmware: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_network: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub sum_display: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub start_switch: TemplateChild<gtk::Switch>,

        pub connection: OnceCell<VcConnection>,
        pub view: glib::WeakRef<VcMainView>,
        pub draft: RefCell<Draft>,
        pub systems: RefCell<Arc<Vec<OsInfo>>>,
        /// Whether the host told what it has.
        pub is_ready: Cell<bool>,
        /// Creates the VM now.
        pub is_working: Cell<bool>,
        /// The widgets get new values, and that is not the user.
        pub is_syncing: Cell<bool>,
        /// Reads the image.
        pub is_checking: Cell<bool>,
        /// Counts up, so that an old answer about an image is ignored.
        pub check: Cell<u32>,
        pub image_problem_text: RefCell<Option<String>>,
        /// What the two sources have in the entry.
        pub texts: RefCell<[String; 2]>,
        pub blocked: RefCell<Option<BlockedFolders>>,
        pub users: RefCell<Vec<String>>,
        /// The user wants to choose any network.
        pub wants_custom: Cell<bool>,
        // What the lists offer.
        pub pool_names: RefCell<Vec<String>>,
        pub networks: RefCell<Vec<virtual_commando_xml::NicSource>>,
        pub firmwares: RefCell<Vec<Firmware>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcNewVmDialog {
        const NAME: &'static str = "VcNewVmDialog";
        type Type = super::VcNewVmDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            VcOsTile::ensure_type();
            klass.bind_template();
            klass.bind_template_instance_callbacks();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcNewVmDialog {}
    impl WidgetImpl for VcNewVmDialog {}
    impl AdwDialogImpl for VcNewVmDialog {}
}

glib::wrapper! {
    pub struct VcNewVmDialog(ObjectSubclass<imp::VcNewVmDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
            gtk::ShortcutManager;
}

pub fn open(view: &VcMainView, connection: &VcConnection) -> VcNewVmDialog {
    let dialog: VcNewVmDialog = glib::Object::new();
    let imp = dialog.imp();
    let _ = imp.connection.set(connection.clone());
    imp.view.set(Some(view));
    dialog.set_up();
    dialog.present(Some(view));
    steps::spawn(glib::clone!(
        #[weak]
        dialog,
        async move { dialog.load().await }
    ));
    dialog
}

/// What the preferences say about new VMs.
fn defaults() -> Defaults {
    let settings = settings::app();
    let text = |key| settings.string(key);
    Defaults {
        pool: text("new-vm-pool").into(),
        network: match text("new-vm-network").as_str() {
            "bridged" => Preset::Bridged,
            "host-only" => Preset::HostOnly,
            _ => Preset::Nat,
        },
        firmware: match text("new-vm-firmware").as_str() {
            "bios" => FirmwareChoice::Always(Firmware::Bios),
            "uefi" => FirmwareChoice::Always(Firmware::Uefi { secure_boot: false }),
            "secure-boot" => FirmwareChoice::Always(Firmware::Uefi { secure_boot: true }),
            _ => FirmwareChoice::Recommended,
        },
        format: DiskFormat::from(text("new-vm-disk-format").as_str()),
    }
}

/// The text for an image, which is its path if it has one.
fn image_text(source: &DiskSource) -> String {
    match source {
        DiskSource::File(path) | DiskSource::Block(path) => path.clone(),
        source => devices::source_name(source),
    }
}

/// What the user typed or pasted as a path.
fn path_of(text: &str) -> String {
    let text = text.trim();
    if text.starts_with("file://")
        && let Some(path) = gio::File::for_uri(text).path()
    {
        return path.to_string_lossy().into_owned();
    }
    match text.strip_prefix("~/") {
        Some(rest) => glib::home_dir().join(rest).to_string_lossy().into_owned(),
        None => text.into(),
    }
}

/// `None` if it is a file.
async fn file_problem(path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return Some(gettext("The path has to start with “/”"));
    }
    let file = gio::File::for_path(path);
    let info = file
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_TYPE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await;
    match info {
        Ok(info) if info.file_type() == gio::FileType::Directory => {
            Some(gettext("This is a folder, not an image"))
        }
        Ok(_) => None,
        Err(error) if error.matches(gio::IOErrorEnum::PermissionDenied) => {
            Some(gettext("You may not read this file"))
        }
        Err(_) => Some(gettext("There is no such file")),
    }
}

#[gtk::template_callbacks]
impl VcNewVmDialog {
    fn connection(&self) -> &VcConnection {
        self.imp().connection.get().expect("set by open()")
    }

    fn is_local(&self) -> bool {
        self.connection().uri().contains(":///")
    }

    fn place(&self) -> ImagePlace {
        ImagePlace::new(self, self.connection())
    }

    fn spawn<F: Future<Output = ()> + 'static>(&self, work: impl FnOnce(Self) -> F) {
        steps::spawn(work(self.clone()));
    }

    // Loading

    async fn load(&self) {
        let imp = self.imp();
        let systems = osinfo::systems();
        let host = call(self.connection(), |libvirt| libvirt.new_vm_options()).await;
        let host = match host {
            Ok(host) => host,
            Err(error) => {
                let heading = gettext("No New Virtual Machine Possible");
                if let Some(view) = imp.view.upgrade() {
                    errors::show_with_heading(&view, &heading, &error);
                }
                self.force_close();
                return;
            }
        };
        {
            let mut draft = imp.draft.borrow_mut();
            draft.host = host;
            draft.defaults = defaults();
            draft.taken = self.taken_names();
            if self.is_local() {
                draft.planned_pool = draft::default_pool(self.connection().is_user_session());
            }
        }
        self.fill_lists();
        imp.is_ready.set(true);
        self.update();
        let systems = systems.await;
        if systems.is_empty() {
            tracing::warn!("libosinfo knows no operating systems. Is osinfo-db installed?");
        }
        imp.systems.replace(systems);
        self.fill_systems();
        self.update();
    }

    fn taken_names(&self) -> HashSet<String> {
        let names = |vm: &VcVm| vm.with(|vm| [Some(vm.name.clone()), vm.pending_rename.clone()]);
        items::<VcVm>(self.connection().vms())
            .iter()
            .flat_map(names)
            .flatten()
            .collect()
    }

    // The image

    fn source_changed(&self) {
        let imp = self.imp();
        let source = if imp.from_disk.is_active() {
            Source::Disk
        } else {
            Source::Media
        };
        if imp.draft.borrow().source == source {
            return;
        }
        imp.draft.borrow_mut().source = source;
        let text = imp.texts.borrow()[source as usize].clone();
        imp.is_syncing.set(true);
        imp.image_row.set_text(&text);
        imp.is_syncing.set(false);
        let known = imp.draft.borrow().image().cloned();
        self.check_image(known.filter(|image| image_text(&image.source) == text));
    }

    fn image_typed(&self) {
        let imp = self.imp();
        if imp.is_syncing.get() {
            return;
        }
        let check = self.next_check();
        imp.is_checking.set(true);
        self.forget_image();
        glib::timeout_add_local_once(
            TYPING_PAUSE,
            glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move || {
                    if dialog.imp().check.get() == check {
                        let step = Step::new("vm.new-image", N_("Typed the path of an image"));
                        step.run(|| dialog.check_image(None));
                    }
                }
            ),
        );
    }

    fn next_check(&self) -> u32 {
        let check = &self.imp().check;
        check.set(check.get() + 1);
        check.get()
    }

    /// Without what the last one was.
    fn forget_image(&self) {
        let imp = self.imp();
        imp.draft.borrow_mut().set_image(None);
        imp.image_problem_text.take();
        imp.blocked.take();
        imp.users.take();
        self.update();
    }

    fn pick_image(&self, image: Image) {
        let imp = self.imp();
        imp.is_syncing.set(true);
        imp.image_row.set_text(&image_text(&image.source));
        imp.is_syncing.set(false);
        self.check_image(Some(image));
    }

    /// Finds out everything about the image in the entry. `known` is the same
    /// image if its format is certain.
    fn check_image(&self, known: Option<Image>) {
        let imp = self.imp();
        let source = imp.draft.borrow().source;
        let text = imp.image_row.text().to_string();
        imp.texts.borrow_mut()[source as usize].clone_from(&text);
        let check = self.next_check();
        // Keeps what the user chose for it if it is the same one.
        imp.image_problem_text.take();
        imp.blocked.take();
        imp.users.take();
        if text.trim().is_empty() {
            imp.is_checking.set(false);
            self.forget_image();
            return;
        }
        imp.is_checking.set(true);
        self.update();
        self.spawn(|dialog| async move {
            let result = dialog.read_image(known, &path_of(&text), source).await;
            let imp = dialog.imp();
            if imp.check.get() != check {
                return;
            }
            let image = match result {
                Ok(image) => image,
                Err(problem) => {
                    imp.is_checking.set(false);
                    dialog.forget_image();
                    imp.image_problem_text.replace(problem);
                    dialog.update();
                    return;
                }
            };
            imp.draft.borrow_mut().set_image(Some(image.clone()));
            dialog.update();
            if source == Source::Media {
                dialog.detect(&image, check).await;
            }
            if imp.check.get() == check {
                imp.is_checking.set(false);
                dialog.look_for_problems(&image, check).await;
                dialog.update();
            }
        });
    }

    /// An error is what is wrong with it, if the user doesn't know that yet.
    async fn read_image(
        &self,
        known: Option<Image>,
        path: &str,
        source: Source,
    ) -> Result<Image, Option<String>> {
        if let Some(image) = known {
            return Ok(image);
        }
        if self.is_local() {
            if let Some(problem) = file_problem(path).await {
                return Err(Some(problem));
            }
        } else {
            let found = call(self.connection(), |libvirt| libvirt.volume_at(path)).await;
            if !matches!(found, Ok(Some(_))) {
                return Err(Some(gettext("No storage pool of this host has this file")));
            }
        }
        let image = if path.starts_with("/dev/") {
            DiskSource::Block(path.into())
        } else {
            DiskSource::File(path.into())
        };
        let format = match source {
            Source::Media => DiskFormat::Raw,
            Source::Disk => editor::find_format(&self.place(), &image, None, false)
                .await
                .ok_or(None)?,
        };
        Ok(Image {
            source: image,
            format,
        })
    }

    async fn detect(&self, image: &Image, check: u32) {
        let imp = self.imp();
        let (DiskSource::File(path) | DiskSource::Block(path)) = &image.source else {
            return;
        };
        if !self.is_local() || imp.draft.borrow().detected.is_some() {
            return;
        }
        let detected = osinfo::detect(Path::new(path)).await;
        if imp.check.get() != check {
            return;
        }
        match detected {
            Ok(detected) => {
                tracing::info!(
                    os = detected.id,
                    arch = detected.architecture,
                    is_bootable = detected.is_bootable,
                    "looked at the installation medium"
                );
                // They are there by now, as it compared the medium with them.
                let systems = osinfo::systems().await;
                if imp.check.get() != check {
                    return;
                }
                imp.draft
                    .borrow_mut()
                    .set_detected(Some(detected), &systems);
            }
            // The user can still choose the system.
            Err(error) => tracing::warn!(
                "could not look at the installation medium\n{}",
                error.log_text()
            ),
        }
    }

    /// What will not stop the user, but the VM.
    async fn look_for_problems(&self, image: &Image, check: u32) {
        let imp = self.imp();
        let (DiskSource::File(path) | DiskSource::Block(path)) = &image.source else {
            return;
        };
        if imp.draft.borrow().source == Source::Disk {
            imp.users.replace(editor::users(&self.place(), path));
        }
        let blocked = call(self.connection(), |libvirt| {
            libvirt.blocked_folders(Path::new(path))
        });
        let blocked = blocked.await.ok().flatten();
        if imp.check.get() == check {
            imp.blocked.replace(blocked);
        }
    }

    #[template_callback]
    fn browse_clicked(&self) {
        if !self.is_local() {
            self.pools_clicked();
            return;
        }
        let step = Step::new("vm.new-browse", N_("Browse for an image"));
        step.run(|| {
            self.spawn(|dialog| async move {
                let media = dialog.imp().draft.borrow().source == Source::Media;
                if let Some(source) = editor::browse_files(&dialog.place(), media).await {
                    dialog.imp().image_row.set_text(&image_text(&source));
                    dialog.check_image(None);
                }
            });
        });
    }

    #[template_callback]
    fn pools_clicked(&self) {
        let step = Step::new("vm.new-pools", N_("Show the images in the storage pools"));
        step.run(|| {
            let (pools, media, current) = {
                let draft = self.imp().draft.borrow();
                let current = draft.image().map(|image| image.source.clone());
                let media = draft.source == Source::Media;
                (draft.host.pools.clone(), media, current)
            };
            let weak = self.downgrade();
            editor::choose_at(self.place(), pools, media, false, current, move |choice| {
                if let (Some(dialog), Choice::Existing(image)) = (weak.upgrade(), choice) {
                    dialog.pick_image(image);
                }
            });
        });
    }

    #[template_callback]
    fn access_clicked(&self) {
        let Some(blocked) = self.imp().blocked.borrow().clone() else {
            return;
        };
        let step = Step::new("vm.new-access", N_("Let QEMU reach an image"));
        step.run(|| {
            self.imp().access_button.set_sensitive(false);
            self.spawn(|dialog| async move {
                let result = call(dialog.connection(), |libvirt| {
                    libvirt.allow_folders(blocked)
                });
                let result = result.await;
                dialog.imp().access_button.set_sensitive(true);
                match result {
                    Ok(()) => {
                        dialog.imp().blocked.take();
                        dialog.update();
                    }
                    Err(error) => errors::show(&dialog, &error),
                }
            });
        });
    }

    // The pages

    /// Its place in `PAGES`.
    fn page(&self) -> usize {
        let tag = self.imp().pages.visible_page().and_then(|page| page.tag());
        let position = PAGES.iter().position(|page| Some(*page) == tag.as_deref());
        position.unwrap_or_default()
    }

    fn is_last_page(&self) -> bool {
        self.page() == PAGES.len() - 1
    }

    fn go_to(&self, page: &'static str) {
        let imp = self.imp();
        let wanted = PAGES.iter().position(|other| *other == page);
        if wanted < Some(self.page()) {
            imp.pages.pop_to_tag(page);
        } else {
            imp.pages.push_by_tag(page);
        }
    }

    #[template_callback]
    fn back_clicked(&self) {
        if self.page() == 0 {
            self.close();
        } else {
            self.imp().pages.pop();
        }
    }

    #[template_callback]
    fn next_clicked(&self) {
        if !self.is_last_page() {
            self.go_to(PAGES[self.page() + 1]);
            return;
        }
        if self.imp().customize_row.is_active() {
            let step = Step::new("vm.customize", N_("Customize a new virtual machine"));
            step.run(|| self.spawn(|dialog| async move { dialog.customize().await }));
            return;
        }
        Step::new("vm.create", N_("Create a virtual machine")).run(|| {
            self.spawn(|dialog| async move { dialog.finish().await });
        });
    }

    #[template_callback]
    fn change_clicked(&self) {
        self.go_to("os");
    }

    #[template_callback]
    fn edit_os_clicked(&self) {
        self.go_to("os");
    }

    #[template_callback]
    fn edit_resources_clicked(&self) {
        self.go_to("resources");
    }

    // Creating

    fn set_working(&self, is_working: bool) {
        let imp = self.imp();
        imp.is_working.set(is_working);
        self.set_can_close(!is_working);
        self.update();
    }

    async fn finish(&self) {
        self.set_working(true);
        self.log_choices();
        let result = self.create().await;
        self.set_working(false);
        match result {
            Ok(id) => self.show_vm(&id).await,
            Err(error) => {
                errors::show_with_heading(
                    self,
                    &gettext("Could Not Create the Virtual Machine"),
                    &error,
                );
            }
        }
    }

    /// Opens the hardware editor. The wizard stays below it, for when the user
    /// closes it without creating the VM.
    async fn customize(&self) {
        self.set_working(true);
        self.log_choices();
        let result = self.prepare().await;
        self.set_working(false);
        let edit = match result {
            Ok(edit) => edit,
            Err(error) => {
                errors::show_with_heading(
                    self,
                    &gettext("Could Not Prepare the Virtual Machine"),
                    &error,
                );
                return;
            }
        };
        let options = self.imp().draft.borrow().host.clone();
        let weak = self.downgrade();
        editor::customize(self, self.connection(), edit, options, move |edit| {
            let dialog = weak.upgrade();
            Box::pin(async move {
                let dialog = dialog.ok_or_else(VcError::connection_lost)?;
                let id = call(dialog.connection(), |libvirt| libvirt.create_vm(edit)).await?;
                steps::spawn(async move { dialog.show_vm(&id).await });
                Ok(())
            })
        });
    }

    fn log_choices(&self) {
        let draft = self.imp().draft.borrow();
        tracing::info!(
            vm = draft.internal_name(),
            source = ?draft.source,
            os = draft.os().map(|os| os.id.as_str()),
            is_detected = draft.is_detected(),
            vcpus = draft.vcpus(),
            memory = draft.memory(),
            firmware = ?draft.firmware(),
            tpm = draft.tpm(),
            network = draft.network().map(|source| devices::network_name(&source)),
            new_pool = draft.is_pool_planned(),
            starts = self.imp().start_switch.is_active(),
            "new VM"
        );
    }

    async fn create(&self) -> Result<VmId, VcError> {
        let edit = self.prepare().await?;
        call(self.connection(), |libvirt| libvirt.create_vm(edit)).await
    }

    /// Makes the definition. This needs to know what is in the storage pool.
    async fn prepare(&self) -> Result<DomainEdit, VcError> {
        let imp = self.imp();
        self.make_pool().await?;
        // Another program can have made one since the wizard is open.
        let taken = self.taken_names();
        imp.draft.borrow_mut().taken = taken;
        let (pool, disk) = {
            let draft = imp.draft.borrow();
            let pool = (draft.source == Source::Media).then(|| draft.pool().cloned());
            (pool, draft.image().map(|image| image.source.clone()))
        };
        let volume = match pool {
            Some(Some(pool)) => {
                let volumes = call(self.connection(), |libvirt| libvirt.volumes(&pool.name));
                let volumes = volumes.await?;
                imp.draft.borrow().volume(&volumes)
            }
            Some(None) => {
                return Err(no_pool());
            }
            None => None,
        };
        let disk = match &volume {
            Some(volume) => Some(DiskSource::File(volume.path.clone())),
            None => disk,
        };
        let is_on_ssd = match disk {
            Some(disk) => call(self.connection(), |libvirt| libvirt.is_on_ssd(&disk)).await,
            None => Ok(false),
        };
        let edit = imp.draft.borrow().edit(volume, is_on_ssd.unwrap_or(false));
        edit.ok_or_else(|| VcError::internal("something is missing for the definition"))
    }

    /// On a host without a running pool, the disk needs one first.
    async fn make_pool(&self) -> Result<(), VcError> {
        let imp = self.imp();
        let planned = {
            let draft = imp.draft.borrow();
            let planned = draft.is_pool_planned();
            draft.pool().filter(|_| planned).cloned()
        };
        let Some(planned) = planned else {
            return Ok(());
        };
        let connection = self.connection();
        let pools = call(connection, |libvirt| libvirt.storage_pools()).await?;
        let stopped = pools.iter().find(|pool| pool.name == planned.name);
        match stopped {
            Some(pool) => call(connection, |libvirt| libvirt.start_pool(&pool.uuid)).await?,
            None => {
                let make = |libvirt: &virtual_commando_libvirt::LibvirtConnection| {
                    libvirt.create_folder_pool(&planned.name, &planned.path, true)
                };
                call(connection, make).await?;
            }
        }
        let pools = call(connection, |libvirt| libvirt.pools()).await?;
        imp.draft.borrow_mut().host.pools = pools;
        self.fill_lists();
        if imp.draft.borrow().is_pool_planned() {
            return Err(no_pool());
        }
        Ok(())
    }

    /// The network that libvirt brings along is off on some systems, and a VM
    /// does not start without its network. If one cannot start, the VM says so.
    async fn start_networks(&self, vm: &VcVm) {
        let needed: Vec<_> = vm.with(|vm| {
            let nics = definition(vm).into_iter().flat_map(DomainDef::interfaces);
            nics.filter_map(|nic| match nic.source() {
                NicSource::Network(name) => Some(name),
                _ => None,
            })
            .collect()
        });
        if needed.is_empty() {
            return;
        }
        let connection = self.connection();
        let networks = call(connection, |libvirt| libvirt.networks()).await;
        // The call logs why it did not work.
        for network in networks.unwrap_or_default() {
            if !network.active && needed.contains(&network.name) {
                let start = call(connection, |libvirt| libvirt.start_network(&network.uuid));
                if start.await.is_ok() {
                    tracing::info!(name = network.name, "started the network of the new VM");
                }
            }
        }
    }

    /// Closes the wizard, and shows the new VM once the host told about it.
    async fn show_vm(&self, id: &VmId) {
        let connection = self.connection().clone();
        let starts = self.imp().start_switch.is_active();
        let mut vm = connection.vm(id);
        for _ in 0..100 {
            if vm.is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
            vm = connection.vm(id);
        }
        let view = self.imp().view.upgrade();
        self.force_close();
        let (Some(view), Some(vm)) = (view, vm) else {
            tracing::warn!("the new VM did not show up");
            return;
        };
        if starts {
            view.open_vm_at(&vm, "console");
            self.start_networks(&vm).await;
            vm_actions::power(&view, &vm, PowerAction::Start).await;
        } else {
            view.open_vm_at(&vm, "details");
        }
    }
}

fn no_pool() -> VcError {
    VcError::new(
        ErrorKind::NotFound,
        gettext(
            "There is no running storage pool for the new disk. Start or add one on the Storage page.",
        ),
    )
}
