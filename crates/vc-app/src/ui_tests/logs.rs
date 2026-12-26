// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The log of what a test clicks, and the page that shows it.

use std::path::PathBuf;

use tracing::Level;
use tracing::subscriber::DefaultGuard;
use tracing_subscriber::prelude::*;
use virtual_commando_core::Time;
use virtual_commando_libvirt::crash_report::Coredumpctl;

use super::*;
use crate::logging::steps::{self, N_, Step};
use crate::logging::{self, Found, Limits, Record};
use crate::logs_page::{Show, VcLogsPage};
use crate::report_dialog::VcReportDialog;

/// The log of the app, in a folder of its own.
struct TestLog {
    folder: PathBuf,
    _guard: DefaultGuard,
}

impl TestLog {
    fn new() -> Self {
        // One file for all tests, because the log thread only opens one.
        static FOLDER: OnceLock<PathBuf> = OnceLock::new();
        let folder = FOLDER.get_or_init(|| {
            let folder = std::env::temp_dir().join(format!("vc-ui-logs-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let _ = logging::log().open(folder.clone(), Limits::default());
            folder
        });
        logging::log().delete_all().unwrap();
        let subscriber = tracing_subscriber::registry().with(logging::collector());
        Self {
            folder: folder.clone(),
            _guard: tracing::subscriber::set_default(subscriber),
        }
    }

    /// The titles of the steps so far.
    fn steps() -> Vec<String> {
        let records = logging::log().since(0).into_iter();
        let steps = records.filter(|(_, record)| record.area == "step");
        steps.map(|(_, record)| record.text()).collect()
    }
}

impl Drop for TestLog {
    fn drop(&mut self) {
        let _ = &self.folder;
        let _ = logging::log().delete_all();
    }
}

fn page(app: &App) -> VcLogsPage {
    let tab = app.view.current_tab().expect("a tab");
    tab.logs_page().expect("the Logs page")
}

fn add_locked() {
    let mut record = Record::new(Level::INFO, None, "qemu", "log locked");
    record.set_field("vm", "web".into());
    record.set_field("file", "web.log".into());
    record.set_field("to", "2026-12-24T10:00:00.000Z".into());
    logging::log().add(record);
}

#[gtk::test]
fn what_the_user_does_becomes_steps() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    let vm = app.host.add_vm("web", VmState::Off);
    app.start();
    app.view.open(app.vm(&vm), true);
    app.vm_action("run").activate(None);
    settle();
    app.run("win.preferences");
    wait_until(|| app.dialog().is_some());
    app.dialog().unwrap().force_close();

    let found = TestLog::steps();
    let id = vm.to_string();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0], format!("Start action=vm.start vm=web id={id}"));
    assert_eq!(found[1], "Open the preferences action=app.preferences");
}

#[gtk::test]
fn the_page_follows_the_log() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    app.run("win.logs");
    assert_eq!(app.tabs(), ["Home", "Logs*"]);
    let page = page(&app);
    wait_until(|| has_text(&page, "Show the logs"));

    let step = Step::new("vm.start", N_("Start")).start();
    step.in_scope(|| {
        tracing::debug!("just a detail");
        tracing::error!("the reason\nmore of it");
    });
    // A failed one is open from the start.
    wait_until(|| texts(&page).iter().any(|text| text.contains("more of it")));
    assert!(
        texts(&page)
            .iter()
            .any(|text| text.starts_with("Failed · "))
    );
    // One of the others is not.
    Step::new("vm.pause", N_("Pause")).run(|| tracing::info!("closed line"));
    wait_until(|| has_text(&page, "Pause"));
    let has_closed = || texts(&page).iter().any(|text| text.contains("closed line"));
    assert!(!has_closed());
    page.imp().search.set_text("closed line");
    wait_until(has_closed);
    assert!(!has_text(&page, "Start"));
    page.imp().search.set_text("no such thing");
    wait_until(|| has_text(&page, "Nothing Found"));

    page.show(Show::All);
    page.imp().modes.set_active_name(Some("problems"));
    settle();
    assert!(texts(&page).iter().any(|text| text.contains("more of it")));
    assert!(!has_text(&page, "Pause"));
}

