# Virtual Commando · 08 · Bug log

Every fixed bug has an entry here: what the issue was, what caused it, how it was fixed, and how that was checked. The entry is part of the commit with the fix. Read it before you change something that broke before.

New entries go to the end of their section. A bug squash marathon has a section of its own, and other fixes go under the month. Use this form:

```markdown
### #12 · Title of the issue

- **Issue:** what went wrong, and for whom.
- **Cause:** why it happened.
- **Fix:** what changed, and any decision behind it.
- **Checked:** the tests, and what was tried in the running app.
- **Left for a person:** what could not be checked by the one who fixed it, with the steps. Leave the line out if there is nothing.
```

## Bug squash marathon before the first alpha (December 2026)

### Round 1: the open issues

### #59 · The app can crash when the mouse leaves the VM's screen

- **Issue:** The app crashed with a segmentation fault inside GTK when the pointer moved from the VM's screen down to the hint below it. The VMs kept running.
- **Cause:** When the pointer leaves the screen, the console gives the keyboard focus back. The console page reacted to that at once and made all labels of the hint again. But GTK was still telling the widgets about the pointer (`gtk_synthesize_crossing_events`). It walks up the parents of the label that the pointer goes to, and that label had none any more.
- **Fix:** After a change of the focus or of the captured input, the page updates the hint and the status bar only when GTK is done with the event, but before the next picture (`input_changed`). The other handlers for the pointer and the focus were read too. None of them removes widgets at once: the settings editor already waits before it makes a form again, and the VM cards only hide their button.
- **Checked:** A temporary widget test on Xvfb with openbox moved the real pointer with `xdotool` from the screen to the hint. The old code crashed at the first try, in the same way as in the issue (reading at 0x18). The new code survived 20 rounds. The hint was made visible by hand there, because the test had no VM. A permanent test without `xdotool` checks that both signals leave the hint alone until the event is over. It failed before the fix.
- **Left for a person:** On KDE Plasma (Wayland), run a VM and move the mouse from its screen to each part of the hint and back, about 20 times. The app must keep running, and the text of the hint must follow.

### #47 · Reports keep the file names of ISO images

- **Issue:** A report saved with "Hide Private Details" on still had names that the user chose. The lines about changed settings showed the bare names of ISO, disk and floppy images. Names of shared folders, bridges and networks that libvirt did not list, serial numbers and unknown settings could show up in the same way. Paths with quotes, and paths of shared folders with spaces in QEMU's log, were cut, so that a part of the name stayed. A shared folder's name in the guest, names of logical volumes and `/dev/disk/by-id`, and the new internal name of a VM whose renaming failed stayed too.
- **Cause:** The report only knew names of VMs, networks, pools and library folders, and whole paths. The value of a changed setting is a text for the user, with the file name alone, and nothing said what is a name in it. The patterns for paths did not know how a shell and JSON write quotes.
- **Fix:** Each changed setting is now logged with the field `names`, which says which names its values have and what they are of. The report replaces them everywhere and leaves the field out. Values that the app can't judge become `value-1`: settings without a form of their own (except numbers and on or off), and all changed values in logs of older versions. The arguments of QEMU and of other programs are read and written with proper quotes. File names with the ending of a disk image are always replaced. The report also says less about harmless settings without a form, which is safer than a leak.
- **Checked:** Tests with names that have spaces, quotes, commas and non-ASCII letters, for all device types with such names, a renaming that fails, and a log without `names`. The five new report tests fail with the old code of the report. The arguments in the test are from a real log of QEMU 10.2 and libvirt 12.0, and the whole log was also put through the report once.
- **Left for a person:** On a computer with KVM, change the ISO image of a system VM, let a start fail, unlock QEMU's log, save a report with "Hide Private Details" on, and search it for the names of the VM, its images and its shared folders.

### #46 · "UEFI · Secure Boot" does not work on Arch

