// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Rows that show and change one setting each.
//!
//! Every row reads its value from the definition again after any change, so
//! rows that depend on each other, the XML view and Undo all stay in sync.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use virtual_commando_libvirt::DomainEdit;
use virtual_commando_xml::{Change, DeviceRef, DomainDef, Element, Item};

use super::changes::is_about_console;
use super::changes::touches_boot_order;
use super::{Mark, VcHardwareEditor};
use crate::logging::steps::{self, N_, Step};

/// Which part of the definition a row is about.
#[derive(Clone, Debug)]
pub enum Key {
    None,
    /// These paths of a part such as `os`. "=" is only its own text.
    Setting(&'static str, &'static [&'static str]),
    Device(DeviceRef, &'static [&'static str]),
    BootOrder,
    Vcpus,
    /// The console that the user chose, and the display that it needs.
    Console,
    /// The new size of the disk at this place.
    DiskSize(DeviceRef),
}

impl Key {
    pub fn is_in(&self, changes: &[Change], definition: &DomainDef) -> bool {
        let touches = |change: &Change, paths: &[&str]| {
            change.values.iter().any(|value| {
                paths.iter().any(|&path| match path {
                    "=" => value.path.is_empty(),
                    path => value.is_under(path),
                })
            })
        };
        changes.iter().any(|change| match (self, &change.item) {
            (Self::Console, _) => is_about_console(change, definition),
            (Self::None, _) => false,
            (Self::Setting(name, paths), Item::Setting(other)) => {
                name == other && touches(change, paths)
            }
            (
                Self::Device(device, paths),
                Item::Device {
                    // Everything about a new device is new.
                    old: Some(_),
                    new: Some(new),
                },
            ) => device == new && touches(change, paths),
            (Self::BootOrder, _) => touches_boot_order(change, definition),
            _ => false,
        })
    }
}

pub fn dot() -> gtk::Widget {
    gtk::Box::builder()
        .css_classes(["status-dot", "paused"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .visible(false)
        .accessible_role(gtk::AccessibleRole::Img)
        .build()
        .upcast()
}

pub fn set_dot(dot: &gtk::Widget, mark: Mark) {
    let is_visible = mark != Mark::None;
    dot.set_visible(is_visible);
    for (class, is_it) in [
        ("paused", !mark.is_outside()),
        ("outside", mark.is_outside()),
    ] {
        if is_it {
            dot.add_css_class(class);
        } else {
            dot.remove_css_class(class);
        }
    }
    // The box around it would still take up space at the start of a row.
    if let Some(parent) = dot.parent()
        && parent.has_css_class("prefixes")
    {
        parent.set_visible(is_visible);
    }
    let text = mark_text(mark);
    dot.set_tooltip_text(text.as_deref());
    dot.update_property(&[gtk::accessible::Property::Label(&text.unwrap_or_default())]);
}

pub fn mark_text(mark: Mark) -> Option<String> {
    match mark {
        Mark::None => None,
        Mark::Changed => Some(gettext("Changed")),
        Mark::Waits => Some(gettext("Changed · applies after shutdown")),
        Mark::NeedsRestart => Some(gettext("Changed · applies after a restart")),
        Mark::Outside => Some(gettext("Changed outside the app")),
        Mark::OutsideLive => Some(gettext("Changed outside the app · lasts until shutdown")),
        Mark::OutsideWaits => Some(gettext("Changed outside the app · applies after shutdown")),
    }
}

type Update = Box<dyn Fn(&VcHardwareEditor)>;

/// The right side of the editor for one page.
pub struct Form {
    editor: glib::WeakRef<VcHardwareEditor>,
    page: adw::PreferencesPage,
    group: RefCell<adw::PreferencesGroup>,
    advanced: RefCell<Option<adw::ExpanderRow>>,
    /// Every "Advanced" row.
    expanders: RefCell<Vec<adw::ExpanderRow>>,
    updates: RefCell<Vec<Update>>,
    is_syncing: Cell<bool>,
    /// The rows whose text cannot be used.
    errors: RefCell<HashSet<usize>>,
    /// Looks at such a row again. The number is the one in `errors`.
    rechecks: RefCell<Vec<(usize, Update)>>,
}

impl Form {
    pub fn new(editor: &VcHardwareEditor) -> Rc<Self> {
        Rc::new(Self {
            editor: editor.downgrade(),
            page: adw::PreferencesPage::new(),
            group: RefCell::default(),
            advanced: RefCell::default(),
            expanders: RefCell::default(),
            updates: RefCell::default(),
            is_syncing: Cell::default(),
            errors: RefCell::default(),
            rechecks: RefCell::default(),
        })
    }

    pub fn widget(&self) -> &adw::PreferencesPage {
        &self.page
    }

    pub fn editor(&self) -> glib::WeakRef<VcHardwareEditor> {
        self.editor.clone()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.borrow().is_empty()
    }

    /// Makes every row show the current value.
    pub fn sync(&self, editor: &VcHardwareEditor) {
        if self.is_syncing.replace(true) {
            return;
        }
        for update in &*self.updates.borrow() {
            update(editor);
        }
        self.is_syncing.set(false);
        // Only now it is clear which rows are hidden.
        for (id, recheck) in &*self.rechecks.borrow() {
            if self.errors.borrow().contains(id) {
                recheck(editor);
            }
        }
    }

    /// Whether the settings have this row now. It can still be inside of a
    /// closed "Advanced" row.
    fn has_row(&self, row: &impl IsA<gtk::Widget>) -> bool {
        std::iter::successors(Some(row.clone().upcast()), gtk::Widget::parent)
            .take_while(|widget| widget != self.page.upcast_ref::<gtk::Widget>())
            .all(|widget| widget.get_visible())
    }

    /// The following rows go into a new group.
    pub fn group(&self, title: &str, description: &str) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title(title).build();
        if !description.is_empty() {
            group.set_description(Some(description));
        }
        self.page.add(&group);
        self.group.replace(group.clone());
        self.advanced.take();
        group
    }

    /// The following rows go behind an "Advanced" row, until the next group.
    pub fn advanced(&self) -> adw::ExpanderRow {
        let row = adw::ExpanderRow::builder()
            .title(gettext("Advanced"))
            .build();
        self.group.borrow().add(&row);
        self.expanders.borrow_mut().push(row.clone());
        self.advanced.replace(Some(row.clone()));
        row
    }

    /// Opens what is open in `old`, an earlier form for the same page.
    pub fn expand_like(&self, old: &Self) {
        let old = old.expanders.borrow();
        for (row, old) in self.expanders.borrow().iter().zip(old.iter()) {
            row.set_expanded(old.is_expanded());
        }
    }

    pub fn add(&self, row: &impl IsA<gtk::Widget>) {
        match &*self.advanced.borrow() {
            Some(advanced) => advanced.add_row(row),
            None => self.group.borrow().add(row),
        }
    }

    pub fn on_update(&self, update: impl Fn(&VcHardwareEditor) + 'static) {
        self.updates.borrow_mut().push(Box::new(update));
    }

    pub fn show_if(
        &self,
        widget: &impl IsA<gtk::Widget>,
        condition: impl Fn(&DomainEdit) -> bool + 'static,
    ) {
        let widget = widget.clone().upcast::<gtk::Widget>();
        self.on_update(move |editor| {
            widget.set_visible(editor.read(&condition).unwrap_or(false));
        });
    }

    fn change(&self, change: impl FnOnce(&mut DomainEdit)) {
        if !self.is_syncing.get()
            && let Some(editor) = self.editor.upgrade()
        {
            editor.change(change);
        }
    }

    /// Adds the help and the dot, whose tooltip says what it means.
    fn track(&self, row: &impl IsA<adw::ActionRow>, help: &str, key: Key) {
        let row = row.upcast_ref::<adw::ActionRow>();
        row.set_use_markup(false);
        row.set_subtitle(help);
        let dot = dot();
        row.add_prefix(&dot);
        self.forget_on_click(row, &key);
        self.on_update(move |editor| set_dot(&dot, editor.mark(&key)));
    }

    /// The dot of what another program changed goes away with a click.
    fn forget_on_click(&self, row: &adw::ActionRow, key: &Key) {
        let click = gtk::GestureClick::new();
        // The row still gets it too.
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (editor, key) = (self.editor(), key.clone());
        click.connect_pressed(move |_, _, _, _| {
            if let Some(editor) = editor.upgrade() {
                editor.forget_outside(&key);
            }
        });
        row.add_controller(click);
    }

    /// One of `options`. A current value that is not among them is added. `help`
    /// explains the chosen one.
    #[expect(clippy::too_many_arguments, reason = "every row needs all of them")]
    pub fn choice<T: Clone + PartialEq + 'static>(
        self: &Rc<Self>,
        title: &str,
        help: impl Fn(&T) -> String + 'static,
        key: Key,
        options: Vec<T>,
        label: impl Fn(&T) -> String + 'static,
        get: impl Fn(&DomainEdit) -> T + 'static,
        set: impl Fn(&mut DomainEdit, &T) + 'static,
    ) -> adw::ComboRow {
        self.choice_with_warning(title, help, key, options, label, get, set, |_, _| None)
    }

    /// Like `choice`, but `warn` can make a dialog that is shown before a value
    /// is used. Its response for that is "change".
    #[expect(clippy::too_many_arguments, reason = "every row needs all of them")]
    pub fn choice_with_warning<T: Clone + PartialEq + 'static>(
        self: &Rc<Self>,
        title: &str,
        help: impl Fn(&T) -> String + 'static,
        key: Key,
        options: Vec<T>,
        label: impl Fn(&T) -> String + 'static,
        get: impl Fn(&DomainEdit) -> T + 'static,
        set: impl Fn(&mut DomainEdit, &T) + 'static,
        warn: impl Fn(&DomainEdit, &T) -> Option<adw::AlertDialog> + 'static,
    ) -> adw::ComboRow {
        let texts: Vec<_> = options.iter().map(&label).collect();
        let texts: Vec<_> = texts.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&texts);
        let row = adw::ComboRow::builder().title(title).model(&model).build();
        show_all_text(&row);
        if options.len() > 12 {
            let text = gtk::PropertyExpression::new(
                gtk::StringObject::static_type(),
                gtk::Expression::NONE,
                "string",
            );
            row.set_expression(Some(&text));
            row.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
            row.set_enable_search(true);
        }
        self.track(&row, "", key);
        let options = Rc::new(RefCell::new(options));
        let weak = row.downgrade();
        let get = Rc::new(get);
        let current = Rc::clone(&get);
        let known = Rc::clone(&options);
        self.on_update(move |editor| {
            let (Some(row), Some(value)) = (weak.upgrade(), editor.read(&*current)) else {
                return;
            };
            row.set_subtitle(&help(&value));
            let position = known.borrow().iter().position(|option| *option == value);
            let position = position.unwrap_or_else(|| {
                model.append(&label(&value));
                known.borrow_mut().push(value);
                known.borrow().len() - 1
            });
            row.set_selected(position as u32);
            // There is nothing else to choose.
            if known.borrow().len() < 2 {
                row.add_css_class("read-only");
            } else {
                row.remove_css_class("read-only");
            }
        });
        let form = Rc::downgrade(self);
        let title = title.to_owned();
        // It must be possible to look around without losing anything.
        let pick = Rc::new(move |editor: &VcHardwareEditor, value: &T| {
            editor.pick(&title, &*get, &set, value);
        });
        row.connect_selected_notify(move |row| {
            let value = options.borrow().get(row.selected() as usize).cloned();
            let (Some(form), Some(value)) = (form.upgrade(), value) else {
                return;
            };
            let Some(editor) = form.editor.upgrade().filter(|_| !form.is_syncing.get()) else {
                return;
            };
            let Some(question) = editor.read(|edit| warn(edit, &value)).flatten() else {
                pick(&editor, &value);
                return;
            };
            // It only changes after a yes.
            form.sync(&editor);
            let pick = Rc::clone(&pick);
            let step = Step::new("vm.change-setting", N_("Question: change this setting?"));
            steps::on_answer(
                &question,
                step.vm(editor.vm()),
                glib::clone!(
                    #[weak]
                    editor,
                    move |answer| {
                        if answer == "change" {
                            pick(&editor, &value);
                        }
                    }
                ),
            );
            // The list that had the focus is gone. Without this, another widget
            // gets it.
            let row = row.downgrade();
            question.connect_closed(move |_| {
                let row = row.clone();
                glib::idle_add_local_once(move || {
                    if let Some(row) = row.upgrade() {
                        row.grab_focus();
                    }
                });
            });
            question.present(Some(&editor));
        });
        self.add(&row);
        row
    }

    pub fn switch(
        self: &Rc<Self>,
        title: &str,
        help: &str,
        key: Key,
        get: impl Fn(&DomainEdit) -> bool + 'static,
        set: impl Fn(&mut DomainEdit, bool) + 'static,
    ) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder().title(title).build();
        self.track(&row, help, key);
        let weak = row.downgrade();
        self.on_update(move |editor| {
            if let (Some(row), Some(value)) = (weak.upgrade(), editor.read(&get)) {
                row.set_active(value);
            }
        });
        let form = Rc::downgrade(self);
        row.connect_active_notify(move |row| {
            if let Some(form) = form.upgrade() {
                form.change(|edit| set(edit, row.is_active()));
            }
        });
        self.add(&row);
        row
    }

    /// `range` has the lowest and highest value and the size of a step.
    pub fn number(
        self: &Rc<Self>,
        title: &str,
        help: &str,
        key: Key,
        range: (u64, u64, u64),
        get: impl Fn(&DomainEdit) -> u64 + 'static,
        set: impl Fn(&mut DomainEdit, u64) + 'static,
    ) -> adw::SpinRow {
        let (min, max, step) = range;
        let adjustment = gtk::Adjustment::new(
            min as f64,
            min as f64,
            max as f64,
            step as f64,
            step as f64 * 4.0,
            0.0,
        );
        let row = adw::SpinRow::builder()
            .title(title)
            .adjustment(&adjustment)
            .numeric(true)
            .build();
        self.track(&row, help, key);
        let weak = row.downgrade();
        self.on_update(move |editor| {
            if let (Some(row), Some(value)) = (weak.upgrade(), editor.read(&get)) {
                let value = value as f64;
                // The host may have allowed more or less in the past.
                adjustment.set_lower(value.min(adjustment.lower()));
                adjustment.set_upper(value.max(adjustment.upper()));
                if row.value() != value {
                    row.set_value(value);
                }
            }
        });
        let form = Rc::downgrade(self);
        row.connect_value_notify(move |row| {
            if let Some(form) = form.upgrade() {
                form.change(|edit| set(edit, row.value() as u64));
            }
        });
        self.add(&row);
        row
    }

    /// A slider below `row` for the same number, up to what `max` returns.
    /// `label` names the numbers along it.
    pub fn slider(
        self: &Rc<Self>,
        row: &adw::SpinRow,
        max: impl Fn(&DomainEdit) -> u64 + 'static,
        label: impl Fn(u64) -> String + 'static,
    ) -> gtk::Scale {
        let numbers = row.adjustment();
        let (min, step) = (numbers.lower(), numbers.step_increment());
        let scale = gtk::Scale::builder()
            .adjustment(&gtk::Adjustment::new(min, min, min, step, step * 4.0, 0.0))
            .hexpand(true)
            .margin_start(6)
            .margin_end(6)
            .margin_bottom(6)
            .build();
        scale.update_property(&[gtk::accessible::Property::Label(&row.title())]);
        // Otherwise, scrolling through the page changes the number.
        let controllers = scale.observe_controllers();
        let controllers: Vec<_> = controllers.into_iter().flatten().collect();
        for controller in controllers {
            if let Ok(controller) = controller.downcast::<gtk::EventControllerScroll>() {
                scale.remove_controller(&controller);
            }
        }
        let slider = adw::PreferencesRow::builder()
            .activatable(false)
            .focusable(false)
            .child(&scale)
            .build();
        row.add_css_class("has-slider");
        self.add(&slider);

        self.on_update(glib::clone!(
            #[weak]
            row,
            #[weak]
            scale,
            move |editor| {
                let range = scale.adjustment();
                let max = editor.read(&max).unwrap_or_default() as f64;
                let max = max.max(row.value());
                if range.upper() != max {
                    range.set_upper(max);
                    scale.clear_marks();
                    for number in marks(max as u64) {
                        let text = label(number);
                        scale.add_mark(number as f64, gtk::PositionType::Bottom, Some(&text));
                    }
                }
                range.set_value(row.value());
                scale.set_sensitive(row.is_sensitive() && max > min);
            }
        ));
        let form = Rc::downgrade(self);
        scale.connect_value_changed(glib::clone!(
            #[weak]
            row,
            move |scale| {
                if form.upgrade().is_some_and(|form| !form.is_syncing.get()) {
                    row.set_value(on_step(
                        scale.value(),
                        min,
                        scale.adjustment().upper(),
                        step,
                    ));
                    // It may have been at this step already.
                    if scale.value() != row.value() {
                        scale.set_value(row.value());
                    }
                }
            }
        ));
        scale
    }

    /// `check` returns what is wrong with a text. Such a text is not used.
    pub fn text(
        self: &Rc<Self>,
        title: &str,
        key: Key,
        check: impl Fn(&DomainEdit, &str) -> Option<String> + 'static,
        get: impl Fn(&DomainEdit) -> String + 'static,
        set: impl Fn(&mut DomainEdit, &str) + 'static,
    ) -> adw::EntryRow {
        let row = adw::EntryRow::builder().title(title).build();
        self.entry(row, key, check, get, set)
    }

    /// Like `text`, but hidden until the user wants to see it.
    pub fn password(
        self: &Rc<Self>,
        title: &str,
        key: Key,
        check: impl Fn(&DomainEdit, &str) -> Option<String> + 'static,
        get: impl Fn(&DomainEdit) -> String + 'static,
        set: impl Fn(&mut DomainEdit, &str) + 'static,
    ) -> adw::EntryRow {
        let row = adw::PasswordEntryRow::builder().title(title).build();
        self.entry(row.upcast(), key, check, get, set)
    }

    fn entry(
        self: &Rc<Self>,
        row: adw::EntryRow,
        key: Key,
        check: impl Fn(&DomainEdit, &str) -> Option<String> + 'static,
        get: impl Fn(&DomainEdit) -> String + 'static,
        set: impl Fn(&mut DomainEdit, &str) + 'static,
    ) -> adw::EntryRow {
        let id = self.updates.borrow().len();
        // What was stored for the text that the user typed. That can be a bit
        // different, such as without a space at the end.
        let typed = Rc::new(RefCell::new(None::<String>));
        let get = Rc::new(get);
        let dot = dot();
        row.add_prefix(&dot);
        let problem = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .visible(false)
            .build();
        row.add_suffix(&problem);
        let weak = row.downgrade();
        let form = Rc::downgrade(self);
        let (stored, read) = (typed.clone(), get.clone());
        self.on_update(move |editor| {
            let (Some(row), Some(form)) = (weak.upgrade(), form.upgrade()) else {
                return;
            };
            set_dot(&dot, editor.mark(&key));
            let value = editor.read(&*read).unwrap_or_default();
            // Another text would move the cursor while the user types.
            if stored.borrow().as_ref() == Some(&value) {
                return;
            }
            stored.take();
            if !form.errors.borrow().contains(&id) && row.text() != value {
                row.set_text(&value);
            }
        });
        let weak = row.downgrade();
        let form = Rc::downgrade(self);
        let (stored, read, icon) = (typed.clone(), get.clone(), problem.clone());
        let recheck = move |editor: &VcHardwareEditor| {
            let (Some(row), Some(form)) = (weak.upgrade(), form.upgrade()) else {
                return;
            };
            if form.has_row(&row) {
                // Another setting can decide what is wrong.
                row.emit_by_name::<()>("changed", &[]);
                return;
            }
            // Nobody could correct it there.
            form.errors.borrow_mut().remove(&id);
            show_problem(&row, &icon, None);
            stored.take();
            form.is_syncing.set(true);
            row.set_text(&editor.read(&*read).unwrap_or_default());
            form.is_syncing.set(false);
            editor.update_buttons();
        };
        self.rechecks.borrow_mut().push((id, Box::new(recheck)));
        let form = Rc::downgrade(self);
        row.connect_changed(move |row| {
            let Some(form) = form.upgrade() else { return };
            let Some(editor) = form.editor.upgrade() else {
                return;
            };
            if form.is_syncing.get() {
                return;
            }
            let text = row.text();
            let wrong = editor.read(|edit| check(edit, &text)).flatten();
            show_problem(row, &problem, wrong.as_deref());
            if wrong.is_some() {
                form.errors.borrow_mut().insert(id);
                editor.update_buttons();
            } else {
                form.errors.borrow_mut().remove(&id);
                form.change(|edit| {
                    set(edit, &text);
                    typed.replace(Some(get(edit)));
                });
            }
        });
        self.add(&row);
        row
    }

    /// Something that is only there to read, which is grey, or that a button
    /// at its end changes. The text can always be copied.
    pub fn info(
        &self,
        title: &str,
        key: Key,
        get: impl Fn(&VcHardwareEditor) -> String + 'static,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(title)
            .use_markup(false)
            .subtitle_selectable(true)
            .css_classes(["property", "read-only"])
            .build();
        let dot = dot();
        row.add_prefix(&dot);
        self.forget_on_click(&row, &key);
        let weak = row.downgrade();
        self.on_update(move |editor| {
            set_dot(&dot, editor.mark(&key));
            if let Some(row) = weak.upgrade() {
                row.set_subtitle(&get(editor));
            }
        });
        self.add(&row);
        row
    }

    /// A button at the end of `row`.
    pub fn button(
        &self,
        row: &impl IsA<gtk::Widget>,
        label: &str,
        react: impl Fn(&VcHardwareEditor) + 'static,
    ) -> gtk::Button {
        let button = gtk::Button::builder()
            .label(label)
            .use_underline(true)
            .valign(gtk::Align::Center)
            .build();
        let editor = self.editor.clone();
        button.connect_clicked(move |_| {
            if let Some(editor) = editor.upgrade() {
                react(&editor);
            }
        });
        if let Some(row) = row.dynamic_cast_ref::<adw::ActionRow>() {
            row.add_suffix(&button);
            show_if_read_only(row, &button);
            button.connect_visible_notify(glib::clone!(
                #[weak]
                row,
                move |button| show_if_read_only(&row, button)
            ));
        } else if let Some(row) = row.dynamic_cast_ref::<adw::EntryRow>() {
            row.add_suffix(&button);
        }
        button
    }
}

