// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds out since when a VM of this computer runs. libvirt does not tell, but
//! everyone can see the process of QEMU, which has the VM's ID in its
//! arguments.

use std::fs;
use std::path::Path;

use virtual_commando_core::{Time, VmId};

use crate::raw;

pub fn start_of_vm(vm: &VmId) -> Option<Time> {
    let processes = fs::read_dir("/proc").ok()?.flatten();
    let mut folders = processes.map(|entry| entry.path());
    let folder = folders.find(|folder| {
        let arguments = fs::read(folder.join("cmdline")).unwrap_or_default();
        is_of_vm(&arguments, vm.as_str())
    })?;
    start_of(&folder)
}

fn is_of_vm(arguments: &[u8], id: &str) -> bool {
    let mut arguments = arguments.split(|byte| *byte == 0);
    arguments.any(|name| name == b"-uuid") && arguments.next() == Some(id.as_bytes())
}

fn start_of(process: &Path) -> Option<Time> {
    let of_process = fs::read_to_string(process.join("stat")).ok()?;
    let of_system = fs::read_to_string("/proc/stat").ok()?;
    let boot = of_system
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?;
    let boot: i64 = boot.trim().parse().ok()?;
    let start = start_ticks(&of_process)? * 1000 / raw::clock_ticks()?;
    Some(Time(boot * 1000 + start))
}

/// How long after the computer the process started.
fn start_ticks(stat: &str) -> Option<i64> {
    // The name comes second and can have spaces and brackets.
    let (_, rest) = stat.rsplit_once(") ")?;
    rest.split(' ').nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_the_value_of_an_argument() {
        let arguments = |id: &str| format!("qemu\0-name\0a\0-uuid\0{id}\0-nographic\0");
        assert!(is_of_vm(arguments("1-2").as_bytes(), "1-2"));
        assert!(!is_of_vm(arguments("1-23").as_bytes(), "1-2"));
        assert!(!is_of_vm(b"grep\x001-2\0", "1-2"));
        assert!(!is_of_vm(b"", "1-2"));
    }

    #[test]
    fn a_process_has_a_start() {
        let stat = "7 (a b) c) S 1 7 7 0 -1 4 1 0 0 0 1 2 0 0 20 0 1 0 12345 1 1";
        assert_eq!(start_ticks(stat), Some(12345));
        let start = start_of(Path::new("/proc/self")).unwrap();
        let age = Time::now().0 - start.0;
        assert!((-2000..3_600_000).contains(&age), "{age}");
    }
}
