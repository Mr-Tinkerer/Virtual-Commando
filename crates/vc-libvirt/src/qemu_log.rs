// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! What QEMU itself writes about a VM (planning/07-logging.md, section 7). It
//! often says why a VM did not start or crashed.
//!
//! For User VMs, our log gets the end of it. For system VMs, only the
//! administrator may read it, so our log gets a placeholder. `read_as_admin`
//! has the text for all placeholders at once.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::domain::Domain;
use virtual_commando_core::{BoxFuture, ErrorDetail, ErrorKind, LastRun, Time, VcError};

use crate::call::Call;
use crate::connection::run_on_thread;
use crate::{command, raw};

/// How many lines our log gets without asking.
const LINES: usize = 50;
/// How far our clock and that of the log can be apart, in milliseconds. The
/// host's events also take a moment.
const TOLERANCE: i64 = 2_000;
/// When QEMU started longer than this before a start, in milliseconds, then it
/// was not for that start. The host's event can come late.
const OTHER_START: i64 = 60_000;

const SCRIPT: &str = include_str!("read_qemu_log.sh");

/// Logs what QEMU said about a VM that did not start or crashed at `to`.
/// `from` is when it started, if that is known.
pub fn note(connect: &Connect, domain: &Domain, from: Option<Time>, to: Time) {
    let uri = connect.uri().unwrap_or_default();
    let Ok(vm) = domain.name() else { return };
    for message in raw::messages(domain).unwrap_or_default() {
        tracing::info!(target: "virtual_commando::qemu", vm, "libvirt noticed\n{message}");
    }
    let file = format!("{vm}.log");
    if uri.ends_with(":///session") && uri.starts_with("qemu") {
        note_from(&session_folder().join(&file), &vm, from, to);
    } else if uri.ends_with(":///system") && uri.starts_with("qemu") {
        let from = from.map(|from| from.to_string());
        tracing::info!(
            target: "virtual_commando::qemu", vm, file, from, to = %to, "log locked"
        );
    }
}

/// When a User VM of this computer was last on. Only right while it is off.
pub fn last_run(uri: &str, vm: &str) -> Option<LastRun> {
    if uri != "qemu:///session" {
        return None;
    }
    let text = std::fs::read(session_folder().join(format!("{vm}.log"))).ok()?;
    last_run_in(&String::from_utf8_lossy(&text))
}

fn last_run_in(log: &str) -> Option<LastRun> {
    let mut last = None;
    let mut before = None;
    for (time, text) in log.lines().filter_map(time_of) {
        if text.starts_with("starting up") {
            before = last;
            // The end is missing if the host lost power.
            last = Some(LastRun {
                started: Some(time),
                stopped: None,
            });
        } else if text.starts_with("shutting down") {
            let is_open = last.is_some_and(|run| run.stopped.is_none());
            if text.contains("reason=failed") {
                last = if is_open { before } else { last };
                continue;
            }
            last = Some(LastRun {
                started: last.filter(|_| is_open).and_then(|run| run.started),
                stopped: Some(time),
            });
        }
    }
    last
}

/// A VM also starts when QEMU cannot open its sound output. Only QEMU's log
/// says so.
pub fn check_sound(connect: &Connect, domain: &Domain, from: Time) {
    let is_session = connect.uri().is_ok_and(|uri| uri == "qemu:///session");
    let Ok(vm) = domain.name() else { return };
    let path = session_folder().join(format!("{vm}.log"));
    let Some(text) = is_session.then(|| std::fs::read(path).ok()).flatten() else {
        return;
    };
    let lines = part(&String::from_utf8_lossy(&text), Some(from), Time::now());
    if has_no_sound(&lines.unwrap_or_default()) {
        tracing::warn!(
            target: "virtual_commando::qemu", vm,
            "the VM runs, but QEMU could not open its sound output"
        );
    }
}

fn has_no_sound(lines: &[String]) -> bool {
    let signs = [
        "Could not create a backend for voice",
        "SDL_OpenAudioDevice failed",
    ];
    lines
        .iter()
        .any(|line| signs.iter().any(|sign| line.contains(sign)))
}

