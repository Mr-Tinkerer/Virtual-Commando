// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Logs what the app asks libvirt for: what, for which VM, how long it took
//! and how it ended (planning/07-logging.md, section 2.2).

use std::cell::Cell;
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use virtual_commando_core::{ErrorKind, VcError};

/// The user starts to wonder after this long.
const SLOW: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Changes something, so it is always worth a line.
    Change,
    Read,
    /// Runs again and again. Only the first failure is worth a line.
    Poll,
}

/// A call that is about to be made.
#[derive(Clone, Debug)]
pub struct Call {
    kind: Kind,
    name: &'static str,
    /// Its name and ID.
    vm: Option<(String, String)>,
    /// Whether it waits for a password.
    asks_user: bool,
}

/// The polls that failed the last time.
type Failing = HashSet<(&'static str, Option<String>)>;
static FAILING: Mutex<Option<Failing>> = Mutex::new(None);

thread_local! {
    static IS_POLLING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is in a poll, so that what libvirt says repeats too.
pub fn is_polling() -> bool {
    IS_POLLING.get()
}

impl Call {
    pub fn change(name: &'static str) -> Self {
        Self::new(Kind::Change, name)
    }

    pub fn read(name: &'static str) -> Self {
        Self::new(Kind::Read, name)
    }

    pub fn poll(name: &'static str) -> Self {
        Self::new(Kind::Poll, name)
    }

    fn new(kind: Kind, name: &'static str) -> Self {
        Self {
            kind,
            name,
            vm: None,
            asks_user: false,
        }
    }

    /// It can take as long as the user takes to enter a password.
    pub fn asks_user(mut self) -> Self {
        self.asks_user = true;
        self
    }

    pub fn vm(mut self, name: String, id: &str) -> Self {
        self.vm = Some((name, id.to_owned()));
        self
    }

    /// Runs it on this thread. A panic is an error like others, and is logged
    /// by the panic hook. `work` has to be fine with stopping anywhere.
    pub fn run<T>(self, work: impl FnOnce() -> Result<T, VcError>) -> Result<T, VcError> {
        let name = self.name;
        let vm = self.vm.as_ref().map(|(name, _)| name.as_str());
        let id = self.vm.as_ref().map(|(_, id)| id.as_str());
        if self.kind != Kind::Poll {
            tracing::debug!(name, vm, id, "call");
        }
        let start = Instant::now();
        let was_polling = IS_POLLING.replace(self.kind == Kind::Poll);
        // The virt crate panics in some places, such as when freeing fails.
        let result = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(VcError::internal(format!("the call {name} panicked"))));
        IS_POLLING.set(was_polling);
        let time = start.elapsed();
        let ms = time.as_millis() as u64;
        if time > SLOW && !self.asks_user {
            tracing::warn!(name, vm, ms, "call was slow");
        }
        match (&result, self.kind) {
            (Ok(_), Kind::Change) => tracing::info!(name, vm, ms, "call finished"),
            (Ok(_), Kind::Read) => tracing::debug!(name, vm, ms, "call finished"),
            (Ok(_), Kind::Poll) => {
                tracing::trace!(name, vm, ms, "call finished");
                if self.remember(false) {
                    tracing::info!(name, vm, "call works again");
                }
            }
            (Err(error), _) if error.kind() == ErrorKind::Cancelled => {
                tracing::info!(name, vm, ms, "call cancelled");
            }
            (Err(error), Kind::Change) => tracing::error!(
                name, vm, ms, kind = ?error.kind(), "call failed\n{}", error.log_text()
            ),
            (Err(error), Kind::Read) => tracing::warn!(
                name, vm, ms, kind = ?error.kind(), "call failed\n{}", error.log_text()
            ),
            (Err(error), Kind::Poll) => {
                if self.remember(true) {
                    tracing::warn!(
                        name, vm, ms, kind = ?error.kind(), "call failed\n{}", error.log_text()
                    );
                }
            }
        }
        result
    }

    /// Returns whether that is different from the last time.
    fn remember(&self, has_failed: bool) -> bool {
        let mut failing = FAILING.lock().unwrap_or_else(PoisonError::into_inner);
        let failing = failing.get_or_insert_default();
        let key = (self.name, self.vm.as_ref().map(|(_, id)| id.clone()));
        if has_failed {
            failing.insert(key)
        } else {
            failing.remove(&key)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_that_keeps_failing_is_only_new_once() {
        let call = Call::poll("test").vm("web".into(), "1");
        assert!(!call.remember(false));
        assert!(call.remember(true));
        assert!(!call.remember(true));
        assert!(Call::poll("test").remember(true), "another VM");
        assert!(call.remember(false));
        assert!(!call.remember(false));
    }

    #[test]
    fn a_panic_is_an_error() {
        let result = Call::read("broken").run::<()>(|| panic!("on purpose"));
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Failed);
    }

    #[test]
    fn only_a_poll_is_polling() {
        for (call, expected) in [(Call::poll("a"), true), (Call::read("b"), false)] {
            assert_eq!(call.run(|| Ok(is_polling())).unwrap(), expected);
            assert!(!is_polling());
        }
        let _ = Call::poll("broken").run::<()>(|| panic!("on purpose"));
        assert!(!is_polling(), "after a panic");
    }
}
