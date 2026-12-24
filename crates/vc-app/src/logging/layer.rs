// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Turns what `tracing` reports into records, and gives them the number of the
//! step that they belong to (planning/07-logging.md, section 3).

use std::fmt::{Debug, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::{LookupSpan, Registry, SpanRef};

use super::file::Log;
use super::record::{Record, StepId};

/// What the targets of our own code start with.
const OURS: &str = "virtual_commando";

pub struct Collector {
    log: Arc<Log>,
}

impl Collector {
    pub fn new(log: Arc<Log>) -> Self {
        Self { log }
    }
}

/// How many side steps a step has so far.
struct Parts(AtomicU64);

impl<S> Layer<S> for Collector
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let Some(span) = context.span(id) else { return };
        match span.name() {
            "step" => {
                let mut fields = Fields::default();
                attributes.record(&mut fields);
                let number = fields.values.iter().find(|(name, _)| name == "n");
                if let Some(step) = number.and_then(|(_, number)| number.parse().ok()) {
                    let mut extensions = span.extensions_mut();
                    extensions.insert(StepId { step, part: None });
                    extensions.insert(Parts(AtomicU64::new(0)));
                }
            }
            "part" => {
                let Some(outer) = span.parent().and_then(|parent| step_of(&parent)) else {
                    return;
                };
                // There is only one level.
                let part = outer.part.or_else(|| {
                    let step = span.scope().find(|span| span.name() == "step")?;
                    let extensions = step.extensions();
                    let parts = extensions.get::<Parts>()?;
                    Some(parts.0.fetch_add(1, Ordering::Relaxed) + 1)
                });
                span.extensions_mut().insert(StepId { part, ..outer });
            }
            _ => {}
        }
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let metadata = event.metadata();
        let is_ours = metadata.target().starts_with(OURS);
        let is_wanted = if is_ours {
            self.log.wants(*metadata.level())
        } else {
            *metadata.level() <= Level::WARN
        };
        if !is_wanted {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let step = context.event_span(event).and_then(|span| step_of(&span));
        let area = fields.area.as_deref();
        let area = area.unwrap_or_else(|| area_of(metadata.target()));
        let mut record = Record::new(*metadata.level(), step, area, &fields.message);
        record.fields = fields.values;
        self.log.add(record);
    }
}

fn step_of<'a, S: LookupSpan<'a>>(span: &SpanRef<'a, S>) -> Option<StepId> {
    span.scope()
        .find_map(|span| span.extensions().get::<StepId>().copied())
}

/// The step that the code runs in.
pub fn current_step() -> Option<StepId> {
    step_in(&tracing::Span::current())
}

pub fn step_in(span: &tracing::Span) -> Option<StepId> {
    span.with_subscriber(|(id, subscriber)| {
        let span = subscriber.downcast_ref::<Registry>()?.span(id)?;
        step_of(&span)
    })?
}

/// `virtual_commando::editor::form` is "editor".
fn area_of(target: &str) -> &str {
    let mut parts = target.split("::");
    match (parts.next(), parts.next()) {
        (Some("virtual_commando"), part) => part.unwrap_or("app"),
        (Some("virtual_commando_libvirt"), _) => "libvirt",
        (Some("virtual_commando_console"), _) => "console",
        (Some("virtual_commando_core"), part) => part.unwrap_or("app"),
        (part, _) => part.unwrap_or(target),
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    /// GLib's messages say themselves what they are about.
    area: Option<String>,
    values: Vec<(String, String)>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message = value.into(),
            "area" => self.area = Some(value.into()),
            name => self.values.push((name.into(), value.into())),
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let mut text = String::new();
        // It only fails if the value says so.
        let _ = write!(text, "{value:?}");
        self.record_str(field, &text);
    }
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::prelude::*;

    use super::*;

    fn records(run: impl FnOnce()) -> Vec<String> {
        let log = Log::new();
        let subscriber = tracing_subscriber::registry().with(Collector::new(Arc::clone(&log)));
        tracing::subscriber::with_default(subscriber, run);
        let line = |record: &Record| {
            let step = record.step.map_or("-".into(), |step| step.to_string());
            format!("{} {step} {}: {}", record.level, record.area, record.text())
        };
        let records = log.since(0);
        records.iter().map(|(_, record)| line(record)).collect()
    }

    #[test]
    fn records_have_the_number_of_their_step() {
        let lines = records(|| {
            let step = tracing::error_span!("step", n = 7);
            let other = tracing::error_span!("step", n = 8);
            step.in_scope(|| {
                assert_eq!(current_step().unwrap().to_string(), "#7");
                tracing::info!(vm = "my vm", ms = 12, missing = None::<&str>, "whole");
                let part = || tracing::error_span!("part", title = "x");
                part().in_scope(|| {
                    tracing::warn!("first");
                    part().in_scope(|| tracing::warn!("still first"));
                });
                part().in_scope(|| tracing::warn!("second"));
            });
            // From another thread, for example.
            tracing::info!(parent: &other, "other");
            tracing::info!("none");
        });
        let area = "logging";
        assert_eq!(
            lines,
            [
                format!("INFO #7 {area}: whole vm=\"my vm\" ms=12"),
                format!("WARN #7.1 {area}: first"),
                format!("WARN #7.1 {area}: still first"),
                format!("WARN #7.2 {area}: second"),
                format!("INFO #8 {area}: other"),
                format!("INFO - {area}: none"),
            ]
        );
    }

    #[test]
    fn details_of_other_code_are_left_out() {
        let lines = records(|| {
            tracing::info!(target: "glib", area = "Gtk", "chatty");
            tracing::warn!(target: "glib", area = "Gtk", "odd");
            tracing::debug!(target: "virtual_commando_libvirt::sync", "ours");
            tracing::trace!("too much");
        });
        assert_eq!(lines, ["WARN - Gtk: odd", "DEBUG - libvirt: ours"]);
    }
}
