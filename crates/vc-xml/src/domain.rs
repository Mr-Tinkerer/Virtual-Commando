// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

use crate::{XmlError, tree::Element};

/// The definition of a VM, as returned by `virDomainGetXMLDesc`.
#[derive(Clone, PartialEq, Eq)]
pub struct DomainDef {
    xml: String,
    root: Element,
}

impl DomainDef {
    pub fn parse(xml: impl Into<String>) -> Result<Self, XmlError> {
        let xml = xml.into();
        let root = Element::parse(&xml, "domain")?;
        Ok(Self { xml, root })
    }

    /// The text it was read from.
    pub fn xml(&self) -> &str {
        &self.xml
    }

    fn text(&self, path: &[&str]) -> Option<&str> {
        let text = self.root.find(path)?.text.trim();
        (!text.is_empty()).then_some(text)
    }

    pub fn name(&self) -> Option<&str> {
        self.text(&["name"])
    }

    pub fn title(&self) -> Option<&str> {
        self.text(&["title"])
    }

    /// The libosinfo ID that virt-manager, GNOME Boxes and this app store.
    pub fn os_id(&self) -> Option<&str> {
        self.root
            .find(&["metadata", "libosinfo", "os"])?
            .attribute("id")
    }

    /// Only the definition of a running VM knows this.
    pub fn agent_connected(&self) -> bool {
        self.root.find(&["devices"]).is_some_and(|devices| {
            devices
                .all("channel")
                .filter_map(|channel| channel.find(&["target"]))
                .any(|target| {
                    target.attribute("name") == Some("org.qemu.guest_agent.0")
                        && target.attribute("state") == Some("connected")
                })
        })
    }

    /// The type of each graphics device, such as `spice`, in libvirt's order.
    pub fn graphics_types(&self) -> Vec<&str> {
        self.root
            .find(&["devices"])
            .map_or_else(Vec::new, |devices| {
                devices
                    .all("graphics")
                    .map(|graphics| graphics.attribute("type").unwrap_or_default())
                    .collect()
            })
    }
}

impl fmt::Debug for DomainDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DomainDef({:?})", self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<domain type='kvm' id='1'>
  <name>fedora</name>
  <title>R&amp;D box</title>
  <metadata>
    <libosinfo:libosinfo xmlns:libosinfo="http://libosinfo.org/xmlns/libvirt/domain/1.0">
      <libosinfo:os id="http://fedoraproject.org/fedora/44"/>
    </libosinfo:libosinfo>
  </metadata>
  <devices>
    <channel type='spicevmc'><target type='virtio' name='com.redhat.spice.0' state='connected'/></channel>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0' state='connected'/></channel>
    <graphics type='dbus' p2p='yes'/>
    <graphics type='spice'><listen type='none'/></graphics>
  </devices>
</domain>"#;

    #[test]
    fn summary_fields_are_read() {
        let domain = DomainDef::parse(XML).unwrap();
        assert_eq!(domain.name(), Some("fedora"));
        assert_eq!(domain.title(), Some("R&D box"));
        assert_eq!(domain.os_id(), Some("http://fedoraproject.org/fedora/44"));
        assert!(domain.agent_connected());
        assert_eq!(domain.graphics_types(), ["dbus", "spice"]);
        assert_eq!(domain.xml(), XML);
    }

    #[test]
    fn everything_but_the_root_is_optional() {
        let domain = DomainDef::parse("<domain><title> </title></domain>").unwrap();
        assert_eq!(
            (domain.name(), domain.title(), domain.os_id()),
            (None, None, None)
        );
        assert!(!domain.agent_connected());
        assert!(domain.graphics_types().is_empty());
        assert!(DomainDef::parse("<network/>").is_err());
    }

    #[test]
    fn a_configured_agent_is_not_a_connected_one() {
        let xml = XML.replace(
            "name='org.qemu.guest_agent.0' state='connected'",
            "name='org.qemu.guest_agent.0' state='disconnected'",
        );
        assert!(!DomainDef::parse(xml).unwrap().agent_connected());
    }
}
