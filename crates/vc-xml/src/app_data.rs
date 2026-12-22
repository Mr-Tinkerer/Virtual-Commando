// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use crate::tree::Element;

/// What this app remembers about a VM. It is stored in the VM's definition,
/// so it stays with the VM when that moves to another computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppData {
    pub icon: Option<String>,
    /// The sidebar folder, with `/` between the levels.
    pub folder: Option<String>,
    pub favourite: bool,
    pub notes: Option<String>,
    /// The name it gets at its next shutdown.
    pub pending_rename: Option<String>,
    /// The console to use instead of the default, such as `spice`.
    pub console: Option<String>,
}

impl AppData {
    pub const NAMESPACE: &str = "https://github.com/Mr-Tinkerer/virtual-commando/xmlns/1";
    pub const PREFIX: &str = "vc";

    const FAVOURITE: &str = "favourite";

    fn texts(&self) -> [(&'static str, &Option<String>); 5] {
        [
            ("icon", &self.icon),
            ("folder", &self.folder),
            ("notes", &self.notes),
            ("pending-rename", &self.pending_rename),
            ("console", &self.console),
        ]
    }

    /// `element` is the `<vc:app>` of a VM.
    pub(crate) fn read(element: &Element) -> Self {
        let find = |name: &str| element.elements().find(|child| child.local_name() == name);
        let text = |name| {
            let text = find(name)?.text();
            (!text.is_empty()).then(|| text.to_owned())
        };
        Self {
            icon: text("icon"),
            folder: text("folder"),
            favourite: find(Self::FAVOURITE).is_some(),
            notes: text("notes"),
            pending_rename: text("pending-rename"),
            console: text("console"),
        }
    }

    /// Changes what is different, and keeps what a newer version of the app
    /// may have added.
    pub(crate) fn write(&self, element: &mut Element) {
        let old = Self::read(element);
        let prefix = element.prefix().to_owned();
        let qualified = |name: &str| {
            if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}:{name}")
            }
        };
        for ((name, new), (_, old)) in self.texts().into_iter().zip(old.texts()) {
            if new == old {
                continue;
            }
            element.remove_all(|child| child.local_name() == name);
            if let Some(new) = new {
                element.push(Element::new(&qualified(name)).with("", new));
            }
        }
        if self.favourite != old.favourite {
            element.remove_all(|child| child.local_name() == Self::FAVOURITE);
            if self.favourite {
                element.push(Element::new(&qualified(Self::FAVOURITE)));
            }
        }
    }
}
