# Virtual Commando · 07 · Logging (milestone M5.5)

**Status:** Built (2026-12-24). What section 13 lists is not checked yet.
**Date:** 2026-12-24
**Depends on:** [03 · UX design](03-ux-design.md), [04 · Architecture](04-architecture.md), [06 · Phase 1 roadmap](06-P1-roadmap.md)

When something goes wrong, the log has to answer two questions without a debugger or a second try: **what went wrong**, and **which steps led to it**. This document plans the milestone that makes it do so. It runs before M6, so that the console and everything after it are built with logging in place.

It is called **M5.5** because M0 to M13 are taken and other docs refer to them.

---

## 0. The short version

- **Every step gets a number.** A step is something the user did, such as Start or Apply. Everything the app does because of it carries that number, down to the libvirt call and the error.
- **The log is always on and kept on disk,** for the last 10 runs of the app, up to about 100 MB in total. A run is kept whole.
- **Side steps** (`#2.1`, `#2.2`) are the actions that one step performs at once, such as the changes of an Apply.
- **A Logs page,** opened from the main menu, shows the steps as a list. Each opens to show its technical lines.
- **Error dialogs show the steps before the error.**
- **Save Report** writes everything of one session into one text file for a bug report, with private details replaced by stand-ins that keep the type.
- **QEMU's own log** appears at the place where it belongs. For a system VM there is a placeholder, which the administrator's password replaces with the text.
- **Crashes leave a trace.** The app says at the next start that it did not close properly, and leads to that log.

## 1. What there was before

| Part | State | Problem |
|---|---|---|
| `vc-app/src/logging.rs` | `tracing` to the terminal, or to the journal without one | Nothing in the app shows it. A report means knowing `journalctl`. |
| Default filter | `warn,virtual_commando=info` | Little is logged at `info`: the start of the app and each connection. |
| User actions | Not logged | An error has no history. |
| libvirt calls | Only some failures are logged | No record of what was called, for which VM, or how long it took. |
| `WorkerPool::run`, `job::spawn` | Turn a panic into "a libvirt call panicked" | The message and the place of the panic only go to stderr. |
| Errors that libvirt reports | libvirt prints them to stderr by itself | They are not in our log format, and not next to the call that failed. |
| GTK and GLib warnings | Go to stderr or the journal by themselves | Same. |
| `ActivityLog` | The last 100 changes, in memory | Gone when the app closes, and has no errors. |

## 2. What is logged

### 2.1 Steps

A step is one deliberate action of the user. It gets the next number of this run (`#1`, `#2`, …).

| Area | Steps |
|---|---|
| VMs | Every `vm.…` action: start, pause, shut down, reboot, save, force off, force reset, discard, rename, delete, move to folder, change icon |
| New VM | Wizard opened, page shown, image chosen, Create (one line with all choices, also of Customize), a folder opened for QEMU |
| Several VMs | Every `vms.…` action: start, shut down, reboot, save, force off, force reset, move to folder. Of a folder also `folder.…`: rename, ungroup |
| Console | Capturing and releasing the input (a state change, not a step), Send Keys (a custom combination without its keys), Paste Clipboard as Keystrokes (only how many characters), Reconnect, answering the question for the password of the screen (Connect or Cancel, never the password), fullscreen, and what is clicked in the status bar and the USB menu |
| Settings editor | Opened, device added or removed, Apply (one line for each change), Apply & Reboot, undo of a pending change, XML edited (that it was, not the XML) |
| Questions | Which dialog was answered and how, such as "Force Off?" → Cancel. Also the one about a guest that does not react |
| Navigation | Tab opened or closed, all or all other tabs closed, view switched, first-run check opened, Credits opened, and a project or its website opened there |
| Connections | Reconnect |
| OS logos | Download, Try Again, Check for Updates, Remove |
| Preferences | Opened. Each changed setting, with its key, old and new value. |
| Jobs | Cancel |

**Side steps** are a group of actions that are performed at once, because of one click. They are numbered `#2.1`, `#2.2` and so on. Things that the user does one after the other are steps of their own, even in the same dialog.

| Step | Its side steps |
|---|---|
| Apply | Each changed setting |
| Apply & Reboot | Each changed setting, then shut down, wait, start |
| Delete | The VM, and each file |
| A changed preference that does more than one thing | Each of them, such as saving the setting and switching the style |
| An action for several VMs | Each VM |
| Force Off with "Don't ask again" | Saving the setting, forcing off |
| Download of the OS logos | Each logo, with its address and result |
| Rename and other jobs with a plan | Each step of the plan |

