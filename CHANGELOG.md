# Changelog

Every release of Virtual Commando, newest first.

## Unreleased

### New virtual machines

- **Wizard:** Create a VM from an ISO image or an existing disk in three pages, with Ctrl+N, the "+" at the top of the sidebar or next to a connection, or New VM above your VMs. The app detects the operating system, and suggests processors, memory, disk, firmware and TPM for it. Create makes the disk, starts the VM and shows its screen. If something fails, nothing is left behind.
- **Operating systems:** The list has the logo of each system, and finds them by short names, such as "win11", "rhel 9" or "arch".
- **Customize hardware before install:** Opens all settings of the new VM before it exists.
- **Images in your home folder:** If QEMU may not open an image, the wizard says so and can change that with one click.
- **Preferences:** The connection, storage pool, network, firmware and disk format that the wizard starts with.

### Logos and credits

- **OS logos:** One click on the welcome page or in the preferences downloads the logos of all operating systems that libosinfo knows, and the VMs show them. None come with the app, and it never downloads them by itself. They can also be picked as the icon of a VM.
- **Credits:** A new entry in the main menu names every project that the app is built on, with its license.

## 0.2.0 (alpha) - 2027-01-01

This release manages virtual networks and storage pools, and makes the sidebar, the tabs and the settings easier to use. It can't create VMs yet. The [known limits of 0.1.0](https://github.com/Mr-Tinkerer/virtual-commando/releases/tag/v0.1.0) still apply, except for networks and storage pools.

### Networks and storage

- **Virtual networks:** Add NAT and isolated networks, change their subnets, DHCP ranges and static leases, and see which guest has which address. Everything else can be changed as XML. The settings work like those of a VM: what has to wait for a restart of the network is listed and can be undone. A network can be cloned, and the page lists the VMs on each one.
- **Storage pools:** Use folders as storage pools, and see how full they are, what each volume is and which VMs use it.
- **Volumes:** Create, resize, clone, wipe and delete disk images. A new one can be based on another image, or take up all of its space right away. Images are listed below the one that they are based on. The app doesn't wipe or delete a volume that a VM or another image needs.
- **Move to another pool:** Moves a disk image, and the VMs and images that use it find it at the new place.
- **Tables:** The columns of both tables can be sorted, resized and hidden.

### Tabs and settings

- **Menu of a tab:** Right-click the tab of a VM for its power options, settings and snapshots, and to close the other tabs or all of them.
- **Folders:** Drag a VM onto a folder in the sidebar to move it there, or onto its connection to take it out. Right-click a folder to rename or ungroup it, or to start, shut down, reboot, suspend, force off or force reset all of its VMs.
- **Several VMs:** Select more than one in the sidebar with Shift or Ctrl, which makes them dark blue. You can then drag them together, group them in a new folder, and use the same power options for all of them.
- **Menu of a VM:** The power options in the right-click menu of a VM are in a submenu.
- **New disks:** A new disk starts empty. Choose an image that you have, or Create New Disk at the top of the list. The page says that Apply creates it, and it never gets the name of a file that another disk of the VM uses.
- **Suspend to Disk:** The console shows how much of the VM is saved. While a VM is restored, it shows a spinner.
- **Apply & Reboot:** Goes to the console of the VM afterwards, where you can watch it start.
- **Changes by other programs:** The settings show what `virsh` or another program changed with a purple dot, which goes away when you look at it. One next to Edit… on the Details page tells that there is something new. This also works for what changed while the app was closed. A change to only the running VM is no longer shown as a waiting one.
- **System notifications:** A switch in the preferences turns off the notifications about jobs that end while you are in another window.

## 0.1.1 (alpha) - 2026-12-31

