# Overview

hotdesk starts a coding agent such as Claude Code in a Linux VM that sees the current project. The VM exists
for one session and is deleted afterwards.

In a VM of its own, an agent can install and change what it needs, and most of its mistakes do not reach the
rest of the computer or other agents. If the project has a Nix dev shell, its tools are there without any
setup.

```sh
cd ~/project/main
hotdesk claude
```

## Terms

| Term               | Meaning                                                                                                                                                           |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Host**           | The computer on which the user starts hotdesk                                                                                                                     |
| **Session**        | One run of an agent or a shell, with a VM of its own                                                                                                              |
| **Project**        | The Git worktree in which hotdesk is started. Without Git, the current folder. For what is kept for later sessions, all worktrees of a repository are one project |
| **Repository**     | All worktrees that share the same Git data                                                                                                                        |
| **Mounted folder** | A folder of the host that the VM sees live                                                                                                                        |
| **Cache**          | A folder in the VM that is kept for later sessions. The host does not see the files in it                                                                         |
| **Profile**        | An agent and its settings, such as the account                                                                                                                    |

## A session

1. hotdesk reads the configuration and chooses the profile.
2. If the project's dev shell is new or has changed, it is prepared in a VM of its own.
3. A new VM starts with the project, the agent's state and other folders of the host.
4. The agent runs in the dev shell, connected to the user's terminal.
5. When the agent exits, hotdesk saves what later sessions get again, and deletes the VM.

## Principles

- VMs are disposable. What should survive is in a mounted folder or in [storage](storage/overview.md) on the
  host.
- The project does not have to know about hotdesk. It has a normal dev shell and nothing more.
- An agent cannot raise its own limits. Nothing that a VM can write may change what the next one is allowed to
  do. The [trust model](#trust-model) names the exceptions.
- Nix builds everything that hotdesk ships: the command, the kernel and the image.
- Platforms, agents and extensions are behind small interfaces, so that a new one does not change the core.
- Simple first. A better solution can replace a simple one later.

## Trust model

hotdesk protects against the mistakes of an agent, such as deleting the wrong files, breaking the system or
getting in the way of another agent. It is not a barrier against a malicious agent. These gaps are known:

- The agent can change the project and its Git data, for example a Git hook or a build script that the user
  later runs on the host. It can also influence
  [which folders the next VM reads](vm/mounts.md#what-an-agent-can-influence) in a few cases.
- The agent can change its own state, which [the host uses too](agents/claude/overview.md#limits). It can read
  the login and the history there, influence later sessions, and even answer whether a project is
  [trusted](agents/claude/trust.md#an-exception-for-the-agent).
- Later sessions run what earlier ones have stored, such as caches and Docker images. This usually stays
  [within one repository](storage/overview.md#who-can-change-what).
- The [network](networking/overview.md) is not restricted. A VM reaches everything that the host reaches,
  including services on the host itself.

## What exists

| Area                                                 | What it covers                                                                      |
| ---------------------------------------------------- | ----------------------------------------------------------------------------------- |
| [Command line](cli/overview.md)                      | Commands and options, running sessions, and checks of the computer                  |
| [Configuration](configuration/overview.md)           | Files, profiles for several accounts, project groups, and a module for Home Manager |
| [Host configuration](host-configuration/overview.md) | Files, variables and Git settings of the user in the VM                             |
| [Agents](agents/overview.md)                         | Claude Code: login, settings and trust                                              |
| [Dev shells](dev-shells/overview.md)                 | The tools of the project                                                            |
| [VM](vm/overview.md)                                 | Mounted folders, the end of a session, the terminal, platforms, image and kernel    |
| [Storage](storage/overview.md)                       | What is kept for later sessions: caches, Docker images and Nix builds               |
| [Networking](networking/overview.md)                 | Access to the network, and ports of a VM on the host                                |
| [Extensions](extensions/overview.md)                 | Nix, Docker, KVM and Rosetta                                                        |
| [Testing](testing.md)                                | How hotdesk itself is tested                                                        |

## What is planned

- A [network sandbox](networking/sandbox.md): only allowed hosts can be reached, and a VM can use a login
  [without seeing it](networking/secrets.md)
- [Images from the clipboard](vm/terminal.md#images-from-the-clipboard) can be pasted into Claude

Everything else that the specs call "Later" is only an idea. One more belongs to no other spec: to work in a
private clone of the repository instead of the real folder.
