// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Whether QEMU can get to an image in the user's own folders.
//!
//! `qemu:///system` runs QEMU as another user. libvirt lets that one open the
//! image itself, but not the folders around it, and most systems keep others
//! out of the home folder. So an image that was just downloaded would not
//! start.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use gettextrs::gettext;
use virt::connect::Connect;
use virtual_commando_core::{BoxFuture, ErrorDetail, ErrorKind, VcError};
use virtual_commando_xml::Element;

use crate::call::Call;
use crate::command;
use crate::connection::LibvirtConnection;
use crate::raw;

/// Folders that QEMU may not pass through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedFolders {
    pub folders: Vec<PathBuf>,
    /// Whether they belong to the user, who can change that then.
    pub can_allow: bool,
    /// The ID of the user that QEMU runs as.
    user: u32,
}

impl LibvirtConnection {
    /// Looks for folders that keep QEMU away from an image. `None` when there
    /// are none, or nobody can tell.
    pub fn blocked_folders(
        &self,
        image: &Path,
    ) -> BoxFuture<'static, Result<Option<BlockedFolders>, VcError>> {
        let image = image.to_owned();
        self.call(Call::read("check access to an image"), move |connect| {
            let is_system = connect.uri().is_ok_and(|uri| uri == "qemu:///system");
            let qemu = is_system.then(|| qemu_user(connect)).flatten();
            Ok(qemu.and_then(|qemu| blocked(&image, qemu)))
        })
    }

    /// Lets QEMU pass through these folders. It still cannot list what is in
    /// them.
    pub fn allow_folders(
        &self,
        blocked: BlockedFolders,
    ) -> BoxFuture<'static, Result<(), VcError>> {
        self.call(Call::change("allow folders"), move |_| {
            let output = command::output(
                Command::new("setfacl")
                    .arg("--modify")
                    .arg(format!("user:{}:--x", blocked.user))
                    .arg("--")
                    .args(&blocked.folders),
            );
            let (message, code) = match output {
                Ok(output) if output.status.success() => return Ok(()),
                Ok(output) => (
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                    output.status.code().unwrap_or_default().to_string(),
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(VcError::new(
                        ErrorKind::Failed,
                        gettext(
                            "The program “setfacl” is missing. Install the package “acl”, or move the image to a storage pool.",
                        ),
                    ));
                }
                Err(error) => (error.to_string(), String::new()),
            };
            Err(VcError::new(
                ErrorKind::Failed,
                gettext(
                    "The access to this folder could not be changed. Move the image to a storage pool instead.",
                ),
            )
            .with_detail(ErrorDetail {
                message,
                source: "setfacl".into(),
                code,
            }))
        })
    }
}

/// The numbers of the user and the group that QEMU runs as.
fn qemu_user(connect: &Connect) -> Option<(u32, u32)> {
    user_in(&connect.capabilities().ok()?)
}

fn user_in(capabilities: &str) -> Option<(u32, u32)> {
    let root = Element::parse(capabilities).ok()?;
    let host = root.find("host")?;
    let model = host
        .all("secmodel")
        .find(|model| model.get("model") == Some("dac"))?;
    // Such as `+64055:+992`.
    let (user, group) = model.get("baselabel")?.split_once(':')?;
    let number = |text: &str| text.trim_start_matches('+').parse().ok();
    Some((number(user)?, number(group)?))
}

fn blocked(image: &Path, (user, group): (u32, u32)) -> Option<BlockedFolders> {
    if user == 0 {
        return None;
    }
    // Links can lead somewhere else entirely.
    let image = fs::canonicalize(image).ok()?;
    let mut folders = Vec::new();
    let mut can_allow = true;
    for folder in image.ancestors().skip(1) {
        let Ok(metadata) = fs::metadata(folder) else {
            continue;
        };
        let acl = raw::access_list(folder).unwrap_or_default();
        if !can_pass(&metadata, &acl, user, group) {
            can_allow &= metadata.uid() == raw::own_user();
            folders.push(folder.to_owned());
        }
    }
    folders.reverse();
    (!folders.is_empty()).then_some(BlockedFolders {
        folders,
        can_allow,
        user,
    })
}

