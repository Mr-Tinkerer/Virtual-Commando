# Virtual Commando · 07 · Logging (milestone M5.5)

**Status:** Draft for review
**Date:** 2026-12-24
**Depends on:** [03 · UX design](03-ux-design.md), [04 · Architecture](04-architecture.md), [06 · Phase 1 roadmap](06-P1-roadmap.md)

When something goes wrong, the log has to answer two questions without a debugger or a second try: **what went wrong**, and **which steps led to it**. This document plans the milestone that makes it do so. It runs before M6, so that the console and everything after it are built with logging in place.

It is called **M5.5** because M0 to M13 are taken and other docs refer to them.

---

## 0. The short version

- **Every step gets a number.** A step is something the user did, such as Start or Apply. Everything the app does because of it carries that number, down to the libvirt call and the error.
- **The log is always on and kept on disk,** for the last 10 runs of the app and at most 50 MB.
- **A Logs page** shows the steps as a list. Each opens to show its technical lines.
- **Error dialogs show the steps before the error.**
- **Save Report** writes one text file for a bug report, with private details replaced.
- **Crashes leave a trace.** The app says at the next start that it did not close properly, and leads to that log.

## 1. What there is today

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
| Settings editor | Opened, device added or removed, Apply (one line for each change), Apply & Reboot, undo of a pending change, XML edited (that it was, not the XML) |
| Questions | Which dialog was answered and how, such as "Force Off?" → Cancel |
| Navigation | Tab opened or closed, view switched, first-run check opened |
| Connections | Reconnect |
| Preferences | Key and new value |
| Jobs | Cancel |

Not a step: moving the pointer, typing in a search field, selecting a row, resizing.

`vm_actions::add` and `VcMainView::set_up_actions` are where nearly all actions are registered, so logging there covers actions added later too.

### 2.2 What follows from a step

- **Provider calls:** name, VM, duration, result. Changes at `info`, reads at `debug`. Anything over 5 s adds a `warn`.
- **Jobs:** start, each step of the plan, end, and why it ended.
- **Other programs** (`pkexec`, `sh`, `qemu-img`, `xmllint`): program, arguments, exit code, duration, stderr.
- **Errors:** kind, the summary the user saw, the provider's message, source and code, and the fix that was offered.

### 2.3 What happens by itself

- The start of the app: version, distribution, kernel, desktop, Wayland or X11, GTK, libadwaita and libvirt versions, language.
- Each connection: libvirt and QEMU version, `Capabilities`, number of VMs. Lost connections and each retry.
- VM state changes with libvirt's reason (`shut off: destroyed`), VMs added and removed.
- GTK, GLib and libvirt's own messages.
- Panics, with place and backtrace.
- The end of the app, and what ended it.

### 2.4 What is never logged

- **Passwords and secrets.** `Secret` already hides itself. The change list of the editor already leaves out display passwords.
- **Whole XML definitions.** They are read with `VIR_DOMAIN_XML_SECURE` and can hold passwords.
- **What the user types into a VM, the clipboard and the screen** (from M6 on).
- **Notes and descriptions of a VM.** Only that they changed.
- **Environment variables and the command lines of other processes.**

The file on disk does hold names of VMs, paths and addresses, because the log is useless to its owner without them. They are replaced when a report is saved (section 6).

### 2.5 Levels

| Level | Use |
|---|---|
| `error` | Something the user asked for failed, a job failed, or a bug in the app |
| `warn` | It went on, but not as it should have |
| `info` | Steps, state changes, changes made to a VM, connections |
| `debug` | Reads, durations, subprocess output |
| `trace` | Every libvirt event, polling, coalescing |

Polling (host load, IP addresses, storage pools) logs at `trace`. If it fails, it logs one `warn` when it starts to fail and one `info` when it works again, not one each time.

**Log messages are in English and not translated,** so that whoever fixes the bug can read and search them. This is an exception to "make every user-visible string translatable". The titles of steps on the Logs page are translated (section 5).

## 3. How a step is followed

A step is a `tracing` span named `step`, with the fields `n`, `action` (such as `vm.start`) and `vm`. `tracing` adds the open spans to every event, so code below the step doesn't need to know about it.

Spans don't cross threads and awaits by themselves. Three places take care of that, and all other code goes through them:

| Place | Change |
|---|---|
| `WorkerPool::run` | Takes `Span::current()` when the call is queued and enters it on the worker. Gets a `name` argument, and logs duration and result. |
| `job::spawn` and `job::channel` | Same for the job thread. `JobContext` logs plan, steps and end. |
| `steps::run(step, future)` in `vc-app` | Starts the step, enters its span while the future is built, and polls it with `Instrument`. Replaces `glib::spawn_future_local` where a user action starts work. |

