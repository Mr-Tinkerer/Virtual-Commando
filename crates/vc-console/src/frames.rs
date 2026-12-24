// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Turns the memory that SPICE draws into to textures for GTK.
//!
//! A texture must never change, but copying the whole screen for each frame
//! takes too long at 4K. So the buffers of old textures are used again, and
//! only what changed since then is copied.

use std::sync::mpsc::{self, Receiver, Sender};

use gtk::cairo::{RectangleInt, Region};
use gtk::{gdk, glib};

/// How the guest stores its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// Four bytes: blue, green, red and one that means nothing.
    Bgrx,
    /// 5 bits for each colour, as in old versions of Windows.
    Rgb555,
    Rgb565,
}

impl PixelFormat {
    fn bytes(self) -> usize {
        match self {
            Self::Bgrx => 4,
            Self::Rgb555 | Self::Rgb565 => 2,
        }
    }
}

/// The guest's screen in memory.
#[derive(Clone, Copy)]
pub struct Surface<'a> {
    pub format: PixelFormat,
    pub width: usize,
    pub height: usize,
    /// Bytes from one line to the next.
    pub stride: usize,
    pub data: &'a [u8],
}

/// A scaled picture mixes neighbouring pixels, but GTK only draws again what we
/// say has changed. So it also has to know about the pixels around that.
const MIXED: i32 = 8;

/// More are only there when GTK holds on to them.
const SPARE_BUFFERS: usize = 2;

pub struct Frames {
    size: (usize, usize),
    /// What each buffer does not have yet, by its number.
    stale: Vec<(u64, Region)>,
    next: u64,
    /// What changed since the last texture.
    changed: Region,
    last: Option<gdk::Texture>,
    spare: Vec<Buffer>,
    returned: Receiver<Buffer>,
    give_back: Sender<Buffer>,
}

struct Buffer {
    number: u64,
    pixels: Vec<u8>,
}

/// Belongs to a texture, and comes back when that is gone.
struct Lent {
    buffer: Option<Buffer>,
    give_back: Sender<Buffer>,
}

impl AsRef<[u8]> for Lent {
    fn as_ref(&self) -> &[u8] {
        self.buffer.as_ref().map_or(&[], |buffer| &buffer.pixels)
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            // Fails when the console is gone too.
            let _ = self.give_back.send(buffer);
        }
    }
}

impl Default for Frames {
    fn default() -> Self {
        let (give_back, returned) = mpsc::channel();
        Self {
            size: (0, 0),
            stale: Vec::new(),
            next: 0,
            changed: Region::create(),
            last: None,
            spare: Vec::new(),
            returned,
            give_back,
        }
    }
}

impl Frames {
    /// Something was drawn there.
    pub fn invalidate(&mut self, x: i32, y: i32, width: i32, height: i32) {
        let area = RectangleInt::new(x, y, width, height);
        let _ = self.changed.union_rectangle(&area);
    }

    pub fn has_changes(&self) -> bool {
        !self.changed.is_empty()
    }

    /// The screen as it is now.
    pub fn texture(&mut self, surface: &Surface) -> Option<gdk::Texture> {
        let size = (surface.width, surface.height);
        let line = surface.width.checked_mul(surface.format.bytes())?;
        let is_whole = size.0 > 0
            && size.1 > 0
            && surface.stride >= line
            && surface.data.len() >= surface.stride.checked_mul(size.1 - 1)? + line;
        if !is_whole {
            return None;
        }
        let screen = RectangleInt::new(0, 0, size.0 as i32, size.1 as i32);
        if self.size != size {
            self.size = size;
            self.stale.clear();
            self.spare.clear();
            self.last = None;
            self.changed = Region::create_rectangle(&screen);
        }
        let _ = self.changed.intersect_rectangle(&screen);
        if let Some(last) = &self.last
            && self.changed.is_empty()
        {
            return Some(last.clone());
        }

        for (_, stale) in &mut self.stale {
            let _ = stale.union(&self.changed);
        }
        let mut buffer = self.take_buffer(&screen);
        if let Some((_, stale)) = self.stale.iter_mut().find(|(n, _)| *n == buffer.number) {
            for index in 0..stale.num_rectangles() {
                copy(surface, &mut buffer.pixels, &stale.rectangle(index));
            }
            *stale = Region::create();
        }

        let lent = Lent {
            buffer: Some(buffer),
            give_back: self.give_back.clone(),
        };
        let builder = gdk::MemoryTextureBuilder::new()
            .set_bytes(Some(&glib::Bytes::from_owned(lent)))
            .set_format(gdk::MemoryFormat::B8g8r8x8)
            .set_width(size.0 as i32)
            .set_height(size.1 as i32)
            .set_stride(size.0 * 4);
        let builder = match &self.last {
            Some(last) => builder
                .set_update_texture(Some(last))
                .set_update_region(Some(&grown(&self.changed, &screen))),
            None => builder,
        };
        let texture = builder.build();
        self.changed = Region::create();
        self.last = Some(texture.clone());
        Some(texture)
    }

