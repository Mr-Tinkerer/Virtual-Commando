// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Runs other programs, and logs how that went. Everything of ours that starts
//! one goes through here.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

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

/// Like `output`, but stops the program if it takes longer than `limit`. The
/// error is `TimedOut` then.
pub fn output_within(command: &mut Command, limit: Duration) -> io::Result<Output> {
    started(command);
    let start = Instant::now();
    let result = run_until(command, start + limit);
    let (code, errors) = match &result {
        Ok(output) => (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ),
        Err(error) => (None, error.to_string()),
    };
    ended(command, start, code, &errors);
    result
}

fn run_until(command: &mut Command, deadline: Instant) -> io::Result<Output> {
    let mut process = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Both at once, because it waits when nobody reads one of them.
    let (stdout, stderr) = (read(process.stdout.take()), read(process.stderr.take()));
    let too_slow = || io::Error::new(io::ErrorKind::TimedOut, "it did not answer in time");
    let result = (|| {
        let status = wait_until(&mut process, || Instant::now() >= deadline)?;
        // Something else that it started can still have them open.
        let rest = |output: Receiver<Vec<u8>>| {
            let left = deadline.saturating_duration_since(Instant::now());
            output.recv_timeout(left).map_err(|_| too_slow())
        };
        Ok(Output {
            status: status.ok_or_else(too_slow)?,
            stdout: rest(stdout)?,
            stderr: rest(stderr)?,
        })
    })();
    if result.is_err() {
        stop(&mut process);
    }
    result
}

/// Reads all of it on a thread.
pub fn read(output: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = channel();
    thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut output) = output {
            // What came before an error can still say something.
            let _ = output.read_to_end(&mut all);
        }
        let _ = sender.send(all);
    });
    receiver
}

/// `None` if `is_over` came first. The program still runs then.
pub fn wait_until(
    process: &mut Child,
    is_over: impl Fn() -> bool,
) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = process.try_wait()? {
            return Ok(Some(status));
        }
        if is_over() {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Ends it at once.
pub fn stop(process: &mut Child) {
    // It fails if the program has ended by itself.
    let _ = process.kill();
    let _ = process.wait();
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
    fn a_slow_program_is_stopped() {
        let run =
            |script: &str, limit| output_within(Command::new("sh").args(["-c", script]), limit);
        let start = Instant::now();
        // The second one leaves a child with the output behind.
        for script in ["exec sleep 60", "sleep 60 & exit 0"] {
            let error = run(script, Duration::from_millis(300)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert!(start.elapsed() < Duration::from_secs(30));

        // More than fits into a pipe, on both.
        let script = "head -c 300000 /dev/zero | tee /dev/stderr; exit 3";
        let output = run(script, Duration::from_secs(60)).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(
            (output.stdout.len(), output.stderr.len()),
            (300_000, 300_000)
        );
    }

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