- **Never hold an entered span across an `.await`.** It would mark unrelated work. Use `Instrument`.
- **libvirt events have no step.** libvirt doesn't say which call caused one, so they are logged with the VM and "reported by libvirt". The time and the VM put them next to the step.
- **A `VcError` remembers its step,** so that the error dialog can find it. The field is left out of `PartialEq`.

## 4. The file

### 4.1 Place and size

- `$XDG_STATE_HOME/virtual-commando/logs/`, so usually `~/.local/state/…`. Folder `0700`, files `0600`.
- One file per run, named after its start: `2026-12-24T21-02-11Z.log`.
- **Limits:** 10 runs, 5 MB per run. A run that gets longer keeps its first 1 MB, because the start of the app is there, and its newest 4 MB. A line in between says how much is missing.
- Old files are deleted at the start, on the log thread.
- If the folder can't be written, or the disk is full, the app goes on without the file. The Logs page says so.

`tracing-appender` was considered. It rotates by time only, has no size limit, and can't keep the start of a run. The writer is small enough to have our own, and adds no dependency.

### 4.2 Format

Plain text that a person can read, and that we can read back for the Logs page. One format serves the file, the page and the report.

```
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

### 4.4 Terminal, journal and level

- The terminal and the journal stay as they are, with `RUST_LOG`. Each output gets its own filter, so `RUST_LOG=error` doesn't make the file useless.
- The file has `debug` for our crates and `warn` for the rest.
- **Detailed Logging** in the menu of the Logs page raises our crates to `trace`, for bugs that need it. It is a GSettings key (`detailed-logging`) and survives a restart, because some bugs happen at the start. While it is on, the page shows a banner with Turn Off.

### 4.5 A run that did not end properly

The last line of a file is `session ended`. If the newest older file lacks it, the app shows a toast after the start: "Virtual Commando did not close properly last time", with **Show Log**.

This also covers crashes in C libraries, which no panic hook sees. Everything written before such a crash is still in the file. Logging out sends `SIGTERM`, which the app doesn't handle yet. It gets a handler that quits normally, or every logout would look like a crash.

## 5. The Logs page

![Logs](mockups/14-logs.png)
![Logs, dark](mockups/14-logs-dark.png)

A tab like Networks and Storage, opened from the main menu (**Logs**) or with Ctrl+Shift+L.

- **Three views:** *Steps* (default) has steps, state changes and problems. *Problems* has only warnings and errors. *Everything* is every line in order.
- **A step opens** to show its technical lines. Steps that failed are open from the start, and red with the word "Failed".
- **Filters:** by VM and by text. The search covers the closed lines too.
- **Earlier runs** are in the dropdown on the left. A run that didn't end properly is marked there.
- **New lines appear at the bottom,** and the page follows them unless the user has scrolled up.
- **Right-click or Ctrl+C** copies the chosen lines as they are in the file.
- **Menu:** Detailed Logging, Open Log Folder, Delete Logs…
- Times are in the user's time zone.
- `action` picks the translated title and icon. An unknown one, from another version, shows the English text of the file.
- It is a `GtkListView`, with files read and parsed on a worker thread, because "Everything" can have tens of thousands of rows.

### Error dialogs

![An error with the steps before it](mockups/14b-error-with-steps.png)

The closed **Details** section gets the last three steps up to the one that failed, and **Show in Logs**, which opens the page at that step. Copy Details moves in there too, so that the row at the bottom only has Close and the fix. What Copy Details copies stays the same, plus the app's version.

### Recent Activity and the P2 event log

Recent Activity on Home stays as it is. The event log panel of P2 is a history of the VMs for their owner, for example for a month. The Logs page is for finding out why something didn't work. The "Debug log" page that doc 04 planned for later is this page.

## 6. Save Report

![Save Report](mockups/14c-save-report.png)

Writes one `.txt` file, because it can be attached to a GitHub issue and read without tools. Nothing is ever sent by the app itself.

**Contents:** versions and system, the last problem with the 20 steps before it, the state and hardware summary of the VM concerned, the first-run checks, then the whole log. The user picks this run, an earlier one, or the last 10 minutes.

**Hide private details** is on by default. The same thing always gets the same stand-in, so the report still makes sense:

| Private | Becomes |
|---|---|
| Names of VMs, networks, pools and folders | `vm-1`, `net-1`, `pool-1`, `folder-1` |
| User name, home folder, host name | `user`, `~`, `host` |
| Names of files that aren't part of the system | `disk-1.qcow2` (the ending stays) |
| IPv4 and IPv6 addresses | `ip-1`. Loopback and "any" addresses stay, because they explain errors. |
| MAC addresses and UUIDs | `mac-1`, `uuid-1` |
| Hosts and users in connection addresses | `qemu+ssh://user@host-1/system` |

- **Names come from fields and from the library,** and are then replaced everywhere, also inside messages of libvirt. That is why names have to be logged as fields (`vm = %name`) and not only in the text.
- **Names that are ordinary words** (a network called `default`) are only replaced as whole words, and `default` itself stays.
- **It can't be perfect,** so the dialog shows the whole text before it is saved and says so.

