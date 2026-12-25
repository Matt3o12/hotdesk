# Overview

hotdesk starts a coding agent inside a Linux VM, connected to the current project and
the user's terminal. The VM exists for one session.

This spec describes the finished tool. The [milestones](#milestones) say in which order it
is built.

## A session

1. Read the configuration and choose the profile.
2. Create a VM from a shared template.
3. Mount the project, the agent's state and other folders.
4. Enter the project's dev shell, preparing it first if it is new or has changed.
5. Connect the terminal to the agent.
6. When the agent exits, delete the VM and return its exit status.

## Principles

- **VMs are disposable.** Whatever should survive lives in a mount or in storage on the
  host.
- **The project stays unaware.** It provides a normal dev shell and nothing more.
- **Nix builds everything that hotdesk ships**: the command, the kernel and the image.
  There is no public binary cache for it, see [vm-image](vm-image.md#building-it).
- **Platforms, agents and extensions sit behind small interfaces**, so that adding one
  does not touch the core.
- **An agent cannot raise its own limits.** Configuration is out of the VM's reach.
- **Simple first.** Later milestones may replace a simple solution with a better one.

## Trust model

hotdesk protects against an agent's mistakes: deleting the wrong files, breaking the
system, or getting in the way of another agent. It is not yet a barrier against a
malicious agent:

- The project and its Git data are writable. An agent could change a Git hook or a build
  script that the user later runs on the host.
- The agent's state is shared with the host and can influence later sessions there.
- Until there is an allowlist, the network is not restricted.

## Milestones

|     | Milestone                     | Result                                                                                                               | Specs                                                                                                         |
| --- | ----------------------------- | -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| 1   | **Technical setup**           | A flake with a development shell, checks and an empty command                                                        | [testing](testing.md)                                                                                         |
| 2   | **First VM**                  | `hotdesk claude` and `hotdesk shell` open in a new VM. Nothing from the host is visible yet, and there is no network | [vm-runtime](vm-runtime.md), [vm-kernel](vm-kernel.md), [vm-image](vm-image.md)                               |
| 3   | **Mounts**                    | The project, added folders and the agent's state are available in the VM                                             | [vm-runtime](vm-runtime.md), [host-configuration](host-configuration.md), [agent-runtimes](agent-runtimes.md) |
| 4   | **Network**                   | Everything is reachable, without filtering. From here on, Claude can do real work                                    | [networking](networking.md)                                                                                   |
| 5   | **Dev shells**                | The project's tools are there without any setup                                                                      | [dev-shells](dev-shells.md)                                                                                   |
| 6   | **Simple cache**              | Downloads and build output survive. Every VM has its own copy                                                        | [storage](storage.md)                                                                                         |
| 7   | **Configuration**             | Settings per user and per project                                                                                    | [configuration](configuration.md)                                                                             |
| 8   | **Profiles**                  | Several variants of an agent, and shell completion                                                                   | [cli](cli.md), [configuration](configuration.md)                                                              |
| 9   | **End-to-end tests**          | Complete coverage, run automatically where possible                                                                  | [testing](testing.md)                                                                                         |
| 10  | **Port forwarding**           | Open a server that runs in a VM from the host, and the reverse                                                       | [networking](networking.md)                                                                                   |
| 11  | **Better caches**             | Choose who shares a cache: a worktree, a repository, or several projects                                             | [storage](storage.md)                                                                                         |
| 12  | **Extensions**                | Support for a tool with one setting                                                                                  | [extensions](extensions.md)                                                                                   |
| 13  | **Nix modules**               | Other flakes can install and configure hotdesk                                                                       | [configuration](configuration.md)                                                                             |
| 14  | **Network sandbox**           | Only allowed hosts can be reached                                                                                    | [networking](networking.md)                                                                                   |
| 15  | **Containers**                | A container engine inside the VM                                                                                     | [extensions](extensions.md)                                                                                   |
| 16  | **Images from the clipboard** | Pasting an image into Claude works, some time after the MVP                                                          | [agent-runtimes](agent-runtimes.md#later)                                                                     |
| 17  | **Nix builds**                | What Nix builds in a session is kept for the next one, and Nix can use other binary caches                           | [storage](storage.md#nix-builds), [extensions](extensions.md#nix)                                             |
| 18  | **Rosetta**                   | Programs for Intel and AMD processors run on a Mac                                                                   | [extensions](extensions.md#rosetta)                                                                           |

**Milestones 1 to 5 are the MVP.** After them, hotdesk is useful for daily work in a real
project. The steps before that prove one part each and may be of little use alone.

**Linux hosts** are independent of this order. ARM works, also inside a hotdesk VM, and x86 comes later. See
[vm-runtime](vm-runtime.md#linux).

Every milestone brings its own first tests. Milestone 9 completes them.

## Other ideas

- Work in a private clone of the repository instead of the real folder
- Other agents besides Claude Code
