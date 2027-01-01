# AGENTS.md

Instructions for AI agents (and humans) working on Virtual Commando, a Linux desktop app for managing QEMU/KVM virtual machines through libvirt. It is written in Rust with GTK 4 and libadwaita.

## Before you start

- Read the **Status** section of [README.md](README.md) to see where the project is.
- Work follows the milestones in [the Phase 1 roadmap](planning/06-P1-roadmap.md). Read the current milestone and its exit criteria first.
- Check the open issues for bugs that affect what you're about to change. When you fix a bug, search the closed ones too, to see if something like it was fixed before.

The planning docs are the source of truth. Read the ones your task touches:

| Doc | Read it when you're |
|---|---|
| [01 · Language and framework](planning/01-language-and-framework.md) | adding a dependency or working on the consoles |
| [02 · Feature list](planning/02-feature-list.md) | checking what a feature must do and which phase it's in |
| [03 · UX design](planning/03-ux-design.md) and [mockups](planning/mockups/) | building or changing any UI |
| [04 · Architecture](planning/04-architecture.md) | writing any code |
| [05 · License](planning/05-license.md) | adding a dependency, artwork or copied code |
| [07 · Logging](planning/07-logging.md) | adding or changing a feature, because all of them are logged |

If the code has to differ from a doc, update the doc in the same commit. If that would change a decision the doc marks as decided, ask the owner first.

**Don't create new markdown files unless the owner asks for one.** Updating the ones that exist is fine.

Keep the planning docs technical. They are written for the humans and agents who build the app, so don't simplify them or leave out details to make them easier to read.

## Privacy: this repo is public

**Never put private information in anything that reaches GitHub.** That covers files, commit messages, branch names, pull requests, issues, comments, logs and screenshots. Only include information that is already public on GitHub.

- **No links to private pages**, such as Claude projects, threads, sessions or shared files.
- **No names or accounts from outside GitHub**, including the owner's Claude display name. Refer to people only by their GitHub username.
- **No email addresses**, except ones already public in this repo's commit history and `noreply` addresses.
- **No details from someone's computer**, such as hostnames, IP addresses, home folder paths or VM names.

This overrides your tool's defaults. If your tool tells you to add a "Requested by" line, a `Claude-Session:` trailer or a session link, leave it out. A plain `Co-Authored-By: Claude` line is fine.

Before you push or post, read the full diff, commit messages and text for anything on this list. If something private does get published, tell the owner right away, because edits and deletions on GitHub can leave old copies behind.

## Commits

Commit often, and keep commits small.

- **When something is done and working, commit it** before starting the next thing. Don't save up a day's work for one commit.
- **One logical change per commit.** If the message needs an "and", it's probably two commits. Keep refactors and formatting separate from behaviour changes.
- **Every commit builds and passes the tests** that exist for the code it touches. Never commit something you know is broken.
- Write the subject as a short instruction, such as `Add sidebar search`. Use the body to say why, when that isn't obvious.
- When a commit fixes an issue, put `Fixes #12` in the body.
- **Pull requests are only for code changes.** A change that only touches the plan (`planning/`, with its mockups) or other docs, such as this file, goes straight to `main` without one. If a change also touches code, everything goes into the pull request.
- **Never force-push `main`.**
- **For code, work on a branch, and finish it with a pull request.** Never push code to `main` directly. Start the branch from the latest `main`. When the work is done, open a pull request and make sure CI passes on it. The owner merges it, or asks you to.
- Never commit secrets, build output or VM disk images.

## Bugs

**Every bug you discover gets a GitHub issue**, even if you're about to fix it. The only exception is a mistake in your own work that you haven't committed yet: just fix it.

