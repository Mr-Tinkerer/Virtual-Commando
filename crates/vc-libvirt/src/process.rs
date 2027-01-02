// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Looks at the QEMU process of a VM on this computer.

use std::fs;

use virtual_commando_core::VmId;

/// `None` if there is none, or if the app may not see it, as in a sandbox.
pub fn find(vm: &VmId) -> Option<u32> {
    let processes = fs::read_dir("/proc").ok()?;
    processes
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .find(|id| {
            let command = fs::read(format!("/proc/{id}/cmdline")).unwrap_or_default();
            is_of(&command, vm)
        })
}

/// libvirt starts QEMU with the ID of the VM.
fn is_of(command: &[u8], vm: &VmId) -> bool {
    let mut parts = command.split(|byte| *byte == 0);
    parts.any(|part| part == b"-uuid") && parts.next() == Some(vm.as_str().as_bytes())
}

/// How much memory it uses, in bytes.
pub fn memory(process: u32) -> Option<u64> {
    parse_memory(&fs::read_to_string(format!("/proc/{process}/status")).ok()?)
}

fn parse_memory(status: &str) -> Option<u64> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_has_the_id() {
        let vm = VmId::new("7e8f");
        assert!(is_of(b"qemu\0-uuid\x007e8f\0-display\0none\0", &vm));
        assert!(!is_of(b"qemu\0-uuid\x007e90\0", &vm));
        assert!(!is_of(b"grep\x007e8f\0", &vm));
        assert!(!is_of(b"", &vm));
    }

    #[test]
    fn the_memory_is_read() {
        let status = "Name:\tqemu\nVmPeak:\t  900 kB\nVmRSS:\t   12 kB\nThreads:\t4\n";
        assert_eq!(parse_memory(status), Some(12 * 1024));
        assert_eq!(parse_memory("Name:\tkthreadd\n"), None);
    }
}
