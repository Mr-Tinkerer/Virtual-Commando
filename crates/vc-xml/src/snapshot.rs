// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::borrow::Borrow;

use crate::domain::DomainDef;
use crate::fields::{document, element};
use crate::tree::Element;
use crate::value::values;

values! {
    /// Where a snapshot keeps something.
    SnapshotLocation {
        /// Nothing is saved.
        No = "no",
        /// In the disk image itself.
        Internal = "internal",
        /// In a new file.
        External = "external",
        /// Not saved, but allowed to change when the snapshot is restored.
        Manual = "manual",
    }
}

document! {
    /// The definition of a snapshot.
    SnapshotDef root "domainsnapshot" also "disks" "domain";

    name / set_name: str "name";
    description / set_description: str "description";
    /// What the VM did when it was taken, such as `running`.
    state / set_state: str "state";
    /// In seconds since 1970.
    creation_time / set_creation_time: [u64] "creationTime";
    parent / set_parent: str "parent/name";
    memory / set_memory: [SnapshotLocation] "memory@snapshot";
    memory_file / set_memory_file: str "memory@file";
}

impl SnapshotDef {
    /// libvirt picks everything that is not set.
    pub fn new(name: &str) -> Self {
        let element = Element::new("domainsnapshot").with("name", name);
        Self::parse(element.to_string()).expect("the text was escaped")
    }

    pub fn disks(&self) -> impl Iterator<Item = SnapshotDisk<&Element>> {
        let disks = self.element().find("disks");
        disks
            .into_iter()
            .flat_map(Element::elements)
            .filter(|child| child.name() == "disk")
            .map(SnapshotDisk)
    }

    pub fn add_disk(&mut self, disk: SnapshotDisk<Element>) {
        self.element_mut().find_or_add("disks").push(disk.0);
    }

    /// The VM's definition when the snapshot was taken.
    pub fn domain(&self) -> Option<DomainDef> {
        let domain = self.element().find("domain")?;
        DomainDef::parse(domain.to_string()).ok()
    }
}

element! {
    /// What a snapshot does with one disk.
    SnapshotDisk at "domainsnapshot/disks/disk" also "source@file";
    /// The target of the disk in the VM, such as `vda`.
    name / set_name: str "@name";
    location / set_location: [SnapshotLocation] "@snapshot";
}

impl<E: Borrow<Element>> SnapshotDisk<E> {
    /// The new file, for an external snapshot.
    pub fn file(&self) -> Option<&str> {
        self.element().get("source@file")
    }
}

impl SnapshotDisk<Element> {
    pub fn new(name: &str, location: &SnapshotLocation, file: Option<&str>) -> Self {
        let mut element = Element::new("disk")
            .with("@name", name)
            .with("@snapshot", location.as_str());
        element.set("source@file", file);
        Self(element)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_are_read() {
        let snapshot = SnapshotDef::parse(
            "<domainsnapshot><name>before</name><state>running</state>\
             <parent><name>first</name></parent><creationTime>1272917631</creationTime>\
             <memory snapshot='external' file='/a.mem'/>\
             <disks><disk name='vda' snapshot='external'><source file='/a.qcow2'/></disk></disks>\
             <domain type='kvm'><name>vm</name></domain></domainsnapshot>",
        )
        .unwrap();
        assert_eq!(snapshot.parent(), Some("first"));
        assert_eq!(snapshot.creation_time(), Some(1_272_917_631));
        assert_eq!(snapshot.memory(), Some(SnapshotLocation::External));
        let disk = snapshot.disks().next().unwrap();
        assert_eq!((disk.name(), disk.file()), (Some("vda"), Some("/a.qcow2")));
        assert_eq!(snapshot.domain().unwrap().name(), Some("vm"));
    }

    #[test]
    fn new_snapshots_can_be_read_back() {
        let mut snapshot = SnapshotDef::new("one");
        snapshot.set_memory(Some(SnapshotLocation::No));
        snapshot.add_disk(SnapshotDisk::new("vdb", &SnapshotLocation::No, None));
        let snapshot = SnapshotDef::parse(snapshot.xml()).unwrap();
        assert_eq!(snapshot.name(), Some("one"));
        let disk = snapshot.disks().next().unwrap();
        assert_eq!(disk.location(), Some(SnapshotLocation::No));
        assert!(snapshot.domain().is_none());
    }
}
