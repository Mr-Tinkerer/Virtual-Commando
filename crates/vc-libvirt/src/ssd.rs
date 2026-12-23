// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Finds out what kind of drive a file is on.

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

/// `false` when that is not known, such as for network folders and ZFS.
pub fn is_on_ssd(path: &Path) -> bool {
    // A new image does not exist yet, but its folder does.
    let Some(path) = path.ancestors().find_map(|path| path.canonicalize().ok()) else {
        return false;
    };
    let is_block = fs::metadata(&path).is_ok_and(|file| file.file_type().is_block_device());
    let device = if is_block {
        Some(path)
    } else {
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        // Such as /dev/mapper/root, which is a link to /dev/dm-0.
        device_of(&path, &mounts).and_then(|device| device.canonicalize().ok())
    };
    device.is_some_and(|device| is_ssd(&device, Path::new("/sys/class/block")))
}

/// The device of the file system with `path`. The number of the device in the
/// metadata of a file would be simpler, but Btrfs makes that one up.
fn device_of(path: &Path, mounts: &str) -> Option<PathBuf> {
    let mounts = mounts.lines().filter_map(|line| {
        let (mount, file_system) = line.split_once(" - ")?;
        let folder = PathBuf::from(unescape(mount.split(' ').nth(4)?));
        let source = unescape(file_system.split(' ').nth(1)?);
        path.starts_with(&folder).then_some((folder, source))
    });
    // The deepest one, and of several in the same folder, the one on top.
    let (_, source) = mounts.max_by_key(|(folder, _)| folder.components().count())?;
    source.starts_with("/dev/").then(|| source.into())
}

/// The kernel writes a space as `\040`, for example.
fn unescape(text: &str) -> String {
    let mut result = text.to_owned();
    for (code, char) in [
        ("\\040", " "),
        ("\\011", "\t"),
        ("\\012", "\n"),
        ("\\134", "\\"),
    ] {
        result = result.replace(code, char);
    }
    result
}

fn is_ssd(device: &Path, class: &Path) -> bool {
    let Some(name) = device.file_name() else {
        return false;
    };
    // A link into the folder of the drive, if it is a partition.
    let Ok(device) = class.join(name).canonicalize() else {
        return false;
    };
    let read = |folder: &Path| fs::read_to_string(folder.join("queue/rotational")).ok();
    let is_rotating = read(&device).or_else(|| read(device.parent()?));
    is_rotating.is_some_and(|text| text.trim() == "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
22 1 0:20 /@ / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@
23 22 0:21 / /proc rw - proc proc rw
40 22 8:1 / /mnt/big\\040disk rw,relatime shared:9 - ext4 /dev/sda1 rw
41 22 0:50 / /mnt/nas rw - nfs4 nas:/vms rw
42 22 0:51 / /srv rw - ext4 /dev/sdb1 rw
43 42 0:52 / /srv rw - ext4 /dev/sdc1 rw";

    #[test]
    fn the_deepest_mount_counts() {
        let device = |path| device_of(Path::new(path), MOUNTS);
        assert_eq!(device("/var/lib/a"), Some("/dev/nvme0n1p2".into()));
        assert_eq!(device("/mnt/big disk/a"), Some("/dev/sda1".into()));
        assert_eq!(device("/mnt/big"), Some("/dev/nvme0n1p2".into()));
        assert_eq!(device("/mnt/nas/a"), None);
        assert_eq!(device("/srv/a"), Some("/dev/sdc1".into()));
    }

    #[test]
    fn partitions_ask_their_drive() {
        let folder = std::env::temp_dir().join(format!("vc-ssd-{}", std::process::id()));
        let class = folder.join("class");
        fs::create_dir_all(&class).unwrap();
        for (drive, partition, rotates) in [("sda", "sda1", "1\n"), ("nvme0n1", "nvme0n1p2", "0\n")]
        {
            let real = folder.join("devices").join(drive);
            fs::create_dir_all(real.join("queue")).unwrap();
            fs::create_dir_all(real.join(partition)).unwrap();
            fs::write(real.join("queue/rotational"), rotates).unwrap();
            std::os::unix::fs::symlink(&real, class.join(drive)).unwrap();
            std::os::unix::fs::symlink(real.join(partition), class.join(partition)).unwrap();
        }
        let ssd = |name: &str| is_ssd(&Path::new("/dev").join(name), &class);
        assert!(ssd("nvme0n1") && ssd("nvme0n1p2"));
        assert!(!ssd("sda") && !ssd("sda1") && !ssd("missing"));
        fs::remove_dir_all(&folder).unwrap();
    }
}
