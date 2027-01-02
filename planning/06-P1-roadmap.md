# Virtual Commando · 06 · Phase 1 (P1) roadmap

**Status:** Draft for review
**Date:** 2026-12-21
**Depends on:** [01 · Language and framework](01-language-and-framework.md), [02 · Feature list](02-feature-list.md), [03 · UX design](03-ux-design.md), [04 · Architecture](04-architecture.md), [05 · License](05-license.md)

This document turns the **P1 (Phase 1)** rows of doc 02 into an ordered list of milestones. Each milestone says what it builds, which crates it touches, which mockups it implements, how it is tested, and when it counts as done. The last section maps every P1 row in doc 02 to its milestone, so nothing falls through.

**M0 to M9 are done (2027-01-01).** M10 is next.

---

## 0. The short version

| # | Milestone | Main crates | Size | Usable result |
|---|---|---|---|---|
| **M0** ✓ | Spikes | throwaway | M | Risky questions answered, docs 01/04 updated |
| **M1** ✓ | Repository, build and CI | all (empty) | S | Empty window builds as RPM, .deb and Arch package |
| **M2** ✓ | Core contract and libvirt provider (read side) | `vc-core`, `vc-libvirt` | L | Headless tests list VMs and receive events from `test:///` |
| **M3** ✓ | XML model and apply engine | `vc-xml`, `vc-libvirt` | L | Edits round-trip and apply as hot-plug or pending change, headless |
| **M4** ✓ | App shell and library | `vc-app` | L | Sidebar, Home, tabs, Details (read-only), first-run checks |
| **M5** ✓ | Lifecycle, power and jobs | `vc-core`, `vc-libvirt`, `vc-app` | M | Start/stop/suspend/delete/rename from the UI, Jobs card |
| **M5.5** ✓ | Logging and reports | all | L | Every error shows the steps that led to it, and a report can be saved |
| **M6** ✓ | SPICE console | `vc-console`, `vc-app` | XL | VMs run in a tab, fullscreen, input capture |
| **M7** ✓ | Hardware editor and XML editor | `vc-xml`, `vc-libvirt`, `vc-app` | XL | Every P1 device editable, live vs. pending shown |
| **M8** ✓ | Storage pools and virtual networks | `vc-xml`, `vc-libvirt`, `vc-app` | L | Networks and Storage tabs |
| **M9** ✓ | Create VM wizard, OS logos and credits | `libosinfo`, `vc-xml`, `vc-libvirt`, `vc-app` | L | ISO to running VM in under a minute (flow 4.1), real OS logos after one click |
| **M10** | Snapshots and Home thumbnails | `vc-core`, `vc-libvirt`, `vc-app` | L | Tree view, revert, branching (flow 4.2), VM screens on Home |
| **M11** | Clone, import and export | `vc-libvirt`, `vc-app` | L | Full clone, native bundle, disk and XML import/export |
| **M12** | Performance graphs and libmks (Beta) | `vc-libvirt`, `vc-console`, `libmks`, `vc-app` | M | Live graphs, opt-in libmks (Beta) console |
| **M13** | P1 hardening and packages | all | M | Tagged P1 build, packages for Fedora, Debian/Ubuntu, Arch |

Sizes are relative (S < M < L < XL), not calendar estimates. The order follows dependencies: headless layers first (testable on `test:///` in CI), then the UI that sits on them, then the features that need the most layers underneath.

```
M0 ─► M1 ─► M2 ─┬─► M4 ─► M5 ─► M5.5 ─► M6 ─────────────► M12 ─► M13
                └─► M3 ───────────► M7 ─► M8 ─► M9 ─► M10 ─► M11 ─┘
```

M3 can run alongside M4 and M5. M6 (console) needs only M5. M5.5 (logging) was added after M7 and comes before M6 and M8, so that everything from here on is built with it. Everything from M7 on needs both branches.

---

## 1. Ground rules for every milestone

These come from docs 01, 04 and 05 and apply to all milestones, so they are not repeated below.

- **Layering.** `vc-app` talks only to the `Connection` trait and to `LibvirtConnection`'s async methods through the libvirt `ProviderUi`. `virt::Connect` is never reachable from the app crate (doc 04 §2).
- **No blocking on the GTK main thread.** Every libvirt call and subprocess runs on a worker or job thread and comes back as a future awaited with `glib::spawn_future_local` (doc 04 §4.2).
- **Events drive state.** Actions never set view-model state, apart from `busy`. Only stats are polled (doc 04 §5.2).
- **Capabilities, not provider checks.** Any feature the UI shows or hides is gated on `Capabilities` (doc 04 §3.4), even though libvirt is the only provider.
- **Strings are translatable** from the first commit (`gettext-rs`), even though translations are P2.
- **From M5.5 on, everything new is logged** by the rules in doc 07 §9.
- **Every new P1 screen ships light and dark**, follows the doc 03 §7.1 any-desktop rules, and gets a tooltip and accessible label on every icon-only button. The full accessibility pass is P2.
- **CI gates:** `cargo fmt --check`, `clippy -D warnings`, `cargo deny` (license allow-list from doc 05), `cargo audit`, `reuse lint`, unit tests, `test:///` integration tests, and the provider conformance suite once it exists.
- **Manual KVM suite.** Things `test:///` can't do (consoles, hot-plug, real snapshots with memory, `qemu-img` jobs) get a scripted manual checklist on a KVM machine using a small Alpine guest on `qemu:///session` and `qemu:///system`. Each milestone adds its checks to that list (doc 04 §8).
- **Day-to-day testing** on KDE Plasma (Wayland) and Niri (doc 03 §7.1).
- **A milestone is done** when its exit criteria pass in CI and on the manual suite, and the docs it changes are updated.

---

## 2. Milestones

### M0 · Spikes

**Done 2026-12-21.** The answers are in doc 04 §11. No milestone had to be split or moved.

The short experiments from doc 04 §11. Their code was thrown away afterwards, and only the findings were kept.

| Spike | Question | Feeds |
|---|---|---|
| 1 | Do safe event wrappers over `virt-sys` work with one `virEventRunDefaultImpl()` thread? | M2 |
| 2 | How much work is `SpiceConsole`? Is rdw usable as-is or as a reference? Does `spice-client-glib` 0.8 cover display, inputs and the agent channel? | M6 |
| 3 | Does libmks (Beta) connect through `virDomainOpenGraphicsFD` on a `qemu:///system` VM with `<graphics type='dbus' p2p='yes'/>`? | M12 |
| 4 | Can a domain carry `dbus` and `spice` graphics at once? | M12, doc 01 |
| 5 | Which XML tree crate (`xot`, `xmltree`, own tree on `quick-xml`) round-trips the golden files byte for byte? | M3 |
| 6 | Minimum versions of GTK 4, libadwaita, libvirt, spice-gtk, GtkSourceView 5, libosinfo across Fedora, Ubuntu LTS, Debian stable, Arch | M1, M13 |
| 7 | Do the provider traits hold up against a throwaway Proxmox provider (list VMs, open a SPICE console)? | M2 |

