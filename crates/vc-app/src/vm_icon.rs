// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The icons that users can pick for a VM. The choice is stored in the VM's
//! definition, so an image is stored there too, as a `data:` URL.

use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::os_logos::{self, Logo};

/// Always the letter tile, also when the OS has an icon.
pub const LETTER: &str = "letter";

/// Twice the size of the largest tile, for high-resolution screens.
const IMAGE_SIZE: i32 = 128;
/// The logo of a system. Only its name is stored, so that the definition of a VM
/// never takes the logo along.
const LOGO_START: &str = "os-logo:";
const IMAGE_START: &str = "data:image/png;base64,";
/// More than any image of that size needs.
const IMAGE_LIMIT: usize = 256 << 10;

/// The names that are stored, with what they look like. The names must stay,
/// because VMs keep them.
pub const BUNDLED: &[(&str, &str)] = &[
    ("computer", "computer-symbolic"),
    ("server", "network-server-symbolic"),
    ("network", "network-wired-symbolic"),
    ("terminal", "utilities-terminal-symbolic"),
    ("window", "vc-window-symbolic"),
    ("web", "web-browser-symbolic"),
    ("mail", "mail-unread-symbolic"),
    ("folder", "folder-symbolic"),
    ("disk", "drive-harddisk-symbolic"),
    ("security", "security-high-symbolic"),
    ("games", "input-gaming-symbolic"),
    ("music", "audio-x-generic-symbolic"),
    ("video", "video-x-generic-symbolic"),
    ("tools", "applications-engineering-symbolic"),
    ("science", "applications-science-symbolic"),
    ("star", "starred-symbolic"),
];

pub enum VmIcon {
    Letter,
    /// The name of a symbolic icon.
    Symbolic(&'static str),
    Image(gdk::Texture),
    /// It may not be downloaded here.
    Logo(&'static Logo),
}

/// `None` for something that this version does not know, or that is broken.
pub fn parse(stored: &str) -> Option<VmIcon> {
    if stored == LETTER {
        return Some(VmIcon::Letter);
    }
    if let Some(data) = stored.strip_prefix(IMAGE_START) {
        if data.len() > IMAGE_LIMIT {
            return None;
        }
        let bytes = glib::Bytes::from_owned(glib::base64_decode(data));
        let texture = gdk::Texture::from_bytes(&bytes).ok()?;
        return Some(VmIcon::Image(texture));
    }
    if let Some(name) = stored.strip_prefix(LOGO_START) {
        return os_logos::by_name(name).map(VmIcon::Logo);
    }
    let bundled = BUNDLED.iter().find(|(name, _)| *name == stored);
    bundled.map(|(_, icon)| VmIcon::Symbolic(icon))
}

/// What to store for a logo.
pub fn of_logo(logo: &Logo) -> String {
    format!("{LOGO_START}{}", logo.name)
}

/// Reads an image, and makes it small enough to store.
pub async fn read_image(file: &gio::File) -> Result<String, glib::Error> {
    let stream = file.read_future(glib::Priority::DEFAULT).await?;
    let image = Pixbuf::from_stream_at_scale_future(&stream, IMAGE_SIZE, IMAGE_SIZE, true).await?;
    let png = image.save_to_bufferv("png", &[])?;
    Ok(format!("{IMAGE_START}{}", glib::base64_encode(&png)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_icons_are_read() {
        assert!(matches!(parse("letter"), Some(VmIcon::Letter)));
        assert!(matches!(
            parse("server"),
            Some(VmIcon::Symbolic("network-server-symbolic"))
        ));
        let fedora = os_logos::by_name("fedora-alt").unwrap();
        assert_eq!(of_logo(fedora), "os-logo:fedora-alt");
        assert!(matches!(parse(&of_logo(fedora)), Some(VmIcon::Logo(logo)) if logo == fedora));
        assert!(parse("os-logo:something-newer").is_none());
        assert!(parse("something-newer").is_none());
        assert!(parse("data:image/png;base64,AAAA").is_none());
        assert!(parse("https://example.org/a.png").is_none());
    }
}