    fn take_buffer(&mut self, screen: &RectangleInt) -> Buffer {
        let length = self.size.0 * self.size.1 * 4;
        // Those from before the screen changed its size are of no use.
        let returned = self.returned.try_iter();
        let stale = &self.stale;
        self.spare.extend(returned.filter(|buffer| {
            buffer.pixels.len() == length && stale.iter().any(|(n, _)| *n == buffer.number)
        }));
        while self.spare.len() > SPARE_BUFFERS {
            let extra = self.spare.remove(0);
            self.stale.retain(|(number, _)| *number != extra.number);
        }
        self.spare.pop().unwrap_or_else(|| {
            let number = self.next;
            self.next += 1;
            self.stale.push((number, Region::create_rectangle(screen)));
            Buffer {
                number,
                pixels: vec![0; length],
            }
        })
    }
}

/// With `MIXED` more pixels on each side, as long as they are on the `screen`.
fn grown(region: &Region, screen: &RectangleInt) -> Region {
    let grown = Region::create();
    for index in 0..region.num_rectangles() {
        let area = region.rectangle(index);
        let _ = grown.union_rectangle(&RectangleInt::new(
            area.x() - MIXED,
            area.y() - MIXED,
            area.width() + 2 * MIXED,
            area.height() + 2 * MIXED,
        ));
    }
    let _ = grown.intersect_rectangle(screen);
    grown
}

/// `to` has the size of the surface, in `Bgrx` and without gaps.
fn copy(surface: &Surface, to: &mut [u8], area: &RectangleInt) {
    let (x, y) = (area.x() as usize, area.y() as usize);
    let (width, height) = (area.width() as usize, area.height() as usize);
    let size = surface.format.bytes();
    for line in y..y + height {
        let from = line * surface.stride + x * size;
        let from = &surface.data[from..from + width * size];
        let start = (line * surface.width + x) * 4;
        let to = &mut to[start..start + width * 4];
        match surface.format {
            PixelFormat::Bgrx => to.copy_from_slice(from),
            PixelFormat::Rgb555 | PixelFormat::Rgb565 => {
                let green = if surface.format == PixelFormat::Rgb555 {
                    5
                } else {
                    6
                };
                for (from, to) in from.chunks_exact(2).zip(to.chunks_exact_mut(4)) {
                    let pixel = u16::from_le_bytes([from[0], from[1]]);
                    to[0] = widen(pixel, 5);
                    to[1] = widen(pixel >> 5, green);
                    to[2] = widen(pixel >> (5 + green), 5);
                }
            }
        }
    }
}

/// The lowest `bits` of a pixel as a whole byte, so that white stays white.
fn widen(value: u16, bits: u32) -> u8 {
    let max = (1u32 << bits) - 1;
    ((u32::from(value) & max) * 255 / max) as u8
}

#[cfg(test)]
mod tests {
    use gtk::prelude::*;

    use super::*;

