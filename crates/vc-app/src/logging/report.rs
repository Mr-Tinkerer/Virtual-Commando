// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The text of Save Report (planning/07-logging.md, section 6). It is made from
//! the log of one session alone, so it works for earlier ones too. It is in
//! English, because it is for bug reports.

use std::fmt::Write;
use std::sync::Arc;

use tracing::Level;

use super::file::{End, SESSION_ENDED};
use super::private::{Owner, Private};
use super::record::{Record, Time};
use super::view::{self, Kind, Outcome};

/// How many steps to repeat at the top.
const STEPS: usize = 20;

pub fn file_name(created: Time) -> String {
    format!("report-{}.txt", created.for_file_name())
}

/// `folders` are the names of the folders in the sidebar.
pub fn text(
    records: &[Arc<Record>],
    folders: &[String],
    hides_private: bool,
    created: Time,
    end: End,
) -> String {
    if !hides_private {
        return write(records, false, created, end);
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
    write(&records, true, created, end)
}

fn write(records: &[Arc<Record>], hides_private: bool, created: Time, end: End) -> String {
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

    let is_app = |record: &&Arc<Record>| record.area == "app" && record.message == "started";
    if let Some(start) = records.iter().find(is_app) {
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
        text(&records, &[], hides_private, Time(0), end)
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
