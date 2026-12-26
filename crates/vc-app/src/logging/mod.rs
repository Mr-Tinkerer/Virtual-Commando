// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Where log messages go (planning/07-logging.md):
//!
//! - the terminal when there is one, otherwise the journal. `RUST_LOG` picks
//!   what they get.
//! - our own log, for the Logs page and the file of this run.

mod display;
mod file;
mod layer;
mod output;
pub mod private;
mod record;
pub mod report;
pub mod steps;
pub mod view;

use std::backtrace::Backtrace;
use std::panic;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gtk::glib;
use tracing::Level;
use tracing_subscriber::prelude::*;

use display::LastMessage;
#[cfg(test)]
pub use file::Limits;
pub use file::{
    End, Found, GONE, LOCKED, Log, Run, SESSION_ENDED, Unclean, Unlocked, end_of, is_locked, runs,
    start_of,
};
use layer::Collector;
pub use record::Record;
use virtual_commando_console::unread_protocol_error;

/// How long the end of the app can wait for the disk.
const PATIENCE: Duration = Duration::from_secs(1);

static LOG: OnceLock<Arc<Log>> = OnceLock::new();

/// The log of this run.
pub fn log() -> &'static Arc<Log> {
    LOG.get_or_init(Log::new)
}

/// Call this once, before anything can go wrong.
pub fn init() {
    tracing_subscriber::registry()
        .with(output::layer())
        .with(Collector::new(Arc::clone(log())))
        .init();
    follow_glib();
    follow_panics();
}

/// What puts records into our log, for the tests.
#[cfg(test)]
pub fn collector() -> Collector {
    Collector::new(Arc::clone(log()))
}

/// Where the files are.
pub fn folder() -> PathBuf {
    glib::user_state_dir().join("virtual-commando/logs")
}

/// Starts the file of this run. The answer is the last run if it did not end
/// properly.
pub fn open() -> async_channel::Receiver<Option<Unclean>> {
    log().open(folder(), file::Limits::default())
}

/// Writes the last line. `by` is what ended the app.
pub fn end(by: &str) {
    end_because(by, None);
}

fn end_because(by: &str, reason: Option<&str>) {
    let mut record = Record::new(Level::INFO, None, "app", SESSION_ENDED);
    record.set_field("by", by.into());
    if let Some(reason) = reason {
        record.set_field("reason", reason.into());
    }
    log().end(record, PATIENCE);
}

/// The last chance to write anything, because GTK ends the app after this.
fn end_by_gtk(area: &str, message: &str, kind: LastMessage) {
    let error = match kind {
        LastMessage::Gone(by) => match unread_protocol_error() {
            None => {
                tracing::info!(target: "glib", area, "{message}");
                return end_because(by, Some(display::reason(message)));
            }
            error => error,
        },
        LastMessage::Failed => None,
    };
    // Without the last line, so that it counts as a crash.
    if let Some(error) = error {
        tracing::error!(target: "glib", area, "{error}");
    }
    tracing::error!(target: "glib", area, "{message}");
    log().flush(PATIENCE);
}

/// GLib and GTK print their messages themselves otherwise.
fn follow_glib() {
    glib::log_set_writer_func(|level, fields| {
        let text = |key: &str| {
            let field = fields.iter().find(|field| field.key() == key);
            field
                .and_then(|field| field.value_str())
                .unwrap_or_default()
        };
        let (area, message) = (text("GLIB_DOMAIN"), text("MESSAGE"));
        let area = if area.is_empty() { "glib" } else { area };
        if let Some(kind) = display::last_message(area, message) {
            end_by_gtk(area, message, kind);
            return glib::LogWriterOutput::Handled;
        }
        if display::is_protocol_error(area, message) {
            tracing::error!(target: "glib", area, "{message}");
            return glib::LogWriterOutput::Handled;
        }
        match level {
            glib::LogLevel::Error => {
                tracing::error!(target: "glib", area, "{message}");
                // GLib ends the app after this.
                log().flush(PATIENCE);
            }
            glib::LogLevel::Critical => {
                tracing::warn!(target: "glib", area, critical = true, "{message}");
            }
            glib::LogLevel::Warning => tracing::warn!(target: "glib", area, "{message}"),
            glib::LogLevel::Message => tracing::info!(target: "glib", area, "{message}"),
            glib::LogLevel::Info | glib::LogLevel::Debug => {
                tracing::debug!(target: "glib", area, "{message}");
            }
        }
        glib::LogWriterOutput::Handled
    });
}

fn follow_panics() {
    panic::set_hook(Box::new(|panic| {
        let message = panic.payload_as_str().unwrap_or("no message");
        let place = panic.location().map(ToString::to_string);
        let thread = std::thread::current();
        tracing::error!(
            target: "virtual_commando::app",
            place,
            thread = thread.name(),
            "panic: {message}\n{}",
            Backtrace::force_capture()
        );
        log().flush(PATIENCE);
    }));
}
