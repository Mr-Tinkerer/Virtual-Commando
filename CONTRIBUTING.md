# Contributing

Hey, thanks for wanting to help out with Virtual Commando! It's a Linux desktop app for managing QEMU/KVM virtual machines through libvirt, written in Rust with GTK 4 and libadwaita. The whole thing is vibe coded, so bring your own AI agent if you like, or write code by hand. Both are welcome.

These are the same rules as in [AGENTS.md](AGENTS.md), just in a friendlier voice. Agents read that one. If the two ever disagree, AGENTS.md wins, and please tell us so we can fix it.

## Before you dive in

- Have a look at the **Status** section of the [README](README.md) to see where things are.
- We work through the milestones in the [Phase 1 roadmap](planning/06-P1-roadmap.md). Read the current one, including its exit criteria.
- Skim the open issues in case a known bug touches what you're about to change.

The planning docs are the source of truth. You don't need all of them, just the ones your change touches:

| Doc | Read it when you're |
|---|---|
| [01 · Language and framework](planning/01-language-and-framework.md) | adding a dependency or working on the consoles |
| [02 · Feature list](planning/02-feature-list.md) | wondering what a feature should do, or which phase it's in |
| [03 · UX design](planning/03-ux-design.md) and [mockups](planning/mockups/) | touching any UI |
| [04 · Architecture](planning/04-architecture.md) | writing any code |
| [05 · License](planning/05-license.md) | adding a dependency, artwork or someone else's code |

If your code ends up different from a doc, update the doc in the same commit. If that would change something the doc marks as decided, check with the owner first.

The docs are technical on purpose, because they're for the people and agents building the app. Please don't dumb them down.

## Keep private stuff private

This repo is public, so **never put private info in anything that ends up on GitHub**. That means files, commit messages, branch names, pull requests, issues, comments, logs and screenshots. If it isn't already public on GitHub, leave it out:

- **Links to private pages**, like Claude projects, threads, sessions or shared files.
- **Names or accounts from outside GitHub.** Just use people's GitHub usernames. The owner's Claude display name counts too.
- **Email addresses**, unless they're already public in this repo's commit history or are `noreply` addresses.
- **Details from anyone's computer**, like hostnames, IP addresses, home folder paths or VM names.

Using an AI tool? Watch out for the "Requested by" lines, `Claude-Session:` trailers and session links it may add by itself. Take those out, even if they're its default. A plain `Co-Authored-By: Claude` line is fine.

Give your full diff, commit messages and text a quick read before you push or post. If something slips through, tell the owner right away, because GitHub can keep old copies even after you edit or delete it.

## Commits

Small and often is the way to go. If something goes wrong, it's easy to go back.

- **Got something working? Commit it** before you start the next thing. Don't save up a whole day.
- **One change per commit.** If your message needs an "and", it's probably two commits. Keep refactors and formatting apart from changes in behaviour.
- **Every commit should build and pass the tests** for the code it touches. Don't commit something you know is broken.
- Write the subject like a short instruction, such as `Add sidebar search`. If the reason isn't obvious, explain it in the body.
- Fixing an issue? Put `Fixes #12` in the body.
- **Got push access? Push straight to `main`.** No pull request needed unless the owner asks for one. Pull the latest `main` first, and never force-push it.
- **No push access? Open a pull request** from your fork.
- Keep secrets, build output and VM disk images out of the repo.

### Sign off your commits

If you're contributing from outside the project, your commits need a `Signed-off-by` line. It means you agree to the [Developer Certificate of Origin](https://developercertificate.org/): you wrote the change, or have the right to submit it under this project's license. There's no contributor license agreement to sign.