**Exit:** each answer recorded in doc 01 or doc 04 (§6 tree crate, §10.1 minimum-version table, doc 01's dual-graphics check). If spike 2 shows `SpiceConsole` is much bigger than expected, M6 is split before work starts. If spike 3 fails, see the libmks (Beta) note in M12.

### M1 · Repository, build and CI

**Done 2026-12-21.** What later milestones need to know:

- `packaging/build.sh` builds each package offline, installs it in a clean container and runs `build-aux/smoke-test.sh`, which opens the app. CI runs it for all four distros.
- `bindings/` holds only a README until M9 and M12 generate the crates.
- There are no `test:///` tests yet, because there is no libvirt code. M2 adds them and the libvirt dependency to CI and the packages.
- The native bundle's MIME type is installed for `*.vcvm.tar` and `*.vcvm.tar.zst`. M11 can still change those names, and then adds the type to the `.desktop` file.

**Builds:** the workspace from doc 04 §2 with empty crates, so every later milestone only adds code.

- Cargo workspace with `vc-xml`, `vc-core`, `vc-libvirt`, `vc-console`, `vc-app`; `bindings/` placeholders for `libmks(-sys)` and `libosinfo(-sys)`.
- Meson top level that drives Cargo, compiles Blueprint files and GResources, installs the `.desktop` file, metainfo, icons, MIME types and the GSettings schema `io.github.Mr_Tinkerer.VirtualCommando`.
- `adw::Application` with the app ID, single-instance D-Bus activation, an empty `AdwApplicationWindow`.
- Licensing from doc 05: `LICENSE` (GPL-3.0), `license = "GPL-3.0-or-later"` in every `Cargo.toml`, REUSE layout with SPDX headers and `LICENSES/`, `deny.toml` allow-list, note on the license of contributions in `CONTRIBUTING`, metainfo `<project_license>` and `<metadata_license>CC0-1.0</metadata_license>`.
- `tracing` setup (journal when launched from the desktop, stderr in a terminal), `gettext-rs` and an empty `po/`.
- dconf check at startup: warn if GSettings fell back to the memory backend (doc 04 §5.3).
- CI: the gates from §1, plus a job that builds the three native package formats (RPM spec, Debian packaging, PKGBUILD) from a `cargo vendor` tarball, offline. No Flatpak.

**Exit:** a clean checkout builds with `meson setup && meson compile`, all three packages install on their distro and open an empty window, and every CI gate is green.

### M2 · Core contract and libvirt provider (read side)

**Done 2026-12-21.** What later milestones need to know:

- The app doesn't use the provider yet. M4 registers `LibvirtProvider` in `main()` and reads `updates()`.
- All power actions and `console_source` already work in `vc-libvirt`, checked on `qemu:///system` with software emulation. M5 and M6 add the UI.
- `VmSummary` has no IP addresses yet. M5 adds them. The optional parts of `Connection`, such as snapshots, come with their milestones (doc 04 §3.3).
- The scripted QEMU checks are in `crates/vc-libvirt/tests/qemu.rs`. Not tested yet: real KVM, a remote host with a password, and a host that stops responding.
- On Ubuntu, QEMU's SPICE support is in a separate package, `qemu-system-modules-spice`. Without it, libvirt reports no SPICE and refuses such VMs. M6 has to explain that, and the `.deb` depends on it.

**Builds:** the provider boundary from doc 04 §3 and the read half of the libvirt provider from §4.

- `vc-core`: `Provider`, `Connection`, `ProviderRegistry` (scheme → factory, unknown-scheme error), `VmId`, `VmSummary`, `ProviderData`, `Capabilities`, `ModelUpdate`, `VcError` (plain-language summary plus provider detail), the job framework (ID, title, progress, cancel token, result), and the auth broker channel.
- `vc-core` `test-support` feature: `FakeProvider` with switchable capabilities, and the **provider conformance suite** (list, power, update stream, capability honesty).
- `vc-libvirt`:
  - The app-wide event thread (our own event loop, registered with `virEventRegisterImpl()` before any connection; libvirt's default one would share GTK's main context).
  - The safe `events` module over `virt-sys` for domain, network, storage pool, node device and secret events plus the close callback. This is the project's main `unsafe` code; callbacks only translate and `try_send`.
  - `LibvirtConnection`: worker pool (4), keepalive `set_keep_alive(5, 3)`, open on a worker, startup and reconnect resync (list all, read each, then subscribe), event-then-refetch with 50 ms coalescing, `ModelUpdate::{Added, Changed, Removed}` with the parsed definition as `ProviderData`.
  - `Capabilities` filled from `virConnectGetLibVersion`, `getCapabilities` and `getDomainCapabilities`, so features the host's libvirt lacks are hidden rather than failing (doc 04 §9).
  - Error mapping: libvirt access denied on `qemu:///system` → the "not in the `libvirt` group" `VcError` with its fix-it hint (doc 02 §1).
  - Registers schemes `qemu*` and `test`.
- Spike 7's findings applied to the trait signatures, if any.

**Tests:** event wrapper tests on `test:///default` (define, start, destroy, undefine → the right events, in order), Miri where possible, AddressSanitizer in a nightly job; conformance suite on `test:///default` and a custom `test:///…/host.xml`.

**Exit:** a headless test opens `test:///default`, receives the initial list through `updates()`, and sees a domain start reflected as `Changed` without any polling.

### M3 · XML model and apply engine

**Done 2026-12-22.** What later milestones need to know:

- **Editing a VM:** `LibvirtConnection::edit(id)` returns a `DomainEdit`. Change its `definition` with the accessors, then pass it to `apply_changes`. The `ApplyReport` says for each change whether it is done, waits for the guest, or waits for the next start, and why. M4's favourite, folder and notes can use the same two calls, which then leave the rest of the definition alone.
- **The Pending Changes popover** (M7) reads `DomainState::pending`. `VmSummary::pending_changes` is the short version for the generic UI. Undoing a row is an edit like any other.
- **Some accessors belong to the whole VM and not to a device,** because more has to change with them: `DomainDef::add_disk`, `set_disk_bus`, `set_boot_order` and `set_firmware`.
- **Renaming is not an edit.** `apply_changes` refuses a new name or UUID. M5 uses `virDomainRename`.
- **`DomainEdit::keep_until_shutdown`** is for the "now or after shutdown" question when removing a device. `DomainEdit::grow_disk` resizes a disk and never shrinks one.
- **NVMe disks need libvirt 11.5,** which is newer than our minimum. M7 has to offer only the buses that `virConnectGetDomainCapabilities` lists.
- **Changing the firmware leaves the old NVRAM file behind.** M7's Reset NVRAM has to run with it.
- `cargo run -p virtual-commando-xml --example coverage` lists which parts of libvirt's schemas have accessors: 166 of 3,635 for now.
- **Hot-plugging was checked on a real QEMU, but with software emulation and no operating system in the VM.** Not tested yet: a guest that lets go of a PCI device, USB passthrough of a real device, and anything on real KVM.
- **GNOME Boxes only makes VMs with KVM,** so its golden file is a definition that it edited, and not one that it created.

**Builds:** `vc-xml` (doc 04 §6) and the apply half of `vc-libvirt`. Can run in parallel with M4 and M5.

- The tree crate chosen in spike 5, wrapped in our `Document` type that keeps unknown elements, attributes, comments and order.
- Typed accessors for every P1 area (the M7 and M8 forms only call these): domain identity (`name`, `title`, `description`, UUID, `<metadata>`), `<os>` firmware auto-selection and loader/NVRAM, boot order, vCPUs and CPU mode, memory and max memory, disks and CD-ROMs (bus, source, format), interfaces (network, bridge, user/passt, model, MAC, link state), video, USB `<hostdev>`, TPM, RNG, channels (qemu-ga, spice vdagent), `<filesystem>` virtiofs/9p, `<graphics>` (SPICE, D-Bus), plus network, pool, volume and snapshot documents. Enums with `Other(String)` for unknown values.
- Our `<vc:app>` metadata element (namespace `https://github.com/Mr-Tinkerer/virtual-commando/xmlns/1`): icon, folder, favourite, notes, pending rename, console backend override.
- Structural diff between two documents, grouped by device, giving old → new values (this feeds the Pending Changes popover, mockup 06d).
- `vc-libvirt` apply engine: `apply_changes(id, DomainEdit) -> ApplyReport`, deciding per change between hot-plug (`attach`/`detach`/`update_device`), live tunables (`set_vcpus`, `set_memory`, `block_resize`, media change), and config-only (`define` of the new inactive XML). Pending changes detected by diffing live vs. `INACTIVE` XML ignoring runtime-only parts (doc 04 §4.4).
- Dev-only coverage tool: reads libvirt's RelaxNG schemas and lists which elements have accessors (doc 02's coverage checklist). It starts mostly red; that's expected.

