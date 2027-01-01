// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Measures all running VMs with one call. `virt` 0.5.0 has that call too, but
//! can neither read nor free what it returns.
#![allow(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::ffi::{CStr, c_uint};
use std::ptr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use virt::connect::Connect;
use virt::domain::Domain;
use virt::error::Error;
use virt::sys;
use virtual_commando_core::{MemoryUse, StatsRequest, Usage, VcError, VmId, VmStats};
use virtual_commando_xml::BalloonModel;

use crate::domain::{definition, lookup};
use crate::error::from_virt;

/// How often a guest tells its memory use, in seconds, if its VM does not say.
const MEMORY_PERIOD: i32 = 2;

/// The VMs that were already asked to report their memory use, each with its
/// run.
pub type Asked = Mutex<HashSet<(VmId, c_uint)>>;

/// What libvirt told about one VM: names such as `net.0.rx.bytes`, with their
/// numbers.
type Numbers = BTreeMap<String, u64>;

pub fn read(
    connect: &Connect,
    request: StatsRequest,
    asked: &Asked,
) -> Result<BTreeMap<VmId, VmStats>, VcError> {
    let mut groups = sys::VIR_DOMAIN_STATS_CPU_TOTAL | sys::VIR_DOMAIN_STATS_BALLOON;
    if request.devices {
        groups |= sys::VIR_DOMAIN_STATS_INTERFACE | sys::VIR_DOMAIN_STATS_BLOCK;
    }
    let time = Instant::now();
    let records = records(connect, groups).map_err(|error| from_virt(&error))?;
    if request.guest_memory {
        let mut asked = asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.retain(|(vm, run)| records.iter().any(|(id, now, _)| id == vm && now == run));
        for (id, run, numbers) in &records {
            if numbers.contains_key("balloon.current") && asked.insert((id.clone(), *run)) {
                ask_for_memory(connect, id);
            }
        }
    }
    let stats = records
        .into_iter()
        .map(|(id, _, numbers)| (id, stats(time, &numbers, request.guest_memory)));
    Ok(stats.collect())
}

/// Each with its number while it runs.
fn records(connect: &Connect, groups: c_uint) -> Result<Vec<(VmId, c_uint, Numbers)>, Error> {
    let mut records: *mut sys::virDomainStatsRecordPtr = ptr::null_mut();
    // One that is busy, such as while it is saved, must not hold up the others.
    let flags = sys::VIR_CONNECT_GET_ALL_DOMAINS_STATS_ACTIVE
        | sys::VIR_CONNECT_GET_ALL_DOMAINS_STATS_NOWAIT;
    let read = |records: &mut *mut sys::virDomainStatsRecordPtr, flags| {
        // SAFETY: the connection is open, and `records` lives longer than the
        // call.
        unsafe { sys::virConnectGetAllDomainStats(connect.as_ptr(), groups, records, flags) }
    };
    let mut count = read(&mut records, flags);
    if count < 0 {
        // Not every driver knows how not to wait.
        count = read(&mut records, sys::VIR_CONNECT_GET_ALL_DOMAINS_STATS_ACTIVE);
    }
    if count < 0 {
        return Err(Error::last_error());
    }
    let mut found = Vec::new();
    for index in 0..count as usize {
        // SAFETY: libvirt returned an array with `count` valid pointers, and
        // keeps them valid until we free the array.
        let record = unsafe { &**records.add(index) };
        if let Some((id, run)) = vm_of(record.dom) {
            found.push((id, run, numbers(record)));
        }
    }
    if !records.is_null() {
        // SAFETY: nothing refers to the array or what is in it any more.
        unsafe { sys::virDomainStatsRecordListFree(records) };
    }
    Ok(found)
}

fn vm_of(domain: sys::virDomainPtr) -> Option<(VmId, c_uint)> {
    let mut id = [0; sys::VIR_UUID_STRING_BUFLEN as usize];
    // SAFETY: the record owns the domain, and `id` has the size that libvirt
    // asks for.
    let (result, run) = unsafe {
        (
            sys::virDomainGetUUIDString(domain, id.as_mut_ptr()),
            sys::virDomainGetID(domain),
        )
    };
    if result < 0 {
        return None;
    }
    let bytes = id.map(|c| c as u8);
    let id = CStr::from_bytes_until_nul(&bytes).ok()?.to_str().ok()?;
    Some((VmId::new(id), run))
}

fn numbers(record: &sys::virDomainStatsRecord) -> Numbers {
    let mut numbers = Numbers::new();
    for index in 0..usize::try_from(record.nparams).unwrap_or_default() {
        // SAFETY: a record has an array of `nparams` parameters.
        let param = unsafe { &*record.params.add(index) };
        // SAFETY: the type says which field of the union is valid.
        let value = unsafe {
            match param.type_ as c_uint {
                sys::VIR_TYPED_PARAM_INT => u64::try_from(param.value.i).ok(),
                sys::VIR_TYPED_PARAM_UINT => Some(param.value.ui.into()),
                sys::VIR_TYPED_PARAM_LLONG => u64::try_from(param.value.l).ok(),
                sys::VIR_TYPED_PARAM_ULLONG => Some(param.value.ul),
                _ => None,
            }
        };
        let bytes = param.field.map(|c| c as u8);
        if let (Some(value), Ok(name)) = (value, CStr::from_bytes_until_nul(&bytes)) {
            numbers.insert(name.to_string_lossy().into_owned(), value);
        }
    }
    numbers
}