- **Issue:** on Arch, changing the firmware of a VM to "UEFI · Secure Boot" failed with "Something Went Wrong" and a raw message of libvirt. A VM whose firmware supports Secure Boot but has no keys was shown as plain "UEFI".
- **Cause:** the app asks libvirt for firmware with `secure-boot` and `enrolled-keys`. Arch's `edk2-ovmf` has no firmware with enrolled keys. The app offered the choice anyway, because it only looked at `secure` of `<loader>` in the domain capabilities, which says nothing about keys. libvirt has no error code of its own for missing firmware, so the message was the general one.
- **Fix:** there is a fourth choice, "UEFI · No Secure Boot Keys". Its help says that it starts any system until keys are added. VMs that already have such firmware are shown with this name too. "UEFI · Secure Boot" still means firmware with keys, and is never replaced by the other one silently. It is grey if libvirt says that the host has none, which it does since 12.1. With an older libvirt, applying fails with a message that says what is missing and what else can be chosen. Other kinds of UEFI firmware that the host lacks are handled the same way.
- **Checked:** unit tests for reading and writing the firmware, for the capabilities and for the grey choices. `qemu_accepts_what_the_forms_write` failed on Ubuntu 26.04 with libvirt 12.0 when the firmware with keys was hidden, as on Arch. It passes now with and without that firmware. In the app, with that firmware hidden, a VM with the other firmware had the new name, applying "UEFI · Secure Boot" showed the new message, and a VM without keys started in software emulation. The grey choice was not seen in the app, because libvirt 12.0 does not report it.
- **Left for a person:** on Arch with libvirt 12.1 or newer, open the settings of a VM that is off. In Overview › Firmware, "UEFI · Secure Boot" has to be grey with "not on this host". Choose "UEFI · No Secure Boot Keys", apply, and start the VM with a guest on real KVM. Then run `cargo test -p virtual-commando-libvirt --test qemu qemu_accepts -- --ignored` there.

### #53 · The console does not ask for the display password

- **Issue:** A SPICE display had a password, but the console showed its screen without asking. virt-manager asks for it.
- **Cause:** `vc-libvirt/src/console.rs` opened the display with `VIR_DOMAIN_OPEN_GRAPHICS_SKIPAUTH`, which tells QEMU to skip the password. The console also had no way to ask for one.
- **Fix:** The flag is gone. If the display refuses the connection, a form in front of the screen asks for the password (`console/login.rs`). A wrong one can be entered again. After Cancel, a banner with Reconnect stays. The app remembers the password in memory until it closes or the display refuses it, so a restart of the VM or a new tab does not ask again. The log only says that the display wants a password, whether the last one was wrong, and which button was pressed. If the host checks users with SASL, the form also asks for a user name, because such hosts were skipped before too.
- **Checked:** Three widget tests with a small SPICE server that refuses passwords. A test in `tests/qemu.rs` with a real QEMU, which fails with the old flag. In the running app with software emulation: a wrong password, one with 70 characters, the right one, cancel and Reconnect, a restart of the VM, a new tab, a changed password, a paused VM, fullscreen, and a VM without a password. The passwords were not in the log files.
- **Left for a person:** SASL. Set `spice_sasl = 1` in `/etc/libvirt/qemu.conf`, add a user with `saslpasswd2`, restart libvirt and the VM, and open its console. It should ask for a user name and a password. A VM of `qemu:///system` was not tried either.

### #54 · False waiting changes with an input device of the type "Device of the host"

- **Issue:** After every start of a VM with such a device, the app said that the device was removed and added again, and that this waits for a shutdown.
- **Cause:** `device_key` identified an input device by its type and bus, but the type `evdev` has no bus. It has no address either, so only an exact match was left. The alias that libvirt gives a running device prevented that. Memory modules, `guestfwd` channels, channels without a name and two sound cards without an address had the same problem. By the same logic, so did iSCSI host devices and SGX memory.
- **Fix:** The path identifies an `evdev` device, so a VM can have several, and a new "grab" setting is a change to the device and not a new one. As a last resort, `match_tag` compares devices without the values that only a running VM has. That covers the other types.
- **Checked:** Two new tests in `diff.rs`, which fail without the fix. A real VM with software emulation, two memory modules, three channels and three sound cards showed 14 false device changes before and none after. The check `settings_change_while_the_vm_runs` still passes. `evdev`, iSCSI and SGX were only checked with written XML, because the test machine has none of them.
- **Left for a person:** With the VM off, add two input devices of the type "Device of the host", such as a spare keyboard and mouse from `/dev/input/by-id/`. Apply and start the VM. No changes may be waiting. QEMU needs permission to read the devices.

### #33 · The welcome page says KVM is available when it cannot be used

- **Issue:** The welcome page showed "/dev/kvm is available" with a green check on computers where `/dev/kvm` exists but KVM does not work. The user did not learn why VMs are slow.
- **Cause:** The check opened the device, but only "permission denied" counted as a problem. Every other error was treated as success. systemd creates the file from the kernel's list of modules, even if the module could not be loaded, and opening it then fails with `ENODEV`. The explanation of a failed start had a similar mistake: it only looked whether the file exists.
- **Fix:** `kvm_device()` in `setup.rs` opens the device and sorts the errors, and both places use it. `ENOENT`, `ENODEV` and `ENXIO` mean that there is no KVM, and give the same messages as a missing file. "Permission denied" still is the warning about the user, but only if the kernel lists the driver in `/sys/class/misc`, because the kernel checks the permission before it looks for the driver. Any other error has a new message that says that `/dev/kvm` cannot be opened. The error itself is in the log.
- **Checked:** Two new tests. The one that opens a device without a driver (a socket, which gives `ENXIO`) fails with the old code. In the running app, in a container with a `/dev/kvm` that has no driver, the welcome page shows the row as failed. Opening it gave `EPERM` there, because the container forbids the device, so a real `ENODEV` was only tested as an error code.
- **Left for a person:** On a computer with virtualization turned off in the firmware, where `cat /dev/kvm` says "No such device", open ☰ > Check This Computer. The KVM row must not have a green check. Turn virtualization on again, and the row must say "/dev/kvm is available". The explanation of a failed start was not tried with a real VM: with virtualization off, start a VM that uses KVM, and the message should say that the computer has no hardware acceleration.