fn session_folder() -> PathBuf {
    let from_home = || {
        let home = std::env::var_os("HOME").unwrap_or_default();
        Path::new(&home).join(".cache")
    };
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let cache = cache.filter(|cache| cache.is_absolute());
    cache.unwrap_or_else(from_home).join("libvirt/qemu/log")
}

fn note_from(path: &Path, vm: &str, from: Option<Time>, to: Time) {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(error) => {
            tracing::debug!(
                target: "virtual_commando::qemu", vm, path = %path.display(),
                "could not read the log: {error}"
            );
            return;
        }
    };
    let text = String::from_utf8_lossy(&text);
    let lines = part(&text, from, to).unwrap_or_default();
    let end = &lines[lines.len().saturating_sub(LINES)..];
    tracing::info!(
        target: "virtual_commando::qemu", vm, path = %path.display(), lines = end.len(),
        "log\n{}", end.join("\n")
    );
}

/// The time at the start of a line, such as `2026-12-24 18:40:12.101+0000: `,
/// and the text after it.
fn time_of(line: &str) -> Option<(Time, &str)> {
    let (time, text) = line.split_once("+0000: ")?;
    let time = Time::parse(&format!("{}Z", time.replacen(' ', "T", 1)))?;
    Some((time, text))
}

/// The lines of the run of QEMU between `from` and `to`, or `None` if the log
/// does not have them any more. libvirt writes a line when QEMU starts, and
/// one when it ends. If a start fails before QEMU runs, there is only the
/// second one.
pub fn part(log: &str, from: Option<Time>, to: Time) -> Option<Vec<String>> {
    struct Run<'a> {
        start: Option<Time>,
        end: Option<Time>,
        lines: Vec<&'a str>,
    }
    let mut runs: Vec<Run> = Vec::new();
    for line in log.lines() {
        let time = time_of(line);
        let start = time.filter(|(_, text)| text.starts_with("starting up"));
        let end = time.filter(|(_, text)| text.starts_with("shutting down"));
        let has_failed_before_qemu = end.is_some_and(|(_, text)| {
            runs.last().is_some_and(|run| {
                // The end of the last run is missing if the host lost power.
                let is_older = |(from, start): (Time, Time)| start.0 < from.0 - OTHER_START;
                run.end.is_some()
                    || text.contains("reason=failed") && from.zip(run.start).is_some_and(is_older)
            })
        });
        if start.is_some() || has_failed_before_qemu || runs.is_empty() {
            let start = start.or(end.filter(|_| has_failed_before_qemu));
            runs.push(Run {
                start: start.map(|(time, _)| time),
                end: None,
                lines: Vec::new(),
            });
        }
        let run = runs.last_mut().expect("just added");
        run.lines.push(line);
        if let Some((time, _)) = end {
            run.end = Some(time);
        }
    }
    let run = runs.into_iter().rev().find(|run| {
        // The start of the first one can be cut off.
        run.start.is_none_or(|start| start.0 <= to.0 + TOLERANCE)
    })?;
    // Then it is an earlier one, and ours is gone.
    let earliest = from.unwrap_or(Time(to.0 - 5 * TOLERANCE)).0 - TOLERANCE;
    if run.end.is_some_and(|end| end.0 < earliest) {
        return None;
    }
    let mut lines: Vec<String> = run.lines.into_iter().map(str::to_owned).collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    (!lines.is_empty()).then(|| without_secrets(&lines))
}

/// Leaves out what can have passwords for the guest: the arguments of the
/// kernel, and texts for its firmware and system. They can have line breaks.
/// The same goes for arguments and variables that the user passes to QEMU.
pub fn without_secrets(lines: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let passed = passed_arguments(lines);
    let mut lines = lines.iter().enumerate();
    while let Some((at, line)) = lines.next() {
        let has_oem = line.starts_with("-smbios ") && line.contains("type=11,");
        let end = if passed.contains(&at) {
            value_of_argument(line)
        } else if at < passed.start && unknown_variable(line).is_some() {
            unknown_variable(line)
        } else if line.starts_with("-append ") {
            Some("-append ".len())
        } else if has_oem {
            line.find("type=11,").map(|at| at + "type=11,".len())
        } else if line.starts_with("-fw_cfg ") {
            line.find("string=").map(|at| at + "string=".len())
        } else {
            None
        };
        let Some(end) = end else {
            result.push(line.clone());
            continue;
        };
        let mut last = line;
        let mut is_quoted = ends_quoted(line, false);
        while is_quoted {
            let Some((_, line)) = lines.next() else { break };
            is_quoted = ends_quoted(line, true);
            last = line;
        }
        let quote = if line[..end].contains('\'') { "'" } else { "" };
        // The last argument has no backslash.
        let more = if last.ends_with('\\') { " \\" } else { "" };
        result.push(format!("{}(left out){quote}{more}", &line[..end]));
    }
    result
}

