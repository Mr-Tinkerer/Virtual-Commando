// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::tree::{Element, XmlError, invalid};

/// What libvirt can give a VM on this host, as returned by
/// `virConnectGetDomainCapabilities`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainCapabilities {
    root: Element,
}

impl DomainCapabilities {
    pub fn parse(xml: &str) -> Result<Self, XmlError> {
        let root = Element::parse(xml)?;
        if root.name() != "domainCapabilities" {
            return Err(invalid("expected <domainCapabilities>"));
        }
        Ok(Self { root })
    }

    /// The usable `<graphics type='…'>` values.
    pub fn graphics_types(&self) -> Vec<&str> {
        let Some(graphics) = self.root.find("devices/graphics") else {
            return Vec::new();
        };
        if graphics.attribute("supported") != Some("yes") {
            return Vec::new();
        }
        graphics
            .all("enum")
            .filter(|options| options.attribute("name") == Some("type"))
            .flat_map(|options| options.all("value"))
            .map(Element::text)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_types_need_support() {
        let xml = "<domainCapabilities><devices><graphics supported='yes'>\
                   <enum name='type'><value>vnc</value><value>spice</value></enum>\
                   </graphics></devices></domainCapabilities>";
        let host = DomainCapabilities::parse(xml).unwrap();
        assert_eq!(host.graphics_types(), ["vnc", "spice"]);

        let host = DomainCapabilities::parse(&xml.replace("'yes'", "'no'")).unwrap();
        assert!(host.graphics_types().is_empty());
        let host = DomainCapabilities::parse("<domainCapabilities/>").unwrap();
        assert!(host.graphics_types().is_empty());
    }
}
