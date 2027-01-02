# 02 · Feature list

**App:** Virtual Commando (crate and binary: `virtual-commando`)
**Status:** Draft for review
**Date:** 2026-12-20
**Depends on:** [01 · Language and framework](01-language-and-framework.md) (Rust + GTK4 + libadwaita)
**Target:** libvirt 12.x with the QEMU/KVM driver (minimum 11.3, see doc 04 §10.1)

## How to read this

The goal is to expose **everything libvirt can do with QEMU**, the way virt-manager does, but arranged like VMware Workstation: a library sidebar, VM tabs with a live console, and wizards that hide the XML until you want it.

Every feature has a **phase** tag so we can build in order:

| Tag | Meaning |
|---|---|
| **P1** | Phase 1. The app is useful as a daily driver for local VMs. |
| **P2** | v1.0. Parity with virt-manager plus the Workstation-style extras. |
| **P3** | Power features. The rest of libvirt, for people who want it all. |

The **Source** column says where the idea comes from:
**VIRT** = virt-manager has it, **WS** = VMware Workstation has it, **LV** = libvirt supports it but neither GUI exposes it well.

**End goal: every setting in libvirt's XML gets an easy-to-use UI.** By the time P3 is done, nobody should need to touch XML to configure anything libvirt supports. Every element and attribute in the domain, network, storage, snapshot, nwfilter and secret schemas maps to a form control, with sensible defaults, plain-language labels and help text.

Two rules follow from that:

1. **XML editor as a safety net while we build.** Any setting that doesn't have a form yet can still be edited in the XML editor, so all of libvirt is reachable from day one. Each release shrinks the list of XML-only settings.
2. **Forms and XML stay in sync.** The XML tab stays for power users and debugging. An edit in either one shows up in the other, and settings the forms don't know yet are kept as they are and never thrown away.

To track this we'll keep a coverage checklist generated from libvirt's RelaxNG schemas (`domaincommon.rng` and friends), showing which elements have a form and which are still XML-only.

---

## 1. Connections and hosts

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Auto-connect to `qemu:///system` and `qemu:///session` | P1 | VIRT | Both shown in the sidebar, session one labelled "User VMs". |
| Add remote host over SSH (`qemu+ssh://`) | P2 | VIRT | Uses the user's SSH agent and `~/.ssh/config`. Remote console arrives with the SPICE widget (see doc 01). |
| Other transports: TLS (`qemu+tls://`), TCP, Unix socket, custom URI | P3 | VIRT/LV | Advanced field in the "Add connection" dialog. |
| Auto-reconnect and connection health indicator | P2 | LV | Uses libvirt keepalive and close callbacks. |
| Polkit / auth prompts handled gracefully | P1 | VIRT | Clear message when the user isn't in the `libvirt` group, with a fix-it link. |
| Host overview page | P2 | VIRT/WS | Hostname, libvirt and QEMU versions, CPU model, cores, RAM, NUMA layout, hypervisor capabilities. |
| Host capabilities browser | P3 | LV | Readable view of `virConnectGetCapabilities` and `getDomainCapabilities` (supported machines, CPU models, firmware, devices). Also drives which options the wizards offer. |
| Host CPU model and baseline/compare tool | P3 | LV | `virConnectBaselineHypervisorCPU`, useful for migration-safe CPU models across hosts. |
| Host node devices list (PCI, USB, SCSI, net, mdev, vDPA) | P2 | VIRT | Browser with detach/reattach to/from `vfio-pci`. |
| Create/destroy mediated devices (mdev, e.g. vGPU) | P3 | LV | `virNodeDeviceDefineXML`, persistent mdevs, autostart. |
| Host memory and huge pages info, KSM tuning | P3 | LV | `virNodeGetMemoryParameters` / `SetMemoryParameters`, free pages per NUMA cell, allocate huge pages. |
| Host suspend (S3/S4) | P3 | LV | `virNodeSuspendForDuration`, rarely used, hidden in a menu. |
| Daemon admin: client list, log filters, worker threads | P3 | LV | libvirt admin API (`virt-admin` equivalent). |

