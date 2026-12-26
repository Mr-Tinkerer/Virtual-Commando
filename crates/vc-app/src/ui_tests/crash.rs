// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Shows where the tests crashed. A crash in GTK, or a critical message of it,
//! ends the whole process, and the test harness then says neither which test
//! it was nor why.

use std::backtrace::Backtrace;
use std::io::Write;

const SIGNALS: [libc::c_int; 5] = [
    libc::SIGABRT,
    libc::SIGBUS,
    libc::SIGFPE,
    libc::SIGILL,
    libc::SIGSEGV,
];

/// Prints a backtrace, which has the name of the test in it, before one of the
/// signals ends the process. A stack overflow stays without one, because there
/// is no room left to make it.
pub fn explain() {
    for signal in SIGNALS {
        // SAFETY: the struct is valid when zeroed, and `on_crash` has the
        // signature that a handler without SA_SIGINFO needs.
        #[allow(unsafe_code)]
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_crash as extern "C" fn(libc::c_int) as usize;
            // The second time, the signal ends the process as usual.
            action.sa_flags = libc::SA_RESETHAND;
            assert_eq!(libc::sigaction(signal, &action, std::ptr::null_mut()), 0);
        }
    }
}

/// Making a backtrace is not allowed in a signal handler, but the process is
/// lost anyway. If it hangs, the alarm ends it.
extern "C" fn on_crash(signal: libc::c_int) {
    // SAFETY: both only take numbers. The signal is blocked until this returns.
    #[allow(unsafe_code)]
    unsafe {
        libc::alarm(60);
        libc::raise(signal);
    }
    // The test harness would hide the output of `eprintln`.
    let _ = writeln!(
        std::io::stderr(),
        "The tests crashed with signal {signal}:\n{}",
        Backtrace::force_capture()
    );
}