    fn surface(data: &[u8], width: usize, height: usize) -> Surface<'_> {
        Surface {
            format: PixelFormat::Bgrx,
            width,
            height,
            stride: data.len() / height,
            data,
        }
    }

    /// Without the fourth byte of each pixel.
    fn colours(texture: &gdk::Texture) -> Vec<[u8; 3]> {
        let mut downloader = gdk::TextureDownloader::new(texture);
        downloader.set_format(gdk::MemoryFormat::B8g8r8x8);
        let (bytes, stride) = downloader.download_bytes();
        let line = texture.width() as usize * 4;
        bytes
            .chunks(stride)
            .flat_map(|row| row[..line].chunks(4).map(|p| [p[0], p[1], p[2]]))
            .collect()
    }

    #[test]
    fn only_new_parts_are_copied() {
        let mut frames = Frames::default();
        // 4 bytes of padding at the end of each line.
        let mut data = vec![1u8; 3 * 4 * 2 + 8];
        let first = frames.texture(&surface(&data, 3, 2)).unwrap();
        assert_eq!(colours(&first), [[1; 3]; 6]);
        assert!(!frames.has_changes());
        // Nothing new, so it is the same one.
        assert_eq!(frames.texture(&surface(&data, 3, 2)).unwrap(), first);

        data.fill(2);
        frames.invalidate(1, 1, 1, 1);
        let second = frames.texture(&surface(&data, 3, 2)).unwrap();
        // The new buffer has nothing yet, so it gets all of it.
        assert_eq!(colours(&second), [[2; 3]; 6]);
        assert_eq!(colours(&first), [[1; 3]; 6]);

        // The first buffer comes back, and misses what changed since then.
        drop(first);
        data.fill(3);
        frames.invalidate(0, 0, 1, 1);
        let third = frames.texture(&surface(&data, 3, 2)).unwrap();
        let (new, old) = ([3; 3], [1; 3]);
        assert_eq!(colours(&third), [new, old, old, old, new, old]);
        assert_eq!(frames.stale.len(), 2);
    }

    #[test]
    fn another_size_starts_over() {
        let mut frames = Frames::default();
        let small = [1u8; 4];
        let old = frames.texture(&surface(&small, 1, 1)).unwrap();
        let large = [2u8; 16];
        let new = frames.texture(&surface(&large, 2, 2)).unwrap();
        assert_eq!((new.width(), new.height()), (2, 2));
        drop(old);
        // Outside of the screen.
        frames.invalidate(-5, 1, 100, 100);
        let new = frames.texture(&surface(&large, 2, 2)).unwrap();
        assert_eq!(colours(&new), [[2; 3]; 4]);
    }

    #[test]
    fn pixels_next_to_a_change_are_drawn_again() {
        let screen = RectangleInt::new(0, 0, 100, 50);
        let changed = Region::create_rectangle(&RectangleInt::new(20, 2, 10, 10));
        let _ = changed.union_rectangle(&RectangleInt::new(90, 40, 10, 10));
        let grown = grown(&changed, &screen);
        assert_eq!(grown.num_rectangles(), 2);
        assert_eq!(grown.rectangle(0), RectangleInt::new(12, 0, 26, 20));
        assert_eq!(grown.rectangle(1), RectangleInt::new(82, 32, 18, 18));
    }

    #[test]
    fn a_broken_surface_is_refused() {
        let mut frames = Frames::default();
        let data = [0u8; 16];
        for (width, height, stride) in [(0, 0, 0), (2, 2, 4), (2, 3, 8), (usize::MAX, 2, 8)] {
            let surface = Surface {
                format: PixelFormat::Bgrx,
                width,
                height,
                stride,
                data: &data,
            };
            assert!(frames.texture(&surface).is_none());
        }
    }

    #[test]
    fn old_pixel_formats_are_converted() {
        let convert = |format, pixel: u16| {
            let data = pixel.to_le_bytes();
            let mut to = [0; 4];
            let surface = Surface {
                format,
                width: 1,
                height: 1,
                stride: 2,
                data: &data,
            };
            copy(&surface, &mut to, &RectangleInt::new(0, 0, 1, 1));
            to[..3].to_vec()
        };
        assert_eq!(convert(PixelFormat::Rgb555, 0x7fff), [255; 3]);
        assert_eq!(convert(PixelFormat::Rgb555, 0x7c00), [0, 0, 255]);
        assert_eq!(convert(PixelFormat::Rgb565, 0xffff), [255; 3]);
        assert_eq!(convert(PixelFormat::Rgb565, 0x07e0), [0, 255, 0]);
        assert_eq!(convert(PixelFormat::Rgb565, 0x001f), [255, 0, 0]);
    }
}
