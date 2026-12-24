// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The terminal when there is one, otherwise the journal. `RUST_LOG` overrides
//! the default filter.

use std::fs::File;
use std::io::{self, IsTerminal};
use std::os::fd::AsFd;
use std::os::unix::fs::FileTypeExt;

use tracing::Subscriber;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{EnvFilter, Layer, fmt};

const DEFAULT_FILTER: &str = "warn,virtual_commando=info";

pub fn layer<S>() -> Box<dyn Layer<S> + Send + Sync>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    // For this layer only, so that our own log still gets everything.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| DEFAULT_FILTER.into());
    if !stderr_is_watched()
        && let Ok(journal) = tracing_journald::layer()
    {
        let journal = journal.with_syslog_identifier("virtual-commando".into());
        return journal.with_filter(filter).boxed();
    }
    fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_filter(filter)
        .boxed()
}

/// Whether someone will see stderr: it is a terminal, or was redirected to a
/// file or pipe. Desktops start apps with stderr on `/dev/null` or a socket.
fn stderr_is_watched() -> bool {
    io::stderr().is_terminal()
        || io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .is_ok_and(|fd| is_file_or_pipe(&File::from(fd)))
}

fn is_file_or_pipe(file: &File) -> bool {
    file.metadata()
        .is_ok_and(|meta| meta.is_file() || meta.file_type().is_fifo())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;

    #[test]
    fn redirected_output_stays_on_stderr() {
        let (_reader, writer) = io::pipe().unwrap();
        assert!(is_file_or_pipe(&File::from(OwnedFd::from(writer))));
        assert!(is_file_or_pipe(&File::open("Cargo.toml").unwrap()));
    }

    #[test]
    fn desktop_launch_goes_to_the_journal() {
        assert!(!is_file_or_pipe(&File::open("/dev/null").unwrap()));
        let (socket, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(!is_file_or_pipe(&File::from(OwnedFd::from(socket))));
    }

    #[test]
    fn default_filter_is_valid() {
        assert!(EnvFilter::builder().parse(DEFAULT_FILTER).is_ok());
    }
}
