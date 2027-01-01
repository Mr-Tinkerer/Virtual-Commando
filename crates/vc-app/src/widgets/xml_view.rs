// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! An editor for libvirt's XML that can also show what changed. It is not
//! only for VMs: networks and storage pools have the same kind of XML.

use std::cell::Cell;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, gio, glib};
use sourceview::prelude::*;

/// What is known about the text in the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlStatus {
    Checking,
    Valid,
    /// The host cannot check it here. libvirt still does when it is applied.
    NotChecked,
    /// libvirt's schema does not allow this.
    Invalid(String),
    /// It is not XML.
    Broken(String),
}

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/xml-view.ui")]
    pub struct VcXmlView {
        #[template_child]
        pub status_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub status: TemplateChild<gtk::Label>,
        #[template_child]
        pub scope: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub mode: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub copy_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub editor: TemplateChild<sourceview::View>,
        #[template_child]
        pub diff: TemplateChild<sourceview::View>,
        #[template_child]
        pub note: TemplateChild<gtk::Label>,
        /// The app itself changes the text.
        pub is_setting: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcXmlView {
        const NAME: &'static str = "VcXmlView";
        type Type = super::VcXmlView;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            sourceview::View::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcXmlView {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // The user changed the text.
                    glib::subclass::Signal::builder("edited").build(),
                    // The user switched between the text and the changes.
                    glib::subclass::Signal::builder("mode-changed").build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_up();
        }
    }
    impl WidgetImpl for VcXmlView {}
    impl BinImpl for VcXmlView {}
}

