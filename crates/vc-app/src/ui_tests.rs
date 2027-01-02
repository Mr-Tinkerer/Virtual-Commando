// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The real widgets on a fake provider. They need a display, such as the
//! virtual one of `xvfb-run`, and the blueprint compiler.

mod console;
mod crash;
mod credits;
mod detached;
mod header;
mod logos;

mod logs;
mod password;
mod vm_actions;
mod vm_details;

use std::cell::Cell;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use virtual_commando_core::job::{self, JobSpec, JobStep};
use virtual_commando_core::test_support::{FakeConnection, FakeProvider};
use virtual_commando_core::{
    AddressSource, Capabilities, ErrorDetail, ErrorKind, FixIt, GuestAddresses, ProviderRegistry,
    Uri, VcError, VmId, VmState,
};

use crate::library::{ConnectionState, Library, Node, VcConnection, VcTreeItem, VcVm, items};
use crate::library_page::VcLibraryPage;
use crate::main_view::VcMainView;
use crate::preferences::VcPreferences;
use crate::providers::setup::{Check, CheckStatus, Fix};
use crate::widgets::VcVmCard;
use crate::{config, errors, look, settings, shortcuts, window};

/// With something that needs escaping in markup.
const URI: &str = "fake://host/?a=1&b=2";

/// The compiled settings schema and resources, made from the source files so
/// that `cargo test` works without Meson.
pub fn schema_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let test_binary = std::env::current_exe().unwrap();
        let dir = test_binary.with_extension("ui");
        compile_ui(&dir);
        dir
    })
}

/// Other test runs may use the same folder at the same time. The compilers
/// empty a file before they write it, and `blueprint-compiler` keeps a file
/// that is newer than its source, even an empty one. A run that takes such a
/// file into its resources crashes in GTK. So only one run compiles at a time,
/// always from scratch, and the others only ever see finished files.
fn compile_ui(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    // Free again when this ends or the process does.
    let lock = File::create(dir.join("lock")).unwrap();
    lock.lock().unwrap();

    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let resources = source.join("resources");
    let new = dir.join("new");
    // Of a run that was stopped.
    if new.exists() {
        std::fs::remove_dir_all(&new).unwrap();
    }
    std::fs::create_dir(&new).unwrap();
    run(Command::new("glib-compile-schemas")
        .arg("--strict")
        .arg("--targetdir")
        .arg(&new)
        .arg(source.join("../../data")));
    let blueprints = files_in(&resources, "blp");
    run(Command::new("blueprint-compiler")
        .arg("batch-compile")
        .arg(&new)
        .arg(&resources)
        .args(blueprints));
    run(Command::new("glib-compile-resources")
        .arg("--sourcedir")
        .arg(&new)
        .arg("--sourcedir")
        .arg(&resources)
        .arg("--sourcedir")
        .arg(source.join("../../data/icons/hicolor/scalable/apps"))
        .arg("--target")
        .arg(new.join("test.gresource"))
        .arg(resources.join("virtual-commando.gresource.xml")));
    for file in ["gschemas.compiled", "test.gresource"] {
        std::fs::rename(new.join(file), dir.join(file)).unwrap();
    }
}

fn run(command: &mut Command) {
    let status = command.status();
    let status = status.unwrap_or_else(|error| panic!("Could not run {command:?}: {error}"));
    assert!(status.success(), "{command:?} failed");
}

fn files_in(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_in(&path, extension));
        } else if path.extension().is_some_and(|other| other == extension) {
            files.push(path);
        }
    }
    files
}

pub fn set_up() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crash::explain();
        look::ignore_other_themes();
        adw::init().unwrap();
        look::use_own_icons();
        let resources = gio::Resource::load(schema_dir().join("test.gresource")).unwrap();
        gio::resources_register(&resources);
        // The rest of what `adw::Application` does with them.
        let display = gtk::gdk::Display::default().expect("a display");
        gtk::IconTheme::for_display(&display)
            .add_resource_path(&format!("{}/icons", config::RESOURCE_BASE_PATH));
        // Such as a wrong property or a missing template child.
        glib::log_set_always_fatal(glib::LogLevels::LEVEL_CRITICAL | glib::LogLevels::LEVEL_ERROR);
    });
    let settings = settings::app();
    let schema = settings.settings_schema().expect("our schema");
    for key in schema.list_keys() {
        settings.reset(&key);
    }
}

thread_local! {
    /// Only one can exist at a time.
    static APPLICATION: gtk::Application = {
        let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).unwrap();
        app
    };
}

struct App {
    library: Rc<Library>,
    host: Arc<FakeConnection>,
    connection: VcConnection,
    view: VcMainView,
    window: gtk::Window,
}

