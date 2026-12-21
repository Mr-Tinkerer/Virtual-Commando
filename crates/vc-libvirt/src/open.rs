// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Opening a connection. `virt::Connect::open_auth` cannot be used, because it
//! crashes on questions without a challenge text and cannot be cancelled.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;

use gettextrs::gettext;
use virt::connect::Connect;
use virt::error::Error;
use virt::sys;
use virtual_commando_core::auth::{AuthAnswer, AuthField, AuthQuestion};
use virtual_commando_core::{AuthBroker, Uri, VcError};

use crate::error;

struct Questions<'a> {
    uri: &'a Uri,
    auth: &'a AuthBroker,
    cancelled: bool,
}

/// Blocks until the host answers and the user has signed in. The event loop
/// must be running.
pub fn open(uri: &Uri, auth: &AuthBroker) -> Result<Connect, VcError> {
    let name = CString::new(uri.as_str()).map_err(|error| error::from_virt(&error.into()))?;
    let mut kinds = [
        sys::VIR_CRED_USERNAME,
        sys::VIR_CRED_AUTHNAME,
        sys::VIR_CRED_PASSPHRASE,
        sys::VIR_CRED_ECHOPROMPT,
        sys::VIR_CRED_NOECHOPROMPT,
        sys::VIR_CRED_REALM,
    ]
    .map(|kind| kind as c_int);
    let mut questions = Questions {
        uri,
        auth,
        cancelled: false,
    };
    let mut callback = sys::virConnectAuth {
        credtype: kinds.as_mut_ptr(),
        ncredtype: kinds.len() as c_uint,
        cb: Some(on_questions),
        cbdata: (&raw mut questions).cast(),
    };
    // SAFETY: everything outlives the call, and libvirt only uses the callback
    // and its data during the call.
    let connect = unsafe { sys::virConnectOpenAuth(name.as_ptr(), &mut callback, 0) };
    if connect.is_null() {
        if questions.cancelled {
            return Err(VcError::cancelled());
        }
        return Err(error::from_open(uri, &Error::last_error(), last_errno()));
    }
    // SAFETY: it is not null, and this takes over its only reference.
    Ok(unsafe { Connect::from_ptr(connect) })
}

/// The system error behind the last libvirt error on this thread. Its message
/// can be translated, so it is no use for telling errors apart.
fn last_errno() -> Option<c_int> {
    // SAFETY: the error belongs to this thread, and stays valid until its next
    // libvirt call.
    unsafe {
        let error = sys::virGetLastError().as_ref()?;
        (error.code == sys::VIR_ERR_SYSTEM_ERROR as c_int).then_some(error.int1)
    }
}

/// Returns -1 to give up.
unsafe extern "C" fn on_questions(
    credentials: sys::virConnectCredentialPtr,
    count: c_uint,
    questions: *mut c_void,
) -> c_int {
    // SAFETY: libvirt passes an array of `count` items and our own pointer.
    let (credentials, questions) = unsafe {
        (
            slice::from_raw_parts_mut(credentials, count as usize),
            &mut *questions.cast::<Questions>(),
        )
    };
    let result = catch_unwind(AssertUnwindSafe(|| answer(credentials, questions)));
    match result {
        Ok(Some(())) => 0,
        _ => {
            questions.cancelled = true;
            -1
        }
    }
}

fn answer(credentials: &mut [sys::virConnectCredential], questions: &Questions) -> Option<()> {
    let fields = credentials.iter().map(field).collect();
    let question = AuthQuestion::Fields(fields);
    let AuthAnswer::Fields(answers) = questions.auth.ask_blocking(questions.uri, question).ok()?
    else {
        return None;
    };
    if answers.len() != credentials.len() {
        return None;
    }
    let answers: Vec<_> = answers
        .iter()
        .map(|answer| CString::new(answer.reveal()).ok())
        .collect::<Option<_>>()?;
    for (credential, answer) in credentials.iter_mut().zip(answers) {
        // SAFETY: libvirt frees the result with free(), so it must come from
        // malloc(), which strdup() uses.
        credential.result = unsafe { libc::strdup(answer.as_ptr()) };
        credential.resultlen = answer.as_bytes().len() as c_uint;
    }
    Some(())
}

fn field(credential: &sys::virConnectCredential) -> AuthField {
    let kind = credential.type_ as sys::virConnectCredentialType;
    AuthField {
        prompt: read(credential.prompt).unwrap_or_else(|| match kind {
            sys::VIR_CRED_USERNAME | sys::VIR_CRED_AUTHNAME => gettext("User name"),
            sys::VIR_CRED_REALM => gettext("Realm"),
            _ => gettext("Password"),
        }),
        default: read(credential.defresult),
        visible: !matches!(kind, sys::VIR_CRED_PASSPHRASE | sys::VIR_CRED_NOECHOPROMPT),
    }
}

fn read(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: libvirt's texts are valid until the callback returns.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    (!text.is_empty()).then(|| text.into_owned())
}

#[cfg(test)]
mod tests {
    use std::ptr;
    use std::thread;

    use virtual_commando_core::auth::Secret;

    use super::*;

    fn credential(kind: c_uint, prompt: *const c_char) -> sys::virConnectCredential {
        sys::virConnectCredential {
            type_: kind as c_int,
            prompt,
            challenge: ptr::null(),
            defresult: ptr::null(),
            result: ptr::null_mut(),
            resultlen: 0,
        }
    }

    /// Asks for a user name and a password the way libvirt does.
    fn ask(auth: &AuthBroker) -> (c_int, bool, Vec<Option<String>>) {
        let uri = Uri::parse("qemu+ssh://host/system").unwrap();
        let mut questions = Questions {
            uri: &uri,
            auth,
            cancelled: false,
        };
        let mut credentials = [
            credential(sys::VIR_CRED_AUTHNAME, ptr::null()),
            credential(sys::VIR_CRED_PASSPHRASE, c"Password for host".as_ptr()),
        ];
        let result =
            unsafe { on_questions(credentials.as_mut_ptr(), 2, (&raw mut questions).cast()) };
        let answers = credentials.map(|credential| {
            let answer = read(credential.result);
            assert_eq!(
                answer.as_ref().map_or(0, String::len),
                credential.resultlen as usize
            );
            unsafe { libc::free(credential.result.cast()) };
            answer
        });
        (result, questions.cancelled, answers.into())
    }

    #[test]
    fn answers_are_passed_to_libvirt() {
        let (auth, requests) = AuthBroker::new();
        let dialog = thread::spawn(move || {
            let request = requests.recv_blocking().unwrap();
            let question = request.question.clone();
            request.answer(AuthAnswer::Fields(vec![
                Secret::new("root"),
                Secret::new("hunter2"),
            ]));
            question
        });
        assert_eq!(
            ask(&auth),
            (0, false, vec![Some("root".into()), Some("hunter2".into())])
        );
        let field = |prompt: &str, visible| AuthField {
            prompt: prompt.into(),
            default: None,
            visible,
        };
        assert_eq!(
            dialog.join().unwrap(),
            AuthQuestion::Fields(vec![
                field("User name", true),
                field("Password for host", false)
            ])
        );
    }

    #[test]
    fn closing_the_dialog_cancels() {
        assert_eq!(ask(&AuthBroker::unattended()), (-1, true, vec![None, None]));
    }
}
