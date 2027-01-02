// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The wizard on libvirt's test driver, which keeps everything in memory.

use virtual_commando_core::VmState;
use virtual_commando_libvirt::DomainState;

use super::super::editor::VcHardwareEditor;
use super::super::objects::tests::Host;
use super::*;
use crate::library::ConnectionState;
use crate::ui_tests::{settle, wait_until};

struct Wizard {
    host: Host,
    view: VcMainView,
    dialog: VcNewVmDialog,
    image: std::path::PathBuf,
}

impl Wizard {
    /// `name` is for an image file that exists, but is empty.
    fn new(name: &str) -> Self {
        Self::on(Host::new(), name)
    }

    fn on(host: Host, name: &str) -> Self {
        let view = VcMainView::new(std::rc::Rc::clone(&host.library));
        host.window.set_content(Some(&view));
        host.window.present();
        settle();
        let dialog = open(&view, &host.connection);
        wait_until(|| dialog.imp().is_ready.get());
        let folder = std::env::temp_dir();
        let image = folder.join(format!("vc-{}-{name}", std::process::id()));
        std::fs::write(&image, [0; 4096]).unwrap();
        Self {
            host,
            view,
            dialog,
            image,
        }
    }

    fn pick(&self) {
        let imp = self.dialog.imp();
        imp.image_row.set_text(self.image.to_str().unwrap());
        assert!(!imp.next_button.is_sensitive());
        wait_until(|| !imp.is_checking.get());
        settle();
    }

    fn next(&self) {
        let imp = self.dialog.imp();
        assert!(imp.next_button.is_sensitive());
        imp.next_button.emit_clicked();
        settle();
    }
}

impl Drop for Wizard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.image);
    }
}

#[gtk::test]
fn a_new_vm_goes_through_all_pages() {
    let wizard = Wizard::new("media.iso");
    let (dialog, imp) = (&wizard.dialog, wizard.dialog.imp());
    wait_until(|| !imp.systems.borrow().is_empty());
    assert!(!imp.next_button.is_sensitive());
    assert_eq!(imp.os_row.title(), "Choose the operating system");

    imp.image_row.set_text("/there/is/no.iso");
    wait_until(|| !imp.is_checking.get());
    assert!(imp.problem_row.is_visible());
    assert!(!imp.next_button.is_sensitive());

    wizard.pick();
    assert!(!imp.problem_row.is_visible());
    assert_eq!(imp.os_row.title(), "Operating System Not Recognized");

    let windows = "http://microsoft.com/win/11";
    let row = imp.os_row.imp();
    imp.os_row.open();
    wait_until(|| row.popover.is_mapped());
    assert!(imp.os_row.n_found() > 500);
    let list = row.popover.child().unwrap();
    wait_until(|| list.width() > 0);
    let width = list.width();
    assert!(width > imp.os_row.width() - 40, "{width}");
    row.search.set_text("no such system");
    assert_eq!(imp.os_row.n_found(), 0);
    row.search.set_text("win11");
    row.search.emit_by_name::<()>("activate", &[]);
    wait_until(|| !row.popover.is_mapped());
    assert_eq!(imp.os_row.title(), "Chosen: Windows 11");
    wizard.next();
    assert_eq!(imp.name_row.text(), "Windows 11");

    imp.name_row.set_text("");
    assert!(!imp.next_button.is_sensitive());
    imp.name_row.set_text("web");
    imp.disk_row.set_value(32.0);
    imp.memory_spin.set_text("1,5 GiB");
    imp.memory_spin.update();
    assert_eq!(imp.draft.borrow().memory(), 1536 << 20);
    assert_eq!(imp.memory_spin.text(), "1.5 GiB");
    // The other choices stay when the user goes back.
    imp.back_button.emit_clicked();
    settle();
    assert_eq!(dialog.page(), 0);
    wizard.next();
    wizard.next();
    assert_eq!(dialog.page(), 2);
    assert!(imp.sum_disk.subtitle().unwrap().starts_with("32 GiB qcow2"));

    imp.start_switch.set_active(false);
    wizard.next();
    let connection = &wizard.host.connection;
    wait_until(|| connection.vms().n_items() == 2);
    wait_until(|| wizard.host.window.visible_dialog().is_none());
    let vms = items::<VcVm>(connection.vms());
    let vm = vms.iter().find(|vm| vm.display_name() == "web").cloned();
    // There is another one with this name.
    let vm = vm.into_iter().chain(vms.iter().cloned());
    let mut vms = vm.filter(|vm| vm.with(|vm| vm.name == "web_2"));
    let vm = vms.next().expect("the new VM");
    vm.with(|vm| {
        let state = vm.data.get::<DomainState>().unwrap();
        let domain = state.definition().unwrap();
        assert_eq!(domain.os_id(), Some(windows));
        let disk = domain.disks().next().unwrap().source();
        let file = DiskSource::File("/images/web_2.qcow2".into());
        assert_eq!(disk, Some(file));
    });
    assert_eq!(connection.state(), ConnectionState::Connected);
    assert!(
        wizard
            .view
            .current_tab()
            .is_some_and(|tab| tab.vm().is_some())
    );
}

