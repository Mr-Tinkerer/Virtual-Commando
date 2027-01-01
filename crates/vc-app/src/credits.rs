// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Names everything by others that the app uses, with the license texts (doc 03,
//! section 3.14). They are part of the app, so this works offline.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{CompositeTemplate, gio, glib};
use virtual_commando_xml::Element;

use crate::config;
use crate::logging::steps::{N_, Step};

/// What `license` of an entry says if there is none.
const TRADEMARK: &str = "trademark";

/// In characters.
const LICENSE_WIDTH: usize = 20;

/// One project.
#[derive(Debug, Default, PartialEq, Eq)]
struct Entry {
    name: String,
    /// What the app uses it for. Of a crate, what it says about itself.
    about: String,
    version: Option<String>,
    license: String,
    notice: Option<String>,
    link: String,
    /// The IDs of the license and notice texts.
    texts: Vec<String>,
}

impl Entry {
    fn new(item: &Element) -> Self {
        let value = |name| item.attribute(name).map(str::to_owned);
        let texts = item.attribute("texts").unwrap_or_default();
        Self {
            name: value("name").unwrap_or_default(),
            about: item.text().trim().into(),
            version: value("version"),
            license: value("license").unwrap_or_else(|| TRADEMARK.into()),
            notice: value("notice"),
            link: value("link").unwrap_or_default(),
            texts: texts.split_whitespace().map(str::to_owned).collect(),
        }
    }

    fn license_name(&self) -> String {
        if self.license == TRADEMARK {
            gettext("Trademark")
        } else {
            self.license.clone()
        }
    }

    fn fits(&self, search: &str) -> bool {
        [&self.name, &self.license_name()]
            .iter()
            .any(|text| text.to_lowercase().contains(search))
    }
}

/// The two data files. One is written by `build-aux/credits.py`.
#[derive(Default)]
struct Credits {
    /// With the `id` of each group.
    groups: Vec<(String, Vec<Entry>)>,
    texts: HashMap<String, String>,
}

impl Credits {
    fn parse(others: &str, crates: &str) -> Result<Self, String> {
        let read = |xml| Element::parse(xml).map_err(|error| error.to_string());
        let (others, crates) = (read(others)?, read(crates)?);
        let entries = |parent: &Element| parent.all("item").map(Entry::new).collect();
        let mut groups: Vec<_> = others
            .all("group")
            .map(|group| {
                let id = group.attribute("id").unwrap_or_default();
                (id.to_owned(), entries(group))
            })
            .collect();
        // The longest one, and the one with the fewest names that people know.
        groups.push(("crates".into(), entries(&crates)));
        let texts = others.all("text").chain(crates.all("text"));
        let texts = texts.filter_map(|text| {
            let id = text.attribute("id")?;
            Some((id.to_owned(), text.text().to_owned()))
        });
        Ok(Self {
            groups,
            texts: texts.collect(),
        })
    }

    fn load() -> Result<Self, String> {
        let read = |name| {
            let path = format!("{}/{name}", config::RESOURCE_BASE_PATH);
            let data = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE);
            let data = data.map_err(|error| error.to_string())?;
            String::from_utf8(data.to_vec()).map_err(|error| error.to_string())
        };
        Self::parse(&read("credits.xml")?, &read("credits-crates.xml")?)
    }
}

/// The title and the description of a group.
fn heading(group: &str) -> (String, String) {
    match group {
        "libraries" => (gettext("Libraries"), String::new()),
        "programs" => (gettext("Programs"), String::new()),
        "artwork" => (
            gettext("Artwork"),
            gettext(
                "OS logos are trademarks of their owners. They only show which system a VM runs, and don’t mean that anyone endorses this app.",
            ),
        ),
        "build-tools" => (gettext("Build Tools"), String::new()),
        "crates" => (gettext("Rust Crates"), String::new()),
        other => (other.into(), String::new()),
    }
}

/// Of the libraries that tell it.
fn version_in_use(name: &str) -> Option<String> {
    let (major, minor, micro) = match name {
        "GTK" => (
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version(),
        ),
        "libadwaita" => (
            adw::major_version(),
            adw::minor_version(),
            adw::micro_version(),
        ),
        _ => return None,
    };
    Some(format!("{major}.{minor}.{micro}"))
}

mod imp {
    use super::*;