**Tests:** golden-file round-trips (real XML from virt-manager, GNOME Boxes, virsh), `proptest` random edits, apply-engine tests on `test:///` for the config-only path. Hot-plug paths go on the manual KVM suite.

**Exit:** every golden file round-trips byte for byte; an edit made through accessors and applied to `test:///` comes back unchanged through a fresh `GetXMLDesc`.

### M4 · App shell and library

**Done 2026-12-22.** What later milestones need to know:

- **New shortcuts** go into `groups()` in `shortcuts.rs`, and the action into `VcMainView::set_up_actions`. The shortcuts window follows.
- **The Create and Import tiles** on empty pages are greyed out until the actions `win.new-vm` and `win.import` exist. The sidebar's "+" menu and the New VM button on the connection view come with the first thing that they can open (M9).
- **`vc-app` doesn't depend on `vc-console` yet,** because newer versions of Cargo warn about unused dependencies. M6 adds it back.
- **A VM's tab opens on Details.** M6 changes that to Console in `VcVmPage::new`. Console, Snapshots, Networks and Storage show a note that they aren't ready.
- **`ProviderUi`** (`providers/mod.rs`) describes the hardware and firmware of a VM. Editors and wizards get added to it.
- **IP addresses** have no row on Details yet. M5 adds it with the addresses.
- **Left for later:** OS logos (every VM has a letter tile, or a window for Windows; M9 adds the download), "Keep running in the background", the `tag:` filter, and passwords for remote hosts (all P2 or without a milestone). Connections can only be added in GSettings, under `connections`.
- **The Ask Before switches** in Preferences are saved, but nothing asks yet. M5 and M9 use them.
- **Checked on a real libvirt** with software emulation: define, start, pause, stop, undefine and a libvirt restart. The owner checked the pages on Arch Linux with KVM, on Niri and KDE Plasma. **Not tested yet:** the polkit password dialog of the fixes, and a screen reader.

**Builds:** the main window from doc 03 §2 on top of M2. Mockups: 01, 01-dark, 01b, 01c, 01d, 03 (read-only parts), 11, 13 (General page).

- `AdwApplicationWindow` + `AdwOverlaySplitView` + `AdwTabView`/`AdwTabBar`, Home as a pinned tab, reorderable tabs, Ctrl+W, Ctrl+PgUp/PgDn.
- The event consumer: the single reader of each connection's `updates()`, writing the view-models `VcConnection` and `VcVm` (doc 04 §5.2).
- Sidebar: `GtkTreeListModel` over connections, folders (from `<vc:app>`), VMs, then Networks and Storage rows; two-line VM rows with state dot and text; connection status dot, spinner and Reconnect button; `FilterListModel` search with `state:` and `tag:` filters, Ctrl+F.
- Auto-connect `qemu:///system` and `qemu:///session` ("User VMs") at startup; reconnect with 1 s to 30 s backoff and full resync; "Reconnect" banner on that connection's tabs.
- Home: VM grid with state pills and OS icon or letter tile (thumbnails come in M10, see §3, item 1), grid/list toggle, Host card (display only), Recent Activity fed from an in-memory list of the last events, and the empty state with its tiles (mockup 01b).
- Connection view (mockups 01c, 01d), grouped by folder.
- VM tab with the Console / Details / Snapshots switcher (Ctrl+1/2/3). Details is read-only for now: identity column (name, OS, IP placeholder, "Managed by: libvirt · QEMU/KVM" row per doc 04 §3.6), hardware summary, Notes.
- First-run page (mockup 11): KVM available, `virtqemud`/`libvirtd` socket running, user in `libvirt` group, nested virt. Fix-its via polkit (`usermod`, `systemctl enable --now virtqemud.socket`). Re-shown when a required check fails.
- Error pattern: `AdwAlertDialog` with summary, libvirt detail and Copy Details; `AdwToastOverlay` for quick results.
- Preferences dialog scaffold (four pages) with General filled in: style, system title bar, startup behaviour, Ask Before switches.
- Shortcuts window (Ctrl+?) generated from the action map, so later milestones only register actions.

**Tests:** view-model tests with `FakeProvider` (capability switches hide pages and grey actions), widget smoke tests under a headless GDK backend.

**Exit:** with `test:///default` and the local system connection, the sidebar, Home and Details reflect `virsh start`/`destroy`/`define` from a terminal within a second, with no refresh button.

### M5 · Lifecycle, power and jobs

**Done 2026-12-22.** What later milestones need to know:

- **Actions on a VM** are the `vm.…` group in `vm_actions.rs`. The header, its menus, the shortcuts and the context menu all use it, so a new action needs its code there, a line in `menu()`, and maybe one in `shortcuts.rs`.
- **Jobs:** `job::spawn` runs the work on its own thread, and `JobStore::add` shows it. While a job for a VM runs, the VM is busy and nothing else can be done with it. The one exception is a restart, during which it can be forced off or reset (`Work` in `library/vm.rs`). `errors.rs` and `main_view.rs` tell how it ended.
- **Move to Folder** came with the context menu. Dragging VMs onto folders, and actions for a whole folder or several selected VMs (`group_actions.rs`), came later. Folders inside folders have no milestone yet.
- **Greyed-out menu entries have no tooltip,** because GTK menus can't show one. Only the first power button names the provider.
- **The power menu has no icons,** unlike mockup 02b, because GTK menus don't show them next to text.
- **Checked on a real libvirt** with software emulation: every power action, renaming with a saved state, and deleting disks, UEFI settings and TPM state. The owner checked it on KVM, on KDE Plasma: the power actions with a Linux guest, IP addresses from the guest agent, renaming and deleting. **Not tested yet:** IP addresses from DHCP and ARP, and `autostartOnce` over a real reboot.
- **Display names can be anything.** `internal_name` in `vc-core` makes a libvirt name and file names from them, and `free_internal_name` one that is not taken. The wizard (M9) and cloning (M11) need the same.
- **GTK can log "Duplicate call to gdk_frame_timings_presented()".** It comes from GTK, and other GTK apps have it too.

**Builds:** everything in doc 02 §3 marked P1, plus the Jobs UI the later milestones rely on. Mockups: 02b, 03c (without the file list), 03d.

- Power actions through `Connection::power`: Start, Shut Down (ACPI), Reboot, Force Off, Force Reset, Pause/Resume, Suspend to disk (managed save) and Restore, Discard Saved State. Linked header button pair with the primary action for the current state, the power menu (mockup 02b), shortcuts Ctrl+B, Ctrl+Shift+P/Q/R/S. Force Off and Discard confirm unless "Don't ask again".
- `busy` spinners and the "saved state" badge.
- Autostart switch (and `autostartOnce` where libvirt has it).
- Guest agent indicator (agent lifecycle event) and guest IP addresses from DHCP leases, ARP and the agent, shown in Details and the list view.
- **Jobs card and Jobs popover** in the sidebar, bound to the `VcJob` store, with progress, step list and cancel. Needed by rename here and by Apply & Reboot, clone, import and export later. Desktop notification when a job ends and the window isn't focused.
- **Delete VM** (flow 4.5): `AdwAlertDialog` listing disks, NVRAM and TPM state with checkboxes and total size, shared and backing-file disks unticked and flagged, destructive button naming the action. Running VMs must be forced off first.
- **Rename** (doc 02 §3): the display name changes at once; for a running VM the pending rename is stored in `<vc:app>` and runs as a job at the next shutdown. Renaming related files was P2 and came right after M7, because the owner asked for it.
- VM context menu (doc 03 §4.6) with the P1 entries; P2/P3 entries are not shown.