## 2. VM library (the Workstation sidebar)

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Sidebar tree: Connections → VMs, plus networks and storage | P1 | WS | Live state icons (running, paused, off, saved). |
| Folders / groups and favourites | P2 | WS | Stored in libvirt domain `<metadata>` under our own namespace so they follow the VM. |
| Search and filter (name, state, OS, tag) | P1 | WS | |
| Thumbnail of the guest screen on the home page | P1 | WS/VIRT | `virDomainScreenshot` while running, last frame when paused, suspended or off. |
| VM descriptions, titles, notes, tags | P2 | LV | `<title>`, `<description>`, custom `<metadata>`. |
| Home page with "Create VM", "Open existing disk", "Connect to host" tiles | P1 | WS | |
| Import existing VM (from disk image, libvirt XML, or any format in section 9) | P1 | VIRT/WS | |
| Live status updates from libvirt events, no polling | P1 | LV | Lifecycle, reboot, device added/removed, block job, tray change, balloon, agent, metadata change. |

## 3. VM lifecycle and power

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Start, shut down (ACPI), reboot, force off, force reset | P1 | VIRT/WS | Toolbar plus keyboard shortcuts. |
| Pause / resume | P1 | VIRT/WS | |
| Save to disk / restore (managed save) | P1 | VIRT/WS | Called "Suspend" like Workstation. Shows "saved state" badge. Option to discard saved state. |
| Shutdown modes: ACPI, guest agent, initctl, signal, paravirt | P3 | LV | Picker in the dropdown next to "Shut down". |
| Guest PM suspend (S3 sleep / S4 hibernate) and wake-up | P3 | LV | `virDomainPMSuspendForDuration`, needs guest agent. |
| Autostart on host boot | P1 | VIRT | Plus `autostartOnce` (libvirt 11+). |
| Start paused, start with bypass cache, start with reset NVRAM | P3 | LV | "Start options…" menu. |
| On-crash, on-reboot, on-poweroff, on-lockfailure actions | P2 | LV | e.g. "destroy on reboot" for test VMs. |
| Clone VM (full copy) | P1 | VIRT/WS | Handles disks, MACs, UUID, NVRAM. |
| Linked clone (qcow2 backing file) | P2 | WS | Workstation's signature feature. Base disk is marked read-only. |
| Delete VM with optional storage removal | P1 | VIRT | Checkbox list of disks, NVRAM and TPM state to delete. |
| Rename VM, including while it runs | P1 | LV | The app shows the libvirt `<title>` as the VM's display name. Any text on one line is allowed. If the internal name (`<name>`) matched the old display name, it changes as well, made safe for commands and files: only `A–Z a–z 0–9 . _ -`, starting with a letter, with `_` for everything else. If it did not match, the app asks. Renaming a running VM changes the display name right away. When the VM next shuts down, the app runs `virDomainRename` for the rest. |
| Rename related files with the VM | P1 | — | Disk images and the files of snapshots follow the same rules as the internal name (`win11-dev.qcow2` → `win11-work.qcow2`), and so does the NVRAM file. This happens only while the VM is shut off. libvirt has no API for it, so the app moves the files and updates every reference: the definition, the backing files of other disks, and the snapshots (`VIR_DOMAIN_SNAPSHOT_CREATE_REDEFINE`). Disks, base images and NVRAM files that something else uses are left alone. Snapshots keep their own names, and libvirt names the TPM state after the UUID. |
| Transient VMs (create without defining) | P3 | LV | "Run once" mode. |
| Inject NMI, send key sequences | P2 | VIRT/LV | Ctrl+Alt+Del, Ctrl+Alt+Fn, SysRq (each entry explains itself in a tooltip), custom combos. |
| Core dump of a VM | P3 | VIRT | `virDomainCoreDumpWithFormat`, for debugging. |

