// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The pictures that a guest draws with OpenGL. They stay in the memory of the
//! graphics card, and SPICE only says where they are and how they are laid out.

use std::ffi::c_void;
use std::fmt;
use std::io;
use std::mem;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, OnceLock};

use gtk::prelude::*;
use gtk::{gdk, glib};
use spice_client_glib as spice;
use spice_client_glib::ffi::{SpiceDisplayChannel, SpiceGlScanout2};

/// Nobody said which modifier it is, so the driver has to find out.
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plane {
    pub offset: u32,
    /// How many bytes a line has.
    pub stride: u32,
}

/// Everything about a picture but the pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    /// As in `drm_fourcc.h`.
    pub format: u32,
    /// The order of the pixels, as in `drm_fourcc.h`.
    pub modifier: u64,
    pub planes: Vec<Plane>,
}

impl Layout {
    /// The stride, if there is nothing else to say about how it is laid out.
    pub fn only_stride(&self) -> Option<u32> {
        match self.planes[..] {
            [Plane { offset: 0, stride }] if self.modifier == DRM_FORMAT_MOD_INVALID => {
                Some(stride)
            }
            _ => None,
        }
    }

    /// Such as `XB24`.
    pub fn format_name(&self) -> String {
        String::from_utf8_lossy(&self.format.to_le_bytes()).into_owned()
    }

    pub fn modifier_name(&self) -> String {
        match self.modifier {
            DRM_FORMAT_MOD_INVALID => "unknown".into(),
            0 => "linear".into(),
            modifier => format!("{modifier:#018x}"),
        }
    }
}

/// For the details of an error.
impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (format, modifier) = (self.format_name(), self.modifier_name());
        write!(f, "{}×{}, {format}, {modifier}", self.width, self.height)?;
        for Plane { offset, stride } in &self.planes {
            write!(f, ", plane at {offset} with stride {stride}")?;
        }
        Ok(())
    }
}

/// A picture in the memory of a graphics card.
#[derive(Debug)]
pub struct Buffer {
    pub layout: Layout,
    /// One for each plane. They stay valid when the guest draws its next
    /// picture elsewhere.
    pub fds: Vec<OwnedFd>,
}

/// What the guest shows now, and whether its first line is at the bottom.
/// `None` if it does not draw on a graphics card.
pub fn of(display: &spice::DisplayChannel) -> Option<io::Result<(Buffer, bool)>> {
    if let Some(get) = get_gl_scanout2() {
        // SAFETY: the function gets a channel, as it wants. What it returns
        // belongs to the channel and stays until the next message of the
        // server, which this thread handles later.
        #[allow(unsafe_code)]
        let scanout = unsafe { get(display.as_ptr()).as_ref() }?;
        return Some(copy(scanout));
    }
    // `scanout` keeps its descriptor open until the end.
    let scanout = display.gl_scanout()?;
    Some(copy(&SpiceGlScanout2 {
        fd: [scanout.fd(), -1, -1, -1],
        width: scanout.width(),
        height: scanout.height(),
        offset: [0; 4],
        stride: [scanout.stride(), 0, 0, 0],
        num_planes: 1,
        format: scanout.format(),
        y0top: scanout.y0_top().into(),
        modifier: DRM_FORMAT_MOD_INVALID,
    }))
}

type GetGlScanout2 =
    unsafe extern "C" fn(channel: *mut SpiceDisplayChannel) -> *const SpiceGlScanout2;

/// spice-gtk has it since 0.43. The app also has to start with 0.42, so it must
/// not be linked.
fn get_gl_scanout2() -> Option<GetGlScanout2> {
    static FUNCTION: OnceLock<Option<GetGlScanout2>> = OnceLock::new();
    *FUNCTION.get_or_init(|| {
        let name = c"spice_display_channel_get_gl_scanout2";
        // SAFETY: the function of that name has this type, and null is `None`.
        // spice-gtk is linked, so it is never unloaded.
        #[allow(unsafe_code)]
        unsafe {
            let function = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
            mem::transmute::<*mut c_void, Option<GetGlScanout2>>(function)
        }
    })
}

