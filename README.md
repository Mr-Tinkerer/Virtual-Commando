# Virtual Commando

A Linux desktop app for managing QEMU/KVM virtual machines through libvirt. It aims to be a mix of virt-manager and VMware Workstation: the full reach of libvirt, arranged as a library sidebar with a tab and live console for each VM.

> [!NOTE]
> **This entire project is vibe coded.** The planning docs, mockups and code are all written by AI (Claude), directed by a human.

![Home, with virtual machines sorted into folders in the sidebar](data/screenshots/home.png)

![The screen of a virtual machine](data/screenshots/console.png)

![The details of a virtual machine, in dark mode](data/screenshots/vm-details-dark.png)

![The hardware editor, with a change that waits until the virtual machine shuts down](data/screenshots/hardware-editor.png)

*Screenshots of the current version, showing made-up virtual machines.*

## Status

**The alpha version [0.2.0](CHANGELOG.md) is out for testing.** The app shows your virtual machines and their screens, turns them on and off and changes their hardware, but can't create them yet (milestones M1 to M8 and M10 are finished).

- **Works now:** a sidebar with your system and user VMs in folders, which can be hidden, search, tabs that can be moved to windows of their own and that Ctrl+Tab goes through with the most recent one first, a Home page with the screen and the state of every VM and how busy the host is, the screen of each VM in its tab or in fullscreen, with typing and mouse, and a question for its password if it has one, sending key combinations and pasting text as keystrokes, a guest screen that follows the size of the window, ejecting CDs and unplugging the network from below the screen, a Details page for each VM, starting, pausing, shutting down, suspending and forcing off VMs, renaming them together with their disks and snapshot files, even while they run, starting them with the host, deleting them together with their disks and snapshot files, sorting them into folders, giving them notes and icons, changing their hardware with forms or as XML while they run or are off (what has to wait for a shutdown is listed and can be undone, and Apply & Reboot restarts the VM for it), taking snapshots of VMs in new files or inside the disk images, with or without their memory, with a bar that shows how far it is, going back to them and branching off from there, in a tree with pictures or as a table, managing virtual networks (NAT and isolated ones, their subnets, DHCP ranges and static leases, and who has which address now) and storage pools (folders, with who uses each volume, and making, resizing, copying, moving, wiping and deleting volumes), reconnecting when libvirt restarts, a first-run check that can fix common setup problems, and a Logs page that shows what you did, what came of it and what went wrong, can add QEMU's own log after the administrator's password, and saves reports for bug reports with private details replaced and, on systems with `systemd-coredump`, the system's report of a crash. Changes made with other tools, such as `virsh` or virt-manager, show up within a second.
- **Known limits:** a VM can't have internal and external snapshots at the same time, because they would destroy each other, and one whose UEFI settings are a raw file, as on Ubuntu, can only have an internal one while it is off. Going back to an external snapshot keeps the UEFI settings, such as the boot order, as they are now. The screen of a VM can stay black or end with an error with OpenGL ([#40](https://github.com/Mr-Tinkerer/virtual-commando/issues/40)), so leave that off for now. Super and a mouse button still move the app's window on Niri while the input is captured, because Niri has no way to turn that off for a window. On another computer, the app can't notice disk images that libvirt may not read there. Before you delete or rename a VM of a remote user session, check that no such image is based on its disks.
- **Not tested yet:** adding and removing devices other than USB on real KVM while a guest runs, virtual networks and storage pools with real guests, snapshots on real KVM and of guests with a whole operating system, and asking for the administrator's password to fix a setup problem.
- **Next:** the wizard that creates virtual machines ([M9](planning/06-P1-roadmap.md#m9--create-vm-wizard)).

## Installing

The [releases page](https://github.com/Mr-Tinkerer/virtual-commando/releases) has packages for 64-bit PCs (x86_64). Download the one for your system and install it from the folder that it is in:

| System | Command |
|---|---|
| Debian 13 | `sudo apt install ./virtual-commando_*_debian13_amd64.deb` |
| Ubuntu 26.04 | `sudo apt install ./virtual-commando_*_ubuntu26.04_amd64.deb` |
| Fedora 45 | `sudo dnf install ./virtual-commando-*.fc45.x86_64.rpm` |
| Arch | `sudo pacman -U virtual-commando-*-x86_64.pkg.tar.zst` |

This is an alpha version, so back up any VM that you can't afford to lose. The [changelog](CHANGELOG.md) lists what it can do.

## Building

You need Rust 1.92, Meson 1.7, Blueprint 0.16, GTK 4.18, libadwaita 1.7, GtkSourceView 5.16, spice-gtk 0.42 and libvirt 11.3, or newer. Debian 13 has everything except a new enough Rust, which you can get from [rustup](https://rustup.rs). On Ubuntu 26.04:

```sh
sudo apt install build-essential blueprint-compiler cargo desktop-file-utils gettext libadwaita-1-dev libgbm-dev libgtk-4-dev libgtksourceview-5-dev libspice-client-glib-2.0-dev libusb-1.0-0-dev libvirt-dev meson
```

On Fedora 45:

```sh
sudo dnf install blueprint-compiler cargo desktop-file-utils gcc gettext gtk4-devel gtksourceview5-devel libadwaita-devel libusb1-devel libvirt-devel mesa-libgbm-devel meson rust spice-glib-devel
```

On Arch:

```sh
sudo pacman -S --needed base-devel blueprint-compiler desktop-file-utils gettext glib2-devel gtk4 gtksourceview5 libadwaita libusb libvirt mesa meson rust spice-gtk
```

If you use rustup, run `rustup default stable` first. Without a default toolchain, Meson stops with an error about `cargo --version`.

Build and run without installing:

```sh
meson setup build
meson compile -C build
meson devenv -C build ./virtual-commando
```

Run like this, QEMU's logs of system VMs can't be unlocked, and the password dialog for renaming the files of a VM shows a command instead of a sentence. `sudo meson install -C build` installs the app together with the file that has the sentence. Run it again after an update. It also adds the app to the launcher.

`packaging/build.sh` builds a Debian, Ubuntu, Fedora or Arch package from a release tarball, using Docker:

```sh
meson dist -C build --no-tests
packaging/build.sh fedora build/meson-dist/virtual-commando-*.tar.xz packages
```

## Design docs

| Doc | What it covers |
|---|---|
| [01 · Language and framework](planning/01-language-and-framework.md) | Why Rust, GTK 4 and libadwaita |
| [02 · Feature list](planning/02-feature-list.md) | Every planned feature, tagged by phase |
| [03 · UX design](planning/03-ux-design.md) | Layout, screens and user flows |
| [04 · Architecture](planning/04-architecture.md) | Crates, libvirt threading, consoles and testing |
| [05 · License](planning/05-license.md) | License choice and dependency compatibility |
| [06 · Phase 1 roadmap](planning/06-P1-roadmap.md) | Milestones for the first usable version |
| [07 · Logging](planning/07-logging.md) | The log file, numbered steps, the Logs page and reports |

All the mockup images are in [`planning/mockups/`](planning/mockups/).

## Working on the project

[CONTRIBUTING.md](CONTRIBUTING.md) has the guidelines for commits, bugs, design, code and testing. [AGENTS.md](AGENTS.md) has the full rules for AI agents.

## License

[GPL-3.0-or-later](LICENSE). The OS logos in the mockups are trademarks of their respective projects, are used only to identify each OS, and are not covered by this license.
