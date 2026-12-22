// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gettextrs::gettext;

/// The longest name for a VM, in characters.
pub const MAX_NAME_LENGTH: usize = 64;

/// What is wrong with a name for a VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    TooLong,
    /// It does not start with a letter or number.
    BadStart,
    BadCharacter(char),
    /// Another VM on the connection has it, or is about to get it.
    Taken,
}

impl NameProblem {
    /// A sentence for the user.
    pub fn text(self) -> String {
        match self {
            Self::Empty => gettext("Enter a name"),
            Self::TooLong => {
                gettext("Use at most {n} characters").replace("{n}", &MAX_NAME_LENGTH.to_string())
            }
            Self::BadStart => gettext("Start with a letter or number"),
            Self::BadCharacter(character) => gettext("“{character}” is not possible")
                .replace("{character}", &character.to_string()),
            Self::Taken => gettext("Another virtual machine has this name"),
        }
    }
}

/// The name that other tools see for a VM that the user calls `title`. It has
/// dashes instead of spaces, which are easier to use in commands and paths.
pub fn real_vm_name(title: &str) -> String {
    title.replace(' ', "-")
}

/// Checks a name against the rules (doc 03, section 3.4). They are strict
/// enough, together with `real_vm_name`, for every tool and file system, so that a rename that waits for the
/// VM to shut down does not fail then.
pub fn check_vm_name(name: &str) -> Result<(), NameProblem> {
    let Some(first) = name.chars().next() else {
        return Err(NameProblem::Empty);
    };
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_');
    if let Some(bad) = name.chars().find(|c| !is_allowed(*c)) {
        return Err(NameProblem::BadCharacter(bad));
    }
    if !first.is_ascii_alphanumeric() {
        return Err(NameProblem::BadStart);
    }
    if name.len() > MAX_NAME_LENGTH {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_rules() {
        for good in ["a", "win11-dev", "4.2_x", "My VM 2", &"x".repeat(64)] {
            assert_eq!(check_vm_name(good), Ok(()), "{good}");
        }
        for (bad, problem) in [
            ("", NameProblem::Empty),
            ("-a", NameProblem::BadStart),
            (".hidden", NameProblem::BadStart),
            (" my vm", NameProblem::BadStart),
            ("my\tvm", NameProblem::BadCharacter('\t')),
            ("a/b", NameProblem::BadCharacter('/')),
            ("müll", NameProblem::BadCharacter('ü')),
            (&"x".repeat(65), NameProblem::TooLong),
        ] {
            assert_eq!(check_vm_name(bad), Err(problem), "{bad}");
        }
        assert_eq!(real_vm_name("My VM 2"), "My-VM-2");
    }
}
