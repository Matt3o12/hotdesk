# Overview

hotdesk starts a coding agent inside a Linux VM, connected to the current project and the user's terminal. The VM exists
for one session.

In a VM of its own, an agent can install and change what it needs, and most of its mistakes do not reach the rest of the
computer or other agents. If the project has a Nix dev shell, its tools are there without any setup.

## A session

1. Read the configuration and choose the profile.
2. Prepare the project's dev shell in a separate VM, if it is new or has changed.
3. Start a new VM with the project, the agent's state and other folders of the host.
4. Run the agent in the dev shell, connected to the terminal.
5. When the agent exits, save what later sessions get again, delete the VM, and return the agent's exit status.

## Principles

- **VMs are disposable.** Whatever should survive lives in a mount or in storage on the host.
- **The project stays unaware.** It provides a normal dev shell and nothing more.
- **Nix builds everything that hotdesk ships**: the command, the kernel and the image.
- **Platforms, agents and extensions sit behind small interfaces**, so that adding one does not touch the core.
- **An agent cannot raise its own limits.** Nothing that a VM can write may change what the next one is allowed to do.
  The [trust model](#trust-model) names the exceptions.
- **Simple first.** A better solution can replace a simple one later.

## Trust model

hotdesk protects against an agent's mistakes: deleting the wrong files, breaking the system, or getting in the way of
another agent. It is not a barrier against a malicious agent. These gaps are known:

- **The project and its Git data are writable.** An agent could change a Git hook or a build script that the user later runs
  on the host. Some ways to influence what the next VM can read [remain as well](vm-runtime.md#a-session-cannot-choose-what-the-next-one-sees).
- **The agent's state is shared with the host.** An agent can read the login and the history in it, and influence later
  sessions, also on the host. It can even answer whether a project is
  [trusted](agent-runtimes.md#trust-in-a-project), which is a deliberate exception to the principle above.
- **Later sessions run what earlier ones have stored**, such as caches and Docker images. Usually, this stays within one
  repository, see [storage](storage.md#who-can-change-what).
- **The network is not restricted.** A VM reaches everything that the host reaches, including services on the host itself, see
  [networking](networking.md#open-network).

## What exists

- **Hosts:** Macs with Apple silicon, and ARM computers with Linux, also inside a hotdesk VM. See
  [vm-runtime](vm-runtime.md#platforms), and [vm-kernel](vm-kernel.md) and [vm-image](vm-image.md) for what runs in the VM.
- **Agents:** [Claude Code](agent-runtimes.md), or a plain shell.
- **Tools:** the project's [dev shell](dev-shells.md), and [extensions](extensions.md) for Nix, Docker, KVM and Rosetta.
- **Storage:** [caches](storage.md), Docker images and Nix builds outlive a session.
- **Network:** everything is reachable over TCP, and [ports of a VM](networking.md#port-forwarding) can be opened from the
  host, also by the name of the session.
- **Configuration:** [files](configuration.md) for the user and for a project, profiles for several accounts, limits to
  groups of projects, and a module for Home Manager. Git's identity and ignore rules [reach the
  VM](host-configuration.md).
- **Commands** to [see and check all of this](cli.md), with shell completion.

The [tests](testing.md) start real VMs on both platforms.

## Milestones

What is planned next. Everything else that the specs call "Later" is only an idea.

| Milestone                     | Result                                                                                                                                                                       |
| ----------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Network sandbox**           | Only allowed hosts can be reached, a VM can use a login without seeing it, and a special name leads to services of the host. See [networking](networking.md#network-sandbox) |
| **Images from the clipboard** | Pasting an image into Claude works. See [agent-runtimes](agent-runtimes.md#later)                                                                                            |

## Other ideas

- Work in a private clone of the repository instead of the real folder
- Other agents besides Claude Code
