// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::device::{DiskBus, FilesystemDriver, TpmModel, TpmVersion, UserBackend, VideoModel};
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

    /// The most vCPUs that a VM of this kind can have.
    pub fn max_vcpus(&self) -> Option<u32> {
        self.root.get("vcpu@max")?.parse().ok()
    }

    /// The values that libvirt lists for a setting of a device. Empty when
    /// the host does not have this kind of device.
    fn device_values(&self, device: &str, name: &str) -> Vec<&str> {
        let device = self.root.find("devices").and_then(|all| all.find(device));
        device.map_or_else(Vec::new, |device| values(device, name))
    }

    /// The usable `<graphics type='…'>` values.
    pub fn graphics_types(&self) -> Vec<&str> {
        self.device_values("graphics", "type")
    }

    pub fn disk_buses(&self) -> Vec<DiskBus> {
        typed(self.device_values("disk", "bus"))
    }

    pub fn video_models(&self) -> Vec<VideoModel> {
        typed(self.device_values("video", "modelType"))
    }

    pub fn tpm_models(&self) -> Vec<TpmModel> {
        typed(self.device_values("tpm", "model"))
    }

    /// Such as `emulator`.
    pub fn tpm_backends(&self) -> Vec<&str> {
        self.device_values("tpm", "backendModel")
    }

    pub fn tpm_versions(&self) -> Vec<TpmVersion> {
        typed(self.device_values("tpm", "backendVersion"))
    }

    /// Such as `random`.
    pub fn rng_backends(&self) -> Vec<&str> {
        self.device_values("rng", "backendModel")
    }

    pub fn filesystem_drivers(&self) -> Vec<FilesystemDriver> {
        typed(self.device_values("filesystem", "driverType"))
    }

    /// What can run a user-mode network.
    pub fn user_backends(&self) -> Vec<UserBackend> {
        typed(self.device_values("interface", "backendType"))
    }

    pub fn has_uefi(&self) -> bool {
        let firmware = self.root.find("os").map(|os| values(os, "firmware"));
        firmware.is_some_and(|firmware| firmware.contains(&"efi"))
    }

    pub fn has_secure_boot(&self) -> bool {
        let secure = self.root.find("os/loader").map(|os| values(os, "secure"));
        self.has_uefi() && secure.is_some_and(|secure| secure.contains(&"yes"))
    }

    /// Whether a mode such as `host-passthrough` works.
    pub fn has_cpu_mode(&self, name: &str) -> bool {
        self.cpu_mode(name).is_some()
    }

    fn cpu_mode(&self, name: &str) -> Option<&Element> {
        self.root
            .find("cpu")?
            .all("mode")
            .find(|mode| mode.attribute("name") == Some(name))
            .filter(|mode| mode.attribute("supported") == Some("yes"))
    }

    /// The named processors that this host can run.
    pub fn cpu_models(&self) -> Vec<&str> {
        self.cpu_mode("custom")
            .into_iter()
            .flat_map(|mode| mode.all("model"))
            .filter(|model| model.attribute("usable") != Some("no"))
            .map(Element::text)
            .collect()
    }
}

/// The values in `<enum name='…'>` of something that is supported.
fn values<'a>(element: &'a Element, name: &str) -> Vec<&'a str> {
    if element.attribute("supported") != Some("yes") {
        return Vec::new();
    }
    element
        .all("enum")
        .filter(|options| options.attribute("name") == Some(name))
        .flat_map(|options| options.all("value"))
        .map(Element::text)
        .collect()
}

fn typed<'a, T: From<&'a str>>(values: Vec<&'a str>) -> Vec<T> {
    values.into_iter().map(T::from).collect()
}

/// A USB device that is plugged into the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostUsbDevice {
    pub vendor: u16,
    pub product: u16,
    /// Empty when the host does not know them.
    pub vendor_name: String,
    pub product_name: String,
    pub bus: u32,
    pub device: u32,
}

impl HostUsbDevice {
    /// Reads what `virNodeDeviceGetXMLDesc` returned. `None` when it is
    /// something else, or part of the host's USB controller.
    pub fn parse(xml: &str) -> Result<Option<Self>, XmlError> {
        const LINUX_FOUNDATION: u16 = 0x1d6b;
        let root = Element::parse(xml)?;
        let usb = root
            .all("capability")
            .find(|capability| capability.attribute("type") == Some("usb_device"));
        let device = usb.and_then(|usb| {
            let id = |name| {
                let id = usb.find(name)?.attribute("id")?;
                u16::from_str_radix(id.trim_start_matches("0x"), 16).ok()
            };
            let name = |name| usb.get(name).unwrap_or_default().trim().to_owned();
            Some(Self {
                vendor: id("vendor")?,
                product: id("product")?,
                vendor_name: name("vendor"),
                product_name: name("product"),
                bus: usb.get("bus")?.trim().parse().ok()?,
                device: usb.get("device")?.trim().parse().ok()?,
            })
        });
        Ok(device.filter(|device| device.vendor != LINUX_FOUNDATION))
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

    #[test]
    fn unusable_things_are_left_out() {
        let host = DomainCapabilities::parse(
            "<domainCapabilities><vcpu max='8'/><os supported='yes'>\
             <enum name='firmware'><value>efi</value></enum><loader supported='yes'>\
             <enum name='secure'><value>no</value></enum></loader></os><cpu>\
             <mode name='host-passthrough' supported='no'/><mode name='custom' supported='yes'>\
             <model usable='yes'>Nehalem</model><model usable='no'>EPYC</model></mode></cpu>\
             <devices><tpm supported='yes'><enum name='model'><value>tpm-crb</value></enum></tpm>\
             <disk supported='no'><enum name='bus'><value>ide</value></enum></disk>\
             </devices></domainCapabilities>",
        )
        .unwrap();
        assert_eq!(host.max_vcpus(), Some(8));
        assert!(host.has_uefi() && !host.has_secure_boot());
        assert!(!host.has_cpu_mode("host-passthrough"));
        assert_eq!(host.cpu_models(), ["Nehalem"]);
        assert_eq!(host.tpm_models(), [TpmModel::Crb]);
        assert!(host.disk_buses().is_empty() && host.video_models().is_empty());
    }

    #[test]
    fn usb_devices_are_read() {
        let device = |vendor: &str| {
            HostUsbDevice::parse(&format!(
                "<device><name>usb_1_2</name><capability type='usb_device'>\
                 <bus>1</bus><device>7</device><product id='0xc52b'>Receiver </product>\
                 <vendor id='{vendor}'/></capability></device>"
            ))
            .unwrap()
        };
        let found = device("0x046d").unwrap();
        assert_eq!((found.vendor, found.product), (0x046d, 0xc52b));
        assert_eq!((found.bus, found.device), (1, 7));
        assert_eq!(found.product_name, "Receiver");
        assert_eq!(found.vendor_name, "");
        // The host's own controller.
        assert_eq!(device("0x1d6b"), None);
        assert_eq!(HostUsbDevice::parse("<device/>").unwrap(), None);
    }
}