fn stats(time: Instant, numbers: &Numbers, guest_memory: bool) -> VmStats {
    let get = |name: &str| numbers.get(name).copied();
    // Of all disks or network cards that libvirt can measure.
    let sum = |group: &str, name: &str| {
        let values = numbers.iter().filter_map(|(key, value)| {
            let (index, rest) = key.strip_prefix(group)?.split_once('.')?;
            (rest == name && index.parse::<u32>().is_ok()).then_some(*value)
        });
        values.reduce(u64::saturating_add)
    };
    VmStats {
        cpu_time: get("cpu.time").map(Duration::from_nanos),
        memory: memory(numbers, guest_memory),
        disk_read: sum("block.", "rd.bytes"),
        disk_written: sum("block.", "wr.bytes"),
        received: sum("net.", "rx.bytes"),
        sent: sum("net.", "tx.bytes"),
        ..VmStats::new(time)
    }
}

fn memory(numbers: &Numbers, guest_memory: bool) -> Option<MemoryUse> {
    let get = |name: &str| Some(numbers.get(name)? * 1024).filter(|value| *value > 0);
    let total = get("balloon.current")?;
    let from_guest = || {
        // Without an old driver, the guest also tells what it could free.
        let free = get("balloon.usable").or_else(|| get("balloon.unused"))?;
        Some(get("balloon.available")?.saturating_sub(free))
    };
    let used = from_guest().filter(|_| guest_memory);
    let is_from_guest = used.is_some();
    // QEMU needs some memory for itself.
    let used = used.or_else(|| get("balloon.rss"))?.min(total);
    Some(MemoryUse {
        usage: Usage { used, total },
        is_from_guest,
    })
}

/// Without a period, a guest only reports it once when it starts. This is not
/// stored, so it is over when the VM shuts down.
fn ask_for_memory(connect: &Connect, id: &VmId) {
    let has_period = |domain: &Domain| {
        let definition = definition(domain, 0).ok()?;
        let balloon = definition.balloons().next()?;
        let is_off = balloon
            .model()
            .is_none_or(|model| model == BalloonModel::None);
        Some(is_off || balloon.stats_period().is_some())
    };
    let Ok(domain) = lookup(connect, id) else {
        return;
    };
    if has_period(&domain) != Some(false) {
        return;
    }
    match domain.set_memory_stats_period(MEMORY_PERIOD, sys::VIR_DOMAIN_AFFECT_LIVE) {
        Ok(()) => tracing::debug!(id = id.as_str(), "the guest will report its memory use"),
        Err(error) => tracing::debug!(
            id = id.as_str(),
            "the guest cannot report its memory use: {error}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(numbers: &[(&str, u64)]) -> Numbers {
        numbers.iter().map(|&(name, n)| (name.into(), n)).collect()
    }

    #[test]
    fn disks_and_cards_are_added_up() {
        let numbers = numbers(&[
            ("cpu.time", 3_000_000_000),
            ("block.count", 2),
            ("block.0.rd.bytes", 10),
            ("block.0.wr.bytes", 1),
            ("block.1.rd.bytes", 20),
            ("block.1.allocation", 999),
            ("net.count", 1),
            ("net.0.rx.bytes", 5),
        ]);
        let stats = stats(Instant::now(), &numbers, true);
        assert_eq!(stats.cpu_time, Some(Duration::from_secs(3)));
        assert_eq!((stats.disk_read, stats.disk_written), (Some(30), Some(1)));
        assert_eq!((stats.received, stats.sent), (Some(5), None));
        assert_eq!(stats.memory, None);
    }

    #[test]
    fn the_guest_knows_its_memory_best() {
        let mut values = numbers(&[("balloon.current", 1000), ("balloon.rss", 1200)]);
        let used = |values: &Numbers, guest| {
            let memory = memory(values, guest).unwrap();
            assert_eq!(memory.usage.total, 1000 * 1024);
            (memory.usage.used / 1024, memory.is_from_guest)
        };
        assert_eq!(used(&values, true), (1000, false));
        values.extend(numbers(&[
            ("balloon.available", 900),
            ("balloon.unused", 300),
        ]));
        assert_eq!(used(&values, true), (600, true));
        values.extend(numbers(&[
            ("balloon.usable", 500),
            ("balloon.last-update", 7),
        ]));
        assert_eq!(used(&values, true), (400, true));
        assert_eq!(used(&values, false), (1000, false));
    }
}
