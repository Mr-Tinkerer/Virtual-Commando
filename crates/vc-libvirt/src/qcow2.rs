// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds out how much memory the snapshots in a qcow2 image have. libvirt does
//! not say that, so this reads the table of snapshots in the image.

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::{FileExt, MetadataExt};

use virt::connect::Connect;
use virt::error::Error;
use virt::stream::Stream;

/// More than any real table takes up. libvirt and QEMU allow more snapshots,
/// but those after this just have no size.
const MOST: u64 = 1 << 20;
/// The part of the header that is read.
const HEADER: u64 = 72;
/// An entry of the table without its names and extra data.
const ENTRY: usize = 40;

/// By the name of the snapshot, in bytes. Empty if the image cannot be read.
pub fn memory_sizes(connect: &Connect, path: &str) -> HashMap<String, u64> {
    let read = |offset, length| read(connect, path, offset, length);
    read(0, HEADER)
        .and_then(|header| table_place(&header))
        .and_then(|(count, offset)| Some(parse(&read(offset, MOST)?, count)))
        .unwrap_or_default()
}

/// How much space a file takes up.
pub fn file_size(connect: &Connect, path: &str) -> Option<u64> {
    if is_local(connect)
        && let Ok(metadata) = std::fs::metadata(path)
    {
        return Some(metadata.len());
    }
    let volume = connect.lookup_storage_vol_by_path(path).ok()?;
    Some(volume.info().ok()?.allocation)
}

/// The same without the holes in it, which grows as QEMU writes to it.
pub fn allocated(connect: &Connect, path: &str) -> Option<u64> {
    if is_local(connect)
        && let Ok(metadata) = std::fs::metadata(path)
    {
        return Some(metadata.blocks() * 512);
    }
    let volume = connect.lookup_storage_vol_by_path(path).ok()?;
    Some(volume.info().ok()?.allocation)
}

pub fn is_local(connect: &Connect) -> bool {
    connect.uri().is_ok_and(|uri| uri.contains(":///"))
}

/// Less than `length` at the end of the file.
fn read(connect: &Connect, path: &str, offset: u64, length: u64) -> Option<Vec<u8>> {
    if is_local(connect)
        && let Ok(file) = File::open(path)
    {
        return read_file(&file, offset, length);
    }
    // The images of system VMs can only be read by libvirt.
    let volume = connect.lookup_storage_vol_by_path(path).ok()?;
    let download = || -> Result<Vec<u8>, Error> {
        let stream = Stream::new(connect, 0)?;
        volume.download(&stream, offset, length, 0)?;
        read_stream(stream, length as usize)
    };
    download()
        .inspect_err(|error| tracing::debug!("Cannot read a disk image: {error}"))
        .ok()
}

fn read_file(file: &File, offset: u64, length: u64) -> Option<Vec<u8>> {
    let mut data = vec![0; length as usize];
    let mut filled = 0;
    while filled < data.len() {
        match file.read_at(&mut data[filled..], offset + filled as u64) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(_) => return None,
        }
    }
    data.truncate(filled);
    Some(data)
}

/// Everything that comes through it, but not much more than `most`.
pub fn read_stream(stream: Stream, most: usize) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    // As much as libvirt sends at once.
    let mut part = vec![0; 256 * 1024];
    while data.len() < most {
        match stream.recv(&mut part)? {
            0 => {
                stream.finish()?;
                break;
            }
            // `-2` only comes from streams that do not wait.
            count => data.extend_from_slice(&part[..usize::try_from(count).unwrap_or(0)]),
        }
    }
    Ok(data)
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

/// How many snapshots there are, and where their table is.
fn table_place(header: &[u8]) -> Option<(u32, u64)> {
    let is_qcow2 = header.starts_with(b"QFI\xfb") && u32_at(header, 4)? >= 2;
    let count = u32_at(header, 60)?;
    (is_qcow2 && count > 0).then_some((count, u64_at(header, 64)?))
}

/// Stops at the first entry that makes no sense.
fn parse(table: &[u8], count: u32) -> HashMap<String, u64> {
    let mut sizes = HashMap::new();
    let mut start = 0;
    for _ in 0..count {
        let Some((name, size, length)) = table.get(start..).and_then(entry) else {
            break;
        };
        sizes.insert(name, size);
        start += length;
    }
    sizes
}

/// The name, the size of the memory, and how long the entry is.
fn entry(data: &[u8]) -> Option<(String, u64, usize)> {
    let short = |offset: usize| {
        let bytes = data.get(offset..offset + 2)?;
        Some(usize::from(u16::from_be_bytes(bytes.try_into().ok()?)))
    };
    let (id_length, name_length) = (short(12)?, short(14)?);
    let extra = u32_at(data, 36)? as usize;
    // More than 4 GiB only fits there.
    let size = match extra {
        0..8 => u64::from(u32_at(data, 32)?),
        _ => u64_at(data, ENTRY)?,
    };
    let name = ENTRY.checked_add(extra)?.checked_add(id_length)?;
    let end = name.checked_add(name_length)?;
    let text = String::from_utf8_lossy(data.get(name..end)?).into_owned();
    Some((text, size, end.checked_next_multiple_of(8)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(name: &str, small: u32, extra: &[u8]) -> Vec<u8> {
        let mut entry = vec![0; 12];
        entry.extend(1_u16.to_be_bytes());
        entry.extend((name.len() as u16).to_be_bytes());
        entry.extend([0; 16]);
        entry.extend(small.to_be_bytes());
        entry.extend((extra.len() as u32).to_be_bytes());
        entry.extend(extra);
        entry.extend(b"1");
        entry.extend(name.as_bytes());
        entry.resize(entry.len().next_multiple_of(8), 0);
        entry
    }

    #[test]
    fn sizes_are_read() {
        let mut large = (5_u64 << 30).to_be_bytes().to_vec();
        large.extend([0; 16]);
        let table = [
            written("off", 0, &[]),
            written("old", 1000, &[]),
            written("with ü", 7, &large),
        ]
        .concat();
        let sizes = parse(&table, 3);
        assert_eq!(sizes["off"], 0);
        assert_eq!(sizes["old"], 1000);
        assert_eq!(sizes["with ü"], 5 << 30);
        assert_eq!(parse(&table, 2).len(), 2);
        // A broken or shorter table has fewer.
        assert_eq!(parse(&table, u32::MAX).len(), 3);
        for end in 0..table.len() {
            parse(&table[..end], 3);
        }
        assert!(parse(&[0xff; 200], 3).is_empty());
    }

    #[test]
    fn only_qcow2_has_a_table() {
        let mut header = vec![0; HEADER as usize];
        header[..4].copy_from_slice(b"QFI\xfb");
        header[7] = 3;
        assert_eq!(table_place(&header), None, "without snapshots");
        header[63] = 2;
        header[70] = 1;
        assert_eq!(table_place(&header), Some((2, 256)));
        header[0] = 0;
        assert_eq!(table_place(&header), None);
        assert_eq!(table_place(b"QFI\xfb"), None);
    }
}