    #[derive(Default, CompositeTemplate)]
    #[template(resource = "/io/github/Mr_Tinkerer/VirtualCommando/credits.ui")]
    pub struct VcCredits {
        #[template_child]
        pub pages: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub search: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub results: TemplateChild<gtk::Stack>,
        #[template_child]
        pub groups: TemplateChild<gtk::Box>,
        pub(super) credits: RefCell<Rc<Credits>>,
        /// The groups with their rows, in the order of `credits`.
        pub rows: RefCell<Vec<(adw::PreferencesGroup, Vec<adw::ActionRow>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VcCredits {
        const NAME: &'static str = "VcCredits";
        type Type = super::VcCredits;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            Self::Type::bind_template_callbacks(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for VcCredits {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().fill();
        }
    }

    impl WidgetImpl for VcCredits {}
    impl AdwDialogImpl for VcCredits {}
}

glib::wrapper! {
    pub struct VcCredits(ObjectSubclass<imp::VcCredits>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget,
            gtk::ShortcutManager;
}

impl Default for VcCredits {
    fn default() -> Self {
        glib::Object::new()
    }
}

#[gtk::template_callbacks]
impl VcCredits {
    fn fill(&self) {
        let imp = self.imp();
        let credits = Credits::load().unwrap_or_else(|error| {
            tracing::error!("could not read the credits: {error}");
            Credits::default()
        });
        let credits = Rc::new(credits);
        imp.credits.replace(Rc::clone(&credits));
        let mut all_rows = Vec::new();
        for (group_index, (id, entries)) in credits.groups.iter().enumerate() {
            let (title, description) = heading(id);
            let group = adw::PreferencesGroup::builder()
                .title(title)
                .description(description)
                .build();
            let mut rows = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                let row = row(entry);
                row.connect_activated(glib::clone!(
                    #[weak(rename_to = dialog)]
                    self,
                    move |_| dialog.show_entry(group_index, index)
                ));
                group.add(&row);
                rows.push(row);
            }
            imp.groups.append(&group);
            all_rows.push((group, rows));
        }
        imp.rows.replace(all_rows);
    }

    #[template_callback]
    fn search_changed(&self) {
        let imp = self.imp();
        let search = imp.search.text().trim().to_lowercase();
        let credits = imp.credits.borrow();
        let mut has_any = false;
        for ((_, entries), (group, rows)) in credits.groups.iter().zip(&*imp.rows.borrow()) {
            let mut is_needed = false;
            for (entry, row) in entries.iter().zip(rows) {
                let fits = entry.fits(&search);
                row.set_visible(fits);
                is_needed |= fits;
            }
            group.set_visible(is_needed);
            has_any |= is_needed;
        }
        let page = if has_any { "list" } else { "nothing" };
        imp.results.set_visible_child_name(page);
    }

    /// Escape clears the search first.
    #[template_callback]
    fn search_stopped(&self) {
        let search = &self.imp().search;
        if search.text().is_empty() {
            self.close();
        } else {
            search.set_text("");
        }
    }

    fn show_entry(&self, group: usize, index: usize) {
        let credits = Rc::clone(&self.imp().credits.borrow());
        let entry = &credits.groups[group].1[index];
        let step = Step::new("app.credits-entry", N_("Show a project in the credits"));
        step.target(&entry.name).run(|| {
            tracing::debug!(name = entry.name, "credits entry shown");
            self.imp().pages.push(&page(entry, &credits.texts));
        });
    }
}

fn row(entry: &Entry) -> adw::ActionRow {
    // The text of a crate is English, and not in the translations.
    let about = match entry.about.as_str() {
        "" => String::new(),
        about => gettext(about),
    };
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(&entry.name)
        .subtitle(about)
        .subtitle_lines(2)
        .activatable(true)
        .build();
    // Only long ones get more than one line.
    let license = entry.license_name();
    let width = license.chars().count().min(LICENSE_WIDTH) as i32;
    let license = gtk::Label::builder()
        .label(license)
        .wrap(true)
        .width_chars(width)
        .max_width_chars(width)
        .justify(gtk::Justification::Right)
        .xalign(1.0)
        .css_classes(["dimmed", "caption"])
        .build();
    row.add_suffix(&license);
    let arrow = gtk::Image::from_icon_name("go-next-symbolic");
    arrow.set_accessible_role(gtk::AccessibleRole::Presentation);
    row.add_suffix(&arrow);
    row
}

fn page(entry: &Entry, texts: &HashMap<String, String>) -> adw::NavigationPage {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(24)
        .build();
    let facts = adw::PreferencesGroup::new();
    let add = |title: String, value: &str| {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(value)
            .subtitle_selectable(true)
            .css_classes(["property"])
            .build();
        facts.add(&row);
    };
    let version = entry.version.clone();
    if let Some(version) = version.or_else(|| version_in_use(&entry.name)) {
        add(gettext("Version"), &version);
    }
    let is_trademark = entry.license == TRADEMARK;
    if !is_trademark {
        add(gettext("License"), &entry.license_name());
    }
    if let Some(notice) = &entry.notice {
        let title = if is_trademark {
            gettext("Notice")
        } else {
            gettext("Copyright")
        };
        add(title, notice);
    }
    let link = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Website"))
        .subtitle(&entry.link)
        .activatable(true)
        .css_classes(["property"])
        .build();
    let icon = gtk::Image::from_icon_name("adw-external-link-symbolic");
    icon.set_accessible_role(gtk::AccessibleRole::Presentation);
    link.add_suffix(&icon);
    let address = entry.link.clone();
    link.connect_activated(move |link| {
        let step = Step::new("app.credits-link", N_("Open the website of a project"));
        step.target(&address).run(|| {
            let window = link.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(&address).launch(
                window.as_ref(),
                gio::Cancellable::NONE,
                |result| match result {
                    Ok(()) => tracing::info!("website opened"),
                    Err(error) => tracing::warn!("could not open the website: {error}"),
                },
            );
        });
    });
    facts.add(&link);
    content.append(&facts);

    for text in entry.texts.iter().filter_map(|id| texts.get(id)) {
        let text = gtk::Label::builder()
            .label(text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .xalign(0.0)
            .css_classes(["card", "monospace", "caption", "license-text"])
            .build();
        content.append(&text);
    }
    let clamp = adw::Clamp::builder()
        .maximum_size(680)
        .child(&content)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build();
    let toolbar = adw::ToolbarView::builder().content(&scroller).build();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    adw::NavigationPage::new(&toolbar, &entry.name)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const CRATES: &str = include_str!("../resources/credits-crates.xml");

    fn credits() -> Credits {
        Credits::parse(include_str!("../resources/credits.xml"), CRATES).unwrap()
    }

    #[test]
    fn every_entry_has_all_it_needs() {
        let credits = credits();
        let ids: Vec<_> = credits.groups.iter().map(|(id, _)| id.as_str()).collect();
        let expected = ["libraries", "programs", "artwork", "build-tools", "crates"];
        assert_eq!(ids, expected);
        let mut used = HashSet::new();
        for entry in credits.groups.iter().flat_map(|(_, entries)| entries) {
            let name = &entry.name;
            assert!(!name.is_empty() && !entry.about.is_empty(), "{name}");
            assert!(entry.link.starts_with("https://"), "{name}");
            let has_text = entry.texts.iter().all(|id| {
                let text = credits.texts.get(id);
                text.is_some_and(|text| text.len() > 100)
            });
            assert!(has_text, "{name}");
            let is_trademark = entry.license == TRADEMARK;
            assert_eq!(entry.texts.is_empty(), is_trademark, "{name}");
            used.extend(entry.texts.iter().cloned());
        }
        let unused: Vec<_> = credits
            .texts
            .keys()
            .filter(|id| !used.contains(*id))
            .collect();
        assert!(unused.is_empty(), "{unused:?}");
    }

    /// `build-aux/credits.py --check` in the CI looks for missing ones too.
    #[test]
    fn crates_are_the_ones_in_use() {
        let lock = include_str!("../../../Cargo.lock");
        let credits = credits();
        let (_, crates) = credits.groups.last().unwrap();
        assert!(crates.len() > 50);
        for entry in crates {
            let version = entry.version.as_deref().unwrap();
            let package = format!("name = \"{}\"\nversion = \"{version}\"\n", entry.name);
            assert!(lock.contains(&package), "{package}");
        }
        for name in ["gtk4", "ureq", "virt"] {
            assert!(crates.iter().any(|entry| entry.name == name), "{name}");
        }
    }

    #[test]
    fn the_search_covers_names_and_licenses() {
        let entry = Entry {
            name: "Adwaita Icon Theme".into(),
            license: "LGPL-3.0-only OR CC-BY-SA-3.0".into(),
            about: "Buttons".into(),
            ..Entry::default()
        };
        assert!(entry.fits("") && entry.fits("icon") && entry.fits("lgpl"));
        assert!(!entry.fits("buttons"));
    }
}
