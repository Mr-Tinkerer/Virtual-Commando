# Virtual Commando

A Linux desktop app for managing QEMU/KVM virtual machines through libvirt. It aims to be a mix of virt-manager and VMware Workstation: the full reach of libvirt, arranged as a library sidebar with a tab and live console for each VM.

> [!NOTE]
> **This entire project is vibe coded.** The planning docs, mockups and code are all written by AI (Claude), directed by a human.

![Mockup of the Home page](planning/mockups/01-home.png)

*This is a design mockup, not a screenshot of a working app.*

## Status

**The libvirt connection and the settings model (milestones M2 and M3) are finished, but nothing in the app uses them yet.** The app still opens an empty window, so it isn't useful to install.

- **Done:** the design docs, mockups, Phase 1 roadmap, [M0 experiments](planning/04-architecture.md#11-spikes-to-run-before-the-first-real-milestone), M1 (the build, automatic checks, and packages for Debian 13, Ubuntu 26.04, Fedora and Arch), M2 (the code that connects to libvirt, lists VMs, receives live updates and runs power actions), and M3 (the code that edits VM settings, and applies them to stopped and running VMs).
- **Next:** [M4](planning/06-P1-roadmap.md#m4--app-shell-and-library), which shows your VMs in the window.

## Building

You need Rust 1.92, Meson 1.7, Blueprint 0.16, GTK 4.18, libadwaita 1.7 and libvirt 11.3, or newer. Debian 13 has everything except a new enough Rust, which you can get from [rustup](https://rustup.rs). On Ubuntu 26.04:

```sh
sudo apt install build-essential blueprint-compiler cargo desktop-file-utils gettext libadwaita-1-dev libgtk-4-dev libvirt-dev meson
```

On Arch:

```sh
sudo pacman -S --needed base-devel blueprint-compiler desktop-file-utils gettext glib2-devel gtk4 libadwaita libvirt meson rust
```

If you use rustup, run `rustup default stable` first. Without a default toolchain, Meson stops with an error about `cargo --version`.

Build and run without installing:

```sh
meson setup build
meson compile -C build
meson devenv -C build ./virtual-commando
```

`packaging/build.sh` builds a Debian, Ubuntu, Fedora or Arch package from a release tarball, using Docker:

```sh
meson dist -C build --no-tests
packaging/build.sh fedora build/meson-dist/virtual-commando-*.tar.xz packages
```

## Design docs

| Doc | What it covers |
|---|---|
| [01 · Language and framework](planning/01-language-and-framework.md) | Why Rust, GTK 4 and libadwaita |
| [02 · Feature list](planning/02-feature-list.md) | Every planned feature, tagged by phase |
| [03 · UX design](planning/03-ux-design.md) | Layout, screens and user flows |
| [04 · Architecture](planning/04-architecture.md) | Crates, libvirt threading, consoles and testing |
| [05 · License](planning/05-license.md) | License choice and dependency compatibility |
| [06 · Phase 1 roadmap](planning/06-P1-roadmap.md) | Milestones for the first usable version |

All the mockup images are in [`planning/mockups/`](planning/mockups/).

## Working on the project

[AGENTS.md](AGENTS.md) has the guidelines for commits, bugs, testing and code. They apply to AI agents and humans alike. If you're contributing from outside the project, read [CONTRIBUTING.md](CONTRIBUTING.md) too.

## License

[GPL-3.0-or-later](LICENSE). The OS logos in the mockups are trademarks of their respective projects, are used only to identify each OS, and are not covered by this license.
