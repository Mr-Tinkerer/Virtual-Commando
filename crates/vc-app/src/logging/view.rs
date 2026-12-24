// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Which rows the Logs page shows for the records of one run.

use std::collections::HashMap;
use std::sync::Arc;

use tracing::Level;

use super::file::{GONE, LOCKED, QEMU, UNLOCKED};
use super::record::{Record, Time};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Steps, state changes and problems.
    #[default]
    Steps,
    /// Only warnings and errors.
    Problems,
    /// Every line in order.
    Everything,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub mode: Mode,
    /// The name of a VM.
    pub vm: Option<String>,
    pub text: String,
    /// The steps that the user opened or closed.
    pub open: HashMap<u64, bool>,
}

/// How a step ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There is nothing about it but its first line.
    Unknown,
    Done {
        ms: i64,
    },
    Failed {
        ms: i64,
    },
    /// Something in it has not ended, or the app ended first.
    Unfinished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Step {
        outcome: Outcome,
        is_open: bool,
    },
    /// Something that happened by itself.
    Event,
    /// Belongs to the open step above it.
    Detail,
    /// One of all lines.
    Line,
    /// What QEMU wrote, or a placeholder for it.
    Qemu,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub kind: Kind,
    pub record: Arc<Record>,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && (Arc::ptr_eq(&self.record, &other.record) || self.record == other.record)
    }
}

pub fn is_problem(record: &Record) -> bool {
    record.level <= Level::WARN
}

pub fn is_step(record: &Record) -> bool {
    record.area == "step" && record.step.is_some_and(|step| step.part.is_none())
}

/// Whether it stands for QEMU's own log.
pub fn is_qemu_log(record: &Record) -> bool {
    record.area == QEMU && (["log", LOCKED, UNLOCKED, GONE].contains(&record.message.as_str()))
}

/// `text` has to be in lower case.
fn has_text(record: &Record, text: &str) -> bool {
    let is_in = |other: &str| other.to_lowercase().contains(text);
    is_in(&record.message)
        || is_in(&record.area)
        || record.fields.iter().any(|(_, value)| is_in(value))
        || record.lines.iter().any(|line| is_in(line))
}

fn is_about(record: &Record, vm: &str) -> bool {
    record.field("vm") == Some(vm)
}

/// The names of all VMs in the log.
pub fn vms(records: &[Arc<Record>]) -> Vec<String> {
    let names = records.iter().filter_map(|record| record.field("vm"));
    let mut names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().map(str::to_owned).collect()
}

pub fn rows(records: &[Arc<Record>], filter: &Filter) -> Vec<Row> {
    let text = filter.text.trim().to_lowercase();
    let fits = |record: &Record| {
        filter.vm.as_deref().is_none_or(|vm| is_about(record, vm))
            && (text.is_empty() || has_text(record, &text))
    };
    let row = |kind, record: &Arc<Record>| Row {
        kind,
        record: Arc::clone(record),
    };
    let line = |record: &Arc<Record>| {
        let is_qemu = is_qemu_log(record);
        row(if is_qemu { Kind::Qemu } else { Kind::Line }, record)
    };
    match filter.mode {
        Mode::Everything => records
            .iter()
            .filter(|record| fits(record))
            .map(line)
            .collect(),
        Mode::Problems => {
            let records = records.iter();
            let records = records.filter(|record| is_problem(record) || is_qemu_log(record));
            records.filter(|record| fits(record)).map(line).collect()
        }
        Mode::Steps => {
            // The lines of a step can be between those of others.
            let mut steps: HashMap<u64, Vec<&Arc<Record>>> = HashMap::new();
            for record in records {
                if let Some(step) = record.step {
                    steps.entry(step.step).or_default().push(record);
                }
            }
            let mut rows = Vec::new();
            for record in records {
                let Some(step) = record.step else {
                    if is_qemu_log(record) && fits(record) {
                        rows.push(row(Kind::Qemu, record));
                    } else if record.level <= Level::INFO && fits(record) {
                        rows.push(row(Kind::Event, record));
                    }
                    continue;
                };
                if !is_step(record) {
                    continue;
                }
                let lines = &steps[&step.step];
                // One line can be about the VM, and another have the text.
                let vm = filter.vm.as_deref();
                let fits = vm.is_none_or(|vm| lines.iter().any(|line| is_about(line, vm)))
                    && (text.is_empty() || lines.iter().any(|line| has_text(line, &text)));
                if !fits {
                    continue;
                }
                let outcome = outcome(lines);
                let has_failed = matches!(outcome, Outcome::Failed { .. });
                let is_open = filter.open.get(&step.step).copied();
                let is_open = is_open.unwrap_or(has_failed || !text.is_empty());
                rows.push(row(Kind::Step { outcome, is_open }, record));
                for detail in lines.iter().filter(|line| !Arc::ptr_eq(line, record)) {
                    if is_qemu_log(detail) {
                        rows.push(row(Kind::Qemu, detail));
                    } else if is_open {
                        rows.push(row(Kind::Detail, detail));
                    }
                }
            }
            rows
        }
    }
}

