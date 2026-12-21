// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Questions a provider has to ask the user while connecting, such as an SSH
//! password. The provider's worker thread waits, the UI answers.

use std::fmt;

use async_channel::{Receiver, Sender};

use crate::{Uri, VcError};

/// Text that must not end up in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// One input field in the sign-in dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthField {
    /// The provider's own wording, such as "Password for user@host".
    pub prompt: String,
    pub default: Option<String>,
    /// Whether the text may be visible while typing.
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthQuestion {
    /// Answered with one text for each field, in order.
    Fields(Vec<AuthField>),
    /// The server's certificate is not signed by anyone the host knows.
    TrustCertificate {
        subject: String,
        /// SHA-256, in hexadecimal.
        fingerprint: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthAnswer {
    Fields(Vec<Secret>),
    Trust,
}

/// A question for the user. Dropping it without an answer cancels.
#[derive(Debug)]
pub struct AuthRequest {
    pub uri: Uri,
    pub question: AuthQuestion,
    reply: Sender<AuthAnswer>,
}

impl AuthRequest {
    pub fn answer(self, answer: AuthAnswer) {
        // The provider may have given up in the meantime.
        let _ = self.reply.try_send(answer);
    }
}

/// The provider's end. Clones ask the same user.
#[derive(Clone, Debug)]
pub struct AuthBroker {
    requests: Sender<AuthRequest>,
}

impl AuthBroker {
    pub fn new() -> (Self, Receiver<AuthRequest>) {
        let (requests, receiver) = async_channel::unbounded();
        (Self { requests }, receiver)
    }

    /// Cancels every question, for when there is nobody to ask.
    pub fn unattended() -> Self {
        Self::new().0
    }

    /// Waits for the user, so it must only be called on a worker thread.
    pub fn ask_blocking(&self, uri: &Uri, question: AuthQuestion) -> Result<AuthAnswer, VcError> {
        let (reply, answer) = async_channel::bounded(1);
        let request = AuthRequest {
            uri: uri.clone(),
            question,
            reply,
        };
        self.requests
            .try_send(request)
            .map_err(|_| VcError::cancelled())?;
        answer.recv_blocking().map_err(|_| VcError::cancelled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    fn question() -> AuthQuestion {
        AuthQuestion::Fields(vec![AuthField {
            prompt: "Password".into(),
            default: None,
            visible: false,
        }])
    }

    #[test]
    fn answers_reach_the_waiting_worker() {
        let uri = Uri::parse("qemu+ssh://host/system").unwrap();
        let (broker, requests) = AuthBroker::new();
        let worker = std::thread::spawn({
            let uri = uri.clone();
            move || broker.ask_blocking(&uri, question())
        });

        let request = requests.recv_blocking().unwrap();
        assert_eq!((&request.uri, &request.question), (&uri, &question()));
        let answer = AuthAnswer::Fields(vec![Secret::new("hunter2")]);
        request.answer(answer.clone());
        assert_eq!(worker.join().unwrap(), Ok(answer));
    }

    #[test]
    fn no_answer_means_cancelled() {
        let uri = Uri::parse("qemu+ssh://host/system").unwrap();
        let (broker, requests) = AuthBroker::new();
        let dialog = std::thread::spawn(move || drop(requests.recv_blocking().unwrap()));
        let closed = broker.ask_blocking(&uri, question()).unwrap_err();
        assert_eq!(closed.kind(), ErrorKind::Cancelled);
        dialog.join().unwrap();

        let nobody = AuthBroker::unattended().ask_blocking(&uri, question());
        assert_eq!(nobody.unwrap_err().kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn secrets_are_not_printed() {
        let answer = AuthAnswer::Fields(vec![Secret::new("hunter2")]);
        assert!(!format!("{answer:?}").contains("hunter2"));
    }
}
