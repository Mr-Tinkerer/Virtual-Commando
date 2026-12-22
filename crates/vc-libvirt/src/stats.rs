// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Load counters of the host, which `virt` 0.5.0 has no wrappers for.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_ulonglong};
use std::ptr;

use virt::connect::Connect;
use virt::sys;
use virtual_commando_core::{CpuTime, Usage};

/// `None` on hosts that do not report it, such as libvirt's test driver.
pub fn cpu_time(connect: &Connect) -> Option<CpuTime> {
    let empty = sys::virNodeCPUStats {
        field: [0; 80],
        value: 0,
    };
    let stats = read(empty, |stats, count| {
        // SAFETY: the connection is open, and `stats` is null or has room for
        // `count` items.
        unsafe {
            sys::virNodeGetCPUStats(
                connect.as_ptr(),
                sys::VIR_NODE_CPU_STATS_ALL_CPUS,
                stats,
                count,
                0,
            )
        }
    })?;
    cpu_time_from(&named(stats.iter().map(|stat| (&stat.field, stat.value))))
}

pub fn memory(connect: &Connect) -> Option<Usage> {
    let empty = sys::virNodeMemoryStats {
        field: [0; 80],
        value: 0,
    };
    let stats = read(empty, |stats, count| {
        // SAFETY: as above.
        unsafe {
            sys::virNodeGetMemoryStats(
                connect.as_ptr(),
                sys::VIR_NODE_MEMORY_STATS_ALL_CELLS,
                stats,
                count,
                0,
            )
        }
    })?;
    memory_from(&named(stats.iter().map(|stat| (&stat.field, stat.value))))
}

/// libvirt wants to be asked for the number of items first.
fn read<T: Copy>(empty: T, get: impl Fn(*mut T, *mut c_int) -> c_int) -> Option<Vec<T>> {
    let mut count = 0;
    if get(ptr::null_mut(), &mut count) < 0 {
        return None;
    }
    let mut stats = vec![empty; usize::try_from(count).ok()?];
    if stats.is_empty() || get(stats.as_mut_ptr(), &mut count) < 0 {
        return None;
    }
    stats.truncate(usize::try_from(count).ok()?);
    Some(stats)
}

fn named<'a>(stats: impl Iterator<Item = (&'a [c_char; 80], c_ulonglong)>) -> Vec<(String, u64)> {
    stats
        .filter_map(|(field, value)| {
            let bytes = field.map(|c| c as u8);
            let name = CStr::from_bytes_until_nul(&bytes).ok()?;
            Some((name.to_string_lossy().into_owned(), value))
        })
        .collect()
}

fn get(stats: &[(String, u64)], name: &str) -> Option<u64> {
    let (_, value) = stats.iter().find(|(field, _)| field == name)?;
    Some(*value)
}

fn cpu_time_from(stats: &[(String, u64)]) -> Option<CpuTime> {
    let busy = get(stats, "user")? + get(stats, "kernel")? + get(stats, "intr").unwrap_or(0);
    // Time spent in guests is already part of "user".
    let idle = get(stats, "idle")? + get(stats, "iowait").unwrap_or(0);
    Some(CpuTime {
        busy,
        total: busy + idle,
    })
}

fn memory_from(stats: &[(String, u64)]) -> Option<Usage> {
    let total = get(stats, "total")?;
    // Older versions of libvirt do not have "available".
    let available = get(stats, "available").or_else(|| {
        Some(
            get(stats, "free")?
                + get(stats, "buffers").unwrap_or(0)
                + get(stats, "cached").unwrap_or(0),
        )
    })?;
    Some(Usage {
        used: total.saturating_sub(available) * 1024,
        total: total * 1024,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(stats: &[(&str, u64)]) -> Vec<(String, u64)> {
        stats.iter().map(|&(name, n)| (name.into(), n)).collect()
    }

    #[test]
    fn guests_are_not_counted_twice() {
        let stats = stats(&[
            ("kernel", 10),
            ("user", 30),
            ("idle", 50),
            ("iowait", 5),
            ("intr", 5),
            ("guest", 20),
        ]);
        assert_eq!(
            cpu_time_from(&stats),
            Some(CpuTime {
                busy: 45,
                total: 100
            })
        );
        assert_eq!(cpu_time_from(&[]), None);
    }

    #[test]
    fn caches_do_not_count_as_used() {
        let mut values = stats(&[("total", 100), ("free", 10), ("buffers", 5), ("cached", 25)]);
        let used = |values: &[_]| memory_from(values).unwrap().used / 1024;
        assert_eq!(used(&values), 60);
        values.push(("available".into(), 50));
        assert_eq!(used(&values), 50);
    }
}