**Tests:** power and rename paths on `test:///`; managed save, agent and IPs on the KVM suite.

**Exit:** every P1 lifecycle row in doc 02 §3 works from the header, the menu, the context menu and the keyboard, and the sidebar state always comes from events.

### M5.5 · Logging and reports

**Builds:** what [07 · Logging](07-logging.md) describes. Mockups: 14, 14-dark, 14b to 14e.

- A log file for each run in `$XDG_STATE_HOME/virtual-commando/logs/`, always on, with limits for size and number.
- Numbered steps with side steps: each action of the user, what it performs at once, and everything that follows from it through workers, jobs and libvirt calls. Messages of GTK, libvirt and other programs, panics, and runs that did not end properly.
- The Logs page, the last steps in error dialogs, and Save Report with private details replaced.
- QEMU's own log next to the step or crash it belongs to. For system VMs, a placeholder that the administrator's password replaces.
- Rules for logging in AGENTS.md, which every later milestone follows.

**Tests:** doc 07 §10.

**Exit:** doc 07 §11. In short: a failed start, a killed app and a saved report can each be explained without a terminal.

### M6 · SPICE console

**Done 2026-12-24,** except for the checks on a real machine below. What later milestones need to know:

- **The console tab** is `VcConsolePage` in `vc-app/src/console.rs`, and the widget is `SpiceConsole` in `vc-console` (doc 04 §7). M12 adds another `ConsoleView` and the choice between them. A VM's tab opens on Console.
- **A provider fills in the status bar and the USB menu** through `ProviderUi::status_devices`, `quick_action`, `usb_devices` and `set_usb`.
- **`VmSummary` has `displays`, `has_nvram` and `run`,** and `Connection` has `device_activity`, which M12 can use for its graphs.
- **`PowerButtons`** in `widgets/` is the pair of power buttons. The header and the fullscreen toolbar both use it.
- **Shortcuts of the app don't work while the input is captured or the pointer is over the console,** except those in `set_reserved_shortcuts`: fullscreen for now.
- **The boot menu is not a start option,** because libvirt can't turn it on for one start. It is a setting of the VM.
- **Snapshots in the fullscreen toolbar** come with M10, and the Console Type group in Preferences with M12. Clipboard sharing and sound are P2.
- **The hint in the status bar is cut off** when the window has no room for it.
- **Checked with a Linux desktop guest** and software emulation, on X11 and on Wayland (Weston): the picture, typing, both kinds of pointer, capturing and releasing in every way, guest resize, scaling, fullscreen, Send Keys, pasting text, ejecting a CD, unplugging the network, pausing, suspending, restoring, and a lost connection. The owner tried it on KVM, on KDE Plasma with a fractional scale: the picture, capturing and releasing, guest resize, fullscreen, and giving a USB stick to a VM and taking it back, with a Linux and a Windows guest. With OpenGL the picture stayed black there on a laptop with two graphics cards, and copying it from the graphics card did not help (#40). On Niri, everything works as on KDE, except Super with a mouse button. The input modes changed after that, and were tried on X11 and on KWin with software emulation.

**Builds:** `vc-console` with `ConsoleView` and `SpiceConsole` (doc 04 §7), the default console for every VM. Mockups: 02, 10, 13b (Input and Display groups).

- `ConsoleView` abstract widget: methods, properties, signals and `capabilities` flags exactly as doc 04 §7.1, so M12 only adds a subclass.
- `SpiceConsole` on the `spice-client-glib` crate: session opened from `ConsoleSource::Fd` (`virDomainOpenGraphicsFD` in `vc-libvirt`), display channel frames to `gdk::MemoryTexture`, or `gdk::DmabufTexture` if they can't be copied from the graphics card, keyboard and pointer through `SpiceInputsChannel`, agent channel for guest resize. Built from scratch (M0 ruled out rdw).
- Scale modes Fit, 100% and Resize guest to window (default on when vdagent is present).
- Input capture from doc 03 §3.2: the free mode, all input with Ctrl+Alt and in fullscreen, locking the mouse with Ctrl+G; both configurable in Preferences › Console, where only Ctrl+G can be cleared; "Send system shortcuts to the VM"; app shortcuts suppressed while the VM gets the keys.
- Send Keys menu (Ctrl+Alt+Del, Ctrl+Alt+Fn, custom combo recorder). "Paste Clipboard as Keystrokes" is included because it needs no agent.
- Fullscreen (Ctrl+Alt+Enter, F11) with the OSD hover toolbar, 2 s auto-hide, pin option.
- Status bar: capture hint, guest resolution, device activity icons, agent indicator.
- Off and suspended overlays: black when off, last frame dimmed when suspended or crashed, Start or Restore pill, Start Paused link (needs the matching libvirt flag, and is hidden if the host can't do it).
- Connection lost: the console freezes on its last frame under the Reconnect banner.
- USB menu in the header: for local connections it lists host USB devices and hot-plugs them as `<hostdev>` (the P1 passthrough row in doc 02 §6.6, which doc 01 notes covers the local "Connect USB device" use). SPICE usbredir is P2.
- Headless VMs (no graphics) show a status page saying the serial console arrives in P2.

**Real-machine checks left over from M0:** GPU-accelerated display (dmabuf frames), guest mouse cursors, clipboard, guest resize and Wayland. These need a machine with a GPU, KVM and a desktop guest. As soon as the console can run, write short steps for them and ask the owner to test.

**Tests:** widget smoke test with a fake `ConsoleSource`; the KVM suite covers display, input, capture/release on Wayland and X11, resize-guest, fullscreen, and lost-connection behaviour.

**Exit:** an Alpine and a Windows 11 guest are usable in a tab and fullscreen on KDE Plasma and Niri, input capture and release work in both styles, and guest resize follows the window when vdagent runs.

### M7 · Hardware editor and XML editor

**Done 2026-12-22.** What later milestones need to know:

- **The editor** is in `vc-app/src/providers/libvirt/editor/`. Each kind of device has a form there, and a form only reads and changes the `DomainEdit` that all pages share. A new device needs a form, a line in `add.rs`, and a name in `devices.rs`.
- **The XML view** is the widget `VcXmlView`, which knows nothing about VMs, so that M8 and M10 can use it. It checks the schema with `xmllint`, which is optional: without it, the view says that the XML was not checked, and libvirt still refuses what it can't read.
- **Apply & Reboot** is `restart.rs`. It works for any provider, and waits for a pending rename before it starts the VM again. `guest_wait.rs` waits for the guest, also after a plain Shut Down or Reboot.
- **Name** has a Rename… button that opens M5's dialog, because a rename has its own rules and is not part of Apply.
- **The operating system list** of the settings is a short one of our own (`os::KNOWN`). The wizard has all of libosinfo. **Change Icon** is a dialog and not a popover, and has generic icons, and the OS logos once they are downloaded (M9).
- **Only what the host offers is listed,** such as disk buses, CPU models and TPM types. Without an answer from libvirt, everything is.
- **In a narrow window** the Settings / XML switch, Revert and Apply & Reboot move to a bar at the bottom.
- **Checked on a real QEMU** with software emulation: the hot-plug matrix in `crates/vc-libvirt/tests/qemu.rs`, and Apply & Reboot with a guest that ignores the request. **Checked inside a Linux guest,** also with software emulation: every form of the editor, on Q35 and i440FX, with BIOS, UEFI and Secure Boot. Disks, media, network cards, random numbers, memory and the size of a disk change while the guest runs. A Q35 VM has only a few spare PCI ports. When they run out, further PCI devices wait for the VM to shut down. **Not tested yet:** vCPUs that are added to a running guest (Linux left them switched off there, and the Processor page has a hint about that), the sound servers, the TPM and serial ports of the host, a graphics card of the host, USB passthrough of a real device, and undoing a rename that needed the administrator's password. The owner checked renaming, also of a disk with the administrator's password, the diff, Apply, and Apply & Reboot with its notification on KVM, on KDE Plasma.

**Builds:** the libvirt `ProviderUi` settings editor (doc 03 §3.7, doc 04 §3.6) on M3's accessors and apply engine. Mockups: 06, 06b, 06c (row only; the switch itself lands in M12), 06d.

- Large `AdwDialog` (Ctrl+D) with the provider badge in the header and in the window title. Left list: Overview, Boot, CPU, Memory, then devices with amber dots; Add Device picker grouped by type; device removal asks "now or after shutdown" when hot-unplug is possible.
- Forms for every P1 row in doc 02 §6:
  - Overview: name, title, description, UUID, OS info; firmware, Secure Boot, NVRAM template, Reset NVRAM.
  - Boot: order across disks, CD and NICs, boot menu toggle.
  - CPU: count, max, hot-plug; mode host-passthrough / host-model / custom; topology (sockets, cores, threads), which sets the maximum.
  - Memory: current and max, live balloon resize.
  - Storage: add/remove disks and CD-ROMs with hot-plug, bus (virtio-blk, virtio-scsi, SATA, IDE, USB, NVMe), insert/eject media live, **live disk resize** (`virDomainBlockResize` plus the "grow the guest partition" hint, doc 02 §8).
  - Network: add/remove NICs with hot-plug, link up/down, connection (virtual network, bridge, user-mode passt/slirp) with the NAT / Bridged / Host-only / Custom presets, model, MAC generate/set.
  - Video model, VRAM and heads; USB host device passthrough by vendor/product or bus/address; TPM (emulated 1.2/2.0, passthrough, external swtpm, CRB/TIS); RNG (urandom, EGD, builtin); qemu-ga and spice vdagent channels; virtiofs and 9p with a host folder picker, including the memfd shared-memory backing virtiofs needs.
  - Display: the Console type row (doc 01 requirement), present but only offering SPICE until M12.
- "Advanced" expander rows for the rest of each device's libvirt options that have accessors; anything without a form stays editable in the XML view.
- **XML view** (GtkSourceView 5): per device and for the whole VM, Edit and Diff modes, schema validation against libvirt's RelaxNG before Apply. The same GtkSourceView component is reused in M8 and M10 for networks, pools, volumes and snapshots (doc 02 §17).
- Apply / Revert batching; the one-line amber banner with Review popover (old → new per change, undo per row, Undo All, Go to); "Shut Down Now"; **Apply & Reboot** as a job with the Force Off prompt after 30 seconds; "Pending changes" pill in Details.
- Details becomes editable where doc 03 §3.4 says so (Notes in place, Change Icon popover with bundled generic icons and "Choose Image…").

**Tests:** apply decisions unit-tested on M3; form ↔ XML sync tests (edit in one, check the other); hot-plug matrix on the KVM suite.

**Exit:** flow 4.3 works: change several devices on a running VM, Apply, hot-pluggable ones apply now, the rest show in Review and apply after shutdown. Every P1 device row in doc 02 §6 has a form.

### M8 · Storage pools and virtual networks

**Done 2026-12-28,** except for the checks with real guests below. What later milestones need to know:

- **The pages** are in `vc-app/src/providers/libvirt/objects/`. `ProviderUi::networks_page` and `storage_page` return an `ObjectPage`: the content and what goes into the header bar. `table.rs` is a table for things that are read again and again, with rows below others and columns that the user can resize and hide, and `FormDialog` is a small form with a check while typing.
- **For the wizard (M9),** `LibvirtConnection` has `networks()`, `storage_pools()`, `create_volume()` and `free_subnet()`.
- **The settings of a network are a draft until Apply,** in a dialog like the one of a VM (`network_editor.rs`). libvirt only takes over DHCP ranges and static leases while a network runs. Everything else is listed as waiting for a restart, and can be undone. `review.rs` has the list for both dialogs.
- **Moving a volume to another pool** (`move_volume.rs`) works like renaming the files of a VM, and changes the paths in all VMs, snapshots and overlays that use it.
- **The subnet of a network can move.** Its host address, DHCP ranges and static leases move along.
- **The XML of pools and volumes can only be looked at.** libvirt can't change a volume that exists, and a pool in P1 has nothing to change but its name and folder.
- **Delete and Wipe check first who needs the volume,** with the same rules as deleting a VM. If a VM or another image needs it, they say so and do nothing. A doubt is part of the question.
- **Reading the volumes refreshes the pool,** which sends an event for the pool. So `storage-changed` must never make the page read the volumes again, only the list of pools.

**Still to check on a real machine:** the lease table with real guests, a restart of a network that a running guest uses, and resizing, wiping and cloning large volumes.

**Builds:** the two libvirt-only pages (doc 03 §3.8, §3.9), shown only when `Capabilities` has storage and networks. Mockups: 08, 09.

- **Storage tab:** pools with capacity bars (amber > 60 %, red > 85 %); P1 pool type is directory; create, start, stop, refresh, delete, autostart. Volumes: create (qcow2, raw), resize, delete, wipe, clone (`virStorageVolCreateXMLFrom` as a job). Volume Type classification from VM, snapshot and backing-chain references, "Used by" and the "Not used by any VM" pill. Pools have no content events, so the tab reads them again every few seconds while it is visible, like the image list of the hardware editor, and has a Refresh button as a fallback. Clean Up Unused and Upload are P2 and hidden.
- **Networks tab:** table of all networks (mode, bridge, subnet, DHCP, autostart, start/stop); P1 modes NAT and isolated; Add Network dialog from presets with the next free `192.168.x.0/24`; sub-views Overview, IPv4, IPv6, DHCP (range, static leases, live lease table matched to VM names), XML. DNS and port forwarding are later phases and hidden.
- XML views for network, pool and volume.
- Provider badge in both page headers.

**Tests:** pools, volumes and networks on `test:///`; lease table and real directory pools on the KVM suite.

**Exit:** every P1 row in doc 02 §11 and §13 works, and the wizard (M9) can pick any pool and network these pages create.

### M9 · Create VM wizard, OS logos and credits

**Done 2027-01-01,** except for the checks on real KVM below. What later milestones need to know:

- **The wizard** is in `vc-app/src/providers/libvirt/new_vm/`. `draft.rs` has what the user chose and what follows from it, without any widget. A value follows the operating system and the host until the user changes it. `pages.rs` fills the pages, and `mod.rs` does what reaches the host. `ProviderUi::new_vm` opens it, for hosts with `Capabilities.create`.
- **Builders:** `NewVm` in `vc-xml/src/new_vm.rs` makes the definition. `LibvirtConnection::create_vm` in `vc-libvirt/src/create.rs` makes the volumes and the VM, and takes back what it made if something fails.
- **Detection** (`vc-libvirt/src/osinfo.rs`) has a thread of its own and gives up after 20 seconds, because libosinfo never returns from some images. It can only read images of this computer. For a remote host, the user picks the image from a pool, and the system by hand.
- **Customize before install** is `editor::customize`, the settings dialog on a VM that does not exist yet. Apply is called Create there.
- **On a host without a running storage pool,** the wizard plans the pool "default" in `/var/lib/libvirt/images`, or `~/.local/share/libvirt/images` for user VMs, and makes or starts it together with the VM. A virtual network that is off starts with the VM, because some systems install "default" but don't start it.
- **An image in a folder that QEMU may not open** can be opened up with one click, with `setfacl` from the package `acl` (`vc-libvirt/src/image_access.rs`).
- **UEFI firmware** is asked for with `stateless='no'`, because libvirt otherwise may pick one that forgets its settings ([#192](https://github.com/Mr-Tinkerer/virtual-commando/issues/192)).
- **Changed after the first test (2027-01-02):** the operating system is chosen on the page Install source (`os_row.rs`, `os_search.rs`), so the wizard has three pages. Every OS in libosinfo has a logo. New VM is above the VMs on Home and on the page of a connection, and each connection in the sidebar has a "+" (`win.new-vm-on`).
- **OS logos** are in `vc-app/src/os_logos/`. `list.rs` is the list of addresses. To add or take out a logo, change only that file. Doc 03 §2.1 says where they come from. The HTTP client is `ureq` with the TLS of the system (OpenSSL), because the other choice brings a certificate list under a license that is not on the list of doc 05.
- **Credits:** run `build-aux/credits.py` after a change of `Cargo.lock`. The CI fails if `credits-crates.xml` does not match. Everything that is not a crate goes into `credits.xml` by hand.

**Still to check on a real machine:** installing Fedora, Ubuntu, Debian, Alpine and Windows 11 to the end on KVM, with Secure Boot and a TPM for Windows, and the rights of an image in a home folder.

**Builds:** the New VM wizard (doc 03 §3.6) and the VM builders in `vc-xml` (doc 02 §4), the download of the OS logos (doc 03 §2.1), and the credits screen (doc 03 §3.14). Mockups: 04, 04b, 05, 05b, 11 (the "OS logos" row), 13 (the same row), 13c, 15.

- `libosinfo` / `libosinfo-sys` generated with `gir` from `Libosinfo-1.0.gir` (doc 04 §2).
- Builders: a domain tree from libosinfo recommendations, domain capabilities and wizard choices. Defaults: q35, firmware auto-selection (`<os firmware='efi'>` with Secure Boot features when chosen), TPM 2.0 on by default for Windows 11, virtio devices where the OS supports them, qemu-ga and spice vdagent channels, `<graphics type='spice'/>` (or D-Bus per the M12 default), virtio-rng.
- Four pages in `AdwNavigationView` (three now, see above): **Install source** (local ISO and existing disk image; the P2/P3 sources are hidden), **Operating system** (detected OS with correction dropdown; the unattended-install section is P3 and hidden, see §3 item 2), **Resources** (name with the M5 name rules, vCPUs, memory, disk size and pool, network preset, firmware, TPM, Customize hardware before install), **Summary** (Edit links, the synced Customize switch, "Start the VM and open its console").
- Customize before install opens the M7 editor on the not-yet-defined tree.
- Finish: create the disk volume, define, start, open the tab on the console (flow 4.1). Errors roll back the volume and definition.
- Preferences › New VMs page: default connection, pool, network, firmware, disk format.
- The New VM button on the connection view targets that connection; Ctrl+N.
- **OS logos** (doc 03 §2.1). Nothing is bundled, and nothing is fetched before the user clicks.
  - Logos come from the Dashboard Icons collection through jsDelivr, and from the project's own site if the collection doesn't have one (Pop!_OS: from Wikimedia Commons). Start with the tables in doc 03: check that each name still exists, check the address of the Pop!_OS logo on Wikimedia Commons, and pick the files for FreeBSD and OpenBSD. An OS that isn't on the list keeps the letter tile.
  - A list in the app maps libosinfo's OS IDs to a name in the collection or an address on the project's site. It has no image data. Windows is on it too, by version.
  - The "OS logos" row on the first-run page, with one **Download** button for all of them. It isn't a check, so it never makes the page come back. A setting of its own (`os-logos-asked`) shows the page once more to users who finished the first run before M9. It is set when the user leaves the page.
  - The download runs on a worker thread with a blocking HTTP client such as `ureq` (doc 04 §3.3), which must pass `cargo deny`. HTTPS only, also after a redirect, with a timeout and a size limit for each file. A file is kept only if it decodes as an SVG or PNG, and replaces the old one in one step.
  - Files go to `$XDG_DATA_HOME/virtual-commando/os-logos/` (doc 04 §5.3). `VcOsTile` uses them when they are there, and the letter tile, or the window tile for Windows, otherwise.
  - Preferences › General gets the same row (Download, Check for Updates, Remove), and Change Icon lists the logos that are downloaded.
  - Log steps as in doc 07 §2.1.
- **Credits** (doc 03 §3.14). A dialog that names every third-party library, crate, program and asset, with its license.
  - The crates come from `Cargo.lock`, only those that end up in the app, with the license and notice files from their sources. A script in `build-aux/` writes them into a data file that is committed, because distro builders have no network access.
  - C libraries, programs, artwork and build tools are in a second data file that is written by hand. Start from doc 05's table, the package recipes and `REUSE.toml`.
  - Both files are GResources. The dialog reads them when it opens, not at startup.

**Tests:** builder golden files per OS family; wizard view-model tests; the logo download against a local test server (success, one logo missing, wrong file type, too large, redirect to plain HTTP, offline), and a test that no request is made before the click; a CI check that the credits match `Cargo.lock` and that every entry has a license text; the full flow on the KVM suite with Fedora, Ubuntu, Debian, Alpine and Windows 11 ISOs.

**Exit:** flow 4.1 in under a minute from Home to a booting installer, for each test ISO, with UEFI and TPM where recommended. One click on the first-run page gives the VMs their logos, and the packages contain none. Credits names everything the app links, runs or shows from others.

### M10 · Snapshots and Home thumbnails

**Builds:** the Snapshots view (doc 03 §3.5), `SnapshotOps` in `vc-libvirt`, and the thumbnails on the VM cards of Home and the connection view (doc 03 §3.1, §3.1b). Mockups: 07, 07-dark, 01, 01-dark, 01c.

- `SnapshotOps`: list with parent links, create internal snapshots (qcow2, with memory when running), revert, delete, delete with children, current snapshot. Snapshot events refresh the tree.
- Take Snapshot (Ctrl+M) dialog with name and description; Revert to Current in the header.
- Thumbnail per snapshot: one `virDomainScreenshot` at snapshot time, stored under `$XDG_CACHE_HOME/virtual-commando/` keyed by VM UUID and snapshot name.
- Tree widget (custom `GtkSnapshot` drawing): left-to-right cards linked by curves, accent path from root to "You are here", grey branches, dashed "You are here" node, pan, Ctrl+scroll zoom, Fit; keyboard navigation (arrows, Enter reverts after confirmation). List view toggle as the accessible alternative.
- Side panel: screenshot, name, date, size, pills, description (read-only; editing is P2), Revert and Delete…. Clone to New VM and Export are P2 and hidden.
- **Branching and switching:** revert to any snapshot, the next snapshot becomes a child of it; the unsaved-state guard ("Take a snapshot of the current state first?") on every revert and branch switch.
- **Two reverts within a second:** for an external snapshot, libvirt creates a new file for every disk and names it after the current second (`<disk>.<seconds since 1970>`). A second revert in the same second fails with `VIR_ERR_CONFIG_UNSUPPORTED` ("external snapshot file for disk … already exists"), and leaves the VM as it was. The snapshots that the app creates are internal, which don't have this problem, but a VM can have external ones from other tools. So `SnapshotOps` has to leave more than a second between two reverts of the same VM, as a wait on the worker thread and not as an error for the user (issue #50).
- "Snapshot deleted · Undo" toast: the delete is deferred 5 s (doc 03 §5).
- XML view for snapshots (doc 02 §17).
- Details identity column: current snapshot row with Manage.
- **Home thumbnails:** the VM cards of Home and the connection view show the guest's screen instead of the OS icon or letter tile, with the state pill on top. They use the same `virDomainScreenshot` call as the snapshot thumbnails, on a worker thread and scaled down before they reach the UI.
  - **Running:** a new frame every few seconds, only for cards that are on screen, and never two requests at once for one VM. The interval is fixed until M12 adds the refresh rate to Preferences › Monitoring.
  - **Paused:** one frame when the VM is paused, or when the app starts and finds it paused. Then no more requests until it resumes, because the screen can't change.
  - **Suspended:** the last frame. libvirt can't take a screenshot of a saved VM, so the app takes one right before its own Suspend. If another program suspended the VM, the card shows the last frame the app has. The PNGs in `$XDG_STATE_HOME/virtual-commando/screens/` (`library/pictures.rs`) already keep the picture of a suspended VM over a restart of the app, but today only if its console was open. They still go away when the VM starts, when its saved state is discarded and when it is deleted.
  - **Off:** the last frame. The console drops its picture when a VM is off (`Status::has_picture`), so the card's frame is stored separately, under `$XDG_CACHE_HOME/virtual-commando/`. Only the user can read these files, like the ones of suspended VMs, and deleting a VM deletes its frame.
  - **No frame** (no graphics card, never seen running, or the screenshot failed): the OS icon or letter tile, as before. A failed screenshot is logged but shows no error.

**Tests:** tree layout unit tests on synthetic trees; snapshot operations on `test:///`; which frame a card shows in each state, and when it asks for a new one; memory snapshots, revert, and thumbnails of running, paused and suspended VMs on the KVM suite.

**Exit:** flow 4.2, including two branches from one older snapshot, both kept intact in the tree. Home shows the screen of a running, a paused and a suspended VM without their consoles ever being opened, and the suspended one is still there after the app restarts.

### M11 · Clone, import and export

**Builds:** the P1 rows of doc 02 §3 (clone) and §9 as jobs, plus the Import and Export wizards. Mockup: 12. The Clone dialog, Export pages and Delete dialog are on doc 03's "not mocked yet" list and get mockups at the start of this milestone (Delete is needed earlier, in M5, so its mockup is drawn then).

- **Full clone** job: copy every disk (`virStorageVolCreateXMLFrom` or `qemu-img convert` for local files), new UUID and name, new MACs, copy NVRAM and TPM state, rewrite paths in the cloned definition, keep `<vc:app>` but not folder-specific state. Linked clones are P2 and the option is hidden.
- **Native bundle** (`.tar` / `.tar.zst`): libvirt XML, disks (sparse-aware), NVRAM, TPM state, snapshot metadata (`VIR_DOMAIN_SNAPSHOT_CREATE_REDEFINE` on import), app metadata, and a manifest of SHA-256 checksums written now so the P2 integrity check can verify old bundles.
- **Bare disk images**: import qcow2, raw, vmdk, vdi, vhdx, vhd through `qemu-img convert` into the chosen pool; export a disk to any of them.
- **Convert Image…** on the page of a disk in the hardware editor, for a VM that is shut down: the same `qemu-img convert` job writes a new image next to the old one (qcow2, raw, vmdk, vdi or vhd, but not vhdx, which libvirt does not know), then the VM uses the new one and its format. The old image stays until the user deletes it. If the job fails or is cancelled, the VM keeps the old one. A disk with snapshots cannot be converted, because the new image would not have them.
- **libvirt XML only**: import (define from file, with the name rule check) and export.
- **Flatten linked chains on export**: any backing chain is collapsed into a standalone disk (doc 02 §9.2).
- Import wizard: pick a file or drop it on the window (Ctrl+O), show detected OS, CPUs, RAM, disks, NICs, choose name, pool and network, warn about anything not carried over. The P2 formats (OVA, OVF, VMX, Hyper-V) and virt-v2v are recognised and shown as "coming later" rather than failing silently. The new VM appears greyed out with a progress ring until the job ends.
- Export wizard: format (native bundle, disk only, XML only), destination via the file chooser portal, compression, include snapshots (native bundle only), summary.
- All jobs report progress parsed from `qemu-img` and the tar/zstd pipeline, can be cancelled, and clean up partial output. They are local-connection only; remote import/export is P3 (doc 04 §4.6).

**Tests:** round trip export → delete → import of a VM with snapshots, NVRAM and TPM on the KVM suite; disk-format conversion matrix; cancellation leaves no stray files.

**Exit:** a VM exported as a native bundle on one machine imports on another with snapshots, firmware and TPM intact; a raw disk and a bare XML both import into working VMs.

### M12 · Performance graphs and libmks (Beta)

**Builds:** the remaining P1 monitoring row and the opt-in second console backend. Mockups: 03 (Performance column), 06c, 13b (Default backend), 13d, 13e.

- **Stats sampler** per connection (`virConnectGetAllDomainStats` for running VMs at the Preferences interval), sleeping when nothing on screen shows stats; ring buffer per VM in the view-model.
- Performance column in Details: CPU, memory, disk I/O, network I/O for the last 60 s, current value large. "Last run" info and storage for shut-off VMs. The bigger graph with time range is P2.
- Preferences › Monitoring page, including the refresh rate of the Home thumbnails (M10) and their pause for remote connections.
- **libmks (Beta)**: re-check for a libmks 1.0 tag first (doc 01). Pin a known-good commit as a Meson subproject, generate `libmks` / `libmks-sys` with `gir`, write `MksConsole` as the second `ConsoleView` subclass (`ConsoleSource::Fd` → `gio::DBusConnection` → libmks). Preferences › Console default backend and VM Settings › Display › Console type become live: turning it on adds `<graphics type='dbus' p2p='yes'/>` and shows "Applies after the VM restarts" with Restart the first time, greys out for remote, and falls back to SPICE for a local VM without a D-Bus display. Every label reads "libmks (Beta)". Features libmks lacks (USB redirection, drag-and-drop, smartcard) offer "Switch this VM to SPICE" using the `capabilities` flags. M0 showed both graphics devices can coexist, so the D-Bus device is added next to SPICE and later switches are instant.

**Tests:** sampler on `test:///`; the console KVM checks from M6 repeated with libmks (Beta).

**Exit:** graphs update live without stutter with ten running VMs; a local VM switched to libmks (Beta) and back keeps working after each restart.

### M13 · P1 hardening and packages

**Builds:** nothing new; it makes P1 shippable as native packages.

- Full manual KVM suite on Fedora, Ubuntu LTS, Debian stable and Arch at the minimum versions from spike 6, on KDE Plasma and Niri, plus best-effort GNOME, Xfce and X11.
- Adaptive layout check at the doc 03 §7 widths; keyboard shortcuts complete and listed in the shortcuts window; light and dark screenshots compared with the mockups.
- Error-path review: every libvirt error P1 can hit has a plain-language summary.
- Performance pass: startup with 50 VMs on `test:///`, event storms (coalescing), memory use with several consoles open.
- Licensing and trademarks (doc 05): `cargo deny` and `reuse lint` clean; no OS logo in any package or in the release tarball's app data, each logo of M9 can still be downloaded; trademark search on "Virtual Commando".
- Packages: RPM spec (COPR-ready), Debian packaging (PPA-ready), PKGBUILD (AUR-ready), each built offline from the vendored release tarball. **Whether to publish them is your decision** (doc 02 §18 leaves publishing open).
- Doc 02's coverage checklist regenerated, and the XML-only list recorded as the starting point for P2.

**Exit:** the doc 02 one-sentence P1 definition holds on all four distros: connect to the local host, create a VM from an ISO with UEFI and TPM in a few clicks, run it in a tab with a smooth console, take and revert snapshots from a tree view, edit common hardware, manage NAT networks and directory storage pools, see live graphs, and use the XML editor for anything without a form.

---

## 3. Scope notes

Places where docs 02 and 03 don't line up exactly for P1. The roadmap follows the choice listed here; any of them can be changed.

1. **Home thumbnails.** Doc 02 §2 first had them as P2. They are now P1 and part of M10, because the snapshot thumbnails there use the same `virDomainScreenshot` call. Until then, Home shows OS icons or letter tiles.
2. **Unattended install.** The Operating system page in mockups 04b/04d holds unattended-install fields, which are P3. In P1 that page only confirms the OS, and the section is hidden (not greyed out, to avoid promising it).
3. **Jobs card and popover.** Doc 03 §9 lists the Jobs popover as P2, but P1 rename, Apply & Reboot, clone, import and export all run as jobs. The roadmap builds a minimal Jobs card and popover in M5.
4. **Recent Activity and the Host card on Home.** The event log and Host tab are P2. P1 keeps an in-memory recent list and a display-only Host card. The Logs page (M5.5) is for finding out why something failed, and doesn't replace the event log.
5. **Connect to a Host tile.** Remote SSH connections are P2, so the empty-state "Connect to a Host" tile and the Add Connection item are hidden in P1.
6. **Serial console.** P2, so VTE isn't a dependency of P1. Headless VMs show a placeholder. This doesn't change the license decision in doc 05.
7. **USB in the console header.** SPICE usbredir is P2; in P1 the USB menu does local `<hostdev>` hot-plug (P1 passthrough), as doc 01 describes for libmks.
8. **libmks (Beta) in P1.** Doc 02 §5 puts the opt-in backend in P1. It's scheduled last among features (M12) and isolated in `vc-console`, so if spike 3 fails or libmks breaks before 1.0, it can move to P2 without delaying anything else. That move would be your call.
9. **Provider badges.** Doc 04 §3.6 asks for a provider badge on settings screens, which the mockups don't show yet. The roadmap implements it in M4 and M7; the mockups need updating before M7.
10. **Missing mockups.** Delete dialog (needed in M5), Clone dialog and Export pages (M11), and the Jobs popover (M5) are on doc 03's "not mocked yet" list. Each gets a mockup at the start of its milestone.

---

## 4. P1 traceability

Every P1 row in doc 02 and the milestone that delivers it.

| Doc 02 | Feature | Milestone |
|---|---|---|
| §1 | Auto-connect `qemu:///system` and `qemu:///session` | M4 |
| §1 | Polkit / auth prompts handled gracefully | M2 (error mapping), M4 (first-run, fix-its) |
| §2 | Sidebar tree with networks and storage | M4 |
| §2 | Search and filter | M4 |
| §2 | Home page tiles (empty state) | M4 |
| §2 | Thumbnail of the guest screen on the home page | M10 |
| §2 | Import existing VM | M11 |
| §2 | Live status updates from events | M2, M4 |
| §3 | Start, shut down, reboot, force off, force reset | M5 |
| §3 | Pause / resume | M5 |
| §3 | Save to disk / restore | M5 |
| §3 | Autostart | M5 |
| §3 | Clone VM (full copy) | M11 |
| §3 | Delete VM with optional storage removal | M5 |
| §3 | Rename VM, including while it runs | M5 |
| §3 | Rename related files with the VM | M7 |
| §4 | Install from local ISO | M9 |
| §4 | Import existing disk image | M9 (wizard source), M11 (import wizard) |
| §4 | OS detection with libosinfo | M9 |
| §4 | Firmware choice: BIOS, UEFI, UEFI + Secure Boot | M9 |
| §4 | TPM 2.0 toggle | M9 |
| §4 | Simple vs. advanced mode | M9 (with the M7 editor) |
| §5 | Embedded console in a tab | M6 (SPICE), M12 (libmks (Beta)) |
| §5 | Fullscreen with hover toolbar | M6 |
| §5 | Scale to window, 1:1, auto-resize guest | M6 |
| §5 | Keyboard grab and release with configurable hotkey | M6 |
| §6.1 | Name, title, description, UUID, OS info | M7 |
| §6.1 | Firmware, Secure Boot, NVRAM template, reset NVRAM | M7 |
| §6.1 | Boot order and boot menu | M7 |
| §6.2 | vCPU count, max, hot-plug | M7 |
| §6.2 | CPU mode | M7 |
| §6.2 | Topology | M7 |
| §6.3 | Current and max memory, live balloon | M7 |
| §6.4 | Add / remove disks and CD-ROMs, hot-plug | M7 |
| §6.4 | Disk bus choice | M7 |
| §6.4 | Insert / eject media live | M7 |
| §6.4 | Convert an image that a VM uses | M11 |
| §6.5 | Add / remove NICs, hot-plug, link toggle | M7 |
| §6.5 | Connection: virtual network, bridge, user-mode | M7 |
| §6.5 | NAT / Bridged / Host-only / Custom presets | M7, M9 |
| §6.5 | NIC model | M7 |
| §6.5 | MAC address | M7 |
| §6.5 | Guest IP addresses | M5 |
| §6.6 | Video | M7 |
| §6.6 | Sound | M7 |
| §6.6 | Input devices | M7 |
| §6.6 | USB controller model and ports | M7 |
| §6.6 | Other controllers | M7 |
| §6.6 | USB redir channels in the settings | M7 |
| §6.6 | Serial and parallel ports, text consoles | M7 |
| §6.6 | Watchdog | M7 |
| §6.6 | USB host device passthrough | M6 (console menu), M7 (editor) |
| §6.6 | QEMU guest agent channel by default | M7, M9 |
| §6.6 | SPICE vdagent channel | M7, M9 |
| §6.6 | TPM | M7 |
| §6.6 | RNG | M7 |
| §6.6 | virtiofs and 9p | M7 |
| §7 | Take snapshot | M10 |
| §7 | Snapshot Manager tree | M10 |
| §7 | Revert, delete, delete with children | M10 |
| §7 | Branching snapshots | M10 |
| §7 | Switch branches with unsaved-state prompt | M10 |
| §8 | Live disk resize | M7 |
| §9.1 | Native bundle import/export | M11 |
| §9.1 | Bare disk images import/export | M11 |
| §9.1 | libvirt XML only | M11 |
| §9.2 | Import wizard | M11 |
| §9.2 | Export wizard | M11 |
| §9.2 | Flatten linked chains on export | M11 |
| §11 | List, create, start, stop, delete, autostart networks | M8 |
| §11 | NAT and isolated modes | M8 |
| §11 | IPv4/IPv6 subnets, DHCP ranges, static leases | M8 |
| §11 | DHCP lease table with guest names | M8 |
| §13 | Pools with capacity bars | M8 |
| §13 | Directory pools | M8 |
| §13 | Create, start, stop, refresh, delete, autostart pools | M8 |
| §13 | Volumes: create, resize, delete, wipe, clone | M8 |
| §15 | Per-VM live graphs | M12 |
| §15 | Log file, Logs page and reports | M5.5 |
| §16 | Agent connected indicator | M5 |
| §17 | XML editor for every object | M7 (VM), M8 (network, pool, volume), M10 (snapshot). nwfilter and secret pages are P3, so their XML editors arrive with them. |
| §17 | Syntax highlighting and schema validation | M7 |
| §18 | Light/dark mode, adaptive layout | every UI milestone, checked in M13 |
| §18 | Tabs, reorderable | M4 |
| §18 | Keyboard shortcuts and shortcuts window | M4 (window), each milestone (its actions), M13 (complete) |
| §18 | Preferences | M4 (General), M6 (Console), M9 (New VMs), M12 (Monitoring) |
| §18 | Error dialogs with Copy Details | M4 |
| §18 | First-run checks | M4 |
| §18 | OS logos, downloaded with one click | M9 |
| §18 | Credits screen | M9 |

## 5. After Phase 1

P2 (v1.0) starts from M13's coverage checklist and the scope notes above. The natural first P2 milestones are remote SSH connections with remote SPICE (doc 04 §7.2), clipboard, audio and usbredir in `SpiceConsole`, linked clones, and OVA/OVF import through `virt-v2v`, because P1's crates already have the seams for them.
