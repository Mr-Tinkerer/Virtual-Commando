// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The libvirt provider (doc 04, section 4).
//!
//! `virt::Connect` must never be part of the public API, so that the app
//! cannot make a blocking libvirt call. Empty until milestone M2.