This release fixes 18 bugs of the first alpha and adds nothing new. The [known limits of 0.1.0](https://github.com/Mr-Tinkerer/virtual-commando/releases/tag/v0.1.0) still apply.

### Library and notes

- **Notes:** The app asks before a click on another VM throws away notes that you haven't saved. ([#138](https://github.com/Mr-Tinkerer/virtual-commando/issues/138))
- **Search:** "No Results" goes away when a VM that fits the search appears. ([#179](https://github.com/Mr-Tinkerer/virtual-commando/issues/179))
- **Delete:** VMs whose UEFI settings are written as a source element can be deleted. ([#171](https://github.com/Mr-Tinkerer/virtual-commando/issues/171))

### Console

- **Input capture on Wayland:** Ctrl+Alt with the pointer outside the console no longer holds it there, where clicks pressed the app's buttons. ([#133](https://github.com/Mr-Tinkerer/virtual-commando/issues/133))
- **Eject and Connect:** The buttons below the console also work if another program changed only the running VM, such as `virsh`. ([#153](https://github.com/Mr-Tinkerer/virtual-commando/issues/153))
- **Resize Guest to Window:** Also works for a VM whose tab was in the background. ([#132](https://github.com/Mr-Tinkerer/virtual-commando/issues/132))
- **Suspend to disk:** The log no longer fills with OpenGL warnings after it. ([#147](https://github.com/Mr-Tinkerer/virtual-commando/issues/147))

### Hardware settings

- **Going back to an old choice:** Trying another choice and going back before Apply keeps all settings, such as the serial number of a disk. ([#162](https://github.com/Mr-Tinkerer/virtual-commando/issues/162))
- **Console type:** Going back to the old type keeps USB redirection, the address, the password and muted sound ([#154](https://github.com/Mr-Tinkerer/virtual-commando/issues/154)). Undoing only the type gives settings that can be applied ([#155](https://github.com/Mr-Tinkerer/virtual-commando/issues/155)).
- **Disks:** "Grow by" can no longer make the old image larger while a new one waits for the next start. ([#178](https://github.com/Mr-Tinkerer/virtual-commando/issues/178))
- **SCSI controllers:** VMs with the "VMware PVSCSI" or "LSI SAS 1068" controller start with any number of disks. ([#158](https://github.com/Mr-Tinkerer/virtual-commando/issues/158))
- **UEFI settings:** New settings always start with a new file. ([#165](https://github.com/Mr-Tinkerer/virtual-commando/issues/165))
- **Graphics cards:** The main graphics card stays the main one when you change its model. ([#130](https://github.com/Mr-Tinkerer/virtual-commando/issues/130))
- **Undoing a memory change:** Brings back a valid limit ([#77](https://github.com/Mr-Tinkerer/virtual-commando/issues/77)), and the old size of a VM with a NUMA cell ([#182](https://github.com/Mr-Tinkerer/virtual-commando/issues/182)).
- **Waiting changes:** Nothing is listed by mistake any more for virtio-mem and virtio-pmem memory ([#87](https://github.com/Mr-Tinkerer/virtual-commando/issues/87)), or for network cards in a virtual network on a bridge ([#175](https://github.com/Mr-Tinkerer/virtual-commando/issues/175)).

## 0.1.0 (alpha) - 2026-12-27

The first alpha release. It shows, starts and changes the virtual machines that you already have, but can't create new ones yet. Expect bugs, and back up any VM that you can't afford to lose.

### Library

- **Sidebar:** Lists your system VMs and your own user VMs in one tree, with the state of each one. F9 hides or shows it.
- **Search:** Finds VMs by name, operating system or folder as you type. Filters such as `state:running` narrow the list by state.
- **Folders:** Sort VMs into folders from their context menu. The folder is stored with the VM in libvirt.
- **Home page:** Shows every VM with its state, as a grid or a list, next to a list of recent activity.
- **Host card:** Shows how busy the host is, how full its storage is, and how many VMs are running.
- **Tabs:** Every VM opens in a tab of its own. The app can reopen your tabs the next time it starts, and Ctrl+Tab goes to the most recent one first.
- **Separate windows:** Drag a tab out to give the VM a window of its own. Its menu moves it back to the main window.
- **Live updates:** Changes made with other tools, such as `virsh` or virt-manager, show up within a second. There is no refresh button to press.
- **Automatic reconnect:** The app connects again by itself when libvirt restarts.

### Running VMs

- **Power controls:** Start, pause, resume, shut down, reboot, force off and force reset a VM from its header, its menus or the keyboard. Forceful actions ask first.
- **Suspend to disk:** Saves a running VM to disk, so that it continues where it stopped. You can also discard the saved state.
- **Start options:** Start a VM paused, or with fresh UEFI settings.
- **Autostart:** Starts a VM together with the host, either every time or only the next time.
- **Rename:** Changes the name of a VM together with its disks and snapshot files. If the VM is running, the rest of the rename waits until it shuts down.
- **Delete:** Deletes a VM and the files that you tick. Files that other VMs need are left unticked, with the reason.
- **Jobs:** Shows the progress of longer tasks in the sidebar. A desktop notification tells you when one ends while you are in another window.

### Console

- **VM screen:** Shows the screen of a VM with a SPICE display in its tab, with keyboard and mouse. If the display has a password, the app asks for it.
- **Input capture:** Type into the VM by moving the mouse over its screen, or press Ctrl+Alt to give it all input, including keys such as Alt+Tab. Ctrl+G locks the mouse inside the screen, and both shortcuts can be changed.
- **Fullscreen:** Shows only the VM, with a toolbar that appears at the top edge. You can keep the toolbar visible.
- **Scaling:** Fits the screen to the window or shows it at 100%. With the SPICE agent in the guest, its resolution can follow the window.
- **Send Keys:** Sends combinations that your desktop would catch, such as Ctrl+Alt+Del, Ctrl+Alt+F1 to F12, SysRq or one of your own.
- **Paste as keystrokes:** Types the text of your clipboard into the VM. This works without any tools in the guest.
- **USB devices:** Hands a USB device of the host to a running VM, and takes it back.
- **Status bar:** Shows the guest's resolution, the activity of its devices and whether the guest agent runs. You can eject a CD or unplug the network from there.
- **Last picture:** Keeps the last picture of a suspended VM, so you can see where you left off.

### VM details

- **Details page:** Shows the operating system, IP addresses, hardware and state of a VM on one page.
- **Notes:** Keep notes about a VM, which are stored with it in libvirt.
- **Icons:** Give a VM one of the included icons or an image of your own.

### Hardware settings

- **Changes on a running VM:** Applies what it can right away and lists what has to wait for a shutdown. You can review and undo each waiting change, or let Apply & Reboot restart the VM.
- **General settings:** Change the names, the description, the operating system, and the firmware with Secure Boot. You can also reset the UEFI settings.
- **Boot order:** Choose which devices the VM starts from and in which order, and turn on a boot menu.
- **Processor:** Set the number of vCPUs, the processor model and the topology.
- **Memory:** Set the current and the maximum memory, and whether it is shared with the host.
- **Disks and CD/DVD drives:** Add, remove and change them, and insert or eject media. You can create new disk images and make existing ones larger, even while the VM runs.
- **Shared folders:** Share a folder of the host with the guest through virtiofs or 9p.
- **Network cards:** Connect a VM through NAT, a bridge, a host-only network or user mode. Choose the model and the MAC address, or unplug the cable.
- **Displays:** Set up the display server of a VM with its address, port, password and OpenGL.
- **Graphics cards:** Choose the model, the video memory, the number of screens and 3D acceleration.
- **Sound:** Add sound cards, and choose how the host plays their sound.
- **Input devices:** Add tablets, mice and keyboards, or hand over one of the host's.
- **USB:** Hand over a USB device of the host, set up USB redirection, and choose the USB controller.
- **TPM:** Add an emulated TPM, which Windows 11 needs, or use the one in the host.
- **Serial ports and text consoles:** Connect them to a terminal, a file, a network port, a socket or a port of the host.
- **Other devices:** Add random numbers from the host, a watchdog, the QEMU guest agent and the SPICE agent. You can also change controllers and the memory balloon.
- **XML editor:** Edit the XML of one section or of the whole VM, in sync with the forms. It shows your changes as a diff and keeps settings that the app doesn't know.

### Setup and help

- **First-run check:** Checks KVM, the libvirt service, your permissions and nested virtualization. It can fix common problems after asking for your password.
- **Clear errors:** Says in plain words what went wrong and, where possible, what to do about it. The technical details are one click away.
- **Logs page:** Shows what you did, what came of it and what went wrong. It can add QEMU's own log after the administrator's password.
- **Reports:** Saves a report for a bug report, with names and addresses replaced. On systems with `systemd-coredump`, it can include details about a crash.
- **Preferences:** Choose a light or dark style, the system title bar, what happens at startup, which actions ask first, and how the console behaves.
- **Keyboard shortcuts:** The most used actions have a shortcut. Ctrl+? lists them all.

### Known limits

- **Not there yet:** creating, cloning, importing and exporting VMs, snapshots, managing virtual networks and storage pools, performance graphs and libmks (Beta).
- **SPICE only:** The console can't show VNC displays yet. Clipboard sharing and sound in the console are missing too.
- **OpenGL:** The screen of a VM can stay black or end with an error ([#40](https://github.com/Mr-Tinkerer/virtual-commando/issues/40)). Leave OpenGL off for now.
- **Niri:** Super with a mouse button still moves the app's window while the input is captured.
- **VMs on other computers:** Before you delete or rename a VM of a remote user session, check that no other disk image is based on its disks. The app can't always notice that there.
- **Not tested on real hardware yet:** adding and removing devices other than USB while a guest runs on KVM, and fixing setup problems with the administrator's password.

The [open issues](https://github.com/Mr-Tinkerer/virtual-commando/issues) list the known bugs.
