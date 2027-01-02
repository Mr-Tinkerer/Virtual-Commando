# Virtual Commando · 04 · Architecture

**Status:** Draft for review
**Date:** 2026-12-21
**Depends on:** [01 · Language and framework](01-language-and-framework.md), [02 · Feature list](02-feature-list.md), [03 · UX design](03-ux-design.md)

This document covers how the code is organised before any of it is written: how the project is split into crates, how other hypervisor platforms can be added next to libvirt, how the app talks to libvirt without freezing the UI, how libvirt events reach the screen, how the two console backends plug in, where state lives, and how we test it all. It also records the packaging decision.

---

## 0. The short version

- **Seven crates in one Cargo workspace** (plus the two generated `-sys` crates). A generic core that defines the provider contract, the libvirt provider and its XML model, a console crate with both backends behind one widget interface, the GTK app itself, and two generated binding crates (libmks, libosinfo).
- **Hypervisor providers.** The core, console and generic UI talk to a `Provider` / `Connection` trait, never to libvirt directly. The connection URI's scheme picks the provider (`qemu://` → libvirt, a future `pve://` → Proxmox VE). Each provider reports its capabilities, and brings its own hardware settings editor, which always shows which provider it belongs to.
- **The GTK main thread never calls libvirt.** Every libvirt call runs on a worker thread and comes back to the UI as a future that the UI `await`s with `glib::spawn_future_local`.
- **One background thread runs libvirt's event loop** for all connections. Event callbacks only translate the event and push it into a channel. The UI side reads that channel and updates the model.
- **Events, not polling, drive state.** Only what libvirt has no event for is polled, such as performance stats and discarded saved states (4.1).
- **One-way data flow.** UI action → provider call → libvirt (or another platform) → event → model update → every widget bound to that model updates. The UI never guesses the new state.
- **`ConsoleView` is an abstract GTK widget** with two subclasses, `SpiceConsole` (spice-client-glib, local or remote, **the default for now**) and `MksConsole` (libmks (Beta), local only, opt-in). The console tab only knows `ConsoleView`.
- **The XML model keeps a full document tree and puts typed accessors on top of it**, so settings the forms don't know about are never lost (doc 02's "never thrown away" rule).
- **Tests run against libvirt's built-in `test:///` driver**, which needs no QEMU, no root and no daemon, so they run in CI.
- **Packaging: native distro packages only for now** (decided 2026-12-21). No Flatpak.

```
┌──────────────────────────── GTK main thread ───────────────────────────┐
│  Widgets (Blueprint)  ←bind→  View-models (GObjects in gio::ListStore) │
│        │ actions                         ▲ model updates               │
│        ▼                                 │                             │
│  Connection calls ────┐        event consumer (spawn_future_local)     │
└───────────────────────┼─────────────────────────▲──────────────────────┘
                        │ request + oneshot       │ async_channel<ModelUpdate>
┌───────────────────────▼─────────────────────────┴──────────────────────┐
│  virtual-commando-core: ProviderRegistry, Connection trait, types      │
│  virtual-commando-libvirt (no GTK), the first provider:                │
│   LibvirtConnection per URI ── worker pool ──► virt::Connect           │
│   Job threads (clone, export, migrate, backup)                         │
│   libvirt event thread: our own event loop for all connections         │
│   Stats sampler per connection (virConnectGetAllDomainStats)           │
└────────────────────────────────────────────────────────────────────────┘
```

---

## 1. Decisions recorded here

| Topic | Decision | Date |
|---|---|---|
| Packaging | **Native distro packages for now** (Fedora/RPM, Debian/Ubuntu .deb, Arch PKGBUILD). No Flatpak. Revisit after v1.0. | 2026-12-21 |
| Crate layout | Seven-crate workspace plus two `-sys` crates (section 2). Replaces the two-crate plan in doc 01's risk table. | Proposed |
| App ID | `io.github.Mr_Tinkerer.VirtualCommando`, used for the GApplication/D-Bus name, GSettings schema, desktop file, metainfo and icon names. Per-VM XML metadata namespace: `https://github.com/Mr-Tinkerer/virtual-commando/xmlns/1` (prefix `vc`). Neither is ever fetched; they only need to be unique. | 2026-12-21 |
| Providers | Core, console and generic UI go through a provider trait; the URI scheme picks the provider; libvirt is the first and only planned provider; settings editors are per provider and labelled with it (section 3). | 2026-12-21 |
| Threading | Worker threads + one libvirt event thread, results returned to GLib as futures. No Tokio. | Proposed |
| XML model | Mutable XML tree of our own on `quick-xml` with typed accessors, instead of plain serde structs. | Decided in M0 |
| Console | `ConsoleView` abstract widget, two subclasses. **SPICE is the default for all VMs for now**; libmks (Beta) is opt-in for local VMs and always shown with the "(Beta)" label. | 2026-12-21 |

**Why native packages makes life easier:** Flatpak would have meant talking to the host's libvirt socket through sandbox holes, running `qemu-img`, `virt-v2v` and `swtpm` on the host through `flatpak-spawn`, and fighting the sandbox for USB and file access. With native packages we link the system's libvirt, libmks (Beta), spice-gtk, libosinfo, GtkSourceView and VTE directly and call host tools normally. Doc 01's packaging row and its "Flatpak manifest" mention should be read as superseded by this.

---

## 2. Workspace and crates

```
virtual-commando/
├── Cargo.toml                 # [workspace]
├── meson.build                # builds the app, resources, translations, desktop files
├── crates/
│   ├── vc-xml/                # crate: virtual-commando-xml
│   ├── vc-core/               # crate: virtual-commando-core (generic, provider contract)
│   ├── vc-libvirt/            # crate: virtual-commando-libvirt (provider #1)
│   ├── vc-console/            # crate: virtual-commando-console
│   └── vc-app/                # crate + binary: virtual-commando
│                              # future: vc-pve/ (Proxmox VE provider), …
├── bindings/
│   ├── libmks/  libmks-sys/   # generated with gir from Mks-1.gir
│   └── libosinfo/ libosinfo-sys/  # generated with gir from Libosinfo-1.0.gir
├── data/                      # .desktop, metainfo, icons, GSettings schema, MIME types
├── po/                        # translations
└── tests/                     # integration tests against test:/// (section 8)
```

