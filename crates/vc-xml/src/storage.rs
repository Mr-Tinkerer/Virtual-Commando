// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::device::DiskFormat;
use crate::fields::document;
use crate::tree::Element;
use crate::value::values;

values! {
    PoolType {
        Directory = "dir",
        FileSystem = "fs",
        NetworkFileSystem = "netfs",
        Lvm = "logical",
        Disk = "disk",
        Iscsi = "iscsi",
        IscsiDirect = "iscsi-direct",
        Scsi = "scsi",
        Multipath = "mpath",
        Rbd = "rbd",
        Gluster = "gluster",
        Zfs = "zfs",
    }

    VolumeType {
        File = "file",
        Block = "block",
        Directory = "dir",
        Network = "network",
    }
}

document! {
    /// The definition of a storage pool.
    PoolDef root "pool";

    name / set_name: str "name";
    uuid / set_uuid: str "uuid";
    kind / set_kind: [PoolType] "@type";
    /// All the space there is. libvirt fills this in, and the next two.
    capacity / set_capacity: (size "bytes") "capacity";
    allocation / set_allocation: (size "bytes") "allocation";
    available / set_available: (size "bytes") "available";
    /// The folder on the host with the volumes in it.
    path / set_path: str "target/path";
    source_name / set_source_name: str "source/name";
    source_host / set_source_host: str "source/host@name";
    source_directory / set_source_directory: str "source/dir@path";
    source_device / set_source_device: str "source/device@path";
    source_format / set_source_format: str "source/format@type";
}

impl PoolDef {
    pub fn new_directory(name: &str, path: &str) -> Self {
        let xml = Element::new("pool")
            .with("@type", "dir")
            .with("name", name)
            .with("target/path", path)
            .to_string();
        Self::parse(xml).expect("the text was escaped")
    }
}

document! {
    /// The definition of a storage volume, such as a disk image.
    VolumeDef root "volume";

    name / set_name: str "name";
    key / set_key: str "key";
    kind / set_kind: [VolumeType] "@type";
    /// The size that a guest sees.
    capacity / set_capacity: (size "bytes") "capacity";
    /// The space it takes up now. In a new volume, what to reserve.
    allocation / set_allocation: (size "bytes") "allocation";
    path / set_path: str "target/path";
    format / set_format: [DiskFormat] "target/format@type";
    /// The image that this one only stores the differences to.
    backing_path / set_backing_path: str "backingStore/path";
    backing_format / set_backing_format: [DiskFormat] "backingStore/format@type";
}

impl VolumeDef {
    /// `capacity` is in bytes. The space is only taken when it is used.
    pub fn new(name: &str, capacity: u64, format: &DiskFormat) -> Self {
        let element = Element::new("volume").with("name", name);
        let mut volume = Self::parse(element.to_string()).expect("the text was escaped");
        volume.set_capacity(capacity);
        volume.set_allocation(0);
        volume.set_format(Some(format.clone()));
        volume
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pools_are_read() {
        let pool = PoolDef::parse(
            "<pool type='dir'><name>default</name><capacity unit='bytes'>1000</capacity>\
             <allocation>10</allocation><source></source>\
             <target><path>/images</path></target></pool>",
        )
        .unwrap();
        assert_eq!(pool.kind(), Some(PoolType::Directory));
        assert_eq!(pool.capacity(), Some(1000));
        assert_eq!(pool.allocation(), Some(10));
        assert_eq!(pool.available(), None);
        assert_eq!(pool.path(), Some("/images"));
    }

    #[test]
    fn new_objects_can_be_read_back() {
        let pool = PoolDef::new_directory("<a>", "/srv/a & b");
        assert_eq!(
            (pool.name(), pool.path()),
            (Some("<a>"), Some("/srv/a & b"))
        );

        let mut volume = VolumeDef::new("a.qcow2", 20 << 30, &DiskFormat::Qcow2);
        volume.set_backing_path(Some("/base.qcow2"));
        volume.set_backing_format(Some(DiskFormat::Qcow2));
        let volume = VolumeDef::parse(volume.xml()).unwrap();
        assert_eq!(volume.capacity(), Some(20 << 30));
        assert_eq!(volume.allocation(), Some(0));
        assert_eq!(volume.format(), Some(DiskFormat::Qcow2));
        assert_eq!(volume.backing_path(), Some("/base.qcow2"));
    }
}
