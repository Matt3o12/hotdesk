# Storage

Because each VM is deleted when its session ends, data that should not be re-downloaded or rebuilt every time
is stored on the host:

| Data                                            | Example                       | Shared by                                              | When other sessions see updates |
| ----------------------------------------------- | ----------------------------- | ------------------------------------------------------ | ------------------------------- |
| [Prepared dev shells](../dev-shells/storing.md) | Project compilers and tools   | All worktrees of the repository (or external flake)    | Never                           |
| [Caches](caches/overview.md)                    | Package downloads, build dirs | All worktrees of a repository, or as configured by key | On next session start           |
| [Docker images](docker.md)                      | Test databases, base images   | All worktrees of a repository                          | On next session start           |
| [Nix builds](nix.md)                            | Outputs of `nix build`        | All worktrees of a repository                          | Immediately                     |

[Installed agents](../agents/installing.md) are stored as well. They come from the host and never from a VM.

Everything stored here is disposable cache data, never the only copy of user work. Deleting it only makes the
next startup or build slower. hotdesk deletes old dev shells, agents, and system images automatically, and you can
[inspect and delete](cleanup.md) stored data at any time. Files that must not be lost belong in a
[mounted folder](../vm/mounts.md) such as the project itself.

Dev shells are prepared before a session starts, and Nix builds are saved continuously while it runs.
Everything else is saved when the session [ends](../vm/ending.md). If the VM crashes or you force-quit before
saving finishes, unsaved changes are lost while previously saved state remains intact.

## Where it is stored

Disposable data is stored under `~/.cache/hotdesk` on the host, unless you [choose another folder](#other-folders):

| Folder        | Contents                                                                              |
| ------------- | ------------------------------------------------------------------------------------- |
| `dev-shells/` | [Prepared dev shells](../dev-shells/storing.md#where-shells-are-stored)               |
| `caches/`     | Caches, Docker images, and Nix builds                                                 |
| `agents/`     | Installed agents                                                                      |
| `templates/`  | System images: hotdesk's [VM image](../vm/image.md) expanded to the size of a VM disk |
| `systems/`    | System images with [security updates](../updates.md#where-it-is-stored)               |
| `runs/`       | Temporary disks for running sessions                                                  |

hotdesk records when a session last used each entry.

[Agent states](../agents/state.md#where-it-is-stored) and saved answers live under `~/.local/state/hotdesk`
instead, because they are not disposable. [Logs](../cli/logging.md) live there too, so clearing the cache does not
delete them.

### Other folders

hotdesk follows the XDG variables, on macOS as well as on Linux. Its own variables win over them:

| Contents                                                    | Default                         | With an XDG variable                   | hotdesk's own variable |
| ----------------------------------------------------------- | ------------------------------- | -------------------------------------- | ---------------------- |
| Disposable data                                             | `~/.cache/hotdesk`              | `$XDG_CACHE_HOME/hotdesk`              | `HOTDESK_CACHE_DIR`    |
| Agent states, saved answers, and logs                       | `~/.local/state/hotdesk`        | `$XDG_STATE_HOME/hotdesk`              | `HOTDESK_STATE_DIR`    |
| The [global file](../configuration/overview.md#global-file) | `~/.config/hotdesk/config.toml` | `$XDG_CONFIG_HOME/hotdesk/config.toml` | `HOTDESK_CONFIG`       |

An XDG variable only counts if it is an absolute path. An empty or relative one is ignored. All other specs name the
default folders.

hotdesk moves nothing when one of these variables changes. With another folder for states and answers, everything looks
new: hotdesk asks about each project again, and agents with a VM-only state start with an empty one, without their login
and history. With another folder for disposable data, hotdesk downloads and prepares everything again. The old data stays
where it was, and no command of hotdesk shows or deletes it. To keep it, move the folder yourself while no session is
running. If you go back to the old folder instead, the answers in it count again, including those that you have changed
in the meantime.

Use the same variables everywhere. `hotdesk list` and `hotdesk exec` only find sessions that keep their data in the same
folder, and a program that was not started from your shell may not have its variables.

The protection against agents holds for the folders that hotdesk uses, wherever they are: a VM only gets the parts of
them that its session needs, and cannot change the global file. hotdesk does not know folders from other values of the
variables. If you mount one of those, an agent can read and change what is in it, and that counts once hotdesk uses
the folder again.

## Who can change what

An agent controls what its session stores, and later sessions may execute those artifacts. The blast radius is
bounded:

- Worktrees of the same repository are not isolated from each other, since they already share Git data that any
  worktree can modify.
- Other projects are isolated unless they explicitly share a cache [key](caches/sharing.md).
- The VM that prepares a dev shell receives no caches, Docker images, or Nix builds, so nothing that a session
  stores reaches future dev shells. An agent can still influence them by changing the flake, and a package forged
  that way [can spread](../dev-shells/preparing.md#packages-from-earlier-shells) to later shells of the same project,
  even after the flake is reverted.
- The host never executes stored VM artifacts and never inspects their contents.

Stored data is [keyed by project path](names.md). Moving a different project to the same path later will inherit whatever
was stored there.