glib::wrapper! {
    pub struct VcXmlView(ObjectSubclass<imp::VcXmlView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn buffer(view: &sourceview::View) -> sourceview::Buffer {
    view.buffer().downcast().expect("it is a source view")
}

impl VcXmlView {
    /// Only shows `xml`.
    pub fn new_read_only(xml: &str) -> Self {
        let view: Self = glib::Object::new();
        let imp = view.imp();
        imp.mode.set_visible(false);
        imp.status_icon.set_visible(false);
        imp.note.set_visible(false);
        imp.status.set_label(&gettext(
            "You can look at this XML and copy it, but not change it",
        ));
        imp.editor.set_editable(false);
        view.set_text(xml);
        view
    }

    /// A dialog with the XML of something that has no form for it.
    pub fn show_read_only(parent: &impl IsA<gtk::Widget>, title: &str, xml: &str) {
        let content = adw::ToolbarView::builder()
            .content(&Self::new_read_only(xml))
            .build();
        content.add_top_bar(&adw::HeaderBar::new());
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(720)
            .content_height(560)
            .child(&content)
            .build();
        dialog.present(Some(parent));
    }

    /// The text below the XML.
    pub fn set_note(&self, text: &str) {
        self.imp().note.set_label(text);
    }

    fn set_up(&self) {
        let imp = self.imp();
        let language = sourceview::LanguageManager::default().language("xml");
        for view in [&*imp.editor, &*imp.diff] {
            let buffer = buffer(view);
            buffer.set_language(language.as_ref());
            buffer.set_highlight_matching_brackets(false);
        }
        for (view, name) in [
            (&*imp.editor, "XML".to_owned()),
            (&*imp.diff, gettext("Changes")),
        ] {
            view.upcast_ref::<gtk::Widget>()
                .update_property(&[gtk::accessible::Property::Label(&name)]);
        }
        let style = adw::StyleManager::default();
        style.connect_dark_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.update_colors()
        ));
        self.update_colors();
        buffer(&imp.editor).connect_changed(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| {
                if !view.imp().is_setting.get() {
                    view.emit_by_name::<()>("edited", &[]);
                }
            }
        ));
        imp.mode.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |mode| {
                if let Some(name) = mode.active_name() {
                    view.imp().stack.set_visible_child_name(&name);
                }
                view.emit_by_name::<()>("mode-changed", &[]);
            }
        ));
        imp.copy_button.connect_clicked(glib::clone!(
            #[weak(rename_to = view)]
            self,
            move |_| view.clipboard().set_text(&view.text())
        ));
    }

    fn update_colors(&self) {
        let is_dark = adw::StyleManager::default().is_dark();
        let name = if is_dark { "Adwaita-dark" } else { "Adwaita" };
        let scheme = sourceview::StyleSchemeManager::default().scheme(name);
        for view in [&*self.imp().editor, &*self.imp().diff] {
            buffer(view).set_style_scheme(scheme.as_ref());
        }
        let table = buffer(&self.imp().diff).tag_table();
        for (name, light, dark) in [
            ("added", "#d5f2e0", "#1d4a32"),
            ("removed", "#fbdcda", "#5a2522"),
        ] {
            let tag = table.lookup(name).unwrap_or_else(|| {
                let tag = gtk::TextTag::new(Some(name));
                table.add(&tag);
                tag
            });
            tag.set_paragraph_background(Some(if is_dark { dark } else { light }));
        }
    }

    pub fn text(&self) -> String {
        let buffer = buffer(&self.imp().editor);
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, true).into()
    }

    /// Keeps the cursor when nothing is different.
    pub fn set_text(&self, text: &str) {
        if self.text() == text {
            return;
        }
        self.imp().is_setting.set(true);
        let buffer = buffer(&self.imp().editor);
        // Undo must not bring back the text of another device.
        buffer.set_enable_undo(false);
        buffer.set_text(text);
        buffer.set_enable_undo(true);
        buffer.place_cursor(&buffer.start_iter());
        self.imp().is_setting.set(false);
    }

    #[cfg(test)]
    pub fn type_text(&self, text: &str) {
        buffer(&self.imp().editor).set_text(text);
    }

    /// Runs when the user changed the text.
    pub fn connect_edited(&self, react: impl Fn(&str) + 'static) {
        self.connect_closure(
            "edited",
            false,
            glib::closure_local!(move |view: Self| react(&view.text())),
        );
    }

    /// Runs when the user switched between Edit and Diff.
    pub fn connect_mode(&self, react: impl Fn() + 'static) {
        self.connect_closure(
            "mode-changed",
            false,
            glib::closure_local!(move |_: Self| react()),
        );
    }

    /// Lets the user switch between a part of the XML and all of it.
    pub fn show_scope(&self, settings: &gio::Settings, key: &str) {
        let scope = &self.imp().scope;
        scope.set_visible(true);
        settings.bind(key, &**scope, "active-name").build();
    }

    pub fn connect_scope(&self, react: impl Fn() + 'static) {
        self.imp()
            .scope
            .connect_active_name_notify(move |_| react());
    }

    /// Whether to show only a part.
    pub fn wants_section(&self) -> bool {
        self.imp().scope.active_name().as_deref() == Some("section")
    }

    pub fn set_can_change_scope(&self, can_change: bool) {
        self.imp().scope.set_sensitive(can_change);
    }

    /// Scrolls to a line, counted from 0.
    pub fn go_to_line(&self, line: i32) {
        let editor = &self.imp().editor;
        let buffer = buffer(editor);
        if let Some(position) = buffer.iter_at_line(line) {
            buffer.place_cursor(&position);
            editor.scroll_to_mark(&buffer.get_insert(), 0.0, true, 0.0, 0.1);
        }
    }

    pub fn shows_diff(&self) -> bool {
        self.imp().mode.active_name().as_deref() == Some("diff")
    }

    pub fn set_status(&self, status: &XmlStatus) {
        let (icon, class, text) = match status {
            XmlStatus::Checking => ("content-loading-symbolic", "dimmed", gettext("Checking…")),
            XmlStatus::Valid => (
                "object-select-symbolic",
                "success",
                gettext("Matches libvirt's schema"),
            ),
            XmlStatus::NotChecked => (
                "dialog-information-symbolic",
                "dimmed",
                gettext("libvirt checks this when you apply it"),
            ),
            XmlStatus::Invalid(error) => (
                "dialog-warning-symbolic",
                "warning",
                gettext("libvirt will not accept this: {error}").replace("{error}", error),
            ),
            XmlStatus::Broken(error) => (
                "dialog-error-symbolic",
                "error",
                gettext("This is not valid: {error}").replace("{error}", error),
            ),
        };
        let imp = self.imp();
        imp.status_icon.set_icon_name(Some(icon));
        for old in ["dimmed", "success", "warning", "error"] {
            imp.status_icon.remove_css_class(old);
        }
        imp.status_icon.add_css_class(class);
        imp.status.set_label(&text);
    }

    /// Shows how to get from `old` to `new`.
    pub fn set_diff(&self, old: &str, new: &str) {
        let buffer = buffer(&self.imp().diff);
        buffer.set_text("");
        let lines = diff_lines(old, new);
        if lines.iter().all(|(side, _)| *side == Side::Both) {
            buffer.set_text(&gettext("Nothing is different."));
            return;
        }
        for (side, line) in lines {
            let (mark, tag) = match side {
                Side::Both => ("  ", None),
                Side::Old => ("- ", Some("removed")),
                Side::New => ("+ ", Some("added")),
            };
            let mut end = buffer.end_iter();
            let text = format!("{mark}{line}\n");
            match tag {
                Some(tag) => buffer.insert_with_tags_by_name(&mut end, &text, &[tag]),
                None => buffer.insert(&mut end, &text),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Both,
    Old,
    New,
}

/// The longest common subsequence, which is fast enough for a definition.
fn diff_lines<'a>(old: &'a str, new: &'a str) -> Vec<(Side, &'a str)> {
    let old: Vec<_> = old.lines().collect();
    let new: Vec<_> = new.lines().collect();
    let width = new.len() + 1;
    // How many lines are the same from here to the end.
    let mut same = vec![0_u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            same[i * width + j] = if old[i] == new[j] {
                same[(i + 1) * width + j + 1] + 1
            } else {
                same[(i + 1) * width + j].max(same[i * width + j + 1])
            };
        }
    }
    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            result.push((Side::Both, old[i]));
            i += 1;
            j += 1;
        } else if same[(i + 1) * width + j] >= same[i * width + j + 1] {
            result.push((Side::Old, old[i]));
            i += 1;
        } else {
            result.push((Side::New, new[j]));
            j += 1;
        }
    }
    result.extend(old[i..].iter().map(|line| (Side::Old, *line)));
    result.extend(new[j..].iter().map(|line| (Side::New, *line)));
    result
}

