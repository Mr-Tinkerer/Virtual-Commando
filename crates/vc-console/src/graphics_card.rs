// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Reads pictures that a VM drew on a graphics card. GTK can only show them
//! itself if it draws on the same card, and it cannot tell whether that worked.

use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gbm::{BufferObject, BufferObjectFlags, Format, Modifier};
use gtk::{gdk, glib};

use crate::scanout::Buffer;

/// Why a picture could not be read. The drivers give the same number for
/// everything, so the step says more.
#[derive(Debug)]
pub struct ReadError {
    pub step: &'static str,
    pub error: io::Error,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.step, self.error)
    }
}

fn failed(step: &'static str) -> impl Fn(io::Error) -> ReadError {
    move |error| ReadError { step, error }
}

/// The card that a VM draws on.
#[derive(Clone)]
pub struct GraphicsCard {
    node: PathBuf,
    /// Opened for the first picture.
    device: Arc<Mutex<Option<gbm::Device<File>>>>,
}

impl GraphicsCard {
    /// `node` is a render node, such as `/dev/dri/renderD128`.
    pub fn new(node: PathBuf) -> Self {
        Self {
            node,
            device: Arc::default(),
        }
    }

    pub fn node(&self) -> &Path {
        &self.node
    }

    /// Copies a picture into normal memory. This waits for the card, so it must
    /// not run on the main thread.
    pub fn read(&self, buffer: &Buffer) -> Result<gdk::Texture, ReadError> {
        let layout = &buffer.layout;
        let (format, memory_format) = format_of(layout.format)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "unknown format"))
            .map_err(failed("format"))?;
        let mut device = self.device.lock().unwrap_or_else(PoisonError::into_inner);
        let device = match &mut *device {
            Some(device) => device,
            none => {
                let file = File::options()
                    .read(true)
                    .write(true)
                    .open(&self.node)
                    .map_err(failed("open"))?;
                none.insert(gbm::Device::new(file).map_err(failed("device"))?)
            }
        };
        let picture = import(device, buffer, format).map_err(failed("import"))?;
        let (width, height) = (layout.width, layout.height);
        // The driver undoes the order that the card keeps the pixels in.
        let bytes = picture
            .map(0, 0, width, height, |picture| {
                lines(picture.buffer(), picture.stride() as usize, width as usize)
            })
            // The driver does not set `errno`, so what is there is from before.
            .map_err(|_| failed("map")(io::Error::other("the driver gave no reason")))?;
        let stride = width as usize * 4;
        if bytes.len() != stride * height as usize {
            let error = io::Error::new(io::ErrorKind::InvalidData, "too small");
            return Err(failed("size")(error));
        }
        let bytes = glib::Bytes::from_owned(bytes);
        let (width, height) = (width as i32, height as i32);
        Ok(gdk::MemoryTexture::new(width, height, memory_format, &bytes, stride).into())
    }
}

fn import(
    device: &gbm::Device<File>,
    buffer: &Buffer,
    format: Format,
) -> io::Result<BufferObject<()>> {
    let layout = &buffer.layout;
    let usage = BufferObjectFlags::empty();
    if let ([fd], Some(stride)) = (&buffer.fds[..], layout.only_stride()) {
        // The driver has to find out the modifier.
        return device.import_buffer_object_from_dma_buf(
            fd.as_fd(),
            layout.width,
            layout.height,
            stride,
            format,
            usage,
        );
    }
    let plane = |index: usize| layout.planes.get(index).copied().unwrap_or_default();
    device.import_buffer_object_from_dma_buf_with_modifiers(
        buffer.fds.len() as u32,
        std::array::from_fn(|index| buffer.fds.get(index).map(AsFd::as_fd)),
        layout.width,
        layout.height,
        format,
        usage,
        std::array::from_fn(|index| plane(index).stride as i32),
        std::array::from_fn(|index| plane(index).offset as i32),
        Modifier::from(layout.modifier),
    )
}

/// The guest's screen is never transparent, whatever the format says.
fn format_of(fourcc: u32) -> Option<(Format, gdk::MemoryFormat)> {
    let format = Format::try_from(fourcc).ok()?;
    let memory_format = match format {
        Format::Xrgb8888 | Format::Argb8888 => gdk::MemoryFormat::B8g8r8x8,
        Format::Xbgr8888 | Format::Abgr8888 => gdk::MemoryFormat::R8g8b8x8,
        _ => return None,
    };
    Some((format, memory_format))
}

/// The pixels without what the driver put between the lines.
fn lines(bytes: &[u8], stride: usize, width: usize) -> Vec<u8> {
    let line = width * 4;
    if line == 0 || stride < line {
        return Vec::new();
    }
    let mut pixels = Vec::with_capacity(bytes.len() / stride * line);
    for row in bytes.chunks(stride) {
        pixels.extend_from_slice(row.get(..line).unwrap_or_default());
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanout::{Layout, Plane};

    #[test]
    fn lines_lose_their_padding() {
        let bytes = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8, 0, 0];
        assert_eq!(lines(&bytes, 6, 1), [1, 2, 3, 4, 5, 6, 7, 8]);
        // The last line can end early.
        assert_eq!(lines(&bytes[..10], 6, 1), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(lines(&bytes, 3, 1).is_empty());
    }

    #[test]
    fn colors_keep_their_order() {
        let format = |name: &[u8; 4]| format_of(u32::from_le_bytes(*name)).map(|found| found.1);
        assert_eq!(format(b"XR24"), Some(gdk::MemoryFormat::B8g8r8x8));
        assert_eq!(format(b"XB24"), Some(gdk::MemoryFormat::R8g8b8x8));
        assert_eq!(format(b"AB24"), Some(gdk::MemoryFormat::R8g8b8x8));
        assert_eq!(format(b"NV12"), None);
    }

    #[test]
    fn a_missing_card_is_an_error() {
        let buffer = Buffer {
            layout: Layout {
                width: 1,
                height: 1,
                format: u32::from_le_bytes(*b"XR24"),
                modifier: 0,
                planes: vec![Plane {
                    offset: 0,
                    stride: 4,
                }],
            },
            fds: vec![File::open("/dev/null").unwrap().into()],
        };
        let card = GraphicsCard::new("/does/not/exist".into());
        let failed = card.read(&buffer).unwrap_err();
        assert_eq!(failed.step, "open");
        assert_eq!(failed.error.kind(), io::ErrorKind::NotFound);
    }
}