fn copy(scanout: &SpiceGlScanout2) -> io::Result<(Buffer, bool)> {
    let count = scanout.num_planes as usize;
    if !(1..=scanout.fd.len()).contains(&count) {
        return Err(io::Error::other(format!("{count} planes")));
    }
    let fds = scanout.fd[..count].iter().map(|fd| {
        // spice-gtk's own widget does the same.
        let fd = if *fd < 0 { scanout.fd[0] } else { *fd };
        if fd < 0 {
            return Err(io::Error::other("no buffer"));
        }
        // SAFETY: spice-gtk keeps the descriptors open while `scanout` is
        // borrowed.
        #[allow(unsafe_code)]
        unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()
    });
    let buffer = Buffer {
        fds: fds.collect::<io::Result<_>>()?,
        layout: Layout {
            width: scanout.width,
            height: scanout.height,
            format: scanout.format,
            modifier: scanout.modifier,
            planes: std::iter::zip(scanout.offset, scanout.stride)
                .take(count)
                .map(|(offset, stride)| Plane { offset, stride })
                .collect(),
        },
    };
    Ok((buffer, scanout.y0top == glib::ffi::GFALSE))
}

/// A picture that GTK reads itself. See `is_readable`.
pub fn texture(display: &gdk::Display, buffer: &Arc<Buffer>) -> Result<gdk::Texture, String> {
    let layout = &buffer.layout;
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(display)
        .set_width(layout.width)
        .set_height(layout.height)
        .set_fourcc(layout.format)
        .set_modifier(layout.modifier)
        .set_premultiplied(true)
        .set_n_planes(layout.planes.len() as u32);
    for (index, (plane, fd)) in (0..).zip(layout.planes.iter().zip(&buffer.fds)) {
        // SAFETY: the texture's release function owns the buffer with the
        // descriptors, so they live as long as the texture.
        #[allow(unsafe_code)]
        let with_fd = unsafe { builder.set_fd(index, fd.as_raw_fd()) };
        builder = with_fd
            .set_offset(index, plane.offset)
            .set_stride(index, plane.stride);
    }
    let buffer = buffer.clone();
    // SAFETY: as above.
    #[allow(unsafe_code)]
    unsafe { builder.build_with_release_func(move || drop(buffer)) }
        .map_err(|error| error.message().to_owned())
}

/// Whether GTK can get at the pixels. If it can't, it only writes that into the
/// log and draws black, so there is no other way to find out than to try.
pub fn is_readable(texture: &gdk::Texture) -> bool {
    /// No format of one plane needs more bytes for a pixel.
    const LARGEST_PIXEL: usize = 8;
    // Different for each byte, so that no picture looks like that.
    let filler = |index: usize| (index ^ (index >> 8) ^ (index >> 16)) as u8;
    let stride = texture.width() as usize * LARGEST_PIXEL;
    let length = stride * texture.height() as usize;
    let mut pixels: Vec<u8> = (0..length).map(filler).collect();
    let mut downloader = gdk::TextureDownloader::new(texture);
    // GTK would convert it into any other format, even if there is nothing.
    downloader.set_format(texture.format());
    // SAFETY: GTK writes `height` lines of `stride` bytes at most, and each
    // has space for its pixels.
    #[allow(unsafe_code)]
    unsafe {
        gdk::ffi::gdk_texture_downloader_download_into(
            downloader.as_ptr(),
            pixels.as_mut_ptr(),
            stride,
        );
    }
    let mut pixels = pixels.iter().enumerate();
    pixels.any(|(index, byte)| *byte != filler(index))
}

/// Such as `26.3.3-arch1`. Mesa has no function for it, but the name of its
/// library has it. `None` if it is not loaded.
pub fn mesa_version() -> Option<String> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines().find_map(mesa_version_in).map(str::to_owned)
}