/// Makes a row grey while none of the buttons beside `button` is there.
fn show_if_read_only(row: &adw::ActionRow, button: &gtk::Button) {
    let mut place = button.parent().and_then(|parent| parent.first_child());
    while let Some(widget) = place {
        if widget.is::<gtk::Button>() && widget.get_visible() {
            row.remove_css_class("read-only");
            return;
        }
        place = widget.next_sibling();
    }
    row.add_css_class("read-only");
}

/// Shows what is wrong with the text of `row`, if anything.
fn show_problem(row: &adw::EntryRow, icon: &gtk::Image, wrong: Option<&str>) {
    icon.set_visible(wrong.is_some());
    icon.set_tooltip_text(wrong);
    let description = wrong.unwrap_or_default();
    row.upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Description(description)]);
    if wrong.is_some() {
        row.add_css_class("error");
    } else {
        row.remove_css_class("error");
    }
}

/// A dialog for `choice_with_warning`.
pub fn warning(heading: &str, body: &str, change: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("_Cancel"));
    dialog.add_response("change", change);
    dialog.set_response_appearance("change", adw::ResponseAppearance::Destructive);
    dialog
}

/// Where a slider up to `max` has a label: the last few powers of two, so that
/// they do not touch each other.
fn marks(max: u64) -> impl Iterator<Item = u64> {
    let powers = (0..u64::BITS).map(|power| 1 << power);
    powers.filter(move |power| *power <= max && *power > max / 9)
}

