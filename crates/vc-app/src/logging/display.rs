// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! GTK ends the app itself when the connection to the desktop breaks: it logs a
//! message and calls `_exit`, so nothing else of the app runs any more
//! (planning/07-logging.md, section 4.5).

use std::io;

/// `EPIPE` and `ECONNRESET` on Linux.
const GONE: [i32; 2] = [32, 104];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastMessage {
    /// The compositor or X server went away, for example because the user logs
    /// out. The value is its name in the log.
    Gone(&'static str),
    /// GTK or the app did something wrong.
    Failed,
}

/// Whether GTK ends the app after this message. It does not translate them.
pub fn last_message(area: &str, message: &str) -> Option<LastMessage> {
    use LastMessage::{Failed, Gone};
    if area != "Gdk" {
        return None;
    }
    let wayland = |is_gone| Some(if is_gone { Gone("compositor") } else { Failed });
    if message.starts_with("Lost connection to Wayland compositor") {
        return wayland(true);
    }
    if message.contains(" dispatching to Wayland display") {
        let code = message.strip_prefix("Error ")?.split(' ').next()?;
        return wayland(code.parse().is_ok_and(|code| GONE.contains(&code)));
    }
    let reason = [
        "Error flushing display: ",
        "Error reading events from display: ",
    ]
    .iter()
    .find_map(|start| message.strip_prefix(start));
    if let Some(reason) = reason {
        return wayland(GONE.iter().any(|code| reason.trim_end() == text_of(*code)));
    }
    if message.contains(": Fatal IO error ") && message.contains(" on X server ") {
        // Its error number is often a leftover of something else.
        return Some(Gone("X server"));
    }
    message
        .contains("received an X Window System error")
        .then_some(Failed)
}

/// In the user's language, like in GTK's message.
fn text_of(code: i32) -> String {
    let text = io::Error::from_raw_os_error(code).to_string();
    match text.rsplit_once(" (os error ") {
        Some((text, _)) => text.into(),
        None => text,
    }
}

/// Whether libwayland says what the compositor complained about, such as
/// `wl_surface#12: error 4: …`. GTK logs that as a detail.
pub fn is_protocol_error(area: &str, message: &str) -> bool {
    let object = message.split_once(": error ").map(|(object, _)| object);
    area == "Gdk"
        && object
            .is_some_and(|object| object.contains('#') && !object.contains(char::is_whitespace))
}

/// The reason for the last line, without the address of an X server.
pub fn reason(message: &str) -> &str {
    let line = message.lines().next().unwrap_or_default();
    line.split(" on X server ").next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_desktop_is_told_from_a_mistake() {
        use LastMessage::{Failed, Gone};
        let compositor = Some(Gone("compositor"));
        let x_error = "The program 'virtual-commando' received an X Window System error.\nThis";
        for (message, expected) in [
            ("Lost connection to Wayland compositor.", compositor),
            (
                "Error 32 (Broken pipe) dispatching to Wayland display.",
                compositor,
            ),
            (
                "Error 104 (Connection reset by peer) dispatching to Wayland display.",
                compositor,
            ),
            (
                "Error 71 (Protocol error) dispatching to Wayland display.",
                Some(Failed),
            ),
            (
                "Error 22 (Invalid argument) dispatching to Wayland display.",
                Some(Failed),
            ),
            ("Error flushing display: Broken pipe", compositor),
            ("Error flushing display: Protocol error", Some(Failed)),
            (
                "Error reading events from display: Connection reset by peer",
                compositor,
            ),
            (
                "Error reading events from display: Invalid argument",
                Some(Failed),
            ),
            (
                "virtual-commando: Fatal IO error 11 (Resource temporarily unavailable) on X server :0.\n",
                Some(Gone("X server")),
            ),
            (x_error, Some(Failed)),
            ("Vulkan: Broken pipe", None),
        ] {
            assert_eq!(last_message("Gdk", message), expected, "{message}");
            assert_eq!(last_message("Gtk", message), None);
        }
    }

    #[test]
    fn protocol_errors_are_recognised() {
        let is_error = |message| is_protocol_error("Gdk", message);
        assert!(is_error("wl_display#1: error 0: invalid object 57005\n"));
        assert!(!is_error("could not load #1: error 0: no"));
        assert!(!is_error("wl_display#1.sync(new id wl_callback#3)"));
    }

    #[test]
    fn the_reason_has_no_address() {
        let message = "vc: Fatal IO error 32 (Broken pipe) on X server pc.lan:0.\n";
        assert_eq!(reason(message), "vc: Fatal IO error 32 (Broken pipe)");
        assert_eq!(reason("Lost connection.\n"), "Lost connection.");
    }
}