fn mesa_version_in(line: &str) -> Option<&str> {
    let (_, file) = line.rsplit_once('/')?;
    file.strip_prefix("libgallium-")?.split(".so").next()
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::FromRawFd;

    use super::*;

    const XRGB: u32 = u32::from_le_bytes(*b"XR24");

    /// A file that is only in memory. GTK reads it like a buffer without a
    /// graphics card.
    fn memory(bytes: &[u8]) -> OwnedFd {
        // SAFETY: the descriptor is new and belongs to nobody else.
        #[allow(unsafe_code)]
        let mut file = unsafe {
            let fd = libc::memfd_create(c"test".as_ptr(), libc::MFD_CLOEXEC);
            assert!(fd >= 0);
            File::from_raw_fd(fd)
        };
        file.write_all(bytes).unwrap();
        file.into()
    }

    fn raw(fd: [i32; 4], num_planes: u32) -> SpiceGlScanout2 {
        SpiceGlScanout2 {
            fd,
            width: 2,
            height: 2,
            offset: [16, 32, 0, 0],
            stride: [12, 64, 0, 0],
            num_planes,
            format: XRGB,
            y0top: glib::ffi::GTRUE,
            modifier: 0x0100_0000_0000_0004,
        }
    }

    #[test]
    fn everything_about_a_picture_is_kept() {
        let (first, second) = (memory(b"first"), memory(b"second"));
        let scanout = raw([first.as_raw_fd(), second.as_raw_fd(), -1, -1], 2);
        let (buffer, is_flipped) = copy(&scanout).unwrap();
        assert!(!is_flipped);
        assert_eq!(buffer.fds.len(), 2);
        assert!(buffer.fds[0].as_raw_fd() != first.as_raw_fd());
        let layout = &buffer.layout;
        assert_eq!(layout.format_name(), "XR24");
        assert_eq!(layout.modifier_name(), "0x0100000000000004");
        let plane = |offset, stride| Plane { offset, stride };
        assert_eq!(layout.planes, [plane(16, 12), plane(32, 64)]);
        assert_eq!(
            layout.to_string(),
            "2×2, XR24, 0x0100000000000004, plane at 16 with stride 12, plane at 32 with stride 64"
        );
    }

    #[test]
    fn planes_can_share_a_descriptor() {
        let file = memory(b"both");
        let (buffer, _) = copy(&raw([file.as_raw_fd(), -1, -1, -1], 2)).unwrap();
        assert_eq!(buffer.fds.len(), 2);
    }

    #[test]
    fn a_picture_without_a_buffer_is_an_error() {
        assert!(copy(&raw([-1; 4], 1)).is_err());
        assert!(copy(&raw([-1; 4], 0)).is_err());
        assert!(copy(&raw([-1; 4], 5)).is_err());
    }

    #[test]
    fn the_driver_only_guesses_if_it_has_to() {
        let mut layout = Layout {
            width: 2,
            height: 2,
            format: XRGB,
            modifier: DRM_FORMAT_MOD_INVALID,
            planes: vec![Plane {
                offset: 0,
                stride: 8,
            }],
        };
        assert_eq!(layout.only_stride(), Some(8));
        layout.planes[0].offset = 4;
        assert_eq!(layout.only_stride(), None);
        layout.planes[0].offset = 0;
        layout.modifier = 0;
        assert_eq!(layout.only_stride(), None);
    }

    #[test]
    fn the_name_of_the_library_has_the_version_of_mesa() {
        let line = "7f00-7f01 r-xp 0 00:1 1  /usr/lib/libgallium-26.3.3-arch1.1.so";
        assert_eq!(mesa_version_in(line), Some("26.3.3-arch1.1"));
        assert_eq!(
            mesa_version_in("7f00-7f01 r-xp 0 00:1 1  /usr/lib/libc.so.6"),
            None
        );
        assert_eq!(mesa_version_in("7f00-7f01 rw-p 0 00:0 0"), None);
    }

    fn picture(fd: OwnedFd, format: u32) -> Arc<Buffer> {
        Arc::new(Buffer {
            layout: Layout {
                width: 2,
                height: 2,
                format,
                modifier: 0,
                planes: vec![Plane {
                    offset: 16,
                    stride: 12,
                }],
            },
            fds: vec![fd],
        })
    }

    /// GTK gives out a texture for both. Only the attempt tells them apart.
    #[gtk::test]
    fn a_picture_that_gtk_cannot_read_is_noticed() {
        let display = gdk::Display::default().unwrap();
        let mut bytes = vec![0xee; 16];
        for line in 0..2 {
            let first = [line * 2 + 1, 0, 0, 0xff];
            let second = [line * 2 + 2, 0, 0, 0xff];
            bytes.extend([first, second, [0xee; 4]].concat());
        }
        let good = texture(&display, &picture(memory(&bytes), XRGB)).unwrap();
        assert!(is_readable(&good));
        let mut pixels = [0; 16];
        good.download(&mut pixels, 8);
        let blue: Vec<u8> = pixels.iter().step_by(4).copied().collect();
        assert_eq!(blue, [1, 2, 3, 4]);

        // It cannot be mapped. The format is one that only GTK itself reads,
        // because Mesa's software renderer would give out a black picture.
        let format = u32::from_le_bytes(*b"RG24");
        let bad = picture(File::open("/dev/null").unwrap().into(), format);
        let bad = texture(&display, &bad).unwrap();
        assert!(!is_readable(&bad));
    }
}