The tests treat a leak as a bug of severity high.

## 7. QEMU's own log

- **`qemu:///session`:** `$XDG_CACHE_HOME/libvirt/qemu/log/<name>.log` belongs to the user. When a VM fails to start or crashes, its last 50 lines since that start are added to the step.
- **`qemu:///system`:** `/var/log/libvirt/qemu/<name>.log` normally belongs to root. The app says where it is, and doesn't ask for a password by itself. libvirt already puts the end of it into the error when a start fails. Reading it with the administrator's password can come with P2.
- **`virDomainGetMessages`** returns what libvirt noticed about a VM, such as deprecated settings and I/O errors. It works without root, is older than our minimum libvirt, and is read after a crash or a pause that the user didn't ask for.

Both paths are the first thing to check on the supported distros, because they come from libvirt's defaults and were not tried yet.

## 8. Where the code goes

| Crate | New or changed |
|---|---|
| `vc-core` | `job.rs`: span and log lines. `error.rs`: the step of an error. |
| `vc-libvirt` | `workers.rs`: names, span, timing. `error.rs`: `virSetErrorFunc`, so that libvirt's messages go to `tracing` at `debug` instead of stderr. The handler is `unsafe`, runs on any thread, and must not call libvirt. A `command.rs` for running other programs, used by `rename.rs` and `setup.rs`. |
| `vc-app` | `logging/`: `mod.rs` (outputs and filters), `record.rs` (write and read the format), `file.rs` (thread, limits, old files), `steps.rs`, `report.rs`, `private.rs` (stand-ins). `logs_page.rs` and `report_dialog.rs` for the UI. `errors.rs`: the steps. |

- GLib and GTK messages come in through `glib::log_set_writer_func`, which can only be set once per process. The UI tests, which make GTK criticals fatal, don't set it.
- `logging/` and the report have no GTK, except for the GLib writer, so their tests need no display.
- No new dependency is needed, except `regex` if the stand-ins turn out hard to do by hand. Its license is on the list of doc 05.

## 9. Order of work

Each part is useful alone and gets its own commits.

| # | Part | Done when |
|---|---|---|
| 1 | **File:** format, writer, limits, panic hook, unclean end, `SIGTERM` | A run leaves a readable file, and `kill -9` is noticed at the next start |
| 2 | **Steps:** spans through workers, jobs and futures. Every action, answer and change. | A failed start has the same number from the click to libvirt's error |
| 3 | **Everything else:** calls, subprocesses, GLib, libvirt, QEMU's log | Nothing of ours goes to stderr outside `tracing` |
| 4 | **Logs page** with earlier runs | The views, filters and search work with 50,000 lines without stutter |
| 5 | **Error dialog and Save Report** with stand-ins | A report of a VM with known names has none of them |
| 6 | **Rules:** AGENTS.md and CONTRIBUTING.md on what to log, and the bug template asks for a report | Later milestones follow them |

### Rules for later milestones

They go into AGENTS.md with part 6:

- A new action of the user is a step.
- Work goes through `WorkerPool::run`, `job` or the subprocess helper, which log it. Give it a name.
- Log names, paths and addresses as fields.
- Never log what section 2.4 lists.
- When a bug can't be explained from the log, add what was missing to the fix.

## 10. Tests

- **Format:** writing and reading back gives the same record, with `proptest` for line breaks, quotes and odd characters.
- **Limits:** a run over 5 MB keeps its start and its end. The 11th run removes the oldest file. A folder that can't be written doesn't stop the app.
- **Steps:** on `test:///`, starting a VM that already runs gives an error whose lines all have the step's number, also with two steps at the same time.
- **Panics** on the main, worker and job threads are in the file.
- **Secrets:** a display password that is set, changed and applied appears nowhere in the log at `trace`.
- **Private details:** a fixture with names, paths, addresses and messages of libvirt that contain them.
- **UI:** the Logs page and the error dialog with `FakeProvider`, light and dark.
- **Smoke test of the packages:** the log file exists and ends with `session ended`.
- **By hand, on KVM:** a start that fails, a VM that crashes, a logout, `kill -9`, and QEMU's log for a user and a system VM.

## 11. Exit

1. Make a VM fail to start. The error dialog shows the steps before it, and Show in Logs opens at the failed one with libvirt's message.
2. Kill the app. The next start says so and opens that run.
3. Save a report. Someone who wasn't there can say from the file alone what was done, what failed and why, and it holds no real names or addresses.
4. All of it works without a terminal.

## 12. Not in this milestone

- The event log panel (P2) and libvirt's daemon log filters (P3).
- Sending reports anywhere, or any telemetry.
- A log from inside the guest.
- Reading root's QEMU log.
