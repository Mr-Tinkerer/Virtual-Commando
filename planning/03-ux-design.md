# 03 · UX design and mockups

**Status:** Draft for review
**Date:** 2026-12-21
**Depends on:** [01 · Language and framework](01-language-and-framework.md), [02 · Feature list](02-feature-list.md)
**Mockups:** [`mockups/`](mockups/) (PNG, 1440×900). The HTML they were drawn from is in [`mockups/src/`](mockups/src/), so we can change a screen and re-render it with `python3 render.py <out-dir>`.

The app is called **Virtual Commando** (decided). The crate is `virtual-commando`, which is free on crates.io; GitHub has no other project with that name.

---

## 1. Design principles

1. **Workstation layout, works on any desktop.** The structure comes from VMware Workstation (library sidebar, a tab per VM, a console that fills the tab). The app must work equally well on KDE Plasma, GNOME, Xfce, Cinnamon, tiling window managers and anything else, so nothing in the design depends on one desktop (see section 7.1). The widgets come from libadwaita because that's our toolkit (doc 01), not because we're aiming for GNOME conventions; where a GNOME habit would hurt usability elsewhere, usability wins.
2. **The console is the main thing.** A running VM's tab opens on the console. Everything else (details, snapshots, settings) is one click or one shortcut away, but never in the way.
3. **Forms first, XML always one click away.** Every object has a Settings view and an XML view that stay in sync (see doc 02, "End goal"). Nobody has to read XML, and nobody is stopped from editing it.
4. **Say when a change takes effect.** libvirt has live and persistent configs. The UI always says whether a change applies now, after shutdown, or both, instead of leaving people to guess.
5. **Safe by default, fast for experts.** Destructive actions ask once and say exactly what will be removed. Everything has a keyboard shortcut. Advanced options sit behind "Advanced" rows rather than in a separate "expert mode".
6. **Live, no refresh buttons for VMs.** States, thumbnails, IPs and graphs update from libvirt events. Refresh buttons appear only where libvirt has no events (storage pools, DHCP leases).

---

## 2. Main window anatomy

![Home](mockups/01-home.png)

```
┌───────────────┬─────────────────────────────────────────────────────────┐
│ [+▾] VM Mgr ☰ │ [⏸][⏻▾] 📷 ⟲    Console │ Details │ Snapshots   ⌨▾ 🔌 ⛶ ⚙ ⋮ ✕│ ← header bar (acts on active tab)
│ [🔍 Search  ] ├─────────────────────────────────────────────────────────┤
│ ⌂ Home        │ ⌂ │ win11-dev ● ✕ │ fedora-43-ws ● ✕ │ Networks ✕         │ ← AdwTabBar
│ ▾ This Comp.  ├─────────────────────────────────────────────────────────┤
│   ▾ Work      │                                                         │
│     win11-dev │               tab content                               │
│     fedora…   │   (Home / VM console / VM details / snapshots /         │
│   ▾ Lab       │    Networks / Storage / Host)                           │
│   Networks    │                                                         │
│   Storage     ├─────────────────────────────────────────────────────────┤
│ ▸ User VMs    │ capture hint …            1920×1080 · 💾 💿 🖧 🔌 🔊 ✓ agent│ ← status bar (console only)
│ ▸ homelab     │                                                         │
│ [Jobs card]   │                                                         │
└───────────────┴─────────────────────────────────────────────────────────┘
```

| Area | Widget | Notes |
|---|---|---|
| Window | `AdwApplicationWindow` + `AdwOverlaySplitView` | Sidebar collapses into an overlay below ~900 px wide (toggle button appears in the header). |
| Sidebar header | `AdwHeaderBar` | "+" menu button (New VM, Import, Add Connection, New Network, New Pool), app title, main menu (Preferences, Keyboard Shortcuts, Credits, About). |
| Search | `GtkSearchEntry` | Always visible. Filters the tree live by name, folder, OS and state (`state:running`), and by tag (`tag:dev`) once tags exist (P2). Ctrl+F focuses it. |
| Library tree | `GtkListView` + `GtkTreeListModel` | One section per connection, then folders, then VMs, then "Networks" and "Storage" rows for that connection. |
| Jobs card | Custom, bottom of sidebar | Only shown while a background job runs (export, import, clone, block copy, backup, migration). Click opens the Jobs popover with all jobs and cancel buttons. |
| Sidebar button | `Button`, left of the title of the sidebar | Hides the sidebar, so that the tab gets the whole width (F9). While it is hidden, the button to show it is at the start of the content header. The app remembers it. On a narrow window, the sidebar slides over the content instead and closes after a choice. |
| Content header | `AdwHeaderBar` | Changes with the active tab, the same way a browser's toolbar acts on the active tab. |
| Tabs | `AdwTabView` + `AdwTabBar` | Home is a pinned tab that can't be closed. Tabs are reorderable. |
| Windows of tabs | The same view without the sidebar and Home | Dragging a tab out of the window, or down onto the content where a window fills the screen, detaches it. So does **Detach Tab** in its context menu. Tabs can be dragged on into other windows, and a button in the header moves the tab back. The tab moves as it is, so the console stays connected. A VM has one tab in all windows together, and opening it again brings its window to the front. Closing the window closes its tabs. Closing the main window closes all, and the next start shows the tabs in the main window. If settings with changes that are not applied are open in one of them, no window closes. That window comes to the front and asks "Apply Changes?", and after the answer the user closes the main window again. |

### 2.1 Library tree

- **Connection rows** show a status dot (green connected, spinner connecting, red disconnected with a "Reconnect" button) and a short URI label (`system`, `session`, `ssh`). Remote connections are collapsed by default and connect on expand.
- **VM rows** are two lines: name and a status line (`Running · 23% CPU`, `Suspended`, `Shut off`). Running VMs get a CPU sparkline (P2); other states get a status dot:

  | State | Dot | Pill |
  |---|---|---|
  | Running | sparkline / green | green "Running" |
  | Paused | amber | amber "Paused" |
  | Suspended (managed save) | blue | blue "Suspended" |
  | Shut off | hollow ring | grey "Shut off" |
  | Crashed / error | red | red "Crashed" |