/// The next full step. The ends always work.
fn on_step(value: f64, min: f64, max: f64, step: f64) -> f64 {
    if value >= max {
        return max;
    }
    ((value / step).round() * step).clamp(min, max)
}

/// So much of a chosen value always fits into its row.
const VALUE_CHARS: usize = 24;

/// What a row shows for a chosen value. If it is long, that is without the
/// explanation in parentheses at its end.
fn short_value(text: &str) -> &str {
    match text.rfind(" (") {
        Some(at) if text.ends_with(')') && text.chars().count() > VALUE_CHARS => &text[..at],
        _ => text,
    }
}

/// By default, a combo row cuts off long texts as soon as its title or help
/// needs the space, and its list cuts them off as well. Here the help gets
/// another line instead, and the list is as wide as its texts.
fn show_all_text(row: &adw::ComboRow) {
    let factory = text_factory(|item, label| {
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_xalign(1.0);
        item.set_child(Some(label));
    });
    factory.connect_bind(|_, item| {
        if let Some((text, label)) = text_and_label(item) {
            let short = short_value(&text);
            label.set_label(short);
            label.set_width_chars(short.chars().count().min(VALUE_CHARS) as i32);
            label.set_tooltip_text((short.chars().count() > VALUE_CHARS).then_some(short));
        }
    });
    row.set_factory(Some(&factory));

    grey_out(row, HashMap::new());
}