#[gtk::test]
fn an_unlocked_log_takes_the_place_of_the_lock() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    add_locked();
    app.run("win.logs");
    let page = page(&app);
    wait_until(|| has_text(&page, "QEMU log is locked"));
    assert!(has_text(&page, "Unlock All…"));

    let find = |_: &Record| Found::Text(vec!["bad disk".into(), "shutting down".into()]);
    logging::log().unlock(Arc::new(find)).unwrap();
    wait_until(|| texts(&page).iter().any(|text| text.contains("bad disk")));
    assert!(!has_text(&page, "QEMU log is locked"));
    assert!(has_text(&page, "2 of 2 lines"));
    // Also after reading the file again.
    page.show(Show::Vm("web".into()));
    settle();
    assert!(has_text(&page, "QEMU log"));
}

#[gtk::test]
fn the_end_stays_in_view() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let add = |text: &str| {
        for number in 0..60 {
            tracing::info!("{text} {number}");
        }
    };
    add("Before");
    app.run("win.logs");
    let page = page(&app);
    // The text of a row that is on the screen.
    let shows = |wanted: &str| {
        let rows = page.imp().scrolled.clone();
        visible_texts(rows.upcast_ref(), &rows).contains(&wanted.to_owned())
    };
    wait_until(|| shows("Before 59"));
    add_locked();
    add("After");
    wait_until(|| shows("After 59"));
    // Rows of another height take the place of the lock.
    let find = |_: &Record| Found::Text(vec!["bad disk".into(); 9]);
    logging::log().unlock(Arc::new(find)).unwrap();
    tracing::info!("The last one");
    wait_until(|| shows("The last one"));
    page.imp().modes.set_active_name(Some("everything"));
    wait_until(|| shows("ui_tests: The last one"));
}

/// Those that are not scrolled away.
fn visible_texts(widget: &gtk::Widget, inside: &gtk::ScrolledWindow) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && let Some(place) = label.compute_bounds(inside)
        && place.y() >= 0.0
        && place.y() + place.height() <= inside.height() as f32
    {
        found.push(label.text().into());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(visible_texts(&widget, inside));
        child = widget.next_sibling();
    }
    found
}

#[gtk::test]
fn an_error_leads_to_its_step() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    Step::new("vm.pause", N_("Pause")).run(|| {});
    let view = app.view.clone();
    Step::new("vm.start", N_("Start")).run(|| {
        steps::spawn(async move {
            glib::timeout_future(Duration::from_millis(5)).await;
            errors::show(&view, &VcError::new(ErrorKind::Failed, "No memory"));
        });
    });
    wait_until(|| app.dialog().is_some());
    let dialog = app.dialog().and_downcast::<adw::AlertDialog>().unwrap();
    let details = dialog.extra_child().and_downcast::<gtk::Expander>();
    details.unwrap().set_expanded(true);
    let has = |end: &str| {
        let texts = texts(&dialog);
        texts
            .iter()
            .any(|text| text.lines().any(|line| line.ends_with(end)))
    };
    wait_until(|| has("  Start"));
    assert!(has("  Pause"));

    let button = find_button(dialog.upcast_ref(), "Show in _Logs").expect("the button");
    button.emit_clicked();
    wait_until(|| app.tabs() == ["Home", "Logs*"]);
    let page = page(&app);
    wait_until(|| texts(&page).iter().any(|text| text.contains("error shown")));
}

/// Without it, nobody can see in a report that an explanation was wrong.
#[gtk::test]
fn the_log_has_what_an_error_said() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    let detail = ErrorDetail {
        message: "Permission denied".into(),
        source: "libvirt".into(),
        code: "1".into(),
    };
    let fix = FixIt {
        id: "none",
        text: "Give it access.".into(),
        page: None,
    };
    let error = VcError::new(ErrorKind::Failed, "It may not use the socket.").with_fix(fix);
    errors::show_with_heading(&app.view, "Could Not Start", &error);
    errors::show_with_heading(&app.view, "Could Not Start", &error.with_detail(detail));
    let records = logging::log().since(0).into_iter();
    let shown = records.filter(|(_, record)| record.message == "error shown");
    let lines: Vec<_> = shown.map(|(_, record)| record.lines.clone()).collect();
    let plain = ["It may not use the socket.", "Give it access."];
    assert_eq!(lines[0], plain);
    assert_eq!(lines[1][..2], plain);
    assert_eq!(
        lines[1][2..],
        ["source=\"libvirt\" code=\"1\"", "Permission denied"]
    );
}