/// The lines that can have arguments of the user. The log does not say which
/// ones they are, only that there are some, or variables. They come after
/// those for the machine, the processor and the memory.
fn passed_arguments(lines: &[String]) -> Range<usize> {
    let is_taint = |line: &String| {
        time_of(line).is_some_and(|(_, text)| {
            text.starts_with("Domain id=") && text.contains(" is tainted: ")
        })
    };
    if !lines
        .iter()
        .any(|line| is_taint(line) && line.ends_with(": custom-argv"))
    {
        return 0..0;
    }
    // Older versions of the app cut off the start.
    let start = lines.iter().position(|line| line == "-nodefaults \\");
    let end = lines.iter().position(is_taint).unwrap_or(lines.len());
    start.map_or(0, |start| start + 1)..end
}

/// Where the value of an argument starts, if it has one.
fn value_of_argument(line: &str) -> Option<usize> {
    if !line.starts_with('-') {
        return Some(0);
    }
    let at = line.find(' ')? + 1;
    (&line[at..] != "\\").then_some(at)
}

/// Where the value of a variable starts that libvirt does not set by itself.
fn unknown_variable(line: &str) -> Option<usize> {
    let known = [
        "DISPLAY",
        "HOME",
        "LC_ALL",
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
        "LOGNAME",
        "PATH",
        "QEMU_AUDIO_DRV",
        "SDL_AUDIODRIVER",
        "SDL_VIDEODRIVER",
        "TMPDIR",
        "USER",
        "XAUTHORITY",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
    ];
    let (name, _) = line.split_once('=')?;
    let is_name = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (is_name && !known.contains(&name)).then_some(name.len() + 1)
}

/// Whether the shell's quotes are still open after `line`.
fn ends_quoted(line: &str, mut is_quoted: bool) -> bool {
    let mut chars = line.chars();
    while let Some(char) = chars.next() {
        match char {
            '\'' => is_quoted = !is_quoted,
            '\\' if !is_quoted => {
                chars.next();
            }
            _ => {}
        }
    }
    is_quoted
}

/// Where Meson installs the script. There is no other way to run it, because a
/// password dialog for a whole shell would ask for too much.
fn installed_script() -> Option<PathBuf> {
    let path = Path::new(option_env!("VC_HELPER_DIR")?).join("read-qemu-log");
    let is_same = std::fs::read(&path).is_ok_and(|script| script == SCRIPT.as_bytes());
    is_same.then_some(path)
}

/// Reads QEMU's logs of these system VMs, after asking for the administrator's
/// password once. VMs without a log are not in the result.
pub fn read_as_admin(
    vms: Vec<String>,
) -> BoxFuture<'static, Result<HashMap<String, String>, VcError>> {
    run_on_thread(Call::read("read QEMU's logs").asks_user(), move || {
        let script = installed_script().ok_or_else(|| {
            VcError::new(
                ErrorKind::Unsupported,
                gettext("This only works when Virtual Commando is installed."),
            )
        })?;
        read_with(&mut Command::new("pkexec"), &script, vms)
    })
}

