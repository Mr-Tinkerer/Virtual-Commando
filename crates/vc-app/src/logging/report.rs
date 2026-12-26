// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The text of Save Report (planning/07-logging.md, section 6). It is made from
//! the log of one session alone, so it works for earlier ones too. It is in
//! English, because it is for bug reports.

use std::fmt::Write;
use std::sync::Arc;

use tracing::Level;
use virtual_commando_libvirt::crash_report::{Crash, Dump, Search};

use super::file::{End, SESSION_ENDED};
use super::private::{Owner, Private};
use super::record::{Record, Time};
use super::view::{self, Kind, Outcome};

/// How many steps to repeat at the top.
const STEPS: usize = 20;

pub fn file_name(created: Time) -> String {
    format!("report-{}.txt", created.for_file_name())
}

/// Starts a run in its log.
fn is_start(record: &Record) -> bool {
    record.area == "app" && record.message == "started"
}

/// The number that the process of the app had. Old logs do not have it.
pub fn process_id(records: &[Arc<Record>]) -> Option<u32> {
    let start = records.iter().find(|record| is_start(record))?;
    start.field("pid")?.parse().ok()
}

/// `folders` are the names of the folders in the sidebar. `crash` is what the
/// system has of a session that did not end properly, if it was asked.
pub fn text(
    records: &[Arc<Record>],
    folders: &[String],
    hides_private: bool,
    created: Time,
    end: End,
    crash: Option<&Search>,
) -> String {
    let crash = crash.map(crash_lines).unwrap_or_default();
    if !hides_private {
        return write(records, false, created, end, &crash);
    }
    let mut private = Private::new(
        Owner::this(),
        records.iter().map(|record| &**record),
        folders,
    );
    let records: Vec<_> = records
        .iter()
        .map(|record| Arc::new(private.hide(record)))
        .collect();
    let crash: Vec<_> = crash.iter().map(|line| private.hide_text(line)).collect();
    write(&records, true, created, end, &crash)
}

/// The stack has paths of programs that were built at home, for example.
fn crash_lines(search: &Search) -> Vec<String> {
    let crash = match search {
        Search::Found(crash) => crash,
        Search::Nothing => {
            return vec!["none found (systemd has none, or has already deleted it)".into()];
        }
        Search::NotInstalled => {
            return vec!["none found (this system has no systemd-coredump)".into()];
        }
        Search::TooSlow => return vec!["not known (systemd did not answer in time)".into()],
        Search::Failed(why) => {
            let mut lines = vec!["not known".to_owned()];
            lines.extend(why.lines().map(Into::into));
            return lines;
        }
    };
    let Crash {
        signal,
        time,
        package,
        stack,
        dump,
        ..
    } = crash;
    let size_of = |size: &Option<String>| {
        size.as_ref()
            .map_or_else(String::new, |size| format!(" ({size} compressed)"))
    };
    let mut lines = vec![format!("signal: {signal}"), format!("time: {time}")];
    lines.extend(package.iter().map(|package| format!("package: {package}")));
    lines.push(format!(
        "memory dump: {}",
        match dump {
            Dump::Kept {
                is_cut: false,
                size,
            } => format!("kept by the system{}", size_of(size)),
            Dump::Kept { is_cut: true, size } => {
                format!("only the start was kept by the system{}", size_of(size))
            }
            Dump::Deleted => "already deleted by the system".into(),
            Dump::NotReadable => "not readable".into(),
            Dump::NotKept => "not kept by the system".into(),
        }
    ));
    lines.push(String::new());
    if stack.is_empty() {
        lines.push("The system has no stack of it.".into());
    }
    lines.extend(stack.iter().cloned());
    lines
}

