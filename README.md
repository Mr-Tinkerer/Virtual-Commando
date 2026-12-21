# Virtual Commando

A Linux desktop app for managing QEMU/KVM virtual machines through libvirt. It aims to be a mix of virt-manager and VMware Workstation: the full reach of libvirt, arranged as a library sidebar with a tab and live console for each VM.

> [!NOTE]
> **This entire project is vibe coded.** The planning docs, mockups and code are all written by AI (Claude), directed by a human.

![Mockup of the Home page](planning/mockups/01-home.png)

*This is a design mockup, not a screenshot of a working app.*

## Status

**Planning.** There is no application code yet, so there is nothing to install. The app will be built in Rust with GTK 4 and libadwaita.

- **Done:** the design docs, mockups and Phase 1 roadmap.
- **Next:** [milestone M0](planning/06-P1-roadmap.md#m0--spikes), a set of small experiments that answer the riskiest technical questions.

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

[AGENTS.md](AGENTS.md) has the guidelines for commits, bugs, testing and code. They apply to AI agents and humans alike.

## License

[GPL-3.0-or-later](LICENSE). The OS logos in the mockups are trademarks of their respective projects, are used only to identify each OS, and are not covered by this license.