## 4. Create VM wizard

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Install from local ISO | P1 | VIRT/WS | |
| Install from URL / network tree (kernel + initrd) | P2 | VIRT | |
| PXE / network boot | P2 | VIRT | |
| Import existing disk image | P1 | VIRT/WS | qcow2, raw, vmdk, vdi, vhd. A vhdx has to be converted first, because libvirt cannot run a VM from it. |
| Cloud image + cloud-init (user, password, SSH key, hostname) | P2 | LV/WS | Like Workstation's "Easy Install". Generate seed ISO. |
| Unattended install for Windows and common Linux distros, including automatic virtio driver install | P3 | WS | Autounattend / kickstart / preseed templates. For Windows: attach the virtio-win ISO (downloaded and cached by the app if missing), load the virtio storage and network drivers during Setup so the virtio disk is visible, then install the full virtio-win guest tools (balloon, vioserial, viorng, viofs, qemu-ga, SPICE vdagent) on first logon. Linux guests already include the virtio drivers, so only qemu-guest-agent and spice-vdagent are installed. |
| OS detection with libosinfo | P1 | VIRT | Sets recommended RAM, disk, devices, and drivers. |
| Firmware choice: BIOS, UEFI, UEFI + Secure Boot | P1 | VIRT | Uses firmware auto-selection (`<os firmware='efi'>` with features). Firmware that supports Secure Boot but has no keys is a choice of its own, because it starts anything until keys are added. |
| TPM 2.0 (emulated swtpm) toggle, on by default for Windows 11 | P1 | VIRT/WS | |
| Simple vs. advanced mode | P1 | WS | Simple: 4 pages. Advanced: jumps to the full hardware editor before first boot ("Customize before install"). |
| Architecture choice (x86_64, aarch64, riscv64, ppc64, s390x) with TCG emulation | P3 | VIRT | Uses domain capabilities to list what's installed. |
| Machine type choice (q35, i440fx, virt…) | P2 | VIRT | Default q35. |
| Download OS from a list (Fedora, Ubuntu, Debian, etc.) | P3 | WS/Boxes | libosinfo has the URLs. |
| VM templates (save a VM's config as a reusable preset) | P3 | WS | Stored as XML in app data. |

## 5. Console and display (VM tabs)

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Embedded console in a tab per VM | P1 | WS | SPICE by default; `libmks (Beta)` as an opt-in for local VMs (doc 01). |
| Open console in a separate window / detach tab | P2 | WS | Any tab but Home can be detached, by dragging it out or from its context menu. |
| Fullscreen, with a hover toolbar | P1 | WS/VIRT | |
| Scale to window, 1:1, and auto-resize guest to window | P1 | VIRT/WS | Auto-resize needs guest agent / SPICE vdagent. |
| Keyboard grab and release with configurable hotkey | P1 | VIRT/WS | |
| Clipboard sharing (text, then images and files) | P2 | WS | SPICE vdagent / QEMU D-Bus clipboard. |
| Drag-and-drop files into guest | P3 | WS | Via SPICE webdav or virtiofs share. |
| USB redirection from the console (plug a host USB stick into the VM) | P2 | VIRT/WS | SPICE usbredir. |
| Audio in/out | P2 | VIRT/WS | |
| Multi-monitor guests | P3 | VIRT/WS | Multiple heads on virtio-gpu / QXL. |
| Screenshot to file | P2 | VIRT | |
| Serial and text consoles in a terminal widget | P2 | VIRT | `virDomainOpenConsole` into VTE (GTK4). Covers headless VMs. |
| Unity-style seamless mode | — | WS | In VMware Workstation, Unity hides the guest's desktop and shows each guest app as its own window on the host desktop, with its own taskbar entry, next to your normal Linux apps. VMware Tools inside the guest tracks every window and sends each one separately. QEMU, SPICE and libvirt have no such protocol, because they only send the whole screen, so we can't build it on the console. A possible later alternative: for Windows guests, launch single apps through RDP RemoteApp with FreeRDP (the approach WinApps uses), and for Linux guests, use Waypipe or X forwarding over SSH. |
| VNC and SPICE server settings (listen address, port, password, OpenGL) | P1 | VIRT | In the hardware editor under "Display". |
| TLS for VNC and SPICE servers | P2 | VIRT | |
| Graphics types: SPICE, VNC, D-Bus, egl-headless, RDP (libvirt 10+), none | P3 | LV | |
| 3D acceleration (virgl, venus) | P2 | VIRT | Checkbox on virtio-gpu, needs local display. |

## 6. Hardware editor (VM settings)

The settings dialog looks like Workstation's: a device list on the left, a form on the right, plus an **XML tab** for every device and for the whole VM. Hot-plug where libvirt allows it, otherwise a "changes apply after shutdown" banner (live vs. config vs. both, like `--live --config`).

### 6.1 Overview and general

| Feature | Phase | Source |
|---|---|---|
| Name, title, description, UUID, OS info | P1 | VIRT |
| Hypervisor, architecture, emulator path, machine type | P2 | VIRT |
| Firmware, Secure Boot, NVRAM template, reset NVRAM | P1 | VIRT |
| Boot order across disks, CD, NICs, with boot menu toggle | P1 | VIRT/WS |
| Direct kernel boot (kernel, initrd, cmdline, DTB) | P2 | VIRT |
| Hypervisor features: ACPI, APIC, Hyper-V enlightenments (with "Windows recommended" preset), KVM hidden state, PMU, SMM, IOAPIC, VMcoreinfo | P2 | VIRT/LV |
| Clock and timers (RTC, PIT, HPET, kvmclock, hypervclock, offset) | P3 | LV |
| QEMU command-line passthrough (`<qemu:commandline>`, `<qemu:capabilities>`) | P3 | LV |

### 6.2 CPU

| Feature | Phase | Source |
|---|---|---|
| vCPU count, max vCPUs, hot-plug vCPUs | P1 | VIRT/WS |
| CPU mode: host-passthrough, host-model, custom model | P1 | VIRT |
| Topology: sockets, cores, threads | P1 | VIRT/WS |
| Topology: dies, clusters | P2 | VIRT/WS |
| CPU feature flags on/off | P3 | VIRT |
| vCPU pinning, emulator pinning, I/O thread pinning | P3 | LV |
| CPU tuning: shares, period, quota, real-time scheduler | P3 | LV |
| Guest NUMA topology and host NUMA memory binding | P3 | LV |
| Nested virtualization toggle | P2 | WS |

### 6.3 Memory

| Feature | Phase | Source |
|---|---|---|
| Current and max memory, live balloon resize | P1 | VIRT/WS |
| Memory hot-plug (DIMM, virtio-mem, virtio-pmem, NVDIMM) | P3 | LV |
| Huge pages backing, memfd/shared memory (needed for virtiofs) | P2 | LV |
| Memory lock, no-sharing, discard | P3 | LV |
| Memory tuning: hard/soft limits, swap limit | P3 | LV |
| Balloon device options, free page reporting, stats period | P3 | LV |
| Memory encryption: AMD SEV / SEV-ES / SEV-SNP, Intel TDX | P3 | LV |

### 6.4 Storage devices

| Feature | Phase | Source |
|---|---|---|
| Add / remove disks and CD-ROMs, hot-plug | P1 | VIRT/WS |
| Bus: virtio-blk, virtio-scsi, SATA, IDE, USB, NVMe | P1 | VIRT |
| Insert / eject ISO media live | P1 | VIRT/WS |
| Disk sources: file, block device, pool volume, network (iSCSI, NBD, RBD/Ceph, Gluster, HTTP/S) | P2 | VIRT/LV |
| Cache mode, I/O mode (native, threads, io_uring), discard, detect-zeroes | P2 | VIRT |
| Convert an image that a VM uses to another format | P1 | WS |
| Read-only, shareable, serial number, WWN, boot index | P2 | LV |
| I/O throttling (IOPS and bandwidth limits, groups) | P3 | LV |
| I/O threads and virtio queue counts | P3 | LV |
| LUKS-encrypted qcow2 disks with libvirt secrets | P3 | LV |
| Backing chain viewer | P2 | LV |
| SCSI LUN passthrough, persistent reservations | P3 | LV |
| vhost-user-blk / vDPA block | P3 | LV |

### 6.5 Networking

| Feature | Phase | Source |
|---|---|---|
| Add / remove NICs, hot-plug, link up/down toggle | P1 | VIRT/WS |
| Connection: virtual network (NAT/isolated/etc.), bridge, macvtap direct, user-mode (passt/slirp), hostdev SR-IOV VF, vhost-user, vDPA | P1 (NAT, bridge, user) / P3 (rest) | VIRT/WS |
| Workstation-style presets: "NAT", "Bridged", "Host-only", "Custom" | P1 | WS |
| Model: virtio, e1000e, rtl8139, etc. | P1 | VIRT |
| MAC address (generate / set) | P1 | VIRT |
| Port forwarding for user-mode (passt) | P2 | WS |
| Bandwidth QoS (inbound/outbound average, peak, burst) | P3 | LV |
| nwfilter binding (e.g. `clean-traffic`) | P3 | LV |
| Multiqueue, vhost options, MTU | P3 | LV |
| Show guest IP addresses (from DHCP lease, ARP, or guest agent) | P1 | VIRT/WS |

### 6.6 Other devices

| Feature | Phase | Source |
|---|---|---|
| Video: virtio-gpu, QXL, VGA, bochs, ramfb, none; VRAM, heads | P1 | VIRT |
| Sound: ich9, ich6, ac97, usb-audio, VirtIO; the output on the host | P1 | VIRT |
| Input: tablet, keyboard, mouse (USB/PS2/virtio), evdev passthrough | P1 | VIRT |
| USB host device passthrough (by vendor/product or bus/address) | P1 | VIRT/WS |
| PCI passthrough (VFIO), including GPUs, with ROM and managed options | P2 | VIRT |
| mdev / vGPU assignment | P3 | LV |
| USB controller model (USB 3, USB 2) and ports | P1 | VIRT |
| USB redir channels in the settings (using them from the built-in console is P2) | P1 | VIRT |
| Filter for USB redirection | P3 | LV |
| Serial and parallel ports and text consoles (pty, file, TCP, Unix socket, host port) | P1 | VIRT |
| The same over UDP, and other channel devices | P2 | VIRT |
| QEMU guest agent channel (added by default) | P1 | VIRT |
| SPICE vdagent channel | P1 | VIRT |
| TPM: emulated (1.2 / 2.0), passthrough, external swtpm; CRB vs TIS; storage, PCR banks, profile, log | P1 | VIRT/WS |
| Encrypting the TPM state (needs the secrets of §14) | P3 | LV |
| RNG: virtio-rng with /dev/urandom, EGD, builtin | P1 | VIRT |
| Watchdog: i6300esb, itco, diag288; action | P1 | VIRT |
| Filesystem sharing: virtiofs (with UI to pick host folder) and 9p | P1 | VIRT/WS |
| Smartcard (host, passthrough) | P3 | VIRT |
| Panic notifier (isa, hyperv, pvpanic) | P3 | LV |
| Shared memory (ivshmem), e.g. Looking Glass | P3 | LV |
| vsock | P2 | LV |
| IOMMU device (intel, smmuv3, virtio) | P3 | LV |
| Controllers: SCSI, virtio-serial, IDE, SATA, NVMe | P1 | VIRT |
| PCI(e) root ports | P2 | VIRT |
| Crypto device, pstore, hub devices | P3 | LV |

### 6.7 Resource tuning and security

| Feature | Phase | Source |
|---|---|---|
| Block I/O weight per device | P3 | LV |
| cgroup resource partition | P3 | LV |
| Security labels (SELinux/AppArmor/DAC), show current label | P3 | LV |
| Launch security: SEV / SNP / TDX / s390 PV, with attestation info | P3 | LV |
| Disk and sVirt ownership checks | P3 | LV |
| Lock manager awareness (sanlock/lockd) | P3 | LV |
| Domain launch secrets | P3 | LV |

## 7. Snapshots

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Take snapshot (internal qcow2), with name and description | P1 | VIRT/WS | Only if every disk is qcow2. Has the memory if the VM runs. |
| External snapshots (disk overlays), with or without the memory | P1 | LV/WS | The default, and the only kind for raw disks. libvirt now supports reverting and deleting external snapshots (10.x+). A VM has only one of the two kinds at a time (doc 04 §4.1). |
| Progress while taking a snapshot or going back to one | P1 | — | In the console and on the Snapshots page. |
| Snapshot Manager with a visual tree | P1 | WS | Workstation's tree view: thumbnails, "You are here" marker. |
| Revert to snapshot, delete snapshot, delete with children | P1 | VIRT/WS | |
| Branching snapshots: revert to any older snapshot, keep working, and take new snapshots from there. They become a new branch in the tree, and the other branches stay intact. | P1 | WS/LV | libvirt keeps parent/child links, so a new snapshot's parent is whatever snapshot you reverted to. Works with internal snapshots from day one. For external snapshots, reverting to an older one creates new overlay files, so each branch has its own disk chain. The tree shows branches side by side, with "You are here" on the active one. |
| Branch to a new VM: create a linked or full clone from any snapshot | P2 | WS | Workstation's "Clone from snapshot". Lets you run two branches at the same time as separate VMs. |
| Switch between branches with one click, with a prompt to snapshot unsaved current state first | P1 | WS | Avoids losing work when jumping to another branch. |
| Quiesced snapshots (guest agent freeze) | P2 | LV | For those without the memory. |
| Edit snapshot name and description | P2 | VIRT | |
| AutoProtect: scheduled snapshots with retention | P3 | WS | Workstation feature. Runs from the app or a small systemd timer. |

## 8. Backup, checkpoints and block jobs

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Full backup of a running VM (push mode) to a file | P2 | LV | `virDomainBackupBegin`. Neither GUI exposes this. |
| Incremental backups with checkpoints | P3 | LV | Checkpoint list per VM. |
| Pull-mode backup over NBD for external tools | P3 | LV | |
| Block jobs: block copy (move disk live), block commit (merge overlays), block pull, with progress bars | P2 | LV | Shown in a jobs panel. |
| Live disk resize | P1 | VIRT/WS | `virDomainBlockResize`, then a hint to grow the guest partition. |

## 9. Import and export

The goal is that moving a VM in or out of the app is as easy as in VMware Workstation or VirtualBox: one **Export…** and one **Import…** entry in the VM menu, plus drag-and-drop of a file onto the window. A wizard shows what will happen, lets you pick the format and storage pool, and runs as a background job with a progress bar.

### 9.1 Formats

| Format | Import | Export | Notes |
|---|---|---|---|
| **Native bundle** (our own `.tar` / `.tar.zst`: libvirt XML + disks + NVRAM + TPM state + snapshot metadata + app metadata) | P1 | P1 | Lossless round trip between machines running this app. Optional compression and sparse-aware copying. |
| **OVA** (single-file OVF archive) | P2 | P2 | Works with VMware Workstation/ESXi, VirtualBox, Proxmox and others. |
| **OVF folder** (`.ovf` + `.vmdk` + `.mf`) | P2 | P2 | Same as OVA, unpacked. |
| **VMware VMX** (`.vmx` + `.vmdk`, including split and snapshot disks) | P2 | P3 | Opens a Workstation VM folder directly. |
| **VirtualBox** (`.vbox` + `.vdi`) | P3 | — | VirtualBox can export OVA itself, so OVA covers the other direction. |
| **Hyper-V** (`.vhdx` / `.vhd` disks) | P2 | P3 | Disk import, with a VM config built from the wizard. |
| **Bare disk images** (qcow2, raw/img, vmdk, vdi, vhdx, vhd) | P1 | P1 | Convert between any of them with `qemu-img`. |
| **libvirt XML only** | P1 | P1 | For people who manage disks themselves. |

### 9.2 Features

| Feature | Phase | Source | Notes |
|---|---|---|---|
| Import wizard: pick file, preview detected OS, CPUs, RAM, disks and NICs, choose name, storage pool and network | P1 | WS | Warns about settings that can't be carried over. |
| Convert foreign VMs with `virt-v2v` (OVA, VMX, VirtualBox, Hyper-V) | P2 | LV | `virt-v2v` turns the guest into a proper KVM guest: it swaps in the virtio drivers (Windows needs the virtio-win ISO, which we already cache for unattended installs), removes VMware/VirtualBox tools, and fixes the bootloader. If `virt-v2v` isn't installed, we fall back to disk-only import and tell the user what was skipped. |
| Map foreign hardware to libvirt (vmxnet3 → virtio-net, LSI/PVSCSI → virtio-scsi, BIOS/EFI, TPM) | P2 | — | Shown in the wizard's summary page, editable before finishing. |
| Export wizard: pick format, destination, compression, and whether to include snapshots | P1 | WS | |
| OVA/OVF export: write an OVF descriptor and convert disks to stream-optimized VMDK | P2 | WS | libvirt has no OVF writer, so we generate it from our typed XML model. Includes a SHA-256 manifest. Target profiles: "VMware compatible" and "VirtualBox compatible". |
| Export a running VM (snapshot first, export the snapshot, then clean up) | P2 | WS | No downtime. |
| Export from a snapshot (export the state at any point in the snapshot tree) | P2 | — | |
| Include or flatten snapshots on export (keep the tree in native bundles, flatten to a single disk for OVA) | P2 | — | |
| Linked clones on export: flatten the backing chain automatically | P1 | — | So the exported VM doesn't depend on a base disk that isn't there. |
| Integrity check on import (OVF manifest, native bundle checksums) | P2 | — | |
| Import/export over a remote connection (upload/download volumes through libvirt streams) | P3 | LV | Uses `virStorageVolUpload` / `virStorageVolDownload`. |
| Batch export several VMs | P3 | — | |
| File manager integration: double-click `.ova`, `.vmx` or a native bundle to open the import wizard | P2 | WS | Desktop file MIME types. |

## 10. Migration

| Feature | Phase | Source |
|---|---|---|
| Live migration between connected hosts | P2 | VIRT |
| Offline migration, copy storage (non-shared), tunnelled, peer-to-peer | P3 | VIRT/LV |
| Post-copy, auto-converge, compression, parallel connections, TLS | P3 | LV |
| Bandwidth limit and max downtime, progress and cancel | P2 | LV |
| Migration compatibility check (CPU baseline) before starting | P3 | LV |
| Save/restore to file (`virDomainSave`), including parallel save (libvirt 10+) | P3 | LV |

## 11. Virtual networks

| Feature | Phase | Source |
|---|---|---|
| List, create, start, stop, delete, autostart virtual networks | P1 | VIRT |
| Modes: NAT, routed, isolated, open, bridge, macvtap, hostdev pool | P1 (NAT/isolated) / P2 (rest) | VIRT |
| Workstation-style "Virtual Network Editor" (one table of all networks, like vmnet0/1/8) | P2 | WS |
| IPv4 and IPv6 subnets, DHCP ranges, static leases | P1 | VIRT |
| DNS: forwarders, hosts, SRV/TXT records, domain name | P2 | VIRT/LV |
| DHCP lease table with guest names | P1 | LV |
| Port forwarding on NAT networks (via libvirt port forwarding or an nftables hook) | P3 | WS |
| Network ports list and bandwidth QoS | P3 | LV |
| Firewall backend info (nftables/iptables) | P3 | LV |
| Open vSwitch bridges and VLAN tags/trunks | P3 | LV |
| Host interfaces view (via `virInterface` / NetworkManager) | P3 | VIRT |

## 12. Network filters (firewall)

| Feature | Phase | Source |
|---|---|---|
| List built-in nwfilters (clean-traffic, no-mac-spoofing…) | P3 | LV |
| Create/edit custom filters with a rule table and XML | P3 | LV |
| Bind filters to NICs with parameters (IP, MAC) | P3 | LV |

## 13. Storage

| Feature | Phase | Source |
|---|---|---|
| Storage pools list with capacity bars | P1 | VIRT |
| Pool types: directory, filesystem, netfs (NFS/CIFS), LVM, disk, iSCSI, iSCSI-direct, SCSI, multipath, RBD (Ceph), Gluster, ZFS, vstorage | P1 (dir) / P2 (fs, netfs, LVM) / P3 (rest) | VIRT |
| Create, start, stop, refresh, delete, autostart pools | P1 | VIRT |
| Volumes: create (qcow2, raw…), resize, delete, wipe, clone | P1 | VIRT |
| Upload / download volume content | P2 | LV |
| Volume backing store and preallocation options | P2 | VIRT |
| Find orphan volumes not used by any VM (cleanup tool) | P2 | — |
| Pool source discovery (find NFS exports, iSCSI targets, LVM VGs) | P3 | LV |

## 14. Secrets

| Feature | Phase | Source |
|---|---|---|
| List, create, delete libvirt secrets (LUKS passphrases, Ceph/iSCSI auth, vTPM state) | P3 | LV |
| Private vs. ephemeral flags, show usage | P3 | LV |

## 15. Monitoring and performance

| Feature | Phase | Source |
|---|---|---|
| Per-VM live graphs: CPU, memory, disk I/O, network I/O | P1 | VIRT/WS |
| Host-wide dashboard with all VMs' usage | P2 | WS |
| Sidebar sparklines for running VMs | P2 | — |
| Detailed stats via `virConnectGetAllDomainStats` (vCPU times, balloon, block, net, perf, dirty rate, IOthread, memory bandwidth) | P3 | LV |
| perf events toggles (cache misses, etc.) | P3 | LV |
| Dirty page rate measurement | P3 | LV |
| Domain job info for running operations | P2 | LV |
| Log file, Logs page with the steps before an error, and reports with private details replaced | P1 | — |
| Event log panel (lifecycle events, errors, block jobs) | P2 | — |

## 16. Guest agent integration

| Feature | Phase | Source |
|---|---|---|
| Agent connected / disconnected indicator | P1 | LV |
| Guest info: OS, hostname, users, timezone, filesystems, disks, interfaces | P2 | LV |
| Set guest user password | P3 | LV |
| Sync guest time, set vCPUs online | P3 | LV |
| Filesystem freeze/thaw and fstrim | P2 | LV |
| SSH key injection (`virDomainAuthorizedSSHKeys`) | P3 | LV |
| "Install guest tools" helper (virtio-win ISO, spice-guest-tools) | P2 | WS |

## 17. XML and power-user tools

| Feature | Phase | Source |
|---|---|---|
| XML editor for VM, network, pool, volume, snapshot, filter, secret | P1 | VIRT |
| Syntax highlighting (GtkSourceView 5), schema validation before save | P1 | VIRT |
| Diff view of pending changes | P2 | — |
| "Copy as virsh command" / "Copy XML" for any object | P3 | — |
| QEMU monitor console (QMP / HMP) with a scary warning | P3 | LV |
| Show generated QEMU command line (`virConnectDomainXMLToNative`) | P3 | LV |
| Import from native QEMU command line | P3 | LV |

## 18. App-level UX and integration

| Feature | Phase | Source |
|---|---|---|
| libadwaita light/dark mode, adaptive layout | P1 | — |
| Tabs for multiple open VMs, reorderable | P1 | WS |
| Keyboard shortcuts for everything, shortcuts window | P1 | WS |
| Preferences: default storage pool, default network, console grab key, confirmations, polling intervals | P1 | VIRT |
| Desktop notifications (VM shut down, migration done, backup done) | P2 | — |
| Background tray-less mode: keep VMs running after closing the window | P2 | WS |
| Command-line: `virtual-commando --connect URI --show-vm NAME`, open `.xml` / `.qcow2` from file manager | P2 | VIRT |
| Error dialogs with libvirt error details and "copy details" | P1 | VIRT |
| First-run checks: KVM available, libvirtd/virtqemud running, user in group, nested virt | P1 | — |
| OS logos on VMs, downloaded with one click from Dashboard Icons or the project's site; the first-run page asks. None ship with the app. | P1 | — |
| Credits screen for all third-party libraries, programs and assets, with their licenses | P1 | — |
| Flatpak with host libvirt access (undecided, along with whether to publish the app at all) | P3 | — |
| Translations (gettext) | P2 | VIRT |
| Accessibility (screen reader labels, keyboard navigation) | P2 | — |

---

## Out of scope (for now)

- **Other libvirt drivers** (Xen, LXC, bhyve, Cloud Hypervisor, VirtualBox, ESX). The core crate is written against the generic API so they could be added, but the UI targets QEMU only.
- **Unity / seamless window mode.** QEMU has no equivalent. See the note in section 5 for possible RDP RemoteApp / Waypipe workarounds.
- **Clustering and HA for plain libvirt hosts.** libvirt itself has no cluster layer, so we won't build one. Proxmox support (below) is how clusters come in.
- **Proxmox VE instances and clusters (planned future feature).** Add a Proxmox server or cluster as a connection in the sidebar, next to local and SSH libvirt hosts, and manage its VMs with the same UI: power, console, snapshots, hardware, storage and networks, plus cluster views (nodes, quorum, HA groups, migrating VMs between nodes). Proxmox does **not** use libvirt; it has its own REST API and runs QEMU directly. So this needs a second backend behind a shared "hypervisor connection" interface in the core crate, plus a SPICE/VNC console through Proxmox's ticket-based proxy. We should design the core crate with that interface from the start so adding Proxmox later doesn't mean a rewrite. Import/export (section 9) would also gain "move VM to/from Proxmox".
- **Container management.**
- **MCP (Model Context Protocol) support (planned future feature).** Ship an MCP server so AI assistants (Claude, local LLM tools, IDE agents) can manage VMs through the app, for example "create an Ubuntu VM with 4 GB RAM", "snapshot all running VMs", or "why won't this VM boot?". Built on the same core crate as the GUI, using the official Rust MCP SDK (`rmcp`), so it gets the same typed model and validation.
  - **Tools:** list/inspect VMs, power actions, create from template, snapshots (take, revert, branch), clone, import/export, attach/detach devices, network and storage management, read performance stats and guest agent info, take a console screenshot.
  - **Resources:** VM XML, host capabilities, event log, and the feature coverage of each object, so the assistant can read before it acts.
  - **Safety:** read-only by default. Write actions are enabled per category in Preferences. Destructive actions (delete, force off, revert, discard saved state, delete storage) always ask for confirmation in the app. Every MCP action shows up in the event log with a "via MCP" tag.
  - **Transports:** local stdio (`virtual-commando --mcp`) first, optional local HTTP later. Works with any connection the app has, including remote libvirt hosts and, later, Proxmox.

## What Phase 1 (P1) looks like in one sentence

Connect to the local host, create a VM from an ISO with UEFI and TPM in a few clicks, run it in a tab with a smooth console, take and revert snapshots from a tree view, edit common hardware, manage NAT networks and directory storage pools, see live graphs, and use the XML editor for anything that doesn't have a form yet.

## Next steps

1. Review this list and move features between phases.
2. UX design docs and PNG mockups: main window, create wizard, hardware editor, snapshot manager, network editor.
3. Architecture doc: crate layout, typed XML model, event handling, threading, and a backend interface that leaves room for Proxmox and an MCP server later.

## Sources

- [libvirt domain XML format](https://libvirt.org/formatdomain.html), [network XML](https://libvirt.org/formatnetwork.html), [storage XML](https://libvirt.org/formatstorage.html), [snapshot XML](https://libvirt.org/formatsnapshot.html), [backup XML](https://libvirt.org/formatbackup.html)
- [libvirt API reference](https://libvirt.org/html/index.html) and [release notes](https://www.libvirt.org/news.html)
- [libvirt 12.x release announcements](https://lists.libvirt.org/archives/list/announce@lists.libvirt.org/2026/9/)
- [virt-manager](https://virt-manager.org/) as the feature reference
- [virt-v2v](https://libguestfs.org/virt-v2v.1.html) for converting OVA, VMX and other foreign VMs
- [DMTF OVF specification](https://www.dmtf.org/standards/ovf)
