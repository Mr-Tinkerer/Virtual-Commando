// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds out the format of a disk image from its content.
//!
//! A guest can write anything into a raw image, also the header of another
//! format. So this is only for the moment when the user chooses an image, and
//! never a reason to change the format of a disk by itself.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use virtual_commando_xml::DiskFormat;

/// Raw if it has no signature of another format.
pub fn read(path: &Path) -> io::Result<DiskFormat> {
    // Opening a pipe would wait for its other end.
    if !fs::metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::open(path)?;
    let mut start = Vec::new();
    Read::by_ref(&mut file).take(512).read_to_end(&mut start)?;
    // A VHD with a fixed size has its signature only at the end, in the last
    // 512 bytes, or 511 with old versions of Virtual PC.
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(size.saturating_sub(512)))?;
    let mut end = Vec::new();
    file.take(512).read_to_end(&mut end)?;
    Ok(detect(&start, &end))
}

fn detect(start: &[u8], end: &[u8]) -> DiskFormat {
    const VHD: &[u8] = b"conectix";
    const VMDK_TEXT: &[u8] = b"# disk descriptorfile";
    let is_vmdk_text = start
        .get(..VMDK_TEXT.len())
        .is_some_and(|text| text.eq_ignore_ascii_case(VMDK_TEXT));
    if start.starts_with(b"QFI\xfb\0\0\0\x01") {
        DiskFormat::from("qcow")
    } else if start.starts_with(b"QFI\xfb") {
        DiskFormat::Qcow2
    } else if start.starts_with(b"QED\0") {
        DiskFormat::Qed
    } else if start.starts_with(b"KDMV") || start.starts_with(b"COWD") || is_vmdk_text {
        DiskFormat::Vmdk
    } else if start.get(64..68) == Some(&[0x7f, 0x10, 0xda, 0xbe]) {
        DiskFormat::Vdi
    } else if start.starts_with(b"vhdxfile") {
        DiskFormat::from("vhdx")
    } else if start.starts_with(VHD)
        || end.starts_with(VHD)
        || end.get(1..).is_some_and(|end| end.starts_with(VHD))
    {
        DiskFormat::Vpc
    } else {
        DiskFormat::Raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_tells_the_format() {
        let folder = std::env::temp_dir().join(format!("vc-format-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("image");
        let format = |parts: &[(usize, &[u8])]| {
            let mut content = vec![0; 4096];
            for (place, part) in parts {
                content[*place..place + part.len()].copy_from_slice(part);
            }
            fs::write(&path, content).unwrap();
            read(&path).unwrap().to_string()
        };
        assert_eq!(format(&[]), "raw");
        assert_eq!(format(&[(0, b"QFI\xfb\0\0\0\x03")]), "qcow2");
        assert_eq!(format(&[(0, b"QFI\xfb\0\0\0\x01")]), "qcow");
        assert_eq!(format(&[(0, b"QED\0")]), "qed");
        assert_eq!(format(&[(0, b"KDMV")]), "vmdk");
        assert_eq!(format(&[(0, b"# Disk DescriptorFile\n")]), "vmdk");
        assert_eq!(format(&[(64, b"\x7f\x10\xda\xbe")]), "vdi");
        assert_eq!(format(&[(0, b"vhdxfile")]), "vhdx");
        assert_eq!(format(&[(0, b"conectix")]), "vpc");
        // One with a fixed size.
        assert_eq!(format(&[(4096 - 512, b"conectix")]), "vpc");
        assert_eq!(format(&[(4096 - 511, b"conectix")]), "vpc");
        assert_eq!(format(&[(2048, b"conectix")]), "raw");

        fs::write(&path, "").unwrap();
        assert_eq!(read(&path).unwrap(), DiskFormat::Raw);
        assert!(read(&folder).is_err());
        fs::remove_dir_all(&folder).unwrap();
        assert!(read(&path).is_err());
    }
}