fn read_with(
    pkexec: &mut Command,
    script: &Path,
    vms: Vec<String>,
) -> Result<HashMap<String, String>, VcError> {
    // One odd name would make the script refuse all.
    let names: HashSet<String> = vms
        .into_iter()
        .filter(|name| !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\n']))
        .collect();
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let failed = |message: String, code: String| {
        let text = gettext("QEMU's logs could not be read.");
        VcError::new(ErrorKind::Failed, text).with_detail(ErrorDetail {
            message,
            source: "read-qemu-log".into(),
            code,
        })
    };
    let output = command::output(pkexec.arg(script).args(&names))
        .map_err(|error| failed(error.to_string(), "start".into()))?;
    let errors = String::from_utf8_lossy(&output.stderr);
    match output.status.code() {
        Some(0) => Ok(split(&String::from_utf8_lossy(&output.stdout))),
        Some(code) if command::was_refused(code, &errors) => Err(VcError::new(
            ErrorKind::AccessDenied,
            gettext("QEMU's logs need the administrator's password, which was not entered."),
        )),
        Some(code) if command::cannot_ask(code, &errors) => Err(VcError::new(
            ErrorKind::Unsupported,
            command::no_password_dialog(),
        )),
        code => Err(failed(
            errors.trim().into(),
            code.map_or_else(|| "signal".into(), |code| code.to_string()),
        )),
    }
}

/// Reads what the script prints.
fn split(output: &str) -> HashMap<String, String> {
    let mut logs = HashMap::new();
    let mut current: Option<(String, String)> = None;
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("vm ") {
            logs.extend(current.replace((name.into(), String::new())));
        } else if let (Some((_, log)), Some(line)) = (&mut current, line.strip_prefix(' ')) {
            log.push_str(line);
            log.push('\n');
        }
    }
    logs.extend(current);
    logs.retain(|_, log| !log.trim().is_empty());
    logs
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn time(text: &str) -> Time {
        Time::parse(&format!("2026-12-24T{text}.000Z")).unwrap()
    }

    const LOG: &str = "\
2026-12-24 10:00:00.000+0000: starting up libvirt version: 12.0.0
LC_ALL=C \\
first
2026-12-24 11:00:00.000+0000: shutting down, reason=destroyed
2026-12-24 12:00:00.000+0000: starting up libvirt version: 12.0.0
second
2026-12-24 12:00:01.000+0000: shutting down, reason=failed
2026-12-24 13:00:00.000+0000: starting up libvirt version: 12.0.0
third

";

    fn found(from: Option<&str>, to: &str) -> Option<String> {
        let lines = part(LOG, from.map(time), time(to))?;
        lines
            .into_iter()
            .find(|line| ["first", "second", "third"].contains(&line.as_str()))
    }

    #[test]
    fn the_right_run_is_found() {
        // It started before the app did.
        assert_eq!(found(None, "11:00:01").as_deref(), Some("first"));
        // The start failed.
        assert_eq!(
            found(Some("11:59:59"), "12:00:01").as_deref(),
            Some("second")
        );
        // The host's event came later than QEMU's start.
        assert_eq!(
            found(Some("13:00:05"), "13:30:00").as_deref(),
            Some("third")
        );
        let lines = part(LOG, None, time("13:30:00")).unwrap();
        assert_eq!(lines.len(), 2, "without empty lines at the end");
    }

    #[test]
    fn the_last_run_is_not_one_that_failed() {
        let runs = |log: &str| {
            let run = last_run_in(log)?;
            Some((run.started, run.stopped))
        };
        let (up_to_failure, _) = LOG.split_once("2026-12-24 13").unwrap();
        let first = (Some(time("10:00:00")), Some(time("11:00:00")));
        assert_eq!(runs(up_to_failure), Some(first));
        assert_eq!(runs(LOG), Some((Some(time("13:00:00")), None)));
        let end = "2026-12-24 14:00:00.000+0000: shutting down, reason=saved";
        assert_eq!(runs(end), Some((None, Some(time("14:00:00")))));
        assert_eq!(runs("nothing"), None);
    }

    #[test]
    fn a_start_that_failed_before_qemu_has_no_lines_of_an_earlier_run() {
        let failed = |time| format!("2026-12-24 {time}.000+0000: shutting down, reason=failed");
        let check = |log: &str| {
            let log = format!("{log}{}\n{}\n", failed("14:00:00"), failed("14:00:05"));
            for (from, to) in [("13:59:59", "14:00:00"), ("14:00:04", "14:00:05")] {
                let lines = part(&log, Some(time(from)), time(to));
                assert_eq!(lines, Some(vec![failed(to)]));
            }
        };
        check(&LOG.replace(
            "third",
            "2026-12-24 13:30:00.000+0000: shutting down, reason=crashed",
        ));
        // The host lost power.
        check(LOG);
        check("");
        // The earlier one is still found.
        let log = format!("{LOG}{}", failed("14:00:00"));
        let lines = part(&log, Some(time("12:00:00")), time("12:00:01")).unwrap();
        assert!(lines.contains(&"second".to_owned()));
    }

    #[test]
    fn secrets_for_the_guest_are_left_out() {
        let log = r"2026-12-24 12:00:00.000+0000: starting up libvirt version: 12.0.0
-kernel /boot/vmlinuz \
-append 'root=/dev/vda pass=it'\''s
second=line
third' \
-append quiet \
-smbios type=1,serial=X \
-smbios 'type=11,value=a b,value=c' \
-fw_cfg name=opt/x,string=abc \
-fw_cfg name=opt/x,file=/x \
qemu-system-x86_64: it's gone";
        let lines = part(log, None, time("12:00:01")).unwrap();
        let expected = [
            r"-kernel /boot/vmlinuz \",
            r"-append (left out) \",
            r"-append (left out) \",
            r"-smbios type=1,serial=X \",
            r"-smbios 'type=11,(left out)' \",
            r"-fw_cfg name=opt/x,string=(left out) \",
            r"-fw_cfg name=opt/x,file=/x \",
            "qemu-system-x86_64: it's gone",
        ];
        assert_eq!(lines[1..], expected);
        // A report does it again, for the logs of older versions.
        assert_eq!(without_secrets(&lines), lines);
    }

    #[test]
    fn what_the_user_passes_to_qemu_is_left_out() {
        let log = r#"2026-12-24 12:00:00.000+0000: starting up libvirt version: 12.0.0
LC_ALL=C \
PW='se'\''cret 1
secret=two' \
KEY=secret \
EMPTY='' \
/usr/bin/qemu-system-x86_64 \
-name guest=t,debug-threads=on \
-S \
-m size=65536k \
-nodefaults \
-no-shutdown \
-device '{"driver":"virtio-balloon-pci","id":"balloon0"}' \
-object 'secret,id=s,data=a
secret b' \
'-odd secret' \
-msg timestamp=on
2026-12-24 12:00:00.000+0000: Domain id=1 is tainted: custom-argv
A=b is wrong"#;
        let lines = part(log, None, time("12:00:01")).unwrap();
        let expected = [
            r"LC_ALL=C \",
            r"PW=(left out) \",
            r"KEY=(left out) \",
            r"EMPTY=(left out) \",
            r"/usr/bin/qemu-system-x86_64 \",
            r"-name guest=t,debug-threads=on \",
            r"-S \",
            r"-m size=65536k \",
            r"-nodefaults \",
            r"-no-shutdown \",
            r"-device (left out) \",
            r"-object (left out) \",
            r"(left out) \",
            r"-msg (left out)",
            "2026-12-24 12:00:00.000+0000: Domain id=1 is tainted: custom-argv",
            "A=b is wrong",
        ];
        assert_eq!(lines[1..], expected);
        assert_eq!(without_secrets(&lines), lines);
        // Older versions only copied the end.
        assert_eq!(without_secrets(&lines[11..]), lines[11..]);
        // Other VMs keep theirs.
        let log = log.replace("custom-argv", "high-privileges");
        let lines = part(&log, None, time("12:00:01")).unwrap();
        assert!(lines.contains(&"-msg timestamp=on".to_owned()));
    }

    #[test]
    fn a_silent_sound_output_is_noticed() {
        let check = |line: &str| has_no_sound(&["first".into(), line.into()]);
        assert!(check("audio: Could not create a backend for voice `dac'"));
        assert!(check("sdl: SDL_OpenAudioDevice failed"));
        assert!(!check(
            "-audiodev '{\"id\":\"audio1\",\"driver\":\"alsa\"}'"
        ));
    }

    #[test]
    fn a_run_that_is_gone_is_not_mixed_up_with_another() {
        assert_eq!(part(LOG, Some(time("12:30:00")), time("12:40:00")), None);
        assert_eq!(part(LOG, None, time("12:40:00")), None);
        assert_eq!(part(LOG, None, time("09:00:00")), None);
        assert_eq!(part("", None, time("09:00:00")), None);
    }

    #[test]
    fn a_run_without_its_start_still_counts() {
        let (_, cut) = LOG.split_once("LC_ALL").unwrap();
        let lines = part(cut, None, time("11:00:00")).unwrap();
        assert!(lines.contains(&"first".to_owned()));
        assert_eq!(part(cut, None, time("11:30:00")), None);
    }

    /// The script with another folder, and that folder.
    struct Logs(PathBuf);

    impl Logs {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vc-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("qemu")).unwrap();
            let place = "folder=/var/log/libvirt/qemu\n";
            assert!(SCRIPT.contains(place));
            let folder = format!("folder='{}'\n", root.join("qemu").display());
            let script = root.join("read-qemu-log");
            fs::write(&script, SCRIPT.replace(place, &folder)).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            Self(root)
        }

        fn add(&self, name: &str, text: &str) {
            fs::write(self.0.join("qemu").join(name), text).unwrap();
        }

        fn script(&self) -> PathBuf {
            self.0.join("read-qemu-log")
        }

        fn read(&self, names: &[&str]) -> HashMap<String, String> {
            // Runs it without a password.
            let names = names.iter().map(|&name| name.into()).collect();
            read_with(&mut Command::new("env"), &self.script(), names).unwrap()
        }
    }

    impl Drop for Logs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn one_call_reads_all_files_of_all_vms() {
        let logs = Logs::new("qemu-logs");
        logs.add("my vm.log.1", "oldest\n");
        logs.add("my vm.log.0", "old\nvm web\n");
        logs.add("my vm.log", "new\n no line break");
        logs.add("web.log", "other");
        logs.add("mail.log", "not asked for");
        let read = logs.read(&["my vm", "web", "missing", "../web", ".", ""]);
        assert_eq!(read.len(), 2);
        assert_eq!(
            read["my vm"].trim_end(),
            "oldest\nold\nvm web\nnew\n no line break"
        );
        assert_eq!(read["web"].trim_end(), "other");
    }

    #[test]
    fn only_the_end_of_a_long_log_is_read() {
        let logs = Logs::new("qemu-long");
        logs.add(
            "web.log",
            &format!("{}the end", "0123456789\n".repeat(1_000_000)),
        );
        let log = &logs.read(&["web"])["web"];
        assert!(log.len() <= 8_000_002, "{}", log.len());
        assert!(log.trim_end().ends_with("the end"));
    }

    #[test]
    fn the_script_only_reads_logs() {
        let logs = Logs::new("qemu-strict");
        let secret = logs.0.join("secret.log");
        fs::write(&secret, "secret").unwrap();
        symlink(&secret, logs.0.join("qemu/link.log")).unwrap();
        fs::create_dir(logs.0.join("qemu/folder.log")).unwrap();
        logs.add("web.log", "fine");
        let run = |names: &[&str]| {
            let output = Command::new(logs.script()).args(names).output().unwrap();
            (
                output.status.code(),
                String::from_utf8(output.stdout).unwrap(),
            )
        };
        for bad in ["../secret", "/etc/passwd", ".hidden", "", "a\nb", "a/b"] {
            assert_eq!(run(&["web", bad]), (Some(2), String::new()), "{bad:?}");
        }
        assert_eq!(run(&[]).0, Some(2));
        let (code, text) = run(&["link", "folder", "web"]);
        assert_eq!(code, Some(0));
        assert!(!text.contains("secret"), "{text}");
        assert!(text.contains(" fine"));
    }

    #[test]
    fn a_closed_password_dialog_is_explained() {
        let logs = Logs::new("qemu-refused");
        let pkexec = logs.0.join("pkexec");
        fs::write(&pkexec, "#!/bin/sh\nexit 126\n").unwrap();
        fs::set_permissions(&pkexec, fs::Permissions::from_mode(0o755)).unwrap();
        let result = read_with(
            &mut Command::new(pkexec),
            &logs.script(),
            vec!["web".into()],
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::AccessDenied);
    }
}