impl App {
    /// With a connection that is not open yet.
    fn new(capabilities: Capabilities) -> Self {
        let provider = FakeProvider::new(capabilities);
        let host = Arc::clone(provider.connection());
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(provider));
        let library = Rc::new(Library::new(registry));
        let connection = library.add(Uri::parse(URI).unwrap());
        let view = VcMainView::new(Rc::clone(&library));
        let window = APPLICATION.with(|app| window::new(app, &view));
        window.present();
        Self {
            library,
            host,
            connection,
            view,
            window,
        }
    }

    fn start(&self) {
        self.view.start();
        wait_until(|| self.connection.state() == ConnectionState::Connected);
        settle();
    }

    fn vm(&self, id: &VmId) -> Node {
        Node::Vm(self.connection.vm(id).expect("the VM"))
    }

    fn run(&self, action: &str) {
        gtk::prelude::WidgetExt::activate_action(&self.view, action, None).unwrap();
        settle();
    }

    fn is_enabled(&self, action: &str) -> bool {
        let action = self.view.imp().actions.lookup_action(action);
        action.expect("the action").is_enabled()
    }

    /// The action `vm.name` of the current tab.
    fn vm_action(&self, name: &str) -> gio::Action {
        let actions = self.view.imp().vm_actions.borrow();
        let (_, actions) = actions.as_ref().expect("the tab of a VM");
        actions.lookup_action(name).expect("the action")
    }

    /// The dialog in front.
    fn dialog(&self) -> Option<adw::Dialog> {
        let window = self.window.downcast_ref::<adw::ApplicationWindow>();
        window.expect("our window").visible_dialog()
    }

    /// The titles, with a star at the selected one.
    fn tabs(&self) -> Vec<String> {
        items::<adw::TabPage>(&self.view.imp().tab_view.pages())
            .iter()
            .map(|page| {
                let star = if page.is_selected() { "*" } else { "" };
                format!("{}{star}", page.title())
            })
            .collect()
    }

    fn row(&self) -> Option<String> {
        self.view.imp().sidebar.selected_key()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

pub fn settle() {
    while glib::MainContext::default().iteration(false) {}
}

pub fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    // Wakes the loop when nothing else happens.
    let timer = glib::timeout_add_local(Duration::from_millis(50), || glib::ControlFlow::Continue);
    while !done() {
        assert!(Instant::now() < deadline, "it did not happen in time");
        glib::MainContext::default().iteration(true);
    }
    timer.remove();
}

/// The texts of all visible labels.
pub fn texts(widget: &impl IsA<gtk::Widget>) -> Vec<String> {
    let widget = widget.as_ref();
    let mut found = Vec::new();
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
    {
        found.push(label.text().into());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(texts(&widget));
        child = widget.next_sibling();
    }
    found
}

fn has_text(widget: &impl IsA<gtk::Widget>, text: &str) -> bool {
    texts(widget).iter().any(|found| found == text)
}

#[test]
fn unfinished_files_of_another_run_are_not_used() {
    let dir = std::env::temp_dir().join(format!("vc-ui-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("new")).unwrap();
    // As a run leaves them that is still writing, or was stopped.
    for file in ["main-view.ui", "new/main-view.ui"] {
        File::create(dir.join(file)).unwrap();
    }
    compile_ui(&dir);
    let resources = gio::Resource::load(dir.join("test.gresource")).unwrap();
    let path = format!("{}/main-view.ui", config::RESOURCE_BASE_PATH);
    let main_view = resources.lookup_data(&path, gio::ResourceLookupFlags::NONE);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!main_view.unwrap().is_empty());
}

/// CI sets `GTK_THEME` to check this.
#[gtk::test]
fn other_themes_do_not_change_the_look() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    #[expect(deprecated, reason = "there is no other way to look up a colour")]
    let color = app.view.style_context().lookup_color("card_bg_color");
    assert!(color.is_some(), "libadwaita's style is not loaded");
}

#[gtk::test]
fn errors_only_show_plain_words() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let error = VcError::new(ErrorKind::Failed, "The disk is missing").with_detail(ErrorDetail {
        message: "internal error: monitor".into(),
        source: "libvirt".into(),
        code: "1".into(),
    });
    let show = |error: &VcError| {
        errors::show(&app.view, error);
        wait_until(|| app.dialog().is_some());
        let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
        // It opens with an animation.
        wait_until(|| !texts(&dialog).is_empty());
        settle();
        let found = texts(&dialog);
        let is_raw = |text: &String| text.contains("monitor");
        assert!(!found.iter().any(is_raw), "{found:?}");
        if error.detail().is_some() {
            let details = dialog.extra_child().and_downcast::<gtk::Expander>();
            details.unwrap().set_expanded(true);
            wait_until(|| texts(&dialog).iter().any(is_raw));
        }
        let can_copy = texts(&dialog).iter().any(|text| text == "Copy Details");
        let responses = [can_copy, dialog.has_response("fix")];
        dialog.force_close();
        wait_until(|| app.dialog().is_none());
        (found, responses)
    };
    let (found, responses) = show(&error);
    assert!(found.iter().any(|text| text == "The disk is missing"));
    assert_eq!(responses, [true, false]);

    // Without the VM, there are no settings to open.
    let error = error.with_fix(FixIt {
        id: "test",
        text: "Choose another one".into(),
        page: Some("disk 0".into()),
    });
    let (found, responses) = show(&error);
    assert!(
        found
            .iter()
            .any(|text| text.ends_with("\n\nChoose another one"))
    );
    assert_eq!(responses, [true, false]);
}

