// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Fetches logos and checks them, on a worker thread.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use gtk::gdk_pixbuf::Pixbuf;
use gtk::{gio, glib};
use ureq::Agent;
use ureq::http::header::LOCATION;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// The largest logo has 190 kB.
pub const SIZE_LIMIT: u64 = 1 << 20;
/// Of a side in pixels, because a small PNG file can need a lot of memory.
const PIXEL_LIMIT: u32 = 4096;
const REDIRECT_LIMIT: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Of one logo, with all that it takes.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Why a logo could not be fetched. The text is for the log.
#[derive(Debug)]
pub enum Problem {
    /// The server did not answer, such as without an internet connection.
    Unreachable(String),
    Status(u16),
    /// The address, or one that it leads to, is not encrypted.
    NotSecure(String),
    TooLarge,
    NotAnImage,
    Disk(io::Error),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(error) => write!(f, "the server did not answer: {error}"),
            Self::Status(status) => write!(f, "the server answered with status {status}"),
            Self::NotSecure(address) => write!(f, "{address} is not an HTTPS address"),
            Self::TooLarge => write!(f, "it has more than {SIZE_LIMIT} bytes"),
            Self::NotAnImage => write!(f, "it is no SVG or PNG image"),
            Self::Disk(error) => write!(f, "it could not be saved: {error}"),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

/// One logo that is to be fetched.
pub struct Order {
    pub address: String,
    /// In the folder of the logos.
    pub file_name: String,
}

pub struct Downloader {
    agent: Agent,
    /// Servers that did not answer. Waiting for them again and again would take
    /// very long.
    silent: HashSet<String>,
    /// The start of the only address that need not be encrypted.
    #[cfg(test)]
    pub test_server: Option<String>,
}

impl Downloader {
    pub fn new() -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            // `get` follows them, and looks at each address first.
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_global(Some(TIMEOUT))
            .user_agent("virtual-commando")
            .build();
        Self {
            agent: config.into(),
            silent: HashSet::new(),
            #[cfg(test)]
            test_server: None,
        }
    }

    /// Puts the logo into `folder`, and replaces an old one in one step. Returns
    /// whether it is different from before.
    pub fn fetch(&mut self, order: &Order, folder: &Path) -> Result<bool, Problem> {
        let mut data = self.get(&order.address)?;
        if order.address.ends_with(".ico") {
            data = png_from_icon(&data).ok_or(Problem::NotAnImage)?;
        }
        if !is_image(&data, &order.file_name) {
            return Err(Problem::NotAnImage);
        }
        let path = folder.join(&order.file_name);
        if fs::read(&path).is_ok_and(|old| old == data) {
            return Ok(false);
        }
        fs::create_dir_all(folder)?;
        let new = folder.join(format!("{}.part", order.file_name));
        fs::write(&new, data)?;
        fs::rename(&new, path)?;
        Ok(true)
    }

    fn get(&mut self, address: &str) -> Result<Vec<u8>, Problem> {
        let mut address = address.to_owned();
        for _ in 0..=REDIRECT_LIMIT {
            if !self.is_allowed(&address) {
                return Err(Problem::NotSecure(address));
            }
            let uri = glib::Uri::parse(&address, glib::UriFlags::ENCODED);
            let uri = uri.map_err(|error| Problem::Unreachable(error.to_string()))?;
            let host = uri.host().unwrap_or_default().to_string();
            if self.silent.contains(&host) {
                return Err(Problem::Unreachable("it did not before".into()));
            }
            let answer = self.agent.get(&address).call().map_err(|error| {
                self.silent.insert(host);
                Problem::Unreachable(error.to_string())
            })?;
            let status = answer.status();
            if status.is_redirection() {
                let next = answer.headers().get(LOCATION);
                let next = next.and_then(|next| next.to_str().ok());
                let next = next.ok_or(Problem::Status(status.as_u16()))?;
                let next = uri.parse_relative(next, glib::UriFlags::ENCODED);
                let next = next.map_err(|error| Problem::Unreachable(error.to_string()))?;
                address = next.to_str().into();
                continue;
            }
            if !status.is_success() {
                return Err(Problem::Status(status.as_u16()));
            }
            let mut data = Vec::new();
            let body = answer.into_body().into_reader();
            body.take(SIZE_LIMIT + 1)
                .read_to_end(&mut data)
                .map_err(|error| Problem::Unreachable(error.to_string()))?;
            if data.len() as u64 > SIZE_LIMIT {
                return Err(Problem::TooLarge);
            }
            return Ok(data);
        }
        Err(Problem::Unreachable("it leads from one to the next".into()))
    }

    fn is_allowed(&self, address: &str) -> bool {
        #[cfg(test)]
        if let Some(server) = &self.test_server
            && address.starts_with(server)
        {
            return true;
        }
        address.starts_with("https://")
    }
}

/// Not every version of GTK shows ICO files.
fn png_from_icon(data: &[u8]) -> Option<Vec<u8>> {
    if !data.starts_with(&[0, 0, 1, 0]) {
        return None;
    }
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(data));
    let icon = Pixbuf::from_stream(&stream, gio::Cancellable::NONE).ok()?;
    icon.save_to_bufferv("png", &[]).ok()
}

