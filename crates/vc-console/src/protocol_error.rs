// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Tells a compositor that went away from one that threw the app out. GTK often
//! says "Lost connection to Wayland compositor." for both.

use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use gdk_wayland::WaylandDisplay;
use gdk_wayland::prelude::*;
use gtk::gdk;
use wayland_client::Proxy;

/// More than a compositor can have sent.
const MOST: usize = 1024 * 1024;

/// What the compositor complained about before it closed the connection, if GTK
/// has not read it. Only call this when GTK is about to end the app, because
/// it takes the events that GTK did not read.
pub fn unread_protocol_error() -> Option<String> {
    if !gtk::is_initialized_main_thread() {
        return None;
    }
    let display = gdk::Display::default()?.downcast::<WaylandDisplay>().ok()?;
    let backend = display.wl_display()?.backend().upgrade()?;
    let socket = backend.poll_fd().as_fd().try_clone_to_owned().ok()?;
    let mut socket = UnixStream::from(socket);
    socket.set_nonblocking(true).ok()?;
    let mut events = Vec::new();
    let mut part = [0; 4096];
    let mut has_failed = false;
    while events.len() < MOST {
        match socket.read(&mut part) {
            Ok(0) => break,
            Ok(count) => events.extend_from_slice(&part[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            // The socket reports a reset once, before what is left to read.
            Err(error) if error.kind() != ErrorKind::WouldBlock && !has_failed => {
                has_failed = true;
            }
            Err(_) => break,
        }
    }
    find_error(&events)
}

/// Looks for `wl_display.error`. Each event has the number of its object, its
/// own number and its size in front.
fn find_error(mut events: &[u8]) -> Option<String> {
    let number = |bytes: &[u8], at: usize| {
        let bytes = bytes.get(at..at + 4)?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?))
    };
    loop {
        let object = number(events, 0)?;
        let kind = number(events, 4)?;
        let size = usize::try_from(kind >> 16).ok()?;
        let event = events.get(..size).filter(|event| event.len() >= 8)?;
        if object == 1 && kind & 0xffff == 0 {
            let (object, code) = (number(event, 8)?, number(event, 12)?);
            let length = usize::try_from(number(event, 16)?).ok()?;
            let text = event.get(20..20 + length.checked_sub(1)?)?;
            let text = String::from_utf8_lossy(text);
            return Some(format!("object #{object}: error {code}: {text}"));
        }
        events = &events[size..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(object: u32, kind: u32, values: &[u32], text: &str) -> Vec<u8> {
        let mut body: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        if !text.is_empty() {
            let length = u32::try_from(text.len() + 1).unwrap();
            body.extend(length.to_ne_bytes());
            body.extend(text.as_bytes());
            body.push(0);
            body.resize(body.len().next_multiple_of(4), 0);
        }
        let size = u32::try_from(body.len() + 8).unwrap();
        let mut event = object.to_ne_bytes().to_vec();
        event.extend((size << 16 | kind).to_ne_bytes());
        event.extend(body);
        event
    }

    #[test]
    fn it_finds_the_error_behind_other_events() {
        let mut events = event(3, 0, &[7, 8], "");
        // `delete_id` is also from the display.
        events.extend(event(1, 1, &[9], ""));
        assert_eq!(find_error(&events), None);
        events.extend(event(1, 0, &[12, 4], "bad buffer"));
        let error = find_error(&events);
        assert_eq!(error.as_deref(), Some("object #12: error 4: bad buffer"));
    }

    #[test]
    fn it_survives_events_that_are_cut_or_odd() {
        let whole = event(1, 0, &[12, 4], "bad buffer");
        for end in 0..whole.len() {
            assert_eq!(find_error(&whole[..end]), None);
        }
        assert_eq!(find_error(&[0; 64]), None);
        assert_eq!(find_error(&[0xff; 64]), None);
        assert_eq!(find_error(&event(1, 0, &[12, 4, 0], "")), None);
        assert_eq!(find_error(&event(1, 0, &[12, 4, u32::MAX], "")), None);
    }
}