#[gtk::test]
fn every_icon_exists() {
    set_up();
    let display = gtk::gdk::Display::default().unwrap();
    let theme = gtk::IconTheme::for_display(&display);
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = files_in(source, "rs");
    files.extend(files_in(source, "blp"));
    let mut missing = Vec::new();
    let mut found = 0;
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for icon in text
            .split('"')
            .filter(|text| text.len() > 9 && text.ends_with("-symbolic"))
        {
            found += 1;
            if !theme.has_icon(icon) {
                missing.push(format!("{icon} in {}", file.display()));
            }
        }
    }
    if !theme.has_icon(config::APP_ID) {
        missing.push(config::APP_ID.into());
    }
    assert!(found > 20, "only found {found} icons");
    assert!(missing.is_empty(), "{missing:#?}");
}

#[gtk::test]
fn a_host_without_a_feature_does_not_show_it() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Running);
    app.start();
    for action in ["show-console", "show-details", "show-snapshots"] {
        assert!(!app.is_enabled(action), "{action} on Home");
    }
    app.view.open(app.vm(&id), true);
    settle();
    for action in ["show-console", "show-details", "show-snapshots"] {
        assert!(app.is_enabled(action), "{action}");
    }
    assert!(has_text(&app.view, "Snapshots"));

    // For example, after an update of libvirt.
    app.host.set_capabilities(Capabilities::default());
    app.host.lose_connection();
    settle();
    assert_eq!(app.connection.state(), ConnectionState::Lost);
    wait_until(|| app.connection.state() == ConnectionState::Connected);
    settle();
    assert!(app.is_enabled("show-details"));
    assert!(!app.is_enabled("show-console"));
    assert!(!app.is_enabled("show-snapshots"));
    let texts = texts(&app.view);
    for gone in ["Console", "Snapshots", "Networks", "Storage"] {
        assert!(!texts.iter().any(|text| text == gone), "{gone}");
    }
}

#[gtk::test]
fn changes_on_the_host_reach_home() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    assert!(has_text(&app.view, "No Virtual Machines Yet"));

    let id = app.host.add_vm("web", VmState::Off);
    settle();
    let home = app.view.imp().tab_view.nth_page(0).child();
    assert!(has_text(&home, "web"));
    assert!(has_text(&home, "Shut off"));
    app.host.change_vm(&id, |vm| vm.state = VmState::Running);
    settle();
    assert!(has_text(&home, "Running"));
    assert!(!has_text(&home, "Shut off"));

    settings::app().set_string("vm-view", "list").unwrap();
    wait_until(|| has_text(&home, "Operating System"));
    assert!(has_text(&home, "Running"));
}

#[gtk::test]
fn the_table_stays_sorted_when_vms_change() {
    set_up();
    settings::app().set_string("vm-view", "list").unwrap();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let [a, b, c] = ["a", "b", "c"].map(|name| app.host.add_vm(name, VmState::Off));
    settle();
    let home = app.view.imp().tab_view.nth_page(0).child();
    let page = home.first_child().and_downcast::<VcLibraryPage>();
    let page = page.expect("Home");
    let table = page.imp().table.get();
    let model = table.model().expect("set up");
    let names = || -> Vec<String> {
        let vms = (0..model.n_items()).map(|index| model.item(index));
        vms.map(|vm| vm.and_downcast::<VcVm>().unwrap().display_name())
            .collect()
    };
    let sort_by = |title: &str| {
        let columns = table.columns();
        let mut columns = columns.iter::<gtk::ColumnViewColumn>().flatten();
        let column = columns.find(|column| column.title().as_deref() == Some(title));
        assert!(column.is_some());
        table.sort_by_column(column.as_ref(), gtk::SortType::Ascending);
    };
    let moves = Rc::new(Cell::new(0));
    model.connect_items_changed(glib::clone!(
        #[strong]
        moves,
        move |_, _, _, _| moves.set(moves.get() + 1)
    ));

    sort_by("State");
    app.host.change_vm(&c, |vm| vm.state = VmState::Running);
    settle();
    assert_eq!(names(), ["c", "a", "b"]);
    // Those with the same state stay sorted by name.
    app.host.change_vm(&b, |vm| vm.state = VmState::Running);
    settle();
    assert_eq!(names(), ["b", "c", "a"]);
    app.host.change_vm(&b, |vm| vm.state = VmState::Off);
    settle();
    assert_eq!(names(), ["c", "a", "b"]);

    // Other changes don't touch the rows.
    moves.set(0);
    app.host.change_vm(&a, |vm| vm.memory = Some(1 << 40));
    settle();
    assert_eq!(moves.get(), 0);

    sort_by("Memory");
    assert_eq!(names().last().map(String::as_str), Some("a"));
    app.host.change_vm(&a, |vm| vm.memory = Some(1));
    app.host.change_vm(&b, |vm| vm.memory = Some(2));
    app.host.change_vm(&c, |vm| vm.memory = Some(3));
    settle();
    assert_eq!(names(), ["a", "b", "c"]);

    // The addresses are only read after the table was sorted.
    app.host.change_vm(&a, |vm| vm.state = VmState::Running);
    settle();
    sort_by("IP Address");
    let vm = |id| app.connection.vm(id).expect("the VM");
    for (id, address) in [(&a, "192.0.2.3"), (&c, "192.0.2.2")] {
        let addresses = GuestAddresses {
            addresses: vec![address.parse().unwrap()],
            source: AddressSource::DhcpLease,
        };
        app.host.set_addresses(id, addresses);
        vm(id).read_addresses();
        wait_until(|| vm(id).addresses().is_some());
    }
    settle();
    assert_eq!(names(), ["b", "c", "a"]);

    // A VM that is gone from the table no longer matters to it.
    app.host.remove_vm(&b);
    settle();
    assert_eq!(names(), ["c", "a"]);
}

