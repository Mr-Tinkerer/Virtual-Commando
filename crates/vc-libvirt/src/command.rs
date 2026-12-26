// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Runs other programs, and logs how that went. Everything of ours that starts
//! one goes through here.

use std::io;
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use gettextrs::gettext;

/// Whether `pkexec` did not run anything because the user closed the password
/// dialog, which some desktops report as a wrong password.
pub fn was_refused(code: i32, message: &str) -> bool {
    code == 126 || (code == 127 && message.contains("Not authorized"))
}

/// Whether nothing on this desktop can show `pkexec`'s password dialog, as in
/// some small window managers.
pub fn cannot_ask(code: i32, message: &str) -> bool {
    code == 127 && message.contains("authentication agent")
}

/// The text for `cannot_ask`.
pub fn no_password_dialog() -> String {
    gettext(
        "This needs the administrator's password, but nothing on this desktop can ask for it. Install and start a polkit authentication agent.",
    )
}

/// How much of an argument to log. One of them can be a whole script.
const LONGEST: usize = 200;

/// Runs it until it ends, without anything to read.
pub fn output(command: &mut Command) -> io::Result<Output> {
    started(command);
    let start = Instant::now();
    let result = command.stdin(Stdio::null()).output();
    let errors = match &result {
        Ok(output) => String::from_utf8_lossy(&output.stderr).into_owned(),
        Err(error) => error.to_string(),
    };
    let code = result.as_ref().ok().and_then(|output| output.status.code());
    ended(command, start, code, &errors);
    result
}

/// For programs that stay around. Call `ended` for them too.
pub fn started(command: &Command) {
    let arguments = command.get_args().map(|argument| {
        let argument = argument.to_string_lossy();
        let argument = match argument.char_indices().nth(LONGEST) {
            Some((end, _)) => format!("{}…", &argument[..end]),
            None => argument.into_owned(),
        };
        quoted(argument)
    });
    tracing::debug!(
        program = %command.get_program().to_string_lossy(),
        arguments = arguments.collect::<Vec<_>>().join(" "),
        "program started"
    );
}

/// As in a shell. Where it ends matters for hiding private paths in a report.
fn quoted(argument: String) -> String {
    let is_clear = |char: char| char.is_alphanumeric() || "/._-+@%~…".contains(char);
    if !argument.is_empty() && argument.chars().all(is_clear) {
        return argument;
    }
    format!("'{}'", argument.replace('\'', r"'\''"))
}

/// `code` is missing if it did not start or did not end by itself.
pub fn ended(command: &Command, start: Instant, code: Option<i32>, errors: &str) {
    let program = command.get_program().to_string_lossy();
    let ms = start.elapsed().as_millis() as u64;
    let errors = errors.trim();
    if code == Some(0) {
        tracing::debug!(%program, ms, code, "program ended\n{errors}");
    } else {
        tracing::warn!(%program, ms, code, "program failed\n{errors}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_have_a_clear_end() {
        for (argument, expected) in [
            ("-U", "-U"),
            ("/data/a.qcow2", "/data/a.qcow2"),
            ("/data/my disk.qcow2", "'/data/my disk.qcow2'"),
            ("/data/it's.iso", r"'/data/it'\''s.iso'"),
            ("/data/a,(1).iso", "'/data/a,(1).iso'"),
            ("", "''"),
        ] {
            assert_eq!(quoted(argument.into()), expected);
        }
    }
}
