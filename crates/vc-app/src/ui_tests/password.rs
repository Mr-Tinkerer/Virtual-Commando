// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! The password of a screen, with a display that only knows how to refuse one.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

use virtual_commando_console::ConsoleState;

use super::*;
use crate::console::VcConsolePage;

/// Any key works, because the test never looks at the password.
const PUBLIC_KEY: &str = "30819f300d06092a864886f70d010101050003818d0030818902818100da4e6344\
    99b79a21e699fcedf9c56e86f1a7671b585b838c620a5ae6c97d25a4423bc1644d42dd1e1a2962875d11be6405c1\
    b337c9b59cb0ed7853e731dd7dcd8033605e39110cb66dbb70da9bac036e620b6719c3ad8c9acc04cb1e3b3b5a5a\
    8b43d4a9549c14c3d05d896e19aca3f7058ba36a3a03a33b3d7bdb5430f2c6030203010001";
const PERMISSION_DENIED: u32 = 7;

/// The start of the SPICE protocol. Returns when the app hangs up.
fn answer(mut socket: UnixStream, accepts: bool) -> std::io::Result<()> {
    let mut header = [0; 16];
    socket.read_exact(&mut header)?;
    let size = u32::from_le_bytes(header[12..].try_into().unwrap());
    socket.read_exact(&mut vec![0; size as usize])?;

    let key = (0..PUBLIC_KEY.len()).step_by(2);
    let key = key.map(|at| u8::from_str_radix(&PUBLIC_KEY[at..at + 2], 16).unwrap());
    let mut reply = 0_u32.to_le_bytes().to_vec();
    reply.extend(key);
    // No capabilities, and where they would be.
    for number in [0_u32, 0, 178] {
        reply.extend(number.to_le_bytes());
    }
    socket.write_all(b"REDQ")?;
    for number in [2, 2, reply.len() as u32] {
        socket.write_all(&number.to_le_bytes())?;
    }
    socket.write_all(&reply)?;

    let mut encrypted_password = [0; 128];
    socket.read_exact(&mut encrypted_password)?;
    let result = if accepts { 0 } else { PERMISSION_DENIED };
    socket.write_all(&result.to_le_bytes())?;
    socket.read_to_end(&mut Vec::new()).map(drop)
}

struct Screen {
    app: App,
    id: VmId,
    console: VcConsolePage,
    /// Whether the display takes the next passwords.
    answers: Arc<Mutex<VecDeque<bool>>>,
}

impl Screen {
    fn open(answers: &[bool]) -> Self {
        set_up();
        let app = App::new(FakeProvider::full_capabilities());
        let id = app.host.add_vm("web", VmState::Running);
        let answers = Arc::new(Mutex::new(VecDeque::from(answers.to_vec())));
        let next = Arc::clone(&answers);
        app.host.set_display(Arc::new(move || {
            let accepts = next.lock().unwrap().pop_front().expect("one try less");
            let (ours, theirs) = UnixStream::pair().unwrap();
            std::thread::spawn(move || answer(theirs, accepts));
            Box::pin(std::future::ready(Ok(ours.into())))
        }));
        app.start();
        app.view.open(app.vm(&id), true);
        let page = app.view.current_tab().and_then(|tab| tab.vm_page());
        let console = page.expect("the tab of a VM").console().clone();
        Self {
            app,
            id,
            console,
            answers,
        }
    }

    fn shows(&self, text: &str) -> bool {
        has_text(&self.console, text)
    }

    /// Waits until the display said no.
    fn wait_for_question(&self) {
        wait_until(|| self.answers.lock().unwrap().is_empty() && self.is_asking());
        settle();
    }

    fn is_asking(&self) -> bool {
        let state = self.console.screen().state();
        matches!(state, ConsoleState::NeedsPassword { .. }) && self.shows("Password Needed")
    }

    fn will_answer(&self, accepts: bool) {
        self.answers.lock().unwrap().push_back(accepts);
    }

    fn restart_vm(&self, run: &str, accepts: bool) {
        let host = &self.app.host;
        host.change_vm(&self.id, |vm| vm.state = VmState::Off);
        wait_until(|| self.console.screen().state() == ConsoleState::Closed);
        self.will_answer(accepts);
        host.change_vm(&self.id, |vm| {
            vm.state = VmState::Running;
            vm.run = Some(run.into());
        });
    }

    fn enter(&self, password: &str) {
        let place = &self.console.imp().login_place;
        let row = find::<adw::PasswordEntryRow>(place.upcast_ref()).expect("the password");
        row.set_text(password);
        row.emit_by_name::<()>("entry-activated", &[]);
        assert_eq!(row.text(), "");
    }

    fn press(&self, label: &str) {
        let button = find_all::<gtk::Button>(self.console.upcast_ref())
            .into_iter()
            .find(|button| button.is_mapped() && button.label().as_deref() == Some(label));
        button.expect("the button").emit_clicked();
        settle();
    }

    fn wait_for_picture(&self) {
        wait_until(|| self.console.screen().is_connected());
        settle();
        assert!(!self.shows("Password Needed"));
    }
}

fn find_all<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Vec<T> {
    let mut found: Vec<T> = widget.downcast_ref::<T>().cloned().into_iter().collect();
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(find_all(&widget));
        child = widget.next_sibling();
    }
    found
}

fn find<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
    find_all(widget).into_iter().next()
}

const WRONG: &str = "The password is wrong. Try again.";

#[gtk::test]
fn a_wrong_password_can_be_entered_again() {
    let screen = Screen::open(&[false]);
    screen.wait_for_question();
    assert!(!screen.shows(WRONG));
    screen.enter("");
    assert!(screen.is_asking(), "nothing was entered");

    screen.will_answer(false);
    screen.enter("first");
    screen.wait_for_question();
    assert!(screen.shows(WRONG));

    screen.will_answer(true);
    screen.enter("second");
    screen.wait_for_picture();
}

#[gtk::test]
fn the_password_is_remembered_until_it_is_wrong() {
    let screen = Screen::open(&[false]);
    screen.wait_for_question();
    screen.will_answer(true);
    screen.enter("secret");
    screen.wait_for_picture();
    let Node::Vm(vm) = screen.app.vm(&screen.id) else {
        unreachable!()
    };
    let login = vm.console_login().expect("it is remembered");
    assert_eq!(login.password.reveal(), "secret");
    assert!(!format!("{login:?}").contains("secret"));

    screen.restart_vm("2", true);
    screen.wait_for_picture();

    // Now it has another one, and the user did not make a mistake.
    screen.restart_vm("3", false);
    screen.wait_for_question();
    assert!(!screen.shows(WRONG));
    assert!(vm.console_login().is_none());
}

#[gtk::test]
fn a_cancelled_password_can_be_entered_later() {
    let screen = Screen::open(&[false]);
    screen.wait_for_question();
    screen.press("_Cancel");
    assert!(!screen.shows("Password Needed"));
    wait_until(|| screen.shows("The screen needs a password"));

    screen.will_answer(false);
    screen.press("Reconnect");
    screen.wait_for_question();
    assert!(!screen.shows(WRONG));
    screen.will_answer(true);
    screen.enter("secret");
    screen.wait_for_picture();
    wait_until(|| !screen.shows("The screen needs a password"));
}
