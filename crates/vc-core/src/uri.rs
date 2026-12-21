// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

use gettextrs::gettext;

use crate::{ErrorKind, VcError};

/// A connection address. Its scheme picks the provider, and only that
/// provider looks at the rest.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Uri {
    text: String,
    scheme_len: usize,
}

impl Uri {
    pub fn parse(text: &str) -> Result<Self, VcError> {
        let text = text.trim();
        let scheme = text.split_once(':').map_or("", |(scheme, _)| scheme);
        let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if !valid {
            return Err(VcError::new(
                ErrorKind::InvalidUri,
                gettext("“{uri}” is not a connection address, such as qemu:///system")
                    .replace("{uri}", text),
            ));
        }
        Ok(Self {
            // Schemes are case-insensitive.
            text: scheme.to_ascii_lowercase() + &text[scheme.len()..],
            scheme_len: scheme.len(),
        })
    }

    pub fn scheme(&self) -> &str {
        &self.text[..self.scheme_len]
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for Uri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_is_split_off() {
        for (text, scheme) in [
            ("qemu:///system", "qemu"),
            ("qemu+ssh://user@host/system", "qemu+ssh"),
            ("test:///default", "test"),
            (" PVE://192.0.2.1:8006 ", "pve"),
        ] {
            assert_eq!(Uri::parse(text).unwrap().scheme(), scheme);
        }
        assert_eq!(
            Uri::parse("QEMU:///System").unwrap().as_str(),
            "qemu:///System"
        );
    }

    #[test]
    fn text_without_a_scheme_is_rejected() {
        for text in [
            "",
            "qemu",
            "://host",
            "1a://host",
            "my host://x",
            "/tmp/a:b",
        ] {
            let error = Uri::parse(text).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidUri, "{text}");
        }
    }
}
