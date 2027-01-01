# Virtual Commando · 01 · Language and UI framework

**Status:** Decided: Rust + GTK4 + libadwaita (chosen 2026-12-20)
**Date:** 2026-12-20

## What the choice has to handle

Virtual Commando is a libvirt front end that should feel like a mix of virt-manager and VMware Workstation. That puts four hard requirements on the stack:

1. **libvirt bindings.** We need the full libvirt API: domains, networks, storage pools, snapshots, events, plus local (`qemu:///system`) and remote (`qemu+ssh://`) connections.
2. **An embedded VM console.** This is the hardest piece. VMware Workstation shows each running VM in a tab inside the main window, so we need a widget that draws the guest's screen and sends keyboard, mouse, clipboard, USB redirection and audio. The candidates are:
   - **SPICE** (`spice-gtk`): virt-manager uses it today. It is mature, works over remote connections, and supports USB redirection. Its widget is built for GTK3.
   - **VNC** (`gtk-vnc`): simple and works anywhere, but has fewer features. Also built for GTK3.
   - **QEMU D-Bus display** (`libmks` (Beta)): a new GTK4 widget. GNOME Boxes 51 moved to it in 2026. It is fast and modern, but it only works for VMs on the same machine, not over SSH.
3. **A dense desktop UI.** We need a sidebar library tree, tabs, a hardware editor, wizards, and performance graphs. VMware Workstation is a "power user" layout, not a phone-style layout.
4. **Linux packaging.** Distro packages and Flatpak. libvirt talks to the system daemon, so the app has to work outside the Flatpak sandbox too.

## The options

| | **A. Rust + GTK4 / libadwaita** | **B. Python + GTK4 (PyGObject)** | **C. C++ + Qt 6** | **D. Web UI (Tauri/Electron)** |
|---|---|---|---|---|
| libvirt bindings | `virt` crate (official, maintained by libvirt) | `libvirt-python` (official, what virt-manager uses) | C API directly (official) | Through a Rust/Node backend |
| Console widget | `libmks` (Beta) (local, GTK4-native). Remote SPICE needs extra work. | Same as A | No ready Qt SPICE widget. KDE's Karton wrote its own. | noVNC / spice-html5, laggy and limited |
| Native look | GNOME-native, also fine on other desktops | GNOME-native | KDE-native, decent everywhere | Not native |
| Performance | Excellent | Good enough for UI; console is C either way | Excellent | Heaviest |
| Development speed | Medium. Rust has a learning curve. | **Fastest** | Medium-slow | Fast for UI, slow for console |
| Can reuse virt-manager code | Ideas only | **Yes**: its XML builders (`virtinst`) are Python, GPL | Ideas only | No |
| Long-term safety and maintainability | **Best** (memory safety, strong types) | Good, but bugs show at runtime | OK | OK |
| Packaging | Single binary, easy Flatpak | Needs Python runtime, fine in Flatpak | Easy | Large bundles |

## Recommendation: A. Rust + GTK4 + libadwaita

- **Feels modern from day one.** GTK4 with libadwaita gives the polished look, dark mode, and adaptive widgets that set us apart from virt-manager's GTK3 look.
- **The ecosystem is going this way.** GNOME Boxes just made the same move, and `libmks` (Beta) gives us a GTK4 console widget for local VMs, which is the main use case for a "Workstation" app.
- **Official libvirt bindings.** The `virt` crate is maintained by the libvirt project itself.
- **Fast and safe.** Live performance graphs, many open consoles, and event streams stay smooth, and Rust stops whole classes of crashes.

### Known risks and how we handle them

