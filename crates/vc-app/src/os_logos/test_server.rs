// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A web server on this computer, so that tests need no internet.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

pub const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><path fill="#1c71d8" d="M0 0h64v64H0z"/></svg>"##;

pub enum Answer {
    Data(Vec<u8>),
    Status(u16),
    Redirect(String),
}

pub struct TestServer {
    /// Without a slash at the end.
    pub address: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl TestServer {
    /// `answer` gets the path. The server ends with the process.
    pub fn new(answer: impl Fn(&str) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let head: Vec<_> = lines
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let Some(path) = head.first().and_then(|line| line.split(' ').nth(1)) else {
                    continue;
                };
                log.lock().unwrap().push(path.to_owned());
                let (status, more, data) = match answer(path) {
                    Answer::Data(data) => (200, String::new(), data),
                    Answer::Status(status) => (status, String::new(), Vec::new()),
                    Answer::Redirect(to) => (302, format!("Location: {to}\r\n"), Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status} Status\r\n{more}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                // The client hangs up when it has enough.
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&data);
            }
        });
        Self { address, requests }
    }

    /// The paths that were asked for.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// An image of this many pixels.
pub fn png(side: i32) -> Vec<u8> {
    use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
    let image = Pixbuf::new(Colorspace::Rgb, true, 8, side, side).unwrap();
    image.fill(0x1c71_d8ff);
    image.save_to_bufferv("png", &[]).unwrap()
}
