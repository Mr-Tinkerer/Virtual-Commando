// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The icons that users can pick for a VM. The choice is stored in the VM's
//! definition, so an image is stored there too, as a `data:` URL.

use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// Always the letter tile, also when the OS has an icon.
pub const LETTER: &str = "letter";

/// Twice the size of the largest tile, for high-resolution screens.
const IMAGE_SIZE: i32 = 128;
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
    let bundled = BUNDLED.iter().find(|(name, _)| *name == stored);
    bundled.map(|(_, icon)| VmIcon::Symbolic(icon))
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
        assert!(parse("something-newer").is_none());
        assert!(parse("data:image/png;base64,AAAA").is_none());
        assert!(parse("https://example.org/a.png").is_none());
    }
}