#[gtk::test]
fn long_names_do_not_make_the_cards_wider() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.host.add_vm("web", VmState::Off);
    let long = app.host.add_vm(&"W".repeat(80), VmState::Off);
    app.start();
    app.host.change_vm(&long, |vm| {
        vm.vcpus = Some(128);
        vm.memory = Some(1023 << 30);
        vm.os = Some("An operating system with a very long name".repeat(2));
    });
    settle();

    let home = app.view.imp().tab_view.nth_page(0).child();
    let cards = cards(&home);
    assert_eq!(cards.len(), 2);
    let widths: Vec<_> = cards
        .iter()
        .map(|card| card.measure(gtk::Orientation::Horizontal, -1))
        .map(|(minimum, natural, ..)| (minimum, natural))
        .collect();
    assert_eq!(widths[0], widths[1]);
    // Two columns in a window of 1280 x 800, and one in the narrowest window.
    assert!(widths[0].1 <= 290, "{widths:?}");
}

fn cards(widget: &gtk::Widget) -> Vec<VcVmCard> {
    if let Some(card) = widget.downcast_ref::<VcVmCard>() {
        return vec![card.clone()];
    }
    let mut found = Vec::new();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(cards(&widget));
        child = widget.next_sibling();
    }
    found
}

#[gtk::test]
fn folders_are_the_same_everywhere() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let folders = ["work", "Work", "work", "Work", "Folder10", "Folder2"];
    for (index, folder) in folders.iter().enumerate() {
        let id = app.host.add_vm(&format!("vm{index}"), VmState::Off);
        app.host
            .change_vm(&id, |vm| vm.folder = Some((*folder).into()));
    }
    app.start();
    app.view
        .open(Node::Connection(app.connection.clone()), true);
    settle();

    let sorted = ["Folder2", "Folder10", "Work", "work"];
    let only_folders = |mut texts: Vec<String>| {
        texts.retain(|text| folders.contains(&text.as_str()));
        texts
    };
    let page = app.view.imp().tab_view.selected_page().unwrap().child();
    wait_until(|| !cards(&page).is_empty());
    assert_eq!(only_folders(texts(&page)), sorted);
    let sidebar = app.view.imp().sidebar.get();
    wait_until(|| has_text(&sidebar, "Folder2"));
    assert_eq!(only_folders(texts(&sidebar)), sorted);

    let vm = items::<VcVm>(app.connection.vms()).remove(0);
    let menu = crate::folders::menu(&vm).item_link(0, "section").unwrap();
    let labels: Vec<String> = (0..menu.n_items())
        .filter_map(|index| menu.item_attribute_value(index, "label", None)?.get())
        .collect();
    assert_eq!(only_folders(labels), sorted);
}

#[gtk::test]
fn an_empty_connection_shows_its_address() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    app.view
        .open(Node::Connection(app.connection.clone()), true);
    settle();
    let page = app.view.imp().tab_view.selected_page().unwrap().child();
    let expected = format!("{URI}\nNo virtual machines on this connection yet");
    assert!(has_text(&page, &expected), "{:?}", texts(&page));
}

#[gtk::test]
fn looking_around_reuses_one_tab() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let web = app.host.add_vm("web", VmState::Running);
    let mail = app.host.add_vm("mail", VmState::Off);
    app.start();
    app.view.open(app.vm(&web), false);
    app.view.open(app.vm(&mail), false);
    settle();
    assert_eq!(app.tabs(), ["Home", "mail*"]);

    // Now it stays.
    app.view.open(app.vm(&mail), true);
    app.view.open(app.vm(&web), false);
    settle();
    assert_eq!(app.tabs(), ["Home", "mail", "web*"]);
    assert_eq!(app.row(), Some(app.vm(&web).key()));

    app.run("win.previous-tab");
    assert_eq!(app.tabs(), ["Home", "mail*", "web"]);
    assert_eq!(app.row(), Some(app.vm(&mail).key()));
    app.run("win.close-tab");
    app.run("win.home");
    assert_eq!(app.tabs(), ["Home*", "web"]);
    assert!(!app.is_enabled("close-tab"));
}