/// Makes some options of a list grey. They cannot be chosen, and have a short
/// reason behind them.
pub fn grey_out(row: &adw::ComboRow, reasons: HashMap<u32, String>) {
    row.set_list_factory(Some(&list_factory(row, reasons)));
}

/// Like `grey_out`, for reasons that depend on other settings.
pub fn grey_out_when(
    form: &Form,
    row: &adw::ComboRow,
    reasons: impl Fn(&DomainEdit) -> HashMap<u32, String> + 'static,
) {
    let row = row.downgrade();
    let old = RefCell::new(HashMap::new());
    form.on_update(move |editor| {
        let (Some(row), Some(new)) = (row.upgrade(), editor.read(&reasons)) else {
            return;
        };
        if *old.borrow() != new {
            old.replace(new.clone());
            grey_out(&row, new);
        }
    });
}

fn list_factory(row: &adw::ComboRow, reasons: HashMap<u32, String>) -> gtk::SignalListItemFactory {
    let row = row.downgrade();
    let factory = text_factory(move |item, label| {
        let check = gtk::Image::builder()
            .icon_name("object-select-symbolic")
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        // What the list itself calls selected is the option under the pointer.
        let mark = {
            let (row, item, check) = (row.clone(), item.downgrade(), check.downgrade());
            move || {
                if let (Some(row), Some(item), Some(check)) =
                    (row.upgrade(), item.upgrade(), check.upgrade())
                {
                    let option = item.item();
                    let is_chosen = option.is_some() && option == row.selected_item();
                    check.set_opacity(f64::from(u8::from(is_chosen)));
                }
            }
        };
        item.connect_item_notify({
            let mark = mark.clone();
            move |_| mark()
        });
        // The list can stay in memory while it is closed.
        check.connect_map(move |_| mark());
        let content = gtk::Box::builder().spacing(6).build();
        content.append(label);
        content.append(&check);
        item.set_child(Some(&content));
    });
    factory.connect_bind(move |_, item| {
        if let Some((text, label)) = text_and_label(item) {
            let position = item.downcast_ref().map(gtk::ListItem::position);
            let reason = position.and_then(|position| reasons.get(&position));
            label.set_label(&match reason {
                Some(reason) => format!("{text} · {reason}"),
                None => text.into(),
            });
            label.set_sensitive(reason.is_none());
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_activatable(reason.is_none());
                item.set_selectable(reason.is_none());
            }
        }
    });
    factory
}