#[gtk::test]
fn the_hardware_can_be_changed_before_the_vm_exists() {
    let wizard = Wizard::new("custom.iso");
    let imp = wizard.dialog.imp();
    wizard.pick();
    wizard.next();
    imp.name_row.set_text("custom");
    imp.customize_row.set_active(true);
    wizard.next();
    imp.start_switch.set_active(false);
    wizard.next();
    let front = || wizard.host.window.visible_dialog();
    let open_editor = || {
        wait_until(|| front().is_some_and(|it| it.is::<VcHardwareEditor>()));
        front().and_downcast::<VcHardwareEditor>().unwrap()
    };
    let editor = open_editor();
    // Nothing happens to the host before Create.
    let connection = &wizard.host.connection;
    assert_eq!(connection.vms().n_items(), 1);
    // Without changes, it closes at once, and the wizard is still there.
    editor.close();
    wait_until(|| front().is_some_and(|it| it.is::<VcNewVmDialog>()));
    wizard.next();
    let editor = open_editor();
    let create = editor.imp().apply_button.get();
    assert_eq!(create.label().as_deref(), Some("_Create"));
    assert!(create.is_sensitive());
    editor.change(|edit| edit.definition.set_description(Some("For tests")));
    create.emit_clicked();
    wait_until(|| connection.vms().n_items() == 2 && front().is_none());
    let vms = items::<VcVm>(connection.vms());
    let vm = vms.iter().find(|vm| vm.display_name() == "custom").unwrap();
    vm.with(|vm| {
        let state = vm.data.get::<DomainState>().unwrap();
        let domain = state.definition().unwrap();
        assert_eq!(domain.description(), Some("For tests"));
    });
}

#[gtk::test]
fn a_network_that_is_off_starts_with_the_vm() {
    let host = Host::new();
    let connection = host.connection.clone();
    let context = glib::MainContext::default();
    let networks = || {
        let networks = call(&connection, |libvirt| libvirt.networks());
        context.block_on(networks).unwrap()
    };
    let default = networks().into_iter().find(|it| it.name == "default");
    let default = default.unwrap();
    let stop = call(&connection, |libvirt| libvirt.stop_network(&default.uuid));
    context.block_on(stop).unwrap();

    let wizard = Wizard::on(host, "offline.iso");
    let imp = wizard.dialog.imp();
    wizard.pick();
    wizard.next();
    assert_eq!(
        imp.network_row.subtitle().as_deref(),
        Some("It is off. Starting the new VM turns it on.")
    );
    wizard.next();
    wizard.next();
    let vms = || items::<VcVm>(connection.vms());
    let is_running =
        |vm: &VcVm| vm.display_name() == "New VM" && vm.with(|vm| vm.state == VmState::Running);
    wait_until(|| vms().iter().any(is_running));
    assert!(networks().iter().all(|network| network.active));
}