#[gtk::test]
fn a_hidden_sidebar_stays_hidden() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let split_view = |app: &App| app.view.imp().split_view.get();
    let show = app.view.imp().sidebar_button.get();
    let hide = app.view.imp().sidebar.imp().hide_button.get();
    assert!(split_view(&app).shows_sidebar() && hide.is_mapped() && !show.is_mapped());
    hide.emit_clicked();
    wait_until(|| !hide.is_mapped());
    assert!(!split_view(&app).shows_sidebar() && show.is_mapped());
    show.emit_clicked();
    settle();
    assert!(split_view(&app).shows_sidebar() && hide.is_mapped() && !show.is_mapped());
    hide.emit_clicked();
    settle();

    // On a narrow window it is only there for a moment, which changes nothing.
    app.window.set_default_size(420, 600);
    wait_until(|| split_view(&app).is_collapsed());
    app.run("win.toggle-sidebar");
    assert!(split_view(&app).shows_sidebar());
    app.window.set_default_size(1200, 700);
    wait_until(|| !split_view(&app).is_collapsed());
    settle();
    assert!(!split_view(&app).shows_sidebar());

    drop(app);
    let app = App::new(FakeProvider::full_capabilities());
    assert!(!split_view(&app).shows_sidebar());
    let content = app.view.imp().content.get();
    wait_until(|| content.width() == app.view.width() && content.width() > 0);
    app.run("win.toggle-sidebar");
    assert!(split_view(&app).shows_sidebar());
    assert!(settings::app().boolean("show-sidebar"));
}

#[gtk::test]
fn only_the_user_closes_and_opens_rows() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let ids = ["a", "b", "c"].map(|name| {
        let id = app.host.add_vm(name, VmState::Off);
        let folder = name.to_uppercase();
        app.host.change_vm(&id, |vm| vm.folder = Some(folder));
        id
    });
    app.start();
    let sidebar = app.view.imp().sidebar.get();
    let rows = || -> Vec<gtk::TreeListRow> {
        let selection = sidebar.imp().selection.get().unwrap();
        let rows = items::<glib::Object>(selection).into_iter();
        rows.map(|row| row.downcast().unwrap()).collect()
    };
    // With a star at the closed ones. A closed connection shows none.
    let folders = || -> Vec<String> {
        rows()
            .iter()
            .filter_map(|row| {
                let item = row.item().and_downcast::<VcTreeItem>().unwrap();
                let Node::Folder(_, name) = item.node() else {
                    return None;
                };
                let star = if row.is_expanded() { "" } else { "*" };
                Some(format!("{name}{star}"))
            })
            .collect()
    };
    let toggle = |key: &str| {
        let row = rows().into_iter().find(|row| {
            let item = row.item().and_downcast::<VcTreeItem>().unwrap();
            item.node().key() == key
        });
        let row = row.expect("the row");
        row.set_expanded(!row.is_expanded());
        settle();
    };
    let search = |text: &str| {
        let entry = sidebar.imp().search.get();
        entry.set_text(text);
        entry.emit_by_name::<()>("search-changed", &[]);
        settle();
    };
    let folder_key = |name: &str| Node::Folder(app.connection.clone(), name.into()).key();
    let connection_key = Node::Connection(app.connection.clone()).key();
    // The rows have to be on the screen, as they are when the user clicks.
    wait_until(|| has_text(&sidebar, "c"));
    assert_eq!(folders(), ["A", "B", "C"]);

    search("b");
    assert_eq!(folders(), ["B"]);
    search("");
    assert_eq!(folders(), ["A", "B", "C"]);

    toggle(&folder_key("B"));
    assert_eq!(folders(), ["A", "B*", "C"]);
    search("b");
    assert_eq!(folders(), ["B"]);
    search("");
    assert_eq!(folders(), ["A", "B*", "C"]);

    // All folders are new rows after this.
    app.host
        .change_vm(&ids[0], |vm| vm.folder = Some("Z".into()));
    settle();
    assert_eq!(folders(), ["B*", "C", "Z"]);

    toggle(&connection_key);
    assert!(folders().is_empty());
    search("c");
    assert_eq!(folders(), ["C"]);
    search("");
    assert!(folders().is_empty());
    toggle(&connection_key);
    assert_eq!(folders(), ["B*", "C", "Z"]);
    toggle(&folder_key("B"));
    assert_eq!(folders(), ["B", "C", "Z"]);
}