fn text_factory(
    set_up: impl Fn(&gtk::ListItem, &gtk::Label) + 'static,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            set_up(item, &gtk::Label::builder().xalign(0.0).build());
        }
    });
    factory
}

fn text_and_label(item: &glib::Object) -> Option<(glib::GString, gtk::Label)> {
    let item = item.downcast_ref::<gtk::ListItem>()?;
    let text = item.item().and_downcast::<gtk::StringObject>()?.string();
    let child = item.child()?;
    let label = child.downcast::<gtk::Label>();
    let label = label.or_else(|content| {
        let first = content.first_child().and_downcast::<gtk::Label>();
        first.ok_or(content)
    });
    Some((text, label.ok()?))
}

/// For a text that can be anything.
pub fn anything(_: &DomainEdit, _: &str) -> Option<String> {
    None
}

pub fn not_empty(_: &DomainEdit, text: &str) -> Option<String> {
    text.trim()
        .is_empty()
        .then(|| gettext("This cannot be empty"))
}

/// For the full path of something on the host.
pub fn absolute_path(_: &DomainEdit, text: &str) -> Option<String> {
    (!text.starts_with('/')).then(|| gettext("The path has to start with “/”"))
}

pub fn empty_or_path(edit: &DomainEdit, text: &str) -> Option<String> {
    absolute_path(edit, text).filter(|_| !text.is_empty())
}

