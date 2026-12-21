// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Helpers for the tests of this and other crates.

pub mod conformance;
mod fake;

use std::thread;
use std::time::{Duration, Instant};

use async_channel::{Receiver, TryRecvError};

pub use fake::{FakeConnection, FakeProvider};

/// Long enough for a busy CI machine. Tests only wait this long when they fail.
pub const TIMEOUT: Duration = Duration::from_secs(20);

pub use futures::executor::block_on;

/// The next message, or `None` when nothing arrives within `timeout`.
pub fn recv_within<T>(receiver: &Receiver<T>, timeout: Duration) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        match receiver.try_recv() {
            Ok(message) => return Some(message),
            Err(TryRecvError::Closed) => return None,
            Err(TryRecvError::Empty) if Instant::now() >= deadline => return None,
            Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(2)),
        }
    }
}
