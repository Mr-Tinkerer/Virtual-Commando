// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Ctrl+Tab in the order in which the tabs were used last. As long as the user
//! holds Ctrl, each Tab goes one further back, and nothing is reordered. So one
//! press goes back and forth between two tabs. Each window has its own order.
//!
//! With the setting off, `AdwTabView` handles the keys, in the order of the
//! tab bar.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use crate::detached::about;
use crate::logging::steps::{N_, Step};
use crate::main_view::VcMainView;
use crate::settings;
use crate::tab::VcTab;

/// Going through the tabs while Ctrl is held.
pub struct Walk {
    /// The one that was used last comes first.
    tabs: Vec<VcTab>,
    position: usize,
}

impl VcMainView {
    /// The window calls this for the keys that the VM did not take, and for all
    /// while `is_walking`.
    pub fn handle_tab_key(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let is_tab = matches!(
            key,
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
        );
        let others = gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
        let is_ours = is_tab
            && state.contains(gdk::ModifierType::CONTROL_MASK)
            && !state.intersects(others)
            && settings::app().boolean("recent-tabs-first");
        if !is_ours {
            return glib::Propagation::Proceed;
        }
        self.walk(state.contains(gdk::ModifierType::SHIFT_MASK));
        glib::Propagation::Stop
    }

    pub fn is_walking(&self) -> bool {
        self.imp().walk.borrow().is_some()
    }

    fn walk(&self, backwards: bool) {
        let imp = self.imp();
        let walk = imp.walk.take();
        let mut walk = walk.unwrap_or_else(|| Walk {
            tabs: self.recent_tabs(),
            position: 0,
        });
        let count = walk.tabs.len();
        if count < 2 {
            return;
        }
        let step = if backwards { count - 1 } else { 1 };
        walk.position = (walk.position + step) % count;
        let tab = walk.tabs[walk.position].clone();
        imp.walk.replace(Some(walk));
        imp.is_walk_step.set(true);
        imp.tab_view.set_selected_page(&imp.tab_view.page(&tab));
        imp.is_walk_step.set(false);
    }

    /// The user let go of Ctrl, or does something else.
    pub fn end_walk(&self) {
        let Some(walk) = self.imp().walk.take() else {
            return;
        };
        if walk.position == 0 {
            return;
        }
        let step = Step::new("app.recent-tab", N_("Switch to a recent tab"));
        let tab = self.current_tab();
        about(step, tab.as_ref()).run(|| self.tab_used());
    }

    /// Notes that the current tab is the one that was used last.
    pub fn tab_used(&self) {
        let imp = self.imp();
        if imp.is_walk_step.get() {
            return;
        }
        // With the tabs that are gone, the order does not fit any more.
        imp.walk.take();
        if let Some(current) = self.current_tab() {
            let mut recent = imp.recent_tabs.borrow_mut();
            recent.retain(|tab| tab.upgrade().is_some_and(|tab| tab != current));
            recent.insert(0, current.downgrade());
        }
    }

    /// The tabs of this window. Those that were not used yet come last.
    fn recent_tabs(&self) -> Vec<VcTab> {
        let recent = self.imp().recent_tabs.borrow();
        let place = |tab: &VcTab| {
            let place = recent
                .iter()
                .position(|recent| recent.upgrade().as_ref() == Some(tab));
            place.unwrap_or(usize::MAX)
        };
        let mut tabs: Vec<VcTab> = self.tabs().into_iter().map(|(_, tab)| tab).collect();
        tabs.sort_by_key(place);
        tabs
    }
}
