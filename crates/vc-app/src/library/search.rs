// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use super::Status;

/// What is typed in the search field: words that must all match, and filters
/// such as `state:running`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    words: Vec<String>,
    states: Vec<String>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let mut query = Self::default();
        for word in text.to_lowercase().split_whitespace() {
            match word.strip_prefix("state:") {
                // Still being typed.
                Some("") => {}
                Some(state) => query.states.push(state.into()),
                None => query.words.push(word.into()),
            }
        }
        query
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.states.is_empty()
    }

    /// For things without a state, such as folders.
    pub fn matches_text(&self, text: &str) -> bool {
        self.states.is_empty() && self.has_words(&[text])
    }

    /// `texts` are the names of the VM and everything else to search in.
    /// Several states mean any of them.
    pub fn matches_vm(&self, status: Status, texts: &[&str]) -> bool {
        let state_matches = self.states.is_empty()
            || self.states.iter().any(|state| {
                status
                    .keywords()
                    .iter()
                    .any(|keyword| keyword.starts_with(state.as_str()))
            });
        state_matches && self.has_words(texts)
    }

    fn has_words(&self, texts: &[&str]) -> bool {
        let texts: Vec<_> = texts.iter().map(|text| text.to_lowercase()).collect();
        self.words
            .iter()
            .all(|word| texts.iter().any(|text| text.contains(word)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(query: &str, status: Status) -> bool {
        Query::parse(query).matches_vm(status, &["Web Server", "Debian 13"])
    }

    #[test]
    fn all_words_must_match_somewhere() {
        assert!(matches("", Status::Off));
        assert!(matches("  web  DEBIAN ", Status::Off));
        assert!(!matches("web fedora", Status::Off));
    }

    #[test]
    fn states_filter_and_combine() {
        assert!(matches("state:running", Status::Running));
        assert!(!matches("state:running", Status::Off));
        assert!(matches("state:run web", Status::Running));
        assert!(!matches("state:run fedora", Status::Running));
        assert!(matches("state:saved", Status::Suspended));
        assert!(matches("state:off state:paused", Status::Paused));
        assert!(!matches("state:nonsense", Status::Running));
        // Nothing disappears while the filter is being typed.
        assert!(Query::parse("state:").is_empty());
    }

    #[test]
    fn only_vms_have_states() {
        assert!(Query::parse("net").matches_text("Networks"));
        assert!(!Query::parse("state:off").matches_text("Networks"));
    }
}
