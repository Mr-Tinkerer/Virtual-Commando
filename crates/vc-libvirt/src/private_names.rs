// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The names and paths in the settings of a VM that say something about its
//! owner (planning/07-logging.md, section 6). They are logged once, so that a
//! report can also hide them in messages, where nothing marks them as names.

use std::net::IpAddr;

use virtual_commando_xml::{DomainDef, Element};

/// Attributes and texts that can have a path. The others are not read, because
/// a password can start with "/" too.
const PATH_ATTRIBUTES: &[&str] = &[
    "file",
    "dev",
    "dir",
    "path",
    "name",
    "socket",
    "source",
    "template",
    "evdev",
    "runtimeDir",
];
const PATH_TEXTS: &[&str] = &[
    "loader", "nvram", "kernel", "initrd", "shim", "dtb", "table", "emulator", "database",
];

/// Channels whose names come with libvirt or a guest's tools.
const USUAL_CHANNELS: &[&str] = &[
    "org.qemu.guest_agent.",
    "com.redhat.spice.",
    "org.spice-space.",
    "org.libguestfs.",
];

pub fn is_usual_channel(name: &str) -> bool {
    USUAL_CHANNELS.iter().any(|usual| name.starts_with(usual))
}

/// Logs them, one per line with its kind in front, like the changes of the
/// editor. A report leaves them out.
pub(crate) fn log(vm: &str, names: &[(&'static str, String)]) {
    if !names.is_empty() {
        let names: Vec<_> = names
            .iter()
            .map(|(kind, n)| format!("{kind}:{n}"))
            .collect();
        tracing::debug!(vm, names = names.join("\n"), "VM names");
    }
}

/// Each name with what it is of. Nothing secret is among them, such as the
/// arguments of the kernel.
pub(crate) fn private_names(definition: &DomainDef) -> Vec<(&'static str, String)> {
    let mut names = Names::default();
    names.collect(definition.element());
    names.0
}

#[derive(Default)]
struct Names(Vec<(&'static str, String)>);

impl Names {
    fn add(&mut self, kind: &'static str, name: Option<&str>) {
        // A name with a line break is hidden line by line.
        for name in name.unwrap_or_default().lines().map(str::trim) {
            let is_new = || !self.0.iter().any(|(_, known)| known == name);
            if !name.is_empty() && is_new() {
                self.0.push((kind, name.into()));
            }
        }
    }

    /// Reports find addresses by themselves.
    fn add_host(&mut self, name: Option<&str>) {
        self.add("host", name.filter(|name| name.parse::<IpAddr>().is_err()));
    }

    fn add_path(&mut self, path: Option<&str>) {
        let is_private = |path: &&str| path.starts_with('/') && !path.starts_with("/usr/");
        self.add("path", path.filter(is_private));
    }

    fn collect(&mut self, element: &Element) {
        let name = element.name();
        // Free text, and arguments and variables that can have passwords.
        if name == "metadata" || element.local_name() == "commandline" {
            return;
        }
        for attribute in PATH_ATTRIBUTES {
            self.add_path(element.attribute(attribute));
        }
        if PATH_TEXTS.contains(&name) {
            self.add_path(Some(element.text()));
        }
        match name {
            "sysinfo" => self.collect_sysinfo(element),
            "source" => self.collect_source(element),
            "host" => self.add_host(element.attribute("name")),
            "graphics" => self.add_host(element.attribute("listen")),
            "listen" => self.add_host(element.attribute("address")),
            "audio" => self.add_host(element.attribute("serverName")),
            "auth" => self.add("user", element.attribute("username")),
            "secret" => self.add("value", element.attribute("usage")),
            "iqn" => self.add("iscsi", element.attribute("name")),
            // The device of that name has no text.
            "serial" | "wwn" => self.add("serial", Some(element.text())),
            "target" => {
                self.add("share", element.attribute("dir"));
                let channel = element.attribute("name");
                self.add("channel", channel.filter(|name| !is_usual_channel(name)));
            }
            "profile" => {
                let own = |source: &&str| source.starts_with("local:");
                self.add("profile", element.attribute("source").filter(own));
            }
            _ => {}
        }
        for child in element.elements() {
            self.collect(child);
        }
    }

    fn collect_source(&mut self, source: &Element) {
        self.add_host(source.attribute("host"));
        self.add("net", source.attribute("network"));
        let bridge = source.attribute("bridge");
        self.add("bridge", bridge.filter(|name| !name.starts_with("virbr")));
        self.add("pool", source.attribute("pool"));
        self.add("file", source.attribute("volume"));
        let channel = source.attribute("channel");
        self.add("channel", channel.filter(|name| !is_usual_channel(name)));
        let Some(name) = source.attribute("name") else {
            return;
        };
        match source.attribute("protocol") {
            Some("iscsi") => {
                // The number after it is the LUN.
                let target = name.rsplit_once('/').map_or(name, |(target, _)| target);
                self.add("iscsi", Some(target));
            }
            Some("rbd" | "gluster") => {
                // QEMU gets the parts one by one.
                for part in name.split('/') {
                    self.add("export", Some(part));
                }
            }
            Some(_) => self.add("export", Some(name)),
            None => {}
        }
    }

    fn collect_sysinfo(&mut self, sysinfo: &Element) {
        if sysinfo.attribute("type") == Some("fwcfg") {
            for entry in sysinfo.all("entry") {
                let name = entry.attribute("name");
                self.add("value", name.filter(|name| !name.starts_with("opt/ovmf/")));
            }
            return;
        }
        // The strings of `oemStrings` can be passwords for the guest.
        let blocks = sysinfo
            .elements()
            .filter(|block| block.name() != "oemStrings");
        for entry in blocks.flat_map(|block| block.all("entry")) {
            let kind = match entry.attribute("name") {
                Some("serial") => "serial",
                Some("asset") => "asset",
                Some("sku" | "family" | "location") => "value",
                _ => continue,
            };
            self.add(kind, Some(entry.text()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_and_secrets_are_not() {
        let definition = DomainDef::parse(
            r#"<domain type='kvm' xmlns:qemu='http://libvirt.org/schemas/domain/qemu/1.0'>
  <name>web</name>
  <metadata><a:x xmlns:a='urn:a' path='/secret/metadata'/></metadata>
  <sysinfo type='smbios'>
    <system><entry name='manufacturer'>Maker</entry><entry name='serial'>SYS-42</entry></system>
    <baseBoard><entry name='serial'>BOARD-43</entry><entry name='asset'>ASSET-44</entry></baseBoard>
    <oemStrings><entry>secret oem</entry></oemStrings>
  </sysinfo>
  <sysinfo type='fwcfg'><entry name='opt/me/x'>secret fwcfg</entry></sysinfo>
  <os>
    <type arch='x86_64' machine='q35'>hvm</type>
    <loader readonly='yes' type='pflash'>/home/me/My fw/x_CODE.fd</loader>
    <kernel>/usr/lib/vmlinuz</kernel>
    <cmdline>/secret password=hunter2x</cmdline>
  </os>
  <devices>
    <disk type='network'><auth username='sam'><secret type='iscsi' usage='nas key'/></auth>
      <source protocol='iscsi' name='iqn.2026-01.lan.nas:vm/1'><host name='nas.lan' port='3260'/>
        <initiator><iqn name='iqn.2026-01.lan.me:pc'/></initiator></source>
      <target dev='vda' bus='virtio'/><serial>DISK-45</serial></disk>
    <disk type='network'><source protocol='nbd' name='holiday'><host name='192.168.1.2'/></source>
      <target dev='vdb' bus='virtio'/></disk>
    <filesystem type='mount'><source dir='/data/a b'/><target dir='our tag'/></filesystem>
    <interface type='bridge'><source bridge='virbr0'/></interface>
    <serial type='tcp'><source mode='connect' host='store' service='4567'/><target port='0'/></serial>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>
    <channel type='unix'><target type='virtio' name='org.my-name.agent.0'/></channel>
    <graphics type='vnc' passwd='/secret' listen='desk.lan'/>
  </devices>
  <qemu:commandline><qemu:env name='KEY' value='secret env'/></qemu:commandline>
</domain>"#,
        )
        .unwrap();
        let names = private_names(&definition);
        let names: Vec<_> = names
            .iter()
            .map(|(kind, n)| format!("{kind}:{n}"))
            .collect();
        assert_eq!(
            names,
            [
                "serial:SYS-42",
                "serial:BOARD-43",
                "asset:ASSET-44",
                "value:opt/me/x",
                "path:/home/me/My fw/x_CODE.fd",
                "user:sam",
                "value:nas key",
                "iscsi:iqn.2026-01.lan.nas:vm",
                "host:nas.lan",
                "iscsi:iqn.2026-01.lan.me:pc",
                "serial:DISK-45",
                "export:holiday",
                "path:/data/a b",
                "share:our tag",
                "host:store",
                "channel:org.my-name.agent.0",
                "host:desk.lan",
            ]
        );
    }
}