#[gtk::test]
fn a_search_without_results_can_be_corrected() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.host.add_vm("lab1", VmState::Off);
    app.host.add_vm("web", VmState::Off);
    app.start();
    let sidebar = app.view.imp().sidebar.get();
    let (search, list) = (sidebar.imp().search.get(), sidebar.imp().list.get());
    wait_until(|| has_text(&sidebar, "lab1"));
    let focus = || gtk::prelude::RootExt::focus(&app.window).expect("a focus");
    // The list gives the keys to the field, but keeps the focus.
    let type_in_list = |text: &str| {
        search.set_text(text);
        search.set_position(-1);
        search.emit_by_name::<()>("search-changed", &[]);
        settle();
    };

    list.scroll_to(1, gtk::ListScrollFlags::FOCUS, None);
    list.grab_focus();
    settle();
    assert!(focus().is_ancestor(&list), "{:?}", focus());
    type_in_list("lab1");
    assert!(focus().is_ancestor(&list), "{:?}", focus());
    type_in_list("lab1x");
    assert!(focus().is_ancestor(&search), "{:?}", focus());
    // The next key must not replace the text.
    assert_eq!(search.selection_bounds(), None);
    assert_eq!(search.position(), 5);

    search.emit_by_name::<()>("stop-search", &[]);
    search.emit_by_name::<()>("search-changed", &[]);
    settle();
    assert!(has_text(&sidebar, "web"));
    assert!(focus().is_ancestor(&search));

    // A focus somewhere else stays there.
    let button = sidebar.imp().hide_button.get();
    button.grab_focus();
    type_in_list("lab1x");
    assert_eq!(focus(), button.upcast::<gtk::Widget>());
}

#[gtk::test]
fn the_results_of_a_search_stay_right() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let web = app.host.add_vm("web", VmState::Off);
    app.start();
    let sidebar = app.view.imp().sidebar.get();
    let (search, list) = (sidebar.imp().search.get(), sidebar.imp().list.get());
    let page = || sidebar.imp().stack.visible_child_name().unwrap();
    wait_until(|| has_text(&sidebar, "web"));
    search.set_text("state:running");
    search.emit_by_name::<()>("search-changed", &[]);
    settle();
    assert_eq!(page(), "no-results");

    app.host.change_vm(&web, |vm| vm.state = VmState::Running);
    settle();
    assert_eq!(page(), "tree");
    wait_until(|| has_text(&sidebar, "web"));

    list.scroll_to(1, gtk::ListScrollFlags::FOCUS, None);
    list.grab_focus();
    settle();
    let focus = || gtk::prelude::RootExt::focus(&app.window).expect("a focus");
    assert!(focus().is_ancestor(&list), "{:?}", focus());
    app.host.change_vm(&web, |vm| vm.state = VmState::Off);
    settle();
    assert_eq!(page(), "no-results");
    assert!(focus().is_ancestor(&search), "{:?}", focus());
}

#[gtk::test]
fn ctrl_tab_goes_to_the_recent_tabs() {
    use gtk::gdk::{Key, ModifierType};
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let ids = ["a", "b", "c"].map(|name| app.host.add_vm(name, VmState::Off));
    app.start();
    for id in &ids {
        app.view.open(app.vm(id), true);
    }
    app.view.open(app.vm(&ids[0]), true);
    let current = || app.view.current_tab().unwrap().title();
    let control = ModifierType::CONTROL_MASK;
    let press = |shift: bool| {
        let (key, state) = match shift {
            false => (Key::Tab, control),
            true => (Key::ISO_Left_Tab, control | ModifierType::SHIFT_MASK),
        };
        let taken = app.view.handle_tab_key(key, state).is_stop();
        settle();
        assert_eq!(taken, settings::app().boolean("recent-tabs-first"));
        current()
    };
    // One press goes back and forth.
    assert_eq!(press(false), "c");
    app.view.end_walk();
    assert_eq!(press(false), "a");
    app.view.end_walk();
    // More presses go further back, and around.
    let walk = [false, false, false, false, true, true, true].map(press);
    assert_eq!(walk, ["c", "b", "Home", "a", "Home", "b", "c"]);
    assert_eq!(press(false), "b");
    app.view.end_walk();
    assert_eq!(press(false), "a", "those on the way were not used");

    // Another way to a tab ends it, and so does a tab that goes.
    app.run("win.home");
    assert!(!app.view.is_walking());
    assert_eq!(press(false), "b");
    app.host.remove_vm(&ids[0]);
    settle();
    assert!(!app.view.is_walking());
    assert_eq!(current(), "b");
    app.run("win.home");
    assert_eq!(press(false), "b");
    app.view.end_walk();

    let shown = current();
    let plain = app.view.handle_tab_key(Key::Tab, ModifierType::empty());
    assert!(plain.is_proceed());
    settings::app()
        .set_boolean("recent-tabs-first", false)
        .unwrap();
    assert_eq!(press(false), shown);
}

#[gtk::test]
fn the_tab_of_a_removed_vm_closes() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    app.start();
    app.view.open(app.vm(&id), true);
    app.host.remove_vm(&id);
    settle();
    assert_eq!(app.tabs(), ["Home*"]);
    wait_until(|| has_text(&app.view, "web no longer exists"));
}