fn outcome(lines: &[&Arc<Record>]) -> Outcome {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Outcome::Unknown;
    };
    let ms = last.time.0 - first.time.0;
    if lines.iter().any(|line| line.level == Level::ERROR) {
        Outcome::Failed { ms }
    } else if is_unfinished(lines) {
        Outcome::Unfinished
    } else if lines.len() > 1 {
        Outcome::Done { ms }
    } else {
        Outcome::Unknown
    }
}

/// Calls, programs and jobs log when they start and when they end.
fn is_unfinished(lines: &[&Arc<Record>]) -> bool {
    let mut open: usize = 0;
    for line in lines {
        match line.message.as_str() {
            "call" | "program started" | "job started" => open += 1,
            "call finished" | "call failed" | "call cancelled" | "program ended"
            | "program failed" | "job finished" | "job failed" | "job cancelled" => {
                open = open.saturating_sub(1);
            }
            _ => {}
        }
    }
    open > 0
}

/// QEMU's words without the long command line that libvirt writes before them.
pub fn without_command(lines: &[String]) -> &[String] {
    let last = lines.iter().rposition(|line| line.ends_with('\\'));
    // The last line of the command has no backslash.
    last.and_then(|last| lines.get(last + 2..)).unwrap_or(lines)
}

/// A step and those before it, up to `count`, for the error dialog and the
/// report. The newest is the last.
pub fn steps_until(records: &[Arc<Record>], step: u64, count: usize) -> Vec<Row> {
    let until = records
        .iter()
        .rposition(|record| record.step.is_some_and(|other| other.step == step));
    let records = &records[..until.map_or(0, |until| until + 1)];
    let all = rows(records, &Filter::default());
    let mut steps: Vec<_> = all
        .into_iter()
        .filter(|row| {
            matches!(row.kind, Kind::Step { .. })
                && row.record.step.is_some_and(|other| other.step <= step)
        })
        .collect();
    steps.split_off(steps.len().saturating_sub(count))
}