### #34 · The log repeats that the guest agent is not connected every 5 seconds

- **Issue:** while a VM without a running guest agent was on, the log got "libvirt says: Guest agent is not responding" at `debug` every 5 seconds.
- **Cause:** the handler for libvirt's own messages (`on_message` in `raw.rs`) always logged at `debug`. It did not know that the message came from a poll, which must log at `trace`. All polls were affected, not only the one for IP addresses.
- **Fix:** `Call::run` marks the thread while a poll runs. libvirt calls the handler on the thread of the call that failed, so the handler checks the mark and logs at `trace` during a poll. Messages from all other calls stay at `debug`. The mark is also removed after a panic. A poll that fails as a whole still logs one `warn`, with libvirt's message. Doc 07 says this now.
- **Checked:** `tests/log.rs` checks the levels of both kinds of messages, and fails without the fix. A unit test covers the mark, also after a panic. With a throwaway QEMU VM that had an agent channel but no agent, on `qemu:///session` without KVM, three polls for addresses logged the message only at `trace`. The Logs page itself was not opened.

### #50 · The test files_get_new_names_with_their_vm fails now and then

- **Issue:** The test failed on some runs, when it went back to the second of two snapshots. libvirt said that the snapshot file for the disk already exists. Only the test was affected, not users.
- **Cause:** Going back to an external snapshot makes libvirt create a new file for each disk. The file is named after the current second. The test went back to two snapshots right after each other, and when both fell into the same second, the second one wanted a file that was already there.
- **Fix:** The test waits a little more than a second after going back to a snapshot. It still checks the same things. The app can't run into this today, because it can't go back to snapshots yet. It will matter for M10, for VMs that have external snapshots from other tools, so the roadmap has a note there. libvirt leaves the VM as it was when it refuses.
- **Checked:** On libvirt 12.0.0 with software emulation, the test failed in 5 of 8 runs before the fix, and passed in all 45 runs after it. The same two steps with `virsh` failed for external snapshots within one second, and worked a second later. With internal snapshots, both steps worked within one second.

### #48 · A VM with a virtiofs folder shows 12 waiting changes that nobody made

- **Issue:** After a start of a VM under "User VMs" with a virtiofs folder, the app said that 12 changes wait for a shutdown. "Undo all" and Apply wrote these values into the saved settings.
- **Cause:** If libvirt does not run as root, it adds an `<idmap>` to a virtiofs folder that has none when the VM starts (`qemuVirtioFSPrepareIdMap`). It is only in the running VM, and `pending_changes` did not know that.
- **Fix:** `pending_changes` leaves the `<idmap>` out if the saved settings have none and the one in the running VM has the form that libvirt writes: ID 0 is the user, and the IDs from 1 are the subordinate ones. Undoing the removal of such a folder does not store it either. An `<idmap>` that the user set and then changed still counts, and so does one of another form that was removed. As root, libvirt adds none, so there every difference counts. A VM of root is recognised by its `dac` security label. One case is not shown: a user under "User VMs" writes an `<idmap>` of exactly libvirt's form by hand and then removes it. The XML does not tell who wrote it. For the same reason, undoing an `<idmap>` that the user has just added stores the one that the VM runs with.
- **Checked:** Two new tests in `diff.rs`. The one for libvirt's own `<idmap>` fails without the fix. A real VM with libvirt 12.0, QEMU 10.2 and software emulation had 12 waiting values before and none after. There, undoing the removal of the folder stored no `<idmap>`, and a changed `<idmap>` of the user was still waiting. On `qemu:///system`, libvirt added none and nothing was waiting. virtiofsd ran without its sandbox, because the container does not allow it.
- **Left for a person:** Under "User VMs", add a virtiofs folder to a VM that is off, apply and start it. No changes may be waiting in its settings.

### #55 · PulseAudio, ALSA and SDL sound do not work in user VMs