| Crate | What's in it | Depends on | GTK? |
|---|---|---|---|
| **virtual-commando-xml** | Part of the libvirt provider. The typed libvirt XML model: domain, device, network, pool, volume, snapshot, nwfilter, secret, and our own `<metadata>` namespace. Parsing, editing, writing, diffing. Builders for new VMs (what virt-manager's `virtinst` does). | an XML tree crate (see 6) | No |
| **virtual-commando-core** | The provider contract and everything generic: `Provider` / `Connection` traits, `ProviderRegistry`, shared types (`VmId`, `VmSummary`, `Capabilities`, `ConsoleSource`, `ModelUpdate`, `VcError`), the job framework and the auth broker. No libvirt. | `async-channel`, `futures` | No |
| **virtual-commando-libvirt** | The libvirt provider: connection services, the event thread, safe wrappers for libvirt events, the stats sampler, libvirt jobs (clone, export, import, migrate, backup), `qemu-img`/`virt-v2v` runners, OS detection. | `vc-core`, `vc-xml`, `virt`, `virt-sys`, `libosinfo` | No |
| **virtual-commando-console** | `ConsoleView` and its two backends, plus the serial/text console (VTE). | `gtk4`, `libmks`, `spice-client-glib`, `vte4`, `vc-core` (for `ConsoleSource`; no libvirt) | Yes |
| **virtual-commando** | The app: windows, pages, dialogs, Blueprint files, GObject view-models, actions, preferences (GSettings), notifications, and one `ProviderUi` module per provider (3.6). Registers the providers at startup. | `gtk4`, `libadwaita`, `sourceview5`, all of the above | Yes |
| **libmks / libmks-sys** | Rust bindings for libmks. No crate exists on crates.io, so we generate them with `gir` from libmks's introspection data and keep them in the repo. | `gtk4` | Yes |
| **libosinfo / libosinfo-sys** | Bindings for OS detection and recommended specs. A small third-party `libosinfo` crate exists (0.1.1), but generating our own with `gir` is safer for coverage. | `glib`, `gio` | No |

**Why split it this way:**

- **The hard logic is testable without a display.** `vc-xml`, `vc-core` and `vc-libvirt` have no GTK, so their tests run headless and fast.
- **The UI can't call libvirt by accident.** The app only sees the async provider API and `vc-libvirt`'s async extras, never `virt::Connect` (`vc-libvirt` doesn't re-export `virt`), so a blocking call on the main thread is a compile error rather than a code-review catch.
- **Console churn stays contained.** libmks (Beta) is at `1.0.alpha` and its API may change. Only `vc-console` touches it.
- **Faster rebuilds.** Changing a dialog doesn't recompile the XML model.
- **New platforms are additive.** A new provider is a new crate plus a `ProviderUi` module (section 3).

We could add more crates later (for example a `vc-cli` for scripting, or an MCP server for the "Integrations" page in doc 03), and they would reuse `vc-core` and the provider crates unchanged.

---

## 3. Hypervisor providers

libvirt is the first and main backend, but the app must not be welded to it. Other VM platforms that libvirt can't manage, such as Proxmox VE, XCP-ng (XAPI) or Incus, should be addable later as new crates, without rewriting the core, the console or the generic UI. So everything above the backend talks to a **provider**, and libvirt is provider number one.

### 3.1 Which code is generic and which is per provider

| Generic (written once, works for every provider) | Per provider |
|---|---|
| Sidebar library, search, folders, home page, tabs | How to connect, authenticate and reconnect |
| VM lifecycle and power actions, busy state, errors, toasts | How VMs, state and changes are read (events or polling) |
| Console tab, fullscreen, detached window (`ConsoleView`) | Where the console stream comes from (`ConsoleSource`, 3.5) |
| Snapshot tree view, Jobs card, performance graphs | The **hardware settings editor** and the raw config view (XML for libvirt) |
| View-models, actions, preferences, notifications | The New VM and Import wizards (they build provider-specific configs) |
| Capability-driven hiding and greying out (3.4) | Pages for objects only some providers have (virtual networks, storage pools, nwfilters, secrets) |

### 3.2 Picking the provider from the URI

Every saved connection is a URI. A `ProviderRegistry` in `vc-core` maps the URI scheme to a provider factory, so the scheme alone decides which crate handles the connection.

| Scheme | Provider | Crate | Example |
|---|---|---|---|
| `qemu`, `qemu+ssh`, `qemu+tls`, `qemu+tcp`, `qemu+unix`, `qemu+ext` | libvirt | `vc-libvirt` | `qemu:///system`, `qemu+ssh://user@host/system` |
| `test` | libvirt (test driver, for development and CI) | `vc-libvirt` | `test:///default` |
| Other libvirt drivers (`xen`, `lxc`, `ch`, …) | libvirt, if we ever enable them | `vc-libvirt` | not planned |
| `pve` | Proxmox VE (future) | `vc-pve` | `pve://192.168.1.10:8006` (port defaults to 8006) |

Rules:

- Network-only providers use **two slashes plus a host** (`pve://host`). Three slashes (`qemu:///system`) is libvirt's convention for "this machine", and a Proxmox server is always remote.
- Providers register at startup in the app's `main()`. Adding a provider means adding a crate and one `registry.register(...)` line.
- An unknown scheme gives a clear error in the Add Connection dialog ("No provider for `foo://`").
- The saved connection also stores the provider ID (`libvirt`, `pve`), so the sidebar can show the right badge even while the connection is offline.

### 3.3 The provider traits

`vc-core` defines the contract and the shared types, and knows nothing about libvirt.

```rust
// Built in M2. The comments in crates/vc-core/src/provider.rs have the exact promises.
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;                  // "libvirt", "pve"
    fn display_name(&self) -> &str;              // "libvirt · QEMU/KVM", "Proxmox VE"
    fn schemes(&self) -> &[&str];
    fn connect(&self, uri: &Uri, auth: AuthBroker) -> BoxFuture<'static, Result<Arc<dyn Connection>, VcError>>;
}

pub trait Connection: Send + Sync {
    fn provider(&self) -> ProviderId;
    fn uri(&self) -> &Uri;
    fn capabilities(&self) -> Arc<Capabilities>;                 // can change on reconnect
    fn updates(&self) -> async_channel::Receiver<ModelUpdate>;   // same stream for every provider
    fn reconnect(&self) -> BoxFuture<'static, Result<(), VcError>>;
    fn power(&self, vm: &VmId, action: PowerAction) -> BoxFuture<'static, Result<(), VcError>>;
    fn set_autostart(&self, vm: &VmId, autostart: Autostart) -> BoxFuture<'static, Result<(), VcError>>;
    fn set_app_metadata(&self, vm: &VmId, change: AppMetadata) -> BoxFuture<'static, Result<(), VcError>>;
    fn rename_plan(&self, vm: &VmId, name: &str) -> BoxFuture<'static, Result<Vec<RenameFile>, VcError>>;
    fn rename(&self, vm: &VmId, display_name: &str, name: Option<NewName>) -> BoxFuture<'static, Result<(), VcError>>;
    fn finish_rename(&self, vm: &VmSummary) -> JobHandle;       // once the VM is off
    fn delete_plan(&self, vm: &VmId) -> BoxFuture<'static, Result<DeletePlan, VcError>>;
    fn delete(&self, vm: &VmSummary, files: Vec<VmFile>) -> JobHandle;
    fn guest_addresses(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<GuestAddresses>, VcError>>;
    fn console_source(&self, vm: &VmId, kind: ConsoleKind) -> BoxFuture<'static, Result<ConsoleSource, VcError>>;
    fn device_activity(&self, vm: &VmId) -> BoxFuture<'static, Result<DeviceActivity, VcError>>;
    fn save_progress(&self, vm: &VmId) -> BoxFuture<'static, Result<Option<f64>, VcError>>;
    fn as_any(&self) -> &dyn Any;

    // Added by the milestone that first needs them:
    // fn snapshots(&self) -> Option<&dyn SnapshotOps>;       // None = provider has no snapshots
    // fn storage(&self)   -> Option<&dyn StorageOps>;
    // fn networks(&self)  -> Option<&dyn NetworkOps>;
    // fn migration(&self) -> Option<&dyn MigrationOps>;
    // …stats, clone
}
```

- **The update stream** starts with an `Added` for each VM and a `Synced`, so the UI knows when the list is complete. After `ConnectionLost`, `reconnect()` keeps the same connection object and sends only what changed in between, then another `Synced`. View-models survive a reconnect.
- **Futures are boxed** (`BoxFuture`) so connections can live behind `Arc<dyn Connection>`. Plain `async fn` in traits isn't usable through `dyn` yet.
- **One update stream, one reader.** `async_channel` hands each message to only one receiver, so the app's event consumer is the single reader of `updates()` and fans changes out to the view-models.
- **Reaching provider-only methods.** `Connection` has an `as_any(&self) -> &dyn Any` method, so a provider's own `ProviderUi` can downcast to its concrete type (for example `LibvirtConnection`) for calls that aren't in the generic traits.
- **Optional areas are separate traits** returned as `Option`. A provider without storage pools returns `None` and the Storage page simply doesn't appear for that connection.
- **Shared types:** `VmId` (opaque and provider-scoped: a UUID for libvirt, the VMID for Proxmox, which is unique in a cluster; the node isn't part of the ID, because it changes when a VM migrates), `VmSummary` (name, display name, state, OS, icon, IPs), `PowerAction`, `SnapshotInfo`, `StatsSample`, `ModelUpdate`, `JobSpec`, `ConsoleSource`, `Capabilities`.
- **`VmSummary::run`** is different each time that a VM starts. Updates are merged, so a VM that is turned off and on again quickly may never look off. The console sees the new `run`, and connects again.
- **Provider-specific config is opaque to the core.** `VmSummary` carries a `ProviderData` (`Arc<dyn Any + Send + Sync>`). Only the provider's own crate and its own settings editor downcast it (for libvirt, to `DomainDef` from `vc-xml`). This is what lets a new provider be added without touching the core's types.
- **Threading is the provider's business**, as long as it follows the contract: no blocking on the caller, results as futures, changes as `ModelUpdate`s. libvirt uses worker threads and its event thread (section 4). A REST provider like Proxmox would use a blocking HTTP client (for example `ureq`) on worker threads, keeping the no-Tokio rule.
- **Providers without live events poll.** Proxmox has no event stream, so its connection polls the cluster resource list every few seconds and emits the same `ModelUpdate`s. The UI can't tell the difference, apart from the `live_events` capability, which the connection row can show as "updates every 5 s".
- **`power()` finishes when the provider knows the result.** Proxmox answers a power request with a task ID straight away, and "already running" only shows up when that task ends. So its provider waits for the task on a worker before resolving the future.
- **The auth broker handles more than passwords.** Proxmox servers use a self-signed certificate by default, so the broker also needs a "trust this certificate?" request.
- **App metadata** (icon, folder, favourite, notes) goes through `Connection::set_app_metadata`. libvirt stores it in the domain's `<metadata>` (5.3). A provider with nowhere to store it falls back to a local file under `$XDG_DATA_HOME/virtual-commando/metadata/`, keyed by connection and `VmId`.

### 3.4 Capabilities

Each connection reports a `Capabilities` struct when it connects. The UI reads it instead of checking which provider it is.

| Group | Examples |
|---|---|
| Power | which `PowerAction`s exist, pause/resume, save-to-disk (suspend) |
| Snapshots | supported at all, with memory state, disk-only, branching tree, revert while running |
| Changes | CPU / memory / disk / NIC hot-plug, "pending until restart" support |
| Clones | full, linked |
| Objects | virtual networks, storage pools, nwfilters, secrets, host node devices |
| Console | protocols offered (SPICE, D-Bus, VNC), serial console |
| Other | migration, backup, guest agent info, live events, raw config editor (XML) |

**UI rule:** a whole area the provider doesn't have (for example the Virtual Networks page) is **hidden**. A single action it doesn't support is **greyed out with a tooltip that names the provider**, for example "Linked clones aren't supported by Proxmox VE". Never a silent failure.

### 3.5 Consoles across providers

The provider tells `vc-console` how to reach the screen. The console widgets don't change.

```rust
pub enum ConsoleSource {
    // libvirt: each call to `open` runs virDomainOpenGraphicsFD on a worker and returns a new FD
    Fd { open: Arc<dyn Fn() -> BoxFuture<'static, Result<OwnedFd, VcError>> + Send + Sync>, kind: ConsoleKind },
    Spice { host: String, port: Option<u16>, tls_port: Option<u16>,
            password: Option<Secret>, proxy: Option<String>, ca: Option<Vec<u8>>,
            cert_subject: Option<String> },                        // Proxmox spiceproxy ticket
    Vnc { host: String, port: u16, password: Option<Secret> },    // future: needs a GTK4 VNC backend
}
```

**What the M0 spikes changed here (2026-12-21):**

- **`Fd` holds a function that opens FDs, not one FD.** SPICE uses a separate connection for each channel. A plain console opened four (main, display, cursor, inputs), and spice-client-glib asks for each one through its `open-fd` signal. Audio and USB channels add more. libmks (Beta) needs only one.
- **`Spice` gained `cert_subject`, and `port` became optional.** Proxmox sends only a TLS port. Its `host` is a ticket and not a real hostname, so the certificate has to be checked against the `host-subject` it returns. Without that, the TLS connection fails.

`SpiceConsole` already covers both the libvirt FD case and Proxmox's SPICE-with-proxy case. VNC would need a third `ConsoleView` subclass, because gtk-vnc's widget is GTK3, the same problem we have with spice-gtk's widget. Serial consoles get a matching `SerialSource` (libvirt stream, or a WebSocket for Proxmox's terminal proxy).

### 3.6 Settings editors are per provider, and say so

The hardware settings editor can't be generic: libvirt XML and Proxmox's config don't line up field for field, and doc 02's goal is full coverage of libvirt's XML. So each provider brings its own editor.

- The app has a `ProviderUi` trait with one implementation per provider, in `vc-app/src/providers/<id>/`: `settings_editor(vm) -> gtk::Widget`, `new_vm_wizard()`, `import_wizard()`, `config_view(vm)` (XML tab for libvirt), and `networks_page()` and `storage_page()`.
- If a provider's UI grows large, it moves into its own crate (`vc-ui-libvirt`, `vc-ui-pve`).
- **Users must always see which provider a settings screen belongs to** (requested 2026-12-21):
  - The settings editor header shows a provider badge, such as "libvirt · QEMU/KVM" or "Proxmox VE", and the window title includes it ("win11 settings · Proxmox VE").
  - Each connection row in the sidebar shows its provider's icon, and the VM Details page has a "Managed by" row.
  - Provider-only pages (Virtual Networks, Storage) show the provider badge in their header too.
  - The mockups in doc 03 show only libvirt today, so they need this badge added when the UX doc is next updated.

### 3.7 What adding a provider costs

| Piece | Size |
|---|---|
| Provider crate: connect, list, power, polling or events, snapshots, stats, `ConsoleSource` | Medium |
| Its settings editor and New VM wizard | Large (depends on how much of that platform's config we cover) |
| Changes to `vc-core`, `vc-console` and the generic UI | None to small, if the traits above hold |

Good candidates later: **Proxmox VE** and **XCP-ng / XenServer**. Both are common and offer SPICE or VNC consoles, so most of the console work carries over. The provider boundary is a P1 design rule, but only the libvirt provider is planned.

---

## 4. The libvirt provider

This section is the first implementation of the section 3 contract. `LibvirtConnection` implements `Connection`, and adds libvirt-only async methods (XML, apply changes, networks, pools) used by the libvirt `ProviderUi`.

### 4.1 What we know about the bindings (checked 2026-12-21)

| Fact | Effect on the design |
|---|---|
| `virt` 0.5.0 (official, LGPL-2.1) marks `Connect`, `Domain`, `Network`, etc. as `Send + Sync`. libvirt connections are thread-safe. | We can share one `Connect` across worker threads with `Arc`. |
| `virt` 0.5.0 has **no safe wrapper** for domain/network/pool/node-device event registration or the connection close callback. The raw functions are in `virt-sys` 0.3.2 (`virConnectDomainEventRegisterAny`, `virConnectNetworkEventRegisterAny`, `virConnectStoragePoolEventRegisterAny`, `virConnectRegisterCloseCallback`). | We write a small, safe `events` module in `vc-libvirt` over `virt-sys`, and offer it upstream to libvirt-rust once it's stable. This is the main piece of `unsafe` code in the project. |
| `virt` does have `event_register_default_impl()` / `event_run_default_impl()`, `set_keep_alive`, `open_graphics_fd`, `open_console`, `set_metadata`, `attach/update_device_flags`. | Covers keepalive, consoles and metadata. The default event loop can't be used in a GTK app (see "Learned in M4"). |
| `Connect::open_auth` takes a plain `fn` pointer for credentials, not a closure. | We call `virConnectOpenAuth` ourselves, so password prompts (SSH, TLS) reach the UI through that connection's `AuthBroker` (4.5). |

**Checked in M0 (2026-12-21).** Safe wrappers over `virt-sys` work with one event thread. On `test:///default`, define, start, suspend, resume, destroy and undefine arrived in that order, and so did network and pool events. A burst of 2,008 events caused by four threads sharing one connection lost nothing. On `qemu:///system`, killing the daemon fired the close callback. Rules for M2:

- **Free callback data exactly once.** libvirt frees it through the `freecb` we pass, once the event is deregistered. The exception is the close callback on `test:///`: registration returns success, but the callback is never stored or freed, so that memory leaks. Don't free it by hand, because on `qemu:///` that would be a double free.
- **Keepalive isn't supported on `test:///`.** `set_keep_alive` returns `NoSupport`, which should be ignored.
- **Wrap every callback in `catch_unwind`**, so a panic never crosses into C.
- **Replace libvirt's default error handler** (`virSetErrorFunc`), or it prints every error to stderr as well as returning it.
- **Don't use `Domain::attach_device` or `Domain::set_memory` from `virt` 0.5.0.** Both ignore the error and always return `Ok`. Use `attach_device_flags` and `set_memory_flags`, which report failures.

**Learned in M2 (2026-12-21):**

- **`Domain::state` from `virt` 0.5.0 also hides errors.** The state then comes back as -1, which `vc-libvirt` turns into an error again.
- **`Connect::open_auth` from `virt` 0.5.0 isn't usable.** It crashes when libvirt asks a question without a challenge text, and it can't cancel. `vc-libvirt::open` calls `virConnectOpenAuth` itself, and that also lets it pass its own data to the callback, so no global channel is needed.
- **Tell connection errors apart by the system error number**, not by the message, because messages can be translated.
- **libvirt has no event for discarding a saved state,** so the provider reads the VM again after that action. Another program can discard one too. So while the list has a VM with a saved state, the sync thread asks once a second which VMs have one (`virConnectListAllDomains` with the flag `MANAGEDSAVE`, one call for all VMs), and reads those again that lost theirs. Without any saved state, it asks nothing. Saving needs no poll, because it stops the VM and that has an event.
- **The close callback isn't registered on `test:///`**, which avoids the leak described above.

**Learned in M5 (2026-12-22):**

- **`virDomainRename` refuses a VM with a saved state,** so a new name waits until the VM is restored and shut down.
- **A restored VM runs with the definition inside its saved state,** so its title, description and `<metadata>` can be older than the stored ones. The app shows those of the stored definition while a VM runs too, and never counts them as pending changes, because QEMU doesn't use them. Other tools can show the old title until the VM shuts down. A title that another program only gives to the running VM (`virsh desc --live`) isn't shown.
- **There are no events for autostart and IP addresses.** After changing autostart, the provider reads the VM again. IP addresses are read every few seconds while they are on the screen.
- **`virDomainUndefineFlags` has to be told whether to keep or delete the NVRAM and TPM state,** and it can't delete disks at all. Those go through their storage pool, or through a temporary pool for files outside of one. libvirt refuses a temporary pool for the folder of a stopped one, so that one is started for the moment instead.

- **libvirt can't rename files, but it accepts new paths.** `rename.rs` moves the files with a small shell script (through `pkexec` if the folder needs it; the installed copy has a polkit action, so that the password dialog says what it is for), fixes the backing files with `qemu-img rebase -u`, and then defines the VM and its snapshots again. The script waits for the result and moves everything back if the app fails or is gone. Reverting to internal and external snapshots still works afterwards. Settings with unapplied changes take over the new names (`DomainEdit::follow_rename`), because `apply` would otherwise see them as changes by another program. For that, `rename.rs` remembers which files it moved while the app runs.
- **Two VMs can have the same NVRAM file or TPM data,** for example after `virsh dumpxml` and `virsh define`. libvirt doesn't check that, not even when it deletes them with the VM. So the app compares them with every path in `<os>` and the TPM of the other VMs. Without a path, a TPM has its data in a folder with the UUID of its VM.
- **libvirt deletes the whole folder of a TPM** if the VM has one of its own choice (`<source type='dir'>`), also with files that are not of the TPM. With `type='file'`, only that file goes. So the delete dialog says that the whole folder goes, and only ticks it if the app sees nothing but the files of `swtpm` in it. It can't look into the folder on a remote host, and usually not with `qemu:///system`, because `swtpm` makes the folder private. Then it is not ticked either.
- **libvirt doesn't know every overlay.** A file can be the base of another one that no VM and no pool lists. Before the app deletes or renames a file, it also looks at the images next to it. It also follows each chain of backing files to its end, because the image in the middle can be in a folder that no VM and no pool lists. A backing file that is missing or can't be read counts as a doubt, like a pool that can't be read. libvirt only knows the files that were in a pool at its last refresh, so the app refreshes all active pools first. It also reads the stopped pools of the type `dir`, and starts each one for that moment. Stopped pools of the types `fs` and `netfs` are not started, because that mounts something, so they count as ones that can't be read. If a pool can't be read, for example while a volume is being created in it, the app doesn't rename the files, and the delete dialog doesn't tick them and says why. libvirt stops a pool whose refresh fails for another reason, and would then forget its files. So a pool whose folder is missing, such as that of an unplugged drive, is not refreshed, and counts as one that can't be read. libvirt also leaves out files that it may not open, without an error, such as those of root with `qemu:///session`. On this computer, the app compares the list with the folder. A file that is missing in the list is a doubt too, unless it is empty or no regular file. This goes by what libvirt can read and not by what the app can, because the user often can't look into `/var/lib/libvirt/images`, while the libvirt of `qemu:///system` reads everything there as root. On another host, the app can't notice such files.
- **libvirt doesn't resolve symbolic links in paths,** and the app can only do it on this computer. For a file of another host (or in a folder that the user can't look into), the app compares what libvirt says about the volumes: two paths with the same size and the same time of the last change (`ctime`, in nanoseconds) are taken for the same file. If the times differ, they are different files. If a time is missing, or a running VM may have changed the file in between, the same file name is enough for a doubt. The delete dialog doesn't tick such a file but says that it could not be checked, and renaming leaves it alone. A link with another file name to a file that a running VM writes to, or to a file whose state libvirt doesn't tell, is not noticed.

**Learned in M10 (2027-01-01):**

- **QEMU only takes plain names for snapshots of a running VM.** libvirt makes the ID of a QEMU job out of the name, which has to consist of letters, digits, `-`, `.` and `_`. With a space in it, taking, reverting to or deleting a snapshot fails with "Invalid job ID", but only while the VM runs.
- **Internal snapshots need every writable disk to be qcow2,** and for a running VM also the NVRAM. Ubuntu's firmware only has raw templates for it, and libvirt refuses to convert them.
- **Internal and external snapshots destroy each other.** After going back to an internal one, the VM writes to the image that the overlays of external ones are based on. Deleting an external one whose child is internal loses that child, and libvirt 12 sometimes crashes when such a mix is taken apart. So the app only takes the kind that a VM already has, and refuses what would do damage if another program mixed them.
- **Deleting external snapshots has limits.** libvirt merges the files of one into those of its only child, if the VM uses that, and can't delete a whole branch. So the app deletes a branch one by one, from its end.
- **External snapshots need disks with different names.** libvirt names a new file after the disk image without its extension. For `a.img` and `a.qcow2` in one folder, it can't go back to a snapshot, even if it was taken with other names.
- **External snapshots leave out the UEFI settings,** such as the boot order that the guest stored. Going back keeps the ones from now.
- **Only taking an external snapshot has progress in libvirt** (`virDomainGetJobInfo`). While it takes an internal one, every call about the VM waits, so the app looks at how much the disk images grow, compared to the memory that QEMU uses. Going back starts a new QEMU process, and the app looks at how much memory that has already. This only works on the same computer, and on others the bar has no numbers.
- **libvirt refuses to take a snapshot of a suspended VM,** and going back to one keeps the old saved state. The app removes that, because its memory doesn't fit to the disks any more.
- **Going back to a snapshot also brings back the old title, description and metadata of the VM.** The app puts the current ones back, so that its name, folder and notes stay.

**Learned in M4 (2026-12-22):**

- **Don't use libvirt's default event loop (`virEventRunDefaultImpl`) in a GTK app.** It runs GLib's default main context, which is GTK's. GTK's thread then runs libvirt's callbacks, and sometimes the event thread runs the app's, which crashes it. `vc-libvirt` has its own small event loop instead, and libvirt's thread must never touch GLib's default context.

### 4.2 Threads

| Thread | Count | Job |
|---|---|---|
| **GTK main thread** | 1 | UI only. Never calls libvirt or runs a subprocess and waits on it. |
| **libvirt event thread** | 1 for the whole app | Registers our own event loop (`vc-libvirt::event_loop`, on `poll`) with `virEventRegisterImpl()` before the first connection opens, then runs it. This drives keepalive pings and delivers every event callback for every connection. |
| **Connection workers** | 4 per connection | Calls without progress: start, save, shut down, get XML, define, attach device, list objects. Long ones can't use up all threads, see below. |
| **Job threads** | One per long operation | Clone, export, import, `virt-v2v`, migration, backup, block-job waits, volume upload/download. Each reports progress through its own channel and can be cancelled. |
| **Stats sampler** | 1 per connection | Wakes every N seconds (Preferences › Monitoring), calls `virConnectGetAllDomainStats` for running VMs, sends one batch. Sleeps when nothing on screen shows stats. |

**Long calls leave workers for the others.** `virDomainManagedSave` and `virDomainCreate` only return when they are done, which can take minutes. So each call has a `Class` (`workers.rs`), and each class has a limit for itself and the slower ones together: 1 for saving, 2 with starting and restoring, 3 with all normal calls. The fourth worker is only for Force Off and for reading the VMs for the list. A call over its limit waits in the queue. Force Off cancels a start or save of the same VM that still waits there.

**More workers would not help.** libvirt handles at most 5 calls of one connection at once (`max_client_requests` in its configuration). With 5 slow starts, a sixth call had to wait for one of them (checked with libvirt 12.0).

**One change of a VM at a time.** A change reads the definition and then stores all of it. So changes and jobs hold their VM (`WorkerPool::change` and `hold`), and other VMs can be changed meanwhile, also while a rename waits for a password. A change that has to wait uses no worker. Jobs run one after the other, because renaming and deleting look for files that several VMs use.

**Event callbacks must be tiny.** A libvirt callback runs on the event thread, and if it blocks, keepalive stops and libvirt drops the connection. So callbacks never call libvirt. They turn the raw event into a Rust `Event` enum and `try_send` it. Any re-fetching happens on a worker.

**No Tokio.** libvirt calls are blocking C calls, so an async runtime would only wrap them in `spawn_blocking` anyway. Plain threads plus runtime-agnostic channels (`async-channel` and a oneshot) keep `vc-core` and `vc-libvirt` free of both Tokio and GLib, and the futures it returns can be awaited on GLib's main loop in the app and with `futures::executor::block_on` in tests.

### 4.3 Calling libvirt from the UI

Generic calls go through the `Connection` trait (3.3). Libvirt-only calls are inherent methods on `LibvirtConnection`, which the libvirt `ProviderUi` reaches by downcasting through `Connection::as_any()` (3.3):

```rust
// Illustrative only: the shape of the API, not code to write yet.
impl LibvirtConnection {
    pub async fn edit(&self, id: &VmId) -> Result<DomainEdit, VcError>;
    pub async fn apply_changes(&self, id: &VmId, edit: DomainEdit) -> Result<ApplyReport, VcError>;
    pub async fn define_network(&self, def: NetworkDef) -> Result<(), VcError>;
    // …pools, volumes, nwfilters, secrets, node devices
}
```

In the app, a GIO action such as `vm.start` does:

```rust
glib::spawn_future_local(async move {
    vm.set_busy(true);
    if let Err(e) = conn.power(&vm.id(), PowerAction::Start).await { window.show_error(e) }
    vm.set_busy(false);
    // No vm.set_state(Running) here: the lifecycle event does that.
});
```

**libvirt domains are identified by UUID** (inside `VmId`), never by name, because names change (rename is a P1 feature).

### 4.4 Events and keeping state in sync

| Source | libvirt events we subscribe to |
|---|---|
| Domains | lifecycle, reboot, RTC change, watchdog, I/O error, graphics, block job, disk change, tray change, PM wake/suspend, balloon change, device added / removed / removal failed, tunable, agent lifecycle, job completed, metadata change, memory failure |
| Networks | lifecycle, metadata change |
| Storage pools | lifecycle, refresh |
| Node devices | lifecycle, update |
| Secrets | lifecycle, value changed |
| Connection | close callback (connection lost), keepalive (`set_keep_alive(5, 3)`) |

**Pattern: event, then re-fetch.** For most events we don't trust the payload to be the full picture. The event says "domain X changed", and a worker re-reads X's state, live XML and inactive XML, then emits one generic `ModelUpdate::Changed(summary)`, with the parsed `DomainDef` as its `ProviderData`. One code path handles every kind of change, and events from other tools (`virsh`, virt-manager, Cockpit) show up the same way. Updates for the same object are coalesced over ~50 ms so a burst of device events causes one refresh. Cheap, self-contained events (balloon size, tray change, agent connected) can update the model directly.

**Startup and reconnect:** subscribe, then list all VMs and read each one. Subscribing first means a change made while listing isn't missed. On reconnect we do the same full resync, because events were missed while disconnected, and send only the differences.

**One thread per connection owns the list.** It collects events, has the workers read the VMs in parallel, and sends the updates in order. Networks, pools, node devices and secrets have no model, so their events send `ModelUpdate::ObjectsChanged(kind)`, which tells a page to read them again. `VcConnection` turns it into the signals `networks-changed` and `storage-changed`.

**Pending changes come for free.** libvirt already stores "changes after shutdown" as the inactive definition. If `GetXMLDesc(INACTIVE)` differs from the live XML on anything except runtime-only parts (`pending_changes` in `vc-xml` has the list) and what only describes the VM (title, description and `<metadata>`), the VM has pending changes, and the diff is exactly what the "Pending changes" sheet (mockup 06d) shows.

**Changes made outside.** The same comparison also finds what another program changed only in the running VM, which doesn't wait for anything. libvirt doesn't tell the two apart, so the sync thread compares with the state from before (`outside.rs`): if the stored definition changed, the difference waits. If only the running VM did, it goes to `DomainState::outside`. That survives suspending to disk, but not a new start. To know this after the app was closed too, it keeps the last definitions of each VM, and what waited, in `~/.local/state/virtual-commando/vms` (`past.rs`). They have no passwords, only the user can read them, and they go away with the VM. If the VM started again meanwhile, comparing with them is still right, because nothing waits after a start. Only when the app sees a running VM for the very first time, it can't know, so just cables and the discs in drives count as outside. `DomainEdit` shows these changes and leaves them out when it stores the rest. Changes such as `virsh domif-setlink` have no event, so the settings read the VM again when they open and when their window gets the focus.

**Changes to the stored definition by others.** The sync thread also keeps, for each VM, the stored definition without what another program changed there and the user has not seen yet (`DomainState::known`, in the same files). What differs from the stored one is marked. The app's own changes run on a worker, which reads the stored definition right before and after them and sends both to the sync thread, and that merges the difference into the known one. Until then `known` is `None`, so that no change of the app is marked for a moment. When the user has looked at a page, the settings report its changes with `LibvirtConnection::saw_outside`. The first time that the app sees a VM, and when it starts, everything is known.

### 4.5 Connections, auth and reconnect

- **Local:** `qemu:///system` and `qemu:///session` open at startup on a worker. If access is denied, the error is mapped to the "not in the libvirt group" message from doc 02 with its fix-it link. Polkit prompts appear through the desktop's own agent.
- **Remote (`qemu+ssh://`, P2):** libvirt runs the `ssh` binary, which uses the user's agent and `~/.ssh/config`. When credentials are needed, the auth callback sends a request through the connection's `AuthBroker` to the UI, which shows an `AdwAlertDialog` with a password field. The connecting thread waits until the user answers or cancels. Connect never runs on the main thread, so a hung SSH handshake only spins the connection row.
- **Connection lost:** the close callback marks the connection Disconnected. Open tabs show the "Reconnect" banner and consoles keep their last frame (doc 03 §5). If auto-reconnect is on, retries back off from 1 s to 30 s, then a full resync runs.

### 4.6 Host tools and long jobs

`qemu-img`, `virt-v2v`, `swtpm_setup` and tar/zstd run as child processes from job threads, with progress parsed from their output. They only make sense for **local** connections. For remote hosts, jobs use libvirt APIs instead (volume create/clone/upload/download through libvirt streams), which is why import/export over remote is P3 in doc 02.

Every job has an ID, a title, a progress value, a cancel token and a final result. The Jobs card in the sidebar is just a view of the list of jobs.

---

## 5. State and model layer

Two layers, with a strict one-way flow.

### 5.1 Core state (in the provider crates, plain Rust)

Each provider connection keeps its own cache and sends generic `VmSummary` updates. For libvirt the cache holds `DomainState { uuid, name, title, run_state, reason, persistent, autostart, has_managed_save, live: DomainDef, inactive: DomainDef, pending, outside, agent_connected, … }`, and the same for networks, pools, volumes, snapshots. It emits `ModelUpdate::{Added, Changed, Removed, Rebooted}` messages. `Rebooted` is for a VM that restarted without turning off, which its state doesn't show. Snapshot trees are read on demand (when the Snapshots tab opens) and refreshed on snapshot-related events.

### 5.2 View-models (in the app, GObjects)

| GObject | Properties widgets bind to | Lives in |
|---|---|---|
| `VcConnection` | uri, label, provider-id, provider-name, capabilities, state (connected/connecting/lost), error | `gio::ListStore` (root of the sidebar tree) |
| `VcVm` | id (`VmId`), provider-id, name, display-name (title), state, icon, os, busy, has-pending-changes, pending-rename, agent-connected, cpu-percent, mem-used, ip-addresses | one `gio::ListStore` per connection |
| `VcNetwork`, `VcPool`, `VcVolume` | as needed by pages 08 and 09 (libvirt `ProviderUi`) | per-connection stores, only for providers that have them |
| Snapshots (`Snapshot`, no object of their own) | name, title, description, parent, created, is-current, has-memory | a list in `VcVm`, read when a page needs it |
| `VcJob` | title, progress, steps, status text, can-cancel | app-wide `JobStore`, which a job leaves when it ends |

- The sidebar is a `gtk::TreeListModel` over `LibraryTree`, which builds the rows from these stores, already sorted and searched. Folders exist only as text on their VMs, and a search has to keep the parents of what it finds, so GTK's `FilterListModel` and `SortListModel` don't fit. Rows keep their objects, so nothing flickers or loses its selection. Names that only differ in upper and lower case are different folders, and `folder_key` gives the sidebar, the connection's page and "Move to Folder" the same order.
- Each window has a `VcMainView`. The one of the main window knows those of detached tabs (`detached.rs`), and `AdwTabView` hands a tab over without destroying its widgets. Wayland desktops other than GNOME only report that nothing took a dropped tab, so the app itself then opens the window.
- Widgets follow the `changed` signal of the view-model, so one `VcVm` update refreshes its sidebar row, home tile, tab title and details page together.
- **Only the event consumer writes to view-models**, on the main thread. Actions never set state directly. The one exception is `busy`, a UI-only flag for spinners. Its `Work` says whether the VM can still be forced off or reset meanwhile.
- Stats history (for graphs) is a ring buffer per VM in the view-model, filled by the stats sampler's batches.

### 5.3 Where app data is stored

| Data | Where | Why |
|---|---|---|
| Per-VM: icon, folder, favourite, notes, pending rename (and whether it includes all files), console backend override | libvirt: the domain's `<metadata>` under our namespace `https://github.com/Mr-Tinkerer/virtual-commando/xmlns/1` (one `<vc:app>` element), written with `virDomainSetMetadata` | Follows the VM between machines, survives reinstalling the app, and other instances see changes through metadata-change events. Other providers store it where they can, or locally (3.3). |
| App preferences | GSettings schema `io.github.Mr_Tinkerer.VirtualCommando` | GSettings is part of GLib, not the GNOME desktop, so it works on KDE, Xfce, tiling WMs and so on. It stores values through dconf, so our packages depend on the dconf backend (Fedora `dconf`, Debian/Ubuntu `dconf-gsettings-backend`, Arch `dconf`). Without dconf, GLib falls back to a key file (`~/.config/glib-2.0/settings/keyfile`), which still keeps settings (checked in M1 with GLib 2.88). If GLib ends up on its in-memory store, settings are lost on exit, so the app checks for that at startup and warns. |
| Saved connections | GSettings | Same. |
| OS logos that the user downloaded (doc 03 §2.1) | `$XDG_DATA_HOME/virtual-commando/os-logos/` | Not a cache: they are only fetched when the user clicks, so they must not disappear by themselves. A VM's metadata names the OS and never contains the logo, so an exported VM doesn't pass it on. |
| Caches (virtio-win ISO, thumbnails, OS images) | `$XDG_CACHE_HOME/virtual-commando/` | Can be deleted safely. |
| VM templates (P3) | `$XDG_DATA_HOME/virtual-commando/templates/` | User data. |

---

## 6. The XML model

This model belongs to the libvirt provider; other providers bring their own config models. Doc 02 sets the rule: forms and XML stay in sync, and settings the forms don't know are **kept as they are, never thrown away**. Plain `serde` structs drop anything they don't model, so they can't meet that rule on their own.

**Approach: a mutable XML tree as the source of truth, with typed accessors on top.**

- Parse the XML into **a small mutable tree of our own, built on `quick-xml` events** (decided in M0, see below). The tree keeps unknown elements, attributes, comments and order.
- Typed wrappers such as `DomainDef::vcpus()`, `Disk::set_cache(CacheMode::None)`, `Interface::source()` read and write specific nodes. Enums for libvirt's fixed values, with an `Other(String)` fallback so unknown values survive too.
- The XML tab and the forms edit the same tree, so they can't drift. Switching tabs just re-serialises.
- New-VM builders (doc 02 §4) produce trees from libosinfo recommendations plus wizard choices.
- A **coverage tool** (`cargo run -p virtual-commando-xml --example coverage`) reads libvirt's RelaxNG schemas and lists which elements have typed accessors, as doc 02 asks. Its test also catches accessors for paths that libvirt doesn't know.

**Why our own tree (M0 spike, 2026-12-21).** We ran 3,095 XML files from the libvirt and virt-manager test suites through each option:

| Option | Files unchanged after parse and write |
|---|---|
| `xot` 0.31 | 0. Rewrites `'` quotes as `"`, which libvirt never uses in its output. |
| `xmltree` 0.12 | 0. Also drops whitespace between elements. |
| Own tree on `quick-xml` 0.43 | **2,993.** The other 102 aren't well-formed XML (diff fragments and deliberately broken files) and are rejected. |

Each node keeps its original text, and editing an element rewrites only that part of its own tag. In a sample of the files, all 8,543 single-attribute edits changed only the value being edited. The prototype was about 40 lines, so this is a small piece of code to own.

**Applying edits (built in M3).** The hardware editor works on a copy of the definition, a `DomainEdit`. On Apply, `vc-libvirt`:

1. Reads the stored definition again. If another program changed it in the meantime, the edits are merged into the new one. If both changed the same thing, Apply fails and says what it was.
2. Stores the new inactive definition with libvirt's schema check. If libvirt refuses it, nothing has changed.
3. If the VM is running, makes each change there too where that is possible: hot-plug (`attach`/`detach`/`update_device`), live tunables (`set_vcpus`, `set_memory`) or metadata. What is not possible, or fails, stays a pending change.

The result is an `ApplyReport` the UI turns into the amber banner from doc 03. Storing first replaces the earlier plan of one call with `LIVE|CONFIG` per change: libvirt checks all the changes together, and a failed hot-plug never loses an edit.

If only the title, the description or `<metadata>` changed, step 2 uses `virDomainSetMetadata`, so that moving a VM to a folder doesn't rewrite its definition.

**Learned in M3 (2026-12-22):**

- **Read the definition with `VIR_DOMAIN_XML_SECURE` before storing it again.** Without that flag, display passwords are missing, and storing the definition would delete them.
- **libvirt picks PCI addresses separately** for the stored definition and the running VM, so addresses never count as pending changes. PCI controllers don't either, because libvirt adds them as needed. Undoing a value that decides what kind of address a device has, such as the model of a serial port or sound card, therefore also removes the address, and libvirt picks a new one.
- **Not every device has something that identifies it.** An input device of the type `evdev`, a memory module or a `guestfwd` channel has no fixed address or name. `match_devices` compares those without the values that only a running VM has, such as the alias. Others can be there twice: two equal USB devices of the host differ only in their bus and device number. That can't be part of the key, because libvirt adds it to a running device that is saved with its IDs only. So `match_devices` first looks for a device with the same key and the same address. A `passthrough` input device is identified by its path, like an `evdev` one, so another path is another device.
- **libvirt adds an `<idmap>` to a running virtiofs folder that has none**, unless it runs as root. `pending_changes` recognises its form: ID 0 is the user, and the IDs from 1 are the subordinate ones. It only counts if the saved settings have an `<idmap>` too. If a user wrote that form by hand and then removes it, this is not shown as pending, because the XML does not tell the two apart.
- **Undoing a line takes back only that line.** A path with a key, such as `firmware/feature[secure-boot]@enabled`, puts back that one element. Elements that only have a number, such as `vcpupin[2]`, go back with everything in the direct child of the setting that they are in. If only one side has the setting, the direct child also goes back as a whole. If the setting then has attributes or text of its own, such as `cpu`, all of it goes back. Otherwise what is left may not be valid.
- **What libvirt fills in, a user can set too.** libvirt gives a running VM the names of network devices, the sockets of channels, the path of virtiofsd, the address of a display, and the VLAN and port profile of a virtual network. Undo must give back what the user set, and taking it away must show as pending. libvirt's own names (`vnet…`, `macvtap…`) and sockets (in `libvirt/qemu`) are known by their form. The address, VLAN and port profile are not, but the `VIR_DOMAIN_XML_MIGRATABLE` form only has those of the user (`forget_host_choices`). For virtiofsd, only a path that no package uses, such as one in `/opt` or `/usr/local`, counts as the user's, because no form of the XML tells more. `<backingStore>` never counts.
- **A running VM's `<cpu>` lists every feature.** To see whether the setting changed, compare with the `VIR_DOMAIN_XML_MIGRATABLE` form, which still has the original.
- **Changing the firmware has to remove `<loader>` and `<nvram>`.** libvirt stores the image it picked, and would keep using it.
- **libvirt never replaces a file with UEFI settings that exists.** Without a path it takes its usual name, `NAME_VARS.fd`, which can be left from before and have no Secure Boot keys. So new firmware and Reset get a name with a random number (`new_nvram_file`). The usual name is only used if the app can see that it is free. Old files stay, because a guest may need them again.
- **Not every host has firmware with Secure Boot keys.** Arch has none, so `enrolled-keys` can't be on there. The domain capabilities list this in `<firmwareFeatures>` since libvirt 12.1 (`DomainCapabilities::has_firmware`). `<loader>`'s `secure` says nothing about keys. When libvirt finds no image, it only reports a general `VIR_ERR_OPERATION_FAILED`. For plain `firmware='efi'` it can pick an image with Secure Boot but without keys, and writes that into `<firmware>`.
- **libvirt doesn't add everything a disk needs.** Its default SCSI controller is an old model, and NVMe controllers need a serial number, so `DomainDef::add_disk` adds both.
- **`virDomainSetMetadata` adds the namespace prefix itself,** and refuses XML that already has one.

---

## 7. Console backends

### 7.1 The interface

`ConsoleView` is an **abstract GTK widget class** in `vc-console`. It's opened from a provider-neutral `ConsoleSource` (3.5), so the same widgets serve every provider. It is a `gtk::Widget` subclass that can't be created directly. Both backends subclass it, so the console tab, fullscreen window and detached window all hold a `ConsoleView` and don't care which one it is.

| Kind | Members |
|---|---|
| Methods | `open(source)`, `close()`, `send_keys(&[key])` (Ctrl+Alt+Del, Ctrl+Alt+Fn, custom) and `type_text(text)`, both with Linux key codes, `grab_input()`, `release_input()`, `lock_mouse(bool)`, `set_scaling(Fit / OneToOne)`, `set_resizes_guest(bool)`, `set_capture_settings(…)`, `handle_key(…)`, `screenshot() -> gdk::Texture` |
| Properties | `state` (closed, connecting, connected, disconnected with an error if it wasn't in order), `is_grabbed`, `guest_size`, `features` |
| Signals | `changed` (state, guest size or features), `grab-changed` |
| `features` flags | agent, clipboard, audio, usb-redirect, file-drag-drop, smartcard, resize-guest, multi-monitor |

A subclass implements `ConsoleViewImpl` (`open`, `close`, `key`, `has_caps_lock`, `grab_changed`, `layout_changed`, `screenshot`) and draws the guest's screen. The base class does the rest: the state, where the picture goes and which shortcuts capture and release the input.

- **The window hands all of its keys to `handle_key` first**, in the capture phase. While the input is captured or the pointer is over the console, it keeps them, so no shortcut of the app runs. Without capturing, it leaves out everything with Super. It takes the focus when the pointer comes, and gives it back when the pointer leaves. Only those in `set_reserved_shortcuts` still do, such as leaving fullscreen.
- **Modifiers alone, such as Ctrl+Alt, count when they are released**, and only if nothing else was pressed meanwhile. So Ctrl+Alt+Del never captures or releases.
- **Shortcuts with a letter work with every keyboard layout.** If the active layout has no key for the letter, such as the Russian one for "g", its place in the user's other layouts counts, and without any, the place on a US keyboard (`is_place_of` in `combo.rs`). If the active layout has the letter, only that key counts, so that the VM gets all others. GTK is less strict there.
- **No widget may be removed while GTK moves the pointer or the focus.** A handler for `enter`, `leave`, `has-focus` or `grab-changed` can run in the middle of that, and GTK crashes if a widget that it goes to or comes from has no parent any more. So the console page rebuilds its hint only after the event (`input_changed`).
- **`type_text` turns Caps Lock off in the guest and back on after the text.** What counts is the guest's own state (`has_caps_lock`), which SPICE reports from the lights of its keyboard. While a text is typed, a Caps Lock that the user presses, or that SPICE would copy from the desktop, only changes the state after the text (`caps_lock_after`).
- **When the window loses the focus, capturing pauses.** All keys are released in the guest, and capturing goes on when the window has the focus again. A menu does the same.
- **The last picture stays** after the connection ends, until there is a new one or `clear_picture` is called.

The app reads `features` to show or hide menu items. That is how "USB redirection needs SPICE · Switch this VM to SPICE" appears only for libmks (Beta) consoles, without the tab knowing which backend it has.

### 7.2 Opening a console

**Default for now: SPICE for every VM, local and remote.** New VMs get `<graphics type='spice'/>`. A user can opt a local VM into libmks (Beta) in Preferences › Console or VM Settings › Display, which adds `<graphics type='dbus' p2p='yes'/>` to the VM. Every UI label for that backend reads "libmks (Beta)".

| Backend | How it gets a connection to QEMU (libvirt provider) |
|---|---|
| **libmks (Beta) (local)** | The VM's graphics device is `<graphics type='dbus' p2p='yes'/>`. `vc-libvirt` calls `virDomainOpenGraphicsFD` and returns `ConsoleSource::Fd`; `vc-console` wraps it in a `gio::DBusConnection`, and hands it to libmks (Beta). This works for both `qemu:///system` and `qemu:///session`, without the app needing access to QEMU's own sockets. libvirt documents `p2p` as "peer-to-peer connections, established through virDomainOpenGraphics() APIs" (since 8.4). |
| **SPICE (local)** | Also `virDomainOpenGraphicsFD`, once per SPICE channel. Each FD goes to `spice-client-glib` through the channel's `open-fd` signal, and the password through the session (7.4). This is how virt-manager does local SPICE. |
| **SPICE (remote, P2)** | Read the SPICE port from the live XML, open an SSH tunnel to it (`ssh -W` over the same host the libvirt URI uses), and hand the tunnel's FD to spice-client-glib. Same approach as virt-manager. |

**libmks (Beta) checked in M0 (2026-12-21, commit `103803f`):** it connects through `virDomainOpenGraphicsFD` on `qemu:///system` and shows the VM. What M12 needs to know:

- Call `dex_init()` before `mks_init()`, or libmks aborts.
- **Only one D-Bus client at a time.** Opening a second connection closes the first, so a VM's tab, fullscreen and detached window must share one widget.
- **It needs a newer system than the rest of the app:** GTK 4.20 and libdex 1.2, including libdex's `gdbus_codegen_extension`, which Ubuntu 26.10's package leaves out. That makes it an **optional build feature**, off on Debian 13 (see 10.1).
- `gir` can generate the bindings: the introspection data builds with `-Dintrospection=enabled`.

**A VM can have both consoles at once.** With `spice` and `dbus` graphics on one VM, in either order, both windows showed the same screen at the same time. So turning on libmks (Beta) adds the D-Bus device next to SPICE and doesn't replace it. That first change needs a VM restart, and switching is instant from then on. VMs that never use libmks (Beta) stay SPICE-only. Two things to check in M12: both devices with OpenGL turned on, and clipboard sharing, because the two consoles use different guest channels for it.

### 7.3 Writing `SpiceConsole`

- Use the existing **`spice-client-glib` Rust bindings** (crate `spice-client-glib` 0.8.0, MIT, by Marc-André Lureau, who also maintains spice-gtk). This avoids writing our own bindings.
- Draw frames from the display channel: GL/dmabuf frames become `gdk::DmabufTexture`, software frames become `gdk::MemoryTexture`, both drawn in `snapshot()`. Forward keyboard and pointer events through `SpiceInputsChannel`.
- Also worth knowing: the **`qemu-display`** crate (0.3.0, MIT, updated 2026-12-21) is a pure-Rust client for QEMU's D-Bus display. It's a fallback if libmks (Beta)'s API proves unstable before 1.0, at the cost of writing our own widget.

**What the M0 spike showed (2026-12-21).** A bare GTK 4 window with a widget of about 70 lines showed a `qemu:///system` VM through `spice-client-glib` 0.8.0 and `virDomainOpenGraphicsFD`, and typed into its firmware menu.

- **Build it from scratch. rdw is not an option:** its author removed the rdw-based widget from `qemu-display` on 2026-12-17, calling it "experimental" and "no longer maintained". It was never published on crates.io.
- **The bindings cover** the display (including dmabuf frames), inputs, cursor, clipboard and guest resize.
- **The bindings don't cover** dragging files into the guest (`file_copy_async`) or the GStreamer video overlay. Neither is needed for P1.
- **Redraw once per frame, not once per event.** The guest sent 460 updates while we drew 19 frames. Copying a full 1280×800 frame took about 1.5 ms in a debug build, so 4K needs partial updates (`gdk::MemoryTextureBuilder`).
- **GTK gives us hardware keycodes, and SPICE wants PC scancodes.** We need a full keycode table; `keycodemapdb`, which QEMU and spice-gtk use, is the source.
- **Size:** as expected, so M6 stays one milestone.

**What M6 does with that:**

- **Only what changed is copied.** The buffers of old textures are used again, and each one knows what it misses (`frames.rs`). GTK also gets the changed area, so it only uploads that. The area is a few pixels larger than what changed, because a scaled picture mixes neighbouring pixels, and GTK would leave lines of the old picture around it.
- **SPICE asks for one FD per channel** with `open-fd`. The answer can come later, so nothing waits for libvirt on the main thread.
- **dmabuf frames are copied into normal memory** (`graphics_card.rs`), on a thread. GTK can only import them itself if it draws on the same graphics card as the VM. On a laptop with two cards it may not. So GBM opens the card that the VM draws on, imports the buffer and maps it, and the driver puts the pixels in order. `ConsoleSource::Fd` has the card's render node, which libvirt writes into the XML of the running VM. The guest may draw the next frame after ours is on the screen (`gl_draw_done`), and nothing is copied while nobody sees the console.
- **The layout of a frame comes from `spice_display_channel_get_gl_scanout2()`** (`scanout.rs`): the modifier, and the offset and stride of each plane. spice-gtk has it since 0.43, and the app has to start with 0.42 too, so `dlsym` looks it up at run time. The `v0_43` feature of `spice-client-glib` would link it. With 0.42 the modifier is `DRM_FORMAT_MOD_INVALID`, and the driver has to find it out.
- **If the copy fails, the frame becomes a `gdk::DmabufTexture`,** without a copy. When GTK cannot import that, it only logs a critical message and draws black. So the first frame of each layout is downloaded once, into memory with a known filler. If the filler is still there, the console ends with an error that says to turn off OpenGL. A driver that gives out a black picture without an error is not noticed.
- **The first frame is logged** with its format, modifier, size, strides, offsets and the version of spice-gtk, and every failure with its step (`open`, `device`, `import`, `map`) and the version of Mesa. The error numbers alone don't help: Mesa gives `EINVAL` for every failed import without a modifier, `ENOSYS` for every one with a modifier, and none for a failed mapping.
- **The picture is drawn with `append_texture`, never `append_scaled_texture`.** The latter draws in GTK's units and enlarges the result, which loses pixels on every screen with a scale. If the guest's pixels match the monitor's, the picture is also moved to a whole pixel, because widgets can start between two with a fractional scale. The guest is asked for the whole pixels that fit into the console (`whole_pixels` in `layout.rs`), never for one more, because then the whole picture would be made smaller and blurred.
- **Two kinds of pointer.** With a tablet device or the agent, the guest gets positions, the pointer moves freely and the desktop draws it in the guest's shape. Without, it gets motions, and only while the mouse is locked. GTK can't lock it, so `pointer_lock.rs` uses the pointer-constraints and relative-pointer protocols on Wayland, and moves the pointer back to the middle of the console's visible part on X11, also when it got out. A locked pointer with positions is confined to the visible part of the console: with a region on Wayland, and with four pointer barriers of XFixes on X11.
- **Super with a mouse button** moves windows on many desktops, and the protocol that gives the shortcuts to the VM is only about keys. KWin leaves the mouse alone while a window confines the pointer, so `pointer_lock.rs` does that while Super or Alt is held and all input is captured, even if the mouse was freed with Ctrl+G. Niri and Sway don't look at either (checked in their source, 2026-12-25), so it still moves the window there. On X11 nothing is done yet.
- **Unsafe code** is limited to the class struct of `ConsoleView`, the shape of the guest's pointer, whose size the bindings don't know for every type, and dmabufs: their FDs, the lookup of `spice_display_channel_get_gl_scanout2()` and the check whether GTK can read them. The `gbm` crate (MIT) wraps the calls to GBM.

### 7.4 The Console tab

`VcConsolePage` (`vc-app/src/console.rs`) holds a `ConsoleView` and decides when it connects.

- **It connects when the tab is first looked at** and stays connected while the tab is open, also when another tab is in front.
- **When the connection breaks while the VM runs,** the last picture stays below a Reconnect banner. If the connection to the host was gone too, it reconnects by itself as soon as the host is back.
- **When the VM stops,** `Status::has_picture` decides whether the last picture stays: not if the VM is off, but if it is suspended or crashed. A VM counts as crashed also if libvirt says that it is shut off with the reason "crashed". That is the usual state after QEMU died or the guest panicked. With `<on_crash>preserve</on_crash>`, libvirt keeps QEMU after a panic and has the state "crashed" instead. That is `VmState::Preserved`: it looks crashed too, but `is_active()` is true, so the VM can be forced off, cannot be started, and its screen stays connected. `VcVm` drops its copy of the picture by the same rule, so that a new tab does not bring it back.
- **A display with a password asks for it.** `virDomainOpenGraphicsFD` is called without `VIR_DOMAIN_OPEN_GRAPHICS_SKIPAUTH`, for every VM, because `qemu.conf` can set a password that the XML does not show. The first try has no password. If the display refuses that, the state is `ConsoleState::NeedsPassword`, and the form of `console/login.rs` covers the screen. With SASL it also asks for a user name (not tested with a real host yet).
- **The password is remembered in memory, by the `VcVm`,** until the app closes or the display refuses it. So a restart of the VM, a Reconnect and a new tab don't ask again. It never goes to the disk or into the log.
- **Fullscreen uses the same widget.** The window hides everything around it, so there is no second connection.
- **What the status bar and the USB menu show comes from the `ProviderUi`** (`status_devices`, `quick_action`, `usb_devices`, `set_usb`), because only the provider can read its own configuration. For libvirt they go through the same `apply_changes` as the hardware editor.
- **The progress of Suspend to Disk** comes from `Connection::save_progress`, which the console asks every 250 ms while the app saves the VM (`Work::Saving`). It reads `virDomainGetJobInfo`: 1 minus the remaining memory divided by all of it, like `virsh managedsave --verbose`. At the start and while QEMU finishes the file, libvirt has no numbers (checked with libvirt 12.0 and software emulation). While it restores a VM, it blocks such calls until that is done, so the app does not ask, and shows a spinner.
- **Activity icons** ask `Connection::device_activity` for byte counts every second while the console shows, and light up when a count changes.
- **Popovers get their keys.** While a menu or dialog is open, the window doesn't hand keys to the console.

**OpenGL and the host's graphics card:** libvirt takes the first render node that it finds. If that belongs to NVIDIA's own driver, QEMU may not start. So turning on OpenGL picks another card if there is one, and the Display page has a list of them (`HostGraphicsCard`).

**Not confirmed yet:** dmabuf frames stayed black on the only real graphics card that tried them (#40). The modifier is used since then, but nobody has tried that on a real card.

### 7.5 Serial and text consoles

The provider returns a `SerialSource` (3.5): for libvirt, `vc-libvirt` opens `virDomainOpenConsole` and exposes it as a byte stream. `vc-console` feeds that stream into a `vte4::Terminal`, so `vc-console` still never calls libvirt. The terminal isn't a `ConsoleView`, because it has no screen to scale or grab.

---

## 8. Testing

| Level | What | How |
|---|---|---|
| **XML model** | Parse → edit → write round-trips, unknown elements kept, diffs correct | Unit tests plus golden files: a folder of real domain XMLs (from virt-manager, GNOME Boxes, virsh, VMware imports). Every file must round-trip byte-for-byte when unedited. Property tests (`proptest`) for random edits. |
| **libvirt layer** | Connection service, events, apply logic, jobs | Integration tests against **`test:///default`** and custom `test:///path/to/host.xml` files. libvirt's test driver is in-process, needs no daemon, QEMU or root, and supports domains, networks, pools, snapshots and lifecycle events. Runs in CI. |
| **Event wrappers** | The `unsafe` code in `vc-libvirt::events` | Test-driver tests that start/stop/define domains and assert the right events arrive, run under Miri where possible and under AddressSanitizer in a nightly job (`build-aux/check-memory.sh`). |
| **Things test:/// can't do** | Hot-plug, consoles, migration, real snapshots with memory, `virt-v2v` | A manual/nightly suite on a machine with KVM and `qemu:///session`, using a tiny Alpine image. `crates/vc-libvirt/tests/qemu.rs` has the scripted part, which defines its own small VM and is ignored by default. |
| **Provider contract** | Every provider behaves the same through the traits | A shared conformance suite in `vc-core` (behind a `test-support` feature) that every provider crate runs: list, power, update stream, snapshots, capability honesty (anything reported as unsupported returns a clear error). libvirt runs it on `test:///`; a future Proxmox provider would run it against a mock HTTP server with recorded API responses. |
| **UI** | View-models and actions | View-model tests with a `FakeProvider` (in `vc-core`'s `test-support`) that lets tests switch capabilities on and off to check hiding and greying-out. Widget tests on the same provider (`vc-app/src/ui_tests.rs`) run in CI on a virtual X display (`xvfb-run`). |
| **Visual** | Screens match the mockups | Screenshot tests later, once screens settle. |
| **Lint and safety** | | `clippy -D warnings`, `cargo deny` (licenses and advisories, see §10), `cargo audit`. |

---

## 9. Cross-cutting

- **Errors:** one `VcError` type in `vc-core` with a provider-specific detail payload (for libvirt: error code, domain and message; for a REST provider: HTTP status and body), plus a short plain-language summary for the `AdwAlertDialog` (doc 03 §5). "Copy Details" copies the full chain, and the dialog shows the detail in a closed section. libvirt often reports every failed start with the same code, so `vc-libvirt::start_error` looks at the host itself: a missing address, port, network, image or USB device, no KVM. Only then it looks for well-known messages of QEMU, which are never translated.
- **Logging:** `tracing`, with logs to the journal when run as a desktop app and to stderr in a terminal. Every run also has a log file with numbered steps, which are followed through worker and job threads. The Logs page shows it, and reports are made from it ([07 · Logging](07-logging.md)).
- **Translations:** `gettext-rs`, set up from the first commit so strings never need retrofitting.
- **Provider in messages:** error dialogs and toasts from a non-default provider name it ("Proxmox VE refused the request").
- **Versions:** target libvirt 12.x (doc 02), with 11.3 as the minimum (10.1). Check `virConnectGetLibVersion` at connect time and hide features the host's libvirt can't do, rather than failing when they're used.
- **Single instance:** `adw::Application` with D-Bus activation, so opening a `.ova` from the file manager sends it to the running window.

---

## 10. Packaging and license

### 10.1 Native packages

| Distro | Package | Notes |
|---|---|---|
| Fedora / RHEL-family | RPM spec, COPR repository for testing | Fedora is a natural first target: newest libvirt, libmks (Beta) likely packaged soonest. Depends on `libvirt-daemon-kvm`, which brings QEMU. |
| Debian / Ubuntu | `.deb` via a PPA or our own apt repo | Debian 13 sets our minimum versions (below). Ubuntu support starts at 26.04 LTS. Depends on `libvirt-daemon-system`, QEMU and `qemu-system-modules-spice`, and recommends the programs for single features. |
| Arch | `PKGBUILD` in the AUR | Depends on `qemu-desktop`, because Arch's libvirt only suggests QEMU and the app cannot run a VM without it. Programs for single features, such as `swtpm`, are optional dependencies. |

Build with Meson (which calls Cargo), so packagers get the usual `meson setup && meson install`. Vendor Rust crates in release tarballs (`cargo vendor`) because distro builders run offline. libmks (Beta) is pinned to a known-good commit (doc 01) and built as a Meson subproject until distros ship 1.0.

**Releases.** The version is in `Cargo.toml`, `Cargo.lock`, `meson.build`, the metainfo file and the three package recipes, and `CHANGELOG.md` has a section for it. Pushing a tag such as `v0.1.0` runs CI on it. When everything passes, `packaging/draft-release.sh` puts the packages, the release tarball with the vendored crates and their checksums into a draft release on GitHub, which a person or agent then checks and publishes. If the tag was made on GitHub's website together with a release, that release gets the files and the changelog instead.

**Minimum versions (checked 2026-12-21).** Debian 13 is the oldest supported distro, so it sets the minimums.

| Library | **Minimum** | Debian 13 | Ubuntu 26.04 LTS | Fedora 44 | Fedora 45 | Arch |
|---|---|---|---|---|---|---|
| GTK 4 | **4.18** | 4.18.6 | 4.22.4 | 4.22.5 | 4.24.2 | 4.24.2 |
| libadwaita | **1.7** | 1.7.6 | 1.9.1 | 1.9.4 | 1.10.0 | 1.10.0 |
| libvirt | **11.3** | 11.3.0 | 12.0.0 | 12.0.0 | 12.6.0 | 12.10.0 |
| spice-gtk | **0.42** | 0.42 | 0.42 | 0.42 | 0.43 | 0.42 |
| GtkSourceView 5 | **5.16** | 5.16.0 | 5.18.0 | 5.20.0 | 5.22.0 | 5.22.0 |
| libosinfo | **1.12** | 1.12.0 | 1.12.0 | 1.12.0 | 1.12.0 | 1.12.0 |
| VTE (GTK 4) | **0.80** | 0.80.1 | 0.84.0 | 0.84.1 | 0.84.1 | 0.84.3 |
| Blueprint compiler (build only) | **0.16** | 0.16.0 | 0.19.0 | not checked | not checked | not checked |
| Rust (build only) | **1.92** | 1.85.1, too old | 1.93.1 | 1.100.1 | 1.100.1 | rolling |
| *libmks (Beta) needs:* GTK 4.20 | optional | no | yes | yes | yes | yes |
| *libmks (Beta) needs:* libdex 1.2 | optional | no | 1.1.0, bundle it | 1.1.0, bundle it | 1.2.0 | 1.2.1 |

- **Ubuntu 24.04 LTS isn't supported.** It has GTK 4.14, libadwaita 1.5 and libvirt 10.0.
- **Rust 1.92 is what gtk4-rs 0.11 requires.** Our Debian 13 package has to be built with a newer Rust from rustup.
- **libmks (Beta) is left out of the Debian 13 package.** Bundling libdex needs GLib 2.87 or newer, and libmks needs GTK 4.20.
- **Tested:** the event and SPICE spikes also compile against GTK 4.18, libadwaita 1.7 and libvirt 11.0 (Ubuntu 25.04, the closest match to Debian 13 we could reach), and the event test passes there.

### 10.2 License

The project license is **GPL-3.0-or-later**, decided in [05 · License](05-license.md). `cargo deny` enforces the allowed dependency licenses in CI.

---

## 11. Spikes to run before the first real milestone

Short experiments, each answering one question. **All seven were run on 2026-12-21**, and their throwaway code was not kept.

| # | Answer | Details |
|---|---|---|
| 1 | Yes. Safe event wrappers work with one event thread. | 4.1 |
| 2 | About as much work as expected. Write it from scratch, because rdw is no longer maintained. | 7.3 |
| 3 | Yes. libmks (Beta) connects and shows the VM. | 7.2 |
| 4 | Yes. One VM can have both, and both work at the same time. | 7.2 |
| 5 | None of the ready-made ones. We use our own small tree on `quick-xml`. | 6 |
| 6 | GTK 4.18, libadwaita 1.7 and libvirt 11.3, set by Debian 13. | 10.1 |
| 7 | Nearly. A throwaway Proxmox provider passed the same list, power and update checks as libvirt, and opened a SPICE console over TLS through a proxy. It needed small changes to `ConsoleSource`. It ran against a mock server, not a real Proxmox host. | 3.3, 3.5 |

The original questions:

| # | Question | Done when |
|---|---|---|
| 1 | Do safe event wrappers over `virt-sys` work with the event thread? | A test receives lifecycle events from `test:///default`. |
| 2 | How much work is `SpiceConsole` (the default console, so it comes first)? Is rdw usable as-is or as a reference? | A bare GTK4 window shows a SPICE VM through spice-client-glib. |
| 3 | Does libmks (Beta) connect through `virDomainOpenGraphicsFD` on a `qemu:///system` VM with `<graphics type='dbus' p2p='yes'/>`? | A bare GTK4 window shows a running VM. |
| 4 | Can a domain have `dbus` and `spice` graphics at the same time (doc 01's open check)? | Answer recorded in doc 01. If yes, backend switching becomes instant. |
| 5 | Which XML tree crate round-trips our golden files byte-for-byte? | Pick one and record it in §6. |
| 6 | Minimum versions across Fedora, Ubuntu LTS, Debian stable and Arch | Table added to §10.1. |
| 7 | Do the provider traits hold up? Sketch a throwaway Proxmox provider that only lists VMs and opens a SPICE console. | The trait signatures in 3.3 need no libvirt-shaped changes. |

## 12. Open questions

| Question | Who decides |
|---|---|
| None right now. | |

## Sources

- [`virt` crate 0.5.0](https://docs.rs/virt) and [`virt-sys` 0.3.2](https://docs.rs/virt-sys): source checked for `Send/Sync`, event and auth APIs
- [libvirt domain XML: `dbus` graphics and `p2p`](https://libvirt.org/formatdomain.html#graphical-framebuffers)
- [libvirt test driver](https://libvirt.org/drvtest.html)
- [libvirt event loop (`virEventRegisterDefaultImpl`)](https://libvirt.org/html/libvirt-libvirt-event.html)
- [`spice-client-glib` Rust bindings](https://crates.io/crates/spice-client-glib) and [`qemu-display`](https://crates.io/crates/qemu-display)
- [libmks (GNOME mirror)](https://github.com/GNOME/libmks): version `1.0.alpha`, introspection support in `meson.options`
- [gtk4-rs](https://crates.io/crates/gtk4), [libadwaita-rs](https://crates.io/crates/libadwaita), [vte4-rs](https://crates.io/crates/vte4), [sourceview5-rs](https://crates.io/crates/sourceview5)