/// Whether it is what the name of the file says, and can be shown.
fn is_image(data: &[u8], file_name: &str) -> bool {
    let has_right_type = if file_name.ends_with(".png") {
        // The header comes first, and starts with the width and the height.
        let side = |from: usize| {
            let bytes = data.get(from..from + 4)?;
            Some(u32::from_be_bytes(bytes.try_into().ok()?))
        };
        data.starts_with(b"\x89PNG\r\n\x1a\n")
            && data.get(12..16) == Some(b"IHDR")
            && [side(16), side(20)]
                .into_iter()
                .all(|side| side.is_some_and(|side| side <= PIXEL_LIMIT))
    } else {
        std::str::from_utf8(data).is_ok_and(|text| text.contains("<svg"))
    };
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(data));
    has_right_type
        && Pixbuf::from_stream_at_scale(&stream, 64, 64, true, gio::Cancellable::NONE).is_ok()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::test_server::{Answer, SVG, TestServer, png};
    use super::*;

    /// Empty, and of its own for each test.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("vc-logos-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn files(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let names = entries.map(|entry| entry.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn downloader(server: &TestServer) -> Downloader {
        let mut downloader = Downloader::new();
        downloader.test_server = Some(server.address.clone());
        downloader
    }

    fn order(server: &TestServer, file_name: &str) -> Order {
        Order {
            address: format!("{}/{file_name}", server.address),
            file_name: file_name.into(),
        }
    }

    #[test]
    fn only_good_images_are_kept() {
        let server = TestServer::new(|path| match path {
            "/good.svg" => Answer::Data(SVG.into()),
            "/good.png" => Answer::Data(png(32)),
            "/moved.svg" => Answer::Redirect("/good.svg".into()),
            "/page.svg" => Answer::Data("<html><body>Sign in</body></html>".into()),
            "/broken.svg" => Answer::Data("<svg".into()),
            "/svg.png" => Answer::Data(SVG.into()),
            "/huge.png" => Answer::Data(png(PIXEL_LIMIT as i32 + 1)),
            "/long.svg" => {
                let more = " ".repeat(SIZE_LIMIT as usize);
                Answer::Data(format!("{SVG}{more}").into())
            }
            "/circle.svg" => Answer::Redirect("/circle.svg".into()),
            "/icon.ico" => Answer::Data(icon()),
            "/broken.ico" => Answer::Data(png(32)),
            "/insecure.svg" => Answer::Redirect("http://127.0.0.1:1/good.svg".into()),
            _ => Answer::Status(404),
        });
        let folder = folder("good");
        let mut downloader = downloader(&server);
        let mut fetch = |name: &str| downloader.fetch(&order(&server, name), &folder);

        for name in ["good.svg", "good.png", "moved.svg"] {
            assert!(fetch(name).unwrap(), "{name}");
            assert!(!fetch(name).unwrap(), "{name} did not change");
        }
        for name in ["page.svg", "broken.svg", "svg.png", "huge.png"] {
            let result = fetch(name);
            assert!(matches!(result, Err(Problem::NotAnImage)), "{name}");
        }
        assert!(matches!(fetch("long.svg"), Err(Problem::TooLarge)));
        assert!(matches!(fetch("none.svg"), Err(Problem::Status(404))));
        assert!(matches!(fetch("circle.svg"), Err(Problem::Unreachable(_))));
        let result = fetch("insecure.svg");
        assert!(
            matches!(&result, Err(Problem::NotSecure(to)) if to == "http://127.0.0.1:1/good.svg")
        );
        assert_eq!(files(&folder), ["good.png", "good.svg", "moved.svg"]);

        for (name, is_good) in [("icon", true), ("broken", false)] {
            let order = Order {
                address: format!("{}/{name}.ico", server.address),
                file_name: format!("{name}.png"),
            };
            assert_eq!(downloader.fetch(&order, &folder).is_ok(), is_good, "{name}");
        }
        assert!(is_image(
            &fs::read(folder.join("icon.png")).unwrap(),
            "icon.png"
        ));
        fs::remove_dir_all(folder).unwrap();
    }

    fn icon() -> Vec<u8> {
        let image = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 32, 32).unwrap();
        image.fill(0x1c71_d8ff);
        image.save_to_bufferv("ico", &[]).unwrap()
    }

    #[test]
    fn a_bad_update_keeps_the_old_logo() {
        let server = TestServer::new(|_| Answer::Data("nonsense".into()));
        let folder = folder("old");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.svg"), SVG).unwrap();
        let result = downloader(&server).fetch(&order(&server, "a.svg"), &folder);
        assert!(matches!(result, Err(Problem::NotAnImage)));
        assert_eq!(fs::read_to_string(folder.join("a.svg")).unwrap(), SVG);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_silent_server_is_only_asked_once() {
        // Nothing listens there any more.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let mut downloader = Downloader::new();
        downloader.test_server = Some(address.clone());
        let order = Order {
            address: format!("{address}/a.svg"),
            file_name: "a.svg".into(),
        };
        for is_first in [true, false] {
            let result = downloader.fetch(&order, &folder("silent"));
            let Err(Problem::Unreachable(text)) = result else {
                panic!("nobody is there");
            };
            assert_eq!(text != "it did not before", is_first);
        }
    }

    #[test]
    fn addresses_must_be_encrypted() {
        let mut downloader = Downloader::new();
        let order = Order {
            address: "http://127.0.0.1:1/a.svg".into(),
            file_name: "a.svg".into(),
        };
        let result = downloader.fetch(&order, &folder("encrypted"));
        assert!(matches!(result, Err(Problem::NotSecure(_))));
    }
}