pub fn port(_: &DomainEdit, text: &str) -> Option<String> {
    let is_port = text.parse::<u16>().is_ok_and(|port| port > 0);
    (!is_port).then(|| gettext("A port is a number from 1 to 65535"))
}

/// Reads something of the device at `place`. The device can be gone for a
/// moment, until the page changes.
pub fn get<T: Default, R: Fn(&Element) -> T + Clone + 'static>(
    place: &DeviceRef,
    read: R,
) -> impl Fn(&DomainEdit) -> T + Clone + use<T, R> {
    let place = place.clone();
    move |edit| {
        let device = edit.definition.device(&place);
        device.map(&read).unwrap_or_default()
    }
}

/// Changes something of the device at `place`.
pub fn set<T, W: Fn(&mut Element, T) + 'static>(
    place: &DeviceRef,
    write: W,
) -> impl Fn(&mut DomainEdit, T) + use<T, W> {
    let place = place.clone();
    move |edit, value| {
        if let Some(device) = edit.definition.device_mut(&place) {
            write(device, value);
        }
    }
}

/// The same as `set`, for values that are borrowed.
pub fn set_to<T: ?Sized, W: Fn(&mut Element, &T) + 'static>(
    place: &DeviceRef,
    write: W,
) -> impl Fn(&mut DomainEdit, &T) + use<T, W> {
    let place = place.clone();
    move |edit, value| {
        if let Some(device) = edit.definition.device_mut(&place) {
            write(device, value);
        }
    }
}