/// Checks `xml` with one of libvirt's schemas, such as `domain.rng`.
pub async fn check_schema(schema: &str, xml: String) -> XmlStatus {
    let path = format!("/usr/share/libvirt/schemas/{schema}");
    if !std::path::Path::new(&path).exists() {
        return XmlStatus::NotChecked;
    }
    let flags = gio::SubprocessFlags::STDIN_PIPE
        | gio::SubprocessFlags::STDOUT_SILENCE
        | gio::SubprocessFlags::STDERR_PIPE;
    let arguments = ["xmllint", "--noout", "--nonet", "--relaxng", &path, "-"];
    let arguments = arguments.map(std::ffi::OsStr::new);
    let Ok(process) = gio::Subprocess::newv(&arguments, flags) else {
        return XmlStatus::NotChecked;
    };
    match process.communicate_utf8_future(Some(xml)).await {
        Ok(_) if process.has_exited() && process.exit_status() == 0 => XmlStatus::Valid,
        // 3 and 4 are about the text, and the others about the schema.
        Ok((_, errors)) if process.has_exited() && matches!(process.exit_status(), 3 | 4) => {
            XmlStatus::Invalid(schema_error(errors.as_deref().unwrap_or_default()))
        }
        other => {
            tracing::warn!("Could not check the XML: {other:?}");
            XmlStatus::NotChecked
        }
    }
}

/// The last error is the closest to the cause, because the ones before are
/// about what xmllint tried to read instead.
fn schema_error(errors: &str) -> String {
    let error = errors
        .lines()
        .filter_map(|line| line.split_once("validity error : "))
        .map(|(_, error)| error)
        .find(|error| !error.starts_with("Extra element") || errors.lines().count() < 4);
    error.unwrap_or(errors).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_lines_are_found() {
        let lines = diff_lines("a\nb\nc\nd", "a\nx\nc\nd\ne");
        assert_eq!(
            lines,
            [
                (Side::Both, "a"),
                (Side::Old, "b"),
                (Side::New, "x"),
                (Side::Both, "c"),
                (Side::Both, "d"),
                (Side::New, "e"),
            ]
        );
        assert_eq!(diff_lines("", "a"), [(Side::New, "a")]);
    }
}
