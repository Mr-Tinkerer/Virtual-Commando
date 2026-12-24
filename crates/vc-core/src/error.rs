// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

use gettextrs::gettext;

/// What went wrong, for code that has to react to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The user stopped it. Usually not worth an error dialog.
    Cancelled,
    InvalidUri,
    UnknownScheme,
    /// The user may not do this, or could not sign in.
    AccessDenied,
    /// The service that manages the VMs is not running.
    ServiceNotRunning,
    ConnectionFailed,
    /// The connection was open and is not any more.
    ConnectionLost,
    /// The VM or other object does not exist (any more).
    NotFound,
    /// Not possible in the VM's current state, such as pausing a stopped VM.
    InvalidState,
    /// Someone else changed the same thing in the meantime.
    Conflict,
    /// The provider or this host cannot do it at all. See `Capabilities`.
    Unsupported,
    /// Anything else the provider reported.
    Failed,
}

/// The provider's own description of an error. The dialog
/// hides it at first, so the summary has to make sense without it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorDetail {
    pub message: String,
    /// Where it came from and its number, such as `RPC` and `38`.
    pub source: String,
    pub code: String,
}

/// Something the app can offer to do about an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixIt {
    /// Tells the provider's UI which fix to run.
    pub id: &'static str,
    /// One or two sentences on what to do.
    pub text: String,
    /// The page of the VM's settings where the user can do it.
    pub page: Option<String>,
}

/// The one error type of the app. Its `Display` is a short, translated
/// sentence for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcError(Box<Inner>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Inner {
    kind: ErrorKind,
    summary: String,
    detail: Option<ErrorDetail>,
    fix: Option<FixIt>,
}

impl VcError {
    pub fn new(kind: ErrorKind, summary: impl Into<String>) -> Self {
        Self(Box::new(Inner {
            kind,
            summary: summary.into(),
            detail: None,
            fix: None,
        }))
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, gettext("The operation was cancelled"))
    }

    pub fn unsupported() -> Self {
        Self::new(
            ErrorKind::Unsupported,
            gettext("This connection does not support this action"),
        )
    }

    pub fn connection_lost() -> Self {
        Self::new(
            ErrorKind::ConnectionLost,
            gettext("The connection was lost"),
        )
    }

    pub fn vm_not_found() -> Self {
        Self::new(
            ErrorKind::NotFound,
            gettext("The virtual machine no longer exists"),
        )
    }

    /// For a bug on our side, such as a panic on a worker thread.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Failed,
            gettext("Something went wrong inside Virtual Commando"),
        )
        .with_detail(ErrorDetail {
            message: message.into(),
            source: "virtual-commando".into(),
            code: "internal".into(),
        })
    }

    pub fn with_detail(mut self, detail: ErrorDetail) -> Self {
        self.0.detail = Some(detail);
        self
    }

    pub fn with_fix(mut self, fix: FixIt) -> Self {
        self.0.fix = Some(fix);
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    pub fn summary(&self) -> &str {
        &self.0.summary
    }

    pub fn detail(&self) -> Option<&ErrorDetail> {
        self.0.detail.as_ref()
    }

    pub fn fix(&self) -> Option<&FixIt> {
        self.0.fix.as_ref()
    }

    /// The text behind the dialog's Copy Details button.
    pub fn full_text(&self) -> String {
        match &self.0.detail {
            Some(detail) => format!(
                "{}\n{}\n({}, {})",
                self.0.summary, detail.message, detail.source, detail.code
            ),
            None => self.0.summary.clone(),
        }
    }

    /// What the log says about it, below a line of its own.
    pub fn log_text(&self) -> String {
        match &self.0.detail {
            Some(detail) => format!(
                "source={:?} code={:?}\n{}",
                detail.source, detail.code, detail.message
            ),
            None => self.0.summary.clone(),
        }
    }
}

impl fmt::Display for VcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.summary)
    }
}

impl std::error::Error for VcError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_details_include_the_provider_message() {
        let error = VcError::unsupported().with_detail(ErrorDetail {
            message: "this function is not supported".into(),
            source: "QEMU".into(),
            code: "3".into(),
        });
        assert_eq!(
            error.full_text(),
            "This connection does not support this action\n\
             this function is not supported\n(QEMU, 3)"
        );
        assert_eq!(error.to_string(), error.summary());
    }
}