/// An empty text means that nothing is set.
pub fn non_empty(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

/// The label for a choice where nothing is set.
pub fn or_default<T: ToString>(value: &Option<T>) -> String {
    value
        .as_ref()
        .map_or_else(|| gettext("Default"), T::to_string)
}

/// Whether the host can do something. When it does not tell anything, that is
/// left to libvirt.
pub fn offers<T: PartialEq>(host: Option<&Vec<T>>, wanted: &T) -> bool {
    host.is_none_or(|host| host.is_empty() || host.contains(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_have_a_few_labels() {
        let of = |max| marks(max).collect::<Vec<_>>();
        assert_eq!(of(1), [1]);
        assert_eq!(of(16), [2, 4, 8, 16]);
        assert_eq!(of(62_000), [8192, 16384, 32768]);
    }

    #[test]
    fn sliders_move_in_steps() {
        let memory = |value| on_step(value, 64.0, 1000.0, 256.0);
        assert_eq!(memory(64.0), 64.0);
        assert_eq!(memory(300.0), 256.0);
        assert_eq!(memory(999.0), 1000.0);
        assert_eq!(memory(1000.0), 1000.0);
    }

    #[test]
    fn long_values_lose_their_explanation() {
        assert_eq!(
            short_value("Same as the host (host-passthrough)"),
            "Same as the host"
        );
        assert_eq!(short_value("SPICE (remote)"), "SPICE (remote)");
        let name = "A long name without an explanation";
        assert_eq!(short_value(name), name);
    }
}