#[gtk::test]
fn tabs_from_last_time_come_back() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let id = app.host.add_vm("web", VmState::Off);
    let vm = format!("vm {URI} {id}");
    let connection = format!("connection {URI}");
    let old = [
        &vm,
        "vm fake://host gone",
        &connection,
        "connection fake://other",
    ];
    let settings = settings::app();
    settings.set_strv("open-tabs", old).unwrap();
    settings.set_string("selected-tab", &vm).unwrap();
    app.start();
    assert_eq!(app.tabs(), ["Home", "web*", "host"]);
    assert_eq!(app.row(), Some(vm.clone()));
    let saved = settings.strv("open-tabs");
    assert_eq!(saved.iter().collect::<Vec<_>>(), [&vm, &connection]);
}

#[gtk::test]
fn tabs_wait_for_a_host_that_is_not_there() {
    set_up();
    let settings = settings::app();
    let old = [format!("vm {URI} some-vm")];
    settings
        .set_strv("open-tabs", old.each_ref().map(|tab| tab.as_str()))
        .unwrap();
    settings.set_boolean("auto-connect", false).unwrap();
    let app = App::new(FakeProvider::full_capabilities());
    app.view.start();
    settle();
    assert_eq!(app.tabs(), ["Home*"]);
    let saved = settings.strv("open-tabs");
    assert_eq!(saved.iter().collect::<Vec<_>>(), old.each_ref());
}

#[gtk::test]
fn the_tab_in_front_is_saved_after_home_or_a_deleted_vm_was() {
    let gone = format!("vm {URI} gone");
    for last in ["home", &gone] {
        set_up();
        let app = App::new(FakeProvider::full_capabilities());
        let id = app.host.add_vm("web", VmState::Off);
        let vm = format!("vm {URI} {id}");
        let settings = settings::app();
        let old = [vm.as_str(), &gone];
        settings.set_strv("open-tabs", old).unwrap();
        settings.set_string("selected-tab", last).unwrap();
        app.start();
        assert_eq!(app.tabs(), ["Home*", "web"]);
        assert_eq!(settings.string("selected-tab"), "home");
        // As the tab bar and Ctrl+PgDn do.
        app.view.imp().tab_view.select_next_page();
        settle();
        assert_eq!(settings.string("selected-tab"), vm);
    }
}

#[gtk::test]
fn a_tab_that_comes_back_late_only_gets_in_front_if_the_user_stayed() {
    for goes_away in [false, true] {
        set_up();
        let app = App::new(FakeProvider::full_capabilities());
        let id = app.host.add_vm("web", VmState::Off);
        let vm = format!("vm {URI} {id}");
        let settings = settings::app();
        settings.set_boolean("auto-connect", false).unwrap();
        settings.set_strv("open-tabs", ["logs", &vm]).unwrap();
        settings.set_string("selected-tab", &vm).unwrap();
        app.view.start();
        settle();
        assert_eq!(app.tabs(), ["Home*", "Logs"]);
        assert_eq!(settings.string("selected-tab"), vm, "it is not lost");
        if goes_away {
            app.view.imp().tab_view.select_next_page();
            settle();
            assert_eq!(settings.string("selected-tab"), "logs");
        }
        app.connection.open();
        wait_until(|| app.tabs().len() == 3);
        settle();
        let expected = match goes_away {
            true => ["Home", "Logs*", "web"],
            false => ["Home", "Logs", "web*"],
        };
        assert_eq!(app.tabs(), expected);
    }
}

#[gtk::test]
fn a_lost_connection_shows_a_banner() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.host.add_vm("web", VmState::Running);
    app.start();
    app.host.lose_connection();
    settle();
    assert_eq!(app.connection.state(), ConnectionState::Lost);
    wait_until(|| has_text(&app.view, "Reconnect"));
    wait_until(|| app.connection.state() == ConnectionState::Connected);
    wait_until(|| !has_text(&app.view, "Reconnect"));
}

#[gtk::test]
fn failed_checks_offer_a_fix() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let view = app.view.imp();
    view.root.set_visible_child_name("first-run");
    let check = |status, fix| Check {
        title: "libvirt service".into(),
        detail: "Not running".into(),
        status,
        fix,
    };
    let fix = Fix {
        id: "test",
        command: vec!["start".into(), "a & b".into()],
        afterwards: None,
    };
    let command = fix.command_line();
    view.first_run.show_checks(&[
        check(CheckStatus::Ok, None),
        check(CheckStatus::Failed, Some(fix)),
    ]);
    wait_until(|| has_text(&view.first_run.get(), "Fix…"));
    let texts = texts(&view.first_run.get());
    assert!(
        texts.iter().any(|text| text.contains(&command)),
        "{texts:?}"
    );

    view.first_run.show_checks(&[check(CheckStatus::Ok, None)]);
    settle();
    assert!(!has_text(&view.first_run.get(), "Fix…"));
}

#[gtk::test]
fn dialogs_open() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let preferences = VcPreferences::default();
    preferences.present(Some(&app.view));
    wait_until(|| has_text(&preferences, "Reopen tabs from last time"));
    preferences.force_close();
    let shortcuts = shortcuts::dialog();
    shortcuts.present(Some(&app.view));
    wait_until(|| has_text(&shortcuts, "Show or hide the sidebar"));
    shortcuts.force_close();
}

