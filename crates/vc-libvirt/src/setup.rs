// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Checks whether this computer is ready to run VMs, for the first-run page,
//! and fixes what it can.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;

use gettextrs::gettext;
use virtual_commando_core::{BoxFuture, ErrorDetail, ErrorKind, VcError};

use crate::call::Call;
use crate::command;
use crate::connection::run_on_thread;
use crate::error::{FIX_JOIN_GROUP, FIX_START_SERVICE};

const GROUP: &str = "libvirt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    /// VMs will not work, or only very slowly.
    Failed,
    Warning,
    /// Good to know, but nothing is wrong.
    Info,
}

/// One row of the first-run page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub title: String,
    pub detail: String,
    pub status: CheckStatus,
    pub fix: Option<Fix>,
}

/// A command that solves the problem. It needs the administrator's password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub id: &'static str,
    pub command: Vec<String>,
    /// What to do once it has run.
    pub afterwards: Option<String>,
}

/// Looks at this computer. Works without libvirt.
pub fn check() -> BoxFuture<'static, Result<Vec<Check>, VcError>> {
    run_on_thread(
        Call::read("check computer"),
        || Ok(Computer::this().check()),
    )
}

/// The fix with this ID, if it applies to this computer. For the `FixIt` of
/// an error.
pub fn find_fix(id: &'static str) -> BoxFuture<'static, Result<Option<Fix>, VcError>> {
    run_on_thread(Call::read("find fix"), move || {
        let checks = Computer::this().check();
        Ok(checks
            .into_iter()
            .filter_map(|check| check.fix)
            .find(|fix| fix.id == id))
    })
}

impl Fix {
    /// The command as the user would type it.
    pub fn command_line(&self) -> String {
        format!("sudo {}", self.command.join(" "))
    }

    /// Asks for the password through polkit, and runs the command.
    pub fn run(&self) -> BoxFuture<'static, Result<(), VcError>> {
        let fix = self.clone();
        run_on_thread(Call::change("fix"), move || fix.run_blocking("pkexec"))
    }

    fn run_blocking(&self, pkexec: &str) -> Result<(), VcError> {
        let failed = |message: String, code: String| {
            let summary =
                gettext("That did not work. You can run “{command}” in a terminal instead.")
                    .replace("{command}", &self.command_line());
            VcError::new(ErrorKind::Failed, summary).with_detail(ErrorDetail {
                message,
                source: "pkexec".into(),
                code,
            })
        };
        let output = command::output(Command::new(pkexec).args(&self.command))
            .map_err(|error| failed(error.to_string(), "start".into()))?;
        match output.status.code() {
            Some(0) => Ok(()),
            // The user closed the password dialog.
            Some(126) => Err(VcError::cancelled()),
            code => Err(failed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                code.map_or_else(|| "signal".into(), |code| code.to_string()),
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KvmDevice {
    Usable,
    /// KVM works, but not for the user of this app.
    Forbidden,
    /// The kernel offers no KVM, even if `/dev/kvm` exists.
    Missing,
    /// Opening it fails for a reason that says nothing about KVM.
    Broken,
}

/// Opens `dev/kvm` below `root`, because the file alone proves nothing:
/// systemd also creates it for a module that could not be loaded.
pub(crate) fn kvm_device(root: &Path) -> KvmDevice {
    let device = root.join("dev/kvm");
    let Err(error) = fs::File::options().read(true).write(true).open(device) else {
        return KvmDevice::Usable;
    };
    // The kernel checks the permission before it looks for the driver. All
    // drivers of this kind are listed here.
    let drivers = root.join("sys/class/misc");
    let has_driver = !drivers.is_dir() || drivers.join("kvm").exists();
    let state = kvm_problem(&error, has_driver);
    tracing::debug!(?state, %error, has_driver, "cannot open /dev/kvm");
    state
}

fn kvm_problem(error: &io::Error, has_driver: bool) -> KvmDevice {
    match error.raw_os_error() {
        Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => KvmDevice::Missing,
        Some(libc::EACCES | libc::EPERM) if has_driver => KvmDevice::Forbidden,
        Some(libc::EACCES | libc::EPERM) => KvmDevice::Missing,
        _ => KvmDevice::Broken,
    }
}

/// Where to look, so that tests can use a made-up computer.
struct Computer {
    root: PathBuf,
    user: String,
    /// The groups this app runs with.
    active_groups: HashSet<String>,
    /// The groups the user gets at the next login.
    member_of: HashSet<String>,
}

impl Computer {
    fn this() -> Self {
        let user = id(&["-un"]);
        let groups = |text: String| text.split_whitespace().map(str::to_owned).collect();
        Self {
            root: "/".into(),
            active_groups: groups(id(&["-Gn"])),
            member_of: groups(id(&["-Gn", &user])),
            user,
        }
    }

    fn check(&self) -> Vec<Check> {
        let mut checks = vec![self.kvm(), self.service()];
        checks.extend(self.permission());
        checks.extend(self.nested());
        checks
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn kvm(&self) -> Check {
        let cpu = fs::read_to_string(self.path("proc/cpuinfo")).unwrap_or_default();
        let has_flag = |flag| cpu.split_whitespace().any(|word| word == flag);
        let name = if has_flag("vmx") {
            Some("Intel VT-x")
        } else if has_flag("svm") {
            Some("AMD-V")
        } else {
            None
        };
        let (status, detail) = match kvm_device(&self.root) {
            KvmDevice::Usable => (
                CheckStatus::Ok,
                match name {
                    Some(name) => gettext("/dev/kvm is available · {name}").replace("{name}", name),
                    None => gettext("/dev/kvm is available"),
                },
            ),
            KvmDevice::Forbidden => (
                CheckStatus::Warning,
                gettext("Available, but not for your own user, so User VMs will be very slow"),
            ),
            KvmDevice::Missing if name.is_some() => (
                CheckStatus::Failed,
                gettext("Your processor supports it, but the kernel's KVM module is not loaded"),
            ),
            KvmDevice::Missing => (
                CheckStatus::Failed,
                gettext(
                    "Turn on virtualization in your computer's firmware settings. Until then, VMs are very slow.",
                ),
            ),
            KvmDevice::Broken => (
                CheckStatus::Failed,
                gettext("/dev/kvm exists, but it cannot be opened, so VMs may be very slow"),
            ),
        };
        Check {
            title: gettext("KVM hardware acceleration"),
            detail,
            status,
            fix: None,
        }
    }

    fn service(&self) -> Check {
        let running = ["virtqemud", "libvirt"]
            .into_iter()
            .find(|name| is_listening(&self.path(&format!("run/libvirt/{name}-sock"))));
        let sockets = self.sockets();
        let (status, detail, fix) = match running {
            Some(name) => {
                let service = if name == "libvirt" { "libvirtd" } else { name };
                (
                    CheckStatus::Ok,
                    gettext("{service} is running").replace("{service}", service),
                    None,
                )
            }
            None if sockets.is_empty() => (
                CheckStatus::Failed,
                gettext("libvirt is not installed. Install it with your package manager."),
                None,
            ),
            None => {
                let command = ["systemctl", "enable", "--now"].map(str::to_owned);
                (
                    CheckStatus::Failed,
                    gettext("libvirt is installed, but its service is not running"),
                    Some(Fix {
                        id: FIX_START_SERVICE,
                        command: command.into_iter().chain(sockets).collect(),
                        afterwards: None,
                    }),
                )
            }
        };
        Check {
            title: gettext("libvirt service"),
            detail,
            status,
            fix,
        }
    }

    /// The systemd sockets to turn on. libvirt is either one service, or one
    /// for each kind of object. A half-finished set of the latter would leave
    /// the user without networks or storage.
    fn sockets(&self) -> Vec<String> {
        let exists = |name: &String| {
            ["usr/lib", "lib", "etc"]
                .iter()
                .any(|dir| self.path(&format!("{dir}/systemd/system/{name}")).exists())
        };
        let single = "libvirtd.socket".to_owned();
        let single_is_enabled = self
            .path("etc/systemd/system/sockets.target.wants/libvirtd.socket")
            .symlink_metadata()
            .is_ok();
        let split: Vec<String> = [
            "qemu",
            "network",
            "storage",
            "nodedev",
            "secret",
            "nwfilter",
            "interface",
        ]
        .iter()
        .map(|kind| format!("virt{kind}d.socket"))
        .filter(exists)
        .collect();
        if split.first().is_some_and(|name| name == "virtqemud.socket") && !single_is_enabled {
            split
        } else if exists(&single) {
            vec![single]
        } else {
            Vec::new()
        }
    }

    /// `None` where the group does not exist, because then it is not how this
    /// system gives permission.
    fn permission(&self) -> Option<Check> {
        let groups = fs::read_to_string(self.path("etc/group")).unwrap_or_default();
        let group_exists = groups
            .lines()
            .any(|line| line.split(':').next() == Some(GROUP));
        let (status, detail, fix) = if self.user == "root" || self.active_groups.contains(GROUP) {
            (
                CheckStatus::Ok,
                gettext("You are in the “libvirt” group"),
                None,
            )
        } else if self.member_of.contains(GROUP) {
            (
                CheckStatus::Warning,
                gettext("You are in the “libvirt” group now. Log out and back in to use it."),
                None,
            )
        } else if group_exists {
            let command = ["usermod", "-aG", GROUP, &self.user].map(str::to_owned);
            (
                CheckStatus::Warning,
                gettext("You are not in the “libvirt” group, so connecting asks for a password"),
                Some(Fix {
                    id: FIX_JOIN_GROUP,
                    command: command.into(),
                    afterwards: Some(gettext("Log out and back in to finish")),
                }),
            )
        } else {
            return None;
        };
        Some(Check {
            title: gettext("Permission to manage system VMs"),
            detail,
            status,
            fix,
        })
    }

    fn nested(&self) -> Option<Check> {
        let value = ["kvm_intel", "kvm_amd"].iter().find_map(|module| {
            fs::read_to_string(self.path(&format!("sys/module/{module}/parameters/nested"))).ok()
        })?;
        let on = matches!(value.trim(), "1" | "Y" | "y");
        Some(Check {
            title: gettext("Nested virtualization"),
            detail: if on {
                gettext("On · VMs can run their own VMs")
            } else {
                gettext("Off · only needed to run VMs inside VMs")
            },
            status: if on {
                CheckStatus::Ok
            } else {
                CheckStatus::Info
            },
            fix: None,
        })
    }
}

/// Whether a service is behind this socket, even one that refuses us.
fn is_listening(socket: &Path) -> bool {
    match UnixStream::connect(socket) {
        Ok(_) => true,
        Err(error) => error.kind() == io::ErrorKind::PermissionDenied,
    }
}

fn id(args: &[&str]) -> String {
    command::output(Command::new("id").args(args))
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::net::Shutdown;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixListener;

    use super::*;

    struct TestComputer(Computer);

    impl TestComputer {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vc-{name}-{}", std::process::id()));
            fs::create_dir_all(&root).unwrap();
            let test = Self(Computer {
                root,
                user: "sam".into(),
                active_groups: HashSet::new(),
                member_of: HashSet::new(),
            });
            test.with("etc/group", "root:x:0:\nlibvirt:x:970:\n")
        }

        fn with(self, path: &str, text: &str) -> Self {
            let path = self.0.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
            self
        }

        fn unit(self, name: &str) -> Self {
            self.with(&format!("usr/lib/systemd/system/{name}"), "")
        }

        fn start_command(&self) -> Option<String> {
            Some(self.0.service().fix?.command.join(" "))
        }
    }

    impl Drop for TestComputer {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    #[test]
    fn missing_kvm_tells_why() {
        let computer = TestComputer::new("kvm");
        let firmware = computer.0.kvm();
        assert_eq!(firmware.status, CheckStatus::Failed);

        let computer = computer.with("proc/cpuinfo", "flags : fpu svm sse");
        let module = computer.0.kvm();
        assert_eq!(module.status, CheckStatus::Failed);
        assert_ne!(module.detail, firmware.detail);

        let computer = computer.with("dev/kvm", "");
        let ok = computer.0.kvm();
        assert_eq!(ok.status, CheckStatus::Ok);
        assert!(ok.detail.contains("AMD-V"));
    }

    #[test]
    fn a_kvm_device_without_a_driver_is_not_available() {
        // Opening a socket like a file fails with ENXIO, as for a device that
        // has no driver.
        let computer = TestComputer::new("kvm-node");
        let missing = computer.0.kvm();
        let device = computer.0.path("dev/kvm");
        fs::create_dir_all(device.parent().unwrap()).unwrap();
        let _listener = UnixListener::bind(&device).unwrap();
        assert_eq!(computer.0.kvm(), missing);
        assert_eq!(missing.status, CheckStatus::Failed);

        // Any other problem is not a green check either.
        fs::remove_file(&device).unwrap();
        fs::create_dir(&device).unwrap();
        let broken = computer.0.kvm();
        assert_eq!(broken.status, CheckStatus::Failed);
        assert_ne!(broken.detail, missing.detail);
    }

    #[test]
    fn errors_of_the_kvm_device_are_told_apart() {
        let problem =
            |code, has_driver| kvm_problem(&io::Error::from_raw_os_error(code), has_driver);
        for code in [libc::ENOENT, libc::ENODEV, libc::ENXIO] {
            assert_eq!(problem(code, true), KvmDevice::Missing);
        }
        for code in [libc::EACCES, libc::EPERM] {
            assert_eq!(problem(code, true), KvmDevice::Forbidden);
            // Nobody may use a device that has no driver.
            assert_eq!(problem(code, false), KvmDevice::Missing);
        }
        assert_eq!(problem(libc::EIO, true), KvmDevice::Broken);
    }

    #[test]
    fn a_listening_socket_means_the_service_runs() {
        let computer = TestComputer::new("run").unit("virtqemud.socket");
        let socket = computer.0.path("run/libvirt/virtqemud-sock");
        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        assert_eq!(computer.0.service().status, CheckStatus::Ok);
        // The file stays behind when the service stops.
        // Closing it is not enough, because programs that other tests start have
        // it for a moment too.
        let listener = UnixStream::from(OwnedFd::from(listener));
        listener.shutdown(Shutdown::Both).unwrap();
        drop(listener);
        assert_eq!(computer.0.service().status, CheckStatus::Failed);
    }

    #[test]
    fn the_start_fix_fits_how_libvirt_is_installed() {
        let nothing = TestComputer::new("none");
        assert_eq!(nothing.0.service().status, CheckStatus::Failed);
        assert_eq!(nothing.start_command(), None);

        let single = TestComputer::new("single").unit("libvirtd.socket");
        let single_command = Some("systemctl enable --now libvirtd.socket".into());
        assert_eq!(single.start_command(), single_command);

        let both = TestComputer::new("both")
            .unit("libvirtd.socket")
            .unit("virtnetworkd.socket")
            .unit("virtqemud.socket");
        assert_eq!(
            both.start_command().unwrap(),
            "systemctl enable --now virtqemud.socket virtnetworkd.socket"
        );
        // Both at once would fight over the VMs.
        let chosen = both.with(
            "etc/systemd/system/sockets.target.wants/libvirtd.socket",
            "",
        );
        assert_eq!(chosen.start_command(), single_command);
    }

    #[test]
    fn joining_the_group_needs_a_new_login() {
        let mut computer = TestComputer::new("group");
        let outside = computer.0.permission().unwrap();
        assert_eq!(outside.status, CheckStatus::Warning);
        assert_eq!(
            outside.fix.unwrap().command_line(),
            "sudo usermod -aG libvirt sam"
        );

        computer.0.member_of.insert("libvirt".into());
        let joined = computer.0.permission().unwrap();
        assert_eq!((joined.status, joined.fix), (CheckStatus::Warning, None));

        computer.0.active_groups.insert("libvirt".into());
        assert_eq!(computer.0.permission().unwrap().status, CheckStatus::Ok);

        let no_group = TestComputer::new("no-group").with("etc/group", "root:x:0:\n");
        assert_eq!(no_group.0.permission(), None);
    }

    #[test]
    fn nested_virtualization_is_optional() {
        let computer = TestComputer::new("nested");
        assert_eq!(computer.0.nested(), None);
        let on = computer.with("sys/module/kvm_intel/parameters/nested", "Y\n");
        assert_eq!(on.0.nested().unwrap().status, CheckStatus::Ok);
        let off = on.with("sys/module/kvm_intel/parameters/nested", "0\n");
        assert_eq!(off.0.nested().unwrap().status, CheckStatus::Info);
    }

    #[test]
    fn fixes_report_how_they_went() {
        let fix = |command: &[&str]| Fix {
            id: FIX_START_SERVICE,
            command: command.iter().map(|&arg| arg.into()).collect(),
            afterwards: None,
        };
        // `env` runs its arguments, like `pkexec` does.
        let run = |script| fix(&["sh", "-c", script]).run_blocking("env");
        assert_eq!(run("exit 0"), Ok(()));
        assert_eq!(run("exit 126").unwrap_err().kind(), ErrorKind::Cancelled);
        let error = run("echo no agent >&2; exit 127").unwrap_err();
        assert_eq!(error.detail().unwrap().message, "no agent");
        assert!(fix(&["true"]).run_blocking("/does/not/exist").is_err());
    }
}
