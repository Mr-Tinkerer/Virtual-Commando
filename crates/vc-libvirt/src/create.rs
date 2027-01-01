// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Makes new VMs, together with their disks. The definition comes from
//! `NewVm` of `vc-xml`.

use gettextrs::gettext;
use virt::connect::Connect;
use virtual_commando_core::{BoxFuture, ErrorKind, VcError, VmId};
use virtual_commando_xml::{DomainCapabilities, DomainDef, Element, random_uuid};

use crate::apply::{self, DomainEdit};
use crate::call::Call;
use crate::connection::LibvirtConnection;
use crate::domain::lookup;
use crate::error::from_virt;
use crate::options::{self, HostOptions};
use crate::private_names;

impl LibvirtConnection {
    /// What there is to choose from for a new VM. Its capabilities are those
    /// of the fastest kind of VM that the host can run.
    pub fn new_vm_options(&self) -> BoxFuture<'static, Result<HostOptions, VcError>> {
        self.call(Call::read("read choices for a new VM"), |connect| {
            let capabilities = capabilities(connect)?;
            Ok(options::with_capabilities(connect, Some(capabilities)))
        })
    }

    /// Creates the disks of a new VM and stores its definition. An error means
    /// that nothing of it is left.
    pub fn create_vm(&self, mut edit: DomainEdit) -> BoxFuture<'static, Result<VmId, VcError>> {
        let uuid = edit.definition.uuid().map(str::to_owned);
        let uuid = uuid.unwrap_or_else(random_uuid);
        edit.definition.set_uuid(Some(&uuid));
        let id = VmId::new(uuid);
        self.change("create VM", &id, move |connect, id| {
            let names = private_names::private_names(&edit.definition);
            private_names::log(edit.definition.name().unwrap_or_default(), &names);
            create(connect, id, &edit)?;
            Ok(id.clone())
        })
    }
}

/// For Q35 on PCs, and for what libvirt picks on other computers. KVM if it is
/// there.
fn capabilities(connect: &Connect) -> Result<DomainCapabilities, VcError> {
    let host = connect.capabilities().map_err(|error| from_virt(&error))?;
    let host = Element::parse(&host).map_err(|error| VcError::internal(error.to_string()))?;
    let arch = host.get("host/cpu/arch");
    let machine = match arch {
        Some("x86_64" | "i686") => Some("q35"),
        Some("aarch64" | "riscv64") => Some("virt"),
        _ => None,
    };
    let read = |kind| connect.domain_capabilities(None, arch, machine, kind, 0);
    let xml = read(Some("kvm"))
        .or_else(|error| {
            tracing::info!("New VMs cannot use KVM: {error}");
            read(Some("qemu"))
        })
        // Such as the test driver.
        .or_else(|_| connect.domain_capabilities(None, None, None, None, 0))
        .map_err(|error| from_virt(&error))?;
    DomainCapabilities::parse(&xml).map_err(|error| VcError::internal(error.to_string()))
}

fn create(connect: &Connect, id: &VmId, edit: &DomainEdit) -> Result<(), VcError> {
    check_free(connect, id, &edit.definition)?;
    let volumes = apply::create_volumes(connect, edit)?;
    let defined = apply::define_new(connect, &edit.definition, edit.validate);
    if defined.is_err() {
        apply::delete_volumes(&volumes);
    }
    defined
}

/// libvirt would change a VM that has the same UUID and name.
fn check_free(connect: &Connect, id: &VmId, definition: &DomainDef) -> Result<(), VcError> {
    let name = definition.name().unwrap_or_default();
    let is_taken = lookup(connect, id).is_ok() || connect.lookup_domain_by_name(name).is_ok();
    if is_taken {
        let text = gettext("There is already a virtual machine with the name “{name}”.");
        return Err(VcError::new(
            ErrorKind::Conflict,
            text.replace("{name}", name),
        ));
    }
    Ok(())
}

impl DomainEdit {
    /// For a VM that does not exist yet. Pass it to `create_vm`.
    pub fn for_new_vm(definition: DomainDef) -> Self {
        Self::new(definition)
    }
}
