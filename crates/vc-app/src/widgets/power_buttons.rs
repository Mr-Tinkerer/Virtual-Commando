// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use gettextrs::gettext;
use gtk::prelude::*;

use crate::library::{VcConnection, VcVm};
use crate::{shortcuts, vm_actions};

/// What fits the state of a VM best, and a menu with the rest. They act on the
/// VM of the current tab.
pub struct PowerButtons {
    pub widget: gtk::Box,
    pub primary: gtk::Button,
    menu: gtk::MenuButton,
}

impl Default for PowerButtons {
    fn default() -> Self {
        let buttons = Self {
            widget: gtk::Box::default(),
            // The console keeps the focus.
            primary: gtk::Button::builder().focus_on_click(false).build(),
            menu: gtk::MenuButton::builder()
                .icon_name("system-shutdown-symbolic")
                .always_show_arrow(true)
                .tooltip_text(gettext("Power Options"))
                .menu_model(&vm_actions::power_menu("vm"))
                .build(),
        };
        buttons.widget.add_css_class("linked");
        buttons.widget.append(&buttons.primary);
        buttons.widget.append(&buttons.menu);
        buttons
    }
}

impl PowerButtons {
    pub fn update(&self, vm: &VcVm, connection: &VcConnection) {
        let primary = vm_actions::primary(vm);
        self.primary.set_icon_name(primary.icon);
        self.primary.set_action_name(Some(primary.action));
        let label = &primary.label;
        self.primary
            .update_property(&[gtk::accessible::Property::Label(label)]);
        let capabilities = connection.capabilities();
        let tooltip = if connection.provider().is_none() || capabilities.can(primary.power) {
            let keys = shortcuts::keys_of(primary.action);
            format!("{label} ({keys})")
        } else {
            gettext("{provider} can't do this").replace("{provider}", &connection.provider_name())
        };
        self.primary.set_tooltip_text(Some(&tooltip));
        self.widget.set_visible(!capabilities.power.is_empty());
    }

    /// For checking whether its menu is open.
    pub fn menu(&self) -> &gtk::MenuButton {
        &self.menu
    }
}