/// The time in the zone of the user.
pub fn local_time(time: Time, format: &str) -> String {
    gtk::glib::DateTime::from_unix_local(time.0.div_euclid(1000))
        .and_then(|local| local.format(format))
        .map(Into::into)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
2026-12-24T10:00:00.000Z INFO  - app: started version=1
2026-12-24T10:00:00.100Z DEBUG - libvirt: VM found vm=web
2026-12-24T10:00:01.000Z INFO  #1 step: Open a tab action=app.open-tab vm=web
2026-12-24T10:00:02.000Z INFO  #2 step: Start action=vm.start vm=web
2026-12-24T10:00:02.500Z INFO  #3 step: Pause action=vm.pause vm=mail
2026-12-24T10:00:03.000Z DEBUG #2 libvirt: call name=start
2026-12-24T10:00:03.400Z ERROR #2 libvirt: call failed name=start
    Network default is off
2026-12-24T10:00:03.400Z INFO  #2 qemu: log locked vm=web
2026-12-24T10:00:03.500Z DEBUG #3 libvirt: call finished name=pause
2026-12-24T10:00:09.000Z WARN  - Gtk: odd
2026-12-24T10:00:10.000Z INFO  - qemu: log locked vm=mail
";

    fn records() -> Vec<Arc<Record>> {
        let records = Record::parse_all(LOG);
        records.into_iter().map(Arc::new).collect()
    }

    fn shown(filter: &Filter) -> Vec<String> {
        let rows = rows(&records(), filter);
        let text = |row: &Row| {
            let mark = match &row.kind {
                Kind::Step { outcome, .. } => match outcome {
                    Outcome::Unknown => "step ? ".into(),
                    Outcome::Unfinished => "open ".into(),
                    Outcome::Done { ms } => format!("step {ms} "),
                    Outcome::Failed { ms } => format!("failed {ms} "),
                },
                Kind::Event => "event ".into(),
                Kind::Detail => "- ".into(),
                Kind::Line => "line ".into(),
                Kind::Qemu => "qemu ".into(),
            };
            format!("{mark}{}", row.record.message)
        };
        rows.iter().map(text).collect()
    }

    #[test]
    fn failed_steps_are_open_and_locked_logs_always_show() {
        assert_eq!(
            shown(&Filter::default()),
            [
                "event started",
                "step ? Open a tab",
                "failed 1400 Start",
                "- call",
                "- call failed",
                "qemu log locked",
                "step 1000 Pause",
                "event odd",
                "qemu log locked",
            ]
        );
        let closed = Filter {
            open: HashMap::from([(2, false), (3, true)]),
            ..Filter::default()
        };
        let shown = shown(&closed);
        assert!(!shown.contains(&"- call failed".into()));
        assert!(shown.contains(&"- call finished".into()));
    }

    #[test]
    fn the_search_finds_closed_lines() {
        let filter = |vm: Option<&str>, text: &str| Filter {
            vm: vm.map(Into::into),
            text: text.into(),
            ..Filter::default()
        };
        assert_eq!(
            shown(&filter(None, "PAUSE")).first().unwrap(),
            "step 1000 Pause"
        );
        assert_eq!(
            shown(&filter(Some("mail"), "")),
            ["step 1000 Pause", "qemu log locked"]
        );
        assert_eq!(
            shown(&filter(Some("web"), "network DEFAULT"))[0],
            "failed 1400 Start"
        );
        assert!(shown(&filter(Some("mail"), "network")).is_empty());
        assert_eq!(vms(&records()), ["mail", "web"]);
    }

    #[test]
    fn the_other_views_have_single_lines() {
        let filter = |mode| Filter {
            mode,
            ..Filter::default()
        };
        assert_eq!(shown(&filter(Mode::Everything)).len(), records().len());
        assert_eq!(
            shown(&filter(Mode::Problems)),
            [
                "line call failed",
                "qemu log locked",
                "line odd",
                "qemu log locked"
            ]
        );
    }

    #[test]
    fn a_step_that_still_waits_is_not_done() {
        let (log, _) = LOG.split_once("2026-12-24T10:00:03.400Z").unwrap();
        let records: Vec<_> = Record::parse_all(log).into_iter().map(Arc::new).collect();
        let rows = rows(&records, &Filter::default());
        let start = rows.iter().find(|row| row.record.message == "Start");
        let kind = &start.unwrap().kind;
        assert!(matches!(
            kind,
            Kind::Step {
                outcome: Outcome::Unfinished,
                ..
            }
        ));
    }

    #[test]
    fn the_steps_before_a_problem() {
        let titles = |step, count| {
            let steps = steps_until(&records(), step, count);
            let titles = steps.iter().map(|row| row.record.message.clone());
            titles.collect::<Vec<_>>()
        };
        assert_eq!(titles(2, 3), ["Open a tab", "Start"]);
        assert_eq!(titles(3, 1), ["Pause"]);
        assert!(titles(9, 3).is_empty());
    }

    #[test]
    fn the_command_line_of_qemu_is_left_out() {
        let lines: Vec<String> = ["starting up", "A=b \\", "qemu \\", "-x", "bad", "end"]
            .map(Into::into)
            .into();
        assert_eq!(without_command(&lines), ["bad", "end"]);
        assert_eq!(without_command(&lines[4..]).len(), 2);
    }
}