fn write(
    records: &[Arc<Record>],
    hides_private: bool,
    created: Time,
    end: End,
    crash: &[String],
) -> String {
    let mut text = String::from("Virtual Commando report\n");
    let _ = writeln!(text, "Created: {created}");
    let _ = writeln!(
        text,
        "Private details: {}",
        if hides_private {
            "replaced with stand-ins"
        } else {
            "included"
        }
    );
    let _ = writeln!(text, "End of the session: {}", how_it_ended(records, end));

    if !crash.is_empty() {
        heading(&mut text, "Crash report of the system");
        for line in crash {
            let _ = writeln!(text, "{line}");
        }
    }

    if let Some(start) = records.iter().find(|record| is_start(record)) {
        heading(&mut text, "System");
        write_fields(&mut text, start);
        let connected = records
            .iter()
            .filter(|record| record.message == "connected");
        for connected in connected {
            write_fields(&mut text, connected);
        }
    }

    let problem = records
        .iter()
        .rposition(|record| record.level == Level::ERROR);
    let problem = problem.or_else(|| records.iter().rposition(|record| view::is_problem(record)));
    if let Some(at) = problem {
        let record = &records[at];
        heading(&mut text, "Last problem");
        text.push_str(&record.to_string());
        heading(&mut text, "Steps before it");
        write_steps(&mut text, &records[..=at]);
        if let Some(vm) = vm_of(records, at) {
            heading(&mut text, "The virtual machine");
            let about_vm = |record: &&Arc<Record>| {
                record.field("vm") == Some(vm)
                    && ["VM found", "VM hardware", "state changed"]
                        .contains(&record.message.as_str())
            };
            // Only the last few, because it can have started a hundred times.
            let mut last: Vec<_> = records.iter().filter(about_vm).rev().take(10).collect();
            last.reverse();
            for record in last {
                text.push_str(&record.to_string());
            }
        }
    }

    let mut checks = records
        .iter()
        .filter(|record| record.message == "checked")
        .peekable();
    if checks.peek().is_some() {
        heading(&mut text, "Checks of this computer");
        for check in checks {
            text.push_str(&check.to_string());
        }
    }

    heading(&mut text, "Whole log of the session");
    for record in records {
        text.push_str(&record.to_string());
    }
    text
}

fn how_it_ended(records: &[Arc<Record>], end: End) -> String {
    let last = records.last();
    match end {
        End::StillRunning => "it was still running".into(),
        End::Proper => last
            .filter(|last| last.message == SESSION_ENDED)
            .map_or_else(|| SESSION_ENDED.into(), |last| last.text()),
        End::Missing => {
            let time = last.map_or("the start".into(), |last| last.time.to_string());
            format!("it did not end properly, and the log stops after {time}")
        }
    }
}

fn heading(text: &mut String, heading: &str) {
    let _ = writeln!(text, "\n=== {heading} ===");
}

fn write_fields(text: &mut String, record: &Record) {
    for (key, value) in &record.fields {
        let _ = writeln!(text, "{key}: {value}");
    }
}

fn write_steps(text: &mut String, records: &[Arc<Record>]) {
    let mut steps: Vec<_> = view::rows(records, &view::Filter::default())
        .into_iter()
        .filter(|row| matches!(row.kind, Kind::Step { .. }))
        .collect();
    let steps = steps.split_off(steps.len().saturating_sub(STEPS));
    if steps.is_empty() {
        text.push_str("none\n");
    }
    for step in steps {
        let number = step.record.step.map(|step| step.to_string());
        let result = match step.kind {
            Kind::Step {
                outcome: Outcome::Failed { ms },
                ..
            } => format!(" -> failed after {ms} ms"),
            Kind::Step {
                outcome: Outcome::Done { ms },
                ..
            } => format!(" -> done after {ms} ms"),
            Kind::Step {
                outcome: Outcome::Unfinished,
                ..
            } => " -> not finished".into(),
            _ => String::new(),
        };
        let _ = writeln!(
            text,
            "{} {} {}{result}",
            step.record.time,
            number.unwrap_or_default(),
            step.record.text()
        );
    }
}

