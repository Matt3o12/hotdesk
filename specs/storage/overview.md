# Storage

Because each VM is deleted when its session ends, data that should not be re-downloaded or rebuilt every time
is stored on the host:

| Data                                              | Example                       | Shared by                                              | When other sessions see updates |
| ------------------------------------------------- | ----------------------------- | ------------------------------------------------------ | ------------------------------- |
| [Prepared dev shells](../dev-shells/preparing.md) | Project compilers and tools   | All worktrees of the repository (or external flake)    | Never                           |
| [Caches](caches/overview.md)                      | Package downloads, build dirs | All worktrees of a repository, or as configured by key | On next session start           |
| [Docker images](docker.md)                        | Test databases, base images   | All worktrees of a repository                          | On next session start           |
| [Nix builds](nix.md)                              | Outputs of `nix build`        | All worktrees of a repository                          | Immediately                     |

[Installed agents](../agents/installing.md) are stored as well. They come from the host and never from a VM.

Everything stored here is disposable cache data, never the only copy of user work. Deleting it only makes the
next startup or build slower. hotdesk prunes old dev shells and agents automatically, and you can
[delete](cleanup.md) everything else at any time. Files that must not be lost belong in a
[mounted folder](../vm/mounts.md) such as the project itself.

Dev shells are prepared before a session starts, and Nix builds are saved continuously while it runs.
Everything else is saved when the session [ends](../vm/ending.md). If the VM crashes or you force-quit before
saving finishes, unsaved changes are lost while previously saved state remains intact.

## Who can change what

An agent controls what its session stores, and later sessions may execute those artifacts. The blast radius is
bounded:

- Worktrees of the same repository are not isolated from each other, since they already share Git data that any
  worktree can modify.
- Other projects are isolated unless they explicitly share a cache [key](caches/sharing.md).
- The VM that prepares a dev shell receives no caches, Docker images, or Nix builds, preventing a session from
  tampering with future dev shells.
- The host never executes stored VM artifacts and never inspects their contents.

Stored data is [keyed by project path](names.md). Moving a different project to the same path later will inherit whatever
was stored there.
