# Overview

hotdesk runs a coding agent such as Claude Code or Antigravity inside a disposable Linux VM with access to the
current project. Each session gets its own VM, which is deleted when the session ends.

In its own VM, an agent can install packages and change the system freely. Most mistakes stay inside the VM
and do not affect the host or other agents. If the project defines a Nix dev shell, its tools are available
automatically.

```sh
cd ~/code/my-project
hotdesk claude
```

## Terms

| Term               | Meaning                                                                               |
| ------------------ | ------------------------------------------------------------------------------------- |
| **Host**           | The machine running hotdesk                                                           |
| **Session**        | One run of an agent or a shell in its own VM                                          |
| **Project**        | The Git worktree containing the current folder, or the current folder without Git     |
| **Repository**     | All worktrees that share the same Git data                                            |
| **Mounted folder** | A host folder shared live with the VM                                                 |
| **Cache**          | A VM folder persisted across sessions; its files are not directly visible on the host |
| **Profile**        | A named agent configuration, such as a separate account or resource limit             |

Persistent data is mostly scoped to a repository, so all of its worktrees share it.

## A session

1. hotdesk loads the configuration and selects the profile.
2. If the project's dev shell needs to be prepared, hotdesk builds it in a dedicated VM.
3. A new VM starts with the project, the agent's state, and any configured host folders.
4. The agent runs inside the dev shell, attached to the user's terminal.
5. When the agent exits, hotdesk saves persistent data for future sessions and deletes the VM.

## Principles

- VMs are disposable. Anything that should survive a session lives in a mounted folder or in
  [storage](storage/overview.md) on the host.
- Projects do not need to know about hotdesk. A standard dev shell is all that is required.
- An agent cannot raise its own limits. Nothing a VM can write may expand what the next VM is allowed to do,
  unless you [accept the change](configuration/project-files.md#accepting-the-files).
  The [trust model](#trust-model) documents the known exceptions.
- Nix builds everything hotdesk ships: the CLI, the kernel, and the VM image.
- Platforms, agents, and extensions sit behind small interfaces so new ones can be added without changing the
  core.
- Start simple. A better solution can replace a simple one later.

## Trust model

hotdesk protects against an agent's mistakes, such as deleting the wrong files, breaking the system, or
interfering with another agent. It also aims to limit what an agent can do after a prompt injection. Escaping
the VM itself is hard, but the agent shares folders with your host, and anything it writes there may later run
on your computer.

A few features trade some isolation for convenience: [pasting](vm/pasting.md) passes host files into the VM,
and the [editor](vm/editor.md) opens files from the VM in an editor on the host. Each explains when hotdesk
asks for confirmation and what risks remain.

These gaps are known:

- The agent can modify the project and its Git data, for example adding a Git hook or changing a build script
  that the user later runs on the host. It can also influence
  [which folders the next VM reads](vm/mounts.md#what-an-agent-can-influence) in a few cases.
- The agent can modify its own state, which [the host may also use](agents/claude/overview.md#limits). It can
  read the login and history stored there, influence later sessions, and even record whether a project is
  [trusted](agents/claude/trust.md#an-exception-for-the-agent).
- Later sessions execute artifacts stored by earlier ones, such as caches and Docker images. This usually
  stays [within one repository](storage/overview.md#who-can-change-what).
- Whoever controls a [remote flake](dev-shells/remote.md#safety) controls what runs in sessions using its dev
  shell.
- By changing a flake, the agent can forge packages of its dev shell, which later shells of the same project
  [can take over](dev-shells/preparing.md#packages-from-earlier-shells) even after the flake is reverted.
- The [network](networking/overview.md) is unrestricted. A VM can reach everything the host can reach,
  including services running on the host itself.

## What exists

| Area                                                 | What it covers                                                                    |
| ---------------------------------------------------- | --------------------------------------------------------------------------------- |
| [Command line](cli/overview.md)                      | Commands, options, running sessions, and environment checks                       |
| [Configuration](configuration/overview.md)           | Config files, profiles, project groups, and the Home Manager module               |
| [Host configuration](host-configuration/overview.md) | Host files, environment variables, and Git settings passed into the VM            |
| [Agents](agents/overview.md)                         | Claude Code and Antigravity: installation, login, settings, and trust             |
| [Dev shells](dev-shells/overview.md)                 | Providing project tools via Nix dev shells                                        |
| [VM](vm/overview.md)                                 | Mounted folders, session shutdown, terminal, editor, platforms, image, and kernel |
| [Storage](storage/overview.md)                       | Persistent data across sessions: caches, Docker images, and Nix builds            |
| [Networking](networking/overview.md)                 | Network access and forwarding VM ports to the host                                |
| [Extensions](extensions/overview.md)                 | Built-in extensions: Nix, Docker, KVM, Rosetta, and Cargo                         |
| [Updates](updates.md)                                | How hotdesk and the system of its VMs stay up to date                             |
| [Testing](testing.md)                                | How hotdesk is tested                                                             |

## What is planned

The next planned feature is a [network sandbox](networking/sandbox.md) that restricts VMs to allowed hosts and
lets them use credentials [without seeing the secret](networking/secrets.md).

Everything else listed under "Later" in the specs is an idea, not a commitment.

## Later

- Sessions that work in a private clone of the repository instead of the real working tree