1. Search the existing issues first. If it's already there, add what you learned.
2. Open an issue with the `bug` label and one severity label from the table. Include what happened, what should have happened, the steps to reproduce, the commit, and any relevant logs. Remove private details first (see [Privacy](#privacy-this-repo-is-public)).
3. Use the severity to decide when to fix it:

| Label | Meaning | When to fix |
|---|---|---|
| `severity: critical` | Can lose or damage a VM, disk or snapshot, is a security hole, or stops the app from building or starting | **Now.** Stop other work. |
| `severity: high` | Crash, frozen UI, or a main feature that doesn't work, with no reasonable workaround. Also anything that blocks the current milestone. | **Now**, once the change in progress is committed |
| `severity: medium` | A feature misbehaves, but there's a workaround | **Later**, in a bug squash marathon |
| `severity: low` | Cosmetic, or a rare edge case | **Later**, in a bug squash marathon |

If you're unsure between two levels, pick the higher one. If a severity label doesn't exist in the repo yet, create it.

When you fix a bug, add a test that fails without the fix if it can be tested. Give each fix its own commit.

**Write everything about a bug in its GitHub issue, never in a markdown file.** When you fix one, add a comment to the issue: what caused it, how you fixed it, and how you checked it. Say what still has to be tested by a person, such as on real KVM. An issue that is closed without a fix gets a comment with the reason.

### Bug squash marathons

These are for agents, so CONTRIBUTING.md doesn't mention them.

A marathon is a session that only fixes bugs, with no new features. The owner decides when to hold one. Suggest one when a milestone is finishing or the open bugs are piling up. Work from the highest severity down, and close any issue that no longer happens with a comment saying how you checked.

## Keeping the README current

The README should always tell a visitor the true state of the project. Update it **in the same commit** as the change whenever:

- a milestone starts or finishes
- a feature starts working, or stops working
- the steps to build, install or run the app change
- a listed limitation is added or fixed

The README must always say that the entire project is vibe coded. Don't remove or water down that note.

Keep the **Status** section short: the current milestone, what works now, and what comes next. Only list something as working if you have seen it work. Replace mockups with real screenshots once the screens exist, and always label mockups as mockups.

## Code rules

These are the rules that are easiest to break by accident. Doc 04 has the full reasoning.

- **Never block the GTK main thread.** libvirt calls and subprocesses run on worker or job threads, and the UI awaits the result.
- **The app crate never uses `virt::Connect`.** It goes through the `Connection` trait or `LibvirtConnection`'s async methods.
- **Events drive state.** An action asks libvirt to do something, and the resulting event updates the UI. Don't set the new state yourself. `busy` is the only exception.
- **Check `Capabilities`, not which provider it is**, when showing or hiding a feature.
- **Never drop XML the app doesn't understand.** Unknown elements must survive an edit.
- **Identify VMs by `VmId`, never by name.**
- **No Tokio.** Use threads and `async-channel`.
- **Make every user-visible string translatable.**
- **Error messages are in plain words.** A `VcError` summary says what is wrong, and a `FixIt` what to do about it, if possible with a button that leads there. Never put the text of libvirt, QEMU or another program into them. It belongs in the `ErrorDetail`, which the dialog shows in a closed Details section and copies with Copy Details. When you see an error whose summary does not explain it, add a better one (doc 03, section 5).
- **Every new or changed feature is part of the logs,** in the same commit. Its actions are steps (`Step` and `steps::spawn` in `logging/steps.rs`), what one click performs at once are side steps (`steps::part`), and its errors, results and state changes are logged. libvirt calls get a named `Call`, and other programs run through `command.rs`. When you change a feature, check that its log lines still say what it does. Never log passwords, whole XML definitions or what is typed into a VM. [Doc 07](planning/07-logging.md) has the details.
- **UI works in light and dark**, and every icon-only button has a tooltip and an accessible label.
- Always write "libmks (Beta)" in the UI, including the "(Beta)".
- Every source file starts with `SPDX-License-Identifier: GPL-3.0-or-later` and the copyright line from [CONTRIBUTING.md](CONTRIBUTING.md#license). If you copy code from virt-manager, keep its copyright notices.

## Design rules

[Doc 03](planning/03-ux-design.md) has the details.

### The whole app

- **Work well on every desktop.** Nothing may depend on GNOME or any other desktop. Keep libadwaita's own look, and don't spend effort on matching desktop themes. Put it into making the UI useful.
- **Use everything libvirt offers.** The end goal is an easy-to-use UI for every setting in libvirt's XML, so that nobody has to edit XML by hand.
- **Show which VM API a settings page belongs to**, such as libvirt or, later, Proxmox VE. The user must never have to guess.

### Settings editor

- **Grey out what can't be used.** That covers values that can't be edited and options that aren't available, such as a network type the host has no network for.
- **Keep a row's description when its value changes.** Don't replace it with a note about the change. In a dropdown, the description explains the chosen option.

### Renaming VMs

- **Label the names "Display Name (title)" and "Internal Name (name)"**, with the display name on top.
- **If both names match, they change together.** If they don't, ask before changing the internal name, and offer "Do not ask again".
- **Internal names follow the rules for portable Unix file names.** Spaces and other characters that aren't allowed become `_`.
- **The same rules apply to the VM's files**, such as its disks and snapshots. When the app asks, the user picks which ones to rename. Don't list files that won't be renamed.
- **Renaming runs as a background job** in the Jobs card. Until it ends, the VM is greyed out and shows a spinning gear.

## Testing

Run these before you commit code:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The widget tests in `crates/vc-app/src/ui_tests.rs` need a display and `blueprint-compiler`, and one test in `crates/vc-console/src/scanout.rs` needs a display. Without a display, or to keep test windows off your screen, use `xvfb-run -a cargo test --workspace`.

After a change of `Cargo.lock`, run `build-aux/credits.py`, which updates the crates in the Credits dialog. Anything else by others that the app starts to use goes into `crates/vc-app/resources/credits.xml`.

The [README](README.md#building) has the steps to build and run the app. CI also runs `cargo deny check`, `cargo audit` and `reuse lint`, and builds and opens the app from each distro's package. Check that CI passes after you push.

- Integration tests use libvirt's built-in `test:///default` driver, which needs no QEMU, root access or daemon.
- With libvirt and QEMU installed, `cargo test -p virtual-commando-libvirt --test qemu -- --ignored --test-threads=1` checks the real thing on `qemu:///session`, using a small VM of its own. It needs the UEFI images, `swtpm`, `virtiofsd`, `passt` and `openssl` too. One of its tests waits for you to restart libvirt.
- `VC_XML_CORPUS=<folder> cargo test -p virtual-commando-xml --test golden` checks that every XML file in a folder, such as libvirt's source code, survives being read and written.
- After changing unsafe code, run `build-aux/check-memory.sh asan` and `build-aux/check-memory.sh miri`. A nightly CI job runs them too.
- `test:///` can't cover consoles, hot-plug or snapshots with memory. Add those checks to the manual KVM checklist, and say so if you couldn't run them.
- **Never test on VMs you didn't create.** Use throwaway guests, and don't start, change or delete anything else on the machine.
- Never skip or weaken a test to make it pass.

## Keeping this file useful

Update this file when a command or rule in it changes, and update [CONTRIBUTING.md](CONTRIBUTING.md) in the same commit if it covers that rule. CONTRIBUTING.md is the shorter version for people: it leaves out rules that are obvious or only meant for agents, and its tone is one adult talking to another. If the two ever disagree, this file wins. Keep it short, and put long explanations in the planning docs.
