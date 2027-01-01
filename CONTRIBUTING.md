# Contributing

Contributions are welcome, whether you write the code yourself or use an AI agent. This page covers how the project works and the decisions that aren't obvious from the code. Agents should follow [AGENTS.md](AGENTS.md), which is stricter and more detailed.

## Where to start

The **Status** section of the [README](README.md) shows where the project is, and the [Phase 1 roadmap](planning/06-P1-roadmap.md) shows what comes next. Work follows its milestones.

The design is documented in [`planning/`](planning/). Read the parts that your change touches:

| Doc | Covers |
|---|---|
| [01 · Language and framework](planning/01-language-and-framework.md) | Rust, GTK 4, libadwaita and the consoles |
| [02 · Feature list](planning/02-feature-list.md) | What each feature does, and its phase |
| [03 · UX design](planning/03-ux-design.md) and [mockups](planning/mockups/) | The UI |
| [04 · Architecture](planning/04-architecture.md) | Crates, threading, libvirt and testing |
| [05 · License](planning/05-license.md) | Dependencies, artwork and copied code |

If your change departs from a doc, update the doc in the same commit. If a doc marks something as decided, open an issue to discuss it before you build something different.

## Submitting changes

- Open a pull request for code changes, also if you have push access. With push access, changes that only touch the plan or other docs go straight to `main`.
- Keep commits small, with one logical change each. This makes it easy to revert a single change.
- Write commit subjects as short instructions, such as `Add sidebar search`. Use `Fixes #12` in the body to close an issue.
- If your change affects what works, a milestone, a known limitation or the build steps, update the README in the same commit.

## Bugs

Report bugs as GitHub issues, with the steps to reproduce, the commit you're on and a report from the app (☰ → Logs → Save Report). It hides names and addresses, but read it before you post it. If you find a bug while working on something else, open an issue for it, even if you plan to fix it yourself.

Each bug gets a severity, which decides when it's fixed. If you can't set labels, suggest one in the issue.

| Label | Meaning | When it's fixed |
|---|---|---|
| `severity: critical` | Can lose or damage a VM, disk or snapshot, is a security hole, or stops the app from building or starting | Immediately |
| `severity: high` | A crash, a frozen UI, or a main feature that doesn't work, with no reasonable workaround. Also anything that blocks the current milestone. | Next, once the change in progress is committed |
| `severity: medium` | A feature misbehaves, but there's a workaround | Later |
| `severity: low` | Cosmetic, or a rare edge case | Later |

Give each fix its own commit, with a test that fails without it where that's practical. Add a comment to the issue that says what was wrong and how you fixed it. Everything about a bug belongs in its issue, not in a file in the repo.

## Code

[Doc 04](planning/04-architecture.md) has the reasoning behind these.

- Nothing blocks the GTK main thread. libvirt calls and subprocesses run on worker or job threads, and the UI awaits the result.
- The app crate doesn't use `virt::Connect`. It goes through the `Connection` trait or `LibvirtConnection`'s async methods.
- State comes from libvirt's events. An action asks libvirt to do something, and the resulting event updates the UI. `busy` is the only state the app sets itself.
- Features are shown or hidden based on `Capabilities`, not on which provider it is.
- XML that the app doesn't understand has to survive an edit.
- VMs are identified by `VmId`, not by name.
- There is no Tokio. Use threads and `async-channel`.
- Text that users see is translatable.
- Error messages are in plain words. The `VcError` summary says what is wrong, and a `FixIt` says what to do about it. Raw text from libvirt, QEMU or other programs goes in the `ErrorDetail`, which the dialog shows in a closed Details section.
- New and changed features are part of the logs: what the user did, what came of it, and what went wrong. Passwords, whole XML definitions and what is typed into a VM are never logged. [Doc 07](planning/07-logging.md) has the details.

## Design

[Doc 03](planning/03-ux-design.md) has the full design.

### General

- The app has to work well on every desktop, not only GNOME. It keeps libadwaita's look everywhere, and we don't spend time on matching desktop themes.
- The end goal is an easy-to-use UI for every setting in libvirt's XML, so that nobody has to edit XML by hand.
- Settings pages show which VM API they belong to, such as libvirt or, later, Proxmox VE.
- UI has to work in light and dark. Icon-only buttons need a tooltip and an accessible label.
- libmks is always written "libmks (Beta)" in the UI.

### Settings editor

- Values that can't be edited and options that aren't available are greyed out.
- A row keeps its description when its value changes. In a dropdown, the description explains the chosen option.

### Renaming VMs

- The names are labelled "Display Name (title)" and "Internal Name (name)", with the display name on top.
- If both names match, they change together. If they don't, the app asks before it changes the internal name, with a "Do not ask again" option.
- Internal names follow the rules for portable Unix file names. Spaces and other characters that aren't allowed become `_`.
- The same rules apply to the VM's disks and snapshots. When the app asks, the user picks which ones to rename. Files that won't be renamed aren't listed.
- Renaming runs as a background job. Until it ends, the VM is greyed out and shows a spinning gear.

## Testing

The [README](README.md#building) has the build steps. Run these before you commit code:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The widget tests need a display and `blueprint-compiler`. Use `xvfb-run -a cargo test --workspace` to run them without a display, or to keep their windows off your screen.

The integration tests use libvirt's built-in `test:///default` driver, so they don't need QEMU, root access or a daemon. Some changes need more:

- **Real QEMU:** `cargo test -p virtual-commando-libvirt --test qemu -- --ignored --test-threads=1` runs on `qemu:///session` with a small VM of its own. It needs libvirt, QEMU, the UEFI images, `swtpm`, `virtiofsd` and `passt`. One test waits for you to restart libvirt.
- **XML:** `VC_XML_CORPUS=<folder> cargo test -p virtual-commando-xml --test golden` checks that every XML file in a folder survives being read and written.
- **Unsafe code:** run `build-aux/check-memory.sh asan` and `build-aux/check-memory.sh miri`.
- **Consoles, hot-plug and snapshots with memory:** the test driver can't cover these. If you couldn't check them on real KVM, say so in the pull request.

After a change of `Cargo.lock`, run `build-aux/credits.py`, which updates the crates in the Credits dialog.

CI also runs `cargo deny check`, `cargo audit` and `reuse lint`, and builds the package for each distro.

## License

The project is licensed under [GPL-3.0-or-later](LICENSE) and follows [REUSE](https://reuse.software/). By contributing, you agree that your work is released under that license, and that you have the right to submit it.

Start every new source file with these two lines, in that file type's comment style:

```
SPDX-License-Identifier: GPL-3.0-or-later
SPDX-FileCopyrightText: 2026 Virtual Commando contributors
```

If you copy code from virt-manager, keep its copyright notices. New dependencies must use a license on the list in [deny.toml](deny.toml).