/// The VM that a problem is about.
fn vm_of(records: &[Arc<Record>], problem: usize) -> Option<&str> {
    let record = &records[problem];
    record.field("vm").or_else(|| {
        let step = record.step?.step;
        records
            .iter()
            .filter(|other| other.step.is_some_and(|other| other.step == step))
            .find_map(|other| other.field("vm"))
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use virtual_commando_libvirt::crash_report::Coredumpctl;

    use super::*;

    const LOG: &str = r#"2026-12-24T10:00:00.000Z INFO  - app: started version=0.1.0 system=Arch
2026-12-24T10:00:00.100Z DEBUG - libvirt: VM found vm=my-secret os=http://microsoft.com/win/11
2026-12-24T10:00:00.100Z DEBUG - libvirt: network found name=hidden-net kind=nat
2026-12-24T10:00:00.200Z INFO  - first_run: checked status=Ok name="libvirt service" detail="libvirtd is running"
2026-12-24T10:00:02.000Z INFO  #1 step: Start action=vm.start vm=my-secret
2026-12-24T10:00:03.400Z ERROR #1 libvirt: call failed name=start
    network 'hidden-net' is not active
2026-12-24T10:00:03.500Z INFO  - qemu: log unlocked vm=my-secret file=my-secret.log lines=1
    QEMU says no to my-secret
2026-12-24T10:00:05.000Z DEBUG - app: the last line
"#;

    fn report(hides_private: bool) -> String {
        report_of(LOG, hides_private, End::Missing)
    }

    fn report_of(log: &str, hides_private: bool, end: End) -> String {
        let records = Record::parse_all(log);
        let records: Vec<_> = records.into_iter().map(Arc::new).collect();
        text(&records, &[], hides_private, Time(0), end, None)
    }

    #[test]
    fn it_has_everything_of_the_session() {
        let report = report(false);
        assert!(report.ends_with(LOG));
        assert!(report.contains("Created: 1970-01-01T00:00:00.000Z"));
        assert_eq!(file_name(Time(0)), "report-1970-01-01T00-00-00Z.txt");
        assert!(report.contains("system: Arch"));
        assert!(report.contains("-> failed after 1400 ms"));
        let (_, vm) = report.split_once("=== The virtual machine").unwrap();
        assert!(vm.split("===").nth(1).unwrap().contains("VM found"));
    }

    #[test]
    fn it_says_how_the_session_ended() {
        let end = |log: &str, end| {
            let report = report_of(log, true, end);
            let line = report
                .lines()
                .find_map(|line| line.strip_prefix("End of the session: "));
            line.unwrap().to_owned()
        };
        assert_eq!(
            end(LOG, End::Missing),
            "it did not end properly, and the log stops after 2026-12-24T10:00:05.000Z"
        );
        assert_eq!(end(LOG, End::StillRunning), "it was still running");
        let last = "session ended by=compositor reason=\"Lost connection\"";
        let log = format!("{LOG}2026-12-24T10:00:06.000Z INFO  - app: {last}\n");
        assert_eq!(end(&log, End::Proper), last);
    }

    #[test]
    fn it_has_the_crash_report_of_the_system() {
        let log = LOG.replace("version=0.1.0", "version=0.1.0 pid=4242");
        let records = Record::parse_all(&log);
        let records: Vec<_> = records.into_iter().map(Arc::new).collect();
        assert_eq!(process_id(&records), Some(4242));
        let report =
            |search: &Search| text(&records, &[], true, Time(0), End::Missing, Some(search));
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vc-libvirt/tests/coredumpctl.sh"
        );
        let tool = Coredumpctl::new(script, Duration::from_secs(30));
        let found = report(&tool.find(4242, records[0].time, None));
        for line in [
            "=== Crash report of the system ===",
            "signal: 11 (SEGV)",
            "time: 2026-12-24T10:00:05.000Z",
            "package: virtual-commando/0.1.0-1",
            "memory dump: kept by the system (20.3M compressed)",
            "Module libgtk-4.so.1 from rpm gtk4-4.22.1-1.fc44.x86_64",
            "#1  0x000055555555528f main (virtual-commando + 0x128f)",
        ] {
            assert!(found.lines().any(|found| found == line), "{line}: {found}");
        }
        for private in ["libodd", "sam", "b0eb5a", "aae193", "1000.slice"] {
            assert!(!found.contains(private), "{private}: {found}");
        }
        // What coredumpctl says when a dump is gone.
        let file = "/var/lib/systemd/coredump/core.virtual-command.1000.b0eb5a5e52e04821b64e010fd9d9d5ae.4242.zst";
        let gone = format!("Cannot access \"{file}\": No such file or directory");
        let gone = report(&Search::Failed(gone));
        assert!(gone.contains("No such file or directory"));
        assert!(!gone.contains("b0eb5a"), "{gone}");
        assert!(report(&Search::Nothing).contains("none found (systemd has none"));
        assert!(report(&Search::NotInstalled).contains("no systemd-coredump"));
    }

    #[test]
    fn private_names_are_nowhere() {
        let report = report(true);
        assert!(
            !report.contains("secret") && !report.contains("hidden"),
            "{report}"
        );
        assert!(report.contains("network 'nat-1' is not active"));
        assert!(report.contains("QEMU says no to win11-1"));
        assert!(report.contains("name=\"libvirt service\" detail=\"libvirtd is running\""));
        assert!(report.contains("the last line"));
    }
}
