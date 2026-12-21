// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The libvirt XML model (doc 04, section 6).
//!
//! It can only read for now. Milestone M3 replaces the tree with one that can
//! be edited, where XML the app does not understand survives every edit.

mod domain;
mod host;
mod tree;

pub use domain::DomainDef;
pub use host::DomainCapabilities;
pub use tree::XmlError;