- A side step logs its own result if it has one. When one fails, it is clear which part it was, and the step counts as failed.
- Changes that are stored together have no result of their own. It is logged once, with the number of the step. A hot-plug has one, because each device is plugged in by itself.
- A preference that is changed outside the app, such as with `gsettings`, has no step.
- There is only one level. What follows from a side step carries its number (`#2.1`), and what belongs to the whole step carries `#2`.
- A step that does only one thing has none.

Not a step: moving the pointer, typing in a search field, selecting a row, resizing.

`vm_actions::add` and `VcMainView::set_up_actions` are where nearly all actions are registered, so logging there covers actions added later too.

### 2.2 What follows from a step

- **Provider calls:** name, VM, duration, result. Changes at `info`, reads at `debug`. Anything over 5 s adds a `warn`.
- **Jobs:** start, each step of the plan, end, and why it ended.
- **Other programs** (`pkexec`, `sh`, `qemu-img`, `xmllint`): program, arguments, exit code, duration, stderr.
- **Errors:** kind, the summary the user saw, the provider's message, source and code, and the fix that was offered.
  The record `error shown` has the heading of the dialog, and below it the plain text that the user read, then what the provider said. So a report shows when an explanation was wrong.

### 2.3 What happens by itself

- The start of the app: version, process ID (to find the system's crash report), distribution, kernel, desktop, Wayland or X11, GTK, libadwaita and libvirt versions, language.
- Each connection: libvirt and QEMU version, `Capabilities`, number of VMs. Lost connections and each retry.
- VM state changes with libvirt's reason (`shut off: destroyed`), saved states that appear or go away, VMs added and removed.
- GTK, GLib and libvirt's own messages.
- Panics, with place and backtrace.
- The end of the app, and what ended it. If the session before it has no proper end, that too, with its file and the time of its last entry.

### 2.4 What is never logged

- **Passwords and secrets.** `Secret` already hides itself. The change list of the editor already leaves out display passwords.
- **Whole XML definitions.** They are read with `VIR_DOMAIN_XML_SECURE` and can hold passwords.
- **What the user types into a VM, the clipboard and the screen** (from M6 on).
- **Notes and descriptions of a VM.** Only that they changed.
- **Environment variables and the command lines of other processes.**
- **What a VM gives to its guest at the start:** the kernel arguments, the OEM strings of SMBIOS and the texts of `fw_cfg`. They can hold passwords. When QEMU's log is copied, they are replaced with `(left out)` (`without_secrets` in `qemu_log.rs`), and the change list of the editor only says that they changed, as it does for arguments and variables that are passed to QEMU. The values of those are left out of QEMU's log too. The log does not show which arguments are from the user, so if libvirt says that there are some (`tainted: custom-argv`), the values of all arguments after `-nodefaults` are left out. Those for the machine, the processor and the memory come before it and stay.

There is one deliberate exception, and it is not in the log: the memory dump of a crash (section 6.1). It has everything that was in the app's memory, so it can hold all of the above. It is only saved when the user chooses it for that report.

The file on disk does hold names of VMs, paths and addresses, because the log is useless to its owner without them. They are replaced when a report is saved (section 6).

### 2.5 Levels

| Level | Use |
|---|---|
| `error` | Something the user asked for failed, a job failed, or a bug in the app |
| `warn` | It went on, but not as it should have |
| `info` | Steps, state changes, changes made to a VM, connections |
| `debug` | Reads, durations, subprocess output |
| `trace` | Every libvirt event, polling, coalescing |

Polling (host load, IP addresses, storage pools, saved states) logs at `trace`. If it fails, it logs one `warn` when it starts to fail and one `info` when it works again, not one each time. What libvirt says by itself during a poll is also logged at `trace`, because it repeats with every poll, such as that the guest agent is not connected.

**Log messages are in English and not translated,** so that whoever fixes the bug can read and search them. This is an exception to "make every user-visible string translatable". The titles of steps on the Logs page are translated (section 5).

## 3. How a step is followed

A step is a `tracing` span named `step`, with the fields `n`, `action` (such as `vm.start`) and `vm`. A side step is a span named `part` inside it, with the field `n`. `tracing` adds the open spans to every event, so code below the step doesn't need to know about it.

Spans don't cross threads and awaits by themselves. Three places take care of that, and all other code goes through them:

| Place | Change |
|---|---|
| `WorkerPool::run` | Takes `Span::current()` when the call is queued and enters it on the worker. Gets a `name` argument, and logs duration and result. |
| `job::spawn` and `job::channel` | Same for the job thread. `JobContext` logs plan, steps and end. |
| `steps.rs` in `vc-app` | `Step::new(action, N_("Title"))` with `.vm()`, `.target()`, `.answer()` and `.count()`, then `.run(…)`, which logs the step and runs the closure in its span. `steps::spawn` replaces `glib::spawn_future_local` and polls the future in the current span. `steps::part` is a side step, `steps::on_answer` makes each answer to a dialog a step. |

- **Never hold an entered span across an `.await`.** It would mark unrelated work. Use `Instrument`.
- **libvirt events have no step.** libvirt doesn't say which call caused one, so they are logged with the VM and "reported by libvirt". The time and the VM put them next to the step.
- **The step of an error is the span it is shown in.** The error dialog reads the number from `Span::current()`, so a `VcError` doesn't have to carry it.
- **A failed step has a record at `error`** with its number. The Logs page, the error dialog and the report derive Done, Failed or Not finished from the records alone, so they also work for the files of earlier runs.

## 4. The file

### 4.1 Place and size

- `$XDG_STATE_HOME/virtual-commando/logs/`, so usually `~/.local/state/…`. Folder `0700`, files `0600`.
- One file per run, named after its start: `2026-12-24T21-02-11Z.log`.
- **A run is never cut,** so that a report of it is complete (the owner decided this, 2026-12-24).
- **Limits:** 10 runs and 100 MB for all of them together, with the unlocked logs of QEMU (7.3). When there is more, the oldest runs are deleted whole, at the start and while the app runs. Polling only logs at `trace`, so a normal run stays far below that.
- **If a single run reaches 100 MB,** which takes Detailed Logging for a long time or a bug, it stops writing `debug` and `trace`. Steps, changes and problems go on, and so do new records that describe the session (4.3). A line says so, and the Logs page and the report repeat it.
- Files are deleted on the log thread.
- If the folder can't be written, or the disk is full, the app goes on without the file. The Logs page says so.

`tracing-appender` was considered. It rotates by time only, and has no size limit. The writer is small enough to have our own, and adds no dependency.

### 4.2 Format

Plain text that a person can read, and that we can read back for the Logs page. One format serves the file, the page and the report.

```
2026-12-24T20:05:30.114Z INFO  #3 step: Apply changes action=vm.apply vm=win11-dev count=2
2026-12-24T20:05:30.114Z INFO  #3.1 editor: change vm=win11-dev device="Network card 1" setting=network old=lan-bridge new=default names="net:lan-bridge\nnet:default"
2026-12-24T20:05:30.114Z INFO  #3.2 editor: change vm=win11-dev device=Memory setting=size old="8 GiB" new="12 GiB" names=""
2026-12-24T20:05:30.301Z INFO  #3 libvirt: call finished name=define vm=win11-dev ms=187
2026-12-24T20:05:41.020Z INFO  #4 step: Start action=vm.start vm=win11-dev
2026-12-24T20:05:41.020Z DEBUG #4 libvirt: call name=start vm=win11-dev
2026-12-24T20:05:41.433Z ERROR #4 libvirt: call failed name=start ms=413 kind=InvalidState
    source="libvirt: Network Driver" code="55 VIR_ERR_OPERATION_INVALID"
    Requested operation is not valid: network 'default' is not active
```

- Time in UTC, level, step (`-` without one), area, message, fields. Values with spaces are quoted.
- Further lines are indented by four spaces. A line break inside a value can therefore never look like a new entry.
- VMs are logged with `VmId` and name. The example leaves the ID out.

### 4.3 Writing

- Records go through a channel to one thread, `vc-log`, which writes and flushes. The GTK thread never waits for the disk.
- The channel holds 10,000 records. If it is full, records are dropped and counted, and the count is logged.
- The newest 5,000 records also stay in memory. The Logs page reads those. The file is only opened in `startup`, so that a second launch, which only wakes the first one, doesn't leave a file behind.
- `panic::set_hook` logs message, place, thread and backtrace, then waits up to 1 s for the writer.
- **Descriptions of the session** (`DESCRIPTIONS` in `file.rs`) say what it runs on and what names are of: `started`, `checked`, `connected`, `VM found`, `VM names`, `network found` and so on. Most come only once, and a report needs them to hide names. The log thread keeps each different one. Delete Logs… empties the file and puts them back, with their old times. A run that has reached the limit still gets new ones. They also stay in memory when they are older than the newest 5,000 records, because a report is made from the memory when there is no file. If the disk was full, the missing ones are written as soon as writing works again.

### 4.4 Terminal, journal and level

- The terminal and the journal stay as they are, with `RUST_LOG`. Each output gets its own filter, so `RUST_LOG=error` doesn't make the file useless.
- The file has `debug` for our crates and `warn` for the rest.
- **Detailed Logging** in the menu of the Logs page raises our crates to `trace`, for bugs that need it. It is a GSettings key (`detailed-logging`) and survives a restart, because some bugs happen at the start. While it is on, the page shows a banner with Turn Off.

### 4.5 A run that did not end properly

The last line of a file is `session ended`. If the newest older file lacks it, the app shows a toast after the start: "Virtual Commando did not close properly last time", with **Show Log**.

This also covers crashes in C libraries, which no panic hook sees. Everything written before such a crash is still in the file, and a report has what systemd knows about it (section 6.1).

**The new session logs it as well,** as a warning with the file of the bad run and the time of its last entry. A report says in the line "End of the session" at its top how the session ended: with the text of its last line, that it was still running, or that it did not end properly. `end_of` in `logging/file.rs` tells the three apart.

**Logging out is a proper end.** It can reach the app in two ways:

- **A signal comes first** (`SIGTERM`, `SIGHUP`). A handler quits normally: `session ended by=SIGTERM`.
- **The compositor or X server goes away first.** GTK then logs a message and calls `_exit(1)`, so nothing else of the app runs. The GLib writer recognises these messages (`logging/display.rs`) and writes the last line itself: `session ended by=compositor reason="Lost connection to Wayland compositor."`, or `by="X server"`. It waits up to 1 s for the file. A compositor that crashed looks the same. That isn't the app's fault either, so there is no toast.

**When the compositor throws the app out,** because of a protocol error, the run has no proper end. GTK often uses the same message for that. So before the app writes the last line, it reads what the compositor sent last (`unread_protocol_error` in `vc-console`). The error is logged with GTK's message, both at `error`, and the file is written before the app ends. An X error that ends the app is handled in the same way.

## 5. The Logs page

![Logs](mockups/14-logs.png)
![Logs, dark](mockups/14-logs-dark.png)

A tab like Networks and Storage. There are five ways to it:

| From | Leads to |
|---|---|
| Main menu (☰ at the top of the sidebar) → **Logs**, or Ctrl+Shift+L | The steps of this run |
| "⋮" menu or right-click on a VM → **Show Logs** | The same, filtered to that VM |
| Error dialog → Details → **Show in Logs** | The step that failed |
| Toast after a run that did not end properly → **Show Log** | That run |
| Preferences › General → **Logs** | The steps of this run |

![Logs in the main menu](mockups/14d-open-logs.png)

- **Three views:** *Steps* (default) has steps, state changes and problems. *Problems* has only warnings and errors. *Everything* is every line in order.
- **A step opens** to show its side steps and technical lines. Steps that failed are open from the start, and red with the word "Failed".
- **Filters:** by VM and by text. The search covers the closed lines too.
- **Earlier runs** are in the dropdown on the left. A run that didn't end properly is marked there.
- **New lines appear at the bottom,** and the page follows them unless the user has scrolled up.
- **Right-click or Ctrl+C** copies the chosen lines as they are in the file.
- **Menu:** Detailed Logging, Open Log Folder, Delete Logs… (what stays is in 4.3), and Save Report where the window is too narrow for its button.
- Times are in the user's time zone.
- The English title in the file is also the key of its translation, so an unknown one, from another version, is shown as it is. `action` only picks the icon.
- It is a `GtkListView`, with files read and parsed on a worker thread, because "Everything" can have tens of thousands of rows.

### Error dialogs

![An error with the steps before it](mockups/14b-error-with-steps.png)

The closed **Details** section gets the last three steps up to the one that failed, and **Show in Logs**, which opens the page at that step. Copy Details moves in there too, so that the row at the bottom only has Close and the fix. What Copy Details copies stays the same, plus the app's version.

### Recent Activity and the P2 event log

Recent Activity on Home stays as it is. The event log panel of P2 is a history of the VMs for their owner, for example for a month. The Logs page is for finding out why something didn't work. The "Debug log" page that doc 04 planned for later is this page.

## 6. Save Report

![Save Report](mockups/14c-save-report.png)

Writes one `.txt` file, named after the time in its "Created" line (`report-2026-12-24T21-11-47Z.txt`, in UTC like the log files), because it can be attached to a GitHub issue and read without tools. Nothing is ever sent by the app itself.

**Contents:** how the session ended, the system's crash report if it did not end properly (section 6.1), versions and system, the last problem with the 20 steps before it, the state and hardware summary of the VM concerned, the first-run checks, then the whole log of the session.

**A report always has everything of that session,** from its start to the moment of saving: every level that was logged, every step, and all unlocked logs of QEMU. The filters and the search of the Logs page don't change it. The only choice is which session, this one or an earlier one. It is read from the file and not from the records in memory, which are only the newest. If the log can't be saved, the report has only those and the descriptions of the session (4.3). The log thread writes what is waiting first.

If logs of QEMU are still locked, the dialog says how many and offers **Unlock All…**. Without it, their placeholders stay in the report.

**Hide private details** is on by default. The same thing always gets the same stand-in, so the report still makes sense. **A stand-in keeps the type of the thing,** because that often explains the problem:

| Private | Becomes |
|---|---|
| VMs | The operating system and a number: `win11-1`, `fedora44-1`. `linux-1` or `vm-1` if only that is known. |
| Networks | The mode: `nat-1`, `bridge-1`, `isolated-1`, `routed-1`. `net-1` if it is not known. |
| Storage pools | The type: `dir-pool-1` |
| Folders of the library | `folder-1` |
| User name, home folder, host name | `user`, `~`, `host` |
| Names of files that aren't part of the system | The VM, use and ending: `win11-1-disk-1.qcow2`, `iso-1.iso` |
| Devices of the host whose name somebody chose, such as a logical volume or `/dev/disk/by-id/…` | `/dev/device-1`. `/dev/sda` stays. |
| Other names in settings | What they are of: `share-1` for a shared folder's name in the guest, `serial-1`, `asset-1`, `host-1`, `iscsi-1`, `export-1` for a network disk, `user-1`, `channel-1`, `profile-1`. `value-1` if the app does not know. |
| IPv4 and IPv6 addresses | `private-ip-1`, `public-ip-1`, `private-ipv6-1`. Loopback and "any" addresses stay, because they explain errors. |
| MAC addresses | `qemu-mac-1` for QEMU's own range (`52:54:00`), otherwise `mac-1` |
| UUIDs | `uuid-1` |
| Hosts and users in connection addresses | `qemu+ssh://user@host-1/system` |

- **The type comes from what the app knows,** such as the libosinfo ID of the VM and the forward mode of the network, and never from the name. A VM called `win11-dev` that runs Fedora becomes `fedora44-1`.
- **Changed types:** a thing keeps the stand-in of the type it had first in the report.
- **Names come from fields and from the library,** and are then replaced everywhere, also inside messages of libvirt. That is why names have to be logged as fields (`vm = %name`) and not only in the text.
- **A text for the user has paths in “these quotes”,** so that a path with spaces is hidden as a whole. The log has these texts below `error shown`. If it has another name that the app has not logged yet, that is logged first, such as `network missing` for a network that a VM uses but the host does not have.
- **A changed setting says which names are in its old and new value,** in the field `names`: one per line, with the kind in front, such as `file:/data/example.iso`. The values are texts for the user, with the file name alone, and only the editor knows what is a name in them (`private_places` in `editor/changes.rs`). A new form for a device adds its names there. The report learns from the field and leaves it out.
- **A changed setting never shows the same value twice.** When the text of a rule in `editor/changes.rs` is the same before and after, the next rules get the change, and at last it is logged with its path in the XML, such as `target@dev`. Of a password or a cookie, only the label is logged.
- **The names in the settings of each VM are logged too,** in the record `VM names` with the same field `names`: when the VM is found, when they change, and before changes are applied. libvirt's messages can have any of them without quotes, such as a path with spaces or the host of a disk (`private_names.rs` in `vc-libvirt`). It reads only the places it knows, so that no password gets into the log. A new kind of setting with a name in it has to be added there.
- **If the app can't tell, it hides the value.** That covers settings without a form of their own, except numbers and on or off, and all changed values in logs of versions that did not write `names`.
- **Names of one or two characters** are only replaced in the values of the change.
- **File names with the ending of a disk image** (`.iso`, `.qcow2`, `.img` and the like) are always replaced, even if nothing else says what they are.
- **QEMU's arguments** are read with the quotes of the shell and JSON, so that spaces and quotes in a path don't cut it. Mount tags, serial numbers, hosts, and the names of network disks and channels are known by their keys, also in logs of versions that did not write `VM names`.
- **Things of different types can share a name,** such as libvirt's first network and first storage pool, which are both `default`. Each keeps its type where it is found. Elsewhere in the text nobody can tell them apart, and the first one wins.
- **Names that are ordinary words** (a network called `default`) are only replaced as whole words, and always as `nat-1` or the like.
- **It can't be perfect,** so the dialog shows the whole text before it is saved and says so.

The tests treat a leak as a bug of severity high.

### 6.1 The crash report of the system

A crash in a C library ends the app without a last word. With `systemd-coredump`, the system keeps its own report, and users can read those of their own programs without the administrator's password. The report of a session that did not end properly has the important part of it, below the line that says how the session ended (`crash_report.rs` in `vc-libvirt`).

- **Finding it:** `coredumpctl info <process ID>` on a worker thread, for at most 15 s. The process ID is in the first line of the log. The crash must be of a program called `virtual-commando`, after the start of that session and before the start of the next one, because process numbers repeat. The process name is not used, because it is cut to 15 characters. The answer is kept while the dialog is open.
- **What is taken:** the signal, the time, the package with its version (not all distributions have it), whether the memory dump is still there and its size, the list of libraries and the stack of each thread. Everything else stays out: the names of the computer and the user, the machine and boot ID, the command line, the control group and the path of the dump.
- **"Hide Private Details" works on it too.** Paths of libraries can have the user's name.
- **If there is none, the report says so,** and why: systemd has none or has deleted it, `systemd-coredump` is not installed, it did not answer in time, or the log is of an older version without the process ID. Ubuntu normally uses Apport instead, so nothing is found there.

**Save the Memory Dump Too** is the one deliberate exception to the rules for private data. The owner asked for it.

- **It is off each time,** also after another session is chosen, and is never remembered. It is only there if a crash was found, and greyed out with the reason if the system has no dump of it any more.
- **The description says what the dump can contain,** that "Hide Private Details" can't clean it, and never to attach it to a public issue.
- **It is a second file next to the report,** `report-….core.gz`. `coredumpctl dump` writes it unpacked, often more than 1 GB, so the app compresses it on the way. It never replaces a file.
- **Only the user can read it** (mode `0600`, from the start). In a folder that can't do that, such as on some USB sticks, it is not saved.
- **It is a job,** with how much was read so far and Cancel in the Jobs card. If it is cancelled or fails, the unfinished file is deleted. The report itself is saved before that and stays.
- The log says that a dump was saved, where and how large, and nothing of what is in it.

## 7. QEMU's own log

QEMU's messages have the area `qemu` in our log, so that they can be told apart from libvirt's.

| What happened | In our log without asking |
|---|---|
| A start failed because of QEMU | QEMU's message, which libvirt puts into its error. Session and system VMs. |
| A disk error or a hardware memory error while the VM runs | The event that libvirt sends, at `error`, with the device and the reason |
| A crash | `state changed … reason=crashed`, `virDomainGetMessages`, and for a session VM the end of QEMU's log |
| Warnings that QEMU only writes to its own log | Session VMs: with the next failed start or crash. System VMs: only after unlocking. If a session VM starts but QEMU could not open its sound output, a warning says so at once. |

- **`qemu:///session`:** `$XDG_CACHE_HOME/libvirt/qemu/log/<name>.log` belongs to the user. When a VM fails to start or crashes, the last 50 lines of that start are copied into our log.
- **`qemu:///system`:** `/var/log/libvirt/qemu/<name>.log` normally belongs to root. Our log gets a placeholder (7.1).
- **Remote connections** (P2) have the file on the other computer. There is no placeholder, only what libvirt reports.
- **`virDomainGetMessages`** returns what libvirt noticed about a VM, such as deprecated settings and I/O errors. It works without root, is older than our minimum libvirt, and is read after a crash or a pause that the user didn't ask for.

### 7.1 The placeholder

When a system VM fails to start or crashes, a record says that QEMU's log has more, and how to find the right part of it:

```
2026-12-24T20:05:58.733Z INFO  -  qemu: log locked vm=debian-13 file=debian-13.log from=2026-12-24T18:40:12.090Z to=2026-12-24T20:05:58.730Z
```

On the Logs page it is a box with a lock and **Unlock All…**. After the password, the text takes its place, on the page and in the file.

![Locked: the placeholder at the bottom](mockups/14-logs.png)
![Unlocked: QEMU's lines in the same place](mockups/14e-qemu-log-unlocked.png)

- **One unlock opens all of them at once:** every placeholder of every VM, in this run and in all earlier runs that are kept. The script takes all names in one call, so there is one password dialog.
- **Placeholders that are added later** are locked until the next click. That needs no password for a few minutes (`auth_admin_keep`), but only in an active local session. Over SSH or remote desktop, polkit asks each time.
- **Finding the part:** libvirt writes a line with the time when it starts QEMU ("starting up") and when QEMU ends ("shutting down"). The part between them that fits `from` and `to` is shown, with 2 s of tolerance. `from` is unknown if the VM was running before the app was. Then it is the last "starting up" before `to`. If a start fails before QEMU runs, for example because a network is missing, libvirt only writes "shutting down, reason=failed". Such a line is a part of its own if the part before it already has its end, or if it began more than a minute before `from`, because a host that loses power writes no end.
- **It is one block and not mixed with our lines,** because many of QEMU's lines have no time. The box shows the last lines, without the long command line at the start. **Show All** has everything.
- **`file` is the name the VM had then.** A rename changes which file libvirt uses, and a deleted VM can still have one.
- **The part may be gone.** libvirt starts a new file when one gets too large and keeps a few old ones (`.log.0`, `.log.1`, …). The script reads those too. If the part isn't there, the box says "QEMU's log no longer has this".

### 7.2 The password

- **It goes to polkit's own dialog,** never to the app. `pkexec` runs a small installed script, `read-qemu-log`, with its own polkit action, so that the dialog says what it is for. This is how renaming files works already.
- **The app never asks by itself.** The dialog only appears after a click.
- **Wrong password:** polkit asks again. **Cancelled or not allowed:** the placeholder stays and says that it needs the administrator's password.
- **Desktops without a password dialog,** such as some small window managers, get a message that says so. The placeholders stay.
- **The script runs as root, so it does one thing.** It takes names of VMs and not paths, refuses names with `/` or that start with `.`, doesn't follow links, reads only normal files directly in `/var/log/libvirt/qemu/`, and prints at most the last 8 MB for each VM. It never writes.
- Run from the source folder without installing, the script is missing. The box then says that this needs the installed app, instead of running a shell as root.

### 7.3 Unlocking changes the file

The text is inserted into the log files themselves, where the placeholder was. It stays there, and is not locked again.

```
2026-12-24T20:05:58.733Z INFO  -  qemu: log unlocked vm=debian-13 file=debian-13.log from=2026-12-24T18:40:12.090Z to=2026-12-24T20:05:58.730Z lines=61
    2026-12-24 18:40:12.101+0000: starting up libvirt version: 12.0.0, qemu version: 10.2.0
    qemu-system-x86_64: virtio: zero sized buffers are not allowed
    2026-12-24 20:05:58.702+0000: shutting down, reason=crashed
```

- **Any program of the user can read it from then on.** The owner decided this (2026-12-24), so that the log file is complete. Our files are `0600`, so other users can't. The password dialog's text says that the log is copied.
- **Only the log thread changes files.** It writes the new version next to the old one, syncs it and renames it over the old one. A crash in between leaves the old file whole. For the file of this run, it does so between two records and goes on writing in the new one, so no record is lost.
- **A failure keeps the placeholder,** so that unlocking can be tried again. That covers a full disk and a part that can't be read.
- **If libvirt no longer has the part,** the placeholder becomes `qemu: log gone`, because trying again can't help.
- **Size:** the whole part is inserted, up to the 8 MB that the script prints for each VM. It counts towards the 100 MB of 4.1.
- **Save Report** takes the text from the file, with the same stand-ins as the rest.

The path for system VMs, `/var/log/libvirt/qemu/<name>.log`, is checked on Ubuntu 26.04, where the file belongs to root with mode `0600`, and on a distro based on Arch.

## 8. Where the code goes

| Crate | New or changed |
|---|---|
| `vc-core` | `job.rs`: span and log lines. `error.rs`: the step of an error. |
| `vc-libvirt` | `workers.rs`: names, span, timing. `error.rs`: `virSetErrorFunc`, so that libvirt's messages go to `tracing` at `debug`, or at `trace` during a poll, instead of stderr. The handler is `unsafe`, runs on the thread of the call that failed, and must not call libvirt. A `command.rs` for running other programs, used by `rename.rs` and `setup.rs`. `qemu_log.rs` and `read_qemu_log.sh`, with an action in the polkit file. `crash_report.rs` for the system's crash report. |
| `vc-app` | `logging/`: `mod.rs` (outputs and filters), `record.rs` (write and read the format), `file.rs` (thread, limits, old files), `display.rs` (when GTK ends the app), `steps.rs`, `report.rs`, `private.rs` (stand-ins). `logs_page.rs` and `report_dialog.rs` for the UI. `crash_dump.rs`: saves the memory dump. `errors.rs`: the steps. |

- GLib and GTK messages come in through `glib::log_set_writer_func`, which can only be set once per process. The UI tests, which make GTK criticals fatal, don't set it.
- `logging/` and the report have no GTK, except for the GLib writer, so their tests need no display.
- **New dependencies:** `regex` for the stand-ins, and `glib-unix` for `SIGTERM`. Both licenses are on the list of doc 05.
- **"VM found", "VM names", "VM hardware", "network found" and "pool found"** are records at `debug` after each connection. The report takes the types of the stand-ins and the summary of the VM from them. A new record of this kind has to be added to `DESCRIPTIONS` in `file.rs` (4.3).
- **Fields called `vm`, `title`, `display_name` and `folder`** are always taken for names that have to be hidden, so don't use them for anything else. `names` belongs to the changes of the editor and to `VM names` (section 6).

## 9. Order of work

Each part is useful alone and gets its own commits.

| # | Part | Done when |
|---|---|---|
| 1 | **File:** format, writer, limits, panic hook, unclean end, `SIGTERM` | A run leaves a readable file, and `kill -9` is noticed at the next start |
| 2 | **Steps:** spans through workers, jobs and futures. Every action, answer and change. | A failed start has the same number from the click to libvirt's error |
| 3 | **Everything else:** calls, subprocesses, GLib, libvirt | Nothing of ours goes to stderr outside `tracing` |
| 4 | **Logs page** with earlier runs | The views, filters and search work with 50,000 lines without stutter |
| 5 | **Error dialog and Save Report** with stand-ins | A report of a VM with known names has none of them |
| 6 | **QEMU's log** with placeholders | The text replaces every placeholder in every kept file after one password, and cancelling is explained |
| 7 | **Rules:** AGENTS.md and CONTRIBUTING.md on what to log, and the bug template asks for a report | Later milestones follow them |

### Rules for later milestones

AGENTS.md says that every new or changed feature is part of the logs, and names the helpers. The rules:

- A new action of the user is a step. If one click performs several actions, they are side steps.
- Work goes through `WorkerPool::run` with a `Call`, `job`, or `command.rs` for other programs, which log it. Give it a name.
- Log names, paths and addresses as fields.
- Never log what section 2.4 lists.
- When a bug can't be explained from the log, add what was missing to the fix.

## 10. Tests

- **Format:** writing and reading back gives the same record, with `proptest` for line breaks, quotes and odd characters.
- **Limits:** the 11th run removes the oldest file, and so does passing 100 MB. A long run stays whole. A run that reaches the limit alone still logs steps and problems. A folder that can't be written doesn't stop the app.
- **Descriptions of the session** are in the file after Delete Logs, after the limit and after the disk was full. Without a file, they are in memory after more than 5,000 records. A report made from them hides the names.
- **Report:** it has every record of the session's file, also when that has more than the 5,000 records in memory and while filters are set on the page.
- **Steps:** on `test:///`, starting a VM that already runs gives an error whose lines all have the step's number, also with two steps at the same time.
- **Panics** on the main, worker and job threads are in the file.
- **Secrets:** a display password that is set, changed and applied appears nowhere in the log at `trace`.
- **Side steps:** applying two changes gives `#n.1` and `#n.2`, changing two preferences one after the other gives two steps, and a failed hot-plug is on the right one.
- **The script for QEMU's log** refuses paths, links, folders and names such as `../x`. Its folder can be changed for the test only by editing the script's text, not by an argument.
- **Private details:** a fixture with names, paths, addresses and messages of libvirt that contain them.
- **UI:** the Logs page and the error dialog with `FakeProvider`, light and dark.
- **Smoke test of the packages:** the log file exists and ends with `session ended`, also when the X server goes away under the app.
- **Finding the part of QEMU's log:** fixtures with several starts, a VM that was running before the app, a part that is split over two files, and one that is gone.
- **Unlocking** with several placeholders for two VMs in three files replaces all of them with one call of the script. Records that are written meanwhile are all there and in order. A failure in the middle leaves every file whole.
- **The system's crash report** with `tests/coredumpctl.sh`, which stands in for `coredumpctl`: a crash, none, an older and a later one with the same process ID, a deleted dump, one that breaks off, one that hangs, and no answer.
- **By hand, on KVM:** a start that fails, a VM that crashes, a logout, `kill -9`, and QEMU's log for a user and a system VM.

## 11. Exit

1. Make a VM fail to start. The error dialog shows the steps before it, and Show in Logs opens at the failed one with libvirt's message.
2. Kill the app. The next start says so and opens that run.
3. Save a report. Someone who wasn't there can say from the file alone what was done, what failed and why, and it holds no real names or addresses.
4. After a system VM crashes, the administrator's password replaces every placeholder with QEMU's lines, on the Logs page and in the files.
5. All of it works without a terminal.

## 12. Not in this milestone

- The event log panel (P2) and libvirt's daemon log filters (P3).
- Sending reports anywhere, or any telemetry.
- A log from inside the guest.

## 13. What was checked by hand

On Ubuntu 26.04 with libvirt 12.0, QEMU 10.2 and polkit 127, with throwaway system VMs that were emulated without KVM, in an X11 session:

- VMs that crashed and one that failed to start left placeholders. One password replaced all of them, for several VMs and in the file of an earlier run, each with its own part.
- Cancelling and a wrong password changed nothing. A second unlock a few minutes later in an active local session needed no password.
- A VM that was renamed after its crash, and a log that was deleted.
- `kill -9`, the error dialog, Show in Logs, Save Report, light and dark.

The owner checked a crash and the unlocking with a real KVM guest on Wayland, on a distro based on Arch with libvirt 12.10 and QEMU 11.2.

The crash report was checked in a container on Ubuntu 26.04 with the programs of systemd 259: the kernel's part was done by hand, with a memory image of the running app.

Not checked yet: Debian and Fedora, a crash of a user VM, desktops without a password dialog, and a real crash of the app on a desktop with `systemd-coredump`.