| Risk | Plan |
|---|---|
| Remote VMs over SSH can't use `libmks` (Beta) | Decided: remote consoles use spice-gtk (see "Console decision" below). |
| Rust learning curve | Keep the architecture simple: a core crate for libvirt logic (`virtual-commando-core`) and the app crate (`virtual-commando`). Lots of gtk-rs examples to copy from. |
| VM XML building is a lot of work (virt-manager's `virtinst` is big) | Build a small typed XML model for the devices we support, and grow it feature by feature. Use virt-manager's code as a reference only. |

### If you'd rather go faster: B. Python + GTK4

Pick this if you want to prototype quickly or don't want to learn Rust. It uses the same GTK4 and `libmks` (Beta) path, so the UX plans don't change. The main costs are slower live graphs and runtime-only bugs.

### When Qt (C) makes sense

Pick Qt only if you mainly use KDE Plasma and want the app to look native there. Expect to write the SPICE console widget yourself, which is a large job.

## Chosen stack

| Layer | Choice |
|---|---|
| Language | Rust (stable) |
| UI toolkit | GTK4 + libadwaita via `gtk4-rs` / `libadwaita-rs` |
| UI definitions | Blueprint files (`.blp`) compiled to GTK Builder XML |
| libvirt | `virt` crate, with libvirt events driving UI updates |
| Async | GLib main loop, with libvirt calls moved to worker threads so the UI never freezes |
| VM XML | Our own XML tree on `quick-xml`, with typed accessors (doc 04 §6) |
| Console (local) | spice-gtk by default for now; `libmks` (Beta) (QEMU D-Bus display) as an opt-in backend |
| Console (remote) | spice-gtk: its `spice-client-glib` library, drawn by our own GTK4 widget |
| Charts | Custom drawing with GTK snapshots (CPU, RAM, disk, network sparklines) |
| Build | Cargo + Meson (standard for GNOME Rust apps); crate name `virtual-commando` |
| Packaging | Native distro packages only for now (decided 2026-12-21, see doc 04). No Flatpak. |

## Console decision

**Decided 2026-12-21, updated the same day:** spice-gtk is the default console for **all** connections, local and remote, for now. `libmks` (Beta) is available as an opt-in backend for local VMs, and every place the app names it shows the label **"libmks (Beta)"**. We revisit making it the local default once libmks tags a stable 1.0 and passes our own testing.

| Connection | Library | Why |
|---|---|---|
| Local (`qemu:///system`, `qemu:///session`) | spice-gtk (default); `libmks` (Beta) opt-in | SPICE is mature and has every console feature. libmks (Beta) is a GTK4-native widget over QEMU's D-Bus display with lower latency, but it's still pre-1.0. |
| Remote (`qemu+ssh://`, `qemu+tls://`) | spice-gtk | Mature SPICE client that works over the network, with USB redirection, clipboard, audio and multi-monitor. Same library virt-manager uses. |

**Implementation note:** spice-gtk ships two libraries. `spice-client-glib` holds the protocol, input, audio, USB and clipboard logic and has no GTK dependency. `spice-client-gtk` holds the ready-made `SpiceDisplay` widget, which is built for GTK3 and can't be placed inside a GTK4 window. So we link `spice-client-glib` and write our own GTK4 `SpiceView` widget that draws its display frames and forwards input.

To keep the rest of the app independent of the backend, both libraries sit behind one `ConsoleView` interface (connect, disconnect, send keys such as Ctrl+Alt+Del, grab/release input, resize, fullscreen, screenshot). The console tab uses spice-gtk unless the user has switched a local VM (or the global default) to libmks (Beta), and it falls back to spice-gtk for a local VM that has no D-Bus display configured.

### libmks (Beta) vs SPICE feature check (2026-12-21)

Checked against the libmks (Beta) source (main branch, last commit 2026-09-09, version `1.0.alpha`; latest tagged release is 0.1.5).

| Feature | SPICE (spice-gtk) | libmks (Beta) | How we cover the gap for local VMs |
|---|---|---|---|
| Display, keyboard, mouse | Yes | Yes, with zero-copy GPU (dmabuf) frames, so it's faster locally | n/a |
| Touch input | Limited | Yes | n/a |
| Multiple monitors | Yes | Yes (one screen object per guest display) | n/a |
| Clipboard sharing | Yes (needs spice-vdagent in guest) | Yes on main branch, not in the 0.1.5 release | Build against libmks (Beta) main / 1.0 |
| Audio out and microphone | Yes | Yes on main branch, not in 0.1.5 | Build against libmks (Beta) main / 1.0 |
| USB redirection | Yes (usbredir) | **No built-in support.** It exposes QEMU's generic chardev channel, so usbredir could be wired up by hand. | Use libvirt USB host passthrough (hot-plug a `<hostdev>`). Locally this does the same job as VMware's "Connect USB device" menu. |
| Drag-and-drop file copy | Yes (spice-vdagent) | **No** | Gap. Offer virtiofs shared folders instead. |
| Shared folders | Yes (WebDAV) | **No** | virtiofs via libvirt, which is faster than WebDAV. |
| Smartcard passthrough | Yes | **No** | Fall back to the SPICE backend for that VM. |
| Remote connections | Yes | **No** (local D-Bus only) | Already decided: SPICE for remote |
| Maturity | Very mature, used by virt-manager | Young, but used by GNOME Boxes 51 | Keep SPICE as a fallback backend |

**Result:** libmks (Beta) matches SPICE for the core console (screen, input, multi-monitor, clipboard, audio) and is faster locally. It's missing USB redirection, drag-and-drop file copy, WebDAV shared folders and smartcards. For local VMs, libvirt USB passthrough and virtiofs cover USB and shared folders, so the only real loss is drag-and-drop file copy. Because both backends sit behind `ConsoleView`, a per-VM setting ("Console: SPICE / libmks (Beta)") lets a user try libmks (Beta) on a local VM, and switch back to SPICE when they need one of the missing features. SPICE stays the default until libmks reaches a stable 1.0.

**libmks (Beta) stability (checked 2026-12-21):** 0.1.5 was tagged 2023-09-14. The project was nearly idle from 2024-01 to 2026-05, then got about 50 commits from May to September 2026, mostly from its original author (Christian Hergert) and Bilal Elmoussaoui, a gtk-rs maintainer. Clipboard and audio landed on 2026-05-31, and fixes followed through 2026-09-09, including a use-after-free fix in speaker teardown. The version is now `1.0.alpha`, with no release date. The core display and input code is the oldest and most tested part. Clipboard and audio are about six months old. GNOME Boxes' GTK4/libmks port was shown as a 51 beta, but its stable 50.2 release (2026-12-09) still uses SPICE.

**Plan:** pin libmks (Beta) to a known-good commit from main (a Meson wrap in `subprojects/`) instead of waiting for a release. Keep all libmks (Beta) calls inside the `ConsoleView` backend so API changes before 1.0 only touch one module. Re-check for a 1.0 tag before we reach the console milestone. SPICE stays as the fallback.

**Requirement: manual console backend switch (requested 2026-12-21).** Users must be able to pick libmks (Beta) or SPICE themselves.

- **Preferences > Console > Console Type:** `Compatible (SPICE)` (default) or `Fast · libmks (Beta)`, for all local VMs.
- **VM Settings > Display > Console type:** the app's default, `Compatible (SPICE)` or `Fast · libmks (Beta)`. This overrides the global setting for one VM.
- Remote connections always use SPICE, and the option is shown greyed out with a note explaining why.
- Turning on libmks (Beta) adds a `<graphics type='dbus'>` device next to the VM's SPICE one, so it applies the next time the VM starts. If the VM is running, the change waits for a shutdown like any other one in the hardware editor. **Checked in M0 (2026-12-21): both devices work at the same time,** so after that restart, switching either way is instant (doc 04 §7.2).
- When a user tries a feature libmks (Beta) lacks (USB redirection, drag-and-drop file copy, smartcard), the UI tells them and offers a one-click "Switch this VM to SPICE". This comes with those features, because the app has none of them yet.

## Sources

- [GNOME Boxes ported to GTK4/libadwaita and libmks (v51 beta)](https://ubuntuhandbook.org/index.php/2026/08/gnome-boxes-finally-ported-to-gtk4-libadwaita-via-version-51-beta/)
- [The future of GNOME Boxes (Felipe Borges)](https://discourse.gnome.org/t/felipe-borges-the-future-of-gnome-boxes/37316)
- [libmks](https://git.phyllo.me/External/libmks) and [Boxes issue on adopting libmks](https://gitlab.gnome.org/GNOME/gnome-boxes/-/issues/966)
- [libvirt Rust bindings (`virt` crate)](https://docs.rs/virt) and [source](https://codeberg.org/libvirt/libvirt-rust)
- [KDE Karton: custom Qt SPICE viewer](https://invent.kde.org/sitter/karton/-/merge_requests/15)
- [qemu-display Rust crate](https://docs.rs/qemu-display)
- [libmks source (GNOME mirror)](https://github.com/GNOME/libmks)
- [spice-gtk SpiceDisplay API (GTK3 widget)](https://spice-space.org/api/spice-gtk/spice-gtk-SpiceDisplay.html)