- **Issue:** A user VM with PulseAudio as its sound output and no server did not start, and the app only had QEMU's raw message. With ALSA or SDL, the VM started but was silent, and nothing said why.
- **Cause:** libvirt starts QEMU without `XDG_RUNTIME_DIR`. QEMU needs it to find PulseAudio when no server is set. ALSA and SDL need it when they go through PipeWire or PulseAudio. The app called the empty server "the default", but that can't work.
- **Fix:** Choosing PulseAudio now fills in the socket of the user as the server, but only for User VMs on this computer (`pulse_socket`). For system VMs and other hosts, the app can't know the right socket, so the field stays empty and its text no longer promises a default. A start that fails because of this gets a plain message that says what to enter and leads to the right sound output. libvirt has no setting that helps ALSA and SDL. Only an extra variable for QEMU in the XML (`qemu:env`) might, and the app does not add such things by itself. So their descriptions now say that they are often silent, and to choose PipeWire or PulseAudio instead. When a user VM starts and QEMU's log says that it could not open the sound output, our log gets a warning.
- **Checked:** Tests for the socket, the choice in the editor, the message and the warning. With libvirt 12.0 and QEMU 10.2, a user VM showed that libvirt does not pass the variable on, and a silent ALSA output gave the warning. The editor filled in the socket for a user VM. That QEMU has no PulseAudio, so a small script in its place gave the message from the issue, and the app explained it. No sound was heard, and SDL was not tried.
- **Left for a person:** On a desktop with PipeWire or PulseAudio, and QEMU's packages for PulseAudio, ALSA and SDL: 1. Turn off a VM under "User VMs", choose PulseAudio in Sound Output, apply and start it. The server must be filled in, and the guest must be heard. 2. Turn it off, empty the server, apply and start it. The message must name the socket, and its button must open Sound Output. 3. Choose ALSA, then SDL, and start the VM. If it is silent, the Logs page must have the warning "QEMU could not open its sound output".

### #56 · The console shows the last picture of a VM that is off, instead of black

- **Issue:** After a VM was turned off, its Console tab still showed the last picture of the guest, dimmed, behind the Start button. It looked as if the VM was still doing something.
- **Cause:** It was planned that way. The page only removed the picture when a saved state was discarded, and the VM kept a copy of it for the next tab.
- **Fix:** `Status::has_picture` now decides whether the picture stays, for the page and for the copy. The console is black when the VM is off, however it was turned off. A suspended or paused VM keeps its picture. A crashed VM keeps it too, because it can show what went wrong. For that, the app has to notice a crash: libvirt calls a VM whose QEMU died "shut off" with the reason "crashed", and the app only showed "Shut off". It now shows "Crashed", in the console, the sidebar and the activity list. That is a commit of its own. The planning docs 03, 04 and 06 are updated.
- **Checked:** A widget test turns a VM off with its tab open and closed, and lets it crash. It failed before the fix. A test with real QEMU checks that a killed QEMU counts as crashed, which failed before, and that suspending five times never looks like "off" in between. In the running app with real QEMU (software emulation, X11): Force Off from the menu, `virsh destroy`, QEMU ending by itself, and turning off with the tab closed were black. Pausing, suspending and killing QEMU kept the picture, and the next start showed the new one.
- **Left for a person:** With a guest system on KVM, shut down from inside the guest and with Shut Down in the app. The console must be black both times. Then let a guest crash with a panic device (`<on_crash>destroy</on_crash>`): its last picture must stay, below "The Virtual Machine Crashed".

### #61 · A new socket path of a TPM shows as a change of its type, with the same value twice

- **Issue:** When only the socket path of a TPM changed, the log said that its type changed, with the same old and new value. The list behind "Review" showed the same, because it uses the same lines. Many other settings had this mistake: a disk image with the same name in another folder, the host's graphics card for OpenGL, the permissions of a shared folder, the connection mode, Telnet and "Keep the old contents" of ports, where a TPM stores its data, the template for UEFI settings, and the CPU pinning of the vCPUs. A new device path of the host's TPM showed both paths, but under "Type".
- **Cause:** A rule for a whole group of values, such as everything in `<backend>`, took all changes in it, even if its text did not say what changed.
- **Fix:** A rule whose text stays the same leaves the change to the next rules. The settings above have rules that are named like their rows. What no rule explains is shown with its path in the XML, such as `target@dev`. A changed password only shows its label, and so do cookies of network disks. The type of a TPM is now named as on its page, and another type is one change with all that belongs to it. The path of a socket or of a TPM's data is a private name for reports.
- **Checked:** A test changes and removes every value of a VM with nearly all kinds of devices, one at a time, and looks for lines with the same value twice. With the old code it found such lines for dozens of them. Other tests check the names of the settings, the private names, and that passwords and cookies stay out.