fn find_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.label().as_deref() == Some(label)
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(found) = find_button(&widget, label) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

#[gtk::test]
fn the_report_hides_names_until_told_otherwise() {
    set_up();
    let _log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    tracing::info!(vm = "my-secret", "VM gone");
    add_locked();
    let dialog = VcReportDialog::new(&app.library, None);
    dialog.present(Some(&app.view));
    let text = || dialog.imp().text.borrow().to_string();
    wait_until(|| text().contains("vm-1"));
    assert!(!text().contains("my-secret"));
    // The name of the file has the time that the text says.
    let created = text().lines().nth(1).unwrap().replace("Created: ", "");
    let name = Time::parse(&created).unwrap().for_file_name();
    let size = dialog.imp().size.text();
    assert!(size.starts_with(&format!("report-{name}.txt · ")), "{size}");
    wait_until(|| has_text(&dialog, "1 QEMU log is still locked"));
    dialog.imp().hides_private.set_active(false);
    wait_until(|| text().contains("my-secret"));
    dialog.force_close();
}

#[gtk::test]
fn the_memory_dump_is_a_choice_for_each_report() {
    set_up();
    let log = TestLog::new();
    let app = App::new(FakeProvider::full_capabilities());
    app.start();
    // The stand-in for coredumpctl says what each process number does.
    let crashed = |hour: u32, pid: u32| {
        let path = log.folder.join(format!("2026-12-24T{hour}-00-00Z.log"));
        let start = format!("2026-12-24T{hour}:00:00.000Z INFO  - app: started pid={pid}\n");
        std::fs::write(&path, start).unwrap();
        path
    };
    let (kept, deleted) = (crashed(10, 4242), crashed(11, 4002));
    let dialog = VcReportDialog::new(&app.library, Some(kept.clone()));
    let script = "/../vc-libvirt/tests/coredumpctl.sh";
    let script = format!("{}{script}", env!("CARGO_MANIFEST_DIR"));
    let imp = dialog.imp();
    imp.coredumpctl
        .replace(Coredumpctl::new(script, Duration::from_secs(20)));
    dialog.present(Some(&app.view));
    // The list of the sessions comes from the folder of the real app.
    let model = imp.session.model().and_downcast::<gtk::StringList>();
    let model = model.unwrap();
    wait_until(|| (0..model.n_items()).all(|at| model.string(at).unwrap() != "The chosen session"));
    imp.runs
        .replace(vec![None, Some(kept.clone()), Some(deleted.clone())]);
    model.splice(0, model.n_items(), &["This", "Kept", "Deleted"]);
    let choose = |path: &PathBuf| {
        let runs = imp.runs.borrow().clone();
        let position = runs.iter().position(|run| run.as_ref() == Some(path));
        imp.session.set_selected(position.unwrap() as u32);
        assert!(!imp.save.is_sensitive());
        wait_until(|| imp.save.is_sensitive());
    };

    choose(&deleted);
    assert!(imp.text.borrow().contains("signal: 11 (SEGV)"));
    assert!(imp.with_dump.is_visible() && !imp.with_dump.is_sensitive());
    choose(&kept);
    assert!(imp.with_dump.is_sensitive() && !imp.with_dump.is_active());
    imp.with_dump.set_active(true);
    imp.hides_private.set_active(false);
    wait_until(|| imp.save.is_sensitive());
    assert!(imp.with_dump.is_active());
    // The next session is a new question.
    choose(&deleted);
    assert!(!imp.with_dump.is_active());
    choose(&kept);
    assert!(!imp.with_dump.is_active());
    imp.session.set_selected(0);
    wait_until(|| imp.save.is_sensitive());
    assert!(!imp.with_dump.is_visible());
    assert!(!imp.text.borrow().contains("Crash report"));
    dialog.force_close();
}
