// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! A VM has two names (doc 03, section 3.4). The display name is what the user
//! sees and can be almost anything. The internal one is for commands and
//! files, so it has strict rules, and the app makes it from the other.

use gettextrs::gettext;

/// The longest internal name, in characters. It is also a part of file names.
pub const MAX_NAME_LENGTH: usize = 64;

/// What is wrong with a display name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// It has a line break or another character that cannot be seen.
    ControlCharacter,
}

impl NameProblem {
    /// A sentence for the user.
    pub fn text(self) -> String {
        match self {
            Self::Empty => gettext("Enter a name"),
            Self::ControlCharacter => gettext("A name has only one line"),
        }
    }
}

/// Checks a display name.
pub fn check_display_name(name: &str) -> Result<(), NameProblem> {
    if name.trim().is_empty() {
        Err(NameProblem::Empty)
    } else if name.chars().any(char::is_control) {
        Err(NameProblem::ControlCharacter)
    } else {
        Ok(())
    }
}

fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}

/// Whether every tool and file system can work with this internal name.
pub fn is_internal_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.len() <= MAX_NAME_LENGTH
        && name.chars().all(is_plain)
}

/// The internal name for a VM that the user calls `display_name`: only
/// letters, numbers, dots, dashes and underscores, and a letter first. A
/// number there could be taken for the ID of a VM, and a dash for an option.
pub fn internal_name(display_name: &str) -> String {
    plain_name(display_name, "vm")
}

/// The same for a snapshot. QEMU takes no others while the VM runs.
pub fn snapshot_name(title: &str) -> String {
    plain_name(title, "snapshot")
}

/// `start` comes before those that don't start with a letter.
fn plain_name(display_name: &str, start: &str) -> String {
    let mut name = String::new();
    for c in display_name.trim().chars() {
        if is_plain(c) {
            name.push(c);
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    let name = name.trim_matches('_');
    let name = if name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        name.to_owned()
    } else if name.is_empty() {
        start.into()
    } else {
        format!("{start}_{name}")
    };
    shorten(&name, MAX_NAME_LENGTH).into()
}

/// `text` is ASCII.
fn shorten(text: &str, length: usize) -> &str {
    &text[..text.len().min(length)]
}

/// Like `internal_name`, but with a number if that is taken.
pub fn free_internal_name(display_name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    free_name(internal_name(display_name), is_taken)
}

/// `name`, which is ASCII, or that with a number if it is taken.
pub fn free_name(name: String, is_taken: impl Fn(&str) -> bool) -> String {
    if !is_taken(&name) {
        return name;
    }
    (2..)
        .map(|number| {
            let end = format!("_{number}");
            format!("{}{end}", shorten(&name, MAX_NAME_LENGTH - end.len()))
        })
        .find(|name| !is_taken(name))
        .expect("there are enough numbers")
}

/// Whether the internal name was made from the display name, or is the same.
/// Then it changes together with it.
pub fn names_match(display_name: &str, name: &str) -> bool {
    let made = internal_name(display_name);
    let number = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    name == display_name
        || name == made
        // The app once used dashes instead of spaces.
        || name == display_name.replace(' ', "-")
        || name
            .strip_prefix(&made)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(number)
}

/// The new name of a file that belongs to a VM, if it starts with the VM's old
/// name, such as `web-data.qcow2`.
pub fn renamed_file(file: &str, old: &str, new: &str) -> Option<String> {
    let rest = [old, &internal_name(old), &old.replace(' ', "-")]
        .into_iter()
        .find_map(|old| file.strip_prefix(old))?;
    // "web2.qcow2" does not belong to "web".
    let ends = !rest.starts_with(|c: char| c.is_alphanumeric());
    ends.then(|| format!("{new}{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_are_free() {
        for good in ["a", "Müll & Co / 2", "4.2", &"x".repeat(200)] {
            assert_eq!(check_display_name(good), Ok(()), "{good}");
        }
        assert_eq!(check_display_name(" "), Err(NameProblem::Empty));
        let problem = Err(NameProblem::ControlCharacter);
        assert_eq!(check_display_name("a\nb"), problem);
    }

    #[test]
    fn internal_names_follow_the_rules() {
        for (display, name) in [
            ("win11-dev", "win11-dev"),
            ("My VM 2", "My_VM_2"),
            ("Blank RHEL 8.10", "Blank_RHEL_8.10"),
            ("a / b", "a_b"),
            ("(test)", "test"),
            ("4.2", "vm_4.2"),
            ("-rf", "vm_-rf"),
            ("日本", "vm"),
            ("Müll", "M_ll"),
        ] {
            assert_eq!(internal_name(display), name);
            assert!(is_internal_name(name), "{name}");
        }
        assert_eq!(internal_name(&"x".repeat(99)).len(), MAX_NAME_LENGTH);
        for bad in ["", "-a", "a b", "1", "a/b", &"x".repeat(65)] {
            assert!(!is_internal_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let taken = |name: &str| ["my_vm", "my_vm_2"].contains(&name);
        assert_eq!(free_internal_name("my vm", taken), "my_vm_3");
        let long = "x".repeat(64);
        let name = free_internal_name(&long, |name| name == long);
        assert_eq!(name, format!("{}_2", "x".repeat(62)));
    }

    #[test]
    fn names_that_belong_together_are_known() {
        for name in ["My VM", "My_VM", "My-VM", "My_VM_2"] {
            assert!(names_match("My VM", name), "{name}");
        }
        for name in ["my_vm", "My_VM_old", "My_VM_", "other"] {
            assert!(!names_match("My VM", name), "{name}");
        }
    }

    #[test]
    fn files_follow_the_name() {
        let new = |file| renamed_file(file, "Blank RHEL 8.10", "new");
        let is = |name: &str| Some(name.to_owned());
        assert_eq!(new("Blank_RHEL_8.10.qcow2"), is("new.qcow2"));
        assert_eq!(new("Blank RHEL 8.10-data.qcow2"), is("new-data.qcow2"));
        assert_eq!(new("Blank-RHEL-8.10.snap1"), is("new.snap1"));
        assert_eq!(new("Blank_RHEL_8.101.qcow2"), None);
        assert_eq!(new("disk.qcow2"), None);
    }
}