`git commit -s` adds the line for you. It publishes your name and email address, so you may want to use [GitHub's `noreply` address](https://docs.github.com/en/account-and-profile/setting-up-and-managing-your-personal-account-on-github/managing-email-preferences/setting-your-commit-email-address).

## Found a bug?

**Every bug gets a GitHub issue**, even one you're about to fix. The only exception is a slip in your own work that you haven't committed yet. Just fix that.

1. Search the issues first. If it's already there, add what you found out.
2. If not, open one with the `bug` label and a severity label from the table. Tell us what happened, what should have happened, how to make it happen again, which commit you're on, and any useful logs. Take [private details](#keep-private-stuff-private) out first. If you can't add labels, write the severity in the issue. If you can and the label doesn't exist yet, create it.
3. The severity tells you when to fix it:

| Label | What it means | When to fix it |
|---|---|---|
| `severity: critical` | Can lose or damage a VM, disk or snapshot, is a security hole, or stops the app from building or starting | **Now.** Drop everything else. |
| `severity: high` | A crash, a frozen UI, or a main feature that doesn't work, with no reasonable way around it. Also anything that blocks the current milestone. | **Now**, once you've committed what you're working on |
| `severity: medium` | Something misbehaves, but there's a way around it | **Later**, in a bug squash marathon |
| `severity: low` | Looks a bit off, or hardly ever happens | **Later**, in a bug squash marathon |

Can't decide between two? Pick the higher one.

When you fix a bug, give it its own commit, and add a test that fails without your fix if it can be tested.

**What's a bug squash marathon?** It's a session where we only fix bugs and add nothing new. The owner decides when to hold one, but feel free to suggest it when a milestone is wrapping up or the bugs are piling up. We start with the most severe ones and work down. If a bug doesn't happen anymore, close it with a comment saying how you checked.

## Keep the README honest

Anyone who opens the README should see how the project is really doing. Update it **in the same commit** when:

- a milestone starts or finishes
- a feature starts working, or stops working
- the steps to build, install or run the app change
- a listed limitation shows up or gets fixed

Keep the **Status** section short: the current milestone, what works, and what's next. Only say something works if you've seen it work. Swap mockups for real screenshots once a screen exists, and always label mockups as mockups.

And the note that the entire project is vibe coded always stays in.

## Writing code

These are the easy ones to trip over. [Doc 04](planning/04-architecture.md) explains why they exist.

- **Never block the GTK main thread.** libvirt calls and subprocesses go on worker or job threads, and the UI awaits the result.
- **No `virt::Connect` in the app crate.** Go through the `Connection` trait or `LibvirtConnection`'s async methods.
- **Let events drive the state.** You ask libvirt to do something, and the event that comes back updates the UI. Don't set the new state yourself. `busy` is the only exception.
- **Check `Capabilities`, not which provider it is**, when you show or hide a feature.
- **Never drop XML the app doesn't understand.** It has to survive an edit.
- **Identify VMs by `VmId`, never by name.**
- **No Tokio.** Threads and `async-channel` do the job.
- **Make every bit of text users see translatable.**
- **Write errors like you'd explain them to a friend.** The `VcError` summary says what's wrong, and a `FixIt` says what to do about it, with a button that goes there if possible. The raw text from libvirt, QEMU or another program never goes in those. Put it in the `ErrorDetail`, which the dialog shows in a closed Details section and copies with Copy Details. Seen an error that doesn't explain itself? Give it a better message (doc 03, section 5).
- **Check your UI in light and dark**, and give every icon-only button a tooltip and an accessible label.
- It's always "libmks (Beta)" in the UI, with the "(Beta)".
- Start every source file with the [license lines](#license) below. If you copy code from virt-manager, keep its copyright notices.

## Designing the UI

[Doc 03](planning/03-ux-design.md) has all the details, but these are the big ones.

**The whole app**

- **It should work well on every desktop**, not just GNOME. We keep libadwaita's look and don't spend time matching desktop themes. That time is better spent on making the UI useful.
- **Use everything libvirt can do.** The dream is an easy UI for every setting in libvirt's XML, so nobody ever has to edit XML by hand.
- **Make it obvious which VM API a settings page is for**, like libvirt or, later, Proxmox VE. Nobody should have to guess.

**The settings editor**

- **Can't use it? Grey it out.** That goes for values that can't be edited and options that aren't available, like a network type the host has no network for.
- **Leave a row's description alone when its value changes.** Don't swap it for a note about the change. In a dropdown, it explains the option that's picked.

**Renaming VMs**

- The two names are called **"Display Name (title)"** and **"Internal Name (name)"**, with the display name on top.
- **If both names match, they change together.** If they don't, ask before changing the internal one, and offer "Do not ask again".
- **Internal names stick to the rules for portable Unix file names.** Spaces and anything else that isn't allowed turn into `_`.
- **The VM's files play by the same rules**, like its disks and snapshots. When the app asks, the user picks which ones to rename. If a file won't be renamed, don't list it.
- **Renaming is a background job** in the Jobs card. Until it's done, the VM is greyed out with a spinning gear.

## Testing

The [README](README.md#building) shows how to build and run the app. Before you commit code, run:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The widget tests in `crates/vc-app/src/ui_tests.rs` need a display and `blueprint-compiler`. No display, or tired of test windows popping up? Use `xvfb-run -a cargo test --workspace`.

After you push, check that CI passes. It also runs `cargo deny check`, `cargo audit` and `reuse lint`, and builds and opens the app from each distro's package.

A few more things to know:

- Integration tests use libvirt's built-in `test:///default` driver, so you don't need QEMU, root or a daemon.
- Got libvirt and QEMU installed? `cargo test -p virtual-commando-libvirt --test qemu -- --ignored --test-threads=1` tests the real thing on `qemu:///session` with a small VM of its own. It also needs the UEFI images, `swtpm`, `virtiofsd` and `passt`, and one test waits for you to restart libvirt.
- `VC_XML_CORPUS=<folder> cargo test -p virtual-commando-xml --test golden` checks that every XML file in a folder, such as libvirt's source code, survives being read and written.
- Changed unsafe code? Run `build-aux/check-memory.sh asan` and `build-aux/check-memory.sh miri`. CI runs them every night too.
- `test:///` can't cover consoles, hot-plug or snapshots with memory. Add those checks to the manual KVM checklist, and tell us if you couldn't run them. That's fine, we just need to know.
- **Never test on VMs you didn't create.** Use throwaway ones, and don't start, change or delete anything else on the machine.
- Don't skip or weaken a test just to make it pass.

## License

The project is licensed under [GPL-3.0-or-later](LICENSE) and follows [REUSE](https://reuse.software/). Start every new source file with these two lines, in that file type's comment style:

```
SPDX-License-Identifier: GPL-3.0-or-later
SPDX-FileCopyrightText: 2026 Virtual Commando contributors
```

New dependencies need a license that's on the list in [deny.toml](deny.toml).

## Changing these rules

If a command or rule changes, update [AGENTS.md](AGENTS.md) and this file in the same commit, so they keep saying the same thing. Keep both short, and put long explanations in the planning docs.