/// Whether this user can get to what is in a folder. `acl` is the value of
/// `system.posix_acl_access`, and empty when it has only the usual rights.
fn can_pass(metadata: &fs::Metadata, acl: &[u8], user: u32, group: u32) -> bool {
    const USER: u16 = 0x02;
    const GROUP: u16 = 0x08;
    const MASK: u16 = 0x10;
    let mode = metadata.permissions().mode();
    let owner = metadata.uid() == user;
    if owner {
        return mode & 0o100 != 0;
    }
    // A version number, and then the kind, the rights and the ID of each.
    let (entries, _) = acl.get(4..).unwrap_or_default().as_chunks::<8>();
    let entries: Vec<_> = entries
        .iter()
        .map(|&[a, b, c, d, e, f, g, h]| {
            (
                u16::from_le_bytes([a, b]),
                u16::from_le_bytes([c, d]) & 1 != 0,
                u32::from_le_bytes([e, f, g, h]),
            )
        })
        .collect();
    let mask = entries
        .iter()
        .find(|(kind, ..)| *kind == MASK)
        .is_none_or(|(_, allowed, _)| *allowed);
    let entry = |kind, id| {
        let mut entries = entries.iter();
        entries
            .find(|entry| entry.0 == kind && entry.2 == id)
            .map(|(_, allowed, _)| *allowed && mask)
    };
    if let Some(allowed) = entry(USER, user) {
        return allowed;
    }
    let of_group = (metadata.gid() == group).then_some(mode & 0o010 != 0);
    match (entry(GROUP, group), of_group) {
        (None, None) => mode & 0o001 != 0,
        (named, own) => named == Some(true) || own == Some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_of_qemu_is_read() {
        let xml = "<capabilities><host><secmodel><model>none</model></secmodel>\
                   <secmodel><model>dac</model><baselabel type='kvm'>+64055:+992</baselabel>\
                   </secmodel></host></capabilities>";
        assert_eq!(user_in(xml), Some((64055, 992)));
        assert_eq!(user_in("<capabilities><host/></capabilities>"), None);
    }

    #[test]
    fn private_folders_are_found() {
        const STRANGER: (u32, u32) = (64055, 64055);
        let folder = std::env::temp_dir().join(format!("vc-access-{}", std::process::id()));
        let inner = folder.join("home/Downloads");
        fs::create_dir_all(&inner).unwrap();
        let image = inner.join("setup.iso");
        fs::write(&image, "").unwrap();
        let home = folder.join("home");
        let set = |mode| fs::set_permissions(&home, fs::Permissions::from_mode(mode)).unwrap();

        set(0o755);
        assert_eq!(blocked(&image, STRANGER), None);
        set(0o700);
        let found = blocked(&image, STRANGER).unwrap();
        assert_eq!(found.folders, [fs::canonicalize(&home).unwrap()]);
        assert!(found.can_allow);
        // The owner can pass, and root can always.
        assert_eq!(blocked(&image, (raw::own_user(), 1)), None);
        assert_eq!(blocked(&image, (0, 0)), None);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn access_lists_count() {
        let folder = std::env::temp_dir().join(format!("vc-acl-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let metadata = fs::metadata(&folder).unwrap();
        let acl = |entries: &[(u16, u16, u32)]| {
            let mut bytes = 2_u32.to_le_bytes().to_vec();
            for (kind, rights, id) in entries {
                bytes.extend(kind.to_le_bytes());
                bytes.extend(rights.to_le_bytes());
                bytes.extend(id.to_le_bytes());
            }
            bytes
        };
        let can = |entries: &[_]| can_pass(&metadata, &acl(entries), 64055, 992);
        assert!(!can(&[]));
        assert!(can(&[(2, 1, 64055), (16, 1, u32::MAX)]));
        // Someone else, no right to pass, or the mask takes it away.
        assert!(!can(&[(2, 1, 1000)]));
        assert!(!can(&[(2, 6, 64055)]));
        assert!(!can(&[(2, 7, 64055), (16, 4, u32::MAX)]));
        assert!(can(&[(8, 5, 992)]));
        fs::remove_dir_all(&folder).unwrap();
    }
}
