// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Pictures of a VM's screen, without opening its console.

use virt::connect::Connect;
use virt::error::{Error, ErrorNumber};
use virt::stream::Stream;
use virtual_commando_core::{Screenshot, VcError, VmId};
use virtual_commando_xml::DomainDef;

use crate::domain::{definition, lookup};
use crate::error::from_virt;
use crate::qcow2::read_stream;

/// A screen of 8K in full color has less.
const MOST: usize = 200 << 20;

/// `None` if the VM is off or has no screen.
pub fn take(connect: &Connect, id: &VmId) -> Result<Option<Screenshot>, VcError> {
    let virt = |error: Error| from_virt(&error);
    let domain = lookup(connect, id).map_err(virt)?;
    if !domain.is_active().map_err(virt)? || !has_screen(&definition(&domain, 0)?) {
        return Ok(None);
    }
    let picture = || -> Result<Vec<u8>, Error> {
        let stream = Stream::new(connect, 0)?;
        domain.screenshot(&stream, 0, 0)?;
        read_stream(stream, MOST)
    };
    match picture() {
        Ok(data) => parse(data)
            .map(Some)
            .ok_or_else(|| VcError::internal("the screenshot has an unknown format")),
        // It stopped in the meantime, or the driver has no screens.
        Err(error)
            if [
                ErrorNumber::OperationInvalid,
                ErrorNumber::NoDomain,
                ErrorNumber::NoSupport,
            ]
            .iter()
            .any(|number| error.code().is(*number)) =>
        {
            Ok(None)
        }
        Err(error) => Err(virt(error)),
    }
}

/// QEMU takes them from the first graphics card. The one of libvirt's test
/// driver is always the same.
fn has_screen(vm: &DomainDef) -> bool {
    vm.element().attribute("type") == Some("test")
        || vm
            .element()
            .get("devices/video/model@type")
            .is_some_and(|model| model != "none")
}

fn parse(data: Vec<u8>) -> Option<Screenshot> {
    if data.starts_with(b"\x89PNG") {
        return Some(Screenshot::Png(data));
    }
    // What QEMU writes by default.
    let header = data.strip_prefix(b"P6")?;
    let mut rest = header;
    let mut numbers = [0_u32; 3];
    for number in &mut numbers {
        let start = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
        rest = &rest[start..];
        let end = rest.iter().position(u8::is_ascii_whitespace)?;
        *number = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
        rest = &rest[end..];
    }
    let [width, height, most] = numbers;
    let length = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(3)?;
    let pixels = rest.get(1..)?.get(..length)?.to_vec();
    (most == 255 && length > 0).then_some(Screenshot::Rgb {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_read() {
        let png = b"\x89PNG rest".to_vec();
        assert_eq!(parse(png.clone()), Some(Screenshot::Png(png)));
        let pixels = b"\nbcdef".to_vec();
        let ppm = |header: &str| parse([header.as_bytes(), &pixels].concat());
        let expected = Some(Screenshot::Rgb {
            width: 2,
            height: 1,
            pixels: pixels.clone(),
        });
        assert_eq!(ppm("P6\n2 1\n255\n"), expected);
        for broken in [
            "P6\n2 2\n255\n",
            "P6\n2 1\n65535\n",
            "P5\n2 1\n255\n",
            "P6",
            "",
        ] {
            assert_eq!(ppm(broken), None, "{broken:?}");
        }
        assert_eq!(parse(b"P6\n0 0\n255\n".to_vec()), None);
    }
}