- **VM icons** use the guest OS's real logo (Windows, Fedora, Ubuntu, Debian, Arch, Kali, Alpine, …) once the user has downloaded the logos, picked from the OS that libosinfo or the guest agent detected. Until then, Windows VMs have a neutral window tile, as in the mockups. For other systems, or if the OS can't be detected, the icon is a colored rounded tile with the first letter of the VM name (see `legacy-app` in the mockups). Users can replace any VM's icon (section 3.4).
  - **No OS logo ships with the app** (decided 2026-12-31). That covers the packages and the app data in the repository and the release tarball, and also logos whose license would allow it, such as Debian's. The app has only the addresses of the logos. The letter tile, the window tile and the generic icons are our own artwork and do ship.
  - **Logos come from [Dashboard Icons](https://github.com/homarr-labs/dashboard-icons) first, then from the project's own site** (decided 2026-12-31). Dashboard Icons is a community collection under Apache-2.0. Its address is `https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/<name>.svg`, the CDN that its README recommends, or `png/<name>.png` where there is no SVG. An OS that isn't in the collection gets its logo from its project's site.

    | OS | Name in the collection |
    |---|---|
    | Windows 11, Windows 10 | `windows-11`, `windows-10` |
    | Windows 7, Vista, XP, 98 | `windows-7`, `windows-vista`, `windows-xp`, `windows-98` (PNG only) |
    | Windows 95 | `windows-95` |
    | Windows Server and any other Windows | `microsoft-windows` |
    | Fedora, CentOS, Red Hat Enterprise Linux | `fedora`, `centos`, `redhat-linux` |
    | Rocky Linux, AlmaLinux, Oracle Linux | `rocky-linux`, `alma-linux`, `oracle` |
    | Ubuntu, Debian, Linux Mint, Zorin OS, Kali Linux | `ubuntu-linux`, `debian-linux`, `linux-mint`, `zorin-linux`, `kali-linux` |
    | Arch Linux, Manjaro, EndeavourOS, CachyOS, Garuda | `arch-linux`, `manjaro-linux`, `endeavouros-linux`, `cachyos-linux`, `garuda-linux` |
    | Alpine, openSUSE, Gentoo, NixOS, Void Linux, Solus, Haiku | `alpine-linux`, `opensuse`, `gentoo-linux`, `nixos`, `void-linux`, `solus`, `haiku` |

    All names were checked on 2026-12-31. The logos are readable at 16 px, except `windows-98`, which has text in it. Debian's, Alpine's and Windows 98's are dark on the dark style, so check their contrast there.

    | Not in the collection | Where to get it |
    |---|---|
    | FreeBSD | The [FreeBSD Foundation's logo page](https://freebsdfoundation.org/about/project/), which has PNGs and a ZIP archive |
    | NetBSD | `https://www.netbsd.org/images/NetBSD-tb.png`, from its [logo page](https://www.netbsd.org/gallery/logos.html) |
    | OpenBSD | Its [artwork page](https://www.openbsd.org/artwork.html). The file still has to be picked. |
    | Pop!_OS | [`Pop!_OS_Icon.svg` on Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Pop!_OS_Icon.svg), because its product page has no logo. By Commons' naming scheme, the file is at `https://upload.wikimedia.org/wikipedia/commons/4/46/Pop!_OS_Icon.svg`. Not opened yet: check the address, the license and how it looks at 16 px. |
    | Any other | Its project's site. Letter tile until it is on the list. |

  - **Trademark policies don't decide which logos are on the list** (decided 2026-12-31). The logos are trademarks of their owners, and Dashboard Icons' license doesn't cover that. Canonical, OffSec, Fedora and Microsoft ask for permission for many uses. The app shows each logo unmodified, only to say which system a VM runs, and Credits (section 3.14) says so. The list is a single file, so that a logo can be taken out easily.
  - **The first-run page asks for it** (section 3.11, mockup 11). The "OS logos" row has a **Download** button. One click fetches all logos in the table, with no dialog and no list to choose from. While it runs, the button is a spinner. Afterwards the row says "Downloaded" with the names, and every VM icon changes at once.
  - **It is never automatic.** The app doesn't contact the CDN or any project's site before the click. Continue without a download is fine, and the VMs keep their tiles. The app doesn't ask again.
  - **Users who finished the first run in an older version** see the page once more, because they were never asked.
  - **If a logo fails,** the others are kept. The row names the missing ones in plain words, and the button becomes **Try Again**, which fetches only those.
  - **Preferences › General** has the same row, for later: Download, or Check for Updates and Remove once there are logos. Remove deletes the files, and the tiles come back.
- **Tree guide lines:** dotted lines connect each item to its parent (connection → folder → VM), with an elbow into each child and the line ending at the last child, so it's easy to see what belongs where in deep or long trees.
- **Folders** are user-made groups stored in the VM's `<metadata>` (doc 02, §2). Drag a VM onto a folder to move it. A VM in a folder counts as that folder, and the connection or a VM without a folder takes it out again. Dragging only works within a connection. Right-click a folder for **Power**, **Rename…** and **Ungroup**. The last two are for all of its VMs, also those that a search hides.
- **Several VMs:** Shift selects all VMs in between, and Ctrl adds single ones or takes them out. Both skip every row that is not a VM. The selected VMs are dark blue (`#15539e`), unlike the grey row of the current tab. No tab opens then. Dragging one of them drags all, and right-clicking one gives a menu for all: **Power**, **Group in New Folder…** and **Move to Folder**. Opening a tab ends the selection.
- **Power for several VMs** is a submenu with Start All, Shut Down All, Reboot All, Suspend All to Disk, Force Off All and Force Reset All. Start All also resumes and restores. Each is for those VMs that show and can do it, and grey if there are none. The forceful ones ask once and name the VMs. Messages and errors come once for all.
- **Single click** selects and shows the VM in the current tab if it isn't open elsewhere. **Double click** or **Enter** opens it in its own tab. (Decided: Workstation behaviour.) "The current tab" is one tab for looking around, which the next single click reuses. It never replaces Home or a tab that you opened with a double click.
- **Right-click** on a VM gives the same menu as the header's "⋮" menu (section 4.6), plus Open in New Tab and a **Power** submenu, which a VM's own tab has as buttons. The submenu only has the power actions that fit the state of the VM.

### 2.2 Tabs

There are three kinds of tabs:

1. **Home** (pinned): overview of all connections.
2. **VM tabs**: one per open VM, with the OS logo, name, state dot and close button. Closing a VM tab never stops the VM. Right-clicking the tab gives a **Power** submenu with everything that the power buttons of the header offer, **Settings** and **Snapshots**, above Detach Tab, Close Tab, Close Others and Close All. Home always stays. Tabs with notes that are not saved ask one after the other, and Cancel keeps the rest of them. The entries for a VM act on the VM of that tab, even if another tab is in front.
3. **Object tabs**: Networks, Storage and Host for a connection. One tab per kind per connection, reused if already open.

---

## 3. Screens

### 3.1 Home

![Home, light](mockups/01-home.png)
![Home, dark](mockups/01-home-dark.png)

- **No action tiles once you have VMs.** The VM grid starts right at the top of the tab. Create, Import and Connect stay one click away in the sidebar's "+" menu (and Ctrl+N / Ctrl+O).
- **VM grid** with live thumbnails (`virDomainScreenshot` every few seconds while running, last frame kept when paused, suspended or off). A VM without a frame shows its OS icon or letter tile instead. The state pill sits on the thumbnail. Hover shows a play button on stopped VMs, so starting a VM from Home is one click. A grid/list toggle switches to a dense list with columns (name, state, OS, vCPU, memory, IP, uptime). All cards ask for the same width, whatever the names in them are, because the widest one sets the number of columns. Longer texts end in "…".
- **Host card:** CPU, memory and the default pool's fill level, plus a KVM check. Clicking it opens the Host tab (P2).
- **Recent Activity:** the last few entries of the event log. "Show all" opens the full log (P2).
- **Empty state:** with no VMs at all, Home shows a status page ("No Virtual Machines Yet") with three big action tiles: Create a Virtual Machine (Ctrl+N), Import a VM (Ctrl+O) and Connect to a Host, plus a hint that files can be dropped on the window. The tiles only appear here.

![Home with no VMs](mockups/01b-home-empty.png)

### 3.1b Connection view

![Connection view](mockups/01c-connection-view.png)

Selecting a connection row in the sidebar (for example "This Computer") opens that connection's VMs right away, in a tab like Networks and Storage.

- **All VMs of the connection as thumbnails**, using the same cards as Home. If the connection has folders, the cards are grouped under one heading per folder (with a count and a collapse arrow), followed by "Not in a folder". With no folders, it's one plain grid.
- **The middle column scrolls** to reach the rest of the VMs; the header bar and the right column (this host's CPU/memory/storage and its recent activity) stay in place. The scrollbar is hidden until you scroll (GTK overlay scrolling), then fades out again.
- **No VMs:** the same layout as Home's "No Virtual Machines Yet" screen, but headed with the connection's name and URI (for example "User VMs", `qemu:///session`) so it's clear which connection is empty. It has two tiles, Create a Virtual Machine and Import a VM, both aimed at this connection, plus a one-line note about the connection when useful (for session VMs: no password prompt, no bridged networking).

  ![Empty connection](mockups/01d-connection-empty.png)
- The header shows the connection name and URI, the VM count, a New VM button (creates the VM on this connection), and the grid/list toggle.

### 3.2 VM tab · Console

![Console](mockups/02-vm-console.png)

- The guest screen is centered on a near-black backdrop and **scaled to fit** by default. The scale menu offers Fit, 100%, and "Resize guest to window" (needs vdagent; on by default when the agent is present).
- **Header bar for a VM tab**, left to right:
  - Power: a linked pair. The first button is the primary action for the current state (Start when off, Pause when running, Resume when paused, Restore when suspended). The second is a menu (below).
  - Take Snapshot (Ctrl+M) and Revert to Current Snapshot.
  - **View switcher** in the center: Console, Details, Snapshots (Ctrl+1/2/3).
  - Send Keys menu, USB devices menu (lists host USB devices with checkboxes for redirection), Fullscreen, Settings (opens the hardware editor, Ctrl+D), "⋮" menu (Clone, Export, Rename, Move to Folder, Delete…).
- **Status bar** (console view only): how to capture and release input, guest resolution, device activity icons (disk, CD, network, USB, sound; hover for details, click for a quick menu such as Eject or Disconnect), and the guest agent indicator. In a narrow window, Send Keys, USB devices and Fullscreen move from the header to this bar, and the bar only has icons.
- **Console backend:** every VM uses `spice-gtk` ("Compatible") by default for now, and remote VMs always do. Local VMs can opt into `libmks (Beta)` ("Fast"), which the UI always labels as beta (doc 01). Users can switch in two places:
  - **Preferences › Console** sets the default for all local VMs: Compatible (SPICE), the default, or Fast · libmks (Beta).
  - **VM Settings › Display › Console type** overrides it for one VM (mockup below). It shows the current app default, and it's greyed out for remote VMs, which always use SPICE.

  Turning on libmks (Beta) for one VM adds a D-Bus graphics device next to its SPICE one, so it takes effect the next time the VM starts; the usual amber dot and banner say so. With the default for all VMs, the app adds the device when it next starts the VM. Until a VM has one, its console stays on SPICE. If the SPICE display uses OpenGL, Fast replaces it instead of adding one, because QEMU allows OpenGL for only one display (doc 04 §7.2). After that, switching either way is instant (doc 04 §7.2). When someone uses a feature libmks (Beta) doesn't have on a Fast VM (USB redirection from the console, drag-and-drop files and smartcards, which are all P2), the app doesn't just grey it out: it explains what's missing and offers a one-click **Switch this VM to SPICE** (instant, because the VM keeps its SPICE device).

  ![Console type setting](mockups/06c-console-type.png)
- **Input capture:** without it, the VM gets the mouse and what the user types while the pointer is over the console. When the pointer leaves, typing goes to the app again, to whatever had the focus before. The pointer can leave at any time, and Alt+Tab, Super and the like stay with the desktop. **Ctrl+Alt** gives all input to the VM and takes it back: system shortcuts go to the VM too, and the pointer can't leave the console. Fullscreen does the same by itself, and leaving it goes back to what was before. **Ctrl+G** only locks the pointer inside the console or frees it, with and without the rest. A guest without an absolute pointer can't follow the user's, so there a click locks the mouse. Both shortcuts can be changed in Preferences, and Ctrl+G can be turned off. The status bar hint says what goes to the VM and how to change it, and is green while something is captured. Shortcuts of the app don't fire while the VM gets the keys, except these two and fullscreen. On KDE Plasma, Super or Alt with a mouse button goes to the VM too while it has all input.
- **When the screen has a password**, a form in front of the screen asks for it: the password, Connect, Cancel, and Open Settings, where it can be changed. The cursor is in it already. After a wrong one it says so and asks again. After Cancel, a banner says that the screen needs a password, and its Reconnect button asks again. The app remembers the password until it closes, so it only asks again if the password was changed. It is not a dialog, because the VM can start again while the user does something else.
- **When the VM is paused**, the console area shows its screen without colors and darker, with a "Resume" pill button.
- **While a VM is suspended to the disk**, the console area shows its last frame darker, with "Suspending…" and a progress bar with the percentage of its memory that is saved. It has a spinner instead until libvirt has numbers. The bar stops at 99 % until the VM is off. **While a VM is restored**, it shows "Restoring…" with a spinner, because libvirt has no numbers for that.
- **When the VM is off**, the console area is black, however the VM was turned off, with a large "Start" pill button and a "Start Paused" link (the power menu can also start it with new UEFI settings; the boot menu is a setting of the VM, under Boot, because libvirt can't turn it on for one start). When suspended, the last frame stays, dimmed, because the VM continues from there. The button says "Restore" with "Discard Saved State" below. After a crash, the last frame stays too, because it can show what went wrong, below the title "The Virtual Machine Crashed". A VM that libvirt keeps on after a crash (`<on_crash>preserve</on_crash>`) has the same title and a red "Crashed", but no Start button there. The text says to force it off first, and only Force Off can be used in the power menu. The last frame of a suspended or crashed VM survives closing the tab. For a suspended VM the frame also survives closing the app, as a PNG in `~/.local/state/virtual-commando/screens` that only the user can read. It is deleted when the VM starts, when its saved state is discarded (the background is black then) and when the VM is deleted.
- **Headless VMs** (no graphics device) open on a serial console in a VTE terminal instead (P2).

![Power menu](mockups/02b-power-menu.png)

The power menu groups graceful actions first (Shut Down, Reboot, Suspend to Disk), then forceful ones (Force Off, Force Reset), then submenus for the shutdown method (ACPI, guest agent, …; P3) and start options. Force Off and Force Reset ask for confirmation unless "Don't ask again" was ticked. An answer only counts for the run of the VM that it was asked about, and no longer after the connection was lost, because the VM can start anew unseen then. The question before deleting a VM that is on comes again in that case.

**Force Off and Force Reset work while a VM shuts down or restarts,** because a guest may never react. Force Off also works while the VM starts, pauses or is saved to the disk, where a reset would have to wait. Neither works while the app may be using the VM's files, such as during a rename or a deletion.

**A guest that does not react:** 30 seconds after Shut Down, Reboot, "Shut Down Now" or Apply & Reboot, a popup asks what to do. Nothing is forced without that answer.

- **Force Off**, or **Force Reset** after a Reboot.
- **Keep Waiting** (the default, and what Esc does) asks the guest again, because some miss the first request, and the popup comes back after another 30 seconds.
- **Stop Waiting** leaves the VM on, and cancels an Apply & Reboot.

The popup closes by itself when the guest makes it after all. It waits while another question is open. It comes in the window that the action was started in. If that has closed, it comes in the one with the VM's tab, or else in the main window, and so do errors. If the window closes while the popup is open, the popup moves there too. A VM is not busy while the app waits for a Shut Down or Reboot, and any other power action ends the waiting.

### 3.3 VM tab · Fullscreen

![Fullscreen with hover toolbar](mockups/10-fullscreen-console.png)

- Fullscreen (Ctrl+Alt+Enter, or F11 while the VM doesn't get the keys) hides the whole window. Moving the pointer to the top edge reveals a floating OSD toolbar (libadwaita `osd` style): VM name, pause, power menu, snapshot, send keys, USB, scale, the capture state, and Leave Fullscreen.
- The toolbar hides after 2 s without hover. It also shows itself for a moment when fullscreen starts. It can be pinned in Preferences.
- The Send Keys menu (shown open) has the common combos plus a "Custom Key Combo…" recorder and "Paste Clipboard as Keystrokes" for guests without a clipboard agent.

### 3.4 VM tab · Details

![Details](mockups/03-vm-details.png)
![Details, dark](mockups/03-vm-details-dark.png)

Three columns, collapsing to one column on narrow windows. The Hardware and Performance columns share the space equally next to the fixed-width identity column:

1. **Identity:** live thumbnail (click to open the console), tags/pills (state with uptime, autostart, firmware, user tags), then a boxed list that starts with the **display name** and a **Rename** button, then OS (from libosinfo or the guest agent), IP address with a copy button, guest agent status, and the current snapshot with a "Manage" button. Notes below (the libvirt `<description>`), editable in place. Notes that are not saved keep their tab when the user looks at another VM. Closing the tab or the window, or Escape in the text, asks “Save the Notes?” first.
   The OS row has a **Change Icon** button. It opens a small dialog (the mockup shows a popover) with bundled generic icons, the letter tile, "Choose Image…" (PNG or SVG) and "Use Detected Icon". The choice is saved in the VM's `<metadata>`, so it follows the VM when it's exported or migrated. The same option is in the sidebar's right-click menu.

   ![Change icon](mockups/03b-change-icon.png)

   **Renaming** uses two libvirt fields. The **display name** (`<title>`) is shown everywhere in the app and can change at any time. The **internal name** (`<name>`) is what `virsh` and the files use, and it can only change while the VM is shut off. On a running VM, Rename changes the display name right away, and the row says "Still called *old-name* in other tools until it shuts down". The rest follows at the next shutdown. A temporary VM (one without a stored definition) is gone by then, so only its display name changes, and the dialog says so.

   - If the internal name matched the old display name, it changes with it, and nobody is asked. The same goes for the files of the VM: its disks, the files of its snapshots, and its UEFI settings.
   - If the internal name or some files did not match, the app asks **Rename These Too?** and lists old → new names with a checkbox each. Select All is on top when there are several. The buttons are Rename It or Rename Them, depending on how many are selected, Keep Them, and Cancel. Without a selection, only the last two work. "Do not ask again" is only there for all or none. Preferences → Renaming changes that answer later.
   - Files that something else uses, such as base images, shared disks and the UEFI settings of a copy, are never renamed. Files on another computer are out of reach.
   - Files in a folder that only the administrator can change need the administrator's password.

   **Name rules.** A display name can be any text on one line. The internal name is made from it and follows the portable file names of Unix: only `A–Z a–z 0–9 . _ -`, starting with a letter, at most 64 characters, and unique on that connection. Everything else, such as a space, becomes `_` (*My VM* is `My_VM` for `virsh`). If the name is taken, it gets a number. The dialog shows the internal name as you type.

   ![Rename dialog](mockups/03c-rename-dialog.png)

   When the VM is off, the rename runs as a **background job** in the sidebar's Jobs card. While it runs, the VM is greyed out everywhere with a spinning gear, and it can't be started or edited. If a file can't be moved, all files are moved back, the VM keeps its new name, and the job says what went wrong. (The mockups are older than these rules.)

   ![Rename in progress](mockups/03d-rename-progress.png)

2. **Hardware summary:** one row per device with a one-line summary. Clicking a row opens the hardware editor on that device. "Edit Hardware…" opens it on Overview.
3. **Performance:** CPU, memory, disk I/O and network graphs for the last 60 s, with the current value large on the right. The number below it is the top of the graph. Pointing at a graph shows the values of that moment. If the guest does not report its memory use, the graph shows what the VM takes up on the host and says so. What the host cannot measure, such as the network card of most User VMs, is "Unknown". Clicking a graph opens a bigger version with a time-range picker (P2).

For a VM that is shut off, the performance column is replaced by "Last Run" info (when it stopped, how long it ran) and the storage it uses. libvirt does not remember this, so the app does (`past.rs`). When a VM stops while the app is closed, only the log of QEMU has the time, and the app can read that only for User VMs of this computer. For others, it says "Unknown". Since when a VM runs is always known on this computer, from the process of QEMU.

With less than 900 px, the performance column is below the hardware, and with less than 620 px, there is only one column.

### 3.5 VM tab · Snapshots

![Snapshot manager](mockups/07-snapshot-manager.png)
![Snapshot manager, dark](mockups/07-snapshot-manager-dark.png)

- **Tree view** (default) draws snapshots left to right as thumbnail cards linked by curves, like Workstation's Snapshot Manager. The path from the root to "You are here" is drawn in the accent color; other branches are grey. A List view toggle shows the same data as a sortable table.
- **"You are here"** is a dashed node after the snapshot the VM is currently based on. Reverting to another snapshot moves it there and the next snapshot starts a new branch (doc 02, §7 "Branching snapshots").
- **Side panel** for the selected snapshot: screenshot, name, date, size, pills (with memory / disk-only, internal / external, child count), editable description, and actions: Revert (suggested), Clone to New VM… (linked or full, P2), Export…, Delete… (asks whether to delete just this snapshot or its children too).
- **Unsaved state guard:** if the VM has changed since the last snapshot, Revert asks: "Take a snapshot of the current state first?" with Snapshot and Revert / Revert Without Saving / Cancel.
- Pan with drag, zoom with Ctrl+scroll or the zoom buttons, "Fit" to see the whole tree.

### 3.6 Create VM wizard

![Install source](mockups/04-new-vm-source.png)
![Operating system, Windows](mockups/04b-new-vm-os.png)
![Operating system, Linux without unattended support](mockups/04c-new-vm-os-linux-unsupported.png)
![Operating system, Linux with unattended install](mockups/04d-new-vm-os-linux-unattended.png)
![Resources](mockups/05-new-vm-resources.png)
![Summary](mockups/05b-new-vm-summary.png)

An `AdwDialog` with an `AdwNavigationView` inside, four pages: **Install source → Operating system → Resources → Summary**. A step indicator at the top shows where you are. Back/Next live in the header bar, always in the same place on every page.

1. **Install source:** local ISO, download an OS (P3), cloud image (P2), existing disk image, network install (P2). Picking an ISO runs libosinfo detection right away and shows the result with its recommended resources. "Change" lets you pick the OS by hand if detection fails.
2. **Operating system:** confirms the detected OS (with a dropdown to correct it) and holds the unattended install settings. Windows asks for user, password, computer name, language, keyboard, time zone and an optional product key. Linux asks for user, password, hostname, SSH public key, time zone and keyboard. Whether unattended install is offered comes from libosinfo's install scripts for that exact media: if there's no script (for example a Fedora Workstation **Live** ISO), the whole section is greyed out, the switch is off, and a note explains why and suggests media that does support it (Server/Everything ISO or a cloud image).
3. **Resources:** name, vCPUs, memory (slider plus spin button), disk size and pool, network preset (NAT / Bridged / Host-only / Custom, the Workstation names), firmware, TPM, the Windows-only VirtIO drivers row, and, in its own group at the bottom, the **Customize hardware before install** switch, which opens the full hardware editor before first boot. Defaults come from libosinfo and domain capabilities, so most people just press Next.
4. **Summary:** everything grouped by step with "Edit" buttons back to each page, the same "Customize hardware before install" switch as step 3 in its own group (the two stay in sync), and a "Start the VM and open its console" switch.

**Finish** defines the VM, starts it, and opens its tab on the console.

### 3.7 Hardware editor (VM settings)

![Hardware editor](mockups/06-hardware-editor.png)
![Hardware editor, XML view](mockups/06b-hardware-editor-xml.png)

- A large `AdwDialog` (Ctrl+D). Decided: a dialog rather than a fourth view, so the console stays visible behind it. The left pane lists **Overview, Boot, CPU, Memory**, then every device. "Add Device…" opens a picker grouped by type (Storage, Network, Input, Graphics, Sound, USB/PCI host device, Filesystem, TPM, RNG, Channel, Controller, Other).
- The right pane is an `AdwPreferencesPage`-style form for the selected item: grouped boxed lists, plain-language labels, a subtitle that explains the trade-off ("VirtIO is fastest; SATA needs no drivers"), and an "Advanced" row that expands the rest of the libvirt options for that device.
- A **Settings / XML** toggle in the header switches the right pane between the form and a GtkSourceView XML editor. **This Section / Whole File** chooses between the XML of the selected page and that of the whole VM. The app remembers the choice, and in the whole file it scrolls to the selected page. For the boot order, the section is `<os>` and the devices that a VM can start from, because each device has its own place in the order. The XML view has Edit and Diff modes and validates against the libvirt schema before Apply.
- Overview shows both names with their libvirt field: "Display Name (title)" with a Rename button, then "Internal Name (name)".
- An amber dot marks a changed row, and its tooltip says when the change applies. The help text of the row stays. For a list, it explains the option that is chosen.
- The Details page has a purple dot next to **Edit…** as long as any page in the settings has one.
- A purple dot marks what another program changed, whether the VM is on or off, and also while the app was closed. The dot in the list goes away when its page is opened, and the one of a row with a click on it or when the page is opened again. A new start of the VM ends it too. A device that was added says so on its page, and the overview names those that were removed.
- If another program changed the stored settings of a running VM (`virsh edit`), that waits for the next start like any other change, so the banner shows too. The dot is purple first, and amber after the user has looked.
- If another program changed only the running VM, such as `virsh domif-setlink`, the settings show what the VM runs with, there is no banner, and nothing waits. After the VM was off, the stored value is back. Applying other changes doesn't store it. Changing it back in the settings and applying that changes the running VM. A device that was added or removed that way says so on its page.
- The firmware is BIOS, UEFI, "UEFI · Secure Boot" or "UEFI · No Secure Boot Keys". The last one supports Secure Boot, but starts any system until someone adds keys, so it never gets the name of the third. Kinds that the host has no image for are grey. libvirt only tells since 12.1. With an older one, Apply says what is missing.
- vCPUs and memory have a slider below the number. It ends at what the host has.
- If a VM has NUMA cells, a smaller maximum of vCPUs takes those with the highest numbers out of their cells. While it is not applied, a larger one brings them back to the same cells. New vCPUs go into the first cell, as libvirt does it. With several cells, a row below the numbers says so before anything changes, and that the XML can divide them in another way.
- The maximum memory includes all memory modules, as in libvirt. It cannot go below their size plus 64 MiB, unless the VM had less before.
- A guest can leave vCPUs switched off that it gets while it runs, and libvirt cannot tell without the guest agent. So a row below the number says so and how to turn them on, as soon as more are chosen for a running VM, and until it shuts down. It does not show when the new number waits for the shutdown.
- A new hard disk starts without an image. Its page only has the image row with **Choose…** and the button that removes it. The list of images that opens has **Create New Disk** at the top, above the images that exist. It fills in a name, a storage pool, 20 GiB and qcow2, and the page then shows these with the bus and the advanced settings. Apply creates the image, and from then on the page is the same as for an image that was there before. Create New Disk is grey without a running storage pool that is a folder. Apply with a disk that has no image changes nothing, goes to its page and says what is missing. Choosing works the same for a disk that already has an image, but a CD/DVD drive has no Create New Disk.
- A new image, or another one for a disk, gets `discard='unmap'` if the image is on an SSD of this computer. Disks that a VM already has keep their setting, and the help text says when "unmap" is a good choice.
- Another image format asks first, because it does not convert the image, and the wrong one can destroy data.
- An image that the user chooses gets the format that its name and its content agree on, and a `.vhd` is `vpc`. The app looks at the content only at that moment, only on this computer, and never changes a format by itself later. If they do not agree, or if an ending such as `.img` says nothing and the app may not read the file, it asks. It must not simply trust the content, because a guest can write the header of another format into a raw image and so get at files of the host. The format that the list shows for an image in a storage pool is taken as it is, except for `raw`, which libvirt also says for what it does not recognise, such as a VHD with a fixed size. A VHDX image is refused.
- The list of images marks the one in use and scrolls to it. While it is open, it reads the storage pools again every 3 seconds, because libvirt has no events for new files. A slow pool gets longer breaks. A Refresh button does it at once.
- A value that cannot be changed is grey, also a list with only one option. Its text can still be copied.
- A field with a wrong value blocks Apply and the other pages until it is corrected. When another choice hides the field, its wrong value is forgotten. When another choice makes the value right, it is used.
- A USB controller has a form with its model (USB 3, USB 2 or the default) and, for USB 3, 1 to 15 ports. A USB 2 controller is four devices in libvirt, which the app shows and changes as one.
- A network card lists every connection (NAT, Bridged, Host-only, User mode, Custom). Those that the host has no network for are grey. Networks have their type in front, such as "NAT: default". While the VM runs, the page shows the IP address of that card.
- A display has the console type: SPICE or libmks (Beta), which is only for local VMs. VNC is not offered, because the app has no viewer for it, but a VM that has it keeps it. A SPICE display has a listen type, address, port and password. The address can be that of one interface of the host. libvirt only stores the address, so the app lists the interfaces with theirs, and only for this computer. OpenGL works with libmks (Beta), and with SPICE without an address.
- Changing the console type changes this display. To have both, as the console type above it does, add another one. The clipboard and the sound change with it, and what needs SPICE (USB redirection) goes away with the last SPICE display, because the VM would not start with it. The list of changes never shows the password.
- A sound card has its model and, depending on that, its connections, surround sound or streams. A sound output is what plays the sound on the host: the display (SPICE or libmks (Beta)), PipeWire, PulseAudio, ALSA, JACK, OSS, SDL, a file or nothing. Playing and recording have their own device, latency, buffer and format. With more than one output, each card can choose one. libvirt starts QEMU without `XDG_RUNTIME_DIR`, so QEMU cannot find PulseAudio by itself. Choosing PulseAudio fills in the socket of the user as the server, but only for User VMs on this computer. For others, the user has to enter it. ALSA and SDL have no such setting and are silent when they go through PipeWire or PulseAudio, so their descriptions say to choose those instead.
- A graphics card has its model, screens, resolution at the start and memory. Memory is a list of powers of two, because libvirt rounds to them, and a large resolution raises it. 3D acceleration is grey until a display has OpenGL, and goes off with it, because the VM would not start. A second card has to be VirtIO or QXL, and one of them is the main one.
- A watchdog has its model and what happens when the guest hangs. QEMU has one action for all watchdogs of a VM, so a change applies to all. Models that the chipset cannot have are grey, and the one in the Q35 chipset cannot be removed.
- The memory balloon has its model, returning unused memory, help when memory runs out, and how often the guest reports its memory use. Without a balloon, the Memory page says that the VM always has the maximum.
- The Add Device menu has categories that can be closed. All are open at first. A device that cannot be added is grey, says why, and has no plus sign.
- A mouse, keyboard or tablet has its type and connection. The type can also be a device of the host, with the keys that switch between host and guest. The PS/2 mouse and keyboard of a PC can be neither changed nor removed.
- While a running VM still has another image for a disk, the size and “Grow by” are hidden, because libvirt could only make the old image larger.
- A disk that moves to another bus loses the options that the new bus does not have, such as the I/O thread of a VirtIO disk, because libvirt would refuse all changes. They have no form, but the list of changes shows them.
- **Going back to an old choice before Apply brings back everything that the other choice lost,** in every dropdown, also what has no form. Changes that were made elsewhere meanwhile stay, unless they only fit to the other choice (`go_back` in `diff.rs`).
- A controller shows its disks. SCSI has its model and queues, VirtIO serial its ports, and NVMe its serial number. A controller that something still needs cannot be removed.
- A serial port, parallel port or text console says what it is connected to on the host: a terminal, a file, a socket, the network, a port of the host, or nothing. It can also write everything to a log file. The first console that libvirt adds is only another name for the first serial port, so it follows it. A serial port for firmware messages uses the address `0x402`, where SeaBIOS and OVMF write. The other choice is `0xe9`, QEMU's default, for programs in the guest. The form says that the port stays empty if the firmware is built without messages.
- An emulated TPM can keep its data when the VM is removed, store it in another place, and has its PCR banks, profile and log level. libvirt deletes a folder of its own choice with everything in it, so the name of such a folder must contain “tpm”. Its encryption needs a page for secrets, which comes with P3.
- USB redirection brings one device per entry, through SPICE or the network. Its filter is only in the XML.
- libvirt always adds a sound output and a memory balloon, and a graphics card if there is a display. The last ones cannot be removed, and the page says how to turn them off instead.
- A new disk gets a random serial number, so that the guest can tell its disks apart. For other disks, the row says when none is set, and has a Generate button.
- Changing between BIOS and UEFI asks first when the VM has a disk, because an installed system may not start unless its disk is converted.
- **Apply / Revert** in the header. Changes are batched until Apply, so one Apply can do several hot-plugs and config edits together. When the VM is running, an **Apply & Reboot** button sits next to Apply. It applies everything, shuts the VM down gracefully, waits until the off-line changes are written, then starts the VM again. A guest reboot alone isn't enough, because libvirt only picks up the new config when the QEMU process restarts, so this is a real shutdown and start. The settings close, and the tab of the VM comes to the front with its console. The restart runs as a background job (Jobs card, VM shows a spinning gear). If the guest ignores the shutdown request for 30 seconds, the job asks whether to Force Off or keep waiting (section 3.2). Force Off in the power menu lets the job go on with the start. Force Reset cancels it, because the VM stays on with its old settings. A temporary VM has no Apply & Reboot, because it is gone with all of its settings once it shuts down. In a narrow window, the Settings / XML toggle, Revert and Apply & Reboot move to a bar at the bottom.
- **Live vs. on next boot:** every changed row gets an amber dot. If any change can't be applied live, an amber banner says so and offers "Shut Down Now". The banner is always one line: with one pending change it names it ("Cache mode will change after the VM shuts down"); with more it gives a count ("4 changes will apply after it shuts down") and a **Review** button. Review opens a popover listing every waiting change grouped by device, each with its old → new value and an undo button, a "Go to" link per device, and "Undo All". The list scrolls if it's long, so the banner never grows.

  ![Pending changes](mockups/06d-pending-changes.png)
 Devices with pending changes get an amber dot in the left list too. (Internally this maps to `VIR_DOMAIN_AFFECT_LIVE | VIR_DOMAIN_AFFECT_CONFIG`.)
- Removing a device asks "Remove from the running VM now, or after shutdown?" when hot-unplug is possible. For a temporary VM there is no "after shutdown", so the device goes with Apply.

### 3.8 Virtual networks

![Virtual networks](mockups/08-virtual-networks.png)

- Opens as a tab from the sidebar's "Networks" row. This is our version of Workstation's Virtual Network Editor: one table of all networks with mode, bridge device, subnet, DHCP, autostart switch, and start/stop. A click on a column header sorts by it, and a right-click on a row shows the same menu as its "⋮" button. "Add Network" is above the table.
- One network is always selected, and the bottom of the page lists the VMs that use it and whether they are connected now.
- **Clone…** opens the settings of a copy with a free name and subnet. The copy is only made with "Create", because libvirt can't rename a network later. The settings of an existing network show its name in grey, like everything else that can only be read.
- In this table and in the one of the volumes, the line between two columns can be dragged, and a right-click on a header has a menu that shows and hides columns, and resets them. The name takes over the space of a hidden column. The app remembers both.
- The gear button, "Settings…" in the menu, or a double-click opens the network's settings in a dialog that works like the one of a VM (section 3.7): Overview, IPv4, IPv6, DHCP, DNS and Port Forwarding (P3) on the left, and the XML of the whole network behind a switch. The DHCP page shows the address range, static leases, and the live lease table matched to VM names (doc 02, §11).
- "Add Network" opens a short dialog that starts from the Workstation-style presets (NAT, Host-only, Bridged, Routed, Open) and fills sensible defaults (next free `192.168.x.0/24`, DHCP on). So far it has NAT and isolated networks.
- Nothing changes until Apply. A running network takes over DHCP changes right away, and the rest waits for a restart: an amber bar counts these changes, "Review" lists them with their old and new values and undoes each one or all, and "Restart Now" or "Apply & Restart" restarts the network. A network with waiting changes has a warning icon in the table.

### 3.9 Storage

![Storage](mockups/09-storage.png)

- Pools on the left with capacity bars (amber above 60%, red above 85%). Volumes of the selected pool on the right: name, **Type**, format, capacity, on-disk size and **Used by**. Type says what the file is, each with its own icon: Disk, Base image (a read-only backing file for linked clones), Snapshot disk (an external snapshot overlay), Snapshot memory, Saved state (a suspended VM's memory), NVRAM, TPM state, ISO image, Cloud-init seed, or Unknown. The app works this out from the VM and snapshot XML that reference each file, and from the backing chain.
- Volumes used by nothing get a "Not used by any VM" pill, except for ISO images, cloud-init seeds and unknown files, because being unused says nothing about them. **Clean Up Unused…** lists them with checkboxes and their sizes before deleting anything (doc 02, §13 "orphan volumes").
- Each volume has a "⋮" menu with Resize, Clone, Move to Another Pool, Show XML, Wipe and Delete, which a right-click on its row shows too. A volume with a backing file in the same pool is below that one, which can hide all that are based on it, and sorting keeps them together. New Volume is above the table, and a click on a column header sorts by it.
- New Volume has the name, format and size, and under Advanced a backing file (qcow2 only) and "Allocate the entire volume now", which starts on for raw and off for qcow2.
- **Move to Another Pool…** moves the file with everything in it, and gives the VMs, their snapshots and the images based on it the new path. All of these VMs have to be off. If something goes wrong, the file goes back. It needs the administrator's password if the user may not write to the folders.
- Upload… (P2), and the pool's own actions (start, stop, refresh, autostart, delete) in the header "⋮" menu.

### 3.10 Import wizard

![Import](mockups/12-import-wizard.png)

- Started by Ctrl+O, the Home tile, or dropping a file on the window. After picking a file, the wizard shows what it found (OS, source product, manifest check), asks for name and pool, and offers virt-v2v conversion when it's installed.
- **Hardware Mapping** table: each source device and what it becomes, with a warning icon where something can't be carried over (for example vTPM keys). Every line has an edit button, and the full hardware editor is available after import.
- Import runs as a background job shown in the sidebar Jobs card, and the new VM appears in the library greyed out with a progress ring until it's done.

The **Export wizard** mirrors it: format (native bundle, OVA, OVF, disk only, XML only), destination, compression, include/flatten snapshots, then a summary.

### 3.11 First run

![First run](mockups/11-first-run.png)

Shown on first launch, and again whenever a required check fails. Each check is a row with a status icon and, where possible, a one-click fix: adding the user to the `libvirt` group through polkit, enabling `virtqemud.socket`, or installing optional tools like virt-v2v (through PackageKit). The last row, "OS logos", isn't a check: it asks the user to download the logos with one click (section 2.1). "Continue" is always allowed; the app works with reduced function and repeats the warnings in context.

---

### 3.12 Preferences

Opened from the main menu or Ctrl+,. It's a dialog (`AdwPreferencesDialog`) with four pages in a view switcher across the top. Every setting applies straight away, so there's no Apply button.

- **General:** a row that opens the Logs page, style (System, Light or Dark), "Use system title bar", the order of Ctrl+Tab (most recent tab first by default, or from left to right), OS logos (Download, or once downloaded, the status, Check for Updates and Remove), startup behaviour (reopen tabs, auto-connect saved connections, keep running in the background), a switch for system notifications, and **Ask Before** switches for forcing off, reverting a snapshot, discarding a saved state, and closing with jobs running. Deleting a VM or storage always asks and has no switch.
- **Console:** the default console type (Compatible/SPICE, the default, or Fast · libmks (Beta), with the per-VM override and remote rule explained underneath). Input capture has the shortcut to **capture and release all input** (Ctrl+Alt), the one to **lock and free the mouse** (Ctrl+G), and "Send system shortcuts to the VM". Clicking a shortcut records a new one, and a button turns the mouse lock off. The other one can't be turned off, or nobody could leave the console. Display has default scaling, resize-guest-with-window, and pinning the fullscreen toolbar.
- **New VMs:** the wizard's defaults (connection, storage pool, network, firmware, disk format), the unattended-install username and "copy time zone and keyboard layout", and where downloaded ISOs go.
- **Monitoring:** the stats polling interval, which stats to collect, and thumbnail refresh rate (with a pause for remote connections, M10). How much history the Performance graphs keep comes with the bigger graph (P2), because the small ones always show 60 s.

![Preferences, General](mockups/13-preferences-general.png)
![Preferences, Console](mockups/13b-preferences-console.png)
![Preferences, New VMs](mockups/13c-preferences-new-vms.png)
![Preferences, Monitoring](mockups/13d-preferences-monitoring.png)

### 3.13 Logs

A tab with what the user did, what followed from it and what went wrong, opened from the main menu. Error dialogs show the steps before the error, and Save Report writes a file for a bug report. See [07 · Logging](07-logging.md), sections 5 and 6.

![Logs](mockups/14-logs.png)

### 3.14 Credits

Credits everything by others that the project uses. A dialog, opened with **Credits** in the main menu, just above About. It's a dialog of our own, because `AdwAboutDialog` has no search and shows all license texts on one long page.

![Credits](mockups/15-credits.png)

- **Groups:** Libraries (GTK, libadwaita, libvirt, …), Rust crates, Programs (what the app runs or talks to, such as QEMU and `xmllint`), Artwork (Dashboard Icons, Adwaita icons, …) and Build tools (Meson, Blueprint, …).
- **Each row** has the name, what the app uses it for, and its license. It opens a page with the version if it is known, the copyright notice, the full license text and a link to the project's site.
- **Search** covers names and licenses.
- **OS logos:** a note under Artwork says that the logos are trademarks of their owners, only identify each OS, and don't mean that anyone endorses the app.
- **It works offline.** All texts are part of the app.

---

## 4. Key flows

### 4.1 First VM in under a minute
Home → **Create a Virtual Machine** → pick ISO (OS detected) → Next → Next (defaults) → **Create** → tab opens on the console with the installer booting.

### 4.2 Snapshot, experiment, go back
In the VM tab press **Ctrl+M** → name it → experiment → **Snapshots** view → select the snapshot → **Revert**. Taking a new snapshot after that starts a branch; the old branch stays in the tree.

### 4.3 Change hardware on a running VM
**Ctrl+D** → pick a device → change it → amber dots and banner show what's live and what waits → **Apply** → hot-pluggable changes apply now; the rest apply at next shutdown and the Details view shows a "Pending changes" pill until then.

### 4.4 Move a VM from VMware
Drag an `.ova` onto the window → Import wizard → check the hardware mapping → **Import** → job runs in the sidebar → VM appears in the library → first boot opens its console.

### 4.5 Delete a VM
"⋮" → **Delete…** → `AdwAlertDialog` listing every file that will be removed, also the images of its snapshots, the images below its disks and the saved memory of snapshots, each with a checkbox (disks ticked unless shared with other VMs or used as a backing file, or if that can't be told, NVRAM and TPM state ticked unless another VM uses them; a TPM folder that the user chose goes as a whole, so the dialog says so and doesn't tick it if other files are in it or the app can't tell; an image below the disks that no snapshot knows may be a base image for others, and a disk that only the snapshots still have may have been removed to keep it, so neither is ticked; an image can only be ticked together with all images in the list that are based on it) and total size → **Delete** (destructive). Running VMs must be forced off first, and the dialog says so. If a new name waited for that, the list only shows once the files have their new names.

### 4.6 VM context menu (right-click / "⋮")
The "⋮" menu leaves out Open in New Tab and the power actions, because the header has them already.

Open in New Tab · Open in New Window (P2) · Power (submenu: Start / Shut Down / …) · Take Snapshot · Settings · Change Icon… · Clone… · Export… · Move to Folder · Rename · Copy XML (P3) · Show Logs · Delete…

---

## 5. Feedback, errors and confirmations

| Situation | Pattern |
|---|---|
| Action finished quickly (VM started, snapshot taken) | `AdwToast` with Undo where possible (for example "Snapshot deleted · Undo" within 5 s before it's really deleted). |
| Long operation (clone, export, block copy, backup) | Job in the sidebar Jobs card, desktop notification when done if the window isn't focused, unless the user turned system notifications off. |
| Any error | `AdwAlertDialog` that says in plain words what is wrong and what to do about it, with a button that leads there ("Fix…" or "Open Settings"). The text of libvirt or QEMU is in a "Details" section that is closed at first, and "Copy Details" copies it. From M5.5 on, that section also has the last steps before the error. For example: "The display listens on 192.0.2.77, but this computer no longer has that address. Choose the interface again, or another address." |
| Change that needs a restart | Amber banner in the editor, "Pending changes" pill on the VM. |
| Destructive action | `AdwAlertDialog` with a destructive button whose label names the action ("Delete VM and 2 Disks"), never just "OK". |
| Connection lost | Connection row turns red; open tabs of that connection show a banner with "Reconnect". Consoles freeze on the last frame rather than going blank. |

---

## 6. Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Ctrl+N | New VM |
| Ctrl+O | Import |
| Ctrl+F | Search library |
| Ctrl+B | Start / Resume / Restore |
| Ctrl+Shift+P | Pause |
| Ctrl+Shift+Q | Shut down |
| Ctrl+Shift+R | Reboot |
| Ctrl+Shift+S | Suspend to disk |
| Ctrl+M | Take snapshot |
| Ctrl+D | Hardware editor |
| Ctrl+1 / 2 / 3 | Console / Details / Snapshots |
| Ctrl+Alt | Capture and release all input (configurable) |
| Ctrl+G | Lock the mouse inside the console and free it (configurable) |
| Ctrl+Alt+Enter, F11 | Fullscreen |
| Ctrl+W | Close tab (VM keeps running) |
| Ctrl+PgUp / PgDn | Previous / next tab |
| Ctrl+Tab | The tab that was used last. While Ctrl is held, each Tab goes one further back, and Shift the other way. A setting makes it go through the tabs from left to right instead. |
| Alt+Home | Go to Home |
| F9 | Show or hide the sidebar |
| Ctrl+Shift+L | Logs |
| Ctrl+? | Keyboard shortcuts window |
| Ctrl+, | Preferences |

Where it makes sense these match VMware Workstation (Ctrl+B, Ctrl+M, Ctrl+D, Ctrl+G, Ctrl+Alt+Enter), so people switching over keep their habits.

---

## 7. Adaptive layout, dark mode and accessibility

- **Widths:** above 1200 px everything is as shown. Between 900 and 1200 px the Details view drops to two columns and the Snapshots side panel becomes a bottom sheet. Below 900 px the sidebar becomes an overlay with a toggle button in the header, and the view switcher moves to a bottom `AdwViewSwitcherBar`.
- **Below 450 px,** the header has to fit into the smallest window (360 px) next to three window buttons. The title of a VM tab goes, because the tab has the name too. In a detached window, which has no tab bar for a single tab, the title stays, and VM Settings and Move Back to Main Window are only in the "⋮" menu. On the Logs page, the title goes and Save Report moves into the menu. No action may be lost.
- **Dark mode** follows the system style (`AdwStyleManager`), with an override in Preferences. The console backdrop is always near-black. All colors come from libadwaita named colors, so the user's accent color is respected; state colors use the libadwaita success/warning/error colors.
- **Accessibility:** every icon-only button has a tooltip and an accessible label; state is never shown by color alone (dots come with text in rows, pills have words); the snapshot tree is keyboard navigable (arrow keys move between nodes, Enter reverts after confirmation) and has the List view as a fully accessible alternative.

### 7.1 Working on any desktop

The goal is that the app works the same on every Linux desktop, not that it follows one desktop's style guide. Concretely:

| Area | Rule |
|---|---|
| Window buttons | Follow the desktop's button layout setting (`gtk-decoration-layout`, which KDE, Xfce and Cinnamon set), so minimize and maximize appear where that desktop puts them. The mockups show GNOME's close-only default. Offer a "Use system title bar" option in Preferences for desktops and tiling WMs that prefer server-side decorations. Dialogs stay inside the main window either way, so it is always an `AdwApplicationWindow`. |
| Menus | Every action is reachable from a visible menu or button, not only from gestures, hover, or hidden shortcuts. Right-click menus exist everywhere a Windows or KDE user would expect them. |
| Running in the background | Use the XDG Background portal and a StatusNotifierItem tray icon (P2) where the desktop has a tray (KDE, Xfce, Cinnamon, most WMs). On desktops without one, the app keeps running and shows a notification instead. No GNOME Shell extension needed. |
| Files, notifications, auth | Use XDG portals for file choosers and notifications and polkit for privilege prompts, so each desktop shows its own native dialogs. |
| Theme | We keep libadwaita's own look everywhere and spend no effort matching other desktops' themes. The app ignores `GTK_THEME`, which would leave out libadwaita's style, and always uses the Adwaita icons, because other icon themes lack some of them. Light/dark follows the system color-scheme preference through the portal, which KDE also publishes. |
| Fonts and scaling | Use the desktop's font and scaling settings; no hard-coded font sizes in the design. |
| Keyboard shortcuts | Avoid combos commonly taken by desktops or WMs (for example Super+…, Ctrl+Alt+arrows, Alt+F-keys). All app shortcuts are rebindable, and the console's capture/release keys are configurable. |
| Testing | Day-to-day testing on KDE Plasma (Wayland) and Niri (Wayland tiling). Other desktops and X11 are tested on a best-effort basis, for example in a VM, and bugs reported from them are fixed. |

**Look on other desktops.** Decided: keep libadwaita's look on every desktop. No work goes into theme matching; the effort goes into making the UI useful.

---

## 8. libadwaita widget map

| UI element | Widget |
|---|---|
| Window and sidebar | `AdwApplicationWindow`, `AdwOverlaySplitView`, `AdwToolbarView` |
| Library tree | `GtkListView` + `GtkTreeListModel` + `GtkTreeExpander` |
| VM tabs | `AdwTabView`, `AdwTabBar`, `AdwTabOverview` (Ctrl+Shift+O to see all tabs as thumbnails) |
| Console / Details / Snapshots switch | `AdwViewStack` + `AdwViewSwitcher` (bar on narrow widths) |
| Console | `spice-gtk` by default; `libmks (Beta)` as an opt-in for local connections (doc 01) |
| Forms | `AdwPreferencesGroup`, `AdwActionRow`, `AdwSwitchRow`, `AdwSpinRow`, `AdwComboRow`, `AdwEntryRow`, `AdwExpanderRow` |
| Wizards and editors | `AdwDialog` + `AdwNavigationView` |
| XML editor | `GtkSourceView 5` with XML language, diff via our own line diff |
| Tables (networks, volumes, leases) | `GtkColumnView` |
| Banners, toasts, alerts | `AdwBanner`, `AdwToastOverlay`, `AdwAlertDialog` |
| Status pages | `AdwStatusPage` |
| Graphs and snapshot tree | Custom widgets drawing with `GtkSnapshot` |
| Terminal consoles | VTE (GTK4) |

---

## 9. Not mocked yet

These screens follow the same patterns and will get mockups when we reach their phase:

- Add Connection dialog (SSH host, user, URI preview; advanced transports)
- Host tab: host overview, capabilities browser, node devices with VFIO detach (P2/P3)
- Clone dialog (full vs. linked), Export wizard pages
- Migration dialog (P2)
- Backup and checkpoints, Event log (P2/P3)
- Narrow / mobile-width layouts

The Delete dialog and the Jobs popover were built in M5 without a mockup.

## 10. Open questions


None right now.
