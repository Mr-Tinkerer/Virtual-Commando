// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The libvirt provider (doc 04, section 4).
//!
//! `virt::Connect` must never be part of the public API, so that the app
//! cannot make a blocking libvirt call.

mod apply;
mod call;
mod command;
mod connection;
mod console;
pub mod crash_report;
mod create;
mod delete;
mod domain;
mod error;
mod event_loop;
mod events;
mod host;
mod image_access;
mod image_format;
mod manage;
mod move_volume;
mod networks;
mod object_error;
mod open;
mod options;
pub mod osinfo;
mod outside;
mod past;
mod private_names;
mod provider;
pub mod qemu_log;
mod raw;
mod rename;
pub mod setup;
mod ssd;
mod start_error;
mod stats;
mod storage;
mod subnet;
mod sync;
mod usage;
mod workers;

pub use apply::{ApplyReport, DomainEdit, NewVolume, Outcome, can_hot_plug};
pub use connection::LibvirtConnection;
pub use domain::DomainState;
pub use error::{FIX_JOIN_GROUP, FIX_SETTINGS, FIX_START_SERVICE};
pub use image_access::BlockedFolders;
pub use networks::{
    Lease, NetworkState, add_subnet, clone_network, is_same_network, is_static, move_subnet,
    new_network,
};
pub use options::{DiskSize, HostAddress, HostOptions, NetworkOption, PoolOption, pulse_socket};
pub use past::keep_past_in;
pub use private_names::is_usual_channel;
pub use provider::{LibvirtProvider, PROVIDER_ID};
pub use storage::{PoolState, VolumeState};
pub use subnet::Subnet;
pub use usage::VolumeRole;
