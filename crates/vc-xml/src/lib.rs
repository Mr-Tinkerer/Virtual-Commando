// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The libvirt XML model (doc 04, section 6).
//!
//! The XML tree is what counts. The types here only read and change parts of
//! it, so XML that the app does not understand survives every edit.

mod app_data;
mod character;
mod device;
mod diff;
mod domain;
mod fields;
mod host;
mod network;
mod new_vm;
mod snapshot;
mod storage;
mod tree;
mod value;

pub use app_data::AppData;
pub use character::{CharDevice, CharKind, DEFAULT_DEBUG_IOBASE, FIRMWARE_IOBASE, SerialModel};
pub use device::*;
pub use diff::{
    Change, Conflict, Item, ValueChange, diff, forget_host_choices, go_back, match_devices, merge,
    pending_changes, undo, undo_all,
};
pub use domain::{
    BootClass, CpuModel, DeviceRef, DomainDef, Firmware, SectionError, Topology, USB3_PORTS,
    can_boot, new_nvram_file,
};
pub use fields::Coverage;
pub use host::{DomainCapabilities, HostGraphicsCard, HostUsbDevice};
pub use network::{AddressFamily, DhcpHost, ForwardMode, NetworkAddress, NetworkDef};
pub use new_vm::{NewDisk, NewVm, OsSupport};
pub use snapshot::{SnapshotDef, SnapshotDisk, SnapshotLocation};
pub use storage::{PoolDef, PoolType, VolumeDef, VolumeType};
pub use tree::{Document, Element, XmlError};
pub use value::Value;

/// Everything in libvirt's XML that has typed accessors.
pub const COVERAGE: &[Coverage] = &[
    DomainDef::COVERAGE,
    Disk::COVERAGE,
    Controller::COVERAGE,
    Interface::COVERAGE,
    Video::COVERAGE,
    Sound::COVERAGE,
    Audio::COVERAGE,
    CharDevice::COVERAGE,
    Input::COVERAGE,
    Watchdog::COVERAGE,
    MemoryBalloon::COVERAGE,
    Graphics::COVERAGE,
    HostDevice::COVERAGE,
    Tpm::COVERAGE,
    Rng::COVERAGE,
    Channel::COVERAGE,
    Filesystem::COVERAGE,
    NetworkDef::COVERAGE,
    NetworkAddress::COVERAGE,
    DhcpHost::COVERAGE,
    PoolDef::COVERAGE,
    VolumeDef::COVERAGE,
    SnapshotDef::COVERAGE,
    SnapshotDisk::COVERAGE,
];