#[gtk::test]
fn system_notifications_can_be_turned_off() {
    set_up();
    let is_on = || settings::app().boolean("notifications");
    assert!(is_on());
    let preferences = VcPreferences::default();
    preferences.imp().notifications.set_active(false);
    assert!(!is_on());
}

#[gtk::test]
fn dialogs_stay_inside_the_window_with_any_title_bar() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let preferences = VcPreferences::default();
    preferences.present(Some(&app.view));
    let buttons = || app.view.imp().header.shows_end_title_buttons();
    let is_inside = |dialog: &adw::Dialog| dialog.root().as_ref() == Some(app.window.upcast_ref());

    for system_title_bar in [false, true, false, true] {
        let settings = settings::app();
        settings.set("system-title-bar", system_title_bar).unwrap();
        settle();
        assert_eq!(buttons(), !system_title_bar);
        // The display of the tests lets the desktop draw them.
        assert_eq!(app.window.is_decorated(), !system_title_bar);
        assert!(is_inside(preferences.upcast_ref()));
        let other = shortcuts::dialog();
        other.present(Some(&app.view));
        settle();
        assert!(is_inside(other.upcast_ref()));
        other.force_close();
    }
}

#[gtk::test]
fn a_tab_stops_loading_when_it_shows_something_else() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.view
        .open(Node::Connection(app.connection.clone()), false);
    let page = app.view.imp().tab_view.selected_page().unwrap();
    assert!(page.is_loading());
    app.view.open(Node::Networks(app.connection.clone()), false);
    assert_eq!(app.view.imp().tab_view.selected_page(), Some(page.clone()));
    assert!(!page.is_loading());
}

#[gtk::test]
fn jobs_show_in_the_sidebar() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let card = app.view.imp().sidebar.imp().jobs.get();
    assert!(!card.is_mapped());
    let (handle, mut context) = job::channel(JobSpec {
        title: "Copying web".into(),
        done: "web was copied".into(),
        can_cancel: true,
    });
    let step = |title: &str| JobStep {
        title: title.into(),
        detail: String::new(),
    };
    context.plan(vec![step("First disk"), step("Second disk")]);
    context.step(1);
    app.library.jobs().add(handle, None);
    wait_until(|| has_text(&card, "Step 2 of 2"));
    assert!(has_text(&card, "Copying web"));
    assert!(has_text(&card, "50%"));
    card.imp().button.popup();
    wait_until(|| has_text(&card, "Second disk"));

    context.finish(Ok(()));
    wait_until(|| has_text(&app.view, "web was copied"));
    assert!(!card.is_mapped());

    let (handle, context) = job::channel(JobSpec {
        title: "Copying mail".into(),
        done: String::new(),
        can_cancel: true,
    });
    app.library.jobs().add(handle, None);
    // It asks, and stays open.
    app.window.close();
    wait_until(|| has_text(&app.view.root().unwrap(), "Quit While Jobs Are Running?"));
    let window = app.window.downcast_ref::<adw::ApplicationWindow>();
    let dialog = window.unwrap().visible_dialog();
    dialog.expect("the question").force_close();
    context.finish(Err(VcError::vm_not_found()));
    wait_until(|| has_text(&app.view.root().unwrap(), "“Copying mail” Failed"));
}

#[gtk::test]
fn every_shortcut_has_an_action() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    let actions = &app.view.imp().actions;
    for name in shortcuts::actions("win.") {
        assert!(actions.lookup_action(name).is_some(), "{name}");
    }
    let vm = app.host.add_vm("web", VmState::Off);
    app.start();
    app.view.open(app.vm(&vm), true);
    let vm_actions = app.view.imp().vm_actions.borrow();
    let (_, actions) = vm_actions.as_ref().expect("actions of the VM");
    for name in shortcuts::actions("vm.") {
        assert!(actions.lookup_action(name).is_some(), "{name}");
    }
}

#[gtk::test]
fn the_wizard_is_only_there_when_a_host_can_use_it() {
    set_up();
    let app = App::new(FakeProvider::full_capabilities());
    assert!(!app.is_enabled("new-vm"));
    app.start();
    assert!(app.is_enabled("new-vm"));
    assert!(app.is_enabled("new-pool"));
    fn buttons(widget: &gtk::Widget) -> usize {
        let button = widget.downcast_ref::<gtk::Button>();
        let action = button.and_then(|button| button.action_name());
        let mut count =
            usize::from(widget.is_mapped() && action.as_deref() == Some("win.new-vm-on"));
        let mut child = widget.first_child();
        while let Some(widget) = child {
            count += buttons(&widget);
            child = widget.next_sibling();
        }
        count
    }
    settle();
    assert_eq!(buttons(app.view.upcast_ref()), 1, "only on the connection");
    app.view.imp().root.set_visible_child_name("first-run");
    assert!(!app.is_enabled("new-vm"));

    let mut capabilities = FakeProvider::full_capabilities();
    capabilities.create = false;
    let app = App::new(capabilities);
    app.start();
    assert!(!app.is_enabled("new-vm"));
    settle();
    assert_eq!(buttons(app.view.upcast_ref()), 0);
}
